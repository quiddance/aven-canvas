//! Test adapter only. Each request returns a complete diagnostic snapshot.
use canvas_engine::{Command, Document, Editor, Error, Preview, Segment};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Request {
    Open(String),
    Edit(Command),
}

#[derive(Serialize)]
struct Snapshot {
    document: String,
    preview: Option<Preview>,
    segments: Vec<Segment>,
}

#[derive(Default)]
pub struct Session(Editor);

impl Session {
    fn step(&mut self, input: &[u8]) -> Result<Snapshot, Error> {
        match serde_json::from_slice(input).map_err(|_| Error::InvalidDocument)? {
            Request::Open(bytes) => self.0 = Editor::new(Document::open(bytes.as_bytes())?),
            Request::Edit(command) => self.0.apply(command)?,
        }
        Ok(Snapshot {
            document: String::from_utf8(self.0.document().save()).expect("JSON is UTF-8"),
            preview: self.0.preview(),
            segments: self.0.segments(),
        })
    }

    pub fn dispatch(&mut self, input: &[u8]) -> Vec<u8> {
        match self.step(input) {
            Ok(snapshot) => serde_json::to_vec(&snapshot).unwrap(),
            Err(error) => format!(r#"{{"error":"{error:?}"}}"#).into_bytes(),
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::Session;
    use std::cell::RefCell;

    // One session per module instance. The JS test driver writes exactly len
    // bytes to the reserved buffer, then copies the reply before the next call.
    thread_local! {
        static SESSION: RefCell<Session> = RefCell::new(Session::default());
        static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn reserve(len: usize) -> *mut u8 {
        BUFFER.with_borrow_mut(|buffer| {
            buffer.resize(len, 0);
            buffer.as_mut_ptr()
        })
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn step() -> usize {
        BUFFER.with_borrow_mut(|buffer| {
            *buffer = SESSION.with_borrow_mut(|session| session.dispatch(buffer));
            buffer.len()
        })
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn response() -> *const u8 {
        BUFFER.with_borrow(|buffer| buffer.as_ptr())
    }
}
