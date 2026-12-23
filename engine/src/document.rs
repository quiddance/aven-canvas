use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub type Id = u32;
pub type Point = [f64; 2];

const VERSION: u32 = 1;
const LIMIT: f64 = 1_000_000_000.0;
const GRID: f64 = 1024.0;
const SNAP_DISTANCE: f64 = 4.0;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidCoordinate,
    InvalidSize,
    DuplicateId,
    InvalidConnector,
    InvalidDocument,
    UnsupportedVersion,
    DragInProgress,
    NoDrag,
    Miss,
    NoHistory,
}

// Use a binary grid so deltas and snap distances within the supported range
// are exactly representable. Round half steps away from zero on both targets.
fn scalar(value: f64) -> Result<f64, Error> {
    if !value.is_finite() || value.abs() > LIMIT {
        return Err(Error::InvalidCoordinate);
    }
    let rounded = (value * GRID).round() / GRID;
    Ok(if rounded == 0.0 { 0.0 } else { rounded })
}

pub(crate) fn point([x, y]: Point) -> Result<Point, Error> {
    Ok([scalar(x)?, scalar(y)?])
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rectangle {
    pub id: Id,
    pub origin: Point,
    pub size: Point,
}

impl Rectangle {
    /// Validate and round preview geometry to the same grid used on insertion.
    pub fn normalized(self) -> Result<Self, Error> {
        let origin = point(self.origin)?;
        let size = point(self.size)?;
        if size.iter().any(|&v| v <= 0.0) {
            return Err(Error::InvalidSize);
        }
        Ok(Self {
            origin,
            size,
            ..self
        })
    }

    fn contains(self, p: Point) -> bool {
        (0..2).all(|i| p[i] >= self.origin[i] && p[i] <= self.origin[i] + self.size[i])
    }

    fn anchor(self, side: Side) -> Point {
        let [x, y] = self.origin;
        let [w, h] = self.size;
        match side {
            Side::Left => [x, y + h / 2.0],
            Side::Right => [x + w, y + h / 2.0],
            Side::Top => [x + w / 2.0, y],
            Side::Bottom => [x + w / 2.0, y + h],
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Port {
    pub rect: Id,
    pub side: Side,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Connector {
    pub id: Id,
    pub start: Port,
    pub end: Port,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct Segment {
    pub id: Id,
    pub start: Point,
    pub end: Point,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct Preview {
    pub id: Id,
    pub origin: Point,
    pub snapped_to: [Option<Id>; 2],
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Object {
    Rectangle(usize),
    Connector,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Document {
    data: Stored,
    // Derived lookup only. Vector order defines paint order and serialized bytes.
    #[serde(skip)]
    index: HashMap<Id, Object>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    version: u32,
    rectangles: Vec<Rectangle>,
    connectors: Vec<Connector>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            data: Stored {
                version: VERSION,
                rectangles: vec![],
                connectors: vec![],
            },
            index: HashMap::new(),
        }
    }
}

impl<'de> Deserialize<'de> for Document {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::validated(Stored::deserialize(deserializer)?)
            .map_err(|err| serde::de::Error::custom(format!("{err:?}")))
    }
}

impl Document {
    /// Return a new document, dropping all links attached to the removed object.
    pub fn without(&self, id: Id) -> Result<Self, Error> {
        let mut data = self.data.clone();
        if let Some(index) = self.position(id) {
            data.rectangles.remove(index);
        } else if !matches!(self.index.get(&id), Some(Object::Connector)) {
            return Err(Error::Miss);
        }
        data.connectors
            .retain(|link| link.id != id && link.start.rect != id && link.end.rect != id);
        Self::validated(data)
    }

    pub fn without_many(&self, ids: &std::collections::BTreeSet<Id>) -> Result<Self, Error> {
        let mut data = self.data.clone();
        data.rectangles.retain(|r| !ids.contains(&r.id));
        data.connectors.retain(|link| !ids.contains(&link.start.rect) && !ids.contains(&link.end.rect));
        Self::validated(data)
    }

    pub fn rectangle(&self, id: Id) -> Option<Rectangle> {
        Some(self.data.rectangles[self.position(id)?])
    }

    /// Reattach in place so paint order and references to this link survive.
    pub fn reconnected(&self, link: Connector) -> Result<Self, Error> {
        let mut data = self.data.clone();
        *data
            .connectors
            .iter_mut()
            .find(|c| c.id == link.id)
            .ok_or(Error::Miss)? = link;
        Self::validated(data)
    }

    /// Preserve the object identity, stacking order and attached connectors.
    pub fn resized(&self, id: Id, size: Point) -> Result<Self, Error> {
        let rect = self.rectangle(id).ok_or(Error::Miss)?;
        self.reframed(Rectangle { size, ..rect })
    }

    pub fn reframed(&self, rect: Rectangle) -> Result<Self, Error> {
        self.reframed_many([rect])
    }

    /// Validate one atomic selection edit without rebuilding the index per member.
    pub fn reframed_many(&self, rects: impl IntoIterator<Item=Rectangle>) -> Result<Self, Error> {
        let mut data = self.data.clone();
        for rect in rects {
            data.rectangles[self.position(rect.id).ok_or(Error::Miss)?] = rect;
        }
        Self::validated(data)
    }

    pub fn open(bytes: &[u8]) -> Result<Self, Error> {
        let stored: Stored = serde_json::from_slice(bytes).map_err(|_| Error::InvalidDocument)?;
        Self::validated(stored)
    }

    fn validated(stored: Stored) -> Result<Self, Error> {
        if stored.version != VERSION {
            return Err(Error::UnsupportedVersion);
        }
        let mut doc = Self::default();
        for rect in stored.rectangles {
            doc.insert(rect.normalized()?)?;
        }
        for link in stored.connectors {
            doc.connect(link)?;
        }
        Ok(doc)
    }

    pub fn save(&self) -> Vec<u8> {
        serde_json::to_vec(&self.data).expect("validated finite document")
    }

    pub fn rectangles(&self) -> &[Rectangle] {
        &self.data.rectangles
    }

    pub fn connectors(&self) -> &[Connector] {
        &self.data.connectors
    }

    pub(crate) fn insert(&mut self, rect: Rectangle) -> Result<(), Error> {
        if self.index.contains_key(&rect.id) {
            return Err(Error::DuplicateId);
        }
        self.index
            .insert(rect.id, Object::Rectangle(self.data.rectangles.len()));
        self.data.rectangles.push(rect);
        Ok(())
    }

    pub(crate) fn connect(&mut self, link: Connector) -> Result<(), Error> {
        if self.index.contains_key(&link.id) {
            return Err(Error::DuplicateId);
        }
        if link.start.rect == link.end.rect
            || self.position(link.start.rect).is_none()
            || self.position(link.end.rect).is_none()
        {
            return Err(Error::InvalidConnector);
        }
        self.index.insert(link.id, Object::Connector);
        self.data.connectors.push(link);
        Ok(())
    }

    fn position(&self, id: Id) -> Option<usize> {
        match self.index.get(&id)? {
            Object::Rectangle(i) => Some(*i),
            Object::Connector => None,
        }
    }

    pub(crate) fn move_to(&mut self, id: Id, origin: Point) {
        let index = self
            .position(id)
            .expect("history refers to an existing rectangle");
        self.data.rectangles[index].origin = origin;
    }

    // Structural edits only append, and undo visits them in reverse order.
    pub(crate) fn undo_insert(&mut self, id: Id) {
        match self.index.remove(&id).expect("history target") {
            Object::Rectangle(_) => {
                self.data.rectangles.pop();
            }
            Object::Connector => {
                self.data.connectors.pop();
            }
        }
    }

    pub fn hit(&self, p: Point) -> Result<Rectangle, Error> {
        let p = point(p)?;
        self.rectangles()
            .iter()
            .rev()
            .find(|r| r.contains(p))
            .copied()
            .ok_or(Error::Miss)
    }

    pub(crate) fn snap(&self, id: Id, mut origin: Point) -> Preview {
        let mut snapped_to = [None; 2];
        for axis in 0..2 {
            let candidates = self
                .rectangles()
                .iter()
                .filter(|r| r.id != id)
                .map(|r| ((r.origin[axis] - origin[axis]).abs(), r))
                .filter(|(distance, _)| *distance <= SNAP_DISTANCE);
            if let Some((_, target)) =
                candidates.min_by(|(a, r), (b, s)| a.total_cmp(b).then_with(|| r.id.cmp(&s.id)))
            {
                origin[axis] = target.origin[axis];
                snapped_to[axis] = Some(target.id);
            }
        }
        Preview {
            id,
            origin,
            snapped_to,
        }
    }

    pub fn segment(&self, index: usize) -> Option<Segment> {
        self.project_segment(index, None)
    }

    pub(crate) fn project_segment(
        &self,
        index: usize,
        preview: Option<Preview>,
    ) -> Option<Segment> {
        let link = self.connectors().get(index)?;
        let anchor = |port: Port| {
            let mut rect = self.rectangles()[self.position(port.rect).expect("validated port")];
            if let Some(p) = preview.filter(|p| p.id == port.rect) {
                rect.origin = p.origin;
            }
            rect.anchor(port.side)
        };
        Some(Segment {
            id: link.id,
            start: anchor(link.start),
            end: anchor(link.end),
        })
    }
}
