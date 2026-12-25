//! Paint routes behind objects. Labels, sockets and editing handles live above them.
use crate::drawing::{
    Resources, Scene,
    kurbo::{
        Affine, BezPath, Cap, Circle, Join, ParamCurve, ParamCurveArclen, PathSeg, Point, Rect,
        RoundedRect, Shape, Stroke, Vec2, dash,
    },
    peniko::Color,
};
use crate::{
    Camera,
    folio::links::{Drawing, Line, Pattern, Tip},
    style::{Font, Style},
};
use parley::{FontContext, LayoutContext, PositionedLayoutItem, StyleProperty};

fn accent() -> Color {
    Color::from_rgb8(50, 88, 215)
}
fn stroke(scene: &mut Scene, path: &BezPath, width: f64, color: Color) {
    scene.set_paint(color);
    scene.set_stroke(
        Stroke::new(width)
            .with_caps(Cap::Round)
            .with_join(Join::Round),
    );
    scene.stroke_path(path);
}

pub(crate) fn highlight_path(scene: &mut Scene, path: &BezPath, width: f64, px: f64) {
    stroke(
        scene,
        path,
        width + 6. * px,
        Color::from_rgba8(53, 110, 244, 48),
    );
}

pub(crate) fn endpoint(scene: &mut Scene, p: Point, px: f64) {
    let white = Color::from_rgb8(255, 255, 255);
    dot(scene, p, 7. * px, white);
    dot(scene, p, 5.6 * px, accent());
    dot(scene, p, 3.3 * px, white);
}

fn dot(scene: &mut Scene, p: Point, r: f64, color: Color) {
    scene.set_paint(color);
    scene.fill_path(&Circle::new(p, r).to_path(0.1));
}

// The round end of the shaft sits inside the marker. Only trim the painted
// path so picking, handles and labels keep using the complete route.
fn trim(
    mut segments: &mut [PathSeg],
    mut distance: f64,
    back: bool,
    accuracy: f64,
) -> &mut [PathSeg] {
    while distance > 0. && !segments.is_empty() {
        let last = segments.len() - 1;
        let seg = &mut segments[if back { last } else { 0 }];
        let len = seg.arclen(accuracy);
        if len > distance {
            let cut = seg.inv_arclen(if back { len - distance } else { distance }, accuracy);
            *seg = seg.subsegment(if back { 0.0..cut } else { cut..1. });
            break;
        }
        distance -= len;
        segments = if back {
            &mut segments[..last]
        } else {
            &mut segments[1..]
        };
    }
    segments
}

fn shaft(
    path: &BezPath,
    offsets: [f64; 2],
    gaps: [f64; 2],
    ends: &mut [(Point, f64); 2],
    px: f64,
) -> BezPath {
    let mut segments: Vec<_> = path.segments().collect();
    let segments = trim(&mut segments, offsets[0], false, 0.01 * px);
    let segments = trim(segments, offsets[1], true, 0.01 * px);
    let mut result = BezPath::new();
    if let (Some(first), Some(last)) = (segments.first(), segments.last()) {
        // Aim each marker from its actual join, even if a tight curve turns
        // within the length of the marker.
        for ((point, angle), join) in ends.iter_mut().zip([first.start(), last.end()]) {
            if *point != join {
                *angle = (*point - join).atan2();
            }
        }
    }
    // Keep the first and last dots clear of the marker backs without
    // changing the direction in which the markers meet the route.
    let segments = trim(segments, gaps[0], false, 0.01 * px);
    let segments = trim(segments, gaps[1], true, 0.01 * px);
    if let Some(first) = segments.first() {
        result.move_to(first.start());
        result.extend(segments.iter().map(PathSeg::as_path_el));
    }
    result
}

pub(crate) fn tip_path(
    kind: Tip,
    p: Point,
    angle: f64,
    width: f64,
    length: f64,
) -> Option<BezPath> {
    if kind == Tip::None {
        return None;
    }
    let u = Vec2::from_angle(angle);
    let v = Vec2::new(-u.y, u.x);
    let half = length * 0.45;
    let join = p - u * kind.inset(length, width);
    let mut path = BezPath::new();
    match kind {
        Tip::Dot => path = Circle::new(join, half).to_path(0.1),
        Tip::Arrow | Tip::Diamond => {
            path.move_to(p);
            path.line_to(join + v * half);
            if kind == Tip::Diamond {
                path.line_to(join + (join - p));
            }
            path.line_to(join - v * half);
            path.close_path();
        }
        Tip::Bar => {
            path.move_to(join + v * half);
            path.line_to(join - v * half);
        }
        Tip::None => {}
    }
    Some(path)
}

fn transform(c: Camera) -> Affine {
    Affine::scale(c.scale) * Affine::translate((-c.origin[0], -c.origin[1]))
}

pub(crate) struct LinePaint<'a> {
    pub path: std::borrow::Cow<'a, BezPath>,
    pub ends: [(Point, f64); 2],
    pub length: f64,
    pub width: f64,
    pub pattern: Option<[f64; 2]>,
}

pub(crate) fn line_paint(line: &Line, px: f64) -> LinePaint<'_> {
    let style = &line.details.style;
    let width = f64::from(style.width) * px;
    let kinds = [style.start, style.end];
    let mut ends = line.route.ends();
    let length = style.tip_length() * px;
    let unit = width.max(1.5 * px);
    let decorated = kinds != [Tip::None; 2];
    let pattern = if line.route.length / unit < 50000. {
        style.pattern
    } else {
        Pattern::Solid
    };
    let offsets = kinds.map(|kind| kind.inset(length, width));
    let path = if !decorated {
        std::borrow::Cow::Borrowed(&line.route.path)
    } else {
        let gaps = kinds.map(|kind| match kind {
            Tip::None => 0.,
            _ if pattern != Pattern::Dotted => 0.,
            Tip::Arrow => 1.6 * unit,
            _ => kind.inset(length, width) + 1.6 * unit,
        });
        std::borrow::Cow::Owned(shaft(&line.route.path, offsets, gaps, &mut ends, px))
    };
    let pattern = match pattern {
        Pattern::Solid => None,
        Pattern::Dashed => Some([unit * 3., unit * 2.6]),
        Pattern::Dotted if decorated => {
            let run = path.perimeter(0.01 * px) / unit - 0.05;
            let count = (run / 2.65).round().max(1.);
            Some([unit * 0.05, unit * (run / count - 0.05).max(1.5)])
        }
        Pattern::Dotted => Some([unit * 0.05, unit * 2.6]),
    };

    LinePaint {
        path,
        ends,
        length,
        width,
        pattern,
    }
}

impl Drawing {
    pub fn paint_lines(&self, scene: &mut Scene, c: Camera, device: f64) -> usize {
        scene.set_transform(transform(c));
        let px = device / c.scale;
        for line in &self.lines {
            let style = &line.details.style;
            let kinds = [style.start, style.end];
            let decorated = kinds != [Tip::None; 2];
            let LinePaint {
                path,
                ends,
                length,
                width,
                pattern,
            } = line_paint(line, px);
            let path = path.as_ref();
            if self.selected == Some(line.id) {
                highlight_path(scene, path, width, px);
            }
            // Apply transparency once across the join between shaft and cap.
            let grouped = style.opacity < 100 && decorated;
            if grouped {
                scene.push_opacity_layer(f32::from(style.opacity) / 100.);
            }
            let ink = Style::rgba(style.color, if grouped { 100 } else { style.opacity });
            if let Some(pattern) = pattern {
                let dashed: BezPath = dash(path.iter(), 0., &pattern).collect();
                stroke(scene, &dashed, width, ink);
            } else {
                stroke(scene, path, width, ink);
            }
            for (kind, (p, angle)) in kinds.into_iter().zip(ends) {
                if let Some(marker) = tip_path(kind, p, angle, width, length) {
                    if kind == Tip::Bar {
                        stroke(scene, &marker, width, ink);
                    } else {
                        scene.set_paint(ink);
                        scene.fill_path(&marker);
                    }
                }
            }
            if grouped {
                scene.pop_layer();
            }
        }
        if let Some(route) = &self.ghost {
            stroke(scene, &route.path, 2. * px, accent());
        }
        scene.reset_transform();
        self.lines.len()
    }

    pub fn paint_controls(&self, scene: &mut Scene, c: Camera, device: f64) {
        let px = device / c.scale;
        scene.set_transform(transform(c));
        let white = Color::from_rgb8(255, 255, 255);
        for h in &self.highlights {
            let strong = h.active || h.sockets;
            let color = if h.active {
                Color::from_rgb8(12, 136, 113)
            } else {
                accent()
            };
            if strong {
                stroke(scene, &h.contour.path, 5. * px, white);
                stroke(scene, &h.contour.path, 2.5 * px, color);
            } else {
                stroke(
                    scene,
                    &h.contour.path,
                    2. * px,
                    Color::from_rgba8(60, 103, 221, 115),
                );
            }
            if h.sockets {
                for pin in h.contour.sockets.iter().flatten() {
                    dot(scene, pin.point, 4.4 * px, white);
                    dot(scene, pin.point, 3.1 * px, color);
                }
            }
            if let Some(p) = h.snap {
                dot(scene, p, 8. * px, white);
                dot(scene, p, 6.3 * px, color);
                dot(scene, p, 2.5 * px, white);
            }
        }
        for line in &self.lines {
            if self.selected != Some(line.id) {
                continue;
            }
            for (p, _) in line.route.ends() {
                endpoint(scene, p, px);
            }
            for &[x, y] in &line.details.bends {
                let point = Point::new(x, y);
                let handle = line.handle(point, px);
                if handle != point {
                    let mut stem = BezPath::new();
                    stem.move_to(handle.lerp(point, 0.36));
                    stem.line_to(handle);
                    stroke(scene, &stem, 1.2 * px, accent());
                }
                let rect = Rect::from_center_size(handle, (9. * px, 9. * px));
                scene.set_paint(white);
                scene.fill_rect(&rect);
                stroke(scene, &rect.to_path(0.1), 1.8 * px, accent());
            }
        }
        scene.reset_transform();
    }
}

pub(crate) fn label_layout(
    fonts: &mut FontContext,
    layout: &mut LayoutContext<usize>,
    label: &str,
) -> parley::Layout<usize> {
    let mut builder = layout.ranged_builder(fonts, label, 1., false);
    builder.push_default(StyleProperty::FontSize(14.));
    builder.push_default(StyleProperty::FontFamily(Font::Sans.family().into()));
    let mut text = builder.build(label);
    text.break_all_lines(None);
    text
}

pub fn paint_label(
    scene: &mut Scene,
    resources: &mut Resources,
    fonts: &mut FontContext,
    layout: &mut LayoutContext<usize>,
    line: &Line,
    c: Camera,
) {
    let style = &line.details.style;
    if style.label.is_empty() {
        return;
    }
    let text = label_layout(fonts, layout, &style.label);
    let width = f64::from(text.width()).max(1.);
    let route = &line.route;
    let middle = route.length * line.details.position;
    let (center, angle) = route.at(middle);
    let paper = Color::from_rgb8(250, 250, 248);
    let base = transform(c);
    scene.set_transform(base);
    let size = if style.follow {
        (route.length / width).clamp(0.05, 1.)
    } else {
        1.
    };
    let half = width * size / 2.;
    let start = (middle - half).clamp(0., (route.length - 2. * half).max(0.));
    let reverse = angle.cos() < -0.001 || (angle.cos().abs() < 0.001 && angle.sin() < 0.);
    if style.follow {
        let mut clearance = BezPath::new();
        clearance.move_to(route.at(start).0);
        let count = (width / 3.).ceil() as usize;
        for i in 1..=count {
            clearance.line_to(route.at(start + 2. * half * i as f64 / count as f64).0);
        }
        stroke(scene, &clearance, 20. * size, paper);
    } else {
        let bounds = Rect::from_center_size(center, (width + 16., 24.));
        let bubble = RoundedRect::from_rect(bounds, 7.).to_path(0.15);
        scene.set_paint(paper);
        scene.fill_path(&bubble);
        stroke(scene, &bubble, 0.8, Color::from_rgb8(205, 212, 223));
    }
    scene.set_paint(Color::from_rgb8(36, 46, 65));
    for row in text.lines() {
        for item in row.items() {
            let PositionedLayoutItem::GlyphRun(run) = item else {
                continue;
            };
            for glyph in run.positioned_glyphs() {
                let x = f64::from(glyph.x) * size;
                let (p, rotation) = if style.follow {
                    let pos = if reverse {
                        start + 2. * half - x
                    } else {
                        start + x
                    };
                    let (p, a) = route.at(pos);
                    (p, if reverse { a + std::f64::consts::PI } else { a })
                } else {
                    (center + Vec2::new(x - half, 0.), 0.)
                };
                scene.set_transform(
                    base * Affine::translate(p.to_vec2())
                        * Affine::rotate(rotation)
                        * Affine::scale(size),
                );
                let g = glifo::Glyph {
                    id: glyph.id,
                    x: 0.,
                    y: 5. + glyph.y - run.baseline(),
                };
                let _ = scene
                    .glyph_run(resources, run.run().font())
                    .font_size(run.run().font_size())
                    .fill_glyphs(std::iter::once(g));
            }
        }
    }
    scene.reset_transform();
}
