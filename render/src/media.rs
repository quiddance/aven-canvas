//! Metadata only. Hosts own local originals, decoding and provider playback.
use crate::drawing::{
    Image, ImageSource, Scene, TextureId, TextureRegion,
    kurbo::{Affine, Rect},
};
use canvas_engine::{Id, Point};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Image,
    Page,
    Video,
    Audio,
    Youtube,
    Music,
    Apple,
    Spotify,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Media {
    pub kind: MediaKind,
    pub source: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub crop: [f64; 4],
    pub turns: u8,
    pub flipped: bool,
}

impl Media {
    pub fn size(&self) -> Point {
        [self.width.into(), self.height.into()]
    }
    pub fn valid(&self) -> bool {
        let [x, y, w, h] = self.crop;
        let source = &self.source;
        self.turns < 4
            && (1..=8192).contains(&self.width)
            && (1..=8192).contains(&self.height)
            && x >= 0.
            && y >= 0.
            && w >= 0.001
            && h >= 0.001
            && x + w <= 1.0000001
            && y + h <= 1.0000001
            && self.name.len() <= 1024
            && !source.is_empty()
            && source.len() <= 4096
            && match self.kind {
                MediaKind::Image | MediaKind::Page | MediaKind::Video | MediaKind::Audio => {
                    source.split_once('.').is_some_and(|(id, ext)| {
                        (self.kind != MediaKind::Page || ext == "foliolink")
                            && id.len() == 36
                            && id.bytes().enumerate().all(|(i, b)| {
                                if matches!(i, 8 | 13 | 18 | 23) {
                                    b == b'-'
                                } else {
                                    b.is_ascii_hexdigit()
                                }
                            })
                            && (1..=12).contains(&ext.len())
                            && ext.bytes().all(|b| b.is_ascii_alphanumeric())
                    })
                }
                _ => source.starts_with("https://"),
            }
    }

    // Preserve the proportions of the cropped, oriented source even while
    // a new poster is being prepared for the resized frame.
    pub(crate) fn cover(&self, bounds: Rect, texture: [u32; 2]) -> Rect {
        let [mut width, mut height] = texture.map(f64::from);
        if self.turns % 2 == 1 {
            std::mem::swap(&mut width, &mut height);
        }
        width *= self.crop[2];
        height *= self.crop[3];
        let scale = (bounds.width() / width).max(bounds.height() / height);
        Rect::from_center_size(bounds.center(), (width * scale, height * scale))
    }

    pub fn paint(&self, scene: &mut Scene, id: Id, bounds: Rect, texture: [u32; 2]) {
        let [x, y, w, h] = self.crop;
        let cover = self.cover(bounds, texture);
        let uv = Affine::translate((0.5, 0.5))
            * Affine::scale_non_uniform(if self.flipped { -1. } else { 1. }, 1.)
            * Affine::rotate(f64::from(self.turns) * std::f64::consts::FRAC_PI_2)
            * Affine::translate((-0.5, -0.5))
            * Affine::scale_non_uniform(1. / f64::from(texture[0]), 1. / f64::from(texture[1]));
        let transform = Affine::translate((cover.x0, cover.y0))
            * Affine::scale_non_uniform(cover.width() / w, cover.height() / h)
            * Affine::translate((-x, -y))
            * uv;
        scene.set_paint(Image {
            image: ImageSource::external_texture(TextureId(id.into()), TextureRegion::Full, true),
            sampler: Default::default(),
        });
        scene.set_paint_transform(transform);
        scene.fill_rect(&bounds);
        scene.reset_paint_transform();
    }
}

// The viewer only resolves canonical, already stored provider sources.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn media_player(kind: &str, source: &str) -> Option<String> {
    serde_json::to_string(&canvas_engine::provider::player(kind, source)?).ok()
}

// An empty expected kind selects paste normalization. For playback the
// host supplies the stored kind, so a mismatch cannot become a new player.
#[cfg(not(target_arch = "wasm32"))]
#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_provider(
    input: *const u8,
    len: usize,
    kind: *const u8,
    kind_len: usize,
    out: *mut u8,
    capacity: usize,
) -> usize {
    if input.is_null()
        || len > 4096
        || out.is_null()
        || kind_len > 8
        || (kind_len > 0 && kind.is_null())
    {
        return 0;
    }
    std::panic::catch_unwind(|| {
        let bytes = unsafe { std::slice::from_raw_parts(input, len) };
        let value = std::str::from_utf8(bytes).ok()?;
        let provider = if kind_len == 0 {
            canvas_engine::provider::link(value)?
        } else {
            let expected = unsafe { std::slice::from_raw_parts(kind, kind_len) };
            canvas_engine::provider::player(std::str::from_utf8(expected).ok()?, value)?
        };
        let result = serde_json::to_vec(&provider).ok()?;
        if result.len() > capacity {
            return None;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(result.as_ptr(), out, result.len());
        }
        Some(result.len())
    })
    .ok()
    .flatten()
    .unwrap_or_default()
}
