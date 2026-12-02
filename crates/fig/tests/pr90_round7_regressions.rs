//! Regression tests for PR #90 round-7 review findings (#6125112783) and reopened component blockers.

use std::path::PathBuf;

use figstudio_fig::edit::autolayout::apply_auto_layout_to_doc;
use figstudio_fig::edit::{EditOp, History, Txn, execute_edit_ops};
use figstudio_fig::resolve::{InstancePath, resolve_instance, resolve_path, symbol_id};
use figstudio_fig::{Document, Guid, Node, Obj, Val, intern};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn open_doc(name: &str) -> (Document, Guid, History) {
    let doc = Document::open(fixture(name)).unwrap();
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

fn size_of(doc: &Document, id: Guid) -> (f64, f64) {
    let data = &doc.node(id).unwrap().data;
    (
        f64::from(data.path(&["size", "x"]).and_then(Val::as_f32).unwrap()),
        f64::from(data.path(&["size", "y"]).and_then(Val::as_f32).unwrap()),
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
    let bytes_before = doc.to_bytes().unwrap();
    let err = execute_edit_ops(doc, history, ops, None, None, false)
        .expect_err("expected edit batch to fail atomically");
    assert!(
        err.to_string().contains(expected_substr),
        "expected error containing {expected_substr:?}, got: {err}"
    );
    assert_eq!(doc.revision, rev_before);
    assert_eq!(history.undo_len(), undo_before);
    assert_eq!(doc.to_bytes().unwrap(), bytes_before);
}

/// Comment 4735831958: deleting a component master (directly, via an enclosing frame, or via raw
/// `Txn::delete_node`) while a surviving instance still resolves to it must fail atomically.
#[test]
fn deleting_component_master_with_surviving_instance_rejects_atomically() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let holder = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 200.0, 120.0],
    );
    let master = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        holder,
        [10.0, 10.0, 100.0, 40.0],
    );
    let _label = create_text(&mut doc, &mut history, master, "Button");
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
            x: 240.0,
            y: 0.0,
        }],
    )[0];
    assert_eq!(resolve_instance(&doc, inst).unwrap().nodes.len(), 1);

    // 1. Deleting the master directly must fail atomically.
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode { target: master }],
        "INSTANCE",
    );
    assert_eq!(resolve_instance(&doc, inst).unwrap().nodes.len(), 1);

    // 2. Deleting an ancestor frame containing the master must also fail atomically.
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode { target: holder }],
        "INSTANCE",
    );
    assert!(doc.node(holder).is_some());
    assert!(doc.node(master).is_some());

    // 3. Direct Txn::delete_node on the master (and its child) must fail atomically too.
    let mut raw_del = Txn::new("raw delete master");
    for &cid in doc.children(master) {
        raw_del.delete_node(cid);
    }
    raw_del.delete_node(master);
    assert!(doc.apply_txn(&raw_del).is_err());
    assert!(doc.node(master).is_some());

    // 4. Detaching the instance first (or deleting both in the same subtree) lets deletion succeed.
    let detached = run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::DetachInstance { instance: inst },
            EditOp::DeleteNode { target: holder },
        ],
    )[0];
    assert!(doc.node(holder).is_none());
    assert!(doc.node(master).is_none());
    assert_eq!(doc.node(detached).unwrap().kind, "FRAME");
    assert_eq!(doc.children(detached).len(), 1);
}

/// Comment 4735831958 (sibling case): deleting a container that holds BOTH the master and its
/// only instance deletes them together atomically and succeeds.
#[test]
fn deleting_ancestor_containing_both_master_and_instance_succeeds() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let group_frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 300.0, 120.0],
    );
    let master = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        group_frame,
        [0.0, 0.0, 80.0, 40.0],
    );
    let _label = create_text(&mut doc, &mut history, master, "Chip");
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
            parent: group_frame,
            x: 100.0,
            y: 0.0,
        }],
    )[0];

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode {
            target: group_frame,
        }],
    );
    assert!(doc.node(group_frame).is_none());
    assert!(doc.node(master).is_none());
    assert!(doc.node(inst).is_none());
}

/// Comment 4735831968: duplicating an instance of a local component created without an asset
/// `key` must keep the duplicate linked to the existing master rather than importing a second copy.
#[test]
fn duplicate_instance_of_unkeyed_local_master_stays_linked_to_original_master() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let master = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 120.0, 44.0],
    );
    let label = create_text(&mut doc, &mut history, master, "Initial");
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateComponent { frame: master }],
    );
    assert!(
        doc.node(master).unwrap().data.text("key").is_none(),
        "local CreateComponent master has no asset key"
    );
    let symbols_before = doc.nodes.iter().filter(|n| n.kind == "SYMBOL").count();
    let internal_before = doc.internal_pages.len();

    let inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: master,
            parent: page,
            x: 160.0,
            y: 0.0,
        }],
    )[0];
    let dup = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DuplicateNode {
            target: inst,
            dx: 20.0,
            dy: 10.0,
        }],
    )[0];

    assert_eq!(
        symbol_id(&doc.node(dup).unwrap().data),
        Some(master),
        "duplicated instance must stay linked to the original local master"
    );
    assert_eq!(
        doc.nodes.iter().filter(|n| n.kind == "SYMBOL").count(),
        symbols_before,
        "duplicating an instance must not import a duplicate SYMBOL master"
    );
    assert_eq!(doc.internal_pages.len(), internal_before);

    // Editing the original master must propagate to both the original and duplicated instance.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetText {
            target: label,
            characters: "Updated".into(),
        }],
    );
    let label_key = doc.node(label).unwrap().override_key();
    for id in [inst, dup] {
        let resolved =
            resolve_path(&doc, &InstancePath::new(vec![id, label_key]).unwrap()).unwrap();
        assert_eq!(
            resolved
                .data
                .path(&["textData", "characters"])
                .and_then(Val::as_str),
            Some("Updated")
        );
    }

    // Duplicating a container that owns BOTH a local master and an instance of it must wire the
    // duplicated instance to the duplicated master (preserving internal subtree links).
    let bundle = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 200.0, 300.0, 100.0],
    );
    let inner_master = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        bundle,
        [0.0, 0.0, 80.0, 40.0],
    );
    let inner_label = create_text(&mut doc, &mut history, inner_master, "Base");
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateComponent {
            frame: inner_master,
        }],
    );
    let inner_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: inner_master,
            parent: bundle,
            x: 100.0,
            y: 0.0,
        }],
    )[0];
    let inner_key = doc.node(inner_label).unwrap().override_key();
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetInstanceOverride {
            instance: inner_inst,
            override_path: vec![inner_key],
            characters: Some("Overridden".into()),
            visible: None,
            fill_hex: None,
            opacity: None,
        }],
    );

    let dup_bundle = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DuplicateNode {
            target: bundle,
            dx: 0.0,
            dy: 120.0,
        }],
    )[0];
    let dup_kids = doc.children(dup_bundle);
    let dup_master = dup_kids
        .iter()
        .copied()
        .find(|&id| doc.node(id).unwrap().kind == "SYMBOL")
        .unwrap();
    let dup_inst = dup_kids
        .iter()
        .copied()
        .find(|&id| doc.node(id).unwrap().kind == "INSTANCE")
        .unwrap();
    assert_ne!(dup_master, inner_master);
    assert_eq!(
        symbol_id(&doc.node(dup_inst).unwrap().data),
        Some(dup_master)
    );
    let dup_label_key = doc
        .node(doc.children(dup_master)[0])
        .unwrap()
        .override_key();
    let resolved = resolve_path(
        &doc,
        &InstancePath::new(vec![dup_inst, dup_label_key]).unwrap(),
    )
    .unwrap();
    assert_eq!(
        resolved
            .data
            .path(&["textData", "characters"])
            .and_then(Val::as_str),
        Some("Overridden")
    );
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
    assert_atomic_err(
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
    assert_atomic_err(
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
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::Reparent {
            target: layer,
            new_parent: inst,
            index: None,
        }],
        "INSTANCE",
    );
    assert_atomic_err(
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
    assert_atomic_err(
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
