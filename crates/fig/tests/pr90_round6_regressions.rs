//! Regression tests for PR #90 round-6 review findings (#6107461767).

use std::path::PathBuf;

use figstudio_fig::edit::{EditOp, History, Txn, execute_edit_ops};
use figstudio_fig::{Document, Guid, Node, Obj, Val, intern};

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

fn create_text(doc: &mut Document, history: &mut History, parent: Guid, chars: &str) -> Guid {
    run_ops(
        doc,
        history,
        &[EditOp::CreateText {
            id: None,
            parent,
            x: 0.0,
            y: 0.0,
            characters: chars.into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 16.0,
            fill_hex: "#000000".into(),
        }],
    )[0]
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

fn assert_atomic_err(
    doc: &mut Document,
    history: &mut History,
    ops: &[EditOp],
    expected_substr: &str,
) {
    let rev_before = doc.revision;
    let undo_before = history.undo_len();
    let pages_before = doc.pages.clone();
    let bytes_before = doc.to_bytes().unwrap();
    let err = execute_edit_ops(doc, history, ops, None, None, false)
        .expect_err("expected edit batch to fail atomically");
    assert!(
        err.to_string().contains(expected_substr),
        "expected error containing {expected_substr:?}, got: {err}"
    );
    assert_eq!(doc.revision, rev_before);
    assert_eq!(history.undo_len(), undo_before);
    assert_eq!(doc.pages, pages_before);
    assert_eq!(doc.to_bytes().unwrap(), bytes_before);
}

/// Comment 4735444165: moving or creating a node under an imported parentless frame must fail
/// atomically so visible subtrees cannot disappear from page navigation, while unrelated edits
/// to existing imported detached records remain allowed.
#[test]
fn hierarchy_rejects_reparenting_under_imported_detached_frame_while_allowing_unrelated_edits() {
    let (mut doc, page, mut history) = open_doc();
    let detached = Guid(900, 1);
    let detached_node = Node::from_data(Val::Obj(Obj::from([
        ("guid", detached.to_val()),
        ("type", Val::Enum(intern("FRAME"))),
        ("name", Val::Str("Detached".into())),
        ("visible", Val::Bool(true)),
        (
            "size",
            Val::Obj(Obj::from([
                ("x", Val::Float(100.0)),
                ("y", Val::Float(100.0)),
            ])),
        ),
    ])))
    .unwrap();
    let mut nodes = doc.nodes.clone();
    nodes.push(detached_node);
    doc.set_nodes(nodes).unwrap();
    assert_eq!(doc.page_of(detached), None);

    let frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 100.0, 80.0],
    );
    let child = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        frame,
        [10.0, 10.0, 20.0, 20.0],
    );

    // Moving an on-page frame under the detached frame must fail atomically.
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::Reparent {
            target: frame,
            new_parent: detached,
            index: None,
        }],
        "does not reach a page",
    );
    assert_eq!(doc.page_of(frame), Some(page));
    assert_eq!(doc.page_of(child), Some(page));

    // Creating a new shape under the detached frame must also fail atomically.
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::CreateShape {
            id: None,
            kind: "RECTANGLE".into(),
            parent: detached,
            name: None,
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
            corner_radius: 0.0,
            fill_hex: Some("#112233".into()),
            count: None,
            star_inner_scale: None,
        }],
        "does not reach a page",
    );

    // Raw parentIndex patch pointing at the detached frame must fail atomically too.
    let raw_reparent: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": frame.to_string(),
        "set": {
            "parentIndex": {
                "guid": { "sessionID": detached.0, "localID": detached.1 },
                "position": "a"
            }
        }
    }))
    .unwrap();
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[raw_reparent],
        "does not reach a page",
    );

    // Unrelated edits (e.g. Rename) to the imported detached frame must still succeed.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Rename {
            target: detached,
            name: "Detached Renamed".into(),
        }],
    );
    assert_eq!(doc.node(detached).unwrap().name, "Detached Renamed");
}

/// Comment 4735444188: TEXT cannot be a structural parent across Reparent, CreateShape,
/// CreateText, InstantiateComponent, or raw parentIndex patches.
#[test]
fn hierarchy_rejects_text_as_structural_parent() {
    let (mut doc, page, mut history) = open_doc();
    let text = create_text(&mut doc, &mut history, page, "Label");
    let frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 80.0, 40.0],
    );
    let child = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        frame,
        [5.0, 5.0, 20.0, 20.0],
    );

    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::Reparent {
            target: frame,
            new_parent: text,
            index: None,
        }],
        "TEXT",
    );
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::CreateShape {
            id: None,
            kind: "RECTANGLE".into(),
            parent: text,
            name: None,
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
            corner_radius: 0.0,
            fill_hex: Some("#112233".into()),
            count: None,
            star_inner_scale: None,
        }],
        "TEXT",
    );
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::CreateText {
            id: None,
            parent: text,
            x: 0.0,
            y: 0.0,
            characters: "Nested".into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 14.0,
            fill_hex: "#000000".into(),
        }],
        "TEXT",
    );
    let raw_under_text: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": frame.to_string(),
        "set": {
            "parentIndex": {
                "guid": { "sessionID": text.0, "localID": text.1 },
                "position": "a"
            }
        }
    }))
    .unwrap();
    assert_atomic_err(&mut doc, &mut history, &[raw_under_text], "TEXT");

    // Changing a FRAME that has children into TEXT must also fail atomically.
    let morph_to_text: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": frame.to_string(),
        "set": { "type": "TEXT" }
    }))
    .unwrap();
    assert_atomic_err(&mut doc, &mut history, &[morph_to_text], "TEXT");

    assert_eq!(doc.node(frame).unwrap().parent, Some(page));
    assert_eq!(doc.node(child).unwrap().parent, Some(frame));
    assert!(doc.children(text).is_empty());
}

/// Comment 4735444193: deleting a parent via `Txn::delete_node` without deleting or reparenting
/// its surviving children must fail atomically instead of leaving orphaned children behind.
#[test]
fn txn_delete_parent_rejects_surviving_children() {
    let (mut doc, page, mut history) = open_doc();
    let frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 100.0, 80.0],
    );
    let child = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        frame,
        [10.0, 10.0, 20.0, 20.0],
    );

    let rev_before = doc.revision;
    let mut bad = Txn::new("delete parent only");
    bad.delete_node(frame);
    let err = doc
        .apply_txn(&bad)
        .expect_err("Txn::delete_node on parent with surviving children must be rejected");
    assert!(
        err.to_string().contains("was deleted"),
        "unexpected error: {err}"
    );
    assert_eq!(doc.revision, rev_before);
    assert!(doc.node(frame).is_some());
    assert_eq!(doc.node(child).unwrap().parent, Some(frame));

    // Reparenting the child away and deleting the parent in the same Txn remains valid.
    let mut reparent_and_delete = Txn::new("reparent child then delete parent");
    reparent_and_delete.set_field(
        child,
        "parentIndex",
        Val::Obj(Obj::from([
            ("guid", page.to_val()),
            ("position", Val::Str("~z".into())),
        ])),
    );
    reparent_and_delete.delete_node(frame);
    doc.apply_txn(&reparent_and_delete).unwrap();
    assert!(doc.node(frame).is_none());
    assert_eq!(doc.node(child).unwrap().parent, Some(page));
}

/// Comment 4735444171: mutually dependent nested WRAP frames that still change allocations on
/// the final pass must be rejected atomically instead of committing inconsistent geometry.
#[test]
fn autolayout_rejects_nonconvergent_nested_wrap_solve() {
    let (mut doc, page, mut history) = open_doc();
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

/// Comment 4735444176: a baseline-aligned solve must not resize a FILL TEXT child in a way that
/// clears `derivedTextData` and breaks the next checked solve; reject atomically when fresh text
/// baseline metrics cannot be computed.
#[test]
fn baseline_aligned_fill_text_resize_rejects_atomically_preserving_metrics() {
    let (mut doc, page, mut history) = open_doc();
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
    assert_atomic_err(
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

/// Comment 4735444197: explicit `FIXED` on `stackPrimarySizing` / `stackCounterSizing` must take
/// precedence over legacy `stackWidth` / `stackHeight` HUG fields.
#[test]
fn autolayout_explicit_fixed_overrides_legacy_hug_fields() {
    let (mut doc, page, mut history) = open_doc();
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
    let (mut doc, page, mut history) = open_doc();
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
    let (mut doc, page, mut history) = open_doc();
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
