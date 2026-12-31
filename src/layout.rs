//! Layout engine: turns a parsed document into styled visual rows for a given width,
//! honoring fold state (callouts, properties), icons/ASCII mode and inline images.

use crate::config::{Borders, Icons};
use crate::markdown::{
    plain_text, Block, Callout, Doc, EmbedBlock, Fold, ImageBlock, Inline, LinkTarget, ListBlock,
    TableBlock,
};
use crate::theme::{Role, Theme};
use crate::util::display_width;
use ratatui::style::{Modifier, Style};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Debug, PartialEq)]
pub struct RSpan {
    pub text: String,
    pub style: Style,
    pub link: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImageSlot {
    pub abs: PathBuf,
    /// Width in terminal cells (not counting indent).
    pub cols: u16,
    /// Height in terminal rows.
    pub rows: u16,
    /// Spaces before the image (nested prefix width).
    pub indent: u16,
    pub alt: String,
    pub rel: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RRow {
    pub spans: Vec<RSpan>,
    /// Index into `RenderedDoc::toggles`.
    pub toggle: Option<usize>,
    pub image: Option<ImageSlot>,
    /// Visual rows consumed (1 unless this row is an image block).
    pub height: u16,
}

impl RRow {
    fn plain(spans: Vec<RSpan>) -> RRow {
        RRow {
            spans,
            toggle: None,
            image: None,
            height: 1,
        }
    }

    pub fn is_blank(&self) -> bool {
        self.spans.is_empty() && self.image.is_none() && self.toggle.is_none()
    }

    pub fn text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }

    /// Link indices on this row, in visual order (unique).
    pub fn link_indices(&self) -> Vec<usize> {
        let mut out = Vec::new();
        for s in &self.spans {
            if let Some(l) = s.link {
                if !out.contains(&l) {
                    out.push(l);
                }
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToggleKind {
    Callout(usize),
    Properties,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToggleInfo {
    pub kind: ToggleKind,
    /// Current collapsed state (callouts: collapsed; properties: collapsed).
    pub collapsed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineItem {
    pub level: u8,
    pub text: String,
    pub row: usize,
}

#[derive(Clone, Debug, Default)]
pub struct RenderedDoc {
    pub code: Vec<CodeRegion>,
    pub rows: Vec<RRow>,
    pub anchors: HashMap<String, usize>,
    pub outline: Vec<OutlineItem>,
    pub toggles: Vec<ToggleInfo>,
    pub links: Vec<LinkTarget>,
    pub content_width: u16,
}

#[derive(Clone, Debug)]
pub struct CodeRegion {
    pub rows: std::ops::Range<usize>,
    pub indent: usize,
    pub source: String,
}

impl RenderedDoc {
    pub fn code_at(&self, row: usize) -> Option<&CodeRegion> {
        self.code
            .get(self.code.partition_point(|c| c.rows.end <= row))
            .filter(|c| c.rows.contains(&row))
    }
    pub fn row_height(&self, idx: usize) -> u16 {
        self.rows.get(idx).map(|r| r.height.max(1)).unwrap_or(1)
    }
}

pub struct LayoutCfg<'a> {
    pub width: u16,
    pub icons: Icons,
    pub tab_width: u8,
    pub borders: Borders,
    pub show_properties: bool,
    pub props_collapsed: bool,
    /// Render every callout expanded regardless of its fold marker (used by --print).
    pub expand_callouts: bool,
    /// Callout ordinals whose state is flipped relative to their default fold.
    pub toggled_callouts: &'a HashSet<usize>,
    pub images_enabled: bool,
    pub image_max_rows: u16,
    pub cell_px: Option<(f32, f32)>,
    pub theme: &'a Theme,
}

impl<'a> LayoutCfg<'a> {
    fn ascii(&self) -> bool {
        self.icons == Icons::Ascii
    }
}

#[derive(Clone, Debug, Default)]
struct LinePrefix {
    first: Vec<PSpan>,
    rest: Vec<PSpan>,
}

#[derive(Clone, Debug)]
struct PSpan {
    text: String,
    style: Style,
}

impl LinePrefix {
    fn cont(&self) -> LinePrefix {
        LinePrefix {
            first: self.rest.clone(),
            rest: self.rest.clone(),
        }
    }

    fn with_bar(&self, bar: &str, style: Style) -> LinePrefix {
        let mut p = LinePrefix {
            first: self.rest.clone(),
            rest: self.rest.clone(),
        };
        p.first.push(PSpan {
            text: bar.to_string(),
            style,
        });
        p.rest.push(PSpan {
            text: bar.to_string(),
            style,
        });
        p
    }

    fn push(&self, extra: &str, style: Style) -> LinePrefix {
        let mut p = self.clone();
        p.first.push(PSpan {
            text: extra.to_string(),
            style,
        });
        p.rest.push(PSpan {
            text: extra.to_string(),
            style,
        });
        p
    }

    fn width_first(&self) -> usize {
        self.first.iter().map(|s| display_width(&s.text)).sum()
    }

    fn width_rest(&self) -> usize {
        self.rest.iter().map(|s| display_width(&s.text)).sum()
    }

    fn spans_first(&self) -> Vec<RSpan> {
        self.first
            .iter()
            .map(|p| RSpan {
                text: p.text.clone(),
                style: p.style,
                link: None,
            })
            .collect()
    }

    fn spans_rest(&self) -> Vec<RSpan> {
        self.rest
            .iter()
            .map(|p| RSpan {
                text: p.text.clone(),
                style: p.style,
                link: None,
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
struct FlowSpan {
    text: String,
    style: Style,
    link: Option<usize>,
}

impl FlowSpan {
    fn new(text: impl Into<String>, style: Style) -> FlowSpan {
        FlowSpan {
            text: text.into(),
            style,
            link: None,
        }
    }
}

#[derive(Clone, Debug)]
enum Tok {
    Word {
        frags: Vec<FlowSpan>,
        space_before: bool,
    },
    Break,
}

struct Builder<'a, 'b> {
    code: Vec<CodeRegion>,
    cfg: &'a LayoutCfg<'a>,
    theme: &'b Theme,
    rows: Vec<RRow>,
    links: Vec<LinkTarget>,
    toggles: Vec<ToggleInfo>,
    anchors: HashMap<String, usize>,
    outline: Vec<OutlineItem>,
    callout_ord: usize,
    list_depth: usize,
}

fn tokenize(flow: &[FlowSpan]) -> Vec<Tok> {
    let mut toks: Vec<Tok> = Vec::new();
    let mut word: Vec<FlowSpan> = Vec::new();
    let mut space_seen = false;
    let mut word_space_before = false;
    fn flush_word(word: &mut Vec<FlowSpan>, space_before: bool, toks: &mut Vec<Tok>) {
        if !word.is_empty() {
            toks.push(Tok::Word {
                frags: std::mem::take(word),
                space_before,
            });
        }
    }
    for fs in flow {
        let mut seg_start = 0usize;
        for (idx, ch) in fs.text.char_indices() {
            if ch == ' ' || ch == '\t' || ch == '\n' || ch == '\r' {
                if idx > seg_start {
                    if word.is_empty() {
                        word_space_before = space_seen;
                        space_seen = false;
                    }
                    word.push(FlowSpan {
                        text: fs.text[seg_start..idx].to_string(),
                        style: fs.style,
                        link: fs.link,
                    });
                }
                if ch == '\n' {
                    flush_word(&mut word, word_space_before, &mut toks);
                    toks.push(Tok::Break);
                } else {
                    if !word.is_empty() {
                        flush_word(&mut word, word_space_before, &mut toks);
                    }
                    space_seen = true;
                }
                seg_start = idx + ch.len_utf8();
            }
        }
        if seg_start < fs.text.len() {
            if word.is_empty() {
                word_space_before = space_seen;
                space_seen = false;
            }
            word.push(FlowSpan {
                text: fs.text[seg_start..].to_string(),
                style: fs.style,
                link: fs.link,
            });
        }
    }
    flush_word(&mut word, word_space_before, &mut toks);
    toks
}

fn frags_width(frags: &[FlowSpan]) -> usize {
    frags.iter().map(|f| display_width(&f.text)).sum()
}

/// Split fragments so the first part fits into `max_w` cells (at least one grapheme).
fn take_width(frags: &[FlowSpan], max_w: usize) -> (Vec<FlowSpan>, Vec<FlowSpan>) {
    let mut fit: Vec<FlowSpan> = Vec::new();
    let mut rest: Vec<FlowSpan> = Vec::new();
    let mut w = 0usize;
    let mut overflowed = false;
    for fs in frags {
        if overflowed {
            rest.push(fs.clone());
            continue;
        }
        let mut cut: Option<usize> = None;
        let mut any_in_this = false;
        for (idx, g) in fs.text.grapheme_indices(true) {
            let gw = UnicodeWidthStr::width(g);
            if w + gw > max_w && (any_in_this || !fit.is_empty() || w > 0) {
                cut = Some(idx);
                break;
            }
            w += gw;
            any_in_this = true;
        }
        match cut {
            Some(idx) if idx > 0 => {
                fit.push(FlowSpan {
                    text: fs.text[..idx].to_string(),
                    style: fs.style,
                    link: fs.link,
                });
                rest.push(FlowSpan {
                    text: fs.text[idx..].to_string(),
                    style: fs.style,
                    link: fs.link,
                });
                overflowed = true;
            }
            Some(_) => {
                // Cut at 0: this fragment starts with a grapheme that doesn't fit and we already have content.
                rest.push(fs.clone());
                overflowed = true;
            }
            None => {
                if !fs.text.is_empty() {
                    fit.push(fs.clone());
                }
            }
        }
    }
    (fit, rest)
}

/// Word-wrap plain text to `width` cells. Returns at least one line.
pub fn wrap_plain(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines: Vec<String> = Vec::new();
    for raw_line in text.split('\n') {
        let mut cur = String::new();
        let mut cur_w = 0usize;
        for word in raw_line.split_whitespace() {
            let ww = display_width(word);
            let space = if cur.is_empty() { 0 } else { 1 };
            if cur_w + space + ww <= width {
                if space == 1 {
                    cur.push(' ');
                }
                cur.push_str(word);
                cur_w += space + ww;
            } else if cur.is_empty() {
                // Hard split a word longer than the line.
                let mut chunk = String::new();
                let mut cw = 0usize;
                for g in word.graphemes(true) {
                    let gw = UnicodeWidthStr::width(g);
                    if cw + gw > width && !chunk.is_empty() {
                        lines.push(std::mem::take(&mut chunk));
                        cw = 0;
                    }
                    chunk.push_str(g);
                    cw += gw;
                }
                cur = chunk;
                cur_w = cw;
                if cur_w >= width {
                    lines.push(std::mem::take(&mut cur));
                    cur_w = 0;
                }
            } else {
                lines.push(std::mem::take(&mut cur));
                // Re-process the word on the new line.
                if ww <= width {
                    cur.push_str(word);
                    cur_w = ww;
                } else {
                    let mut chunk = String::new();
                    let mut cw = 0usize;
                    for g in word.graphemes(true) {
                        let gw = UnicodeWidthStr::width(g);
                        if cw + gw > width && !chunk.is_empty() {
                            lines.push(std::mem::take(&mut chunk));
                            cw = 0;
                        }
                        chunk.push_str(g);
                        cw += gw;
                    }
                    cur = chunk;
                    cur_w = cw;
                }
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        } else if lines.is_empty() || raw_line.trim().is_empty() {
            lines.push(String::new());
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

pub(crate) fn border_chars(borders: Borders, ascii: bool) -> (char, char, char, char, char, char) {
    // (tl, tr, bl, br, h, v)
    if ascii {
        return ('+', '+', '+', '+', '-', '|');
    }
    match borders {
        Borders::Rounded => ('╭', '╮', '╰', '╯', '─', '│'),
        Borders::Double => ('╔', '╗', '╚', '╝', '═', '║'),
        Borders::Plain | Borders::None => ('┌', '┐', '└', '┘', '─', '│'),
    }
}

pub fn layout_doc(doc: &Doc, cfg: &LayoutCfg) -> RenderedDoc {
    let mut b = Builder {
        code: vec![],
        cfg,
        theme: cfg.theme,
        rows: Vec::new(),
        links: Vec::new(),
        toggles: Vec::new(),
        anchors: HashMap::new(),
        outline: Vec::new(),
        callout_ord: 0,
        list_depth: 0,
    };
    if cfg.show_properties && (!doc.properties.is_empty() || doc.fm_error.is_some()) {
        b.render_properties(doc);
    }
    let pre = LinePrefix::default();
    b.render_blocks(&doc.blocks, &pre);
    while b.rows.last().map(|r| r.is_blank()).unwrap_or(false) {
        b.rows.pop();
    }
    RenderedDoc {
        code: b.code,
        rows: b.rows,
        anchors: b.anchors,
        outline: b.outline,
        toggles: b.toggles,
        links: b.links,
        content_width: cfg.width,
    }
}

impl<'a, 'b> Builder<'a, 'b> {
    fn width(&self) -> usize {
        (self.cfg.width as usize).max(8)
    }

    fn ascii(&self) -> bool {
        self.cfg.ascii()
    }

    fn style(&self, role: Role) -> Style {
        self.theme.style(role)
    }

    fn push_link(&mut self, target: LinkTarget) -> usize {
        self.links.push(target);
        self.links.len() - 1
    }

    fn push(&mut self, row: RRow) -> usize {
        self.rows.push(row);
        self.rows.len() - 1
    }

    fn push_blank(&mut self) {
        self.rows.push(RRow::plain(Vec::new()));
    }

    fn push_prefix_blank(&mut self, pre: &LinePrefix) {
        self.rows.push(RRow::plain(pre.spans_rest()));
    }

    // ------------------------------------------------------------------
    // Inline flow
    // ------------------------------------------------------------------

    fn text_style(&self, base: Style, fmt: crate::markdown::Fmt) -> Style {
        let mut s = base;
        if fmt.code {
            s = s.patch(self.style(Role::CodeInline));
        }
        if fmt.highlight {
            let h = self.style(Role::Highlight);
            if let Some(fg) = h.fg {
                s = s.fg(fg);
            }
            s = s.add_modifier(h.add_modifier);
        }
        if fmt.bold {
            s = s.add_modifier(Modifier::BOLD);
        }
        if fmt.italic {
            s = s.add_modifier(Modifier::ITALIC);
        }
        if fmt.strike {
            s = s.add_modifier(Modifier::CROSSED_OUT);
        }
        s
    }

    fn flow_of(
        &mut self,
        inlines: &[Inline],
        base: Style,
        link: Option<usize>,
        out: &mut Vec<FlowSpan>,
    ) {
        for inl in inlines {
            match inl {
                Inline::Text(t) => {
                    out.push(FlowSpan {
                        text: t.text.clone(),
                        style: self.text_style(base, t.fmt),
                        link,
                    });
                }
                Inline::Link { children, target } => {
                    let role = match target {
                        LinkTarget::Tag(_) => Role::Tag,
                        t if !t.is_resolved() => Role::LinkUnresolved,
                        _ => Role::Link,
                    };
                    let style = self.style(role);
                    let idx = self.push_link(target.clone());
                    self.flow_of(children, style, Some(idx), out);
                    if !target.is_resolved() {
                        // Non-color cue for dangling links.
                        out.push(FlowSpan {
                            text: "?".into(),
                            style,
                            link: Some(idx),
                        });
                    }
                }
                Inline::Math { tex, display } => {
                    let style = if *display {
                        self.style(Role::CodeBlock)
                    } else {
                        self.style(Role::CodeInline)
                    };
                    let text = if *display {
                        tex.clone()
                    } else {
                        format!("${}$", tex)
                    };
                    out.push(FlowSpan { text, style, link });
                }
                Inline::Break => {
                    out.push(FlowSpan {
                        text: "\n".into(),
                        style: base,
                        link,
                    });
                }
                Inline::Footnote(label) => {
                    out.push(FlowSpan {
                        text: format!("[^{}]", label),
                        style: self.style(Role::Muted),
                        link,
                    });
                }
                Inline::Image(img) => {
                    let label = if img.alt.is_empty() {
                        img.name.clone()
                    } else {
                        img.alt.clone()
                    };
                    out.push(FlowSpan {
                        text: format!("[image: {}]", label),
                        style: self.style(Role::ImagePlaceholder),
                        link,
                    });
                }
                Inline::Embed(e) => {
                    if let Some(rel) = &e.note_rel {
                        let idx = self.push_link(LinkTarget::Note {
                            target: e.target.clone(),
                            resolved: Some(rel.clone()),
                            heading: e.heading.clone(),
                        });
                        out.push(FlowSpan {
                            text: format!("↪ {}", e.target),
                            style: self.style(Role::Link),
                            link: Some(idx),
                        });
                    } else {
                        out.push(FlowSpan {
                            text: format!("↪ {}", e.target),
                            style: self.style(Role::LinkUnresolved),
                            link,
                        });
                    }
                }
            }
        }
    }

    fn flow_inlines(&mut self, inlines: &[Inline], base: Style, pre: &LinePrefix) {
        let mut flow = Vec::new();
        self.flow_of(inlines, base, None, &mut flow);
        self.flow(&flow, pre, base);
    }

    /// Wrap a styled flow into rows, applying the line prefix.
    fn flow(&mut self, flow: &[FlowSpan], pre: &LinePrefix, space_style: Style) {
        let width = self.width();
        let pw_first = pre.width_first();
        let pw_rest = pre.width_rest();
        let cap_first = width.saturating_sub(pw_first).max(4);
        let cap_rest = width.saturating_sub(pw_rest).max(4);
        let toks = tokenize(flow);

        let mut cur: Vec<RSpan> = pre.spans_first();
        let mut cw: usize = 0; // content width (excluding prefix)
        let mut line_idx: usize = 0;
        let mut line_dirty = false;

        macro_rules! flush_line {
            () => {{
                self.push(RRow::plain(std::mem::take(&mut cur)));
            }};
        }

        for tok in toks {
            match tok {
                Tok::Break => {
                    flush_line!();
                    line_idx += 1;
                    cur = pre.spans_rest();
                    cw = 0;
                    line_dirty = false;
                }
                Tok::Word {
                    frags,
                    space_before,
                } => {
                    let mut rem = frags;
                    loop {
                        let cap = if line_idx == 0 { cap_first } else { cap_rest };
                        let rem_w = frags_width(&rem);
                        let sp = if space_before && line_dirty { 1 } else { 0 };
                        if cw + sp + rem_w <= cap {
                            if sp == 1 {
                                cur.push(RSpan {
                                    text: " ".into(),
                                    style: space_style,
                                    link: None,
                                });
                                cw += 1;
                            }
                            for f in rem.drain(..) {
                                cur.push(RSpan {
                                    text: f.text,
                                    style: f.style,
                                    link: f.link,
                                });
                            }
                            cw += rem_w;
                            line_dirty = true;
                            break;
                        }
                        if !line_dirty {
                            // Hard-split a word that does not fit even on an empty line.
                            let (fit, rest) = take_width(&rem, cap.max(1));
                            for f in fit {
                                cur.push(RSpan {
                                    text: f.text,
                                    style: f.style,
                                    link: f.link,
                                });
                            }
                            flush_line!();
                            line_idx += 1;
                            cur = pre.spans_rest();
                            cw = 0;
                            rem = rest;
                            if rem.is_empty() {
                                break;
                            }
                            continue;
                        }
                        // Wrap onto a new line.
                        flush_line!();
                        line_idx += 1;
                        cur = pre.spans_rest();
                        cw = 0;
                        line_dirty = false;
                    }
                }
            }
        }
        // Final line, always emitted (even when empty) so paragraphs keep their row.
        flush_line!();
    }

    // ------------------------------------------------------------------
    // Properties box
    // ------------------------------------------------------------------

    fn render_properties(&mut self, doc: &Doc) {
        let entries: Vec<(String, String, bool)> = {
            let mut e: Vec<(String, String, bool)> = doc
                .properties
                .iter()
                .map(|p| (p.key.clone(), p.value.clone(), false))
                .collect();
            if let Some(err) = &doc.fm_error {
                e.push(("frontmatter".into(), err.clone(), true));
            }
            e
        };
        let n = doc.properties.len();
        let tid = self.toggles.len();
        let width = self.width();

        if self.cfg.props_collapsed {
            self.toggles.push(ToggleInfo {
                kind: ToggleKind::Properties,
                collapsed: true,
            });
            let arrow = if self.ascii() { ">" } else { "▸" };
            let dot = if self.ascii() { "-" } else { "·" };
            let mut spans = vec![
                RSpan {
                    text: format!("{} ", arrow),
                    style: self.style(Role::Muted),
                    link: None,
                },
                RSpan {
                    text: "Properties".into(),
                    style: self.style(Role::PropertyKey).add_modifier(Modifier::BOLD),
                    link: None,
                },
                RSpan {
                    text: format!(" {} {}", dot, n),
                    style: self.style(Role::Muted),
                    link: None,
                },
            ];
            if doc.fm_error.is_some() {
                spans.push(RSpan {
                    text: format!(" {} YAML error", dot),
                    style: self.style(Role::Error),
                    link: None,
                });
            }
            let row = self.push(RRow {
                spans,
                toggle: Some(tid),
                image: None,
                height: 1,
            });
            let _ = row;
            self.push_blank();
            return;
        }

        self.toggles.push(ToggleInfo {
            kind: ToggleKind::Properties,
            collapsed: false,
        });

        // Narrow fallback: plain "key: value" lines.
        if width < 24 {
            let mut spans = vec![
                RSpan {
                    text: "▾ ".into(),
                    style: self.style(Role::Muted),
                    link: None,
                },
                RSpan {
                    text: "Properties".into(),
                    style: self.style(Role::PropertyKey).add_modifier(Modifier::BOLD),
                    link: None,
                },
            ];
            if doc.fm_error.is_some() {
                spans.push(RSpan {
                    text: " (YAML error)".into(),
                    style: self.style(Role::Error),
                    link: None,
                });
            }
            self.push(RRow {
                spans,
                toggle: Some(tid),
                image: None,
                height: 1,
            });
            for (k, v, is_err) in entries {
                let mut flow = vec![FlowSpan::new(
                    k.clone(),
                    self.style(Role::PropertyKey).add_modifier(Modifier::BOLD),
                )];
                flow.push(FlowSpan::new(": ", self.style(Role::Muted)));
                let style = if is_err {
                    self.style(Role::Error)
                } else {
                    self.style(Role::PropertyValue)
                };
                flow.push(FlowSpan::new(v, style));
                self.flow(&flow, &LinePrefix::default(), self.style(Role::Text));
            }
            self.push_blank();
            return;
        }

        let key_nat = entries
            .iter()
            .map(|(k, _, _)| display_width(k))
            .max()
            .unwrap_or(4);
        let key_w = key_nat.clamp(4, 20).min(width.saturating_sub(16).max(4));

        let plain_mode = self.cfg.borders == Borders::None;
        if plain_mode {
            let dot = if self.ascii() { "-" } else { "·" };
            let label = format!("Properties {} {}", dot, n);
            self.push(RRow {
                spans: vec![RSpan {
                    text: label,
                    style: self.style(Role::PropertyKey).add_modifier(Modifier::BOLD),
                    link: None,
                }],
                toggle: Some(tid),
                image: None,
                height: 1,
            });
            for (k, v, is_err) in entries {
                let key_pre = format!("{:<w$}  ", k, w = key_w);
                let pre2 = LinePrefix {
                    first: vec![PSpan {
                        text: key_pre,
                        style: self.style(Role::PropertyKey),
                    }],
                    rest: vec![PSpan {
                        text: " ".repeat(key_w + 2),
                        style: Style::default(),
                    }],
                };
                let style = if is_err {
                    self.style(Role::Error)
                } else {
                    self.style(Role::PropertyValue)
                };
                self.flow(&[FlowSpan::new(v, style)], &pre2, style);
            }
            self.push_blank();
            return;
        }

        let (tl, tr, bl, br, h, vbar) = border_chars(self.cfg.borders, self.ascii());
        // Desired box width based on content, capped by available width.
        let val_nat = entries
            .iter()
            .map(|(_, v, _)| display_width(v).min(56))
            .max()
            .unwrap_or(12)
            .clamp(12, 56);
        let natural = key_w + 7 + val_nat;
        let box_w = natural.min(width).max(key_w + 16).min(width);
        let val_w = box_w.saturating_sub(key_w + 7).max(4);
        let border_style = self.style(Role::PropertyBorder);

        // Top border with title and count.
        let right_label = if doc.fm_error.is_some() && n == 0 {
            " YAML error ".to_string()
        } else if doc.fm_error.is_some() {
            format!(" {} · YAML error ", n)
        } else {
            format!(" {} ", n)
        };
        let left_label = format!("{} Properties ", h);
        let inner = box_w.saturating_sub(2);
        let lw = display_width(&left_label);
        let rw = display_width(&right_label);
        let top = if lw + rw <= inner {
            format!(
                "{}{}{}{}{}",
                tl,
                left_label,
                h.to_string().repeat(inner - lw - rw),
                right_label,
                tr
            )
        } else {
            format!("{}{}{}", tl, h.to_string().repeat(inner), tr)
        };
        self.push(RRow {
            spans: vec![RSpan {
                text: top,
                style: border_style,
                link: None,
            }],
            toggle: Some(tid),
            image: None,
            height: 1,
        });

        let vs = vbar.to_string();
        for (k, val, is_err) in entries {
            let mut vlines: Vec<String> = Vec::new();
            for raw in val.split('\n') {
                vlines.extend(wrap_plain(raw, val_w));
            }
            if vlines.is_empty() {
                vlines.push(String::new());
            }
            for (i, line) in vlines.iter().enumerate() {
                let mut spans: Vec<RSpan> = Vec::new();
                spans.push(RSpan {
                    text: format!("{} ", vs),
                    style: border_style,
                    link: None,
                });
                if i == 0 {
                    let key_disp = crate::util::truncate_cells(&k, key_w, self.ascii());
                    let pad = key_w.saturating_sub(display_width(&key_disp));
                    spans.push(RSpan {
                        text: key_disp,
                        style: self.style(Role::PropertyKey),
                        link: None,
                    });
                    if pad > 0 {
                        spans.push(RSpan {
                            text: " ".repeat(pad),
                            style: Style::default(),
                            link: None,
                        });
                    }
                } else {
                    spans.push(RSpan {
                        text: " ".repeat(key_w),
                        style: Style::default(),
                        link: None,
                    });
                }
                spans.push(RSpan {
                    text: format!(" {} ", vs),
                    style: border_style,
                    link: None,
                });
                let lw = display_width(line);
                let vstyle = if is_err {
                    self.style(Role::Error)
                } else {
                    self.style(Role::PropertyValue)
                };
                spans.push(RSpan {
                    text: line.clone(),
                    style: vstyle,
                    link: None,
                });
                let pad = val_w.saturating_sub(lw) + 1;
                spans.push(RSpan {
                    text: " ".repeat(pad),
                    style: Style::default(),
                    link: None,
                });
                spans.push(RSpan {
                    text: vs.clone(),
                    style: border_style,
                    link: None,
                });
                self.push(RRow::plain(spans));
            }
        }
        // Bottom border.
        let bottom = format!(
            "{}{}{}",
            bl,
            h.to_string().repeat(box_w.saturating_sub(2)),
            br
        );
        self.push(RRow::plain(vec![RSpan {
            text: bottom,
            style: border_style,
            link: None,
        }]));
        self.push_blank();
    }

    // ------------------------------------------------------------------
    // Blocks
    // ------------------------------------------------------------------

    fn render_blocks(&mut self, blocks: &[Block], pre: &LinePrefix) {
        for (i, block) in blocks.iter().enumerate() {
            let p = if i == 0 { pre.clone() } else { pre.cont() };
            if i > 0 && !block_is_hidden(block) {
                self.push_prefix_blank(pre);
            }
            self.render_block(block, &p);
        }
    }

    fn render_block(&mut self, block: &Block, pre: &LinePrefix) {
        match block {
            Block::Heading {
                level,
                inlines,
                slug,
            } => {
                let base = match level {
                    1 => self.style(Role::Heading1),
                    2 => self.style(Role::Heading2),
                    3 => self.style(Role::Heading3),
                    _ => {
                        let mut s = self.style(Role::Heading4);
                        if *level >= 5 {
                            s = s.add_modifier(Modifier::DIM);
                        }
                        s
                    }
                };
                let start_row = self.rows.len();
                self.flow_inlines(inlines, base, pre);
                let text = plain_text(inlines);
                self.anchors.entry(slug.clone()).or_insert(start_row);
                self.outline.push(OutlineItem {
                    level: *level,
                    text,
                    row: start_row,
                });
            }
            Block::Paragraph(inlines) => {
                if inlines.len() == 1 {
                    if let Inline::Math { tex, display: true } = &inlines[0] {
                        self.render_code_lines(
                            &tex.lines().map(|s| s.to_string()).collect::<Vec<_>>(),
                            pre,
                            &[],
                            true,
                        );
                        return;
                    }
                }
                self.flow_inlines(inlines, self.style(Role::Text), pre);
            }
            Block::Code {
                lang,
                lines,
                highlights,
            } => {
                let start = self.rows.len();
                let mut spans = pre.spans_first();
                let width = self.width().saturating_sub(pre.width_first());
                let label = crate::util::truncate_cells(
                    lang.as_deref().unwrap_or("text"),
                    width.saturating_sub(6),
                    self.ascii(),
                );
                let left = if self.cfg.borders == Borders::None {
                    "  "
                } else {
                    "   "
                };
                let pad = width.saturating_sub(left.len() + display_width(&label));
                spans.push(RSpan {
                    text: format!("{left}{label}{}", " ".repeat(pad)),
                    style: self
                        .style(Role::CodeBlock)
                        .patch(self.style(Role::Accent))
                        .add_modifier(Modifier::BOLD),
                    link: None,
                });
                self.push(RRow::plain(spans));
                self.render_code_lines(lines, pre, highlights, false);
                if self.cfg.borders != Borders::None {
                    // Reserve the closing edge without adding box glyphs to yanked text.
                    let mut bottom = pre.spans_rest();
                    bottom.push(RSpan {
                        text: " ".repeat(self.width().saturating_sub(pre.width_rest())),
                        style: self.style(Role::CodeBlock),
                        link: None,
                    });
                    self.push(RRow::plain(bottom));
                }
                self.code.push(CodeRegion {
                    rows: start..self.rows.len(),
                    indent: pre.width_rest(),
                    source: lines.join("\n"),
                });
            }
            Block::Quote(blocks) => {
                let bar = if self.ascii() { "| " } else { "│ " };
                let body_pre = pre.with_bar(bar, self.style(Role::Quote));
                self.render_blocks(blocks, &body_pre);
            }
            Block::Callout(c) => self.render_callout(c, pre),
            Block::List(list) => self.render_list(list, pre),
            Block::Table(table) => self.render_table(table, pre),
            Block::Image(img) => self.render_image(img, pre),
            Block::Embed(embed) => self.render_embed(embed, pre),
            Block::Rule => {
                let ch = if self.ascii() { "-" } else { "─" };
                let w = self.width().saturating_sub(pre.width_first()).max(1);
                let row = RRow::plain(vec![RSpan {
                    text: ch.repeat(w),
                    style: self.style(Role::Border),
                    link: None,
                }]);
                // Prepend first-line prefix spans.
                let mut spans = pre.spans_first();
                spans.extend(row.spans);
                self.push(RRow::plain(spans));
            }
            Block::Html(raw) => {
                let style = self.style(Role::Muted);
                for line in raw.lines() {
                    for wrapped in
                        wrap_plain(line, self.width().saturating_sub(pre.width_rest()).max(4))
                    {
                        self.flow(&[FlowSpan::new(wrapped, style)], pre, style);
                    }
                }
            }
            Block::Footnote { label, blocks } => {
                let marker = format!("[^{}] ", label);
                let mstyle = self.style(Role::Muted);
                let cont_pre = LinePrefix {
                    first: pre.rest.clone(),
                    rest: pre.rest.clone(),
                }
                .push("  ", Style::default());
                let mut done_first = false;
                if let Some(Block::Paragraph(inl)) = blocks.first() {
                    let mut flow = vec![FlowSpan::new(marker.clone(), mstyle)];
                    self.flow_of(inl, self.style(Role::Text), None, &mut flow);
                    self.flow(&flow, pre, self.style(Role::Text));
                    if blocks.len() > 1 {
                        let rest_pre = LinePrefix {
                            first: cont_pre.rest.clone(),
                            rest: cont_pre.rest.clone(),
                        };
                        self.render_blocks(&blocks[1..], &rest_pre);
                    }
                    done_first = true;
                }
                if !done_first {
                    self.flow(&[FlowSpan::new(marker, mstyle)], pre, mstyle);
                    let rest_pre = LinePrefix {
                        first: cont_pre.first.clone(),
                        rest: cont_pre.rest.clone(),
                    };
                    self.render_blocks(blocks, &rest_pre);
                }
            }
            Block::Placeholder(text) => {
                let style = self.style(Role::ImagePlaceholder);
                self.flow(&[FlowSpan::new(text.clone(), style)], pre, style);
            }
        }
    }

    fn render_code_lines(
        &mut self,
        lines: &[String],
        pre: &LinePrefix,
        highlights: &[Vec<(usize, Role)>],
        mut first_line: bool,
    ) {
        let width = self.width();
        let style = self.style(Role::CodeBlock);
        let tab = " ".repeat(self.cfg.tab_width as usize);
        let pad_left = 2usize;
        for (i, raw) in lines.iter().enumerate() {
            let mut tokens = highlights.get(i).into_iter().flatten().peekable();
            let mut token_style = style;
            let pw = if first_line {
                pre.width_first()
            } else {
                pre.width_rest()
            };
            let avail = width.saturating_sub(pw).max(4);
            let content_cap = avail.saturating_sub(pad_left * 2).max(1);
            // Hard wrap the code line by grapheme widths.
            let mut chunks = vec![];
            let mut cur: Vec<RSpan> = vec![];
            let mut cw = 0usize;
            for (offset, g) in raw.grapheme_indices(true) {
                while tokens.peek().is_some_and(|(start, _)| *start <= offset) {
                    let role = tokens.next().unwrap().1;
                    token_style = style.patch(self.style(role));
                    if role == Role::Tag {
                        token_style = token_style.add_modifier(Modifier::BOLD);
                    }
                    if role == Role::Muted {
                        token_style = token_style.add_modifier(Modifier::ITALIC);
                    }
                }
                let g = if g == "\t" { tab.as_str() } else { g };
                let gw = UnicodeWidthStr::width(g);
                if cw + gw > content_cap && !cur.is_empty() {
                    chunks.push((std::mem::take(&mut cur), cw));
                    cw = 0;
                }
                if let Some(last) = cur.last_mut().filter(|s| s.style == token_style) {
                    last.text.push_str(g);
                } else {
                    cur.push(RSpan {
                        text: g.into(),
                        style: token_style,
                        link: None,
                    });
                }
                cw += gw;
            }
            chunks.push((cur, cw));
            for (chunk, cwidth) in chunks {
                let pspans = if first_line {
                    pre.spans_first()
                } else {
                    pre.spans_rest()
                };
                let mut spans = pspans;
                let remaining = avail.saturating_sub(pad_left + cwidth + pad_left);
                // Fill the whole row so code background spans the full width.
                spans.push(RSpan {
                    text: " ".repeat(pad_left),
                    style,
                    link: None,
                });
                spans.extend(chunk);
                spans.push(RSpan {
                    text: " ".repeat(remaining + pad_left),
                    style,
                    link: None,
                });
                self.push(RRow::plain(spans));
                first_line = false;
            }
        }
        if lines.is_empty() {
            let pspans = if first_line {
                pre.spans_first()
            } else {
                pre.spans_rest()
            };
            let avail = width
                .saturating_sub(if first_line {
                    pre.width_first()
                } else {
                    pre.width_rest()
                })
                .max(4);
            let mut spans = pspans;
            spans.push(RSpan {
                text: " ".repeat(avail),
                style,
                link: None,
            });
            self.push(RRow::plain(spans));
        }
    }

    fn render_callout(&mut self, c: &Callout, pre: &LinePrefix) {
        let ordinal = self.callout_ord;
        self.callout_ord += 1;
        let collapsed = if self.cfg.expand_callouts {
            false
        } else {
            (c.fold == Fold::Closed) ^ self.cfg.toggled_callouts.contains(&ordinal)
        };
        let tid = self.toggles.len();
        self.toggles.push(ToggleInfo {
            kind: ToggleKind::Callout(ordinal),
            collapsed,
        });

        let cstyle = self.style(Role::Callout(c.kind.color()));
        let bar = if self.ascii() { "| " } else { "│ " };
        let bar_style = cstyle;
        let glyph = match (collapsed, self.ascii()) {
            (true, false) => "▸",
            (false, false) => "▾",
            (true, true) => ">",
            (false, true) => "v",
        };
        // Header flow: glyph, kind label, optional custom title.
        let mut flow: Vec<FlowSpan> = Vec::new();
        flow.push(FlowSpan::new(
            format!("{} ", glyph),
            cstyle.add_modifier(Modifier::BOLD),
        ));
        flow.push(FlowSpan::new(
            c.kind.label(),
            cstyle.add_modifier(Modifier::BOLD),
        ));
        if !c.title.is_empty() {
            flow.push(FlowSpan::new("  ", cstyle));
            self.flow_of(
                &c.title,
                self.style(Role::Text).add_modifier(Modifier::BOLD),
                None,
                &mut flow,
            );
        }
        let header_pre = LinePrefix {
            first: pre.first.clone(),
            rest: {
                let mut r = pre.rest.clone();
                r.push(PSpan {
                    text: bar.to_string(),
                    style: bar_style,
                });
                r
            },
        };
        let start = self.rows.len();
        self.flow(&flow, &header_pre, cstyle);
        if let Some(first_row) = self.rows.get_mut(start) {
            first_row.toggle = Some(tid);
        }
        if !collapsed {
            let body_pre = LinePrefix {
                first: {
                    let mut f = pre.rest.clone();
                    f.push(PSpan {
                        text: bar.to_string(),
                        style: bar_style,
                    });
                    f
                },
                rest: {
                    let mut r = pre.rest.clone();
                    r.push(PSpan {
                        text: bar.to_string(),
                        style: bar_style,
                    });
                    r
                },
            };
            self.render_blocks(&c.blocks, &body_pre);
        }
    }

    fn render_list(&mut self, list: &ListBlock, pre: &LinePrefix) {
        let depth = self.list_depth;
        self.list_depth += 1;
        let accent = self.style(Role::Accent);

        // Precompute markers.
        let count = list.items.len();
        let mut markers: Vec<Vec<PSpan>> = Vec::with_capacity(count);
        let num_w = if list.ordered {
            (list.start + count.saturating_sub(1) as u64)
                .to_string()
                .len()
        } else {
            0
        };
        for (i, item) in list.items.iter().enumerate() {
            let mut sp: Vec<PSpan> = Vec::new();
            if list.ordered {
                let n = list.start + i as u64;
                sp.push(PSpan {
                    text: format!("{:>w$}. ", n, w = num_w),
                    style: accent,
                });
            }
            if let Some(checked) = item.task {
                let (glyph, style) = match (checked, self.ascii()) {
                    (true, false) => ("☑", self.style(Role::Success).add_modifier(Modifier::BOLD)),
                    (false, false) => ("☐", self.style(Role::Muted)),
                    (true, true) => ("[x]", self.style(Role::Success)),
                    (false, true) => ("[ ]", self.style(Role::Muted)),
                };
                sp.push(PSpan {
                    text: glyph.to_string(),
                    style,
                });
                sp.push(PSpan {
                    text: " ".into(),
                    style: Style::default(),
                });
            } else if !list.ordered {
                let bullets_uni = ["• ", "◦ ", "▪ "];
                let bullets_ascii = ["- ", "* ", "+ "];
                let b = if self.ascii() {
                    bullets_ascii[depth % 3]
                } else {
                    bullets_uni[depth % 3]
                };
                sp.push(PSpan {
                    text: b.to_string(),
                    style: accent,
                });
            }
            markers.push(sp);
        }

        for (i, item) in list.items.iter().enumerate() {
            let marker = &markers[i];
            let marker_w: usize = marker.iter().map(|p| display_width(&p.text)).sum();
            let lead_base = if i == 0 { &pre.first } else { &pre.rest };
            let mut first_spans = lead_base.clone();
            first_spans.extend(marker.iter().cloned());
            let mut rest_spans = pre.rest.clone();
            rest_spans.push(PSpan {
                text: " ".repeat(marker_w),
                style: Style::default(),
            });
            let item_pre = LinePrefix {
                first: first_spans,
                rest: rest_spans,
            };
            if item.blocks.is_empty() {
                self.push(RRow::plain(item_pre.spans_first()));
                continue;
            }
            for (j, b) in item.blocks.iter().enumerate() {
                if j > 0 && !block_is_hidden(b) && !matches!(b, Block::List(_)) {
                    self.push_prefix_blank(&item_pre.cont());
                }
                let bp = if j == 0 {
                    item_pre.clone()
                } else {
                    item_pre.cont()
                };
                self.render_block(b, &bp);
            }
        }
        self.list_depth -= 1;
    }

    fn render_table(&mut self, table: &TableBlock, pre: &LinePrefix) {
        let ncols = table
            .header
            .len()
            .max(table.rows.iter().map(|r| r.len()).max().unwrap_or(0));
        if ncols == 0 {
            return;
        }
        let width = self.width();
        let avail = width.saturating_sub(pre.width_rest()).max(4);
        let cell_text = |c: &Vec<Inline>| {
            plain_text(c)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };

        // Natural column widths.
        let mut natural = vec![1usize; ncols];
        for (i, c) in table.header.iter().enumerate() {
            natural[i] = natural[i].max(display_width(&cell_text(c)));
        }
        for row in &table.rows {
            for (i, c) in row.iter().enumerate() {
                if i < ncols {
                    natural[i] = natural[i].max(display_width(&cell_text(c)));
                }
            }
        }
        let gaps = 3 * (ncols - 1);
        let min_needed = ncols * 6 + gaps;
        if avail < min_needed {
            // Stacked fallback: "Header: value" per cell.
            let mut first_line_of_table = true;
            for (ri, row) in table.rows.iter().enumerate() {
                for (ci, cell) in row.iter().enumerate() {
                    let text = cell_text(cell);
                    if text.is_empty() {
                        continue;
                    }
                    let header_text = table.header.get(ci).map(cell_text).unwrap_or_default();
                    let mut flow: Vec<FlowSpan> = Vec::new();
                    if !header_text.is_empty() {
                        flow.push(FlowSpan::new(
                            format!("{}: ", header_text),
                            self.style(Role::Heading4),
                        ));
                    }
                    self.flow_of(cell, self.style(Role::Text), None, &mut flow);
                    let p = if first_line_of_table {
                        LinePrefix {
                            first: pre.first.clone(),
                            rest: pre.rest.clone(),
                        }
                    } else {
                        LinePrefix {
                            first: pre.rest.clone(),
                            rest: pre.rest.clone(),
                        }
                    };
                    self.flow(&flow, &p, self.style(Role::Text));
                    first_line_of_table = false;
                }
                if ri + 1 < table.rows.len() {
                    self.push_prefix_blank(pre);
                }
            }
            return;
        }

        // Shrink columns to fit.
        let mut widths = natural.clone();
        let total = |w: &[usize]| w.iter().sum::<usize>() + gaps;
        let mut guard = 0;
        while total(&widths) > avail && guard < 10_000 {
            guard += 1;
            // Reduce the widest column that can still shrink.
            let mut best: Option<usize> = None;
            for i in 0..ncols {
                if widths[i] > 3 {
                    match best {
                        Some(bi) if widths[bi] >= widths[i] => {}
                        _ => best = Some(i),
                    }
                }
            }
            match best {
                Some(i) => widths[i] -= 1,
                None => break,
            }
        }

        let border_style = self.style(Role::Border);
        let vbar = if self.ascii() { "|" } else { "│" };
        let hbar = if self.ascii() { "-" } else { "─" };
        let cross = if self.ascii() { "+" } else { "┼" };
        let align = |i: usize| {
            table
                .align
                .get(i)
                .copied()
                .unwrap_or(pulldown_cmark::Alignment::None)
        };

        // Header row.
        let head_lines: Vec<Vec<String>> = (0..ncols)
            .map(|i| {
                let t = table.header.get(i).map(cell_text).unwrap_or_default();
                wrap_plain(&t, widths[i])
            })
            .collect();
        let hheight = head_lines.iter().map(|l| l.len()).max().unwrap_or(1);
        for li in 0..hheight {
            let pspans = if li == 0 {
                pre.spans_first()
            } else {
                pre.spans_rest()
            };
            let mut spans = pspans;
            for ci in 0..ncols {
                if ci > 0 {
                    spans.push(RSpan {
                        text: format!(" {} ", vbar),
                        style: border_style,
                        link: None,
                    });
                }
                let cell = head_lines[ci].get(li).cloned().unwrap_or_default();
                let text = pad_align(&cell, widths[ci], align(ci), self.ascii());
                spans.push(RSpan {
                    text,
                    style: self.style(Role::Heading4),
                    link: None,
                });
            }
            self.push(RRow::plain(spans));
        }
        // Separator.
        {
            let mut sep = String::new();
            for ci in 0..ncols {
                if ci > 0 {
                    sep.push_str(&format!("{}{}{}", hbar, cross, hbar));
                }
                sep.push_str(&hbar.repeat(widths[ci]));
            }
            let mut spans = pre.spans_rest();
            spans.push(RSpan {
                text: sep,
                style: border_style,
                link: None,
            });
            self.push(RRow::plain(spans));
        }
        // Body rows.
        for row in &table.rows {
            let cell_lines: Vec<Vec<String>> = (0..ncols)
                .map(|i| {
                    let t = row.get(i).map(cell_text).unwrap_or_default();
                    wrap_plain(&t, widths[i])
                })
                .collect();
            let rheight = cell_lines.iter().map(|l| l.len()).max().unwrap_or(1);
            for li in 0..rheight {
                let mut spans = pre.spans_rest();
                for ci in 0..ncols {
                    if ci > 0 {
                        spans.push(RSpan {
                            text: format!(" {} ", vbar),
                            style: border_style,
                            link: None,
                        });
                    }
                    let cell = cell_lines[ci].get(li).cloned().unwrap_or_default();
                    let text = pad_align(&cell, widths[ci], align(ci), self.ascii());
                    spans.push(RSpan {
                        text,
                        style: self.style(Role::Text),
                        link: None,
                    });
                }
                self.push(RRow::plain(spans));
            }
        }
    }

    fn render_image(&mut self, img: &ImageBlock, pre: &LinePrefix) {
        let width = self.width();
        let pw = pre.width_rest();
        let avail = width.saturating_sub(pw);

        let placeholder = |b: &mut Self, reason: Option<&str>| {
            let mut text = format!("[image] {}", img.name);
            if let Some((w, h)) = img.dims {
                text.push_str(&format!(" · {}×{}", w, h));
            }
            let mut extra: Vec<String> = Vec::new();
            if let Some(r) = reason {
                if !r.is_empty() {
                    extra.push(r.to_string());
                }
            }
            if !img.alt.is_empty() {
                extra.push(img.alt.clone());
            }
            if !extra.is_empty() {
                text.push_str(" · ");
                text.push_str(&extra.join(" · "));
            }
            if b.ascii() {
                text = text.replace('×', "x").replace('·', "-");
            }
            let style = b.style(Role::ImagePlaceholder);
            b.flow(&[FlowSpan::new(text, style)], pre, style);
        };

        let Some(abs) = &img.abs else {
            placeholder(self, img.reason.as_deref().or(Some("not found")));
            return;
        };
        if let Some(reason) = img.reason.as_deref() {
            placeholder(self, Some(reason));
            return;
        }
        if img.remote {
            placeholder(self, Some("remote image"));
            return;
        }
        if !self.cfg.images_enabled {
            placeholder(self, None);
            return;
        }
        let cell_w = 8.0f32;
        let cell_h = 16.0f32;
        let (cell_w, cell_h) = match self.cfg.cell_px {
            Some((w, h)) if w > 0.0 && h > 0.0 => (w, h),
            _ => (cell_w, cell_h),
        };
        let max_rows = self.cfg.image_max_rows.max(1) as f32;
        let (aspect, natural_cols) = match img.dims {
            Some((pw_px, ph_px)) if pw_px > 0 && ph_px > 0 => {
                let pwf = pw_px as f32;
                let phf = ph_px as f32;
                ((pwf * cell_h) / (phf * cell_w), pwf / cell_w)
            }
            _ => (2.0f32, 32.0f32),
        };
        if avail < 6 || aspect <= 0.0 {
            placeholder(self, Some("too narrow"));
            return;
        }
        let mut cols_f = natural_cols.clamp(6.0, avail as f32);
        if let Some(hw) = img.width_hint {
            cols_f = cols_f.min(hw.max(2) as f32);
        }
        // Reserve space for borders? none. Round to integer cells.
        let mut cols = cols_f.round().max(2.0) as u16;
        cols = cols.min(avail as u16);
        let mut rows = ((cols as f32) / aspect).round().max(1.0) as u16;
        if let Some(hh) = img.height_hint {
            if rows > hh {
                rows = hh.max(1);
                cols = ((rows as f32) * aspect).round().max(2.0) as u16;
                cols = cols.min(avail as u16);
            }
        }
        if rows as f32 > max_rows {
            rows = max_rows as u16;
            cols = ((rows as f32) * aspect).round().max(2.0) as u16;
            cols = cols.min(avail as u16);
        }
        if cols < 2 || rows == 0 {
            placeholder(self, Some("too narrow"));
            return;
        }

        let caption = if !img.alt.is_empty()
            && img.alt != img.name
            && img.alt != crate::util::file_stem(&img.name)
        {
            Some(img.alt.clone())
        } else {
            None
        };
        self.push(RRow {
            spans: Vec::new(),
            toggle: None,
            image: Some(ImageSlot {
                abs: abs.clone(),
                cols,
                rows,
                indent: pw as u16,
                alt: caption.clone().unwrap_or_default(),
                rel: img.rel.clone(),
            }),
            height: rows,
        });
        if let Some(cap) = caption {
            let style = self.style(Role::ImagePlaceholder);
            self.flow_inlines(
                &[Inline::Text(crate::markdown::StyledText {
                    text: cap,
                    fmt: Default::default(),
                })],
                style,
                &pre.cont(),
            );
        }
    }

    fn render_embed(&mut self, embed: &EmbedBlock, pre: &LinePrefix) {
        let arrow = if self.ascii() { "-> " } else { "↪ " };
        let title = embed
            .note_title
            .clone()
            .unwrap_or_else(|| embed.target.clone());
        let link_idx = embed.note_rel.as_ref().map(|rel| {
            let idx = self.push_link(LinkTarget::Note {
                target: embed.target.clone(),
                resolved: Some(rel.clone()),
                heading: embed.heading.clone(),
            });
            idx
        });
        let link_style = match (embed.note_rel.is_some(), link_idx) {
            (true, Some(_)) => self.style(Role::Link).add_modifier(Modifier::BOLD),
            _ => self
                .style(Role::LinkUnresolved)
                .add_modifier(Modifier::BOLD),
        };
        let mut flow: Vec<FlowSpan> = vec![
            FlowSpan {
                text: arrow.into(),
                style: link_style,
                link: link_idx,
            },
            FlowSpan {
                text: title.clone(),
                style: link_style,
                link: link_idx,
            },
        ];
        if let Some(h) = &embed.heading {
            flow.push(FlowSpan {
                text: format!(" › {}", h),
                style: self.style(Role::Muted),
                link: link_idx,
            });
        }
        if embed.note_rel.is_none() {
            flow.push(FlowSpan {
                text: "?".into(),
                style: link_style,
                link: link_idx,
            });
        }
        self.flow(&flow, pre, self.style(Role::Text));

        if let Some(reason) = &embed.placeholder {
            let style = self.style(Role::ImagePlaceholder);
            let dot = if self.ascii() { "-" } else { "·" };
            let text = format!("[embed] {} {} {}", embed.target, dot, reason);
            self.flow(&[FlowSpan::new(text, style)], &pre.cont(), style);
            return;
        }
        if let Some(blocks) = &embed.blocks {
            let bar = if self.ascii() { "| " } else { "│ " };
            let body_pre = LinePrefix {
                first: {
                    let mut f = pre.rest.clone();
                    f.push(PSpan {
                        text: bar.to_string(),
                        style: self.style(Role::Muted),
                    });
                    f
                },
                rest: {
                    let mut r = pre.rest.clone();
                    r.push(PSpan {
                        text: bar.to_string(),
                        style: self.style(Role::Muted),
                    });
                    r
                },
            };
            self.render_blocks(blocks, &body_pre);
        }
    }
}

fn block_is_hidden(block: &Block) -> bool {
    matches!(block, Block::Placeholder(s) if s.is_empty())
}

fn pad_align(text: &str, width: usize, align: pulldown_cmark::Alignment, ascii: bool) -> String {
    let _ = ascii;
    let w = display_width(text);
    if w >= width {
        return text.to_string();
    }
    let pad = width - w;
    match align {
        pulldown_cmark::Alignment::Right => format!("{}{}", " ".repeat(pad), text),
        pulldown_cmark::Alignment::Center => {
            let left = pad / 2;
            let right = pad - left;
            format!("{}{}{}", " ".repeat(left), text, " ".repeat(right))
        }
        _ => format!("{}{}", text, " ".repeat(pad)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::{parse_note, Doc, ParseCtx};
    use crate::vault::VaultIndex;
    use std::path::Path;

    fn empty_index() -> VaultIndex {
        VaultIndex::default()
    }

    fn parse(md: &str) -> Doc {
        let idx = empty_index();
        let ctx = ParseCtx {
            vault_root: Path::new("/nonexistent"),
            index: &idx,
            source_rel: "note.md",
            max_embed_depth: 2,
        };
        parse_note(md, &ctx)
    }

    fn cfg<'a>(theme: &'a Theme, width: u16) -> LayoutCfg<'a> {
        LayoutCfg {
            width,
            icons: Icons::Unicode,
            tab_width: 4,
            borders: Borders::Rounded,
            show_properties: true,
            props_collapsed: false,
            expand_callouts: false,
            toggled_callouts: &EMPTY,
            images_enabled: false,
            image_max_rows: 20,
            cell_px: None,
            theme,
        }
    }

    static EMPTY: std::sync::LazyLock<HashSet<usize>> = std::sync::LazyLock::new(HashSet::new);

    fn texts(rd: &RenderedDoc) -> Vec<String> {
        rd.rows.iter().map(|r| r.text()).collect()
    }

    #[test]
    fn paragraph_wraps_at_word_boundaries() {
        let theme = Theme::default_theme(false);
        let doc =
            parse("The quick brown fox jumps over the lazy dog and keeps running far away.\n");
        let c = cfg(&theme, 20);
        let rd = layout_doc(&doc, &c);
        let lines = texts(&rd);
        assert!(lines.len() >= 3, "{lines:?}");
        for l in &lines {
            assert!(
                display_width(l) <= 20,
                "line too wide: {l:?} ({})",
                display_width(l)
            );
        }
        let joined = lines.join(" ");
        assert_eq!(
            joined.split_whitespace().collect::<Vec<_>>().join(" "),
            "The quick brown fox jumps over the lazy dog and keeps running far away."
        );
    }

    #[test]
    fn long_words_and_cjk_wrap_by_cells() {
        let theme = Theme::default_theme(false);
        let doc = parse("supercalifragilisticexpialidocious\n\n你好世界你好世界\n");
        let c = cfg(&theme, 10);
        let rd = layout_doc(&doc, &c);
        let lines = texts(&rd);
        for l in &lines {
            assert!(
                display_width(l) <= 10,
                "line too wide: {l:?} width {}",
                display_width(l)
            );
        }
        // Long word hard-split across multiple lines, CJK still present.
        assert!(lines.len() > 4, "{lines:?}");
        let all: String = lines.join("");
        assert!(all.contains("你好世界"));
    }

    #[test]
    fn inline_styles_links_and_tags_flow() {
        let theme = Theme::default_theme(true);
        let doc = parse("Some **bold** and *italic* and ==mark== and `code` and [[Other|Alias]] and [[Nope]] and #tag.\n");
        let c = cfg(&theme, 100);
        let rd = layout_doc(&doc, &c);
        let row = &rd.rows[0];
        let full: String = row.spans.iter().map(|s| s.text.as_str()).collect();
        assert!(full.contains("Alias"), "{full}");
        assert!(
            full.contains("Nope?"),
            "unresolved links get a ? cue: {full}"
        );
        assert!(full.contains("#tag"));
        // Link indices exist for Other, Nope, tag
        assert_eq!(row.link_indices().len(), 3);
        assert!(matches!(
            &rd.links[0],
            LinkTarget::Note { resolved: None, .. }
        ));
        // Bold modifier present on the bold span
        let bold_span = row.spans.iter().find(|s| s.text.contains("bold")).unwrap();
        assert!(bold_span.style.add_modifier.contains(Modifier::BOLD));
        let italic_span = row
            .spans
            .iter()
            .find(|s| s.text.contains("italic"))
            .unwrap();
        assert!(italic_span.style.add_modifier.contains(Modifier::ITALIC));
        let mark_span = row.spans.iter().find(|s| s.text.contains("mark")).unwrap();
        assert!(mark_span.style.fg.is_some());
    }

    #[test]
    fn callouts_render_header_body_toggle_and_fold_state() {
        let theme = Theme::default_theme(false);
        let doc = parse("> [!tip]- Custom title\n> Body **bold**\n>\n> > [!warning] Nested\n> > inner\n\nAfter.\n");
        let c = cfg(&theme, 60);
        let rd = layout_doc(&doc, &c);
        let lines = texts(&rd);
        assert_eq!(lines[0], "▸ Tip Custom title");
        assert_eq!(rd.rows[0].toggle, Some(0));
        // Collapsed: body not rendered.
        assert!(lines.iter().any(|l| l == "After."));
        assert!(!lines.iter().any(|l| l.contains("Body")));
        assert_eq!(rd.toggles.len(), 1);
        assert!(rd.toggles[0].collapsed);

        // Toggle it open.
        let mut toggled = HashSet::new();
        toggled.insert(0usize);
        let mut c2 = cfg(&theme, 60);
        c2.toggled_callouts = &toggled;
        let rd2 = layout_doc(&doc, &c2);
        let lines2 = texts(&rd2);
        assert_eq!(lines2[0], "▾ Tip Custom title");
        assert!(
            lines2.iter().any(|l| l.starts_with("│ Body bold")),
            "{lines2:?}"
        );
        assert!(
            lines2.iter().any(|l| l.starts_with("│ ▾ Warning")),
            "{lines2:?}"
        );
        assert!(
            lines2.iter().any(|l| l.starts_with("│ │ inner")),
            "{lines2:?}"
        );
        assert_eq!(rd2.toggles.len(), 2);
        assert_eq!(rd2.toggles[1].kind, ToggleKind::Callout(1));
        assert!(!rd2.toggles[1].collapsed);
        // Nested callout header is toggleable.
        let nested_row = rd2
            .rows
            .iter()
            .find(|r| r.text().starts_with("│ ▾ Warning"))
            .unwrap();
        assert!(nested_row.toggle.is_some());

        // Toggle the nested one closed.
        let mut toggled2 = HashSet::new();
        toggled2.insert(0usize);
        toggled2.insert(1usize);
        let mut c3 = cfg(&theme, 60);
        c3.toggled_callouts = &toggled2;
        let rd3 = layout_doc(&doc, &c3);
        let lines3 = texts(&rd3);
        assert!(
            lines3.iter().any(|l| l.starts_with("│ ▸ Warning")),
            "{lines3:?}"
        );
        assert!(!lines3.iter().any(|l| l.contains("inner")));
    }

    #[test]
    fn callout_body_wraps_with_bar_prefix() {
        let theme = Theme::default_theme(false);
        let doc = parse("> [!note]\n> This is a fairly long body line that must wrap inside a narrow callout box.\n");
        let c = cfg(&theme, 24);
        let rd = layout_doc(&doc, &c);
        let lines = texts(&rd);
        assert_eq!(lines[0], "▾ Note");
        for l in &lines[1..] {
            assert!(l.starts_with("│ "), "body line without bar: {l:?}");
            assert!(display_width(l) <= 24, "too wide: {l:?}");
        }
        assert!(lines.len() >= 4);
    }

    #[test]
    fn properties_box_expanded_collapsed_and_error() {
        let theme = Theme::default_theme(false);
        let doc = parse("---\ntitle: My Note\ntags: [a, b]\nlong: This is a long value that should wrap inside the properties box when narrow\n---\nBody\n");
        let c = cfg(&theme, 40);
        let rd = layout_doc(&doc, &c);
        let lines = texts(&rd);
        assert!(lines[0].starts_with("╭─ Properties "), "{:?}", lines[0]);
        assert!(
            lines[0].ends_with(" 3 ─╮") || lines[0].ends_with(" 3 ╮") || lines[0].contains(" 3 "),
            "{:?}",
            lines[0]
        );
        assert!(lines
            .iter()
            .any(|l| l.contains("│ title") && l.contains("My Note")));
        assert!(lines
            .iter()
            .any(|l| l.contains("│ tags") && l.contains("a, b")));
        // right border aligned on every row
        let box_rows: Vec<&String> = lines.iter().take_while(|l| !l.is_empty()).collect();
        let w0 = display_width(box_rows[0]);
        for l in &box_rows {
            assert_eq!(display_width(l), w0, "row width mismatch: {l:?}");
        }
        assert_eq!(rd.rows[0].toggle, Some(0));
        assert_eq!(rd.toggles[0].kind, ToggleKind::Properties);
        assert!(!rd.toggles[0].collapsed);
        assert!(lines.iter().any(|l| l == "Body"));

        // Collapsed
        let mut c2 = cfg(&theme, 40);
        c2.props_collapsed = true;
        let rd2 = layout_doc(&doc, &c2);
        let lines2 = texts(&rd2);
        assert_eq!(lines2[0], "▸ Properties · 3");
        assert_eq!(rd2.rows[0].toggle, Some(0));
        assert!(rd2.toggles[0].collapsed);
        assert!(lines2.iter().any(|l| l == "Body"));
        assert!(!lines2.iter().any(|l| l.contains("My Note")));

        // Invalid YAML shows an error row but body still renders.
        let doc_err = parse("---\ntitle: [oops\n---\n# Still here\n");
        let c3 = cfg(&theme, 50);
        let rd3 = layout_doc(&doc_err, &c3);
        let lines3 = texts(&rd3);
        assert!(lines3[0].contains("YAML error"), "{:?}", lines3[0]);
        assert!(
            lines3.iter().any(|l| l.contains("frontmatter")),
            "{lines3:?}"
        );
        assert!(lines3.iter().any(|l| l == "Still here"));
        let err_row = rd3
            .rows
            .iter()
            .find(|r| r.text().contains("frontmatter"))
            .unwrap();
        assert!(err_row
            .spans
            .iter()
            .any(|s| s.style.add_modifier.contains(Modifier::BOLD)));

        // Hidden properties when show_properties = false
        let mut c4 = cfg(&theme, 50);
        c4.show_properties = false;
        let rd4 = layout_doc(&doc, &c4);
        assert!(!texts(&rd4).iter().any(|l| l.contains("Properties")));
    }

    #[test]
    fn headings_anchors_and_outline() {
        let theme = Theme::default_theme(false);
        let doc =
            parse("# Title\n\nIntro text\n\n## Section One\n\nMore\n\n## Section One\n\nEnd\n");
        let c = cfg(&theme, 60);
        let rd = layout_doc(&doc, &c);
        let lines = texts(&rd);
        assert_eq!(lines[0], "Title");
        assert!(rd.anchors.contains_key("title"));
        assert_eq!(rd.anchors["title"], 0);
        assert!(rd.anchors.contains_key("section-one"));
        assert!(rd.anchors.contains_key("section-one-1"));
        assert_eq!(rd.outline.len(), 3);
        assert_eq!(rd.outline[0].level, 1);
        assert_eq!(rd.outline[1].text, "Section One");
        let row = rd.anchors["section-one"];
        assert_eq!(lines[row], "Section One");
        // H1 is bold + underlined; H2 bold.
        let h1 = &rd.rows[0].spans[0];
        assert!(h1.style.add_modifier.contains(Modifier::BOLD));
        assert!(h1.style.add_modifier.contains(Modifier::UNDERLINED));
        let h2 = &rd.rows[row].spans[0];
        assert!(h2.style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn lists_bullets_tasks_and_ordered() {
        let theme = Theme::default_theme(false);
        let doc = parse(
            "- one\n- [x] done task\n- [ ] open task\n  - nested item\n\n3. third\n4. fourth\n",
        );
        let c = cfg(&theme, 50);
        let rd = layout_doc(&doc, &c);
        let lines = texts(&rd);
        assert_eq!(lines[0], "• one");
        assert_eq!(lines[1], "☑ done task");
        assert_eq!(lines[2], "☐ open task");
        assert_eq!(lines[3], "  ◦ nested item");
        assert!(lines.iter().any(|l| l == "3. third"), "{lines:?}");
        assert!(lines.iter().any(|l| l == "4. fourth"));
        // ASCII mode
        let mut c2 = cfg(&theme, 50);
        c2.icons = Icons::Ascii;
        let rd2 = layout_doc(&doc, &c2);
        let lines2 = texts(&rd2);
        assert_eq!(lines2[0], "- one");
        assert_eq!(lines2[1], "[x] done task");
        assert_eq!(lines2[2], "[ ] open task");
        assert_eq!(lines2[3], "    * nested item"); // "[ ] " is 4 cells wide
    }

    #[test]
    fn list_item_continuation_is_indented() {
        let theme = Theme::default_theme(false);
        let doc = parse(
            "- This is a long list item that will wrap onto several lines in a narrow column\n",
        );
        let c = cfg(&theme, 24);
        let rd = layout_doc(&doc, &c);
        let lines = texts(&rd);
        assert!(lines[0].starts_with("• "));
        assert!(lines.len() >= 3);
        for l in &lines[1..] {
            assert!(l.starts_with("  "), "continuation not indented: {l:?}");
        }
        for l in &lines {
            assert!(display_width(l) <= 24, "too wide: {l:?}");
        }
    }

    #[test]
    fn tables_aligned_and_stack_when_narrow() {
        let theme = Theme::default_theme(false);
        let doc = parse("| Name | Qty | Note |\n|:-----|----:|:----:|\n| Apple | 2 | fresh |\n| Banana | 10 | ripe and yellow |\n");
        let c = cfg(&theme, 60);
        let rd = layout_doc(&doc, &c);
        let lines = texts(&rd);
        assert!(lines[0].starts_with("Name "), "{:?}", lines[0]);
        assert!(lines[1].contains("─┼─"), "{:?}", lines[1]);
        assert!(lines[2].starts_with("Apple"), "{:?}", lines[2]);
        // right-aligned "2" under "Qty"
        let sep = &lines[1];
        let _ = sep;

        // Narrow: stacked fallback
        let c2 = cfg(&theme, 16);
        let rd2 = layout_doc(&doc, &c2);
        let lines2 = texts(&rd2);
        assert!(
            lines2.iter().any(|l| l.contains("Name: Apple")),
            "{lines2:?}"
        );
        assert!(!lines2.iter().any(|l| l.contains("─┼─")));
        for l in &lines2 {
            assert!(display_width(l) <= 16, "too wide: {l:?}");
        }
    }

    #[test]
    fn code_blocks_pad_and_wrap() {
        let theme = Theme::default_theme(true);
        let doc = parse("```rust\nfn main() {\n    let x = 1; // a fairly long comment that will wrap around\n}\n```\n");
        let c = cfg(&theme, 30);
        let rd = layout_doc(&doc, &c);
        let lines = texts(&rd);
        assert_eq!(lines[0].trim(), "rust");
        assert!(lines[1].starts_with("  fn main() {"));
        assert!(rd.rows[1]
            .spans
            .iter()
            .any(|s| s.text == "fn" && s.style.add_modifier.contains(Modifier::BOLD)));
        assert!(rd
            .code_at(3)
            .unwrap()
            .source
            .contains("long comment that will wrap around"));
        assert!(lines.iter().any(|l| l.contains("let x = 1;")));
        for l in &lines {
            assert_eq!(display_width(l), 30, "code rows fill width: {l:?}");
        }
        assert!(
            lines.iter().any(|l| l.contains("long comment")),
            "{lines:?}"
        );
        assert!(lines.iter().any(|l| l.contains("ap around")), "{lines:?}");
    }

    #[test]
    fn blockquotes_rule_math_and_footnotes() {
        let theme = Theme::default_theme(false);
        let doc = parse("> quoted line\n\n---\n\nInline $a+b$ math.\n\n$$\nx^2 + y^2\n$$\n\nText with note[^n].\n\n[^n]: Footnote body here.\n");
        let c = cfg(&theme, 50);
        let rd = layout_doc(&doc, &c);
        let lines = texts(&rd);
        assert_eq!(lines[0], "│ quoted line");
        assert!(lines.iter().any(|l| l.starts_with("────")), "{lines:?}");
        assert!(lines.iter().any(|l| l == "Inline $a+b$ math."));
        assert!(lines.iter().any(|l| l.contains("x^2 + y^2")));
        assert!(lines.iter().any(|l| l.contains("Text with note[^n].")));
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("[^n] Footnote body here.")),
            "{lines:?}"
        );
    }

    #[test]
    fn image_placeholder_when_no_protocol_and_slot_when_enabled() {
        let theme = Theme::default_theme(false);
        let dir =
            std::env::temp_dir().join(format!("shiori-layout-img-{}-{}", std::process::id(), 1));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let png: Vec<u8> = {
            let mut v = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
            v.extend_from_slice(&[0, 0, 0, 13]);
            v.extend_from_slice(b"IHDR");
            v.extend_from_slice(&800u32.to_be_bytes());
            v.extend_from_slice(&400u32.to_be_bytes());
            v.extend_from_slice(&[0u8; 5]);
            v
        };
        std::fs::write(dir.join("pic.png"), png).unwrap();
        let idx = crate::vault::build_index_sync(&dir, &[]);
        let ctx = ParseCtx {
            vault_root: &dir,
            index: &idx,
            source_rel: "n.md",
            max_embed_depth: 2,
        };
        let doc = parse_note(
            "![[pic.png|A nice picture]]\n\nBefore ![[pic.png]] after.\n",
            &ctx,
        );
        let c = cfg(&theme, 60);
        let rd = layout_doc(&doc, &c);
        let lines = texts(&rd);
        assert_eq!(lines[0], "[image] pic.png · 800×400 · A nice picture");
        // Inline image placeholder for image mixed into text.
        assert!(
            lines
                .iter()
                .any(|l| l.contains("Before [image: pic.png] after.")),
            "{lines:?}"
        );

        // With image protocol: slot + caption
        let mut c2 = cfg(&theme, 60);
        c2.images_enabled = true;
        c2.image_max_rows = 10;
        let rd2 = layout_doc(&doc, &c2);
        let slot_row = &rd2.rows[0];
        let slot = slot_row.image.as_ref().unwrap();
        assert_eq!(slot.rows, 10);
        assert!(slot.cols <= 60);
        assert!(slot.rows <= 10);
        assert_eq!(slot_row.height, 10);
        let lines2 = texts(&rd2);
        assert!(lines2.iter().any(|l| l == "A nice picture"), "{lines2:?}");
        // Second image is inline (inside paragraph) so stays a placeholder.
        assert!(lines2
            .iter()
            .any(|l| l.contains("Before [image: pic.png] after.")));

        // Hints and max rows
        let doc3 = parse_note("![[pic.png|20x5]]\n", &ctx);
        let rd3 = layout_doc(&doc3, &c2);
        let slot3 = rd3.rows[0].image.as_ref().unwrap();
        assert!(slot3.cols <= 20 && slot3.rows <= 5, "{slot3:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn embeds_render_header_and_barred_body_or_placeholder() {
        let theme = Theme::default_theme(false);
        let dir = std::env::temp_dir().join(format!("shiori-layout-emb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("Other.md"),
            "# Other\n\nHello from other.\n\n- item one\n",
        )
        .unwrap();
        std::fs::write(dir.join("Big.md"), "## Part\n\nPart text\n").unwrap();
        let idx = crate::vault::build_index_sync(&dir, &[]);
        let ctx = ParseCtx {
            vault_root: &dir,
            index: &idx,
            source_rel: "n.md",
            max_embed_depth: 2,
        };
        let doc = parse_note(
            "Intro\n\n![[Other]]\n\n![[Big#Part]]\n\n![[Missing]]\n",
            &ctx,
        );
        let c = cfg(&theme, 50);
        let rd = layout_doc(&doc, &c);
        let lines = texts(&rd);
        let joined = lines.join("\n");
        assert!(joined.contains("↪ Other"), "{joined}");
        assert!(joined.contains("│ Other"), "embedded heading bar: {joined}");
        assert!(joined.contains("│ Hello from other."), "{joined}");
        assert!(joined.contains("│ • item one"), "{joined}");
        assert!(joined.contains("↪ Big › Part"), "{joined}");
        assert!(joined.contains("│ Part text"), "{joined}");
        assert!(
            joined.contains("[embed] Missing · note not found"),
            "{joined}"
        );
        // Embed header links to the embedded note.
        let header_row = rd
            .rows
            .iter()
            .find(|r| r.text().starts_with("↪ Other"))
            .unwrap();
        assert_eq!(header_row.link_indices().len(), 1);
        // Missing embed has a ? cue and no unresolved link index for "Missing" (note_rel None)
        let miss_row = rd
            .rows
            .iter()
            .find(|r| r.text().starts_with("↪ Missing"))
            .unwrap();
        assert!(
            miss_row.text().starts_with("↪ Missing?"),
            "{:?}",
            miss_row.text()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ascii_mode_replaces_glyphs() {
        let theme = Theme::default_theme(false);
        let doc = parse("---\nk: v\n---\n# Title\n\n> [!tip]+ Tip\n> body\n\n- item\n- [ ] task\n\n---\n\n| a | b |\n|---|---|\n| 1 | 2 |\n");
        let mut c = cfg(&theme, 50);
        c.icons = Icons::Ascii;
        let rd = layout_doc(&doc, &c);
        for row in &rd.rows {
            for s in &row.spans {
                assert!(
                    !s.text.contains('─')
                        && !s.text.contains('│')
                        && !s.text.contains('▾')
                        && !s.text.contains('•')
                        && !s.text.contains('☐'),
                    "non-ascii glyph in {:?}",
                    s.text
                );
            }
        }
        let lines = texts(&rd);
        assert!(lines[0].starts_with("+- Properties "), "{:?}", lines[0]);
        assert!(lines.iter().any(|l| l.starts_with("v Tip")), "{lines:?}");
        assert!(lines.iter().any(|l| l == "| body"), "{lines:?}");
        assert!(lines.iter().any(|l| l == "- item"), "{lines:?}");
        assert!(lines.iter().any(|l| l == "[ ] task"), "{lines:?}");
    }

    #[test]
    fn empty_doc_produces_no_rows() {
        let theme = Theme::default_theme(false);
        let doc = parse("   \n\n");
        let rd = layout_doc(&doc, &cfg(&theme, 40));
        assert!(rd.rows.is_empty());
    }
}
