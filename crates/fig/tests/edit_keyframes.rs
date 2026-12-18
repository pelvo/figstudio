//! Keyframe edits on existing motion tracks (`SetKeyframe`, `DeleteKeyframe`): values, time
//! order, validation, save and undo. Uses `motion-probe.fig`: track `2:4` drives node `2:3`'s
//! `MOTION_TRANSLATION_X` with keyframes `2:5` (0 µs, value 0, `CUSTOM_CUBIC`) and `2:6`
//! (1 s, value 1000, `GENTLE_SPRING`).

use std::path::PathBuf;

use figstudio_fig::edit::{EditOp, History, execute_edit_ops};
use figstudio_fig::{Document, Guid, Val};
use serde_json::json;

const TRACK: &str = "2:4";
const EASE: [f64; 4] = [0.2, 0.0, 0.8, 1.0];

fn open() -> (Document, History) {
    let doc = Document::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/motion-probe.fig"),
    )
    .unwrap();
    (doc, History::new(16))
}

fn id(s: &str) -> Guid {
    s.parse().unwrap()
}

fn set(track: &str, time_us: i64, value: f64, easing: Option<[f64; 4]>) -> EditOp {
    EditOp::SetKeyframe {
        track: id(track),
        time_us,
        value,
        easing,
    }
}

fn delete(track: &str, time_us: i64) -> EditOp {
    EditOp::DeleteKeyframe {
        track: id(track),
        time_us,
    }
}

fn move_key(track: &str, time_us: i64, new_time_us: i64) -> EditOp {
    EditOp::MoveKeyframe {
        track: id(track),
        time_us,
        new_time_us,
    }
}

fn run(doc: &mut Document, h: &mut History, ops: &[EditOp]) -> Result<(), String> {
    execute_edit_ops(doc, h, ops, None, None, false)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn bytes(doc: &Document) -> Vec<u8> {
    doc.to_bytes().unwrap()
}

/// `(time µs, value)` of a track's keyframes in sibling (`parentIndex`) order.
fn keys(doc: &Document, track: &str) -> Vec<(i64, f32)> {
    let mut kids: Vec<_> = doc
        .children(id(track))
        .iter()
        .filter_map(|k| doc.node(*k))
        .filter(|n| n.kind == "KEYFRAME")
        .collect();
    kids.sort_by(|a, b| a.position.cmp(&b.position));
    kids.iter()
        .map(|k| {
            let time = k.data.num("timelinePosition").unwrap_or(0.0);
            let value = k
                .data
                .path(&["keyframeValue", "value", "floatValue"])
                .and_then(Val::as_f32)
                .unwrap();
            (time as i64, value)
        })
        .collect()
}

fn reopen(doc: &Document) -> Document {
    Document::from_bytes(&bytes(doc)).unwrap()
}

#[test]
fn set_updates_an_existing_keyframe_and_survives_save_and_reopen() {
    let (mut doc, mut h) = open();
    run(
        &mut doc,
        &mut h,
        &[set(TRACK, 1_000_000, 500.0, Some(EASE))],
    )
    .unwrap();
    assert_eq!(keys(&doc, TRACK), vec![(0, 0.0), (1_000_000, 500.0)]);

    let reopened = reopen(&doc);
    assert_eq!(keys(&reopened, TRACK), vec![(0, 0.0), (1_000_000, 500.0)]);
    let easing = reopened
        .node(id("2:6"))
        .unwrap()
        .data
        .path(&["easingData", "easingValue", "bezierEasing", "p1x"])
        .and_then(Val::as_f32);
    assert_eq!(easing, Some(0.2));
}

#[test]
fn set_inserts_a_keyframe_in_time_order() {
    let (mut doc, mut h) = open();
    run(&mut doc, &mut h, &[set(TRACK, 250_000, 250.0, Some(EASE))]).unwrap();
    assert_eq!(
        keys(&doc, TRACK),
        vec![(0, 0.0), (250_000, 250.0), (1_000_000, 1000.0)]
    );
    assert_eq!(
        keys(&reopen(&doc), TRACK),
        vec![(0, 0.0), (250_000, 250.0), (1_000_000, 1000.0)]
    );
}

#[test]
fn delete_removes_a_keyframe_and_keeps_the_track_consistent() {
    let (mut doc, mut h) = open();
    run(&mut doc, &mut h, &[set(TRACK, 250_000, 250.0, Some(EASE))]).unwrap();
    run(&mut doc, &mut h, &[delete(TRACK, 250_000)]).unwrap();
    assert_eq!(keys(&doc, TRACK), vec![(0, 0.0), (1_000_000, 1000.0)]);

    run(&mut doc, &mut h, &[delete(TRACK, 1_000_000)]).unwrap();
    assert_eq!(keys(&doc, TRACK), vec![(0, 0.0)]);

    // A track keeps at least one keyframe.
    let before = bytes(&doc);
    assert!(run(&mut doc, &mut h, &[delete(TRACK, 0)]).is_err());
    assert_eq!(bytes(&doc), before);
}

#[test]
fn invalid_keyframe_edits_are_refused_and_leave_the_document_unchanged() {
    let cases = [
        ("negative time", set(TRACK, -1, 1.0, Some(EASE))),
        ("NaN value", set(TRACK, 500_000, f64::NAN, Some(EASE))),
        (
            "infinite value",
            set(TRACK, 500_000, f64::INFINITY, Some(EASE)),
        ),
        (
            "NaN easing handle",
            set(TRACK, 500_000, 1.0, Some([f64::NAN, 0.0, 1.0, 1.0])),
        ),
        (
            "new keyframe without easing",
            set(TRACK, 500_000, 1.0, None),
        ),
        (
            "target is not a track",
            set("2:3", 500_000, 1.0, Some(EASE)),
        ),
        ("missing track", set("9:9", 500_000, 1.0, Some(EASE))),
        (
            "delete with no keyframe at the time",
            delete(TRACK, 500_000),
        ),
        ("delete on a non-track", delete("2:3", 0)),
        ("negative move time", move_key(TRACK, 0, -1)),
        (
            "move time with no keyframe",
            move_key(TRACK, 500_000, 600_000),
        ),
        ("move onto an occupied time", move_key(TRACK, 0, 1_000_000)),
    ];
    for (name, op) in cases {
        let (mut doc, mut h) = open();
        let before = bytes(&doc);
        assert!(run(&mut doc, &mut h, &[op]).is_err(), "{name} was accepted");
        assert_eq!(bytes(&doc), before, "{name} changed the document");
        assert_eq!(h.undo_len(), 0, "{name} left an undo step");
    }
}

#[test]
fn a_track_with_a_non_float_keyframe_refuses_a_float_value() {
    let (mut doc, mut h) = open();
    let set_bool = EditOp::PatchRaw {
        target: id("2:6"),
        set: json!({"keyframeValue": {"value": {"boolValue": true}, "valueType": "BOOL"}})
            .as_object()
            .unwrap()
            .clone(),
        unset: Vec::new(),
    };
    run(&mut doc, &mut h, &[set_bool]).unwrap();
    let before = bytes(&doc);
    let err = run(&mut doc, &mut h, &[set(TRACK, 500_000, 1.0, Some(EASE))]).unwrap_err();
    assert!(err.contains("FLOAT"), "{err}");
    assert_eq!(bytes(&doc), before);
}

#[test]
fn move_preserves_keyframe_id_and_easing_and_updates_order() {
    let (mut doc, mut h) = open();
    let key_id = id("2:6");
    let before_easing = doc
        .node(key_id)
        .unwrap()
        .data
        .get("easingData")
        .unwrap()
        .clone();
    run(&mut doc, &mut h, &[move_key(TRACK, 1_000_000, 250_000)]).unwrap();

    assert!(doc.node(key_id).is_some());
    assert_eq!(
        doc.node(key_id).unwrap().data.get("easingData"),
        Some(&before_easing)
    );
    assert_eq!(keys(&doc, TRACK), vec![(0, 0.0), (250_000, 1000.0)]);
    assert_eq!(
        keys(&reopen(&doc), TRACK),
        vec![(0, 0.0), (250_000, 1000.0)]
    );
    h.undo(&mut doc).unwrap();
    assert_eq!(
        doc.node(key_id).unwrap().data.get("easingData"),
        Some(&before_easing)
    );
    assert_eq!(keys(&doc, TRACK), vec![(0, 0.0), (1_000_000, 1000.0)]);
}

#[test]
fn move_supports_a_track_with_only_one_keyframe_and_rejects_collisions() {
    let (mut doc, mut h) = open();
    run(&mut doc, &mut h, &[delete(TRACK, 0)]).unwrap();
    run(&mut doc, &mut h, &[move_key(TRACK, 1_000_000, 250_000)]).unwrap();
    assert_eq!(keys(&doc, TRACK), vec![(250_000, 1000.0)]);

    let (mut doc, mut h) = open();
    let before = bytes(&doc);
    assert!(run(&mut doc, &mut h, &[move_key(TRACK, 0, 1_000_000)]).is_err());
    assert_eq!(bytes(&doc), before);
}

#[test]
fn undo_restores_the_bytes_of_an_insert_update_and_delete() {
    let (mut doc, mut h) = open();
    let before = bytes(&doc);
    run(
        &mut doc,
        &mut h,
        &[
            set(TRACK, 1_000_000, 500.0, Some(EASE)),
            set(TRACK, 250_000, 250.0, Some(EASE)),
            delete(TRACK, 0),
        ],
    )
    .unwrap();
    assert_eq!(
        keys(&doc, TRACK),
        vec![(250_000, 250.0), (1_000_000, 500.0)]
    );
    assert_ne!(bytes(&doc), before);

    h.undo(&mut doc).unwrap();
    assert_eq!(bytes(&doc), before);
}
