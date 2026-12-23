//! Character formatting uses exclusive UTF-8 ends. Mixed runs tile the
//! entire string, with no per-character metadata on uniform text.
use super::{Id, Session, Style, Tool};
use crate::style::Font;
use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Face {
    pub font: Font,
    pub size: u8,
    color: Option<u32>,
    pub bold: bool,
    pub italic: bool,
    underline: bool,
    strikethrough: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub end: usize,
    pub face: Face,
}

// An explicit choice can match the first character of a mixed selection.
#[derive(Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    #[default]
    Auto,
    Font,
    Size,
    Color,
}

impl Face {
    fn new(s: Style, tool: Tool) -> Self {
        Self {
            font: s.font,
            size: s.size,
            color: if tool.is_shape() {
                s.text_color
            } else {
                Some(s.color)
            },
            bold: s.bold,
            italic: s.italic,
            underline: s.underline,
            strikethrough: s.strikethrough,
        }
    }

    pub fn apply(self, mut s: Style, tool: Tool) -> Style {
        if tool.is_shape() {
            s.text_color = self.color;
        } else if let Some(color) = self.color {
            s.color = color;
        }
        Style {
            font: self.font,
            size: self.size,
            bold: self.bold,
            italic: self.italic,
            underline: self.underline,
            strikethrough: self.strikethrough,
            ..s
        }
    }
}

pub(super) fn valid(text: &str, runs: &[Run], tool: Tool) -> bool {
    let mut start = 0;
    runs.len() >= 2
        && runs.len() <= u16::MAX as usize
        && runs.iter().all(|run| {
            let valid = run.end > start
                && text.is_char_boundary(run.end)
                && (tool.is_shape() || run.face.color.is_some())
                && run.face.apply(Style::for_tool(tool), tool).valid();
            start = run.end;
            valid
        })
        && start == text.len()
}

fn append(out: &mut Vec<Run>, end: usize, face: Face) {
    if end == 0 {
        return;
    }
    if let Some(last) = out.last_mut() {
        if end <= last.end {
            return;
        }
        if last.face == face {
            last.end = end;
            return;
        }
    }
    out.push(Run { end, face });
}

fn intersect(runs: &[Run], range: Range<usize>) -> impl Iterator<Item = &Run> {
    let from = runs.partition_point(|r| r.end <= range.start);
    let to = runs.partition_point(|r| r.end < range.end);
    runs[from..].iter().take((to + 1).saturating_sub(from))
}

fn inspect(base: Style, tool: Tool, runs: &[Run], range: Range<usize>) -> Style {
    let mut parts = intersect(runs, range);
    let mut s = parts.next().map_or(base, |r| r.face.apply(base, tool));
    for r in parts {
        s.bold &= r.face.bold;
        s.italic &= r.face.italic;
        s.underline &= r.face.underline;
        s.strikethrough &= r.face.strikethrough;
    }
    if tool.is_shape() {
        s.text_color = Some(s.label_color());
    }
    s
}

// Keep the replacement's first face, or continue the preceding character.
// Prefer the actual editor range to disambiguate repeated characters.
pub(crate) fn replace(runs: &[Run], old: &str, new: &str, hint: Range<usize>) -> Vec<Run> {
    if runs.is_empty() || new.is_empty() {
        return vec![];
    }
    let (start, tail) = if hint.start <= hint.end
        && old.get(hint.clone()).is_some()
        && new.len() >= old.len() - hint.len()
        && new.starts_with(&old[..hint.start])
        && new.ends_with(&old[hint.end..])
    {
        (hint.start, old.len() - hint.end)
    } else {
        let start = old
            .chars()
            .zip(new.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum::<usize>();
        let tail = old[start..]
            .chars()
            .rev()
            .zip(new[start..].chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum::<usize>();
        (start, tail)
    };
    let end = old.len() - tail;
    let inherit = if end == start {
        start.saturating_sub(1)
    } else {
        start
    };
    let mut out = vec![];
    for run in runs {
        append(&mut out, run.end.min(start), run.face);
    }
    let face = runs[runs.partition_point(|r| r.end <= inherit)].face;
    append(&mut out, new.len() - tail, face);
    for run in runs.iter().filter(|r| r.end > end) {
        append(&mut out, new.len() - (old.len() - run.end), run.face);
    }
    out
}

#[derive(Serialize)]
pub(super) struct NativeRun {
    end: usize,
    style: Style,
}

impl Session {
    pub fn select_text(&mut self, start: usize, end: usize) {
        if let Some(id) = self.editing
            && self.selected == Some(id)
            && let Some(text) = self.editable_text(id)
        {
            let byte = |n| crate::inline::byte(text, n);
            let next = byte(start.min(end))..byte(end);
            if self.text_selection != next {
                self.text_selection = next;
                self.style_preview = None;
            }
        }
    }

    fn target_range(&self, id: Id, length: usize) -> Range<usize> {
        if self.editing == Some(id)
            && !self.text_selection.is_empty()
            && self.text_selection.end <= length
        {
            self.text_selection.clone()
        } else {
            0..length
        }
    }

    pub(super) fn inspector(&self, id: Id, base: Style, runs: &[Run]) -> Style {
        let tool = self.kind(id).unwrap();
        if tool.is_shape() && self.editing != Some(id) {
            return base;
        }
        inspect(
            base,
            tool,
            runs,
            self.target_range(id, self.notes.get(&id).map_or(0, String::len)),
        )
    }

    pub(super) fn native_runs(&self, id: Id, base: Style, runs: &[Run]) -> Vec<NativeRun> {
        if self.editing != Some(id) || runs.is_empty() {
            return vec![];
        }
        let text = &self.notes[&id];
        let tool = self.kind(id).unwrap();
        let mut start = 0;
        let mut end = 0;
        runs.iter()
            .map(|run| {
                end += text[start..run.end].encode_utf16().count();
                start = run.end;
                let mut style = run.face.apply(base, tool);
                if tool.is_shape() {
                    style.text_color = Some(style.label_color());
                }
                NativeRun { end, style }
            })
            .collect()
    }

    pub(super) fn formatted(&self, id: Id, next: Style, field: Field) -> (Style, Vec<Run>) {
        let tool = self.kind(id).unwrap();
        let base = self.style(id).unwrap();
        let length = self.notes.get(&id).map_or(0, String::len);
        let source = self.runs.get(&id).map_or(&[][..], Vec::as_slice);
        if tool.is_shape() && self.editing != Some(id) {
            return (next, source.to_vec());
        }
        let target = self.target_range(id, length);
        let current = self.inspector(id, base, source);
        let from = Face::new(current, tool);
        let to = Face::new(next, tool);
        let update = |mut f: Face| {
            if from.font != to.font || field == Field::Font {
                f.font = to.font;
            }
            if from.size != to.size || field == Field::Size {
                f.size = to.size;
            }
            if from.color != to.color || field == Field::Color {
                f.color = to.color;
            }
            if from.bold != to.bold {
                f.bold = to.bold;
            }
            if from.italic != to.italic {
                f.italic = to.italic;
            }
            if from.underline != to.underline {
                f.underline = to.underline;
            }
            if from.strikethrough != to.strikethrough {
                f.strikethrough = to.strikethrough;
            }
            f
        };
        let original = Face::new(base, tool);
        let whole = target.len() == length;
        let base = if whole { update(original) } else { original }.apply(next, tool);
        if whole && source.is_empty() {
            return (base, vec![]);
        }
        let mut out = Vec::new();
        let mut start = 0;
        let uniform = [Run {
            end: length,
            face: original,
        }];
        for run in if source.is_empty() {
            &uniform[..]
        } else {
            source
        } {
            let end = run.end;
            if end > target.start && start < target.end {
                append(&mut out, target.start.min(end), run.face);
                append(&mut out, target.end.min(end), update(run.face));
            }
            append(&mut out, end, run.face);
            start = end;
        }
        if out.len() == 1 {
            return (out[0].face.apply(base, tool), vec![]);
        }
        (base, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn current(s: &Session) -> Style {
        serde_json::from_value(
            serde_json::from_slice::<serde_json::Value>(&s.status()).unwrap()["style"].clone(),
        )
        .unwrap()
    }
    fn demo(tool: Tool) -> Session {
        let mut s = Session::open(None).unwrap();
        s.place(tool, [10., 10.]);
        s.drag([300., 180.]).unwrap();
        s.commit().unwrap();
        s.text("a🦀ébc").unwrap();
        s.edit_text(true);
        s
    }

    #[test]
    fn mixed_ranges_keep_unrelated_attributes_and_geometry() {
        for tool in [
            Tool::Text,
            Tool::Note,
            Tool::Rectangle,
            Tool::Diamond,
            Tool::Ellipse,
        ] {
            let mut s = demo(tool);
            let initial = current(&s);
            let frame = s.text_frame();
            s.select_text(1, 4);
            let mut a = initial;
            a.bold = true;
            a.font = Font::Baskerville;
            if tool.is_shape() {
                a.text_color = Some(0xaa2233);
            } else {
                a.color = 0xaa2233;
            }
            assert!(s.format(None, a).unwrap());
            assert_eq!(current(&s), a);
            assert_eq!(
                s.runs[&1].iter().map(|r| r.end).collect::<Vec<_>>(),
                vec![1, 7, 9]
            );
            s.select_text(3, 5);
            let before = s.save();
            s.preview_size(1, 96).unwrap();
            assert_eq!(current(&s).size, 96);
            assert_eq!(s.save(), before);
            if tool.is_shape() {
                assert_eq!(s.text_frame(), frame);
            }
            s.clear_style_preview(1);
            assert!(!current(&s).bold);
            s.format(
                None,
                Style {
                    underline: true,
                    ..current(&s)
                },
            )
            .unwrap();
            let after = s.save();
            let mut reopened = Session::open(Some(&after)).unwrap();
            reopened.selected = Some(1);
            reopened.edit_text(true);
            for (start, end, expected) in [
                (0, 1, initial),
                (1, 3, a),
                (
                    3,
                    4,
                    Style {
                        underline: true,
                        ..a
                    },
                ),
                (
                    4,
                    5,
                    Style {
                        underline: true,
                        ..initial
                    },
                ),
                (5, 6, initial),
            ] {
                reopened.select_text(start, end);
                assert_eq!(current(&reopened), expected);
            }
            reopened.select_text(0, 0);
            reopened
                .format_field(None, current(&reopened), Field::Font)
                .unwrap();
            reopened.select_text(1, 3);
            assert_eq!(
                current(&reopened),
                Style {
                    font: initial.font,
                    ..a
                }
            );
            s.history(false).unwrap();
            assert_eq!(s.save(), before);
            s.history(true).unwrap();
            assert_eq!(s.save(), after);
        }
    }

    #[test]
    fn edits_shift_styles_and_coalesce_runs() {
        let mut s = demo(Tool::Text);
        s.select_text(1, 4);
        s.format(
            None,
            Style {
                italic: true,
                ..current(&s)
            },
        )
        .unwrap();
        s.text("a❤️bc").unwrap();
        s.select_text(1, 3);
        assert!(current(&s).italic);
        s.select_text(3, 3);
        s.text("a❤️bbc").unwrap();
        s.select_text(3, 4);
        assert!(current(&s).italic);
        s.select_text(4, 5);
        assert!(!current(&s).italic);
        s.select_text(1, 4);
        s.text("abc").unwrap();
        assert!(s.runs.is_empty());
        assert!(!current(&s).italic);
        assert!(Session::open(Some(&s.save())).is_some());
    }

    #[test]
    fn uniform_new_family_requires_v3_and_round_trips() {
        let mut s = demo(Tool::Note);
        s.format(
            None,
            Style {
                font: Font::Optima,
                ..current(&s)
            },
        )
        .unwrap();
        assert!(s.runs.is_empty());
        assert_eq!(s.page().version, 3);
        assert_eq!(Session::open(Some(&s.save())).unwrap().save(), s.save());
        s.format(
            None,
            Style {
                font: Font::Sans,
                ..current(&s)
            },
        )
        .unwrap();
        assert_eq!(s.page().version, 1);
    }

    #[test]
    fn invalid_byte_ends_are_rejected() {
        let mut s = demo(Tool::Note);
        s.select_text(1, 3);
        s.format(
            None,
            Style {
                bold: true,
                ..current(&s)
            },
        )
        .unwrap();
        let mut page = s.page();
        for invalid in [0, 1, 2, 11] {
            page.runs.get_mut(&1).unwrap()[1].end = invalid;
            assert!(Session::open(Some(&serde_json::to_vec(&page).unwrap())).is_none());
        }
    }
}
