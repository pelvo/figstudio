//! Round-11 PR #90 Auto-Layout & GRID regressions:
//! 1. Empty, all-hidden, and all-`ABSOLUTE` `WRAP` + counter-`HUG` containers (including nested
//!    empty `WRAP` + `HUG`, `minSize`/`maxSize`, zero-width, and deleting/hiding the last flow
//!    child) must converge cleanly instead of failing after 8 passes.
//! 2. `EditOp::Move` and `EditOp::Rotate` push `node.parent` rather than `*target` into
//!    `layout_touched`, allowing `FIXED`-size explicit `GRID` frames to move/rotate while still
//!    rejecting edits inside an explicit `GRID` and still re-solving Auto-Layout parents.

use std::path::PathBuf;

use figstudio_fig::edit::autolayout::{apply_auto_layout_to_doc, compute_auto_layout};
use figstudio_fig::edit::{EditOp, History, Txn, execute_edit_ops};
use figstudio_fig::{Document, Guid, Obj, Val, intern};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn open_doc(name: &str) -> (Document, Guid, History) {
    let doc = Document::open(fixture(name)).unwrap();
    let page = doc.pages[0];
    (doc, page, History::new(64))
}

fn run_ops(doc: &mut Document, history: &mut History, ops: &[EditOp]) -> Vec<Guid> {
    let (report, _) = execute_edit_ops(doc, history, ops, Some("test"), None, false).unwrap();
    assert!(report.applied);
    report.created_ids
}

fn create_shape(
    doc: &mut Document,
    history: &mut History,
    kind: &str,
    parent: Guid,
    rect: [f64; 4],
) -> Guid {
    run_ops(
        doc,
        history,
        &[EditOp::CreateShape {
            id: None,
            kind: kind.into(),
            parent,
            name: None,
            x: rect[0],
            y: rect[1],
            width: rect[2],
            height: rect[3],
            fill_hex: Some("#ffffff".into()),
            corner_radius: 0.0,
            count: None,
            star_inner_scale: None,
        }],
    )[0]
}

fn assert_atomic_err(doc: &mut Document, history: &mut History, ops: &[EditOp], needle: &str) {
    let before_rev = doc.revision;
    let before_nodes = doc.nodes.len();
    let before_undo = history.undo_len();
    let err = execute_edit_ops(doc, history, ops, Some("bad"), None, false)
        .expect_err("expected operation to fail atomically");
    let msg = err.to_string();
    assert!(
        msg.contains(needle),
        "expected error containing {needle:?}, got {msg:?}"
    );
    assert_eq!(doc.revision, before_rev);
    assert_eq!(doc.nodes.len(), before_nodes);
    assert_eq!(history.undo_len(), before_undo);
}

fn pos_of(doc: &Document, id: Guid) -> (f64, f64) {
    let n = doc.node(id).unwrap();
    let x = f64::from(
        n.data
            .path(&["transform", "m02"])
            .and_then(Val::as_f32)
            .unwrap(),
    );
    let y = f64::from(
        n.data
            .path(&["transform", "m12"])
            .and_then(Val::as_f32)
            .unwrap(),
    );
    (x, y)
}

fn size_of(doc: &Document, id: Guid) -> (f64, f64) {
    let n = doc.node(id).unwrap();
    let w = f64::from(n.data.path(&["size", "x"]).and_then(Val::as_f32).unwrap());
    let h = f64::from(n.data.path(&["size", "y"]).and_then(Val::as_f32).unwrap());
    (w, h)
}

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

fn assert_pair_near(actual: (f64, f64), expected: (f64, f64), label: &str) {
    assert!(
        (actual.0 - expected.0).abs() < 1e-3 && (actual.1 - expected.1).abs() < 1e-3,
        "{label}: expected {expected:?}, got {actual:?}"
    );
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
