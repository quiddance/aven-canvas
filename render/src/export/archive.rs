//! The page is the entire asset index. There are no arbitrary archive paths,
//! entries to extract, compressed payloads or unreferenced attachment slots.
use super::{Error, MAX_PAGE, MediaKind, Output, Session, open};
use std::collections::BTreeMap;
use url::Url;

const MAGIC: &[u8] = b"AVENFOL";
const VERSION: u8 = 1;
const MIB: usize = 1024 * 1024;
pub const MAX_FILE: usize = 256 * MIB;
pub const MAX_ORIGINAL: usize = 128 * MIB;
pub const MAX_PREVIEW: usize = 12 * MIB;
const MAX_TITLE: usize = 4096;
const MAX_SUMMARY: usize = 16 * 1024;

#[derive(Debug, PartialEq)]
pub enum Asset {
    Original(Vec<u8>),
    /// Portable fields only. Never pass a platform cache or HTTP response.
    Link {
        url: String,
        summary: String,
        preview: Vec<u8>,
    },
}

#[derive(Debug)]
pub struct Package {
    pub title: String,
    pub page: Vec<u8>,
    pub assets: BTreeMap<String, Option<Asset>>,
}

fn web_url(value: &str) -> Result<Url, Error> {
    if value.len() > 4096 {
        return Err(Error::TooLarge);
    }
    let url = Url::parse(value).map_err(|_| Error::InvalidAsset)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || value.chars().any(char::is_control)
    {
        return Err(Error::InvalidAsset);
    }
    Ok(url)
}

fn references(session: &Session) -> Result<BTreeMap<&str, MediaKind>, Error> {
    use MediaKind::*;
    let mut sources = BTreeMap::new();
    for m in session.media.values() {
        let host = match m.kind {
            Image | Page | Video | Audio => {
                // The page validator already enforces UUID.extension for local
                // sources. Reserve the cache extension for typed links.
                if (m.kind != Page && m.source.to_ascii_lowercase().ends_with(".foliolink"))
                    || sources
                        .insert(m.source.as_str(), m.kind)
                        .is_some_and(|k| k != m.kind)
                {
                    return Err(Error::InvalidAsset);
                }
                continue;
            }
            Spotify => "open.spotify.com",
            Apple => "music.apple.com",
            Youtube => "www.youtube.com",
            Music => "music.youtube.com",
        };
        let url = web_url(&m.source)?;
        if url.scheme() != "https" || url.host_str() != Some(host) || url.port().is_some() {
            return Err(Error::InvalidAsset);
        }
    }
    // Avoid ambiguous filenames on case-insensitive volumes.
    let unique: std::collections::BTreeSet<_> =
        sources.keys().map(|s| s.to_ascii_lowercase()).collect();
    if unique.len() != sources.len() {
        return Err(Error::InvalidAsset);
    }
    Ok(sources)
}

fn portable_page(session: &mut Session) -> Vec<u8> {
    for m in session.media.values_mut() {
        // Older hosts may have used the full local path as the display name.
        if matches!(
            m.kind,
            MediaKind::Image | MediaKind::Video | MediaKind::Audio
        ) && let Some((_, name)) = m.name.rsplit_once(['/', '\\'])
        {
            m.name = name.to_owned();
        }
    }
    session.save()
}

fn field(out: &mut Vec<u8>, data: &[u8], limit: usize) -> Result<(), Error> {
    if data.len() > limit || out.len() + 4 + data.len() > MAX_FILE - 4 {
        return Err(Error::TooLarge);
    }
    // Reserve the trailer too. Otherwise a final four-byte append can
    // double a large package. Amortize growth for many small records.
    let needed = out.len() + 4 + data.len() + 4;
    if needed > out.capacity() {
        let target = needed
            .max(out.capacity() + out.capacity().min(MIB))
            .min(MAX_FILE);
        out.try_reserve_exact(target - out.len())
            .map_err(|_| Error::TooLarge)?;
    }
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    Ok(())
}

/// Resolve each referenced local source once, in byte order. Return None
/// only for missing data. Permission, read and cancellation errors propagate.
pub fn pack(
    title: &str,
    page: &[u8],
    mut resolve: impl FnMut(&str, MediaKind) -> Result<Option<Asset>, Error>,
) -> Result<Output, Error> {
    let mut session = open(page)?;
    let mut bytes = MAGIC.to_vec();
    bytes.push(VERSION);
    field(&mut bytes, title.as_bytes(), MAX_TITLE)?;
    field(&mut bytes, &portable_page(&mut session), MAX_PAGE)?;
    let mut missing = vec![];
    for (source, kind) in references(&session)? {
        match resolve(source, kind)? {
            None => {
                field(&mut bytes, &[], 0)?;
                missing.push(source.to_owned());
            }
            Some(Asset::Original(data)) if kind != MediaKind::Page && !data.is_empty() => {
                field(&mut bytes, &data, MAX_ORIGINAL)?;
            }
            Some(Asset::Link {
                url,
                summary,
                preview,
            }) if kind == MediaKind::Page => {
                web_url(&url)?;
                field(&mut bytes, url.as_bytes(), 4096)?;
                field(&mut bytes, summary.as_bytes(), MAX_SUMMARY)?;
                field(&mut bytes, &preview, MAX_PREVIEW)?;
            }
            _ => return Err(Error::InvalidAsset),
        }
    }
    bytes.extend_from_slice(&crc32fast::hash(&bytes).to_le_bytes());
    Ok(Output { bytes, missing })
}

fn take<'a>(input: &mut &'a [u8], limit: usize) -> Result<&'a [u8], Error> {
    let (length, rest) = input
        .split_first_chunk::<4>()
        .ok_or(Error::InvalidPackage)?;
    *input = rest;
    let len = u32::from_le_bytes(*length) as usize;
    if len > limit {
        return Err(Error::TooLarge);
    }
    input.split_off(..len).ok_or(Error::InvalidPackage)
}

fn string(data: &[u8]) -> Result<String, Error> {
    std::str::from_utf8(data)
        .map(str::to_owned)
        .map_err(|_| Error::InvalidPackage)
}

/// Validate the complete file before handing any data to the importing host.
/// CRC detects accidents. It does not establish who created a document.
pub fn unpack(bytes: &[u8]) -> Result<Package, Error> {
    if bytes.len() > MAX_FILE {
        return Err(Error::TooLarge);
    }
    let (body, crc) = bytes.split_last_chunk::<4>().ok_or(Error::InvalidPackage)?;
    let mut input = body.strip_prefix(MAGIC).ok_or(Error::InvalidPackage)?;
    if *input.split_off_first().ok_or(Error::InvalidPackage)? != VERSION {
        return Err(Error::UnsupportedVersion);
    }
    if crc32fast::hash(body) != u32::from_le_bytes(*crc) {
        return Err(Error::InvalidPackage);
    }
    let title = string(take(&mut input, MAX_TITLE)?)?;
    let mut session = open(take(&mut input, MAX_PAGE)?)?;
    let page = portable_page(&mut session);
    if page.len() > MAX_PAGE {
        return Err(Error::TooLarge);
    }
    let mut assets = BTreeMap::new();
    for (source, kind) in references(&session)? {
        let link = kind == MediaKind::Page;
        let first = take(&mut input, if link { 4096 } else { MAX_ORIGINAL })?;
        let payload = if first.is_empty() {
            None
        } else if link {
            let url = string(first)?;
            web_url(&url)?;
            Some(Asset::Link {
                url,
                summary: string(take(&mut input, MAX_SUMMARY)?)?,
                preview: take(&mut input, MAX_PREVIEW)?.to_vec(),
            })
        } else {
            Some(Asset::Original(first.to_vec()))
        };
        assets.insert(source.to_owned(), payload);
    }
    if !input.is_empty() {
        return Err(Error::InvalidPackage);
    }
    Ok(Package {
        title,
        page,
        assets,
    })
}
