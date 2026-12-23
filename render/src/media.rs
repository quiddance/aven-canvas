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
