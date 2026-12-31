//! Plain linear output for `shiori --print` (no TUI, no ANSI escapes).

use crate::config::Config;
use crate::layout::{layout_doc, LayoutCfg};
use crate::markdown::Doc;
use crate::theme::Theme;
use std::collections::HashSet;

/// Render a document to plain text using the same layout engine (monochrome styles
/// are discarded, all callouts expanded, images as placeholders).
pub fn render_plain(doc: &Doc, cfg: &Config, width: u16) -> String {
    let theme = Theme::default_theme(false);
    let empty = HashSet::new();
    let layout_cfg = LayoutCfg {
        width: width.max(20),
        icons: cfg.ui.icons,
        tab_width: cfg.ui.tab_width,
        borders: cfg.ui.borders,
        show_properties: cfg.ui.show_properties,
        props_collapsed: false,
        expand_callouts: true,
        toggled_callouts: &empty,
        images_enabled: false,
        image_max_rows: cfg.ui.image_max_rows,
        cell_px: None,
        theme: &theme,
    };
    let rd = layout_doc(doc, &layout_cfg);
    let mut out = String::new();
    for (idx, row) in rd.rows.iter().enumerate() {
        if cfg.ui.borders != crate::config::Borders::None
            && rd
                .code_at(idx)
                .is_some_and(|block| block.rows.end == idx + 1)
        {
            continue;
        }
        let line: String = row.spans.iter().map(|s| s.text.as_str()).collect();
        out.push_str(line.trim_end());
        out.push('\n');
    }
    // Collapse runs of blank lines left by blank separator rows.
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::{parse_note, ParseCtx};
    use crate::vault::VaultIndex;
    use std::path::Path;

    #[test]
    fn plain_output_has_content_and_no_ansi() {
        let md = "---\ntitle: Demo\n---\n# Demo\n\n> [!tip]- Folded\n> Hidden body stays visible in print mode\n\n- item\n\n![[missing.png]]\n";
        let idx = VaultIndex::default();
        let ctx = ParseCtx {
            vault_root: Path::new("/nonexistent"),
            index: &idx,
            source_rel: "n.md",
            max_embed_depth: 2,
        };
        let doc = parse_note(md, &ctx);
        let cfg = Config::default().normalized();
        let text = render_plain(&doc, &cfg, 60);
        assert!(!text.contains('\x1b'), "no ANSI escapes in plain output");
        assert!(text.contains("Properties"));
        assert!(text.contains("title") && text.contains("Demo"));
        assert!(
            text.contains("Hidden body stays visible in print mode"),
            "{text}"
        );
        assert!(text.contains("• item"), "{text}");
        assert!(text.contains("[image] missing.png"), "{text}");
    }

    #[test]
    fn plain_wraps_to_width() {
        let md =
            "One two three four five six seven eight nine ten eleven twelve thirteen fourteen.\n";
        let idx = VaultIndex::default();
        let ctx = ParseCtx {
            vault_root: Path::new("/nonexistent"),
            index: &idx,
            source_rel: "n.md",
            max_embed_depth: 2,
        };
        let doc = parse_note(md, &ctx);
        let mut cfg = Config::default().normalized();
        cfg.ui.icons = crate::config::Icons::Ascii;
        let text = render_plain(&doc, &cfg, 30);
        for line in text.lines() {
            assert!(
                crate::util::display_width(line) <= 30,
                "line too wide: {line:?}"
            );
        }
        assert!(text.lines().count() >= 2);
    }
}
