//! Small shared helpers.

/// Closest match to `needle` among `candidates` (Jaro-Winkler above a floor).
pub fn nearest<'a, I>(needle: &str, candidates: I) -> Option<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut best: Option<(f64, &str)> = None;
    for c in candidates {
        let score = strsim::jaro_winkler(&needle.to_ascii_lowercase(), &c.to_ascii_lowercase());
        if score >= 0.8 && best.map(|(s, _)| score > s).unwrap_or(true) {
            best = Some((score, c));
        }
    }
    best.map(|(_, c)| c.to_string())
}

/// Normalize a vault-relative path: forward slashes, no leading `./` or `/`,
/// resolve `.` and `..` components lexically. Returns `None` if it escapes the root.
pub fn normalize_rel(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    let replaced = path.replace('\\', "/");
    for part in replaced.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

pub fn parent_rel(rel: &str) -> Option<&str> {
    rel.rfind('/').map(|i| &rel[..i])
}

pub fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

pub fn file_stem(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    }
}

pub fn file_ext_lower(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => name[i + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// Truncate to at most `width` terminal cells, appending `…` (or `~` in ASCII mode).
pub fn truncate_cells(s: &str, width: usize, ascii: bool) -> String {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    if s.width() <= width {
        return s.to_string();
    }
    if width == 0 {
        return String::new();
    }
    let ell = if ascii { "~" } else { "…" };
    let ell_w = 1;
    let target = width.saturating_sub(ell_w);
    let mut out = String::new();
    let mut w = 0;
    for ch in s.chars() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if w + cw > target {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out.push_str(ell);
    out
}

pub fn display_width(s: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_suggests_close_names() {
        assert_eq!(
            nearest("serach", ["search", "find", "quit"]),
            Some("search".into())
        );
        assert_eq!(nearest("zzzzzz", ["search", "find", "quit"]), None);
    }

    #[test]
    fn normalize_rel_resolves_dots() {
        assert_eq!(normalize_rel("./a/b/../c.md").as_deref(), Some("a/c.md"));
        assert_eq!(normalize_rel("a/./b").as_deref(), Some("a/b"));
        assert_eq!(normalize_rel("../a"), None);
        assert_eq!(normalize_rel("a//b\\c").as_deref(), Some("a/b/c"));
        assert_eq!(normalize_rel(""), None);
    }

    #[test]
    fn truncation_counts_cells() {
        assert_eq!(truncate_cells("hello", 10, false), "hello");
        assert_eq!(truncate_cells("hello world", 8, false), "hello w…");
        assert!(display_width(&truncate_cells("hello world", 8, false)) <= 8);
        assert_eq!(truncate_cells("你好世界", 5, false), "你好…");
        assert_eq!(truncate_cells("hello", 4, true), "hel~");
    }
}
