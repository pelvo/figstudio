//! Auto-layout child `minSize` / `maxSize` (set and cleared per axis) and `GRID` column and
//! row spans on children.

mod common;

use common::{assert_pair_near, create_shape, open_doc, pos_of, run_ops, size_of, try_run_ops};
use figstudio_fig::edit::EditOp;
use figstudio_fig::{Document, Guid, Val};

fn stack_op(target: Guid, mode: &str, primary: &str, counter: &str, spacing: f64) -> EditOp {
    EditOp::SetAutoLayout {
        target,
        mode: mode.into(),
        spacing: Some(spacing),
        counter_spacing: Some(0.0),
        padding: Some([0.0; 4]),
        primary_sizing: Some(primary.into()),
        counter_sizing: Some(counter.into()),
        primary_align: None,
        counter_align: None,
        wrap: None,
    }
}

fn bounds_op(
    target: Guid,
    min_size: Option<[Option<f64>; 2]>,
    max_size: Option<[Option<f64>; 2]>,
) -> EditOp {
    EditOp::SetAutoLayoutChild {
        target,
        primary_fill: None,
        counter_stretch: None,
        positioning: None,
        min_size,
        max_size,
    }
}

fn span_op(target: Guid, column_span: Option<u32>, row_span: Option<u32>) -> EditOp {
    EditOp::SetAutoLayoutGridChild {
        target,
        column: None,
        row: None,
        column_span,
        row_span,
        align_horizontal: None,
        align_vertical: None,
    }
}

/// The stored `minSize` or `maxSize` as `(x, y)`, or `None` when the field is absent.
fn bound_of(doc: &Document, id: Guid, field: &str) -> Option<(f64, f64)> {
    let value = doc.node(id)?.data.get(field)?.get("value")?;
    let axis = |name: &str| value.get(name).and_then(Val::as_f32).map(f64::from);
    Some((axis("x")?, axis("y")?))
}

/// A fill child of a `HUG` frame contributes its clamped width, so the frame hugs `maxSize`.
#[test]
fn fill_child_in_hug_frame_stops_at_its_max_width() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 300.0, 100.0],
    );
    let child = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        frame,
        [0.0, 0.0, 200.0, 40.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            stack_op(frame, "HORIZONTAL", "HUG", "FIXED", 0.0),
            EditOp::SetAutoLayoutChild {
                target: child,
                primary_fill: Some(true),
                counter_stretch: None,
                positioning: None,
                min_size: None,
                max_size: Some([Some(80.0), None]),
            },
        ],
    );
    assert_pair_near(
        size_of(&doc, child),
        (80.0, 40.0),
        "fill child is capped at maxSize.x",
    );
    assert_pair_near(
        size_of(&doc, frame),
        (80.0, 100.0),
        "HUG frame width follows the capped fill child",
    );
}

/// A child with `gridColumnSpan = 2` covers both columns: the columns it spans grow to fit it.
#[test]
fn grid_child_spanning_two_columns_covers_both_tracks() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let grid = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 400.0, 300.0],
    );
    let first = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0.0, 0.0, 50.0, 20.0],
    );
    let second = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0.0, 0.0, 50.0, 20.0],
    );
    let wide = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0.0, 0.0, 300.0, 20.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            stack_op(grid, "GRID", "FIXED", "FIXED", 10.0),
            span_op(wide, Some(2), None),
        ],
    );
    // Three children in two columns: `first` and `second` fill row 0, `wide` starts row 1.
    // Columns are 50 + 10 + 50 = 110 wide; the 190 px shortfall splits evenly: 95 px each.
    assert_pair_near(
        pos_of(&doc, wide),
        (0.0, 20.0),
        "spanning child starts row 1",
    );
    assert_pair_near(
        pos_of(&doc, second),
        (155.0, 0.0),
        "second column grew to 145",
    );
    assert_pair_near(
        size_of(&doc, wide),
        (300.0, 20.0),
        "spanning child keeps its size",
    );
    assert_pair_near(
        pos_of(&doc, first),
        (0.0, 0.0),
        "first column starts at padding",
    );
}

/// `min > max` is refused and leaves the stored bounds as they were; `null` clears an axis.
#[test]
fn min_above_max_is_refused_and_null_clears_the_bound() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 300.0, 100.0],
    );
    let child = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        frame,
        [0.0, 0.0, 40.0, 20.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            stack_op(frame, "HORIZONTAL", "FIXED", "FIXED", 0.0),
            bounds_op(child, None, Some([Some(50.0), Some(50.0)])),
        ],
    );

    let err = try_run_ops(
        &mut doc,
        &mut history,
        &[bounds_op(child, Some([Some(80.0), None]), None)],
    )
    .unwrap_err();
    assert!(
        format!("{err}").contains("exceeds"),
        "unexpected error: {err}"
    );
    assert_eq!(bound_of(&doc, child, "minSize"), None);
    assert_eq!(bound_of(&doc, child, "maxSize"), Some((50.0, 50.0)));

    run_ops(
        &mut doc,
        &mut history,
        &[bounds_op(child, None, Some([None, None]))],
    );
    assert!(doc.node(child).unwrap().data.get("maxSize").is_none());
}

/// A span must be at least 1 and no wider than the grid's column count; otherwise the op fails
/// and the document is unchanged.
#[test]
fn grid_span_outside_the_track_count_is_refused() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let grid = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 400.0, 300.0],
    );
    let mut kids = Vec::new();
    for _ in 0..3 {
        kids.push(create_shape(
            &mut doc,
            &mut history,
            "RECTANGLE",
            grid,
            [0.0, 0.0, 50.0, 20.0],
        ));
    }
    run_ops(
        &mut doc,
        &mut history,
        &[stack_op(grid, "GRID", "FIXED", "FIXED", 10.0)],
    );
    let child = kids[2];
    for span in [0, 3] {
        assert!(
            try_run_ops(&mut doc, &mut history, &[span_op(child, Some(span), None)]).is_err(),
            "column span {span} should be refused for 2 columns"
        );
    }
    assert!(
        doc.node(child)
            .unwrap()
            .data
            .get("gridColumnSpan")
            .is_none()
    );
}
