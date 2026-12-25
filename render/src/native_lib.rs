use eidos_canvas as drawing;
mod collaboration;
pub mod export;
mod folio;
mod inline;
mod link_paint;
mod marks;
mod media;
mod morph;
mod native;
mod recognition;
mod routing;
mod scene;
mod style;
use eidos_canvas::{Gpu, Scene};
pub use scene::{Board, Camera};

#[cfg(test)]
const WIDTH: u16 = 1280;
#[cfg(test)]
const HEIGHT: u16 = 768;
