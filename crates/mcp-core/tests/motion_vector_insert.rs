//! A VECTOR keyframe inserted in the editor is the value playback samples at its time.
//! Uses `motion.fig`: layer `1:1041` is driven by the `MOTION_TRANSLATION_XY` track `1:397`.

use std::path::PathBuf;

use figstudio_fig::edit::{EditOp, History, execute_edit_ops, keyframes};
use figstudio_fig::{Document, Guid};
use figstudio_mcp_core::motion::Player;
use figstudio_render::kurbo::Vec2;
use figstudio_render::motion::Motion;

fn translate_at(doc: &Document, layer: Guid, time_us: f64) -> Vec2 {
    let node = doc.node(layer).unwrap();
    Player::new(doc)
        .pose(doc, node, &node.data, 0.0, time_us)
        .unwrap()
        .translate
}

#[test]
fn an_inserted_vector_key_is_the_value_playback_samples_at_its_time() {
    let mut doc = Document::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/motion.fig"),
    )
    .unwrap();
    let layer: Guid = "1:1041".parse().unwrap();
    let track: Guid = "1:397".parse().unwrap();
    let frames = keyframes::keyframes_by_time(&doc, track).unwrap();
    let time = frames[0].0.midpoint(frames[1].0);
    let (x, y) = (3.5, -4.25);
    let before = translate_at(&doc, layer, time as f64);
    assert!(
        (before.x - x).abs() > 1e-3 || (before.y - y).abs() > 1e-3,
        "the interpolated point already equals the inserted one"
    );

    let mut history = History::new(8);
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::InsertKeyframeVector {
            track,
            time_us: time,
            x,
            y,
        }],
        None,
        None,
        false,
    )
    .unwrap();

    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let pose = translate_at(&reopened, layer, time as f64);
    assert!(
        (pose.x - x).abs() < 1e-6 && (pose.y - y).abs() < 1e-6,
        "playback sampled {pose:?} at {time} µs"
    );
}
