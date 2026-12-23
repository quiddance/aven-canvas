//! Read-only WebAssembly adapter. No document writes or network operations.
use super::*;
use serde_json::json;
use vello_gpu::kurbo::Rect;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct Viewer {
    session: Session,
    transition: Option<(Camera, Camera)>,
}

// Only the compatibility harness needs the bytes behind the read-only view.
#[cfg(feature = "page-replay")]
#[wasm_bindgen]
impl Viewer {
    pub fn saved_page_for_test(&self) -> Vec<u8> {
        self.session.save()
    }
}

#[wasm_bindgen]
impl Viewer {
    #[wasm_bindgen(constructor)]
    pub fn new(page: &[u8]) -> Result<Viewer, String> {
        let session = Session::open(Some(page)).ok_or("Invalid Folio")?;
        Ok(Self {
            session,
            transition: None,
        })
    }

    // Replacing a temporary frame must not interrupt a viewer's gesture
    // or restart a zoom animation from the owner's camera.
    pub fn continue_view(&mut self, previous: &Viewer) {
        self.session.camera = previous.session.camera;
        self.session.size = previous.session.size;
        self.transition = previous.transition;
    }

    /// Apply a complete set of transient moves relative to this viewer's page.
    /// The document, spatial index, paths and camera stay alive between frames.
    pub fn placements(&mut self, bytes: &[u8]) -> Result<String, String> {
        let s = &mut self.session;
        let changes: Vec<(Id, Point, f64)> =
            serde_json::from_slice(bytes).map_err(|_| "Invalid placement")?;
        let doc = s.board.editor.document();
        let mut next = BTreeMap::new();
        for (id, origin, angle) in changes {
            let r = doc.rectangle(id).ok_or("Unknown object")?;
            let rect = Rectangle { origin, ..r }
                .normalized()
                .map_err(|_| "Invalid position")?;
            if !angle.is_finite() || angle.abs() > std::f64::consts::PI {
                return Err("Invalid angle".into());
            }
            let [x, y] = rect.origin;
            next.insert(
                id,
                transform::Pose {
                    rect: Rect::new(x, y, x + r.size[0], y + r.size[1]),
                    angle,
                },
            );
        }
        let previous = std::mem::replace(&mut s.multi.preview, next);
        let mut updates = Vec::new();
        for &id in previous
            .keys()
            .filter(|id| !s.multi.changing(**id))
            .chain(s.multi.preview.keys())
        {
            let pose = s.pose(doc.rectangle(id).ok_or("Unknown object")?);
            updates.push((id, [pose.rect.x0, pose.rect.y0], pose.angle));
        }
        // The index still contains the starting positions. Test the current
        // poses so that moving a note off a player reveals it immediately.
        let mut covered = Vec::new();
        for &id in s.media.keys() {
            let bounds = s.pose(doc.rectangle(id).ok_or("Unknown media")?).bounds();
            if s.board
                .uncovered_except(id, bounds, s.transformed_bounds(), |key| {
                    s.multi.changing(key)
                })
                .is_none()
            {
                covered.push(id);
            }
        }
        Ok(json!({"updates": updates, "covered": covered}).to_string())
    }

    pub fn resize(&mut self, width: f64, height: f64, fit: bool) {
        let s = &mut self.session;
        let [w, h] = s.size;
        s.size = [width, height];
        self.transition = None;
        if fit {
            s.fit();
        } else {
            s.pan([(width - w) / 2., (height - h) / 2.]);
        }
    }

    pub fn pan(&mut self, x: f64, y: f64) {
        self.transition = None;
        self.session.pan([x, y]);
    }

    pub fn zoom(&mut self, x: f64, y: f64, factor: f64) {
        self.transition = None;
        self.session.zoom([x, y], factor);
    }

    // 0 means Fit all, -1 means return at the current magnification.
    pub fn navigate(&mut self, level: f64) -> f64 {
        let s = &mut self.session;
        let initial = s.camera;
        if level == 0. {
            s.fit()
        } else if level < 0. {
            s.recenter()
        } else {
            s.set_zoom(level)
        }
        let target = s.camera;
        self.transition = Some((initial, target));
        s.camera = initial;
        target.scale
    }

    pub fn step(&mut self, t: f64) {
        if let Some((a, b)) = self.transition {
            self.session.camera = a.interpolate(b, t);
            if t >= 1. {
                self.transition = None;
            }
        }
    }

    pub fn viewport(&self) -> Vec<f64> {
        let s = &self.session;
        let c = s.camera;
        let [x, y] = s.offscreen_target().map_or([0.; 2], |p| {
            std::array::from_fn(|i| (p[i] - c.origin[i]) * c.scale - s.size[i] * 0.5)
        });
        vec![c.origin[0], c.origin[1], c.scale, spacing(c.scale), x, y]
    }

    /// Immutable local paths, paint defaults and label boxes are cached by the host.
    pub fn objects(&self) -> String {
        let s = &self.session;
        let mut objects = Vec::new();
        for r in s.board.editor.document().rectangles() {
            let id = r.id;
            let [w, h] = r.size;
            let b = Rect::new(0., 0., w, h);
            let angle = s.angles.get(&id).copied().unwrap_or_default();
            let mut item = json!({"id": id, "origin": r.origin, "size": r.size, "angle": angle});
            if let (Some(style), Some(tool)) = (s.style(id), s.kind(id)) {
                item["style"] = json!(style);
                item["area"] = json!(style.label_area(tool, r.size));
                let color = if tool.is_shape() {
                    style.label_color()
                } else {
                    style.color
                };
                item["color"] = json!(color);
                if let Some(mark) = s.marks.get(&id) {
                    if let Some(path) = mark.ink_path(b, 1.) {
                        item["stroke"] = json!(path.to_svg());
                    } else if tool.is_shape() {
                        item["shape"] = json!(mark.outline(b, style.radius.into()).to_svg());
                    }
                } else {
                    item["paper"] = json!(style.note_paper());
                }
            }
            // HTML players sit above the drawing. Apply the same overlap rule
            // as the native host once per immutable checkpoint.
            if s.media.contains_key(&id) && s.media_frame(id).is_some() {
                item["uncovered"] = json!(true);
            }
            objects.push(item);
        }
        serde_json::Value::Array(objects).to_string()
    }

    /// Zoom-dependent marker clearance and rounded turns use the native router.
    pub fn lines(&self) -> String {
        let s = &self.session;
        let px = 1. / s.camera.scale;
        let drawing = s.link_drawing(s.size);
        let lines: Vec<_> = drawing
            .lines
            .iter()
            .map(|line| {
                let style = &line.details.style;
                let crate::link_paint::LinePaint {
                    path,
                    ends,
                    length,
                    width,
                    pattern,
                } = crate::link_paint::line_paint(line, px);
                let offsets = [style.start, style.end].map(|kind| kind.inset(length, width));
                let track =
                    (style.follow && !style.label.is_empty()).then(|| line.route.path.to_svg());
                let (label, angle) = line.route.at(line.route.length * line.details.position);
                json!({"style":style,"path":path.to_svg(),"length":length,"offsets":offsets,
                "track":track,"position":line.details.position,"pattern":pattern,
                "ends":ends.map(|(p,a)|[p.x,p.y,a]),"label":[label.x,label.y,angle]})
            })
            .collect();
        serde_json::Value::Array(lines).to_string()
    }
}
