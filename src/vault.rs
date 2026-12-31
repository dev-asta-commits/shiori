//! Vault index: file walk, metadata/backlink/tag extraction, link resolution and
//! the background worker that builds indexes and loads notes.

use crate::markdown::{
    frontmatter_aliases, frontmatter_tags, parse_note, split_frontmatter, Doc, Frontmatter,
    ImageBlock, ParseCtx, IMAGE_EXTS,
};
use crate::util::{file_ext_lower, file_name, file_stem, normalize_rel, parent_rel};
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Markdown,
    Image,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub rel: String,
    pub title: String,
    pub kind: FileKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutLink {
    /// Destination as written (without alias), e.g. `Note#Heading` or `https://…`.
    pub dest: String,
    pub heading: Option<String>,
    pub wiki: bool,
    pub embed: bool,
    pub line: usize,
    pub snippet: String,
}

#[derive(Clone, Debug, Default)]
pub struct NoteMeta {
    pub rel: String,
    pub title: String,
    pub aliases: Vec<String>,
    pub tags: Vec<String>,
    pub links: Vec<OutLink>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backlink {
    pub from: String,
    pub line: usize,
    pub snippet: String,
}

#[derive(Clone, Debug, Default)]
pub struct VaultIndex {
    pub root: PathBuf,
    pub files: Vec<FileEntry>,
    pub notes: BTreeMap<String, NoteMeta>,
    lower_notes: HashMap<String, String>,
    stem_map: HashMap<String, Vec<String>>,
    alias_map: HashMap<String, Vec<String>>,
    lower_files: HashMap<String, String>,
    pub tags: BTreeMap<String, Vec<String>>,
    pub backlinks: HashMap<String, Vec<Backlink>>,
}

pub fn kind_for_name(name: &str) -> FileKind {
    let ext = file_ext_lower(name);
    if ext == "md" || ext == "markdown" {
        FileKind::Markdown
    } else if IMAGE_EXTS.contains(&ext.as_str()) {
        FileKind::Image
    } else {
        FileKind::Other
    }
}

fn is_ignored(rel: &str, name: &str, ignore: &[String]) -> bool {
    for raw in ignore {
        let ig = raw.trim().trim_matches('/');
        if ig.is_empty() {
            continue;
        }
        if name == ig || rel == ig || rel.starts_with(&format!("{ig}/")) {
            return true;
        }
    }
    false
}

fn walk_files(root: &Path, ignore: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut stack: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    let mut first = true;
    while let Some((dir, prefix)) = stack.pop() {
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) => {
                if first {
                    return Err(format!("cannot read vault {}: {e}", root.display()));
                }
                continue;
            }
        };
        first = false;
        let mut entries: Vec<(String, PathBuf, bool)> = Vec::new();
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if is_ignored(&rel, &name, ignore) {
                continue;
            }
            let path = ent.path();
            // Do not follow symlinks to directories (avoid cycles); symlinked files are fine.
            let meta = match std::fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(_) => continue,
            };
            let is_dir = meta.is_dir() || (meta.file_type().is_symlink() && path.is_dir());
            if meta.file_type().is_symlink() && path.is_dir() {
                continue;
            }
            entries.push((name, path, is_dir));
        }
        entries.sort_by(|a, b| {
            a.0.to_lowercase()
                .cmp(&b.0.to_lowercase())
                .then(a.0.cmp(&b.0))
        });
        // Push dirs in reverse so they pop in sorted order.
        for (name, path, is_dir) in entries.into_iter().rev() {
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if is_dir {
                stack.push((path, rel));
            } else {
                out.push(rel);
            }
        }
    }
    out.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then(a.cmp(b)));
    Ok(out)
}

fn is_external_dest(dest: &str) -> bool {
    let l = dest.to_ascii_lowercase();
    l.starts_with("http://")
        || l.starts_with("https://")
        || l.starts_with("mailto:")
        || l.starts_with("tel:")
        || l.starts_with("ftp://")
        || l.starts_with("//")
}

fn line_and_snippet(content: &str, offset: usize) -> (usize, String) {
    let off = offset.min(content.len());
    let line = content[..off].bytes().filter(|b| *b == b'\n').count() + 1;
    let snippet = content
        .lines()
        .nth(line - 1)
        .unwrap_or("")
        .trim()
        .to_string();
    (line, snippet)
}

/// Scan a text fragment for inline `#tags`; returns tags and the last char seen.
fn scan_inline_tags(text: &str, prev: Option<char>, out: &mut Vec<String>) -> Option<char> {
    let chars: Vec<char> = text.chars().collect();
    let mut prev = prev;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '#' {
            let boundary = match prev {
                None => true,
                Some(p) => !(p.is_alphanumeric() || p == '_' || p == '/' || p == '&' || p == '#'),
            };
            if boundary {
                let mut j = i + 1;
                while j < chars.len()
                    && (chars[j].is_alphanumeric()
                        || chars[j] == '_'
                        || chars[j] == '-'
                        || chars[j] == '/')
                {
                    j += 1;
                }
                while j > i + 1 && (chars[j - 1] == '/' || chars[j - 1] == '-') {
                    j -= 1;
                }
                if j > i + 1 {
                    let tag: String = chars[i + 1..j].iter().collect();
                    if tag.chars().any(|ch| !ch.is_ascii_digit()) && !tag.starts_with('/') {
                        out.push(tag.to_lowercase());
                        prev = Some(chars[j - 1]);
                        i = j;
                        continue;
                    }
                }
            }
        }
        prev = Some(c);
        i += 1;
    }
    prev
}

fn extract_links_and_tags(
    content: &str,
    fm: &Frontmatter,
    body_start: usize,
) -> (Vec<OutLink>, Vec<String>) {
    let body = &content[body_start.min(content.len())..];
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_FOOTNOTES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_MATH);
    opts.insert(Options::ENABLE_WIKILINKS);
    opts.insert(Options::ENABLE_HEADING_ATTRIBUTES);
    let mut links = Vec::new();
    let mut tags: Vec<String> = frontmatter_tags(fm);
    let mut pending: Option<(bool, String, bool, usize)> = None;
    let mut code_depth = 0usize;
    let mut prev_char: Option<char> = None;
    for (ev, range) in Parser::new_ext(body, opts).into_offset_iter() {
        match ev {
            Event::Start(Tag::CodeBlock(_)) => code_depth += 1,
            Event::End(TagEnd::CodeBlock) => code_depth = code_depth.saturating_sub(1),
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                ..
            }) => {
                let wiki = matches!(link_type, LinkType::WikiLink { .. });
                pending = Some((false, dest_url.to_string(), wiki, body_start + range.start));
            }
            Event::Start(Tag::Image {
                link_type,
                dest_url,
                ..
            }) => {
                let wiki = matches!(link_type, LinkType::WikiLink { .. });
                pending = Some((true, dest_url.to_string(), wiki, body_start + range.start));
            }
            Event::End(TagEnd::Link) | Event::End(TagEnd::Image) => {
                if let Some((embed, dest, wiki, offset)) = pending.take() {
                    let dest = dest.trim().to_string();
                    let (line, snippet) = line_and_snippet(content, offset);
                    if wiki {
                        let (target, heading) = match dest.find('#') {
                            Some(i) => (dest[..i].trim(), Some(dest[i + 1..].trim().to_string())),
                            None => (dest.as_str(), None),
                        };
                        if target.is_empty() && !embed {
                            // same-note anchor link: not an outgoing link
                        } else if !target.is_empty() {
                            links.push(OutLink {
                                dest: target.to_string(),
                                heading: heading.filter(|h| !h.is_empty()),
                                wiki: true,
                                embed,
                                line,
                                snippet,
                            });
                        }
                    } else {
                        let dest_dec = dest.replace("%20", " ");
                        if dest_dec.starts_with('#') || dest_dec.is_empty() {
                            // anchor only
                        } else if is_external_dest(&dest_dec) {
                            links.push(OutLink {
                                dest: dest_dec,
                                heading: None,
                                wiki: false,
                                embed,
                                line,
                                snippet,
                            });
                        } else {
                            let (path, heading) = match dest_dec.find('#') {
                                Some(i) => (
                                    dest_dec[..i].to_string(),
                                    Some(dest_dec[i + 1..].to_string()),
                                ),
                                None => (dest_dec.clone(), None),
                            };
                            links.push(OutLink {
                                dest: path,
                                heading: heading.filter(|h| !h.is_empty()),
                                wiki: false,
                                embed,
                                line,
                                snippet,
                            });
                        }
                    }
                }
            }
            Event::Text(t) => {
                if pending.is_none() && code_depth == 0 {
                    prev_char = scan_inline_tags(&t, prev_char, &mut tags);
                }
            }
            Event::SoftBreak | Event::HardBreak | Event::Rule => prev_char = None,
            _ => {}
        }
    }
    tags.sort();
    tags.dedup();
    (links, tags)
}

/// Build the vault index synchronously. `progress` is called with (done, total).
pub fn build_index(
    root: &Path,
    ignore: &[String],
    progress: &mut dyn FnMut(usize, usize),
) -> Result<VaultIndex, String> {
    let rels = walk_files(root, ignore)?;
    let total = rels.len();
    let mut files: Vec<FileEntry> = Vec::with_capacity(total);
    let mut notes: BTreeMap<String, NoteMeta> = BTreeMap::new();
    let mut lower_notes: HashMap<String, String> = HashMap::new();
    let mut stem_map: HashMap<String, Vec<String>> = HashMap::new();
    let mut alias_map: HashMap<String, Vec<String>> = HashMap::new();
    let mut lower_files: HashMap<String, String> = HashMap::new();
    let mut tags_map: BTreeMap<String, Vec<String>> = BTreeMap::new();

    progress(0, total);
    for (i, rel) in rels.into_iter().enumerate() {
        let name = file_name(&rel).to_string();
        let kind = kind_for_name(&name);
        let title = match kind {
            FileKind::Markdown => file_stem(&name).to_string(),
            _ => name.clone(),
        };
        files.push(FileEntry {
            rel: rel.clone(),
            title: title.clone(),
            kind,
        });
        lower_files
            .entry(rel.to_lowercase())
            .or_insert_with(|| rel.clone());
        if kind == FileKind::Markdown {
            let mut meta = NoteMeta {
                rel: rel.clone(),
                title: title.clone(),
                ..Default::default()
            };
            let lower_rel = rel.to_lowercase();
            lower_notes
                .entry(lower_rel.clone())
                .or_insert_with(|| rel.clone());
            stem_map
                .entry(file_stem(&name).to_lowercase())
                .or_default()
                .push(rel.clone());
            if let Ok(content) = std::fs::read_to_string(root.join(&rel)) {
                let (fm, body_start) = split_frontmatter(&content);
                meta.aliases = frontmatter_aliases(&fm);
                let (links, tags) = extract_links_and_tags(&content, &fm, body_start);
                meta.links = links;
                meta.tags = tags;
                for alias in &meta.aliases {
                    alias_map
                        .entry(alias.to_lowercase())
                        .or_default()
                        .push(rel.clone());
                }
                for tag in &meta.tags {
                    let list = tags_map.entry(tag.clone()).or_default();
                    if !list.iter().any(|r| r == &rel) {
                        list.push(rel.clone());
                    }
                }
            }
            notes.insert(rel.clone(), meta);
        }
        if (i + 1) % 16 == 0 || i + 1 == total {
            progress(i + 1, total);
        }
    }
    for v in stem_map.values_mut() {
        v.sort();
        v.dedup();
    }
    for v in alias_map.values_mut() {
        v.sort();
        v.dedup();
    }
    for v in tags_map.values_mut() {
        v.sort();
        v.dedup();
    }

    let mut idx = VaultIndex {
        root: root.to_path_buf(),
        files,
        notes,
        lower_notes,
        stem_map,
        alias_map,
        lower_files,
        tags: tags_map,
        backlinks: HashMap::new(),
    };

    // Resolve note links into backlinks.
    let mut backlinks: HashMap<String, Vec<Backlink>> = HashMap::new();
    let snapshot: Vec<(String, Vec<OutLink>)> = idx
        .notes
        .iter()
        .map(|(rel, meta)| (rel.clone(), meta.links.clone()))
        .collect();
    for (from_rel, links) in snapshot {
        let mut seen: HashSet<(String, usize)> = HashSet::new();
        for link in links {
            if !link.wiki && is_external_dest(&link.dest) {
                continue;
            }
            let ext = file_ext_lower(&link.dest);
            if !ext.is_empty() && ext != "md" && ext != "markdown" {
                continue; // attachments can't have backlinks
            }
            if let Some(target) = idx.resolve_note(&link.dest, &from_rel) {
                if target != from_rel && seen.insert((target.clone(), link.line)) {
                    backlinks.entry(target).or_default().push(Backlink {
                        from: from_rel.clone(),
                        line: link.line,
                        snippet: link.snippet.clone(),
                    });
                }
            }
        }
    }
    for v in backlinks.values_mut() {
        v.sort_by(|a, b| {
            a.from
                .to_lowercase()
                .cmp(&b.from.to_lowercase())
                .then(a.line.cmp(&b.line))
        });
        v.dedup_by(|a, b| a.from == b.from && a.line == b.line);
    }
    idx.backlinks = backlinks;
    Ok(idx)
}

pub fn build_index_sync(root: &Path, ignore: &[String]) -> VaultIndex {
    build_index(root, ignore, &mut |_, _| {}).unwrap_or_default()
}

fn strip_md_suffix(s: &str) -> &str {
    let lower = s.to_lowercase();
    if lower.ends_with(".markdown") {
        &s[..s.len() - 9]
    } else if lower.ends_with(".md") {
        &s[..s.len() - 3]
    } else {
        s
    }
}

fn clean_target(target: &str) -> Option<String> {
    let t = target.trim().replace('\\', "/");
    let t = t.trim_start_matches("./");
    let norm = normalize_rel(t)?;
    Some(norm)
}

impl VaultIndex {
    /// Find the markdown note matching `target` from `from_rel`.
    pub fn resolve_note(&self, target: &str, from_rel: &str) -> Option<String> {
        let clean = target.trim().replace('\\', "/");
        let clean = clean.trim_start_matches("./").to_string();
        let norm = clean_target(&clean)?;
        let bare = strip_md_suffix(&norm);
        let bare_lower = bare.to_lowercase();
        let has_slash = bare.contains('/');

        if has_slash {
            // 1. Exact vault-relative path.
            if let Some(rel) = self.lower_notes.get(&bare_lower) {
                return Some(rel.clone());
            }
            // 2. Relative to the source note's folder.
            if let Some(parent) = parent_rel(from_rel) {
                if let Some(joined) = normalize_rel(&format!("{parent}/{bare}")) {
                    if let Some(rel) = self.lower_notes.get(&joined.to_lowercase()) {
                        return Some(rel.clone());
                    }
                }
            }
            // 3. Suffix match, shortest path wins.
            let suffix = format!("/{bare_lower}");
            let mut matches: Vec<&String> = self
                .notes
                .keys()
                .filter(|rel| {
                    let r = rel.to_lowercase();
                    let rbare = strip_md_suffix(&r);
                    rbare == bare_lower || rbare.ends_with(&suffix)
                })
                .collect();
            matches.sort_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)));
            return matches.first().map(|s| (*s).clone());
        }

        // No slash: same-folder preference, then unique/shortest basename, then aliases.
        let from_parent = parent_rel(from_rel).map(|s| s.to_string());
        let pick = |cands: &[String]| -> Option<String> {
            if cands.is_empty() {
                return None;
            }
            if let Some(p) = &from_parent {
                let same: Vec<&String> = cands
                    .iter()
                    .filter(|c| parent_rel(c).map(|cp| cp == p).unwrap_or(false))
                    .collect();
                if same.len() == 1 {
                    return Some(same[0].clone());
                }
            }
            let mut sorted: Vec<&String> = cands.iter().collect();
            sorted.sort_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)));
            sorted.first().map(|s| (*s).clone())
        };
        if let Some(cands) = self.stem_map.get(&bare_lower) {
            if let Some(rel) = pick(cands) {
                return Some(rel);
            }
        }
        if let Some(cands) = self.alias_map.get(&bare_lower) {
            if let Some(rel) = pick(cands) {
                return Some(rel);
            }
        }
        // Exact rel of a root-level note (e.g. case differences).
        self.lower_notes.get(&format!("{bare_lower}.md")).cloned()
    }

    /// Find a non-markdown vault file (attachment / image) matching `target`.
    pub fn resolve_file(&self, target: &str, from_rel: &str) -> Option<String> {
        let norm = clean_target(target)?;
        let lower = norm.to_lowercase();
        let is_file = |rel: &String| {
            self.files
                .iter()
                .any(|f| &f.rel == rel && f.kind != FileKind::Markdown)
        };
        // 1. Exact vault-relative path.
        if let Some(rel) = self.lower_files.get(&lower) {
            if is_file(rel) {
                return Some(rel.clone());
            }
        }
        // 2. Relative to source folder.
        let from_parent = parent_rel(from_rel);
        if let Some(parent) = from_parent {
            if let Some(joined) = normalize_rel(&format!("{parent}/{norm}")) {
                if let Some(rel) = self.lower_files.get(&joined.to_lowercase()) {
                    if is_file(rel) {
                        return Some(rel.clone());
                    }
                }
            }
        }
        let base = file_name(&lower).to_string();
        // 3. Suffix and basename matches among non-markdown files.
        let mut suffix_matches: Vec<&FileEntry> = Vec::new();
        let mut base_matches: Vec<&FileEntry> = Vec::new();
        for f in &self.files {
            if f.kind == FileKind::Markdown {
                continue;
            }
            let rl = f.rel.to_lowercase();
            if rl.ends_with(&format!("/{lower}")) || rl == lower {
                suffix_matches.push(f);
            }
            if file_name(&rl) == base {
                base_matches.push(f);
            }
        }
        let pick = |cands: &[&FileEntry]| -> Option<String> {
            if cands.is_empty() {
                return None;
            }
            if let Some(p) = from_parent {
                let same: Vec<&&FileEntry> = cands
                    .iter()
                    .filter(|f| parent_rel(&f.rel).map(|cp| cp == p).unwrap_or(false))
                    .collect();
                if same.len() == 1 {
                    return Some(same[0].rel.clone());
                }
            }
            let mut sorted: Vec<&FileEntry> = cands.to_vec();
            sorted.sort_by(|a, b| a.rel.len().cmp(&b.rel.len()).then(a.rel.cmp(&b.rel)));
            sorted.first().map(|f| f.rel.clone())
        };
        if let Some(rel) = pick(&suffix_matches) {
            return Some(rel);
        }
        pick(&base_matches)
    }

    pub fn note_title(&self, rel: &str) -> Option<String> {
        self.notes.get(rel).map(|m| m.title.clone())
    }

    pub fn note_meta(&self, rel: &str) -> Option<&NoteMeta> {
        self.notes.get(rel)
    }

    pub fn file_entry(&self, rel: &str) -> Option<&FileEntry> {
        self.files.iter().find(|f| f.rel == rel)
    }

    pub fn backlinks_of(&self, rel: &str) -> &[Backlink] {
        self.backlinks.get(rel).map(|v| v.as_slice()).unwrap_or(&[])
    }

    pub fn notes_with_tag(&self, tag: &str) -> &[String] {
        let key = tag.trim().trim_start_matches('#').to_lowercase();
        self.tags.get(&key).map(|v| v.as_slice()).unwrap_or(&[])
    }

    /// Display title for a vault-relative path.
    pub fn title_for(&self, rel: &str) -> String {
        match self.file_entry(rel) {
            Some(f) => f.title.clone(),
            None => file_stem(file_name(rel)).to_string(),
        }
    }
}

// ---------------------------------------------------------------------------
// Loading notes (worker side)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum LoadedContent {
    Note(Doc),
    Image(ImageBlock),
    Other { rel: String, size: Option<u64> },
    Error(String),
}

/// Resolve an outgoing link from a note to a navigable target.
#[derive(Clone, Debug, PartialEq)]
pub enum ResolvedOutLink {
    Note {
        rel: String,
        heading: Option<String>,
    },
    File {
        rel: String,
    },
    External(String),
    Unresolved {
        target: String,
        is_file: bool,
    },
}

/// Resolve an `OutLink` to a navigation target using the index and source note.
pub fn resolve_out_link(index: &VaultIndex, link: &OutLink, from_rel: &str) -> ResolvedOutLink {
    if !link.wiki && is_external_dest(&link.dest) {
        return ResolvedOutLink::External(link.dest.clone());
    }
    let ext = file_ext_lower(&link.dest);
    let file_like = !ext.is_empty() && ext != "md" && ext != "markdown";
    if file_like {
        return match index.resolve_file(&link.dest, from_rel) {
            Some(rel) => ResolvedOutLink::File { rel },
            None => ResolvedOutLink::Unresolved {
                target: link.dest.clone(),
                is_file: true,
            },
        };
    }
    match index.resolve_note(&link.dest, from_rel) {
        Some(rel) => ResolvedOutLink::Note {
            rel,
            heading: link.heading.clone(),
        },
        None => ResolvedOutLink::Unresolved {
            target: link.dest.clone(),
            is_file: false,
        },
    }
}

/// Load a file's preview content. Runs on the worker thread (may read embedded notes).
pub fn load_content(
    vault: &Path,
    index: &VaultIndex,
    rel: &str,
    max_embed_depth: usize,
) -> LoadedContent {
    let kind = index
        .file_entry(rel)
        .map(|f| f.kind)
        .unwrap_or_else(|| kind_for_name(rel));
    let abs = vault.join(rel);
    match kind {
        FileKind::Markdown => match std::fs::read_to_string(&abs) {
            Ok(content) => {
                let ctx = ParseCtx {
                    vault_root: vault,
                    index,
                    source_rel: rel,
                    max_embed_depth,
                };
                LoadedContent::Note(parse_note(&content, &ctx))
            }
            Err(e) => LoadedContent::Error(format!("cannot read {rel}: {e}")),
        },
        FileKind::Image => {
            let name = file_name(rel).to_string();
            let ext = file_ext_lower(rel);
            let (dims, reason) = if ext == "svg" {
                (None, Some("SVG cannot be shown inline".to_string()))
            } else {
                (crate::images::probe_file(&abs), None)
            };
            LoadedContent::Image(ImageBlock {
                rel: Some(rel.to_string()),
                abs: Some(abs),
                name,
                alt: String::new(),
                dims,
                width_hint: None,
                height_hint: None,
                remote: false,
                reason,
            })
        }
        FileKind::Other => {
            let size = std::fs::metadata(&abs).ok().map(|m| m.len());
            LoadedContent::Other {
                rel: rel.to_string(),
                size,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Background worker
// ---------------------------------------------------------------------------

pub const GREP_LIMIT: usize = 500;

#[derive(Debug, Clone, PartialEq)]
pub struct GrepHit {
    pub rel: String,
    pub line: usize,
    pub property: Option<String>,
    pub snippet: String,
    pub highlight: std::ops::Range<usize>,
    pub needle: String,
    pub occurrence: usize,
}

fn grep_query(query: &str) -> (Option<&'static str>, &str) {
    if let Some((key, pattern)) = query.split_once(':') {
        match key.to_ascii_lowercase().as_str() {
            "tag" | "tags" => return (Some("tag"), pattern.trim_start()),
            "alias" | "aliases" => return (Some("alias"), pattern.trim_start()),
            _ => {}
        }
    }
    (None, query)
}

// Search individual YAML values so anchors, quoted strings and #tags work
// independently of the way the property was serialized.
fn property_hits(
    rel: &str,
    text: &str,
    scope: Option<&str>,
    regex: &regex_automata::meta::Regex,
    limit: usize,
) -> Vec<GrepHit> {
    let (fm, body) = split_frontmatter(text);
    let mut hits = Vec::new();
    let Some(serde_yaml::Value::Mapping(map)) = fm.yaml else {
        return hits;
    };
    let lines: Vec<_> = text[..body].lines().collect();
    for (key, value) in map {
        let Some(key) = key.as_str() else { continue };
        let field = match key.to_ascii_lowercase().as_str() {
            "tags" | "tag" => "tag",
            "aliases" | "alias" => "alias",
            _ => continue,
        };
        if scope.is_some_and(|s| s != field) {
            continue;
        }
        let key_line = lines
            .iter()
            .position(|l| {
                l.split_once(':')
                    .is_some_and(|(k, _)| k.trim().trim_matches(['\'', '"']) == key)
            })
            .unwrap_or(0);
        let values = match &value {
            serde_yaml::Value::Sequence(seq) => {
                seq.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>()
            }
            serde_yaml::Value::String(s) if field == "tag" => {
                s.split(|c: char| c == ',' || c.is_whitespace()).collect()
            }
            serde_yaml::Value::String(s) => vec![s.as_str()],
            _ => continue,
        };
        for value in values {
            let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
            let bare = if field == "tag" {
                value.trim_start_matches('#')
            } else {
                &value
            };
            if bare.is_empty() {
                continue;
            }
            let display = if field == "tag" {
                format!("#{bare}")
            } else {
                value.clone()
            };
            let (m, offset) = match regex.find(&display) {
                Some(m) => (m, 0),
                None if field == "tag" => {
                    let Some(m) = regex.find(bare) else { continue };
                    (m, 1)
                }
                None => continue,
            };
            let from = m.start() + offset;
            let to = m.end() + offset;
            let line = lines
                .iter()
                .enumerate()
                .skip(key_line)
                .take_while(|(i, l)| *i == key_line || l.starts_with([' ', '\t', '-']))
                .find(|(i, l)| {
                    if *i == key_line {
                        l.split_once(':').is_some_and(|(_, v)| v.contains(&value))
                    } else {
                        l.contains(&value)
                    }
                })
                .map_or(key_line, |(i, _)| i);
            let prefix = format!("{key}: ");
            let left: String = display[..from].chars().rev().take(12).collect();
            let start = prefix.chars().count() + left.chars().count();
            hits.push(GrepHit {
                rel: rel.to_owned(),
                line: line + 1,
                property: Some(key.to_owned()),
                snippet: prefix
                    .chars()
                    .chain(left.chars().rev())
                    .chain(display[from..].chars().take(80))
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect(),
                highlight: start..start + display[from..to].chars().take(80).count(),
                needle: bare.to_owned(),
                occurrence: 0,
            });
            if hits.len() == limit {
                return hits;
            }
        }
    }
    hits
}

fn grep(
    index: &VaultIndex,
    query: &str,
    ticket: &std::sync::Weak<()>,
    include_properties: bool,
) -> Result<Vec<GrepHit>, String> {
    use regex_automata::{meta::Regex, util::syntax};
    let (scope, query) = grep_query(query);
    if !include_properties && scope.is_some() {
        return Err("Tag and alias grep is disabled".into());
    }
    let regex = Regex::builder()
        .syntax(syntax::Config::new().case_insensitive(true))
        .configure(Regex::config().nfa_size_limit(Some(4 * 1024 * 1024)))
        .build(query)
        .map_err(|_| "Invalid or oversized regular expression".to_owned())?;
    let mut hits = Vec::new();
    for rel in index.notes.keys() {
        if ticket.strong_count() == 0 {
            break;
        }
        let Ok(text) = std::fs::read_to_string(index.root.join(rel)) else {
            continue;
        };
        let mut occurrences = HashMap::new();
        let mut property_lines = std::collections::HashSet::new();
        if include_properties {
            let properties = property_hits(rel, &text, scope, &regex, GREP_LIMIT - hits.len());
            property_lines.extend(properties.iter().map(|h| h.line));
            hits.extend(properties);
        } else {
            // Exclude the raw YAML too, including continuation lines and indentless lists.
            let (_, body) = split_frontmatter(&text);
            let mut skip = false;
            for (i, line) in text[..body].lines().enumerate().skip(1) {
                if matches!(line.trim_end(), "---" | "...") {
                    break;
                }
                if !line.starts_with([' ', '\t', '-', '#']) && !line.is_empty() {
                    skip = line.split_once(':').is_some_and(|(key, _)| {
                        matches!(
                            key.trim()
                                .trim_matches(['\'', '"'])
                                .to_ascii_lowercase()
                                .as_str(),
                            "tag" | "tags" | "alias" | "aliases"
                        )
                    });
                }
                if skip {
                    property_lines.insert(i + 1);
                }
            }
        }
        if hits.len() == GREP_LIMIT {
            return Ok(hits);
        }
        if scope.is_some() {
            continue;
        }
        for (i, line) in text.lines().enumerate() {
            if ticket.strong_count() == 0 {
                return Ok(Vec::new());
            }
            if !property_lines.is_empty() && property_lines.contains(&(i + 1)) {
                continue;
            }
            let Some(m) = regex.find(line) else { continue };
            let before: String = line[..m.start()].chars().rev().take(8).collect();
            let start = before.chars().count();
            let needle: String = line[m.range()].chars().take(80).collect();
            let highlight = start..start + needle.chars().count();
            let needle = if needle.is_empty() {
                line.trim().chars().take(40).collect()
            } else {
                needle
            };
            let occurrence = occurrences.entry(needle.clone()).or_insert(0);
            let snippet = before
                .chars()
                .rev()
                .chain(line[m.start()..].chars().take(80))
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            hits.push(GrepHit {
                rel: rel.clone(),
                line: i + 1,
                property: None,
                snippet,
                highlight,
                needle,
                occurrence: *occurrence,
            });
            *occurrence += 1;
            if hits.len() == GREP_LIMIT {
                return Ok(hits);
            }
        }
    }
    Ok(hits)
}

#[derive(Debug)]
pub enum WorkerCmd {
    Grep {
        index: Arc<VaultIndex>,
        query: String,
        properties: bool,
        ticket: std::sync::Weak<()>,
    },
    Index {
        vault: PathBuf,
        ignore: Vec<String>,
        generation: u64,
    },
    Load {
        vault: PathBuf,
        rel: String,
        index: Arc<VaultIndex>,
        max_embed_depth: usize,
        generation: u64,
    },
}

#[derive(Debug)]
pub enum WorkerMsg {
    Grepped {
        ticket: std::sync::Weak<()>,
        result: Result<Vec<GrepHit>, String>,
    },
    IndexProgress {
        generation: u64,
        done: usize,
        total: usize,
    },
    Indexed {
        generation: u64,
        result: Result<Arc<VaultIndex>, String>,
    },
    NoteLoaded {
        generation: u64,
        rel: String,
        content: LoadedContent,
    },
}

pub struct Worker {
    pub tx: Sender<WorkerCmd>,
    pub rx: Receiver<WorkerMsg>,
}

/// Spawn the single background worker thread that serially processes index/load commands.
pub fn spawn_worker() -> Worker {
    let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
    let (msg_tx, msg_rx) = mpsc::channel::<WorkerMsg>();
    std::thread::Builder::new()
        .name("shiori-worker".into())
        .spawn(move || {
            while let Ok(cmd) = cmd_rx.recv() {
                match cmd {
                    WorkerCmd::Grep {
                        index,
                        query,
                        properties,
                        ticket,
                    } => {
                        if ticket.strong_count() == 0 {
                            continue;
                        }
                        let result = grep(&index, &query, &ticket, properties);
                        if ticket.strong_count() > 0 {
                            let _ = msg_tx.send(WorkerMsg::Grepped { ticket, result });
                        }
                    }
                    WorkerCmd::Index {
                        vault,
                        ignore,
                        generation,
                    } => {
                        let tx = msg_tx.clone();
                        let mut last_sent = 0usize;
                        let mut cb = |done: usize, total: usize| {
                            if done == 0 || done == total || done >= last_sent + 16 {
                                last_sent = done;
                                let _ = tx.send(WorkerMsg::IndexProgress {
                                    generation,
                                    done,
                                    total,
                                });
                            }
                        };
                        let result = build_index(&vault, &ignore, &mut cb).map(Arc::new);
                        if msg_tx
                            .send(WorkerMsg::Indexed { generation, result })
                            .is_err()
                        {
                            break;
                        }
                    }
                    WorkerCmd::Load {
                        vault,
                        rel,
                        index,
                        max_embed_depth,
                        generation,
                    } => {
                        let content = load_content(&vault, &index, &rel, max_embed_depth);
                        if msg_tx
                            .send(WorkerMsg::NoteLoaded {
                                generation,
                                rel,
                                content,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            }
        })
        .expect("failed to spawn worker thread");
    Worker {
        tx: cmd_tx,
        rx: msg_rx,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_vault(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("shiori-vault-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(root: &Path, rel: &str, content: &str) {
        let p = root.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(p, content).unwrap();
    }

    #[test]
    fn grep_searches_property_values_and_preserves_body_matches() {
        let dir = temp_vault("grep-properties");
        write(&dir, "A.md", "---\ntags: [Guide, work/rust]\naliases:\n  - Quick Start\n  - Other\n---\n#guide and Quick Start\n");
        write(
            &dir,
            "B.md",
            "---\ntag: other\nalias: First Place\nstatus: evergreen\n---\nGuide\n",
        );
        let index = build_index(&dir, &[], &mut |_, _| {}).unwrap();
        let live = Arc::new(());
        let search = |q| grep(&index, q, &Arc::downgrade(&live), true).unwrap();
        let plain = |q| grep(&index, q, &Arc::downgrade(&live), false).unwrap();
        assert_eq!(plain("guide").len(), 2);
        assert_eq!(plain("evergreen").len(), 1);
        assert_eq!(plain("Quick Start")[0].line, 7);
        assert!(plain("Other|First Place|work/rust").is_empty());
        let tags = search("#guide");
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0].snippet, "tags: #Guide");
        assert_eq!(tags[1].line, 7);
        assert_eq!(search("Guide").len(), 3);
        assert_eq!(search("tag:^guide$").len(), 1);
        assert_eq!(search("tags:#work/rust")[0].line, 2);
        assert_eq!(search("tag:other")[0].rel, "B.md");
        assert_eq!(search("alias:quick start").len(), 1);
        assert_eq!(search("^quick start$")[0].line, 4);
        assert_eq!(search("Quick Start").len(), 2);
        assert_eq!(search("aliases:first place")[0].rel, "B.md");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn index_builds_files_tags_aliases_and_backlinks() {
        let dir = temp_vault("index");
        write(&dir, "Alpha.md", "---\ntags: [Project, alpha]\naliases: [First, A1]\n---\n# Alpha\n\nLinks to [[Beta]] and [[sub/Gamma|G]] and #inline/tag and #Another.\nAlso [[Missing Note]] and [web](https://example.com) and [[Alpha]] self.\n");
        write(
            &dir,
            "Beta.md",
            "Beta body\n\n![[pics/pic.png]]\n\n[[Alpha#Intro|back to alpha]]\n",
        );
        write(
            &dir,
            "sub/Gamma.md",
            "---\ntags: project\n---\nGamma points to [[Beta]].\n",
        );
        write(&dir, "sub/Delta.md", "Delta\n");
        write(&dir, "pics/pic.png", "not really a png");
        write(&dir, ".obsidian/workspace.json", "{}");
        write(&dir, ".hidden.md", "hidden [[Alpha]]");
        write(&dir, "notes/Template.md", "tpl [[Alpha]]");
        let idx = build_index(
            &dir,
            &["notes/Template.md".into(), "notes".into()],
            &mut |_, _| {},
        )
        .unwrap();

        let rels: Vec<&str> = idx.files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(
            rels,
            vec![
                "Alpha.md",
                "Beta.md",
                "pics/pic.png",
                "sub/Delta.md",
                "sub/Gamma.md"
            ]
        );
        assert_eq!(idx.files[2].kind, FileKind::Image);

        let alpha = idx.note_meta("Alpha.md").unwrap();
        assert_eq!(
            alpha.tags,
            vec![
                "alpha".to_string(),
                "another".into(),
                "inline/tag".into(),
                "project".into()
            ]
        );
        assert_eq!(alpha.aliases, vec!["First".to_string(), "A1".into()]);

        // Resolve aliases and basenames.
        assert_eq!(
            idx.resolve_note("First", "Beta.md").as_deref(),
            Some("Alpha.md")
        );
        assert_eq!(
            idx.resolve_note("a1", "Beta.md").as_deref(),
            Some("Alpha.md")
        );
        assert_eq!(
            idx.resolve_note("Gamma", "Alpha.md").as_deref(),
            Some("sub/Gamma.md")
        );
        assert_eq!(
            idx.resolve_note("sub/Gamma", "Alpha.md").as_deref(),
            Some("sub/Gamma.md")
        );
        assert_eq!(
            idx.resolve_note("Gamma", "sub/Delta.md").as_deref(),
            Some("sub/Gamma.md")
        );
        assert_eq!(
            idx.resolve_note("Gamma.md", "Beta.md").as_deref(),
            Some("sub/Gamma.md")
        );
        assert_eq!(idx.resolve_note("Missing", "Alpha.md"), None);
        assert_eq!(idx.resolve_note("pics/pic.png", "Beta.md"), None);
        // Attachments
        assert_eq!(
            idx.resolve_file("pic.png", "Beta.md").as_deref(),
            Some("pics/pic.png")
        );
        assert_eq!(
            idx.resolve_file("pics/pic.png", "Alpha.md").as_deref(),
            Some("pics/pic.png")
        );
        assert_eq!(idx.resolve_file("Alpha.md", "Beta.md"), None);

        // Backlinks
        let bl = idx.backlinks_of("Beta.md");
        let froms: Vec<&str> = bl.iter().map(|b| b.from.as_str()).collect();
        assert_eq!(froms, vec!["Alpha.md", "sub/Gamma.md"]);
        let bl_alpha = idx.backlinks_of("Alpha.md");
        let froms: Vec<&str> = bl_alpha.iter().map(|b| b.from.as_str()).collect();
        assert_eq!(froms, vec!["Beta.md"]);
        assert!(bl_alpha[0]
            .snippet
            .contains("[[Alpha#Intro|back to alpha]]"));

        // Tags
        assert_eq!(
            idx.notes_with_tag("#project"),
            &["Alpha.md".to_string(), "sub/Gamma.md".to_string()]
        );
        assert_eq!(idx.notes_with_tag("inline/tag"), &["Alpha.md".to_string()]);
        assert_eq!(idx.notes_with_tag("nope").len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn index_handles_links_in_tables_and_embeds() {
        let dir = temp_vault("links");
        write(
            &dir,
            "A.md",
            "| x | y |\n|---|---|\n| [[B]] | ![[img.png]] |\n\n[[B#Sec|label]]\n",
        );
        write(&dir, "B.md", "## Sec\n");
        write(&dir, "img.png", "x");
        let idx = build_index_sync(&dir, &[]);
        let links = &idx.note_meta("A.md").unwrap().links;
        assert_eq!(links.len(), 3);
        assert!(links[1].embed);
        assert_eq!(links[1].dest, "img.png");
        assert_eq!(links[2].heading.as_deref(), Some("Sec"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_content_returns_docs_images_and_other() {
        let dir = temp_vault("load");
        write(&dir, "A.md", "---\nk: v\n---\n# A\n\n![[B]]\n");
        write(&dir, "B.md", "B body\n");
        write(&dir, "blob.bin", "12345");
        let idx = build_index_sync(&dir, &[]);
        match load_content(&dir, &idx, "A.md", 2) {
            LoadedContent::Note(doc) => {
                assert_eq!(doc.properties.len(), 1);
                assert!(matches!(doc.blocks[1], crate::markdown::Block::Embed(_)));
            }
            other => panic!("expected note, got {other:?}"),
        }
        match load_content(&dir, &idx, "blob.bin", 2) {
            LoadedContent::Other { size, .. } => assert_eq!(size, Some(5)),
            other => panic!("expected other, got {other:?}"),
        }
        match load_content(&dir, &idx, "nope.md", 2) {
            LoadedContent::Error(_) | LoadedContent::Other { .. } => {}
            other => panic!("expected error/other, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn worker_processes_index_and_load() {
        let dir = temp_vault("worker");
        write(&dir, "W.md", "# Worker note\n\nHello.\n");
        let w = spawn_worker();
        w.tx.send(WorkerCmd::Index {
            vault: dir.clone(),
            ignore: vec![],
            generation: 7,
        })
        .unwrap();
        let mut index = None;
        while let Ok(msg) = w.rx.recv() {
            if let WorkerMsg::Indexed { generation, result } = msg {
                assert_eq!(generation, 7);
                index = Some(result.unwrap());
                break;
            }
        }
        let index = index.unwrap();
        w.tx.send(WorkerCmd::Load {
            vault: dir.clone(),
            rel: "W.md".into(),
            index,
            max_embed_depth: 2,
            generation: 7,
        })
        .unwrap();
        let msg = w.rx.recv().unwrap();
        match msg {
            WorkerMsg::NoteLoaded {
                rel,
                content,
                generation,
            } => {
                assert_eq!(rel, "W.md");
                assert_eq!(generation, 7);
                match content {
                    LoadedContent::Note(doc) => assert!(matches!(
                        doc.blocks[0],
                        crate::markdown::Block::Heading { .. }
                    )),
                    other => panic!("unexpected {other:?}"),
                }
            }
            other => panic!("unexpected {other:?}"),
        }
        drop(w);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_vault_is_an_error() {
        let err = build_index(
            Path::new("/definitely/not/here/shiori"),
            &[],
            &mut |_, _| {},
        );
        assert!(err.is_err());
    }
}
