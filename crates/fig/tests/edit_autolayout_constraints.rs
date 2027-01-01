//! Integration tests for Auto-Layout constraint propagation, stretched-child shrinking,
//! baseline alignment, text glyph invalidation, and deep-tree stack safety.

mod common;

use common::{
    apply_field, assert_atomic_err, assert_atomic_err_contains, assert_pair_near, create_shape,
    create_text, create_union, fixture, open_doc, pos_of, run_ops, shape_op, size_of, text_op,
};
use figstudio_fig::edit::autolayout::{apply_auto_layout_to_doc, try_append_auto_layout_patches};
use figstudio_fig::edit::geometry::{PathCmd, decode_path_commands};
use figstudio_fig::edit::{EditOp, GuidAlloc, History, Txn, execute_edit_ops};
use figstudio_fig::{Document, Guid, Obj, Val, intern};

fn stack_op(
    target: Guid,
    mode: &str,
    sizing: (&str, &str),
    spacing: f64,
    padding: [f64; 4],
    wrap: Option<bool>,
) -> EditOp {
    EditOp::SetAutoLayout {
        target,
        mode: mode.into(),
        spacing: Some(spacing),
        counter_spacing: wrap.map(|_| 0.0),
        padding: Some(padding),
        primary_sizing: Some(sizing.0.into()),
        counter_sizing: Some(sizing.1.into()),
        primary_align: None,
        counter_align: None,
        wrap,
    }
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
        &[stack_op(target, mode, sizing, 0.0, [0.0; 4], wrap)],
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
        min_size: min_size.map(|[w, h]| [Some(w), Some(h)]),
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
    let blob_idx = doc
        .node(id)
        .unwrap()
        .data
        .get("fillGeometry")
        .unwrap()
        .items()[0]
        .get("commandsBlob")
        .and_then(Val::as_u32)
        .unwrap() as usize;
    let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for cmd in decode_path_commands(&doc.blobs[blob_idx]).unwrap() {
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

fn seed_text_baseline(doc: &mut Document, id: Guid, w: f64, h: f64, baseline_y: f64) {
    let mut txn = Txn::new("seed text baseline");
    txn.set_field(
        id,
        "size",
        Val::Obj(Obj::from([("x", Val::Float(w)), ("y", Val::Float(h))])),
    );
    txn.set_field(
        id,
        "derivedTextData",
        Val::Obj(Obj::from([(
            "baselines",
            Val::Arr(vec![Val::Obj(Obj::from([(
                "position",
                Val::Obj(Obj::from([
                    ("x", Val::Float(0.0)),
                    ("y", Val::Float(baseline_y)),
                ])),
            )]))]),
        )])),
    );
    doc.apply_txn(&txn).unwrap();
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

    // ABSOLUTE SCALE boolean child rejects HUG growth atomically; MAX moves cleanly.
    let abs_bool = create_union(&mut doc, &mut history, stack, [10.0, 5.0, 45.0, 20.0]);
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

    let (orig_pos, orig_sz) = (pos_of(&doc, abs_bool), size_of(&doc, abs_bool));
    run_ops(
        &mut doc,
        &mut history,
        &[
            constraints_op(abs_bool, "MAX", "MIN"),
            resize_op(flow, 300.0, 50.0),
        ],
    );
    assert_pair_near(
        size_of(&doc, stack),
        (300.0, 50.0),
        "hug stack size after MAX",
    );
    assert_pair_near(
        pos_of(&doc, abs_bool),
        (orig_pos.0 + 50.0, orig_pos.1),
        "absolute boolean pos after MAX",
    );
    assert_pair_near(
        size_of(&doc, abs_bool),
        orig_sz,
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
            resize_op(row, 200.0, 40.0),
        ],
    );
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
            resize_op(col, 40.0, 200.0),
        ],
    );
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
fn autolayout_inverted_or_nan_min_max_bounds_do_not_panic() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 100.0],
    );
    let mut seed = Txn::new("raw inverted bounds");
    seed.modify(
        frame,
        Obj::from([
            ("stackMode", Val::Enum(intern("HORIZONTAL"))),
            ("stackPrimarySizing", Val::Enum(intern("RESIZE_TO_FIT"))),
            ("stackCounterSizing", Val::Enum(intern("RESIZE_TO_FIT"))),
            (
                "maxSize",
                Val::Obj(Obj::from([(
                    "value",
                    Val::Obj(Obj::from([
                        ("x", Val::Float(100.0)),
                        ("y", Val::Float(50.0)),
                    ])),
                )])),
            ),
        ]),
        Vec::new(),
    );
    doc.apply_txn(&seed).unwrap();
    // Simulate a malformed imported file carrying a pre-existing NaN in `minSize.value.y`.
    doc.nodes
        .iter_mut()
        .find(|n| n.id == frame)
        .unwrap()
        .data
        .set(
            "minSize",
            Val::Obj(Obj::from([(
                "value",
                Val::Obj(Obj::from([
                    ("x", Val::Float(300.0)),
                    ("y", Val::Float(f64::NAN)),
                ])),
            )])),
        );

    let mut solve_txn = Txn::new("solve inverted/NaN bounds");
    let updated = try_append_auto_layout_patches(&doc, Some(frame), &mut solve_txn).unwrap();
    assert_eq!(updated, 1);
    doc.apply_txn(&solve_txn).unwrap();
    // Inverted bounds honour min (300); the NaN min is ignored, so max (50) caps the empty hug (0).
    assert_eq!(size_of(&doc, frame), (300.0, 0.0));
}

#[test]
fn autolayout_large_batch_never_touches_unrelated_frames() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let bystander = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [500.0, 500.0, 999.0, 777.0],
    );
    let mut seed = Txn::new("raw stackMode");
    seed.modify(
        bystander,
        Obj::from([
            ("stackMode", Val::Enum(intern("HORIZONTAL"))),
            ("stackPrimarySizing", Val::Enum(intern("RESIZE_TO_FIT"))),
            ("stackCounterSizing", Val::Enum(intern("RESIZE_TO_FIT"))),
        ]),
        Vec::new(),
    );
    doc.apply_txn(&seed).unwrap();

    let ops: Vec<EditOp> = (0..10)
        .map(|i| {
            let name = format!("R{i}");
            shape_op(
                "ROUNDED_RECTANGLE",
                page,
                Some(&name),
                [f64::from(i * 20), 0.0, 10.0, 10.0],
                None,
            )
        })
        .collect();
    let (rep, _) = execute_edit_ops(&mut doc, &mut history, &ops, None, None, false).unwrap();
    assert!(
        !rep.touched_nodes.contains(&bystander),
        "unrelated Auto-Layout frame was rewritten by >8 edit batch"
    );
}

#[test]
fn deep_trees_resize_and_lay_out_without_overflowing_the_stack() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let mut parent = doc.pages[0];
    let mut alloc = GuidAlloc::for_document(&doc);
    let mut setup = Txn::new("deep chain");
    let mut chain = Vec::with_capacity(20_000);
    for _ in 0..20_000 {
        let id = alloc.next_guid();
        // Absolute children of a stack still follow their constraints, so a resize reaches all.
        let obj = Obj::from([
            ("guid", id.to_val()),
            ("type", Val::Enum(intern("FRAME"))),
            ("name", Val::Str("Chain".into())),
            ("visible", Val::Bool(true)),
            ("stackMode", Val::Enum(intern("VERTICAL"))),
            ("horizontalConstraint", Val::Enum(intern("STRETCH"))),
            ("stackPositioning", Val::Enum(intern("ABSOLUTE"))),
            (
                "size",
                Val::Obj(Obj::from([
                    ("x", Val::Float(100.0)),
                    ("y", Val::Float(10.0)),
                ])),
            ),
            (
                "parentIndex",
                Val::Obj(Obj::from([
                    ("guid", parent.to_val()),
                    ("position", Val::Str("N".into())),
                ])),
            ),
        ]);
        setup.create_node(id, Val::Obj(obj));
        chain.push(id);
        parent = id;
    }
    doc.apply_txn(&setup).unwrap();

    // Only the layout and resize run on the small stack.
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            let mut al_txn = Txn::new("deep auto-layout");
            try_append_auto_layout_patches(&doc, Some(*chain.last().unwrap()), &mut al_txn)
                .unwrap();
            let mut txn = Txn::new("resize");
            figstudio_fig::edit::geometry::resize_node_with_constraints(
                &doc, &mut txn, chain[0], 300.0, 10.0,
            )
            .unwrap();
            assert_eq!(txn.patches.len(), 20_000);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn direct_and_auto_layout_text_resize_drop_stored_glyph_layout() {
    let (mut doc, page, mut history) = open_doc("noise_and_grain.fig");
    let (text, text_w) = doc
        .nodes
        .iter()
        .find_map(|n| {
            (n.kind == "TEXT" && n.data.get("derivedTextData").is_some())
                .then(|| (n.id, size_of(&doc, n.id).0))
        })
        .expect("a TEXT with stored glyphs in the fixture");

    // 1. Direct Resize drops derivedTextData, and undo restores it.
    run_ops(&mut doc, &mut history, &[resize_op(text, 40.0, 200.0)]);
    assert!(
        doc.node(text)
            .unwrap()
            .data
            .get("derivedTextData")
            .is_none(),
        "direct Resize left stale derivedTextData"
    );
    history.undo(&mut doc).unwrap();
    assert!(
        doc.node(text)
            .unwrap()
            .data
            .get("derivedTextData")
            .is_some()
    );

    // 2. Auto-Layout STRETCH resizing TEXT drops derivedTextData too.
    let frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 40.0, 30.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::Reparent {
                keep_position: false,
                target: text,
                new_parent: frame,
                index: None,
            },
            stack_op(frame, "VERTICAL", ("FIXED", "FIXED"), 0.0, [10.0; 4], None),
            resize_op(frame, text_w + 200.0, 300.0),
        ],
    );
    apply_field(
        &mut doc,
        text,
        "stackChildAlignSelf",
        Val::Enum(intern("STRETCH")),
    );
    run_ops(
        &mut doc,
        &mut history,
        &[resize_op(frame, text_w + 300.0, 320.0)],
    );
    let after_w = size_of(&doc, text).0;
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
    let (mut doc, page, mut history) = open_doc("structure.fig");

    // 1. Direct parent Resize: SCALE/STRETCH boolean rejects on constrained axis, succeeds on
    //    unconstrained axis; MAX/CENTER position-only moves succeed on both axes.
    let frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 100.0, 100.0],
    );
    let bool_child = create_union(&mut doc, &mut history, frame, [10.0, 10.0, 30.0, 20.0]);
    run_ops(
        &mut doc,
        &mut history,
        &[constraints_op(bool_child, "SCALE", "MIN")],
    );
    assert_atomic_err(&mut doc, &mut history, &[resize_op(frame, 200.0, 100.0)]);
    run_ops(&mut doc, &mut history, &[resize_op(frame, 100.0, 160.0)]);
    assert_eq!(size_of(&doc, frame), (100.0, 160.0));

    run_ops(
        &mut doc,
        &mut history,
        &[
            constraints_op(bool_child, "MAX", "CENTER"),
            resize_op(frame, 150.0, 200.0),
        ],
    );
    assert_eq!(size_of(&doc, frame), (150.0, 200.0));

    // 2. Layout-driven FILL inner frame with constrained boolean child: rejects SCALE/STRETCH
    //    atomically, allows MAX position-only move (+200 without resizing).
    let fill_stack = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 220.0, 200.0, 100.0],
    );
    set_stack(
        &mut doc,
        &mut history,
        fill_stack,
        "HORIZONTAL",
        ("FIXED", "FIXED"),
        None,
    );
    let inner = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        fill_stack,
        [0.0, 0.0, 200.0, 100.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[child_op(inner, Some(true), None, None, None)],
    );
    let fill_bool = create_union(&mut doc, &mut history, inner, [10.0, 10.0, 60.0, 40.0]);
    let (orig_pos, orig_sz) = (pos_of(&doc, fill_bool), size_of(&doc, fill_bool));

    for h_mode in ["SCALE", "STRETCH"] {
        run_ops(
            &mut doc,
            &mut history,
            &[constraints_op(fill_bool, h_mode, "MIN")],
        );
        assert_atomic_err(
            &mut doc,
            &mut history,
            &[resize_op(fill_stack, 400.0, 100.0)],
        );
    }
    run_ops(
        &mut doc,
        &mut history,
        &[
            constraints_op(fill_bool, "MAX", "MIN"),
            resize_op(fill_stack, 400.0, 100.0),
        ],
    );
    assert_pair_near(
        size_of(&doc, inner),
        (400.0, 100.0),
        "inner size after MAX move",
    );
    assert_pair_near(
        pos_of(&doc, fill_bool),
        (orig_pos.0 + 200.0, orig_pos.1),
        "boolean pos after MAX move",
    );
    assert_pair_near(size_of(&doc, fill_bool), orig_sz, "boolean size unchanged");

    // 3. Imported FILL/STRETCH boolean flow child: unchanged computed size succeeds; sibling
    //    resize or direct apply_auto_layout_to_doc forcing growth rejects atomically.
    let stack = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 350.0, 200.0, 20.0],
    );
    let al_bool = create_union(&mut doc, &mut history, stack, [0.0, 0.0, 30.0, 20.0]);
    let sib = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        stack,
        [50.0, 0.0, 170.0, 20.0],
    );
    let mut seed = Txn::new("imported FILL/STRETCH boolean in FIXED stack");
    seed.modify(
        stack,
        Obj::from([
            ("stackMode", Val::Enum(intern("HORIZONTAL"))),
            ("stackPrimarySizing", Val::Enum(intern("FIXED"))),
            ("stackCounterSizing", Val::Enum(intern("FIXED"))),
        ]),
        Vec::new(),
    );
    seed.set_field(al_bool, "stackChildPrimaryGrow", Val::Float(1.0));
    seed.set_field(al_bool, "stackChildAlignSelf", Val::Enum(intern("STRETCH")));
    doc.apply_txn(&seed).unwrap();

    // stack=200x20, sib=170x20, al_bool=30x20 -> computed fill size is 30x20 (unchanged).
    apply_auto_layout_to_doc(&mut doc, Some(stack)).unwrap();
    assert_eq!(size_of(&doc, al_bool), (30.0, 20.0));

    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[resize_op(sib, 100.0, 20.0)],
        "BOOLEAN_OPERATION",
    );
    // Widening stack directly makes apply_auto_layout_to_doc fail closed without resizing al_bool.
    apply_field(
        &mut doc,
        stack,
        "size",
        Val::Obj(Obj::from([
            ("x", Val::Float(300.0)),
            ("y", Val::Float(20.0)),
        ])),
    );
    assert!(apply_auto_layout_to_doc(&mut doc, Some(stack)).is_err());
    assert_eq!(size_of(&doc, al_bool), (30.0, 20.0));
}

#[test]
fn constrained_primary_fill_is_independent_of_sibling_order() {
    let run_case = |specs: &[(&str, Option<f64>, Option<f64>)]| -> Vec<(String, f64)> {
        let (mut doc, page, mut history) = open_doc("structure.fig");
        let stack = create_shape(
            &mut doc,
            &mut history,
            "FRAME",
            page,
            [0.0, 0.0, 100.0, 40.0],
        );
        set_stack(
            &mut doc,
            &mut history,
            stack,
            "HORIZONTAL",
            ("FIXED", "FIXED"),
            Some(false),
        );
        let mut ids = Vec::new();
        for &(label, min_w, max_w) in specs {
            let cid = create_shape(
                &mut doc,
                &mut history,
                "RECTANGLE",
                stack,
                [0.0, 0.0, 10.0, 20.0],
            );
            run_ops(
                &mut doc,
                &mut history,
                &[EditOp::SetAutoLayoutChild {
                    target: cid,
                    primary_fill: Some(true),
                    counter_stretch: None,
                    positioning: None,
                    min_size: min_w.map(|m| [Some(m), Some(0.0)]),
                    max_size: max_w.map(|m| [Some(m), Some(1000.0)]),
                }],
            );
            ids.push((label.to_string(), cid));
        }
        let mut out: Vec<(String, f64)> = ids
            .into_iter()
            .map(|(lbl, id)| (lbl, size_of(&doc, id).0))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    };

    // 2-child case: [A(max=10), B(min=50)] vs [B, A] -> A=10, B=90 in both orders.
    let (a, b) = (("A", None, Some(10.0)), ("B", Some(50.0), None));
    for order in [[a, b], [b, a]] {
        let got = run_case(&order);
        assert!(
            (got[0].1 - 10.0).abs() < 1e-3 && (got[1].1 - 90.0).abs() < 1e-3,
            "order {order:?} produced {got:?}, expected A=10, B=90"
        );
    }

    // 3-child case: all 6 permutations of A(max=10), B(min=35), C(free) -> A=10, B=45, C=45.
    let (a3, b3, c3) = (
        ("A", None, Some(10.0)),
        ("B", Some(35.0), None),
        ("C", None, None),
    );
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
fn auto_height_wraps_inside_list_margins_and_keeps_its_width() {
    use figstudio_fig::edit::{TextLength, TypographyExtra, text_runs::TextStyleRunPatch};

    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let target = create_text(&mut doc, &mut history, page, "ABCD");
    run_ops(
        &mut doc,
        &mut history,
        &[
            resize_op(target, 50., 20.),
            EditOp::SetTypography {
                target,
                font_family: None,
                font_style: None,
                font_size: None,
                align_horizontal: None,
                auto_resize: Some("HEIGHT".into()),
                extra: TypographyExtra {
                    line_height: Some(TextLength::Px(20.)),
                    ..Default::default()
                },
            },
        ],
    );
    assert_eq!(size_of(&doc, target), (50., 20.));
    let list = |kind: &str| EditOp::StyleTextRange {
        target,
        utf16_start: 0,
        utf16_end: 4,
        style: TextStyleRunPatch {
            list_type: Some(kind.into()),
            ..Default::default()
        },
    };
    run_ops(&mut doc, &mut history, &[list("ORDERED_LIST")]);
    assert_eq!(size_of(&doc, target), (50., 40.));
    run_ops(&mut doc, &mut history, &[list("PLAIN")]);
    assert_eq!(size_of(&doc, target), (50., 20.));
}

#[test]
fn paragraph_edits_resize_text_and_its_hug_parent_without_spacing_soft_breaks() {
    use figstudio_fig::edit::{TextLength, TypographyExtra, text_runs::TextStyleRunPatch};

    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let frame = create_shape(&mut doc, &mut history, "FRAME", page, [0., 0., 100., 40.]);
    run_ops(
        &mut doc,
        &mut history,
        &[stack_op(
            frame,
            "VERTICAL",
            ("HUG", "HUG"),
            0.,
            [0.; 4],
            None,
        )],
    );
    let target = create_text(&mut doc, &mut history, frame, "A\u{2028}B\nC");
    let before = doc.to_bytes().unwrap();
    let initial = size_of(&doc, target);
    let typography = |extra| EditOp::SetTypography {
        target,
        font_family: None,
        font_style: None,
        font_size: None,
        align_horizontal: None,
        auto_resize: None,
        extra,
    };
    run_ops(
        &mut doc,
        &mut history,
        &[typography(TypographyExtra {
            paragraph_spacing: Some(9.),
            paragraph_indent: Some(7.),
            ..Default::default()
        })],
    );
    let spaced = size_of(&doc, target);
    assert_eq!(spaced, (initial.0 + 7., initial.1 + 9.));
    run_ops(
        &mut doc,
        &mut history,
        &[typography(TypographyExtra {
            line_height: Some(TextLength::Px(24.)),
            ..Default::default()
        })],
    );
    assert_eq!(size_of(&doc, target).1, 81.);
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::StyleTextRange {
            target,
            utf16_start: 0,
            utf16_end: 1,
            style: TextStyleRunPatch {
                list_type: Some("ORDERED_LIST".into()),
                ..Default::default()
            },
        }],
    );
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let final_size = size_of(&reopened, target);
    assert!(final_size.0 > spaced.0);
    assert_eq!(final_size.1, 81.);
    assert_eq!(size_of(&reopened, frame), final_size);
    for _ in 0..3 {
        history.undo(&mut doc).unwrap();
    }
    assert_eq!(doc.to_bytes().unwrap(), before);
}

#[test]
fn set_typography_resizes_auto_sized_text_in_hug_stack_and_keeps_none_fixed() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let stack = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 40.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[stack_op(
            stack,
            "HORIZONTAL",
            ("HUG", "HUG"),
            10.0,
            [0.0; 4],
            Some(false),
        )],
    );
    let txt = run_ops(
        &mut doc,
        &mut history,
        &[text_op(stack, 0.0, 0.0, "Hello World")],
    )[0];
    let sib = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        stack,
        [0.0, 0.0, 20.0, 20.0],
    );

    let (txt_before, stack_before, sib_x_before) = (
        size_of(&doc, txt),
        size_of(&doc, stack),
        pos_of(&doc, sib).0,
    );
    let typo = |font_size: Option<f64>, auto_resize: Option<&str>| EditOp::SetTypography {
        extra: Default::default(),
        target: txt,
        font_family: None,
        font_style: None,
        font_size,
        align_horizontal: None,
        auto_resize: auto_resize.map(str::to_owned),
    };

    run_ops(&mut doc, &mut history, &[typo(Some(24.0), None)]);
    let (txt_after, stack_after, sib_x_after) = (
        size_of(&doc, txt),
        size_of(&doc, stack),
        pos_of(&doc, sib).0,
    );
    assert!(
        txt_after.0 > txt_before.0 && txt_after.1 > txt_before.1,
        "WIDTH_AND_HEIGHT text box did not grow: {txt_before:?} -> {txt_after:?}"
    );
    assert!(
        sib_x_after > sib_x_before,
        "sibling did not shift right: {sib_x_before} -> {sib_x_after}"
    );
    assert!(
        stack_after.0 > stack_before.0,
        "HUG stack width did not grow: {stack_before:?} -> {stack_after:?}"
    );

    // Switch to NONE with fixed box (90x30): font-size change keeps size fixed.
    run_ops(
        &mut doc,
        &mut history,
        &[typo(None, Some("NONE")), resize_op(txt, 90.0, 30.0)],
    );
    run_ops(&mut doc, &mut history, &[typo(Some(36.0), None)]);
    assert_eq!(size_of(&doc, txt), (90.0, 30.0));

    // Switching NONE -> WIDTH_AND_HEIGHT recomputes the auto-resized dimensions.
    run_ops(
        &mut doc,
        &mut history,
        &[typo(None, Some("WIDTH_AND_HEIGHT"))],
    );
    assert!(size_of(&doc, txt).0 > 90.0);
}

/// Resizing a plain frame must reflow child stacks whose sizes changed through constraint
/// propagation in the same transaction.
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
            constraints_op(stack, "STRETCH", "MIN"),
            stack_op(stack, "HORIZONTAL", ("FIXED", "FIXED"), 0.0, [0.0; 4], None),
            child_op(fill_child, Some(true), None, None, None),
        ],
    );
    assert_eq!(size_of(&doc, stack), (100.0, 50.0));
    assert_eq!(size_of(&doc, fill_child), (100.0, 50.0));

    run_ops(&mut doc, &mut history, &[resize_op(outer, 200.0, 100.0)]);
    assert_eq!(size_of(&doc, stack), (200.0, 50.0));
    assert_eq!(
        size_of(&doc, fill_child),
        (200.0, 50.0),
        "FILL child inside constrained child stack must widen with stack"
    );
}

/// Narrowing an outer stack must remeasure a nested WRAP HUG row at its allocated width and
/// propagate the taller height to enclosing HUG stacks and siblings.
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
            stack_op(outer, "VERTICAL", ("HUG", "FIXED"), 10.0, [0.0; 4], None),
            EditOp::SetAutoLayout {
                target: row,
                mode: "HORIZONTAL".into(),
                spacing: Some(0.0),
                counter_spacing: Some(5.0),
                padding: Some([0.0; 4]),
                primary_sizing: Some("FIXED".into()),
                counter_sizing: Some("HUG".into()),
                primary_align: None,
                counter_align: None,
                wrap: Some(true),
            },
            child_op(row, None, Some(true), None, None),
        ],
    );
    // At width 200: c1 + c2 fit on 1 line (height 40), outer height = 40 + 10 + 20 = 70.
    assert_eq!(size_of(&doc, row), (200.0, 40.0));
    assert_eq!(size_of(&doc, outer), (200.0, 70.0));
    assert_eq!(pos_of(&doc, below), (0.0, 50.0));

    // Narrow outer to 100: c1 (80) and c2 (80) wrap onto 2 lines -> row height = 40 + 5 + 40 = 85.
    run_ops(&mut doc, &mut history, &[resize_op(outer, 100.0, 70.0)]);
    assert_eq!(pos_of(&doc, c1), (0.0, 0.0));
    assert_eq!(pos_of(&doc, c2), (0.0, 45.0));
    assert_eq!(size_of(&doc, row), (100.0, 85.0));
    assert_eq!(size_of(&doc, outer), (100.0, 115.0));
    assert_eq!(pos_of(&doc, below), (0.0, 95.0));

    run_ops(&mut doc, &mut history, &[resize_op(outer, 0.0, 115.0)]);
    assert_eq!(size_of(&doc, row), (0.0, 85.0));
    assert_eq!(pos_of(&doc, c2), (0.0, 45.0));
}

/// A raw `parentIndex` reparent must reflow both source and destination stacks.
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

    run_ops(
        &mut doc,
        &mut history,
        &[
            stack_op(
                src_stack,
                "HORIZONTAL",
                ("HUG", "HUG"),
                20.0,
                [0.0; 4],
                None,
            ),
            stack_op(
                dst_stack,
                "HORIZONTAL",
                ("HUG", "HUG"),
                20.0,
                [0.0; 4],
                None,
            ),
        ],
    );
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
    assert_eq!(size_of(&doc, src_stack), (60.0, 40.0));
    assert_eq!(pos_of(&doc, b), (0.0, 0.0));
}

/// `BASELINE` alignment uses stored text baselines and fails closed atomically when text lacks
/// stored baselines, the stack is not horizontal, or a `FILL` text resize would invalidate stored
/// baselines.
#[test]
fn baseline_alignment_honors_stored_text_baselines_and_rejects_unsupported_cases() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let baseline_op =
        |target: Guid, mode: &str, primary: &str, spacing: f64| EditOp::SetAutoLayout {
            target,
            mode: mode.into(),
            spacing: Some(spacing),
            counter_spacing: None,
            padding: Some([0.0; 4]),
            primary_sizing: Some(primary.into()),
            counter_sizing: Some("HUG".into()),
            primary_align: None,
            counter_align: Some("BASELINE".into()),
            wrap: None,
        };

    let row = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 80.0],
    );
    let big = create_text(&mut doc, &mut history, row, "Big");
    let small = create_text(&mut doc, &mut history, row, "Small");
    let icon = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        row,
        [0.0, 0.0, 16.0, 16.0],
    );

    // Missing derivedTextData.baselines and non-horizontal BASELINE stacks reject atomically.
    let set_baseline = baseline_op(row, "HORIZONTAL", "HUG", 8.0);
    assert_atomic_err(&mut doc, &mut history, std::slice::from_ref(&set_baseline));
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
        &[baseline_op(col, "VERTICAL", "HUG", 4.0)],
    );

    // Seed stored baselines: big (80x56, y=40), small (40x18, y=14), icon (16x16 -> bottom at 40).
    seed_text_baseline(&mut doc, big, 80.0, 56.0, 40.0);
    seed_text_baseline(&mut doc, small, 40.0, 18.0, 14.0);
    run_ops(&mut doc, &mut history, &[set_baseline]);

    let (big_y, small_y, icon_y) = (
        pos_of(&doc, big).1,
        pos_of(&doc, small).1,
        pos_of(&doc, icon).1,
    );
    assert_eq!((big_y, small_y, icon_y), (0.0, 26.0, 24.0));
    assert!(((big_y + 40.0) - (small_y + 14.0)).abs() < 1e-3);
    assert_eq!(size_of(&doc, row).1, 56.0);

    // Opposing ascent/descent: HUG height covers max_ascent (35) + max_descent (20) = 55.
    seed_text_baseline(&mut doc, big, 80.0, 40.0, 20.0);
    seed_text_baseline(&mut doc, small, 40.0, 40.0, 35.0);
    run_ops(
        &mut doc,
        &mut history,
        &[baseline_op(row, "HORIZONTAL", "HUG", 12.0)],
    );
    assert_eq!(pos_of(&doc, big).1, 15.0);
    assert_eq!(pos_of(&doc, small).1, 0.0);
    assert_eq!(size_of(&doc, row).1, 55.0);

    // Enabling FILL on a baseline-aligned TEXT child would resize it and wipe derivedTextData;
    // it must reject atomically while preserving derivedTextData and follow-up edits.
    let fill_row = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 320.0, 200.0, 60.0],
    );
    let label = create_text(&mut doc, &mut history, fill_row, "Hello");
    let badge = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        fill_row,
        [0.0, 0.0, 40.0, 16.0],
    );
    seed_text_baseline(&mut doc, label, 80.0, 20.0, 15.0);
    run_ops(
        &mut doc,
        &mut history,
        &[baseline_op(fill_row, "HORIZONTAL", "FIXED", 8.0)],
    );
    assert!(
        doc.node(label)
            .unwrap()
            .data
            .get("derivedTextData")
            .is_some()
    );

    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[child_op(label, Some(true), None, None, None)],
        "invalidates its stored baselines",
    );
    assert!(
        doc.node(label)
            .unwrap()
            .data
            .get("derivedTextData")
            .is_some()
    );

    run_ops(
        &mut doc,
        &mut history,
        &[baseline_op(fill_row, "HORIZONTAL", "FIXED", 12.0)],
    );
    assert_eq!(pos_of(&doc, badge).0, 92.0);
}
