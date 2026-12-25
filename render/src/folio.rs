//! An editable, empty-by-default board. No fixture, file system or platform handles.
#[path = "links.rs"]
pub mod links;
#[path = "rich_text.rs"]
pub mod rich_text;
#[cfg(target_arch = "wasm32")]
#[cfg(feature = "viewer")]
#[path = "viewer.rs"]
mod viewer;
use rich_text::{Field, Run};
#[path = "selection.rs"]
pub mod selection;
#[path = "transform.rs"]
pub mod transform;
use crate::marks::{Draft, Mark, Tool, snapped, spacing};
use crate::media::{Media, MediaKind};
use crate::style::{Style, VerticalAlign};
use crate::{Board, Camera};
use canvas_engine::{
    Command, Connector, Document, Editor, Error, Id, Point, Port, Rectangle, Side,
};
use links::{Details, Interaction};
use selection::{Group, Selection};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    version: u32,
    drawing: Document,
    notes: BTreeMap<Id, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    marks: BTreeMap<Id, Mark>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    styles: BTreeMap<Id, Style>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    runs: BTreeMap<Id, Vec<Run>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    media: BTreeMap<Id, Media>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    links: BTreeMap<Id, Details>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    angles: BTreeMap<Id, f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    groups: Vec<Group>,
}

impl Page {
    fn load(data: &[u8]) -> Option<Self> {
        let mut page: Page = serde_json::from_slice(data).ok()?;
        if !matches!(page.version, 1..=3) || (page.version < 3 && !page.runs.is_empty()) {
            return None;
        }
        for (id, style) in &mut page.styles {
            if !style.valid() || !(page.notes.contains_key(id) || page.marks.contains_key(id)) {
                return None;
            }
            if !page.marks.contains_key(id) {
                // V1 wrote the shape default (middle) even for styled notes.
                if page.version == 1 {
                    style.vertical = VerticalAlign::Top;
                }
                // Older clients ignored the fill fields on notes. Preserve
                // editable text even when those fields contain non-preset ink.
                style.fill = style.note_paper().fill;
                style.fill_opacity = 100;
            }
        }
        let rects = page.drawing.rectangles();
        (selection::valid_groups(&page.groups, &page.drawing)
            && page.runs.iter().all(|(id, runs)| {
                page.notes.get(id).is_some_and(|text| {
                    rich_text::valid(
                        text,
                        runs,
                        page.marks.get(id).map_or(Tool::Note, Mark::tool),
                    )
                })
            })
            && page.angles.iter().all(|(id, a)| {
                a.is_finite()
                    && a.abs() <= std::f64::consts::PI
                    && page.drawing.rectangle(*id).is_some()
            })
            && page
                .links
                .iter()
                .all(|(id, d)| d.valid() && page.drawing.connectors().iter().any(|c| c.id == *id))
            && page.media.iter().all(|(id, m)| {
                m.valid()
                    && !page.notes.contains_key(id)
                    && !page.marks.contains_key(id)
                    && rects.iter().any(|r| r.id == *id && r.size == m.size())
            })
            && page.marks.iter().all(|(id, mark)| {
                rects.iter().any(|r| r.id == *id && mark.valid(r.size))
                    && (mark.tool().is_shape()
                        || matches!(mark, Mark::Text) == page.notes.contains_key(id))
            })
            && page
                .notes
                .keys()
                .all(|id| rects.iter().any(|r| r.id == *id)))
        .then_some(page)
    }
}

pub struct StylePreview {
    pub runs: Vec<Run>,
    pub id: Id,
    pub style: Style,
    pub bounds: Option<Point>,
}

pub struct Session {
    groups: Vec<Group>,
    copy_drag: Option<Box<selection::CopyDrag>>,
    pub multi: Selection,
    pub angles: BTreeMap<Id, f64>,
    pub transform: Option<transform::Drag>,
    links: BTreeMap<Id, Details>,
    pub interaction: Interaction,
    pub style_preview: Option<StylePreview>,
    pub board: Board,
    pub notes: BTreeMap<Id, String>,
    pub marks: BTreeMap<Id, Mark>,
    pub styles: BTreeMap<Id, Style>,
    pub runs: BTreeMap<Id, Vec<Run>>,
    pub text_selection: std::ops::Range<usize>,
    pub media: BTreeMap<Id, Media>,
    pub defaults: BTreeMap<Tool, Style>,
    pub editing: Option<Id>,
    pub inline: crate::inline::Inline,
    pub draft: Option<Draft>,
    pub snap: bool,
    pub selected: Option<Id>,
    pub camera: Camera,
    pub size: Point,
    undo: VecDeque<Page>,
    redo: Vec<Page>,
    typing: bool,
}

impl Camera {
    /// Interpolate the projected document, including translation, so zooming
    /// keeps the viewport center stationary even at distant world coordinates.
    pub fn interpolate(self, target: Camera, t: f64) -> Camera {
        if t <= 0. {
            return self;
        }
        if t >= 1. {
            return target;
        }
        let ratio = target.scale / self.scale;
        let scale = self.scale * ratio.powf(t);
        let fraction = if (ratio - 1.).abs() < 1e-9 {
            t
        } else {
            (scale - self.scale) / (target.scale - self.scale)
        };
        let origin = std::array::from_fn(|i| {
            self.origin[i] + (target.origin[i] - self.origin[i]) * fraction * target.scale / scale
        });
        Camera { origin, scale }
    }
}

impl Session {
    pub fn open(data: Option<&[u8]>) -> Option<Self> {
        let page = match data {
            Some(data) => Page::load(data)?,
            None => Page {
                version: 1,
                drawing: Document::default(),
                notes: BTreeMap::new(),
                marks: BTreeMap::new(),
                styles: BTreeMap::new(),
                runs: BTreeMap::new(),
                media: BTreeMap::new(),
                links: BTreeMap::new(),
                angles: BTreeMap::new(),
                groups: vec![],
            },
        };
        Some(Self {
            style_preview: None,
            board: Board::new(Editor::new(page.drawing)),
            notes: page.notes,
            marks: page.marks,
            styles: page.styles,
            runs: page.runs,
            text_selection: 0..0,
            media: page.media,
            links: page.links,
            angles: page.angles,
            groups: page.groups,
            copy_drag: None,
            multi: Selection::default(),
            transform: None,
            interaction: Interaction::default(),
            editing: None,
            inline: Default::default(),
            defaults: Tool::ALL
                .into_iter()
                .map(|t| (t, Style::for_tool(t)))
                .collect(),
            draft: None,
            snap: false,
            selected: None,
            camera: Camera {
                origin: [0.; 2],
                scale: 1.,
            },
            size: [800., 600.],
            undo: VecDeque::new(),
            redo: vec![],
            typing: false,
        })
    }

    fn page(&self) -> Page {
        Page {
            // Preserve the oldest readable page format for each drawing.
            version: if !self.runs.is_empty() || self.styles.values().any(|s| !s.font.legacy()) {
                3
            } else if self.styles.iter().any(|(id, style)| {
                style.vertical != VerticalAlign::Top && self.kind(*id) == Some(Tool::Note)
            }) {
                2
            } else {
                1
            },
            drawing: self.board.editor.document().clone(),
            notes: self.notes.clone(),
            marks: self.marks.clone(),
            styles: self.styles.clone(),
            runs: self.runs.clone(),
            media: self.media.clone(),
            links: self.links.clone(),
            angles: self.angles.clone(),
            groups: self.groups.clone(),
        }
    }

    // Materialize only the visible content. Selection, cursor, IME composition,
    // camera, undo and the on-disk drawing are independent of a live preview.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn live_page(&self) -> Option<Vec<u8>> {
        let mut page = self.page();
        let doc = self.board.editor.document();
        let mut frames = Vec::new();
        for r in doc.rectangles() {
            let id = r.id;
            if self.multi.changing(id)
                || self
                    .transform
                    .is_some_and(|d| d.id == id && self.multi.ids.is_empty())
            {
                let pose = self.pose(*r);
                let size = self.frame_size(id, pose.rect);
                frames.push(Rectangle {
                    id,
                    origin: [pose.rect.x0, pose.rect.y0],
                    size,
                });
                if pose.angle == 0. {
                    page.angles.remove(&id);
                } else {
                    page.angles.insert(id, pose.angle);
                }
                if let Some(stroke) = self.multi.strokes.get(&id) {
                    page.marks.insert(id, stroke.clone());
                }
                if let Some(media) = page.media.get_mut(&id) {
                    [media.width, media.height] = size.map(|n| n as u32);
                }
            } else if let Some(drag) = self.board.editor.preview().filter(|d| d.id == id) {
                frames.push(Rectangle {
                    origin: drag.origin,
                    ..*r
                });
            }
        }
        if let Some(style) = &self.style_preview {
            page.version = 3;
            page.styles.insert(style.id, style.style);
            if style.runs.is_empty() {
                page.runs.remove(&style.id);
            } else {
                page.runs.insert(style.id, style.runs.clone());
            }
            if let Some(size) = style.bounds {
                frames.push(Rectangle {
                    size,
                    ..doc.rectangle(style.id)?
                });
            }
        }
        if !frames.is_empty() {
            page.drawing = doc.reframed_many(frames).ok()?;
        }
        for link in doc.connectors() {
            let (next, details, loose) = self.displayed_link(*link);
            if loose.is_some() {
                continue;
            }
            if !details.valid() {
                return None;
            }
            if next != *link {
                page.drawing = page.drawing.reconnected(next).ok()?;
            }
            if details != Details::default() || page.links.contains_key(&link.id) {
                page.links.insert(link.id, details);
            }
        }
        if let Some(d) = &self.draft {
            let id = self.next_id().ok()?;
            let (rect, mark, style, angle) = d.geometry(id, self.defaults[&d.tool]);
            let mut editor = Editor::new(page.drawing);
            editor.apply(Command::Rectangle(rect)).ok()?;
            page.drawing = editor.document().clone();
            if matches!(d.tool, Tool::Text | Tool::Note) {
                page.notes.insert(id, String::new());
            }
            if let Some(mark) = mark {
                page.marks.insert(id, mark);
            }
            if angle != 0. {
                page.angles.insert(id, angle);
            }
            if d.tool != Tool::Card {
                page.version = 3;
                page.styles.insert(id, style);
            }
        }
        serde_json::to_vec(&page).ok()
    }

    pub fn save(&self) -> Vec<u8> {
        if let Some(copy) = &self.copy_drag {
            return serde_json::to_vec(&copy.before).expect("finite document");
        }
        serde_json::to_vec(&self.page()).expect("finite document")
    }

    fn kind(&self, id: Id) -> Option<Tool> {
        self.marks
            .get(&id)
            .map(Mark::tool)
            .or_else(|| self.notes.contains_key(&id).then_some(Tool::Note))
    }

    // Empty shapes expose an editable string without writing an empty label on selection.
    fn editable_text(&self, id: Id) -> Option<&str> {
        self.notes
            .get(&id)
            .map(String::as_str)
            .or_else(|| self.kind(id).is_some_and(Tool::is_shape).then_some(""))
    }

    fn style(&self, id: Id) -> Option<Style> {
        let kind = self.kind(id)?;
        Some(
            self.styles
                .get(&id)
                .copied()
                .unwrap_or_else(|| Style::for_tool(kind)),
        )
    }

    pub fn clear_style_preview(&mut self, id: Id) {
        if self.style_preview.as_ref().is_some_and(|p| p.id == id) {
            self.style_preview = None;
        }
    }

    // Preview always starts from the committed bounds, even after a larger choice.
    pub fn preview_size(&mut self, id: Id, size: u8) -> Result<(), Error> {
        if self.selected != Some(id) {
            return Ok(());
        }
        if size == 0 {
            self.clear_style_preview(id);
            return Ok(());
        }
        if self.editable_text(id).is_none() {
            return Err(Error::Miss);
        }
        let mut style = self.inspector(
            id,
            self.style(id).ok_or(Error::Miss)?,
            self.runs.get(&id).map_or(&[], Vec::as_slice),
        );
        style.size = size;
        self.preview_field(id, style, Field::Size)
    }

    pub fn preview_style(&mut self, id: Id, style: Style) -> Result<(), Error> {
        self.preview_field(id, style, Field::Auto)
    }

    pub fn preview_field(&mut self, id: Id, style: Style, field: Field) -> Result<(), Error> {
        if self.selected != Some(id) {
            return Ok(());
        }
        if !style.valid_for(self.kind(id).ok_or(Error::Miss)?) {
            return Err(Error::InvalidDocument);
        }
        let (style, runs) = self.formatted(id, style, field);
        let bounds = if let Some(text) = self.notes.get(&id) {
            self.text_resize(id, style, text, &runs)?
        } else {
            None
        };
        self.style_preview = Some(StylePreview {
            id,
            style,
            bounds,
            runs,
        });
        Ok(())
    }

    // Shapes own their geometry even during a size preview. Only standalone
    // text and notes may grow to make room for their contents.
    fn text_resize(
        &self,
        id: Id,
        style: Style,
        text: &str,
        runs: &[Run],
    ) -> Result<Option<Point>, Error> {
        if !matches!(self.kind(id), Some(Tool::Text | Tool::Note)) {
            return Ok(None);
        }
        let rect = self
            .board
            .editor
            .document()
            .rectangle(id)
            .ok_or(Error::Miss)?;
        // Retain a manually constrained note or text frame across edits and reopen.
        if self.style(id).ok_or(Error::Miss)?.rich_bounds(
            rect.size,
            &self.notes[&id],
            self.runs.get(&id).map_or(&[], Vec::as_slice),
        ) != rect.size
        {
            return Ok(None);
        }
        let size = style.rich_bounds(rect.size, text, runs);
        Ok((size != rect.size).then_some(size))
    }

    fn fit_text(&mut self, id: Id, style: Style, text: &str, runs: &[Run]) -> Result<(), Error> {
        if runs.len() > u16::MAX as usize {
            return Err(Error::InvalidDocument);
        }
        if let Some(size) = self.text_resize(id, style, text, runs)? {
            self.board = Board::new(Editor::new(self.board.editor.document().resized(id, size)?));
        }
        Ok(())
    }

    pub fn format(&mut self, tool: Option<Tool>, style: Style) -> Result<bool, Error> {
        self.format_field(tool, style, Field::Auto)
    }

    pub fn format_field(
        &mut self,
        tool: Option<Tool>,
        style: Style,
        field: Field,
    ) -> Result<bool, Error> {
        self.style_preview = None;
        let kind = tool
            .or_else(|| self.selected.and_then(|id| self.kind(id)))
            .ok_or(Error::Miss)?;
        if !style.valid_for(kind) || kind == Tool::Card {
            return Err(Error::InvalidDocument);
        }
        if let Some(tool) = tool {
            self.defaults.insert(tool, style);
            return Ok(false);
        }
        let id = self.selected.ok_or(Error::Miss)?;
        let before = self.page();
        let (style, runs) = self.formatted(id, style, field);
        if let Some(text) = before.notes.get(&id) {
            self.fit_text(id, style, text, &runs)?;
            self.set_runs(id, runs);
        }
        if style == Style::for_tool(kind) {
            self.styles.remove(&id);
        } else {
            self.styles.insert(id, style);
        }
        Ok(self.record(before, false))
    }

    fn set_runs(&mut self, id: Id, runs: Vec<Run>) {
        if runs.is_empty() {
            self.runs.remove(&id);
        } else {
            self.runs.insert(id, runs);
        }
    }

    pub fn end_typing(&mut self) {
        self.typing = false;
    }

    pub fn edit_text(&mut self, active: bool) {
        self.inline = Default::default();
        self.text_selection = 0..0;
        self.style_preview = None;
        self.editing = if active {
            self.selected.filter(|id| self.editable_text(*id).is_some())
        } else {
            None
        };
        self.typing = false;
    }

    pub fn media_frame(&self, id: Id) -> Option<[f64; 5]> {
        self.media.get(&id)?;
        let pose = self.pose(self.board.editor.document().rectangle(id)?);
        if !self.multi.preview.contains_key(&id) {
            self.board
                .uncovered(id, pose.bounds(), self.transformed_bounds())?;
        }
        let [x, y] = self.camera.screen([pose.rect.x0, pose.rect.y0]);
        let [w, h] = self.frame_size(id, pose.rect);
        let z = self.camera.scale;
        Some([x, y, w * z, h * z, z])
    }

    pub fn text_frame(&self) -> Option<[f64; 5]> {
        let id = self.editing?;
        if self.selected != Some(id) {
            return None;
        }
        let r = self.board.editor.document().rectangle(id)?;
        let [x, y] = self.camera.screen(r.origin);
        let z = self.camera.scale;
        let [w, h] = self
            .style_preview
            .as_ref()
            .filter(|p| p.id == id)
            .and_then(|p| p.bounds)
            .unwrap_or(r.size);
        let tool = self.kind(id)?;
        let style = self
            .style_preview
            .as_ref()
            .filter(|p| p.id == id)
            .map(|p| p.style)
            .or_else(|| self.style(id))?;
        let [a, b] = style.label_area(tool, [w, h]);
        Some([x + (w - a) * z / 2., y + (h - b) * z / 2., a * z, b * z, z])
    }

    pub fn status(&self) -> Vec<u8> {
        let media_origin = self
            .selected
            .filter(|id| self.media.contains_key(id))
            .and_then(|id| {
                let object = self.board.editor.document().rectangle(id)?;
                let [x, y] = self.camera.screen(object.origin);
                Some([x, y, self.camera.scale])
            });
        let editing_shape = self.selected.is_some_and(|id| {
            self.editing == Some(id) && self.kind(id).is_some_and(Tool::is_shape)
        });
        let mut native = vec![];
        let style = self.selected.and_then(|id| {
            let preview = self.style_preview.as_ref().filter(|p| p.id == id);
            let base = preview.map(|p| p.style).or_else(|| self.style(id))?;
            let runs = preview
                .map(|p| &p.runs)
                .or_else(|| self.runs.get(&id))
                .map_or(&[][..], Vec::as_slice);
            native = self.native_runs(id, base, runs);
            Some(self.inspector(id, base, runs))
        });
        serde_json::to_vec(&serde_json::json!({
            "link":self.details(), "connecting":self.interaction.armed,
            "kind":self.selected.and_then(|id|self.kind(id)),
            "editingShape":editing_shape, "style": style,"textRuns":native,
            "angle":self.selected.and_then(|id| self.angles.get(&id)),
            "defaults":self.defaults, "notePapers":crate::style::NOTE_PAPERS,
            "media":self.media,
            "mediaOrigin":media_origin,
            "count":self.board.editor.document().rectangles().len(),
            "selection":self.selected,
            "multiple":self.multi.ids.len(), "grouped":self.is_grouped(),
            "movingObjects":self.moving_objects(),
            "plain":self.selected.is_some_and(|id| matches!(self.marks.get(&id),Some(Mark::Text))),
            "text":self.selected.and_then(|id| self.editable_text(id)),
            "typing":self.typing, "canUndo":!self.undo.is_empty(), "canRedo":!self.redo.is_empty()
        }))
        .unwrap()
    }

    fn restore(&mut self, page: Page) {
        self.style_preview = None;
        self.board = Board::new(Editor::new(page.drawing));
        self.notes = page.notes;
        self.marks = page.marks;
        self.styles = page.styles;
        self.runs = page.runs;
        self.text_selection = 0..0;
        self.media = page.media;
        self.links = page.links;
        self.angles = page.angles;
        self.groups = page.groups;
        self.multi = Selection::default();
        self.transform = None;
        self.interaction = Interaction::default();
        self.editing = None;
        self.selected = None;
    }

    fn record(&mut self, before: Page, typing: bool) -> bool {
        self.style_preview = None;
        if self.links == before.links
            && self.angles == before.angles
            && self.groups == before.groups
            && self.styles == before.styles
            && self.runs == before.runs
            && self.media == before.media
            && self.marks == before.marks
            && self.notes == before.notes
            && *self.board.editor.document() == before.drawing
        {
            return false;
        }
        if !(typing && self.typing) {
            if self.undo.len() == 64 {
                self.undo.pop_front();
            }
            self.undo.push_back(before);
        }
        self.typing = typing;
        self.redo.clear();
        true
    }

    pub(crate) fn world(&self, p: Point) -> Point {
        std::array::from_fn(|i| self.camera.origin[i] + p[i] / self.camera.scale)
    }

    pub(crate) fn content_bounds(&self) -> Option<(Point, Point)> {
        let rects = self.board.editor.document().rectangles();
        rects.first()?;
        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        for r in rects {
            // The fixed fit margin already includes screen-space stroke widths.
            let b = self.path_bounds(*r, crate::drawing::kurbo::Affine::IDENTITY);
            lo = [lo[0].min(b.x0), lo[1].min(b.y0)];
            hi = [hi[0].max(b.x1), hi[1].max(b.y1)];
        }
        for d in self.links.values() {
            for p in d.bends.iter().chain(&d.corners) {
                for i in 0..2 {
                    lo[i] = lo[i].min(p[i]);
                    hi[i] = hi[i].max(p[i]);
                }
            }
        }
        Some((lo, hi))
    }

    // A union of distant objects can contain a large expanse of empty paper.
    // Stop on the first visible object, otherwise point to the nearest center.
    pub fn offscreen_target(&self) -> Option<Point> {
        let center = self.world(self.size.map(|v| v * 0.5));
        let [x, y] = self.camera.origin;
        let [right, bottom] = self.world(self.size);
        let mut nearest = None;
        let mut best = f64::INFINITY;
        for r in self.board.editor.document().rectangles() {
            let b = self.pose(*r).bounds();
            if b.x1 > x && b.y1 > y && b.x0 < right && b.y0 < bottom {
                return None;
            }
            let p = b.center();
            let distance = (p.x - center[0]).powi(2) + (p.y - center[1]).powi(2);
            if distance < best {
                best = distance;
                nearest = Some([p.x, p.y]);
            }
        }
        nearest
    }

    pub fn recenter(&mut self) {
        let Some((lo, hi)) = self.content_bounds() else {
            self.camera.origin = [0.; 2];
            return;
        };
        let half = self.size.map(|v| v / (2. * self.camera.scale));
        let nearest = self.offscreen_target();
        self.camera.origin = std::array::from_fn(|i| (lo[i] + hi[i]) * 0.5 - half[i]);
        if let Some(p) = nearest.or_else(|| self.offscreen_target()) {
            self.camera.origin = std::array::from_fn(|i| p[i] - half[i]);
        }
    }

    pub fn fit(&mut self) {
        let Some((lo, hi)) = self.content_bounds() else {
            self.camera = Camera {
                origin: [0.; 2],
                scale: 1.,
            };
            return;
        };
        self.camera.scale = (0..2)
            .map(|i| (self.size[i] - 64.) / (hi[i] - lo[i]))
            .fold(1., f64::min)
            .max(0.01);
        self.camera.origin =
            std::array::from_fn(|i| (lo[i] + hi[i] - self.size[i] / self.camera.scale) / 2.);
        self.refresh_selection_zoom();
    }

    pub fn set_zoom(&mut self, zoom: f64) {
        let half = self.size.map(|v| v * 0.5);
        let center = self.world(half);
        self.camera.scale = zoom.clamp(0.01, 4.);
        self.camera.origin = std::array::from_fn(|i| center[i] - half[i] / self.camera.scale);
        self.refresh_selection_zoom();
    }

    pub fn pan(&mut self, delta: Point) {
        for (v, d) in self.camera.origin.iter_mut().zip(delta) {
            *v = (*v - d / self.camera.scale).clamp(-1e6, 1e6);
        }
    }

    pub fn zoom(&mut self, p: Point, factor: f64) {
        let anchor = self.world(p);
        self.camera.scale = (self.camera.scale * factor).clamp(0.01, 4.);
        self.camera.origin = std::array::from_fn(|i| anchor[i] - p[i] / self.camera.scale);
        self.refresh_selection_zoom();
    }

    fn hit(&self, p: Point) -> Option<Rectangle> {
        self.board
            .editor
            .document()
            .rectangles()
            .iter()
            .rev()
            .find(|r| {
                let local = self.pose(**r).local(p);
                match self.marks.get(&r.id) {
                    Some(m) => {
                        let width = self.styles.get(&r.id).map_or(3., |s| f64::from(s.width));
                        m.hit(local, r.size, 5_f64.max(width / 2.) / self.camera.scale)
                    }
                    None => (0..2).all(|i| local[i] >= 0. && local[i] <= r.size[i]),
                }
            })
            .copied()
    }

    pub fn place(&mut self, tool: Tool, p: Point) {
        self.cancel();
        self.multi = Selection::default();
        self.typing = false;
        let step = (self.snap && tool != Tool::Pen).then(|| spacing(self.camera.scale));
        self.draft = Some(Draft::new(tool, self.world(p), step));
    }

    pub fn drag(&mut self, p: Point) -> Result<(), Error> {
        let p = self.world(p);
        if self.drag_selection(p) {
            return Ok(());
        }
        if self.moving_link() {
            self.move_link(p);
            return Ok(());
        }
        if let Some(d) = &mut self.draft {
            d.update(p, self.camera.scale);
            return Ok(());
        }
        if self.snap {
            self.board
                .editor
                .apply(Command::MoveOnGrid(p, spacing(self.camera.scale)))
        } else {
            self.board.drag(p)
        }
    }

    pub fn cancel(&mut self) {
        if let Some(copy) = self.copy_drag.take() {
            self.restore_copy_source(*copy);
        }
        if self.interaction.armed {
            self.restore_group();
        }
        self.cancel_marquee();
        self.multi.cancel();
        self.interaction = Interaction::default();
        self.style_preview = None;
        self.draft = None;
        self.transform = None;
        if self.board.editor.preview().is_some() {
            let _ = self.board.finish(false);
        }
    }

    pub fn commit(&mut self) -> Result<bool, Error> {
        if let Some(copy) = self.copy_drag.take() {
            return self.commit_copy(*copy);
        }
        if let Some(result) = self.commit_selection() {
            return result;
        }
        if let Some(drag) = self.transform.take() {
            return self.commit_transform(drag);
        }
        if self.moving_link() {
            return self.commit_link();
        }
        let before = self.page();
        if let Some(d) = self.draft.take() {
            let id = self.next_id()?;
            let (rect, mark, style, angle) = d.geometry(id, self.defaults[&d.tool]);
            self.insert(Command::Rectangle(rect))?;
            if matches!(d.tool, Tool::Text | Tool::Note) {
                self.notes.insert(id, String::new());
            }
            if let Some(m) = mark {
                self.marks.insert(id, m);
            }
            if angle != 0. {
                self.angles.insert(id, angle);
            }
            if style != Style::for_tool(self.kind(id).unwrap_or(d.tool)) {
                self.styles.insert(id, style);
            }
            self.selected = Some(id);
        } else {
            self.board.finish(true)?;
        }
        Ok(self.record(before, false))
    }

    fn next_id(&self) -> Result<Id, Error> {
        let doc = self.board.editor.document();
        doc.rectangles()
            .iter()
            .map(|r| r.id)
            .chain(doc.connectors().iter().map(|c| c.id))
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(Error::DuplicateId)
    }

    fn insert(&mut self, command: Command) -> Result<(), Error> {
        let mut editor = Editor::new(self.board.editor.document().clone());
        editor.apply(command)?;
        self.board = Board::new(editor);
        Ok(())
    }

    pub fn add(&mut self, note: bool) -> Result<bool, Error> {
        self.cancel();
        let before = self.page();
        let id = self.add_rect(if note { [224., 160.] } else { [180., 168.] })?;
        if note {
            self.notes.insert(id, String::new());
        }
        Ok(self.record(before, false))
    }

    pub fn paste_text(&mut self, text: &str) -> Result<bool, Error> {
        if text.trim().is_empty() || self.selected.is_some() || !self.multi.ids.is_empty() {
            return Ok(false);
        }
        self.cancel();
        let before = self.page();
        let style = self.defaults[&Tool::Text];
        let draft = Draft::new(Tool::Text, [0., 0.], None);
        let (rect, _, _, _) = draft.geometry(self.next_id()?, style);
        let id = self.add_rect(style.text_bounds(rect.size, text))?;
        self.marks.insert(id, Mark::Text);
        self.notes.insert(id, text.to_owned());
        if style != Style::for_tool(Tool::Text) {
            self.styles.insert(id, style);
        }
        Ok(self.record(before, false))
    }

    pub fn drop_media(&mut self, media: Media, center: Point) -> Result<bool, Error> {
        if !media.valid() {
            return Err(Error::InvalidDocument);
        }
        self.cancel();
        let before = self.page();
        let id = self.next_id()?;
        let size = media.size();
        let mut origin = std::array::from_fn(|i| center[i] - size[i] / 2.);
        if self.snap {
            origin = snapped(origin, spacing(self.camera.scale));
        }
        self.insert(Command::Rectangle(Rectangle { id, origin, size }))?;
        self.media.insert(id, media);
        self.multi = Selection::default();
        self.selected = Some(id);
        Ok(self.record(before, false))
    }

    pub fn media_change(&mut self, target: Id, media: Media) -> Result<bool, Error> {
        if !media.valid() {
            return Err(Error::InvalidDocument);
        }
        self.cancel();
        let before = self.page();
        let id = if target == 0 {
            self.add_rect(media.size())?
        } else {
            let old = self.media.get(&target).ok_or(Error::Miss)?;
            if self.selected != Some(target)
                || media.kind != MediaKind::Image
                || old.kind != media.kind
                || old.source != media.source
            {
                return Err(Error::Miss);
            }
            self.board = Board::new(Editor::new(before.drawing.resized(target, media.size())?));
            target
        };
        self.media.insert(id, media);
        Ok(self.record(before, false))
    }

    fn add_rect(&mut self, size: Point) -> Result<Id, Error> {
        self.multi = Selection::default();
        let id = self.next_id()?;
        let center = self.world(self.size.map(|v| v * 0.5));
        let mut origin = std::array::from_fn(|i| center[i] - size[i] / 2.);
        for _ in 0..6 {
            if !self
                .board
                .editor
                .document()
                .rectangles()
                .iter()
                .any(|r| (0..2).all(|i| (r.origin[i] - origin[i]).abs() < 8.))
            {
                break;
            }
            origin = origin.map(|v| v + 24.);
        }
        if self.snap {
            origin = snapped(origin, spacing(self.camera.scale));
        }
        self.insert(Command::Rectangle(Rectangle { id, origin, size }))?;
        self.selected = Some(id);
        Ok(id)
    }

    pub fn delete(&mut self) -> Result<bool, Error> {
        self.cancel();
        if !self.multi.ids.is_empty() {
            return self.delete_selection();
        }
        let before = self.page();
        let id = self.selected.ok_or(Error::Miss)?;
        self.board = Board::new(Editor::new(before.drawing.without(id)?));
        self.links.retain(|id, _| {
            self.board
                .editor
                .document()
                .connectors()
                .iter()
                .any(|c| c.id == *id)
        });
        self.notes.remove(&id);
        self.runs.remove(&id);
        self.marks.remove(&id);
        self.angles.remove(&id);
        self.styles.remove(&id);
        self.media.remove(&id);
        self.editing = None;
        self.selected = None;
        Ok(self.record(before, false))
    }

    pub fn text(&mut self, text: &str) -> Result<bool, Error> {
        let before = self.page();
        let id = self.selected.ok_or(Error::Miss)?;
        let previous = self.editable_text(id).ok_or(Error::Miss)?;
        if previous == text {
            return Ok(false);
        }
        let kind = self.kind(id).ok_or(Error::Miss)?;
        let style = self
            .styles
            .get(&id)
            .copied()
            .unwrap_or_else(|| Style::for_tool(kind));
        let mut runs = rich_text::replace(
            self.runs.get(&id).map_or(&[], Vec::as_slice),
            previous,
            text,
            self.text_selection.clone(),
        );
        let style = if runs.len() == 1 {
            runs.pop().unwrap().face.apply(style, kind)
        } else {
            style
        };
        if kind.is_shape() && text.is_empty() {
            self.notes.remove(&id);
        } else {
            self.fit_text(id, style, text, &runs)?;
            self.notes.insert(id, text.to_owned());
            if style == Style::for_tool(kind) {
                self.styles.remove(&id);
            } else {
                self.styles.insert(id, style);
            }
        }
        self.set_runs(id, runs);
        self.text_selection = 0..0;
        Ok(self.record(before, true))
    }

    // Inline undo uses the same snapshots as the canvas and keeps keyboard
    // focus on the object. An editor only registers edits made during its life.
    pub fn inline_history(&mut self, id: Id, redo: bool) -> Result<bool, Error> {
        if self.editing != Some(id) || self.selected != Some(id) {
            return Err(Error::Miss);
        }
        self.history(redo)?;
        self.selected = Some(id);
        self.edit_text(true);
        Ok(true)
    }

    pub fn history(&mut self, redo: bool) -> Result<bool, Error> {
        self.cancel();
        let page = if redo {
            self.redo.pop()
        } else {
            self.undo.pop_back()
        }
        .ok_or(Error::NoHistory)?;
        if redo {
            self.undo.push_back(self.page());
        } else {
            self.redo.push(self.page());
        }
        self.restore(page);
        self.typing = false;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_frames_keep_the_anchor_and_finish_exactly() {
        let mut s = Session::open(None).unwrap();
        s.size = [840., 620.];
        s.add(true).unwrap();
        let saved = s.save();
        s.pan([8200., -3400.]);
        let center = [420., 310.];
        let anchor = s.world(center);
        for zoom in [0.01, 4., 1.25] {
            let from = s.camera;
            s.set_zoom(zoom);
            let to = s.camera;
            for i in 0..=40 {
                let frame = from.interpolate(to, f64::from(i) / 40.);
                for (a, b) in frame.screen(anchor).into_iter().zip(center) {
                    assert!((a - b).abs() < 1e-7);
                }
            }
            assert_eq!(from.interpolate(to, 1.).scale, zoom);
            assert_eq!(from.interpolate(to, 1.).origin, to.origin);
        }
        let from = s.camera;
        s.recenter();
        let mid = from.interpolate(s.camera, 0.5);
        assert_eq!(mid.scale, from.scale);
        for i in 0..2 {
            assert!((mid.origin[i] - (from.origin[i] + s.camera.origin[i]) * 0.5).abs() < 1e-7);
        }
        assert_eq!(s.save(), saved);
    }

    #[test]
    fn return_arrow_tracks_nearest_content_across_empty_gaps() {
        let mut s = Session::open(None).unwrap();
        s.size = [800., 600.];
        s.pan([1200., -1000.]);
        assert_eq!(s.offscreen_target(), None);
        s.recenter();
        assert_eq!(s.camera.origin, [0.; 2]);
        s.add(true).unwrap();
        s.pan([-5000., 0.]);
        s.add(false).unwrap();
        let saved = s.save();
        s.pan([2300., 0.]);
        s.zoom([400., 300.], 2.);
        assert_eq!(s.offscreen_target(), Some([5400., 300.]));
        s.recenter();
        assert_eq!(s.offscreen_target(), None);
        assert_eq!(s.camera.scale, 2.);
        assert_eq!(s.world([400., 300.]), [5400., 300.]);
        s.recenter();
        assert_eq!(s.offscreen_target(), None);
        s.fit();
        assert!(s.camera.scale < 1.);
        assert_eq!(s.offscreen_target(), None);
        assert_eq!(s.save(), saved);
    }

    #[test]
    fn paste_text_is_one_edit_and_preserves_selection() {
        let mut s = Session::open(None).unwrap();
        let before = s.save();
        assert!(!s.paste_text("   ").unwrap());
        assert!(s.paste_text("Line 1\n世界").unwrap());
        assert!(!s.paste_text("Other").unwrap());
        let pasted = s.save();
        let reopened = Session::open(Some(&pasted)).unwrap();
        assert!(matches!(reopened.kind(1), Some(Tool::Text)));
        assert_eq!(reopened.notes[&1], "Line 1\n世界");
        s.history(false).unwrap();
        assert_eq!(s.save(), before);
        s.history(true).unwrap();
        assert_eq!(s.save(), pasted);
    }

    #[test]
    fn dropped_page_stays_at_world_position_and_reopens() {
        let mut s = Session::open(None).unwrap();
        s.zoom([0., 0.], 2.);
        s.pan([-60., -80.]);
        let center = s.world([540., 420.]);
        let item = Media {
            kind: MediaKind::Page,
            source: "11111111-1111-1111-1111-111111111111.foliolink".into(),
            name: "A page".into(),
            width: 400,
            height: 260,
            crop: [0., 0., 1., 1.],
            turns: 0,
            flipped: false,
        };
        let blank = s.save();
        s.pan([100., 100.]);
        assert!(s.drop_media(item.clone(), center).unwrap());
        assert_eq!(
            s.board.editor.document().rectangle(1).unwrap().origin,
            [100., 120.]
        );
        let reopened = Session::open(Some(&s.save())).unwrap();
        assert_eq!(reopened.media[&1], item);
        s.history(false).unwrap();
        assert_eq!(s.save(), blank);
        assert!(
            s.drop_media(
                Media {
                    source: "../other.foliolink".into(),
                    ..item
                },
                center
            )
            .is_err()
        );
        assert_eq!(s.save(), blank);
    }

    #[test]
    fn media_controls_track_preview_and_persist_integral_geometry() {
        for kind in [
            MediaKind::Image,
            MediaKind::Page,
            MediaKind::Video,
            MediaKind::Audio,
            MediaKind::Youtube,
            MediaKind::Music,
            MediaKind::Spotify,
            MediaKind::Apple,
        ] {
            let mut s = Session::open(None).unwrap();
            let source = match kind {
                MediaKind::Image | MediaKind::Page | MediaKind::Audio | MediaKind::Video => {
                    "00112233-4455-6677-8899-AABBCCDDEEFF.foliolink"
                }
                _ => "https://example.org/player",
            };
            let item = Media {
                kind,
                source: source.into(),
                name: "Test".into(),
                width: 200,
                height: 100,
                crop: [0., 0., 1., 1.],
                turns: 0,
                flipped: false,
            };
            s.drop_media(item.clone(), [400.1, 300.3]).unwrap();
            let original = s.save();
            let pose = s.selected_shape().unwrap().1;
            for (_, handle) in pose.handles(1.) {
                assert!(s.begin_transform([handle.x, handle.y]));
                s.cancel();
            }
            assert!(s.begin_transform([500.1, 300.3]));
            s.update_transform([532.0, 338.2], true, true).unwrap();
            let [x, y, w, h, _] = s.media_frame(1).unwrap();
            assert!(
                (x + w / 2. - pose.rect.center().x).abs() < 1e-6
                    && (y + h / 2. - pose.rect.center().y).abs() < 1e-6,
                "frame {x} {y} {w} {h}, initial {pose:?}"
            );
            assert!((w - 264.).abs() < 1e-6 && (h - 132.).abs() < 1e-6);
            assert_eq!(s.save(), original);
            s.commit().unwrap();
            assert_eq!(s.media[&1].size(), [264., 132.]);
            assert!(s.begin_transform([544.1, 366.3]));
            s.update_transform([334.1, 444.3], true, false).unwrap();
            assert!(
                (s.player_controls().unwrap().angle - std::f64::consts::FRAC_PI_2).abs() < 1e-8
            );
            s.commit().unwrap();
            let mut reopened = Session::open(Some(&s.save())).unwrap();
            assert!(reopened.begin([400.1, 300.3]));
            reopened.cancel();
            assert!(reopened.begin_transform([400.1, 432.3]));
            reopened
                .update_transform([400.1, 11000.], false, false)
                .unwrap();
            reopened.commit().unwrap();
            assert_eq!(reopened.media[&1].size(), [8192., 132.]);
            assert!(Session::open(Some(&reopened.save())).is_some());
            s.history(false).unwrap();
            s.history(false).unwrap();
            assert_eq!(s.save(), original);
            assert_eq!(s.media[&1], item);
        }
    }

    #[test]
    fn media_frame_tracks_camera_drag_and_occlusion() {
        let mut s = Session::open(None).unwrap();
        let item = Media {
            kind: MediaKind::Spotify,
            source: "https://open.spotify.com/track/0123456789012345678901".into(),
            name: "Track".into(),
            width: 380,
            height: 186,
            crop: [0., 0., 1., 1.],
            turns: 0,
            flipped: false,
        };
        s.media_change(0, item.clone()).unwrap();
        let [x, y, ..] = s.media_frame(1).unwrap();
        s.pan([20., 10.]);
        s.zoom([x + 20., y + 10.], 2.);
        assert_eq!(s.media_frame(1), Some([x + 20., y + 10., 760., 372., 2.]));
        assert!(s.begin([x + 60., y + 40.]));
        s.drag([x + 160., y + 80.]).unwrap();
        assert_eq!(s.media_frame(1).unwrap()[0], x + 120.);
        s.cancel();
        s.media_change(0, item).unwrap();
        assert!(s.media_frame(1).is_none());
        let [a, b, ..] = s.media_frame(2).unwrap();
        assert!(s.begin([a + 20., b + 20.]));
        s.drag([a + 1000., b + 20.]).unwrap();
        assert!(s.media_frame(1).is_some());
        s.cancel();
        assert!(s.media_frame(1).is_none());
        s.delete().unwrap();
        assert!(s.media_frame(2).is_none());
        assert!(s.media_frame(1).is_some());
    }

    #[test]
    fn media_edit_is_non_destructive() {
        let mut s = Session::open(None).unwrap();
        let empty = s.save();
        let mut m = Media {
            kind: MediaKind::Image,
            source: "00112233-4455-6677-8899-AABBCCDDEEFF.png".into(),
            name: "Image".into(),
            width: 200,
            height: 100,
            crop: [0., 0., 1., 1.],
            turns: 0,
            flipped: false,
        };
        s.media_change(0, m.clone()).unwrap();
        let original = s.save();
        m.crop = [0.2, 0., 0.5, 1.];
        m.turns = 1;
        m.width = 50;
        s.media_change(1, m.clone()).unwrap();
        let saved = s.save();
        assert_eq!(Session::open(Some(&saved)).unwrap().media[&1], m);
        m.crop[2] = 1.;
        assert!(s.media_change(1, m.clone()).is_err());
        m.crop[0] = 0.;
        m.source = "../file.png".into();
        assert!(s.media_change(1, m).is_err());
        s.delete().unwrap();
        assert_eq!(s.save(), empty);
        s.history(false).unwrap();
        assert_eq!(s.save(), saved);
        s.history(false).unwrap();
        assert_eq!(s.save(), original);
    }

    #[test]
    fn sticky_note_paper_is_preset_only() {
        let mut s = Session::open(None).unwrap();
        s.place(Tool::Note, [50., 50.]);
        s.commit().unwrap();
        let original = s.save();
        let base = Style::for_tool(Tool::Note);
        for invalid in [
            Style {
                fill: 0x123456,
                ..base
            },
            Style {
                fill_opacity: 90,
                ..base
            },
        ] {
            assert!(s.format(Some(Tool::Note), invalid).is_err());
            assert!(s.preview_style(1, invalid).is_err());
            assert!(s.format(None, invalid).is_err());
            assert_eq!(s.save(), original);
            let mut old = s.page();
            old.styles.insert(
                1,
                Style {
                    bold: true,
                    ..invalid
                },
            );
            let loaded = Session::open(Some(&serde_json::to_vec(&old).unwrap())).unwrap();
            assert_eq!(loaded.style(1), Some(Style { bold: true, ..base }));
        }
        for paper in crate::style::NOTE_PAPERS {
            let style = Style {
                fill: paper.fill,
                ..base
            };
            s.format(None, style).unwrap();
            let next = Session::open(Some(&s.save())).unwrap();
            assert_eq!(next.style(1), Some(style));
        }
    }

    #[test]
    fn previewing_color_and_opacity_is_one_reversible_edit() {
        for tool in [
            Tool::Text,
            Tool::Note,
            Tool::Rectangle,
            Tool::Pen,
            Tool::Arrow,
        ] {
            let mut s = Session::open(None).unwrap();
            s.place(tool, [50., 50.]);
            s.commit().unwrap();
            let original = s.save();
            let style = Style {
                color: 0x226699,
                opacity: 56,
                fill: if tool == Tool::Note {
                    crate::style::NOTE_PAPERS[1].fill
                } else {
                    0xa0b0c0
                },
                fill_opacity: if tool == Tool::Note { 100 } else { 73 },
                ..Style::for_tool(tool)
            };
            s.preview_style(2, style).unwrap();
            assert!(s.style_preview.is_none());
            s.preview_style(1, style).unwrap();
            assert_eq!(s.style_preview.as_ref().unwrap().style, style);
            assert_eq!(s.save(), original);
            assert!(
                s.preview_style(
                    1,
                    Style {
                        opacity: 101,
                        ..style
                    }
                )
                .is_err()
            );
            s.format(None, style).unwrap();
            assert!(s.style_preview.is_none());
            s.history(false).unwrap();
            assert_eq!(s.save(), original);
        }
    }

    #[test]
    fn preview_is_reversible_and_does_not_edit_history() {
        let mut s = Session::open(None).unwrap();
        s.place(Tool::Text, [50., 50.]);
        s.commit().unwrap();
        s.edit_text(true);
        let original = s.save();
        let frame = s.text_frame();
        let history = s.undo.len();
        s.preview_size(1, 96).unwrap();
        assert!(s.text_frame().unwrap()[3] > frame.unwrap()[3]);
        s.preview_size(1, 12).unwrap();
        assert_eq!(s.text_frame(), frame);
        s.preview_size(2, 0).unwrap();
        assert_eq!(s.style_preview.as_ref().unwrap().style.size, 12);
        assert!(s.preview_size(1, 97).is_err());
        s.preview_size(1, 0).unwrap();
        assert!(s.style_preview.is_none());
        assert_eq!(s.undo.len(), history);
        assert_eq!(s.save(), original);
        s.preview_size(1, 64).unwrap();
        s.format(None, s.style_preview.as_ref().unwrap().style)
            .unwrap();
        assert!(s.style_preview.is_none());
        s.history(false).unwrap();
        assert_eq!(s.save(), original);
    }

    #[test]
    fn shape_text_stays_with_its_object() {
        for tool in [Tool::Rectangle, Tool::Diamond, Tool::Ellipse] {
            let mut s = Session::open(None).unwrap();
            s.place(tool, [0., 0.]);
            s.drag([20., 20.]).unwrap();
            s.commit().unwrap();
            let empty = s.save();
            s.edit_text(true);
            let frame = s.text_frame().unwrap();
            assert!(frame[2] <= 20. && frame[3] <= 20.);
            s.preview_size(1, 96).unwrap();
            assert_eq!(s.text_frame(), Some(frame));
            assert!(s.style_preview.as_ref().unwrap().bounds.is_none());
            s.preview_size(1, 0).unwrap();
            assert_eq!(s.save(), empty);
            s.text("A").unwrap();
            s.text("A\nB").unwrap();
            s.edit_text(false);
            let saved = s.save();
            assert_eq!(s.board.editor.document().rectangles().len(), 1);
            s.history(false).unwrap();
            assert_eq!(s.save(), empty);
            s.history(true).unwrap();
            assert_eq!(s.save(), saved);
            let mut s = Session::open(Some(&saved)).unwrap();
            let [cx, cy] = s
                .board
                .editor
                .document()
                .rectangle(1)
                .unwrap()
                .size
                .map(|n| n / 2.);
            assert!(s.begin([cx, cy]));
            s.drag([cx + 100., cy + 50.]).unwrap();
            s.commit().unwrap();
            s.edit_text(true);
            let rect = s.board.editor.document().rectangle(1).unwrap();
            let [x, y, w, h, _] = s.text_frame().unwrap();
            assert_eq!(
                [x + w / 2., y + h / 2.],
                [100. + rect.size[0] / 2., 50. + rect.size[1] / 2.]
            );
            assert_eq!(rect.size, [20., 20.]);
            assert_eq!([w, h], [frame[2], frame[3]]);
            assert_eq!(s.editable_text(1), Some("A\nB"));
            s.text("").unwrap();
            assert!(s.notes.is_empty());
            s.text("Plan").unwrap();
            s.edit_text(false);
            s.delete().unwrap();
            assert!(s.notes.is_empty());
            s.history(false).unwrap();
            assert_eq!(s.notes[&1], "Plan");
        }
        for tool in [Tool::Arrow, Tool::Pen, Tool::Card] {
            let mut s = Session::open(None).unwrap();
            s.place(tool, [0., 0.]);
            s.commit().unwrap();
            s.edit_text(true);
            assert!(s.editing.is_none());
            assert!(s.text("invalid").is_err());
        }
    }

    #[test]
    fn large_text_and_hard_breaks_grow_in_the_same_history_step() {
        for tool in [Tool::Text, Tool::Note] {
            let mut s = Session::open(None).unwrap();
            let large = Style {
                size: 96,
                ..Style::for_tool(tool)
            };
            s.format(Some(tool), large).unwrap();
            s.place(tool, [100., 100.]);
            s.drag([60., 60.]).unwrap();
            s.commit().unwrap();
            let rect = s.board.editor.document().rectangles()[0];
            assert!(rect.size[1] >= 153. && rect.size[0] >= 124.);
            assert_eq!(rect.origin[1] + rect.size[1], 100.);
            let before = s.save();
            s.text("A\nB").unwrap();
            assert!(s.board.editor.document().rectangles()[0].size[1] >= 277.);
            s.history(false).unwrap();
            assert_eq!(s.save(), before);
        }
    }

    #[test]
    fn legacy_notes_open_at_top_and_explicit_alignment_round_trips() {
        let mut s = Session::open(None).unwrap();
        s.place(Tool::Note, [40., 40.]);
        s.commit().unwrap();
        let id = s.selected.unwrap();
        assert_eq!(s.style(id).unwrap().vertical, VerticalAlign::Top);
        let mut old = s.page();
        let legacy = Style {
            bold: true,
            vertical: VerticalAlign::Middle,
            ..Style::for_tool(Tool::Note)
        };
        old.styles.insert(id, legacy);
        old.version = 1;
        let mut data = serde_json::to_value(old).unwrap();
        for missing in [false, true] {
            if missing {
                data["styles"][id.to_string()]
                    .as_object_mut()
                    .unwrap()
                    .remove("vertical");
            }
            let mut note = Session::open(Some(&serde_json::to_vec(&data).unwrap())).unwrap();
            note.selected = Some(id);
            let original = note.style(id).unwrap();
            assert!(original.bold);
            assert_eq!(original.vertical, VerticalAlign::Top);
            for vertical in [
                VerticalAlign::Middle,
                VerticalAlign::Bottom,
                VerticalAlign::Top,
            ] {
                let style = Style {
                    vertical,
                    ..original
                };
                note.format(None, style).unwrap();
                assert_eq!(
                    note.page().version,
                    if vertical == VerticalAlign::Top { 1 } else { 2 }
                );
                let next = Session::open(Some(&note.save())).unwrap();
                assert_eq!(next.style(id), Some(style));
            }
        }
        data["version"] = serde_json::json!(4);
        assert!(Session::open(Some(&serde_json::to_vec(&data).unwrap())).is_none());
    }

    #[test]
    fn style_defaults_are_local_but_committed_styles_survive_history() {
        let mut s = Session::open(None).unwrap();
        let old = s.save();
        let style = Style {
            width: 12,
            opacity: 50,
            color: 0xad3227,
            ..Style::for_tool(Tool::Pen)
        };
        assert!(!s.format(Some(Tool::Pen), style).unwrap());
        assert_eq!(s.save(), old);
        assert!(!String::from_utf8(old.clone()).unwrap().contains("styles"));
        assert_eq!(Session::open(Some(&old)).unwrap().save(), old);
        s.place(Tool::Pen, [10., 10.]);
        s.drag([130., 50.]).unwrap();
        s.commit().unwrap();
        assert_eq!(s.styles[&1], style);
        let original = s.save();
        s.format(
            None,
            Style {
                color: 0x00aabb,
                ..style
            },
        )
        .unwrap();
        assert_ne!(s.save(), original);
        s.history(false).unwrap();
        assert_eq!(s.save(), original);
        let mut next = Session::open(Some(&original)).unwrap();
        assert_eq!(next.styles[&1], style);
        assert_ne!(next.defaults[&Tool::Pen], style);
        assert!(next.begin([60., 32.]));
        next.cancel();
        next.delete().unwrap();
        assert_eq!(next.save(), old);
        next.history(false).unwrap();
        assert_eq!(next.save(), original);
        for invalid in [
            Style { width: 0, ..style },
            Style { size: 0, ..style },
            Style {
                opacity: 101,
                ..style
            },
            Style {
                fill: 0x1000000,
                ..style
            },
        ] {
            assert!(next.format(Some(Tool::Pen), invalid).is_err());
            let mut page = next.page();
            page.styles.insert(1, invalid);
            assert!(Session::open(Some(&serde_json::to_vec(&page).unwrap())).is_none());
        }
    }

    #[test]
    fn grid_drag_uses_grab_offset_and_preserves_pointer_anchor() {
        let mut s = Session::open(None).unwrap();
        let initial = s.save();
        s.snap = true;
        s.pan([113., -22.]);
        let pointer = [175., 88.];
        let world = s.world(pointer);
        s.zoom(pointer, 2.);
        assert_eq!(s.world(pointer), world);
        assert_eq!(s.save(), initial);
        s.place(Tool::Rectangle, pointer);
        s.drag([30., 18.]).unwrap();
        assert_eq!(s.save(), initial);
        s.commit().unwrap();
        let r = s.board.editor.document().rectangles()[0];
        assert_eq!(r.origin, [0., 72.]);
        assert_eq!(r.size, [72., 48.]);
        let grab = s.camera.screen([10., 85.]);
        assert!(s.begin(grab));
        s.drag([grab[0] - 50., grab[1] + 30.]).unwrap();
        assert_eq!(s.board.editor.preview().unwrap().origin, [-24., 96.]);
        s.commit().unwrap();
        s.history(false).unwrap();
        assert_eq!(s.board.editor.document().rectangles()[0].origin, r.origin);
        s.history(false).unwrap();
        assert_eq!(s.save(), initial);
        assert_eq!(spacing(0.25), 96.);
    }

    #[test]
    fn precise_hits_reopen_and_cancel() {
        let mut s = Session::open(None).unwrap();
        for tool in [Tool::Rectangle, Tool::Ellipse, Tool::Diamond] {
            s.place(tool, [0., 0.]);
            s.drag([200., 100.]).unwrap();
            s.commit().unwrap();
        }
        assert_eq!(s.hit([1., 1.]).unwrap().id, 1);
        assert_eq!(s.hit([35., 20.]).unwrap().id, 2);
        assert_eq!(s.hit([100., 50.]).unwrap().id, 3);
        s.place(Tool::Pen, [300., 100.]);
        s.drag([340., 140.]).unwrap();
        s.drag([400., 100.]).unwrap();
        s.commit().unwrap();
        assert_eq!(s.hit([320., 120.]).unwrap().id, 4);
        assert!(s.hit([340., 101.]).is_none());
        s.place(Tool::Arrow, [500., 200.]);
        s.drag([400., 100.]).unwrap();
        s.commit().unwrap();
        s.place(Tool::Text, [5., 200.]);
        s.commit().unwrap();
        s.text("Hello თბილისი").unwrap();
        let saved = s.save();
        s.place(Tool::Text, [3., 2.]);
        s.cancel();
        assert_eq!(s.save(), saved);
        let mut reopened = Session::open(Some(&saved)).unwrap();
        assert_eq!(reopened.save(), saved);
        assert_eq!(reopened.notes[&6], "Hello თბილისი");
        assert!(reopened.begin([450., 150.]));
        reopened.drag([550., 150.]).unwrap();
        reopened.commit().unwrap();
        assert_eq!(reopened.hit([550., 150.]).unwrap().id, 5);
        reopened.delete().unwrap();
        assert!(reopened.hit([550., 150.]).is_none());
        reopened.history(false).unwrap();
        reopened.history(false).unwrap();
        assert_eq!(reopened.save(), saved);
    }

    #[test]
    fn local_edit_cycle() {
        let mut s = Session::open(None).unwrap();
        s.add(true).unwrap();
        s.text("idea").unwrap();
        s.text("idea 💡").unwrap();
        assert!(s.begin([400., 300.]));
        s.drag([150., 300.]).unwrap();
        s.commit().unwrap();
        s.add(false).unwrap();
        s.connect([150., 300.]).unwrap();
        let saved = s.save();
        assert!(s.begin([150., 300.]));
        s.drag([210., 130.]).unwrap();
        s.cancel();
        assert_eq!(s.save(), saved);
        s.delete().unwrap();
        assert!(s.notes.is_empty());
        assert!(s.board.editor.segments().is_empty());
        s.history(false).unwrap();
        assert_eq!(s.save(), saved);
        s.history(true).unwrap();
        assert!(s.notes.is_empty());
        let reopened = Session::open(Some(&saved)).unwrap();
        assert_eq!(reopened.notes[&1], "idea 💡");
        assert_eq!(reopened.save(), saved);
        assert!(Session::open(Some(b"{}")).is_none());
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod live_tests {
    use super::*;
    #[test]
    fn transient_ink_motion_resize_and_cancel_never_change_the_saved_page() {
        let mut s = Session::open(None).unwrap();
        let empty = s.save();
        s.place(Tool::Pen, [50., 60.]);
        s.drag([80., 90.]).unwrap();
        let ink = Session::open(Some(&s.live_page().unwrap())).unwrap();
        assert!(matches!(ink.marks[&1], Mark::Pen(_)));
        assert_eq!(empty, s.save());
        s.cancel();
        assert_eq!(empty, s.live_page().unwrap());
        s.place(Tool::Rectangle, [100., 100.]);
        s.drag([300., 300.]).unwrap();
        s.commit().unwrap();
        let old = s.save();
        assert!(s.begin([150., 150.]));
        s.drag([190., 220.]).unwrap();
        let moving = s.live_page().unwrap();
        assert_ne!(moving, old);
        assert_eq!(s.save(), old);
        s.commit().unwrap();
        assert_eq!(moving, s.save());
        assert!(s.begin_transform([340., 370.]));
        s.update_transform([450., 430.], false, false).unwrap();
        let resizing = s.live_page().unwrap();
        assert_ne!(resizing, moving);
        s.cancel();
        assert_eq!(s.live_page().unwrap(), moving);
    }
}
