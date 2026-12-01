//! Regression tests for PR #90 round-4 Batch B (PB-3 and IN-2):
//! - Layout-driven container resizes propagate child constraints and reject
//!   unsupported `BOOLEAN_OPERATION` size changes atomically in the same transaction.
//! - Stretched Auto-Layout children shrink with their container or line while
//!   honoring `minSize`.

use std::path::PathBuf;

use figstudio_fig::edit::geometry::{PathCmd, decode_path_commands};
use figstudio_fig::edit::vector_net::BooleanOp;
use figstudio_fig::edit::{EditOp, History, execute_edit_ops};
use figstudio_fig::{Document, Guid, Val};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn open_doc() -> (Document, Guid, History) {
    let doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    (doc, page, History::new(32))
}

fn run_ops(doc: &mut Document, history: &mut History, ops: &[EditOp]) -> Vec<Guid> {
    execute_edit_ops(doc, history, ops, None, None, false)
        .unwrap()
        .0
        .created_ids
}

fn create_shape(
    doc: &mut Document,
    history: &mut History,
    kind: &str,
    parent: Guid,
    [x, y, width, height]: [f64; 4],
) -> Guid {
    run_ops(
        doc,
        history,
        &[EditOp::CreateShape {
            id: None,
            kind: kind.into(),
            parent,
            name: None,
            x,
            y,
            width,
            height,
            corner_radius: 0.0,
            fill_hex: Some("#336699".into()),
            count: None,
            star_inner_scale: None,
        }],
    )[0]
}

fn set_stack(
    doc: &mut Document,
    history: &mut History,
    target: Guid,
    mode: &str,
    sizing: (&str, &str),
    wrap: Option<bool>,
) {
    run_ops(
        doc,
        history,
        &[EditOp::SetAutoLayout {
            target,
            mode: mode.into(),
            spacing: Some(0.0),
            padding: Some([0.0, 0.0, 0.0, 0.0]),
            primary_sizing: Some(sizing.0.into()),
            counter_sizing: Some(sizing.1.into()),
            primary_align: None,
            counter_align: None,
            wrap,
            counter_spacing: wrap.map(|_| 0.0),
        }],
    );
}

fn child_op(
    target: Guid,
    primary_fill: Option<bool>,
    counter_stretch: Option<bool>,
    positioning: Option<&str>,
    min_size: Option<[f64; 2]>,
) -> EditOp {
    EditOp::SetAutoLayoutChild {
        target,
        primary_fill,
        counter_stretch,
        positioning: positioning.map(str::to_string),
        min_size,
        max_size: None,
    }
}

fn resize_op(target: Guid, width: f64, height: f64) -> EditOp {
    EditOp::Resize {
        target,
        width,
        height,
    }
}

fn constraints_op(target: Guid, h: &str, v: &str) -> EditOp {
    EditOp::SetConstraints {
        target,
        horizontal: Some(h.into()),
        vertical: Some(v.into()),
    }
}

fn assert_atomic_err(doc: &mut Document, history: &mut History, ops: &[EditOp]) {
    let rev_before = doc.revision;
    let undo_before = history.undo_len();
    let bytes_before = doc.to_bytes().unwrap();
    assert!(
        execute_edit_ops(doc, history, ops, None, None, false).is_err(),
        "expected edit op to fail atomically: {ops:?}"
    );
    assert_eq!(doc.revision, rev_before);
    assert_eq!(history.undo_len(), undo_before);
    assert_eq!(doc.to_bytes().unwrap(), bytes_before);
}

fn size_of(doc: &Document, id: Guid) -> (f64, f64) {
    let data = &doc.node(id).unwrap().data;
    (
        f64::from(data.path(&["size", "x"]).and_then(Val::as_f32).unwrap()),
        f64::from(data.path(&["size", "y"]).and_then(Val::as_f32).unwrap()),
    )
}

fn pos_of(doc: &Document, id: Guid) -> (f64, f64) {
    let data = &doc.node(id).unwrap().data;
    (
        f64::from(
            data.path(&["transform", "m02"])
                .and_then(Val::as_f32)
                .unwrap(),
        ),
        f64::from(
            data.path(&["transform", "m12"])
                .and_then(Val::as_f32)
                .unwrap(),
        ),
    )
}

fn fill_geometry_max_xy(doc: &Document, id: Guid) -> (f32, f32) {
    let node = doc.node(id).unwrap();
    let blob_idx = node
        .data
        .get("fillGeometry")
        .unwrap()
        .items()
        .first()
        .unwrap()
        .get("commandsBlob")
        .and_then(Val::as_u32)
        .unwrap() as usize;
    let cmds = decode_path_commands(&doc.blobs[blob_idx]).unwrap();
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for cmd in cmds {
        match cmd {
            PathCmd::MoveTo(x, y)
            | PathCmd::LineTo(x, y)
            | PathCmd::QuadTo(_, _, x, y)
            | PathCmd::CubicTo(_, _, _, _, x, y) => {
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
            PathCmd::Close => {}
        }
    }
    (max_x, max_y)
}

fn assert_pair_near(actual: (f64, f64), expected: (f64, f64), label: &str) {
    assert!(
        (actual.0 - expected.0).abs() < 1e-3 && (actual.1 - expected.1).abs() < 1e-3,
        "{label}: expected {expected:?}, got {actual:?}"
    );
}

#[test]
fn layout_driven_fill_frame_propagates_constraints_and_rebuilds_geometry_in_one_txn() {
    let (mut doc, page, mut history) = open_doc();

    let stack = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 100.0],
    );
    set_stack(
        &mut doc,
        &mut history,
        stack,
        "HORIZONTAL",
        ("FIXED", "FIXED"),
        None,
    );

    let inner = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        stack,
        [0.0, 0.0, 200.0, 100.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[child_op(inner, Some(true), Some(true), None, None)],
    );

    let stretch_rect = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        inner,
        [10.0, 10.0, 180.0, 80.0],
    );
    let max_rect = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        inner,
        [140.0, 10.0, 40.0, 20.0],
    );
    let center_rect = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        inner,
        [80.0, 10.0, 40.0, 20.0],
    );
    let nested_frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        inner,
        [10.0, 10.0, 180.0, 80.0],
    );
    let grandchild = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        nested_frame,
        [10.0, 10.0, 160.0, 60.0],
    );

    run_ops(
        &mut doc,
        &mut history,
        &[
            constraints_op(stretch_rect, "STRETCH", "STRETCH"),
            constraints_op(max_rect, "MAX", "MIN"),
            constraints_op(center_rect, "CENTER", "MIN"),
            constraints_op(nested_frame, "STRETCH", "STRETCH"),
            constraints_op(grandchild, "STRETCH", "STRETCH"),
        ],
    );

    let undo_before = history.undo_len();
    run_ops(&mut doc, &mut history, &[resize_op(stack, 400.0, 140.0)]);
    assert_eq!(history.undo_len(), undo_before + 1);

    assert_pair_near(size_of(&doc, inner), (400.0, 140.0), "inner size");
    assert_pair_near(
        size_of(&doc, stretch_rect),
        (380.0, 120.0),
        "stretch_rect size",
    );
    assert_pair_near(pos_of(&doc, stretch_rect), (10.0, 10.0), "stretch_rect pos");
    assert_pair_near(pos_of(&doc, max_rect), (340.0, 10.0), "max_rect pos");
    assert_pair_near(size_of(&doc, max_rect), (40.0, 20.0), "max_rect size");
    assert_pair_near(pos_of(&doc, center_rect), (180.0, 10.0), "center_rect pos");
    assert_pair_near(
        size_of(&doc, nested_frame),
        (380.0, 120.0),
        "nested_frame size",
    );
    assert_pair_near(size_of(&doc, grandchild), (360.0, 100.0), "grandchild size");

    let (sr_w, sr_h) = fill_geometry_max_xy(&doc, stretch_rect);
    assert!((sr_w - 380.0).abs() < 1e-2 && (sr_h - 120.0).abs() < 1e-2);
    let (gc_w, gc_h) = fill_geometry_max_xy(&doc, grandchild);
    assert!((gc_w - 360.0).abs() < 1e-2 && (gc_h - 100.0).abs() < 1e-2);

    // Single undo reverts stack, inner frame, and all constrained descendants together.
    history.undo(&mut doc).unwrap();
    assert_pair_near(size_of(&doc, stack), (200.0, 100.0), "stack after undo");
    assert_pair_near(size_of(&doc, inner), (200.0, 100.0), "inner after undo");
    assert_pair_near(
        size_of(&doc, stretch_rect),
        (180.0, 80.0),
        "stretch_rect after undo",
    );
    assert_pair_near(pos_of(&doc, max_rect), (140.0, 10.0), "max_rect after undo");
    assert_pair_near(
        size_of(&doc, grandchild),
        (160.0, 60.0),
        "grandchild after undo",
    );
}

#[test]
fn layout_driven_fill_frame_rejects_boolean_resize_atomically_but_allows_position_only_move() {
    let (mut doc, page, mut history) = open_doc();

    let stack = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 100.0],
    );
    set_stack(
        &mut doc,
        &mut history,
        stack,
        "HORIZONTAL",
        ("FIXED", "FIXED"),
        None,
    );

    let inner = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        stack,
        [0.0, 0.0, 200.0, 100.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[child_op(inner, Some(true), None, None, None)],
    );

    let a = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        inner,
        [10.0, 10.0, 40.0, 40.0],
    );
    let b = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        inner,
        [30.0, 10.0, 40.0, 40.0],
    );
    let bool_id = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::BooleanCombine {
            operation: BooleanOp::Union,
            targets: vec![a, b],
            name: Some("Union".into()),
            ordered: true,
        }],
    )[0];
    let orig_pos = pos_of(&doc, bool_id);
    let orig_sz = size_of(&doc, bool_id);

    run_ops(
        &mut doc,
        &mut history,
        &[constraints_op(bool_id, "SCALE", "MIN")],
    );
    assert_atomic_err(&mut doc, &mut history, &[resize_op(stack, 400.0, 100.0)]);

    run_ops(
        &mut doc,
        &mut history,
        &[constraints_op(bool_id, "STRETCH", "MIN")],
    );
    assert_atomic_err(&mut doc, &mut history, &[resize_op(stack, 400.0, 100.0)]);

    // Position-only constraint (`MAX`) moves the boolean cleanly without resizing it.
    run_ops(
        &mut doc,
        &mut history,
        &[constraints_op(bool_id, "MAX", "MIN")],
    );
    run_ops(&mut doc, &mut history, &[resize_op(stack, 400.0, 100.0)]);
    assert_pair_near(
        size_of(&doc, inner),
        (400.0, 100.0),
        "inner size after MAX move",
    );
    assert_pair_near(
        pos_of(&doc, bool_id),
        (orig_pos.0 + 200.0, orig_pos.1),
        "boolean pos after MAX move",
    );
    assert_pair_near(size_of(&doc, bool_id), orig_sz, "boolean size unchanged");
}

#[test]
fn hug_stack_propagates_constraints_to_absolute_children_and_rejects_boolean_resize() {
    let (mut doc, page, mut history) = open_doc();

    let stack = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 100.0, 50.0],
    );
    set_stack(
        &mut doc,
        &mut history,
        stack,
        "HORIZONTAL",
        ("HUG", "HUG"),
        None,
    );

    let flow = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        stack,
        [0.0, 0.0, 100.0, 50.0],
    );
    let abs_rect = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        stack,
        [0.0, 0.0, 100.0, 50.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            child_op(abs_rect, None, None, Some("ABSOLUTE"), None),
            EditOp::Move {
                target: abs_rect,
                x: 0.0,
                y: 0.0,
                relative: false,
            },
        ],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[constraints_op(abs_rect, "STRETCH", "MIN")],
    );
    assert_pair_near(
        size_of(&doc, stack),
        (100.0, 50.0),
        "hug stack before growth",
    );

    run_ops(&mut doc, &mut history, &[resize_op(flow, 250.0, 50.0)]);
    assert_pair_near(size_of(&doc, stack), (250.0, 50.0), "hug stack size");
    assert_pair_near(
        size_of(&doc, abs_rect),
        (250.0, 50.0),
        "absolute stretch rect size",
    );
    assert!((fill_geometry_max_xy(&doc, abs_rect).0 - 250.0).abs() < 1e-2);

    // Add an ABSOLUTE SCALE boolean child: growing flow sibling must fail atomically.
    let ba = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        stack,
        [10.0, 5.0, 30.0, 20.0],
    );
    let bb = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        stack,
        [25.0, 5.0, 30.0, 20.0],
    );
    let abs_bool = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::BooleanCombine {
            operation: BooleanOp::Union,
            targets: vec![ba, bb],
            name: Some("AbsUnion".into()),
            ordered: true,
        }],
    )[0];
    run_ops(
        &mut doc,
        &mut history,
        &[child_op(abs_bool, None, None, Some("ABSOLUTE"), None)],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[constraints_op(abs_bool, "SCALE", "MIN")],
    );

    assert_atomic_err(&mut doc, &mut history, &[resize_op(flow, 300.0, 50.0)]);

    // Position-only ABSOLUTE boolean (`MAX`) moves cleanly on HUG growth.
    let orig_bool_pos = pos_of(&doc, abs_bool);
    let orig_bool_sz = size_of(&doc, abs_bool);
    run_ops(
        &mut doc,
        &mut history,
        &[constraints_op(abs_bool, "MAX", "MIN")],
    );
    run_ops(&mut doc, &mut history, &[resize_op(flow, 300.0, 50.0)]);
    assert_pair_near(
        size_of(&doc, stack),
        (300.0, 50.0),
        "hug stack size after MAX",
    );
    assert_pair_near(
        pos_of(&doc, abs_bool),
        (orig_bool_pos.0 + 50.0, orig_bool_pos.1),
        "absolute boolean pos after MAX",
    );
    assert_pair_near(
        size_of(&doc, abs_bool),
        orig_bool_sz,
        "absolute boolean size unchanged",
    );
}

#[test]
fn constrained_scale_overflow_beyond_f32_rejects_atomically() {
    let (mut doc, page, mut history) = open_doc();

    // 1. Layout-driven FILL frame scaling a child past f32::MAX fails atomically.
    let stack = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 1e-5, 10.0],
    );
    set_stack(
        &mut doc,
        &mut history,
        stack,
        "HORIZONTAL",
        ("FIXED", "FIXED"),
        None,
    );
    let inner = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        stack,
        [0.0, 0.0, 1e-5, 10.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[child_op(inner, Some(true), None, None, None)],
    );
    let child = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        inner,
        [0.0, 0.0, 100.0, 10.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[constraints_op(child, "SCALE", "MIN")],
    );
    assert_atomic_err(&mut doc, &mut history, &[resize_op(stack, 1e35, 10.0)]);

    // 2. Direct Resize on a non-stack frame scaling a child past f32::MAX fails atomically.
    let direct = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 50.0, 1e-5, 10.0],
    );
    let direct_child = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        direct,
        [0.0, 0.0, 100.0, 10.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[constraints_op(direct_child, "SCALE", "MIN")],
    );
    assert_atomic_err(&mut doc, &mut history, &[resize_op(direct, 1e35, 10.0)]);
}

#[test]
fn stretched_children_shrink_in_fixed_horizontal_and_vertical_stacks() {
    let (mut doc, page, mut history) = open_doc();

    // Fixed single-line HORIZONTAL stack shrunk from height 100 to 40.
    let row = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 100.0],
    );
    set_stack(
        &mut doc,
        &mut history,
        row,
        "HORIZONTAL",
        ("FIXED", "FIXED"),
        None,
    );
    let row_a = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        row,
        [0.0, 0.0, 50.0, 100.0],
    );
    let row_b = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        row,
        [0.0, 0.0, 50.0, 100.0],
    );
    let row_frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        row,
        [0.0, 0.0, 50.0, 100.0],
    );
    let row_frame_child = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        row_frame,
        [10.0, 10.0, 30.0, 80.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            child_op(row_a, None, Some(true), None, None),
            child_op(row_b, None, Some(true), None, Some([0.0, 55.0])),
            child_op(row_frame, None, Some(true), None, None),
            constraints_op(row_frame_child, "MIN", "STRETCH"),
        ],
    );

    run_ops(&mut doc, &mut history, &[resize_op(row, 200.0, 40.0)]);
    assert_pair_near(size_of(&doc, row_a), (50.0, 40.0), "row stretched child");
    assert_pair_near(
        size_of(&doc, row_b),
        (50.0, 55.0),
        "row stretched child with minSize",
    );
    assert_pair_near(
        size_of(&doc, row_frame),
        (50.0, 40.0),
        "row stretched frame",
    );
    assert_pair_near(
        size_of(&doc, row_frame_child),
        (30.0, 20.0),
        "constrained child inside shrunk stretched frame",
    );

    // Mirror: fixed single-line VERTICAL stack shrunk from width 100 to 40.
    let col = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 200.0, 100.0, 200.0],
    );
    set_stack(
        &mut doc,
        &mut history,
        col,
        "VERTICAL",
        ("FIXED", "FIXED"),
        None,
    );
    let col_a = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        col,
        [0.0, 0.0, 100.0, 50.0],
    );
    let col_b = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        col,
        [0.0, 0.0, 100.0, 50.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            child_op(col_a, None, Some(true), None, None),
            child_op(col_b, None, Some(true), None, Some([55.0, 0.0])),
        ],
    );

    run_ops(&mut doc, &mut history, &[resize_op(col, 40.0, 200.0)]);
    assert_pair_near(size_of(&doc, col_a), (40.0, 50.0), "col stretched child");
    assert_pair_near(
        size_of(&doc, col_b),
        (55.0, 50.0),
        "col stretched child with minSize",
    );
}

#[test]
fn stretched_child_shrinks_with_sibling_in_hug_and_wrapped_stacks() {
    let (mut doc, page, mut history) = open_doc();

    // 1. HUG counter-axis row: shrinking fixed sibling shrinks both row and STRETCH sibling.
    let hug_row = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 80.0],
    );
    set_stack(
        &mut doc,
        &mut history,
        hug_row,
        "HORIZONTAL",
        ("FIXED", "HUG"),
        None,
    );
    let fixed_sib = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        hug_row,
        [0.0, 0.0, 50.0, 80.0],
    );
    let stretch_sib = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        hug_row,
        [0.0, 0.0, 50.0, 20.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[child_op(stretch_sib, None, Some(true), None, None)],
    );
    assert_pair_near(
        size_of(&doc, stretch_sib),
        (50.0, 80.0),
        "stretch_sib initially 80",
    );

    run_ops(&mut doc, &mut history, &[resize_op(fixed_sib, 50.0, 30.0)]);
    assert_pair_near(
        size_of(&doc, hug_row),
        (200.0, 30.0),
        "hug_row shrunk to 30",
    );
    assert_pair_near(
        size_of(&doc, stretch_sib),
        (50.0, 30.0),
        "stretch_sib shrunk to 30",
    );

    // With minSize.y = 45 on stretch_sib, row and stretch_sib respect the floor.
    run_ops(
        &mut doc,
        &mut history,
        &[child_op(
            stretch_sib,
            None,
            Some(true),
            None,
            Some([0.0, 45.0]),
        )],
    );
    assert_pair_near(
        size_of(&doc, hug_row),
        (200.0, 45.0),
        "hug_row minSize floor",
    );
    assert_pair_near(
        size_of(&doc, stretch_sib),
        (50.0, 45.0),
        "stretch_sib minSize floor",
    );

    // 2. Multi-line WRAP row: shrinking line-1 fixed sibling shrinks line-1 STRETCH sibling
    //    and pulls line-2 up.
    let wrap_row = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 200.0, 100.0, 200.0],
    );
    set_stack(
        &mut doc,
        &mut history,
        wrap_row,
        "HORIZONTAL",
        ("FIXED", "FIXED"),
        Some(true),
    );
    let l1_fixed = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        wrap_row,
        [0.0, 0.0, 40.0, 80.0],
    );
    let l1_stretch = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        wrap_row,
        [0.0, 0.0, 40.0, 20.0],
    );
    let l2_item = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        wrap_row,
        [0.0, 0.0, 80.0, 30.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[child_op(l1_stretch, None, Some(true), None, None)],
    );
    assert_pair_near(
        size_of(&doc, l1_stretch),
        (40.0, 80.0),
        "l1_stretch initially 80",
    );
    assert_pair_near(
        pos_of(&doc, l2_item),
        (0.0, 80.0),
        "l2_item initially at y=80",
    );

    run_ops(&mut doc, &mut history, &[resize_op(l1_fixed, 40.0, 25.0)]);
    assert_pair_near(
        size_of(&doc, l1_stretch),
        (40.0, 25.0),
        "l1_stretch shrunk to 25",
    );
    assert_pair_near(
        pos_of(&doc, l2_item),
        (0.0, 25.0),
        "l2_item moved up to y=25",
    );
}
