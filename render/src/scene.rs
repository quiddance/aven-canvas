use crate::drawing::{
    Scene,
    kurbo::{Affine, BezPath, Circle, Rect, RoundedRect, Shape, Stroke},
    peniko::Color,
};
#[cfg(test)]
use crate::{HEIGHT, WIDTH};
use canvas_engine::{Command, Editor, Id, Point};
use rstar::{
    AABB, RTree,
    primitives::{GeomWithData, Rectangle},
};
use std::collections::HashMap;

type Entry = GeomWithData<Rectangle<Point>, Item>;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Item {
    Edge(usize),
    Card(usize),
}

#[derive(Clone, Copy)]
pub struct Camera {
    pub origin: Point,
    pub scale: f64,
}

impl Camera {
    fn viewport(self, size: [u16; 2], margin: f64) -> AABB<Point> {
        let [x, y] = self.origin;
        let pad = margin / self.scale;
        AABB::from_corners(
            [x - pad, y - pad],
            [
                x + f64::from(size[0]) / self.scale + pad,
                y + f64::from(size[1]) / self.scale + pad,
            ],
        )
    }

    pub(crate) fn screen(self, p: Point) -> Point {
        [
            (p[0] - self.origin[0]) * self.scale,
            (p[1] - self.origin[1]) * self.scale,
        ]
    }
}

/// Static geometry stays indexed for the duration of a gesture. Only the
/// moving card and its incident links can cross the original query boundary.
pub struct Board {
    pub(crate) editor: Editor,
    tree: RTree<Entry>,
    incident: HashMap<Id, Vec<Item>>,
    visible: Vec<Item>,
    art: Vec<Vec<(Color, BezPath)>>,
}

#[derive(Default)]
pub(crate) struct PaintOptions {
    pub selection: Option<Id>,
    pub preview_size: Option<(Id, Point)>,
    // Rotated or resized geometry can cross the viewport outside its indexed box.
    pub extra: Vec<Id>,
    pub margin: f64,
}

impl Board {
    pub fn new(editor: Editor) -> Self {
        let mut entries = Vec::new();
        let mut incident = HashMap::<Id, Vec<Item>>::new();
        for (i, r) in editor.document().rectangles().iter().enumerate() {
            entries.push(Self::entry(&editor, Item::Card(i)));
            incident.insert(r.id, vec![Item::Card(i)]);
        }
        for (i, c) in editor.document().connectors().iter().enumerate() {
            entries.push(Self::entry(&editor, Item::Edge(i)));
            for id in [c.start.rect, c.end.rect] {
                incident.get_mut(&id).unwrap().push(Item::Edge(i));
            }
        }
        Self {
            editor,
            tree: RTree::bulk_load(entries),
            incident,
            visible: vec![],
            art: (0..6).map(postcard).collect(),
        }
    }

    /// Host players sit above the GPU surface. Let the normal scene paint a
    /// poster whenever a later object overlaps, including uncommitted moves.
    #[cfg(feature = "folio")]
    pub(crate) fn uncovered(
        &self,
        id: Id,
        card: Rect,
        transformed: impl Iterator<Item = (Id, Rect)>,
    ) -> Option<()> {
        self.uncovered_except(id, card, transformed, |_| false)
    }

    // A preview can move several objects without changing the index. Their
    // current bounds are supplied above the index by the transformed iterator.
    #[cfg(feature = "folio")]
    pub(crate) fn uncovered_except(
        &self,
        id: Id,
        card: Rect,
        transformed: impl Iterator<Item = (Id, Rect)>,
        displaced: impl Fn(Id) -> bool,
    ) -> Option<()> {
        let Item::Card(index) = *self.incident.get(&id)?.first()? else {
            return None;
        };
        let rects = self.editor.document().rectangles();
        let moving = self.editor.preview();
        let origin = |i: usize| {
            let r = rects[i];
            moving
                .filter(|p| p.id == r.id)
                .map_or(r.origin, |p| p.origin)
        };
        let start = [card.x0, card.y0];
        let end = [card.x1, card.y1];
        let covered = |item| {
            let Item::Card(i) = item else { return false };
            if i <= index || displaced(rects[i].id) {
                return false;
            }
            let other = origin(i);
            (0..2).all(|k| other[k] < end[k] && other[k] + rects[i].size[k] > start[k])
        };
        for (other, bounds) in transformed {
            if let Some(Item::Card(i)) = self.incident.get(&other).and_then(|items| items.first())
                && *i > index
                && card.overlaps(bounds)
            {
                return None;
            }
        }
        let area = AABB::from_corners(start, end);
        if self
            .tree
            .locate_in_envelope_intersecting(&area)
            .any(|e| covered(e.data))
            || moving.is_some_and(|p| covered(self.incident[&p.id][0]))
        {
            return None;
        }
        Some(())
    }

    pub fn begin(&mut self, p: Point) -> Result<(), canvas_engine::Error> {
        self.editor.apply(Command::Begin(p))
    }

    pub fn drag(&mut self, p: Point) -> Result<(), canvas_engine::Error> {
        self.editor.apply(Command::Move(p))
    }

    pub fn finish(&mut self, commit: bool) -> Result<(), canvas_engine::Error> {
        let id = self
            .editor
            .preview()
            .ok_or(canvas_engine::Error::NoDrag)?
            .id;
        if !commit {
            return self.editor.apply(Command::Cancel);
        }
        let affected = &self.incident[&id];
        let previous: Vec<_> = affected
            .iter()
            .map(|item| Self::entry(&self.editor, *item))
            .collect();
        self.editor.apply(Command::Commit)?;
        for old in previous {
            self.tree.remove(&old).expect("indexed object");
            self.tree.insert(Self::entry(&self.editor, old.data));
        }
        Ok(())
    }

    fn entry(editor: &Editor, item: Item) -> Entry {
        let (start, end) = match item {
            Item::Card(i) => {
                let rect = editor.document().rectangles()[i];
                (
                    rect.origin,
                    std::array::from_fn(|j| rect.origin[j] + rect.size[j]),
                )
            }
            Item::Edge(i) => {
                let s = editor.document().segment(i).unwrap();
                (s.start, s.end)
            }
        };
        Entry::new(Rectangle::from_corners(start, end), item)
    }

    #[cfg(test)]
    fn query(&mut self, camera: Camera) {
        self.query_size(camera, [WIDTH, HEIGHT], &[], 5.);
    }

    fn query_size(&mut self, camera: Camera, size: [u16; 2], extra: &[Id], margin: f64) {
        self.visible.clear();
        self.visible.extend(
            self.tree
                .locate_in_envelope_intersecting(&camera.viewport(size, margin))
                .map(|e| e.data),
        );
        if let Some(p) = self.editor.preview() {
            self.visible.extend_from_slice(&self.incident[&p.id]);
        }
        self.visible
            .extend(extra.iter().map(|id| self.incident[id][0]));
        // Spatial index traversal does not define paint order.
        self.visible.sort_unstable();
        self.visible.dedup();
    }

    pub fn paint(&mut self, scene: &mut Scene, camera: Camera) -> [usize; 2] {
        self.paint_with(
            scene,
            camera,
            PaintOptions {
                selection: self.editor.preview().map(|p| p.id),
                ..Default::default()
            },
            Self::paint_segments,
            |_, _, _| false,
        )
    }

    fn paint_segments(&self, scene: &mut Scene, camera: Camera) -> usize {
        let mut count = 0;
        let mut edges = BezPath::new();
        for &item in &self.visible {
            let Item::Edge(i) = item else { break };
            let s = self.editor.segment(i).unwrap();
            let [x, y] = camera.screen(s.start);
            let [a, b] = camera.screen(s.end);
            edges.move_to((x, y));
            edges.line_to((a, b));
            count += 1;
        }
        scene.set_paint(rgb(0x948b7b));
        scene.set_stroke(Stroke::new(1.3));
        scene.stroke_path(&edges);
        count
    }

    pub(crate) fn paint_with(
        &mut self,
        scene: &mut Scene,
        camera: Camera,
        options: PaintOptions,
        background: impl FnOnce(&Self, &mut Scene, Camera) -> usize,
        mut paint_note: impl FnMut(&mut Scene, Id, Rect) -> bool,
    ) -> [usize; 2] {
        scene.reset();
        scene.reset_transform();
        scene.set_paint(rgb(0xf5f2ea));
        scene.fill_rect(&Rect::new(
            0.,
            0.,
            scene.width().into(),
            scene.height().into(),
        ));
        let PaintOptions {
            selection,
            preview_size,
            extra,
            margin,
        } = options;
        self.query_size(
            camera,
            [scene.width(), scene.height()],
            &extra,
            margin.max(5.),
        );
        let mut counts = [0, background(self, scene, camera)];
        let mut selected = None;
        for &item in &self.visible {
            let Item::Card(i) = item else { continue };
            let r = self.editor.document().rectangles()[i];
            let active = self.editor.preview().filter(|p| p.id == r.id);
            let [x, y] = camera.screen(active.map_or(r.origin, |p| p.origin));
            let size = preview_size
                .filter(|(id, _)| *id == r.id)
                .map_or(r.size, |(_, size)| size);
            let [w, h] = size.map(|v| v * camera.scale);
            let bounds = Rect::new(x, y, x + w, y + h);
            let key = r.id as usize;
            let card = &self.art[(key + key / 7 + key / 31) % self.art.len()];
            if selection == Some(r.id) {
                selected = Some(bounds);
            }
            counts[0] += 1;
            if paint_note(scene, r.id, bounds) {
                continue;
            }
            if w < 14. || h < 14. {
                // The overview retains one footprint and its palette per card.
                scene.set_paint(card[1].0);
                scene.fill_rect(&bounds);
            } else {
                scene.set_transform(
                    Affine::translate((x, y)) * Affine::scale_non_uniform(w / 60., h / 56.),
                );
                for (color, path) in card {
                    scene.set_paint(*color);
                    scene.fill_path(path);
                }
                scene.reset_transform();
            }
        }
        if let Some(bounds) = selected {
            scene.set_paint(rgb(0x314bcc));
            scene.set_stroke(Stroke::new(2.));
            scene.stroke_rect(&bounds.inflate(3., 3.));
            for x in [bounds.x0 - 3., bounds.x1 + 3.] {
                for y in [bounds.y0 - 3., bounds.y1 + 3.] {
                    scene.fill_rect(&Rect::new(x - 3., y - 3., x + 3., y + 3.));
                }
            }
        }
        counts
    }
}

fn rgb(c: u32) -> Color {
    Color::from_rgb8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

// Synthetic vector artwork. Paths are built once and reused at every scale.
fn postcard(n: usize) -> Vec<(Color, BezPath)> {
    let [sky, sun, far, near] = [
        [0xf8be83, 0xfff6ce, 0xcf6545, 0x7f3743],
        [0x9ccfd3, 0xfff0bd, 0x468b91, 0x164251],
        [0xf5abb1, 0xffda76, 0xb45778, 0x552e56],
        [0xb3c59e, 0xfef8da, 0x64806d, 0x234f45],
        [0x8998cf, 0xffde98, 0x4e5c99, 0x27285a],
        [0xeccc87, 0xfeedd0, 0xda8e48, 0x9a4f32],
    ][n];
    let mut paths = vec![
        (
            rgb(0xffffff),
            RoundedRect::new(0., 0., 60., 56., 3.).to_path(0.06),
        ),
        (
            rgb(sky),
            RoundedRect::new(3., 3., 57., 53., 1.8).to_path(0.06),
        ),
        (
            rgb(sun),
            Circle::new((if n.is_multiple_of(2) { 40. } else { 20. }, 17.), 8.).to_path(0.06),
        ),
    ];
    for (layer, color) in [far, near].into_iter().enumerate() {
        let y = 29. + layer as f64 * 10.;
        let mut path = BezPath::new();
        path.move_to((3., y));
        if n.is_multiple_of(3) {
            path.line_to((19., y - 12.));
            path.line_to((35., y + 1.));
            path.line_to((47., y - 7.));
            path.line_to((57., y - 1.));
        } else {
            let d = if (n + layer).is_multiple_of(2) {
                16.
            } else {
                -16.
            };
            path.curve_to((20., y + d), (34., y - d), (57., y - 3.));
        }
        path.line_to((57., 52.));
        path.line_to((3., 52.));
        path.close_path();
        paths.push((rgb(color), path));
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use canvas_engine::{Connector, Port, Rectangle, Side};

    #[test]
    fn culling_respects_paint_order_and_dragged_edges() {
        let mut editor = Editor::default();
        for (id, x) in [(7, 0.), (8, 500.), (1, 2000.), (2, 2200.)] {
            editor
                .apply(Command::Rectangle(Rectangle {
                    id,
                    origin: [x, 0.],
                    size: [60., 56.],
                }))
                .unwrap();
        }
        editor
            .apply(Command::Connect(Connector {
                id: 40,
                start: Port {
                    rect: 1,
                    side: Side::Right,
                },
                end: Port {
                    rect: 2,
                    side: Side::Left,
                },
            }))
            .unwrap();
        let mut board = Board::new(editor);
        let camera = Camera {
            origin: [0., 0.],
            scale: 1.,
        };
        board.query(camera);
        assert_eq!(board.visible, [Item::Card(0), Item::Card(1)]);
        board.begin([2000., 0.]).unwrap();
        board.drag([100., 100.]).unwrap();
        board.query(camera);
        assert_eq!(
            board.visible,
            [Item::Edge(0), Item::Card(0), Item::Card(1), Item::Card(2)]
        );
        assert_eq!(board.editor.segment(0).unwrap().start, [160., 128.]);
        board.query(Camera {
            origin: [1900., 0.],
            scale: 1.,
        });
        assert_eq!(board.visible, [Item::Edge(0), Item::Card(2), Item::Card(3)]);
        board.finish(true).unwrap();
        board.query(camera);
        assert_eq!(
            board.visible,
            [Item::Edge(0), Item::Card(0), Item::Card(1), Item::Card(2)]
        );
        board.begin([100., 100.]).unwrap();
        board.drag([2030., 0.]).unwrap();
        board.finish(false).unwrap();
        board.query(camera);
        assert_eq!(board.visible.len(), 4);
        board.begin([100., 100.]).unwrap();
        board.drag([2000., 0.]).unwrap();
        board.finish(true).unwrap();
        board.query(camera);
        assert_eq!(board.visible, [Item::Card(0), Item::Card(1)]);
    }
}
