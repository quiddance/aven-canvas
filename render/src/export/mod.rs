//! Host-independent native export. The inputs are committed page bytes and
//! explicit asset callbacks. No editor, file system or service handles cross here.
mod archive;
mod encode;
mod raster;
#[cfg(test)]
mod tests;

use crate::folio::Session;
pub use crate::media::MediaKind;
pub use archive::{Asset, MAX_FILE, MAX_ORIGINAL, MAX_PREVIEW, Package, pack, unpack};
pub(crate) use raster::placeholder;
pub use raster::{Format, Pixels, render};

#[derive(Debug, PartialEq)]
pub enum Error {
    InvalidPage,
    UnsupportedVersion,
    InvalidPackage,
    InvalidAsset,
    TooLarge,
    EmptyBoard,
    Cancelled,
    Read,
    Graphics(String),
    Encoding,
}

/// Missing originals keep their frames in the drawing. Hosts can report them
/// explicitly, or cancel instead of writing a partial export.
#[derive(Debug)]
pub struct Output {
    pub bytes: Vec<u8>,
    pub missing: Vec<String>,
}

const MAX_PAGE: usize = 8 * 1024 * 1024;

fn open(page: &[u8]) -> Result<Session, Error> {
    if page.len() > MAX_PAGE {
        return Err(Error::TooLarge);
    }
    Session::open(Some(page)).ok_or(Error::InvalidPage)
}
