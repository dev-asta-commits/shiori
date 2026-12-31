//! Terminal rendering: chrome (preview, status bar) and modal overlays.

use crate::app::{
    App, FinderKind, FinderState, HelpState, MessageKind, Modal, PickerState, Preview, MIN_HEIGHT,
    MIN_WIDTH,
};
use crate::config::Borders as CfgBorders;
use crate::images::Placement;
use crate::keys::{Action, Keymap};
use crate::layout::RenderedDoc;
use crate::theme::Role;
use crate::util::{display_width, truncate_cells};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::symbols::border;
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;
use std::time::Instant;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Default)]
pub(crate) struct Progress {
    value: f64,
    from: f64,
    target: f64,
    started: Option<Instant>,
}

impl Progress {
    fn update(&mut self, target: f64, animate: bool, now: Instant) -> f64 {
        if let Some(start) = self.started {
            let t = (now.duration_since(start).as_secs_f64() / 0.12).min(1.);
            self.value = self.target + (self.from - self.target) * (1. - t).powi(3);
            if t >= 1. {
                self.started = None;
            }
        }
        if !animate {
            self.started = None;
            self.value = target;
        } else if target != self.target {
            self.from = self.value;
            self.started = Some(now);
        }
        self.target = target;
        self.value
    }
}

#[test]
fn progress_retargets_during_motion_and_stops() {
    use std::time::Duration;
    let mut progress = Progress::default();
    let now = Instant::now();
    assert_eq!(progress.update(1., true, now), 0.);
    let mid = progress.update(0.5, true, now + Duration::from_millis(50));
    assert!(mid > 0. && mid < 1.);
    assert_eq!(
        progress.update(0.5, true, now + Duration::from_millis(180)),
        0.5
    );
    assert!(progress.started.is_none());
}

impl App {
    pub fn animating(&self) -> bool {
        self.progress.started.is_some()
    }
}

fn draw_progress(app: &mut App, frame: &mut Frame, body: Rect, result: &DrawResult) {
    let count = app.rendered.as_ref().map_or(0, |rd| rd.rows.len());
    if count == 0 {
        app.progress = Progress::default();
        return;
    }
    let target = if count == 1 {
        1.
    } else {
        app.cursor_row.min(count - 1) as f64 / (count - 1) as f64
    };
    // Avoid repeatedly transmitting graphics just to animate a single line.
    let animate = app.cfg.ui.animations && result.placements.is_empty() && app.modal.is_none();
    let fraction = app.progress.update(target, animate, Instant::now());
    let width = body.width as usize - 4;
    let filled = (width as f64 * fraction).round() as usize;
    let (solid, track) = if app.cfg.ui.icons == crate::config::Icons::Ascii {
        ("=", "-")
    } else {
        ("━", "─")
    };
    let line = Line::from(vec![
        Span::styled(solid.repeat(filled), app.theme.style(Role::Accent)),
        Span::styled(track.repeat(width - filled), app.theme.style(Role::Border)),
    ]);
    frame
        .buffer_mut()
        .set_line(body.x + 3, body.y + 1, &line, width as u16);
}

#[derive(Debug, Default)]
pub struct DrawResult {
    pub placements: Vec<Placement>,
    pub cursor: Option<(u16, u16)>,
}

// ---------------------------------------------------------------------------
// Geometry shared with App
// ---------------------------------------------------------------------------

pub fn modal_rect_for(area: Rect) -> Rect {
    let w = ((area.width as u32 * 3 / 4) as u16)
        .clamp(40, 80)
        .min(area.width.saturating_sub(4))
        .max(10);
    let h = ((area.height as u32 * 7 / 10) as u16)
        .clamp(10, 24)
        .min(area.height.saturating_sub(4))
        .max(6);
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 3;
    Rect {
        x,
        y,
        width: w,
        height: h,
    }
}

/// Number of list rows visible inside a modal (used for paging in key handlers).
pub fn modal_page_rows(view_h: u16) -> usize {
    let area = Rect::new(0, 0, 100, view_h);
    let r = modal_rect_for(area);
    r.height.saturating_sub(5).max(1) as usize
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

pub fn spans_width(spans: &[Span]) -> usize {
    spans.iter().map(|s| display_width(&s.content)).sum()
}

fn truncate_spans(spans: Vec<Span<'static>>, width: usize, ascii: bool) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut used = 0usize;
    for s in spans {
        let w = display_width(&s.content);
        if used + w <= width {
            used += w;
            out.push(s);
        } else {
            let rem = width.saturating_sub(used);
            if rem > 0 {
                let t = truncate_cells(&s.content, rem, ascii);
                if !t.is_empty() {
                    out.push(Span::styled(t, s.style));
                }
            }
            break;
        }
    }
    out
}

fn compose_lr(
    left: Vec<Span<'static>>,
    right: Vec<Span<'static>>,
    width: usize,
    ascii: bool,
) -> Line<'static> {
    let mut l = truncate_spans(left, width, ascii);
    let lw = spans_width(&l);
    let r = truncate_spans(right, width, ascii);
    let rw = spans_width(&r);
    let mut out = Vec::new();
    out.extend(l.drain(..));
    if lw + rw + 1 <= width {
        out.push(Span::raw(" ".repeat(width - lw - rw)));
        out.extend(r);
    } else {
        let mut out2 = truncate_spans(out, width.saturating_sub(rw), ascii);
        out2.extend(r);
        return Line::from(out2);
    }
    Line::from(out)
}

fn border_for(app: &App, force: bool) -> (border::Set, bool) {
    // Returns (set, draw_border)
    let ascii = app.cfg.ui.icons == crate::config::Icons::Ascii;
    if ascii {
        return (
            border::Set {
                top_left: "+",
                top_right: "+",
                bottom_left: "+",
                bottom_right: "+",
                vertical_left: "|",
                vertical_right: "|",
                horizontal_top: "-",
                horizontal_bottom: "-",
            },
            true,
        );
    }
    match app.cfg.ui.borders {
        CfgBorders::Rounded => (border::ROUNDED, true),
        CfgBorders::Double => (border::DOUBLE, true),
        CfgBorders::Plain => (border::PLAIN, true),
        CfgBorders::None => {
            if force {
                (border::PLAIN, true)
            } else {
                (border::PLAIN, false)
            }
        }
    }
}

/// Draw a panel (border + titles) and return its inner rect.
fn panel(
    app: &App,
    frame: &mut Frame,
    rect: Rect,
    focused: bool,
    left: Vec<Span<'static>>,
    right: Option<Vec<Span<'static>>>,
    force: bool,
) -> Rect {
    let theme = &app.theme;
    let ascii = app.cfg.ui.icons == crate::config::Icons::Ascii;
    if rect.width == 0 || rect.height == 0 {
        return rect;
    }
    let (set, draw_border) = border_for(app, force);
    let bstyle = if focused {
        theme.style(Role::BorderFocus)
    } else {
        theme.style(Role::Border)
    };
    if !draw_border {
        // Borders::None: render a plain title row and use the rest.
        let title_area = Rect {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: 1,
        };
        let r = right.unwrap_or_default();
        let line = compose_lr(left, r, rect.width as usize, ascii);
        frame.render_widget(Paragraph::new(line), title_area);
        return Rect {
            x: rect.x,
            y: rect.y + 1,
            width: rect.width,
            height: rect.height.saturating_sub(1),
        };
    }
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_set(set)
        .border_style(bstyle)
        .title_top(Line::from(left));
    if let Some(r) = right {
        block = block.title_top(Line::from(r).right_aligned());
    }
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    inner
}

fn pad_to_width(spans: &mut Vec<Span<'static>>, width: usize, style: Style) {
    let used = spans_width(spans);
    if used < width {
        spans.push(Span::styled(" ".repeat(width - used), style));
    }
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

pub fn draw(app: &mut App, frame: &mut Frame) -> DrawResult {
    let area = frame.area();
    app.set_view(area.width, area.height);
    let mut result = DrawResult::default();
    if area.width == 0 || area.height == 0 {
        return result;
    }
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        app.progress = Progress::default();
        draw_too_small(app, frame, area);
        return result;
    }
    app.ensure_layout();

    let width = app.preview_content_width() + 4;
    // The preview reserves three cells on the left and one on the right.
    let offset = ((area.width - width) / 2).saturating_sub(1);
    let body = Rect {
        x: area.x + offset,
        y: area.y,
        width,
        height: area.height - 1,
    };
    let status = Rect {
        x: area.x,
        y: area.y + area.height - 1,
        width: area.width,
        height: 1,
    };

    draw_preview(app, frame, body, &mut result);
    draw_progress(app, frame, body, &result);
    if app.modal.is_none() {
        if let Some(pos) = result.cursor {
            frame.set_cursor_position(pos);
        }
    } else {
        result.cursor = None;
    }
    draw_status(app, frame, status);

    if let Some(modal) = app.modal.clone() {
        result.placements.clear();
        draw_modal(app, frame, area, &modal, &mut result);
    }
    result
}

fn draw_too_small(app: &App, frame: &mut Frame, area: Rect) {
    let theme = &app.theme;
    let ascii = app.cfg.ui.icons == crate::config::Icons::Ascii;
    let sep = if ascii { "x" } else { "×" };
    let lines = vec![
        Line::styled("Terminal too small", theme.style(Role::Error)),
        Line::styled(
            format!(
                "need {}{}{}, have {}{}{}",
                MIN_WIDTH, sep, MIN_HEIGHT, area.width, sep, area.height
            ),
            theme.style(Role::Text),
        ),
        Line::styled(
            "resize, or press q / ctrl+c to quit",
            theme.style(Role::Muted),
        ),
    ];
    let h = lines.len() as u16;
    let y = area.y + area.height.saturating_sub(h) / 2;
    for (i, line) in lines.into_iter().enumerate() {
        let y = y + i as u16;
        if y >= area.y + area.height {
            break;
        }
        let w = display_width(
            &line
                .spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>(),
        ) as u16;
        let x = area.x + area.width.saturating_sub(w) / 2;
        let r = Rect {
            x,
            y,
            width: w.min(area.width),
            height: 1,
        };
        frame.render_widget(Paragraph::new(line), r);
    }
}

// ---------------------------------------------------------------------------
// ---------------------------------------------------------------------------
// Preview
// ---------------------------------------------------------------------------

fn preview_title(app: &App) -> (String, Option<String>) {
    match &app.preview {
        Preview::Empty => ("shiori".to_string(), None),
        Preview::Loading { rel } => (
            app.index
                .as_ref()
                .map(|i| i.title_for(rel))
                .unwrap_or_else(|| rel.clone()),
            Some(rel.clone()),
        ),
        Preview::Note { rel, .. } => (
            app.index
                .as_ref()
                .map(|i| i.title_for(rel))
                .unwrap_or_else(|| rel.clone()),
            Some(rel.clone()),
        ),
        Preview::Other { rel, .. } => (
            app.index
                .as_ref()
                .map(|i| i.title_for(rel))
                .unwrap_or_else(|| rel.clone()),
            Some(rel.clone()),
        ),
        Preview::Error { rel, .. } => (rel.clone(), Some(rel.clone())),
    }
}

fn draw_preview(app: &App, frame: &mut Frame, rect: Rect, result: &mut DrawResult) {
    if rect.width < 6 || rect.height < 2 {
        return;
    }
    let theme = &app.theme;
    let ascii = app.cfg.ui.icons == crate::config::Icons::Ascii;
    let root = Rect {
        x: rect.x + 1,
        y: rect.y,
        width: rect.width.saturating_sub(2),
        height: rect.height,
    };
    let header = Rect {
        x: root.x,
        y: root.y,
        width: root.width,
        height: 1,
    };
    let content = Rect {
        x: root.x,
        y: root.y + 2,
        width: root.width,
        height: root.height.saturating_sub(2),
    };

    // Header row: title + path on the left, state on the right.
    let (title, path) = preview_title(app);
    let title_style = theme.style(Role::Title).add_modifier(Modifier::BOLD);
    let mut left = vec![
        Span::styled("  ", Style::default()),
        Span::styled(
            truncate_cells(&title, root.width as usize, ascii),
            title_style,
        ),
    ];
    if let Some((dir, _)) = path.as_deref().and_then(|p| p.rsplit_once('/')) {
        left.push(Span::styled(format!("  / {dir}"), theme.style(Role::Muted)));
    }
    let mut right: Vec<Span<'static>> = Vec::new();
    if let Some((d, t)) = app.indexing {
        let txt = if t > 0 {
            format!("Indexing {d}/{t}")
        } else {
            "Indexing…".to_string()
        };
        right.push(Span::styled(txt, theme.style(Role::Warning)));
    } else if let Some(name) = app.vault.file_name() {
        let label = truncate_cells(&name.to_string_lossy(), root.width as usize / 3, ascii);
        right.push(Span::styled(label, theme.style(Role::Muted)));
    }
    let header_line = compose_lr(left, right, header.width as usize, ascii);
    frame.render_widget(Paragraph::new(header_line), header);

    match &app.preview {
        Preview::Empty => {
            let mut lines: Vec<Line<'static>> = Vec::new();
            if let Some((d, t)) = app.indexing {
                lines.push(Line::styled(
                    "Indexing vault…",
                    theme.style(Role::Text).add_modifier(Modifier::BOLD),
                ));
                if t > 0 {
                    lines.push(Line::styled(
                        format!("{d} of {t} files scanned"),
                        theme.style(Role::Muted),
                    ));
                }
            } else if let Some(index) = &app.index {
                if index.files.is_empty() {
                    lines.push(Line::styled(
                        "Vault is empty".to_string(),
                        theme.style(Role::Heading3),
                    ));
                    lines.push(Line::styled(String::new(), theme.style(Role::Text)));
                    lines.push(Line::styled(
                        format!(
                            "Create a Markdown note in {} and press R to refresh.",
                            app.vault.display()
                        ),
                        theme.style(Role::Muted),
                    ));
                } else {
                    lines.push(Line::styled(
                        "No notes yet".to_string(),
                        theme.style(Role::Heading3),
                    ));
                    lines.push(Line::styled(String::new(), theme.style(Role::Text)));
                    lines.push(Line::styled(
                        "This vault has no Markdown notes. Press / to browse files.",
                        theme.style(Role::Muted),
                    ));
                }
            } else {
                lines.push(Line::styled("Indexing vault…", theme.style(Role::Muted)));
            }
            let p = Paragraph::new(Text::from(lines)).wrap(Wrap { trim: false });
            frame.render_widget(p, content);
        }
        Preview::Loading { .. } => {
            let p = Paragraph::new(Line::styled("Loading…", theme.style(Role::Muted)));
            frame.render_widget(p, content);
        }
        Preview::Other { rel, size } => {
            let size_text = match size {
                Some(n) if *n >= 1024 * 1024 => format!("{:.1} MB", *n as f64 / (1024.0 * 1024.0)),
                Some(n) if *n >= 1024 => format!("{:.1} KB", *n as f64 / 1024.0),
                Some(n) => format!("{n} bytes"),
                None => "unknown".to_string(),
            };
            let edit_key = app
                .keymap
                .key_label(Action::Edit)
                .unwrap_or_else(|| "ctrl+e".into());
            let lines = vec![
                Line::styled(
                    "No preview for this file".to_string(),
                    theme.style(Role::Heading3),
                ),
                Line::styled(String::new(), theme.style(Role::Text)),
                Line::styled(format!("Path: {rel}"), theme.style(Role::Text)),
                Line::styled(format!("Size: {size_text}"), theme.style(Role::Muted)),
                Line::styled(String::new(), theme.style(Role::Text)),
                Line::styled(
                    format!("Press {} to open it in your editor.", edit_key),
                    theme.style(Role::Muted),
                ),
            ];
            frame.render_widget(
                Paragraph::new(Text::from(lines)).wrap(Wrap { trim: false }),
                content,
            );
        }
        Preview::Error { rel, message } => {
            let lines = vec![
                Line::styled(format!("Could not open {rel}"), theme.style(Role::Error)),
                Line::styled(String::new(), theme.style(Role::Text)),
                Line::styled(message.clone(), theme.style(Role::Text)),
            ];
            frame.render_widget(
                Paragraph::new(Text::from(lines)).wrap(Wrap { trim: false }),
                content,
            );
        }
        Preview::Note { .. } => {
            let Some(rd) = &app.rendered else {
                frame.render_widget(
                    Paragraph::new(Line::styled("Loading…", theme.style(Role::Muted))),
                    content,
                );
                return;
            };
            if rd.rows.is_empty() {
                frame.render_widget(
                    Paragraph::new(Line::styled("(empty note)", theme.style(Role::Muted))),
                    content,
                );
                return;
            }
            draw_note_rows(app, frame, content, rd, result);
        }
    }
}

fn draw_code_frame(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    code: &crate::layout::CodeRegion,
    idx: usize,
    row: &crate::layout::RRow,
) {
    let ascii = app.cfg.ui.icons == crate::config::Icons::Ascii;
    let borders = app.cfg.ui.borders;
    let boxed = borders != CfgBorders::None;
    let header = idx == code.rows.start;
    let width = (area.width as usize).saturating_sub(code.indent);
    if width < 6 || (!boxed && !header) {
        return;
    }
    let x = area.x + code.indent as u16;
    let y = area.y;
    let (tl, tr, bl, br, h, v) = crate::layout::border_chars(borders, ascii);
    let base = app.theme.style(Role::CodeBlock);
    let edge = base.patch(app.theme.style(Role::Border));
    let buf = frame.buffer_mut();
    if !header {
        if idx + 1 == code.rows.end {
            let rule = h.to_string().repeat(width - 2);
            buf.set_string(x, y, format!("{bl}{rule}{br}"), edge);
        } else {
            buf.set_string(x, y, v.to_string(), edge);
            buf.set_string(area.right() - 1, y, v.to_string(), edge);
        }
        return;
    }
    let label = row.spans.last().map_or("text", |s| s.text.trim());
    let mut used = 2 + display_width(label);
    if boxed {
        let rule = h.to_string().repeat(width - 2);
        buf.set_string(x, y, format!("{tl}{rule}{tr}"), edge);
        buf.set_string(
            x + 2,
            y,
            format!(" {label} "),
            base.patch(app.theme.style(Role::Accent))
                .add_modifier(Modifier::BOLD),
        );
        used += 2;
    }
    if let Some(key) = app.keymap.key_label(Action::Yank) {
        let icon = if ascii { "" } else { "⧉ " };
        let hint = format!(" {icon}copy [{key}] ");
        let w = display_width(&hint);
        if used + w + 3 <= width {
            buf.set_string(
                area.right() - w as u16 - 2,
                y,
                hint,
                base.patch(app.theme.style(Role::HintKey)),
            );
        }
    }
}

fn draw_note_rows(
    app: &App,
    frame: &mut Frame,
    content: Rect,
    rd: &RenderedDoc,
    result: &mut DrawResult,
) {
    let theme = &app.theme;
    let ascii = app.cfg.ui.icons == crate::config::Icons::Ascii;
    let content_x = content.x + 2;
    let content_w = content.width.saturating_sub(2) as u16;
    if content_w == 0 || content.height == 0 {
        return;
    }
    let bottom = content.y + content.height;
    let mut y = content.y;
    let mut idx = app.scroll_row;
    while idx < rd.rows.len() && y < bottom {
        let row = &rd.rows[idx];
        let h = row.height.max(1);
        let is_cursor = idx == app.cursor_row;
        if is_cursor {
            let col = crate::visual::clamp_col(rd, idx, app.cursor_col);
            let dx = row
                .text()
                .graphemes(true)
                .take(col)
                .map(display_width)
                .sum::<usize>()
                .min(content_w as usize - 1);
            result.cursor = Some((
                if row.image.is_some() {
                    content_x - 1
                } else {
                    content_x + dx as u16
                },
                y,
            ));
        }
        if let Some(slot) = &row.image {
            let fits = (y as u32 + slot.rows as u32) <= bottom as u32 && slot.rows > 0;
            let indent = slot.indent.min(content_w);
            let avail = content_w.saturating_sub(indent);
            let cols = slot.cols.min(avail);
            if fits && cols > 0 {
                result.placements.push(Placement {
                    rect: Rect {
                        x: content_x + indent,
                        y,
                        width: cols,
                        height: slot.rows,
                    },
                    abs: slot.abs.clone(),
                });
            } else if !fits {
                // Partially visible image: show a textual hint instead of a clipped placement.
                let txt = if slot.alt.is_empty() {
                    format!(
                        "[image] {}",
                        slot.rel.clone().unwrap_or_else(|| "image".into())
                    )
                } else {
                    format!("[image] {}", slot.alt)
                };
                let maxw = content_w.saturating_sub(indent) as usize;
                frame.buffer_mut().set_stringn(
                    content_x + indent,
                    y,
                    truncate_cells(&txt, maxw, ascii),
                    maxw,
                    theme.style(Role::ImagePlaceholder),
                );
            }
            y = y.saturating_add(h);
            idx += 1;
            continue;
        }
        let spans: Vec<Span> = row
            .spans
            .iter()
            .map(|s| Span::styled(s.text.clone(), s.style))
            .collect();
        let line = Line::from(spans);
        frame.buffer_mut().set_line(content_x, y, &line, content_w);
        if let Some(code) = rd.code_at(idx) {
            draw_code_frame(
                app,
                frame,
                Rect::new(content_x, y, content_w, 1),
                code,
                idx,
                row,
            );
        }
        if let Some(v) = &app.visual {
            if let Some(range) = v.range(rd, app.cursor_row, idx) {
                let text = row.text();
                let text = text.trim_end();
                let x_at = |n| {
                    text.graphemes(true)
                        .take(n)
                        .map(display_width)
                        .sum::<usize>()
                        .min(content_w as usize) as u16
                };
                let x = x_at(range.start);
                let end = x_at(range.end).max(x + 1).min(content_w);
                frame.buffer_mut().set_style(
                    Rect::new(content_x + x, y, end - x, 1),
                    theme.style(Role::Selection),
                );
            }
        }
        y += 1;
        idx += 1;
    }
}

// ---------------------------------------------------------------------------
// Status bar
// ---------------------------------------------------------------------------

type Hint = (Action, &'static str);
const COPY_CODE: Hint = (Action::Yank, "copy code");
const FOLLOW: Hint = (Action::Activate, "follow link");

fn context_hint(app: &App) -> Option<Hint> {
    let rd = app.rendered.as_ref()?;
    let row = rd.rows.get(app.cursor_row)?;
    if rd.code_at(app.cursor_row).is_some() {
        return Some(COPY_CODE);
    }
    if let Some(info) = row.toggle.and_then(|id| rd.toggles.get(id)) {
        return Some((
            Action::Activate,
            if info.collapsed { "expand" } else { "collapse" },
        ));
    }
    if !row.link_indices().is_empty() {
        return Some(FOLLOW);
    }
    None
}

fn hint_spans(app: &App, (action, label): Hint) -> Option<Vec<Span<'static>>> {
    Some(vec![
        Span::styled(
            app.keymap.key_label(action)?,
            app.theme.style(Role::HintKey),
        ),
        Span::styled(format!(" {label}"), app.theme.style(Role::HintText)),
    ])
}

fn build_hints(app: &App, budget: usize, ascii: bool) -> Vec<Span<'static>> {
    let theme = &app.theme;
    let sep = if ascii { " | " } else { " ⋅ " };
    let groups: &[Hint] = if app.visual.is_some() {
        &[
            (Action::Yank, "copy"),
            (Action::Cancel, "cancel"),
            (Action::Help, "help"),
        ]
    } else {
        &[
            (Action::Edit, "edit"),
            (Action::Find, "find"),
            (Action::Visual, "select"),
            (Action::Outline, "outline"),
            (Action::Help, "help"),
        ]
    };
    let sep_style = theme.style(Role::Muted);

    // Build renderable groups (skipping unbound actions).
    let mut rendered: Vec<_> = groups
        .iter()
        .filter_map(|&hint| hint_spans(app, hint))
        .collect();
    let sep_w = display_width(sep);
    // Preserve the last hint (normally help) at narrow widths.
    loop {
        let total: usize = rendered.iter().map(|g| spans_width(g)).sum::<usize>()
            + sep_w * rendered.len().saturating_sub(1);
        if total <= budget || rendered.len() <= 1 {
            break;
        }
        // Remove the second-to-last hint (keep help pinned at the end).
        rendered.remove(rendered.len() - 2);
    }
    let mut out: Vec<Span<'static>> = Vec::new();
    for (i, g) in rendered.into_iter().enumerate() {
        if i > 0 {
            out.push(Span::styled(sep, sep_style));
        }
        out.extend(g);
    }
    out
}

fn draw_status(app: &App, frame: &mut Frame, rect: Rect) {
    let theme = &app.theme;
    let ascii = app.cfg.ui.icons == crate::config::Icons::Ascii;
    let width = rect.width as usize;
    let right = if let Some(modal) = &app.modal {
        let label = match modal {
            Modal::Finder(f) if f.grep => "Grep",
            Modal::Finder(_) => "Find",
            Modal::Picker(_) => "List",
            Modal::Help(_) => "Help",
        };
        vec![Span::styled(label, theme.style(Role::HintText))]
    } else if let Some(v) = &app.visual {
        let mode = if v.line { "VISUAL LINE" } else { "VISUAL" };
        vec![Span::styled(
            format!(" {mode} {} ", app.cursor_row.abs_diff(v.anchor.0) + 1),
            theme.style(Role::Selection),
        )]
    } else {
        context_hint(app)
            .and_then(|hint| hint_spans(app, hint))
            .unwrap_or_default()
    };

    let left: Vec<Span<'static>> = if let Some(msg) = &app.message {
        let (role, prefix) = match msg.kind {
            MessageKind::Info => (Role::Accent, if ascii { "i " } else { "⋅ " }),
            MessageKind::Success => (Role::Success, if ascii { "ok " } else { "✓ " }),
            MessageKind::Error => (Role::Error, if ascii { "! " } else { "✗ " }),
        };
        let style = theme.style(role);
        let mut v = vec![
            Span::styled(prefix.to_string(), style),
            Span::styled(msg.text.clone(), style),
        ];
        if msg.kind == MessageKind::Error {
            let key = app
                .keymap
                .key_label(Action::Cancel)
                .unwrap_or_else(|| "esc".into());
            v.push(Span::styled(
                format!("  [{key} dismiss]"),
                theme.style(Role::HintText),
            ));
        }
        v
    } else {
        // Reserve the widest contextual binding even on rows with no action.
        let reserved = [COPY_CODE, FOLLOW]
            .into_iter()
            .filter_map(|hint| hint_spans(app, hint))
            .map(|spans| spans_width(&spans))
            .fold(spans_width(&right), usize::max);
        let budget = width.saturating_sub(reserved + 2);
        build_hints(app, budget, ascii)
    };
    let line = compose_lr(left, right, width, ascii);
    frame.render_widget(Paragraph::new(line), rect);
}

// ---------------------------------------------------------------------------
// Modals
// ---------------------------------------------------------------------------

fn highlighted_label(label: &str, indices: &[usize], base: Style, hi: Style) -> Vec<Span<'static>> {
    if indices.is_empty() {
        return vec![Span::styled(label.to_string(), base)];
    }
    let idx_set: std::collections::HashSet<usize> = indices.iter().copied().collect();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut buf = String::new();
    let mut buf_hi = false;
    for (i, ch) in label.chars().enumerate() {
        let is_hi = idx_set.contains(&i);
        if is_hi != buf_hi && !buf.is_empty() {
            spans.push(Span::styled(
                std::mem::take(&mut buf),
                if buf_hi { hi } else { base },
            ));
        }
        buf_hi = is_hi;
        buf.push(ch);
    }
    if !buf.is_empty() {
        spans.push(Span::styled(buf, if buf_hi { hi } else { base }));
    }
    spans
}

fn modal_block(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    title: &str,
    right: Option<String>,
) -> (Rect, Rect) {
    let theme = &app.theme;
    let rect = modal_rect_for(area);
    frame.render_widget(Clear, rect);
    let left = vec![Span::styled(
        format!(" {} ", title),
        theme.style(Role::Title).add_modifier(Modifier::UNDERLINED),
    )];
    let right_spans =
        right.map(|r| vec![Span::styled(format!(" {} ", r), theme.style(Role::Muted))]);
    let outer = panel(app, frame, rect, true, left, right_spans, true);
    let footer = if outer.height >= 2 {
        Rect {
            x: outer.x,
            y: outer.y + outer.height - 1,
            width: outer.width,
            height: 1,
        }
    } else {
        Rect {
            x: outer.x,
            y: outer.y,
            width: 0,
            height: 0,
        }
    };
    let body = Rect {
        x: outer.x,
        y: outer.y,
        width: outer.width,
        height: outer.height.saturating_sub(1),
    };
    (body, footer)
}

fn modal_footer(app: &App, frame: &mut Frame, rect: Rect, hints: &str) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let line = compose_lr(
        vec![Span::styled(
            hints.to_string(),
            app.theme.style(Role::HintText),
        )],
        Vec::new(),
        rect.width as usize,
        app.cfg.ui.icons == crate::config::Icons::Ascii,
    );
    frame.render_widget(Paragraph::new(line), rect);
}

fn draw_modal(app: &App, frame: &mut Frame, area: Rect, modal: &Modal, result: &mut DrawResult) {
    match modal {
        Modal::Finder(f) => draw_finder(app, frame, area, f, result),
        Modal::Picker(p) => draw_picker(app, frame, area, p),
        Modal::Help(h) => draw_help(app, frame, area, h),
    }
}

fn draw_finder(app: &App, frame: &mut Frame, area: Rect, f: &FinderState, result: &mut DrawResult) {
    let theme = &app.theme;
    let ascii = app.cfg.ui.icons == crate::config::Icons::Ascii;
    let is_tag = !f.grep && f.query.starts_with('#');
    let title = if f.grep {
        "Grep vault"
    } else if is_tag {
        "Tags"
    } else {
        "Find notes"
    };
    let right = if f.grep {
        if f.searching.is_some() {
            "Searching...".into()
        } else if f.total == crate::vault::GREP_LIMIT {
            format!("First {} hits", f.total)
        } else if f
            .items
            .iter()
            .any(|i| matches!(&i.kind, FinderKind::Grep(h) if h.property.is_some()))
        {
            format!("{} {}", f.total, if f.total == 1 { "hit" } else { "hits" })
        } else if f.total == 1 {
            "1 line".into()
        } else {
            format!("{} lines", f.total)
        }
    } else if is_tag {
        format!("{} tags", f.total)
    } else if f.total == f.items.len() {
        format!(
            "{} {}",
            f.total,
            if f.total == 1 { "note" } else { "notes" }
        )
    } else {
        format!("{} of {}", f.items.len(), f.total)
    };
    let (body, footer) = modal_block(app, frame, area, title, Some(right));
    if body.width == 0 || body.height == 0 {
        return;
    }
    let buf = frame.buffer_mut();
    // Query row.
    let prompt = if ascii { "> " } else { "› " };
    let prompt_style = theme.style(Role::Accent).add_modifier(Modifier::BOLD);
    let max_query_w = body.width.saturating_sub(2) as usize;
    let query_w = display_width(&f.query);
    let shown_query = if query_w <= max_query_w {
        f.query.clone()
    } else {
        // Keep the tail of the query visible.
        let mut chars: Vec<char> = f.query.chars().collect();
        let mut width = 0usize;
        let mut start = chars.len();
        while start > 0 {
            let cw = unicode_width::UnicodeWidthChar::width(chars[start - 1]).unwrap_or(0);
            if width + cw > max_query_w {
                break;
            }
            width += cw;
            start -= 1;
        }
        let s: String = chars.drain(start..).collect();
        s
    };
    buf.set_stringn(body.x, body.y, prompt, 2, prompt_style);
    buf.set_stringn(
        body.x + 2,
        body.y,
        &shown_query,
        max_query_w,
        theme.style(Role::Text),
    );
    let cursor_x = body.x + 2 + display_width(&shown_query) as u16;
    let cursor_x = cursor_x.min(body.x + body.width.saturating_sub(1));
    frame.set_cursor_position((cursor_x, body.y));
    result.cursor = Some((cursor_x, body.y));
    if body.height >= 2 {
        // Separator under the query.
        let h = if ascii { "-" } else { "─" };
        let sep = h.repeat(body.width as usize);
        frame.buffer_mut().set_stringn(
            body.x,
            body.y + 1,
            sep,
            body.width as usize,
            theme.style(Role::Border),
        );
    }
    let page = body.height.saturating_sub(2) as usize;
    let list_y = body.y + 2;
    if page == 0 {
        modal_footer(
            app,
            frame,
            footer,
            if ascii {
                "enter open | esc cancel"
            } else {
                "enter open ⋅ esc cancel"
            },
        );
        return;
    }
    if f.items.is_empty() {
        let msg = if let Some(err) = &f.error {
            err.as_str()
        } else if f.grep && f.query.is_empty() {
            if app.cfg.general.grep_properties {
                "Text, regex, tag: or alias:"
            } else {
                "Type text or a regular expression"
            }
        } else if f.searching.is_some() {
            "Searching Markdown files..."
        } else if is_tag {
            "No tags match"
        } else if f.query.is_empty() {
            "No notes in vault"
        } else {
            "No matches"
        };
        frame.buffer_mut().set_stringn(
            body.x,
            list_y,
            msg,
            body.width as usize,
            theme.style(Role::Muted),
        );
    } else {
        let sel = f.selected.min(f.items.len() - 1);
        let mut start = f.scroll.min(f.items.len().saturating_sub(page));
        if sel < start {
            start = sel;
        }
        if sel >= start + page {
            start = sel + 1 - page;
        }
        let sel_style = theme.style(Role::Selection);
        let hi_style = theme
            .style(Role::Accent)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
        for (row, (i, item)) in f
            .items
            .iter()
            .enumerate()
            .skip(start)
            .take(page)
            .enumerate()
        {
            let y = list_y + row as u16;
            let selected = i == sel;
            let base = if selected {
                sel_style
            } else {
                theme.style(Role::Text)
            };
            let hi = if selected && f.grep {
                sel_style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else if selected {
                sel_style
            } else {
                hi_style
            };
            let mut spans = highlighted_label(&item.label, &item.label_idx, base, hi);
            let mut right_spans: Vec<Span<'static>> = Vec::new();
            match (&item.kind, item.count) {
                (FinderKind::Grep(hit), _) => {
                    let path = truncate_cells(&hit.rel, body.width as usize / 3, ascii);
                    spans.insert(
                        0,
                        Span::styled(
                            format!("{path}:{}  ", hit.line),
                            if selected {
                                sel_style
                            } else {
                                theme.style(Role::Muted)
                            },
                        ),
                    );
                }
                (FinderKind::Tag(_), Some(c)) => {
                    right_spans.push(Span::styled(
                        format!("{} {}", c, if c == 1 { "note" } else { "notes" }),
                        if selected {
                            sel_style
                        } else {
                            theme.style(Role::Muted)
                        },
                    ));
                }
                _ => {
                    if !item.sub.is_empty() {
                        spans.push(Span::styled(
                            format!("  {}", item.sub),
                            if selected {
                                sel_style
                            } else {
                                theme.style(Role::Muted)
                            },
                        ));
                    }
                }
            }
            let mut line_spans = truncate_spans(spans, body.width as usize, ascii);
            let rw = spans_width(&right_spans);
            let lw = spans_width(&line_spans);
            if lw + rw + 1 <= body.width as usize {
                line_spans.push(Span::styled(
                    " ".repeat(body.width as usize - lw - rw),
                    if selected {
                        sel_style
                    } else {
                        Style::default()
                    },
                ));
                line_spans.extend(right_spans);
            } else {
                line_spans = truncate_spans(line_spans, body.width as usize, ascii);
            }
            pad_to_width(
                &mut line_spans,
                body.width as usize,
                if selected {
                    sel_style
                } else {
                    Style::default()
                },
            );
            let line = Line::from(line_spans);
            frame.buffer_mut().set_line(body.x, y, &line, body.width);
        }
    }
    let hints = if ascii {
        "up/down move | enter open | esc cancel"
    } else {
        "↑↓ move ⋅ enter open ⋅ esc cancel"
    };
    modal_footer(app, frame, footer, hints);
}

fn draw_picker(app: &App, frame: &mut Frame, area: Rect, p: &PickerState) {
    let theme = &app.theme;
    let ascii = app.cfg.ui.icons == crate::config::Icons::Ascii;
    let (body, footer) = modal_block(
        app,
        frame,
        area,
        &p.title,
        Some(format!("{}", p.items.len())),
    );
    if body.width == 0 || body.height == 0 {
        return;
    }
    let page = body.height as usize;
    if p.items.is_empty() {
        frame.buffer_mut().set_stringn(
            body.x,
            body.y,
            "Nothing here",
            body.width as usize,
            theme.style(Role::Muted),
        );
    } else {
        let sel = p.selected.min(p.items.len() - 1);
        let mut start = p.scroll.min(p.items.len().saturating_sub(page));
        if sel < start {
            start = sel;
        }
        if sel >= start + page {
            start = sel + 1 - page;
        }
        let sel_style = theme.style(Role::Selection);
        for (row, (i, item)) in p
            .items
            .iter()
            .enumerate()
            .skip(start)
            .take(page)
            .enumerate()
        {
            let y = body.y + row as u16;
            let selected = i == sel;
            let base = if selected {
                sel_style
            } else {
                theme.style(Role::Text)
            };
            let mut spans = vec![Span::styled(
                item.label.clone(),
                base.add_modifier(Modifier::BOLD),
            )];
            if !item.sub.is_empty() {
                spans.push(Span::styled(
                    format!("  {}", item.sub),
                    if selected {
                        sel_style
                    } else {
                        theme.style(Role::Muted)
                    },
                ));
            }
            let mut spans = truncate_spans(spans, body.width as usize, ascii);
            pad_to_width(
                &mut spans,
                body.width as usize,
                if selected {
                    sel_style
                } else {
                    Style::default()
                },
            );
            let line = Line::from(spans);
            frame.buffer_mut().set_line(body.x, y, &line, body.width);
        }
    }
    let hints = if ascii {
        "up/down move | enter select | esc close"
    } else {
        "↑↓ move ⋅ enter select ⋅ esc close"
    };
    modal_footer(app, frame, footer, hints);
}

/// Lines shown in the help modal, derived from the effective keymap.
pub fn help_lines(app: &App) -> Vec<Line<'static>> {
    let theme = &app.theme;
    let keymap: &Keymap = &app.keymap;
    let ascii = app.cfg.ui.icons == crate::config::Icons::Ascii;
    let categories = ["General", "Actions", "Reading", "Navigation", "Movement"];
    let key_col = 20usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    for cat in categories {
        let actions: Vec<Action> = Action::ALL
            .iter()
            .copied()
            .filter(|a| a.category() == cat)
            .collect();
        if actions.is_empty() {
            continue;
        }
        lines.push(Line::styled(
            format!("{cat}"),
            theme
                .style(Role::Accent)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        ));
        for action in actions {
            let keys = keymap.key_labels(action);
            let keys = truncate_cells(&keys, key_col.saturating_sub(1), ascii);
            let pad = key_col.saturating_sub(display_width(&keys));
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(keys, theme.style(Role::HintKey)),
                Span::raw(" ".repeat(pad)),
                Span::styled(action.description().to_string(), theme.style(Role::Text)),
            ]));
        }
        if cat == "Reading" {
            for hint in [
                "  Visual: h/j/k/l move, w/b/e words, o swap ends",
                "  0 / ^ / $ start, first text, end; g / G top, bottom",
            ] {
                lines.push(Line::styled(hint, theme.style(Role::HintText)));
            }
        }
        if cat == "General" {
            let note_style = theme.style(Role::HintText);
            let arrow = if ascii { "up/down" } else { "↑↓" };
            let dot = if ascii { " | " } else { " ⋅ " };
            lines.push(Line::styled(
                format!("  Finders: type to filter{dot}{arrow} or Ctrl+N/P move{dot}Enter open{dot}Esc cancel"),
                note_style,
            ));
            lines.push(Line::styled(
                "  Prefix a finder query with # to search tags instead of notes.",
                note_style,
            ));
            lines.push(Line::styled(
                format!("  Lists: {arrow} or j/k move{dot}PgUp/PgDn page{dot}Enter select{dot}Esc cancel"),
                note_style,
            ));
        }
        lines.push(Line::raw(""));
    }
    lines
}

fn draw_help(app: &App, frame: &mut Frame, area: Rect, h: &HelpState) {
    let ascii = app.cfg.ui.icons == crate::config::Icons::Ascii;
    let (body, footer) = modal_block(
        app,
        frame,
        area,
        "Help",
        Some(format!("shiori {}", env!("CARGO_PKG_VERSION"))),
    );
    if body.width == 0 || body.height == 0 {
        return;
    }
    let lines = help_lines(app);
    let page = body.height as usize;
    let max_scroll = lines.len().saturating_sub(page);
    let start = h.scroll.min(max_scroll);
    let visible: Vec<Line> = lines.into_iter().skip(start).take(page).collect();
    frame.render_widget(Paragraph::new(Text::from(visible)), body);
    let sep = if ascii { " | " } else { " ⋅ " };
    let foot = format!(
        "config: {}{}vault: {}",
        app.config_path.display(),
        sep,
        app.vault.display()
    );
    modal_footer(
        app,
        frame,
        footer,
        &truncate_cells(&foot, footer.width as usize, ascii),
    );
}
