//! Integration tests for Auto-Layout `WRAP` + `HUG` convergence, `FIXED` sizing precedence,
//! `GRID` mode gaps, and explicit `GRID` edit/move/rotate handling.

mod common;

use common::{
    assert_atomic_err_contains as assert_atomic_err, assert_pair_near, create_shape, fixture,
    open_doc, pos_of, run_ops, size_of,
};
use figstudio_fig::edit::autolayout::{apply_auto_layout_to_doc, compute_auto_layout};
use figstudio_fig::edit::{EditOp, History, Txn};
use figstudio_fig::{Document, Guid, Obj, Val, intern};

fn rotation_deg_of(doc: &Document, id: Guid) -> f64 {
    let n = doc.node(id).unwrap();
    let m00 = f64::from(
        n.data
            .path(&["transform", "m00"])
            .and_then(Val::as_f32)
            .unwrap(),
    );
    let m10 = f64::from(
        n.data
            .path(&["transform", "m10"])
            .and_then(Val::as_f32)
            .unwrap(),
    );
    m10.atan2(m00).to_degrees()
}

fn explicit_grid_cols(c1: Guid, c2: Guid) -> Val {
    Val::Obj(Obj::from([(
        "entries",
        Val::Arr(vec![
            Val::Obj(Obj::from([
                ("id", c1.to_val()),
                ("position", Val::Str("!".into())),
            ])),
            Val::Obj(Obj::from([
                ("id", c2.to_val()),
                ("position", Val::Str("\"".into())),
            ])),
        ]),
    )]))
}

fn seed_fixed_explicit_grid(doc: &mut Document, grid: Guid, cell: Guid, c1: Guid, c2: Guid) {
    let mut seed = Txn::new("seed fixed explicit grid");
    seed.modify(
        grid,
        Obj::from([
            ("stackMode", Val::Enum(intern("GRID"))),
            ("stackPrimarySizing", Val::Enum(intern("FIXED"))),
            ("stackCounterSizing", Val::Enum(intern("FIXED"))),
            ("gridColumns", explicit_grid_cols(c1, c2)),
        ]),
        Vec::new(),
    );
    seed.set_field(cell, "gridColumnAnchor", c2.to_val());
    doc.apply_txn(&seed).unwrap();
}

/// Empty `WRAP` + counter-`HUG` containers (horizontal, vertical, zero-width, min/max clamped,
/// and nested inside a FILL parent) must converge cleanly and produce updates.
#[test]
fn empty_wrap_counter_hug_containers_converge_across_variants() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");

    // 1. Empty HORIZONTAL FIXED/HUG WRAP frame collapses height to vertical padding.
    let empty_h = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 120.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayout {
            target: empty_h,
            mode: "HORIZONTAL".into(),
            spacing: Some(8.0),
            counter_spacing: Some(6.0),
            padding: Some([10.0, 12.0, 14.0, 16.0]),
            primary_sizing: Some("FIXED".into()),
            counter_sizing: Some("HUG".into()),
            primary_align: None,
            counter_align: None,
            wrap: Some(true),
        }],
    );
    assert_pair_near(
        size_of(&doc, empty_h),
        (200.0, 24.0),
        "empty horizontal WRAP+HUG collapses to top+bottom padding",
    );

    // 2. Empty VERTICAL FIXED/HUG WRAP frame with minSize respects min width.
    let empty_v = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [240.0, 0.0, 180.0, 150.0],
    );
    let mut seed_min = Txn::new("seed minSize on empty vertical wrap");
    seed_min.set_field(
        empty_v,
        "minSize",
        Val::Obj(Obj::from([(
            "value",
            Val::Obj(Obj::from([
                ("x", Val::Float(60.0)),
                ("y", Val::Float(40.0)),
            ])),
        )])),
    );
    doc.apply_txn(&seed_min).unwrap();
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayout {
            target: empty_v,
            mode: "VERTICAL".into(),
            spacing: Some(8.0),
            counter_spacing: Some(8.0),
            padding: Some([5.0, 10.0, 5.0, 10.0]),
            primary_sizing: Some("FIXED".into()),
            counter_sizing: Some("HUG".into()),
            primary_align: None,
            counter_align: None,
            wrap: Some(true),
        }],
    );
    assert_pair_near(
        size_of(&doc, empty_v),
        (60.0, 150.0),
        "empty vertical WRAP+HUG honors minSize.x",
    );

    // 3. Zero-width empty HORIZONTAL WRAP+HUG container and `compute_auto_layout` direct call.
    let zero_w = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [460.0, 0.0, 0.0, 90.0],
    );
    let mut seed_zero = Txn::new("seed zero-width empty wrap");
    seed_zero.modify(
        zero_w,
        Obj::from([
            ("stackMode", Val::Enum(intern("HORIZONTAL"))),
            ("stackWrap", Val::Enum(intern("WRAP"))),
            ("stackPrimarySizing", Val::Enum(intern("FIXED"))),
            (
                "stackCounterSizing",
                Val::Enum(intern("RESIZE_TO_FIT_WITH_IMPLICIT_SIZE")),
            ),
            ("stackVerticalPadding", Val::Float(8.0)),
            ("stackPaddingBottom", Val::Float(12.0)),
        ]),
        Vec::new(),
    );
    doc.apply_txn(&seed_zero).unwrap();
    let updates = compute_auto_layout(&doc, Some(zero_w));
    assert!(
        updates
            .iter()
            .any(|u| u.id == zero_w && (u.height - 20.0).abs() < 1e-3),
        "compute_auto_layout must not drop updates for empty zero-width WRAP+HUG: {updates:?}"
    );
    apply_auto_layout_to_doc(&mut doc, Some(zero_w)).unwrap();
    assert_pair_near(size_of(&doc, zero_w), (0.0, 20.0), "zero-width empty wrap");

    // 4. Nested empty WRAP+HUG child with primary FILL inside an outer WRAP+HUG container.
    let outer = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 200.0, 300.0, 180.0],
    );
    let inner = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        outer,
        [0.0, 0.0, 100.0, 80.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetAutoLayout {
                target: outer,
                mode: "HORIZONTAL".into(),
                spacing: Some(8.0),
                counter_spacing: Some(8.0),
                padding: Some([10.0, 10.0, 10.0, 10.0]),
                primary_sizing: Some("FIXED".into()),
                counter_sizing: Some("HUG".into()),
                primary_align: None,
                counter_align: None,
                wrap: Some(true),
            },
            EditOp::SetAutoLayout {
                target: inner,
                mode: "HORIZONTAL".into(),
                spacing: Some(4.0),
                counter_spacing: Some(4.0),
                padding: Some([6.0, 6.0, 6.0, 6.0]),
                primary_sizing: Some("FIXED".into()),
                counter_sizing: Some("HUG".into()),
                primary_align: None,
                counter_align: None,
                wrap: Some(true),
            },
            EditOp::SetAutoLayoutChild {
                target: inner,
                primary_fill: Some(true),
                counter_stretch: None,
                positioning: None,
                min_size: None,
                max_size: None,
            },
        ],
    );
    assert_pair_near(
        size_of(&doc, inner),
        (280.0, 12.0),
        "nested empty WRAP+HUG fills parent width and hugs padding height",
    );
    assert_pair_near(
        size_of(&doc, outer),
        (300.0, 32.0),
        "outer WRAP+HUG hugs nested empty WRAP+HUG height plus padding",
    );
}

/// All-hidden children, all-`ABSOLUTE` children, and deleting the last flow child of a `WRAP` +
/// counter-`HUG` container must all converge cleanly, propagate constraints to `ABSOLUTE`
/// children, and undo cleanly.
#[test]
fn wrap_counter_hug_with_hidden_absolute_or_deleted_last_child_converges() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");

    let wrap = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 100.0],
    );
    let flow = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        wrap,
        [0.0, 0.0, 80.0, 50.0],
    );
    let abs_badge = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        wrap,
        [180.0, 40.0, 20.0, 20.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetAutoLayout {
                target: wrap,
                mode: "HORIZONTAL".into(),
                spacing: Some(8.0),
                counter_spacing: Some(8.0),
                padding: Some([10.0, 10.0, 10.0, 10.0]),
                primary_sizing: Some("FIXED".into()),
                counter_sizing: Some("HUG".into()),
                primary_align: None,
                counter_align: None,
                wrap: Some(true),
            },
            EditOp::SetAutoLayoutChild {
                target: abs_badge,
                primary_fill: None,
                counter_stretch: None,
                positioning: Some("ABSOLUTE".into()),
                min_size: None,
                max_size: None,
            },
        ],
    );
    // Position `abs_badge` at the bottom of the solved height-70 wrap container (y = 50), then
    // anchor it to MAX so collapsing `wrap` from 70 -> 20 shifts it by -50 to y = 0.
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::Move {
                target: abs_badge,
                x: 180.0,
                y: 50.0,
                relative: false,
            },
            EditOp::SetConstraints {
                target: abs_badge,
                horizontal: Some("MAX".into()),
                vertical: Some("MAX".into()),
            },
        ],
    );
    // With `flow` (h=50) + top/bottom pad (20), wrap height is 70; badge sits at y=50 (bottom-aligned).
    assert_pair_near(size_of(&doc, wrap), (200.0, 70.0), "wrap with flow child");
    assert_pair_near(
        pos_of(&doc, abs_badge),
        (180.0, 50.0),
        "badge before collapse",
    );

    // 1. Hide the sole flow child -> remaining children are hidden + ABSOLUTE -> collapses to 20.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetLayerProps {
            target: flow,
            visible: Some(false),
            locked: None,
            opacity: None,
            blend_mode: None,
            clip_content: None,
        }],
    );
    assert_pair_near(
        size_of(&doc, wrap),
        (200.0, 20.0),
        "all-hidden/absolute WRAP+HUG collapses to padding",
    );
    assert_pair_near(
        pos_of(&doc, abs_badge),
        (180.0, 0.0),
        "MAX-constrained ABSOLUTE child tracks wrap height collapse",
    );

    // Unhide restores height 70.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetLayerProps {
            target: flow,
            visible: Some(true),
            locked: None,
            opacity: None,
            blend_mode: None,
            clip_content: None,
        }],
    );
    assert_pair_near(size_of(&doc, wrap), (200.0, 70.0), "wrap after unhide");

    // 2. Switch sole flow child to ABSOLUTE -> all children are ABSOLUTE -> collapses to 20.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayoutChild {
            target: flow,
            primary_fill: None,
            counter_stretch: None,
            positioning: Some("ABSOLUTE".into()),
            min_size: None,
            max_size: None,
        }],
    );
    assert_pair_near(
        size_of(&doc, wrap),
        (200.0, 20.0),
        "all-ABSOLUTE WRAP+HUG collapses to padding",
    );

    // Undo back to flow positioning, then delete the last flow child.
    history.undo(&mut doc).unwrap();
    assert_pair_near(size_of(&doc, wrap), (200.0, 70.0), "wrap after undo");

    // 3. Delete the sole flow child -> succeeds and collapses height to 20.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode { target: flow }],
    );
    assert!(doc.node(flow).is_none());
    assert_pair_near(
        size_of(&doc, wrap),
        (200.0, 20.0),
        "deleting last flow child of WRAP+HUG succeeds and collapses height",
    );
    history.undo(&mut doc).unwrap();
    assert!(doc.node(flow).is_some());
    assert_pair_near(size_of(&doc, wrap), (200.0, 70.0), "undo restores child");
}

/// `EditOp::Move` and `EditOp::Rotate` on a `FIXED`-size explicit `GRID` frame (on a `CANVAS`,
/// inside an `ABSOLUTE` wrapper, or directly as an `ABSOLUTE` child of an outer stack) must
/// succeed and preserve the explicit grid's internal cell positions, while moving/rotating a child
/// INSIDE the explicit grid still rejects atomically.
#[test]
fn moving_and_rotating_explicit_grid_frame_succeeds_while_interior_rejects() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");

    // Case A: explicit GRID frame directly on CANVAS.
    let canvas_grid = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [10.0, 20.0, 300.0, 120.0],
    );
    let canvas_cell = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        canvas_grid,
        [140.0, 0.0, 80.0, 40.0],
    );
    seed_fixed_explicit_grid(
        &mut doc,
        canvas_grid,
        canvas_cell,
        Guid(991, 1),
        Guid(991, 2),
    );

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Move {
            target: canvas_grid,
            x: 80.0,
            y: 95.0,
            relative: false,
        }],
    );
    assert_pair_near(
        pos_of(&doc, canvas_grid),
        (80.0, 95.0),
        "canvas explicit grid moved",
    );
    assert_pair_near(
        pos_of(&doc, canvas_cell),
        (140.0, 0.0),
        "canvas explicit grid interior preserved on Move",
    );

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Rotate {
            target: canvas_grid,
            degrees: 30.0,
        }],
    );
    assert!(
        (rotation_deg_of(&doc, canvas_grid) - 30.0).abs() < 1e-2,
        "canvas explicit grid rotated, got {}",
        rotation_deg_of(&doc, canvas_grid)
    );
    assert_pair_near(
        pos_of(&doc, canvas_cell),
        (140.0, 0.0),
        "canvas explicit grid interior preserved on Rotate",
    );

    // Moving or rotating a child INSIDE the explicit grid must still reject atomically.
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::Move {
            target: canvas_cell,
            x: 10.0,
            y: 10.0,
            relative: false,
        }],
        "GRID",
    );
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::Rotate {
            target: canvas_cell,
            degrees: 15.0,
        }],
        "GRID",
    );

    // Case B: explicit GRID frame inside an ABSOLUTE wrapper under an outer Auto-Layout stack.
    let shell = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 300.0, 400.0, 300.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayout {
            target: shell,
            mode: "VERTICAL".into(),
            spacing: Some(10.0),
            counter_spacing: None,
            padding: Some([12.0, 12.0, 12.0, 12.0]),
            primary_sizing: Some("FIXED".into()),
            counter_sizing: Some("FIXED".into()),
            primary_align: None,
            counter_align: None,
            wrap: None,
        }],
    );
    let flow_child = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        shell,
        [0.0, 0.0, 100.0, 40.0],
    );
    let abs_wrap = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        shell,
        [150.0, 10.0, 220.0, 160.0],
    );
    let nested_grid = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        abs_wrap,
        [10.0, 10.0, 180.0, 100.0],
    );
    let nested_cell = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        nested_grid,
        [95.0, 0.0, 60.0, 30.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayoutChild {
            target: abs_wrap,
            primary_fill: None,
            counter_stretch: None,
            positioning: Some("ABSOLUTE".into()),
            min_size: None,
            max_size: None,
        }],
    );
    seed_fixed_explicit_grid(
        &mut doc,
        nested_grid,
        nested_cell,
        Guid(992, 1),
        Guid(992, 2),
    );

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Move {
            target: nested_grid,
            x: 25.0,
            y: 35.0,
            relative: false,
        }],
    );
    assert_pair_near(
        pos_of(&doc, nested_grid),
        (25.0, 35.0),
        "explicit grid inside ABSOLUTE wrapper moved",
    );
    assert_pair_near(
        pos_of(&doc, nested_cell),
        (95.0, 0.0),
        "nested explicit grid interior preserved on Move",
    );

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Rotate {
            target: nested_grid,
            degrees: 45.0,
        }],
    );
    assert!(
        (rotation_deg_of(&doc, nested_grid) - 45.0).abs() < 1e-2,
        "explicit grid inside ABSOLUTE wrapper rotated, got {}",
        rotation_deg_of(&doc, nested_grid)
    );
    assert_pair_near(
        pos_of(&doc, nested_cell),
        (95.0, 0.0),
        "nested explicit grid interior preserved on Rotate",
    );

    // Moving or rotating a normal flow child under `shell` still re-solves `shell` (snapping it).
    let expected_flow_pos = pos_of(&doc, flow_child);
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Move {
            target: flow_child,
            x: 250.0,
            y: 250.0,
            relative: false,
        }],
    );
    assert_pair_near(
        pos_of(&doc, flow_child),
        expected_flow_pos,
        "moving flow child still re-solves Auto-Layout parent",
    );
}

/// Comment 4735444171: mutually dependent nested WRAP frames that still change allocations on
/// the final pass must be rejected atomically instead of committing inconsistent geometry.
#[test]
fn autolayout_rejects_nonconvergent_nested_wrap_solve() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let outer = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 100.0, 100.0],
    );
    let inner = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        outer,
        [0.0, 0.0, 50.0, 100.0],
    );
    let _a = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        inner,
        [0.0, 0.0, 50.0, 50.0],
    );
    let _b = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        inner,
        [0.0, 0.0, 50.0, 50.0],
    );
    let _sib = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        outer,
        [0.0, 0.0, 50.0, 50.0],
    );

    // Inner is VERTICAL WRAP (FIXED height, HUG width) with two 50x50 children, stretched inside
    // outer HORIZONTAL WRAP (FIXED width=100, HUG height) next to a 50x50 sibling:
    // - at inner height=50, inner wraps into 2 cols (width=100) -> outer wraps inner onto its own
    //   line where only STRETCH exists -> line height=100 -> inner gets stretched to height=100;
    // - at inner height=100, inner fits in 1 col (width=50) -> fits next to 50x50 sibling on 1
    //   line -> line height=50 (non-stretch sibling) -> inner gets stretched back to height=50!
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[
            EditOp::SetAutoLayout {
                target: inner,
                mode: "VERTICAL".into(),
                spacing: Some(0.0),
                counter_spacing: Some(0.0),
                padding: Some([0.0, 0.0, 0.0, 0.0]),
                primary_sizing: Some("FIXED".into()),
                counter_sizing: Some("HUG".into()),
                primary_align: Some("MIN".into()),
                counter_align: Some("MIN".into()),
                wrap: Some(true),
            },
            EditOp::SetAutoLayoutChild {
                target: inner,
                primary_fill: Some(false),
                counter_stretch: Some(true),
                positioning: None,
                min_size: None,
                max_size: None,
            },
            EditOp::SetAutoLayout {
                target: outer,
                mode: "HORIZONTAL".into(),
                spacing: Some(0.0),
                counter_spacing: Some(0.0),
                padding: Some([0.0, 0.0, 0.0, 0.0]),
                primary_sizing: Some("FIXED".into()),
                counter_sizing: Some("HUG".into()),
                primary_align: Some("MIN".into()),
                counter_align: Some("MIN".into()),
                wrap: Some(true),
            },
        ],
        "did not converge",
    );
}

/// Comment 4735444197: explicit `FIXED` on `stackPrimarySizing` / `stackCounterSizing` must take
/// precedence over legacy `stackWidth` / `stackHeight` HUG fields.
#[test]
fn autolayout_explicit_fixed_overrides_legacy_hug_fields() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 100.0],
    );
    let _child = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        frame,
        [0.0, 0.0, 40.0, 30.0],
    );

    // Seed legacy HUG fields without modern sizing fields; solving with modern fields absent must
    // still honor the legacy HUG fields.
    let mut seed = Txn::new("seed legacy stackWidth/stackHeight");
    seed.set_field(frame, "stackMode", Val::Enum(intern("HORIZONTAL")));
    seed.set_field(frame, "stackWidth", Val::Enum(intern("RESIZE_TO_FIT")));
    seed.set_field(frame, "stackHeight", Val::Enum(intern("RESIZE_TO_FIT")));
    doc.apply_txn(&seed).unwrap();
    figstudio_fig::edit::autolayout::apply_auto_layout_to_doc(&mut doc, Some(frame)).unwrap();
    assert_eq!(size_of(&doc, frame), (40.0, 30.0));

    // Resize back to 200x100 and set explicit FIXED on both axes: modern FIXED takes precedence
    // over the still-present legacy HUG fields.
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::Resize {
                target: frame,
                width: 200.0,
                height: 100.0,
            },
            EditOp::SetAutoLayout {
                target: frame,
                mode: "HORIZONTAL".into(),
                spacing: Some(0.0),
                counter_spacing: None,
                padding: Some([0.0, 0.0, 0.0, 0.0]),
                primary_sizing: Some("FIXED".into()),
                counter_sizing: Some("FIXED".into()),
                primary_align: Some("MIN".into()),
                counter_align: Some("MIN".into()),
                wrap: None,
            },
        ],
    );
    assert_eq!(size_of(&doc, frame), (200.0, 100.0));
}

/// Comment 4735444199: a horizontal HUG/HUG WRAP frame whose primary extent is clamped by
/// `maxSize` must wrap and remeasure its HUG counter extent at the clamped primary extent.
#[test]
fn autolayout_wrapped_hug_remeasures_counter_after_primary_clamp() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 200.0],
    );
    let c1 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        frame,
        [0.0, 0.0, 60.0, 20.0],
    );
    let c2 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        frame,
        [0.0, 0.0, 60.0, 20.0],
    );

    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetAutoLayoutChild {
                target: frame,
                primary_fill: None,
                counter_stretch: None,
                positioning: None,
                min_size: None,
                max_size: Some([80.0, 1000.0]),
            },
            EditOp::SetAutoLayout {
                target: frame,
                mode: "HORIZONTAL".into(),
                spacing: Some(0.0),
                counter_spacing: Some(0.0),
                padding: Some([0.0, 0.0, 0.0, 0.0]),
                primary_sizing: Some("HUG".into()),
                counter_sizing: Some("HUG".into()),
                primary_align: Some("MIN".into()),
                counter_align: Some("MIN".into()),
                wrap: Some(true),
            },
        ],
    );

    assert_eq!(size_of(&doc, frame), (80.0, 40.0));
    assert_eq!(pos_of(&doc, c1), (0.0, 0.0));
    assert_eq!(pos_of(&doc, c2), (0.0, 20.0));

    // Mirror case: vertical HUG/HUG WRAP clamped by maxSize.y wraps into two columns.
    let vframe = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [200.0, 0.0, 200.0, 200.0],
    );
    let v1 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        vframe,
        [0.0, 0.0, 20.0, 60.0],
    );
    let v2 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        vframe,
        [0.0, 0.0, 20.0, 60.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetAutoLayoutChild {
                target: vframe,
                primary_fill: None,
                counter_stretch: None,
                positioning: None,
                min_size: None,
                max_size: Some([1000.0, 80.0]),
            },
            EditOp::SetAutoLayout {
                target: vframe,
                mode: "VERTICAL".into(),
                spacing: Some(0.0),
                counter_spacing: Some(0.0),
                padding: Some([0.0, 0.0, 0.0, 0.0]),
                primary_sizing: Some("HUG".into()),
                counter_sizing: Some("HUG".into()),
                primary_align: Some("MIN".into()),
                counter_align: Some("MIN".into()),
                wrap: Some(true),
            },
        ],
    );
    assert_eq!(size_of(&doc, vframe), (40.0, 80.0));
    assert_eq!(pos_of(&doc, v1), (0.0, 0.0));
    assert_eq!(pos_of(&doc, v2), (20.0, 0.0));
}

/// Comment 4735444202: a WRAP container whose padding consumes all primary width (`avail_p == 0`)
/// must keep wrapping children onto separate lines instead of collapsing them onto one line.
#[test]
fn autolayout_wrap_keeps_splitting_when_padding_consumes_width() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 41.0, 10.0],
    );
    let c1 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        frame,
        [0.0, 0.0, 30.0, 20.0],
    );
    let c2 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        frame,
        [0.0, 0.0, 30.0, 20.0],
    );

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayout {
            target: frame,
            mode: "HORIZONTAL".into(),
            spacing: Some(0.0),
            counter_spacing: Some(0.0),
            padding: Some([0.0, 20.0, 0.0, 20.0]),
            primary_sizing: Some("FIXED".into()),
            counter_sizing: Some("HUG".into()),
            primary_align: Some("MIN".into()),
            counter_align: Some("MIN".into()),
            wrap: Some(true),
        }],
    );
    assert_eq!(size_of(&doc, frame), (41.0, 40.0));
    assert_eq!(pos_of(&doc, c1), (20.0, 0.0));
    assert_eq!(pos_of(&doc, c2), (20.0, 20.0));

    // Shrinking width from 41 to 40 leaves avail_p == 0; height must stay 40 and c2 stays on line 2.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Resize {
            target: frame,
            width: 40.0,
            height: 40.0,
        }],
    );
    assert_eq!(size_of(&doc, frame), (40.0, 40.0));
    assert_eq!(pos_of(&doc, c1), (20.0, 0.0));
    assert_eq!(pos_of(&doc, c2), (20.0, 20.0));
}

/// Comment 4735444208: deleting the last child of a HUG/HUG GRID collapses it to padding so the
/// parent stack reclaims the freed space.
#[test]
fn autolayout_empty_hug_grid_releases_space_in_parent() {
    let mut doc = Document::open(fixture("stacks_wrap.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(32);
    let parent = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 300.0, 100.0],
    );
    let grid = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        parent,
        [0.0, 0.0, 100.0, 100.0],
    );
    let cell = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0.0, 0.0, 60.0, 40.0],
    );
    let sib = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        parent,
        [0.0, 0.0, 20.0, 20.0],
    );

    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetAutoLayout {
                target: grid,
                mode: "GRID".into(),
                spacing: Some(0.0),
                counter_spacing: None,
                padding: Some([5.0, 5.0, 5.0, 5.0]),
                primary_sizing: Some("HUG".into()),
                counter_sizing: Some("HUG".into()),
                primary_align: None,
                counter_align: None,
                wrap: None,
            },
            EditOp::SetAutoLayout {
                target: parent,
                mode: "HORIZONTAL".into(),
                spacing: Some(0.0),
                counter_spacing: None,
                padding: Some([0.0, 0.0, 0.0, 0.0]),
                primary_sizing: Some("HUG".into()),
                counter_sizing: Some("HUG".into()),
                primary_align: Some("MIN".into()),
                counter_align: Some("MIN".into()),
                wrap: None,
            },
        ],
    );
    assert_eq!(size_of(&doc, grid), (70.0, 50.0));
    assert_eq!(pos_of(&doc, sib), (70.0, 0.0));

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode { target: cell }],
    );
    assert_eq!(size_of(&doc, grid), (10.0, 10.0));
    assert_eq!(pos_of(&doc, sib), (10.0, 0.0));
    assert_eq!(size_of(&doc, parent), (30.0, 20.0));
}

/// Comment 4749259896: editing a child inside a GRID frame that carries explicit grid anchors or
/// track definitions/sizing must not silently reposition the child into layer-order column 1.
#[test]
fn autolayout_grid_with_explicit_anchors_or_tracks_rejects_atomically() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let grid = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 300.0, 120.0],
    );
    let cell = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [140.0, 0.0, 80.0, 40.0],
    );

    let col1 = Guid(920, 1);
    let col2 = Guid(920, 2);
    let mut seed = Txn::new("seed explicit grid tracks and child anchor");
    seed.set_field(grid, "stackMode", Val::Enum(intern("GRID")));
    seed.set_field(grid, "gridColumnGap", Val::Float(20.0));
    seed.set_field(
        grid,
        "gridColumns",
        Val::Obj(Obj::from([(
            "entries",
            Val::Arr(vec![
                Val::Obj(Obj::from([
                    ("id", col1.to_val()),
                    ("position", Val::Str("!".into())),
                ])),
                Val::Obj(Obj::from([
                    ("id", col2.to_val()),
                    ("position", Val::Str("\"".into())),
                ])),
            ]),
        )])),
    );
    seed.set_field(
        grid,
        "gridColumnsSizing",
        Val::Obj(Obj::from([(
            "entries",
            Val::Arr(vec![
                Val::Obj(Obj::from([
                    ("id", col1.to_val()),
                    (
                        "trackSize",
                        Val::Obj(Obj::from([
                            (
                                "minSizing",
                                Val::Obj(Obj::from([
                                    ("type", Val::Enum(intern("FIXED"))),
                                    ("value", Val::Float(120.0)),
                                ])),
                            ),
                            (
                                "maxSizing",
                                Val::Obj(Obj::from([
                                    ("type", Val::Enum(intern("FIXED"))),
                                    ("value", Val::Float(120.0)),
                                ])),
                            ),
                        ])),
                    ),
                ])),
                Val::Obj(Obj::from([
                    ("id", col2.to_val()),
                    (
                        "trackSize",
                        Val::Obj(Obj::from([
                            (
                                "minSizing",
                                Val::Obj(Obj::from([
                                    ("type", Val::Enum(intern("FLEX"))),
                                    ("value", Val::Float(1.0)),
                                ])),
                            ),
                            (
                                "maxSizing",
                                Val::Obj(Obj::from([
                                    ("type", Val::Enum(intern("FLEX"))),
                                    ("value", Val::Float(1.0)),
                                ])),
                            ),
                        ])),
                    ),
                ])),
            ]),
        )])),
    );
    seed.set_field(cell, "gridColumnAnchor", col2.to_val());
    doc.apply_txn(&seed).unwrap();

    // Resizing `cell` schedules its GRID parent for layout; it must fail atomically rather than
    // moving `cell` from column 2 (x=140) to column 1 (x=0).
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::Resize {
            target: cell,
            width: 90.0,
            height: 40.0,
        }],
        "GRID",
    );
    assert_eq!(pos_of(&doc, cell), (140.0, 0.0));
    assert_eq!(size_of(&doc, cell), (80.0, 40.0));

    // Direct apply_auto_layout_to_doc must reject the same grid too.
    assert!(apply_auto_layout_to_doc(&mut doc, Some(grid)).is_err());
    assert_eq!(pos_of(&doc, cell), (140.0, 0.0));

    // Non-layout edits (like Rename) inside that explicit grid still succeed.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Rename {
            target: cell,
            name: "AnchoredCell".into(),
        }],
    );
    assert_eq!(doc.node(cell).unwrap().name, "AnchoredCell");
    assert_eq!(pos_of(&doc, cell), (140.0, 0.0));
}

/// F10: a `WRAP` + `HUG` container whose allocated width shifts by `<= 1e-3` across a row-split
/// boundary must converge on the same row partition for both HUG measurement and child placement.
#[test]
fn autolayout_wrap_hug_converges_on_same_row_partition_across_sub_epsilon_width_shift() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");

    // Outer HORIZONTAL FIXED frame of width 199.9994 (no padding) with one FILL wrapped child
    // whose initial width is 200.0 (difference 0.0006 <= 1e-3). Two 100.00025-wide items sum to
    // 200.0005, which fits on 1 row at width 200.0 (200.0005 <= 200.001) but splits into 2 rows
    // at allocated width 199.9994 (200.0005 > 200.0004).
    let outer = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 199.9994, 200.0],
    );
    let wrap_box = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        outer,
        [0.0, 0.0, 200.0, 40.0],
    );
    let item1 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        wrap_box,
        [0.0, 0.0, 100.00025, 40.0],
    );
    let item2 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        wrap_box,
        [0.0, 0.0, 100.00025, 40.0],
    );

    let mut seed = Txn::new("seed sub-epsilon wrap boundary");
    seed.modify(
        outer,
        Obj::from([
            ("stackMode", Val::Enum(intern("HORIZONTAL"))),
            ("stackPrimarySizing", Val::Enum(intern("FIXED"))),
            ("stackCounterSizing", Val::Enum(intern("FIXED"))),
        ]),
        Vec::new(),
    );
    seed.modify(
        wrap_box,
        Obj::from([
            ("stackMode", Val::Enum(intern("HORIZONTAL"))),
            ("stackWrap", Val::Enum(intern("WRAP"))),
            ("stackPrimarySizing", Val::Enum(intern("FIXED"))),
            (
                "stackCounterSizing",
                Val::Enum(intern("RESIZE_TO_FIT_WITH_IMPLICIT_SIZE")),
            ),
            ("stackSpacing", Val::Float(0.0)),
            ("stackCounterSpacing", Val::Float(10.0)),
            ("stackChildPrimaryGrow", Val::Float(1.0)),
        ]),
        Vec::new(),
    );
    doc.apply_txn(&seed).unwrap();

    apply_auto_layout_to_doc(&mut doc, Some(outer)).unwrap();
    let (_, y1) = pos_of(&doc, item1);
    let (_, y2) = pos_of(&doc, item2);
    let (_, wrap_h) = size_of(&doc, wrap_box);
    assert!(
        y2 > y1 + 30.0,
        "expected item2 to wrap onto row 2 (y1={y1}, y2={y2})"
    );
    assert!(
        (wrap_h - 90.0).abs() < 1e-2,
        "wrapped HUG height must match 2 rows (40 + 10 + 40 = 90), got {wrap_h}"
    );
}

/// F11: `SetAutoLayout` in `GRID` mode must write `gridColumnGap` and `gridRowGap` so the grid
/// solver applies visible spacing.
#[test]
fn set_auto_layout_grid_mode_applies_column_and_row_gaps() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");

    let grid = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 200.0],
    );
    let c0 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0.0, 0.0, 40.0, 30.0],
    );
    let c1 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0.0, 0.0, 40.0, 30.0],
    );
    let c2 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0.0, 0.0, 40.0, 30.0],
    );
    let c3 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0.0, 0.0, 40.0, 30.0],
    );

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayout {
            target: grid,
            mode: "GRID".into(),
            spacing: Some(16.0),
            counter_spacing: Some(12.0),
            padding: Some([0.0, 0.0, 0.0, 0.0]),
            primary_sizing: Some("HUG".into()),
            counter_sizing: Some("HUG".into()),
            primary_align: None,
            counter_align: None,
            wrap: None,
        }],
    );

    assert_eq!(pos_of(&doc, c0), (0.0, 0.0));
    assert_eq!(pos_of(&doc, c1), (56.0, 0.0));
    assert_eq!(pos_of(&doc, c2), (0.0, 42.0));
    assert_eq!(pos_of(&doc, c3), (56.0, 42.0));
    assert_eq!(size_of(&doc, grid), (96.0, 72.0));
}

/// F13: an untouched `FIXED`-size explicit `GRID` (whether a flow sibling or under an `ABSOLUTE`
/// sibling) must not block normal sibling edits under a shared Auto-Layout ancestor, while edits
/// that touch the grid's interior or resize the grid still reject atomically.
#[test]
fn explicit_grid_sibling_does_not_block_unrelated_layout_edits() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");

    let shell = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 400.0, 400.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayout {
            target: shell,
            mode: "VERTICAL".into(),
            spacing: Some(10.0),
            counter_spacing: None,
            padding: Some([0.0, 0.0, 0.0, 0.0]),
            primary_sizing: Some("HUG".into()),
            counter_sizing: Some("FIXED".into()),
            primary_align: None,
            counter_align: None,
            wrap: None,
        }],
    );

    let header = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        shell,
        [0.0, 0.0, 200.0, 40.0],
    );
    let grid = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        shell,
        [0.0, 50.0, 300.0, 120.0],
    );
    let cell = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [140.0, 0.0, 80.0, 40.0],
    );

    let abs_wrap = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        shell,
        [250.0, 10.0, 120.0, 80.0],
    );
    let abs_grid = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        abs_wrap,
        [0.0, 0.0, 120.0, 80.0],
    );
    let abs_cell = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        abs_grid,
        [60.0, 0.0, 50.0, 30.0],
    );

    let col1 = Guid(983, 1);
    let col2 = Guid(983, 2);
    let make_cols = || {
        Val::Obj(Obj::from([(
            "entries",
            Val::Arr(vec![
                Val::Obj(Obj::from([
                    ("id", col1.to_val()),
                    ("position", Val::Str("!".into())),
                ])),
                Val::Obj(Obj::from([
                    ("id", col2.to_val()),
                    ("position", Val::Str("\"".into())),
                ])),
            ]),
        )]))
    };
    let mut seed = Txn::new("seed fixed explicit grids");
    seed.modify(
        grid,
        Obj::from([
            ("stackMode", Val::Enum(intern("GRID"))),
            ("stackPrimarySizing", Val::Enum(intern("FIXED"))),
            ("stackCounterSizing", Val::Enum(intern("FIXED"))),
            ("gridColumns", make_cols()),
        ]),
        Vec::new(),
    );
    seed.set_field(cell, "gridColumnAnchor", col2.to_val());
    seed.set_field(abs_wrap, "stackPositioning", Val::Enum(intern("ABSOLUTE")));
    seed.modify(
        abs_grid,
        Obj::from([
            ("stackMode", Val::Enum(intern("GRID"))),
            ("stackPrimarySizing", Val::Enum(intern("FIXED"))),
            ("stackCounterSizing", Val::Enum(intern("FIXED"))),
            ("gridColumns", make_cols()),
        ]),
        Vec::new(),
    );
    seed.set_field(abs_cell, "gridColumnAnchor", col2.to_val());
    doc.apply_txn(&seed).unwrap();

    // Resizing `header` repositions `grid` vertically without changing either grid's size or
    // touching their interiors -> must succeed and preserve imported cell positions.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Resize {
            target: header,
            width: 200.0,
            height: 70.0,
        }],
    );
    assert_eq!(pos_of(&doc, grid), (0.0, 80.0));
    assert_eq!(pos_of(&doc, cell), (140.0, 0.0));
    assert_eq!(pos_of(&doc, abs_cell), (60.0, 0.0));

    // Editing a child INSIDE `grid` must still reject atomically.
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::Resize {
            target: cell,
            width: 90.0,
            height: 40.0,
        }],
        "GRID",
    );
    assert_eq!(pos_of(&doc, cell), (140.0, 0.0));

    // If `grid` is stretched by `shell` (so solving `shell` would resize `grid`), resizing
    // `shell` must still reject atomically rather than silently resizing an explicit grid.
    let mut stretch_grid = Txn::new("mark grid counter stretch");
    stretch_grid.set_field(grid, "stackChildAlignSelf", Val::Enum(intern("STRETCH")));
    doc.apply_txn(&stretch_grid).unwrap();
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::Resize {
            target: shell,
            width: 500.0,
            height: 400.0,
        }],
        "GRID",
    );
    assert_eq!(size_of(&doc, grid), (300.0, 120.0));
}
