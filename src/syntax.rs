use crate::theme::Role;
use std::sync::OnceLock;
use syntect::easy::ScopeRangeIterator;
use syntect::parsing::{ParseState, ScopeStack, SyntaxSet};

// Byte offsets refer to the source, before tab expansion and visual wrapping.
pub type Highlights = Vec<Vec<(usize, Role)>>;

pub fn highlight(lang: Option<&str>, lines: &[String]) -> Highlights {
    static SYNTAXES: OnceLock<SyntaxSet> = OnceLock::new();
    let Some(token) = lang else { return vec![] };
    let set = SYNTAXES.get_or_init(SyntaxSet::load_defaults_nonewlines);
    let token = token.to_ascii_lowercase();
    let token = match token.as_str() {
        "shell" | "bash" | "zsh" => "sh",
        "js" | "jsx" | "ts" | "tsx" | "typescript" => "js",
        "yml" => "yaml",
        other => other,
    };
    let Some(syntax) = set.find_syntax_by_token(token) else {
        return vec![];
    };
    let mut state = ParseState::new(syntax);
    let mut stack = ScopeStack::new();
    let mut result = Vec::new();
    for line in lines {
        // Bound regex work on generated/minified input. Keep remaining rows plain.
        if line.len() > 8192 {
            break;
        }
        let Ok(ops) = state.parse_line(line, set) else {
            break;
        };
        let mut spans = vec![];
        for (range, op) in ScopeRangeIterator::new(&ops, line) {
            if stack.apply(op).is_err() {
                return result;
            }
            if range.is_empty() {
                continue;
            }
            let role = stack
                .scopes
                .iter()
                .rev()
                .find_map(|scope| {
                    let name = scope.build_string();
                    match name.split('.').next()? {
                        "keyword" | "storage" => Some(Role::Tag),
                        "constant" => Some(Role::Warning),
                        "string" => Some(Role::Success),
                        "comment" => Some(Role::Muted),
                        "entity" | "support" => Some(Role::Accent),
                        _ => None,
                    }
                })
                .unwrap_or(Role::Text);
            spans.push((range.start, role));
        }
        result.push(spans);
    }
    result
}
