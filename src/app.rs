//! Application state and key-driven update logic. Kept free of terminal I/O so it
//! can be driven directly from tests (frame tests use `TestBackend`).

use crate::config::Config;
use crate::images::Protocol;
use crate::keys::{chord_from_event, Action, ChordCode, KeyChord, Keymap};
use crate::layout::{layout_doc, LayoutCfg, RRow, RenderedDoc, ToggleKind};
use crate::markdown::{slugify, Doc, LinkTarget};
use crate::theme::Theme;
use crate::util::{parent_rel, truncate_cells};
use crate::vault::{
    resolve_out_link, FileKind, LoadedContent, ResolvedOutLink, VaultIndex, WorkerCmd, WorkerMsg,
};
use fuzzy_matcher::skim::SkimMatcherV2;
use fuzzy_matcher::FuzzyMatcher;
use ratatui::crossterm::event::{KeyEvent, KeyEventKind};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const MIN_WIDTH: u16 = 44;
pub const MIN_HEIGHT: u16 = 10;
pub const MESSAGE_TTL: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageKind {
    Info,
    Success,
    Error,
}

#[derive(Clone, Debug)]
pub struct Message {
    pub text: String,
    pub kind: MessageKind,
    pub expires_at: Option<Instant>,
}

#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub rel: String,
    pub cursor_row: usize,
    pub cursor_col: usize,
    pub scroll_row: usize,
}

#[derive(Clone, Debug)]
pub enum Preview {
    Empty,
    Loading { rel: String },
    Note { rel: String, doc: Doc },
    Other { rel: String, size: Option<u64> },
    Error { rel: String, message: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum FinderKind {
    Grep(crate::vault::GrepHit),
    Note(String),
    Tag(String),
}

#[derive(Clone, Debug)]
pub struct FinderItem {
    pub kind: FinderKind,
    pub label: String,
    pub sub: String,
    pub label_idx: Vec<usize>,
    pub count: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct FinderState {
    pub grep: bool,
    pub searching: Option<Arc<()>>,
    pub error: Option<String>,
    pub query: String,
    pub selected: usize,
    pub scroll: usize,
    pub items: Vec<FinderItem>,
    pub total: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PickerAction {
    OpenNote {
        rel: String,
        heading: Option<String>,
    },
    GotoRow(usize),
    FollowLink(LinkTarget),
    OpenTag(String),
    External(String),
    Unresolved(String),
}

#[derive(Clone, Debug)]
pub struct PickerItem {
    pub label: String,
    pub sub: String,
    pub action: PickerAction,
}

#[derive(Clone, Debug)]
pub struct PickerState {
    pub title: String,
    pub items: Vec<PickerItem>,
    pub selected: usize,
    pub scroll: usize,
}

#[derive(Clone, Debug)]
pub struct HelpState {
    pub scroll: usize,
}

#[derive(Clone, Debug)]
pub enum Modal {
    Finder(FinderState),
    Picker(PickerState),
    Help(HelpState),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppOutcome {
    Copy(String),
    Edit(PathBuf),
    Suspend,
    OpenUrl(String),
}

pub struct AppInit {
    pub cfg: Config,
    pub theme: Theme,
    pub keymap: Keymap,
    pub vault: PathBuf,
    pub config_path: PathBuf,
    pub worker_tx: Sender<WorkerCmd>,
    pub worker_rx: Receiver<WorkerMsg>,
    pub protocol: Protocol,
    pub cell_px: Option<(f32, f32)>,
    pub initial_target: Option<String>,
    pub indexing_expected: bool,
}

pub struct App {
    pub(crate) progress: crate::render::Progress,
    pub(crate) visual: Option<crate::visual::Visual>,
    pub cfg: Config,
    pub theme: Theme,
    pub keymap: Keymap,
    pub vault: PathBuf,
    pub config_path: PathBuf,
    pub protocol: Protocol,
    pub cell_px: Option<(f32, f32)>,

    worker_tx: Sender<WorkerCmd>,
    worker_rx: Receiver<WorkerMsg>,
    pub generation: u64,
    pub index: Option<Arc<VaultIndex>>,
    pub indexing: Option<(usize, usize)>,
    initial_target: Option<String>,

    pub current_rel: Option<String>,
    pub preview: Preview,
    pub rendered: Option<RenderedDoc>,
    pub layout_width: Option<u16>,
    pub layout_dirty: bool,
    pub toggled_callouts: HashSet<usize>,
    pub props_collapsed: bool,
    pub cursor_row: usize,
    pub cursor_col: usize,
    pub scroll_row: usize,
    pending_anchor: Option<String>,
    pending_hit: Option<crate::vault::GrepHit>,
    pending_restore: Option<(Option<usize>, Option<usize>)>,

    pub modal: Option<Modal>,
    pub message: Option<Message>,
    pub recents: Vec<String>,
    history_back: Vec<HistoryEntry>,
    history_forward: Vec<HistoryEntry>,

    pub view_w: u16,
    pub view_h: u16,
    pub should_quit: bool,
    outcome: Option<AppOutcome>,
}

impl App {
    pub fn new(init: AppInit) -> App {
        let mut app = App {
            visual: None,
            cfg: init.cfg,
            theme: init.theme,
            keymap: init.keymap,
            vault: init.vault,
            config_path: init.config_path,
            protocol: init.protocol,
            cell_px: init.cell_px,
            worker_tx: init.worker_tx,
            worker_rx: init.worker_rx,
            generation: 0,
            index: None,
            indexing: None,
            initial_target: init.initial_target,
            current_rel: None,
            preview: Preview::Empty,
            rendered: None,
            layout_width: None,
            layout_dirty: true,
            toggled_callouts: HashSet::new(),
            props_collapsed: false,
            cursor_row: 0,
            cursor_col: 0,
            progress: Default::default(),
            scroll_row: 0,
            pending_anchor: None,
            pending_hit: None,
            pending_restore: None,
            modal: None,
            message: None,
            recents: Vec::new(),
            history_back: Vec::new(),
            history_forward: Vec::new(),
            view_w: 100,
            view_h: 30,
            should_quit: false,
            outcome: None,
        };
        if init.indexing_expected {
            app.start_index();
        }
        app
    }

    // ------------------------------------------------------------------
    // Layout geometry helpers
    // ------------------------------------------------------------------

    pub fn preview_content_width(&self) -> u16 {
        let available = self.view_w.saturating_sub(4).max(4);
        match self.cfg.ui.reading_width {
            0 => available,
            limit => available.min(limit),
        }
    }

    pub fn preview_view_height(&self) -> usize {
        self.view_h.saturating_sub(3).max(1) as usize
    }

    fn modal_page(&self) -> usize {
        crate::render::modal_page_rows(self.view_h)
    }

    pub fn set_view(&mut self, w: u16, h: u16) {
        if self.view_w != w || self.view_h != h {
            self.view_w = w;
            self.view_h = h;
            // Width or height changed: re-layout and re-clamp scrolling.
            self.layout_dirty = true;
        }
    }

    // ------------------------------------------------------------------
    // Worker plumbing
    // ------------------------------------------------------------------

    pub fn start_index(&mut self) {
        self.generation += 1;
        self.indexing = Some((0, 0));
        let _ = self.worker_tx.send(WorkerCmd::Index {
            vault: self.vault.clone(),
            ignore: self.cfg.general.ignore.clone(),
            generation: self.generation,
        });
    }

    fn send_load(&mut self, rel: String) {
        if let Some(index) = &self.index {
            let _ = self.worker_tx.send(WorkerCmd::Load {
                vault: self.vault.clone(),
                rel,
                index: index.clone(),
                max_embed_depth: self.cfg.general.max_embed_depth as usize,
                generation: self.generation,
            });
        }
    }

    /// Drain worker messages. Returns true when state changed.
    pub fn pump(&mut self) -> bool {
        let mut changed = false;
        loop {
            match self.worker_rx.try_recv() {
                Ok(msg) => {
                    if self.apply_worker_msg(msg) {
                        changed = true;
                    }
                }
                Err(_) => break,
            }
        }
        changed
    }

    fn apply_worker_msg(&mut self, msg: WorkerMsg) -> bool {
        match msg {
            WorkerMsg::Grepped { ticket, result } => {
                let Some(Modal::Finder(f)) = &mut self.modal else {
                    return false;
                };
                if !f
                    .searching
                    .as_ref()
                    .is_some_and(|t| ticket.ptr_eq(&Arc::downgrade(t)))
                {
                    return false;
                }
                f.searching = None;
                match result {
                    Err(e) => f.error = Some(e),
                    Ok(hits) => {
                        f.total = hits.len();
                        f.items = hits
                            .into_iter()
                            .map(|hit| FinderItem {
                                label: hit.snippet.clone(),
                                label_idx: hit.highlight.clone().collect(),
                                sub: hit.rel.clone(),
                                kind: FinderKind::Grep(hit),
                                count: None,
                            })
                            .collect();
                    }
                }
                true
            }
            WorkerMsg::IndexProgress {
                generation,
                done,
                total,
            } => {
                if generation != self.generation {
                    return false;
                }
                self.indexing = Some((done, total));
                true
            }
            WorkerMsg::Indexed { generation, result } => {
                if generation != self.generation {
                    return false;
                }
                self.indexing = None;
                match result {
                    Ok(index) => {
                        self.index = Some(index);
                        self.on_index_ready();
                        if matches!(self.modal, Some(Modal::Finder(_))) {
                            self.recompute_finder();
                        }
                        self.layout_dirty = true;
                        true
                    }
                    Err(e) => {
                        self.set_message(MessageKind::Error, format!("Could not index vault: {e}"));
                        if self.current_rel.is_none() {
                            self.preview = Preview::Empty;
                        }
                        true
                    }
                }
            }
            WorkerMsg::NoteLoaded {
                generation,
                rel,
                content,
            } => {
                if generation != self.generation {
                    return false;
                }
                if self.current_rel.as_deref() != Some(rel.as_str()) {
                    return false;
                }
                self.apply_loaded(rel, content);
                true
            }
        }
    }

    fn on_index_ready(&mut self) {
        let Some(index) = self.index.clone() else {
            return;
        };
        if let Some(cur) = self.current_rel.clone() {
            if index.file_entry(&cur).is_some() {
                // Refresh: reload while keeping position and fold state.
                if self.pending_restore.is_none() {
                    self.pending_restore = Some((Some(self.cursor_row), Some(self.scroll_row)));
                }
                self.preview = Preview::Loading { rel: cur.clone() };
                self.rendered = None;
                self.layout_dirty = true;
                self.send_load(cur);
                return;
            } else {
                self.set_message(MessageKind::Error, format!("File no longer exists: {cur}"));
                self.current_rel = None;
            }
        }
        // No current note: choose the initial target or a sensible first note.
        let mut missing_target = None;
        let target_rel = if let Some(t) = self.initial_target.take() {
            match self.resolve_target(&index, &t) {
                Some(rel) => Some(rel),
                None => {
                    missing_target = Some(t);
                    self.first_note(&index)
                }
            }
        } else {
            self.first_note(&index)
        };
        if let Some(t) = missing_target {
            self.set_message(MessageKind::Error, format!("Note not found: {t}"));
        }
        match target_rel {
            Some(rel) => self.open_rel(rel, None, true),
            None => {
                self.preview = Preview::Empty;
                self.rendered = None;
                self.layout_dirty = true;
            }
        }
    }

    pub fn resolve_target(&self, index: &VaultIndex, target: &str) -> Option<String> {
        let t = target.trim();
        if t.is_empty() {
            return None;
        }
        if let Some(norm) = crate::util::normalize_rel(t) {
            if index.file_entry(&norm).is_some() {
                return Some(norm);
            }
            let with_md = format!("{norm}.md");
            if let Some(f) = index.file_entry(&with_md) {
                return Some(f.rel.clone());
            }
        }
        if let Some(rel) = index.resolve_note(t, "") {
            return Some(rel);
        }
        index.resolve_file(t, "")
    }

    fn first_note(&self, index: &VaultIndex) -> Option<String> {
        if let Some(readme) = index
            .notes
            .keys()
            .find(|r| r.eq_ignore_ascii_case("readme.md"))
        {
            return Some(readme.clone());
        }
        // Prefer a note at the vault root (nicer first impression than an archive folder).
        if let Some(root_note) = index.notes.keys().find(|r| !r.contains('/')) {
            return Some(root_note.clone());
        }
        if let Some(first) = index.notes.keys().next() {
            return Some(first.clone());
        }
        // No markdown: open the first previewable file if any.
        index
            .files
            .iter()
            .find(|f| f.kind == FileKind::Image)
            .map(|f| f.rel.clone())
    }

    fn apply_loaded(&mut self, rel: String, content: LoadedContent) {
        match content {
            LoadedContent::Note(doc) => self.preview = Preview::Note { rel, doc },
            LoadedContent::Image(img) => {
                self.preview = Preview::Note {
                    rel,
                    doc: Doc::image_only(img),
                }
            }
            LoadedContent::Other { rel, size } => self.preview = Preview::Other { rel, size },
            LoadedContent::Error(message) => self.preview = Preview::Error { rel, message },
        }
        self.rendered = None;
        self.layout_dirty = true;
        self.layout_width = None;
    }

    // ------------------------------------------------------------------
    // Messages & outcomes
    // ------------------------------------------------------------------

    pub fn set_message(&mut self, kind: MessageKind, text: impl Into<String>) {
        let expires_at = if kind == MessageKind::Error {
            None
        } else {
            Some(Instant::now() + MESSAGE_TTL)
        };
        self.message = Some(Message {
            text: text.into(),
            kind,
            expires_at,
        });
    }

    pub fn take_outcome(&mut self) -> Option<AppOutcome> {
        self.outcome.take()
    }

    /// Expire transient messages. Returns true when state changed.
    pub fn tick(&mut self, now: Instant) -> bool {
        if let Some(msg) = &self.message {
            if let Some(t) = msg.expires_at {
                if now >= t {
                    self.message = None;
                    return true;
                }
            }
        }
        false
    }

    // ------------------------------------------------------------------
    // Layout
    // ------------------------------------------------------------------

    pub fn ensure_layout(&mut self) {
        let target_w = self.preview_content_width();
        let need =
            self.rendered.is_none() || self.layout_dirty || self.layout_width != Some(target_w);
        if !need {
            return;
        }
        self.visual = None;
        let rd_opt = {
            match &self.preview {
                Preview::Note { doc, .. } => {
                    let cfg = LayoutCfg {
                        width: target_w,
                        icons: self.cfg.ui.icons,
                        tab_width: self.cfg.ui.tab_width,
                        borders: self.cfg.ui.borders,
                        show_properties: self.cfg.ui.show_properties,
                        props_collapsed: self.props_collapsed,
                        expand_callouts: false,
                        toggled_callouts: &self.toggled_callouts,
                        images_enabled: self.protocol.is_image_capable(),
                        image_max_rows: self.cfg.ui.image_max_rows,
                        cell_px: self.cell_px,
                        theme: &self.theme,
                    };
                    Some(layout_doc(doc, &cfg))
                }
                _ => None,
            }
        };
        self.layout_width = Some(target_w);
        self.layout_dirty = false;
        let Some(rd) = rd_opt else {
            // Not a rendered note (loading, attachment, error, empty): keep pending
            // anchor/restore state so it is applied when the note finishes loading.
            self.rendered = None;
            return;
        };
        let n = rd.rows.len();
        let mut anchor_missing: Option<String> = None;
        if let Some(h) = self.pending_anchor.take() {
            let slug = slugify(&h);
            let row = rd
                .anchors
                .get(&slug)
                .copied()
                .or_else(|| rd.anchors.get(h.as_str()).copied());
            match row {
                Some(r) => {
                    self.cursor_row = r;
                    self.scroll_row = r;
                }
                None => anchor_missing = Some(h),
            }
        } else if let Some((c, s)) = self.pending_restore.take() {
            self.cursor_row = c.unwrap_or(0);
            self.scroll_row = s.unwrap_or(0);
        }
        if let Some(hit) = self.pending_hit.take() {
            use unicode_segmentation::UnicodeSegmentation;
            let locate = |needle: &str| {
                if needle.is_empty() {
                    return None;
                }
                rd.rows
                    .iter()
                    .enumerate()
                    .filter_map(|(i, row)| {
                        let text = row.text();
                        let pos = text.find(needle)?;
                        Some((i, text[..pos].graphemes(true).count()))
                    })
                    .nth(hit.occurrence)
            };
            let target = if let Some(key) = &hit.property {
                rd.rows
                    .iter()
                    .enumerate()
                    .take_while(|(_, r)| !r.is_blank())
                    .find_map(|(i, row)| {
                        let text = row.text();
                        let start = text.find(key)?;
                        let pos = text[start + key.len()..]
                            .find(&hit.needle)
                            .map_or(start, |p| start + key.len() + p);
                        Some((i, text[..pos].graphemes(true).count()))
                    })
                    .filter(|_| self.cfg.ui.show_properties)
            } else {
                locate(&hit.needle).or_else(|| {
                    let heading = hit.needle.trim_start_matches('#');
                    if heading.len() < hit.needle.len() && heading.starts_with(' ') {
                        locate(heading.trim_start())
                    } else {
                        None
                    }
                })
            };
            if let Some((row, col)) = target {
                self.cursor_row = row;
                self.cursor_col = col;
                self.scroll_row = row.saturating_sub(3);
            } else {
                self.set_message(
                    MessageKind::Info,
                    format!("Source line {}: match unavailable in preview", hit.line),
                );
            }
        }
        self.rendered = Some(rd);
        if n == 0 {
            self.cursor_row = 0;
            self.scroll_row = 0;
        } else {
            self.cursor_row = self.cursor_row.min(n - 1);
            self.scroll_row = self.scroll_row.min(self.cursor_row);
        }
        self.ensure_cursor_visible();
        if let Some(h) = anchor_missing {
            self.set_message(MessageKind::Error, format!("Heading not found: {h}"));
        }
    }

    pub fn ensure_cursor_visible(&mut self) {
        let Some(rd) = &self.rendered else { return };
        let view_h = self.preview_view_height();
        self.scroll_row = compute_scroll(&rd.rows, self.scroll_row, self.cursor_row, view_h);
    }

    // ------------------------------------------------------------------
    // Navigation
    // ------------------------------------------------------------------

    /// Open a note/file by vault-relative path. Pushes history when `push_history`.
    pub fn open_rel(&mut self, rel: String, heading: Option<String>, push_history: bool) {
        if self.index.is_none() {
            return;
        }
        if let Some(cur) = self.current_rel.clone() {
            if cur == rel {
                if let Some(h) = heading {
                    self.jump_anchor(&h);
                }
                return;
            }
            if push_history {
                self.history_back.push(HistoryEntry {
                    rel: cur,
                    cursor_row: self.cursor_row,
                    cursor_col: self.cursor_col,
                    scroll_row: self.scroll_row,
                });
                self.history_forward.clear();
            }
        }
        self.current_rel = Some(rel.clone());
        self.progress = Default::default();
        self.cursor_col = 0;
        self.recents.retain(|r| r != &rel);
        self.recents.insert(0, rel.clone());
        self.preview = Preview::Loading { rel: rel.clone() };
        self.rendered = None;
        self.layout_dirty = true;
        self.layout_width = None;
        self.toggled_callouts.clear();
        self.props_collapsed = false;
        self.cursor_row = 0;
        self.scroll_row = 0;
        self.pending_restore = None;
        self.pending_anchor = heading;
        self.pending_hit = None;
        self.send_load(rel);
    }

    fn open_history_entry(&mut self, entry: HistoryEntry) {
        let rel = entry.rel.clone();
        if self.current_rel.as_deref() == Some(rel.as_str()) {
            self.cursor_row = entry.cursor_row;
            self.cursor_col = entry.cursor_col;
            self.scroll_row = entry.scroll_row;
            self.ensure_cursor_visible();
            return;
        }
        self.current_rel = Some(rel.clone());
        self.progress = Default::default();
        self.recents.retain(|r| r != &rel);
        self.recents.insert(0, rel.clone());
        self.preview = Preview::Loading { rel: rel.clone() };
        self.rendered = None;
        self.layout_dirty = true;
        self.layout_width = None;
        self.cursor_row = entry.cursor_row;
        self.cursor_col = entry.cursor_col;
        self.scroll_row = entry.scroll_row;
        self.pending_anchor = None;
        self.pending_hit = None;
        self.pending_restore = Some((Some(entry.cursor_row), Some(entry.scroll_row)));
        self.send_load(rel);
    }

    fn history_nav(&mut self, back: bool) {
        let entry = if back {
            self.history_back.pop()
        } else {
            self.history_forward.pop()
        };
        let Some(entry) = entry else { return };
        if let Some(cur) = self.current_rel.clone() {
            let snap = HistoryEntry {
                rel: cur,
                cursor_row: self.cursor_row,
                cursor_col: self.cursor_col,
                scroll_row: self.scroll_row,
            };
            if back {
                self.history_forward.push(snap);
            } else {
                self.history_back.push(snap);
            }
        }
        self.open_history_entry(entry);
    }

    pub fn jump_anchor(&mut self, heading: &str) {
        if heading.trim().is_empty() {
            self.cursor_row = 0;
            self.scroll_row = 0;
            return;
        }
        self.ensure_layout();
        let slug = slugify(heading);
        let row = self.rendered.as_ref().and_then(|rd| {
            rd.anchors
                .get(&slug)
                .copied()
                .or_else(|| rd.anchors.get(heading).copied())
        });
        match row {
            Some(r) => {
                self.cursor_row = r;
                self.ensure_cursor_visible();
            }
            None => self.set_message(MessageKind::Error, format!("Heading not found: {heading}")),
        }
    }

    fn follow_link(&mut self, target: LinkTarget) {
        match target {
            LinkTarget::Note {
                target,
                resolved: Some(rel),
                heading,
            } => {
                self.open_rel(rel, heading, true);
                let _ = target;
            }
            LinkTarget::Note {
                target,
                resolved: None,
                ..
            } => {
                self.set_message(MessageKind::Error, format!("Unresolved link: {target}"));
            }
            LinkTarget::Anchor { heading } => {
                if heading.trim().is_empty() {
                    self.cursor_row = 0;
                    self.scroll_row = 0;
                } else {
                    self.jump_anchor(&heading);
                }
            }
            LinkTarget::External(url) => {
                self.set_message(MessageKind::Info, format!("Opening {url}"));
                self.outcome = Some(AppOutcome::OpenUrl(url));
            }
            LinkTarget::Tag(tag) => self.open_tag_picker(&tag),
            LinkTarget::File {
                target,
                resolved: Some(rel),
            } => {
                self.open_rel(rel, None, true);
                let _ = target;
            }
            LinkTarget::File {
                target,
                resolved: None,
            } => {
                self.set_message(MessageKind::Error, format!("Unresolved file: {target}"));
            }
        }
    }

    // ------------------------------------------------------------------
    // Picker helpers
    // ------------------------------------------------------------------

    fn open_picker(&mut self, title: impl Into<String>, items: Vec<PickerItem>) {
        self.modal = Some(Modal::Picker(PickerState {
            title: title.into(),
            items,
            selected: 0,
            scroll: 0,
        }));
    }

    fn open_tag_picker(&mut self, tag: &str) {
        let Some(index) = self.index.clone() else {
            return;
        };
        let notes = index.notes_with_tag(tag).to_vec();
        if notes.is_empty() {
            self.set_message(
                MessageKind::Info,
                format!("No notes tagged #{}", tag.trim_start_matches('#')),
            );
            return;
        }
        let items: Vec<PickerItem> = notes
            .iter()
            .map(|rel| PickerItem {
                label: index.title_for(rel),
                sub: parent_rel(rel).unwrap_or("").to_string(),
                action: PickerAction::OpenNote {
                    rel: rel.clone(),
                    heading: None,
                },
            })
            .collect();
        self.open_picker(format!("Tag #{}", tag.trim_start_matches('#')), items);
    }

    fn open_backlinks(&mut self) {
        let (Some(index), Some(rel)) = (self.index.clone(), self.current_rel.clone()) else {
            self.set_message(MessageKind::Info, "No note open");
            return;
        };
        let backlinks = index.backlinks_of(&rel).to_vec();
        if backlinks.is_empty() {
            self.set_message(MessageKind::Info, "No backlinks to this note");
            return;
        }
        let items: Vec<PickerItem> = backlinks
            .iter()
            .map(|b| PickerItem {
                label: index.title_for(&b.from),
                sub: format!(
                    "L{} · {}",
                    b.line,
                    truncate_cells(&b.snippet, 60, self.ascii())
                ),
                action: PickerAction::OpenNote {
                    rel: b.from.clone(),
                    heading: None,
                },
            })
            .collect();
        let title = format!("Backlinks · {}", index.title_for(&rel));
        self.open_picker(title, items);
    }

    fn open_outline(&mut self) {
        if self.current_rel.is_none() {
            self.set_message(MessageKind::Info, "No note open");
            return;
        }
        self.ensure_layout();
        let Some(rd) = &self.rendered else {
            self.set_message(MessageKind::Info, "No headings in this note");
            return;
        };
        if rd.outline.is_empty() {
            self.set_message(MessageKind::Info, "No headings in this note");
            return;
        }
        let items: Vec<PickerItem> = rd
            .outline
            .iter()
            .map(|h| PickerItem {
                label: format!(
                    "{}{}",
                    "  ".repeat(h.level.saturating_sub(1) as usize),
                    h.text
                ),
                sub: String::new(),
                action: PickerAction::GotoRow(h.row),
            })
            .collect();
        let title = match &self.current_rel {
            Some(rel) => format!(
                "Outline · {}",
                self.index
                    .as_ref()
                    .map(|i| i.title_for(rel))
                    .unwrap_or_default()
            ),
            None => "Outline".into(),
        };
        self.open_picker(title, items);
    }

    fn open_links(&mut self) {
        let (Some(index), Some(rel)) = (self.index.clone(), self.current_rel.clone()) else {
            self.set_message(MessageKind::Info, "No note open");
            return;
        };
        let Some(meta) = index.note_meta(&rel) else {
            self.set_message(MessageKind::Info, "No outgoing links");
            return;
        };
        if meta.links.is_empty() {
            self.set_message(MessageKind::Info, "No outgoing links in this note");
            return;
        }
        let mut items = Vec::new();
        for link in &meta.links {
            let dest = match &link.heading {
                Some(h) => format!("{}#{}", link.dest, h),
                None => link.dest.clone(),
            };
            let (sub, action) = match resolve_out_link(&index, link, &rel) {
                ResolvedOutLink::Note {
                    rel: target,
                    heading,
                } => (
                    index.title_for(&target),
                    PickerAction::OpenNote {
                        rel: target,
                        heading,
                    },
                ),
                ResolvedOutLink::File { rel: target } => (
                    index.title_for(&target),
                    PickerAction::OpenNote {
                        rel: target,
                        heading: None,
                    },
                ),
                ResolvedOutLink::External(url) => (url.clone(), PickerAction::External(url)),
                ResolvedOutLink::Unresolved { target, .. } => {
                    ("unresolved".to_string(), PickerAction::Unresolved(target))
                }
            };
            let label = if link.wiki {
                format!("[[{}]]", dest)
            } else {
                dest
            };
            items.push(PickerItem { label, sub, action });
        }
        self.open_picker(format!("Outgoing links · {}", index.title_for(&rel)), items);
    }

    fn open_row_links(&mut self, indices: Vec<usize>) {
        let Some(rd) = &self.rendered else { return };
        let items: Vec<PickerItem> = indices
            .iter()
            .filter_map(|&i| rd.links.get(i).cloned())
            .map(|target| {
                let (label, sub) = match &target {
                    LinkTarget::Note {
                        target,
                        resolved,
                        heading,
                    } => {
                        let mut l = target.clone();
                        if let Some(h) = heading {
                            l.push_str(&format!("#{h}"));
                        }
                        (
                            l,
                            if resolved.is_some() {
                                String::new()
                            } else {
                                "unresolved".into()
                            },
                        )
                    }
                    LinkTarget::Anchor { heading } => (format!("→ {heading}"), "this note".into()),
                    LinkTarget::External(url) => (url.clone(), "external".into()),
                    LinkTarget::Tag(tag) => (format!("#{tag}"), "tag".into()),
                    LinkTarget::File { target, resolved } => (
                        target.clone(),
                        if resolved.is_some() {
                            String::new()
                        } else {
                            "unresolved".into()
                        },
                    ),
                };
                PickerItem {
                    label,
                    sub,
                    action: PickerAction::FollowLink(target),
                }
            })
            .collect();
        if items.is_empty() {
            return;
        }
        self.open_picker("Links on this line", items);
    }

    fn execute_picker_action(&mut self, action: PickerAction) {
        match action {
            PickerAction::OpenNote { rel, heading } => self.open_rel(rel, heading, true),
            PickerAction::GotoRow(row) => {
                self.ensure_layout();
                let n = self.rendered.as_ref().map(|r| r.rows.len()).unwrap_or(0);
                if n > 0 {
                    self.cursor_row = row.min(n - 1);
                    self.ensure_cursor_visible();
                }
            }
            PickerAction::FollowLink(target) => self.follow_link(target),
            PickerAction::OpenTag(tag) => self.open_tag_picker(&tag),
            PickerAction::External(url) => {
                self.set_message(MessageKind::Info, format!("Opening {url}"));
                self.outcome = Some(AppOutcome::OpenUrl(url));
            }
            PickerAction::Unresolved(target) => {
                self.set_message(MessageKind::Error, format!("Unresolved link: {target}"));
            }
        }
    }

    // ------------------------------------------------------------------
    // Finder
    // ------------------------------------------------------------------

    fn open_finder(&mut self, grep: bool) {
        let state = FinderState {
            grep,
            searching: None,
            error: None,
            query: String::new(),
            selected: 0,
            scroll: 0,
            items: Vec::new(),
            total: 0,
        };
        self.modal = Some(Modal::Finder(state));
        self.recompute_finder();
    }

    fn recompute_finder(&mut self) {
        let Some(Modal::Finder(f)) = &mut self.modal else {
            return;
        };
        let query = f.query.clone();
        if f.grep {
            f.items.clear();
            f.selected = 0;
            f.scroll = 0;
            f.total = 0;
            f.error = None;
            // Replacing the only strong reference cancels the previous scan.
            f.searching = None;
            if query.is_empty() {
                return;
            }
            let Some(index) = self.index.clone() else {
                f.error = Some("Waiting for vault index".into());
                return;
            };
            let ticket = Arc::new(());
            if self
                .worker_tx
                .send(WorkerCmd::Grep {
                    index,
                    query,
                    properties: self.cfg.general.grep_properties,
                    ticket: Arc::downgrade(&ticket),
                })
                .is_ok()
            {
                f.searching = Some(ticket);
            } else {
                f.error = Some("Search worker unavailable".into());
            }
            return;
        }
        let (items, total) = self.compute_finder_items(&query);
        if let Some(Modal::Finder(f)) = &mut self.modal {
            f.items = items;
            f.total = total;
            f.selected = 0;
            f.scroll = 0;
        }
    }

    fn compute_finder_items(&self, query: &str) -> (Vec<FinderItem>, usize) {
        let Some(index) = &self.index else {
            return (Vec::new(), 0);
        };
        const CAP: usize = 300;
        if let Some(tag_query) = query.strip_prefix('#') {
            let q = tag_query.trim().to_lowercase();
            let matcher = SkimMatcherV2::default();
            let mut scored: Vec<(i64, FinderItem)> = Vec::new();
            for (tag, notes) in &index.tags {
                let (score, label_idx) = if q.is_empty() {
                    (0, Vec::new())
                } else {
                    match matcher.fuzzy_indices(tag, &q) {
                        Some((s, idx)) => (s, idx.into_iter().map(|i| i + 1).collect()),
                        None => continue,
                    }
                };
                let bonus = if q.is_empty() {
                    0
                } else if tag == &q {
                    1000
                } else if tag.starts_with(&q) {
                    300
                } else {
                    0
                };
                scored.push((
                    score + bonus,
                    FinderItem {
                        kind: FinderKind::Tag(tag.clone()),
                        label: format!("#{}", tag),
                        sub: String::new(),
                        label_idx,
                        count: Some(notes.len()),
                    },
                ));
            }
            let total = scored.len();
            scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.label.cmp(&b.1.label)));
            return (
                scored.into_iter().take(CAP).map(|(_, i)| i).collect(),
                total,
            );
        }

        let matcher = SkimMatcherV2::default();
        let q = query.trim();
        if q.is_empty() {
            let mut ordered: Vec<String> = Vec::new();
            for r in &self.recents {
                if index.notes.contains_key(r) && !ordered.contains(r) {
                    ordered.push(r.clone());
                }
            }
            let mut rest: Vec<&String> = index
                .notes
                .keys()
                .filter(|r| !ordered.contains(r))
                .collect();
            rest.sort_by(|a, b| {
                index
                    .title_for(a)
                    .to_lowercase()
                    .cmp(&index.title_for(b).to_lowercase())
                    .then(a.cmp(b))
            });
            ordered.extend(rest.into_iter().cloned());
            let total = ordered.len();
            let items = ordered
                .into_iter()
                .take(CAP)
                .map(|rel| {
                    let meta = index.note_meta(&rel);
                    FinderItem {
                        kind: FinderKind::Note(rel.clone()),
                        label: index.title_for(&rel),
                        sub: parent_rel(&rel).unwrap_or("").to_string(),
                        label_idx: Vec::new(),
                        count: meta.map(|m| m.links.len()),
                    }
                })
                .collect();
            return (items, total);
        }
        let ql = q.to_lowercase();
        let mut scored: Vec<(i64, FinderItem)> = Vec::new();
        for (rel, meta) in &index.notes {
            let title = meta.title.clone();
            let rel_disp = rel.strip_suffix(".md").unwrap_or(rel).to_string();
            let hay = format!("{} {}", title, rel_disp);
            let Some((score, idx)) = matcher.fuzzy_indices(&hay, q) else {
                continue;
            };
            let title_chars = title.chars().count();
            let label_idx: Vec<usize> = idx.into_iter().filter(|&i| i < title_chars).collect();
            let tl = title.to_lowercase();
            let bonus = if tl == ql {
                1000
            } else if tl.starts_with(&ql) {
                300
            } else if tl.contains(&ql) {
                120
            } else if rel_disp.to_lowercase().starts_with(&ql) {
                80
            } else {
                0
            };
            scored.push((
                score + bonus,
                FinderItem {
                    kind: FinderKind::Note(rel.clone()),
                    label: title,
                    sub: parent_rel(rel).unwrap_or("").to_string(),
                    label_idx,
                    count: None,
                },
            ));
        }
        let total = scored.len();
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then(a.1.label.to_lowercase().cmp(&b.1.label.to_lowercase()))
                .then(a.1.label.cmp(&b.1.label))
        });
        (
            scored.into_iter().take(CAP).map(|(_, i)| i).collect(),
            total,
        )
    }

    fn confirm_finder_item(&mut self, item: FinderItem) {
        match item.kind {
            FinderKind::Grep(hit) => {
                self.modal = None;
                self.open_rel(hit.rel.clone(), None, true);
                if hit.property.is_some() {
                    self.props_collapsed = false;
                }
                self.pending_hit = Some(hit);
                self.layout_dirty = true;
            }
            FinderKind::Note(rel) => {
                self.modal = None;
                self.open_rel(rel, None, true);
            }
            FinderKind::Tag(tag) => {
                self.modal = None;
                self.open_tag_picker(&tag);
            }
        }
    }

    // ------------------------------------------------------------------
    // Edit / refresh
    // ------------------------------------------------------------------

    fn request_edit(&mut self) {
        let rel_opt = self.current_rel.clone();
        let Some(rel) = rel_opt else {
            self.set_message(MessageKind::Info, "No file open to edit");
            return;
        };
        let abs = self.vault.join(&rel);
        if !abs.exists() {
            self.set_message(MessageKind::Error, format!("File not found: {}", rel));
            return;
        }
        self.outcome = Some(AppOutcome::Edit(abs));
    }

    /// Called by the terminal loop after the editor exited. Reloads vault and note.
    pub fn after_editor(&mut self, result: Result<std::process::ExitStatus, String>) {
        match result {
            Ok(st) if st.success() => {
                self.set_message(MessageKind::Success, "Reloaded after editing")
            }
            Ok(st) => self.set_message(MessageKind::Error, format!("Editor exited with {}", st)),
            Err(e) => self.set_message(MessageKind::Error, format!("Could not run editor: {e}")),
        }
        if self.current_rel.is_some() {
            self.pending_restore = Some((Some(self.cursor_row), Some(self.scroll_row)));
        }
        self.layout_dirty = true;
        self.start_index();
    }

    /// Called after resuming from Ctrl+Z suspend.
    pub fn on_resume(&mut self) {
        self.layout_dirty = true;
    }

    fn refresh(&mut self) {
        self.set_message(MessageKind::Info, "Re-indexing vault…");
        self.layout_dirty = true;
        self.start_index();
    }

    fn ascii(&self) -> bool {
        self.cfg.ui.icons == crate::config::Icons::Ascii
    }

    // ------------------------------------------------------------------
    // Key handling
    // ------------------------------------------------------------------

    pub fn handle_paste(&mut self, text: &str) -> bool {
        let Some(Modal::Finder(f)) = &mut self.modal else {
            return false;
        };
        let sanitized: String = text
            .chars()
            .map(|c| {
                if c == '\n' || c == '\r' || c == '\t' {
                    ' '
                } else {
                    c
                }
            })
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        for c in sanitized.chars() {
            f.query.push(c);
        }
        self.recompute_finder();
        true
    }

    pub fn handle_key(&mut self, ev: KeyEvent, now: Instant) -> bool {
        if ev.kind != KeyEventKind::Press && ev.kind != KeyEventKind::Repeat {
            return false;
        }
        let Some(chord) = chord_from_event(&ev) else {
            return false;
        };
        // Modal overlays trap all keys.
        if let Some(modal) = self.modal.take() {
            let keep = self.handle_modal_key(&ev, chord, modal, now);
            if self.modal.is_none() {
                self.modal = keep;
            }
            return true;
        }
        self.handle_base_key(&ev, chord, now)
    }

    fn handle_base_key(&mut self, ev: &KeyEvent, chord: KeyChord, _now: Instant) -> bool {
        let action = self.keymap.action_for(&chord);
        if let Some(mut visual) = self.visual.take() {
            match action {
                Some(Action::Cancel | Action::Quit) => return true,
                Some(Action::Visual | Action::VisualLine) => {
                    let line = action == Some(Action::VisualLine);
                    if line != visual.line {
                        visual.line = line;
                        self.visual = Some(visual);
                    }
                    return true;
                }
                Some(Action::Yank) => {
                    if let Some(rd) = &self.rendered {
                        let text = visual.copy(rd, self.cursor_row);
                        (self.cursor_row, self.cursor_col) = visual
                            .anchor
                            .min((self.cursor_row, visual.col(rd, self.cursor_row)));
                        self.ensure_cursor_visible();
                        self.outcome = Some(AppOutcome::Copy(text));
                    }
                    return true;
                }
                Some(Action::Help) => self.modal = Some(Modal::Help(HelpState { scroll: 0 })),
                Some(Action::Suspend) => self.outcome = Some(AppOutcome::Suspend),
                Some(
                    a @ (Action::Up
                    | Action::Down
                    | Action::PageUp
                    | Action::PageDown
                    | Action::Top
                    | Action::WordBack
                    | Action::WordEnd
                    | Action::LineStart
                    | Action::LineEnd
                    | Action::ParagraphPrev
                    | Action::ParagraphNext
                    | Action::Bottom),
                ) => {
                    self.handle_preview_action(a);
                    visual.col = self.cursor_col;
                }
                _ => {
                    if let Some(rd) = &self.rendered {
                        visual.motion(rd, &mut self.cursor_row, chord, action);
                        self.ensure_cursor_visible();
                    }
                }
            }
            self.cursor_col = visual.col;
            self.visual = Some(visual);
            return true;
        }
        if matches!(
            action,
            Some(Action::Visual | Action::VisualLine | Action::Yank)
        ) {
            self.ensure_layout();
            let Some(rd) = &self.rendered else {
                return false;
            };
            if rd.rows.is_empty() {
                return false;
            }
            self.message = None;
            if action == Some(Action::Yank) {
                if let Some(block) = rd.code_at(self.cursor_row) {
                    self.outcome = Some(AppOutcome::Copy(block.source.clone()));
                } else {
                    self.set_message(MessageKind::Info, "Select text or move onto a code block");
                }
            } else {
                self.cursor_col = crate::visual::clamp_col(rd, self.cursor_row, self.cursor_col);
                self.visual = Some(crate::visual::Visual::new(
                    self.cursor_row,
                    self.cursor_col,
                    action == Some(Action::VisualLine),
                ));
            }
            return true;
        }
        match action {
            Some(Action::Quit) => {
                self.should_quit = true;
                true
            }
            Some(Action::Cancel) => {
                // Esc never quits at the root: it dismisses messages, otherwise does nothing.
                if self.message.is_some() {
                    self.message = None;
                    true
                } else {
                    false
                }
            }
            Some(Action::Help) => {
                self.modal = Some(Modal::Help(HelpState { scroll: 0 }));
                true
            }
            Some(a @ (Action::Find | Action::Grep)) => {
                self.open_finder(a == Action::Grep);
                true
            }
            Some(Action::Edit) => {
                self.request_edit();
                true
            }
            Some(Action::Backlinks) => {
                self.open_backlinks();
                true
            }
            Some(Action::Outline) => {
                self.open_outline();
                true
            }
            Some(Action::Links) => {
                self.open_links();
                true
            }
            Some(Action::Back) => {
                self.history_nav(true);
                true
            }
            Some(Action::Forward) => {
                self.history_nav(false);
                true
            }
            Some(Action::Refresh) => {
                self.refresh();
                true
            }
            Some(Action::Suspend) => {
                self.outcome = Some(AppOutcome::Suspend);
                true
            }
            Some(Action::ToggleProperties) => {
                if !self.cfg.ui.show_properties {
                    self.set_message(
                        MessageKind::Info,
                        "Properties box is disabled in config (ui.show_properties)",
                    );
                } else {
                    self.props_collapsed = !self.props_collapsed;
                    self.layout_dirty = true;
                }
                true
            }
            Some(a) => self.handle_preview_action(a),
            None => {
                let _ = ev;
                false
            }
        }
    }

    fn handle_preview_action(&mut self, action: Action) -> bool {
        self.ensure_layout();
        let Some(rd) = &self.rendered else {
            return false;
        };
        let n = rd.rows.len();
        if n == 0 {
            return false;
        }
        let page = self.preview_view_height().saturating_sub(1).max(1);
        let cur = self.cursor_row.min(n - 1);
        let row_h = |i: usize| rd.rows[i].height.max(1) as usize;
        match action {
            Action::ParagraphPrev | Action::ParagraphNext => {
                let starts_paragraph =
                    |&i: &usize| !rd.rows[i].is_blank() && (i == 0 || rd.rows[i - 1].is_blank());
                let target = if action == Action::ParagraphPrev {
                    (0..cur).rev().find(starts_paragraph)
                } else {
                    (cur + 1..n).find(starts_paragraph)
                };
                if let Some(row) = target {
                    self.cursor_row = row;
                    self.cursor_col = 0;
                    self.ensure_cursor_visible();
                }
                true
            }
            Action::LineStart | Action::LineEnd => {
                self.cursor_col = if action == Action::LineStart {
                    0
                } else {
                    crate::visual::clamp_col(rd, cur, usize::MAX)
                };
                true
            }
            Action::WordBack | Action::WordEnd => {
                use crate::visual::{clamp_col, word_target, WordMotion};
                let motion = if action == Action::WordBack {
                    WordMotion::Back
                } else {
                    WordMotion::End
                };
                (self.cursor_row, self.cursor_col) =
                    word_target(rd, cur, clamp_col(rd, cur, self.cursor_col), motion);
                self.ensure_cursor_visible();
                true
            }
            Action::Left | Action::Right => {
                self.cursor_col = crate::visual::horizontal(rd, cur, self.cursor_col, action);
                true
            }
            Action::Up => {
                self.cursor_row = cur.saturating_sub(1);
                self.ensure_cursor_visible();
                true
            }
            Action::Down => {
                self.cursor_row = (cur + 1).min(n - 1);
                self.ensure_cursor_visible();
                true
            }
            Action::PageUp => {
                let mut c = cur;
                let mut acc = 0usize;
                while c > 0 && acc < page {
                    c -= 1;
                    acc += row_h(c);
                }
                self.cursor_row = c;
                self.ensure_cursor_visible();
                true
            }
            Action::PageDown => {
                let mut c = cur;
                let mut acc = 0usize;
                while c + 1 < n && acc < page {
                    acc += row_h(c);
                    c += 1;
                }
                self.cursor_row = c;
                self.ensure_cursor_visible();
                true
            }
            Action::Top => {
                self.cursor_row = 0;
                self.scroll_row = 0;
                true
            }
            Action::Bottom => {
                self.cursor_row = n - 1;
                self.ensure_cursor_visible();
                true
            }
            Action::Activate => self.activate_in_preview(),
            _ => false,
        }
    }

    fn activate_in_preview(&mut self) -> bool {
        self.ensure_layout();
        let Some(rd) = &self.rendered else {
            return false;
        };
        let Some(row) = rd.rows.get(self.cursor_row) else {
            return false;
        };
        // Toggles first (callout headers, properties box top border).
        if let Some(tid) = row.toggle {
            let info = rd.toggles.get(tid).copied();
            if let Some(info) = info {
                match info.kind {
                    ToggleKind::Callout(ordinal) => {
                        if !self.toggled_callouts.remove(&ordinal) {
                            self.toggled_callouts.insert(ordinal);
                        }
                        self.layout_dirty = true;
                        return true;
                    }
                    ToggleKind::Properties => {
                        self.props_collapsed = !self.props_collapsed;
                        self.layout_dirty = true;
                        return true;
                    }
                }
            }
        }
        let links = row.link_indices();
        match links.len() {
            0 => false,
            1 => {
                let target = rd.links.get(links[0]).cloned();
                if let Some(t) = target {
                    self.follow_link(t);
                    true
                } else {
                    false
                }
            }
            _ => {
                self.open_row_links(links);
                true
            }
        }
    }

    fn handle_modal_key(
        &mut self,
        ev: &KeyEvent,
        chord: KeyChord,
        modal: Modal,
        _now: Instant,
    ) -> Option<Modal> {
        match modal {
            Modal::Finder(f) => self.handle_finder_key(ev, chord, f),
            Modal::Picker(p) => self.handle_picker_key(chord, p),
            Modal::Help(h) => self.handle_help_key(chord, h),
        }
    }

    fn handle_finder_key(
        &mut self,
        ev: &KeyEvent,
        chord: KeyChord,
        mut f: FinderState,
    ) -> Option<Modal> {
        let ctrl = chord.ctrl;
        let alt = chord.alt;
        if chord.code == ChordCode::Esc || (ctrl && chord.code == ChordCode::Char('c')) {
            return None;
        }
        let n = f.items.len();
        let page = self.modal_page();
        let mut query_changed = false;
        match chord.code {
            ChordCode::Enter => {
                if let Some(item) = f.items.get(f.selected).cloned() {
                    self.confirm_finder_item(item);
                    return None;
                }
                return Some(Modal::Finder(f));
            }
            ChordCode::Up => {
                if n > 0 {
                    f.selected = f.selected.saturating_sub(1);
                }
            }
            ChordCode::Down => {
                if n > 0 {
                    f.selected = (f.selected + 1).min(n - 1);
                }
            }
            ChordCode::Char('k') | ChordCode::Char('p') if ctrl => {
                if n > 0 {
                    f.selected = f.selected.saturating_sub(1);
                }
            }
            ChordCode::Char('j') | ChordCode::Char('n') if ctrl => {
                if n > 0 {
                    f.selected = (f.selected + 1).min(n - 1);
                }
            }
            ChordCode::PageUp => {
                if n > 0 {
                    f.selected = f.selected.saturating_sub(page);
                }
            }
            ChordCode::PageDown => {
                if n > 0 {
                    f.selected = (f.selected + page).min(n - 1);
                }
            }
            ChordCode::Char('u') if ctrl => {
                if !f.query.is_empty() {
                    f.query.clear();
                    query_changed = true;
                }
            }
            ChordCode::Backspace => {
                if f.query.pop().is_some() {
                    query_changed = true;
                }
            }
            ChordCode::Char(c) if !ctrl && !alt => {
                // Printable characters belong to the query.
                if !c.is_control() {
                    f.query.push(c);
                    query_changed = true;
                }
            }
            _ => {
                let _ = ev;
            }
        }
        if n > 0 && !query_changed {
            if f.selected < f.scroll {
                f.scroll = f.selected;
            } else if f.selected >= f.scroll + page {
                f.scroll = f.selected + 1 - page;
            }
        }
        if query_changed {
            self.modal = Some(Modal::Finder(f));
            self.recompute_finder();
            return self.modal.take();
        }
        Some(Modal::Finder(f))
    }

    fn handle_picker_key(&mut self, chord: KeyChord, mut p: PickerState) -> Option<Modal> {
        if chord.ctrl && chord.code == ChordCode::Char('c') {
            return None;
        }
        let action = self.keymap.action_for(&chord);
        let n = p.items.len();
        let page = self.modal_page();
        match action {
            Some(Action::Cancel) | Some(Action::Quit) => None,
            Some(Action::Up) => {
                if n > 0 {
                    p.selected = p.selected.saturating_sub(1);
                }
                Some(self.adjust_picker_scroll(p, page))
            }
            Some(Action::Down) => {
                if n > 0 {
                    p.selected = (p.selected + 1).min(n - 1);
                }
                Some(self.adjust_picker_scroll(p, page))
            }
            Some(Action::PageUp) => {
                if n > 0 {
                    p.selected = p.selected.saturating_sub(page);
                }
                Some(self.adjust_picker_scroll(p, page))
            }
            Some(Action::PageDown) => {
                if n > 0 {
                    p.selected = (p.selected + page).min(n - 1);
                }
                Some(self.adjust_picker_scroll(p, page))
            }
            Some(Action::Top) => {
                p.selected = 0;
                Some(self.adjust_picker_scroll(p, page))
            }
            Some(Action::Bottom) => {
                if n > 0 {
                    p.selected = n - 1;
                }
                Some(self.adjust_picker_scroll(p, page))
            }
            Some(Action::Activate) => {
                if let Some(item) = p.items.get(p.selected).cloned() {
                    self.execute_picker_action(item.action);
                }
                None
            }
            _ => Some(Modal::Picker(p)),
        }
    }

    fn adjust_picker_scroll(&self, mut p: PickerState, page: usize) -> Modal {
        if p.selected < p.scroll {
            p.scroll = p.selected;
        } else if p.selected >= p.scroll + page {
            p.scroll = p.selected + 1 - page;
        }
        let max_scroll = p.items.len().saturating_sub(page);
        p.scroll = p.scroll.min(max_scroll);
        Modal::Picker(p)
    }

    fn handle_help_key(&mut self, chord: KeyChord, mut h: HelpState) -> Option<Modal> {
        if chord.ctrl && chord.code == ChordCode::Char('c') {
            return None;
        }
        let action = self.keymap.action_for(&chord);
        let page = self.modal_page();
        match action {
            Some(Action::Cancel) | Some(Action::Help) | Some(Action::Quit) => None,
            Some(Action::Up) => {
                h.scroll = h.scroll.saturating_sub(1);
                Some(Modal::Help(h))
            }
            Some(Action::Down) => {
                h.scroll = h.scroll.saturating_add(1);
                Some(Modal::Help(h))
            }
            Some(Action::PageUp) => {
                h.scroll = h.scroll.saturating_sub(page);
                Some(Modal::Help(h))
            }
            Some(Action::PageDown) => {
                h.scroll = h.scroll.saturating_add(page);
                Some(Modal::Help(h))
            }
            Some(Action::Top) => {
                h.scroll = 0;
                Some(Modal::Help(h))
            }
            Some(Action::Bottom) => {
                h.scroll = usize::MAX / 4;
                Some(Modal::Help(h))
            }
            _ => Some(Modal::Help(h)),
        }
    }
}

/// Compute the top row index so that `cursor` stays in view with a small margin.
pub fn compute_scroll(rows: &[RRow], start: usize, cursor: usize, view_h: usize) -> usize {
    let view_h = view_h.max(1);
    let n = rows.len();
    if n == 0 {
        return 0;
    }
    let cursor = cursor.min(n - 1);
    let mut s = start.min(cursor);
    let h = |i: usize| rows[i].height.max(1) as usize;
    let slice_h = |from: usize, to: usize| -> usize {
        rows[from..to]
            .iter()
            .map(|r| r.height.max(1) as usize)
            .sum()
    };
    let ch = h(cursor);
    while s < cursor && slice_h(s, cursor) + ch > view_h {
        s += 1;
    }
    let margin = 3.min(view_h.saturating_sub(1) / 3);
    if ch + 2 * margin <= view_h {
        while s > 0 && slice_h(s, cursor) < margin && slice_h(s - 1, cursor) + ch <= view_h {
            s -= 1;
        }
    }
    s
}
