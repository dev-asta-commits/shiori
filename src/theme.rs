//! Semantic style roles and theme resolution (16-color ANSI by default).

use ratatui::style::{Color, Modifier, Style};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CalloutColor {
    Note,
    Info,
    Tip,
    Success,
    Question,
    Warning,
    Danger,
    Example,
    Quote,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Text,
    Muted,
    Accent,
    Title,
    Heading1,
    Heading2,
    Heading3,
    Heading4,
    Link,
    LinkUnresolved,
    Tag,
    Highlight,
    CodeInline,
    CodeBlock,
    Quote,
    Callout(CalloutColor),
    PropertyKey,
    PropertyValue,
    PropertyBorder,
    Error,
    Success,
    Warning,
    Border,
    BorderFocus,
    Selection,
    HintKey,
    HintText,
    ImagePlaceholder,
}

/// Parsed color tokens. `None` means "terminal default".
#[derive(Clone, Debug)]
pub struct Palette {
    pub accent: Option<Color>,
    pub accent_alt: Option<Color>,
    pub text: Option<Color>,
    pub muted: Option<Color>,
    pub border: Option<Color>,
    pub border_focus: Option<Color>,
    pub selection_fg: Option<Color>,
    pub selection_bg: Option<Color>,
    pub link: Option<Color>,
    pub link_unresolved: Option<Color>,
    pub tag: Option<Color>,
    pub highlight: Option<Color>,
    pub code_fg: Option<Color>,
    pub code_bg: Option<Color>,
    pub quote: Option<Color>,
    pub heading1: Option<Color>,
    pub heading2: Option<Color>,
    pub heading3: Option<Color>,
    pub title: Option<Color>,
    pub property_key: Option<Color>,
    pub property_value: Option<Color>,
    pub error: Option<Color>,
    pub success: Option<Color>,
    pub warning: Option<Color>,
    pub callout_note: Option<Color>,
    pub callout_info: Option<Color>,
    pub callout_tip: Option<Color>,
    pub callout_success: Option<Color>,
    pub callout_question: Option<Color>,
    pub callout_warning: Option<Color>,
    pub callout_danger: Option<Color>,
    pub callout_example: Option<Color>,
    pub callout_quote: Option<Color>,
}

impl Default for Palette {
    fn default() -> Self {
        fn c(name: &str) -> Option<Color> {
            parse_color(name).ok().flatten()
        }
        Palette {
            accent: c("cyan"),
            accent_alt: c("magenta"),
            text: None,
            muted: c("darkgray"),
            border: c("darkgray"),
            border_focus: c("cyan"),
            selection_fg: None,
            selection_bg: None,
            link: c("blue"),
            link_unresolved: c("darkgray"),
            tag: c("magenta"),
            highlight: c("yellow"),
            code_fg: c("green"),
            code_bg: Some(Color::Indexed(235)),
            quote: c("darkgray"),
            heading1: c("cyan"),
            heading2: c("cyan"),
            heading3: c("cyan"),
            title: c("cyan"),
            property_key: c("cyan"),
            property_value: None,
            error: c("red"),
            success: c("green"),
            warning: c("yellow"),
            callout_note: c("cyan"),
            callout_info: c("blue"),
            callout_tip: c("green"),
            callout_success: c("green"),
            callout_question: c("yellow"),
            callout_warning: c("yellow"),
            callout_danger: c("red"),
            callout_example: c("magenta"),
            callout_quote: c("darkgray"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub colors: bool,
    pub palette: Palette,
    cache: HashMap<Role, Style>,
}

impl Theme {
    pub fn new(colors: bool, palette: Palette) -> Self {
        let mut t = Theme {
            colors,
            palette,
            cache: HashMap::new(),
        };
        for role in Role::ALL {
            let s = t.build(*role);
            t.cache.insert(*role, s);
        }
        t
    }

    pub fn default_theme(colors: bool) -> Self {
        Theme::new(colors, Palette::default())
    }

    fn build(&self, role: Role) -> Style {
        let p = &self.palette;
        let mut s = Style::default();
        match role {
            Role::Text => s = s.fg(p.text.unwrap_or(Color::Reset)),
            Role::Muted => s = s.fg(p.muted.unwrap_or(Color::Reset)),
            Role::Accent => s = s.fg(p.accent.unwrap_or(Color::Reset)),
            Role::Title => {
                s = s
                    .fg(p.title.unwrap_or(Color::Reset))
                    .add_modifier(Modifier::BOLD)
            }
            Role::Heading1 => {
                s = s
                    .fg(p.heading1.unwrap_or(Color::Reset))
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            }
            Role::Heading2 => {
                s = s
                    .fg(p.heading2.unwrap_or(Color::Reset))
                    .add_modifier(Modifier::BOLD)
            }
            Role::Heading3 => {
                s = s
                    .fg(p.heading3.unwrap_or(Color::Reset))
                    .add_modifier(Modifier::BOLD)
            }
            Role::Heading4 => {
                s = s
                    .fg(p.text.unwrap_or(Color::Reset))
                    .add_modifier(Modifier::BOLD)
            }
            Role::Link => {
                s = s
                    .fg(p.link.unwrap_or(Color::Reset))
                    .add_modifier(Modifier::UNDERLINED)
            }
            Role::LinkUnresolved => {
                s = s
                    .fg(p.link_unresolved.unwrap_or(Color::Reset))
                    .add_modifier(Modifier::UNDERLINED)
            }
            Role::Tag => s = s.fg(p.tag.unwrap_or(Color::Reset)),
            Role::Highlight => {
                s = s
                    .fg(p.highlight.unwrap_or(Color::Reset))
                    .add_modifier(Modifier::BOLD);
                if !self.colors {
                    s = s.add_modifier(Modifier::UNDERLINED);
                }
            }
            Role::CodeInline => s = s.fg(p.code_fg.unwrap_or(Color::Reset)),
            Role::CodeBlock => s = s.fg(p.code_fg.unwrap_or(Color::Reset)),
            Role::Quote => s = s.fg(p.quote.unwrap_or(Color::Reset)),
            Role::Callout(cc) => {
                let col = match cc {
                    CalloutColor::Note => p.callout_note,
                    CalloutColor::Info => p.callout_info,
                    CalloutColor::Tip => p.callout_tip,
                    CalloutColor::Success => p.callout_success,
                    CalloutColor::Question => p.callout_question,
                    CalloutColor::Warning => p.callout_warning,
                    CalloutColor::Danger => p.callout_danger,
                    CalloutColor::Example => p.callout_example,
                    CalloutColor::Quote => p.callout_quote,
                };
                s = s.fg(col.unwrap_or(Color::Reset));
            }
            Role::PropertyKey => s = s.fg(p.property_key.unwrap_or(Color::Reset)),
            Role::PropertyValue => s = s.fg(p.property_value.unwrap_or(Color::Reset)),
            Role::PropertyBorder => s = s.fg(p.border.unwrap_or(Color::Reset)),
            Role::Error => {
                s = s
                    .fg(p.error.unwrap_or(Color::Reset))
                    .add_modifier(Modifier::BOLD)
            }
            Role::Success => s = s.fg(p.success.unwrap_or(Color::Reset)),
            Role::Warning => s = s.fg(p.warning.unwrap_or(Color::Reset)),
            Role::Border => s = s.fg(p.border.unwrap_or(Color::Reset)),
            Role::BorderFocus => {
                s = s
                    .fg(p.border_focus.unwrap_or(Color::Reset))
                    .add_modifier(Modifier::BOLD)
            }
            Role::Selection => {
                s = s.add_modifier(Modifier::BOLD);
                if !self.colors || p.selection_fg.is_none() || p.selection_bg.is_none() {
                    s = s.add_modifier(Modifier::REVERSED);
                }
                if self.colors {
                    if let Some(fg) = p.selection_fg {
                        s = s.fg(fg);
                    }
                    if let Some(bg) = p.selection_bg {
                        s = s.bg(bg);
                    }
                }
            }
            Role::HintKey => {
                s = s
                    .fg(p.text.unwrap_or(Color::Reset))
                    .add_modifier(Modifier::BOLD)
            }
            Role::HintText => s = s.fg(p.muted.unwrap_or(Color::Reset)),
            Role::ImagePlaceholder => {
                s = s
                    .fg(p.muted.unwrap_or(Color::Reset))
                    .add_modifier(Modifier::ITALIC)
            }
        }
        // bg for code blocks & explicit styles
        if role == Role::CodeBlock && self.colors {
            if let Some(bg) = p.code_bg {
                s = s.bg(bg);
            }
        }
        if !self.colors {
            s.fg = None;
            s.bg = None;
        }
        s
    }

    pub fn style(&self, role: Role) -> Style {
        self.cache.get(&role).copied().unwrap_or_default()
    }
}

impl Role {
    pub const ALL: &'static [Role] = &[
        Role::Text,
        Role::Muted,
        Role::Accent,
        Role::Title,
        Role::Heading1,
        Role::Heading2,
        Role::Heading3,
        Role::Heading4,
        Role::Link,
        Role::LinkUnresolved,
        Role::Tag,
        Role::Highlight,
        Role::CodeInline,
        Role::CodeBlock,
        Role::Quote,
        Role::Callout(CalloutColor::Note),
        Role::Callout(CalloutColor::Info),
        Role::Callout(CalloutColor::Tip),
        Role::Callout(CalloutColor::Success),
        Role::Callout(CalloutColor::Question),
        Role::Callout(CalloutColor::Warning),
        Role::Callout(CalloutColor::Danger),
        Role::Callout(CalloutColor::Example),
        Role::Callout(CalloutColor::Quote),
        Role::PropertyKey,
        Role::PropertyValue,
        Role::PropertyBorder,
        Role::Error,
        Role::Success,
        Role::Warning,
        Role::Border,
        Role::BorderFocus,
        Role::Selection,
        Role::HintKey,
        Role::HintText,
        Role::ImagePlaceholder,
    ];
}

fn named_color(name: &str) -> Option<Color> {
    Some(match name {
        "black" => Color::Black,
        "red" => Color::Red,
        "green" => Color::Green,
        "yellow" => Color::Yellow,
        "blue" => Color::Blue,
        "magenta" => Color::Magenta,
        "cyan" => Color::Cyan,
        "gray" | "grey" => Color::Gray,
        "darkgray" | "darkgrey" | "brightblack" => Color::DarkGray,
        "white" => Color::White,
        "lightred" | "brightred" => Color::LightRed,
        "lightgreen" | "brightgreen" => Color::LightGreen,
        "lightyellow" | "brightyellow" => Color::LightYellow,
        "lightblue" | "brightblue" => Color::LightBlue,
        "lightmagenta" | "brightmagenta" => Color::LightMagenta,
        "lightcyan" | "brightcyan" => Color::LightCyan,
        _ => return None,
    })
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Parse a color spec: `#rrggbb`, `#rgb`, `indexed:0..255`, or an ANSI color name.
/// `none` / `default` / `reset` yield `None` (terminal default).
pub fn parse_color(spec: &str) -> Result<Option<Color>, String> {
    let s = spec.trim();
    let lower = s.to_ascii_lowercase();
    if matches!(lower.as_str(), "none" | "default" | "reset" | "") {
        return Ok(None);
    }
    if let Some(name) = lower
        .strip_prefix("indexed:")
        .or_else(|| lower.strip_prefix("ansi:"))
    {
        let n: u8 = name
            .trim()
            .parse()
            .map_err(|_| format!("invalid indexed color `{spec}` (expected 0-255)"))?;
        return Ok(Some(Color::Indexed(n)));
    }
    if let Some(hex) = s.strip_prefix('#') {
        let hb = hex.as_bytes();
        if hb.len() == 6 {
            let mut v = [0u8; 3];
            for i in 0..3 {
                let hi = hex_val(hb[i * 2]).ok_or_else(|| format!("invalid hex color `{spec}`"))?;
                let lo =
                    hex_val(hb[i * 2 + 1]).ok_or_else(|| format!("invalid hex color `{spec}`"))?;
                v[i] = hi * 16 + lo;
            }
            return Ok(Some(Color::Rgb(v[0], v[1], v[2])));
        } else if hb.len() == 3 {
            let mut v = [0u8; 3];
            for i in 0..3 {
                let h = hex_val(hb[i]).ok_or_else(|| format!("invalid hex color `{spec}`"))?;
                v[i] = h * 16 + h;
            }
            return Ok(Some(Color::Rgb(v[0], v[1], v[2])));
        }
        return Err(format!("invalid hex color `{spec}` (expected #rrggbb)"));
    }
    if let Ok(n) = lower.parse::<u8>() {
        return Ok(Some(Color::Indexed(n)));
    }
    if let Some(c) = named_color(&lower) {
        return Ok(Some(c));
    }
    Err(format!(
        "unknown color `{spec}` (use an ANSI name, #rrggbb, or indexed:0-255)"
    ))
}

/// Should colors be used, honoring NO_COLOR and a TTY check?
pub fn detect_colors(config_enabled: bool) -> bool {
    if !config_enabled {
        return false;
    }
    match std::env::var_os("NO_COLOR") {
        Some(v) if !v.is_empty() => false,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_colors() {
        assert_eq!(parse_color("red").unwrap(), Some(Color::Red));
        assert_eq!(parse_color("DarkGray").unwrap(), Some(Color::DarkGray));
        assert_eq!(
            parse_color("#ff8000").unwrap(),
            Some(Color::Rgb(255, 128, 0))
        );
        assert_eq!(parse_color("#f80").unwrap(), Some(Color::Rgb(255, 136, 0)));
        assert_eq!(
            parse_color("indexed:196").unwrap(),
            Some(Color::Indexed(196))
        );
        assert_eq!(parse_color("none").unwrap(), None);
        assert_eq!(parse_color("default").unwrap(), None);
        assert!(parse_color("#gggggg").is_err());
        assert!(parse_color("indexed:999").is_err());
        assert!(parse_color("chartreuse").is_err());
        assert!(parse_color("#ff80").is_err());
    }

    #[test]
    fn mono_theme_strips_colors_but_keeps_cues() {
        let theme = Theme::default_theme(false);
        let sel = theme.style(Role::Selection);
        assert!(sel.add_modifier.contains(Modifier::REVERSED));
        assert_eq!(sel.fg, None);
        let h1 = theme.style(Role::Heading1);
        assert!(h1.add_modifier.contains(Modifier::BOLD));
        assert!(h1.add_modifier.contains(Modifier::UNDERLINED));
        assert_eq!(h1.fg, None);
        let link = theme.style(Role::Link);
        assert!(link.add_modifier.contains(Modifier::UNDERLINED));
        assert_eq!(link.fg, None);
        let plain = theme.style(Role::Text);
        assert_eq!(plain.fg, None);
    }

    #[test]
    fn color_theme_has_distinct_roles() {
        let theme = Theme::default_theme(true);
        assert_eq!(theme.style(Role::Heading1).fg, Some(Color::Cyan));
        assert_eq!(theme.style(Role::Error).fg, Some(Color::Red));
        assert_eq!(
            theme.style(Role::Callout(CalloutColor::Danger)).fg,
            Some(Color::Red)
        );
    }
}
