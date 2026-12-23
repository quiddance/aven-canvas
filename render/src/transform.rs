//! A shape's rectangle is stored before rotation. Handle deltas are resolved
//! in its local axes and always start from the pointer-down snapshot.
use super::*;
use crate::drawing::{
    Scene,
    kurbo::{Affine, Point as P, Rect, Shape, Stroke, Vec2},
    peniko::Color,
};
use std::f64::consts::{PI, TAU};

const MIN_SIZE: f64 = 12.;
const DIRECTIONS: [(i8, i8); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pose {
    pub rect: Rect,
    pub angle: f64,
}

impl Pose {
    pub fn rotation(self) -> Affine {
        Affine::rotate_about(self.angle, self.rect.center())
    }
    pub fn bounds(self) -> Rect {
        if self.angle == 0. {
            return self.rect;
        }
        self.rotation().transform_rect_bbox(self.rect)
    }

    pub fn local(self, p: Point) -> Point {
        if self.angle == 0. {
            return [p[0] - self.rect.x0, p[1] - self.rect.y0];
        }
        let v = self.rotation().inverse() * P::new(p[0], p[1]) - self.rect.origin();
        [v.x, v.y]
    }

    pub fn screen(self, camera: Camera) -> Self {
        let r = self.rect;
        let [x, y] = camera.screen([r.x0, r.y0]);
        Self {
            rect: Rect::new(
                x,
                y,
                x + r.width() * camera.scale,
                y + r.height() * camera.scale,
            ),
            ..self
        }
    }

    // Keep a movable center and separate handles even at overview zoom.
    pub(crate) fn control_frame(self, pixel: f64) -> Rect {
        let r = self.rect;
        Rect::from_center_size(
            r.center(),
            (r.width().max(24. * pixel), r.height().max(24. * pixel)),
        )
    }

    pub(super) fn handles(self, pixel: f64) -> impl Iterator<Item = (Vec2, P)> {
        let r = self.control_frame(pixel);
        let rot = self.rotation();
        DIRECTIONS.into_iter().map(move |(i, j)| {
            let dir = Vec2::new(i.into(), j.into());
            let p = r.center() + Vec2::new(dir.x * r.width() / 2., dir.y * r.height() / 2.);
            (dir, rot * p)
        })
    }

    fn pick(self, p: P, pixel: f64) -> Option<Handle> {
        // The eight squares take priority. Only the space outside the frame
        // near a corner rotates, keeping the interior available for moving.
        let nearest = |corners: bool| {
            self.handles(pixel)
                .filter(|(dir, _)| !corners || (dir.x != 0. && dir.y != 0.))
                .map(|(dir, q)| (dir, p.distance(q) / pixel))
                .min_by(|a, b| a.1.total_cmp(&b.1))
        };
        if let Some((dir, d)) = nearest(false)
            && d <= 7.
        {
            return Some(Handle::Resize(dir));
        }
        if self
            .control_frame(pixel)
            .contains(self.rotation().inverse() * p)
        {
            return None;
        }
        let (dir, d) = nearest(true)?;
        (d <= 21.).then_some(Handle::Rotate(dir))
    }

    fn endpoints(self) -> [P; 2] {
        let delta = Vec2::from_angle(self.angle) * (self.rect.width() * 0.5);
        [self.rect.center() - delta, self.rect.center() + delta]
    }

    pub fn paint_controls(self, scene: &mut Scene, pixel: f64) {
        let blue = Color::from_rgb8(50, 88, 215);
        let white = Color::from_rgb8(255, 255, 255);
        let frame = self.rotation() * self.control_frame(pixel).to_path(0.1);
        scene.set_paint(blue);
        scene.set_stroke(Stroke::new(1.2 * pixel));
        scene.stroke_path(&frame);
        for (_, p) in self.handles(pixel) {
            let path = Affine::rotate_about(self.angle, p)
                * Rect::from_center_size(p, (7. * pixel, 7. * pixel)).to_path(0.1);
            scene.set_paint(white);
            scene.fill_path(&path);
            scene.set_paint(blue);
            scene.set_stroke(Stroke::new(1.4 * pixel));
            scene.stroke_path(&path);
        }
    }
}

#[derive(Clone, Copy)]
enum Handle {
    Endpoint {
        ends: [P; 2],
        index: usize,
        line: bool,
    },
    Resize(Vec2),
    Rotate(Vec2),
}

#[derive(Clone, Copy)]
pub struct Drag {
    pub id: Id,
    pub(super) initial: Pose,
    pub current: Pose,
    down: P,
    handle: Handle,
}

impl Drag {
    fn update(&mut self, p: P, shift: bool, centered: bool, media: bool) {
        let pose = self.initial;
        let r = pose.rect;
        let c = r.center();
        if p == self.down {
            self.current = pose;
            return;
        }
        self.current = match self.handle {
            Handle::Endpoint { ends, index, line } => {
                // Scale and rotate the original samples as one gesture. Freehand
                // endpoints can be anywhere inside the stored local rectangle.
                let fixed = if centered {
                    ends[0].midpoint(ends[1])
                } else {
                    ends[1 - index]
                };
                let base = ends[index] - fixed;
                let vector = base + (p - self.down);
                if vector.hypot() < 1e-6 {
                    return;
                }
                let mut heading = vector.angle();
                if shift {
                    let step = PI / 12.;
                    heading = (heading / step).round() * step;
                }
                let turn = heading - base.angle();
                let minimum = if centered { MIN_SIZE / 2. } else { MIN_SIZE };
                let ratio = vector.hypot().max(minimum.min(base.hypot())) / base.hypot();
                let center = Affine::rotate_about(turn, fixed) * (fixed + (c - fixed) * ratio);
                let height = if line { r.height() } else { r.height() * ratio };
                Pose {
                    rect: Rect::from_center_size(center, (r.width() * ratio, height)),
                    angle: (pose.angle + turn + PI).rem_euclid(TAU) - PI,
                }
            }
            Handle::Rotate(_) => {
                if p.distance(c) < 1e-6 {
                    return;
                }
                let mut angle = pose.angle + (p - c).angle() - (self.down - c).angle();
                if shift {
                    let step = PI / 12.;
                    angle = (angle / step).round() * step;
                }
                angle = (angle + PI).rem_euclid(TAU) - PI;
                if angle.abs() < 1e-12 {
                    angle = 0.;
                }
                Pose { angle, ..pose }
            }
            Handle::Resize(dir) => {
                let local = pose.rotation().inverse();
                let delta = (local * p - local * self.down) * if centered { 2. } else { 1. };
                // Media dimensions are whole document points, shared with the
                // host. Quantize before computing the offset to keep the pivot fixed.
                let w = if media { r.width().round() } else { r.width() };
                let h = if media {
                    r.height().round()
                } else {
                    r.height()
                };
                // Existing thumbnails may be smaller than the normal minimum.
                // Moving one side must not change the other dimension.
                let min_w = if media { w.min(MIN_SIZE) } else { MIN_SIZE };
                let min_h = if media { h.min(MIN_SIZE) } else { MIN_SIZE };
                let mut dw = dir.x * delta.x;
                let mut dh = dir.y * delta.y;
                if shift {
                    // Project onto the original diagonal. A side drag scales the
                    // other dimension about its midpoint.
                    let scale = if dir.x == 0. {
                        dh / h
                    } else if dir.y == 0. {
                        dw / w
                    } else {
                        (dw * w + dh * h) / (w * w + h * h)
                    };
                    let mut scale = scale.max((min_w / w).max(min_h / h) - 1.);
                    if media {
                        scale = scale.min(8192. / w.max(h) - 1.);
                    }
                    dw = w * scale;
                    dh = h * scale;
                } else {
                    dw = dw.max(min_w - w);
                    dh = dh.max(min_h - h);
                }
                if media {
                    dw = (w + dw).round().clamp(1., 8192.) - w;
                    dh = (h + dh).round().clamp(1., 8192.) - h;
                }
                let offset = if centered {
                    Vec2::ZERO
                } else {
                    Vec2::new(dir.x * dw, dir.y * dh) * 0.5
                };
                let center = pose.rotation() * (c + offset);
                Pose {
                    rect: Rect::from_center_size(center, (w + dw, h + dh)),
                    ..pose
                }
            }
        };
    }
}

impl Session {
    pub fn pose(&self, r: Rectangle) -> Pose {
        if let Some(pose) = self.multi.preview.get(&r.id) {
            return *pose;
        }
        if let Some(d) = self
            .transform
            .filter(|d| d.id == r.id && self.multi.ids.is_empty())
        {
            return d.current;
        }
        let [x, y] = self
            .board
            .editor
            .preview()
            .filter(|p| p.id == r.id)
            .map_or(r.origin, |p| p.origin);
        Pose {
            rect: Rect::new(x, y, x + r.size[0], y + r.size[1]),
            angle: self.angles.get(&r.id).copied().unwrap_or(0.),
        }
    }

    pub fn transformed_bounds(&self) -> impl Iterator<Item = (Id, Rect)> + '_ {
        self.angles
            .keys()
            .copied()
            .chain(
                self.transform
                    .filter(|d| self.multi.ids.is_empty() && !self.angles.contains_key(&d.id))
                    .map(|d| d.id),
            )
            .chain(
                self.multi
                    .preview
                    .keys()
                    .copied()
                    .filter(|id| !self.angles.contains_key(id)),
            )
            .filter_map(|id| {
                let r = self.board.editor.document().rectangle(id)?;
                Some((id, self.pose(r).bounds()))
            })
    }

    // Reconstruct an exact integer size even if subtracting a fractional
    // origin from the opposite corner introduced a floating point residue.
    pub(super) fn frame_size(&self, id: Id, rect: Rect) -> Point {
        let size = [rect.width(), rect.height()];
        if self.media.contains_key(&id) {
            size.map(|n| n.round().clamp(1., 8192.))
        } else {
            size
        }
    }

    pub fn selected_shape(&self) -> Option<(Id, Pose)> {
        let id = self.selected?;
        if self.interaction.armed || !(self.media.contains_key(&id) || self.kind(id).is_some()) {
            return None;
        }
        let mut pose = self.pose(self.board.editor.document().rectangle(id)?);
        // A live font-size preview can expand a note before the edit commits.
        if let Some([w, h]) = self
            .style_preview
            .as_ref()
            .filter(|p| p.id == id)
            .and_then(|p| p.bounds)
        {
            pose.rect.x1 = pose.rect.x0 + w;
            pose.rect.y1 = pose.rect.y0 + h;
        }
        Some((id, pose))
    }

    pub fn stroke_ends(&self, id: Id, pose: Pose) -> Option<[P; 2]> {
        let mark = self
            .multi
            .strokes
            .get(&id)
            .or_else(|| self.marks.get(&id))?;
        let points: &[Point] = match mark {
            Mark::Line => return Some(pose.endpoints()),
            Mark::Arrow(ends) => ends,
            Mark::Pen(points) => points,
            _ => return None,
        };
        let local = |p: &Point| pose.rect.origin() + Vec2::new(p[0], p[1]);
        let start = local(points.first()?);
        let mut end = local(points.last()?);
        // A loop's last sample can coincide with the first. Give it a
        // second grip on the opposite arc, independent of the camera.
        if start.distance(end) < 0.1 * pose.rect.width().hypot(pose.rect.height()) {
            end = points.iter().map(local).max_by(|a, b| {
                start
                    .distance_squared(*a)
                    .total_cmp(&start.distance_squared(*b))
            })?;
        }
        Some([start, end].map(|p| pose.rotation() * p))
    }

    fn handle_at(&self, p: Point) -> Option<Drag> {
        let (id, initial) = if let Some(frame) = self.multi.frame {
            (*self.multi.ids.first()?, frame)
        } else {
            self.selected_shape()?
        };
        let [x, y] = self.world(p);
        let down = P::new(x, y);
        let handle = if self.multi.ids.is_empty()
            && let Some(ends) = self.stroke_ends(id, initial)
        {
            let [a, b] = ends.map(|p| p.distance(down) * self.camera.scale);
            if a.min(b) > 8. || ends[0].distance(ends[1]) < 1e-6 {
                return None;
            }
            Handle::Endpoint {
                ends,
                index: usize::from(b < a),
                line: matches!(self.marks.get(&id), Some(Mark::Line)),
            }
        } else {
            initial.pick(down, 1. / self.camera.scale)?
        };
        Some(Drag {
            id,
            initial,
            current: initial,
            down,
            handle,
        })
    }

    pub fn cursor(&self, p: Point) -> u32 {
        let Some(d) = self.transform.or_else(|| self.handle_at(p)) else {
            return 0;
        };
        let direction = |v: Vec2| ((v.angle() + d.current.angle) / (PI / 4.)).round() as i32;
        match d.handle {
            Handle::Endpoint { .. } => 13,
            Handle::Rotate(dir) => 5 + direction(dir).rem_euclid(8) as u32,
            Handle::Resize(dir) => 1 + direction(dir).rem_euclid(4) as u32,
        }
    }

    pub fn begin_transform(&mut self, p: Point) -> bool {
        let Some(d) = self.handle_at(p) else {
            return false;
        };
        self.cancel();
        self.typing = false;
        self.transform = Some(d);
        true
    }

    pub fn update_transform(&mut self, p: Point, shift: bool, centered: bool) -> Result<(), Error> {
        let [x, y] = self.world(p);
        let drag = self.transform.as_mut().ok_or(Error::NoDrag)?;
        let media = self.multi.ids.is_empty() && self.media.contains_key(&drag.id);
        drag.update(P::new(x, y), shift, centered, media);
        if !self.multi.ids.is_empty() {
            let drag = self.transform.unwrap();
            self.preview_selection(drag.initial, drag.current);
        } else if let Handle::Endpoint { line: false, .. } = drag.handle {
            let (id, pose) = (drag.id, drag.current);
            let r = self
                .board
                .editor
                .document()
                .rectangle(id)
                .ok_or(Error::Miss)?;
            self.multi.strokes.clear();
            if let Some(stroke) = self.resized_stroke(r, pose) {
                self.multi.strokes.insert(id, stroke);
            }
        }
        Ok(())
    }

    pub(super) fn commit_transform(&mut self, d: Drag) -> Result<bool, Error> {
        let stroke = self.multi.strokes.remove(&d.id);
        if d.initial == d.current {
            return Ok(false);
        }
        let before = self.page();
        let r = d.current.rect;
        if r != d.initial.rect {
            let size = self.frame_size(d.id, r);
            let next = before.drawing.reframed(Rectangle {
                id: d.id,
                origin: [r.x0, r.y0],
                size,
            })?;
            if let Some(stroke) = stroke {
                self.marks.insert(d.id, stroke);
            }
            if let Some(media) = self.media.get_mut(&d.id) {
                [media.width, media.height] = size.map(|n| n as u32);
            }
            self.board = Board::new(Editor::new(next));
        }
        if d.current.angle == 0. {
            self.angles.remove(&d.id);
        } else {
            self.angles.insert(d.id, d.current.angle);
        }
        Ok(self.record(before, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pencil_line_controls_preserve_ink_history_and_endpoints() {
        let mut s = Session::open(None).unwrap();
        let old = s.save();
        let ink = Style {
            color: 0xab4321,
            width: 7,
            opacity: 61,
            ..Style::for_tool(Tool::Pen)
        };
        s.format(Some(Tool::Pen), ink).unwrap();
        s.place(Tool::Pen, [100., 100.]);
        s.drag([150., 103.]).unwrap();
        s.drag([200., 100.]).unwrap();
        assert!(s.draft.as_mut().unwrap().recognize(1.));
        assert_eq!(s.save(), old);
        s.commit().unwrap();
        assert_eq!(s.style(1), Some(ink));
        assert!(matches!(s.marks[&1], Mark::Line));
        assert_eq!(s.cursor([100., 100.]), 13);
        assert_eq!(s.cursor([150., 100.]), 0);
        assert!(s.begin_transform([200., 100.]));
        s.update_transform([205., 201.], true, false).unwrap();
        let pose = s.selected_shape().unwrap().1;
        assert!((pose.angle - PI / 4.).abs() < 1e-8);
        assert!(pose.endpoints()[0].distance(P::new(100., 100.)) < 1e-6);
        s.commit().unwrap();
        let saved = s.save();
        let mut restored = Session::open(Some(&saved)).unwrap();
        assert!(restored.begin([150., 150.]));
        restored.cancel();
        assert!(restored.begin_transform([100., 100.]));
        let center = restored.selected_shape().unwrap().1.rect.center();
        restored.update_transform([130., 10.], false, true).unwrap();
        assert_eq!(restored.selected_shape().unwrap().1.rect.center(), center);
        restored.cancel();
        assert_eq!(restored.save(), saved);
        s.history(false).unwrap();
        s.history(false).unwrap();
        assert_eq!(old, s.save());
    }

    #[test]
    fn ink_grips_follow_samples_and_do_not_edit_until_release() {
        for tool in [Tool::Pen, Tool::Arrow] {
            let mut s = Session::open(None).unwrap();
            s.place(tool, [100., 100.]);
            if tool == Tool::Pen {
                s.drag([125., 150.]).unwrap();
            }
            s.drag([200., 100.]).unwrap();
            s.commit().unwrap();
            let before = s.save();
            let ends = |s: &Session| s.stroke_ends(1, s.selected_shape().unwrap().1).unwrap();
            assert_eq!(s.cursor([150., 150.]), 0);
            assert_eq!(s.cursor([200., 100.]), 13);
            assert!(s.begin_transform([200., 100.]));
            s.update_transform([100., 300.], false, false).unwrap();
            let [a, b] = ends(&s);
            assert!(a.distance(P::new(100., 100.)) < 1e-6);
            assert!(b.distance(P::new(100., 300.)) < 1e-6);
            assert_eq!(s.save(), before);
            s.cancel();
            assert_eq!(s.save(), before);
            assert!(s.multi.strokes.is_empty());
            assert!(s.begin_transform([200., 100.]));
            s.update_transform([100., 300.], true, false).unwrap();
            s.commit().unwrap();
            let saved = s.save();
            let mut restored = Session::open(Some(&saved)).unwrap();
            assert!(restored.begin([100., 300.]));
            restored.cancel();
            let [u, v] = ends(&restored);
            assert!(u.distance(a) < 0.002 && v.distance(b) < 0.002);
            if tool == Tool::Pen {
                assert!(restored.hit([0., 150.]).is_some());
            }
            assert!(restored.begin_transform([100., 100.]));
            restored.update_transform([0., 200.], true, true).unwrap();
            let [u, v] = ends(&restored);
            assert!(u.midpoint(v).distance(P::new(100., 200.)) < 0.002);
            s.history(false).unwrap();
            assert_eq!(s.save(), before);
        }
    }

    #[test]
    fn loops_and_dots_have_no_box_grips() {
        let mut s = Session::open(None).unwrap();
        s.place(Tool::Pen, [100., 100.]);
        s.drag([180., 190.]).unwrap();
        s.drag([100., 100.]).unwrap();
        s.commit().unwrap();
        assert_eq!(s.cursor([180., 190.]), 13);
        assert_eq!(s.cursor([100., 190.]), 0);
        s.place(Tool::Pen, [200., 200.]);
        s.commit().unwrap();
        assert_eq!(s.cursor([200., 200.]), 0);
    }

    fn fixture(tool: Tool) -> Session {
        let mut s = Session::open(None).unwrap();
        s.place(tool, [100., 100.]);
        s.drag([300., 200.]).unwrap();
        s.commit().unwrap();
        s.text("A label").unwrap();
        s
    }

    #[test]
    fn all_handles_keep_the_opposite_anchor_and_obey_live_modifiers() {
        for tool in [
            Tool::Rectangle,
            Tool::Ellipse,
            Tool::Diamond,
            Tool::Note,
            Tool::Text,
        ] {
            for (x, y) in DIRECTIONS {
                let mut s = fixture(tool);
                let old = s.save();
                let (i, j) = (f64::from(x), f64::from(y));
                let p = [200. + 100. * i, 150. + 50. * j];
                let q = [p[0] + 20. * i, p[1] + 10. * j];
                s.zoom(p, 2.);
                assert!(s.begin_transform(p));
                s.update_transform(q, false, false).unwrap();
                let r = s.selected_shape().unwrap().1.rect;
                assert_eq!(r.width(), 200. + 10. * i.abs());
                assert_eq!(r.height(), 100. + 5. * j.abs());
                assert_eq!(r.center(), P::new(200. + 5. * i, 150. + 2.5 * j));
                s.update_transform(q, true, true).unwrap();
                let r = s.selected_shape().unwrap().1.rect;
                assert_eq!(r, Rect::new(90., 95., 310., 205.));
                assert_eq!(s.save(), old);
                s.cancel();
                assert_eq!(s.save(), old);
                assert!(s.begin_transform(p));
                s.update_transform(q, true, false).unwrap();
                let r = s.selected_shape().unwrap().1.rect;
                assert_eq!(r.width(), 210.);
                assert_eq!(r.height(), 105.);
                assert_eq!(r.center(), P::new(200. + 5. * i, 150. + 2.5 * j));
                s.commit().unwrap();
                let saved = s.save();
                assert_eq!(Session::open(Some(&saved)).unwrap().save(), saved);
                s.history(false).unwrap();
                assert_eq!(s.save(), old);
                s.history(true).unwrap();
                assert_eq!(s.save(), saved);
            }
        }
    }

    #[test]
    fn rotation_is_only_outside_the_four_corners_at_any_zoom() {
        let mut s = fixture(Tool::Ellipse);
        for angle in [0., 0.46, PI / 2.] {
            s.angles.insert(1, angle);
            for zoom in [0.5, 1., 3.] {
                s.camera.scale = zoom;
                let pose = s.selected_shape().unwrap().1.screen(s.camera);
                for (dir, p) in pose.handles(1.) {
                    assert!((1..=4).contains(&s.cursor([p.x, p.y])));
                    let offset = Vec2::from_angle(dir.angle() + angle) * 14.;
                    let outside = p + offset;
                    let inside = p - offset;
                    let code = s.cursor([outside.x, outside.y]);
                    if dir.x * dir.y == 0. {
                        assert_eq!(code, 0);
                    } else {
                        assert!((5..=12).contains(&code));
                    }
                    assert_eq!(s.cursor([inside.x, inside.y]), 0);
                }
            }
        }
    }

    #[test]
    fn note_frame_tracks_font_previews_and_respects_a_constrained_resize() {
        let mut s = fixture(Tool::Note);
        s.preview_size(1, 96).unwrap();
        let expanded = s.selected_shape().unwrap().1.rect;
        assert!(expanded.height() > 100.);
        s.preview_size(1, 0).unwrap();
        assert_eq!(s.selected_shape().unwrap().1.rect.height(), 100.);
        assert!(s.begin_transform([300., 200.]));
        s.update_transform([122., 120.], false, false).unwrap();
        s.commit().unwrap();
        let mut s = Session::open(Some(&s.save())).unwrap();
        assert!(s.begin([111., 110.]));
        s.cancel();
        s.edit_text(true);
        let frame = s.text_frame().unwrap();
        assert_eq!(frame, [104., 104., 14., 12., 1.]);
        s.text("A label with more words").unwrap();
        s.preview_size(1, 48).unwrap();
        assert_eq!(s.text_frame().unwrap(), frame);
        s.preview_size(1, 0).unwrap();
        assert_eq!(s.notes[&1], "A label with more words");
        assert_eq!(
            s.selected_shape().unwrap().1.rect,
            Rect::new(100., 100., 122., 120.)
        );
    }

    #[test]
    fn tiny_shapes_can_still_move_and_keep_their_center() {
        let mut s = fixture(Tool::Diamond);
        assert!(s.begin_transform([300., 200.]));
        s.update_transform([100., 100.], false, true).unwrap();
        s.commit().unwrap();
        assert_eq!(
            s.selected_shape().unwrap().1.rect,
            Rect::new(194., 144., 206., 156.)
        );
        s.zoom([200., 150.], 0.1);
        assert_eq!(s.cursor([200., 150.]), 0);
        assert!(s.begin([200., 150.]));
        s.cancel();
        assert!(s.begin_transform([212., 150.]));
        s.update_transform([217., 150.], false, true).unwrap();
        assert_eq!(
            s.selected_shape().unwrap().1.rect,
            Rect::new(144., 144., 256., 156.)
        );
    }

    #[test]
    fn rotation_snaps_hits_and_resizes_in_local_axes() {
        let mut s = fixture(Tool::Rectangle);
        let old = s.save();
        assert!(s.begin_transform([310., 90.]));
        let p = Affine::rotate_about(0.62, (200., 150.)) * P::new(310., 90.);
        let q = [p.x, p.y];
        s.update_transform(q, false, false).unwrap();
        assert!((s.selected_shape().unwrap().1.angle - 0.62).abs() < 1e-9);
        s.update_transform(q, true, false).unwrap();
        assert!((s.selected_shape().unwrap().1.angle - PI / 6.).abs() < 1e-9);
        s.update_transform([260., 260.], true, false).unwrap();
        assert_eq!(s.save(), old);
        s.commit().unwrap();
        let saved = s.save();
        s.history(false).unwrap();
        assert_eq!(s.save(), old);
        let mut s = Session::open(Some(&saved)).unwrap();
        assert!(s.hit([110., 150.]).is_none());
        assert!(s.begin([200., 65.]));
        s.cancel();
        assert!(s.begin_transform([200., 250.]));
        s.update_transform([200., 280.], false, false).unwrap();
        s.commit().unwrap();
        let b = s.selected_shape().unwrap().1.bounds();
        assert!((b.y0 - 50.).abs() < 1e-8 && (b.y1 - 280.).abs() < 1e-8);
        assert_eq!(s.notes[&1], "A label");
        s.delete().unwrap();
        assert!(s.angles.is_empty());
        s.history(false).unwrap();
        assert_eq!(s.angles[&1], PI / 2.);
    }

    #[test]
    fn sockets_track_the_rotating_shape_during_preview_and_after_commit() {
        for tool in [Tool::Ellipse, Tool::Note] {
            let mut s = fixture(tool);
            s.place(Tool::Rectangle, [500., 100.]);
            s.commit().unwrap();
            s.arm(false);
            s.connect([300., 150.]).unwrap();
            let endpoint = |s: &Session| s.link_drawing(s.size).lines[0].route.ends()[1].0;
            assert!(endpoint(&s).distance(P::new(300., 150.)) < 0.01);
            s.selected = Some(1);
            assert!(s.begin_transform([310., 90.]));
            s.update_transform([260., 260.], true, false).unwrap();
            assert!(endpoint(&s).distance(P::new(200., 250.)) < 0.01);
            s.commit().unwrap();
            assert!(s.begin_transform([200., 250.]));
            s.update_transform([200., 280.], false, false).unwrap();
            assert!(endpoint(&s).distance(P::new(200., 280.)) < 0.01);
            s.commit().unwrap();
            assert!(
                endpoint(&Session::open(Some(&s.save())).unwrap()).distance(P::new(200., 280.))
                    < 0.01
            );
        }
    }
}
