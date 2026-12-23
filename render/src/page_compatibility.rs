//! Exercise the same open/save boundary as the native host, without a GPU.
use super::{Canvas, aven_folio_bytes, aven_folio_close, aven_folio_open};
use serde_json::{Value, json};
use std::ptr::NonNull;

const LEGACY: &[u8] = include_bytes!("../fixtures/folio/v1-legacy.json");
const V1: &[u8] = include_bytes!("../fixtures/folio/v1.json");
const V2: &[u8] = include_bytes!("../fixtures/folio/v2.json");
const V3: &[u8] = include_bytes!("../fixtures/folio/v3.json");
const FUTURE: &[u8] = include_bytes!("../fixtures/folio/v4.json");

struct PageHandle(NonNull<Canvas>);

impl PageHandle {
    fn open(bytes: &[u8]) -> Option<Self> {
        // A non-null, empty slice means an empty file. Null would create a new page.
        NonNull::new(unsafe { aven_folio_open(bytes.as_ptr(), bytes.len()) }).map(Self)
    }

    fn save(&mut self) -> &[u8] {
        let mut len = 0;
        // The buffer belongs to this handle until the next call or close.
        let bytes = unsafe { aven_folio_bytes(self.0.as_ptr(), false, &mut len) };
        assert!(!bytes.is_null());
        unsafe { std::slice::from_raw_parts(bytes, len) }
    }
}

impl Drop for PageHandle {
    fn drop(&mut self) {
        // Only successful opens construct this unique owner.
        unsafe { aven_folio_close(self.0.as_ptr()) };
    }
}

#[test]
fn native_save_and_reopen_match_the_pinned_bytes() {
    for (input, golden) in [(LEGACY, V1), (V1, V1), (V2, V2), (V3, V3)] {
        let expected = golden.strip_suffix(b"\n").unwrap_or(golden);
        let mut page = PageHandle::open(input).unwrap();
        let saved = page.save();
        assert_eq!(saved, expected);
        let mut reopened = PageHandle::open(saved).unwrap();
        drop(page);
        assert_eq!(reopened.save(), expected);
    }
}

#[test]
fn save_uses_the_oldest_version_that_can_represent_the_page() {
    let mut note: Value = serde_json::from_slice(V2).unwrap();
    note["version"] = json!(3);
    for (vertical, font, version) in [
        ("bottom", "sans", 2),
        ("top", "sans", 1),
        ("top", "charter", 3),
    ] {
        note["styles"]["7"]["vertical"] = json!(vertical);
        note["styles"]["7"]["font"] = json!(font);
        let mut page = PageHandle::open(&serde_json::to_vec(&note).unwrap()).unwrap();
        let mut expected = note.clone();
        expected["version"] = json!(version);
        assert_eq!(
            serde_json::from_slice::<Value>(page.save()).unwrap(),
            expected
        );
    }
}

#[test]
fn rejected_inputs_leave_the_source_and_open_page_intact() {
    let mut current = PageHandle::open(V2).unwrap();
    let before = current.save().to_vec();
    let mut reject = |input: &[u8]| {
        let source = input.to_vec();
        assert!(PageHandle::open(&source).is_none());
        assert_eq!(source, input);
        assert_eq!(current.save(), before);
    };
    reject(FUTURE);
    reject(b"");
    reject(&LEGACY[..LEGACY.len() / 2]);
    for (path, value) in [
        ("/version", json!(0)),
        ("/version", json!(2)),
        ("/drawing/version", json!(2)),
        ("/drawing/rectangles/1/id", json!(7)),
        ("/drawing/connectors/0/start/rect", json!(99)),
        ("/runs/7/0/end", json!(2)), // inside the UTF-8 light bulb
        ("/groups/0/members/0", json!(99)),
        ("/media/30/width", json!(1)),
        ("/media/30/source", json!("")),
    ] {
        let mut invalid: Value = serde_json::from_slice(V3).unwrap();
        *invalid.pointer_mut(path).unwrap() = value;
        reject(&serde_json::to_vec(&invalid).unwrap());
    }
}
