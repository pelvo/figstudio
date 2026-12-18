//! A `GRID` track's sizing is drawn: a flexible column takes the space a fixed column leaves.

#[path = "common/edit.rs"]
mod edit_common;

use std::path::PathBuf;

use edit_common::{create_shape, pixel_at as pixel, render_page_rgba, run_ops};
use figstudio_fig::Document;
use figstudio_fig::edit::{EditOp, History};

/// `stacks_wrap.fig` is used because its schema knows the GRID stack mode.
fn grid_capable_page() -> (Document, figstudio_fig::Guid, History) {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/stacks_wrap.fig");
    let mut doc = Document::open(path).unwrap();
    let mut history = History::new(30);
    let page = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreatePage {
            id: None,
            name: "Grid tracks".into(),
        }],
    )[0];
    (doc, page, history)
}

#[test]
fn a_flexible_column_takes_the_space_a_fixed_column_leaves_in_a_frame() {
    let (mut doc, page, mut history) = grid_capable_page();
    let grid = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 300.0, 40.0],
        None,
    );
    let flexible = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0.0, 0.0, 50.0, 40.0],
        Some("#0000FF"),
    );
    let fixed = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0.0, 0.0, 100.0, 40.0],
        Some("#FF0000"),
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetAutoLayout {
                target: grid,
                mode: "GRID".into(),
                spacing: Some(0.0),
                counter_spacing: Some(0.0),
                padding: Some([0.0; 4]),
                primary_sizing: Some("FIXED".into()),
                counter_sizing: Some("FIXED".into()),
                primary_align: None,
                counter_align: None,
                wrap: None,
            },
            EditOp::SetAutoLayoutGridTrack {
                target: flexible,
                axis: "COLUMN".into(),
                sizing: "FLEX".into(),
                value: 1.0,
            },
            EditOp::SetAutoLayoutGridTrack {
                target: fixed,
                axis: "COLUMN".into(),
                sizing: "FIXED".into(),
                value: 100.0,
            },
        ],
    );

    // The fixed column is the second track: it starts where the 200px flexible track ends. The
    // frame's default white fill shows through the empty flexible track.
    let px = render_page_rgba(&doc, page, 320, 40);
    assert_eq!(pixel(&px, 320, 199, 20), [255, 255, 255, 255]);
    assert_eq!(pixel(&px, 320, 200, 20), [255, 0, 0, 255]);
    assert_eq!(pixel(&px, 320, 299, 20), [255, 0, 0, 255]);
    assert_eq!(pixel(&px, 320, 300, 20), [0, 0, 0, 0]);
}
