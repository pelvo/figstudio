//! `GRID` track sizing: `SetAutoLayoutGridTrack` stores a column's or row's sizing on its anchor
//! child, the solver places children by it, and the stored sizing survives a save and reload.

mod common;

use common::{
    assert_atomic_err, assert_pair_near, create_shape, open_doc, pos_of, run_ops, size_of,
};
use figstudio_fig::edit::EditOp;
use figstudio_fig::edit::autolayout::{GridTrack, GridTrackSizing, grid_tracks};
use figstudio_fig::{Document, Guid};

/// A GRID container with no gaps and no padding, sized FIXED on both axes or HUG on its width.
fn grid_op(target: Guid, primary_sizing: &str) -> EditOp {
    EditOp::SetAutoLayout {
        target,
        mode: "GRID".into(),
        spacing: Some(0.0),
        counter_spacing: Some(0.0),
        padding: Some([0.0; 4]),
        primary_sizing: Some(primary_sizing.into()),
        counter_sizing: Some("FIXED".into()),
        primary_align: None,
        counter_align: None,
        wrap: None,
    }
}

fn track_op(anchor: Guid, axis: &str, sizing: &str, value: f64) -> EditOp {
    EditOp::SetAutoLayoutGridTrack {
        target: anchor,
        axis: axis.into(),
        sizing: sizing.into(),
        value,
    }
}

/// A 300 x 100 FIXED grid on the page with two child rectangles, the first 50 wide and the second
/// 100 wide. Two children make two columns, so the first anchors column 1 and the second column 2.
fn two_column_grid(
    doc: &mut Document,
    history: &mut figstudio_fig::edit::History,
    page: Guid,
) -> (Guid, Guid, Guid) {
    let grid = create_shape(doc, history, "FRAME", page, [0.0, 0.0, 300.0, 100.0]);
    let first = create_shape(doc, history, "RECTANGLE", grid, [0.0, 0.0, 50.0, 20.0]);
    let second = create_shape(doc, history, "RECTANGLE", grid, [0.0, 0.0, 100.0, 20.0]);
    (grid, first, second)
}

#[test]
fn grid_alignment_moves_an_item_within_its_cell_and_round_trips() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let (grid, first, second) = two_column_grid(&mut doc, &mut history, page);
    run_ops(
        &mut doc,
        &mut history,
        &[
            grid_op(grid, "FIXED"),
            track_op(first, "COLUMN", "FIXED", 120.),
            track_op(first, "ROW", "FIXED", 80.),
        ],
    );
    let before = doc.to_bytes().unwrap();
    let align = |horizontal: &str, vertical: &str| -> EditOp {
        serde_json::from_value(serde_json::json!({
            "op": "set_auto_layout_grid_child", "target": first.to_string(),
            "align_horizontal": horizontal, "align_vertical": vertical,
        }))
        .unwrap()
    };
    run_ops(&mut doc, &mut history, &[align("MAX", "CENTER")]);
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    assert_pair_near(pos_of(&reopened, first), (70., 30.), "right and center");
    assert_pair_near(pos_of(&reopened, second), (120., 0.), "next column");
    assert_eq!(size_of(&reopened, first), (50., 20.));
    let data = &reopened.node(first).unwrap().data;
    assert_eq!(data.text("gridChildHorizontalAlign"), Some("MAX"));
    assert_eq!(data.text("gridChildVerticalAlign"), Some("CENTER"));
    assert_atomic_err(&mut doc, &mut history, &[align("MAX", "INVALID")]);
    run_ops(&mut doc, &mut history, &[align("CENTER", "MAX")]);
    assert_pair_near(pos_of(&doc, first), (35., 60.), "center and bottom");
    run_ops(&mut doc, &mut history, &[align("MIN", "AUTO")]);
    assert_pair_near(pos_of(&doc, first), (0., 0.), "reset child alignment");
    for _ in 0..3 {
        history.undo(&mut doc).unwrap();
    }
    assert_eq!(doc.to_bytes().unwrap(), before);
}

#[test]
fn a_single_track_size_cannot_overwrite_independent_grid_bounds() {
    use figstudio_fig::{Obj, Val};
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let (grid, first, second) = two_column_grid(&mut doc, &mut history, page);
    run_ops(&mut doc, &mut history, &[grid_op(grid, "FIXED")]);
    let bound = |value| {
        Val::Obj(Obj::from([
            ("type", Val::Enum("FIXED")),
            ("value", Val::Float(value)),
        ]))
    };
    let entry = Val::Obj(Obj::from([
        ("id", first.to_val()),
        (
            "trackSize",
            Val::Obj(Obj::from([
                ("minSizing", bound(80.)),
                ("maxSizing", bound(120.)),
            ])),
        ),
    ]));
    common::apply_field(
        &mut doc,
        grid,
        "gridColumnsSizing",
        Val::Obj(Obj::from([("entries", Val::Arr(vec![entry]))])),
    );
    let mut doc = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let old = doc
        .node(grid)
        .unwrap()
        .data
        .get("gridColumnsSizing")
        .unwrap()
        .clone()
        .into_owned();
    let position = pos_of(&doc, second);
    common::assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[track_op(first, "COLUMN", "FIXED", 90.)],
        "independent",
    );
    assert!(grid_tracks(&doc, grid, true).is_err());
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Move {
            target: grid,
            x: 12.,
            y: 20.,
            relative: false,
        }],
    );
    assert_eq!(pos_of(&doc, second), position);
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    assert_eq!(
        reopened.node(grid).unwrap().data.get("gridColumnsSizing"),
        Some(&old)
    );
}

/// The stored track sizing reads back after a save and reload, so the op writes the file.
#[test]
fn grid_track_sizing_round_trips_through_bytes() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let (grid, first, second) = two_column_grid(&mut doc, &mut history, page);
    run_ops(
        &mut doc,
        &mut history,
        &[
            grid_op(grid, "FIXED"),
            track_op(first, "COLUMN", "FLEX", 2.0),
            track_op(second, "COLUMN", "FIXED", 120.0),
            track_op(first, "ROW", "HUG", 0.0),
        ],
    );

    let reloaded = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    assert_eq!(
        grid_tracks(&reloaded, grid, true).unwrap(),
        vec![
            GridTrack {
                anchor: Some(first),
                sizing: GridTrackSizing::Flex(2.0),
            },
            GridTrack {
                anchor: Some(second),
                sizing: GridTrackSizing::Fixed(120.0),
            },
        ]
    );
    assert_eq!(
        grid_tracks(&reloaded, grid, false).unwrap()[0].sizing,
        GridTrackSizing::Hug
    );
}

/// Negative or non-finite sizes, unknown sizing kinds and axes, a child that anchors nothing, and
/// an unknown anchor are all refused, and the document is left as it was.
#[test]
fn invalid_grid_track_settings_are_refused_and_change_nothing() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let (grid, first, second) = two_column_grid(&mut doc, &mut history, page);
    run_ops(&mut doc, &mut history, &[grid_op(grid, "FIXED")]);
    let loose = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [0.0, 0.0, 10.0, 10.0],
    );

    for bad in [
        track_op(first, "COLUMN", "FIXED", -1.0),
        track_op(first, "COLUMN", "FIXED", f64::NAN),
        track_op(first, "COLUMN", "FIXED", f64::INFINITY),
        track_op(first, "COLUMN", "FIXED", f64::MAX),
        track_op(first, "COLUMN", "BOGUS", 10.0),
        track_op(first, "DIAGONAL", "FIXED", 10.0),
        // Both children sit in row 0, so the second is not that row's anchor.
        track_op(second, "ROW", "FLEX", 1.0),
        // A child of the page is not in a GRID.
        track_op(loose, "COLUMN", "FIXED", 10.0),
        track_op(Guid(9, 9999), "COLUMN", "FIXED", 10.0),
    ] {
        assert_atomic_err(&mut doc, &mut history, &[bad]);
    }
    assert_eq!(
        grid_tracks(&doc, grid, true).unwrap()[0].sizing,
        GridTrackSizing::Hug
    );
}

/// Fixed 100 and flexible columns share a 300px frame: the flexible column gets the 200px left.
#[test]
fn flexible_column_takes_the_space_a_fixed_column_leaves() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let (grid, first, second) = two_column_grid(&mut doc, &mut history, page);
    run_ops(
        &mut doc,
        &mut history,
        &[
            grid_op(grid, "FIXED"),
            track_op(first, "COLUMN", "FLEX", 1.0),
            track_op(second, "COLUMN", "FIXED", 100.0),
        ],
    );
    assert_pair_near(
        pos_of(&doc, first),
        (0.0, 0.0),
        "flexible column starts at the frame edge",
    );
    assert_pair_near(
        pos_of(&doc, second),
        (200.0, 0.0),
        "fixed column starts after the 200px flexible column",
    );
    assert_pair_near(
        size_of(&doc, grid),
        (300.0, 100.0),
        "FIXED frame keeps its size",
    );
}

/// Flexible columns share the space by weight: weights 1 and 3 of 300px leave 75 and 225.
#[test]
fn flexible_columns_share_the_frame_by_weight() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let (grid, first, second) = two_column_grid(&mut doc, &mut history, page);
    run_ops(
        &mut doc,
        &mut history,
        &[
            grid_op(grid, "FIXED"),
            track_op(first, "COLUMN", "FLEX", 1.0),
            track_op(second, "COLUMN", "FLEX", 3.0),
        ],
    );
    assert_pair_near(
        pos_of(&doc, second),
        (75.0, 0.0),
        "second column starts at 1/4 of 300px",
    );
}

#[test]
fn a_flexible_track_reserves_space_for_its_neighbours_content() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let (grid, first, second) = two_column_grid(&mut doc, &mut history, page);
    for weight in [1.0, 0.0] {
        run_ops(
            &mut doc,
            &mut history,
            &[
                grid_op(grid, "FIXED"),
                track_op(first, "COLUMN", "FLEX", 3.0),
                track_op(second, "COLUMN", "FLEX", weight),
            ],
        );
        // The second child needs 100 px even if its weighted share is only 75 px or zero.
        assert_pair_near(
            pos_of(&doc, second),
            (200.0, 0.0),
            "right edge stays inside the frame",
        );
    }
}

#[test]
fn equal_flexible_tracks_in_a_hug_grid_fit_the_largest_child() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let (grid, first, second) = two_column_grid(&mut doc, &mut history, page);
    run_ops(
        &mut doc,
        &mut history,
        &[
            grid_op(grid, "HUG"),
            track_op(first, "COLUMN", "FLEX", 1.0),
            track_op(second, "COLUMN", "FLEX", 1.0),
        ],
    );
    assert_pair_near(size_of(&doc, grid), (200., 100.), "two equal tracks");
    assert_pair_near(pos_of(&doc, second), (100., 0.), "second cell");
    run_ops(
        &mut doc,
        &mut history,
        &[track_op(first, "COLUMN", "FLEX", 0.)],
    );
    assert_pair_near(
        size_of(&doc, grid),
        (150., 100.),
        "zero weight keeps content width",
    );
}

#[test]
fn grid_positions_the_visible_box_of_a_flipped_child() {
    use figstudio_fig::edit::space::{Xform, bounds_in_parent};
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let (grid, first, second) = two_column_grid(&mut doc, &mut history, page);
    common::apply_field(
        &mut doc,
        second,
        "transform",
        Xform {
            m00: -1.,
            m11: -1.,
            ..Xform::IDENTITY
        }
        .to_val(),
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            grid_op(grid, "FIXED"),
            track_op(first, "COLUMN", "FIXED", 120.),
        ],
    );
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let data = &reopened.node(second).unwrap().data;
    let bounds = bounds_in_parent(data).unwrap();
    assert_pair_near(
        (bounds.x0, bounds.y0),
        (120., 0.),
        "top left of mirrored child",
    );
    assert_pair_near(
        (bounds.x1, bounds.y1),
        (220., 20.),
        "bottom right of mirrored child",
    );
    assert_eq!(Xform::of(data).m11, -1.);
}

/// A single flexible column in a Hug frame fits its child.
#[test]
fn flexible_column_in_a_hug_frame_is_as_wide_as_its_child() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let (grid, first, second) = two_column_grid(&mut doc, &mut history, page);
    run_ops(
        &mut doc,
        &mut history,
        &[
            grid_op(grid, "HUG"),
            track_op(first, "COLUMN", "FLEX", 1.0),
            track_op(second, "COLUMN", "FIXED", 100.0),
        ],
    );
    assert_pair_near(
        size_of(&doc, grid),
        (150.0, 100.0),
        "HUG frame is its tracks wide",
    );
    assert_pair_near(
        pos_of(&doc, second),
        (50.0, 0.0),
        "fixed column follows the 50px child column",
    );
}
