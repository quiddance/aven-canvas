use canvas_engine::{
    Command::*, Connector, Document, Editor, Error, Port, Rectangle as Rect, Side,
};

fn rect(id: u32, origin: [f64; 2]) -> Rect {
    Rect {
        id,
        origin,
        size: [10.0, 8.0],
    }
}

fn pair() -> Editor {
    let mut editor = Editor::default();
    editor.apply(Rectangle(rect(1, [0., 0.]))).unwrap();
    editor.apply(Rectangle(rect(2, [30., 30.]))).unwrap();
    editor
}

fn connector() -> Connector {
    Connector {
        id: 3,
        start: Port {
            rect: 1,
            side: Side::Bottom,
        },
        end: Port {
            rect: 2,
            side: Side::Top,
        },
    }
}

#[test]
fn hit_prefers_topmost_even_after_reopen() {
    let mut editor = pair();
    editor.apply(Rectangle(rect(0, [5., 4.]))).unwrap();
    let doc = Document::open(&editor.document().save()).unwrap();
    assert_eq!(doc.hit([10., 8.]).unwrap().id, 0);
    assert_eq!(doc.hit([0., 0.]).unwrap().id, 1);
    assert_eq!(doc.hit([-1., 0.]), Err(Error::Miss));
}

#[test]
fn signed_zero_half_steps_and_tiny_dimensions() {
    let mut editor = Editor::default();
    let half = 1. / 2048.;
    editor.apply(Rectangle(rect(0, [half, -half]))).unwrap();
    editor.apply(Rectangle(rect(1, [-0., -half / 2.]))).unwrap();
    let rects = editor.document().rectangles();
    assert_eq!(rects[0].origin, [1. / 1024., -1. / 1024.]);
    assert_eq!(rects[1].origin.map(f64::to_bits), [0, 0]);
    for w in [0., -2., half / 2.] {
        let mut r = rect(2, [0., 0.]);
        r.size[0] = w;
        assert_eq!(editor.apply(Rectangle(r)), Err(Error::InvalidSize));
    }
}

#[test]
fn invalid_input_cannot_replace_a_valid_preview() {
    let mut editor = pair();
    editor.apply(Begin([1., 2.])).unwrap();
    editor.apply(Move([7., 10.])).unwrap();
    let preview = editor.preview();
    for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e10] {
        assert_eq!(editor.apply(Move([v, 0.])), Err(Error::InvalidCoordinate));
        assert_eq!(editor.preview(), preview);
    }
    for cmd in [Undo, Redo, Begin([0., 0.]), Connect(connector())] {
        assert_eq!(editor.apply(cmd), Err(Error::DragInProgress));
    }
    editor.apply(Commit).unwrap();
    assert_eq!(editor.document().rectangles()[0].origin, [6., 8.]);
    assert_eq!(editor.apply(Commit), Err(Error::NoDrag));
}

#[test]
fn snap_is_per_axis_and_preserves_the_pointer_offset() {
    let mut editor = pair();
    editor.apply(Rectangle(rect(4, [70., 55.]))).unwrap();
    editor.apply(Begin([3., 4.])).unwrap();
    editor.apply(Move([37., 55.])).unwrap();
    let first = editor.preview().unwrap();
    assert_eq!(first.origin, [30., 55.]);
    assert_eq!(first.snapped_to, [Some(2), Some(4)]);
    editor.apply(Move([37.5, 54.5])).unwrap();
    let second = editor.preview().unwrap();
    assert_eq!(second.origin, [34.5, 50.5]);
    assert_eq!(second.snapped_to, [None, None]);
}

#[test]
fn one_drag_one_undo_and_branching_history() {
    let mut editor = pair();
    editor.apply(Connect(connector())).unwrap();
    let original = editor.document().save();
    editor.apply(Begin([30., 30.])).unwrap();
    for i in 0..100 {
        editor.apply(Move([i as f64, -20.])).unwrap();
    }
    assert_eq!(editor.segments()[0].start, [5., 8.]);
    assert_eq!(editor.segments()[0].end, [104., -20.]);
    assert_eq!(editor.document().save(), original);
    editor.apply(Commit).unwrap();
    let moved = editor.document().save();
    editor.apply(Undo).unwrap();
    assert_eq!(editor.document().save(), original);
    for end in [Cancel, Commit] {
        editor.apply(Begin([30., 30.])).unwrap();
        editor.apply(Move([30., 30.])).unwrap();
        editor.apply(end).unwrap();
    }
    editor.apply(Redo).unwrap();
    assert_eq!(editor.document().save(), moved);
    editor.apply(Undo).unwrap();
    editor.apply(Rectangle(rect(4, [5., 5.]))).unwrap();
    assert_eq!(editor.apply(Redo), Err(Error::NoHistory));
}

#[test]
fn undo_restores_ids_and_references() {
    let mut editor = pair();
    editor.apply(Connect(connector())).unwrap();
    let bytes = editor.document().save();
    for _ in 0..3 {
        editor.apply(Undo).unwrap();
    }
    assert_eq!(editor.document(), &Document::default());
    for _ in 0..3 {
        editor.apply(Redo).unwrap();
    }
    assert_eq!(editor.document().save(), bytes);
    editor.apply(Undo).unwrap();
    editor.apply(Rectangle(rect(3, [5., 6.]))).unwrap();
}

#[test]
fn reject_collisions_dangling_and_recursive_connectors() {
    let mut editor = pair();
    editor.apply(Connect(connector())).unwrap();
    let original = editor.document().save();
    assert_eq!(
        editor.apply(Rectangle(rect(3, [0., 0.]))),
        Err(Error::DuplicateId)
    );
    assert_eq!(editor.apply(Connect(connector())), Err(Error::DuplicateId));
    for target in [1, 3, 99] {
        let mut link = connector();
        link.id = 4;
        link.end.rect = target;
        assert_eq!(editor.apply(Connect(link)), Err(Error::InvalidConnector));
    }
    assert_eq!(editor.document().save(), original);
}

#[test]
fn file_validation_uses_the_same_rules_as_edits() {
    let mut editor = pair();
    editor.apply(Connect(connector())).unwrap();
    let bytes = editor.document().save();
    let stored: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    for (path, value, expected) in [
        ("/version", 0, Error::UnsupportedVersion),
        ("/rectangles/0/id", 2, Error::DuplicateId),
        ("/rectangles/0/size/1", 0, Error::InvalidSize),
        ("/connectors/0/id", 1, Error::DuplicateId),
        ("/connectors/0/end/rect", 99, Error::InvalidConnector),
    ] {
        let mut changed = stored.clone();
        *changed.pointer_mut(path).unwrap() = value.into();
        assert_eq!(
            Document::open(&serde_json::to_vec(&changed).unwrap()),
            Err(expected)
        );
    }
    assert_eq!(
        Document::open(&bytes[..bytes.len() - 1]),
        Err(Error::InvalidDocument)
    );
    assert_eq!(Document::open(&bytes).unwrap().save(), bytes);
}
