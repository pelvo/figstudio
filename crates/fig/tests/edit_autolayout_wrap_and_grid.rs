//! Integration tests for Auto-Layout `WRAP` + `HUG` convergence, `FIXED` sizing precedence,
//! `GRID` mode gaps, and explicit `GRID` edit/move/rotate handling.

mod common;

use common::{
    apply_field, assert_atomic_err_contains as assert_atomic_err, assert_pair_near, create_shape,
    open_doc, pos_of, run_ops, size_of,
};
use figstudio_fig::edit::autolayout::{apply_auto_layout_to_doc, try_append_auto_layout_patches};
use figstudio_fig::edit::{EditOp, Txn, fractional};
use figstudio_fig::{Document, Guid, Obj, Val, intern};

fn rotation_deg_of(doc: &Document, id: Guid) -> f64 {
    let data = &doc.node(id).unwrap().data;
    let m00 = f64::from(
        data.path(&["transform", "m00"])
            .and_then(Val::as_f32)
            .unwrap(),
    );
    let m10 = f64::from(
        data.path(&["transform", "m10"])
            .and_then(Val::as_f32)
            .unwrap(),
    );
    m10.atan2(m00).to_degrees()
}

fn al_op(
    target: Guid,
    mode: &str,
    sizing: (&str, &str),
    spacing: f64,
    counter_spacing: Option<f64>,
    padding: [f64; 4],
    wrap: Option<bool>,
) -> EditOp {
    EditOp::SetAutoLayout {
        target,
        mode: mode.into(),
        spacing: Some(spacing),
        counter_spacing,
        padding: Some(padding),
        primary_sizing: Some(sizing.0.into()),
        counter_sizing: Some(sizing.1.into()),
        primary_align: None,
        counter_align: None,
        wrap,
    }
}

fn wrap_al(
    target: Guid,
    mode: &str,
    sizing: (&str, &str),
    spacing: f64,
    counter_spacing: f64,
    padding: [f64; 4],
) -> EditOp {
    al_op(
        target,
        mode,
        sizing,
        spacing,
        Some(counter_spacing),
        padding,
        Some(true),
    )
}

fn child_op(
    target: Guid,
    primary_fill: Option<bool>,
    counter_stretch: Option<bool>,
    positioning: Option<&str>,
    max_size: Option<[f64; 2]>,
) -> EditOp {
    EditOp::SetAutoLayoutChild {
        target,
        primary_fill,
        counter_stretch,
        positioning: positioning.map(str::to_owned),
        min_size: None,
        max_size: max_size.map(|[w, h]| [Some(w), Some(h)]),
    }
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

fn explicit_grid_sizing(c1: Guid, c2: Guid) -> Val {
    let track = |id: Guid, kind: &str, val: f64| {
        let bound = Val::Obj(Obj::from([
            ("type", Val::Enum(intern(kind))),
            ("value", Val::Float(val)),
        ]));
        Val::Obj(Obj::from([
            ("id", id.to_val()),
            (
                "trackSize",
                Val::Obj(Obj::from([
                    ("minSizing", bound.clone()),
                    ("maxSizing", bound),
                ])),
            ),
        ]))
    };
    Val::Obj(Obj::from([(
        "entries",
        Val::Arr(vec![track(c1, "FIXED", 120.0), track(c2, "FLEX", 1.0)]),
    )]))
}

fn seed_fixed_explicit_grid(
    doc: &mut Document,
    grid: Guid,
    cell: Guid,
    c1: Guid,
    c2: Guid,
    with_sizing: bool,
) {
    let mut seed = Txn::new("seed fixed explicit grid");
    let mut fields = Obj::from([
        ("stackMode", Val::Enum(intern("GRID"))),
        ("stackPrimarySizing", Val::Enum(intern("FIXED"))),
        ("stackCounterSizing", Val::Enum(intern("FIXED"))),
        ("gridColumns", explicit_grid_cols(c1, c2)),
    ]);
    if with_sizing {
        fields.insert("gridColumnGap", Val::Float(20.0));
        fields.insert("gridColumnsSizing", explicit_grid_sizing(c1, c2));
    }
    seed.modify(grid, fields, Vec::new());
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
        &[wrap_al(
            empty_h,
            "HORIZONTAL",
            ("FIXED", "HUG"),
            8.0,
            6.0,
            [10.0, 12.0, 14.0, 16.0],
        )],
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
    apply_field(
        &mut doc,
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
    run_ops(
        &mut doc,
        &mut history,
        &[wrap_al(
            empty_v,
            "VERTICAL",
            ("FIXED", "HUG"),
            8.0,
            8.0,
            [5.0, 10.0, 5.0, 10.0],
        )],
    );
    assert_pair_near(
        size_of(&doc, empty_v),
        (60.0, 150.0),
        "empty vertical WRAP+HUG honors minSize.x",
    );

    // 3. Zero-width empty HORIZONTAL WRAP+HUG with RESIZE_TO_FIT_WITH_IMPLICIT_SIZE.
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
    let mut probe = Txn::new("probe zero-width wrap");
    assert_eq!(
        try_append_auto_layout_patches(&doc, Some(zero_w), &mut probe).unwrap(),
        1,
        "try_append_auto_layout_patches must emit an update for empty zero-width WRAP+HUG"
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
            wrap_al(outer, "HORIZONTAL", ("FIXED", "HUG"), 8.0, 8.0, [10.0; 4]),
            wrap_al(inner, "HORIZONTAL", ("FIXED", "HUG"), 4.0, 4.0, [6.0; 4]),
            child_op(inner, Some(true), None, None, None),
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
/// counter-`HUG` container must converge cleanly, propagate constraints to `ABSOLUTE` children,
/// and undo cleanly.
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
            wrap_al(wrap, "HORIZONTAL", ("FIXED", "HUG"), 8.0, 8.0, [10.0; 4]),
            child_op(abs_badge, None, None, Some("ABSOLUTE"), None),
        ],
    );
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
    assert_pair_near(size_of(&doc, wrap), (200.0, 70.0), "wrap with flow child");
    assert_pair_near(
        pos_of(&doc, abs_badge),
        (180.0, 50.0),
        "badge before collapse",
    );

    let set_vis = |visible: bool| EditOp::SetLayerProps {
        proportions_locked: None,
        target: flow,
        visible: Some(visible),
        locked: None,
        opacity: None,
        blend_mode: None,
        clip_content: None,
    };

    // 1. Hide sole flow child -> collapses to padding (20) and shifts MAX badge to y=0; unhide restores.
    run_ops(&mut doc, &mut history, &[set_vis(false)]);
    assert_pair_near(size_of(&doc, wrap), (200.0, 20.0), "hidden WRAP+HUG");
    assert_pair_near(
        pos_of(&doc, abs_badge),
        (180.0, 0.0),
        "MAX-constrained ABSOLUTE child tracks wrap collapse",
    );
    run_ops(&mut doc, &mut history, &[set_vis(true)]);
    assert_pair_near(size_of(&doc, wrap), (200.0, 70.0), "wrap after unhide");

    // 2. Switch sole flow child to ABSOLUTE -> collapses to 20; undo restores 70.
    run_ops(
        &mut doc,
        &mut history,
        &[child_op(flow, None, None, Some("ABSOLUTE"), None)],
    );
    assert_pair_near(size_of(&doc, wrap), (200.0, 20.0), "all-ABSOLUTE WRAP+HUG");
    history.undo(&mut doc).unwrap();
    assert_pair_near(size_of(&doc, wrap), (200.0, 70.0), "wrap after undo");

    // 3. Delete sole flow child -> collapses to 20; undo restores child and height 70.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode { target: flow }],
    );
    assert!(doc.node(flow).is_none());
    assert_pair_near(size_of(&doc, wrap), (200.0, 20.0), "deleted-last WRAP+HUG");
    history.undo(&mut doc).unwrap();
    assert!(doc.node(flow).is_some());
    assert_pair_near(size_of(&doc, wrap), (200.0, 70.0), "undo restores child");
}

#[test]
fn grid_cell_moves_use_ordered_track_ids_and_refuse_collisions() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let grid = create_shape(&mut doc, &mut history, "FRAME", page, [0., 0., 300., 300.]);
    let cell = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [140., 0., 80., 40.],
    );
    let other = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0., 0., 30., 30.],
    );
    let (c1, c2, r1, r2) = (Guid(991, 1), Guid(991, 2), Guid(991, 3), Guid(991, 4));
    seed_fixed_explicit_grid(&mut doc, grid, cell, c1, c2, true);
    let mut rows = explicit_grid_cols(r1, r2);
    if let Some(Val::Arr(entries)) = rows.get_mut("entries") {
        entries.reverse();
    }
    apply_field(&mut doc, grid, "gridRows", rows);
    apply_field(
        &mut doc,
        grid,
        "gridRowsSizing",
        explicit_grid_sizing(r1, r2),
    );
    apply_field(&mut doc, cell, "gridRowAnchor", r1.to_val());
    apply_field(&mut doc, other, "gridRowAnchor", r1.to_val());
    apply_field(&mut doc, other, "gridColumnAnchor", c1.to_val());
    let place = |column: Option<u32>, row: Option<u32>| -> EditOp {
        serde_json::from_value(serde_json::json!({
            "op":"set_auto_layout_grid_child","target":cell.to_string(),"column":column,"row":row
        }))
        .unwrap()
    };
    let before = doc.to_bytes().unwrap();
    run_ops(&mut doc, &mut history, &[place(None, Some(2))]);
    assert_pair_near(
        pos_of(&doc, cell),
        (140., 120.),
        "row edit preserves column",
    );
    run_ops(&mut doc, &mut history, &[place(Some(1), None)]);
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    assert_pair_near(
        pos_of(&reopened, cell),
        (0., 120.),
        "column edit preserves row",
    );
    let data = &reopened.node(cell).unwrap().data;
    assert_eq!(
        data.get("gridColumnAnchor").and_then(Val::as_guid),
        Some(c1)
    );
    assert_eq!(data.get("gridRowAnchor").and_then(Val::as_guid), Some(r2));
    for invalid in [
        place(Some(1), Some(1)),
        place(Some(0), None),
        place(None, Some(3)),
    ] {
        common::assert_atomic_err(&mut doc, &mut history, &[invalid]);
    }
    history.undo(&mut doc).unwrap();
    history.undo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), before);
}

#[test]
fn an_empty_hug_row_between_fill_rows_keeps_its_share_of_a_fixed_grid() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let grid = create_shape(&mut doc, &mut history, "FRAME", page, [0., 0., 120., 140.]);
    let first = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0., 0., 40., 20.],
    );
    let last = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0., 100., 40., 20.],
    );
    let (c1, c2) = (Guid(992, 1), Guid(992, 2));
    seed_fixed_explicit_grid(&mut doc, grid, first, c1, c2, false);
    let rows = [Guid(993, 1), Guid(993, 2), Guid(993, 3)];
    let mut entries = explicit_grid_cols(rows[0], rows[1])
        .get("entries")
        .unwrap()
        .items()
        .to_vec();
    entries.push(Val::Obj(Obj::from([
        ("id", rows[2].to_val()),
        ("position", Val::Str("#".into())),
    ])));
    apply_field(
        &mut doc,
        grid,
        "gridRows",
        Val::Obj(Obj::from([("entries", Val::Arr(entries))])),
    );
    apply_field(&mut doc, grid, "gridRowGap", Val::Float(10.));
    apply_field(&mut doc, first, "gridRowAnchor", rows[0].to_val());
    apply_field(&mut doc, last, "gridColumnAnchor", c2.to_val());
    apply_field(&mut doc, last, "gridRowAnchor", rows[2].to_val());
    let ops = rows
        .into_iter()
        .zip(["FLEX", "HUG", "FLEX"])
        .map(|(target, kind)| EditOp::SetAutoLayoutGridTrack {
            target,
            axis: "ROW".into(),
            sizing: kind.into(),
            value: 1.,
        })
        .collect::<Vec<_>>();
    run_ops(&mut doc, &mut history, &ops);
    assert_pair_near(
        pos_of(&doc, last),
        (0., 100.),
        "three 40px rows with two 10px gaps",
    );
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayoutGridChild {
            target: last,
            row: Some(2),
            column: None,
            column_span: None,
            row_span: None,
            align_horizontal: None,
            align_vertical: None,
        }],
    );
    assert_pair_near(
        pos_of(&doc, last),
        (0., 60.),
        "occupied Hug row uses content height",
    );
}

#[test]
fn explicit_grid_tracks_layout_and_size_empty_track_by_id() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let grid = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [10.0, 20.0, 300.0, 120.0],
    );
    let cell = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [140.0, 0.0, 80.0, 40.0],
    );
    let c1 = Guid(992, 1);
    let c2 = Guid(992, 2);
    seed_fixed_explicit_grid(&mut doc, grid, cell, c1, c2, true);
    let (r1, r2) = (Guid(993, 1), Guid(993, 2));
    let mut rows = explicit_grid_cols(r1, r2);
    if let Some(Val::Arr(entries)) = rows.get_mut("entries") {
        entries.reverse();
    }
    apply_field(&mut doc, grid, "gridRows", rows);
    apply_field(
        &mut doc,
        grid,
        "gridRowsSizing",
        explicit_grid_sizing(r1, r2),
    );
    apply_field(&mut doc, cell, "gridRowAnchor", r1.to_val());

    apply_auto_layout_to_doc(&mut doc, Some(grid)).unwrap();
    assert_pair_near(pos_of(&doc, cell), (140.0, 0.0), "explicit second column");
    assert_eq!(
        figstudio_fig::edit::autolayout::grid_tracks(&doc, grid, true).unwrap(),
        vec![
            figstudio_fig::edit::autolayout::GridTrack {
                anchor: Some(c1),
                sizing: figstudio_fig::edit::autolayout::GridTrackSizing::Fixed(120.0)
            },
            figstudio_fig::edit::autolayout::GridTrack {
                anchor: Some(c2),
                sizing: figstudio_fig::edit::autolayout::GridTrackSizing::Flex(1.0)
            },
        ]
    );

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayoutGridTrack {
            target: c1,
            axis: "COLUMN".into(),
            sizing: "FLEX".into(),
            value: 2.0,
        }],
    );
    assert_eq!(
        figstudio_fig::edit::autolayout::grid_tracks(&doc, grid, true).unwrap()[0].sizing,
        figstudio_fig::edit::autolayout::GridTrackSizing::Flex(2.0)
    );
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    assert_eq!(
        figstudio_fig::edit::autolayout::grid_tracks(&reopened, grid, false).unwrap()[0].anchor,
        Some(r1)
    );
    assert_pair_near(
        pos_of(&reopened, cell),
        (20. + 280. * 2. / 3., 0.),
        "flex share survives reopening",
    );
    history.undo(&mut doc).unwrap();
    assert_eq!(
        figstudio_fig::edit::autolayout::grid_tracks(&doc, grid, true).unwrap()[0].sizing,
        figstudio_fig::edit::autolayout::GridTrackSizing::Fixed(120.0)
    );
    // Imported alignment uses the full spanned rectangle, including the column gap.
    apply_field(&mut doc, cell, "gridColumnAnchor", c1.to_val());
    apply_field(&mut doc, cell, "gridColumnSpan", Val::Int(2));
    apply_field(
        &mut doc,
        cell,
        "gridChildHorizontalAlign",
        Val::Enum(intern("CENTER")),
    );
    apply_field(
        &mut doc,
        cell,
        "gridChildVerticalAlign",
        Val::Enum(intern("MAX")),
    );
    apply_auto_layout_to_doc(&mut doc, Some(grid)).unwrap();
    assert_pair_near(
        pos_of(&doc, cell),
        (110., 80.),
        "aligned across two columns",
    );
    apply_field(&mut doc, cell, "gridColumnAnchor", Guid(992, 99).to_val());
    assert!(apply_auto_layout_to_doc(&mut doc, Some(grid)).is_err());
    assert!(figstudio_fig::edit::autolayout::grid_tracks(&doc, grid, true).is_err());
}

/// An incomplete explicit grid (columns but no row list) must keep its interior unchanged.
#[test]
fn explicit_grid_frame_allows_move_rotate_and_cell_rename_while_rejecting_interior_layout_edits() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let grid = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [10.0, 20.0, 300.0, 120.0],
    );
    let cell = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [140.0, 0.0, 80.0, 40.0],
    );
    seed_fixed_explicit_grid(&mut doc, grid, cell, Guid(991, 1), Guid(991, 2), true);

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Move {
            target: grid,
            x: 80.0,
            y: 95.0,
            relative: false,
        }],
    );
    assert_pair_near(pos_of(&doc, grid), (80.0, 95.0), "explicit grid moved");
    assert_pair_near(
        pos_of(&doc, cell),
        (140.0, 0.0),
        "explicit grid interior preserved on Move",
    );

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Rotate {
            pivot: Default::default(),
            target: grid,
            degrees: 30.0,
        }],
    );
    assert!((rotation_deg_of(&doc, grid) - 30.0).abs() < 1e-2);
    assert_pair_near(
        pos_of(&doc, cell),
        (140.0, 0.0),
        "explicit grid interior preserved on Rotate",
    );

    // Interior Move, Rotate, Resize, and direct Auto-Layout solve must all fail closed.
    for bad in [
        EditOp::Move {
            target: cell,
            x: 10.0,
            y: 10.0,
            relative: false,
        },
        EditOp::Rotate {
            pivot: Default::default(),
            target: cell,
            degrees: 15.0,
        },
        EditOp::Resize {
            target: cell,
            width: 90.0,
            height: 40.0,
        },
    ] {
        assert_atomic_err(&mut doc, &mut history, &[bad], "GRID");
    }
    assert_eq!(pos_of(&doc, cell), (140.0, 0.0));
    assert_eq!(size_of(&doc, cell), (80.0, 40.0));

    assert!(apply_auto_layout_to_doc(&mut doc, Some(grid)).is_err());
    assert_eq!(pos_of(&doc, cell), (140.0, 0.0));

    // Non-layout edits (Rename) on an anchored interior cell still succeed cleanly.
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

/// Mutually dependent nested WRAP frames that still oscillate on the final pass must reject
/// atomically instead of committing inconsistent geometry.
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
    create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        inner,
        [0.0, 0.0, 50.0, 50.0],
    );
    create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        inner,
        [0.0, 0.0, 50.0, 50.0],
    );
    create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        outer,
        [0.0, 0.0, 50.0, 50.0],
    );

    // Inner VERTICAL WRAP (FIXED height, HUG width) stretched inside outer HORIZONTAL WRAP
    // oscillates between 2 columns (height=50 -> stretched to 100) and 1 column (height=100 -> 50).
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[
            wrap_al(inner, "VERTICAL", ("FIXED", "HUG"), 0.0, 0.0, [0.0; 4]),
            child_op(inner, Some(false), Some(true), None, None),
            wrap_al(outer, "HORIZONTAL", ("FIXED", "HUG"), 0.0, 0.0, [0.0; 4]),
        ],
        "did not converge",
    );
}

/// Explicit `FIXED` on `stackPrimarySizing`/`stackCounterSizing` overrides still-present legacy
/// `stackWidth`/`stackHeight` HUG fields.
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
    create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        frame,
        [0.0, 0.0, 40.0, 30.0],
    );

    let mut seed = Txn::new("seed legacy stackWidth/stackHeight");
    seed.modify(
        frame,
        Obj::from([
            ("stackMode", Val::Enum(intern("HORIZONTAL"))),
            ("stackWidth", Val::Enum(intern("RESIZE_TO_FIT"))),
            ("stackHeight", Val::Enum(intern("RESIZE_TO_FIT"))),
        ]),
        Vec::new(),
    );
    doc.apply_txn(&seed).unwrap();
    apply_auto_layout_to_doc(&mut doc, Some(frame)).unwrap();
    assert_eq!(size_of(&doc, frame), (40.0, 30.0));

    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::Resize {
                target: frame,
                width: 200.0,
                height: 100.0,
            },
            al_op(
                frame,
                "HORIZONTAL",
                ("FIXED", "FIXED"),
                0.0,
                None,
                [0.0; 4],
                None,
            ),
        ],
    );
    assert_eq!(size_of(&doc, frame), (200.0, 100.0));
}

/// A HUG/HUG WRAP frame whose primary extent is clamped by `maxSize` must wrap and remeasure its
/// HUG counter extent at the clamped primary extent (both horizontal and vertical).
#[test]
fn autolayout_wrapped_hug_remeasures_counter_after_primary_clamp() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    for (mode, origin_x, child_sz, max_sz, expected_frame, expected_c2_pos) in [
        (
            "HORIZONTAL",
            0.0,
            [0.0, 0.0, 60.0, 20.0],
            [80.0, 1000.0],
            (80.0, 40.0),
            (0.0, 20.0),
        ),
        (
            "VERTICAL",
            200.0,
            [0.0, 0.0, 20.0, 60.0],
            [1000.0, 80.0],
            (40.0, 80.0),
            (20.0, 0.0),
        ),
    ] {
        let frame = create_shape(
            &mut doc,
            &mut history,
            "FRAME",
            page,
            [origin_x, 0.0, 200.0, 200.0],
        );
        let c1 = create_shape(&mut doc, &mut history, "RECTANGLE", frame, child_sz);
        let c2 = create_shape(&mut doc, &mut history, "RECTANGLE", frame, child_sz);
        run_ops(
            &mut doc,
            &mut history,
            &[
                child_op(frame, None, None, None, Some(max_sz)),
                wrap_al(frame, mode, ("HUG", "HUG"), 0.0, 0.0, [0.0; 4]),
            ],
        );
        assert_eq!(size_of(&doc, frame), expected_frame);
        assert_eq!(pos_of(&doc, c1), (0.0, 0.0));
        assert_eq!(pos_of(&doc, c2), expected_c2_pos);
    }
}

/// A WRAP container whose padding consumes all primary width (`avail_p == 0`) keeps wrapping
/// children onto separate lines.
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
        &[wrap_al(
            frame,
            "HORIZONTAL",
            ("FIXED", "HUG"),
            0.0,
            0.0,
            [0.0, 20.0, 0.0, 20.0],
        )],
    );
    assert_eq!(size_of(&doc, frame), (41.0, 40.0));
    assert_eq!(pos_of(&doc, c1), (20.0, 0.0));
    assert_eq!(pos_of(&doc, c2), (20.0, 20.0));

    // Shrinking width from 41 to 40 leaves avail_p == 0; c2 stays on line 2.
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

/// Deleting the last child of a HUG/HUG GRID collapses it to padding so its parent stack reclaims
/// the freed space.
#[test]
fn autolayout_empty_hug_grid_releases_space_in_parent() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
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
            al_op(grid, "GRID", ("HUG", "HUG"), 0.0, None, [5.0; 4], None),
            al_op(
                parent,
                "HORIZONTAL",
                ("HUG", "HUG"),
                0.0,
                None,
                [0.0; 4],
                None,
            ),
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

/// A `WRAP` + `HUG` container whose allocated width shifts by `<= 1e-3` across a row-split
/// boundary must converge on the same row partition for both HUG measurement and child placement.
#[test]
fn autolayout_wrap_hug_converges_on_same_row_partition_across_sub_epsilon_width_shift() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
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
    assert!(y2 > y1 + 30.0, "expected item2 on row 2 (y1={y1}, y2={y2})");
    assert!(
        (wrap_h - 90.0).abs() < 1e-2,
        "wrapped HUG height must match 2 rows (90), got {wrap_h}"
    );
}

/// `SetAutoLayout` in `GRID` mode writes `gridColumnGap` and `gridRowGap` so the grid solver
/// applies visible spacing.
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
    let cells: Vec<Guid> = (0..4)
        .map(|_| {
            create_shape(
                &mut doc,
                &mut history,
                "RECTANGLE",
                grid,
                [0.0, 0.0, 40.0, 30.0],
            )
        })
        .collect();

    run_ops(
        &mut doc,
        &mut history,
        &[al_op(
            grid,
            "GRID",
            ("HUG", "HUG"),
            16.0,
            Some(12.0),
            [0.0; 4],
            None,
        )],
    );
    assert_eq!(pos_of(&doc, cells[0]), (0.0, 0.0));
    assert_eq!(pos_of(&doc, cells[1]), (56.0, 0.0));
    assert_eq!(pos_of(&doc, cells[2]), (0.0, 42.0));
    assert_eq!(pos_of(&doc, cells[3]), (56.0, 42.0));
    assert_eq!(size_of(&doc, grid), (96.0, 72.0));
}

/// An untouched `FIXED`-size explicit `GRID` (as a flow sibling or under an `ABSOLUTE` wrapper)
/// must not block unrelated sibling layout edits or `Move`/`Rotate` on the wrapped grid, while
/// stretching the explicit grid on parent resize still rejects atomically.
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
        &[al_op(
            shell,
            "VERTICAL",
            ("HUG", "FIXED"),
            10.0,
            None,
            [0.0; 4],
            None,
        )],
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
        [10.0, 10.0, 120.0, 80.0],
    );
    let abs_cell = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        abs_grid,
        [60.0, 0.0, 50.0, 30.0],
    );

    seed_fixed_explicit_grid(&mut doc, grid, cell, Guid(983, 1), Guid(983, 2), false);
    apply_field(
        &mut doc,
        abs_wrap,
        "stackPositioning",
        Val::Enum(intern("ABSOLUTE")),
    );
    seed_fixed_explicit_grid(
        &mut doc,
        abs_grid,
        abs_cell,
        Guid(992, 1),
        Guid(992, 2),
        false,
    );

    // Resizing flow sibling repositions flow grid vertically while preserving both grid interiors.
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

    // Move and Rotate on explicit grid inside ABSOLUTE wrapper succeed and preserve interior cells.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Move {
            target: abs_grid,
            x: 25.0,
            y: 35.0,
            relative: false,
        }],
    );
    assert_pair_near(
        pos_of(&doc, abs_grid),
        (25.0, 35.0),
        "abs explicit grid moved",
    );
    assert_pair_near(
        pos_of(&doc, abs_cell),
        (60.0, 0.0),
        "abs explicit grid interior preserved on Move",
    );

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Rotate {
            pivot: Default::default(),
            target: abs_grid,
            degrees: 45.0,
        }],
    );
    assert!((rotation_deg_of(&doc, abs_grid) - 45.0).abs() < 1e-2);
    assert_pair_near(
        pos_of(&doc, abs_cell),
        (60.0, 0.0),
        "abs explicit grid interior preserved on Rotate",
    );

    // Moving a normal flow child under `shell` still re-solves `shell` (snapping both x and y).
    let expected_header_pos = pos_of(&doc, header);
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Move {
            target: header,
            x: 250.0,
            y: 250.0,
            relative: false,
        }],
    );
    assert_pair_near(
        pos_of(&doc, header),
        expected_header_pos,
        "moving flow child snaps back to Auto-Layout position",
    );

    // Stretching the explicit flow grid on parent resize rejects atomically.
    apply_field(
        &mut doc,
        grid,
        "stackChildAlignSelf",
        Val::Enum(intern("STRETCH")),
    );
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

/// A Figma-authored 2 x 7 explicit grid with `gridReflowEnabled` and automatic positioning keeps
/// stored column and row anchors on only some children, and after a child is moved in the
/// sibling order (7th to 4th) every child sits in the cell its sibling index gives, row by row,
/// whatever its stored anchors say. Rebuilt here from those measurements, not from the file.
#[test]
fn a_reflowing_explicit_grid_places_children_by_sibling_order() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let grid = create_shape(&mut doc, &mut history, "FRAME", page, [0., 0., 100., 80.]);
    let kids: Vec<Guid> = (0..4)
        .map(|_| {
            create_shape(
                &mut doc,
                &mut history,
                "RECTANGLE",
                grid,
                [0., 0., 20., 10.],
            )
        })
        .collect();
    let (c1, c2, r1, r2) = (Guid(991, 1), Guid(991, 2), Guid(991, 3), Guid(991, 4));
    seed_fixed_explicit_grid(&mut doc, grid, kids[0], c1, c2, true);
    apply_field(&mut doc, grid, "gridColumnGap", Val::Float(0.));
    apply_field(&mut doc, grid, "gridColumnsSizing", {
        let mut v = explicit_grid_sizing(c1, c2);
        if let Some(Val::Arr(e)) = v.get_mut("entries") {
            for entry in e {
                let fixed = Val::Obj(Obj::from([
                    ("type", Val::Enum(intern("FIXED"))),
                    ("value", Val::Float(50.)),
                ]));
                let size = entry.get_mut("trackSize").unwrap();
                size.set("minSizing", fixed.clone());
                size.set("maxSizing", fixed);
            }
        }
        v
    });
    apply_field(&mut doc, grid, "gridRows", explicit_grid_cols(r1, r2));
    apply_field(&mut doc, grid, "gridRowsSizing", {
        let mut v = explicit_grid_sizing(r1, r2);
        if let Some(Val::Arr(e)) = v.get_mut("entries") {
            for entry in e {
                let fixed = Val::Obj(Obj::from([
                    ("type", Val::Enum(intern("FIXED"))),
                    ("value", Val::Float(40.)),
                ]));
                let size = entry.get_mut("trackSize").unwrap();
                size.set("minSizing", fixed.clone());
                size.set("maxSizing", fixed);
            }
        }
        v
    });
    apply_field(&mut doc, grid, "gridReflowEnabled", Val::Bool(true));
    // Stale anchors: the first child still names the last cell.
    apply_field(&mut doc, kids[0], "gridColumnAnchor", c2.to_val());
    apply_field(&mut doc, kids[0], "gridRowAnchor", r2.to_val());
    apply_auto_layout_to_doc(&mut doc, Some(grid)).unwrap();
    for (i, want) in [(0., 0.), (50., 0.), (0., 40.), (50., 40.)]
        .into_iter()
        .enumerate()
    {
        assert_pair_near(pos_of(&doc, kids[i]), want, "sibling order, row by row");
    }
    // A fifth child would need a third row, and the grid stores two: refused, nothing changes.
    let before = doc.to_bytes().unwrap();
    let err = common::assert_atomic_err(
        &mut doc,
        &mut history,
        &[common::shape_op(
            "RECTANGLE",
            grid,
            None,
            [0., 0., 20., 10.],
            None,
        )],
    );
    assert!(err.to_string().contains("more rows"), "{err}");
    assert_eq!(doc.to_bytes().unwrap(), before);
    // A cell edit has no anchor to write while the grid reflows.
    assert!(figstudio_fig::edit::autolayout::grid_cell_tracks(&doc, kids[0]).is_none());
}

/// Track entries and their fixed sizing for one explicit `GRID` axis, in the order given.
fn fixed_tracks(ids: &[Guid], size: f64) -> (Val, Val) {
    let positions = fractional::n_between(None, None, ids.len());
    let bound = || {
        Val::Obj(Obj::from([
            ("type", Val::Enum(intern("FIXED"))),
            ("value", Val::Float(size)),
        ]))
    };
    let entries: Vec<Val> = ids
        .iter()
        .zip(positions)
        .map(|(id, pos)| {
            Val::Obj(Obj::from([
                ("id", id.to_val()),
                ("position", Val::Str(pos)),
            ]))
        })
        .collect();
    let sizing: Vec<Val> = ids
        .iter()
        .map(|id| {
            Val::Obj(Obj::from([
                ("id", id.to_val()),
                (
                    "trackSize",
                    Val::Obj(Obj::from([("minSizing", bound()), ("maxSizing", bound())])),
                ),
            ]))
        })
        .collect();
    (
        Val::Obj(Obj::from([("entries", Val::Arr(entries))])),
        Val::Obj(Obj::from([("entries", Val::Arr(sizing))])),
    )
}

/// A Move that drops a child on a sibling's cell in a reflowing explicit grid takes that
/// sibling's index, and the solver then places every child by sibling order.
#[test]
fn a_reflowing_explicit_grid_reorders_a_moved_child_to_its_drop_cell() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let grid = create_shape(&mut doc, &mut history, "FRAME", page, [0., 0., 100., 300.]);
    let kids: Vec<Guid> = (0..7)
        .map(|_| {
            create_shape(
                &mut doc,
                &mut history,
                "RECTANGLE",
                grid,
                [0., 0., 20., 10.],
            )
        })
        .collect();
    let columns: Vec<Guid> = (1..=2).map(|i| Guid(991, i)).collect();
    let rows: Vec<Guid> = (3..=9).map(|i| Guid(991, i)).collect();
    let (col_entries, col_sizing) = fixed_tracks(&columns, 50.);
    let (row_entries, row_sizing) = fixed_tracks(&rows, 40.);
    let mut seed = Txn::new("seed reflowing explicit grid");
    seed.modify(
        grid,
        Obj::from([
            ("stackMode", Val::Enum(intern("GRID"))),
            ("stackPrimarySizing", Val::Enum(intern("FIXED"))),
            ("stackCounterSizing", Val::Enum(intern("FIXED"))),
            ("gridReflowEnabled", Val::Bool(true)),
            ("gridColumnGap", Val::Float(5.)),
            ("gridRowGap", Val::Float(5.)),
            ("gridColumns", col_entries),
            ("gridColumnsSizing", col_sizing),
            ("gridRows", row_entries),
            ("gridRowsSizing", row_sizing),
        ]),
        Vec::new(),
    );
    doc.apply_txn(&seed).unwrap();
    apply_auto_layout_to_doc(&mut doc, Some(grid)).unwrap();
    // Seven children fill two columns row by row: index i sits in column i % 2, row i / 2.
    let cell = |i: usize| ((i % 2) as f64 * 55., (i / 2) as f64 * 45.);
    for (i, &kid) in kids.iter().enumerate() {
        assert_pair_near(pos_of(&doc, kid), cell(i), "sibling order, row by row");
    }

    // Dropping the seventh child on the cell of the fourth child takes that child's index 3.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Move {
            target: kids[6],
            x: 55.,
            y: 45.,
            relative: false,
        }],
    );
    let order = [
        kids[0], kids[1], kids[2], kids[6], kids[3], kids[4], kids[5],
    ];
    assert_eq!(
        doc.children(grid).to_vec(),
        order.to_vec(),
        "sibling order after drop"
    );
    for (i, &kid) in order.iter().enumerate() {
        assert_pair_near(pos_of(&doc, kid), cell(i), "solved position after drop");
    }

    // A drop inside the child's own cell keeps its sibling order and snaps back to the cell.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Move {
            target: kids[1],
            x: 56.,
            y: 1.,
            relative: false,
        }],
    );
    assert_eq!(
        doc.children(grid).to_vec(),
        order.to_vec(),
        "own-cell drop keeps order"
    );
    assert_pair_near(
        pos_of(&doc, kids[1]),
        cell(1),
        "own-cell drop snaps to its cell",
    );
}
