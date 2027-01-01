//! A track made by `CreateMotionTrack` is what the motion player samples: a layer of `motion.fig`
//! gets an opacity track, a key added a second later, and playback eases between them, before and
//! after a save and reopen. Uses `motion.fig` for its layers and its timeline.

use std::path::PathBuf;

use figstudio_fig::edit::{EditOp, History, execute_edit_ops, keyframes};
use figstudio_fig::{Document, Guid};
use figstudio_mcp_core::motion::{Player, has_motion};
use figstudio_render::motion::Motion;

fn open() -> Document {
    Document::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/motion.fig"),
    )
    .unwrap()
}

/// Opacity (0 to 1) of `layer` at `ms`, as the player samples it.
fn opacity_at(doc: &Document, layer: Guid, ms: f64) -> f64 {
    let node = doc.node(layer).unwrap();
    Player::new(doc)
        .pose(doc, node, &node.data, 0.0, ms * 1e3)
        .unwrap()
        .opacity
        .unwrap()
}

#[test]
fn a_created_opacity_track_eases_between_its_keys_in_playback() {
    let mut doc = open();
    // A layer that plays a motion but does not key its opacity yet.
    let layer = doc
        .nodes
        .iter()
        .find(|n| {
            has_motion(&n.data)
                && keyframes::addable_motion_properties(&doc, n.id).contains(&"OPACITY")
        })
        .map(|n| n.id)
        .expect("motion.fig has a moving layer without an opacity track");
    let mut h = History::new(8);
    let ops = [EditOp::CreateMotionTrack {
        layer,
        property: "OPACITY".to_owned(),
    }];
    let (report, _) = execute_edit_ops(&mut doc, &mut h, &ops, None, None, false).unwrap();
    let track = report.created_ids[0];
    execute_edit_ops(
        &mut doc,
        &mut h,
        &[EditOp::SetKeyframe {
            track,
            time_us: 1_000_000,
            value: 50.0,
            easing: Some([0.0, 0.0, 1.0, 1.0]),
        }],
        None,
        None,
        false,
    )
    .unwrap();

    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    for doc in [&doc, &reopened] {
        assert!((opacity_at(doc, layer, 0.0) - 1.0).abs() < 1e-6);
        assert!((opacity_at(doc, layer, 500.0) - 0.75).abs() < 1e-3);
    }
}

#[test]
fn first_track_in_a_document_without_motion_plays_after_reopen() {
    let mut doc = Document::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/shaders.fig"),
    )
    .unwrap();
    assert!(!doc.nodes.iter().any(|n| n.kind == "KEYFRAME_TRACK"));
    let layer = doc.nodes.iter().find(|n| n.kind == "FRAME").unwrap().id;
    let mut history = History::new(8);
    let (report, _) = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateMotionTrack {
            layer,
            property: "OPACITY".to_owned(),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetKeyframe {
            track: report.created_ids[0],
            time_us: 1_000_000,
            value: 50.0,
            easing: Some([0.0, 0.0, 1.0, 1.0]),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    for doc in [&doc, &reopened] {
        assert_eq!(Player::new(doc).timeline(doc, layer).0, 1_000_000.0);
        assert!((opacity_at(doc, layer, 500.0) - 0.75).abs() < 1e-3);
    }
}
