//! Regression tests for PR #90 round-5 review findings (#6106845718).

use std::path::PathBuf;

use figstudio_fig::clipboard::{encode_clipboard_html, encode_subset_kiwi, paste_kiwi_into};
use figstudio_fig::edit::{EditOp, History, Txn, execute_edit_ops, execute_paste_html};
use figstudio_fig::{Document, Guid, Obj, Val, intern};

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

fn assert_atomic_err(doc: &mut Document, history: &mut History, ops: &[EditOp]) {
    let rev_before = doc.revision;
    let undo_before = history.undo_len();
    let pages_before = doc.pages.clone();
    let bytes_before = doc.to_bytes().unwrap();
    assert!(
        execute_edit_ops(doc, history, ops, None, None, false).is_err(),
        "expected edit batch to fail atomically: {ops:?}"
    );
    assert_eq!(doc.revision, rev_before);
    assert_eq!(history.undo_len(), undo_before);
    assert_eq!(doc.pages, pages_before);
    assert_eq!(doc.to_bytes().unwrap(), bytes_before);
}

/// Comment 4734942105: raw hierarchy edits must preserve existing CANVAS page kind
/// and require edited ordinary-layer parent links to resolve in the staged tree.
#[test]
fn raw_hierarchy_edits_preserve_canvas_kind_and_parent_reachability() {
    let (mut doc, page1, mut history) = open_doc();
    let page2 = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreatePage {
            id: None,
            name: "Page 2".into(),
        }],
    )[0];
    let frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page1,
        [0.0, 0.0, 100.0, 80.0],
    );
    let child = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        frame,
        [10.0, 10.0, 20.0, 20.0],
    );

    // 1. Converting an existing CANVAS page to FRAME while reparenting it under another page.
    let convert_and_reparent_canvas: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": page2.to_string(),
        "set": {
            "type": "FRAME",
            "parentIndex": {
                "guid": { "sessionID": page1.0, "localID": page1.1 },
                "position": "~z"
            }
        }
    }))
    .unwrap();
    assert_atomic_err(&mut doc, &mut history, &[convert_and_reparent_canvas]);
    assert_eq!(doc.node(page2).unwrap().kind, "CANVAS");
    assert!(doc.pages.contains(&page2));

    // 2. Unsetting parentIndex on an ordinary FRAME detaches it and its subtree from any page.
    let orphan_frame: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": frame.to_string(),
        "unset": ["parentIndex"]
    }))
    .unwrap();
    assert_atomic_err(&mut doc, &mut history, &[orphan_frame]);
    assert_eq!(doc.page_of(child), Some(page1));

    // 3. Pointing an ordinary FRAME's parentIndex at a missing GUID.
    let dangling_frame: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": frame.to_string(),
        "set": {
            "parentIndex": {
                "guid": { "sessionID": 9999, "localID": 9999 },
                "position": "!"
            }
        }
    }))
    .unwrap();
    assert_atomic_err(&mut doc, &mut history, &[dangling_frame]);
    assert_eq!(doc.page_of(child), Some(page1));

    // 4. Unrelated pre-existing imported orphan record must still round-trip non-parent edits.
    let orphan_id = Guid(888, 1);
    let mut nodes = doc.nodes.clone();
    nodes.push(
        figstudio_fig::Node::from_data(Val::Obj(Obj::from([
            ("guid", orphan_id.to_val()),
            ("type", Val::Enum(intern("FRAME"))),
            ("name", Val::Str("Imported Orphan".into())),
        ])))
        .unwrap(),
    );
    doc.set_nodes(nodes).unwrap();
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Rename {
            target: orphan_id,
            name: "Renamed Orphan".into(),
        }],
    );
    assert_eq!(doc.node(orphan_id).unwrap().name, "Renamed Orphan");
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::Reparent {
            target: frame,
            new_parent: orphan_id,
            index: None,
            keep_position: false,
        }],
    );
    assert_eq!(doc.page_of(child), Some(page1));
}

/// Comment 4734942110: resizing a plain frame must reflow child stacks whose sizes changed
/// through constraint propagation in the same transaction.
#[test]
fn resizing_plain_frame_reflows_constrained_child_stack_and_fill_children() {
    let (mut doc, page, mut history) = open_doc();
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
    let (mut doc, page, mut history) = open_doc();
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
    let (mut doc, page, mut history) = open_doc();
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

/// Comment 4734942125: pasting into a TEXT layer (or other non-container) must fail atomically.
#[test]
fn paste_rejects_text_layer_destination() {
    let (mut doc, page, mut history) = open_doc();
    let rect = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [0.0, 0.0, 40.0, 40.0],
    );
    let text = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateText {
            id: None,
            parent: page,
            x: 10.0,
            y: 10.0,
            characters: "Hello".into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 16.0,
            fill_hex: "#111111".into(),
        }],
    )[0];

    let kiwi = encode_subset_kiwi(&doc, &[rect], 1, "test").unwrap();
    let html = encode_clipboard_html(&doc, &[rect], 1, Some("test"), None).unwrap();

    assert!(
        paste_kiwi_into(&doc, &kiwi, text, (0.0, 0.0)).is_err(),
        "paste_kiwi_into must reject TEXT destination"
    );
    let rev_before = doc.revision;
    let nodes_before = doc.nodes.len();
    assert!(
        execute_paste_html(&mut doc, &mut history, &html, text, (0.0, 0.0)).is_err(),
        "execute_paste_html must reject TEXT destination"
    );
    assert_eq!(doc.revision, rev_before);
    assert_eq!(doc.nodes.len(), nodes_before);
    assert!(doc.children(text).is_empty());
}

/// Comment 4734942134: BASELINE alignment uses actual stored text baselines and fails closed
/// when a text sibling lacks stored baselines or the stack is not horizontal.
#[test]
fn baseline_alignment_honors_stored_text_baselines_and_rejects_unsupported_cases() {
    let (mut doc, page, mut history) = open_doc();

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
