use super::{Error, MediaKind, Output, Session, encode, open};
use crate::{
    Gpu, Scene,
    drawing::{
        kurbo::{BezPath, Circle, Rect, Shape, Stroke},
        peniko::Color,
    },
    folio::links::Tip,
    link_paint::{label_layout, line_paint, tip_path},
    native::{Surface, paint_page},
};
use parley::{FontContext, LayoutContext};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Png,
    Pdf,
}

/// Same top-to-bottom premultiplied sRGB RGBA8 input as aven_folio_image.
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

const MAX_SIDE: u16 = 4096;
const MAX_TEXTURE_BYTES: usize = 128 * 1024 * 1024;

pub(super) fn frame(
    s: &Session,
    fonts: &mut FontContext,
    layout: &mut LayoutContext<usize>,
) -> Result<Rect, Error> {
    let ([x0, y0], [x1, y1]) = s.content_bounds().ok_or(Error::EmptyBoard)?;
    let mut bounds = Rect::new(x0, y0, x1, y1);
    for &connector in s.board.editor.document().connectors() {
        let line = s.line(connector);
        bounds = bounds.union(line.route.path.bounding_box());
        let style = &line.details.style;
        // A marker can extend beyond both objects on very short routes.
        // Use the same trimmed tangent and marker geometry as the painter.
        if style.start != Tip::None || style.end != Tip::None {
            let paint = line_paint(&line, 1.);
            for (kind, (point, angle)) in [style.start, style.end].into_iter().zip(paint.ends) {
                if let Some(marker) = tip_path(kind, point, angle, paint.width, paint.length) {
                    bounds = bounds.union(marker.bounding_box());
                }
            }
        }
        if !style.label.is_empty() && !style.follow {
            let text = label_layout(fonts, layout, &style.label);
            let (center, _) = line.route.at(line.route.length * line.details.position);
            bounds = bounds.union(Rect::from_center_size(
                center,
                (f64::from(text.width()) + 16., 24.),
            ));
        }
    }
    // Includes fixed-width strokes and the lifted corner shadow.
    Ok(bounds.inflate(40., 40.))
}

pub(super) fn viewport(bounds: Rect) -> ([u16; 2], f64) {
    let scale = (f64::from(MAX_SIDE) / bounds.width().max(bounds.height())).min(2.);
    let size = [bounds.width(), bounds.height()]
        .map(|d| (d * scale).ceil().clamp(2., MAX_SIDE.into()) as u16);
    (size, scale)
}

/// Render a committed snapshot in isolation. Only images and cached page
/// posters request pixels, by object ID. No player is opened or fetched.
pub fn render(
    page: &[u8],
    format: Format,
    mut resolve: impl FnMut(u32, &str, MediaKind) -> Result<Option<Pixels>, Error>,
) -> Result<Output, Error> {
    let mut session = open(page)?;
    let mut fonts = FontContext::new();
    let mut layout = LayoutContext::new();
    let bounds = frame(&session, &mut fonts, &mut layout)?;
    let ([width, height], scale) = viewport(bounds);
    // Keep the session at 100% so zoom-dependent geometry (in particular
    // connector clearance) agrees between measurement and paint.
    session.camera.origin = [bounds.x0, bounds.y0];
    let mut gpu = pollster::block_on(Gpu::offscreen(width, height)).map_err(Error::Graphics)?;
    let mut missing = BTreeSet::new();
    let mut budget = MAX_TEXTURE_BYTES;
    for (&id, item) in &session.media {
        if !matches!(item.kind, MediaKind::Image | MediaKind::Page) {
            continue;
        }
        let Some(pixels) = resolve(id, &item.source, item.kind)? else {
            missing.insert(item.source.clone());
            continue;
        };
        let Pixels {
            width,
            height,
            rgba,
        } = pixels;
        if !(1..=u32::from(MAX_SIDE)).contains(&width)
            || !(1..=u32::from(MAX_SIDE)).contains(&height)
            || rgba.len() != (width * height * 4) as usize
        {
            return Err(Error::InvalidAsset);
        }
        budget = budget.checked_sub(rgba.len()).ok_or(Error::TooLarge)?;
        gpu.image(id, width, height, &rgba)
            .map_err(Error::Graphics)?;
    }
    let mut scene = Scene::new(width, height);
    paint_page(
        &mut session,
        &mut scene,
        &mut gpu,
        &mut fonts,
        &mut layout,
        scale,
        Surface::Export,
    );
    gpu.submit(&scene).map_err(Error::Graphics)?;
    let rgba = gpu.pixels().map_err(Error::Graphics)?;
    let bytes = encode::encode(format, [width, height], &rgba)?;
    Ok(Output {
        bytes,
        missing: missing.into_iter().collect(),
    })
}

pub(crate) fn placeholder(scene: &mut Scene, kind: MediaKind, bounds: Rect) {
    use MediaKind::*;
    let missing = matches!(kind, Image | Page);
    let color = match kind {
        Image | Page => Color::from_rgb8(226, 230, 236),
        Audio | Apple | Music | Spotify => Color::from_rgb8(48, 64, 83),
        Video | Youtube => Color::from_rgb8(35, 39, 49),
    };
    scene.set_paint(color);
    scene.fill_rect(&bounds);
    let r = bounds.width().min(bounds.height()) * 0.21;
    if r < 1. {
        return;
    }
    let c = bounds.center();
    let mut path = BezPath::new();
    if missing {
        scene.set_paint(Color::from_rgb8(99, 110, 129));
        scene.set_stroke(Stroke::new(r * 0.1));
        scene.stroke_rect(&Rect::from_center_size(c, (2. * r, 1.6 * r)));
        path.move_to((c.x - r, c.y + 0.55 * r));
        path.line_to((c.x - 0.4 * r, c.y - 0.15 * r));
        path.line_to((c.x + 0.1 * r, c.y + 0.32 * r));
        path.line_to((c.x + 0.45 * r, c.y - 0.05 * r));
        path.line_to((c.x + r, c.y + 0.55 * r));
        scene.stroke_path(&path);
    } else {
        scene.set_paint(Color::from_rgba8(255, 255, 255, 45));
        scene.fill_path(&Circle::new(c, r).to_path(0.1));
        scene.set_paint(Color::from_rgb8(255, 255, 255));
        path.move_to((c.x - 0.3 * r, c.y - 0.48 * r));
        path.line_to((c.x + 0.52 * r, c.y));
        path.line_to((c.x - 0.3 * r, c.y + 0.48 * r));
        path.close_path();
        scene.fill_path(&path);
    }
}
