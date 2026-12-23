//! The same document-space contours drive sockets, hover, routing and hit testing.
use crate::drawing::kurbo::{BezPath, PathEl, Point as P, Rect, Vec2, flatten};
use crate::marks::Mark;
use canvas_engine::{Point, Side};

#[derive(Clone, Copy, Debug)]
pub struct Anchor {
    pub point: P,
    // Right-angle runs need a cardinal axis. Curves follow the actual surface.
    pub normal: Vec2,
    pub outward: Vec2,
    pub bounds: Rect,
}

pub const SIDES: [Side; 4] = [Side::Left, Side::Right, Side::Top, Side::Bottom];

fn axis(side: Side) -> Vec2 {
    match side {
        Side::Left => Vec2::new(-1., 0.),
        Side::Right => Vec2::new(1., 0.),
        Side::Top => Vec2::new(0., -1.),
        Side::Bottom => Vec2::new(0., 1.),
    }
}

pub struct Outline {
    pub bounds: Rect,
    pub path: BezPath,
    pub sockets: [[Anchor; 3]; 4],
}

fn points(path: &BezPath) -> Vec<P> {
    let mut out = vec![];
    flatten(path.iter(), 0.12, |el| match el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => out.push(p),
        PathEl::ClosePath if !out.is_empty() => out.push(out[0]),
        _ => {}
    });
    out
}

impl Outline {
    pub fn new(bounds: Rect, mark: &Mark, radius: f64, angle: f64) -> Self {
        let center = bounds.center();
        let line = [
            [0., bounds.height() * 0.5],
            [bounds.width(), bounds.height() * 0.5],
        ];
        let stroke: Option<&[Point]> = match mark {
            Mark::Line => Some(&line),
            Mark::Arrow(line) => Some(line),
            Mark::Pen(line) => Some(line),
            _ => None,
        };
        let mut path = mark.outline(bounds, radius);
        if let Some(line) = stroke {
            path = BezPath::new();
            let point = |p: Point| P::new(bounds.x0 + p[0], bounds.y0 + p[1]);
            path.move_to(point(line[0]));
            for &p in &line[1..] {
                path.line_to(point(p));
            }
            if line.len() == 1 {
                path.line_to(point(line[0]));
            }
        }
        let contour = points(&path);
        let length = if stroke.is_some() {
            contour
                .windows(2)
                .map(|seg| seg[0].distance(seg[1]))
                .sum::<f64>()
        } else {
            0.
        };
        let sockets = SIDES.map(|side| {
            let normal = axis(side);
            let along = Vec2::new(normal.y.abs(), normal.x.abs());
            [0.25, 0.5, 0.75].map(|fraction| {
                let dir = if matches!(mark, Mark::Diamond) {
                    // A diamond's four sides are the actual sloping edges.
                    normal * (1. - fraction) + Vec2::new(-normal.y, normal.x) * fraction
                } else {
                    normal + along * (2. * fraction - 1.)
                };
                let ray = Vec2::new(dir.x * bounds.width(), dir.y * bounds.height());
                let mut outward = normal;
                let point = if stroke.is_some() {
                    // Open strokes have no enclosed sides. Space twelve targets
                    // along the actual ink, including horizontal or vertical arrows.
                    let index = side as usize * 3 + (fraction * 4.) as usize - 1;
                    let mut remaining = length * index as f64 / 11.;
                    let mut hit = *contour.last().unwrap();
                    for pair in contour.windows(2) {
                        let segment = pair[0].distance(pair[1]);
                        if remaining <= segment && segment > 0. {
                            hit = pair[0].lerp(pair[1], remaining / segment);
                            break;
                        }
                        remaining -= segment;
                    }
                    hit
                } else {
                    // Intersect the same rounded contour used by the painter.
                    let mut distance = f64::INFINITY;
                    for pair in contour.windows(2) {
                        let edge = pair[1] - pair[0];
                        let offset = pair[0] - center;
                        let det = ray.cross(edge);
                        if det.abs() < 1e-12 {
                            continue;
                        }
                        let t = offset.cross(edge) / det;
                        let u = offset.cross(ray) / det;
                        if t >= 0. && t < distance && (-1e-8..=1.00000001).contains(&u) {
                            distance = t;
                            // The side name alone can point back inside a
                            // rotated diamond or ellipse. Use the actual edge.
                            outward = Vec2::new(edge.y, -edge.x) * det.signum();
                        }
                    }
                    center + ray * distance.min(0.5)
                };
                let outward = Vec2::from_angle(outward.angle() + angle);
                let normal = if angle == 0. {
                    normal
                } else if outward.x.abs() >= outward.y.abs() {
                    Vec2::new(outward.x.signum(), 0.)
                } else {
                    Vec2::new(0., outward.y.signum())
                };
                Anchor {
                    point,
                    normal,
                    outward,
                    bounds,
                }
            })
        });
        let mut outline = Self {
            bounds,
            path,
            sockets,
        };
        if angle != 0. {
            let matrix = crate::drawing::kurbo::Affine::rotate_about(angle, bounds.center());
            outline.path.apply_affine(matrix);
            outline.bounds = matrix.transform_rect_bbox(bounds);
            // A rotated diamond or ellipse can be much smaller than the
            // rotated frame. Route around the painted contour.
            let contour_bounds = crate::drawing::kurbo::Shape::bounding_box(&outline.path);
            for anchor in outline.sockets.iter_mut().flatten() {
                anchor.point = matrix * anchor.point;
                anchor.bounds = contour_bounds;
            }
        }
        outline
    }

    pub fn get(&self, side: Side, slot: u8) -> Anchor {
        self.sockets[side as usize][slot as usize]
    }

    pub fn nearest(&self, p: P) -> (Side, u8, f64) {
        SIDES
            .into_iter()
            .flat_map(|side| {
                (0..3).map(move |slot| (side, slot, self.get(side, slot).point.distance(p)))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .unwrap()
    }
}

fn project(p: P, a: P, b: P) -> (P, f64) {
    let v = b - a;
    let t = ((p - a).dot(v) / v.hypot2().max(1e-12)).clamp(0., 1.);
    (a + v * t, t)
}

struct CurveEnd {
    point: P,
    direction: Vec2,
    lead: Option<(P, f64)>,
}

impl CurveEnd {
    fn new(point: P, direction: Vec2) -> Self {
        Self {
            point,
            direction,
            lead: None,
        }
    }

    // Keep the extra span outside the object as the socket turns away.
    fn wrap(&mut self, bounds: Rect, axis: Vec2, side: Vec2, other: Vec2) {
        let back = -self.direction.dot(axis);
        if back <= 1e-8 {
            return;
        }
        let lateral = self.direction.dot(side);
        let sign = if lateral.abs() < 1e-8 {
            other.dot(side)
        } else {
            lateral
        };
        let side = if sign < -1e-8 { -side } else { side };
        let extent = |v: Vec2| (v.x.abs() * bounds.width() + v.y.abs() * bounds.height()) * 0.5;
        let gap = extent(axis) * 0.7;
        // Clear the near edge first. Moving toward the object's center too
        // early can fold the lead back over itself at an off-center socket.
        let center = bounds.center() - self.point;
        let across = (center.dot(side) + extent(side) + gap) * back * (2. - back);
        let advance = center.dot(axis).max(0.) * back.powi(3);
        let join = self.point + side * across + axis * advance;
        let reach = (across * (0.35 + 0.45 * back.powi(2))).max(advance);
        self.lead = Some((
            self.point + self.direction * reach,
            self.point.distance(join) * (0.65 + 0.35 * back),
        ));
        self.point = join;
    }

    // Clamped cubic spline with weighted chord lengths. Matching second
    // derivatives at each join gives a handle offset plus a multiple of the
    // opposite handle. A free endpoint fixes its handle along the edge normal.
    fn constraint(&self, span: Vec2, length: f64) -> (Vec2, f64) {
        let Some((control, distance)) = self.lead else {
            // Give a near-perpendicular departure room to turn. At grazing
            // incidence this reaches the limiting tangent of the short lead.
            let alignment = self.direction.dot(span).abs() / length;
            return (self.direction * (length * (0.5 - 0.12 * alignment)), 0.);
        };
        let ratio = distance.max(1e-8) / length;
        let weight = 0.5 / (1. + ratio);
        (
            ((self.point - control) / ratio + span * ratio) * weight,
            ratio * weight,
        )
    }

    fn draw(&self, end: &Self, to: P, path: &mut BezPath) {
        let span = end.point - self.point;
        let length = span.hypot().max(1e-8);
        let (start_offset, start_weight) = self.constraint(span, length);
        let (end_offset, end_weight) = end.constraint(-span, length);
        let u = (start_offset + end_offset * start_weight) / (1. - start_weight * end_weight);
        let v = end_offset + u * end_weight;
        if let Some((control, distance)) = self.lead {
            path.curve_to(control, self.point - u * (distance / length), self.point);
        }
        path.curve_to(self.point + u, end.point + v, end.point);
        if let Some((control, distance)) = end.lead {
            path.curve_to(end.point - v * (distance / length), control, to);
        }
    }
}

pub struct Route {
    pub path: BezPath,
    pub vertices: Vec<P>,
    // Flattening is only for picking and arc-length placement. Curves paint as cubics.
    samples: Vec<(P, f64, usize)>,
    pub length: f64,
}

impl Route {
    pub fn new(a: Anchor, b: Anchor, bends: &[Point], smooth: bool) -> Self {
        Self::with_clearance(a, b, bends, smooth, 0.)
    }

    pub fn with_clearance(a: Anchor, b: Anchor, bends: &[Point], smooth: bool, inset: f64) -> Self {
        let mut result = Self {
            path: BezPath::new(),
            samples: vec![(a.point, 0., 0)],
            vertices: vec![],
            length: 0.,
        };
        result.path.move_to(a.point);
        let mut nodes = vec![a.point];
        nodes.extend(bends.iter().copied().map(|[x, y]| P::new(x, y)));
        nodes.push(b.point);
        let mut horizontal = a.normal.x != 0.;
        for (i, pair) in nodes.windows(2).enumerate() {
            let (from, to) = (pair[0], pair[1]);
            let first = i == 0;
            let last = i == bends.len();
            let mut section = BezPath::new();
            section.move_to(from);
            if smooth {
                let tangent = |index: usize| {
                    let v = nodes[index + 1] - nodes[index - 1];
                    v / v.hypot().max(1e-6)
                };
                let mut start = CurveEnd::new(from, if first { a.outward } else { tangent(i) });
                let mut end = CurveEnd::new(to, if last { b.outward } else { -tangent(i + 1) });
                // Manual waypoints take precedence over automatic clearance.
                if first && last {
                    let delta = b.point - a.point;
                    if delta.hypot() > 1e-6 {
                        let axis = delta.normalize();
                        let side = Vec2::new(-axis.y, axis.x);
                        start.wrap(a.bounds, axis, side, b.outward);
                        end.wrap(b.bounds, -axis, side, a.outward);
                    }
                }
                start.draw(&end, to, &mut section);
            } else if first && last {
                // Keep automatic outside turns beyond the marker and the
                // rounded corner. Explicit bends and pinned rails stay put.
                let gap = (inset + 10.).max(20.);
                if let Some(points) = detour(a, b, gap) {
                    section.extend(points.into_iter().skip(1).map(PathEl::LineTo));
                } else {
                    elbow(&mut section, a, b, gap);
                }
            } else {
                let stub = 16_f64.min(from.distance(to) * 0.25);
                let start = if first { from + a.normal * stub } else { from };
                let end = if last { to + b.normal * stub } else { to };
                if first {
                    section.line_to(start);
                }
                let corner = if horizontal {
                    P::new(end.x, start.y)
                } else {
                    P::new(start.x, end.y)
                };
                section.line_to(corner);
                section.line_to(end);
                if last {
                    section.line_to(to);
                }
                // Leave a waypoint on the other axis from its incoming segment.
                if corner == end {
                    horizontal = !horizontal;
                }
            }
            result.path.extend(section.iter().skip(1));
            if !smooth {
                continue;
            }
            for p in points(&section).into_iter().skip(1) {
                let distance = p.distance(result.samples.last().unwrap().0);
                if distance > 1e-7 {
                    result.length += distance;
                    result.samples.push((p, result.length, i));
                }
            }
        }
        if !smooth {
            return Self::orthogonal(points(&result.path), bends);
        }
        result
    }

    /// Keep the straight skeleton for dragging. Paint, labels and picking sample
    /// the rounded path instead, so all three agree near a corner.
    fn orthogonal(mut vertices: Vec<P>, bends: &[Point]) -> Self {
        let mut simple: Vec<P> = Vec::new();
        for p in vertices.drain(..) {
            if simple.last() == Some(&p) {
                continue;
            }
            if simple.len() >= 2 {
                let a = simple[simple.len() - 2];
                let b = simple[simple.len() - 1];
                if (a.x == b.x && b.x == p.x) || (a.y == b.y && b.y == p.y) {
                    simple.pop();
                    if simple.last() == Some(&p) {
                        continue;
                    }
                }
            }
            simple.push(p);
        }
        let mut path = BezPath::new();
        path.move_to(simple[0]);
        draw_detour(&mut path, &simple, 10.);
        let mut route = Self {
            path,
            samples: vec![(simple[0], 0., 0)],
            length: 0.,
            vertices: simple,
        };
        for p in points(&route.path).into_iter().skip(1) {
            let d = route.samples.last().unwrap().0.distance(p);
            if d > 1e-7 {
                route.length += d;
                route.samples.push((p, route.length, 0));
            }
        }
        // Preserve insertion order when the pointer is on a rounded turn.
        let stops: Vec<_> = bends
            .iter()
            .map(|&[x, y]| route.nearest(P::new(x, y)).1 * route.length)
            .collect();
        for (_, distance, index) in &mut route.samples {
            *index = stops.iter().filter(|&&d| d < *distance).count();
        }
        route
    }

    pub fn pinned(a: Anchor, b: Anchor, corners: &[Point], bends: &[Point]) -> Self {
        let mut pts = vec![a.point];
        pts.extend(corners.iter().map(|&[x, y]| P::new(x, y)));
        let last = pts.len() - 1;
        pts.push(b.point);
        for (i, anchor) in [(1, a), (last, b)] {
            if anchor.normal.x != 0. {
                pts[i].y = anchor.point.y;
            } else {
                pts[i].x = anchor.point.x;
            }
        }
        // Sliding stores the old turns. A rotating socket can switch axes or
        // pass its nearest turn. Rebuild from the explicit waypoints for this
        // pose only, so canceling or rotating back restores the user's slide.
        if pts.windows(2).any(|w| w[0].x != w[1].x && w[0].y != w[1].y)
            || (pts[1] - a.point).dot(a.normal) <= 0.
            || (pts[last] - b.point).dot(b.normal) <= 0.
        {
            return Self::new(a, b, bends, false);
        }
        Self::orthogonal(pts, bends)
    }

    pub fn segment(&self, p: P) -> Option<usize> {
        self.vertices
            .windows(2)
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                let distance = |s: &[P]| project(p, s[0], s[1]).0.distance(p);
                distance(a).total_cmp(&distance(b))
            })
            .map(|(i, _)| i)
    }

    pub fn at(&self, distance: f64) -> (P, f64) {
        if self.samples.len() == 1 {
            return (self.samples[0].0, 0.);
        }
        let i = self
            .samples
            .partition_point(|s| s.1 < distance)
            .clamp(1, self.samples.len() - 1);
        let (a, d, _) = self.samples[i - 1];
        let (b, e, _) = self.samples[i];
        (
            a.lerp(b, ((distance - d) / (e - d)).clamp(0., 1.)),
            (b - a).atan2(),
        )
    }

    pub fn nearest(&self, p: P) -> (f64, f64, usize) {
        let mut best = (f64::INFINITY, 0., 0);
        for pair in self.samples.windows(2) {
            let (q, t) = project(p, pair[0].0, pair[1].0);
            let dist = q.distance(p);
            if dist < best.0 {
                best = (
                    dist,
                    (pair[0].1 + t * (pair[1].1 - pair[0].1)) / self.length,
                    pair[1].2,
                );
            }
        }
        best
    }

    pub fn ends(&self) -> [(P, f64); 2] {
        let (p, a) = self.at(0.);
        [(p, a + std::f64::consts::PI), self.at(self.length)]
    }
}

fn elbow(path: &mut BezPath, a: Anchor, b: Anchor, gap: f64) {
    // Work in the start port's coordinate system. X points out of its side.
    let n = a.normal;
    let v = Vec2::new(-n.y, n.x);
    let delta = b.point - a.point;
    let (x, y) = (n.dot(delta), v.dot(delta));
    // Copy the end coordinates exactly. Subtracting then adding the start
    // can round a rotated socket away from its adjoining segment.
    let mut line = |u: f64, w: f64| {
        let mut p = a.point + n * u + v * w;
        if (n.x != 0. && u == x) || (v.x != 0. && w == y) {
            p.x = b.point.x;
        }
        if (n.y != 0. && u == x) || (v.y != 0. && w == y) {
            p.y = b.point.y;
        }
        path.line_to(p);
    };
    if n == b.normal {
        let rail = x.max(0.) + gap;
        line(rail, 0.);
        line(rail, y);
    } else if n == -b.normal {
        if x > 0. {
            line(x / 2., 0.);
            line(x / 2., y);
        } else {
            let extent = |r: Rect| if v.y != 0. { r.height() } else { r.width() };
            let mid = v.dot(a.bounds.center() - a.point);
            let end = v.dot(b.bounds.center() - a.point);
            let low = (mid - extent(a.bounds) / 2.).min(end - extent(b.bounds) / 2.) - gap;
            let high = (mid + extent(a.bounds) / 2.).max(end + extent(b.bounds) / 2.) + gap;
            let rail = if low.abs() + (low - y).abs() < high.abs() + (high - y).abs() {
                low
            } else {
                high
            };
            line(gap, 0.);
            line(gap, rail);
            line(x - gap, rail);
            line(x - gap, y);
        }
    } else {
        let sign = v.dot(b.normal);
        if x > 0. && y * sign < 0. {
            line(x, 0.);
        } else {
            let rail = if x > 0. { x * 0.5 } else { gap };
            let offset = if y * sign < 0. {
                y * 0.5
            } else {
                y + sign * gap
            };
            line(rail, 0.);
            line(rail, offset);
            line(x, offset);
        }
    }
    line(x, y);
}

// When one or both ports face away, take a short route outside the two
// attached objects. The first and last legs always follow the chosen normals.
fn detour(a: Anchor, b: Anchor, gap: f64) -> Option<Vec<P>> {
    let delta = b.point - a.point;
    if delta.dot(a.normal) >= 0. && delta.dot(b.normal) <= 0. {
        return None;
    }
    let exit = |s: Anchor| {
        let extent = if s.normal.x == 0. {
            s.bounds.height()
        } else {
            s.bounds.width()
        };
        let depth = (s.bounds.center() - s.point).dot(s.normal) + extent / 2.;
        s.point + s.normal * (depth + gap)
    };
    let (u, v) = (exit(a), exit(b));
    let bounds = a.bounds.union(b.bounds).inflate(gap + 2., gap + 2.);
    let clear = |p: P, q: P| {
        [a.bounds, b.bounds].iter().all(|r| {
            p.x.max(q.x) <= r.x0
                || p.x.min(q.x) >= r.x1
                || p.y.max(q.y) <= r.y0
                || p.y.min(q.y) >= r.y1
        })
    };
    let mut best = None;
    let mut cost = f64::INFINITY;
    let mut consider = |middle: &[P]| {
        let mut pts = vec![a.point, u];
        pts.extend_from_slice(middle);
        pts.extend([v, b.point]);
        pts.dedup();
        if !pts[1..pts.len() - 1].windows(2).all(|p| clear(p[0], p[1])) {
            return;
        }
        let mut i = 1;
        while i + 1 < pts.len() {
            let incoming = pts[i] - pts[i - 1];
            let outgoing = pts[i + 1] - pts[i];
            if incoming.cross(outgoing).abs() < 1e-8 {
                if incoming.dot(outgoing) < 0. {
                    return;
                }
                pts.remove(i);
            } else {
                i += 1;
            }
        }
        let length =
            pts.windows(2).map(|p| p[0].distance(p[1])).sum::<f64>() + pts.len() as f64 * 10.;
        if length < cost {
            cost = length;
            best = Some(pts);
        }
    };
    consider(&[P::new(u.x, v.y)]);
    consider(&[P::new(v.x, u.y)]);
    for x in [bounds.x0, bounds.x1] {
        consider(&[P::new(x, u.y), P::new(x, v.y)]);
        for y in [bounds.y0, bounds.y1] {
            consider(&[P::new(x, u.y), P::new(x, y), P::new(v.x, y)]);
            consider(&[P::new(u.x, y), P::new(x, y), P::new(x, v.y)]);
        }
    }
    for y in [bounds.y0, bounds.y1] {
        consider(&[P::new(u.x, y), P::new(v.x, y)]);
    }
    best
}

fn draw_detour(path: &mut BezPath, pts: &[P], radius: f64) {
    for turn in pts.windows(3) {
        let p = turn[1];
        if radius > 0. {
            let reach = radius
                .min(turn[0].distance(p) * 0.48)
                .min(turn[2].distance(p) * 0.48);
            let start = p + (turn[0] - p).normalize() * reach;
            let end = p + (turn[2] - p).normalize() * reach;
            path.line_to(start);
            path.curve_to(start.lerp(p, 0.55), end.lerp(p, 0.55), end);
        } else {
            path.line_to(p);
        }
    }
    path.line_to(*pts.last().unwrap());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_side_and_backwards_keep_clear() {
        let a = Outline::new(Rect::new(0., 0., 120., 80.), &Mark::Rectangle, 0., 0.);
        let b = Outline::new(Rect::new(280., 0., 400., 80.), &Mark::Rectangle, 0., 0.);
        for start in SIDES {
            for end in SIDES {
                for smooth in [false, true] {
                    let route = Route::new(a.get(start, 1), b.get(end, 1), &[], smooth);
                    for pair in route.samples.windows(2) {
                        let middle = pair[0].0.lerp(pair[1].0, 0.5);
                        for shape in [&a, &b] {
                            assert!(
                                !shape.bounds.inflate(-0.01, -0.01).contains(middle),
                                "{start:?} {end:?} {smooth} {middle:?}"
                            );
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn rotated_sockets_leave_the_contour_and_slid_lines_stay_orthogonal() {
        use crate::drawing::kurbo::Shape;
        let fixed = Outline::new(Rect::new(10., 20., 150., 120.), &Mark::Rectangle, 8., 0.);
        let start = fixed.get(Side::Right, 1);
        let bounds = Rect::new(420., 160., 700., 340.);
        for mark in [Mark::Rectangle, Mark::Ellipse, Mark::Diamond] {
            for degrees in (0..360).step_by(5) {
                let shape = Outline::new(bounds, &mark, 12., f64::from(degrees).to_radians());
                for &end in shape.sockets.iter().flatten() {
                    assert!(
                        !shape.path.contains(end.point + end.normal * 2.),
                        "{degrees} {end:?}"
                    );
                    let corners = [[300., start.point.y], [300., 250.]];
                    let reversed = [corners[1], corners[0]];
                    for (a, b, turns) in [(start, end, corners), (end, start, reversed)] {
                        let path = Route::pinned(a, b, &turns, &[]);
                        let pts = &path.vertices;
                        assert_eq!(pts[0], a.point);
                        assert_eq!(*pts.last().unwrap(), b.point);
                        for pair in pts.windows(2) {
                            assert!(
                                pair[0].x == pair[1].x || pair[0].y == pair[1].y,
                                "{degrees} {pts:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    fn assert_no_loop(route: &Route) {
        for (i, first) in route.samples.windows(2).enumerate() {
            for second in route.samples.windows(2).skip(i + 2) {
                let delta = second[0].0 - first[0].0;
                let u = first[1].0 - first[0].0;
                let v = second[1].0 - second[0].0;
                let det = u.cross(v);
                if det.abs() > 1e-8 {
                    let intersects = (0.0..1.0).contains(&(delta.cross(v) / det))
                        && (0.0..1.0).contains(&(delta.cross(u) / det));
                    assert!(!intersects, "Self-intersection in {:?}", route.path);
                }
            }
        }
    }

    #[test]
    fn rotating_curves_follow_the_surface_through_a_full_turn() {
        use crate::drawing::kurbo::{CubicBez, ParamCurveCurvature, Shape};
        let fixed = Outline::new(Rect::new(10., 20., 150., 120.), &Mark::Rectangle, 8., 0.);
        let start = fixed.get(Side::Right, 1);
        let bounds = Rect::new(420., 160., 700., 340.);
        for mark in [Mark::Rectangle, Mark::Ellipse, Mark::Diamond] {
            for degrees in (0..360).step_by(5) {
                let shape = Outline::new(bounds, &mark, 12., f64::from(degrees).to_radians());
                for &end in shape.sockets.iter().flatten() {
                    for (a, b) in [(start, end), (end, start)] {
                        let route = Route::new(a, b, &[], true);
                        let mut previous = a.point;
                        let mut direction = a.outward;
                        let mut curvature: Option<f64> = None;
                        for element in route.path.iter().skip(1) {
                            let PathEl::CurveTo(c1, c2, p) = element else {
                                panic!("{element:?}")
                            };
                            assert!(direction.dot((c1 - previous).normalize()) > 0.99999);
                            let segment = CubicBez::new(previous, c1, c2, p);
                            if let Some(k) = curvature {
                                assert!(
                                    (k - segment.curvature(0.)).abs() < 1e-6,
                                    "{degrees} {:?}",
                                    route.path
                                );
                            }
                            curvature = Some(segment.curvature(1.));
                            direction = (p - c2).normalize();
                            previous = p;
                        }
                        assert!(direction.dot(-b.outward) > 0.99999);
                        assert_eq!(previous, b.point);
                        assert_no_loop(&route);
                        for &(p, dist, _) in &route.samples {
                            if dist > 1. && dist < route.length - 1. {
                                assert!(
                                    !shape.path.contains(p) && !fixed.path.contains(p),
                                    "{degrees} {end:?} {p:?} {:?}",
                                    route.path
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn open_strokes_have_distinct_points_on_ink() {
        let a = Outline::new(
            Rect::new(0., 0., 120., 1.),
            &Mark::Arrow([[0., 0.], [120., 0.]]),
            0.,
            0.,
        );
        let points: Vec<_> = a.sockets.iter().flatten().map(|s| s.point).collect();
        assert_eq!(points.len(), 12);
        assert!(
            points
                .windows(2)
                .all(|pair| pair[1].x > pair[0].x && pair[1].y == 0.)
        );
    }
}
