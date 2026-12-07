//! Integration tests for Auto-Layout constraint propagation, stretched-child shrinking,
//! baseline alignment, text glyph invalidation, and deep-tree stack safety.

mod common;

use common::{
    assert_atomic_err, assert_atomic_err_contains, assert_pair_near, create_shape, create_text,
    fixture, open_doc, pos_of, run_ops, shape_op, size_of,
};
use figstudio_fig::edit::autolayout::{apply_auto_layout_to_doc, compute_auto_layout};
use figstudio_fig::edit::geometry::{PathCmd, decode_path_commands};
use figstudio_fig::edit::vector_net::BooleanOp;
use figstudio_fig::edit::{EditOp, GuidAlloc, History, Txn, execute_edit_ops};
use figstudio_fig::{Document, Guid, Obj, Val, intern};

fn shape(kind: &str, parent: Guid, x: f64, y: f64) -> EditOp {
    shape_op(kind, parent, None, [x, y, 40.0, 30.0], None)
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

#[test]
fn layout_driven_fill_frame_propagates_constraints_and_rebuilds_geometry_in_one_txn() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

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
    let (mut doc, page, mut history) = open_doc("structure.fig");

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
            a,
            b,
            name: Some("Union".into()),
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
    let (mut doc, page, mut history) = open_doc("structure.fig");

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
            a: ba,
            b: bb,
            name: Some("AbsUnion".into()),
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
    let (mut doc, page, mut history) = open_doc("structure.fig");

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
    let (mut doc, page, mut history) = open_doc("structure.fig");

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
    let (mut doc, page, mut history) = open_doc("structure.fig");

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

#[test]
fn t4_autolayout_inverted_or_nan_min_max_bounds_do_not_panic() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(20);
    let (rep, _) = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateShape {
            id: None,
            kind: "FRAME".into(),
            parent: page,
            name: Some("AL Frame".into()),
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 100.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let frame = rep.created_ids[0];
    {
        let mut t = Txn::new("raw inverted bounds");
        t.set_field(frame, "stackMode", Val::Enum(intern("HORIZONTAL")));
        t.set_field(
            frame,
            "stackPrimarySizing",
            Val::Enum(intern("RESIZE_TO_FIT")),
        );
        t.set_field(
            frame,
            "stackCounterSizing",
            Val::Enum(intern("RESIZE_TO_FIT")),
        );
        t.set_field(
            frame,
            "maxSize",
            Val::Obj(Obj::from([(
                "value",
                Val::Obj(Obj::from([
                    ("x", Val::Float(100.0)),
                    ("y", Val::Float(50.0)),
                ])),
            )])),
        );
        doc.apply_txn(&t).unwrap();
        // Simulate a malformed imported file carrying a pre-existing NaN in `minSize.value.y`.
        let node = doc.nodes.iter_mut().find(|n| n.id == frame).unwrap();
        node.data.set(
            "minSize",
            Val::Obj(Obj::from([(
                "value",
                Val::Obj(Obj::from([
                    ("x", Val::Float(300.0)),
                    ("y", Val::Float(f64::NAN)),
                ])),
            )])),
        );
    }
    let patches = compute_auto_layout(&doc, Some(frame));
    let u = patches
        .iter()
        .find(|u| u.id == frame)
        .expect("the hugging frame is resized");
    // Inverted bounds honour min (300); the NaN min is ignored, so max (50) caps the empty hug (0).
    assert_eq!((u.width, u.height), (300.0, 0.0));
}

#[test]
fn t12_batch_over_eight_nodes_never_touches_unrelated_autolayout_frames() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(20);

    let (rep, _) = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateShape {
            id: None,
            kind: "FRAME".into(),
            parent: page,
            name: Some("Untouched AL".into()),
            x: 500.0,
            y: 500.0,
            width: 999.0,
            height: 777.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let bystander = rep.created_ids[0];
    {
        let mut t = Txn::new("raw stackMode");
        t.set_field(bystander, "stackMode", Val::Enum(intern("HORIZONTAL")));
        t.set_field(
            bystander,
            "stackPrimarySizing",
            Val::Enum(intern("RESIZE_TO_FIT")),
        );
        t.set_field(
            bystander,
            "stackCounterSizing",
            Val::Enum(intern("RESIZE_TO_FIT")),
        );
        doc.apply_txn(&t).unwrap();
    }

    let ops: Vec<EditOp> = (0..10)
        .map(|i| EditOp::CreateShape {
            id: None,
            kind: "ROUNDED_RECTANGLE".into(),
            parent: page,
            name: Some(format!("R{i}")),
            x: f64::from(i * 20),
            y: 0.0,
            width: 10.0,
            height: 10.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        })
        .collect();
    let (rep2, _) = execute_edit_ops(&mut doc, &mut history, &ops, None, None, false).unwrap();
    assert!(
        !rep2.touched_nodes.contains(&bystander),
        "unrelated Auto-Layout frame was rewritten by >8 edit batch!"
    );
}

#[test]
fn deep_trees_resize_and_lay_out_without_overflowing_the_stack() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let mut parent = doc.pages[0];
    let mut alloc = GuidAlloc::for_document(&doc);
    let mut setup = Txn::new("deep chain");
    let mut chain = Vec::new();
    for _ in 0..20_000 {
        let id = alloc.next_guid();
        let mut obj = Obj::new();
        obj.insert("guid", id.to_val());
        obj.insert("type", Val::Enum(intern("FRAME")));
        obj.insert("name", Val::Str("Chain".into()));
        obj.insert("visible", Val::Bool(true));
        obj.insert("stackMode", Val::Enum(intern("VERTICAL")));
        obj.insert("horizontalConstraint", Val::Enum(intern("STRETCH")));
        // Absolute children of a stack still follow their constraints, so a resize reaches all.
        obj.insert("stackPositioning", Val::Enum(intern("ABSOLUTE")));
        obj.insert(
            "size",
            Val::Obj(Obj::from([
                ("x", Val::Float(100.0)),
                ("y", Val::Float(10.0)),
            ])),
        );
        obj.insert(
            "parentIndex",
            Val::Obj(Obj::from([
                ("guid", parent.to_val()),
                ("position", Val::Str("N".into())),
            ])),
        );
        setup.create_node(id, Val::Obj(obj));
        chain.push(id);
        parent = id;
    }
    doc.apply_txn(&setup).unwrap();
    // Only the layout and resize run on the small stack.
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            compute_auto_layout(&doc, Some(*chain.last().unwrap()));
            let mut txn = Txn::new("resize");
            figstudio_fig::edit::geometry::resize_node_with_constraints(
                &doc, &mut txn, chain[0], 300.0, 10.0,
            )
            .unwrap();
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn moving_an_auto_layout_child_re_solves_its_parent() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(20);
    let frame = run_ops(&mut doc, &mut history, &[shape("FRAME", page, 0.0, 0.0)])[0];
    let child = run_ops(
        &mut doc,
        &mut history,
        &[shape("RECTANGLE", frame, 0.0, 0.0)],
    )[0];
    run_ops(
        &mut doc,
        &mut history,
        &[serde_json::from_value(serde_json::json!({
            "op": "set_auto_layout",
            "target": frame.to_string(),
            "mode": "VERTICAL",
            "padding": [10.0, 10.0, 10.0, 10.0]
        }))
        .unwrap()],
    );
    let x = |doc: &Document| {
        doc.node(child)
            .unwrap()
            .data
            .path(&["transform", "m02"])
            .and_then(Val::as_f32)
    };
    let placed = x(&doc);
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Move {
            target: child,
            x: 77.0,
            y: 77.0,
            relative: false,
        }],
    );
    assert_eq!(x(&doc), placed, "the Auto-Layout parent places its child");
}

#[test]
fn resizing_text_drops_its_stored_glyph_layout() {
    let mut doc = Document::open(fixture("noise_and_grain.fig")).unwrap();
    let text = doc
        .nodes
        .iter()
        .find(|n| n.kind == "TEXT" && n.data.get("derivedTextData").is_some())
        .expect("a TEXT with stored glyphs in the fixture")
        .id;
    let mut history = History::new(5);
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Resize {
            target: text,
            width: 40.0,
            height: 200.0,
        }],
    );
    assert!(
        doc.node(text)
            .unwrap()
            .data
            .get("derivedTextData")
            .is_none(),
        "the old line breaks would still be drawn"
    );
}

#[test]
fn auto_layout_resizing_text_drops_its_stored_glyph_layout() {
    let mut doc = Document::open(fixture("noise_and_grain.fig")).unwrap();
    let (text, text_w) = doc
        .nodes
        .iter()
        .find_map(|n| {
            if n.kind == "TEXT" && n.data.get("derivedTextData").is_some() {
                let w = f64::from(n.data.path(&["size", "x"]).and_then(Val::as_f32)?);
                Some((n.id, w))
            } else {
                None
            }
        })
        .expect("a TEXT with stored glyphs in the fixture");
    let page = doc.pages[0];
    let mut history = History::new(10);
    let frame = run_ops(&mut doc, &mut history, &[shape("FRAME", page, 0.0, 0.0)])[0];
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::Reparent {
                target: text,
                new_parent: frame,
                index: None,
            },
            serde_json::from_value(serde_json::json!({
                "op": "set_auto_layout",
                "target": frame.to_string(),
                "mode": "VERTICAL",
                "padding": [10.0, 10.0, 10.0, 10.0],
                "primary_sizing": "FIXED",
                "counter_sizing": "FIXED"
            }))
            .unwrap(),
            EditOp::Resize {
                target: frame,
                width: text_w + 200.0,
                height: 300.0,
            },
        ],
    );
    let mut txn = Txn::new("stretch text child");
    txn.set_field(text, "stackChildAlignSelf", Val::Enum(intern("STRETCH")));
    doc.apply_txn(&txn).unwrap();
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Resize {
            target: frame,
            width: text_w + 300.0,
            height: 320.0,
        }],
    );
    let after_w = f64::from(
        doc.node(text)
            .unwrap()
            .data
            .path(&["size", "x"])
            .and_then(Val::as_f32)
            .unwrap(),
    );
    assert!(
        after_w > text_w,
        "Auto-Layout should have widened the TEXT child"
    );
    assert!(
        doc.node(text)
            .unwrap()
            .data
            .get("derivedTextData")
            .is_none(),
        "Auto-Layout resized TEXT from {text_w} to {after_w} but kept stale derivedTextData"
    );
}

#[test]
fn parent_resize_and_autolayout_reject_boolean_size_changes_atomically() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(30);

    // 1. Parent Resize with SCALE/STRETCH boolean child rejects atomically on constrained axis.
    let frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 100.0, 100.0],
    );
    let a = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        frame,
        [10.0, 10.0, 20.0, 20.0],
    );
    let b = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        frame,
        [20.0, 10.0, 20.0, 20.0],
    );
    let bool_child = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::BooleanCombine {
            operation: BooleanOp::Union,
            a,
            b,
            name: None,
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];

    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetConstraints {
            target: bool_child,
            horizontal: Some("SCALE".into()),
            vertical: Some("MIN".into()),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    // Resizing along constrained horizontal axis fails atomically.
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::Resize {
            target: frame,
            width: 200.0,
            height: 100.0,
        }],
    );
    // Resizing only the unconstrained vertical axis succeeds.
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::Resize {
            target: frame,
            width: 100.0,
            height: 160.0,
        }],
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(size_of(&doc, frame), (100.0, 160.0));

    // MIN/CENTER/MAX constraints keep boolean size unchanged and succeed on both axes.
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetConstraints {
            target: bool_child,
            horizontal: Some("MAX".into()),
            vertical: Some("CENTER".into()),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::Resize {
            target: frame,
            width: 150.0,
            height: 200.0,
        }],
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(size_of(&doc, frame), (150.0, 200.0));

    // 2. Auto-Layout container with imported FILL/STRETCH boolean child rejects when size changes,
    //    succeeds when computed size equals current size.
    let stack = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 300.0, 200.0, 20.0],
    );
    let ba = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        stack,
        [0.0, 0.0, 20.0, 20.0],
    );
    let bb = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        stack,
        [10.0, 0.0, 20.0, 20.0],
    );
    let al_bool = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::BooleanCombine {
            operation: BooleanOp::Union,
            a: ba,
            b: bb,
            name: None,
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
    let sib = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        stack,
        [50.0, 0.0, 170.0, 20.0],
    );
    let mut seed = Txn::new("imported FILL/STRETCH boolean in FIXED stack");
    seed.set_field(stack, "stackMode", Val::Enum(intern("HORIZONTAL")));
    seed.set_field(stack, "stackPrimarySizing", Val::Enum(intern("FIXED")));
    seed.set_field(stack, "stackCounterSizing", Val::Enum(intern("FIXED")));
    seed.set_field(al_bool, "stackChildPrimaryGrow", Val::Float(1.0));
    seed.set_field(al_bool, "stackChildAlignSelf", Val::Enum(intern("STRETCH")));
    doc.apply_txn(&seed).unwrap();

    // Currently stack=200x20, sib=170x20, al_bool=30x20 -> computed fill size is 30x20 (unchanged!).
    apply_auto_layout_to_doc(&mut doc, Some(stack)).unwrap();
    assert_eq!(size_of(&doc, al_bool), (30.0, 20.0));

    // Resizing sibling to 100x20 would force al_bool to grow to 100x20 -> must fail atomically.
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::Resize {
            target: sib,
            width: 100.0,
            height: 20.0,
        }],
    );
}

#[test]
fn constrained_primary_fill_is_independent_of_sibling_order() {
    let run_case = |specs: &[(&str, Option<f64>, Option<f64>)]| -> Vec<(String, f64)> {
        let mut doc = Document::open(fixture("structure.fig")).unwrap();
        let page = doc.pages[0];
        let mut history = History::new(20);
        let stack = create_shape(
            &mut doc,
            &mut history,
            "FRAME",
            page,
            [0.0, 0.0, 100.0, 40.0],
        );
        execute_edit_ops(
            &mut doc,
            &mut history,
            &[EditOp::SetAutoLayout {
                target: stack,
                mode: "HORIZONTAL".into(),
                spacing: Some(0.0),
                counter_spacing: None,
                padding: Some([0.0, 0.0, 0.0, 0.0]),
                primary_sizing: Some("FIXED".into()),
                counter_sizing: Some("FIXED".into()),
                primary_align: None,
                counter_align: None,
                wrap: Some(false),
            }],
            None,
            None,
            false,
        )
        .unwrap();
        let mut ids = Vec::new();
        for &(label, min_w, max_w) in specs {
            let cid = create_shape(
                &mut doc,
                &mut history,
                "RECTANGLE",
                stack,
                [0.0, 0.0, 10.0, 20.0],
            );
            execute_edit_ops(
                &mut doc,
                &mut history,
                &[EditOp::SetAutoLayoutChild {
                    target: cid,
                    primary_fill: Some(true),
                    counter_stretch: None,
                    positioning: None,
                    min_size: min_w.map(|m| [m, 0.0]),
                    max_size: max_w.map(|m| [m, 1000.0]),
                }],
                None,
                None,
                false,
            )
            .unwrap();
            ids.push((label.to_string(), cid));
        }
        apply_auto_layout_to_doc(&mut doc, Some(stack)).unwrap();
        let mut out: Vec<(String, f64)> = ids
            .into_iter()
            .map(|(lbl, id)| (lbl, size_of(&doc, id).0))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    };

    // 2-child case: [A(max=10), B(min=50)] vs [B, A] -> A=10, B=90 in both orders.
    let a = ("A", None, Some(10.0));
    let b = ("B", Some(50.0), None);
    for order in [[a, b], [b, a]] {
        let got = run_case(&order);
        assert!(
            (got[0].1 - 10.0).abs() < 1e-3 && (got[1].1 - 90.0).abs() < 1e-3,
            "order {order:?} produced {got:?}, expected A=10, B=90"
        );
    }

    // 3-child case: all 6 permutations of A(max=10), B(min=35), C(free) -> A=10, B=45, C=45.
    let a3 = ("A", None, Some(10.0));
    let b3 = ("B", Some(35.0), None);
    let c3 = ("C", None, None);
    for order in [
        [a3, b3, c3],
        [a3, c3, b3],
        [b3, a3, c3],
        [b3, c3, a3],
        [c3, a3, b3],
        [c3, b3, a3],
    ] {
        let got = run_case(&order);
        assert!(
            (got[0].1 - 10.0).abs() < 1e-3
                && (got[1].1 - 45.0).abs() < 1e-3
                && (got[2].1 - 45.0).abs() < 1e-3,
            "permutation {order:?} produced {got:?}, expected A=10, B=45, C=45"
        );
    }
}

#[test]
fn set_typography_resizes_auto_sized_text_in_hug_stack_and_keeps_none_fixed() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(30);

    let stack = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 40.0],
    );
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayout {
            target: stack,
            mode: "HORIZONTAL".into(),
            spacing: Some(10.0),
            counter_spacing: None,
            padding: Some([0.0, 0.0, 0.0, 0.0]),
            primary_sizing: Some("HUG".into()),
            counter_sizing: Some("HUG".into()),
            primary_align: None,
            counter_align: None,
            wrap: Some(false),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let txt = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateText {
            id: None,
            parent: stack,
            x: 0.0,
            y: 0.0,
            characters: "Hello World".into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 12.0,
            fill_hex: "#111111".into(),
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
    let sib = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        stack,
        [0.0, 0.0, 20.0, 20.0],
    );

    let txt_sz_before = size_of(&doc, txt);
    let stack_sz_before = size_of(&doc, stack);
    let sib_x_before = f64::from(
        doc.node(sib)
            .unwrap()
            .data
            .path(&["transform", "m02"])
            .and_then(Val::as_f32)
            .unwrap(),
    );

    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetTypography {
            target: txt,
            font_family: None,
            font_style: None,
            font_size: Some(24.0),
            align_horizontal: None,
            auto_resize: None,
        }],
        None,
        None,
        false,
    )
    .unwrap();

    let txt_sz_after = size_of(&doc, txt);
    let stack_sz_after = size_of(&doc, stack);
    let sib_x_after = f64::from(
        doc.node(sib)
            .unwrap()
            .data
            .path(&["transform", "m02"])
            .and_then(Val::as_f32)
            .unwrap(),
    );
    assert!(
        txt_sz_after.0 > txt_sz_before.0 && txt_sz_after.1 > txt_sz_before.1,
        "WIDTH_AND_HEIGHT text box did not grow: {txt_sz_before:?} -> {txt_sz_after:?}"
    );
    assert!(
        sib_x_after > sib_x_before,
        "sibling did not shift right: {sib_x_before} -> {sib_x_after}"
    );
    assert!(
        stack_sz_after.0 > stack_sz_before.0,
        "HUG stack width did not grow: {stack_sz_before:?} -> {stack_sz_after:?}"
    );

    // Switch to NONE, set a fixed box size, and verify SetTypography(font_size) keeps it fixed.
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetTypography {
                target: txt,
                font_family: None,
                font_style: None,
                font_size: None,
                align_horizontal: None,
                auto_resize: Some("NONE".into()),
            },
            EditOp::Resize {
                target: txt,
                width: 90.0,
                height: 30.0,
            },
        ],
        None,
        None,
        false,
    )
    .unwrap();
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetTypography {
            target: txt,
            font_family: None,
            font_style: None,
            font_size: Some(36.0),
            align_horizontal: None,
            auto_resize: None,
        }],
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(size_of(&doc, txt), (90.0, 30.0));

    // Switching NONE -> WIDTH_AND_HEIGHT recomputes the auto-resized dimensions.
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetTypography {
            target: txt,
            font_family: None,
            font_style: None,
            font_size: None,
            align_horizontal: None,
            auto_resize: Some("WIDTH_AND_HEIGHT".into()),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    assert!(size_of(&doc, txt).0 > 90.0);
}

/// Comment 4734942110: resizing a plain frame must reflow child stacks whose sizes changed
/// through constraint propagation in the same transaction.
#[test]
fn resizing_plain_frame_reflows_constrained_child_stack_and_fill_children() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let outer = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 100.0, 100.0],
    );
    let stack = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        outer,
        [0.0, 0.0, 100.0, 50.0],
    );
    let fill_child = create_shape(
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
            EditOp::SetConstraints {
                target: stack,
                horizontal: Some("STRETCH".into()),
                vertical: Some("MIN".into()),
            },
            EditOp::SetAutoLayout {
                target: stack,
                mode: "HORIZONTAL".into(),
                spacing: Some(0.0),
                counter_spacing: None,
                padding: Some([0.0, 0.0, 0.0, 0.0]),
                primary_sizing: Some("FIXED".into()),
                counter_sizing: Some("FIXED".into()),
                primary_align: None,
                counter_align: None,
                wrap: None,
            },
            EditOp::SetAutoLayoutChild {
                target: fill_child,
                primary_fill: Some(true),
                counter_stretch: None,
                positioning: None,
                min_size: None,
                max_size: None,
            },
        ],
    );
    assert_eq!(size_of(&doc, stack), (100.0, 50.0));
    assert_eq!(size_of(&doc, fill_child), (100.0, 50.0));

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Resize {
            target: outer,
            width: 200.0,
            height: 100.0,
        }],
    );

    assert_eq!(size_of(&doc, stack), (200.0, 50.0));
    assert_eq!(
        size_of(&doc, fill_child),
        (200.0, 50.0),
        "FILL child inside constrained child stack must widen with stack"
    );
}

/// Comment 4734942115: narrowing an outer stack must remeasure a nested WRAP HUG row at its
/// allocated width and propagate the taller height to enclosing HUG stacks and siblings.
#[test]
fn narrowing_parent_remeasures_nested_wrap_hug_row_and_enclosing_hug_stack() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let outer = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 100.0],
    );
    let row = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        outer,
        [0.0, 0.0, 200.0, 40.0],
    );
    let c1 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        row,
        [0.0, 0.0, 80.0, 40.0],
    );
    let c2 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        row,
        [0.0, 0.0, 80.0, 40.0],
    );
    let below = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        outer,
        [0.0, 0.0, 50.0, 20.0],
    );

    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetAutoLayout {
                target: outer,
                mode: "VERTICAL".into(),
                spacing: Some(10.0),
                counter_spacing: None,
                padding: Some([0.0, 0.0, 0.0, 0.0]),
                primary_sizing: Some("HUG".into()),
                counter_sizing: Some("FIXED".into()),
                primary_align: None,
                counter_align: None,
                wrap: None,
            },
            EditOp::SetAutoLayout {
                target: row,
                mode: "HORIZONTAL".into(),
                spacing: Some(0.0),
                counter_spacing: Some(5.0),
                padding: Some([0.0, 0.0, 0.0, 0.0]),
                primary_sizing: Some("FIXED".into()),
                counter_sizing: Some("HUG".into()),
                primary_align: None,
                counter_align: None,
                wrap: Some(true),
            },
            EditOp::SetAutoLayoutChild {
                target: row,
                primary_fill: None,
                counter_stretch: Some(true),
                positioning: None,
                min_size: None,
                max_size: None,
            },
        ],
    );
    // At width 200: c1 + c2 fit on 1 line (height 40), outer height = 40 + 10 + 20 = 70.
    assert_eq!(size_of(&doc, row), (200.0, 40.0));
    assert_eq!(size_of(&doc, outer), (200.0, 70.0));
    assert_eq!(pos_of(&doc, below), (0.0, 50.0));

    // Narrow outer to 100: c1 (80) and c2 (80) must wrap onto 2 lines -> row height = 40 + 5 + 40 = 85.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Resize {
            target: outer,
            width: 100.0,
            height: 70.0,
        }],
    );

    assert_eq!(pos_of(&doc, c1), (0.0, 0.0));
    assert_eq!(pos_of(&doc, c2), (0.0, 45.0));
    assert_eq!(
        size_of(&doc, row),
        (100.0, 85.0),
        "wrapped HUG row must remeasure height at its allocated width"
    );
    assert_eq!(
        size_of(&doc, outer),
        (100.0, 115.0),
        "enclosing HUG stack must grow to match wrapped child height"
    );
    assert_eq!(
        pos_of(&doc, below),
        (0.0, 95.0),
        "sibling below wrapped row must shift below the two-line height"
    );
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Resize {
            target: outer,
            width: 0.0,
            height: 115.0,
        }],
    );
    assert_eq!(size_of(&doc, row), (0.0, 85.0));
    assert_eq!(pos_of(&doc, c2), (0.0, 45.0));
}

/// Comment 4734942121: a raw parentIndex reparent must reflow both source and destination stacks.
#[test]
fn raw_parent_index_reparent_reflows_source_and_destination_stacks() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let src_stack = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 40.0],
    );
    let dst_stack = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 100.0, 200.0, 40.0],
    );
    let a = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        src_stack,
        [0.0, 0.0, 50.0, 40.0],
    );
    let b = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        src_stack,
        [0.0, 0.0, 60.0, 40.0],
    );

    for stack in [src_stack, dst_stack] {
        run_ops(
            &mut doc,
            &mut history,
            &[EditOp::SetAutoLayout {
                target: stack,
                mode: "HORIZONTAL".into(),
                spacing: Some(20.0),
                counter_spacing: None,
                padding: Some([0.0, 0.0, 0.0, 0.0]),
                primary_sizing: Some("HUG".into()),
                counter_sizing: Some("HUG".into()),
                primary_align: None,
                counter_align: None,
                wrap: None,
            }],
        );
    }
    assert_eq!(size_of(&doc, src_stack), (130.0, 40.0));
    assert_eq!(pos_of(&doc, b), (70.0, 0.0));

    let raw_move: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": a.to_string(),
        "set": {
            "parentIndex": {
                "guid": { "sessionID": dst_stack.0, "localID": dst_stack.1 },
                "position": "!"
            }
        }
    }))
    .unwrap();
    run_ops(&mut doc, &mut history, &[raw_move]);

    assert_eq!(size_of(&doc, dst_stack), (50.0, 40.0));
    assert_eq!(
        size_of(&doc, src_stack),
        (60.0, 40.0),
        "source stack must shrink its HUG size after raw reparent"
    );
    assert_eq!(
        pos_of(&doc, b),
        (0.0, 0.0),
        "remaining child in source stack must close the removed child's gap"
    );
}

/// Comment 4734942134: BASELINE alignment uses actual stored text baselines and fails closed
/// when a text sibling lacks stored baselines or the stack is not horizontal.
#[test]
fn baseline_alignment_honors_stored_text_baselines_and_rejects_unsupported_cases() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    let row = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 80.0],
    );
    let big = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateText {
            id: None,
            parent: row,
            x: 0.0,
            y: 0.0,
            characters: "Big".into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 48.0,
            fill_hex: "#000000".into(),
        }],
    )[0];
    let small = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateText {
            id: None,
            parent: row,
            x: 0.0,
            y: 0.0,
            characters: "Small".into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 16.0,
            fill_hex: "#000000".into(),
        }],
    )[0];
    let icon = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        row,
        [0.0, 0.0, 16.0, 16.0],
    );

    // Without stored derivedTextData.baselines, BASELINE alignment must fail atomically
    // instead of saving bottom-edge (MAX) positions.
    let set_baseline = EditOp::SetAutoLayout {
        target: row,
        mode: "HORIZONTAL".into(),
        spacing: Some(8.0),
        counter_spacing: None,
        padding: Some([0.0, 0.0, 0.0, 0.0]),
        primary_sizing: Some("HUG".into()),
        counter_sizing: Some("HUG".into()),
        primary_align: None,
        counter_align: Some("BASELINE".into()),
        wrap: None,
    };
    assert_atomic_err(&mut doc, &mut history, std::slice::from_ref(&set_baseline));

    // Non-horizontal stack with BASELINE alignment must also fail atomically.
    let col = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 200.0, 100.0, 100.0],
    );
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayout {
            target: col,
            mode: "VERTICAL".into(),
            spacing: Some(4.0),
            counter_spacing: None,
            padding: Some([0.0, 0.0, 0.0, 0.0]),
            primary_sizing: Some("HUG".into()),
            counter_sizing: Some("HUG".into()),
            primary_align: None,
            counter_align: Some("BASELINE".into()),
            wrap: None,
        }],
    );

    // Seed stored baselines with different ascents and descents:
    // big: height 56, baseline y = 40 (descent = 16)
    // small: height 18, baseline y = 14 (descent = 4)
    // icon (non-TEXT): height 16 -> bottom edge aligns to baseline (y = 24)
    let mut seed = Txn::new("seed text baselines");
    seed.set_field(
        big,
        "size",
        Val::Obj(Obj::from([
            ("x", Val::Float(80.0)),
            ("y", Val::Float(56.0)),
        ])),
    );
    seed.set_field(
        big,
        "derivedTextData",
        Val::Obj(Obj::from([(
            "baselines",
            Val::Arr(vec![Val::Obj(Obj::from([(
                "position",
                Val::Obj(Obj::from([("x", Val::Float(0.0)), ("y", Val::Float(40.0))])),
            )]))]),
        )])),
    );
    seed.set_field(
        small,
        "size",
        Val::Obj(Obj::from([
            ("x", Val::Float(40.0)),
            ("y", Val::Float(18.0)),
        ])),
    );
    seed.set_field(
        small,
        "derivedTextData",
        Val::Obj(Obj::from([(
            "baselines",
            Val::Arr(vec![Val::Obj(Obj::from([(
                "position",
                Val::Obj(Obj::from([("x", Val::Float(0.0)), ("y", Val::Float(14.0))])),
            )]))]),
        )])),
    );
    doc.apply_txn(&seed).unwrap();

    run_ops(&mut doc, &mut history, &[set_baseline]);

    let big_y = pos_of(&doc, big).1;
    let small_y = pos_of(&doc, small).1;
    let icon_y = pos_of(&doc, icon).1;
    assert_eq!(big_y, 0.0);
    assert_eq!(small_y, 26.0);
    assert_eq!(icon_y, 24.0);
    assert!(((big_y + 40.0) - (small_y + 14.0)).abs() < 1e-3);
    assert_eq!(size_of(&doc, row).1, 56.0);

    // When one text sibling has larger ascent and the other has larger descent,
    // HUG row height must cover max_ascent + max_descent rather than max(box_h).
    let mut seed2 = Txn::new("seed opposing ascent/descent");
    seed2.set_field(
        big,
        "size",
        Val::Obj(Obj::from([
            ("x", Val::Float(80.0)),
            ("y", Val::Float(40.0)),
        ])),
    );
    seed2.set_field(
        big,
        "derivedTextData",
        Val::Obj(Obj::from([(
            "baselines",
            Val::Arr(vec![Val::Obj(Obj::from([(
                "position",
                Val::Obj(Obj::from([("x", Val::Float(0.0)), ("y", Val::Float(20.0))])),
            )]))]),
        )])),
    );
    seed2.set_field(
        small,
        "size",
        Val::Obj(Obj::from([
            ("x", Val::Float(40.0)),
            ("y", Val::Float(40.0)),
        ])),
    );
    seed2.set_field(
        small,
        "derivedTextData",
        Val::Obj(Obj::from([(
            "baselines",
            Val::Arr(vec![Val::Obj(Obj::from([(
                "position",
                Val::Obj(Obj::from([("x", Val::Float(0.0)), ("y", Val::Float(35.0))])),
            )]))]),
        )])),
    );
    doc.apply_txn(&seed2).unwrap();

    // Trigger reflow via spacing change.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayout {
            target: row,
            mode: "HORIZONTAL".into(),
            spacing: Some(12.0),
            counter_spacing: None,
            padding: None,
            primary_sizing: None,
            counter_sizing: None,
            primary_align: None,
            counter_align: Some("BASELINE".into()),
            wrap: None,
        }],
    );
    assert_eq!(pos_of(&doc, big).1, 15.0);
    assert_eq!(pos_of(&doc, small).1, 0.0);
    assert_eq!(size_of(&doc, row).1, 55.0);
}

/// Comment 4735444176: a baseline-aligned solve must not resize a FILL TEXT child in a way that
/// clears `derivedTextData` and breaks the next checked solve; reject atomically when fresh text
/// baseline metrics cannot be computed.
#[test]
fn baseline_aligned_fill_text_resize_rejects_atomically_preserving_metrics() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let row = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 60.0],
    );
    let label = create_text(&mut doc, &mut history, row, "Hello");
    let icon = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        row,
        [0.0, 0.0, 40.0, 16.0],
    );

    // Seed stored baselines and initial 80x20 size on the TEXT node.
    let mut seed = Txn::new("seed text baseline");
    seed.set_field(
        label,
        "size",
        Val::Obj(Obj::from([
            ("x", Val::Float(80.0)),
            ("y", Val::Float(20.0)),
        ])),
    );
    seed.set_field(
        label,
        "derivedTextData",
        Val::Obj(Obj::from([(
            "baselines",
            Val::Arr(vec![Val::Obj(Obj::from([(
                "position",
                Val::Obj(Obj::from([("x", Val::Float(0.0)), ("y", Val::Float(15.0))])),
            )]))]),
        )])),
    );
    doc.apply_txn(&seed).unwrap();

    // Turning on BASELINE alignment without resizing `label` succeeds and preserves derivedTextData.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayout {
            target: row,
            mode: "HORIZONTAL".into(),
            spacing: Some(8.0),
            counter_spacing: None,
            padding: Some([0.0, 0.0, 0.0, 0.0]),
            primary_sizing: Some("FIXED".into()),
            counter_sizing: Some("HUG".into()),
            primary_align: Some("MIN".into()),
            counter_align: Some("BASELINE".into()),
            wrap: None,
        }],
    );
    assert!(
        doc.node(label)
            .unwrap()
            .data
            .get("derivedTextData")
            .is_some()
    );

    // Enabling FILL on `label` would resize it from 80 -> 152 and wipe derivedTextData,
    // poisoning the next checked solve; it must fail atomically instead.
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayoutChild {
            target: label,
            primary_fill: Some(true),
            counter_stretch: None,
            positioning: None,
            min_size: None,
            max_size: None,
        }],
        "invalidates its stored baselines",
    );
    assert!(
        doc.node(label)
            .unwrap()
            .data
            .get("derivedTextData")
            .is_some()
    );

    // Subsequent non-resizing baseline edits on the row still succeed cleanly.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayout {
            target: row,
            mode: "HORIZONTAL".into(),
            spacing: Some(12.0),
            counter_spacing: None,
            padding: None,
            primary_sizing: None,
            counter_sizing: None,
            primary_align: None,
            counter_align: Some("BASELINE".into()),
            wrap: None,
        }],
    );
    assert_eq!(pos_of(&doc, icon).0, 92.0);
}
