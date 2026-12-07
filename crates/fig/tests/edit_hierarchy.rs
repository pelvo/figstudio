//! Integration tests for document/page/parent hierarchy invariants, fractional ordering,
//! deep/subtree deletion order, and non-container paste rejection.

mod common;

use common::{
    assert_atomic_err, assert_atomic_err_contains, create_named_shape, create_shape, create_text,
    fixture, open_doc, run_ops,
};
use figstudio_fig::clipboard::{encode_clipboard_html, encode_subset_kiwi, paste_kiwi_into};
use figstudio_fig::edit::{EditOp, History, Txn, execute_edit_ops, execute_paste_html, fractional};
use figstudio_fig::{Document, Guid, Node, Obj, Val, intern};

#[test]
fn t15_fractional_front_insertions_stay_strictly_ordered_within_printable_alphabet() {
    let mut cur = fractional::between(None, None);
    for step in 0..150 {
        let prev = fractional::between(None, Some(&cur));
        assert!(
            prev.bytes().all(|b| (b'!'..=b'~').contains(&b)),
            "step {step}: {prev:?} left '!'..='~'"
        );
        assert!(
            prev.as_bytes() < cur.as_bytes(),
            "step {step}: {prev:?} is not < {cur:?}"
        );
        cur = prev;
    }
    let before_bang = fractional::between(None, Some("!"));
    assert!(
        before_bang.bytes().all(|b| (b'!'..=b'~').contains(&b)),
        "before '!' produced out-of-alphabet {before_bang:?}"
    );
    // Nothing valid sorts before a key of only '!'s, and nothing between out-of-order keys:
    // the checked form says so instead of returning a key in the wrong place.
    for next in ["!", "!!"] {
        assert_eq!(fractional::try_between(None, Some(next)), None, "{next:?}");
    }
    assert_eq!(fractional::try_between(Some("b"), Some("a")), None);
    // Between valid neighbours the key sorts strictly inside, at the front, back and middle.
    let (a, b) = (
        fractional::between(None, None),
        fractional::between(Some("N"), None),
    );
    for (prev, next) in [
        (None, Some(a.as_str())),
        (Some(a.as_str()), Some(b.as_str())),
        (Some(b.as_str()), None),
    ] {
        let k = fractional::try_between(prev, next).expect("a key fits");
        assert!(prev.is_none_or(|p| p < k.as_str()) && next.is_none_or(|n| k.as_str() < n));
    }
}

#[test]
fn t11_deep_hierarchy_delete_does_not_overflow_stack() {
    let handle = std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let mut doc = Document::open(fixture("structure.fig")).unwrap();
            let mut parent = doc.pages[0];
            let mut alloc = figstudio_fig::edit::GuidAlloc::for_document(&doc);
            let mut setup = Txn::new("deep chain");
            let mut top = None;
            for i in 0..4_000 {
                let id = alloc.next_guid();
                if i == 0 {
                    top = Some(id);
                }
                let mut obj = Obj::new();
                obj.insert("guid", id.to_val());
                obj.insert("type", Val::Enum(intern("FRAME")));
                obj.insert("name", Val::Str("Chain".into()));
                obj.insert("visible", Val::Bool(true));
                obj.insert(
                    "parentIndex",
                    Val::Obj(Obj::from([
                        ("guid", parent.to_val()),
                        ("position", Val::Str("N".into())),
                    ])),
                );
                setup.create_node(id, Val::Obj(obj));
                parent = id;
            }
            doc.apply_txn(&setup).unwrap();
            let mut history = History::new(5);
            execute_edit_ops(
                &mut doc,
                &mut history,
                &[EditOp::DeleteNode {
                    target: top.unwrap(),
                }],
                None,
                None,
                false,
            )
            .unwrap();
        })
        .unwrap();
    handle.join().unwrap();
}

#[test]
fn page_hierarchy_rejects_invalid_document_and_canvas_parenting_atomically() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let root = doc.root.expect("DOCUMENT root");
    let page1 = doc.pages[0];
    let mut history = History::new(20);

    let page2 = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreatePage {
            id: None,
            name: "Page 2".into(),
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
    let rect = create_named_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page1,
        Some("Box"),
        [0.0, 0.0, 40.0, 20.0],
    );

    let patch_canvas_under_canvas: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": page2.to_string(),
        "set": {
            "parentIndex": { "guid": { "sessionID": page1.0, "localID": page1.1 }, "position": "!" }
        }
    }))
    .unwrap();
    let patch_orphan_canvas: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": page2.to_string(),
        "unset": ["parentIndex"]
    }))
    .unwrap();
    let patch_rect_under_root: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": rect.to_string(),
        "set": {
            "parentIndex": { "guid": { "sessionID": root.0, "localID": root.1 }, "position": "~" }
        }
    }))
    .unwrap();
    let patch_root_type: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": root.to_string(),
        "set": { "type": "FRAME" }
    }))
    .unwrap();
    let patch_page_type: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": page2.to_string(),
        "set": { "type": "FRAME" }
    }))
    .unwrap();

    for bad in [
        EditOp::Reparent {
            target: page2,
            new_parent: page1,
            index: None,
        },
        EditOp::Reparent {
            target: page2,
            new_parent: rect,
            index: None,
        },
        EditOp::Reparent {
            target: root,
            new_parent: page1,
            index: None,
        },
        EditOp::Reparent {
            target: rect,
            new_parent: root,
            index: None,
        },
        EditOp::CreateShape {
            id: None,
            kind: "RECTANGLE".into(),
            parent: root,
            name: None,
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        },
        EditOp::CreateShape {
            id: None,
            kind: "CANVAS".into(),
            parent: root,
            name: None,
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        },
        EditOp::CreateText {
            id: None,
            parent: root,
            x: 0.0,
            y: 0.0,
            characters: "nope".into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 12.0,
            fill_hex: "#000000".into(),
        },
        patch_canvas_under_canvas,
        patch_orphan_canvas,
        patch_rect_under_root,
        patch_root_type,
        patch_page_type,
    ] {
        assert_atomic_err(&mut doc, &mut history, &[bad]);
    }

    // Reordering a CANVAS directly under DOCUMENT must still succeed and undo cleanly.
    let pages_before = doc.pages.clone();
    assert_eq!(pages_before, vec![page1, page2]);
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::Reparent {
            target: page1,
            new_parent: root,
            index: None,
        }],
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(doc.pages, vec![page2, page1]);
    history.undo(&mut doc).unwrap().expect("undo page reorder");
    assert_eq!(doc.pages, pages_before);
}

/// Comment 4734942105: raw hierarchy edits must preserve existing CANVAS page kind
/// and require edited ordinary-layer parent links to resolve in the staged tree.
#[test]
fn raw_hierarchy_edits_preserve_canvas_kind_and_parent_reachability() {
    let (mut doc, page1, mut history) = open_doc("structure.fig");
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
        }],
    );
    assert_eq!(doc.page_of(child), Some(page1));
}

/// Comment 4734942125: pasting into a TEXT layer (or other non-container) must fail atomically.
#[test]
fn paste_rejects_text_layer_destination() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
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

/// Comment 4735444165: moving or creating a node under an imported parentless frame must fail
/// atomically so visible subtrees cannot disappear from page navigation, while unrelated edits
/// to existing imported detached records remain allowed.
#[test]
fn hierarchy_rejects_reparenting_under_imported_detached_frame_while_allowing_unrelated_edits() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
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
    assert_atomic_err_contains(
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
    assert_atomic_err_contains(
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
    assert_atomic_err_contains(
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
    let (mut doc, page, mut history) = open_doc("structure.fig");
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

    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::Reparent {
            target: frame,
            new_parent: text,
            index: None,
        }],
        "TEXT",
    );
    assert_atomic_err_contains(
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
    assert_atomic_err_contains(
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
    assert_atomic_err_contains(&mut doc, &mut history, &[raw_under_text], "TEXT");

    // Changing a FRAME that has children into TEXT must also fail atomically.
    let morph_to_text: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": frame.to_string(),
        "set": { "type": "TEXT" }
    }))
    .unwrap();
    assert_atomic_err_contains(&mut doc, &mut history, &[morph_to_text], "TEXT");

    assert_eq!(doc.node(frame).unwrap().parent, Some(page));
    assert_eq!(doc.node(child).unwrap().parent, Some(frame));
    assert!(doc.children(text).is_empty());
}

/// Comment 4735444193: deleting a parent via `Txn::delete_node` without deleting or reparenting
/// its surviving children must fail atomically instead of leaving orphaned children behind.
#[test]
fn txn_delete_parent_rejects_surviving_children() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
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

/// Comment 4749259884: reparenting or creating a layer beneath a non-rendering ancestor (such as an
/// imported frame already under `TEXT`, or directly / indirectly under `INSTANCE`) must fail
/// atomically, while unrelated edits to pre-existing imported nodes remain allowed.
#[test]
fn hierarchy_rejects_non_rendering_ancestors_while_keeping_imported_nodes_editable() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let text = create_text(&mut doc, &mut history, page, "Header");
    let master = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 60.0, 100.0, 40.0],
    );
    let _child = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        master,
        [4.0, 4.0, 20.0, 20.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateComponent { frame: master }],
    );
    let inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: master,
            parent: page,
            x: 140.0,
            y: 60.0,
        }],
    )[0];

    // Seed imported frames already beneath `TEXT` and `INSTANCE` (as malformed imported files can).
    let under_text = Guid(910, 1);
    let under_inst = Guid(910, 2);
    let mut nodes = doc.nodes.clone();
    for (id, parent, name) in [
        (under_text, text, "ImportedUnderText"),
        (under_inst, inst, "ImportedUnderInst"),
    ] {
        nodes.push(
            Node::from_data(Val::Obj(Obj::from([
                ("guid", id.to_val()),
                ("type", Val::Enum(intern("FRAME"))),
                ("name", Val::Str(name.into())),
                ("visible", Val::Bool(true)),
                (
                    "size",
                    Val::Obj(Obj::from([
                        ("x", Val::Float(50.0)),
                        ("y", Val::Float(50.0)),
                    ])),
                ),
                (
                    "parentIndex",
                    Val::Obj(Obj::from([
                        ("guid", parent.to_val()),
                        ("position", Val::Str("!".into())),
                    ])),
                ),
            ])))
            .unwrap(),
        );
    }
    doc.set_nodes(nodes).unwrap();

    let layer = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [10.0, 140.0, 30.0, 30.0],
    );

    // 1. Reparenting under an imported frame beneath TEXT must fail atomically.
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::Reparent {
            target: layer,
            new_parent: under_text,
            index: None,
        }],
        "TEXT",
    );

    // 2. Creating a shape under an imported frame beneath TEXT must fail atomically.
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::CreateShape {
            id: None,
            kind: "RECTANGLE".into(),
            parent: under_text,
            name: None,
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
            corner_radius: 0.0,
            fill_hex: Some("#112233".into()),
            count: None,
            star_inner_scale: None,
        }],
        "TEXT",
    );

    // 3. Direct reparenting and creation under INSTANCE must fail atomically.
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::Reparent {
            target: layer,
            new_parent: inst,
            index: None,
        }],
        "INSTANCE",
    );
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::CreateShape {
            id: None,
            kind: "RECTANGLE".into(),
            parent: inst,
            name: None,
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
            corner_radius: 0.0,
            fill_hex: Some("#112233".into()),
            count: None,
            star_inner_scale: None,
        }],
        "INSTANCE",
    );

    // 4. Indirect reparenting under an imported frame beneath INSTANCE must fail atomically.
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::Reparent {
            target: layer,
            new_parent: under_inst,
            index: None,
        }],
        "INSTANCE",
    );

    // 5. Unrelated edits on pre-existing imported nodes stay allowed, and rescuing them onto a
    // valid page succeeds.
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::Rename {
                target: under_text,
                name: "StillEditable".into(),
            },
            EditOp::Rename {
                target: under_inst,
                name: "StillEditable2".into(),
            },
            EditOp::Reparent {
                target: under_text,
                new_parent: page,
                index: None,
            },
        ],
    );
    assert_eq!(doc.node(under_text).unwrap().name, "StillEditable");
    assert_eq!(doc.node(under_text).unwrap().parent, Some(page));
    assert_eq!(doc.node(under_inst).unwrap().name, "StillEditable2");
}

/// F3: deleting a subtree with non-contiguous node indices in `doc.nodes` must restore the exact
/// original node list order on Undo and remove all descendants again on Redo.
#[test]
fn subtree_delete_batch_preserves_exact_node_order_on_undo_and_redo() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    let parent = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 200.0],
    );
    let keep_a = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [220.0, 0.0, 20.0, 20.0],
    );
    let child_1 = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        parent,
        [0.0, 0.0, 50.0, 50.0],
    );
    let keep_b = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [260.0, 0.0, 20.0, 20.0],
    );
    let grandchild = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        child_1,
        [0.0, 0.0, 10.0, 10.0],
    );
    let child_2 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        parent,
        [60.0, 0.0, 50.0, 50.0],
    );

    let before_order: Vec<Guid> = doc.nodes.iter().map(|n| n.id).collect();
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode { target: parent }],
    );
    for gone in [parent, child_1, grandchild, child_2] {
        assert!(doc.node(gone).is_none());
    }
    assert!(doc.node(keep_a).is_some());
    assert!(doc.node(keep_b).is_some());

    history.undo(&mut doc).unwrap();
    let after_undo: Vec<Guid> = doc.nodes.iter().map(|n| n.id).collect();
    assert_eq!(after_undo, before_order);

    history.redo(&mut doc).unwrap();
    for gone in [parent, child_1, grandchild, child_2] {
        assert!(doc.node(gone).is_none());
    }
}
