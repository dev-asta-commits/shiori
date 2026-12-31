//! Obsidian-flavoured markdown → document AST, with YAML frontmatter, callouts,
//! highlights, inline tags, wikilinks, note embeds and local images.

use crate::images::probe_file;
use crate::theme::CalloutColor;
use crate::util::{file_ext_lower, file_name, file_stem, normalize_rel};
use crate::vault::VaultIndex;
use pulldown_cmark::{
    Alignment, CodeBlockKind, Event, HeadingLevel, LinkType, Options, Parser, Tag,
};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const IMAGE_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "avif", "tiff", "tif",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Property {
    pub key: String,
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Doc {
    pub properties: Vec<Property>,
    pub fm_error: Option<String>,
    pub blocks: Vec<Block>,
}

impl Doc {
    /// Create a doc with a single image block (used when previewing image files).
    pub fn image_only(img: ImageBlock) -> Doc {
        Doc {
            properties: Vec::new(),
            fm_error: None,
            blocks: vec![Block::Image(img)],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading {
        level: u8,
        inlines: Vec<Inline>,
        slug: String,
    },
    Paragraph(Vec<Inline>),
    Code {
        lang: Option<String>,
        lines: Vec<String>,
        highlights: crate::syntax::Highlights,
    },
    Quote(Vec<Block>),
    Callout(Callout),
    List(ListBlock),
    Table(TableBlock),
    Image(ImageBlock),
    Embed(EmbedBlock),
    Rule,
    Html(String),
    Footnote {
        label: String,
        blocks: Vec<Block>,
    },
    Placeholder(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListBlock {
    pub ordered: bool,
    pub start: u64,
    pub items: Vec<ListItem>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListItem {
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TableBlock {
    pub align: Vec<Alignment>,
    pub header: Vec<Vec<Inline>>,
    pub rows: Vec<Vec<Vec<Inline>>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImageBlock {
    /// Vault-relative path when resolved.
    pub rel: Option<String>,
    pub abs: Option<PathBuf>,
    /// Display name (file name or alt text).
    pub name: String,
    /// Caption / alt text shown below the image; empty if none.
    pub alt: String,
    pub dims: Option<(u32, u32)>,
    pub width_hint: Option<u16>,
    pub height_hint: Option<u16>,
    pub remote: bool,
    /// If set, the image is rendered as a text placeholder with this reason.
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EmbedBlock {
    /// Display target, e.g. `Note#Heading`.
    pub target: String,
    pub note_rel: Option<String>,
    pub note_title: Option<String>,
    pub heading: Option<String>,
    pub blocks: Option<Vec<Block>>,
    /// Reason text when the embed cannot be shown inline.
    pub placeholder: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fold {
    Default,
    Open,
    Closed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Callout {
    pub kind: CalloutKind,
    pub title: Vec<Inline>,
    pub fold: Fold,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CalloutKind {
    Note,
    Abstract,
    Info,
    Todo,
    Tip,
    Important,
    Success,
    Question,
    Warning,
    Failure,
    Danger,
    Bug,
    Example,
    Quote,
    Unknown(String),
}

impl CalloutKind {
    pub fn from_raw(raw: &str) -> CalloutKind {
        match raw.to_ascii_lowercase().as_str() {
            "note" => CalloutKind::Note,
            "abstract" | "summary" | "tldr" => CalloutKind::Abstract,
            "info" => CalloutKind::Info,
            "todo" => CalloutKind::Todo,
            "tip" | "hint" => CalloutKind::Tip,
            "important" => CalloutKind::Important,
            "success" | "check" | "done" => CalloutKind::Success,
            "question" | "help" | "faq" => CalloutKind::Question,
            "warning" | "caution" | "attention" => CalloutKind::Warning,
            "failure" | "fail" | "missing" => CalloutKind::Failure,
            "danger" | "error" => CalloutKind::Danger,
            "bug" => CalloutKind::Bug,
            "example" => CalloutKind::Example,
            "quote" | "cite" => CalloutKind::Quote,
            other => CalloutKind::Unknown(other.to_string()),
        }
    }

    pub fn label(&self) -> String {
        match self {
            CalloutKind::Note => "Note".into(),
            CalloutKind::Abstract => "Abstract".into(),
            CalloutKind::Info => "Info".into(),
            CalloutKind::Todo => "Todo".into(),
            CalloutKind::Tip => "Tip".into(),
            CalloutKind::Important => "Important".into(),
            CalloutKind::Success => "Success".into(),
            CalloutKind::Question => "Question".into(),
            CalloutKind::Warning => "Warning".into(),
            CalloutKind::Failure => "Failure".into(),
            CalloutKind::Danger => "Danger".into(),
            CalloutKind::Bug => "Bug".into(),
            CalloutKind::Example => "Example".into(),
            CalloutKind::Quote => "Quote".into(),
            CalloutKind::Unknown(raw) => {
                let mut c = raw.chars();
                match c.next() {
                    Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                    None => "Note".into(),
                }
            }
        }
    }

    pub fn color(&self) -> CalloutColor {
        match self {
            CalloutKind::Note => CalloutColor::Note,
            CalloutKind::Abstract | CalloutKind::Info | CalloutKind::Todo => CalloutColor::Info,
            CalloutKind::Tip | CalloutKind::Important => CalloutColor::Tip,
            CalloutKind::Success => CalloutColor::Success,
            CalloutKind::Question => CalloutColor::Question,
            CalloutKind::Warning => CalloutColor::Warning,
            CalloutKind::Failure | CalloutKind::Danger | CalloutKind::Bug => CalloutColor::Danger,
            CalloutKind::Example => CalloutColor::Example,
            CalloutKind::Quote => CalloutColor::Quote,
            CalloutKind::Unknown(_) => CalloutColor::Note,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LinkTarget {
    Note {
        target: String,
        resolved: Option<String>,
        heading: Option<String>,
    },
    Anchor {
        heading: String,
    },
    External(String),
    Tag(String),
    File {
        target: String,
        resolved: Option<String>,
    },
}

impl LinkTarget {
    pub fn is_resolved(&self) -> bool {
        match self {
            LinkTarget::Note { resolved, .. } => resolved.is_some(),
            LinkTarget::File { resolved, .. } => resolved.is_some(),
            _ => true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fmt {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub highlight: bool,
    pub code: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StyledText {
    pub text: String,
    pub fmt: Fmt,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    Text(StyledText),
    Link {
        children: Vec<Inline>,
        target: LinkTarget,
    },
    Math {
        tex: String,
        display: bool,
    },
    Break,
    Footnote(String),
    Image(Box<ImageBlock>),
    Embed(Box<EmbedBlock>),
}

impl Inline {
    pub fn text(s: impl Into<String>) -> Inline {
        Inline::Text(StyledText {
            text: s.into(),
            fmt: Fmt::default(),
        })
    }
}

// ---------------------------------------------------------------------------
// Frontmatter
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frontmatter {
    pub entries: Vec<Property>,
    pub error: Option<String>,
    pub yaml: Option<serde_yaml::Value>,
}

fn format_yaml_scalar(v: &serde_yaml::Value) -> String {
    match v {
        serde_yaml::Value::Null => String::new(),
        serde_yaml::Value::Bool(b) => b.to_string(),
        serde_yaml::Value::Number(n) => n.to_string(),
        serde_yaml::Value::String(s) => s.split_whitespace().collect::<Vec<_>>().join(" "),
        serde_yaml::Value::Sequence(seq) => seq
            .iter()
            .map(format_yaml_scalar)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        serde_yaml::Value::Mapping(m) => {
            let parts: Vec<String> = m
                .iter()
                .map(|(k, v)| format!("{}: {}", format_yaml_scalar(k), format_yaml_scalar(v)))
                .collect();
            parts.join(", ")
        }
        serde_yaml::Value::Tagged(t) => format_yaml_scalar(&t.value),
    }
}

fn format_yaml_value(v: &serde_yaml::Value) -> String {
    match v {
        serde_yaml::Value::Sequence(seq) => {
            if seq.is_empty() {
                "[]".into()
            } else {
                seq.iter()
                    .map(format_yaml_scalar)
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        }
        serde_yaml::Value::Mapping(m) if m.is_empty() => "{}".into(),
        other => format_yaml_scalar(other),
    }
}

/// Split optional YAML frontmatter from markdown content.
/// Returns the frontmatter and the byte offset where the body starts.
pub fn split_frontmatter(content: &str) -> (Frontmatter, usize) {
    let mut fm = Frontmatter::default();
    let bytes = content.as_bytes();
    // First line must be exactly `---` (trailing whitespace allowed).
    let first_end = match content.find('\n') {
        Some(i) => i,
        None => return (fm, 0),
    };
    if content[..first_end].trim_end_matches('\r').trim_end() != "---" {
        return (fm, 0);
    }
    // Find the closing delimiter.
    let mut pos = first_end + 1;
    let mut end_delim: Option<(usize, usize)> = None; // (yaml_end, body_start)
    while pos <= content.len() {
        let line_end = match content[pos..].find('\n') {
            Some(i) => pos + i,
            None => content.len(),
        };
        let line = content[pos..line_end].trim_end_matches('\r').trim_end();
        if line == "---" || line == "..." {
            let body_start = if line_end < content.len() {
                line_end + 1
            } else {
                content.len()
            };
            end_delim = Some((pos, body_start));
            break;
        }
        if line_end >= content.len() {
            break;
        }
        pos = line_end + 1;
    }
    let Some((yaml_end, body_start)) = end_delim else {
        return (fm, 0);
    };
    let yaml_text = &content[first_end + 1..yaml_end];
    let _ = bytes;
    match serde_yaml::from_str::<serde_yaml::Value>(yaml_text) {
        Ok(serde_yaml::Value::Null) => {}
        Ok(serde_yaml::Value::Mapping(map)) => {
            for (k, v) in &map {
                let key = match k {
                    serde_yaml::Value::String(s) => s.clone(),
                    serde_yaml::Value::Number(n) => n.to_string(),
                    serde_yaml::Value::Bool(b) => b.to_string(),
                    other => format_yaml_scalar(other),
                };
                fm.entries.push(Property {
                    key,
                    value: format_yaml_value(v),
                });
            }
            fm.yaml = Some(serde_yaml::Value::Mapping(map.clone()));
        }
        Ok(_) => {
            fm.error = Some("frontmatter must be a YAML mapping".into());
        }
        Err(e) => {
            let msg = e.to_string();
            fm.error = Some(msg.lines().next().unwrap_or("invalid YAML").to_string());
        }
    }
    (fm, body_start)
}

/// Normalize a tag: strip leading `#`, trim, lowercase.
pub fn normalize_tag(t: &str) -> String {
    t.trim().trim_start_matches('#').trim().to_lowercase()
}

/// Extract tags from a parsed frontmatter value (`tags:` string or list).
pub fn frontmatter_tags(fm: &Frontmatter) -> Vec<String> {
    let mut tags = Vec::new();
    if let Some(serde_yaml::Value::Mapping(map)) = &fm.yaml {
        if let Some(v) = map.get(serde_yaml::Value::String("tags".into())) {
            match v {
                serde_yaml::Value::Sequence(seq) => {
                    for item in seq {
                        if let Some(s) = item.as_str() {
                            tags.push(normalize_tag(s));
                        }
                    }
                }
                serde_yaml::Value::String(s) => {
                    for part in s.split(|c: char| c == ',' || c.is_whitespace()) {
                        if !part.is_empty() {
                            tags.push(normalize_tag(part));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    tags.retain(|t| !t.is_empty());
    tags.sort();
    tags.dedup();
    tags
}

/// Extract aliases from frontmatter (`aliases:`/`alias:` string or list).
pub fn frontmatter_aliases(fm: &Frontmatter) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(serde_yaml::Value::Mapping(map)) = &fm.yaml {
        for key in ["aliases", "alias"] {
            if let Some(v) = map.get(serde_yaml::Value::String(key.into())) {
                match v {
                    serde_yaml::Value::Sequence(seq) => {
                        for item in seq {
                            if let Some(s) = item.as_str() {
                                out.push(s.trim().to_string());
                            }
                        }
                    }
                    serde_yaml::Value::String(s) => out.push(s.trim().to_string()),
                    _ => {}
                }
            }
        }
    }
    out.retain(|s| !s.is_empty());
    out
}

// ---------------------------------------------------------------------------
// Callout preprocessing
// ---------------------------------------------------------------------------

const SENT_START: char = '\u{E000}';
const SENT_END: char = '\u{E001}';

/// Rewrite Obsidian callout headers `> [!type]([+-])? title` into blockquote lines
/// carrying a private-use sentinel so the markdown parser keeps them as quotes.
fn preprocess_callouts(body: &str) -> Cow<'_, str> {
    if !body.contains("[!") {
        return Cow::Borrowed(body);
    }
    let mut out = String::with_capacity(body.len() + 16);
    let mut changed = false;
    for chunk in body.split_inclusive('\n') {
        let (line, nl) = match chunk.strip_suffix('\n') {
            Some(l) => (l, "\n"),
            None => (chunk, ""),
        };
        let line_cr = line.strip_suffix('\r').unwrap_or(line);
        if let Some(rewritten) = rewrite_callout_line(line_cr) {
            out.push_str(&rewritten);
            changed = true;
        } else {
            out.push_str(line_cr);
        }
        out.push_str(nl);
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(body)
    }
}

fn is_kind_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn rewrite_callout_line(line: &str) -> Option<String> {
    // Prefix: up to 3 spaces, then one or more `>` markers (with spaces between).
    let b = line.as_bytes();
    let mut i = 0;
    let mut spaces = 0;
    while i < b.len() && b[i] == b' ' && spaces < 3 {
        i += 1;
        spaces += 1;
    }
    let mut quotes = 0;
    loop {
        if i < b.len() && b[i] == b'>' {
            quotes += 1;
            i += 1;
            if i < b.len() && b[i] == b' ' {
                i += 1;
            }
            while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
                i += 1;
            }
        } else {
            break;
        }
    }
    if quotes == 0 {
        return None;
    }
    let prefix_end = i;
    let rest = &line[i..];
    let rest_trim = rest.trim_start();
    let lead_ws = rest.len() - rest_trim.len();
    let rest = rest_trim;
    let mut chars = rest.char_indices();
    if chars.next()?.1 != '[' || chars.next()?.1 != '!' {
        return None;
    }
    let mut kind_end = None;
    for (idx, c) in rest.char_indices().skip(2) {
        if c == ']' {
            kind_end = Some(idx);
            break;
        }
        if !is_kind_char(c) {
            return None;
        }
    }
    let kind_end = kind_end?;
    if kind_end == 2 {
        return None;
    }
    let kind = &rest[2..kind_end];
    let after = &rest[kind_end + 1..];
    let (fold, title_rest) = match after.chars().next() {
        Some('+') => ('+', &after[1..]),
        Some('-') => ('-', &after[1..]),
        _ => ('?', after),
    };
    let mut new_line = String::with_capacity(line.len() + 4);
    new_line.push_str(&line[..prefix_end]);
    new_line.push_str(&" ".repeat(lead_ws));
    new_line.push(SENT_START);
    new_line.push_str(kind);
    new_line.push(SENT_END);
    new_line.push(fold);
    new_line.push_str(title_rest);
    Some(new_line)
}

// ---------------------------------------------------------------------------
// Event tree
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Node {
    Elem(Tag<'static>, Vec<Node>),
    Leaf(Leaf),
}

#[derive(Clone, Debug)]
enum Leaf {
    Text(String),
    Code(String),
    InlineMath(String),
    DisplayMath(String),
    Html(String),
    InlineHtml(String),
    FootnoteRef(String),
    SoftBreak,
    HardBreak,
    Rule,
    Task(bool),
}

fn build_tree(events: impl Iterator<Item = Event<'static>>) -> Vec<Node> {
    let mut roots: Vec<Node> = Vec::new();
    let mut stack: Vec<(Tag<'static>, Vec<Node>)> = Vec::new();
    fn push(roots: &mut Vec<Node>, stack: &mut Vec<(Tag<'static>, Vec<Node>)>, node: Node) {
        if let Some((_, children)) = stack.last_mut() {
            children.push(node);
        } else {
            roots.push(node);
        }
    }
    for ev in events {
        match ev {
            Event::Start(tag) => stack.push((tag, Vec::new())),
            Event::End(_) => {
                if let Some((tag, children)) = stack.pop() {
                    push(&mut roots, &mut stack, Node::Elem(tag, children));
                }
            }
            Event::Text(t) => push(
                &mut roots,
                &mut stack,
                Node::Leaf(Leaf::Text(t.to_string())),
            ),
            Event::Code(t) => push(
                &mut roots,
                &mut stack,
                Node::Leaf(Leaf::Code(t.to_string())),
            ),
            Event::InlineMath(t) => push(
                &mut roots,
                &mut stack,
                Node::Leaf(Leaf::InlineMath(t.to_string())),
            ),
            Event::DisplayMath(t) => push(
                &mut roots,
                &mut stack,
                Node::Leaf(Leaf::DisplayMath(t.to_string())),
            ),
            Event::Html(t) => push(
                &mut roots,
                &mut stack,
                Node::Leaf(Leaf::Html(t.to_string())),
            ),
            Event::InlineHtml(t) => push(
                &mut roots,
                &mut stack,
                Node::Leaf(Leaf::InlineHtml(t.to_string())),
            ),
            Event::FootnoteReference(t) => push(
                &mut roots,
                &mut stack,
                Node::Leaf(Leaf::FootnoteRef(t.to_string())),
            ),
            Event::SoftBreak => push(&mut roots, &mut stack, Node::Leaf(Leaf::SoftBreak)),
            Event::HardBreak => push(&mut roots, &mut stack, Node::Leaf(Leaf::HardBreak)),
            Event::Rule => push(&mut roots, &mut stack, Node::Leaf(Leaf::Rule)),
            Event::TaskListMarker(b) => push(&mut roots, &mut stack, Node::Leaf(Leaf::Task(b))),
        }
    }
    roots
}

// ---------------------------------------------------------------------------
// Public parse entry points
// ---------------------------------------------------------------------------

pub struct ParseCtx<'a> {
    pub vault_root: &'a Path,
    pub index: &'a VaultIndex,
    pub source_rel: &'a str,
    pub max_embed_depth: usize,
}

/// Parse a markdown note (frontmatter + Obsidian extensions). Embeds may read other
/// notes from the vault, so call this off the UI thread.
pub fn parse_note(content: &str, ctx: &ParseCtx) -> Doc {
    let mut visiting = vec![ctx.source_rel.to_string()];
    parse_inner(content, ctx, 0, &mut visiting)
}

fn parse_inner(content: &str, ctx: &ParseCtx, depth: usize, visiting: &mut Vec<String>) -> Doc {
    let (fm, body_start) = split_frontmatter(content);
    let body = &content[body_start..];
    let pre = preprocess_callouts(body);
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_FOOTNOTES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_MATH);
    opts.insert(Options::ENABLE_WIKILINKS);
    opts.insert(Options::ENABLE_HEADING_ATTRIBUTES);
    let parser = Parser::new_ext(pre.as_ref(), opts).map(|ev| ev.into_static());
    let nodes = build_tree(parser);
    let mut state = ParseState {
        slug_counts: HashMap::new(),
    };
    let mut wctx = WalkCtx {
        ctx,
        depth,
        visiting,
    };
    let blocks = convert_blocks(&nodes, &mut state, &mut wctx);
    Doc {
        properties: fm.entries,
        fm_error: fm.error,
        blocks,
    }
}

struct ParseState {
    slug_counts: HashMap<String, usize>,
}

struct WalkCtx<'a> {
    ctx: &'a ParseCtx<'a>,
    depth: usize,
    visiting: &'a mut Vec<String>,
}

impl ParseState {
    fn unique_slug(&mut self, base: &str) -> String {
        let base = if base.is_empty() {
            "section".to_string()
        } else {
            base.to_string()
        };
        let n = self.slug_counts.entry(base.clone()).or_insert(0);
        let slug = if *n == 0 {
            base.clone()
        } else {
            format!("{}-{}", base, n)
        };
        *n += 1;
        slug
    }
}

pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for c in text.chars().flat_map(|c| c.to_lowercase()) {
        if c.is_alphanumeric() || c == '_' {
            out.push(c);
            last_dash = false;
        } else if c.is_whitespace() || c == '-' {
            if !out.is_empty() && !last_dash {
                out.push('-');
                last_dash = true;
            }
        }
        // other punctuation is dropped
    }
    out.trim_matches('-').to_string()
}

// ---------------------------------------------------------------------------
// Block conversion
// ---------------------------------------------------------------------------

fn is_inline_tag(tag: &Tag) -> bool {
    matches!(
        tag,
        Tag::Emphasis
            | Tag::Strong
            | Tag::Strikethrough
            | Tag::Superscript
            | Tag::Subscript
            | Tag::Link { .. }
            | Tag::Image { .. }
    )
}

fn convert_blocks(nodes: &[Node], state: &mut ParseState, w: &mut WalkCtx) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut run: Vec<Node> = Vec::new();
    for node in nodes {
        let inline = match node {
            Node::Leaf(Leaf::Text(_))
            | Node::Leaf(Leaf::Code(_))
            | Node::Leaf(Leaf::InlineMath(_))
            | Node::Leaf(Leaf::DisplayMath(_))
            | Node::Leaf(Leaf::InlineHtml(_))
            | Node::Leaf(Leaf::FootnoteRef(_))
            | Node::Leaf(Leaf::SoftBreak)
            | Node::Leaf(Leaf::HardBreak) => true,
            Node::Elem(tag, _) => is_inline_tag(tag),
            _ => false,
        };
        if inline {
            run.push(node.clone());
            continue;
        }
        flush_run(&mut run, &mut blocks, state, w);
        match node {
            Node::Leaf(Leaf::Rule) => blocks.push(Block::Rule),
            Node::Leaf(Leaf::Task(_)) => {}
            Node::Leaf(_) => {}
            Node::Elem(tag, ch) => convert_block_elem(tag, ch, &mut blocks, state, w),
        }
    }
    flush_run(&mut run, &mut blocks, state, w);
    blocks
}

fn flush_run(
    run: &mut Vec<Node>,
    blocks: &mut Vec<Block>,
    state: &mut ParseState,
    w: &mut WalkCtx,
) {
    if run.is_empty() {
        return;
    }
    let nodes = std::mem::take(run);
    let inlines = inlines_from_nodes(&nodes, Fmt::default(), state, w);
    push_inlines(blocks, inlines);
}

fn strip_block_id_from_inlines(inlines: &mut [Inline]) {
    // Obsidian block ids look like ` ^id` at the very end of a paragraph.
    if let Some(last) = inlines.last_mut() {
        if let Inline::Text(t) = last {
            let trimmed = t.text.trim_end();
            if let Some(pos) = trimmed.rfind(' ') {
                let candidate = &trimmed[pos + 1..];
                if let Some(id) = candidate.strip_prefix('^') {
                    if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                        t.text = trimmed[..pos].to_string();
                    }
                }
            }
        }
    }
}

/// Turn a flat inline list into paragraph blocks. Images and note embeds are only
/// lifted into blocks when the paragraph consists of media alone; mixed text keeps
/// them inline as placeholders.
fn push_inlines(blocks: &mut Vec<Block>, inlines: Vec<Inline>) {
    let has_media = inlines
        .iter()
        .any(|i| matches!(i, Inline::Image(_) | Inline::Embed(_)));
    let only_media = has_media
        && inlines.iter().all(|i| match i {
            Inline::Image(_) | Inline::Embed(_) | Inline::Break => true,
            Inline::Text(t) => t.text.trim().is_empty(),
            _ => false,
        });
    if !only_media {
        let mut run = inlines;
        flush_inline_run(blocks, &mut run);
        return;
    }
    let mut run: Vec<Inline> = Vec::new();
    for inl in inlines {
        match inl {
            Inline::Image(img) => {
                flush_inline_run(blocks, &mut run);
                blocks.push(Block::Image(*img));
            }
            Inline::Embed(emb) => {
                flush_inline_run(blocks, &mut run);
                blocks.push(Block::Embed(*emb));
            }
            other => run.push(other),
        }
    }
    flush_inline_run(blocks, &mut run);
}

fn flush_inline_run(blocks: &mut Vec<Block>, run: &mut Vec<Inline>) {
    if run.is_empty() {
        return;
    }
    let mut inl = std::mem::take(run);
    strip_block_id_from_inlines(&mut inl);
    // Trim leading/trailing pure whitespace texts.
    if let Some(Inline::Text(t)) = inl.first_mut() {
        t.text = t.text.trim_start().to_string();
    }
    if let Some(Inline::Text(t)) = inl.last_mut() {
        t.text = t.text.trim_end().to_string();
    }
    inl.retain(|i| !matches!(i, Inline::Text(t) if t.text.is_empty()));
    if !inl.is_empty() {
        blocks.push(Block::Paragraph(inl));
    }
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn convert_block_elem(
    tag: &Tag,
    ch: &[Node],
    blocks: &mut Vec<Block>,
    state: &mut ParseState,
    w: &mut WalkCtx,
) {
    match tag {
        Tag::Paragraph => {
            let inl = inlines_from_nodes(ch, Fmt::default(), state, w);
            push_inlines(blocks, inl);
        }
        Tag::Heading { level, id, .. } => {
            let inl = inlines_from_nodes(ch, Fmt::default(), state, w);
            let text = plain_text(&inl);
            let base = match id {
                Some(attr_id) if !attr_id.is_empty() => slugify(attr_id),
                _ => slugify(&text),
            };
            let slug = state.unique_slug(&base);
            blocks.push(Block::Heading {
                level: heading_level(*level),
                inlines: inl,
                slug,
            });
        }
        Tag::CodeBlock(kind) => {
            let lang = match kind {
                CodeBlockKind::Fenced(info) => {
                    let first = info.split_whitespace().next().unwrap_or("");
                    if first.is_empty() {
                        None
                    } else {
                        Some(first.to_string())
                    }
                }
                CodeBlockKind::Indented => None,
            };
            let mut code = String::new();
            for n in ch {
                if let Node::Leaf(Leaf::Text(t)) = n {
                    code.push_str(t);
                }
            }
            let mut lines: Vec<String> = code.split('\n').map(|s| s.to_string()).collect();
            if lines.last().map(|l| l.is_empty()).unwrap_or(false) {
                lines.pop();
            }
            let highlights = crate::syntax::highlight(lang.as_deref(), &lines);
            blocks.push(Block::Code {
                lang,
                lines,
                highlights,
            });
        }
        Tag::BlockQuote(_) => {
            if let Some(callout) = try_callout(ch, state, w) {
                blocks.push(Block::Callout(callout));
            } else {
                blocks.push(Block::Quote(convert_blocks(ch, state, w)));
            }
        }
        Tag::List(start) => {
            let ordered = start.is_some();
            let start_num = start.unwrap_or(1);
            let mut items = Vec::new();
            for n in ch {
                if let Node::Elem(Tag::Item, ich) = n {
                    let mut task = None;
                    let mut rest: Vec<Node> = Vec::with_capacity(ich.len());
                    for c in ich {
                        match c {
                            Node::Leaf(Leaf::Task(b)) if task.is_none() => task = Some(*b),
                            other => rest.push(other.clone()),
                        }
                    }
                    let item_blocks = convert_blocks(&rest, state, w);
                    items.push(ListItem {
                        task,
                        blocks: item_blocks,
                    });
                }
            }
            blocks.push(Block::List(ListBlock {
                ordered,
                start: start_num,
                items,
            }));
        }
        Tag::Table(align) => {
            let mut header: Vec<Vec<Inline>> = Vec::new();
            let mut rows: Vec<Vec<Vec<Inline>>> = Vec::new();
            for n in ch {
                match n {
                    Node::Elem(Tag::TableHead, hch) => {
                        let cells_src: Vec<&Node> =
                            if let Some(Node::Elem(Tag::TableRow, rch)) = hch.first() {
                                rch.iter().collect()
                            } else {
                                hch.iter().collect()
                            };
                        header = cells_src
                            .iter()
                            .filter_map(|c| match c {
                                Node::Elem(Tag::TableCell, cch) => {
                                    Some(inlines_from_nodes(cch, Fmt::default(), state, w))
                                }
                                _ => None,
                            })
                            .collect();
                    }
                    Node::Elem(Tag::TableRow, rch) => {
                        let row: Vec<Vec<Inline>> = rch
                            .iter()
                            .filter_map(|c| match c {
                                Node::Elem(Tag::TableCell, cch) => {
                                    Some(inlines_from_nodes(cch, Fmt::default(), state, w))
                                }
                                _ => None,
                            })
                            .collect();
                        rows.push(row);
                    }
                    _ => {}
                }
            }
            blocks.push(Block::Table(TableBlock {
                align: align.clone(),
                header,
                rows,
            }));
        }
        Tag::HtmlBlock => {
            let mut raw = String::new();
            for n in ch {
                if let Node::Leaf(Leaf::Html(t)) | Node::Leaf(Leaf::Text(t)) = n {
                    raw.push_str(t);
                }
            }
            let trimmed = raw.trim_end_matches('\n');
            if !trimmed.trim().is_empty() {
                blocks.push(Block::Html(trimmed.to_string()));
            }
        }
        Tag::FootnoteDefinition(label) => {
            let label = label.to_string();
            let inner = convert_blocks(ch, state, w);
            blocks.push(Block::Footnote {
                label,
                blocks: inner,
            });
        }
        Tag::MetadataBlock(_) => {}
        // Inline-ish or unknown tags at block level: recurse into their children.
        _ => {
            let inner = convert_blocks(ch, state, w);
            blocks.extend(inner);
        }
    }
}

/// Detect a callout marker in the first paragraph of a blockquote.
fn try_callout(
    blockquote_children: &[Node],
    state: &mut ParseState,
    w: &mut WalkCtx,
) -> Option<Callout> {
    let first = blockquote_children.first()?;
    let Node::Elem(Tag::Paragraph, pch) = first else {
        return None;
    };
    // Find the sentinel in the first text leaf.
    let mut kind_raw = None;
    let mut fold = Fold::Default;
    let mut working: Vec<Node> = Vec::new();
    let mut found = false;
    for node in pch {
        if !found {
            if let Node::Leaf(Leaf::Text(t)) = node {
                if let Some(pos) = t.find(SENT_START) {
                    let after = &t[pos + SENT_START.len_utf8()..];
                    if let Some(end) = after.find(SENT_END) {
                        let kind = &after[..end];
                        let rest = &after[end + SENT_END.len_utf8()..];
                        let mut chars = rest.chars();
                        let (fold_char, title_rest) = match chars.next() {
                            Some('+') => ('+', chars.as_str()),
                            Some('-') => ('-', chars.as_str()),
                            Some('?') => ('?', chars.as_str()),
                            _ => ('?', rest),
                        };
                        fold = match fold_char {
                            '+' => Fold::Open,
                            '-' => Fold::Closed,
                            _ => Fold::Default,
                        };
                        kind_raw = Some(kind.to_string());
                        found = true;
                        let before = &t[..pos];
                        let mut new_text = String::new();
                        new_text.push_str(before);
                        new_text.push_str(title_rest);
                        if !new_text.is_empty() {
                            working.push(Node::Leaf(Leaf::Text(new_text)));
                        }
                        continue;
                    }
                }
            }
            if !found {
                // Sentinel might not be in the very first node; keep nodes as-is.
                working.push(node.clone());
                continue;
            }
        }
        working.push(node.clone());
    }
    let kind_raw = kind_raw?;
    // Split working nodes at the first SoftBreak/HardBreak: before = title, after = body.
    let break_pos = working
        .iter()
        .position(|n| matches!(n, Node::Leaf(Leaf::SoftBreak) | Node::Leaf(Leaf::HardBreak)));
    let mut body_para_nodes: Vec<Node> = Vec::new();
    let title_nodes: Vec<Node>;
    match break_pos {
        Some(idx) => {
            title_nodes = working[..idx].to_vec();
            body_para_nodes = working[idx + 1..].to_vec();
        }
        None => title_nodes = working,
    }
    let title = inlines_from_nodes(&title_nodes, Fmt::default(), state, w);
    let mut body_blocks: Vec<Block> = Vec::new();
    if !body_para_nodes.is_empty() {
        let body_inl = inlines_from_nodes(&body_para_nodes, Fmt::default(), state, w);
        push_inlines(&mut body_blocks, body_inl);
    }
    let rest_blocks = convert_blocks(&blockquote_children[1..], state, w);
    body_blocks.extend(rest_blocks);
    // Trim empty title inlines.
    let title: Vec<Inline> = trim_inlines(title);
    Some(Callout {
        kind: CalloutKind::from_raw(&kind_raw),
        title,
        fold,
        blocks: body_blocks,
    })
}

fn trim_inlines(mut inl: Vec<Inline>) -> Vec<Inline> {
    if let Some(Inline::Text(t)) = inl.first_mut() {
        t.text = t.text.trim_start().to_string();
    }
    if let Some(Inline::Text(t)) = inl.last_mut() {
        t.text = t.text.trim_end().to_string();
    }
    inl.retain(|i| !matches!(i, Inline::Text(t) if t.text.is_empty()));
    inl
}

// ---------------------------------------------------------------------------
// Inline conversion
// ---------------------------------------------------------------------------

fn last_char_of(out: &[Inline]) -> Option<char> {
    match out.last() {
        Some(Inline::Text(t)) => t.text.chars().last(),
        Some(Inline::Link { children, .. }) => match children.last() {
            Some(Inline::Text(t)) => t.text.chars().last(),
            _ => Some(' '),
        },
        Some(Inline::Break) => Some(' '),
        _ => Some(' '),
    }
}

fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-' || c == '/'
}

fn push_text(out: &mut Vec<Inline>, text: String, fmt: Fmt) {
    if text.is_empty() {
        return;
    }
    if let Some(Inline::Text(prev)) = out.last_mut() {
        if prev.fmt == fmt {
            prev.text.push_str(&text);
            return;
        }
    }
    out.push(Inline::Text(StyledText { text, fmt }));
}

fn scan_text(text: &str, fmt: Fmt, out: &mut Vec<Inline>) {
    // Remove any stray callout sentinel sequences.
    let cleaned: Cow<'_, str> = if text.contains(SENT_START) {
        let mut s = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(pos) = rest.find(SENT_START) {
            s.push_str(&rest[..pos]);
            let after = &rest[pos + SENT_START.len_utf8()..];
            if let Some(end) = after.find(SENT_END) {
                rest = &after[end + SENT_END.len_utf8()..];
                // Skip fold char directly after the sentinel.
                if let Some(c) = rest.chars().next() {
                    if c == '?' || c == '+' || c == '-' {
                        rest = &rest[c.len_utf8()..];
                    }
                }
            } else {
                rest = after;
            }
        }
        s.push_str(rest);
        Cow::Owned(s)
    } else {
        Cow::Borrowed(text)
    };
    let chars: Vec<char> = cleaned.chars().collect();
    let mut buf = String::new();
    let mut highlight = fmt.highlight;
    let mut i = 0;
    let mut prev: Option<char> = last_char_of(out);
    while i < chars.len() {
        let c = chars[i];
        // Highlight ==...==
        if c == '=' && i + 1 < chars.len() && chars[i + 1] == '=' {
            // Find closing == later in this text piece.
            let mut j = i + 2;
            let mut found = None;
            while j + 1 < chars.len() {
                if chars[j] == '=' && chars[j + 1] == '=' {
                    found = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(close) = found {
                let inner: String = chars[i + 2..close].iter().collect();
                if !inner.is_empty() {
                    push_text(out, std::mem::take(&mut buf), Fmt { highlight, ..fmt });
                    highlight = !highlight;
                    push_text(out, inner, Fmt { highlight, ..fmt });
                    highlight = !highlight;
                    prev = Some('=');
                    i = close + 2;
                    continue;
                }
            }
        }
        // Inline tags: '#' at a word boundary followed by at least one tag char.
        if c == '#' {
            let boundary = match prev {
                None => true,
                Some(p) => !(p.is_alphanumeric() || p == '_' || p == '/' || p == '&' || p == '#'),
            };
            if boundary {
                let mut j = i + 1;
                while j < chars.len() && is_tag_char(chars[j]) {
                    j += 1;
                }
                // Tags cannot end with '/' and must not be purely numeric.
                while j > i + 1 && (chars[j - 1] == '/' || chars[j - 1] == '-') {
                    j -= 1;
                }
                if j > i + 1 {
                    let tag: String = chars[i + 1..j].iter().collect();
                    let has_nonnumeric = tag.chars().any(|ch| !ch.is_ascii_digit());
                    let starts_ok = !tag.starts_with('/');
                    if has_nonnumeric && starts_ok {
                        push_text(out, std::mem::take(&mut buf), Fmt { highlight, ..fmt });
                        let display = format!("#{tag}");
                        out.push(Inline::Link {
                            children: vec![Inline::Text(StyledText {
                                text: display,
                                fmt: Fmt {
                                    highlight: false,
                                    ..fmt
                                },
                            })],
                            target: LinkTarget::Tag(tag.to_lowercase()),
                        });
                        prev = Some(' ');
                        i = j;
                        continue;
                    }
                }
            }
        }
        buf.push(c);
        prev = Some(c);
        i += 1;
    }
    push_text(out, buf, Fmt { highlight, ..fmt });
}

fn inlines_from_nodes(
    nodes: &[Node],
    fmt: Fmt,
    state: &mut ParseState,
    w: &mut WalkCtx,
) -> Vec<Inline> {
    let mut out = Vec::new();
    inlines_into(nodes, fmt, &mut out, state, w);
    out
}

fn inlines_into(
    nodes: &[Node],
    fmt: Fmt,
    out: &mut Vec<Inline>,
    state: &mut ParseState,
    w: &mut WalkCtx,
) {
    for node in nodes {
        match node {
            Node::Leaf(leaf) => match leaf {
                Leaf::Text(t) => scan_text(t, fmt, out),
                Leaf::Code(c) => {
                    let mut f = fmt;
                    f.code = true;
                    push_text(out, c.clone(), f);
                }
                Leaf::InlineMath(m) => out.push(Inline::Math {
                    tex: m.trim().to_string(),
                    display: false,
                }),
                Leaf::DisplayMath(m) => out.push(Inline::Math {
                    tex: m.trim().to_string(),
                    display: true,
                }),
                Leaf::InlineHtml(h) => {
                    if h.trim().eq_ignore_ascii_case("<br>")
                        || h.trim().eq_ignore_ascii_case("<br/>")
                        || h.trim().eq_ignore_ascii_case("<br />")
                    {
                        out.push(Inline::Break);
                    }
                    // other inline HTML is dropped
                }
                Leaf::Html(_) => {}
                Leaf::FootnoteRef(label) => out.push(Inline::Footnote(label.clone())),
                Leaf::SoftBreak => {
                    // Collapse a soft break into a single space.
                    push_text(
                        out,
                        " ".into(),
                        Fmt {
                            highlight: false,
                            ..fmt
                        },
                    );
                }
                Leaf::HardBreak => out.push(Inline::Break),
                Leaf::Rule | Leaf::Task(_) => {}
            },
            Node::Elem(tag, ch) => match tag {
                Tag::Emphasis => {
                    let mut f = fmt;
                    f.italic = true;
                    inlines_into(ch, f, out, state, w);
                }
                Tag::Strong => {
                    let mut f = fmt;
                    f.bold = true;
                    inlines_into(ch, f, out, state, w);
                }
                Tag::Strikethrough => {
                    let mut f = fmt;
                    f.strike = true;
                    inlines_into(ch, f, out, state, w);
                }
                Tag::Link {
                    dest_url,
                    link_type,
                    ..
                } => {
                    let children = inlines_from_nodes(ch, fmt, state, w);
                    let children = if children.is_empty() {
                        vec![Inline::text(dest_url.to_string())]
                    } else {
                        children
                    };
                    let target = resolve_link(dest_url, link_type, w);
                    out.push(Inline::Link { children, target });
                }
                Tag::Image {
                    dest_url,
                    link_type,
                    ..
                } => {
                    let media = make_media(dest_url, link_type, ch, state, w);
                    match media {
                        Media::Image(img) => out.push(Inline::Image(Box::new(img))),
                        Media::Embed(emb) => out.push(Inline::Embed(Box::new(emb))),
                    }
                }
                _ => inlines_into(ch, fmt, out, state, w),
            },
        }
    }
}

/// Plain-text flattening of inline content (for slugs, pickers, search).
pub fn plain_text(inlines: &[Inline]) -> String {
    let mut s = String::new();
    fn go(inl: &[Inline], s: &mut String) {
        for i in inl {
            match i {
                Inline::Text(t) => s.push_str(&t.text),
                Inline::Link { children, .. } => go(children, s),
                Inline::Math { tex, .. } => s.push_str(tex),
                Inline::Break => s.push(' '),
                Inline::Footnote(l) => {
                    s.push_str("[^");
                    s.push_str(l);
                    s.push(']');
                }
                Inline::Image(img) => s.push_str(&img.name),
                Inline::Embed(e) => s.push_str(&e.target),
            }
        }
    }
    go(inlines, &mut s);
    s
}

// ---------------------------------------------------------------------------
// Link / embed resolution
// ---------------------------------------------------------------------------

fn strip_url_decoding(s: &str) -> String {
    s.replace("%20", " ").trim().to_string()
}

fn is_external_url(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("tel:")
        || lower.starts_with("ftp://")
        || lower.starts_with("//")
}

fn split_hash(dest: &str) -> (&str, Option<&str>) {
    match dest.find('#') {
        Some(i) => {
            let h = dest[i + 1..].trim();
            (&dest[..i], if h.is_empty() { None } else { Some(h) })
        }
        None => (dest, None),
    }
}

fn resolve_link(dest: &str, link_type: &LinkType, w: &WalkCtx) -> LinkTarget {
    let source = w.ctx.source_rel;
    let index = w.ctx.index;
    if matches!(link_type, LinkType::WikiLink { .. }) {
        let (target, heading) = split_hash(dest);
        let target = target.trim();
        if target.is_empty() {
            return LinkTarget::Anchor {
                heading: heading.unwrap_or("").to_string(),
            };
        }
        if let Some(rel) = index.resolve_note(target, source) {
            return LinkTarget::Note {
                target: target.to_string(),
                resolved: Some(rel),
                heading: heading.map(|s| s.to_string()),
            };
        }
        if let Some(rel) = index.resolve_file(target, source) {
            return LinkTarget::File {
                target: target.to_string(),
                resolved: Some(rel),
            };
        }
        // A target with a non-markdown extension is a file link, otherwise a note link.
        let ext = file_ext_lower(target);
        if !ext.is_empty() && ext != "md" && ext != "markdown" {
            return LinkTarget::File {
                target: target.to_string(),
                resolved: None,
            };
        }
        return LinkTarget::Note {
            target: target.to_string(),
            resolved: None,
            heading: heading.map(|s| s.to_string()),
        };
    }
    let dest_dec = strip_url_decoding(dest);
    if is_external_url(&dest_dec) {
        return LinkTarget::External(dest_dec);
    }
    let (path_part, heading) = split_hash(&dest_dec);
    let path_part = path_part.trim();
    if path_part.is_empty() {
        return LinkTarget::Anchor {
            heading: heading.unwrap_or("").to_string(),
        };
    }
    let ext = file_ext_lower(path_part);
    if ext.is_empty() || ext == "md" || ext == "markdown" {
        if let Some(rel) = index.resolve_note(path_part, source) {
            return LinkTarget::Note {
                target: path_part.to_string(),
                resolved: Some(rel),
                heading: heading.map(|s| s.to_string()),
            };
        }
        return LinkTarget::Note {
            target: path_part.to_string(),
            resolved: None,
            heading: heading.map(|s| s.to_string()),
        };
    }
    if let Some(rel) = index.resolve_file(path_part, source) {
        return LinkTarget::File {
            target: path_part.to_string(),
            resolved: Some(rel),
        };
    }
    LinkTarget::File {
        target: path_part.to_string(),
        resolved: None,
    }
}

enum Media {
    Image(ImageBlock),
    Embed(EmbedBlock),
}

fn media_note_name(target: &str) -> String {
    file_name(target).to_string()
}

fn image_block_for_rel(rel: &str, name: String, alt: String, w: &WalkCtx) -> ImageBlock {
    let abs = w.ctx.vault_root.join(rel);
    let ext = file_ext_lower(rel);
    if ext == "svg" {
        return ImageBlock {
            rel: Some(rel.to_string()),
            abs: Some(abs),
            name,
            alt,
            dims: None,
            width_hint: None,
            height_hint: None,
            remote: false,
            reason: Some("SVG cannot be shown inline".into()),
        };
    }
    let dims = probe_file(&abs);
    ImageBlock {
        rel: Some(rel.to_string()),
        abs: Some(abs),
        name,
        alt,
        dims,
        width_hint: None,
        height_hint: None,
        remote: false,
        reason: None,
    }
}

fn parse_wiki_size(text: &str) -> (Option<u16>, Option<u16>, bool) {
    // Returns (width, height, is_size_hint). Accepts "300" or "300x200".
    let t = text.trim();
    if t.is_empty() {
        return (None, None, false);
    }
    let lower = t.to_ascii_lowercase();
    if let Some((a, b)) = lower.split_once('x') {
        if let (Ok(w), Ok(h)) = (a.trim().parse::<u16>(), b.trim().parse::<u16>()) {
            return (Some(w.max(1)), Some(h.max(1)), true);
        }
    }
    if let Ok(w) = lower.parse::<u16>() {
        return (Some(w.max(1)), None, true);
    }
    (None, None, false)
}

fn make_media(
    dest_url: &str,
    link_type: &LinkType,
    children: &[Node],
    state: &mut ParseState,
    w: &mut WalkCtx,
) -> Media {
    let wiki = matches!(link_type, LinkType::WikiLink { .. });
    let child_inlines = inlines_from_nodes(children, Fmt::default(), state, w);
    let child_text = plain_text(&child_inlines).trim().to_string();
    let dest = dest_url.trim();
    let (target_raw, heading) = split_hash(dest);
    let target = target_raw.trim();
    let source = w.ctx.source_rel;

    if !wiki {
        // Standard markdown image: ![alt](src)
        let src = strip_url_decoding(dest);
        if is_external_url(&src) {
            return Media::Image(ImageBlock {
                rel: None,
                abs: None,
                name: if child_text.is_empty() {
                    src.clone()
                } else {
                    child_text.clone()
                },
                alt: child_text,
                dims: None,
                width_hint: None,
                height_hint: None,
                remote: true,
                reason: Some("remote image".into()),
            });
        }
        let path = src.split('#').next().unwrap_or(&src);
        let ext = file_ext_lower(path);
        if IMAGE_EXTS.contains(&ext.as_str()) {
            if let Some(rel) = w.ctx.index.resolve_file(path, source) {
                let name = media_note_name(&rel);
                let alt = if child_text == name || child_text == file_stem(&name) {
                    String::new()
                } else {
                    child_text
                };
                return Media::Image(image_block_for_rel(&rel, name, alt, w));
            }
            return Media::Image(ImageBlock {
                rel: None,
                abs: None,
                name: media_note_name(path),
                alt: child_text,
                dims: None,
                width_hint: None,
                height_hint: None,
                remote: false,
                reason: Some("not found".into()),
            });
        }
        return Media::Image(ImageBlock {
            rel: None,
            abs: None,
            name: if child_text.is_empty() {
                path.to_string()
            } else {
                child_text.clone()
            },
            alt: child_text,
            dims: None,
            width_hint: None,
            height_hint: None,
            remote: false,
            reason: Some("not an image".into()),
        });
    }

    // Wiki embeds: ![[target#heading|alt or size]]
    if target.is_empty() {
        return Media::Embed(EmbedBlock {
            target: format!("#{}", heading.unwrap_or("")),
            note_rel: None,
            note_title: None,
            heading: heading.map(|s| s.to_string()),
            blocks: None,
            placeholder: Some("self embed".into()),
        });
    }
    if is_external_url(target) {
        return Media::Image(ImageBlock {
            rel: None,
            abs: None,
            name: target.to_string(),
            alt: child_text,
            dims: None,
            width_hint: None,
            height_hint: None,
            remote: true,
            reason: Some("remote image".into()),
        });
    }
    let ext = file_ext_lower(target);
    if IMAGE_EXTS.contains(&ext.as_str()) {
        // Obsidian image embeds: `![[pic.png|300]]`, `![[pic.png|300x200]]`, and
        // the extended `![[pic.png|alt text|300x200]]`.
        let (wh0, hh0, is_size) = parse_wiki_size(&child_text);
        let (wh, hh, alt) = if is_size {
            (wh0, hh0, String::new())
        } else if let Some((alt_part, last)) = child_text.rsplit_once('|') {
            let (w, h, ok) = parse_wiki_size(last);
            if ok {
                (w, h, alt_part.trim().to_string())
            } else {
                (wh0, hh0, child_text.clone())
            }
        } else {
            (wh0, hh0, child_text.clone())
        };
        let name = media_note_name(target);
        let alt = {
            let a = alt.trim();
            if a == target
                || a == target.trim_start_matches("./")
                || a == name
                || a == file_stem(&name)
            {
                String::new()
            } else {
                a.to_string()
            }
        };
        let mut img = match w.ctx.index.resolve_file(target, source) {
            Some(rel) => image_block_for_rel(&rel, name, alt, w),
            None => ImageBlock {
                rel: None,
                abs: None,
                name,
                alt,
                dims: None,
                width_hint: None,
                height_hint: None,
                remote: false,
                reason: Some("not found".into()),
            },
        };
        img.width_hint = wh;
        img.height_hint = hh;
        return Media::Image(img);
    }
    let looks_like_file = !ext.is_empty() && ext != "md" && ext != "markdown";
    if looks_like_file {
        let rel = w.ctx.index.resolve_file(target, source);
        return Media::Embed(EmbedBlock {
            target: dest.to_string(),
            note_rel: rel,
            note_title: None,
            heading: None,
            blocks: None,
            placeholder: Some(format!("cannot embed .{ext} files")),
        });
    }
    // Note embed
    let heading_owned = heading.map(|s| s.to_string());
    let Some(rel) = w.ctx.index.resolve_note(target, source) else {
        return Media::Embed(EmbedBlock {
            target: dest.to_string(),
            note_rel: None,
            note_title: None,
            heading: heading_owned,
            blocks: None,
            placeholder: Some("note not found".into()),
        });
    };
    let title = w
        .ctx
        .index
        .note_title(&rel)
        .unwrap_or_else(|| file_stem(file_name(&rel)).to_string());
    let fail = |reason: String, _w: &WalkCtx| {
        Media::Embed(EmbedBlock {
            target: dest.to_string(),
            note_rel: Some(rel.clone()),
            note_title: Some(title.clone()),
            heading: heading_owned.clone(),
            blocks: None,
            placeholder: Some(reason),
        })
    };
    if w.visiting.iter().any(|r| r == &rel) || w.depth >= w.ctx.max_embed_depth {
        let reason = if w.visiting.iter().any(|r| r == &rel) {
            "embed cycle".to_string()
        } else {
            "embed depth limit reached".to_string()
        };
        return fail(reason, w);
    }
    let abs = w.ctx.vault_root.join(&rel);
    let content = match std::fs::read_to_string(&abs) {
        Ok(c) => c,
        Err(e) => return fail(format!("cannot read note: {e}"), w),
    };
    w.visiting.push(rel.clone());
    let child_ctx = ParseCtx {
        vault_root: w.ctx.vault_root,
        index: w.ctx.index,
        source_rel: &rel,
        max_embed_depth: w.ctx.max_embed_depth,
    };
    let child_doc = parse_inner(&content, &child_ctx, w.depth + 1, w.visiting);
    w.visiting.pop();
    let blocks = match &heading_owned {
        Some(h) => match section_blocks(&child_doc.blocks, h) {
            Some(b) => b,
            None => {
                return fail(format!("heading not found: {h}"), w);
            }
        },
        None => child_doc.blocks,
    };
    Media::Embed(EmbedBlock {
        target: dest.to_string(),
        note_rel: Some(rel),
        note_title: Some(title),
        heading: heading_owned,
        blocks: Some(blocks),
        placeholder: None,
    })
}

/// Extract the blocks of the section starting at `heading` (its subsections included).
pub fn section_blocks(blocks: &[Block], heading: &str) -> Option<Vec<Block>> {
    let want_slug = slugify(heading);
    let want_lower = heading.trim().to_lowercase();
    let pos = blocks.iter().position(|b| match b {
        Block::Heading {
            level: _,
            inlines,
            slug,
        } => {
            *slug == want_slug
                || *slug == heading
                || plain_text(inlines).trim().to_lowercase() == want_lower
        }
        _ => false,
    })?;
    let level = match &blocks[pos] {
        Block::Heading { level, .. } => *level,
        _ => return None,
    };
    let mut out = Vec::new();
    for b in &blocks[pos + 1..] {
        if let Block::Heading { level: l, .. } = b {
            if *l <= level {
                break;
            }
        }
        out.push(b.clone());
    }
    Some(out)
}

/// Walk all inlines of a doc (including nested blocks and embeds) and collect link targets.
pub fn collect_link_targets(doc: &Doc) -> Vec<LinkTarget> {
    let mut out = Vec::new();
    fn inl(inlines: &[Inline], out: &mut Vec<LinkTarget>) {
        for i in inlines {
            match i {
                Inline::Link { children, target } => {
                    out.push(target.clone());
                    inl(children, out);
                }
                Inline::Embed(e) => {
                    if let Some(blocks) = &e.blocks {
                        blocks_links(blocks, out);
                    }
                }
                _ => {}
            }
        }
    }
    fn blocks_links(blocks: &[Block], out: &mut Vec<LinkTarget>) {
        for b in blocks {
            match b {
                Block::Heading { inlines, .. } | Block::Paragraph(inlines) => inl(inlines, out),
                Block::Quote(bs) => blocks_links(bs, out),
                Block::Callout(c) => {
                    inl(&c.title, out);
                    blocks_links(&c.blocks, out);
                }
                Block::List(l) => {
                    for item in &l.items {
                        blocks_links(&item.blocks, out);
                    }
                }
                Block::Table(t) => {
                    for c in &t.header {
                        inl(c, out);
                    }
                    for r in &t.rows {
                        for c in r {
                            inl(c, out);
                        }
                    }
                }
                Block::Embed(e) => {
                    if let Some(blocks) = &e.blocks {
                        blocks_links(blocks, out);
                    }
                }
                Block::Footnote { blocks, .. } => blocks_links(blocks, out),
                _ => {}
            }
        }
    }
    blocks_links(&doc.blocks, &mut out);
    out
}

/// Normalize a raw link target for vault link resolution.
pub fn clean_link_target(t: &str) -> String {
    let t = t.trim().trim_start_matches("./");
    let t = match t.rfind('#') {
        Some(i) => &t[..i],
        None => t,
    };
    normalize_rel(t).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::{build_index_sync, VaultIndex};

    fn empty_index() -> VaultIndex {
        VaultIndex::default()
    }

    fn parse_simple(md: &str) -> Doc {
        let idx = empty_index();
        let ctx = ParseCtx {
            vault_root: Path::new("/nonexistent"),
            index: &idx,
            source_rel: "note.md",
            max_embed_depth: 2,
        };
        parse_note(md, &ctx)
    }

    fn first_para(doc: &Doc) -> &Vec<Inline> {
        match &doc.blocks[0] {
            Block::Paragraph(p) => p,
            other => panic!("expected paragraph, got {other:?}"),
        }
    }

    #[test]
    fn frontmatter_properties_and_body_offset() {
        let md = "---\ntitle: Hello\ntags: [a, b]\ncount: 3\nnested:\n  x: 1\n  y: two\nlist:\n  - one\n  - two\n---\nBody text\n";
        let (fm, body_start) = split_frontmatter(md);
        assert!(fm.error.is_none());
        assert_eq!(&md[body_start..], "Body text\n");
        let keys: Vec<&str> = fm.entries.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, vec!["title", "tags", "count", "nested", "list"]);
        assert_eq!(fm.entries[0].value, "Hello");
        assert_eq!(fm.entries[1].value, "a, b");
        assert_eq!(fm.entries[2].value, "3");
        assert_eq!(fm.entries[3].value, "x: 1, y: two");
        assert_eq!(fm.entries[4].value, "one, two");
        assert_eq!(
            frontmatter_tags(&fm),
            vec!["a".to_string(), "b".to_string()]
        );
    }

    #[test]
    fn frontmatter_invalid_yaml_is_reported_but_body_kept() {
        let md = "---\ntitle: [unclosed\n---\n# Heading\n";
        let (fm, body_start) = split_frontmatter(md);
        assert!(fm.error.is_some());
        assert_eq!(&md[body_start..], "# Heading\n");
        let doc = parse_note(
            md,
            &ParseCtx {
                vault_root: Path::new("/nonexistent"),
                index: &empty_index(),
                source_rel: "n.md",
                max_embed_depth: 2,
            },
        );
        assert!(doc.fm_error.is_some());
        assert!(matches!(doc.blocks[0], Block::Heading { level: 1, .. }));
    }

    #[test]
    fn frontmatter_missing_delimiter_is_not_frontmatter() {
        let md = "---\njust a rule then text\n";
        let (fm, body_start) = split_frontmatter(md);
        assert!(fm.entries.is_empty());
        assert!(fm.error.is_none());
        assert_eq!(body_start, 0);
    }

    #[test]
    fn callouts_kinds_folds_titles_and_nesting() {
        let md = "> [!tip]- Custom **title**\n> Body line one\n> line two\n>\n> > [!warning] Nested\n> > inner body\n\n> [!unknown] Weird\n\n> [!NOTE]\n> Plain alert style\n";
        let doc = parse_simple(md);
        let Block::Callout(c) = &doc.blocks[0] else {
            panic!("expected callout: {:?}", doc.blocks[0])
        };
        assert_eq!(c.kind, CalloutKind::Tip);
        assert_eq!(c.fold, Fold::Closed);
        assert_eq!(plain_text(&c.title), "Custom title");
        assert!(c
            .title
            .iter()
            .any(|i| matches!(i, Inline::Text(t) if t.fmt.bold && t.text == "title")));
        // Body: paragraph + nested callout
        assert!(matches!(c.blocks[0], Block::Paragraph(_)));
        let Block::Callout(nested) = &c.blocks[1] else {
            panic!("expected nested callout: {:?}", c.blocks)
        };
        assert_eq!(nested.kind, CalloutKind::Warning);
        assert_eq!(plain_text(&nested.title), "Nested");
        assert_eq!(nested.fold, Fold::Default);
        let Block::Paragraph(txt) = &nested.blocks[0] else {
            panic!()
        };
        assert_eq!(plain_text(txt), "inner body");

        let Block::Callout(u) = &doc.blocks[1] else {
            panic!()
        };
        assert_eq!(u.kind, CalloutKind::Unknown("unknown".into()));
        assert_eq!(u.kind.label(), "Unknown");
        assert_eq!(plain_text(&u.title), "Weird");

        let Block::Callout(n) = &doc.blocks[2] else {
            panic!()
        };
        assert_eq!(n.kind, CalloutKind::Note);
        assert!(n.title.is_empty());
        assert_eq!(
            plain_text(&match &n.blocks[0] {
                Block::Paragraph(p) => p,
                _ => panic!(),
            }),
            "Plain alert style"
        );
    }

    #[test]
    fn plain_blockquote_stays_quote() {
        let doc = parse_simple("> just a quote\n> second\n");
        let Block::Quote(bs) = &doc.blocks[0] else {
            panic!()
        };
        assert_eq!(bs.len(), 1);
    }

    #[test]
    fn headings_slugs_and_duplicates() {
        let doc = parse_simple("# Hello World!\n\n## Hello World!\n\n### `code` & *em*\n");
        let slugs: Vec<String> = doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                Block::Heading { slug, .. } => Some(slug.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(slugs, vec!["hello-world", "hello-world-1", "code-em"]);
    }

    #[test]
    fn highlight_tags_strikethrough_and_wikilinks() {
        let doc = parse_simple("This is ==very important== and #project/sub plus C# and #123 and [[Other Note|Alias]] and [[Missing]].\n");
        let p = first_para(&doc);
        let hl: Vec<&str> = p
            .iter()
            .filter_map(|i| match i {
                Inline::Text(t) if t.fmt.highlight => Some(t.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(hl, vec!["very important"]);
        let tags: Vec<String> = p
            .iter()
            .filter_map(|i| match i {
                Inline::Link {
                    target: LinkTarget::Tag(t),
                    ..
                } => Some(t.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(tags, vec!["project/sub"]);
        let links: Vec<LinkTarget> = p
            .iter()
            .filter_map(|i| match i {
                Inline::Link { target, .. } if !matches!(target, LinkTarget::Tag(_)) => {
                    Some(target.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(links.len(), 2);
        assert!(
            matches!(&links[0], LinkTarget::Note { target, heading: None, .. } if target == "Other Note")
        );
        assert!(
            matches!(&links[1], LinkTarget::Note { target, resolved: None, .. } if target == "Missing")
        );
    }

    #[test]
    fn hard_break_and_code_and_math() {
        let doc =
            parse_simple("line one\\\nline two\n\nsome `code` and $x^2$ math\n\n$$\na+b\n$$\n");
        let p = first_para(&doc);
        assert!(p.iter().any(|i| matches!(i, Inline::Break)));
        let Block::Paragraph(p2) = &doc.blocks[1] else {
            panic!()
        };
        assert!(p2
            .iter()
            .any(|i| matches!(i, Inline::Text(t) if t.fmt.code && t.text == "code")));
        assert!(p2
            .iter()
            .any(|i| matches!(i, Inline::Math { display: false, .. })));
        let Block::Paragraph(p3) = &doc.blocks[2] else {
            panic!("{:?}", doc.blocks[2])
        };
        assert!(p3
            .iter()
            .any(|i| matches!(i, Inline::Math { display: true, tex } if tex == "a+b")));
    }

    #[test]
    fn task_lists_and_nested_lists() {
        let doc = parse_simple("- [x] done\n- [ ] todo\n  - nested\n\n1. first\n2. second\n");
        let Block::List(l) = &doc.blocks[0] else {
            panic!()
        };
        assert!(!l.ordered);
        assert_eq!(l.items.len(), 2);
        assert_eq!(l.items[0].task, Some(true));
        assert_eq!(l.items[1].task, Some(false));
        // nested list inside second item
        assert!(l.items[1]
            .blocks
            .iter()
            .any(|b| matches!(b, Block::List(_))));
        let Block::List(ol) = &doc.blocks[1] else {
            panic!()
        };
        assert!(ol.ordered);
        assert_eq!(ol.start, 1);
        assert_eq!(ol.items.len(), 2);
    }

    #[test]
    fn tables_parse_alignments_and_cells() {
        let doc = parse_simple("| Name | Qty |\n|:-----|----:|\n| foo  | 2   |\n| bar  | 10  |\n");
        let Block::Table(t) = &doc.blocks[0] else {
            panic!()
        };
        assert_eq!(t.header.len(), 2);
        assert_eq!(plain_text(&t.header[0]), "Name");
        assert_eq!(t.rows.len(), 2);
        assert_eq!(plain_text(&t.rows[1][1]), "10");
        assert!(matches!(t.align[0], Alignment::Left));
        assert!(matches!(t.align[1], Alignment::Right));
    }

    #[test]
    fn code_blocks_and_footnotes_and_html() {
        let doc = parse_simple("```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\nText[^1]\n\n[^1]: Footnote body\n\n<div>raw</div>\n\n---\n");
        let Block::Code { lang, lines, .. } = &doc.blocks[0] else {
            panic!()
        };
        assert_eq!(lang.as_deref(), Some("rust"));
        assert_eq!(lines.len(), 3);
        let Block::Paragraph(p) = &doc.blocks[1] else {
            panic!()
        };
        assert!(p
            .iter()
            .any(|i| matches!(i, Inline::Footnote(l) if l == "1")));
        let Block::Footnote { label, blocks } = &doc.blocks[2] else {
            panic!("{:?}", doc.blocks[2])
        };
        assert_eq!(label, "1");
        assert!(!blocks.is_empty());
        assert!(matches!(doc.blocks[3], Block::Html(_)));
        assert!(matches!(doc.blocks[4], Block::Rule));
    }

    #[test]
    fn local_images_and_embeds_use_index() {
        let dir = std::env::temp_dir().join(format!("shiori-md-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("Other.md"), "# Other\n\nEmbedded body\n").unwrap();
        std::fs::write(
            dir.join("sub").join("Target.md"),
            "# Intro\n\n## Part\n\nPart body\n\n### Sub\n\nSub body\n\n## Next\n\nNext body\n",
        )
        .unwrap();
        // 1x1 PNG
        let png: [u8; 69] = [
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x08,
            0xd7, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xdd, 0x8d,
            0xb0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        std::fs::write(dir.join("pic.png"), png).unwrap();
        let idx = build_index_sync(&dir, &[]);
        let md = "![[pic.png|120]]\n\n![[Other]]\n\n![[Other#Missing]]\n\n![[Target#Part]]\n\n![A caption](pic.png \"t\")\n\n![](missing.png)\n\n![[nope]]\n\n![[doc.pdf]]\n";
        let ctx = ParseCtx {
            vault_root: &dir,
            index: &idx,
            source_rel: "note.md",
            max_embed_depth: 2,
        };
        let doc = parse_note(md, &ctx);
        let Block::Image(img) = &doc.blocks[0] else {
            panic!("{:?}", doc.blocks[0])
        };
        assert_eq!(img.rel.as_deref(), Some("pic.png"));
        assert_eq!(img.width_hint, Some(120));
        assert_eq!(img.dims, Some((1, 1)));
        let Block::Embed(e) = &doc.blocks[1] else {
            panic!("{:?}", doc.blocks[1])
        };
        assert_eq!(e.note_rel.as_deref(), Some("Other.md"));
        assert!(e.placeholder.is_none());
        let blocks = e.blocks.as_ref().unwrap();
        assert!(matches!(&blocks[0], Block::Heading { .. }));
        let Block::Embed(e2) = &doc.blocks[2] else {
            panic!()
        };
        assert!(e2
            .placeholder
            .as_ref()
            .unwrap()
            .contains("heading not found"));
        let Block::Embed(e3) = &doc.blocks[3] else {
            panic!("{:?}", doc.blocks[3])
        };
        let b3 = e3.blocks.as_ref().unwrap();
        // section Part includes: Part body paragraph, Sub heading, Sub body paragraph
        assert_eq!(b3.len(), 3);
        let Block::Image(img2) = &doc.blocks[4] else {
            panic!("{:?}", doc.blocks[4])
        };
        assert_eq!(img2.rel.as_deref(), Some("pic.png"));
        assert_eq!(img2.alt, "A caption");
        let Block::Image(img3) = &doc.blocks[5] else {
            panic!()
        };
        assert_eq!(img3.reason.as_deref(), Some("not found"));
        let Block::Embed(e4) = &doc.blocks[6] else {
            panic!()
        };
        assert_eq!(e4.placeholder.as_deref(), Some("note not found"));
        let Block::Embed(e5) = &doc.blocks[7] else {
            panic!()
        };
        assert!(e5
            .placeholder
            .as_ref()
            .unwrap()
            .contains("cannot embed .pdf"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn embed_cycles_and_depth_are_stopped() {
        let dir = std::env::temp_dir().join(format!("shiori-md-cycle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("A.md"), "A body\n\n![[B]]\n").unwrap();
        std::fs::write(dir.join("B.md"), "B body\n\n![[A]]\n").unwrap();
        std::fs::write(dir.join("Deep.md"), "![[A]]\n").unwrap();
        let idx = build_index_sync(&dir, &[]);
        let ctx = ParseCtx {
            vault_root: &dir,
            index: &idx,
            source_rel: "A.md",
            max_embed_depth: 4,
        };
        let doc = parse_note(&std::fs::read_to_string(dir.join("A.md")).unwrap(), &ctx);
        let Block::Embed(eb) = &doc.blocks[1] else {
            panic!("{:?}", doc.blocks)
        };
        let bblocks = eb.blocks.as_ref().unwrap();
        let Block::Embed(ea) = &bblocks[1] else {
            panic!("{:?}", bblocks)
        };
        assert!(ea.placeholder.as_ref().unwrap().contains("cycle"));

        let ctx2 = ParseCtx {
            vault_root: &dir,
            index: &idx,
            source_rel: "Deep.md",
            max_embed_depth: 1,
        };
        let doc2 = parse_note("![[A]]\n", &ctx2);
        let Block::Embed(e) = &doc2.blocks[0] else {
            panic!()
        };
        let inner = e.blocks.as_ref().unwrap();
        let Block::Embed(nested) = &inner[1] else {
            panic!("{:?}", inner)
        };
        assert!(nested.placeholder.as_ref().unwrap().contains("depth"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn block_ids_are_stripped() {
        let doc = parse_simple("Some paragraph text ^abc123\n");
        let p = first_para(&doc);
        assert_eq!(plain_text(p), "Some paragraph text");
    }
}
