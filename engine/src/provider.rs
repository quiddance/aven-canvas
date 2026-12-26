//! Provider links are data. Only the embedding host navigates or plays media.
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Provider {
    pub kind: &'static str,
    pub source: String,
    pub url: String,
    pub name: &'static str,
    pub label: String,
    pub width: u16,
    pub height: u16,
    pub bar: u16,
}

fn token(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn decoded(value: &str) -> Option<String> {
    let value = percent_decode_str(value).decode_utf8().ok()?;
    (!value.contains(char::is_control)).then(|| value.into_owned())
}

fn query(fields: &str, key: &str) -> Option<String> {
    for pair in fields.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        if decoded(name)? == key {
            return decoded(value);
        }
    }
    None
}

/// Parse pasted links using a closed set of HTTPS authorities, path segments
/// and query fields. Tracking parameters never become part of a saved URL.
pub fn link(input: &str) -> Option<Provider> {
    let input = input.trim();
    if input.len() > 4096 || input.contains(char::is_control) {
        return None;
    }
    let (scheme, rest) = input.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let rest = rest.split('#').next()?;
    let (address, fields) = rest.split_once('?').unwrap_or((rest, ""));
    let (host, path) = address.split_once('/')?;
    let path = path
        .trim_end_matches('/')
        .split('/')
        .map(decoded)
        .collect::<Option<Vec<_>>>()?;
    if path
        .iter()
        .any(|s| s.is_empty() || s.contains(['/', '\\']) || matches!(s.as_str(), "." | ".."))
    {
        return None;
    }
    let path = path.iter().map(String::as_str).collect::<Vec<_>>();
    let provider = match host.to_ascii_lowercase().as_str() {
        host @ ("youtu.be" | "youtube.com" | "www.youtube.com" | "music.youtube.com"
        | "m.youtube.com") => youtube(host, &path, fields)?,
        "open.spotify.com" => spotify(&path)?,
        "music.apple.com" => apple(&path, fields)?,
        _ => return None,
    };
    (provider.source.len() <= 4096).then_some(provider)
}

/// A stored source must already be canonical and match the declared kind.
/// In particular, never navigate to the raw input of a normalization request.
pub fn player(kind: &str, source: &str) -> Option<Provider> {
    link(source).filter(|p| p.kind == kind && p.source == source)
}

fn youtube(host: &str, path: &[&str], fields: &str) -> Option<Provider> {
    let music = host == "music.youtube.com";
    let (kind, name, canonical) = if music {
        ("music", "YouTube Music", "music.youtube.com")
    } else {
        ("youtube", "YouTube", "www.youtube.com")
    };
    let (page, embed, label) = if host != "youtu.be" && path == ["playlist"] {
        let id = query(fields, "list").filter(|s| token(s))?;
        (
            format!("playlist?list={id}"),
            format!("videoseries?list={id}"),
            "Playlist",
        )
    } else {
        let id = if host == "youtu.be" {
            path.first()?.to_string()
        } else {
            match path {
                ["embed" | "shorts" | "live", id] => id.to_string(),
                ["watch"] => query(fields, "v")?,
                _ => return None,
            }
        };
        if id.len() != 11 || !token(&id) {
            return None;
        }
        (
            format!("watch?v={id}"),
            id,
            if music { "Track" } else { "Video" },
        )
    };
    Some(Provider {
        kind,
        name,
        label: label.into(),
        source: format!("https://{canonical}/{page}"),
        url: format!("https://www.youtube.com/embed/{embed}"),
        width: 432,
        height: 275,
        bar: 32,
    })
}

fn spotify(path: &[&str]) -> Option<Provider> {
    let [.., category, id] = path else {
        return None;
    };
    let height = match *category {
        "track" | "episode" | "show" => 184,
        "album" | "playlist" | "artist" => 384,
        _ => return None,
    };
    if !token(id) || id.len() != 22 {
        return None;
    }
    Some(Provider {
        kind: "spotify",
        name: "Spotify",
        label: category.to_string(),
        source: format!("https://open.spotify.com/{category}/{id}"),
        url: format!("https://open.spotify.com/embed/{category}/{id}"),
        width: 380,
        height,
        bar: 32,
    })
}

// Match the existing Foundation URLComponents path encoding. Separators
// are structural and have already been rejected within decoded segments.
const SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'[')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

fn apple(path: &[&str], fields: &str) -> Option<Provider> {
    let (country, category, slug, id) = match path {
        [country, category, id] => (*country, *category, None, *id),
        [country, category, slug, id] => (*country, *category, Some(*slug), *id),
        _ => return None,
    };
    if country.len() != 2
        || !country.bytes().all(|b| b.is_ascii_alphabetic())
        || !matches!(category, "song" | "album" | "playlist" | "music-video")
        || id.len() >= 150
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return None;
    }
    let mut tail = format!("/{country}/{category}/");
    if let Some(slug) = slug {
        tail.push_str(&utf8_percent_encode(slug, SEGMENT).to_string());
        tail.push('/');
    }
    tail.push_str(id);
    let song = query(fields, "i").filter(|s| token(s) && s.bytes().all(|b| b.is_ascii_digit()));
    if let Some(track) = &song {
        tail.push_str("?i=");
        tail.push_str(track);
    }
    Some(Provider {
        kind: "apple",
        name: "Apple Music",
        label: slug.map_or_else(|| category.to_owned(), |s| s.replace('-', " ")),
        source: format!("https://music.apple.com{tail}"),
        url: format!("https://embed.music.apple.com{tail}"),
        width: 400,
        height: if category == "song" || song.is_some() {
            223
        } else {
            498
        },
        bar: 48,
    })
}
