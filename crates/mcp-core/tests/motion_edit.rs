//! A keyframe edit saved and reopened: `get_motion_context` reads the new time and value.
//! Uses `motion-probe.fig`: node `2:3` is driven by track `2:4`.

use std::path::PathBuf;

use figstudio_fig::edit::{EditOp, History, execute_edit_ops};
use figstudio_fig::{Document, Guid};
use figstudio_mcp_core::motion::motion_context;

#[test]
fn an_edited_keyframe_reads_back_through_motion_context_after_save_and_reopen() {
    let mut doc = Document::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/motion-probe.fig"),
    )
    .unwrap();
    let mut history = History::new(8);
    let track: Guid = "2:4".parse().unwrap();
    // Moves the 1 s keyframe without replacing its id, then updates it at 800 ms.
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::MoveKeyframe {
                track,
                time_us: 1_000_000,
                new_time_us: 800_000,
            },
            EditOp::SetKeyframe {
                track,
                time_us: 800_000,
                value: 800.0,
                easing: Some([0.2, 0.0, 0.8, 1.0]),
            },
        ],
        None,
        None,
        false,
    )
    .unwrap();

    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let out = motion_context(&reopened, "2:3", false, 100_000);
    assert!(!out.is_error, "{:?}", out.content);
    let structured = out.structured.unwrap();
    let node = structured["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["nodeId"] == "2:3")
        .unwrap();
    let binding = node["keyframeBindings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["field"] == "MOTION_TRANSLATION_X")
        .unwrap();
    let keys: Vec<(f64, f64)> = binding["keyframes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| (k["timeMs"].as_f64().unwrap(), k["value"].as_f64().unwrap()))
        .collect();
    assert_eq!(keys, vec![(0.0, 0.0), (800.0, 800.0)]);
}
