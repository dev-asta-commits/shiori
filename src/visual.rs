use crate::keys::{Action, ChordCode, KeyChord};
use crate::layout::RenderedDoc;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

// Coordinates are visual row and grapheme index, independent of UTF-8 byte length.
pub struct Visual {
    pub anchor: (usize, usize),
    pub line: bool,
    pub(crate) col: usize,
}

pub fn clamp_col(doc: &RenderedDoc, row: usize, col: usize) -> usize {
    col.min(
        doc.rows[row]
            .text()
            .trim_end()
            .graphemes(true)
            .count()
            .saturating_sub(1),
    )
}
pub fn horizontal(doc: &RenderedDoc, row: usize, col: usize, action: Action) -> usize {
    let current = clamp_col(doc, row, col);
    if action == Action::Left {
        current.saturating_sub(1)
    } else {
        clamp_col(doc, row, current + 1)
    }
}
impl Visual {
    pub fn new(row: usize, col: usize, line: bool) -> Self {
        Self {
            anchor: (row, col),
            line,
            col,
        }
    }

    pub fn col(&self, doc: &RenderedDoc, row: usize) -> usize {
        clamp_col(doc, row, self.col)
    }

    pub fn range(&self, doc: &RenderedDoc, cursor: usize, row: usize) -> Option<Range<usize>> {
        if !(cursor.min(self.anchor.0)..=cursor.max(self.anchor.0)).contains(&row) {
            return None;
        }
        if self.line {
            return Some(0..usize::MAX);
        }
        let head = (cursor, self.col(doc, cursor));
        let start = self.anchor.min(head);
        let end = self.anchor.max(head);
        let left = if row == start.0 { start.1 } else { 0 };
        let right = if row == end.0 { end.1 + 1 } else { usize::MAX };
        Some(left..right)
    }

    pub fn copy(&self, doc: &RenderedDoc, cursor: usize) -> String {
        let mut text = String::new();
        let first = cursor.min(self.anchor.0);
        for row in first..=cursor.max(self.anchor.0) {
            if row != first {
                text.push('\n');
            }
            let range = self.range(doc, cursor, row).unwrap();
            let s = doc.rows[row].text();
            text.extend(
                s.trim_end()
                    .graphemes(true)
                    .take(range.end)
                    .skip(range.start),
            );
        }
        if self.line {
            text.push('\n');
        }
        text
    }

    pub fn motion(
        &mut self,
        doc: &RenderedDoc,
        row: &mut usize,
        chord: KeyChord,
        action: Option<Action>,
    ) {
        let col = self.col(doc, *row);
        match action {
            Some(a @ (Action::Left | Action::Right)) => self.col = horizontal(doc, *row, col, a),
            _ if !chord.ctrl && !chord.alt => match chord.code {
                ChordCode::Char('0') => self.col = 0,
                ChordCode::Char('$') => {
                    self.col = usize::MAX;
                    self.col = self.col(doc, *row);
                }
                ChordCode::Char('o') => {
                    (*row, self.col, self.anchor) = (self.anchor.0, self.anchor.1, (*row, col));
                }
                ChordCode::Char('w') => {
                    (*row, self.col) = word_target(doc, *row, col, WordMotion::NextStart);
                }
                ChordCode::Char('^') => {
                    self.col = doc.rows[*row]
                        .text()
                        .graphemes(true)
                        .position(|g| !g.trim().is_empty())
                        .unwrap_or(0);
                }
                _ => {}
            },
            _ => {}
        }
    }
}

pub enum WordMotion {
    Back,
    End,
    NextStart,
}

pub fn word_target(
    doc: &RenderedDoc,
    row: usize,
    col: usize,
    motion: WordMotion,
) -> (usize, usize) {
    let backward = matches!(motion, WordMotion::Back);
    let mut r = row;
    loop {
        let text = doc.rows[r].text();
        let classes: Vec<_> = text
            .trim_end()
            .graphemes(true)
            .map(|g| {
                let ch = g.chars().next().unwrap();
                if ch.is_whitespace() {
                    0
                } else if ch.is_alphanumeric() || ch == '_' {
                    1
                } else {
                    2
                }
            })
            .collect();
        let mut targets = (0..classes.len()).filter(|&i| {
            if classes[i] == 0 || (r == row && if backward { i >= col } else { i <= col }) {
                return false;
            }
            match motion {
                WordMotion::End => classes.get(i + 1) != Some(&classes[i]),
                _ => i == 0 || classes[i - 1] != classes[i],
            }
        });
        if let Some(i) = if backward {
            targets.next_back()
        } else {
            targets.next()
        } {
            return (r, i);
        }
        if backward && r > 0 {
            r -= 1;
        } else if !backward && r + 1 < doc.rows.len() {
            r += 1;
        } else {
            return (row, col);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::parse_key;
    use crate::layout::{RRow, RSpan};

    #[test]
    fn reverse_selection_includes_whole_graphemes() {
        let doc = RenderedDoc {
            rows: vec![RRow {
                spans: vec![RSpan {
                    text: "界e\u{301}👩‍💻 after".into(),
                    style: Default::default(),
                    link: None,
                }],
                image: None,
                height: 1,
                toggle: None,
            }],
            ..Default::default()
        };
        let mut v = Visual::new(0, 0, false);
        let mut row = 0;
        for _ in 0..2 {
            v.motion(&doc, &mut row, parse_key("l").unwrap(), Some(Action::Right));
        }
        v.motion(&doc, &mut row, parse_key("o").unwrap(), None);
        assert_eq!(v.copy(&doc, row), "界e\u{301}👩‍💻");
    }
}
