//! Transient editing geometry from the exact layout used to paint the glyphs.
//! The native input client indexes strings in UTF-16, Parley in UTF-8.
use crate::drawing::{Scene, kurbo::Rect, peniko::Color};
use parley::{Affinity, Cursor, Layout, Selection};
use std::ops::Range;

#[derive(Default)]
pub struct Inline {
    pub composition: Option<String>,
    pub marked: Range<usize>,
    pub selection: Range<usize>,
    pub reveal: bool,
    pub upstream: bool,
    pub caret: Option<[f64; 4]>,
    scroll: f64,
    last: Option<(Layout<usize>, f64, f64)>,
}

pub(crate) fn byte(text: &str, mut utf16: usize) -> usize {
    for (index, c) in text.char_indices() {
        if utf16 < c.len_utf16() {
            return index;
        }
        utf16 -= c.len_utf16();
    }
    text.len()
}

impl Inline {
    // x and y are relative to the rotated input area's own top left.
    pub fn hit(&self, text: &str, x: f64, y: f64, clicks: usize) -> Option<[usize; 3]> {
        let (lines, top, zoom) = self.last.as_ref()?;
        let x = (x / zoom) as f32;
        let y = (y / zoom - top).clamp(0., (f64::from(lines.height()) - 0.001).max(0.)) as f32;
        let selection = match clicks {
            0 | 1 => Selection::from_point(lines, x, y),
            2 => Selection::word_from_point(lines, x, y),
            _ => Selection::line_from_point(lines, x, y),
        };
        let range = selection.text_range();
        let start = text.get(..range.start)?.encode_utf16().count();
        let length = text.get(range)?.encode_utf16().count();
        Some([
            start,
            length,
            usize::from(selection.focus().affinity() == Affinity::Upstream),
        ])
    }

    // Opening an editor never reveals the end of an overflowing paragraph.
    // Only subsequent input or navigation can scroll the text within its clip.
    pub fn position(
        &mut self,
        lines: Layout<usize>,
        text: &str,
        top: f64,
        size: [f64; 2],
        zoom: f64,
    ) -> f64 {
        let [w, h] = size;
        let affinity = if self.upstream {
            Affinity::Upstream
        } else {
            Affinity::Downstream
        };
        let cursor = Cursor::from_byte_index(&lines, byte(text, self.selection.end), affinity);
        let r = cursor.geometry(&lines, 1.);
        let overflow = (f64::from(lines.height()) - h).max(0.);
        if overflow == 0. {
            self.scroll = 0.;
        }
        if self.reveal && overflow > 0. && r.height() <= h + 0.01 {
            let origin = top + self.scroll;
            self.scroll += (origin + r.y1 - h).max(0.) - (origin + r.y0).min(0.);
        }
        self.reveal = false;
        let offset = if self.scroll == 0. {
            top
        } else {
            (top + self.scroll).clamp(-overflow, 0.)
        };
        self.scroll = offset - top;
        let height = r.height().min(h);
        let y = if r.height() > h { 0. } else { offset + r.y0 };
        self.caret = Some([
            (r.x0 * zoom).clamp(0., (w * zoom - 1.).max(0.)),
            y * zoom,
            1.,
            height * zoom,
        ]);
        self.last = Some((lines, offset, zoom));
        offset
    }

    pub fn layout(&self) -> &Layout<usize> {
        &self.last.as_ref().unwrap().0
    }

    pub fn decorations(&self, scene: &mut Scene, text: &str) {
        let lines = self.layout();
        for (range, marked) in [(&self.selection, false), (&self.marked, true)] {
            if range.is_empty() {
                continue;
            }
            let selection = Selection::new(
                Cursor::from_byte_index(lines, byte(text, range.start), Affinity::Downstream),
                Cursor::from_byte_index(lines, byte(text, range.end), Affinity::Upstream),
            );
            scene.set_paint(if marked {
                Color::from_rgb8(54, 108, 219)
            } else {
                Color::from_rgba8(72, 130, 243, 88)
            });
            selection.geometry_with(lines, |rect, _| {
                let top = if marked { rect.y1 - 1. } else { rect.y0 };
                scene.fill_rect(&Rect::new(rect.x0, top, rect.x1, rect.y1));
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{marks::Tool, style::Style};

    #[test]
    fn utf16_offsets_and_pointer_hits_support_non_bmp_characters() {
        let text = "a🦀b";
        assert_eq!(byte(text, 1), 1);
        assert_eq!(byte(text, 3), 5);
        let mut fonts = parley::FontContext::new();
        let mut context = parley::LayoutContext::new();
        let style = Style::for_tool(Tool::Diamond);
        for (text, index) in [("", 0), (text, 3), ("one\ntwo", 4)] {
            let mut lines = style.layout_text(&mut fonts, &mut context, text, &[]);
            lines.break_all_lines(Some(260.));
            let mut input = Inline {
                selection: index..index,
                ..Default::default()
            };
            input.position(lines, text, 5., [260., 120.], 1.25);
            let [x, y, _, h] = input.caret.unwrap();
            assert!(h > 0.);
            if text.is_empty() {
                assert!((x - 162.5).abs() < 1.);
            }
            assert_eq!(input.hit(text, x + 0.01, y + h * 0.5, 1).unwrap()[0], index);
        }
    }
}
