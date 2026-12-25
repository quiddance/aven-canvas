//! Persistent details live beside the connector references. Gesture previews never enter a Page.
use super::*;
use crate::drawing::kurbo::{Point as P, Rect, Vec2};
use crate::routing::{Anchor, Outline, Route};

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Pattern {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Tip {
    #[default]
    None,
    Arrow,
    Dot,
    Diamond,
    Bar,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Appearance {
    pub smooth: bool,
    pub color: u32,
    pub opacity: u8,
    pub width: u8,
    pub pattern: Pattern,
    pub start: Tip,
    pub end: Tip,
    pub label: String,
    pub follow: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            smooth: false,
            color: 0x39516d,
            opacity: 100,
            width: 2,
            pattern: Pattern::Solid,
            start: Tip::None,
            end: Tip::None,
            label: String::new(),
            follow: false,
        }
    }
}

impl Tip {
    pub fn inset(self, length: f64, width: f64) -> f64 {
        match self {
            Tip::None => 0.,
            Tip::Arrow => length,
            Tip::Dot => length * 0.45,
            Tip::Diamond => length * 0.65,
            Tip::Bar => width * 0.5,
        }
    }
}

impl Appearance {
    pub fn tip_length(&self) -> f64 {
        8. + f64::from(self.width) * 1.6
    }

    fn valid(&self) -> bool {
        self.color <= 0xffffff
            && self.opacity <= 100
            && (1..=32).contains(&self.width)
            && self.label.chars().count() <= 160
            && !self.label.chars().any(char::is_control)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Details {
    pub slots: [u8; 2],
    pub bends: Vec<Point>,
    // A slid route stores the existing corners, not extra user waypoints.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub corners: Vec<Point>,
    pub position: f64,
    pub style: Appearance,
}

impl Default for Details {
    fn default() -> Self {
        Self {
            slots: [1, 1],
            bends: vec![],
            corners: vec![],
            position: 0.5,
            style: Appearance::default(),
        }
    }
}

impl Details {
    pub fn valid(&self) -> bool {
        self.slots.iter().all(|s| *s < 3)
            && self.style.valid()
            && (0.0..=1.).contains(&self.position)
            && self.bends.len() <= 64
            && self.corners.len() <= 136
            && self
                .corners
                .windows(2)
                .all(|w| w[0][0] == w[1][0] || w[0][1] == w[1][1])
            && self
                .bends
                .iter()
                .chain(&self.corners)
                .flatten()
                .all(|n| n.abs() <= 1e9)
    }
}

#[derive(Clone, Copy)]
struct Target {
    id: Id,
    pin: Option<(Side, u8)>,
}

#[derive(Clone, Copy)]
enum Handle {
    End(usize),
    Label,
    Bend(usize),
    Segment,
}

struct Drag {
    handle: Handle,
    down: P,
    link: Connector,
    details: Details,
    candidate: Option<Target>,
    loose: Option<P>,
}

#[derive(Default)]
pub struct Interaction {
    pub armed: bool,
    smooth: bool,
    first: Option<Target>,
    cursor: Option<P>,
    drag: Option<Drag>,
    preview: Option<Appearance>,
}

pub struct Line {
    pub id: Id,
    pub route: Route,
    pub details: Details,
}

impl Line {
    pub fn handle(&self, point: P, px: f64) -> P {
        if !self.label_hit(point) {
            return point;
        }
        let normal = if self.details.style.follow {
            let fraction = self.route.nearest(point).1;
            let angle = self.route.at(self.route.length * fraction).1;
            Vec2::new(-angle.sin(), angle.cos())
        } else {
            Vec2::new(0., -1.)
        };
        point + normal * (15. + 8. * px)
    }

    fn label_hit(&self, p: P) -> bool {
        let text = &self.details.style.label;
        if text.is_empty() {
            return false;
        }
        let span = text
            .chars()
            .map(|c| if c.is_ascii() { 4.2 } else { 7. })
            .sum::<f64>()
            + 6.;
        let middle = self.route.length * self.details.position;
        if self.details.style.follow {
            let (d, t, _) = self.route.nearest(p);
            let half = span.min(self.route.length * 0.5);
            let center = middle.clamp(half, self.route.length - half);
            d <= 13. && (t * self.route.length - center).abs() <= span
        } else {
            let q = self.route.at(middle).0;
            (p.x - q.x).abs() <= span && (p.y - q.y).abs() <= 13.
        }
    }
}

pub struct Highlight {
    pub contour: Outline,
    pub active: bool,
    pub sockets: bool,
    pub snap: Option<P>,
}

#[derive(Default)]
pub struct Drawing {
    pub lines: Vec<Line>,
    pub highlights: Vec<Highlight>,
    pub ghost: Option<Route>,
    pub selected: Option<Id>,
}

impl Session {
    fn outline(&self, id: Id) -> Outline {
        let rect = self.board.editor.document().rectangle(id).unwrap();
        let pose = self.pose(rect);
        let preview = self.style_preview.as_ref().filter(|p| p.id == id);
        let mut bounds = pose.rect;
        if let Some([w, h]) = preview.and_then(|p| p.bounds) {
            bounds.x1 = bounds.x0 + w;
            bounds.y1 = bounds.y0 + h;
        }
        let radius = preview
            .map(|p| p.style)
            .or_else(|| self.style(id))
            .map_or(0., |s| s.radius.into());
        Outline::new(
            bounds,
            self.multi
                .strokes
                .get(&id)
                .or_else(|| self.marks.get(&id))
                .unwrap_or(&Mark::Text),
            radius,
            pose.angle,
        )
    }

    fn target(&self, p: P, except: Option<Id>, force: bool) -> Option<Target> {
        let mut nearest = None;
        let mut limit = 10. / self.camera.scale;
        for r in self.board.editor.document().rectangles().iter().rev() {
            if Some(r.id) == except || !self.pose(*r).bounds().inflate(limit, limit).contains(p) {
                continue;
            }
            let (side, slot, d) = self.outline(r.id).nearest(p);
            if d < limit {
                nearest = Some(Target {
                    id: r.id,
                    pin: Some((side, slot)),
                });
                limit = d;
            }
        }
        nearest.or_else(|| {
            let id = self.hit([p.x, p.y])?.id;
            if Some(id) == except {
                return None;
            }
            let pin = force.then(|| {
                let (s, n, _) = self.outline(id).nearest(p);
                (s, n)
            });
            Some(Target { id, pin })
        })
    }

    pub fn arm(&mut self, smooth: bool) {
        if self.interaction.armed {
            self.interaction.smooth = smooth;
            return;
        }
        self.cancel();
        self.typing = false;
        self.multi = super::Selection::default();
        self.selected = self
            .selected
            .filter(|id| self.board.editor.document().rectangle(*id).is_some());
        self.interaction = Interaction {
            armed: true,
            smooth,
            first: self.selected.map(|id| Target { id, pin: None }),
            ..Default::default()
        };
    }

    pub fn hover(&mut self, p: Option<Point>) {
        self.interaction.cursor = p.map(|p| {
            let [x, y] = self.world(p);
            P::new(x, y)
        });
    }

    fn paired(&self, a: Target, b: Target) -> (Connector, [u8; 2]) {
        let source = self.outline(a.id);
        let dest = self.outline(b.id);
        let delta = dest.bounds.center() - source.bounds.center();
        let facing = |id, delta: Vec2| {
            let angle = self.angles.get(&id).copied().unwrap_or(0.);
            let (s, c) = angle.sin_cos();
            let x = delta.x * c + delta.y * s;
            let y = delta.y * c - delta.x * s;
            if x.abs() > y.abs() {
                if x > 0. { Side::Right } else { Side::Left }
            } else if y > 0. {
                Side::Bottom
            } else {
                Side::Top
            }
        };
        let (start, end) = (facing(a.id, delta), facing(b.id, -delta));
        let (side, i) = a.pin.unwrap_or((start, 1));
        let start = Port { rect: a.id, side };
        let (side, j) = b.pin.unwrap_or((end, 1));
        (
            Connector {
                id: 0,
                start,
                end: Port { rect: b.id, side },
            },
            [i, j],
        )
    }

    pub fn connect(&mut self, p: Point) -> Result<bool, Error> {
        if !self.interaction.armed {
            self.arm(false);
        }
        let [x, y] = self.world(p);
        let Some(target) = self.target(P::new(x, y), self.selected, false) else {
            return Ok(false);
        };
        let Some(first) = self.interaction.first else {
            self.selected = Some(target.id);
            self.interaction.first = Some(target);
            return Ok(false);
        };
        let before = self.page();
        let (mut link, slots) = self.paired(first, target);
        link.id = self.next_id()?;
        self.insert(Command::Connect(link))?;
        self.links.insert(
            link.id,
            Details {
                slots,
                style: Appearance {
                    smooth: self.interaction.smooth,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        self.interaction = Interaction::default();
        self.selected = Some(link.id);
        Ok(self.record(before, false))
    }

    fn active_link(&self) -> Option<Connector> {
        let id = self.selected?;
        self.board
            .editor
            .document()
            .connectors()
            .iter()
            .find(|c| c.id == id)
            .copied()
    }

    pub fn details(&self) -> Option<Details> {
        let link = self.active_link()?;
        Some(self.links.get(&link.id).cloned().unwrap_or_default())
    }

    fn route(&self, link: Connector, d: &Details, loose: Option<(usize, P)>) -> Route {
        let mut anchors = [0, 1].map(|i| {
            let port = [link.start, link.end][i];
            self.outline(port.rect).get(port.side, d.slots[i])
        });
        if let Some((i, point)) = loose {
            let delta = anchors[1 - i].point - point;
            let normal = if delta.x.abs() > delta.y.abs() {
                Vec2::new(delta.x.signum(), 0.)
            } else {
                Vec2::new(0., delta.y.signum())
            };
            anchors[i] = Anchor {
                point,
                normal,
                outward: delta / delta.hypot().max(1e-6),
                bounds: Rect::from_center_size(point, (0., 0.)),
            };
        }
        if !d.style.smooth && !d.corners.is_empty() && loose.is_none() {
            return Route::pinned(anchors[0], anchors[1], &d.corners, &d.bends);
        }
        let style = &d.style;
        let inset = [style.start, style.end]
            .map(|tip| tip.inset(style.tip_length(), f64::from(style.width)));
        Route::with_clearance(
            anchors[0],
            anchors[1],
            &d.bends,
            style.smooth,
            inset[0].max(inset[1]) / self.camera.scale,
        )
    }

    pub(super) fn displayed_link(
        &self,
        mut link: Connector,
    ) -> (Connector, Details, Option<(usize, P)>) {
        let mut details = self.links.get(&link.id).cloned().unwrap_or_default();
        self.multi.adjust_link(link, &mut details);
        let mut loose = None;
        if self.selected == Some(link.id) {
            if let Some(d) = &self.interaction.drag {
                details = d.details.clone();
                link = d.link;
                if let Handle::End(i) = d.handle {
                    loose = d.loose.map(|p| (i, p));
                }
            } else if let Some(style) = &self.interaction.preview {
                details.style = style.clone();
            }
        }
        (link, details, loose)
    }

    pub(crate) fn line(&self, link: Connector) -> Line {
        let (link, details, loose) = self.displayed_link(link);
        let route = self.route(link, &details, loose);
        Line {
            id: link.id,
            route,
            details,
        }
    }

    // The board index contains the legacy segment. A custom route may enter
    // the viewport even if both anchors and that segment are offscreen.
    fn link_near(&self, link: Connector, area: Rect) -> bool {
        if self.multi.changing(link.start.rect)
            || self.multi.changing(link.end.rect)
            || self.selected == Some(link.id)
            || self
                .board
                .editor
                .preview()
                .is_some_and(|p| p.id == link.start.rect || p.id == link.end.rect)
        {
            return true;
        }
        let bounds = |id| {
            self.pose(self.board.editor.document().rectangle(id).unwrap())
                .bounds()
        };
        let mut extents = bounds(link.start.rect).union(bounds(link.end.rect));
        let mut padding = 360.;
        if let Some(d) = self.links.get(&link.id) {
            for &[x, y] in d.bends.iter().chain(&d.corners) {
                extents = extents.union_pt(P::new(x, y));
            }
            if d.style.smooth {
                // The curve can extend past both objects by a fraction of
                // the span. A fixed margin can cull it while still visible.
                padding = f64::max(padding, extents.width().hypot(extents.height()) * 0.5);
            }
            if !d.style.follow {
                padding += d.style.label.chars().count() as f64 * 9.;
            }
        }
        let padding = padding.max(80. / self.camera.scale);
        extents.inflate(padding, padding).overlaps(area)
    }

    pub fn link_drawing(&self, size: Point) -> Drawing {
        let doc = self.board.editor.document();
        let mut view = Drawing {
            selected: self.selected,
            ..Default::default()
        };
        let [x, y] = self.camera.origin;
        let [u, v] = self.world(size);
        let viewport =
            Rect::new(x, y, u, v).inflate(12. / self.camera.scale, 12. / self.camera.scale);
        view.lines = doc
            .connectors()
            .iter()
            .filter(|&&link| self.link_near(link, viewport))
            .map(|&link| self.line(link))
            .collect();
        let state = &self.interaction;
        let dragging = state
            .drag
            .as_ref()
            .filter(|d| matches!(d.handle, Handle::End(_)));
        if !state.armed && dragging.is_none() {
            return view;
        }
        let hover = if let Some(edit) = dragging {
            edit.candidate
        } else {
            state
                .cursor
                .and_then(|p| self.target(p, self.selected, false))
        };
        for r in doc.rectangles() {
            let shape = self.pose(*r).bounds();
            if !viewport.overlaps(shape) {
                continue;
            }
            let first = state.first.filter(|t| t.id == r.id);
            let target = hover.filter(|t| t.id == r.id);
            let focused = first.or(target);
            let contour = self.outline(r.id);
            let snap = focused
                .and_then(|t| t.pin)
                .map(|(side, slot)| contour.get(side, slot).point);
            view.highlights.push(Highlight {
                contour,
                active: first.is_some(),
                sockets: focused.is_some(),
                snap,
            });
        }
        if let (Some(a), Some(b)) = (state.first, hover) {
            let (link, slots) = self.paired(a, b);
            let d = Details {
                slots,
                style: Appearance {
                    smooth: state.smooth,
                    ..Default::default()
                },
                ..Default::default()
            };
            view.ghost = Some(self.route(link, &d, None));
        }
        view
    }

    fn pick_line(&self, p: P) -> Option<(Connector, Handle)> {
        let tolerance = 9. / self.camera.scale;
        if let Some(link) = self.active_link() {
            let line = self.line(link);
            for (i, (q, _)) in line.route.ends().into_iter().enumerate() {
                if p.distance(q) <= tolerance {
                    return Some((link, Handle::End(i)));
                }
            }
            for (i, &[x, y]) in line.details.bends.iter().enumerate() {
                if p.distance(line.handle(P::new(x, y), 1. / self.camera.scale)) <= tolerance {
                    return Some((link, Handle::Bend(i)));
                }
            }
        }
        let object = self.hit([p.x, p.y]).is_some();
        let area = Rect::from_center_size(p, (tolerance * 2., tolerance * 2.));
        for &link in self.board.editor.document().connectors().iter().rev() {
            if !self.link_near(link, area) {
                continue;
            }
            let line = self.line(link);
            if line.label_hit(p) {
                return Some((link, Handle::Label));
            }
            if object {
                continue;
            }
            let (d, _, _) = line.route.nearest(p);
            if d <= (6. + f64::from(line.details.style.width) * 0.5) / self.camera.scale {
                return Some((link, Handle::Segment));
            }
        }
        None
    }

    pub fn begin_link(&mut self, p: Point) -> bool {
        let point = P::new(p[0], p[1]);
        let Some((link, handle)) = self.pick_line(point) else {
            return false;
        };
        self.selected = Some(link.id);
        self.interaction.drag = Some(Drag {
            handle,
            link,
            down: point,
            details: self.details().unwrap(),
            loose: None,
            candidate: None,
        });
        true
    }

    fn slide(&self, link: Connector, d: &mut Details, down: P, delta: Vec2) {
        let path = self.route(link, d, None);
        let Some(index) = path.segment(down) else {
            return;
        };
        let mut pts = path.vertices;
        let last = pts.len() - 2;
        let a = pts[index];
        let b = pts[index + 1];
        let horizontal = a.y == b.y;
        let across = |p: P| if horizontal { p.y } else { p.x };
        let mut amount = if horizontal { delta.y } else { delta.x };
        if amount.abs() * self.camera.scale < 2. {
            return;
        }
        // A terminal leg is pinned to the object. Move its attachment between
        // sockets on that side. A single straight leg must match at both ends.
        if index == 0 || index == last {
            let mut options = vec![(d.slots, 0.)];
            for (end, port) in [link.start, link.end].into_iter().enumerate() {
                if (end == 0 && index != 0) || (end == 1 && index != last) {
                    continue;
                }
                let outline = self.outline(port.rect);
                let mut next = vec![];
                for (slots, shift) in options {
                    for slot in 0..3 {
                        let p = outline.get(port.side, slot).point;
                        let movement = across(p) - across(a);
                        if end == 1 && last == 0 && (movement - shift).abs() > 1e-6 {
                            continue;
                        }
                        let mut candidate = slots;
                        candidate[end] = slot;
                        next.push((candidate, movement));
                    }
                }
                options = next;
            }
            let Some((slots, shift)) = options
                .into_iter()
                .min_by(|a, b| (a.1 - amount).abs().total_cmp(&(b.1 - amount).abs()))
            else {
                return;
            };
            if d.slots == slots {
                return;
            }
            d.slots = slots;
            amount = shift;
        } else {
            // Stop short of collapsing or inverting a neighboring run.
            for (i, p) in [(index - 1, a), (index + 2, b)] {
                let gap = across(pts[i]) - across(p);
                let limit = (gap.abs() - 8.).max(0.);
                if amount.signum() == gap.signum() {
                    amount = amount.signum() * amount.abs().min(limit);
                }
            }
            if amount.abs() < 1e-6 {
                return;
            }
        }
        let translation = if horizontal {
            Vec2::new(0., amount)
        } else {
            Vec2::new(amount, 0.)
        };
        for bend in &mut d.bends {
            let p = P::new(bend[0], bend[1]);
            if (across(p) - across(a)).abs() < 1e-6 && (p - a).dot(p - b) <= 1e-6 {
                let q = p + translation;
                *bend = [q.x, q.y];
            }
        }
        if last >= 2 {
            pts[index] += translation;
            pts[index + 1] += translation;
            d.corners = pts[1..=last].iter().map(|p| [p.x, p.y]).collect();
        }
    }

    pub fn move_link(&mut self, p: Point) {
        let mut drag = self.interaction.drag.take().unwrap();
        let q = P::new(p[0], p[1]);
        let mut d = self.details().unwrap();
        drag.link = self.active_link().unwrap();
        drag.loose = None;
        drag.candidate = None;
        if q.distance(drag.down) * self.camera.scale >= 2. {
            match drag.handle {
                Handle::End(i) => {
                    let opposite = if i == 0 {
                        drag.link.end.rect
                    } else {
                        drag.link.start.rect
                    };
                    drag.candidate = self.target(q, Some(opposite), true);
                    if let Some(Target {
                        id,
                        pin: Some((side, slot)),
                    }) = drag.candidate
                    {
                        let port = Port { rect: id, side };
                        if i == 0 {
                            drag.link.start = port;
                        } else {
                            drag.link.end = port;
                        }
                        if drag.link != self.active_link().unwrap() || slot != d.slots[i] {
                            d.corners.clear();
                        }
                        d.slots[i] = slot;
                    } else {
                        drag.loose = Some(q);
                    }
                }
                Handle::Segment => self.slide(drag.link, &mut d, drag.down, q - drag.down),
                Handle::Bend(i) => {
                    d.corners.clear();
                    let [x, y] = d.bends[i];
                    let original = P::new(x, y);
                    let adjusted = original + (q - drag.down);
                    d.bends[i] = [adjusted.x, adjusted.y].map(|v| v.clamp(-1e9, 1e9));
                }
                Handle::Label => {
                    let route = self.route(drag.link, &d, None);
                    let grab = route.nearest(drag.down).1;
                    d.position = (d.position + route.nearest(q).1 - grab).clamp(0., 1.);
                }
            }
        }
        if d.valid() {
            drag.details = d;
        } else {
            drag.details = self.details().unwrap();
        }
        self.interaction.drag = Some(drag);
    }

    pub fn moving_link(&self) -> bool {
        self.interaction.drag.is_some()
    }

    pub fn commit_link(&mut self) -> Result<bool, Error> {
        let drag = self.interaction.drag.take().ok_or(Error::NoDrag)?;
        if drag.loose.is_some() {
            return Ok(false);
        }
        let before = self.page();
        let old = self.active_link().ok_or(Error::Miss)?;
        if old != drag.link {
            self.board = Board::new(Editor::new(before.drawing.reconnected(drag.link)?));
        } else if self.details().as_ref() == Some(&drag.details) {
            return Ok(false);
        }
        self.links.insert(old.id, drag.details);
        Ok(self.record(before, false))
    }

    pub fn change_link(
        &mut self,
        id: Id,
        style: Option<Appearance>,
        preview: bool,
    ) -> Result<bool, Error> {
        if self.selected != Some(id) || self.moving_link() {
            return Err(Error::Miss);
        }
        let mut details = self.details().ok_or(Error::Miss)?;
        if style.as_ref().is_some_and(|s| !s.valid()) {
            return Err(Error::InvalidDocument);
        }
        self.interaction.preview = None;
        if preview {
            self.interaction.preview = style;
            return Ok(false);
        }
        let Some(style) = style else {
            return Ok(false);
        };
        if style == details.style {
            return Ok(false);
        }
        let before = self.page();
        details.style = style;
        self.links.insert(id, details);
        Ok(self.record(before, false))
    }

    pub fn bend(&mut self, action: i32, p: Point) -> Result<bool, Error> {
        let link = self.active_link().ok_or(Error::Miss)?;
        let mut d = self.details().unwrap();
        let route = self.route(link, &d, None);
        let before = self.page();
        match action {
            0 => d.bends.clear(),
            -1 => {
                d.bends.pop();
            }
            1 | 3 if d.bends.len() < 64 => {
                let distance = if action == 3 {
                    let [x, y] = self.world(p);
                    let q = P::new(x, y);
                    let line = self.line(link);
                    let (dist, t, _) = route.nearest(q);
                    if dist > (6. + f64::from(d.style.width) * 0.5) / self.camera.scale
                        || line.label_hit(q)
                        || route
                            .ends()
                            .iter()
                            .any(|(a, _)| a.distance(q) * self.camera.scale < 9.)
                        || d.bends.iter().any(|&[x, y]| {
                            line.handle(P::new(x, y), 1. / self.camera.scale)
                                .distance(q)
                                * self.camera.scale
                                < 9.
                        })
                    {
                        return Ok(false);
                    }
                    t * route.length
                } else {
                    route.length * 0.5
                };
                let (point, angle) = route.at(distance);
                let i = route.nearest(point).2;
                let q = point + Vec2::new(-angle.sin(), angle.cos()) * (36. / self.camera.scale);
                d.bends.insert(i, [q.x, q.y]);
            }
            2 => {
                let [x, y] = self.world(p);
                let q = P::new(x, y);
                let line = self.line(link);
                let tolerance = 9. / self.camera.scale;
                let square = d.bends.iter().position(|&[u, v]| {
                    q.distance(line.handle(P::new(u, v), 1. / self.camera.scale)) <= tolerance
                });
                if let Some(i) = square {
                    d.bends.remove(i);
                } else {
                    // A waypoint may create several visible elbows. Removing one
                    // should affect the waypoint responsible for that turn only.
                    if line.label_hit(q)
                        || route.ends().iter().any(|(p, _)| p.distance(q) <= tolerance)
                    {
                        return Ok(false);
                    }
                    let Some(corner) = route
                        .vertices
                        .windows(3)
                        .map(|s| s[1])
                        .filter(|p| p.distance(q) <= 10. + tolerance)
                        .min_by(|a, b| a.distance(q).total_cmp(&b.distance(q)))
                    else {
                        return Ok(false);
                    };
                    let section = route.nearest(corner).2;
                    let mut options = [section.checked_sub(1), Some(section)];
                    let distance = |i: &Option<usize>| {
                        i.and_then(|n| d.bends.get(n))
                            .map_or(f64::INFINITY, |&[x, y]| corner.distance(P::new(x, y)))
                    };
                    options.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
                    let mut candidate = d.clone();
                    candidate.corners.clear();
                    let Some(i) = options.into_iter().flatten().find(|&i| {
                        if i >= d.bends.len() {
                            return false;
                        }
                        candidate.bends.clone_from(&d.bends);
                        candidate.bends.remove(i);
                        let next = self.route(link, &candidate, None);
                        !next.vertices.iter().any(|v| v.distance(corner) < 0.01)
                    }) else {
                        return Ok(false);
                    };
                    d.bends.remove(i);
                }
            }
            _ => return Ok(false),
        }
        d.corners.clear();
        if !d.valid() || Some(&d) == self.details().as_ref() {
            return Ok(false);
        }
        self.interaction.drag = None;
        self.links.insert(link.id, d);
        Ok(self.record(before, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pair() -> Session {
        let mut s = Session::open(None).unwrap();
        for (tool, p) in [(Tool::Rectangle, [60., 80.]), (Tool::Ellipse, [500., 220.])] {
            s.place(tool, p);
            s.commit().unwrap();
        }
        s.selected = None;
        s
    }
    #[test]
    fn oversized_shape_text_keeps_the_connection_path() {
        let mut s = pair();
        s.arm(false);
        s.connect([228., 110.]).unwrap();
        s.connect([500., 280.]).unwrap();
        let route = |s: &Session| s.link_drawing(s.size).lines[0].route.path.clone();
        let original = route(&s);
        s.selected = Some(1);
        s.edit_text(true);
        s.text("First\nSecond\nThird").unwrap();
        s.preview_size(1, 96).unwrap();
        assert_eq!(route(&s), original);
        s.format(None, s.style_preview.as_ref().unwrap().style)
            .unwrap();
        s.edit_text(false);
        assert_eq!(route(&s), original);
        assert_eq!(route(&Session::open(Some(&s.save())).unwrap()), original);
    }

    #[test]
    fn first_second_shared_ports_and_history() {
        let mut s = pair();
        let before = s.save();
        s.arm(false);
        assert!(!s.connect([5., 5.]).unwrap());
        assert!(!s.connect([228., 110.]).unwrap());
        assert_eq!(s.selected, Some(1));
        assert!(!s.connect([180., 120.]).unwrap());
        s.hover(Some([520., 280.]));
        assert!(s.link_drawing(s.size).ghost.is_some());
        assert_eq!(s.save(), before);
        assert!(s.connect([500., 280.]).unwrap());
        let line = s.link_drawing(s.size).lines.pop().unwrap();
        assert_eq!(line.details.slots, [0, 1]);
        assert_eq!(line.route.ends()[0].0, P::new(228., 110.));
        assert_eq!(line.route.ends()[1].0, P::new(500., 280.));
        for edge in line.route.vertices.windows(2) {
            assert!(edge[0].x == edge[1].x || edge[0].y == edge[1].y);
        }
        assert!(
            line.route
                .path
                .iter()
                .any(|el| matches!(el, crate::drawing::kurbo::PathEl::CurveTo(..)))
        );
        s.arm(true);
        s.connect([228., 110.]).unwrap();
        s.connect([500., 280.]).unwrap();
        assert_eq!(s.link_drawing(s.size).lines.len(), 2);
        assert!(s.details().unwrap().style.smooth);
        assert_eq!(s.details().unwrap().slots, [0, 1]);
        let saved = s.save();
        let mut reopened = Session::open(Some(&saved)).unwrap();
        assert_eq!(reopened.save(), saved);
        reopened.selected = Some(1);
        reopened.delete().unwrap();
        assert!(reopened.links.is_empty());
        assert!(reopened.link_drawing(reopened.size).lines.is_empty());
        reopened.history(false).unwrap();
        assert_eq!(reopened.save(), saved);
        s.delete().unwrap();
        assert_eq!(s.link_drawing(s.size).lines.len(), 1);
        s.history(false).unwrap();
        assert_eq!(s.save(), saved);
        s.history(true).unwrap();
        assert_eq!(s.links.len(), 1);
    }

    #[test]
    fn reattach_preview_bends_labels_and_legacy() {
        let mut s = pair();
        s.selected = Some(1);
        s.arm(false);
        s.connect([555., 260.]).unwrap();
        let saved = s.save();
        let mut old: serde_json::Value = serde_json::from_slice(&saved).unwrap();
        old.as_object_mut().unwrap().remove("links");
        let legacy = Session::open(Some(&serde_json::to_vec(&old).unwrap())).unwrap();
        assert_eq!(
            legacy.link_drawing(legacy.size).lines[0].details,
            Details::default()
        );
        assert!(s.begin([228., 140.]));
        s.drag([400., 10.]).unwrap();
        assert!(!s.commit().unwrap());
        assert!(s.begin([228., 140.]));
        s.drag([102., 80.]).unwrap();
        assert_eq!(s.save(), saved);
        assert_eq!(
            s.link_drawing(s.size).lines[0].route.ends()[0].0,
            P::new(102., 80.)
        );
        s.cancel();
        assert_eq!(s.save(), saved);
        s.begin([228., 140.]);
        s.drag([102., 80.]).unwrap();
        assert!(s.commit().unwrap());
        assert_eq!(s.active_link().unwrap().start.side, Side::Top);
        assert_eq!(s.details().unwrap().slots[0], 0);
        s.begin([500., 280.]);
        s.drag([584., 340.]).unwrap();
        s.commit().unwrap();
        assert_eq!(s.active_link().unwrap().end.side, Side::Bottom);
        s.history(false).unwrap();
        s.history(false).unwrap();
        assert_eq!(s.save(), saved);
        s.selected = Some(3);
        assert!(s.bend(3, [320., 140.]).unwrap());
        assert_eq!(s.details().unwrap().bends, [[320., 176.]]);
        s.begin([320., 176.]);
        s.drag([300., 32.]).unwrap();
        s.commit().unwrap();
        assert_eq!(s.details().unwrap().bends, [[300., 32.]]);
        s.bend(2, [300., 32.]).unwrap();
        assert!(s.details().unwrap().bends.is_empty());
        let style = Appearance {
            label: "Branch".into(),
            color: 0x8822ff,
            smooth: true,
            follow: true,
            opacity: 70,
            width: 4,
            pattern: Pattern::Dashed,
            start: Tip::Dot,
            end: Tip::Arrow,
        };
        s.change_link(3, Some(style.clone()), true).unwrap();
        assert_eq!(s.save(), saved);
        s.change_link(3, Some(style.clone()), false).unwrap();
        let view = s.link_drawing(s.size);
        let route = &view.lines[0].route;
        let c = route.at(route.length * 0.5).0;
        let q = route.at(route.length * 0.7).0;
        s.begin([c.x, c.y]);
        s.drag([q.x, q.y]).unwrap();
        s.commit().unwrap();
        let d = s.details().unwrap();
        assert!((d.position - 0.7).abs() < 0.01);
        assert_eq!(d.style, style);
        let saved = s.save();
        assert_eq!(Session::open(Some(&saved)).unwrap().save(), saved);
        let mut bad: serde_json::Value = serde_json::from_slice(&saved).unwrap();
        bad["links"]["3"]["slots"][0] = 9.into();
        assert!(Session::open(Some(&serde_json::to_vec(&bad).unwrap())).is_none());
    }

    #[test]
    fn switching_to_bezier_keeps_a_curve_during_rotation_and_reopen() {
        use crate::drawing::kurbo::PathEl;
        let mut s = pair();
        s.selected = Some(1);
        assert!(s.connect([500., 280.]).unwrap());
        let link = s.active_link().unwrap();
        let mut style = s.details().unwrap().style;
        style.smooth = true;
        s.change_link(link.id, Some(style), false).unwrap();
        let before = s.save();
        let check = |s: &Session| {
            let line = s.line(link);
            assert!(line.details.style.smooth);
            let path = line.route.path;
            assert!(
                path.iter()
                    .skip(1)
                    .all(|el| matches!(el, PathEl::CurveTo(..))),
                "{path:?}"
            );
            path
        };
        s.selected = Some(2);
        assert!(s.begin_transform([678., 210.]));
        for p in [[654., 374.], [490., 350.], [514., 186.]] {
            s.update_transform(p, false, false).unwrap();
            check(&s);
        }
        assert_eq!(s.save(), before);
        s.update_transform([490., 350.], false, false).unwrap();
        let preview = check(&s);
        assert!(s.commit().unwrap());
        assert_eq!(check(&s), preview);
        assert_eq!(check(&Session::open(Some(&s.save())).unwrap()), preview);
        s.history(false).unwrap();
        assert_eq!(s.save(), before);
        s.history(true).unwrap();
        assert_eq!(check(&s), preview);
    }

    #[test]
    fn rotated_connection_keeps_right_angles_after_a_segment_slide() {
        let mut s = Session::open(None).unwrap();
        for (tool, p) in [(Tool::Rectangle, [60., 80.]), (Tool::Diamond, [500., 260.])] {
            s.place(tool, p);
            s.commit().unwrap();
        }
        s.selected = Some(1);
        let pin = s.outline(2).get(Side::Left, 1).point;
        assert!(s.connect([pin.x, pin.y]).unwrap());
        let link = s.active_link().unwrap();
        let vertices = s.line(link).route.vertices;
        let mid = vertices[1].lerp(vertices[2], 0.5);
        assert!(s.begin([mid.x, mid.y]));
        s.drag([mid.x + 42., mid.y]).unwrap();
        assert!(s.commit().unwrap());
        let before = s.save();
        let original = s.line(link).route.vertices;
        assert_eq!(original[1].x, mid.x + 42.);
        let check = |s: &Session| {
            let pts = s.line(link).route.vertices;
            assert_eq!(pts.last(), Some(&s.outline(2).get(Side::Left, 1).point));
            for pair in pts.windows(2) {
                assert!(pair[0].x == pair[1].x || pair[0].y == pair[1].y, "{pts:?}");
            }
            pts
        };
        s.selected = Some(2);
        assert!(s.begin_transform([654., 250.]));
        s.update_transform([654., 414.], true, false).unwrap();
        let preview = check(&s);
        assert_eq!(s.save(), before);
        s.cancel();
        assert_eq!(check(&s), original);
        assert!(s.begin_transform([654., 250.]));
        s.update_transform([654., 414.], true, false).unwrap();
        assert!(s.commit().unwrap());
        assert_eq!(check(&s), preview);
        assert_eq!(check(&Session::open(Some(&s.save())).unwrap()), preview);
        s.history(false).unwrap();
        assert_eq!(check(&s), original);
        s.history(true).unwrap();
        assert_eq!(check(&s), preview);
    }

    #[test]
    fn slide_inside_segment_is_perpendicular_stable_and_reversible() {
        let mut s = pair();
        s.selected = Some(1);
        s.connect([580., 260.]).unwrap();
        let initial = s.save();
        let line = s.line(s.active_link().unwrap());
        assert_eq!(line.route.vertices.len(), 4);
        let (a, b) = (line.route.vertices[1], line.route.vertices[2]);
        let mid = a.lerp(b, 0.5);
        assert!(s.begin([mid.x, mid.y]));
        s.drag([mid.x, mid.y + 22.]).unwrap();
        assert!(!s.commit().unwrap());
        assert_eq!(s.save(), initial);
        assert!(s.begin([mid.x, mid.y]));
        s.drag([mid.x + 38., mid.y + 24.]).unwrap();
        let shifted = s.line(s.active_link().unwrap());
        assert_eq!(shifted.route.vertices.len(), 4);
        assert_eq!(shifted.route.vertices[1], P::new(a.x + 38., a.y));
        assert_eq!(shifted.route.vertices[2], P::new(b.x + 38., b.y));
        assert!(shifted.details.bends.is_empty());
        assert_eq!(initial, s.save());
        s.cancel();
        assert_eq!(initial, s.save());
        s.begin([mid.x, mid.y]);
        s.drag([mid.x + 38., mid.y]).unwrap();
        assert!(s.commit().unwrap());
        let saved = s.save();
        let reopened = Session::open(Some(&saved)).unwrap();
        assert_eq!(
            reopened.link_drawing(reopened.size).lines[0].route.vertices,
            shifted.route.vertices
        );
        s.history(false).unwrap();
        assert_eq!(initial, s.save());
        s.history(true).unwrap();
        assert_eq!(saved, s.save());
        s.selected = Some(3);
        assert!(s.bend(0, [0., 0.]).unwrap());
        assert_eq!(s.save(), initial);
    }

    #[test]
    fn horizontal_drag_at_zoom_and_double_click_curve() {
        let mut s = Session::open(None).unwrap();
        for p in [[60., 50.], [180., 460.]] {
            s.place(Tool::Rectangle, p);
            s.commit().unwrap();
        }
        s.connect([110., 120.]).unwrap();
        let id = s.selected.unwrap();
        let line = s.line(s.active_link().unwrap());
        let v = &line.route.vertices;
        let mid = v[1].lerp(v[2], 0.5);
        s.zoom([0., 0.], 2.);
        assert!(s.begin([mid.x * 2., mid.y * 2.]));
        s.drag([mid.x * 2. + 15., mid.y * 2. - 88.]).unwrap();
        s.commit().unwrap();
        let moved = s.line(s.active_link().unwrap());
        assert_eq!(moved.route.vertices[1], P::new(v[1].x, v[1].y - 44.));
        assert_eq!(moved.route.vertices[2], P::new(v[2].x, v[2].y - 44.));
        assert!(moved.details.bends.is_empty());
        let style = Appearance {
            smooth: true,
            ..Default::default()
        };
        s.change_link(id, Some(style), false).unwrap();
        let curved = s.line(s.active_link().unwrap());
        let p = curved.route.at(curved.route.length * 0.5).0;
        assert!(s.begin([p.x * 2., p.y * 2.]));
        s.drag([p.x * 2. + 24., p.y * 2.]).unwrap();
        assert!(!s.commit().unwrap());
        assert!(s.bend(3, [p.x * 2., p.y * 2.]).unwrap());
        let [x, y] = s.details().unwrap().bends[0];
        assert!(s.bend(2, [x * 2., y * 2.]).unwrap());
        assert!(s.details().unwrap().bends.is_empty());
    }

    #[test]
    fn option_click_on_a_rounded_turn_removes_its_manual_point() {
        let mut s = pair();
        s.selected = Some(1);
        s.connect([580., 260.]).unwrap();
        let saved = s.save();
        assert!(!s.bend(2, [364., 140.]).unwrap());
        assert!(s.bend(3, [310., 140.]).unwrap());
        assert_eq!(s.details().unwrap().bends, [[310., 176.]]);
        assert!(!s.bend(2, [260., 140.]).unwrap());
        assert!(s.bend(2, [307., 143.]).unwrap());
        assert_eq!(s.save(), saved);
    }

    #[test]
    fn sockets_lie_on_contours() {
        for mark in [Mark::Ellipse, Mark::Diamond, Mark::Rectangle] {
            let shape = Outline::new(
                Rect::new(0., 0., 120., 80.),
                &mark,
                if matches!(mark, Mark::Diamond) {
                    0.
                } else {
                    40.
                },
                0.,
            );
            let mut points = vec![];
            for socket in shape.sockets.iter().flatten() {
                let p = socket.point;
                let (x, y) = ((p.x - 60.).abs(), (p.y - 40.).abs());
                let err = match mark {
                    Mark::Ellipse => ((x / 60.).hypot(y / 40.) - 1.).abs() * 40.,
                    Mark::Diamond => (x / 60. + y / 40. - 1.).abs() * 40.,
                    _ => ((x - 20.).max(0.).hypot(y) - 40.).abs(),
                };
                assert!(err < 0.2, "{p:?} misses by {err}");
                assert!(!points.contains(&p));
                points.push(p);
            }
            assert_eq!(points.len(), 12);
        }
    }
}
