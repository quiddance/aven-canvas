//! Native v1 ABI. The host serializes calls on the main thread. Each view owns
//! a separate GPU surface, even when two views display the same document.
use crate::drawing::{
    kurbo::{Affine, BezPath, Rect},
    peniko::Color,
};
use crate::marks::{self, Mark, Tool};
use crate::style::Style;
use crate::{Camera, Gpu, Scene, folio::Session};
use parley::{FontContext, LayoutContext, PositionedLayoutItem};
use std::{
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr, slice,
};

struct Canvas {
    session: Session,
    navigation: Option<(Camera, Camera)>,
    buffer: Vec<u8>,
}

struct View {
    gpu: Gpu,
    scene: Scene,
    fonts: FontContext,
    layout: LayoutContext<usize>,
}

fn guarded<T: Default>(f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_default()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_open(data: *const u8, len: usize) -> *mut Canvas {
    guarded(|| {
        let bytes = if data.is_null() {
            None
        } else {
            Some(unsafe { slice::from_raw_parts(data, len) })
        };
        let Some(session) = Session::open(bytes) else {
            return ptr::null_mut();
        };
        Box::into_raw(Box::new(Canvas {
            session,
            buffer: vec![],
            navigation: None,
        }))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_close(canvas: *mut Canvas) {
    guarded(|| drop(unsafe { Box::from_raw(canvas) }));
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_bytes(
    canvas: *mut Canvas,
    status: bool,
    len: *mut usize,
) -> *const u8 {
    guarded(|| {
        let canvas = unsafe { &mut *canvas };
        canvas.buffer = if status {
            canvas.session.status()
        } else {
            canvas.session.save()
        };
        unsafe { *len = canvas.buffer.len() };
        canvas.buffer.as_ptr()
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_live_page(canvas: *mut Canvas, len: *mut usize) -> *const u8 {
    guarded(|| {
        let canvas = unsafe { &mut *canvas };
        let Some(page) = canvas.session.live_page() else {
            return ptr::null();
        };
        canvas.buffer = page;
        unsafe { *len = canvas.buffer.len() };
        canvas.buffer.as_ptr()
    })
}

// Resolve once from the displayed camera. The host supplies eased progress
// at display cadence and can replace a destination between any two frames.
#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_start_navigation(canvas: *mut Canvas, op: u32, zoom: f64) -> f64 {
    guarded(|| {
        let Some(canvas) = (unsafe { canvas.as_mut() }) else {
            return 0.;
        };
        let s = &mut canvas.session;
        let start = s.camera;
        match op {
            13 => s.fit(),
            37 => s.recenter(),
            38 if zoom.is_finite() && zoom > 0. => s.set_zoom(zoom),
            _ => return 0.,
        }
        let target = s.camera;
        s.camera = start;
        s.refresh_selection_zoom();
        canvas.navigation = Some((start, target));
        target.scale
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_step_navigation(canvas: *mut Canvas, progress: f64) -> bool {
    guarded(|| {
        let Some(canvas) = (unsafe { canvas.as_mut() }) else {
            return false;
        };
        let Some((from, to)) = canvas.navigation else {
            return false;
        };
        if !progress.is_finite() {
            return false;
        }
        canvas.session.camera = from.interpolate(to, progress);
        canvas.session.refresh_selection_zoom();
        if progress >= 1. {
            canvas.navigation = None;
        }
        true
    })
}

// Zoom and a direction in canvas points. Zero direction hides the return arrow.
#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_navigation(canvas: *const Canvas, values: *mut f64) -> bool {
    guarded(|| {
        if canvas.is_null() || values.is_null() {
            return false;
        }
        let s = unsafe { &(*canvas).session };
        let [dx, dy] = s.offscreen_target().map_or([0.; 2], |p| {
            let screen = s.camera.screen(p);
            std::array::from_fn(|i| screen[i] - s.size[i] * 0.5)
        });
        let state = [s.camera.scale, dx, dy];
        unsafe { ptr::copy_nonoverlapping(state.as_ptr(), values, state.len()) };
        true
    })
}

// The caller supplies five doubles for x, y, width, height and zoom in logical points.
#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_text_frame(canvas: *const Canvas, values: *mut f64) -> bool {
    guarded(|| {
        if canvas.is_null() || values.is_null() {
            return false;
        }
        let Some(frame) = unsafe { &(*canvas).session }.text_frame() else {
            return false;
        };
        unsafe { ptr::copy_nonoverlapping(frame.as_ptr(), values, 5) };
        true
    })
}

// Native selections are UTF-16 offsets. Only composition needs an override;
// normal input has already committed to the session before drawing.
#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_input(
    canvas: *mut Canvas,
    ranges: *const usize,
    marked: *const u8,
    length: usize,
    reveal: bool,
    upstream: bool,
) -> bool {
    guarded(|| {
        let Some(canvas) = (unsafe { canvas.as_mut() }) else {
            return false;
        };
        if ranges.is_null() || canvas.session.editing.is_none() {
            return false;
        }
        let r = unsafe { slice::from_raw_parts(ranges, 4) };
        let input = &mut canvas.session.inline;
        input.selection = r[0]..r[1];
        input.marked = r[2]..r[3];
        input.composition = if marked.is_null() {
            None
        } else {
            let Ok(value) = std::str::from_utf8(unsafe { slice::from_raw_parts(marked, length) })
            else {
                return false;
            };
            Some(value.to_owned())
        };
        input.reveal = reveal;
        input.upstream = upstream;
        true
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_caret(canvas: *const Canvas, out: *mut f64) -> bool {
    guarded(|| {
        let Some(canvas) = (unsafe { canvas.as_ref() }) else {
            return false;
        };
        let Some(rect) = canvas.session.inline.caret else {
            return false;
        };
        if out.is_null() || canvas.session.editing.is_none() {
            return false;
        }
        unsafe { ptr::copy_nonoverlapping(rect.as_ptr(), out, 4) };
        true
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_text_hit(
    canvas: *const Canvas,
    x: f64,
    y: f64,
    clicks: usize,
    out: *mut usize,
) -> bool {
    guarded(|| {
        let Some(canvas) = (unsafe { canvas.as_ref() }) else {
            return false;
        };
        let s = &canvas.session;
        let Some(id) = s.editing else { return false };
        if out.is_null() || !x.is_finite() || !y.is_finite() {
            return false;
        }
        let text = s
            .inline
            .composition
            .as_ref()
            .or_else(|| s.notes.get(&id))
            .map_or("", String::as_str);
        let Some(hit) = s.inline.hit(text, x, y, clicks) else {
            return false;
        };
        unsafe { ptr::copy_nonoverlapping(hit.as_ptr(), out, 3) };
        true
    })
}

// Resolve before starting an asynchronous download. Panning while it runs
// must not change the location the user dropped onto.
#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_world(canvas: *const Canvas, point: *mut f64) -> bool {
    guarded(|| {
        if canvas.is_null() || point.is_null() {
            return false;
        }
        let xy = unsafe { slice::from_raw_parts_mut(point, 2) };
        let world = unsafe { &(*canvas).session }.world([xy[0], xy[1]]);
        xy.copy_from_slice(&world);
        world.iter().all(|v| v.is_finite())
    })
}

// Visible host layer geometry in logical points. Does not mutate selection.
#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_media_frame(
    canvas: *const Canvas,
    id: u32,
    values: *mut f64,
) -> bool {
    guarded(|| {
        if canvas.is_null() || values.is_null() {
            return false;
        }
        let Some(frame) = unsafe { &(*canvas).session }.media_frame(id) else {
            return false;
        };
        unsafe { ptr::copy_nonoverlapping(frame.as_ptr(), values, frame.len()) };
        true
    })
}

// Mirror the GPU controls above native players, in logical screen points.
#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_player_controls(canvas: *const Canvas, values: *mut f64) -> bool {
    guarded(|| {
        if canvas.is_null() || values.is_null() {
            return false;
        }
        let s = unsafe { &(*canvas).session };
        let Some(pose) = s.player_controls() else {
            return false;
        };
        let r = pose.screen(s.camera).control_frame(1.);
        let frame = [r.x0, r.y0, r.width(), r.height(), pose.angle];
        unsafe { ptr::copy_nonoverlapping(frame.as_ptr(), values, frame.len()) };
        true
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_media_angle(canvas: *const Canvas, id: u32) -> f64 {
    guarded(|| {
        let Some(canvas) = (unsafe { canvas.as_ref() }) else {
            return 0.;
        };
        let s = &canvas.session;
        s.board
            .editor
            .document()
            .rectangle(id)
            .map(|r| s.pose(r).angle)
            .unwrap_or(0.)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_handle(canvas: *const Canvas, x: f64, y: f64) -> u32 {
    if canvas.is_null() {
        return 0;
    }
    guarded(|| unsafe { &(*canvas).session }.cursor([x, y]))
}

// Result codes: 0 failure, 1 unchanged, 2 committed edit, 3 drag started.
#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_event(
    canvas: *mut Canvas,
    op: u32,
    x: f64,
    y: f64,
    z: f64,
    data: *const u8,
    len: usize,
) -> u32 {
    guarded(|| {
        let s = unsafe { &mut (*canvas).session };
        if ![x, y, z].iter().all(|n| n.is_finite()) {
            return 0;
        }
        let result = match op {
            1 => s.add(true),
            2 => s.add(false),
            3 => s.delete(),
            4 | 5 if y > 0. && y == f64::from(y as u32) => s.inline_history(y as u32, op == 5),
            4 => s.history(false),
            5 => s.history(true),
            47 if x == x as usize as f64 && y == y as usize as f64 && x <= y => {
                s.select_text(x as usize, y as usize);
                if z == 1. {
                    s.end_typing();
                }
                Ok(false)
            }
            6 | 46 => {
                if data.is_null() {
                    return 0;
                }
                let Ok(text) = std::str::from_utf8(unsafe { slice::from_raw_parts(data, len) })
                else {
                    return 0;
                };
                if op == 46 {
                    s.paste_text(text)
                } else {
                    if z == 2. && x >= 0. && x <= y {
                        s.select_text(x as usize, y as usize);
                    }
                    s.text(text)
                }
            }
            7 => return if s.begin([x, y]) { 3 } else { 1 },
            40 => return if s.select_at([x, y], z != 0.) { 3 } else { 1 },
            41 => s.group_selection(z > 0.),
            44 => return if s.begin_copy([x, y]).is_ok() { 3 } else { 0 },
            42 => {
                s.clear_selection();
                Ok(false)
            }
            43 => {
                let ink = s.defaults[&Tool::Pen];
                return if s
                    .draft
                    .as_mut()
                    .is_some_and(|d| d.set_morph(z, s.camera.scale, ink))
                {
                    3
                } else {
                    1
                };
            }
            35 => return if s.begin_transform([x, y]) { 3 } else { 1 },
            36 => s
                .update_transform([x, y], z as u32 & 1 != 0, z as u32 & 2 != 0)
                .map(|_| false),
            8 => s.drag([x, y]).map(|_| false),
            9 => s.commit(),
            10 => {
                s.cancel();
                Ok(false)
            }
            11 => {
                s.pan([x, y]);
                Ok(false)
            }
            12 => {
                s.zoom([x, y], z);
                Ok(false)
            }
            13 => {
                s.fit();
                Ok(false)
            }
            39 => {
                let zoom = s.camera.scale;
                return if s.draft.as_mut().is_some_and(|d| d.recognize(zoom)) {
                    3
                } else {
                    1
                };
            }
            37 => {
                s.recenter();
                Ok(false)
            }
            38 if z > 0. => {
                s.set_zoom(z);
                Ok(false)
            }
            14 => s.connect([x, y]),
            30 => {
                s.arm(z != 0.);
                Ok(false)
            }
            31 => {
                s.hover((z != 0.).then_some([x, y]));
                Ok(false)
            }
            32 | 33 if len <= 4096 && y == f64::from(y as u32) => {
                let style = if len == 0 {
                    None
                } else if !data.is_null() {
                    let Ok(style) =
                        serde_json::from_slice(unsafe { slice::from_raw_parts(data, len) })
                    else {
                        return 0;
                    };
                    Some(style)
                } else {
                    return 0;
                };
                s.change_link(y as u32, style, op == 33)
            }
            34 => s.bend(z as i32, [x, y]),
            15 if x > 0. && y > 0. => {
                s.size = [x, y];
                Ok(false)
            }
            16 => {
                s.snap = z != 0.;
                Ok(false)
            }
            17..=24 => {
                s.place(Tool::ALL[(op - 17) as usize], [x, y]);
                return 3;
            }
            29 | 45 if !data.is_null() && len <= 8192 && (op == 45 || y == f64::from(y as u32)) => {
                let Ok(media) = serde_json::from_slice(unsafe { slice::from_raw_parts(data, len) })
                else {
                    return 0;
                };
                if op == 45 {
                    s.drop_media(media, [x, y])
                } else {
                    s.media_change(y as u32, media)
                }
            }
            28 if len == 0 && y == f64::from(y as u32) => {
                s.clear_style_preview(y as u32);
                Ok(false)
            }
            25 | 28 if !data.is_null() && len <= 1024 => {
                #[derive(serde::Deserialize)]
                #[serde(untagged)]
                enum Request {
                    Plain(Style),
                    Character {
                        style: Style,
                        field: crate::folio::rich_text::Field,
                    },
                }
                let Ok(request) =
                    serde_json::from_slice::<Request>(unsafe { slice::from_raw_parts(data, len) })
                else {
                    return 0;
                };
                let tool = if x == 0. {
                    if s.selected.map(f64::from) != Some(y) {
                        return 1;
                    }
                    None
                } else if (17.0..=24.0).contains(&x) && x.fract() == 0.0 {
                    Some(Tool::ALL[x as usize - 17])
                } else {
                    return 0;
                };
                if op == 28 && tool.is_some() {
                    return 0;
                }
                match (op, request) {
                    (28, Request::Character { style, field }) => {
                        s.preview_field(y as u32, style, field).map(|_| false)
                    }
                    (28, Request::Plain(style)) => s.preview_style(y as u32, style).map(|_| false),
                    (_, Request::Character { style, field }) => s.format_field(tool, style, field),
                    (_, Request::Plain(style)) => s.format(tool, style),
                }
            }
            26 => {
                s.edit_text(z != 0.);
                Ok(false)
            }
            27 if y == f64::from(y as u32) && z == f64::from(z as u8) => {
                s.preview_size(y as u32, z as u8).map(|_| false)
            }
            _ => return 0,
        };
        match result {
            Ok(true) => 2,
            Ok(false) => 1,
            Err(canvas_engine::Error::Miss) => 1,
            Err(_) => 0,
        }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_attach(
    kind: u32,
    display: *mut c_void,
    window: *mut c_void,
) -> *mut View {
    guarded(|| {
        // The UI thread retains the display and window until aven_folio_detach.
        let Ok(gpu) = pollster::block_on(unsafe { Gpu::attach(kind, display, window) }) else {
            return ptr::null_mut();
        };
        Box::into_raw(Box::new(View {
            gpu,
            scene: Scene::new(1, 1),
            fonts: FontContext::new(),
            layout: LayoutContext::new(),
        }))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_detach(view: *mut View) {
    if !view.is_null() {
        guarded(|| drop(unsafe { Box::from_raw(view) }));
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_image(
    view: *mut View,
    id: u32,
    width: u32,
    height: u32,
    pixels: *const u8,
    len: usize,
) -> bool {
    guarded(|| {
        if view.is_null()
            || width > 4096
            || height > 4096
            || len != (width * height * 4) as usize
            || (len > 0 && pixels.is_null())
        {
            return false;
        }
        let bytes = if len == 0 {
            &[]
        } else {
            unsafe { slice::from_raw_parts(pixels, len) }
        };
        unsafe { &mut (*view).gpu }
            .image(id, width, height, bytes)
            .is_ok()
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_draw(
    canvas: *mut Canvas,
    view: *mut View,
    width: u16,
    height: u16,
    scale: f64,
) -> bool {
    guarded(|| {
        if canvas.is_null()
            || view.is_null()
            || width < 2
            || height < 2
            || !scale.is_finite()
            || !(0.1..=8.).contains(&scale)
        {
            return false;
        }
        let s = unsafe { &mut (*canvas).session };
        let View {
            gpu,
            scene,
            fonts,
            layout,
        } = unsafe { &mut *view };
        if scene.width() != width || scene.height() != height {
            *scene = Scene::new(width, height);
        }
        paint_folio(s, scene, gpu, fonts, layout, scale);
        gpu.submit(scene).is_ok()
    })
}

fn paint_folio(
    s: &mut Session,
    scene: &mut Scene,
    gpu: &mut Gpu,
    fonts: &mut FontContext,
    layout: &mut LayoutContext<usize>,
    scale: f64,
) {
    paint_page(s, scene, gpu, fonts, layout, scale, Surface::Editor);
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Surface {
    Editor,
    Export,
}

pub(crate) fn paint_page(
    s: &mut Session,
    scene: &mut Scene,
    gpu: &mut Gpu,
    fonts: &mut FontContext,
    layout: &mut LayoutContext<usize>,
    scale: f64,
    surface: Surface,
) {
    let camera = Camera {
        origin: s.camera.origin,
        scale: s.camera.scale * scale,
    };
    let drawing = s.link_drawing([
        f64::from(scene.width()) / scale,
        f64::from(scene.height()) / scale,
    ]);
    let shape = s.selected_shape();
    let mut inline = std::mem::take(&mut s.inline);
    inline.caret = None;
    let composition = inline.composition.take();
    let committed = |id| {
        s.style_preview
            .as_ref()
            .filter(|p| p.id == id)
            .map(|p| &p.runs)
            .or_else(|| s.runs.get(&id))
            .map_or(&[][..], Vec::as_slice)
    };
    let marked_runs = s.editing.and_then(|id| {
        Some(crate::folio::rich_text::replace(
            committed(id),
            s.notes.get(&id)?,
            composition.as_deref()?,
            s.text_selection.clone(),
        ))
    });
    let spans = |id| {
        marked_runs
            .as_deref()
            .filter(|_| s.editing == Some(id))
            .unwrap_or_else(|| committed(id))
    };
    // Allow the widest stroke and arrowhead to cross the viewport edge.
    let margin = 16. * scale + 14. * camera.scale;
    let viewport =
        Rect::new(0., 0., scene.width().into(), scene.height().into()).inflate(margin, margin);
    let extra = s
        .transformed_bounds()
        .filter_map(|(id, b)| {
            let [x, y] = camera.screen([b.x0, b.y0]);
            viewport
                .overlaps(Rect::new(
                    x,
                    y,
                    x + b.width() * camera.scale,
                    y + b.height() * camera.scale,
                ))
                .then_some(id)
        })
        .collect();
    s.board.paint_with(
        scene,
        camera,
        crate::scene::PaintOptions {
            selection: s
                .selected
                .filter(|_| !s.interaction.armed && shape.is_none()),
            preview_size: s
                .style_preview
                .as_ref()
                .and_then(|p| p.bounds.map(|b| (p.id, b))),
            extra,
            margin,
        },
        |_, scene, c| {
            if surface == Surface::Editor {
                marks::paper(scene, c, scale);
            } else {
                scene.set_paint(Color::from_rgb8(250, 250, 248));
                scene.fill_rect(&Rect::new(
                    0.,
                    0.,
                    scene.width().into(),
                    scene.height().into(),
                ));
            }
            drawing.paint_lines(scene, c, scale)
        },
        |scene, id, bounds| {
            let (bounds, angle) = if let Some(pose) = s.multi.preview.get(&id) {
                (pose.screen(camera).rect, pose.angle)
            } else if let Some(d) = s.transform.filter(|d| d.id == id && s.multi.ids.is_empty()) {
                (d.current.screen(camera).rect, d.current.angle)
            } else {
                (bounds, s.angles.get(&id).copied().unwrap_or(0.))
            };
            let rotation = Affine::rotate_about(angle, bounds.center());
            if let Some(media) = s.media.get(&id) {
                scene.set_transform(rotation);
                if let Some(size) = gpu.image_size(id) {
                    media.paint(scene, id, bounds, size);
                } else if surface == Surface::Export {
                    crate::export::placeholder(scene, media.kind, bounds);
                } else {
                    scene.set_paint(Color::from_rgb8(217, 220, 228));
                    scene.fill_rect(&bounds);
                }
                scene.reset_transform();
                return true;
            }
            if let Some(m) = s.multi.strokes.get(&id).or_else(|| s.marks.get(&id))
                && !matches!(m, Mark::Text)
            {
                let style = s
                    .style_preview
                    .as_ref()
                    .filter(|p| p.id == id)
                    .map(|p| p.style)
                    .or_else(|| s.styles.get(&id).copied())
                    .unwrap_or_else(|| Style::for_tool(m.tool()));
                scene.set_transform(rotation);
                if shape.is_some_and(|(selected, _)| selected == id)
                    && let Some(path) = m.ink_path(bounds, camera.scale)
                {
                    crate::link_paint::highlight_path(
                        scene,
                        &path,
                        f64::from(style.width) * scale,
                        scale,
                    );
                }
                m.paint(scene, bounds, camera.scale, scale, style);
                scene.reset_transform();
                let editing = s.editing == Some(id);
                if editing || s.notes.contains_key(&id) {
                    let text = s.notes.get(&id).map_or("", String::as_str);
                    let text = if editing {
                        composition.as_deref().unwrap_or(text)
                    } else {
                        text
                    };
                    draw_text(
                        scene,
                        &mut gpu.resources,
                        fonts,
                        layout,
                        Label {
                            text,
                            style,
                            spans: spans(id),
                            tool: m.tool(),
                            rotation,
                            input: editing.then_some((&mut inline, s.camera.scale)),
                        },
                        bounds,
                        camera.scale,
                    );
                }
                return true;
            }
            let Some(text) = s.notes.get(&id) else {
                return false;
            };
            let plain = s.marks.contains_key(&id);
            let style = s
                .style_preview
                .as_ref()
                .filter(|p| p.id == id)
                .map(|p| p.style)
                .or_else(|| s.styles.get(&id).copied())
                .unwrap_or_else(|| Style::for_tool(if plain { Tool::Text } else { Tool::Note }));
            let editing = s.editing == Some(id);
            let mut clipped = false;
            if !plain {
                let fold = note_fold(bounds, scale);
                let sheet = paint_note(scene, bounds, fold, style, rotation);
                // At low zoom the fold can reach inside the scaled text area.
                // Clip to the paper without rewrapping the label during zoom.
                let size = [bounds.width(), bounds.height()].map(|v| v / camera.scale);
                let [w, _] = style.label_area(Tool::Note, size);
                if fold > bounds.width() - w * camera.scale {
                    scene.push_clip_path(&sheet);
                    clipped = true;
                }
                scene.reset_transform();
            }
            let text = if editing {
                composition.as_deref().unwrap_or(text)
            } else if text.is_empty() && surface == Surface::Editor {
                if plain { "Text" } else { "Note" }
            } else {
                text
            };
            if editing || !text.is_empty() {
                draw_text(
                    scene,
                    &mut gpu.resources,
                    fonts,
                    layout,
                    Label {
                        text,
                        style,
                        spans: spans(id),
                        tool: if plain { Tool::Text } else { Tool::Note },
                        rotation,
                        input: editing.then_some((&mut inline, s.camera.scale)),
                    },
                    bounds,
                    camera.scale,
                );
            }
            if clipped {
                scene.pop_clip();
            }
            true
        },
    );
    inline.composition = composition;
    s.inline = inline;
    if surface == Surface::Export || camera.scale >= 0.15 {
        for line in &drawing.lines {
            crate::link_paint::paint_label(scene, &mut gpu.resources, fonts, layout, line, camera);
        }
    }
    if surface == Surface::Export {
        return;
    }
    drawing.paint_controls(scene, camera, scale);
    s.paint_selection(scene, camera, scale);
    if let Some((id, pose)) = shape {
        if let Some([a, b]) = s.stroke_ends(id, pose) {
            if a != b {
                for p in [a, b] {
                    let [x, y] = camera.screen([p.x, p.y]);
                    crate::link_paint::endpoint(scene, (x, y).into(), scale);
                }
            }
        } else {
            pose.screen(camera).paint_controls(scene, scale);
        }
    }
    if let Some(d) = &s.draft {
        if d.paint_morph(scene, camera, scale, s.defaults[&d.tool]) {
            return;
        }
        let (r, mark, style, angle) = d.geometry(0, s.defaults[&d.tool]);
        let [x, y] = camera.screen(r.origin);
        let [w, h] = r.size.map(|v| v * camera.scale);
        let bounds = Rect::new(x, y, x + w, y + h);
        if let Some(m) = mark
            && !matches!(m, Mark::Text)
        {
            scene.set_transform(Affine::rotate_about(angle, bounds.center()));
            m.paint(scene, bounds, camera.scale, scale, style);
            scene.reset_transform();
        } else {
            if d.tool == Tool::Note {
                paint_note(
                    scene,
                    bounds,
                    note_fold(bounds, scale),
                    style,
                    Affine::IDENTITY,
                );
            }
            scene.set_paint(Color::from_rgb8(55, 111, 206));
            scene.set_stroke(crate::drawing::kurbo::Stroke::new(1.5 * scale));
            scene.stroke_rect(&bounds);
        }
    }
}

fn note_fold(bounds: Rect, device_scale: f64) -> f64 {
    // Keep the fold in screen points. The nearest connection sockets are
    // one quarter of the way along the bottom and right edges.
    (18. * device_scale).min(bounds.width().min(bounds.height()) * 0.25)
}

fn paint_note(
    scene: &mut Scene,
    bounds: Rect,
    fold: f64,
    style: Style,
    rotation: Affine,
) -> BezPath {
    if fold > 0. {
        // Shear the shadow back under the paper along both edges. Leave room
        // for the blur at the pinned end and bound the effect on large sheets.
        let [w, h] =
            [bounds.width(), bounds.height()].map(|side| (side - 1.5 * fold).min(10. * fold));
        let lift = Affine::translate((bounds.x1 + 0.14 * fold, bounds.y1 + 0.30 * fold));
        let taper = Affine::new([1., 0.09, 0.10, 1., 0., 0.]);
        scene.set_transform(rotation * lift * taper);
        scene.set_paint(Color::from_rgba8(25, 27, 38, 58));
        scene.fill_blurred_rounded_rect(
            &Rect::new(-w, -h, 0., 0.),
            (1.45 * fold) as f32,
            (0.24 * fold) as f32,
        );
    }
    scene.set_transform(rotation);
    let paper = style.note_paper();
    let mut sheet = BezPath::new();
    sheet.move_to((bounds.x0, bounds.y0));
    sheet.line_to((bounds.x1, bounds.y0));
    sheet.line_to((bounds.x1, bounds.y1 - fold));
    sheet.line_to((bounds.x1 - fold, bounds.y1));
    sheet.line_to((bounds.x0, bounds.y1));
    sheet.close_path();
    scene.set_paint(Style::rgba(paper.fill, 100));
    scene.fill_path(&sheet);
    let mut corner = BezPath::new();
    corner.move_to((bounds.x1 - fold, bounds.y1 - fold));
    corner.line_to((bounds.x1, bounds.y1 - fold));
    corner.line_to((bounds.x1 - fold, bounds.y1));
    corner.close_path();
    scene.set_paint(Style::rgba(paper.fold, 100));
    scene.fill_path(&corner);
    sheet
}

struct Label<'a> {
    text: &'a str,
    spans: &'a [crate::folio::rich_text::Run],
    style: Style,
    tool: Tool,
    rotation: Affine,
    input: Option<(&'a mut crate::inline::Inline, f64)>,
}

fn draw_text(
    scene: &mut Scene,
    resources: &mut crate::drawing::Resources,
    fonts: &mut FontContext,
    layout: &mut LayoutContext<usize>,
    Label {
        text,
        spans,
        style,
        tool,
        rotation,
        input,
    }: Label<'_>,
    bounds: Rect,
    scale: f64,
) {
    let mut lines = style.layout_text(fonts, layout, text, spans);
    let [w, h] = style.label_area(tool, [bounds.width() / scale, bounds.height() / scale]);
    lines.break_all_lines(Some(w as f32));
    let area = Rect::from_center_size(bounds.center(), (w * scale, h * scale));
    let clip = if tool == Tool::Text { bounds } else { area };
    let line_height = lines
        .lines()
        .next()
        .map_or(0., |line| f64::from(line.metrics().line_height));
    let top = if tool == Tool::Text {
        0.
    } else {
        style.label_offset(h, f64::from(lines.height()), line_height)
    };
    let (offset, runs, editor) = if let Some((state, zoom)) = input {
        let y = state.position(lines, text, top, [w, h], zoom);
        (y, state.layout(), Some(&*state))
    } else {
        (top, &lines, None)
    };
    let origin = (area.x0, area.y0 + offset * scale);
    scene.set_transform(rotation);
    scene.push_clip_rect(&clip);
    scene.set_transform(rotation * Affine::translate(origin) * Affine::scale(scale));
    if let Some(state) = editor {
        state.decorations(scene, text);
    }

    for line in runs.lines() {
        // A large glyph may still be visible with its baseline outside the clip.
        if origin.1 + f64::from(line.metrics().block_min_coord) * scale >= clip.y1 {
            break;
        }
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(run) = item else {
                continue;
            };
            let style = match run.style().brush {
                0 => style,
                index => spans[index - 1].face.apply(style, tool),
            };
            scene.set_paint(if tool.is_shape() {
                Style::rgba(style.label_color(), 100)
            } else {
                style.ink()
            });
            let glyphs = run.positioned_glyphs().map(|g| glifo::Glyph {
                id: g.id,
                x: g.x,
                y: g.y,
            });
            let coords: Vec<_> = run
                .run()
                .normalized_coords()
                .iter()
                .map(|coord| coord.to_bits())
                .collect();
            let _ = scene
                .glyph_run(resources, run.run().font())
                .font_size(run.run().font_size())
                .normalized_coords(&coords)
                .fill_glyphs(glyphs);
            if style.underline || style.strikethrough {
                let metrics = run.run().font_metrics();
                let mut rule = |offset: f32, width: f32| {
                    let y = run.baseline() - offset;
                    let half = width.max(run.run().font_size() / 24.) * 0.5;
                    scene.fill_rect(&Rect::new(
                        run.offset().into(),
                        (y - half).into(),
                        (run.offset() + run.advance()).into(),
                        (y + half).into(),
                    ));
                };
                if style.underline {
                    rule(metrics.underline_offset, metrics.underline_size);
                }
                if style.strikethrough {
                    rule(metrics.strikethrough_offset, metrics.strikethrough_size);
                }
            }
        }
    }
    scene.reset_transform();
    scene.pop_clip();
}

// A hydrated document gets a fresh editor, but the viewer keeps its own camera.
#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_copy_camera(target: *mut Canvas, source: *const Canvas) {
    if !target.is_null() && !source.is_null() && !std::ptr::eq(target, source) {
        unsafe {
            (*target).session.camera = (*source).session.camera;
            (*target).session.size = (*source).session.size;
        }
    }
}

#[cfg(test)]
#[path = "page_compatibility.rs"]
mod page_compatibility;

#[cfg(test)]
mod tests {
    use super::*;

    /// Read the same synthetic document as aven-web/folio-api/tests/viewer.mjs.
    /// Render without editor chrome or a window for direct pixel comparisons.
    #[test]
    #[ignore = "requires Metal and AVEN_VIEWER_CAPTURE"]
    fn check_viewer_fixture() {
        let folder = std::path::PathBuf::from(std::env::var_os("AVEN_VIEWER_CAPTURE").unwrap());
        let bytes = std::fs::read(folder.join("fixture.json")).unwrap();
        let mut session = Session::open(Some(&bytes)).unwrap();
        session.size = [crate::WIDTH.into(), crate::HEIGHT.into()];
        session.fit();
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut fonts = FontContext::new();
        let mut layout = LayoutContext::new();
        for percent in [100, 50, 150] {
            session.set_zoom(f64::from(percent) / 100.);
            paint_folio(
                &mut session,
                &mut scene,
                &mut gpu,
                &mut fonts,
                &mut layout,
                1.,
            );
            gpu.submit(&scene).unwrap();
            let frame = gpu.pixels().unwrap();
            std::fs::write(folder.join(format!("native-{percent}.rgba")), frame).unwrap();
        }
    }

    #[test]
    #[ignore = "requires Metal"]
    fn check_metal_media_rotation_and_crop() {
        use crate::media::{Media, MediaKind};
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut fonts = FontContext::new();
        let mut layout = LayoutContext::new();
        let mut session = Session::open(None).unwrap();
        let mut m = Media {
            kind: MediaKind::Image,
            source: "00112233-4455-6677-8899-AABBCCDDEEFF.png".into(),
            name: "Image".into(),
            width: 200,
            height: 200,
            crop: [0., 0., 1., 1.],
            turns: 0,
            flipped: false,
        };
        let wide = Rect::new(0., 0., 300., 100.);
        assert_eq!(m.cover(wide, [200, 100]), Rect::new(0., -25., 300., 125.));
        m.turns = 1;
        assert_eq!(m.cover(wide, [200, 100]), Rect::new(0., -250., 300., 350.));
        m.turns = 0;
        session.media_change(0, m.clone()).unwrap();
        let pixels: Vec<u8> = (0..64)
            .flat_map(|i| {
                if i % 8 < 4 {
                    [255, 0, 0, 255]
                } else {
                    [0, 0, 255, 255]
                }
            })
            .collect();
        gpu.image(1, 8, 8, &pixels).unwrap();
        let mut render = |s: &mut Session| {
            paint_folio(s, &mut scene, &mut gpu, &mut fonts, &mut layout, 1.);
            gpu.submit(&scene).unwrap();
            let data = gpu.pixels().unwrap();
            let red = |x: usize, y: usize| data[(y * usize::from(crate::WIDTH) + x) * 4];
            [red(350, 250), red(450, 250), red(350, 350), red(450, 350)]
        };
        assert_eq!(render(&mut session), [255, 0, 255, 0]);
        assert!(session.begin_transform([512., 400.]));
        session.update_transform([300., 412.], true, false).unwrap();
        assert_eq!(render(&mut session), [255, 255, 0, 0]);
        session.cancel();
        assert_eq!(render(&mut session), [255, 0, 255, 0]);
        m.turns = 1;
        session.media_change(1, m.clone()).unwrap();
        assert_eq!(render(&mut session), [255, 255, 0, 0]);
        m.crop = [0., 0.5, 1., 0.5];
        session.media_change(1, m).unwrap();
        assert_eq!(render(&mut session), [0, 0, 0, 0]);
    }

    #[test]
    #[ignore = "requires Metal"]
    fn check_inline_glyphs_and_caret_at_zoom() {
        use crate::style::{Align, Font, VerticalAlign};
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut fonts = FontContext::new();
        let mut context = LayoutContext::new();
        let mut render = |s: &mut Session, device: f64| {
            paint_folio(s, &mut scene, &mut gpu, &mut fonts, &mut context, device);
            gpu.submit(&scene).unwrap();
            gpu.pixels().unwrap()
        };
        for (tool, align, vertical, font, angle, zoom, device) in [
            (
                Tool::Diamond,
                Align::Center,
                VerticalAlign::Middle,
                Font::Sans,
                0.,
                1.25,
                2.,
            ),
            (
                Tool::Note,
                Align::Right,
                VerticalAlign::Bottom,
                Font::Serif,
                -0.32,
                0.73,
                2.,
            ),
            (
                Tool::Text,
                Align::Left,
                VerticalAlign::Top,
                Font::Mono,
                0.25,
                1.7,
                1.,
            ),
            (
                Tool::Ellipse,
                Align::Center,
                VerticalAlign::Top,
                Font::Rounded,
                0.,
                0.24,
                2.,
            ),
        ] {
            let mut s = Session::open(None).unwrap();
            s.place(tool, [80., 60.]);
            s.drag([380., 260.]).unwrap();
            s.commit().unwrap();
            s.camera.scale = zoom;
            s.format(
                None,
                Style {
                    align,
                    vertical,
                    font,
                    bold: true,
                    italic: true,
                    underline: true,
                    size: 22,
                    ..Style::for_tool(tool)
                },
            )
            .unwrap();
            if angle != 0. {
                s.angles.insert(1, angle);
            }
            for text in [
                "ololo",
                "A🦀B\nFolio",
                "One\nTwo\nThree\nFour\nFive\nSix\nSeven",
            ] {
                s.text(text).unwrap();
                let saved = s.save();
                let before = render(&mut s, device);
                s.edit_text(true);
                let end = text.encode_utf16().count();
                s.inline.selection = end..end;
                assert!(render(&mut s, device) == before, "{zoom} changed on focus");
                let [x, y, _, h] = s.inline.caret.unwrap();
                assert!(h > 0.);
                if text == "ololo" {
                    let [i, len, _] = s.inline.hit(text, x, y + h / 2., 1).unwrap();
                    assert_eq!((i, len), (end, 0));
                    s.inline.selection = 0..end;
                    assert!(render(&mut s, device) != before);
                    s.inline.selection = end..end;
                    s.inline.marked = 0..1;
                    s.inline.composition = Some("仮".to_owned());
                    assert!(render(&mut s, device) != before);
                }
                s.edit_text(false);
                assert!(render(&mut s, device) == before, "{zoom} changed on blur");
                assert_eq!(s.save(), saved);
            }
            s.text("Mixed faces").unwrap();
            let plain = render(&mut s, device);
            s.edit_text(true);
            s.select_text(1, 4);
            let mut label: Style = serde_json::from_value(
                serde_json::from_slice::<serde_json::Value>(&s.status()).unwrap()["style"].clone(),
            )
            .unwrap();
            if tool.is_shape() {
                label.text_color = Some(0xee1166);
            } else {
                label.color = 0xee1166;
            }
            label.font = Font::Charter;
            label.size = 27;
            label.strikethrough = true;
            s.format(None, label).unwrap();
            let mixed = render(&mut s, device);
            assert!(plain != mixed);
            s.edit_text(false);
            assert!(mixed == render(&mut s, device));
            s.edit_text(true);
            assert!(mixed == render(&mut s, device));
        }
    }

    #[test]
    #[ignore = "requires Metal"]
    fn check_stroke_highlight_follows_ink() {
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut s = Session::open(None).unwrap();
        s.place(Tool::Pen, [100., 100.]);
        s.drag([220., 100.]).unwrap();
        s.drag([220., 220.]).unwrap();
        s.commit().unwrap();
        let mut render = |s: &mut Session| {
            paint_folio(
                s,
                &mut scene,
                &mut gpu,
                &mut FontContext::new(),
                &mut LayoutContext::new(),
                1.,
            );
            gpu.submit(&scene).unwrap();
            gpu.pixels().unwrap()
        };
        let selected = render(&mut s);
        s.clear_selection();
        let normal = render(&mut s);
        let changed = |x: usize, y: usize| {
            let i = (y * usize::from(crate::WIDTH) + x) * 4;
            normal[i..i + 4] != selected[i..i + 4]
        };
        assert!(changed(100, 100) && changed(220, 220));
        assert!(changed(155, 103) && changed(223, 160));
        assert!(!(90..112).any(|x| (120..230).any(|y| changed(x, y))));
    }

    #[test]
    #[ignore = "requires Metal"]
    fn check_stroke_zoom() {
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        // Keep each test stroke long enough to measure away from its ends.
        // The black sections cover exactly 23 logical points on either display.
        for zoom in [0.01, 0.18, 1., 4.] {
            let mut s = Session::open(None).unwrap();
            for (tool, y, height) in [
                (Tool::Pen, 80.5, 0.),
                (Tool::Arrow, 150.5, 0.),
                (Tool::Rectangle, 210., 80.),
            ] {
                s.format(
                    Some(tool),
                    Style {
                        color: 0,
                        width: 23,
                        ..Style::for_tool(tool)
                    },
                )
                .unwrap();
                s.place(tool, [40. / zoom, y / zoom]);
                s.drag([570. / zoom, (y + height) / zoom]).unwrap();
                s.commit().unwrap();
            }
            for x in [40., 500.] {
                s.place(Tool::Ellipse, [x / zoom, 310.5 / zoom]);
                s.drag([(x + 60.) / zoom, 370.5 / zoom]).unwrap();
                s.commit().unwrap();
            }
            assert!(s.connect([100. / zoom, 340.5 / zoom]).unwrap());
            let link = s.selected.unwrap();
            s.change_link(
                link,
                Some(crate::folio::links::Appearance {
                    color: 0,
                    width: 23,
                    ..Default::default()
                }),
                false,
            )
            .unwrap();
            s.selected = None;
            let saved = s.save();
            s.zoom([0., 0.], zoom);
            for device in [1., 2.] {
                paint_folio(
                    &mut s,
                    &mut scene,
                    &mut gpu,
                    &mut FontContext::new(),
                    &mut LayoutContext::new(),
                    device,
                );
                gpu.submit(&scene).unwrap();
                let frame = gpu.pixels().unwrap();
                let d = device as usize;
                for y in [80, 150, 221, 340] {
                    let pixels = ((y - 20) * d..(y + 20) * d)
                        .filter(|row| frame[(row * usize::from(crate::WIDTH) + 300 * d) * 4] < 125)
                        .count();
                    assert_eq!(pixels, 23 * d, "zoom {zoom}, device {device}, row {y}");
                }
                assert_eq!(s.save(), saved);
            }
        }
    }

    #[test]
    #[ignore = "requires Metal"]
    fn check_rotated_diamond_selection() {
        let mut s = Session::open(None).unwrap();
        s.place(Tool::Diamond, [160., 100.]);
        s.drag([640., 660.]).unwrap();
        s.commit().unwrap();
        s.angles.insert(1, -0.49);
        s.place(Tool::Pen, [760., 680.]);
        s.drag([1080., 180.]).unwrap();
        assert!(s.draft.as_mut().unwrap().recognize(1.));
        s.commit().unwrap();
        s.format(
            None,
            Style {
                width: 23,
                ..Style::for_tool(Tool::Pen)
            },
        )
        .unwrap();
        s.select_at([400., 380.], true);
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        paint_folio(
            &mut s,
            &mut scene,
            &mut gpu,
            &mut FontContext::new(),
            &mut LayoutContext::new(),
            1.,
        );
        gpu.submit(&scene).unwrap();
        let frame = gpu.pixels().unwrap();
        // The top-left handle lies at the two contour extrema.
        let x = (400. - 240. * 0.49_f64.cos()).round() as usize;
        let y = (380. - 280. * 0.49_f64.cos()).round() as usize;
        let at = (y * usize::from(crate::WIDTH) + x) * 4;
        assert_eq!(frame[at..at + 3], [255, 255, 255]);
        if let Some(path) = std::env::var_os("AVEN_BOUNDS_RGBA") {
            std::fs::write(path, frame).unwrap();
        }
    }

    #[test]
    #[ignore = "requires a Metal device"]
    fn check_metal_note_pixels() {
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut fonts = FontContext::new();
        let mut layout = LayoutContext::new();
        let mut session = Session::open(None).unwrap();
        session.add(true).unwrap();
        session.text("Native note").unwrap();
        session.selected = None;
        paint_folio(
            &mut session,
            &mut scene,
            &mut gpu,
            &mut fonts,
            &mut layout,
            1.,
        );
        gpu.submit(&scene).unwrap();
        let frame = gpu.pixels().unwrap();
        let mut ink = 0;
        let mut paper = 0;
        for pixel in frame.chunks_exact(4) {
            if pixel[0] < 120 {
                ink += 1;
            }
            if pixel[..3] == [255, 229, 151] {
                paper += 1;
            }
        }
        assert!(ink > 100, "expected visible text, got {ink} dark pixels");
        assert!(
            paper > 30000,
            "expected visible note, got {paper} yellow pixels"
        );
    }

    #[test]
    #[ignore = "requires Metal"]
    fn check_copy_preview_keeps_original() {
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut fonts = FontContext::new();
        let mut layout = LayoutContext::new();
        let mut render = |s: &mut Session| {
            paint_folio(s, &mut scene, &mut gpu, &mut fonts, &mut layout, 1.);
            gpu.submit(&scene).unwrap();
            gpu.pixels().unwrap()
        };
        let mut s = Session::open(None).unwrap();
        s.place(Tool::Note, [100., 100.]);
        s.drag([300., 300.]).unwrap();
        s.commit().unwrap();
        s.text("Remember").unwrap();
        let before = render(&mut s);
        assert!(s.select_at([170., 160.], false));
        s.begin_copy([170., 160.]).unwrap();
        s.drag([470., 160.]).unwrap();
        let preview = render(&mut s);
        for x in [200, 500] {
            let i = 4 * (200 * usize::from(crate::WIDTH) + x);
            assert_eq!(preview[i..i + 3], [255, 229, 151]);
        }
        assert!(before != preview);
        s.cancel();
        assert!(render(&mut s) == before);
    }

    #[test]
    #[ignore = "requires Metal"]
    fn check_note_corner_shadow() {
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut fonts = FontContext::new();
        let mut layout = LayoutContext::new();
        let mut render = |s: &mut Session, device| {
            paint_folio(s, &mut scene, &mut gpu, &mut fonts, &mut layout, device);
            gpu.submit(&scene).unwrap();
            gpu.pixels().unwrap()
        };
        let mut s = Session::open(None).unwrap();
        for (start, end, paper, angle, text) in [
            ([42., 46.], [258., 214.], 0, 0., "Field notes"),
            ([340., 48.], [560., 224.], 3, 0.18, "Ideas"),
            ([155., 265.], [315., 345.], 5, -0.10, "Sketches"),
        ] {
            s.place(Tool::Note, start);
            s.drag(end).unwrap();
            s.commit().unwrap();
            s.text(text).unwrap();
            s.format(
                None,
                Style {
                    fill: crate::style::NOTE_PAPERS[paper].fill,
                    ..Style::for_tool(Tool::Note)
                },
            )
            .unwrap();
            s.angles.insert(s.selected.unwrap(), angle);
        }
        s.selected = None;
        for zoom in [1., 0.18] {
            s.zoom([0., 0.], zoom / s.camera.scale);
            let mut empty = Session::open(None).unwrap();
            empty.zoom([0., 0.], zoom);
            for device in [1., 2.] {
                let blank = render(&mut empty, device);
                let frame = render(&mut s, device);
                let shade = |x: f64, y: f64| {
                    let i = 4
                        * ((y * device) as usize * usize::from(crate::WIDTH)
                            + (x * device) as usize);
                    i16::from(blank[i]) - i16::from(frame[i])
                };
                let fold = (42. * zoom).min(18.);
                let x = 258. * zoom - 1.4 * fold;
                let y = 214. * zoom;
                let near = shade(x, y + 0.12 * fold);
                let far = shade(x, y + 0.55 * fold);
                assert!(
                    near > 10 && near > far && far >= 0,
                    "zoom {zoom}, device {device}, near {near}, far {far}"
                );
                assert_eq!(shade(x, y + fold), 0);
                assert_eq!(shade(42. * zoom + 1., y + 1.), 0);
                assert_eq!(shade(42. * zoom - 2., 46. * zoom - 2.), 0);

                // The lift follows the lilac note's rotated bottom edge.
                let turn = Affine::rotate_about(0.18, (450. * zoom, 136. * zoom));
                let point = turn
                    * crate::drawing::kurbo::Point::new(
                        560. * zoom - 1.4 * fold,
                        224. * zoom + 0.16 * fold,
                    );
                assert!(shade(point.x, point.y) > 8);
            }
        }
    }

    #[test]
    #[ignore = "requires Metal"]
    fn check_note_fold_zoom() {
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut fonts = FontContext::new();
        let mut layout = LayoutContext::new();
        let mut s = Session::open(None).unwrap();
        // Keep the same lower right corner in view through the zoom sweep.
        s.place(Tool::Note, [-9800., -9800.]);
        s.drag([200., 200.]).unwrap();
        for draft in [true, false] {
            if !draft {
                s.commit().unwrap();
                s.selected = None;
            }
            let saved = s.save();
            for zoom in [0.01, 0.18, 1., 4.] {
                s.zoom([200., 200.], zoom / s.camera.scale);
                for device in [1., 2.] {
                    paint_folio(
                        &mut s,
                        &mut scene,
                        &mut gpu,
                        &mut fonts,
                        &mut layout,
                        device,
                    );
                    gpu.submit(&scene).unwrap();
                    let frame = gpu.pixels().unwrap();
                    let d = device as usize;
                    let pixel = |x: usize, y: usize| {
                        let index = 4 * (y * usize::from(crate::WIDTH) + x);
                        &frame[index..index + 3]
                    };
                    // Locate the inside corner of the gold triangle on both axes.
                    for (x, y, color) in [
                        (182 * d, 182 * d, [232, 185, 83]),
                        (182 * d - 1, 182 * d, [255, 229, 151]),
                        (182 * d, 182 * d - 1, [255, 229, 151]),
                    ] {
                        assert_eq!(
                            pixel(x, y),
                            color,
                            "draft {draft}, zoom {zoom}, device {device}"
                        );
                    }
                }
                assert_eq!(s.save(), saved);
            }
        }
        assert_eq!(note_fold(Rect::new(0., 0., 40., 28.), 2.), 7.);

        // At low zoom the paper cutout crosses the text inset. The dotted
        // canvas behind it must look the same with or without a label.
        s.zoom([200., 200.], 0.18 / s.camera.scale);
        let mut render = |s: &mut Session| {
            paint_folio(s, &mut scene, &mut gpu, &mut fonts, &mut layout, 1.);
            gpu.submit(&scene).unwrap();
            gpu.pixels().unwrap()
        };
        let blank = render(&mut s);
        s.selected = Some(1);
        s.text("Heavy label").unwrap();
        s.format(
            None,
            Style {
                align: crate::style::Align::Right,
                vertical: crate::style::VerticalAlign::Bottom,
                size: 48,
                bold: true,
                ..Style::for_tool(Tool::Note)
            },
        )
        .unwrap();
        s.selected = None;
        let labeled = render(&mut s);
        assert!(labeled != blank);
        for x in 183..200 {
            for y in 383 - x..200 {
                let i = 4 * (y * usize::from(crate::WIDTH) + x);
                assert_eq!(&blank[i..i + 4], &labeled[i..i + 4]);
            }
        }
    }

    #[test]
    #[ignore = "requires Metal"]
    fn check_resized_note_controls_and_text() {
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut s = Session::open(None).unwrap();
        s.place(Tool::Note, [420., 200.]);
        s.drag([640., 400.]).unwrap();
        s.commit().unwrap();
        s.text("Field notes\nA winding trail past the old orchard and down to the lake.")
            .unwrap();
        assert!(s.begin_transform([640., 400.]));
        s.update_transform([720., 340.], false, false).unwrap();
        let mut render = |s: &mut Session| {
            paint_folio(
                s,
                &mut scene,
                &mut gpu,
                &mut FontContext::new(),
                &mut LayoutContext::new(),
                1.,
            );
            gpu.submit(&scene).unwrap();
            gpu.pixels().unwrap()
        };
        let frame = render(&mut s);
        for (x, y) in [
            (420, 200),
            (570, 200),
            (720, 200),
            (720, 270),
            (720, 340),
            (570, 340),
            (420, 340),
            (420, 270),
        ] {
            let at = (y * usize::from(crate::WIDTH) + x) * 4;
            assert_eq!(frame[at..at + 3], [255, 255, 255]);
        }
        s.commit().unwrap();
        assert!(frame == render(&mut s));
        let id = s.selected.unwrap();
        let original = s.save();
        s.edit_text(true);
        for paper in crate::style::NOTE_PAPERS {
            s.preview_style(
                id,
                Style {
                    fill: paper.fill,
                    ..Style::for_tool(Tool::Note)
                },
            )
            .unwrap();
            let pixels = render(&mut s);
            for (x, y, color) in [(500, 320, paper.fill), (706, 326, paper.fold)] {
                let index = (y * usize::from(crate::WIDTH) + x) * 4;
                assert_eq!(
                    &pixels[index..index + 3],
                    &color.to_be_bytes()[1..],
                    "{}",
                    paper.name
                );
            }
        }
        s.clear_style_preview(id);
        s.edit_text(false);
        assert_eq!(s.save(), original);
        assert!(render(&mut s) == frame);
        let rows = |pixels: &[u8]| {
            let ink = pixels
                .chunks_exact(4)
                .enumerate()
                .filter(|(_, pixel)| pixel[0] < 100 && pixel[1] < 80 && pixel[2] < 80)
                .map(|(i, _)| i / usize::from(crate::WIDTH));
            (ink.clone().min().unwrap(), ink.max().unwrap())
        };
        let top = rows(&frame);
        let mut positions = vec![top];
        for vertical in [
            crate::style::VerticalAlign::Middle,
            crate::style::VerticalAlign::Bottom,
        ] {
            s.format(
                None,
                Style {
                    vertical,
                    ..Style::for_tool(Tool::Note)
                },
            )
            .unwrap();
            positions.push(rows(&render(&mut s)));
        }
        let [top, middle, bottom] = positions[..] else {
            unreachable!()
        };
        assert!(top.0 < middle.0 && middle.0 < bottom.0);
        assert!((top.0 + bottom.0).abs_diff(2 * middle.0) <= 2);
        assert!((214..224).contains(&top.0) && (316..326).contains(&bottom.1));
        assert!(s.begin_transform([730., 190.]));
        s.update_transform([746., 281.], true, false).unwrap();
        let rotated = render(&mut s);
        assert!(frame != rotated);
        s.commit().unwrap();
        assert!(rotated == render(&mut s));
        if let Some(path) = std::env::var_os("AVEN_NOTE_TRANSFORM_RGBA") {
            std::fs::write(path, rotated).unwrap();
        }
        s.selected = None;
        assert!(render(&mut s) == render(&mut Session::open(Some(&s.save())).unwrap()));
    }

    #[test]
    #[ignore = "requires a Metal device"]
    fn check_metal_paper_and_tools() {
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut fonts = FontContext::new();
        let mut layout = LayoutContext::new();
        let mut s = Session::open(None).unwrap();
        s.snap = true;
        for (tool, x, y) in [
            (Tool::Text, 240., 120.),
            (Tool::Rectangle, 240., 264.),
            (Tool::Ellipse, 552., 264.),
            (Tool::Diamond, 864., 264.),
            (Tool::Note, 240., 456.),
            (Tool::Card, 528., 456.),
        ] {
            s.place(tool, [x, y]);
            s.commit().unwrap();
            if tool == Tool::Text {
                s.text("Field notes").unwrap();
            }
            if tool == Tool::Note {
                s.text("Try the coastal route before sunset.").unwrap();
            }
        }
        for x in [432., 744.] {
            s.place(Tool::Arrow, [x, 336.]);
            s.drag([x + 96., 336.]).unwrap();
            s.commit().unwrap();
        }
        s.place(Tool::Pen, [260., 181.]);
        for i in 1..=105 {
            s.drag([260. + i as f64, 181. - (i as f64 * 0.03).sin() * 7.])
                .unwrap();
        }
        s.commit().unwrap();
        s.selected = None;
        paint_folio(&mut s, &mut scene, &mut gpu, &mut fonts, &mut layout, 1.);
        gpu.submit(&scene).unwrap();
        let frame = gpu.pixels().unwrap();
        let pixel = |x: usize, y: usize| {
            let i = (y * usize::from(crate::WIDTH) + x) * 4;
            &frame[i..i + 3]
        };
        for x in [24, 48] {
            for y in [24, 48] {
                assert!(pixel(x, y)[0] < 240);
            }
        }
        assert_eq!(pixel(36, 36), [250, 250, 248]);
        assert_eq!(pixel(300, 310), [205, 226, 255]);
        assert_eq!(pixel(620, 310), [191, 235, 217]);
        assert_eq!(pixel(936, 336), [255, 213, 193]);
        assert!(pixel(480, 336)[0] < 100);
        if let Some(path) = std::env::var_os("AVEN_FOLIO_RGBA") {
            std::fs::write(path, frame).unwrap();
        }
    }

    #[test]
    #[ignore = "requires a Metal device"]
    fn check_live_measurements() {
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut fonts = FontContext::new();
        let mut layout = LayoutContext::new();
        let mut render = |s: &mut Session| {
            paint_folio(s, &mut scene, &mut gpu, &mut fonts, &mut layout, 1.);
            gpu.submit(&scene).unwrap();
            gpu.pixels().unwrap()
        };
        for tool in [
            Tool::Pen,
            Tool::Arrow,
            Tool::Rectangle,
            Tool::Ellipse,
            Tool::Diamond,
        ] {
            let mut s = Session::open(None).unwrap();
            s.place(tool, [120., 120.]);
            s.drag([480., 360.]).unwrap();
            s.commit().unwrap();
            let id = s.selected.unwrap();
            let name = serde_json::to_string(&tool).unwrap();
            let base = Style::for_tool(tool);
            for style in [
                Style { width: 23, ..base },
                Style {
                    opacity: 25,
                    ..base
                },
                Style { radius: 65, ..base },
            ] {
                if style.radius != base.radius && !matches!(tool, Tool::Rectangle | Tool::Diamond) {
                    continue;
                }
                s.format(None, base).unwrap();
                let saved = s.save();
                let original = render(&mut s);
                s.preview_style(id, style).unwrap();
                let preview = render(&mut s);
                assert!(preview != original, "unchanged preview {name} {style:?}");
                assert_eq!(s.save(), saved);
                s.clear_style_preview(id);
                assert!(render(&mut s) == original, "cancel {name}");
                s.preview_style(id, style).unwrap();
                s.format(None, style).unwrap();
                assert!(render(&mut s) == preview, "commit {name} {style:?}");
            }
        }
        let mut s = Session::open(None).unwrap();
        for x in [100., 620.] {
            s.place(Tool::Rectangle, [x, 120.]);
            s.commit().unwrap();
        }
        s.arm(false);
        s.connect([170., 180.]).unwrap();
        let id = s.selected.unwrap();
        let mut stroke = s.details().unwrap().style;
        let saved = s.save();
        let original = render(&mut s);
        stroke.width = 23;
        s.change_link(id, Some(stroke.clone()), true).unwrap();
        let preview = render(&mut s);
        assert!(preview != original);
        assert_eq!(s.save(), saved);
        s.change_link(id, None, true).unwrap();
        assert!(render(&mut s) == original);
        s.change_link(id, Some(stroke.clone()), true).unwrap();
        s.change_link(id, Some(stroke), false).unwrap();
        assert!(render(&mut s) == preview);
    }

    #[test]
    #[ignore = "requires a Metal device"]
    fn check_metal_formatting_and_inline_parity() {
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut fonts = FontContext::new();
        let mut layout = LayoutContext::new();
        let mut session = Session::open(None).unwrap();
        let mut render = |s: &mut Session| {
            paint_folio(s, &mut scene, &mut gpu, &mut fonts, &mut layout, 1.);
            gpu.submit(&scene).unwrap();
            gpu.pixels().unwrap()
        };
        let label = Style {
            size: 32,
            align: crate::style::Align::Right,
            font: crate::style::Font::Serif,
            color: 0x982843,
            ..Style::for_tool(Tool::Text)
        };
        session.place(Tool::Rectangle, [240., 320.]);
        session.drag([496., 496.]).unwrap();
        session.commit().unwrap();
        session
            .format(
                None,
                Style {
                    color: 0x155766,
                    fill: 0x00a69c,
                    fill_opacity: 50,
                    radius: 48,
                    width: 6,
                    ..Style::for_tool(Tool::Rectangle)
                },
            )
            .unwrap();
        let shape_id = session.selected.unwrap();
        let old = session.styles[&shape_id];
        let before = render(&mut session);
        let sample = (385 * usize::from(crate::WIDTH) + 352) * 4;
        session
            .preview_style(
                shape_id,
                Style {
                    fill: 0x8934f2,
                    fill_opacity: 100,
                    ..old
                },
            )
            .unwrap();
        assert_eq!(&render(&mut session)[sample..sample + 3], &[137, 52, 242]);
        session.clear_style_preview(shape_id);
        assert_eq!(render(&mut session), before);
        session.place(Tool::Pen, [600., 320.]);
        session.drag([950., 320.]).unwrap();
        session.commit().unwrap();
        session
            .format(
                None,
                Style {
                    color: 0xff0000,
                    opacity: 50,
                    width: 16,
                    ..Style::for_tool(Tool::Pen)
                },
            )
            .unwrap();
        session.place(Tool::Text, [240., 150.]);
        session.drag([520., 244.]).unwrap();
        session.commit().unwrap();
        session.text("Folio").unwrap();
        session.format(None, label).unwrap();
        let saved = session.save();
        let pixels = render(&mut session);
        let at = |x: usize, y: usize| {
            let i = (y * usize::from(crate::WIDTH) + x) * 4;
            &pixels[i..i + 3]
        };
        assert_eq!(at(244, 325), [250, 250, 248]);
        assert_eq!(at(360, 320), [21, 87, 102]);
        assert!((120..=130).contains(&at(353, 402)[0]));
        assert!((120..=130).contains(&at(700, 326)[1]));
        assert_eq!(at(700, 332), [250, 250, 248]);
        let ink = |frame: &[u8], lo, hi| {
            (165..230)
                .flat_map(|y| (lo..hi).map(move |x| (y * usize::from(crate::WIDTH) + x) * 4))
                .filter(|&i| frame[i + 1] < 110 && frame[i] > 100)
                .count()
        };
        assert!(ink(&pixels, 400, 505) > 100);
        assert_eq!(ink(&pixels, 258, 390), 0);
        let id = session.selected.unwrap();
        session.preview_size(id, 64).unwrap();
        assert!(ink(&render(&mut session), 258, 390) > 100);
        session.preview_size(id, 0).unwrap();
        assert_eq!(render(&mut session), pixels);
        session.edit_text(true);
        assert!(render(&mut session) == pixels);
        session.edit_text(false);
        assert_eq!(session.save(), saved);
        for font in [
            crate::style::Font::Sans,
            crate::style::Font::Serif,
            crate::style::Font::Mono,
            crate::style::Font::Rounded,
        ] {
            let base = Style { font, ..label };
            session.format(None, base).unwrap();
            let normal = render(&mut session);
            for emphasis in [
                Style { bold: true, ..base },
                Style {
                    italic: true,
                    ..base
                },
                Style {
                    underline: true,
                    ..base
                },
                Style {
                    strikethrough: true,
                    ..base
                },
            ] {
                session.format(None, emphasis).unwrap();
                let styled = render(&mut session);
                assert!(normal != styled, "no visible change for {emphasis:?}");
                if emphasis.underline || emphasis.strikethrough {
                    assert!(ink(&styled, 400, 505) > ink(&normal, 400, 505));
                }
            }
        }
        if let Some(path) = std::env::var_os("AVEN_STYLE_RGBA") {
            std::fs::write(path, pixels).unwrap();
        }
    }
    #[test]
    #[ignore = "requires Metal"]
    fn check_shape_transforms() {
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut fonts = FontContext::new();
        let mut layout = LayoutContext::new();
        let mut render = |s: &mut Session| {
            paint_folio(s, &mut scene, &mut gpu, &mut fonts, &mut layout, 1.);
            gpu.submit(&scene).unwrap();
            gpu.pixels().unwrap()
        };
        let mut s = Session::open(None).unwrap();
        for (x, tool, name) in [
            (70., Tool::Rectangle, "Start"),
            (490., Tool::Ellipse, "Review"),
            (910., Tool::Diamond, "Ready?"),
        ] {
            s.place(tool, [x, 110.]);
            s.drag([x + 300., 300.]).unwrap();
            s.commit().unwrap();
            s.format(
                None,
                Style {
                    width: 16,
                    size: 24,
                    ..Style::for_tool(tool)
                },
            )
            .unwrap();
            s.text(name).unwrap();
            s.selected = None;
            let frame = render(&mut s);
            let pixel = |x: f64, y: usize| {
                let i = (y * usize::from(crate::WIDTH) + x as usize) * 4;
                &frame[i..i + 3]
            };
            for y in [104, 106, 108] {
                assert_eq!(pixel(x + 150., y), [250, 250, 248]);
            }
            let rgb = Style::for_tool(tool).color.to_be_bytes();
            // The full 16 units run inward. The diamond's sloping top meets
            // the centerline deeper than the flat edge of a rectangle.
            assert_eq!(pixel(x + 150., 124), &rgb[1..]);
            assert_ne!(pixel(x + 150., 143), &rgb[1..]);
            s.place(tool, [x, 460.]);
            s.drag([x + 300., 650.]).unwrap();
            s.commit().unwrap();
            s.format(
                None,
                Style {
                    width: 6,
                    size: 22,
                    ..Style::for_tool(tool)
                },
            )
            .unwrap();
            s.text(name).unwrap();
            assert!(s.begin_transform([x + 310., 450.]));
            s.update_transform([x + 340., 544.], true, false).unwrap();
            s.commit().unwrap();
        }
        s.selected = Some(4);
        let frame = render(&mut s);
        if let Some(path) = std::env::var_os("AVEN_TRANSFORM_RGBA") {
            std::fs::write(path, frame).unwrap();
        }
        s.selected = None;
        assert!(render(&mut s) == render(&mut Session::open(Some(&s.save())).unwrap()));
    }

    #[test]
    #[ignore = "requires Metal"]
    fn check_shape_labels() {
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut fonts = FontContext::new();
        let mut layout = LayoutContext::new();
        let mut s = Session::open(None).unwrap();
        let mut render = |s: &mut Session| {
            paint_folio(s, &mut scene, &mut gpu, &mut fonts, &mut layout, 1.);
            gpu.submit(&scene).unwrap();
            gpu.pixels().unwrap()
        };
        for (tool, x, text) in [
            (Tool::Rectangle, 40., "Project plan"),
            (Tool::Ellipse, 440., "Review\nchanges"),
            (Tool::Diamond, 840., "Approved?"),
        ] {
            s.place(tool, [x, 80.]);
            s.drag([x + 360., 332.]).unwrap();
            s.commit().unwrap();
            let empty = render(&mut s);
            s.text(text).unwrap();
            let labeled = render(&mut s);
            s.edit_text(true);
            assert!(render(&mut s) == labeled);
            s.edit_text(false);
            assert!(render(&mut s) == labeled);
            let changed: Vec<_> = empty
                .chunks_exact(4)
                .zip(labeled.chunks_exact(4))
                .enumerate()
                .filter(|(_, (a, b))| a != b)
                .map(|(i, _)| (i % usize::from(crate::WIDTH), i / usize::from(crate::WIDTH)))
                .collect();
            assert!(changed.len() > 50);
            for axis in [0, 1] {
                let coords = changed.iter().map(|&(x, y)| [x, y][axis]);
                let mid = (coords.clone().min().unwrap() + coords.max().unwrap()) / 2;
                assert!(mid.abs_diff([x as usize + 180, 206][axis]) <= 5);
            }
            let base = Style::for_tool(tool);
            let [_, h] = base.label_area(tool, [360., 252.]);
            for (vertical, edge) in [
                (crate::style::VerticalAlign::Top, 206. - h / 2.),
                (crate::style::VerticalAlign::Bottom, 206. + h / 2.),
            ] {
                s.format(None, Style { vertical, ..base }).unwrap();
                let aligned = render(&mut s);
                let mut rows = empty
                    .chunks_exact(4)
                    .zip(aligned.chunks_exact(4))
                    .enumerate()
                    .filter(|(_, (a, b))| a != b)
                    .map(|(i, _)| (i / usize::from(crate::WIDTH)) as f64);
                let outer = match vertical {
                    crate::style::VerticalAlign::Top => rows.next(),
                    _ => rows.next_back(),
                }
                .unwrap();
                assert!((outer - edge).abs() < 10., "{vertical:?} {outer} vs {edge}");
            }
            s.format(None, base).unwrap();
            assert!(render(&mut s) == labeled);
            s.place(tool, [x, 405.]);
            s.drag([x + 360., 657.]).unwrap();
            s.commit().unwrap();
            s.format(
                None,
                Style {
                    fill: 0x242832,
                    size: 26,
                    ..Style::for_tool(tool)
                },
            )
            .unwrap();
            s.text(text).unwrap();
        }
        let data = s.save();
        s.selected = None;
        let pixels = render(&mut s);
        assert_eq!(render(&mut Session::open(Some(&data)).unwrap()), pixels);
        if let Some(path) = std::env::var_os("AVEN_SHAPE_RGBA") {
            std::fs::write(path, pixels).unwrap();
        }

        // A partial first line should paint inside the fixed label area only.
        let mut s = Session::open(None).unwrap();
        for (tool, x) in [
            (Tool::Rectangle, 40.),
            (Tool::Ellipse, 440.),
            (Tool::Diamond, 840.),
        ] {
            s.place(tool, [x, 80.]);
            s.drag([x + 360., 164.]).unwrap();
            s.commit().unwrap();
            let empty = render(&mut s);
            let style = Style {
                size: 96,
                ..Style::for_tool(tool)
            };
            s.text("HELLO\nWORLD").unwrap();
            s.format(None, style).unwrap();
            let labeled = render(&mut s);
            let [w, h] = style.label_area(tool, [360., 84.]);
            let mut count = 0;
            for (i, (a, b)) in empty
                .chunks_exact(4)
                .zip(labeled.chunks_exact(4))
                .enumerate()
            {
                if a == b {
                    continue;
                }
                let px = (i % usize::from(crate::WIDTH)) as f64 + 0.5;
                let py = (i / usize::from(crate::WIDTH)) as f64 + 0.5;
                assert!((px - x - 180.).abs() <= w / 2. + 0.5);
                assert!((py - 122.).abs() <= h / 2. + 0.5);
                count += 1;
            }
            assert!(count > 50);
        }
        if let Some(path) = std::env::var_os("AVEN_CLIPPED_RGBA") {
            std::fs::write(path, render(&mut s)).unwrap();
        }
    }

    #[test]
    #[ignore = "requires a Metal device"]
    fn check_metal_rotated_connection() {
        let mut s = Session::open(None).unwrap();
        for (tool, origin, end) in [
            (Tool::Rectangle, [120., 110.], [500., 330.]),
            (Tool::Diamond, [750., 350.], [1050., 650.]),
        ] {
            s.place(tool, origin);
            s.drag(end).unwrap();
            s.commit().unwrap();
        }
        s.selected = Some(1);
        assert!(s.connect([825., 425.]).unwrap());
        let mut line = s.link_drawing(s.size).lines.remove(0);
        line.details.style.width = 4;
        s.change_link(line.id, Some(line.details.style), false)
            .unwrap();
        let mid = line.route.vertices[1].lerp(line.route.vertices[2], 0.5);
        assert!(s.begin([mid.x, mid.y]));
        s.drag([mid.x + 60., mid.y]).unwrap();
        assert!(s.commit().unwrap());
        s.selected = Some(2);
        assert!(s.begin_transform([1060., 340.]));
        s.update_transform([1100., 560.], false, false).unwrap();
        s.commit().unwrap();
        let mut s = Session::open(Some(&s.save())).unwrap();
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        paint_folio(
            &mut s,
            &mut scene,
            &mut gpu,
            &mut FontContext::new(),
            &mut LayoutContext::new(),
            1.,
        );
        gpu.submit(&scene).unwrap();
        let frame = gpu.pixels().unwrap();
        let dark = |x: usize, y: usize| frame[(y * usize::from(crate::WIDTH) + x) * 4] < 120;
        // The old diagonal cut across the space below the horizontal run.
        assert!(dark(825, 220));
        assert!((920..940).any(|x| dark(x, 315)));
        assert!(!(780..880).any(|x| dark(x, 315)));
        if let Some(path) = std::env::var_os("AVEN_ROTATED_LINK_RGBA") {
            std::fs::write(path, frame).unwrap();
        }
    }

    #[test]
    #[ignore = "requires a Metal device"]
    fn check_metal_large_curve() {
        use crate::folio::links::Appearance;
        let mut s = Session::open(None).unwrap();
        s.place(Tool::Rectangle, [300., 200.]);
        s.drag([1700., 1400.]).unwrap();
        s.commit().unwrap();
        s.place(Tool::Diamond, [1900., 1800.]);
        s.drag([2900., 3000.]).unwrap();
        s.commit().unwrap();
        s.selected = None;
        s.arm(true);
        s.connect([1700., 800.]).unwrap();
        assert!(s.connect([2025., 2550.]).unwrap());
        s.change_link(
            3,
            Some(Appearance {
                smooth: true,
                width: 16,
                ..Default::default()
            }),
            false,
        )
        .unwrap();
        s.angles.insert(2, -std::f64::consts::FRAC_PI_4);
        s.camera.scale = 0.18;
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        paint_folio(
            &mut s,
            &mut scene,
            &mut gpu,
            &mut FontContext::new(),
            &mut LayoutContext::new(),
            1.,
        );
        gpu.submit(&scene).unwrap();
        let frame = gpu.pixels().unwrap();
        let ink = |x: usize, y: usize| frame[(y * usize::from(crate::WIDTH) + x) * 4] < 120;
        // Leave space for the turn past the lower corner of the source.
        assert!((316..380).any(|x| ink(x, 252)));
        assert!((515..650).any(|y| ink(340, y)));
        if let Some(path) = std::env::var_os("AVEN_LARGE_CURVE_RGBA") {
            std::fs::write(path, frame).unwrap();
        }
    }

    #[test]
    #[ignore = "requires a Metal device"]
    fn check_metal_selection() {
        let mut s = Session::open(None).unwrap();
        for (x, tool) in [
            (200., Tool::Rectangle),
            (530., Tool::Ellipse),
            (870., Tool::Note),
        ] {
            s.place(tool, [x, 250.]);
            s.drag([x + 210., 420.]).unwrap();
            s.commit().unwrap();
            s.text("Folio").unwrap();
        }
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut render = |s: &mut Session| {
            paint_folio(
                s,
                &mut scene,
                &mut gpu,
                &mut FontContext::new(),
                &mut LayoutContext::new(),
                1.,
            );
            gpu.submit(&scene).unwrap();
            gpu.pixels().unwrap()
        };
        let clear = render(&mut s);
        s.select_at([172., 170.], false);
        s.drag([957., 390.]).unwrap();
        let area = render(&mut s);
        assert!(area != clear);
        s.commit().unwrap();
        assert_eq!(s.multi.ids.len(), 3);
        s.group_selection(true).unwrap();
        assert!(s.begin_transform([1090., 240.]));
        s.update_transform([1090., 400.], true, false).unwrap();
        let preview = render(&mut s);
        assert!(preview != area);
        s.commit().unwrap();
        let frame = render(&mut s);
        if let Some(path) = std::env::var_os("AVEN_SELECTION_RGBA") {
            std::fs::write(path, &frame).unwrap();
        }
        s.clear_selection();
        let saved = s.save();
        assert!(render(&mut s) == render(&mut Session::open(Some(&saved)).unwrap()));
    }

    #[test]
    #[ignore = "requires a Metal device"]
    fn check_metal_pencil() {
        let mut s = Session::open(None).unwrap();
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut render = |s: &mut Session| {
            paint_folio(
                s,
                &mut scene,
                &mut gpu,
                &mut FontContext::new(),
                &mut LayoutContext::new(),
                1.,
            );
            gpu.submit(&scene).unwrap();
            gpu.pixels().unwrap()
        };
        s.format(
            Some(Tool::Pen),
            Style {
                width: 6,
                ..Style::for_tool(Tool::Pen)
            },
        )
        .unwrap();
        let oval = |x: f64, y: f64, h: f64| {
            (0..=100)
                .map(|i| {
                    let a = f64::from(i) * std::f64::consts::TAU / 100.;
                    let dx = (155. + 3. * (5. * a).cos()) * a.cos();
                    let dy = h * a.sin();
                    [x + 0.8 * dx - 0.6 * dy, y + 0.6 * dx + 0.8 * dy]
                })
                .collect::<Vec<_>>()
        };
        for points in [
            vec![[150., 260.], [330., 196.], [510., 140.]],
            oval(870., 200., 154.),
            oval(330., 558., 88.),
            vec![
                [750., 420.],
                [989., 424.],
                [990., 664.],
                [747., 665.],
                [750., 425.],
            ],
        ] {
            s.selected = None;
            s.place(Tool::Pen, points[0]);
            for &p in &points[1..] {
                s.drag(p).unwrap();
            }
            let raw = render(&mut s);
            assert!(s.draft.as_mut().unwrap().recognize(1.));
            let ink = s.defaults[&Tool::Pen];
            let mut frame_at = |t| {
                assert!(s.draft.as_mut().unwrap().set_morph(t, 1., ink));
                render(&mut s)
            };
            let start = frame_at(0.);
            let middle = frame_at(0.5);
            let preview = frame_at(1.);
            // Subdividing a segment can slightly change the antialiasing.
            let delta = |frame: &[u8]| -> usize {
                raw.iter()
                    .zip(frame)
                    .map(|(a, b)| usize::from(a.abs_diff(*b)))
                    .sum()
            };
            assert!(delta(&start) < delta(&middle));
            assert!(delta(&middle) < delta(&preview));
            s.commit().unwrap();
            let selected = s.selected.take();
            let committed = render(&mut s);
            assert!(preview == committed);
            s.selected = selected;
        }
        let frame = render(&mut s);
        if let Some(path) = std::env::var_os("AVEN_PENCIL_RGBA") {
            std::fs::write(path, &frame).unwrap();
        }
        let pixel = |x: usize, y: usize| frame[(y * usize::from(crate::WIDTH) + x) * 4];
        assert!(pixel(330, 200) < 100);
        for (x, y) in [(870, 200), (330, 558), (870, 540)] {
            assert_eq!(pixel(x, y), 250);
        }
        s.selected = None;
        assert!(render(&mut s) == render(&mut Session::open(Some(&s.save())).unwrap()));
    }

    #[test]
    #[ignore = "requires a Metal device"]
    fn check_metal_curve_rotation() {
        let mut s = Session::open(None).unwrap();
        for (i, degrees) in [0., 30., 45., 75., 105., 135., 165., -165., -90.]
            .into_iter()
            .enumerate()
        {
            let x = (i % 3) as f64 * 426.;
            let y = (i / 3) as f64 * 256.;
            let mut rect = |left, top, right, bottom| {
                s.place(Tool::Rectangle, [x + left, y + top]);
                s.drag([x + right, y + bottom]).unwrap();
                s.commit().unwrap();
                s.selected.unwrap()
            };
            let source = rect(28., 74., 114., 138.);
            let target = rect(269., 113., 363., 177.);
            s.selected = Some(source);
            s.arm(true);
            assert!(s.connect([x + 269., y + 145.]).unwrap());
            s.angles.insert(target, f64::to_radians(degrees));
        }
        s.selected = None;
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut render = |s: &mut Session| {
            paint_folio(
                s,
                &mut scene,
                &mut gpu,
                &mut FontContext::new(),
                &mut LayoutContext::new(),
                1.,
            );
            gpu.submit(&scene).unwrap();
            gpu.pixels().unwrap()
        };
        let frame = render(&mut s);
        if let Some(path) = std::env::var_os("AVEN_CURVE_ROTATION_RGBA") {
            std::fs::write(path, &frame).unwrap();
        }
        assert!(frame == render(&mut Session::open(Some(&s.save())).unwrap()));
    }

    #[test]
    #[ignore = "requires a Metal device"]
    fn check_arrow_at_ellipse() {
        use crate::folio::links::{Appearance, Tip};
        let mut s = Session::open(None).unwrap();
        for y in [420., 100.] {
            s.place(Tool::Ellipse, [450., y]);
            s.drag([750., y + 180.]).unwrap();
            s.commit().unwrap();
        }
        s.selected = None;
        s.arm(true);
        s.connect([450., 510.]).unwrap();
        assert!(s.connect([450., 190.]).unwrap());
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        for smooth in [false, true] {
            s.selected = Some(3);
            s.change_link(
                3,
                Some(Appearance {
                    smooth,
                    width: 12,
                    end: Tip::Arrow,
                    ..Default::default()
                }),
                false,
            )
            .unwrap();
            s.selected = None;
            paint_folio(
                &mut s,
                &mut scene,
                &mut gpu,
                &mut FontContext::new(),
                &mut LayoutContext::new(),
                1.,
            );
            gpu.submit(&scene).unwrap();
            let frame = gpu.pixels().unwrap();
            if let Some(path) = std::env::var_os("AVEN_ELLIPSE_RGBA") {
                std::fs::write(format!("{}-{smooth}", path.to_string_lossy()), &frame).unwrap();
            }
            let red = |x: usize, y: usize| frame[(y * usize::from(crate::WIDTH) + x) * 4];
            // Ink tapers to the socket. A 12 pt line through the head fills both flanks.
            let ink: Vec<_> = (176..205).filter(|&y| red(446, y) < 155).collect();
            assert!((2..=6).contains(&ink.len()), "{smooth} {ink:?}");
            if !smooth {
                assert!(red(446, 190) < 120 && red(422, 190) < 120);
            }
        }
    }

    #[test]
    #[ignore = "requires a Metal device"]
    fn check_connector_caps() {
        use crate::drawing::kurbo::{Point, Vec2};
        use crate::folio::links::{Appearance, Details, Drawing, Line, Pattern, Tip};
        use crate::routing::{Anchor, Route};

        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        scene.set_paint(Color::from_rgb8(255, 255, 255));
        scene.fill_rect(&Rect::new(0., 0., 1280., 768.));
        let mut drawing = Drawing::default();
        let anchor = |x, y, dx| Anchor {
            point: Point::new(x, y),
            normal: Vec2::new(dx, 0.),
            outward: Vec2::new(dx, 0.),
            bounds: Rect::new(x, y, x, y),
        };
        for (row, kind) in [Tip::Arrow, Tip::Diamond, Tip::Dot, Tip::Bar]
            .into_iter()
            .enumerate()
        {
            let y = 80. + row as f64 * 184.;
            for (col, pattern) in [Pattern::Solid, Pattern::Dashed, Pattern::Dotted]
                .into_iter()
                .enumerate()
            {
                let x = 60. + col as f64 * 420.;
                let smooth = col != 0;
                let bend = [[x + 160., y + 75.]];
                let route = Route::new(
                    anchor(x, y, 1.),
                    anchor(x + 320., y, -1.),
                    if smooth { &bend } else { &[] },
                    smooth,
                );
                let style = Appearance {
                    start: kind,
                    end: kind,
                    width: 16,
                    color: 0x39516d,
                    opacity: if col == 0 { 50 } else { 100 },
                    pattern,
                    smooth,
                    ..Default::default()
                };
                drawing.lines.push(Line {
                    id: 1,
                    route,
                    details: Details {
                        style,
                        ..Default::default()
                    },
                });
            }
        }
        drawing.paint_lines(
            &mut scene,
            Camera {
                origin: [0., 0.],
                scale: 1.,
            },
            1.,
        );
        gpu.submit(&scene).unwrap();
        let pixels = gpu.pixels().unwrap();
        if let Some(path) = std::env::var_os("AVEN_CAPS_RGBA") {
            std::fs::write(path, &pixels).unwrap();
        }
        let red = |x: usize, y: usize| pixels[4 * (y * usize::from(crate::WIDTH) + x)];
        for y in [80, 264, 448, 632] {
            // No protrusion beyond either socket or darker seam inside the cap.
            for x in [56, 383] {
                assert_eq!(red(x, y), 255);
            }
            for x in 63..377 {
                assert!(red(x, y).abs_diff(red(220, y)) < 3, "at {x}, {y}");
            }
        }
        // A dot should not merge with the base of the arrow.
        assert_eq!(red(935, 86), 255);
        assert_eq!(red(1184, 86), 255);
        for x in [63, 376] {
            assert_eq!(red(x, 85), 255);
            assert_eq!(red(x, 269), 255);
        }
    }

    #[test]
    #[ignore = "requires a Metal device"]
    fn check_metal_connectors() {
        use crate::folio::links::{Appearance, Pattern, Tip};
        let mut gpu = pollster::block_on(Gpu::offscreen(crate::WIDTH, crate::HEIGHT)).unwrap();
        let mut scene = Scene::new(crate::WIDTH, crate::HEIGHT);
        let mut fonts = FontContext::new();
        let mut layout = LayoutContext::new();
        let mut s = Session::open(None).unwrap();
        for (tool, p) in [
            (Tool::Rectangle, [100., 120.]),
            (Tool::Ellipse, [620., 260.]),
            (Tool::Diamond, [120., 510.]),
            (Tool::Rectangle, [940., 490.]),
        ] {
            s.place(tool, p);
            s.commit().unwrap();
        }
        for (from, to, smooth, label) in [
            (1, [704., 320.], false, "Review"),
            (3, [704., 320.], true, "Send feedback"),
            (2, [970., 550.], true, "Approved"),
        ] {
            s.selected = Some(from);
            s.arm(smooth);
            s.connect(to).unwrap();
            let style = Appearance {
                smooth,
                follow: smooth,
                label: label.into(),
                color: 0x364b74,
                width: 3,
                start: Tip::Dot,
                end: Tip::Arrow,
                pattern: if from == 3 {
                    Pattern::Dashed
                } else {
                    Pattern::Solid
                },
                ..Default::default()
            };
            s.change_link(s.selected.unwrap(), Some(style), false)
                .unwrap();
        }
        s.bend(1, [0.; 2]).unwrap();
        for phase in ["links", "targets"] {
            if phase == "targets" {
                s.selected = Some(1);
                s.arm(false);
                s.hover(Some([192., 514.]));
            }
            paint_folio(&mut s, &mut scene, &mut gpu, &mut fonts, &mut layout, 1.);
            gpu.submit(&scene).unwrap();
            let frame = gpu.pixels().unwrap();
            let dark = |x: usize, y: usize| frame[(y * usize::from(crate::WIDTH) + x) * 4] < 120;
            assert!(dark(342, 180));
            assert!((205..295).any(|y| dark(444, y)));
            if let Some(path) = std::env::var_os("AVEN_FOLIO_LINK_CAPTURE") {
                std::fs::write(
                    std::path::Path::new(&path).join(format!("{phase}.rgba")),
                    frame,
                )
                .unwrap();
            }
        }
    }
}
