//! Integration tests for document/page/parent hierarchy invariants, deep/subtree deletion order,
//! indexed DOCUMENT root enforcement, and non-container paste rejection.

mod common;

use common::{
    assert_atomic_err, assert_atomic_err_contains, create_named_shape, create_shape, create_text,
    fixture, node_val, open_doc, run_ops, shape_op, text_op,
};
use figstudio_fig::clipboard::{encode_clipboard_html, encode_subset_kiwi, paste_kiwi_into};
use figstudio_fig::edit::{EditOp, GuidAlloc, History, Txn, execute_paste_html};
use figstudio_fig::{Document, Guid, Node, Obj, Val};

#[test]
fn deep_hierarchy_delete_does_not_overflow_stack() {
    let handle = std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let mut doc = Document::open(fixture("structure.fig")).unwrap();
            let mut parent = doc.pages[0];
            let mut alloc = GuidAlloc::for_document(&doc);
            let mut setup = Txn::new("deep chain");
            let mut top = None;
            for i in 0..4_000 {
                let id = alloc.next_guid();
                if i == 0 {
                    top = Some(id);
                }
                setup.create_node(id, node_val(id, "FRAME", "Chain", Some((parent, "N")), &[]));
                parent = id;
            }
            doc.apply_txn(&setup).unwrap();
            let mut history = History::new(5);
            run_ops(
                &mut doc,
                &mut history,
                &[EditOp::DeleteNode {
                    target: top.unwrap(),
                }],
            );
            assert!(doc.node(top.unwrap()).is_none());
        })
        .unwrap();
    handle.join().unwrap();
}

#[test]
fn created_page_has_figma_default_background() {
    // Figma shows a transparent canvas unless all three background fields are stored.
    let (mut doc, _page, mut history) = open_doc("structure.fig");
    let page = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreatePage {
            id: None,
            name: "Page 2".into(),
        }],
    )[0];
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let data = &reopened.node(page).unwrap().data;
    assert_eq!(data.num("backgroundOpacity"), Some(1.0));
    assert_eq!(data.flag("backgroundEnabled"), Some(true));
    let bg = data.get("backgroundColor");
    let ch = |c: &str| bg.and_then(|v| v.num(c));
    for (c, want) in [
        ("r", 245.0 / 255.0),
        ("g", 245.0 / 255.0),
        ("b", 245.0 / 255.0),
        ("a", 1.0),
    ] {
        assert!(
            ch(c).is_some_and(|v| (v - want).abs() < 1e-6),
            "backgroundColor.{c} = {:?}",
            ch(c)
        );
    }
}

#[test]
fn page_hierarchy_rejects_invalid_document_and_canvas_parenting_atomically() {
    let (mut doc, page1, mut history) = open_doc("structure.fig");
    let root = doc.root.expect("DOCUMENT root");

    let page2 = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreatePage {
            id: None,
            name: "Page 2".into(),
        }],
    )[0];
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
            keep_position: false,
            target: page2,
            new_parent: page1,
            index: None,
        },
        EditOp::Reparent {
            keep_position: false,
            target: page2,
            new_parent: rect,
            index: None,
        },
        EditOp::Reparent {
            keep_position: false,
            target: root,
            new_parent: page1,
            index: None,
        },
        EditOp::Reparent {
            keep_position: false,
            target: rect,
            new_parent: root,
            index: None,
        },
        shape_op("RECTANGLE", root, None, [0.0, 0.0, 20.0, 20.0], None),
        shape_op("CANVAS", root, None, [0.0, 0.0, 20.0, 20.0], None),
        text_op(root, 0.0, 0.0, "nope"),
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
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Reparent {
            keep_position: false,
            target: page1,
            new_parent: root,
            index: None,
        }],
    );
    assert_eq!(doc.pages, vec![page2, page1]);
    history.undo(&mut doc).unwrap().expect("undo page reorder");
    assert_eq!(doc.pages, pages_before);
}

/// Raw hierarchy edits must preserve existing CANVAS page kind and require edited ordinary-layer
/// parent links to resolve to an indexed page, while leaving pre-existing imported orphans editable.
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

    // 4. Pre-existing imported orphan record stays editable via unrelated ops (Rename), while
    //    reparenting, creating, or raw-reparenting layers beneath it fails atomically.
    let orphan_id = Guid(888, 1);
    let mut nodes = doc.nodes.clone();
    nodes
        .push(Node::from_data(node_val(orphan_id, "FRAME", "Imported Orphan", None, &[])).unwrap());
    doc.set_nodes(nodes).unwrap();
    assert_eq!(doc.page_of(orphan_id), None);

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Rename {
            target: orphan_id,
            name: "Renamed Orphan".into(),
        }],
    );
    assert_eq!(doc.node(orphan_id).unwrap().name, "Renamed Orphan");

    let raw_under_orphan: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": frame.to_string(),
        "set": {
            "parentIndex": {
                "guid": { "sessionID": orphan_id.0, "localID": orphan_id.1 },
                "position": "a"
            }
        }
    }))
    .unwrap();
    for bad in [
        EditOp::Reparent {
            keep_position: false,
            target: frame,
            new_parent: orphan_id,
            index: None,
        },
        shape_op(
            "RECTANGLE",
            orphan_id,
            None,
            [0.0, 0.0, 20.0, 20.0],
            Some("#112233"),
        ),
        raw_under_orphan,
    ] {
        assert_atomic_err_contains(&mut doc, &mut history, &[bad], "does not reach a page");
    }
    assert_eq!(doc.page_of(frame), Some(page1));
    assert_eq!(doc.page_of(child), Some(page1));
}

/// Pasting into a TEXT layer (or other non-container) must fail atomically.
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
        &[text_op(page, 10.0, 10.0, "Hello")],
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

/// Reparenting, creating, or morphing a node to become a structural child of a non-rendering
/// ancestor (directly or indirectly under `TEXT` or `INSTANCE`) must fail atomically, while
/// unrelated edits and rescuing pre-existing imported nodes onto a page remain allowed.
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
    let _master_child = create_shape(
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
    let size_50 = Val::Obj(Obj::from([
        ("x", Val::Float(50.0)),
        ("y", Val::Float(50.0)),
    ]));
    let mut nodes = doc.nodes.clone();
    for (id, parent, name) in [
        (under_text, text, "ImportedUnderText"),
        (under_inst, inst, "ImportedUnderInst"),
    ] {
        nodes.push(
            Node::from_data(node_val(
                id,
                "FRAME",
                name,
                Some((parent, "!")),
                &[("size", size_50.clone())],
            ))
            .unwrap(),
        );
    }
    doc.set_nodes(nodes).unwrap();

    let frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [10.0, 140.0, 80.0, 40.0],
    );
    let child = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        frame,
        [5.0, 5.0, 20.0, 20.0],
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
    let morph_to_text: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": frame.to_string(),
        "set": { "type": "TEXT" }
    }))
    .unwrap();

    // 1. Direct & indirect TEXT structural parenting and morphing a non-empty FRAME to TEXT fail.
    for bad in [
        EditOp::Reparent {
            keep_position: false,
            target: frame,
            new_parent: text,
            index: None,
        },
        shape_op(
            "RECTANGLE",
            text,
            None,
            [0.0, 0.0, 20.0, 20.0],
            Some("#112233"),
        ),
        text_op(text, 0.0, 0.0, "Nested"),
        raw_under_text,
        morph_to_text,
        EditOp::Reparent {
            keep_position: false,
            target: frame,
            new_parent: under_text,
            index: None,
        },
        shape_op(
            "RECTANGLE",
            under_text,
            None,
            [0.0, 0.0, 10.0, 10.0],
            Some("#112233"),
        ),
    ] {
        assert_atomic_err_contains(&mut doc, &mut history, &[bad], "TEXT");
    }

    // 2. Direct & indirect INSTANCE structural parenting fail atomically.
    for bad in [
        EditOp::Reparent {
            keep_position: false,
            target: frame,
            new_parent: inst,
            index: None,
        },
        shape_op(
            "RECTANGLE",
            inst,
            None,
            [0.0, 0.0, 10.0, 10.0],
            Some("#112233"),
        ),
        EditOp::Reparent {
            keep_position: false,
            target: frame,
            new_parent: under_inst,
            index: None,
        },
    ] {
        assert_atomic_err_contains(&mut doc, &mut history, &[bad], "INSTANCE");
    }

    assert_eq!(doc.node(frame).unwrap().parent, Some(page));
    assert_eq!(doc.node(child).unwrap().parent, Some(frame));

    // 3. Unrelated edits on pre-existing imported nodes stay allowed, and rescuing them onto a
    //    valid page succeeds.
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
                keep_position: false,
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

/// Deleting a subtree with non-contiguous node indices in `doc.nodes` must restore the exact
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

/// Hierarchy validation must bind edits to the parentless indexed `DOCUMENT` root, rejecting
/// edits under a malformed second `DOCUMENT` or under an indexed `DOCUMENT` that has a parent.
#[test]
fn hierarchy_enforces_parentless_indexed_document_root() {
    // Part A: malformed file containing a second parentless DOCUMENT (`doc2`) with its own page.
    let (mut doc, page1, mut history) = open_doc("structure.fig");
    let doc1 = doc.root.expect("indexed DOCUMENT root");
    let layer = doc.children(page1)[0];

    let doc2 = Guid(950, 1);
    let page2 = Guid(950, 2);
    let stray_frame = Guid(950, 3);
    let mut nodes = doc.nodes.clone();
    for (id, kind, name, parent) in [
        (doc2, "DOCUMENT", "Stray Document", None),
        (page2, "CANVAS", "Stray Page", Some((doc2, "!"))),
        (stray_frame, "FRAME", "Stray Frame", Some((page2, "!"))),
    ] {
        nodes.push(Node::from_data(node_val(id, kind, name, parent, &[])).unwrap());
    }
    doc.set_nodes(nodes).expect("seed second DOCUMENT");
    assert_eq!(doc.root, Some(doc1));
    assert_eq!(doc.pages, vec![page1]);
    assert_eq!(doc.page_of(layer), Some(page1));

    let before_msg = doc.encode_message().expect("baseline encode_message");
    let before_rev = doc.revision;

    // 1. Moving/creating layers or moving pages onto stray `doc2` must fail atomically.
    for bad in [
        EditOp::Reparent {
            keep_position: false,
            target: layer,
            new_parent: page2,
            index: None,
        },
        EditOp::Reparent {
            keep_position: false,
            target: layer,
            new_parent: stray_frame,
            index: None,
        },
        shape_op(
            "RECTANGLE",
            page2,
            Some("Off Root Rect"),
            [0.0, 0.0, 40.0, 20.0],
            Some("#336699"),
        ),
        EditOp::Reparent {
            keep_position: false,
            target: page1,
            new_parent: doc2,
            index: None,
        },
        EditOp::Reparent {
            keep_position: false,
            target: page2,
            new_parent: doc2,
            index: None,
        },
    ] {
        assert_atomic_err_contains(&mut doc, &mut history, &[bad], "indexed DOCUMENT root");
    }
    assert_eq!(doc.node(layer).unwrap().parent, Some(page1));
    assert_eq!(doc.page_of(layer), Some(page1));

    // 2. Creating a CANVAS directly under `doc2` via `Txn` must fail atomically.
    let stray_canvas = Guid(950, 4);
    let mut create_canvas_txn = Txn::new("Create stray canvas");
    create_canvas_txn.create_node(
        stray_canvas,
        node_val(
            stray_canvas,
            "CANVAS",
            "New Stray Page",
            Some((doc2, "~")),
            &[],
        ),
    );
    let err = doc
        .apply_txn(&create_canvas_txn)
        .expect_err("creating a CANVAS under a non-indexed DOCUMENT must fail");
    assert!(
        err.to_string().contains("indexed DOCUMENT root"),
        "unexpected error: {err}"
    );
    assert!(doc.node(stray_canvas).is_none());
    assert_eq!(doc.revision, before_rev);
    assert_eq!(doc.encode_message().unwrap(), before_msg);

    // 3. Edits, reparenting, page creation, and undo under indexed `doc1` still succeed.
    let created = run_ops(
        &mut doc,
        &mut history,
        &[
            shape_op(
                "FRAME",
                page1,
                Some("Container"),
                [10.0, 10.0, 120.0, 80.0],
                Some("#ffffff"),
            ),
            EditOp::CreatePage {
                id: None,
                name: "Indexed Page 2".into(),
            },
        ],
    );
    let (container, indexed_page2) = (created[0], created[1]);
    assert_eq!(doc.pages, vec![page1, indexed_page2]);

    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::Reparent {
                keep_position: false,
                target: layer,
                new_parent: container,
                index: None,
            },
            EditOp::Rename {
                target: layer,
                name: "Moved Layer".into(),
            },
        ],
    );
    assert_eq!(doc.node(layer).unwrap().parent, Some(container));
    assert_eq!(doc.node(layer).unwrap().name, "Moved Layer");
    assert_eq!(doc.page_of(layer), Some(page1));

    while history.undo(&mut doc).unwrap().is_some() {}
    assert_eq!(doc.encode_message().unwrap(), before_msg);

    // Part B: malformed file where the first (indexed) DOCUMENT itself has a parent.
    let (mut pdoc, p_page1, mut phistory) = open_doc("structure.fig");
    let p_doc1 = pdoc.root.expect("indexed DOCUMENT root");
    let p_layer = pdoc.children(p_page1)[0];

    let wrapper = Guid(951, 1);
    let mut pnodes = pdoc.nodes.clone();
    pnodes.push(Node::from_data(node_val(wrapper, "FRAME", "Wrapper", None, &[])).unwrap());
    let doc1_node = pnodes
        .iter_mut()
        .find(|n| n.id == p_doc1)
        .expect("indexed DOCUMENT node");
    doc1_node.data.set(
        "parentIndex",
        Val::Obj(Obj::from([
            ("guid", wrapper.to_val()),
            ("position", Val::Str("!".into())),
        ])),
    );
    *doc1_node = Node::from_data(doc1_node.data.clone()).expect("rebuild parented DOCUMENT");
    pdoc.set_nodes(pnodes).expect("seed parented DOCUMENT");
    assert_eq!(pdoc.root, Some(p_doc1));
    assert_eq!(pdoc.node(p_doc1).unwrap().parent, Some(wrapper));

    // All three CANVAS/layer mutations under the parented indexed DOCUMENT must fail atomically.
    for bad in [
        EditOp::CreatePage {
            id: None,
            name: "Page Under Parented Doc".into(),
        },
        EditOp::Reparent {
            keep_position: false,
            target: p_page1,
            new_parent: p_doc1,
            index: None,
        },
        EditOp::Reparent {
            keep_position: false,
            target: p_layer,
            new_parent: p_page1,
            index: None,
        },
    ] {
        assert_atomic_err_contains(&mut pdoc, &mut phistory, &[bad], "indexed DOCUMENT root");
    }
}
