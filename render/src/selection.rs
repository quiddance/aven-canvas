//! A selection is local to one session. Only explicit groups and committed
//! geometry enter a document or its undo history.
use super::{transform::Pose, *};
use crate::drawing::{
    Scene,
    kurbo::{Affine, Point as P, Rect, Shape, Stroke, Vec2},
    peniko::Color,
};
use std::{
    collections::BTreeSet,
    f64::consts::{PI, TAU},
};

type Members = BTreeSet<Id>;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Group {
    members: Members,
    angle: f64,
}

pub(super) fn valid_groups(groups: &[Group], doc: &Document) -> bool {
    let mut seen = Members::new();
    groups.iter().all(|g| {
        g.angle.is_finite()
            && g.angle.abs() <= PI
            && g.members.len() >= 2
            && g.members
                .iter()
                .all(|id| seen.insert(*id) && doc.rectangle(*id).is_some())
    })
}

struct Marquee {
    down: P,
    area: Rect,
    base: Members,
    hits: Members,
    prior: Option<Id>,
}

#[derive(Clone, Copy)]
struct Change {
    from: Pose,
    to: Pose,
}

impl Change {
    fn scale(self) -> Vec2 {
        Vec2::new(
            self.to.rect.width() / self.from.rect.width(),
            self.to.rect.height() / self.from.rect.height(),
        )
    }

    fn map(self, p: P) -> P {
        let scale = self.scale();
        let offset = self.from.rotation().inverse() * p - self.from.rect.center();
        self.to.rotation()
            * (self.to.rect.center() + Vec2::new(offset.x * scale.x, offset.y * scale.y))
    }

    fn member(self, pose: Pose, line: bool, media: bool) -> Pose {
        let center = self.map(pose.rect.center());
        // Keep local axes orthogonal. Nonuniform resizing must not shear text
        // or turn an already rotated rectangle into a parallelogram.
        let scale = self.scale();
        let local = pose.angle - self.from.angle;
        let (s, c) = local.sin_cos();
        let mut w = pose.rect.width() * (c * scale.x).hypot(s * scale.y);
        let mut h = pose.rect.height() * (s * scale.x).hypot(c * scale.y);
        let mut angle = pose.angle + (self.to.angle - self.from.angle);
        if line {
            h = 1.;
            if scale.x != scale.y {
                angle = self.to.angle + (s * scale.y).atan2(c * scale.x);
            }
        }
        if media {
            w = w.round().clamp(1., 8192.);
            h = h.round().clamp(1., 8192.);
        }
        if angle.abs() > PI {
            angle = (angle + PI).rem_euclid(TAU) - PI;
        }
        if angle.abs() < 1e-10 {
            angle = 0.;
        }
        Pose {
            rect: Rect::from_center_size(center, (w.max(1.), h.max(1.))),
            angle,
        }
    }
}

pub(super) struct CopyDrag {
    pub(super) before: Page,
    originals: Members,
    angle: f64,
}

#[derive(Default)]
pub struct Selection {
    pub ids: Members,
    pub frame: Option<Pose>,
    pub preview: BTreeMap<Id, Pose>,
    pub strokes: BTreeMap<Id, Mark>,
    change: Option<Change>,
    marquee: Option<Marquee>,
    moving: Option<P>,
}

impl Selection {
    pub fn changing(&self, id: Id) -> bool {
        self.preview.contains_key(&id)
    }
    pub(super) fn cancel(&mut self) {
        self.preview.clear();
        self.strokes.clear();
        self.change = None;
        self.moving = None;
    }

    pub(super) fn adjust_link(&self, link: Connector, details: &mut Details) {
        let Some(change) = self.change else { return };
        if !self.ids.contains(&link.start.rect) || !self.ids.contains(&link.end.rect) {
            return;
        }
        for p in details.bends.iter_mut().chain(&mut details.corners) {
            let q = change.map(P::new(p[0], p[1]));
            *p = [q.x, q.y];
        }
        // A rotated pinned elbow may no longer follow a canvas axis. Let
        // routing rebuild it from the transformed waypoints in that case.
        if details
            .corners
            .windows(2)
            .any(|w| w[0][0] != w[1][0] && w[0][1] != w[1][1])
        {
            details.corners.clear();
        }
    }
}

// Slab intersection includes a segment whose two endpoints both lie outside.
fn crosses(rect: Rect, a: P, b: P) -> bool {
    let (mut lo, mut hi) = (0_f64, 1_f64);
    for (start, delta, min, max) in [
        (a.x, b.x - a.x, rect.x0, rect.x1),
        (a.y, b.y - a.y, rect.y0, rect.y1),
    ] {
        if delta.abs() < 1e-12 {
            if start < min || start > max {
                return false;
            }
        } else {
            let u = (min - start) / delta;
            let v = (max - start) / delta;
            lo = lo.max(u.min(v));
            hi = hi.min(u.max(v));
        }
    }
    lo <= hi
}

impl Session {
    fn unit(&self, id: Id) -> Members {
        self.groups
            .iter()
            .find(|g| g.members.contains(&id))
            .map(|g| g.members.clone())
            .unwrap_or_else(|| Members::from([id]))
    }

    fn selection_members(&self) -> Members {
        let mut ids = self.multi.ids.clone();
        if let Some(id) = self.selected
            && self.board.editor.document().rectangle(id).is_some()
        {
            ids.insert(id);
        }
        ids
    }

    pub fn is_grouped(&self) -> bool {
        !self.multi.ids.is_empty() && self.groups.iter().any(|g| g.members == self.multi.ids)
    }

    pub fn clear_selection(&mut self) {
        self.cancel();
        self.multi = Selection::default();
        self.selected = None;
    }

    fn set_members(&mut self, ids: Members, angle: f64) {
        self.multi = Selection::default();
        self.selected = None;
        if ids.len() < 2 {
            self.selected = ids.first().copied();
            return;
        }
        let angle = self
            .groups
            .iter()
            .find(|g| g.members == ids)
            .map_or(angle, |g| g.angle);
        self.multi.frame = Some(self.member_frame(&ids, angle));
        self.multi.ids = ids;
    }

    fn member_frame(&self, ids: &Members, angle: f64) -> Pose {
        // Measure in the group's axes. Rotating an object's enclosing rectangle
        // would count empty corners of diamonds, ellipses and curved paths.
        let inverse = Affine::rotate(-angle);
        let local = ids
            .iter()
            .filter_map(|id| self.board.editor.document().rectangle(*id))
            .map(|r| self.outline_bounds(r, inverse))
            .reduce(|a, b| a.union(b))
            .unwrap();
        Pose {
            rect: Rect::from_center_size(Affine::rotate(angle) * local.center(), local.size()),
            angle,
        }
    }

    pub(crate) fn refresh_selection_zoom(&mut self) {
        if let Some(frame) = self.multi.frame
            && self.multi.change.is_none()
            && self
                .multi
                .ids
                .iter()
                .any(|&id| self.stroke_padding(id) > 0.)
        {
            self.multi.frame = Some(self.member_frame(&self.multi.ids, frame.angle));
        }
    }

    pub(crate) fn player_controls(&self) -> Option<Pose> {
        if self.multi.marquee.is_some() {
            return None;
        }
        self.visible_frame().or_else(|| {
            let (id, pose) = self.selected_shape()?;
            self.media.contains_key(&id).then_some(pose)
        })
    }

    fn visible_frame(&self) -> Option<Pose> {
        let Some(change) = self.multi.change else {
            return self.multi.frame;
        };
        // A nonuniform resize preserves local axes, and stroke widths stay
        // constant. Refit the preview without changing the pointer-down frame.
        if change.from.rect.size() != change.to.rect.size() {
            Some(self.member_frame(&self.multi.ids, change.to.angle))
        } else {
            Some(change.to)
        }
    }

    pub fn group_selection(&mut self, group: bool) -> Result<bool, Error> {
        if self.multi.ids.len() < 2 || group == self.is_grouped() {
            return Ok(false);
        }
        self.cancel();
        let before = self.page();
        self.groups
            .retain(|g| g.members.is_disjoint(&self.multi.ids));
        if group {
            self.groups.push(Group {
                members: self.multi.ids.clone(),
                angle: self.multi.frame.unwrap().angle,
            });
        }
        Ok(self.record(before, false))
    }

    pub(super) fn moving_objects(&self) -> bool {
        self.board.editor.preview().is_some() || self.multi.moving.is_some()
    }

    // Switch an existing object drag to copies once the pointer passes the
    // drag threshold. Allocate in paint order and remap internal links only.
    pub fn begin_copy(&mut self, down: Point) -> Result<(), Error> {
        if self.copy_drag.is_some() || !self.moving_objects() {
            return Err(Error::NoDrag);
        }
        let originals = self.selection_members();
        let angle = self.multi.frame.map_or(0., |frame| frame.angle);
        let before = self.page();
        let mut editor = Editor::new(before.drawing.clone());
        let mut next = self.next_id()?..=Id::MAX;
        let mut ids = BTreeMap::new();
        for &r in before.drawing.rectangles() {
            if originals.contains(&r.id) {
                let id = next.next().ok_or(Error::DuplicateId)?;
                editor.apply(Command::Rectangle(Rectangle { id, ..r }))?;
                ids.insert(r.id, id);
            }
        }
        let mut links = Vec::new();
        for mut link in before.drawing.connectors().iter().copied() {
            if let (Some(&start), Some(&end)) = (ids.get(&link.start.rect), ids.get(&link.end.rect))
            {
                let id = next.next().ok_or(Error::DuplicateId)?;
                links.push((link.id, id));
                link.id = id;
                link.start.rect = start;
                link.end.rect = end;
                editor.apply(Command::Connect(link))?;
            }
        }
        let p = self.world(down);
        if ids.len() == 1 {
            editor.begin_on(p, *ids.values().next().unwrap())?;
        }
        // Nothing in the session changes until all IDs and geometry validate.
        fn copy_entry<T: Clone>(map: &mut BTreeMap<Id, T>, source: Id, target: Id) {
            if let Some(value) = map.get(&source).cloned() {
                map.insert(target, value);
            }
        }
        for (&source, &id) in &ids {
            copy_entry(&mut self.marks, source, id);
            copy_entry(&mut self.styles, source, id);
            copy_entry(&mut self.notes, source, id);
            copy_entry(&mut self.runs, source, id);
            copy_entry(&mut self.media, source, id);
            copy_entry(&mut self.angles, source, id);
        }
        for (source, id) in links {
            copy_entry(&mut self.links, source, id);
        }
        for group in &before.groups {
            if group.members.is_subset(&originals) {
                self.groups.push(Group {
                    angle: group.angle,
                    members: group.members.iter().map(|id| ids[id]).collect(),
                });
            }
        }
        self.board = Board::new(editor);
        self.set_members(ids.into_values().collect(), angle);
        if self.selected.is_none() {
            self.multi.moving = Some(P::new(p[0], p[1]));
        }
        self.copy_drag = Some(Box::new(CopyDrag {
            before,
            originals,
            angle,
        }));
        Ok(())
    }

    pub(super) fn restore_copy_source(&mut self, copy: CopyDrag) {
        self.restore(copy.before);
        self.set_members(copy.originals, copy.angle);
    }

    pub(super) fn commit_copy(&mut self, copy: CopyDrag) -> Result<bool, Error> {
        let result = if let Some(change) = self.multi.change {
            self.apply_selection(change)
        } else if let Some(preview) = self.board.editor.preview()
            && self
                .board
                .editor
                .document()
                .rectangle(preview.id)
                .unwrap()
                .origin
                != preview.origin
        {
            self.board.finish(true)
        } else {
            // A click, reversed drag or snap back to the source leaves no copy.
            self.restore_copy_source(copy);
            return Ok(false);
        };
        if let Err(err) = result {
            self.restore_copy_source(copy);
            return Err(err);
        }
        Ok(self.record(copy.before, false))
    }

    pub fn select_at(&mut self, screen: Point, additive: bool) -> bool {
        self.pick(screen, additive, true)
    }

    pub fn begin(&mut self, screen: Point) -> bool {
        self.pick(screen, false, false)
    }

    // Canceling a pending connector must not leave one member selected
    // independently of its saved group.
    pub(super) fn restore_group(&mut self) {
        if let Some(id) = self.selected
            && let Some(group) = self.groups.iter().find(|g| g.members.contains(&id))
        {
            self.set_members(group.members.clone(), group.angle);
        }
    }

    fn pick(&mut self, screen: Point, additive: bool, marquee: bool) -> bool {
        self.cancel();
        self.typing = false;
        let p = self.world(screen);
        let down = P::new(p[0], p[1]);
        let hit = self.hit(p);
        if !additive && self.begin_link(p) {
            self.multi = Selection::default();
            return true;
        }
        if let Some(r) = hit {
            let unit = self.unit(r.id);
            if additive {
                let ids = self.selection_members();
                self.set_members(ids.symmetric_difference(&unit).copied().collect(), 0.);
                return false;
            }
            if !self.multi.ids.contains(&r.id) {
                self.set_members(unit, 0.)
            }
            if !self.multi.ids.is_empty() {
                self.multi.moving = Some(down);
                return true;
            }
            return self.board.editor.begin_on(p, r.id).is_ok();
        }
        if !marquee {
            self.clear_selection();
            return false;
        }
        let base = if additive {
            self.selection_members()
        } else {
            Members::new()
        };
        self.multi.marquee = Some(Marquee {
            down,
            area: Rect::from_points(down, down),
            hits: base.clone(),
            base,
            prior: self.selected.take(),
        });
        true
    }

    fn selection_path(&self, r: Rectangle) -> crate::drawing::kurbo::BezPath {
        let pose = self.pose(r);
        let mark = self
            .multi
            .strokes
            .get(&r.id)
            .or_else(|| self.marks.get(&r.id))
            .unwrap_or(&Mark::Text);
        let path = mark.ink_path(pose.rect, 1.).unwrap_or_else(|| {
            let radius = self.style(r.id).map_or(0., |s| f64::from(s.radius));
            mark.outline(pose.rect, radius)
        });
        pose.rotation() * path
    }

    fn stroke_padding(&self, id: Id) -> f64 {
        if matches!(
            self.marks.get(&id),
            Some(Mark::Pen(_) | Mark::Arrow(_) | Mark::Line)
        ) {
            self.style(id)
                .map_or(0., |s| f64::from(s.width) * 0.5 / self.camera.scale)
        } else {
            // Closed shapes paint their borders inward.
            0.
        }
    }

    pub(super) fn path_bounds(&self, r: Rectangle, axes: Affine) -> Rect {
        let mut path = self.selection_path(r);
        path.apply_affine(axes);
        path.bounding_box()
    }

    fn outline_bounds(&self, r: Rectangle, axes: Affine) -> Rect {
        let pad = self.stroke_padding(r.id);
        self.path_bounds(r, axes).inflate(pad, pad)
    }

    fn touches(&self, r: Rectangle, area: Rect) -> bool {
        let half = self.stroke_padding(r.id);
        let area = area.inflate(half, half);
        use crate::drawing::kurbo::{PathEl, flatten};
        let pad = if matches!(self.marks.get(&r.id), Some(Mark::Arrow(_))) {
            14.
        } else {
            0.
        };
        if !self.pose(r).bounds().inflate(pad, pad).overlaps(area) {
            return false;
        }
        let path = self.selection_path(r);
        if half == 0. && path.contains(area.center()) {
            return true;
        }
        let mut hit = false;
        let mut first = P::ZERO;
        let mut last = P::ZERO;
        flatten(path.iter(), 0.1 / self.camera.scale, |el| match el {
            PathEl::MoveTo(p) => {
                first = p;
                last = p;
            }
            PathEl::LineTo(p) => {
                hit = hit || crosses(area, last, p);
                last = p;
            }
            PathEl::ClosePath => hit = hit || crosses(area, last, first),
            _ => {}
        });
        hit
    }

    pub(super) fn drag_selection(&mut self, p: Point) -> bool {
        let point = P::new(p[0], p[1]);
        if let Some(m) = self.multi.marquee.as_ref() {
            let area = Rect::from_points(m.down, point);
            let mut hits = m.base.clone();
            if m.down.distance(point) * self.camera.scale >= 2. {
                for &r in self.board.editor.document().rectangles() {
                    if self.touches(r, area.inflate(0.01, 0.01)) {
                        hits.insert(r.id);
                    }
                }
                for group in &self.groups {
                    if !group.members.is_disjoint(&hits) {
                        hits.extend(&group.members);
                    }
                }
            }
            let m = self.multi.marquee.as_mut().unwrap();
            m.area = area;
            m.hits = hits;
            return true;
        }
        if let Some(down) = self.multi.moving {
            let initial = self.multi.frame.unwrap();
            let mut offset = point - down;
            if self.snap && point != down {
                let corner = initial.rect.origin();
                let target = corner + offset;
                let [x, y] = snapped([target.x, target.y], spacing(self.camera.scale));
                offset = P::new(x, y) - corner;
            }
            self.preview_selection(
                initial,
                Pose {
                    rect: initial.rect + offset,
                    ..initial
                },
            );
            return true;
        }
        false
    }
    pub(super) fn preview_selection(&mut self, from: Pose, to: Pose) {
        self.multi.preview.clear();
        self.multi.strokes.clear();
        self.multi.change = None;
        if from == to {
            return;
        }
        let change = Change { from, to };
        self.multi.change = Some(change);
        for &id in &self.multi.ids {
            let r = self.board.editor.document().rectangle(id).unwrap();
            let initial = Pose {
                rect: Rect::from_origin_size((r.origin[0], r.origin[1]), (r.size[0], r.size[1])),
                angle: self.angles.get(&id).copied().unwrap_or(0.),
            };
            let pose = change.member(
                initial,
                matches!(self.marks.get(&id), Some(Mark::Line)),
                self.media.contains_key(&id),
            );
            self.multi.preview.insert(id, pose);
            if let Some(mark) = self.resized_stroke(r, pose) {
                self.multi.strokes.insert(id, mark);
            }
        }
    }

    // Freehand and arrow coordinates are stored relative to their local frame.
    pub(super) fn resized_stroke(&self, r: Rectangle, pose: Pose) -> Option<Mark> {
        let mark = self.marks.get(&r.id)?;
        let size = [pose.rect.width(), pose.rect.height()];
        if !matches!(mark, Mark::Pen(_) | Mark::Arrow(_))
            || (0..2).all(|i| (size[i] - r.size[i]).abs() < 1e-8)
        {
            return None;
        }
        let mut next = mark.clone();
        let points: &mut [Point] = match &mut next {
            Mark::Pen(p) => p,
            Mark::Arrow(p) => p,
            _ => unreachable!(),
        };
        for p in points {
            for i in 0..2 {
                p[i] = (p[i] / r.size[i]).min(1.) * size[i];
            }
        }
        Some(next)
    }

    pub(super) fn commit_selection(&mut self) -> Option<Result<bool, Error>> {
        if let Some(m) = self.multi.marquee.take() {
            self.set_members(m.hits, 0.);
            return Some(Ok(false));
        }
        if self.multi.ids.is_empty() || (self.multi.moving.is_none() && self.transform.is_none()) {
            return None;
        }
        self.transform = None;
        self.multi.moving = None;
        let Some(change) = self.multi.change else {
            return Some(Ok(false));
        };
        let before = self.page();
        let result = self
            .apply_selection(change)
            .map(|()| self.record(before, false));
        self.multi.cancel();
        Some(result)
    }

    fn apply_selection(&mut self, change: Change) -> Result<(), Error> {
        let drawing = self.board.editor.document();
        let next = drawing.reframed_many(self.multi.preview.iter().map(|(&id, p)| Rectangle {
            id,
            origin: [p.rect.x0, p.rect.y0],
            size: self.frame_size(id, p.rect),
        }))?;
        // A remote bend can leave the document range even when every frame fits.
        let mut adjusted = Vec::new();
        for link in drawing.connectors() {
            if !self.multi.ids.contains(&link.start.rect)
                || !self.multi.ids.contains(&link.end.rect)
            {
                continue;
            }
            if let Some(mut details) = self.links.get(&link.id).cloned() {
                self.multi.adjust_link(*link, &mut details);
                if !details.valid() {
                    return Err(Error::InvalidDocument);
                }
                adjusted.push((link.id, details));
            }
        }
        self.links.extend(adjusted);
        for (&id, p) in &self.multi.preview {
            if let Some(mark) = self.multi.strokes.remove(&id) {
                self.marks.insert(id, mark);
            }
            if let Some(media) = self.media.get_mut(&id) {
                media.width = p.rect.width().round() as u32;
                media.height = p.rect.height().round() as u32;
            }
            if p.angle == 0. {
                self.angles.remove(&id);
            } else {
                self.angles.insert(id, p.angle);
            }
        }
        for group in &mut self.groups {
            if group.members.is_subset(&self.multi.ids) {
                let a = group.angle + (change.to.angle - change.from.angle);
                if a != group.angle {
                    group.angle = (a + PI).rem_euclid(TAU) - PI;
                }
            }
        }
        self.board = Board::new(Editor::new(next));
        self.set_members(self.multi.ids.clone(), change.to.angle);
        Ok(())
    }

    pub(super) fn delete_selection(&mut self) -> Result<bool, Error> {
        let before = self.page();
        let next = before.drawing.without_many(&self.multi.ids)?;
        self.groups
            .retain(|g| g.members.is_disjoint(&self.multi.ids));
        for id in &self.multi.ids {
            self.notes.remove(id);
            self.runs.remove(id);
            self.marks.remove(id);
            self.styles.remove(id);
            self.angles.remove(id);
            self.media.remove(id);
        }
        let links: Members = next.connectors().iter().map(|c| c.id).collect();
        self.links.retain(|id, _| links.contains(id));
        self.board = Board::new(Editor::new(next));
        self.clear_selection();
        Ok(self.record(before, false))
    }

    pub fn paint_selection(&self, scene: &mut Scene, camera: Camera, device: f64) {
        let marquee = self.multi.marquee.as_ref();
        let ids = marquee.map_or(&self.multi.ids, |m| &m.hits);
        let blue = Color::from_rgb8(50, 88, 215);
        if let Some(m) = marquee {
            let [x, y] = camera.screen([m.area.x0, m.area.y0]);
            let [u, v] = camera.screen([m.area.x1, m.area.y1]);
            let box_rect = Rect::new(x, y, u, v);
            scene.set_paint(blue.with_alpha(0.09));
            scene.fill_rect(&box_rect);
            scene.set_paint(blue);
            scene.set_stroke(Stroke::new(device));
            scene.stroke_rect(&box_rect);
        }
        for &id in ids {
            let Some(r) = self.board.editor.document().rectangle(id) else {
                continue;
            };
            let mut path = self.selection_path(r);
            path.apply_affine(
                Affine::scale(camera.scale)
                    * Affine::translate((-camera.origin[0], -camera.origin[1])),
            );
            scene.set_paint(blue.with_alpha(0.85));
            scene.set_stroke(Stroke::new(1.6 * device));
            scene.stroke_path(&path);
        }
        if marquee.is_none()
            && let Some(frame) = self.visible_frame()
        {
            frame.screen(camera).paint_controls(scene, device);
        }
    }

    pub(super) fn cancel_marquee(&mut self) {
        if let Some(m) = self.multi.marquee.take() {
            self.selected = m.prior;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn board() -> Session {
        let mut s = Session::open(None).unwrap();
        for (x, tool) in [
            (100., Tool::Rectangle),
            (300., Tool::Ellipse),
            (500., Tool::Diamond),
        ] {
            s.place(tool, [x, 100.]);
            s.drag([x + 100., 200.]).unwrap();
            s.commit().unwrap();
        }
        s
    }
    #[test]
    fn copy_drag_preserves_artwork_and_is_one_edit() {
        let mut s = board();
        s.selected = Some(1);
        s.text("Review").unwrap();
        s.format(
            None,
            Style {
                bold: true,
                width: 9,
                ..Style::for_tool(Tool::Rectangle)
            },
        )
        .unwrap();
        s.angles.insert(1, 0.4);
        let before = s.save();
        let grab = [150., 150.];
        s.snap = true;
        for cancel in [true, false] {
            assert!(s.select_at(grab, false));
            s.begin_copy(grab).unwrap();
            assert_eq!(s.selected, Some(4));
            s.drag([201., 318.]).unwrap();
            assert_eq!(s.save(), before);
            assert_eq!(s.board.editor.preview().unwrap().origin, [144., 264.]);
            if cancel {
                s.cancel();
                assert_eq!(s.save(), before);
                assert_eq!(s.selected, Some(1));
            } else {
                assert!(s.commit().unwrap());
            }
        }
        let doc = s.board.editor.document();
        assert_eq!(doc.rectangle(1).unwrap().origin, [100., 100.]);
        assert_eq!(doc.rectangle(4).unwrap().origin, [144., 264.]);
        assert!(s.marks[&1] == s.marks[&4] && s.styles[&1] == s.styles[&4]);
        assert_eq!(s.notes[&4], "Review");
        assert_eq!(s.angles[&4], 0.4);
        let copied = s.save();
        s.history(false).unwrap();
        assert_eq!(s.save(), before);
        s.history(true).unwrap();
        assert_eq!(s.save(), copied);
        assert_eq!(Session::open(Some(&copied)).unwrap().save(), copied);
    }

    #[test]
    fn copying_mixed_objects_keeps_media_and_ink_independent() {
        let mut s = Session::open(None).unwrap();
        s.place(Tool::Note, [10., 10.]);
        s.commit().unwrap();
        s.text("Sketch").unwrap();
        s.edit_text(true);
        s.select_text(1, 4);
        s.format(
            None,
            Style {
                italic: true,
                ..Style::for_tool(Tool::Note)
            },
        )
        .unwrap();
        s.edit_text(false);
        s.place(Tool::Pen, [50., 220.]);
        s.drag([80., 251.]).unwrap();
        s.drag([100., 240.]).unwrap();
        s.commit().unwrap();
        let image = Media {
            kind: MediaKind::Image,
            source: "11111111-1111-1111-1111-111111111111.png".into(),
            name: "Sketch".into(),
            width: 200,
            height: 120,
            crop: [0.1, 0., 0.8, 1.],
            turns: 1,
            flipped: true,
        };
        s.media_change(0, image.clone()).unwrap();
        s.set_members(Members::from([1, 2, 3]), 0.);
        assert!(s.select_at([350., 300.], false));
        s.begin_copy([350., 300.]).unwrap();
        s.drag([350., 600.]).unwrap();
        s.commit().unwrap();
        assert_eq!(s.multi.ids, Members::from([4, 5, 6]));
        assert!(!s.is_grouped());
        assert!(s.marks[&2] == s.marks[&5]);
        assert_eq!(s.notes[&4], "Sketch");
        assert_eq!(s.runs[&1], s.runs[&4]);
        assert_eq!(s.media[&6], image);
        s.selected = Some(6);
        s.multi = Selection::default();
        s.media_change(
            6,
            Media {
                turns: 2,
                ..image.clone()
            },
        )
        .unwrap();
        let reopened = Session::open(Some(&s.save())).unwrap();
        assert_eq!(reopened.media[&3], image);
        assert_eq!(reopened.media[&6].turns, 2);
    }

    #[test]
    fn invalid_transformed_bend_rejects_the_entire_move() {
        let mut s = board();
        s.selected = Some(1);
        s.arm(false);
        assert!(s.connect([300., 150.]).unwrap());
        s.links.get_mut(&4).unwrap().bends = vec![[999_999_999., 0.]];
        s.set_members(Members::from([1, 2]), 0.);
        s.group_selection(true).unwrap();
        let before = s.save();
        assert!(s.select_at([150., 150.], false));
        s.drag([180., 150.]).unwrap();
        #[cfg(not(target_arch = "wasm32"))]
        assert!(s.live_page().is_none());
        assert!(s.commit().is_err());
        assert_eq!(s.save(), before);
        Session::open(Some(&s.save())).unwrap();
    }

    #[test]
    fn copy_group_remaps_only_internal_connections() {
        let mut s = board();
        for (start, x) in [(1, 300.), (2, 500.)] {
            s.selected = Some(start);
            s.arm(false);
            assert!(s.connect([x, 150.]).unwrap());
        }
        let link = s.links.get_mut(&4).unwrap();
        link.bends = vec![[240., 260.]];
        link.style.label = "Internal".into();
        s.set_members(Members::from([1, 2]), 0.);
        s.group_selection(true).unwrap();
        let before = s.save();
        let grab = [150., 150.];
        for end in [grab, [180., 350.]] {
            assert!(s.select_at(grab, false));
            s.begin_copy(grab).unwrap();
            s.drag([190., 380.]).unwrap();
            assert_eq!(s.save(), before);
            s.drag(end).unwrap();
            assert_eq!(s.commit().unwrap(), end != grab);
        }
        assert_eq!(s.multi.ids, Members::from([6, 7]));
        assert!(s.is_grouped());
        let copied = s.save();
        let reopened = Session::open(Some(&copied)).unwrap();
        let links = reopened.board.editor.document().connectors();
        assert_eq!(links.len(), 3);
        assert_eq!((links[2].start.rect, links[2].end.rect), (6, 7));
        assert_eq!(reopened.links[&8].bends, vec![[270., 460.]]);
        assert_eq!(reopened.links[&4].bends, vec![[240., 260.]]);
        assert_eq!(reopened.links[&8].style.label, "Internal");
        assert_eq!(reopened.unit(6), Members::from([6, 7]));
        assert_eq!(reopened.unit(1), Members::from([1, 2]));
        s.history(false).unwrap();
        assert_eq!(s.save(), before);
    }

    #[test]
    fn partial_box_toggle_drag_and_cancel() {
        let mut s = board();
        let before = s.save();
        assert!(s.select_at([310., 90.], false));
        s.drag([190., 156.]).unwrap();
        assert_eq!(
            s.multi.marquee.as_ref().unwrap().hits,
            Members::from([1, 2])
        );
        assert!(!s.commit().unwrap());
        assert_eq!(s.multi.ids, Members::from([1, 2]));
        assert!(!s.select_at([150., 150.], true));
        assert_eq!(s.selected, Some(2));
        assert!(!s.select_at([150., 150.], true));
        assert!(s.select_at([650., 50.], true));
        s.drag([545., 146.]).unwrap();
        s.commit().unwrap();
        assert_eq!(s.multi.ids.len(), 3);
        s.select_at([550., 150.], true);
        assert!(s.select_at([350., 150.], false));
        s.drag([411., 220.]).unwrap();
        assert_eq!(s.multi.preview[&1].rect.x0, 161.);
        assert_eq!(s.save(), before);
        s.cancel();
        assert_eq!(s.multi.ids, Members::from([1, 2]));
        assert!(s.select_at([150., 150.], false));
        s.drag([211., 220.]).unwrap();
        assert!(s.commit().unwrap());
        assert_eq!(
            s.board.editor.document().rectangle(2).unwrap().origin,
            [361., 170.]
        );
        assert_eq!(
            s.board.editor.document().rectangle(3).unwrap().origin,
            [500., 100.]
        );
        s.history(false).unwrap();
        assert_eq!(s.save(), before);
    }

    #[test]
    fn marquee_tests_contours_and_open_strokes_at_zoom() {
        let mut s = board();
        s.place(Tool::Pen, [100., 400.]);
        s.drag([400., 400.]).unwrap();
        s.commit().unwrap();
        s.zoom([0., 0.], 2.);
        for (a, b, hit) in [
            ([580., 180.], [608., 208.], None),
            ([990., 180.], [1020., 222.], None),
            ([670., 180.], [690., 205.], Some(2)),
            ([485., 740.], [497., 850.], Some(4)),
        ] {
            assert!(s.select_at(a, false));
            s.drag(b).unwrap();
            s.commit().unwrap();
            assert_eq!(s.selected, hit);
        }
        s.select_at([10., 10.], false);
        s.drag([1500., 1000.]).unwrap();
        s.cancel();
        assert_eq!(s.selected, Some(4));
    }

    #[test]
    fn rotated_diamond_and_line_use_their_extrema_in_group_axes() {
        let mut s = Session::open(None).unwrap();
        s.place(Tool::Diamond, [100., 100.]);
        s.drag([300., 400.]).unwrap();
        s.commit().unwrap();
        s.angles.insert(1, PI / 6.);
        s.place(Tool::Pen, [425., 460.]);
        s.drag([590., 160.]).unwrap();
        assert!(s.draft.as_mut().unwrap().recognize(1.));
        s.commit().unwrap();
        let original = s.save();
        s.select_at([200., 250.], true);
        let start = s.visible_frame().unwrap();
        let c = (PI / 6.).cos();
        let expected = Rect::new(200. - 100. * c, 250. - 150. * c, 591.5, 461.5);
        let close = |a: Rect, b: Rect| {
            // Commit rounds object origins and dimensions to a 1/1024 unit grid.
            for (x, y) in [(a.x0, b.x0), (a.x1, b.x1), (a.y0, b.y0), (a.y1, b.y1)] {
                assert!((x - y).abs() < 2. / 1024., "{a:?} vs {b:?}");
            }
        };
        close(start.rect, expected);
        assert_eq!(s.cursor([expected.x0, expected.y0]), 2);
        assert_eq!(s.save(), original);
        s.group_selection(true).unwrap();
        let center = start.rect.center();
        let corner = start.rect.origin() - Vec2::new(10., 10.);
        let next = Affine::rotate_about(0.74, center) * corner;
        assert!(s.begin_transform([corner.x, corner.y]));
        s.update_transform([next.x, next.y], false, false).unwrap();
        s.commit().unwrap();
        let rotated = s.visible_frame().unwrap();
        close(rotated.rect, expected);
        assert!((rotated.angle - 0.74).abs() < 1e-6);
        let mut opened = Session::open(Some(&s.save())).unwrap();
        let hit = rotated.rotation() * P::new(200., 250.);
        opened.select_at([hit.x, hit.y], false);
        opened.commit().unwrap();
        close(opened.visible_frame().unwrap().rect, expected);
        let p = rotated.rotation() * P::new(expected.x1, center.y);
        assert!(opened.begin_transform([p.x, p.y]));
        opened
            .update_transform([p.x + 70., p.y + 60.], false, false)
            .unwrap();
        let live = opened.visible_frame().unwrap();
        opened.commit().unwrap();
        close(live.rect, opened.visible_frame().unwrap().rect);
    }

    #[test]
    fn curve_extrema_and_open_ink_include_only_the_painted_extent() {
        let mut s = Session::open(None).unwrap();
        s.place(Tool::Ellipse, [100., 100.]);
        s.drag([300., 200.]).unwrap();
        s.commit().unwrap();
        s.angles.insert(1, PI / 4.);
        let bounds = |s: &Session, id| {
            s.outline_bounds(
                s.board.editor.document().rectangle(id).unwrap(),
                Affine::IDENTITY,
            )
        };
        let extent = 100_f64.hypot(50.) / 2_f64.sqrt();
        let ellipse = bounds(&s, 1);
        assert!((ellipse.x0 - (200. - extent)).abs() < 0.1);
        assert!((ellipse.y1 - (150. + extent)).abs() < 0.1);
        s.place(Tool::Arrow, [100., 300.]);
        s.drag([300., 300.]).unwrap();
        s.commit().unwrap();
        let arrow = bounds(&s, 2);
        assert!(arrow.y0 < 293. && arrow.y1 > 307.);
        s.place(Tool::Pen, [40., 410.]);
        s.drag([80., 410.]).unwrap();
        s.commit().unwrap();
        assert_eq!(bounds(&s, 3), Rect::new(38.5, 408.5, 81.5, 411.5));
        s.place(Tool::Pen, [90., 410.]);
        s.commit().unwrap();
        assert_eq!(bounds(&s, 4), Rect::new(88.5, 408.5, 91.5, 411.5));
    }

    #[test]
    fn zoom_keeps_thick_ink_pickable_and_the_selection_snug() {
        let mut s = Session::open(None).unwrap();
        s.format(
            Some(Tool::Pen),
            Style {
                width: 23,
                ..Style::for_tool(Tool::Pen)
            },
        )
        .unwrap();
        for y in [200., 400.] {
            s.place(Tool::Pen, [100., y]);
            s.drag([500., y]).unwrap();
            s.commit().unwrap();
        }
        let saved = s.save();
        s.select_at([300., 200.], true);
        for z in [0.18, 0.5, 1., 2., 4.] {
            s.zoom([300., 200.], z / s.camera.scale);
            let frame = s.visible_frame().unwrap().screen(s.camera).rect;
            assert!((frame.y0 - 188.5).abs() < 1e-6);
            assert_eq!(s.cursor([300., 188.5]), 3);
            assert!(s.hit(s.world([300., 189.])).is_some());
            assert!(s.hit(s.world([300., 187.])).is_none());
            let r = s.board.editor.document().rectangle(1).unwrap();
            let [x, y] = s.world([300., 189.]);
            assert!(s.touches(r, Rect::new(x - 1., y - 1., x + 1., y + 1.)));
            assert_eq!(s.save(), saved);
        }
        s.fit();
        let first = s.camera;
        s.fit();
        assert_eq!(s.camera.origin, first.origin);
        assert_eq!(s.camera.scale, first.scale);
    }

    #[test]
    fn grouped_transforms_links_reopen_delete_and_ungroup() {
        let mut s = board();
        s.selected = Some(1);
        s.arm(false);
        assert!(s.connect([300., 150.]).unwrap());
        let id = s.selected.unwrap();
        let d = s.links.get_mut(&id).unwrap();
        d.bends = vec![[245., 260.]];
        d.corners = vec![[245., 150.], [245., 260.], [285., 260.], [285., 150.]];
        s.select_at([80., 65.], false);
        s.drag([420., 210.]).unwrap();
        s.commit().unwrap();
        let original = s.save();
        assert!(s.group_selection(true).unwrap());
        let grouped = s.save();
        s.arm(false);
        assert!(!s.connect([150., 150.]).unwrap());
        s.cancel();
        assert!(s.is_grouped());
        s.clear_selection();
        s.select_at([150., 150.], false);
        s.commit().unwrap();
        assert!(s.is_grouped());
        assert!(s.begin_transform([400., 200.]));
        s.update_transform([475., 225.], true, true).unwrap();
        s.commit().unwrap();
        assert_eq!(
            s.board.editor.document().rectangle(1).unwrap().size,
            [150., 150.]
        );
        assert_eq!(s.multi.frame.unwrap().rect.center(), P::new(250., 150.));
        assert!(s.begin_transform([485., 65.]));
        s.update_transform([335., 385.], true, false).unwrap();
        assert!(s.commit().unwrap());
        assert!((s.angles[&1] - PI / 2.).abs() < 1e-8);
        assert!(s.links[&id].valid());
        let saved = s.save();
        let mut opened = Session::open(Some(&saved)).unwrap();
        assert!(opened.select_at([250., 300.], false));
        opened.commit().unwrap();
        assert!(opened.is_grouped());
        assert!(opened.delete().unwrap());
        assert_eq!(opened.board.editor.document().rectangles().len(), 1);
        assert!(opened.board.editor.document().connectors().is_empty());
        opened.history(false).unwrap();
        assert_eq!(opened.save(), saved);
        assert!(s.group_selection(false).unwrap());
        s.clear_selection();
        s.select_at([250., 300.], false);
        s.commit().unwrap();
        assert_eq!(s.selected, Some(2));
        s.history(false).unwrap();
        s.history(false).unwrap();
        s.history(false).unwrap();
        assert_eq!(s.save(), grouped);
        s.history(false).unwrap();
        assert_eq!(s.save(), original);
    }

    #[test]
    fn mixed_rotation_resize_and_invalid_groups() {
        let mut s = board();
        s.place(Tool::Pen, [100., 350.]);
        s.drag([220., 310.]).unwrap();
        s.commit().unwrap();
        s.place(Tool::Note, [250., 320.]);
        s.commit().unwrap();
        s.media_change(
            0,
            Media {
                kind: MediaKind::Spotify,
                source: "https://open.spotify.com/track/test".into(),
                name: "music".into(),
                width: 121,
                height: 88,
                crop: [0., 0., 1., 1.],
                turns: 0,
                flipped: false,
            },
        )
        .unwrap();
        s.select_at([40., 40.], false);
        s.drag([900., 720.]).unwrap();
        s.commit().unwrap();
        assert_eq!(s.multi.ids.len(), 6);
        s.group_selection(true).unwrap();
        let from = s.multi.frame.unwrap();
        s.multi.moving = Some(from.rect.center());
        s.preview_selection(
            from,
            Pose {
                rect: Rect::from_center_size(from.rect.center(), (620., 428.)),
                angle: 0.7,
            },
        );
        s.commit().unwrap();
        assert_eq!(s.angles.len(), 6);
        let bytes = s.save();
        assert!(Session::open(Some(&bytes)).is_some());
        let mut page = s.page();
        page.groups.push(page.groups[0].clone());
        assert!(Page::load(&serde_json::to_vec(&page).unwrap()).is_none());
        page.groups.pop();
        page.groups[0].members.insert(99);
        assert!(Page::load(&serde_json::to_vec(&page).unwrap()).is_none());
    }
}
