use super::*;
use parley::{FontContext, LayoutContext};
use serde_json::{Value, json};
use std::io::{Cursor, Read};

const V1: &[u8] = include_bytes!("../../fixtures/folio/v1.json");
const V2: &[u8] = include_bytes!("../../fixtures/folio/v2.json");
const V3: &[u8] = include_bytes!("../../fixtures/folio/v3.json");
const IMAGE: &str = "00000000-0000-4000-8000-000000000001.png";
const LINK: &str = "00000000-0000-4000-8000-000000000002.foliolink";

fn sample() -> Value {
    let mut page: Value = serde_json::from_slice(V3).unwrap();
    for (id, x, kind, source) in [
        (31, 210, "page", LINK),
        (
            32,
            370,
            "spotify",
            "https://open.spotify.com/track/0000000000000000000000",
        ),
    ] {
        page["drawing"]["rectangles"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":id, "size":[120,80], "origin":[x,320]}));
        let mut media = page["media"]["30"].clone();
        media["kind"] = json!(kind);
        media["source"] = json!(source);
        media["turns"] = json!(0);
        page["media"][id.to_string()] = media;
    }
    page
}

fn image() -> Asset {
    Asset::Original(vec![1, 2, 3, 4])
}

#[test]
fn page_versions_round_trip_and_repack_identically() {
    for source in [V1, V2, V3] {
        let out = pack("Board ✨", source, |_, _| Ok(Some(image()))).unwrap();
        assert!(out.missing.is_empty());
        let mut copy = unpack(&out.bytes).unwrap();
        assert_eq!(copy.title, "Board ✨");
        assert_eq!(copy.page, source.strip_suffix(b"\n").unwrap_or(source));
        let repacked = pack(&copy.title, &copy.page, |name, _| {
            Ok(copy.assets.remove(name).unwrap())
        })
        .unwrap();
        assert_eq!(out.bytes, repacked.bytes);
        assert!(copy.assets.is_empty());
    }
}

#[test]
fn only_referenced_originals_and_portable_link_fields_cross_the_boundary() {
    let mut p = sample();
    p["media"]["30"]["name"] = json!("/Users/example/private/Photo.png");
    p["drawing"]["rectangles"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":33,"origin":[0,500],"size":[120,80]}));
    p["media"]["33"] = p["media"]["30"].clone();
    let mut requested = vec![];
    let link = || Asset::Link {
        url: "https://example.org/page".into(),
        summary: "Snippet".into(),
        preview: vec![3, 2, 1],
    };
    let out = pack("Board", &serde_json::to_vec(&p).unwrap(), |name, kind| {
        requested.push(name.to_owned());
        Ok(Some(match (name, kind) {
            (IMAGE, MediaKind::Image) => image(),
            (LINK, MediaKind::Page) => link(),
            _ => panic!("unreferenced asset or player requested"),
        }))
    })
    .unwrap();
    assert_eq!(requested, [IMAGE, LINK]);
    let copy = unpack(&out.bytes).unwrap();
    assert_eq!(copy.assets[IMAGE], Some(image()));
    assert_eq!(copy.assets[LINK], Some(link()));
    let page: Value = serde_json::from_slice(&copy.page).unwrap();
    assert_eq!(page["media"]["30"]["name"], "Photo.png");
    assert!(!String::from_utf8_lossy(&out.bytes).contains("/Users/"));
    assert_eq!(page["media"]["32"], p["media"]["32"]);
    assert_eq!(page["runs"], p["runs"]);
    p["grants"] = json!({"actor":"private"});
    assert_eq!(
        pack("", &serde_json::to_vec(&p).unwrap(), |_, _| panic!()).unwrap_err(),
        Error::InvalidPage
    );
}

#[test]
fn omissions_are_explicit_and_distinct_from_failure() {
    let out = pack("", V3, |_, _| Ok(None)).unwrap();
    assert_eq!(out.missing, [IMAGE]);
    let copy = unpack(&out.bytes).unwrap();
    assert_eq!(copy.assets[IMAGE], None);
    assert_eq!(open(&copy.page).unwrap().media[&30].source, IMAGE);
    assert_eq!(
        pack("", V3, |_, _| Err(Error::Cancelled)).unwrap_err(),
        Error::Cancelled
    );
    assert_eq!(
        pack("", V3, |_, _| Err(Error::Read)).unwrap_err(),
        Error::Read
    );
    assert_eq!(
        pack("", V3, |_, _| Ok(Some(Asset::Original(vec![])))).unwrap_err(),
        Error::InvalidAsset
    );
}

#[test]
fn reject_corruption_extra_data_unknown_versions_and_oversize_fields() {
    let out = pack("", V3, |_, _| Ok(Some(image()))).unwrap();
    for n in 0..out.bytes.len() {
        assert!(unpack(&out.bytes[..n]).is_err());
    }
    let mut bytes = out.bytes.clone();
    bytes[7] += 1;
    assert_eq!(unpack(&bytes).unwrap_err(), Error::UnsupportedVersion);
    let mut bytes = out.bytes;
    bytes.truncate(bytes.len() - 4);
    let seal = |mut data: Vec<u8>| {
        data.extend_from_slice(&crc32fast::hash(&data).to_le_bytes());
        data
    };
    bytes.push(0);
    assert_eq!(
        unpack(&seal(bytes.clone())).unwrap_err(),
        Error::InvalidPackage
    );
    bytes[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(unpack(&seal(bytes)).unwrap_err(), Error::TooLarge);
    assert_eq!(
        pack("", &vec![0; MAX_PAGE + 1], |_, _| panic!()).unwrap_err(),
        Error::TooLarge
    );
}

#[test]
fn invalid_sources_are_never_resolved_as_files() {
    let mut p = sample();
    for source in [
        "../cache.jpg",
        "file:///Users/test",
        "00000000-0000-4000-8000-000000000001.foliolink",
    ] {
        p["media"]["30"]["source"] = json!(source);
        assert!(pack("", &serde_json::to_vec(&p).unwrap(), |_, _| panic!()).is_err());
    }
    let page = serde_json::to_vec(&sample()).unwrap();
    for url in [
        "file:///local",
        "https://user:password@example.org/",
        "data:text/plain,secret",
    ] {
        assert_eq!(
            pack("", &page, |name, _| Ok((name == LINK).then(|| {
                Asset::Link {
                    url: url.into(),
                    summary: String::new(),
                    preview: vec![],
                }
            })))
            .unwrap_err(),
            Error::InvalidAsset
        );
    }
}

#[test]
fn fit_uses_rotated_extents_routes_and_bounded_pixels() {
    let measure = |p: &Value| {
        let s = open(&serde_json::to_vec(p).unwrap()).unwrap();
        raster::frame(&s, &mut FontContext::new(), &mut LayoutContext::new()).unwrap()
    };
    let mut note: Value = serde_json::from_slice(V1).unwrap();
    note["angles"] = json!({"7":std::f64::consts::FRAC_PI_2});
    let b = measure(&note);
    assert!((b.width() - 180.).abs() < 1e-6 && (b.height() - 240.).abs() < 1e-6);
    let mut p = sample();
    p["links"]["51"]["bends"] = json!([[170., -300.]]);
    p["links"]["51"]["style"]["follow"] = json!(false);
    p["links"]["51"]["style"]["label"] = json!("Long label ".repeat(14));
    let b = measure(&p);
    assert!(b.y0 <= -340. && b.width() > 800.);
    note["drawing"]["rectangles"][0]["size"] = json!([5000000, 500000]);
    let b = measure(&note);
    let (dimensions, scale) = raster::viewport(b);
    assert_eq!(dimensions, [410, 4096]);
    assert!(scale < 0.01);
    let empty = Session::open(None).unwrap().save();
    assert_eq!(
        render(&empty, Format::Png, |_, _, _| panic!()).unwrap_err(),
        Error::EmptyBoard
    );
}

#[test]
fn short_wide_diamond_marker_has_room_behind_its_source() {
    let mut p = sample();
    p["drawing"]["rectangles"] = json!([
        {"id":7,"origin":[0,0],"size":[20,20]},
        {"id":2,"origin":[30,0],"size":[20,20]}
    ]);
    for key in ["media", "angles", "groups", "marks", "runs"] {
        p.as_object_mut().unwrap().remove(key);
    }
    p["notes"] = json!({"7":"","2":""});
    let link = &mut p["links"]["51"];
    link["slots"] = json!([1, 1]);
    link["bends"] = json!([]);
    link["style"]["smooth"] = json!(false);
    link["style"]["width"] = json!(32);
    link["style"]["label"] = json!("");
    link["style"]["end"] = json!("diamond");
    let s = open(&serde_json::to_vec(&p).unwrap()).unwrap();
    let b = raster::frame(&s, &mut FontContext::new(), &mut LayoutContext::new()).unwrap();
    // Rear of the diamond lies at x = 30 - 2 * 0.65 * 59.2.
    assert!(b.x0 <= -46.96, "{b:?}");
}

#[test]
#[ignore = "requires offscreen Eidos graphics"]
fn empty_note_has_no_editor_hint() {
    let mut p: Value = serde_json::from_slice(V1).unwrap();
    let draw = |p: &Value| {
        render(
            &serde_json::to_vec(p).unwrap(),
            Format::Png,
            |_, _, _| panic!(),
        )
        .unwrap()
        .bytes
    };
    p["notes"]["7"] = json!("");
    let blank = draw(&p);
    p["notes"]["7"] = json!(" ");
    assert!(blank == draw(&p));
}

fn png_pixels(bytes: &[u8]) -> Vec<u8> {
    let mut reader = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
    let mut decoded = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut decoded).unwrap();
    decoded
}

fn pdf_pixels(bytes: &[u8]) -> Vec<u8> {
    assert!(bytes.starts_with(b"%PDF-1.4"));
    let start = bytes.windows(7).position(|w| w == b"stream\n").unwrap() + 7;
    let mut rgb = vec![];
    flate2::read::ZlibDecoder::new(&bytes[start..])
        .read_to_end(&mut rgb)
        .unwrap();
    rgb
}

#[test]
fn encoders_preserve_rgb_and_row_order() {
    let rgba = [
        200, 2, 5, 255, 9, 0, 45, 255, 0, 0, 201, 255, 123, 123, 123, 255,
    ];
    let png = encode::encode(Format::Png, [2, 2], &rgba).unwrap();
    assert_eq!(png_pixels(&png), rgba);
    let pdf = encode::encode(Format::Pdf, [2, 2], &rgba).unwrap();
    assert_eq!(
        pdf_pixels(&pdf),
        [200, 2, 5, 9, 0, 45, 0, 0, 201, 123, 123, 123]
    );
}

#[test]
#[ignore = "requires offscreen Eidos graphics"]
fn static_exports_match_and_never_load_players() {
    let mut p = sample();
    p["runs"]["7"][0]["face"]["color"] = json!(0xd40033);
    p["runs"]["7"][1]["face"]["color"] = json!(0x1242c0);
    p["notes"]["7"] = json!("Aven Folio");
    p["runs"]["7"][0]["end"] = json!(4);
    p["runs"]["7"][1]["end"] = json!(10);
    let data = serde_json::to_vec(&p).unwrap();
    let texture: Vec<_> = (0..64)
        .flat_map(|i| {
            if i % 8 < 4 {
                [25, 160, 145, 255]
            } else {
                [135, 203, 221, 255]
            }
        })
        .collect();
    let original = encode::encode(Format::Png, [8, 8], &texture).unwrap();
    let file = pack("Export check", &data, |source, _| {
        Ok((source == IMAGE).then(|| Asset::Original(original.clone())))
    })
    .unwrap();
    let copy = unpack(&file.bytes).unwrap();
    assert_eq!(file.missing, [LINK]);
    let draw = |format| {
        render(&copy.page, format, |_, source, _| {
            match &copy.assets[source] {
                Some(Asset::Original(bytes)) => Ok(Some(Pixels {
                    width: 8,
                    height: 8,
                    rgba: png_pixels(bytes),
                })),
                None => Ok(None),
                _ => panic!("unexpected attachment"),
            }
        })
        .unwrap()
    };
    let png = draw(Format::Png);
    let pdf = draw(Format::Pdf);
    assert_eq!(png.missing, [LINK]);
    assert_eq!(pdf.missing, png.missing);
    let pixels = png_pixels(&png.bytes);
    let rgb: Vec<_> = pixels
        .chunks_exact(4)
        .flat_map(|p| p[..3].iter().copied())
        .collect();
    assert!(rgb == pdf_pixels(&pdf.bytes), "PDF and PNG pixels differ");
    for color in [
        [212, 0, 51],
        [18, 66, 192],
        [25, 160, 145],
        [48, 64, 83],
        [226, 230, 236],
    ] {
        assert!(rgb.chunks_exact(3).any(|p| p == color), "missing {color:?}");
    }
    if let Some(dir) = std::env::var_os("FOLIO_EXPORT_TEST_DIR") {
        let dir = std::path::Path::new(&dir);
        std::fs::write(dir.join("board.folio"), file.bytes).unwrap();
        std::fs::write(dir.join("board.png"), png.bytes).unwrap();
        std::fs::write(dir.join("board.pdf"), pdf.bytes).unwrap();
    }
}
