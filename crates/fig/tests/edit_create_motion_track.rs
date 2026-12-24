//! Creating a motion track (`CreateMotionTrack`): a manual track with a first key at 0 µs holding
//! the layer's value, bound under the layer's `parameterConsumptionMap`. Uses `motion-probe.fig`,
//! where layer `2:3` already binds `MOTION_TRANSLATION_X` (track `2:4`) and is 100 % opaque.

use std::path::PathBuf;

use figstudio_fig::edit::{EditOp, History, execute_edit_ops, keyframes};
use figstudio_fig::{Document, Guid, Val};

const LAYER: &str = "2:3";
const CANVAS: &str = "0:2";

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

fn create(layer: &str, property: &str) -> EditOp {
    EditOp::CreateMotionTrack {
        layer: id(layer),
        property: property.to_owned(),
    }
}

fn run(doc: &mut Document, h: &mut History, ops: &[EditOp]) -> Result<Vec<Guid>, String> {
    execute_edit_ops(doc, h, ops, None, None, false)
        .map(|(report, _)| report.created_ids)
        .map_err(|e| e.to_string())
}

fn bytes(doc: &Document) -> Vec<u8> {
    doc.to_bytes().unwrap()
}

fn reopen(doc: &Document) -> Document {
    Document::from_bytes(&bytes(doc)).unwrap()
}

/// `(time µs, value)` of a track's keyframes in sibling order.
fn keys(doc: &Document, track: Guid) -> Vec<(i64, f32)> {
    keyframes::keyframes_by_time(doc, track)
        .unwrap()
        .iter()
        .map(|(t, k)| {
            let value = k
                .data
                .path(&["keyframeValue", "value", "floatValue"])
                .and_then(Val::as_f32)
                .unwrap();
            (*t, value)
        })
        .collect()
}

/// The track `layer` binds to `property`, when it has one.
fn bound_track(doc: &Document, layer: Guid, property: &str) -> Option<Guid> {
    keyframes::numeric_tracks(&doc.node(layer)?.data)
        .into_iter()
        .find(|(field, _)| *field == property)
        .map(|(_, track)| track)
}

#[test]
fn create_adds_a_track_with_a_key_at_zero_that_survives_save_and_reopen() {
    let (mut doc, mut h) = open();
    let created = run(&mut doc, &mut h, &[create(LAYER, "OPACITY")]).unwrap();
    let &[track, key] = created.as_slice() else {
        panic!("expected a track and a key, got {created:?}")
    };

    let check = |doc: &Document| {
        assert_eq!(bound_track(doc, id(LAYER), "OPACITY"), Some(track));
        let node = doc.node(track).unwrap();
        assert_eq!(node.kind, "KEYFRAME_TRACK");
        assert_eq!(node.parent, Some(id(CANVAS)));
        assert_eq!(doc.node(key).unwrap().parent, Some(track));
        assert_eq!(keys(doc, track), vec![(0, 100.0)]);
        // Last among the canvas's children, so the track sorts after every sibling.
        let position = &node.position;
        assert!(
            doc.children(id(CANVAS))
                .iter()
                .filter(|c| **c != track)
                .all(|c| doc.node(*c).unwrap().position < *position)
        );
    };
    check(&doc);
    check(&reopen(&doc));

    // The new track takes further keys like any other track.
    let ease = [0.2, 0.0, 0.8, 1.0];
    run(
        &mut doc,
        &mut h,
        &[EditOp::SetKeyframe {
            track,
            time_us: 1_000_000,
            value: 50.0,
            easing: Some(ease),
        }],
    )
    .unwrap();
    assert_eq!(keys(&doc, track), vec![(0, 100.0), (1_000_000, 50.0)]);
    assert_eq!(
        keys(&reopen(&doc), track),
        vec![(0, 100.0), (1_000_000, 50.0)]
    );
}

#[test]
fn undo_restores_the_bytes_before_the_track_was_created() {
    let (mut doc, mut h) = open();
    let before = bytes(&doc);
    run(&mut doc, &mut h, &[create(LAYER, "WIDTH")]).unwrap();
    assert_ne!(bytes(&doc), before);
    h.undo(&mut doc).unwrap();
    assert_eq!(bytes(&doc), before);
}

#[test]
fn a_property_the_layer_already_binds_or_the_player_cannot_play_is_refused() {
    let (mut doc, mut h) = open();
    let before = bytes(&doc);
    for (layer, property, reason) in [
        (LAYER, "MOTION_TRANSLATION_X", "already binds"),
        (
            LAYER,
            "MOTION_ROTATION",
            "not a property a motion track can drive",
        ),
        (
            LAYER,
            "MOTION_TRANSLATION_XY",
            "not a property a motion track can drive",
        ),
        (
            LAYER,
            "PATH_TRIM_START",
            "not a property a motion track can drive",
        ),
        ("9:9", "OPACITY", "not in the document"),
    ] {
        let err = run(&mut doc, &mut h, &[create(layer, property)]).unwrap_err();
        assert!(err.contains(reason), "{property} on {layer}: {err}");
        assert_eq!(
            bytes(&doc),
            before,
            "{property} on {layer} changed the document"
        );
    }
    assert_eq!(h.undo_len(), 0);
}

#[test]
fn the_picker_lists_only_unbound_properties() {
    let (doc, _) = open();
    assert_eq!(
        keyframes::addable_motion_properties(&doc, id(LAYER)),
        vec![
            "OPACITY",
            "WIDTH",
            "MOTION_TRANSLATION_Y",
            "MOTION_SCALE_X",
            "MOTION_SCALE_Y",
        ]
    );
}

#[test]
fn first_track_on_a_document_without_motion_survives_reopen_and_undo() {
    let mut doc = Document::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/shaders.fig"),
    )
    .unwrap();
    assert!(!doc.nodes.iter().any(|n| n.kind == "KEYFRAME_TRACK"));
    let layer = doc.nodes.iter().find(|n| n.kind == "FRAME").unwrap().id;
    let canvas = doc.internal_pages[0];
    let before = bytes(&doc);
    let mut h = History::new(16);
    let created = run(
        &mut doc,
        &mut h,
        &[EditOp::CreateMotionTrack {
            layer,
            property: "OPACITY".to_owned(),
        }],
    )
    .unwrap();
    let track = created[0];
    assert_eq!(doc.node(track).unwrap().parent, Some(canvas));
    assert_eq!(bound_track(&reopen(&doc), layer, "OPACITY"), Some(track));
    h.undo(&mut doc).unwrap();
    assert_eq!(bytes(&doc), before);
}

#[test]
fn older_schema_rejects_a_first_track_without_changing_the_document() {
    let mut doc = Document::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig"),
    )
    .unwrap();
    let layer = doc.nodes.iter().find(|n| n.kind == "FRAME").unwrap().id;
    let before = bytes(&doc);
    let mut h = History::new(16);
    let error = run(
        &mut doc,
        &mut h,
        &[EditOp::CreateMotionTrack {
            layer,
            property: "OPACITY".to_owned(),
        }],
    )
    .unwrap_err();
    assert!(keyframes::addable_motion_properties(&doc, layer).is_empty());
    assert!(error.contains("no keyframe track"), "{error}");
    assert_eq!(bytes(&doc), before);
    assert_eq!(h.undo_len(), 0);
}

#[test]
fn first_track_is_refused_when_the_internal_canvas_is_ambiguous() {
    let mut doc = Document::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/shaders.fig"),
    )
    .unwrap();
    let layer = doc.nodes.iter().find(|n| n.kind == "FRAME").unwrap().id;
    doc.internal_pages.push(doc.pages[0]);
    let mut h = History::new(16);
    assert!(keyframes::addable_motion_properties(&doc, layer).is_empty());
    assert!(
        run(
            &mut doc,
            &mut h,
            &[EditOp::CreateMotionTrack {
                layer,
                property: "OPACITY".to_owned(),
            }],
        )
        .is_err()
    );
    assert_eq!(h.undo_len(), 0);
}
