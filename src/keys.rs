//! Key chords, actions, key spec parsing and the merged keymap.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::BTreeMap;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ChordCode {
    Char(char),
    Enter,
    Esc,
    Tab,
    BackTab,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Backspace,
    Delete,
    Insert,
}

/// A key press as written in the config file, e.g. `ctrl+p`, `shift+tab`, `G`.
/// For character keys `shift` is folded into the character itself (`G`, `?`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyChord {
    pub code: ChordCode,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl KeyChord {
    pub fn new(code: ChordCode) -> Self {
        KeyChord {
            code,
            ctrl: false,
            alt: false,
            shift: false,
        }
    }

    pub fn display(&self) -> String {
        let mut out = String::new();
        if self.ctrl {
            out.push_str("ctrl+");
        }
        if self.alt {
            out.push_str("alt+");
        }
        if self.shift {
            out.push_str("shift+");
        }
        match self.code {
            ChordCode::Char(' ') => out.push_str("space"),
            ChordCode::Char(c) => out.push(c),
            ChordCode::Enter => out.push_str("enter"),
            ChordCode::Esc => out.push_str("esc"),
            ChordCode::Tab => out.push_str("tab"),
            ChordCode::BackTab => out.push_str("backtab"),
            ChordCode::Up => out.push_str("up"),
            ChordCode::Down => out.push_str("down"),
            ChordCode::Left => out.push_str("left"),
            ChordCode::Right => out.push_str("right"),
            ChordCode::Home => out.push_str("home"),
            ChordCode::End => out.push_str("end"),
            ChordCode::PageUp => out.push_str("pageup"),
            ChordCode::PageDown => out.push_str("pagedown"),
            ChordCode::Backspace => out.push_str("backspace"),
            ChordCode::Delete => out.push_str("delete"),
            ChordCode::Insert => out.push_str("insert"),
        }
        out
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display())
    }
}

/// Normalize a crossterm key event into a chord. Shift is folded into characters
/// (terminals report `G` or `?` directly) and into `BackTab`.
pub fn chord_from_event(ev: &KeyEvent) -> Option<KeyChord> {
    let ctrl = ev.modifiers.contains(KeyModifiers::CONTROL);
    let alt = ev.modifiers.contains(KeyModifiers::ALT);
    let shift = ev.modifiers.contains(KeyModifiers::SHIFT);
    let (code, shift) = match ev.code {
        KeyCode::Char(c) => {
            // With the kitty keyboard protocol some terminals report shift as a
            // modifier on an already-uppercase/symbol character. Legacy terminals
            // only send the uppercase character. Fold it into the character.
            let c = match c {
                c if shift => shifted_char(c),
                other => other,
            };
            (ChordCode::Char(c), false)
        }
        KeyCode::Enter => (ChordCode::Enter, false),
        KeyCode::Esc => (ChordCode::Esc, false),
        KeyCode::Tab if shift => (ChordCode::BackTab, false),
        KeyCode::Tab => (ChordCode::Tab, false),
        KeyCode::BackTab => (ChordCode::BackTab, false),
        KeyCode::Up => (ChordCode::Up, shift),
        KeyCode::Down => (ChordCode::Down, shift),
        KeyCode::Left => (ChordCode::Left, shift),
        KeyCode::Right => (ChordCode::Right, shift),
        KeyCode::Home => (ChordCode::Home, false),
        KeyCode::End => (ChordCode::End, false),
        KeyCode::PageUp => (ChordCode::PageUp, false),
        KeyCode::PageDown => (ChordCode::PageDown, false),
        KeyCode::Backspace => (ChordCode::Backspace, false),
        KeyCode::Delete => (ChordCode::Delete, false),
        KeyCode::Insert => (ChordCode::Insert, false),
        _ => return None,
    };
    Some(KeyChord {
        code,
        ctrl,
        alt,
        shift,
    })
}

fn parse_code(name: &str, shift: bool) -> Result<ChordCode, String> {
    let lower = name.to_ascii_lowercase();
    let named = match lower.as_str() {
        "enter" | "return" => Some(ChordCode::Enter),
        "esc" | "escape" => Some(ChordCode::Esc),
        "tab" => Some(ChordCode::Tab),
        "backtab" => Some(ChordCode::BackTab),
        "up" => Some(ChordCode::Up),
        "down" => Some(ChordCode::Down),
        "left" => Some(ChordCode::Left),
        "right" => Some(ChordCode::Right),
        "home" => Some(ChordCode::Home),
        "end" => Some(ChordCode::End),
        "pageup" | "pgup" => Some(ChordCode::PageUp),
        "pagedown" | "pgdn" => Some(ChordCode::PageDown),
        "backspace" | "bs" => Some(ChordCode::Backspace),
        "delete" | "del" => Some(ChordCode::Delete),
        "insert" | "ins" => Some(ChordCode::Insert),
        "space" => Some(ChordCode::Char(' ')),
        _ => None,
    };
    if name == "+" {
        return Ok(ChordCode::Char('+'));
    }
    if let Some(c) = named {
        return Ok(c);
    }
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return Ok(ChordCode::Char(if shift { shifted_char(c) } else { c }));
    }
    Err(format!("unknown key `{name}`"))
}

fn shifted_char(c: char) -> char {
    match c {
        '[' => '{',
        ']' => '}',
        _ => c.to_ascii_uppercase(),
    }
}

/// Parse a key spec such as `ctrl+p`, `alt+left`, `shift+tab`, `space`, `G` or `?`.
pub fn parse_key(spec: &str) -> Result<KeyChord, String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("empty key spec".into());
    }
    let (mods_str, key_name) = if spec == "+" {
        ("", "+")
    } else if let Some(rest) = spec.strip_suffix("++") {
        (rest, "+")
    } else if let Some(idx) = spec.rfind('+') {
        (&spec[..idx], &spec[idx + 1..])
    } else {
        ("", spec)
    };
    if key_name.is_empty() {
        return Err(format!("missing key in `{spec}`"));
    }
    let mut chord = KeyChord::new(ChordCode::Enter);
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    for m in mods_str.split('+') {
        if m.is_empty() {
            continue;
        }
        match m.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" | "meta" | "opt" | "option" => alt = true,
            "shift" => shift = true,
            other => return Err(format!("unknown modifier `{other}` in `{spec}`")),
        }
    }
    let mut code = parse_code(key_name, shift)?;
    let mut shift_out = shift;
    if code == ChordCode::Tab && shift {
        code = ChordCode::BackTab;
        shift_out = false;
    }
    let is_char = matches!(code, ChordCode::Char(_));
    chord.code = code;
    chord.ctrl = ctrl;
    chord.alt = alt;
    // Shift on character keys is already folded into the character.
    chord.shift = if is_char { false } else { shift_out };
    Ok(chord)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Action {
    Visual,
    VisualLine,
    Yank,
    Quit,
    Cancel,
    Help,
    Find,
    Grep,
    Up,
    Down,
    PageUp,
    PageDown,
    Top,
    Bottom,
    Activate,
    Right,
    Left,
    WordBack,
    WordEnd,
    LineStart,
    LineEnd,
    ParagraphPrev,
    ParagraphNext,
    Edit,
    Backlinks,
    Outline,
    Links,
    Back,
    Forward,
    Refresh,
    Suspend,
    ToggleProperties,
}

impl Action {
    pub const ALL: &'static [Action] = &[
        Action::Help,
        Action::Find,
        Action::Grep,
        Action::Edit,
        Action::Visual,
        Action::VisualLine,
        Action::Yank,
        Action::ToggleProperties,
        Action::Backlinks,
        Action::Outline,
        Action::Links,
        Action::Back,
        Action::Forward,
        Action::Up,
        Action::Down,
        Action::PageUp,
        Action::PageDown,
        Action::Top,
        Action::Bottom,
        Action::Activate,
        Action::Right,
        Action::Left,
        Action::WordBack,
        Action::WordEnd,
        Action::LineStart,
        Action::LineEnd,
        Action::ParagraphPrev,
        Action::ParagraphNext,
        Action::Refresh,
        Action::Suspend,
        Action::Cancel,
        Action::Quit,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Action::Quit => "quit",
            Action::Visual => "visual",
            Action::VisualLine => "visual_line",
            Action::Yank => "yank",
            Action::Cancel => "cancel",
            Action::Help => "help",
            Action::Find => "find",
            Action::Grep => "grep",
            Action::Up => "up",
            Action::Down => "down",
            Action::PageUp => "page_up",
            Action::PageDown => "page_down",
            Action::Top => "top",
            Action::Bottom => "bottom",
            Action::Activate => "activate",
            Action::Right => "right",
            Action::Left => "left",
            Action::WordBack => "word_back",
            Action::WordEnd => "word_end",
            Action::LineStart => "line_start",
            Action::LineEnd => "line_end",
            Action::ParagraphPrev => "paragraph_prev",
            Action::ParagraphNext => "paragraph_next",
            Action::Edit => "edit",
            Action::Backlinks => "backlinks",
            Action::Outline => "outline",
            Action::Links => "links",
            Action::Back => "back",
            Action::Forward => "forward",
            Action::Refresh => "refresh",
            Action::Suspend => "suspend",
            Action::ToggleProperties => "toggle_properties",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Action::Quit => "Quit shiori",
            Action::Visual => "Select characters (Visual)",
            Action::VisualLine => "Select rows (Visual Line)",
            Action::Yank => "Copy selection or code block",
            Action::Cancel => "Close overlay / dismiss message",
            Action::Help => "Show all key bindings",
            Action::Find => "Find a note or #tag",
            Action::Grep => "Grep vault contents (regex)",
            Action::Up => "Move up / scroll up",
            Action::Down => "Move down / scroll down",
            Action::PageUp => "Page up",
            Action::PageDown => "Page down",
            Action::Top => "Jump to top",
            Action::Bottom => "Jump to bottom",
            Action::Activate => "Open / follow link / toggle fold",
            Action::Right => "Move cursor right",
            Action::Left => "Move cursor left",
            Action::WordBack => "Previous word start",
            Action::WordEnd => "Next word end",
            Action::LineStart => "Start of displayed line",
            Action::LineEnd => "End of displayed line",
            Action::ParagraphPrev => "Previous paragraph",
            Action::ParagraphNext => "Next paragraph",
            Action::Edit => "Edit current file in $EDITOR",
            Action::Backlinks => "Show backlinks",
            Action::Outline => "Show outline",
            Action::Links => "Show outgoing links",
            Action::Back => "Go back in history",
            Action::Forward => "Go forward in history",
            Action::Refresh => "Re-index vault and reload note",
            Action::Suspend => "Suspend and return to the shell",
            Action::ToggleProperties => "Collapse / expand properties box",
        }
    }

    pub fn category(self) -> &'static str {
        match self {
            Action::Help
            | Action::Find
            | Action::Grep
            | Action::Cancel
            | Action::Quit
            | Action::Suspend => "General",
            Action::Edit | Action::Refresh => "Actions",
            Action::Backlinks
            | Action::Outline
            | Action::Links
            | Action::Back
            | Action::Forward => "Navigation",
            Action::ToggleProperties | Action::Visual | Action::VisualLine | Action::Yank => {
                "Reading"
            }
            _ => "Movement",
        }
    }

    pub fn from_name(name: &str) -> Option<Action> {
        Action::ALL.iter().copied().find(|a| a.name() == name)
    }

    /// Built-in bindings, as config key specs.
    pub fn default_specs(self) -> &'static [&'static str] {
        match self {
            Action::Quit => &["q", "ctrl+c"],
            Action::Visual => &["v"],
            Action::VisualLine => &["V"],
            Action::Yank => &["y"],
            Action::Cancel => &["esc"],
            Action::Help => &["?"],
            Action::Find => &["/", "ctrl+p"],
            Action::Grep => &["ctrl+f"],
            Action::Up => &["k", "up"],
            Action::Down => &["j", "down"],
            Action::PageUp => &["pageup", "ctrl+u"],
            Action::PageDown => &["pagedown", "ctrl+d"],
            Action::Top => &["g", "home"],
            Action::Bottom => &["G", "end"],
            Action::Activate => &["enter"],
            Action::Right => &["l", "right"],
            Action::Left => &["h", "left"],
            Action::WordBack => &["b"],
            Action::WordEnd => &["e"],
            Action::LineStart => &["B"],
            Action::LineEnd => &["E"],
            Action::ParagraphPrev => &["{"],
            Action::ParagraphNext => &["}"],
            Action::Edit => &["ctrl+e"],
            Action::Backlinks => &["ctrl+b"],
            Action::Outline => &["t"],
            Action::Links => &["o"],
            Action::Back => &["backspace", "alt+left"],
            Action::Forward => &["alt+right"],
            Action::Refresh => &["R"],
            Action::Suspend => &["ctrl+z"],
            Action::ToggleProperties => &["p"],
        }
    }
}

/// Effective key bindings: action -> chords, plus reverse lookup.
#[derive(Clone, Debug)]
pub struct Keymap {
    pub bindings: BTreeMap<Action, Vec<KeyChord>>,
}

impl Default for Keymap {
    fn default() -> Self {
        let mut bindings = BTreeMap::new();
        for action in Action::ALL {
            let chords = action
                .default_specs()
                .iter()
                .filter_map(|s| parse_key(s).ok())
                .collect();
            bindings.insert(*action, chords);
        }
        Keymap { bindings }
    }
}

impl Keymap {
    /// Apply user overrides (action name -> key specs). Missing actions keep defaults;
    /// an explicit empty array unbinds the action.
    pub fn with_overrides(overrides: &BTreeMap<String, Vec<String>>) -> Result<Keymap, String> {
        let mut km = Keymap::default();
        for (name, specs) in overrides {
            let name = match name.as_str() {
                "focus_next" | "focus_prev" | "toggle_sidebar" => continue,
                "expand" => "right",
                "big_word_back" => "line_start",
                "big_word_end" => "line_end",
                "collapse" => "left",
                other => other,
            };
            let Some(action) = Action::from_name(name) else {
                let mut msg = format!("[keys] unknown action `{name}`");
                if let Some(sugg) = crate::util::nearest(name, Action::ALL.iter().map(|a| a.name()))
                {
                    msg.push_str(&format!(" (did you mean `{sugg}`?)"));
                }
                return Err(msg);
            };
            let mut chords = Vec::new();
            for spec in specs {
                match parse_key(spec) {
                    Ok(c) => chords.push(c),
                    Err(e) => return Err(format!("[keys] {name}: {e}")),
                }
            }
            km.bindings.insert(action, chords);
        }
        Ok(km)
    }

    pub fn action_for(&self, chord: &KeyChord) -> Option<Action> {
        // Deterministic order: Action::ALL order.
        for action in Action::ALL {
            if let Some(chords) = self.bindings.get(action) {
                if chords.contains(chord) {
                    return Some(*action);
                }
            }
        }
        None
    }

    pub fn chords(&self, action: Action) -> &[KeyChord] {
        self.bindings
            .get(&action)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// First bound key for an action, for footer hints. `None` if unbound.
    pub fn key_label(&self, action: Action) -> Option<String> {
        self.chords(action).first().map(|c| c.display())
    }

    /// All bindings for an action joined with " / " for the help screen.
    pub fn key_labels(&self, action: Action) -> String {
        let joined = self
            .chords(action)
            .iter()
            .map(|c| c.display())
            .collect::<Vec<_>>()
            .join(" / ");
        if joined.is_empty() {
            "(unbound)".into()
        } else {
            joined
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(s: &str) -> KeyChord {
        parse_key(s).unwrap()
    }

    #[test]
    fn parses_simple_and_modified_keys() {
        assert_eq!(k("j"), KeyChord::new(ChordCode::Char('j')));
        assert_eq!(k("G"), KeyChord::new(ChordCode::Char('G')));
        assert_eq!(k("?"), KeyChord::new(ChordCode::Char('?')));
        let c = k("ctrl+p");
        assert!(c.ctrl);
        assert_eq!(c.code, ChordCode::Char('p'));
        let c = k("ctrl+shift+p");
        assert!(c.ctrl);
        assert_eq!(c.code, ChordCode::Char('P'));
        let c = k("shift+tab");
        assert_eq!(c.code, ChordCode::BackTab);
        let c = k("backtab");
        assert_eq!(c.code, ChordCode::BackTab);
        let c = k("alt+left");
        assert!(c.alt);
        assert_eq!(c.code, ChordCode::Left);
        assert_eq!(k("space").code, ChordCode::Char(' '));
        assert_eq!(k("ctrl++").code, ChordCode::Char('+'));
        assert_eq!(k("ctrl++").ctrl, true);
        assert_eq!(k("shift+left").shift, true);
        assert_eq!(k("shift+left").code, ChordCode::Left);
    }

    #[test]
    fn rejects_bad_specs() {
        assert!(parse_key("").is_err());
        assert!(parse_key("ctrl+").is_err());
        assert!(parse_key("hyper+a").is_err());
        assert!(parse_key("ab").is_err());
        assert!(parse_key("f13").is_err());
    }

    #[test]
    fn event_normalization_matches_shifted_chars() {
        let ev = KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT);
        let chord = chord_from_event(&ev).unwrap();
        let km = Keymap::default();
        assert_eq!(km.action_for(&chord), Some(Action::Bottom));

        let ev = KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT);
        let chord = chord_from_event(&ev).unwrap();
        assert_eq!(km.action_for(&chord), None);

        let ev = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let chord = chord_from_event(&ev).unwrap();
        assert_eq!(km.action_for(&chord), Some(Action::Quit));
    }

    #[test]
    fn overrides_merge_and_unbind() {
        let mut ov = BTreeMap::new();
        ov.insert("find".to_string(), vec!["f".to_string()]);
        ov.insert("help".to_string(), vec![]);
        let km = Keymap::with_overrides(&ov).unwrap();
        assert_eq!(km.chords(Action::Find), &[k("f")]);
        assert_eq!(km.action_for(&k("/")), None);
        assert!(km.key_label(Action::Help).is_none());
        // Untouched actions keep defaults.
        assert_eq!(km.action_for(&k("ctrl+e")), Some(Action::Edit));
    }

    #[test]
    fn unknown_action_suggests_nearest() {
        let mut ov = BTreeMap::new();
        ov.insert("serach".to_string(), vec!["f".to_string()]);
        let err = Keymap::with_overrides(&ov).unwrap_err();
        assert!(err.contains("unknown action"));
    }

    #[test]
    fn lookup_covers_all_defaults() {
        let km = Keymap::default();
        for action in Action::ALL {
            for chord in km.chords(*action) {
                assert!(km.action_for(chord).is_some(), "{:?} {chord}", action);
            }
        }
        assert_eq!(km.action_for(&k("q")), Some(Action::Quit));
        assert_eq!(km.action_for(&k("ctrl+e")), Some(Action::Edit));
        assert_eq!(km.action_for(&k("h")), Some(Action::Left));
        assert_eq!(km.action_for(&k("p")), Some(Action::ToggleProperties));
    }
}
