//! Portable object and character formatting. RGB values are sRGB. Opacity is a percentage.
use crate::drawing::peniko::Color;
use crate::marks::{Mark, Tool};
use parley::{FontContext, LayoutContext, StyleProperty};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Font {
    Sans,
    Serif,
    Mono,
    Rounded,
    Arial,
    Verdana,
    Trebuchet,
    Gill,
    Optima,
    Baskerville,
    Charter,
    Cochin,
    Palatino,
    Times,
    Rockwell,
    Courier,
}

impl Font {
    pub fn legacy(self) -> bool {
        matches!(self, Self::Sans | Self::Serif | Self::Mono | Self::Rounded)
    }

    pub fn family(self) -> &'static str {
        match self {
            Self::Sans => "Helvetica Neue",
            Self::Serif => "Georgia",
            Self::Mono => "Menlo",
            Self::Rounded => "Avenir Next",
            Self::Arial => "Arial",
            Self::Verdana => "Verdana",
            Self::Trebuchet => "Trebuchet MS",
            Self::Gill => "Gill Sans",
            Self::Optima => "Optima",
            Self::Baskerville => "Baskerville",
            Self::Charter => "Charter",
            Self::Cochin => "Cochin",
            Self::Palatino => "Palatino",
            Self::Times => "Times New Roman",
            Self::Rockwell => "Rockwell",
            Self::Courier => "Courier New",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VerticalAlign {
    Top,
    #[default]
    Middle,
    Bottom,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Style {
    pub color: u32,
    pub opacity: u8,
    pub width: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_color: Option<u32>,
    pub fill: u32,
    pub fill_opacity: u8,
    pub radius: u8,
    pub font: Font,
    pub size: u8,
    pub align: Align,
    #[serde(default)]
    pub vertical: VerticalAlign,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub underline: bool,
    #[serde(default)]
    pub strikethrough: bool,
}

#[derive(Clone, Copy, Serialize)]
pub struct NotePaper {
    pub name: &'static str,
    pub fill: u32,
    pub fold: u32,
}

impl NotePaper {
    const fn new(name: &'static str, fill: u32, fold: u32) -> Self {
        Self { name, fill, fold }
    }
}

pub const NOTE_PAPERS: [NotePaper; 8] = [
    NotePaper::new("Yellow", 0xffe597, 0xe8b953),
    NotePaper::new("Peach", 0xffc59e, 0xe9905b),
    NotePaper::new("Rose", 0xffb9cc, 0xe37c9a),
    NotePaper::new("Lilac", 0xd9c4ff, 0xad8ce6),
    NotePaper::new("Sky", 0xaddbff, 0x6eafe2),
    NotePaper::new("Mint", 0xa4e8d4, 0x62bfaa),
    NotePaper::new("Lime", 0xd4ec9b, 0xa4c657),
    NotePaper::new("Stone", 0xe2dfd9, 0xbab4ac),
];

impl Style {
    pub fn note_paper(self) -> NotePaper {
        NOTE_PAPERS
            .iter()
            .copied()
            .find(|paper| paper.fill == self.fill)
            .unwrap_or(NOTE_PAPERS[0])
    }

    pub fn valid_for(self, tool: Tool) -> bool {
        self.valid()
            && (tool != Tool::Note
                || (self.fill == self.note_paper().fill && self.fill_opacity == 100))
    }

    pub fn for_tool(tool: Tool) -> Self {
        let (color, fill) = match tool {
            Tool::Rectangle => (0x3e70bc, 0xcde2ff),
            Tool::Ellipse => (0x208571, 0xbfebd9),
            Tool::Diamond => (0xc45e3f, 0xffd5c1),
            Tool::Pen | Tool::Arrow => (0x2c374d, 0),
            _ => (0x362b1e, NOTE_PAPERS[0].fill),
        };
        Self {
            color,
            text_color: None,
            fill,
            opacity: 100,
            fill_opacity: 100,
            width: if matches!(tool, Tool::Pen | Tool::Arrow) {
                3
            } else {
                2
            },
            radius: if tool == Tool::Rectangle { 10 } else { 0 },
            font: Font::Sans,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
            size: if tool == Tool::Text { 24 } else { 16 },
            vertical: if tool == Tool::Note {
                VerticalAlign::Top
            } else {
                VerticalAlign::Middle
            },
            align: if tool.is_shape() {
                Align::Center
            } else {
                Align::Left
            },
        }
    }

    pub fn layout_text(
        self,
        fonts: &mut FontContext,
        layout: &mut LayoutContext<usize>,
        text: &str,
        runs: &[crate::folio::rich_text::Run],
    ) -> parley::Layout<usize> {
        let mut builder = layout.ranged_builder(fonts, text, 1., false);
        builder.push_default(StyleProperty::FontSize(f32::from(self.size)));
        builder.push_default(StyleProperty::FontFamily(self.font.family().into()));
        if self.bold {
            builder.push_default(StyleProperty::FontWeight(parley::FontWeight::BOLD));
        }
        if self.italic {
            builder.push_default(StyleProperty::FontStyle(parley::FontStyle::Italic));
        }
        builder.push_default(StyleProperty::LineHeight(
            parley::style::LineHeight::FontSizeRelative(1.3),
        ));
        builder.push_default(StyleProperty::OverflowWrap(parley::OverflowWrap::Anywhere));
        let mut start = 0;
        for (i, run) in runs.iter().enumerate() {
            let range = start..run.end;
            start = run.end;
            let face = run.face;
            builder.push(StyleProperty::Brush(i + 1), range.clone());
            builder.push(StyleProperty::FontSize(f32::from(face.size)), range.clone());
            builder.push(
                StyleProperty::FontFamily(face.font.family().into()),
                range.clone(),
            );
            builder.push(
                StyleProperty::FontWeight(if face.bold {
                    parley::FontWeight::BOLD
                } else {
                    parley::FontWeight::NORMAL
                }),
                range.clone(),
            );
            builder.push(
                StyleProperty::FontStyle(if face.italic {
                    parley::FontStyle::Italic
                } else {
                    parley::FontStyle::Normal
                }),
                range,
            );
            if start < text.len() {
                builder.push_shaping_split(start);
            }
        }
        let mut lines = builder.build(text);
        lines.set_alignment(
            match self.align {
                Align::Left => parley::Alignment::Left,
                Align::Center => parley::Alignment::Center,
                Align::Right => parley::Alignment::Right,
            },
            Default::default(),
        );
        lines
    }

    pub fn label_color(self) -> u32 {
        self.text_color.unwrap_or_else(|| {
            // Estimate the fill over the light canvas, including translucent shapes.
            let rgb = self.fill;
            let lightness =
                (299 * (rgb >> 16) + 587 * ((rgb >> 8) & 255) + 114 * (rgb & 255)) / 1000;
            if (255 - lightness) * u32::from(self.fill_opacity) > 13000 {
                0xffffff
            } else {
                0x242832
            }
        })
    }

    /// Both the input client and the renderer use the same inscribed text box.
    pub fn label_area(self, tool: Tool, size: [f64; 2]) -> [f64; 2] {
        if matches!(tool, Tool::Note | Tool::Text) {
            let inset = 14_f64.min(size[0].min(size[1]) * 0.2);
            return size.map(|v| (v - 2. * inset).max(1.));
        }
        let factor = match tool {
            Tool::Ellipse => std::f64::consts::FRAC_1_SQRT_2,
            Tool::Diamond => 0.5,
            _ => 1.,
        };
        let padding = if tool == Tool::Rectangle {
            10.0_f64.max(f64::from(self.radius) * (1. - std::f64::consts::FRAC_1_SQRT_2))
        } else {
            2.
        };
        let inset = padding + f64::from(self.width);
        size.map(|v| (v * factor - inset * 2.).max(1.))
    }

    /// Align the text block in the shape or note's local coordinates. When even
    /// one line exceeds the available height, keep its middle visible.
    pub fn label_offset(self, height: f64, text_height: f64, line_height: f64) -> f64 {
        let crop = (height - line_height).min(0.) / 2.;
        match self.vertical {
            VerticalAlign::Top => crop,
            VerticalAlign::Middle => (height - text_height).max(0.) / 2. + crop,
            VerticalAlign::Bottom => height - text_height - crop,
        }
    }

    /// Reserve the shared text insets, one em and each explicit line.
    pub fn text_bounds(self, size: [f64; 2], text: &str) -> [f64; 2] {
        let em = f64::from(self.size);
        let lines = text.split('\n').count() as f64;
        [
            size[0].max(28. + em),
            size[1].max((28. + lines * em * 1.3).ceil()),
        ]
    }

    pub fn rich_bounds(
        self,
        size: [f64; 2],
        text: &str,
        runs: &[crate::folio::rich_text::Run],
    ) -> [f64; 2] {
        if runs.is_empty() {
            return self.text_bounds(size, text);
        }
        let mut start = 0;
        let mut widest = 0;
        let mut height = 0.;
        let mut line = 0;
        for run in runs {
            widest = widest.max(run.face.size);
            for c in text[start..run.end].chars() {
                line = line.max(run.face.size);
                if c == '\n' {
                    height += f64::from(line);
                    line = 0;
                }
            }
            start = run.end;
        }
        height += f64::from(if line == 0 { self.size } else { line });
        [
            size[0].max(28. + f64::from(widest)),
            size[1].max((28. + height * 1.3).ceil()),
        ]
    }

    pub fn valid(self) -> bool {
        self.color <= 0xffffff
            && self.text_color.is_none_or(|c| c <= 0xffffff)
            && self.fill <= 0xffffff
            && self.opacity <= 100
            && self.fill_opacity <= 100
            && (1..=32).contains(&self.width)
            && self.radius <= 100
            && (10..=96).contains(&self.size)
    }

    pub(crate) fn rgba(rgb: u32, opacity: u8) -> Color {
        Color::from_rgba8(
            (rgb >> 16) as u8,
            (rgb >> 8) as u8,
            rgb as u8,
            ((u16::from(opacity) * 255 + 50) / 100) as u8,
        )
    }
    pub fn ink(self) -> Color {
        Self::rgba(self.color, self.opacity)
    }
    pub fn background(self) -> Color {
        Self::rgba(self.fill, self.fill_opacity)
    }
}

impl Mark {
    pub fn tool(&self) -> Tool {
        match self {
            Self::Text => Tool::Text,
            Self::Rectangle => Tool::Rectangle,
            Self::Ellipse => Tool::Ellipse,
            Self::Diamond => Tool::Diamond,
            Self::Pen(_) | Self::Line => Tool::Pen,
            Self::Arrow(_) => Tool::Arrow,
        }
    }
}

impl Tool {
    pub fn is_shape(self) -> bool {
        matches!(self, Self::Rectangle | Self::Ellipse | Self::Diamond)
    }

    pub const ALL: [Self; 8] = [
        Self::Note,
        Self::Card,
        Self::Text,
        Self::Rectangle,
        Self::Ellipse,
        Self::Diamond,
        Self::Pen,
        Self::Arrow,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_shape_labels_remain_centered() {
        let mut old = serde_json::to_value(Style::for_tool(Tool::Rectangle)).unwrap();
        old.as_object_mut().unwrap().remove("vertical");
        let style = serde_json::from_value::<Style>(old).unwrap();
        assert_eq!(style.vertical, VerticalAlign::Middle);
        assert_eq!(style.label_offset(100., 40., 20.), 30.);
        assert_eq!(style.label_offset(10., 40., 20.), -5.);
        let bottom = Style {
            vertical: VerticalAlign::Bottom,
            ..style
        };
        assert_eq!(bottom.label_offset(100., 40., 20.), 60.);
        assert_eq!(bottom.label_offset(10., 40., 20.), -25.);
    }

    #[test]
    fn old_styles_open_without_text_emphasis() {
        let style = Style::for_tool(Tool::Note);
        let mut old = serde_json::to_value(style).unwrap();
        for key in ["bold", "italic", "underline", "strikethrough"] {
            old.as_object_mut().unwrap().remove(key);
        }
        assert_eq!(serde_json::from_value::<Style>(old).unwrap(), style);
    }
}
