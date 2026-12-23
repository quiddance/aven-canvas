//! Geometry for local drawing tools. Paths are stored relative to the object's
//! bounding box so dragging a stroke never rewrites its samples.
use crate::drawing::{
    Scene,
    kurbo::{BezPath, Circle, Ellipse, Rect, RoundedRect, Shape, Stroke},
    peniko::Color,
};
use crate::{Camera, style::Style};
use canvas_engine::{Id, Point, Rectangle};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    Note,
    Card,
    Text,
    Rectangle,
    Ellipse,
    Diamond,
    Pen,
    Arrow,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    Text,
    Rectangle,
    Ellipse,
    Diamond,
    Line,
    Pen(Vec<Point>),
    Arrow([Point; 2]),
}

pub fn spacing(zoom: f64) -> f64 {
    let mut step = 24.;
    while step * zoom.max(0.01) < 14. {
        step *= 2.;
    }
    step
}

pub fn snapped(p: Point, step: f64) -> Point {
    p.map(|x| (x / step).round() * step)
}

pub struct Draft {
    pub tool: Tool,
    start: Point,
    end: Point,
    samples: Vec<Point>,
    step: Option<f64>,
    fit: Option<crate::recognition::Fit>,
    morph: Option<crate::morph::Morph>,
}

impl Draft {
    pub fn new(tool: Tool, p: Point, step: Option<f64>) -> Self {
        let start = step.map_or(p, |s| snapped(p, s));
        Self {
            tool,
            start,
            end: start,
            samples: vec![start],
            fit: None,
            morph: None,
            step,
        }
    }

    pub fn update(&mut self, p: Point, zoom: f64) {
        if self.tool == Tool::Pen {
            self.fit = None;
            self.morph = None;
            if (p[0] - self.end[0]).hypot(p[1] - self.end[1]) * zoom < 1.
                || self.samples.len() >= 32768
            {
                return;
            }
            self.samples.push(p);
        }
        self.end = self.step.map_or(p, |s| snapped(p, s));
    }

    pub fn recognize(&mut self, zoom: f64) -> bool {
        if self.tool != Tool::Pen {
            return false;
        }
        self.morph = None;
        self.fit = crate::recognition::recognize(&self.samples, zoom);
        self.fit.is_some()
    }

    // Only the preview interpolates. Releasing at any frame accepts the exact vector.
    pub fn set_morph(&mut self, progress: f64, zoom: f64, style: Style) -> bool {
        let Some(fit) = &self.fit else { return false };
        if progress >= 1. {
            self.morph = None;
        } else {
            let morph = self.morph.get_or_insert_with(|| {
                crate::morph::Morph::new(&self.samples, fit, zoom, f64::from(style.width) / zoom)
            });
            morph.progress = progress.max(0.);
        }
        true
    }

    pub fn paint_morph(
        &self,
        scene: &mut Scene,
        camera: Camera,
        device: f64,
        style: Style,
    ) -> bool {
        let Some(morph) = &self.morph else {
            return false;
        };
        scene.set_paint(style.ink());
        scene.set_stroke(Stroke::new(f64::from(style.width) * device));
        scene.stroke_path(&morph.path(camera));
        true
    }

    // Preview and commit share the same geometry and pencil ink.
    pub fn geometry(&self, id: Id, mut style: Style) -> (Rectangle, Option<Mark>, Style, f64) {
        if let Some(fit) = &self.fit {
            let b = fit.bounds;
            let rect = Rectangle {
                id,
                origin: [b.x0, b.y0],
                size: [b.width(), b.height()],
            };
            if fit.mark.tool().is_shape() {
                style = Style {
                    color: style.color,
                    opacity: style.opacity,
                    width: style.width,
                    fill_opacity: 0,
                    radius: 0,
                    ..Style::for_tool(fit.mark.tool())
                };
            }
            return (
                rect.normalized().unwrap_or(rect),
                Some(fit.mark.clone()),
                style,
                fit.angle,
            );
        }
        let (rect, mark) = self.raw_geometry(id, style);
        (rect, mark, style, 0.)
    }

    fn raw_geometry(&self, id: Id, style: Style) -> (Rectangle, Option<Mark>) {
        let mut origin = self.start;
        let mut end = self.end;
        let mut mark = None;
        match self.tool {
            Tool::Pen | Tool::Arrow => {
                let pen = self.tool == Tool::Pen;
                if !pen && self.start == end {
                    end[0] += self.step.unwrap_or(24.) * 5.;
                }
                let mut hi = end;
                for p in self.samples.iter().chain([&end]) {
                    for i in 0..2 {
                        origin[i] = origin[i].min(p[i]);
                        hi[i] = hi[i].max(p[i]);
                    }
                }
                let pad = if pen { 3. } else { 0. };
                origin = origin.map(|v| v - pad);
                let size = std::array::from_fn(|i| (hi[i] + pad - origin[i]).max(1.));
                let local = |p: Point| [p[0] - origin[0], p[1] - origin[1]];
                mark = Some(if pen {
                    Mark::Pen(self.samples.iter().copied().map(local).collect())
                } else {
                    Mark::Arrow([local(self.start), local(end)])
                });
                return (Rectangle { id, origin, size }, mark);
            }
            Tool::Rectangle => mark = Some(Mark::Rectangle),
            Tool::Ellipse => mark = Some(Mark::Ellipse),
            Tool::Diamond => mark = Some(Mark::Diamond),
            Tool::Text => mark = Some(Mark::Text),
            _ => {}
        }
        let default = match self.tool {
            Tool::Text => [240., 72.],
            Tool::Note => [216., 168.],
            Tool::Card => [180., 168.],
            Tool::Diamond => [144., 144.],
            _ => [168., 120.],
        };
        let click = (origin[0] - end[0]).hypot(origin[1] - end[1]) < 4.;
        let mut size = default;
        if !click {
            for i in 0..2 {
                let min = if matches!(self.tool, Tool::Note | Tool::Text) {
                    72.
                } else {
                    12.
                };
                size[i] = (origin[i] - end[i]).abs().max(min);
                if end[i] < origin[i] {
                    origin[i] -= size[i];
                }
            }
        }
        if let Some(step) = self.step {
            size = size.map(|v| (v / step).round().max(1.) * step);
            origin = snapped(origin, step);
        }
        if matches!(self.tool, Tool::Note | Tool::Text) {
            let expanded = style.text_bounds(size, "");
            for i in 0..2 {
                if expanded[i] > size[i] {
                    let next = self
                        .step
                        .map_or(expanded[i], |step| (expanded[i] / step).ceil() * step);
                    if !click && end[i] < self.start[i] {
                        origin[i] -= next - size[i];
                    }
                    size[i] = next;
                }
            }
        }
        (Rectangle { id, origin, size }, mark)
    }
}

impl Mark {
    pub fn valid(&self, size: Point) -> bool {
        let path: &[Point] = match self {
            Self::Pen(p) => p,
            Self::Arrow(p) => p,
            _ => return true,
        };
        !path.is_empty()
            && path.len() <= 32768
            && path.iter().all(|p| {
                (0..2).all(|i| p[i].is_finite() && p[i] >= 0. && p[i] <= size[i] + 1. / 1024.)
            })
    }

    pub fn hit(&self, [x, y]: Point, [w, h]: Point, tolerance: f64) -> bool {
        let path: &[Point] = match self {
            Self::Pen(p) => p,
            Self::Arrow(p) => p,
            Self::Line => return (x - x.clamp(0., w)).hypot(y - h / 2.) <= tolerance,
            Self::Ellipse => return (2. * x / w - 1.).hypot(2. * y / h - 1.) <= 1.,
            Self::Diamond => return (2. * x / w - 1.).abs() + (2. * y / h - 1.).abs() <= 1.,
            _ => return x >= 0. && y >= 0. && x <= w && y <= h,
        };
        if x < -tolerance || y < -tolerance || x > w + tolerance || y > h + tolerance {
            return false;
        }
        let close = |a: Point, b: Point| {
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let t = (((x - a[0]) * dx + (y - a[1]) * dy) / (dx * dx + dy * dy).max(1e-12))
                .clamp(0., 1.);
            (x - a[0] - dx * t).hypot(y - a[1] - dy * t) <= tolerance
        };
        if path.len() == 1 {
            return close(path[0], path[0]);
        }
        path.windows(2).any(|pair| close(pair[0], pair[1]))
    }

    pub fn outline(&self, b: Rect, radius: f64) -> BezPath {
        let radius = radius.min(b.width().min(b.height()) * 0.5);
        match self {
            Self::Rectangle => RoundedRect::from_rect(b, radius).to_path(0.2),
            Self::Ellipse => Ellipse::from_rect(b).to_path(0.2),
            Self::Diamond => {
                let c = b.center();
                let corners = [(c.x, b.y0), (b.x1, c.y), (c.x, b.y1), (b.x0, c.y)];
                let mut path = BezPath::new();
                let offset = (radius / (b.width() / 2.).hypot(b.height() / 2.)).min(0.5);
                for (i, (x, y)) in corners.iter().copied().enumerate() {
                    let towards = |(u, v): (f64, f64)| (x + (u - x) * offset, y + (v - y) * offset);
                    let start = towards(corners[(i + 3) % 4]);
                    if i == 0 {
                        path.move_to(start);
                    } else {
                        path.line_to(start);
                    }
                    if radius > 0. {
                        path.quad_to((x, y), towards(corners[(i + 1) % 4]));
                    }
                }
                path.close_path();
                path
            }
            _ => b.to_path(0.2),
        }
    }

    // The marquee, hover outline and renderer share the entire open path,
    // including both wings of an arrowhead.
    pub fn ink_path(&self, b: Rect, scale: f64) -> Option<BezPath> {
        let mut path = BezPath::new();
        let points: &[Point] = match self {
            Self::Line => {
                path.move_to((b.x0, b.center().y));
                path.line_to((b.x1, b.center().y));
                return Some(path);
            }
            Self::Arrow(p) => p,
            Self::Pen(p) => p,
            _ => return None,
        };
        let to_screen = |p: Point| (b.x0 + p[0] * scale, b.y0 + p[1] * scale);
        let start = to_screen(points[0]);
        path.move_to(start);
        if points.len() == 1 {
            path.line_to(start);
        }
        for &p in &points[1..] {
            path.line_to(to_screen(p));
        }
        if let Self::Arrow([_, p]) = self {
            let (x, y) = to_screen(*p);
            let angle = (y - start.1).atan2(x - start.0);
            let len = (14. * scale).min((x - start.0).hypot(y - start.1) * 0.4);
            for a in [angle - 0.52, angle + 0.52] {
                path.move_to((x, y));
                path.line_to((x - len * a.cos(), y - len * a.sin()));
            }
        }
        Some(path)
    }

    // Paths follow the camera. Thickness is in logical screen points, so only
    // the display's backing scale converts it to pixels.
    pub fn paint(&self, scene: &mut Scene, b: Rect, scale: f64, device: f64, style: Style) {
        let width = f64::from(style.width) * device;
        let path = match self {
            Self::Text => return,
            Self::Pen(p) if p.len() == 1 => {
                let start = (b.x0 + p[0][0] * scale, b.y0 + p[0][1] * scale);
                scene.set_paint(style.ink());
                scene.fill_path(&Circle::new(start, width * 0.5).to_path(0.2));
                return;
            }
            Self::Line | Self::Pen(_) | Self::Arrow(_) => {
                scene.set_paint(style.ink());
                scene.set_stroke(Stroke::new(width));
                scene.stroke_path(&self.ink_path(b, scale).unwrap());
                return;
            }
            _ => self.outline(b, f64::from(style.radius) * scale),
        };
        scene.set_paint(style.background());
        scene.fill_path(&path);
        // The contour is the outer edge. Clip the outward half, including joins
        // on diamonds and curves where insetting a bounding box changes thickness.
        scene.push_clip_path(&path);
        scene.set_stroke(Stroke::new(2. * width));
        scene.set_paint(style.ink());
        scene.stroke_path(&path);
        scene.pop_clip();
    }
}

pub fn paper(scene: &mut Scene, camera: Camera, device: f64) {
    let w = f64::from(scene.width());
    let h = f64::from(scene.height());
    scene.set_paint(Color::from_rgb8(250, 250, 248));
    scene.fill_rect(&Rect::new(0., 0., w, h));
    let step = spacing(camera.scale / device) * camera.scale;
    let [x0, y0] = camera.origin.map(|v| (-v * camera.scale).rem_euclid(step));
    let radius = (device * 0.93).max(0.75);
    scene.set_paint(Color::from_rgb8(202, 205, 211));
    let mut y = y0;
    while y < h {
        let mut row = BezPath::new();
        let mut x = x0;
        while x < w {
            row.extend(Circle::new((x, y), radius).path_elements(0.25));
            x += step;
        }
        scene.fill_path(&row);
        y += step;
    }
}
