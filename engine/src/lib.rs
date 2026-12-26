//! Headless canvas editing. All input is in logical document units.
#![forbid(unsafe_code)]

mod document;
pub mod provider;
use document::point;
pub use document::{
    Connector, Document, Error, Id, Point, Port, Preview, Rectangle, Segment, Side,
};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    Rectangle(Rectangle),
    Connect(Connector),
    Begin(Point),
    Move(Point),
    MoveOnGrid(Point, f64),
    Cancel,
    Commit,
    Undo,
    Redo,
}

#[derive(Clone, Copy)]
enum Change {
    Insert(Rectangle),
    Connect(Connector),
    Move { id: Id, before: Point, after: Point },
}

impl Change {
    fn apply(self, doc: &mut Document) -> Result<(), Error> {
        match self {
            Self::Insert(rect) => doc.insert(rect),
            Self::Connect(link) => doc.connect(link),
            Self::Move { id, after, .. } => {
                doc.move_to(id, after);
                Ok(())
            }
        }
    }

    fn revert(self, doc: &mut Document) {
        match self {
            Self::Insert(rect) => doc.undo_insert(rect.id),
            Self::Connect(link) => doc.undo_insert(link.id),
            Self::Move { id, before, .. } => doc.move_to(id, before),
        }
    }
}

struct Drag {
    start: Point,
    before: Point,
    preview: Preview,
}

#[derive(Default)]
pub struct Editor {
    document: Document,
    drag: Option<Drag>,
    undo: Vec<Change>,
    redo: Vec<Change>,
}

impl Editor {
    pub fn new(document: Document) -> Self {
        Self {
            document,
            ..Self::default()
        }
    }
    pub fn document(&self) -> &Document {
        &self.document
    }
    pub fn preview(&self) -> Option<Preview> {
        self.drag.as_ref().map(|d| d.preview)
    }
    pub fn segments(&self) -> Vec<Segment> {
        (0..self.document.connectors().len())
            .filter_map(|i| self.segment(i))
            .collect()
    }

    /// Resolve a visible connector against the current drag preview.
    pub fn segment(&self, index: usize) -> Option<Segment> {
        self.document.project_segment(index, self.preview())
    }

    pub fn begin_on(&mut self, p: Point, id: Id) -> Result<(), Error> {
        if self.drag.is_some() {
            return Err(Error::DragInProgress);
        }
        let rect = self
            .document
            .rectangles()
            .iter()
            .find(|r| r.id == id)
            .ok_or(Error::Miss)?;
        self.drag = Some(Drag {
            start: point(p)?,
            before: rect.origin,
            preview: Preview {
                id,
                origin: rect.origin,
                snapped_to: [None; 2],
            },
        });
        Ok(())
    }

    pub fn apply(&mut self, command: Command) -> Result<(), Error> {
        let change = match command {
            Command::Move(p) | Command::MoveOnGrid(p, _) => {
                let drag = self.drag.as_mut().ok_or(Error::NoDrag)?;
                let p = point(p)?;
                // Compute from the original grab point, never a previously snapped sample.
                let origin = point(std::array::from_fn(|i| {
                    drag.before[i] + (p[i] - drag.start[i])
                }))?;
                drag.preview = if origin == drag.before {
                    Preview {
                        id: drag.preview.id,
                        origin,
                        snapped_to: [None; 2],
                    }
                } else if let Command::MoveOnGrid(_, step) = command {
                    if !step.is_finite() || step <= 0. {
                        return Err(Error::InvalidSize);
                    }
                    Preview {
                        id: drag.preview.id,
                        origin: point(origin.map(|v| (v / step).round() * step))?,
                        snapped_to: [None; 2],
                    }
                } else {
                    self.document.snap(drag.preview.id, origin)
                };
                return Ok(());
            }
            Command::Cancel => {
                self.drag.take().ok_or(Error::NoDrag)?;
                return Ok(());
            }
            Command::Commit => {
                let drag = self.drag.take().ok_or(Error::NoDrag)?;
                if drag.before == drag.preview.origin {
                    return Ok(());
                }
                Change::Move {
                    id: drag.preview.id,
                    before: drag.before,
                    after: drag.preview.origin,
                }
            }
            _ if self.drag.is_some() => return Err(Error::DragInProgress),
            Command::Begin(p) => {
                let rect = self.document.hit(p)?;
                return self.begin_on(p, rect.id);
            }
            Command::Rectangle(rect) => Change::Insert(rect.normalized()?),
            Command::Connect(link) => Change::Connect(link),
            Command::Undo => {
                let change = self.undo.pop().ok_or(Error::NoHistory)?;
                change.revert(&mut self.document);
                self.redo.push(change);
                return Ok(());
            }
            Command::Redo => {
                let change = self.redo.pop().ok_or(Error::NoHistory)?;
                change.apply(&mut self.document)?;
                self.undo.push(change);
                return Ok(());
            }
        };
        change.apply(&mut self.document)?;
        self.undo.push(change);
        self.redo.clear();
        Ok(())
    }
}
