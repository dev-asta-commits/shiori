//! Configuration loading from `$XDG_CONFIG_HOME/shiori/config.toml` (or `~/.config/shiori/config.toml`).

use crate::keys::Keymap;
use crate::theme::{parse_color, Palette, Theme};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GeneralConfig {
    /// Default vault path. `~` and relative paths (to the config file) are expanded.
    pub vault: Option<String>,
    /// Editor command override, e.g. `nvim` or `code --wait`. Falls back to $EDITOR then $VISUAL.
    pub editor: Option<String>,
    /// Maximum depth of recursively embedded notes.
    pub max_embed_depth: u8,
    pub grep_properties: bool,
    /// Extra file or folder names to skip while indexing (in addition to hidden entries).
    pub ignore: Vec<String>,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        GeneralConfig {
            vault: None,
            editor: None,
            max_embed_depth: 2,
            grep_properties: true,
            ignore: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Borders {
    #[default]
    Rounded,
    Plain,
    Double,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Icons {
    #[default]
    Unicode,
    Ascii,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ImageProtocol {
    #[default]
    Auto,
    Kitty,
    Iterm,
    None,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiConfig {
    /// Border style for panels and modals: rounded, plain, double, none.
    pub borders: Borders,
    pub animations: bool,
    pub reading_width: u16,
    // Accept retired options from previously generated configurations.
    #[serde(rename = "sidebar")]
    _sidebar: Option<bool>,
    #[serde(rename = "sidebar_width")]
    _sidebar_width: Option<u16>,
    /// Show the YAML properties box when a note has frontmatter.
    pub show_properties: bool,
    /// Glyph set: unicode or ascii.
    pub icons: Icons,
    /// Inline image protocol: auto, kitty, iterm, none.
    pub image_protocol: ImageProtocol,
    /// Maximum rows an inline image may occupy.
    pub image_max_rows: u16,
    /// Spaces per tab inside code blocks and frontmatter (clamped to 1-8).
    pub tab_width: u8,
}

impl Default for UiConfig {
    fn default() -> Self {
        UiConfig {
            borders: Borders::Rounded,
            animations: true,
            reading_width: 76,
            _sidebar: None,
            _sidebar_width: None,
            show_properties: true,
            icons: Icons::Unicode,
            image_protocol: ImageProtocol::Auto,
            image_max_rows: 20,
            tab_width: 4,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ThemeConfig {
    /// Master switch for color output. NO_COLOR in the environment also disables color.
    pub colors: bool,
    pub accent: Option<String>,
    pub accent_alt: Option<String>,
    pub text: Option<String>,
    pub muted: Option<String>,
    pub border: Option<String>,
    pub border_focus: Option<String>,
    pub selection_fg: Option<String>,
    pub selection_bg: Option<String>,
    pub link: Option<String>,
    pub link_unresolved: Option<String>,
    pub tag: Option<String>,
    pub highlight: Option<String>,
    pub code_fg: Option<String>,
    pub code_bg: Option<String>,
    pub quote: Option<String>,
    pub heading1: Option<String>,
    pub heading2: Option<String>,
    pub heading3: Option<String>,
    pub title: Option<String>,
    pub property_key: Option<String>,
    pub property_value: Option<String>,
    pub error: Option<String>,
    pub success: Option<String>,
    pub warning: Option<String>,
    pub callout_note: Option<String>,
    pub callout_info: Option<String>,
    pub callout_tip: Option<String>,
    pub callout_success: Option<String>,
    pub callout_question: Option<String>,
    pub callout_warning: Option<String>,
    pub callout_danger: Option<String>,
    pub callout_example: Option<String>,
    pub callout_quote: Option<String>,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        ThemeConfig {
            colors: true,
            accent: None,
            accent_alt: None,
            text: None,
            muted: None,
            border: None,
            border_focus: None,
            selection_fg: None,
            selection_bg: None,
            link: None,
            link_unresolved: None,
            tag: None,
            highlight: None,
            code_fg: None,
            code_bg: None,
            quote: None,
            heading1: None,
            heading2: None,
            heading3: None,
            title: None,
            property_key: None,
            property_value: None,
            error: None,
            success: None,
            warning: None,
            callout_note: None,
            callout_info: None,
            callout_tip: None,
            callout_success: None,
            callout_question: None,
            callout_warning: None,
            callout_danger: None,
            callout_example: None,
            callout_quote: None,
        }
    }
}

impl ThemeConfig {
    /// Resolve color tokens over the built-in defaults.
    pub fn to_palette(&self) -> Result<Palette, String> {
        self.over(Palette::default())
    }

    fn over(&self, mut p: Palette) -> Result<Palette, String> {
        macro_rules! apply {
            ($field:ident) => {
                if let Some(spec) = &self.$field {
                    p.$field = parse_color(spec)
                        .map_err(|e| format!("[theme] {}: {}", stringify!($field), e))?;
                }
            };
        }
        apply!(accent);
        apply!(accent_alt);
        apply!(text);
        apply!(muted);
        apply!(border);
        apply!(border_focus);
        apply!(selection_fg);
        apply!(selection_bg);
        apply!(link);
        apply!(link_unresolved);
        apply!(tag);
        apply!(highlight);
        apply!(code_fg);
        apply!(code_bg);
        apply!(quote);
        apply!(heading1);
        apply!(heading2);
        apply!(heading3);
        apply!(title);
        apply!(property_key);
        apply!(property_value);
        apply!(error);
        apply!(success);
        apply!(warning);
        apply!(callout_note);
        apply!(callout_info);
        apply!(callout_tip);
        apply!(callout_success);
        apply!(callout_question);
        apply!(callout_warning);
        apply!(callout_danger);
        apply!(callout_example);
        apply!(callout_quote);
        Ok(p)
    }

    /// Generated palettes contain only color tokens. Explicit user colors win.
    pub fn with_palette_file(&self, source: &str) -> Result<Theme, String> {
        let generated: ThemeConfig = toml::from_str(source).map_err(|e| e.to_string())?;
        Ok(Theme::new(
            crate::theme::detect_colors(self.colors),
            self.over(generated.to_palette()?)?,
        ))
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub general: GeneralConfig,
    pub ui: UiConfig,
    pub theme: ThemeConfig,
    pub keys: BTreeMap<String, Vec<String>>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            general: GeneralConfig::default(),
            ui: UiConfig::default(),
            theme: ThemeConfig::default(),
            keys: BTreeMap::new(),
        }
    }
}

impl Config {
    pub fn normalized(mut self) -> Self {
        self.ui.image_max_rows = self.ui.image_max_rows.clamp(4, 60);
        self.ui.tab_width = self.ui.tab_width.clamp(1, 8);
        if self.ui.reading_width != 0 {
            self.ui.reading_width = self.ui.reading_width.max(40);
        }
        self.general.max_embed_depth = self.general.max_embed_depth.min(5);
        self
    }

    /// Build the effective keymap (defaults merged with `[keys]`).
    pub fn keymap(&self) -> Result<Keymap, String> {
        Keymap::with_overrides(&self.keys)
    }

    /// Build the theme honoring `colors`, NO_COLOR and the palette overrides.
    pub fn theme(&self) -> Result<Theme, String> {
        let palette = self.theme.to_palette()?;
        let enabled = crate::theme::detect_colors(self.theme.colors);
        Ok(Theme::new(enabled, palette))
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    Parse {
        path: PathBuf,
        line: usize,
        col: usize,
        message: String,
    },
    Invalid {
        path: PathBuf,
        message: String,
    },
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Read { path, source } => {
                write!(f, "cannot read config {}: {}", path.display(), source)
            }
            ConfigError::Parse {
                path,
                line,
                col,
                message,
            } => {
                write!(f, "{}:{}:{}: {}", path.display(), line, col, message)
            }
            ConfigError::Invalid { path, message } => {
                write!(f, "{}: {}", path.display(), message)
            }
        }
    }
}

impl std::error::Error for ConfigError {}

/// XDG config directory for shiori: `$XDG_CONFIG_HOME/shiori` or `$HOME/.config/shiori`.
pub fn config_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        let p = PathBuf::from(xdg);
        if p.is_absolute() {
            return Some(p.join("shiori"));
        }
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config").join("shiori"))
}

pub fn default_config_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("config.toml"))
}

/// Parse config text, attaching line/column info to any error.
pub fn parse_config(text: &str, path: &Path) -> Result<Config, ConfigError> {
    let raw: Config = toml::from_str(text).map_err(|e| {
        let (line, col) = match e.span() {
            Some(span) => {
                let start = span.start.min(text.len());
                let before = &text[..start];
                let line = before.matches('\n').count() + 1;
                let col = before
                    .rsplit('\n')
                    .next()
                    .map(|l| l.chars().count())
                    .unwrap_or(0)
                    + 1;
                (line, col)
            }
            None => (1, 1),
        };
        let msg = e.message().to_string();
        ConfigError::Parse {
            path: path.to_path_buf(),
            line,
            col,
            message: msg,
        }
    })?;
    let cfg = raw.normalized();
    // Validate keys and colors eagerly so errors are reported before the TUI starts.
    cfg.keymap().map_err(|m| ConfigError::Invalid {
        path: path.to_path_buf(),
        message: m,
    })?;
    cfg.theme().map_err(|m| ConfigError::Invalid {
        path: path.to_path_buf(),
        message: m,
    })?;
    Ok(cfg)
}

/// Load the config. `explicit` (from `--config`) must exist; the default path is optional.
/// Returns the config and the path it came from (default path if the file was missing).
pub fn load_config(explicit: Option<&Path>) -> Result<(Config, PathBuf, bool), ConfigError> {
    let (path, required) = match explicit {
        Some(p) => (p.to_path_buf(), true),
        None => match default_config_path() {
            Some(p) => (p, false),
            None => {
                return Ok((
                    Config::default().normalized(),
                    PathBuf::from("config.toml"),
                    false,
                ))
            }
        },
    };
    if !path.exists() {
        if required {
            return Err(ConfigError::Read {
                path,
                source: std::io::Error::new(std::io::ErrorKind::NotFound, "file not found"),
            });
        }
        return Ok((Config::default().normalized(), path, false));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| ConfigError::Read {
        path: path.clone(),
        source: e,
    })?;
    let cfg = parse_config(&text, &path)?;
    Ok((cfg, path, true))
}

/// Expand `~` and make `p` absolute relative to `base`.
pub fn expand_path(p: &str, base: &Path) -> PathBuf {
    let p = p.trim();
    if p == "~" {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home);
        }
    }
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    let path = PathBuf::from(p);
    if path.is_absolute() {
        path
    } else {
        base.join(path)
    }
}

/// Fully commented default configuration file content (`shiori --init-config`).
pub fn default_config_file() -> String {
    r##"# shiori configuration
# Located at $XDG_CONFIG_HOME/shiori/config.toml (default: ~/.config/shiori/config.toml)
# Every value below is optional; deleting a key restores its built-in default.

[general]
# Default vault to open. `~` and relative paths (relative to this file) are expanded.
# A path passed on the command line (or `.` when it contains an `.obsidian` folder)
# takes precedence.
# vault = "~/notes"

# Editor command used when pressing Ctrl+E. Falls back to $EDITOR, then $VISUAL.
# Supports arguments, e.g. "code --wait" or "nvim -u NONE".
# editor = "nvim"

# Maximum depth of recursively embedded notes (`![[Note]]`). 0-5.
max_embed_depth = 2
# Include YAML tags and aliases in grep. Other fields and note text remain searchable.
grep_properties = true

# Extra file or folder names to skip while indexing (hidden entries are always skipped).
ignore = []

[ui]
# Border style: rounded, plain, double, none.
borders = "rounded"
# Animate reading progress. Set to false for immediate updates.
animations = true
# Maximum reading column in terminal cells (minimum 40; 0 uses all available space).
reading_width = 76
# Show the properties (YAML frontmatter) box by default.
show_properties = true
# Glyphs: unicode or ascii (ASCII mode avoids ambiguous-width glyphs).
icons = "unicode"
# Inline image protocol: auto, kitty, iterm, none.
# auto detects kitty / ghostty / wezterm (kitty graphics) and iTerm2.
image_protocol = "auto"
# Maximum rows an inline image may occupy (4-60).
image_max_rows = 20
# Spaces per tab in code blocks (1-8).
tab_width = 4

[theme]
# A sibling theme.toml can supply live palette defaults. Overrides below win.
# Master color switch. NO_COLOR in the environment also disables colors.
colors = true
# Colors accept ANSI names (red, lightblue, darkgray, ...), "#rrggbb",
# "indexed:0-255" or "none"/"default". Most defaults use the 16 ANSI colors
# so your terminal palette drives the look.

# accent = "cyan"
# accent_alt = "magenta"
# text = "default"
# muted = "darkgray"
# border = "darkgray"
# border_focus = "cyan"
# Selection uses reverse video by default; set these for an explicit highlight:
# selection_fg = "none"
# selection_bg = "none"
# link = "blue"
# link_unresolved = "darkgray"
# tag = "magenta"
# highlight = "yellow"
# code_fg = "green"
# code_bg = "indexed:235"  # charcoal; try "indexed:254" on light terminals or "none" for transparency
# quote = "darkgray"
# heading1 = "cyan"
# heading2 = "cyan"
# heading3 = "cyan"
# title = "cyan"
# property_key = "cyan"
# property_value = "default"
# error = "red"
# success = "green"
# warning = "yellow"
# Callout colors by kind:
# callout_note = "cyan"
# callout_info = "blue"
# callout_tip = "green"
# callout_success = "green"
# callout_question = "yellow"
# callout_warning = "yellow"
# callout_danger = "red"
# callout_example = "magenta"
# callout_quote = "darkgray"

# Key bindings. Each entry replaces the defaults of one action (an empty list
# unbinds it). Key specs: single characters (`G`, `?`), names (enter, esc, tab,
# backtab, space, up, down, left, right, home, end, pageup, pagedown,
# backspace, delete) with optional ctrl+, alt+ and shift+ prefixes.
# Run `shiori` and press ? to see every action with its current binding.
#
# [keys]
# quit = ["q", "ctrl+c"]
# cancel = ["esc"]
# help = ["?"]
# find = ["/", "ctrl+p"]
# grep = ["ctrl+f"]
# up = ["k", "up"]
# down = ["j", "down"]
# page_up = ["pageup", "ctrl+u"]
# page_down = ["pagedown", "ctrl+d"]
# top = ["g", "home"]
# bottom = ["G", "end"]
# activate = ["enter"]
# right = ["l", "right"]
# left = ["h", "left"]
# edit = ["ctrl+e"]
# word_back = ["b"]
# word_end = ["e"]
# line_start = ["B"]
# line_end = ["E"]
# paragraph_prev = ["{"]
# paragraph_next = ["}"]
# toggle_properties = ["p"]
# visual = ["v"]
# visual_line = ["V"]
# yank = ["y"]
# backlinks = ["ctrl+b"]
# outline = ["t"]
# links = ["o"]
# back = ["backspace", "alt+left"]
# forward = ["alt+right"]
# refresh = ["R"]
# suspend = ["ctrl+z"]
"##
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_palette_respects_overrides_and_rejects_invalid_colors() {
        let overrides = ThemeConfig {
            accent: Some("#123456".into()),
            ..Default::default()
        };
        let t = overrides
            .with_palette_file("accent = '#abc'\ncode_bg = '#181616'")
            .unwrap();
        assert_eq!(t.palette.accent, parse_color("#123456").unwrap());
        assert_eq!(t.palette.code_bg, parse_color("#181616").unwrap());
        assert!(overrides.with_palette_file("accent = 'oops'").is_err());
    }

    #[test]
    fn defaults_parse_from_empty_text() {
        let cfg = parse_config("", Path::new("test.toml")).unwrap();
        assert_eq!(cfg.ui.borders, Borders::Rounded);
        assert_eq!(cfg.ui.icons, Icons::Unicode);
        assert_eq!(cfg.ui.image_protocol, ImageProtocol::Auto);
        assert_eq!(cfg.general.max_embed_depth, 2);
        assert!(cfg.general.grep_properties);
        assert!(cfg.ui.animations);
        assert!(cfg.theme.colors);
        let km = cfg.keymap().unwrap();
        assert_eq!(km.chords(crate::keys::Action::Edit).len(), 1);
    }

    #[test]
    fn default_file_round_trips_to_defaults() {
        let cfg = parse_config(&default_config_file(), Path::new("config.toml")).unwrap();
        let def = Config::default().normalized();
        assert_eq!(cfg.ui.animations, def.ui.animations);
        assert_eq!(cfg.ui.borders, def.ui.borders);
        assert_eq!(cfg.ui.image_protocol, def.ui.image_protocol);
        assert_eq!(cfg.general.max_embed_depth, def.general.max_embed_depth);
        assert_eq!(cfg.general.ignore, def.general.ignore);
        assert_eq!(cfg.theme.colors, def.theme.colors);
        assert_eq!(cfg.theme.accent, None);
        assert_eq!(cfg.keys.len(), 0);
    }

    #[test]
    fn full_config_parses_and_clamps() {
        let text = r##"
[general]
vault = "~/v"
editor = "code --wait"
max_embed_depth = 9
grep_properties = false
ignore = ["templates"]

[ui]
borders = "double"
sidebar = false
sidebar_width = 99
show_properties = false
icons = "ascii"
image_protocol = "kitty"
image_max_rows = 500
tab_width = 0

[theme]
colors = false
accent = "#ff8800"
error = "lightred"
code_bg = "indexed:235"

[keys]
edit = ["E"]
find = []
"##;
        let cfg = parse_config(text, Path::new("c.toml")).unwrap();
        assert_eq!(cfg.ui.image_max_rows, 60);
        assert_eq!(cfg.ui.tab_width, 1);
        assert_eq!(cfg.general.max_embed_depth, 5);
        assert!(!cfg.general.grep_properties);
        assert_eq!(cfg.ui.borders, Borders::Double);
        assert_eq!(cfg.ui.icons, Icons::Ascii);
        assert_eq!(cfg.ui.image_protocol, ImageProtocol::Kitty);
        let km = cfg.keymap().unwrap();
        assert_eq!(km.key_label(crate::keys::Action::Edit).unwrap(), "E");
        assert!(km.chords(crate::keys::Action::Find).is_empty());
    }

    #[test]
    fn unknown_fields_and_bad_values_report_location() {
        let err = parse_config("[ui]\nsidebr = false\n", Path::new("/tmp/c.toml")).unwrap_err();
        let msg = err.to_string();
        assert!(msg.starts_with("/tmp/c.toml:2:"), "{msg}");
        assert!(msg.contains("unknown field"), "{msg}");

        let err = parse_config("[ui]\nborders = \"wavy\"\n", Path::new("c.toml")).unwrap_err();
        assert!(err.to_string().contains("c.toml:2:"), "{err}");

        let err =
            parse_config("[theme]\naccent = \"chartreuse\"\n", Path::new("c.toml")).unwrap_err();
        assert!(err.to_string().contains("[theme] accent"), "{err}");

        let err =
            parse_config("[keys]\nquit = [\"ctrl+maybe\"]\n", Path::new("c.toml")).unwrap_err();
        assert!(err.to_string().contains("[keys] quit"), "{err}");
    }
}
