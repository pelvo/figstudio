//! `SetKeyframeVector` on an existing `VECTOR` track of `motion.fig` (a point such as
//! `MOTION_TRANSLATION_XY`): value update, kept fields, validation, save and undo.

use std::path::PathBuf;

use figstudio_fig::edit::{EditOp, History, execute_edit_ops, keyframes};
use figstudio_fig::{Document, Guid, Node, Val};

fn open() -> (Document, History) {
    let doc = Document::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/motion.fig"),
    )
    .unwrap();
    (doc, History::new(16))
}

fn track_of(doc: &Document, value_type: &str) -> Guid {
    doc.nodes
        .iter()
        .find_map(|n| {
            keyframes::tracks_of_type(&n.data, value_type)
                .first()
                .map(|t| t.1)
        })
        .unwrap()
}

fn set_vector(track: Guid, time_us: i64, x: f64, y: f64) -> EditOp {
    EditOp::SetKeyframeVector {
        track,
        time_us,
        x,
        y,
    }
}

fn run(doc: &mut Document, h: &mut History, op: EditOp) -> Result<(), String> {
    execute_edit_ops(doc, h, &[op], None, None, false)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn point(key: &Node) -> (f32, f32) {
    let v = key
        .data
        .path(&["keyframeValue", "value", "vectorValue"])
        .unwrap();
    (v.num("x").unwrap(), v.num("y").unwrap())
}

#[test]
fn set_vector_updates_only_the_point_of_an_existing_key() {
    let (mut doc, mut h) = open();
    let track = track_of(&doc, "VECTOR");
    let (time, before) = keyframes::keyframes_by_time(&doc, track).unwrap()[0];
    let before = before.clone();
    let original = doc.to_bytes().unwrap();

    run(&mut doc, &mut h, set_vector(track, time, 12.5, -7.0)).unwrap();

    for d in [
        doc.clone(),
        Document::from_bytes(&doc.to_bytes().unwrap()).unwrap(),
    ] {
        let (_, after) = keyframes::keyframes_by_time(&d, track).unwrap()[0];
        assert_eq!(after.id, before.id);
        assert_eq!(point(after), (12.5, -7.0));
        assert_eq!(after.data.get("easingData"), before.data.get("easingData"));
        assert_eq!(
            after
                .data
                .path(&["keyframeValue", "valueType"])
                .and_then(Val::as_str),
            Some("VECTOR")
        );
    }
    h.undo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), original);
}

#[test]
fn set_vector_refuses_what_it_cannot_edit_and_leaves_the_document_alone() {
    let (doc, _) = open();
    let vector = track_of(&doc, "VECTOR");
    let float = track_of(&doc, "FLOAT");
    let time = keyframes::keyframes_by_time(&doc, vector).unwrap()[0].0;
    let float_time = keyframes::keyframes_by_time(&doc, float).unwrap()[0].0;
    let cases = [
        (
            "a time with no keyframe",
            set_vector(vector, time + 1, 1.0, 1.0),
        ),
        ("a FLOAT track", set_vector(float, float_time, 1.0, 1.0)),
        ("a non-finite x", set_vector(vector, time, f64::NAN, 1.0)),
        ("an out-of-range y", set_vector(vector, time, 1.0, f64::MAX)),
    ];
    for (name, op) in cases {
        let (mut doc, mut h) = open();
        let before = doc.to_bytes().unwrap();
        assert!(run(&mut doc, &mut h, op).is_err(), "{name} was accepted");
        assert_eq!(
            doc.to_bytes().unwrap(),
            before,
            "{name} changed the document"
        );
    }
}
