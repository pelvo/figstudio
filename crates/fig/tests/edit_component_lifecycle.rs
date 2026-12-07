//! Integration tests for component master deletion guards, scoped subtree duplication,
//! inherited property definitions, and instance-swap validation.

mod common;

use common::{
    assert_atomic_err_contains as assert_atomic_err, create_shape, create_text, open_doc,
    resolved_texts, run_ops, swap_prop_assignment, swap_prop_def, swap_prop_ref,
};
use figstudio_fig::edit::instances::ComponentPropVal;
use figstudio_fig::edit::{EditOp, Txn};
use figstudio_fig::resolve::{InstancePath, resolve_instance, resolve_path, symbol_id};
use figstudio_fig::{Guid, Obj, Val, intern};

fn swap_param_consumption(def_id: Guid) -> Val {
    Val::Obj(Obj::from([(
        "entries",
        Val::Arr(vec![Val::Obj(Obj::from([
            ("variableField", Val::Enum(intern("OVERRIDDEN_SYMBOL_ID"))),
            (
                "variableData",
                Val::Obj(Obj::from([
                    ("dataType", Val::Enum(intern("PROP_REF"))),
                    (
                        "value",
                        Val::Obj(Obj::from([(
                            "propRefValue",
                            Val::Obj(Obj::from([("defId", def_id.to_val())])),
                        )])),
                    ),
                ])),
            ),
        ]))]),
    )]))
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

/// Claim (A): deleting a component master referenced via `componentPropAssignments` nested inside
/// an outer instance's `symbolOverrides` or `derivedSymbolData` must fail atomically.
#[test]
fn deleting_swap_target_referenced_via_nested_override_prop_assignment_rejects_atomically() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    let fallback_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 40.0, 40.0],
    );
    let _fallback_txt = create_text(&mut doc, &mut history, fallback_sym, "FallbackIcon");
    let target_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [60.0, 0.0, 40.0, 40.0],
    );
    let _target_txt = create_text(&mut doc, &mut history, target_sym, "TargetIcon");
    let derived_target_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [120.0, 0.0, 40.0, 40.0],
    );
    let _derived_txt = create_text(&mut doc, &mut history, derived_target_sym, "DerivedIcon");
    let inner_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 80.0, 80.0, 80.0],
    );
    let outer_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 180.0, 120.0, 120.0],
    );

    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::CreateComponent {
                frame: fallback_sym,
            },
            EditOp::CreateComponent { frame: target_sym },
            EditOp::CreateComponent {
                frame: derived_target_sym,
            },
            EditOp::CreateComponent { frame: inner_sym },
            EditOp::CreateComponent { frame: outer_sym },
        ],
    );

    let slot_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: fallback_sym,
            parent: inner_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];

    let mid_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: inner_sym,
            parent: outer_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];

    let prop_id = Guid(950, 1);
    let mut bind_txn = Txn::new("bind inner swap prop");
    bind_txn.set_field(
        inner_sym,
        "componentPropDefs",
        Val::Arr(vec![swap_prop_def(prop_id, "Icon", fallback_sym)]),
    );
    bind_txn.set_field(slot_inst, "componentPropRefs", swap_prop_ref(prop_id));
    doc.apply_txn(&bind_txn).unwrap();

    // Outer instance 1: passes `componentPropAssignments` for `mid_inst` via `symbolOverrides`.
    let outer_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: outer_sym,
            parent: page,
            x: 200.0,
            y: 0.0,
        }],
    )[0];
    let mid_key = doc.node(mid_inst).unwrap().override_key();
    let mut ov_txn = Txn::new("override nested instance prop assignment");
    ov_txn.set_field(
        outer_inst,
        "symbolData",
        Val::Obj(Obj::from([
            ("symbolID", outer_sym.to_val()),
            (
                "symbolOverrides",
                Val::Arr(vec![Val::Obj(Obj::from([
                    (
                        "guidPath",
                        Val::Obj(Obj::from([("guids", Val::Arr(vec![mid_key.to_val()]))])),
                    ),
                    (
                        "componentPropAssignments",
                        Val::Arr(vec![swap_prop_assignment(prop_id, target_sym)]),
                    ),
                ]))]),
            ),
        ])),
    );
    doc.apply_txn(&ov_txn).unwrap();

    // Outer instance 2: passes `componentPropAssignments` for `mid_inst` via `derivedSymbolData`.
    let derived_outer_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: outer_sym,
            parent: page,
            x: 340.0,
            y: 0.0,
        }],
    )[0];
    let mut derived_txn = Txn::new("derived nested instance prop assignment");
    derived_txn.set_field(
        derived_outer_inst,
        "derivedSymbolData",
        Val::Arr(vec![Val::Obj(Obj::from([
            (
                "guidPath",
                Val::Obj(Obj::from([("guids", Val::Arr(vec![mid_key.to_val()]))])),
            ),
            (
                "componentPropAssignments",
                Val::Arr(vec![swap_prop_assignment(prop_id, derived_target_sym)]),
            ),
        ]))]),
    );
    doc.apply_txn(&derived_txn).unwrap();

    assert_eq!(resolved_texts(&doc, outer_inst), vec!["TargetIcon"]);
    assert_eq!(
        resolved_texts(&doc, derived_outer_inst),
        vec!["DerivedIcon"]
    );

    // Deleting either swap target while the outer instances survive must fail atomically.
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode { target: target_sym }],
        "INSTANCE",
    );
    assert_eq!(resolved_texts(&doc, outer_inst), vec!["TargetIcon"]);

    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode {
            target: derived_target_sym,
        }],
        "INSTANCE",
    );
    assert_eq!(
        resolved_texts(&doc, derived_outer_inst),
        vec!["DerivedIcon"]
    );

    // Deleting the outer instance together with its swap target succeeds atomically.
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::DeleteNode { target: outer_inst },
            EditOp::DeleteNode { target: target_sym },
            EditOp::DeleteNode {
                target: derived_outer_inst,
            },
            EditOp::DeleteNode {
                target: derived_target_sym,
            },
        ],
    );
    assert!(doc.node(target_sym).is_none());
    assert!(doc.node(derived_target_sym).is_none());
}

/// Claim (B): duplicating a container holding two components where one defines an instance-swap
/// property defaulting to the other must allocate fresh property definition IDs and remap all
/// copied bindings/assignments/parent refs so instances outside the copy keep their original target.
#[test]
fn duplicate_group_with_linked_component_prop_defs_preserves_outside_instance_target() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");

    let fallback_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 40.0, 40.0],
    );
    let _fallback_txt = create_text(&mut doc, &mut history, fallback_sym, "Fallback");
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateComponent {
            frame: fallback_sym,
        }],
    );

    let group = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 60.0, 300.0, 140.0],
    );
    let comp_b = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        group,
        [0.0, 0.0, 60.0, 40.0],
    );
    let _comp_b_txt = create_text(&mut doc, &mut history, comp_b, "OriginalB");
    let comp_a = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        group,
        [80.0, 0.0, 80.0, 60.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::CreateComponent { frame: comp_b },
            EditOp::CreateComponent { frame: comp_a },
        ],
    );

    let slot = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: fallback_sym,
            parent: comp_a,
            x: 0.0,
            y: 0.0,
        }],
    )[0];

    let parent_def_id = Guid(960, 1);
    let child_def_id = Guid(960, 2);
    let mut prop_txn = Txn::new("seed linked swap prop defs");
    prop_txn.set_field(
        group,
        "componentPropDefs",
        Val::Arr(vec![swap_prop_def(parent_def_id, "Icon", comp_b)]),
    );
    prop_txn.set_field(
        comp_a,
        "componentPropDefs",
        Val::Arr(vec![Val::Obj(Obj::from([
            ("id", child_def_id.to_val()),
            ("name", Val::Str("Icon".into())),
            ("type", Val::Enum(intern("INSTANCE_SWAP"))),
            ("parentPropDefId", parent_def_id.to_val()),
        ]))]),
    );
    prop_txn.set_field(slot, "componentPropRefs", swap_prop_ref(child_def_id));
    prop_txn.set_field(
        slot,
        "parameterConsumptionMap",
        swap_param_consumption(child_def_id),
    );
    doc.apply_txn(&prop_txn).unwrap();

    // Instance of `comp_a` OUTSIDE `group` (uses default swap target `comp_b`).
    let outside_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: comp_a,
            parent: page,
            x: 0.0,
            y: 220.0,
        }],
    )[0];

    // Instance of `comp_a` INSIDE `group` with an explicit assignment to `comp_b`.
    let inside_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: comp_a,
            parent: group,
            x: 180.0,
            y: 0.0,
        }],
    )[0];
    let mut assign_txn = Txn::new("assign inside inst prop");
    assign_txn.set_field(
        inside_inst,
        "componentPropAssignments",
        Val::Arr(vec![swap_prop_assignment(child_def_id, comp_b)]),
    );
    doc.apply_txn(&assign_txn).unwrap();

    assert_eq!(resolved_texts(&doc, outside_inst), vec!["OriginalB"]);

    // Duplicate the group.
    let dup_group = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DuplicateNode {
            target: group,
            dx: 320.0,
            dy: 0.0,
        }],
    )[0];

    // Identify duplicated `comp_b` and `comp_a` and `inside_inst`.
    let dup_kids = doc.children(dup_group).to_vec();
    let dup_comp_b = dup_kids
        .iter()
        .copied()
        .find(|&id| {
            doc.node(id).unwrap().kind == "SYMBOL"
                && doc
                    .children(id)
                    .iter()
                    .any(|&c| doc.node(c).unwrap().kind == "TEXT")
        })
        .unwrap();
    let dup_comp_a = dup_kids
        .iter()
        .copied()
        .find(|&id| doc.node(id).unwrap().kind == "SYMBOL" && id != dup_comp_b)
        .unwrap();
    let dup_inside_inst = dup_kids
        .iter()
        .copied()
        .find(|&id| doc.node(id).unwrap().kind == "INSTANCE")
        .unwrap();

    // Mutate copied `comp_b`'s text so any cross-wiring is immediately observable.
    let dup_comp_b_txt = doc.children(dup_comp_b)[0];
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetText {
            target: dup_comp_b_txt,
            characters: "CopiedB".into(),
        }],
    );

    // 1. Outside instance MUST still resolve to original `comp_b` ("OriginalB").
    assert_eq!(
        resolved_texts(&doc, outside_inst),
        vec!["OriginalB"],
        "outside instance must not switch to copied component after duplicating group"
    );

    // 2. A fresh instance of `dup_comp_a` (using default) and `dup_inside_inst` (using explicit
    // assignment) MUST resolve to `dup_comp_b` ("CopiedB").
    let fresh_dup_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: dup_comp_a,
            parent: page,
            x: 320.0,
            y: 220.0,
        }],
    )[0];
    assert_eq!(resolved_texts(&doc, fresh_dup_inst), vec!["CopiedB"]);
    assert_eq!(resolved_texts(&doc, dup_inside_inst), vec!["CopiedB"]);

    // 3. Copied property definition IDs must be distinct from the originals.
    let dup_child_def_id = doc
        .node(dup_comp_a)
        .unwrap()
        .data
        .get("componentPropDefs")
        .unwrap()
        .items()[0]
        .get("id")
        .and_then(Val::as_guid)
        .unwrap();
    assert_ne!(dup_child_def_id, child_def_id);
}

/// Claim (C): duplicating a container that holds both a copied master and an instance of an
/// external master must scope each `guidPath` segment to the master it addresses, so an external
/// master's explicit `overrideKey` is never rewritten even when it equals a copied master child ID.
#[test]
fn duplicate_group_scopes_override_keys_per_addressed_master() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    // Create container with a copied master and its child first so we know `copied_label`'s GUID.
    let group = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 320.0, 160.0],
    );
    let copied_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        group,
        [0.0, 0.0, 80.0, 40.0],
    );
    let copied_label = create_text(&mut doc, &mut history, copied_sym, "DefaultCopied");
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateComponent { frame: copied_sym }],
    );
    // Ensure `copied_label` has NO explicit `overrideKey` (its effective override key is its GUID).
    assert!(
        doc.node(copied_label)
            .unwrap()
            .data
            .get("overrideKey")
            .is_none()
    );
    let shared_key = copied_label;

    // External master OUTSIDE `group` whose child has explicit `overrideKey == shared_key`.
    let ext_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 200.0, 80.0, 40.0],
    );
    let ext_label = create_text(&mut doc, &mut history, ext_sym, "DefaultExt");
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateComponent { frame: ext_sym }],
    );
    let mut set_key = Txn::new("set colliding explicit overrideKey on external master child");
    set_key.set_field(ext_label, "overrideKey", shared_key.to_val());
    doc.apply_txn(&set_key).unwrap();

    // Instance of external master INSIDE `group` overriding `[shared_key]`.
    let inst_of_ext = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: ext_sym,
            parent: group,
            x: 100.0,
            y: 0.0,
        }],
    )[0];
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetInstanceOverride {
            instance: inst_of_ext,
            override_path: vec![shared_key],
            characters: Some("KeepExtOverride".into()),
            visible: None,
            fill_hex: None,
            opacity: None,
        }],
    );

    // Instance of copied master INSIDE `group` overriding `[shared_key]`.
    let inst_of_copied = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: copied_sym,
            parent: group,
            x: 200.0,
            y: 0.0,
        }],
    )[0];
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetInstanceOverride {
            instance: inst_of_copied,
            override_path: vec![shared_key],
            characters: Some("KeepCopiedOverride".into()),
            visible: None,
            fill_hex: None,
            opacity: None,
        }],
    );

    // Mixed multi-segment case: `copied_outer` (inside `group`) contains `mid_inst` (unkeyed,
    // pointing to `ext_sym`), and `inst_outer` (inside `group`) overrides `[mid_inst, shared_key]`.
    let copied_outer = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        group,
        [0.0, 60.0, 100.0, 60.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateComponent {
            frame: copied_outer,
        }],
    );
    let mid_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: ext_sym,
            parent: copied_outer,
            x: 0.0,
            y: 0.0,
        }],
    )[0];
    let inst_outer = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: copied_outer,
            parent: group,
            x: 120.0,
            y: 60.0,
        }],
    )[0];
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetInstanceOverride {
            instance: inst_outer,
            override_path: vec![mid_inst, shared_key],
            characters: Some("MixedDeepOverride".into()),
            visible: None,
            fill_hex: None,
            opacity: None,
        }],
    );

    // Duplicate `group`.
    let dup_group = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DuplicateNode {
            target: group,
            dx: 0.0,
            dy: 300.0,
        }],
    )[0];

    let dup_kids = doc.children(dup_group);
    let dup_inst_of_ext = dup_kids
        .iter()
        .copied()
        .find(|&id| {
            doc.node(id).unwrap().kind == "INSTANCE"
                && symbol_id(&doc.node(id).unwrap().data) == Some(ext_sym)
        })
        .expect("duplicated instance keeping external master");

    let dup_copied_sym = dup_kids
        .iter()
        .copied()
        .find(|&id| {
            doc.node(id).unwrap().kind == "SYMBOL"
                && doc
                    .children(id)
                    .iter()
                    .any(|&c| doc.node(c).unwrap().kind == "TEXT")
        })
        .expect("duplicated copied_sym");
    let dup_copied_label = doc.children(dup_copied_sym)[0];

    let dup_inst_of_copied = dup_kids
        .iter()
        .copied()
        .find(|&id| {
            doc.node(id).unwrap().kind == "INSTANCE"
                && symbol_id(&doc.node(id).unwrap().data) == Some(dup_copied_sym)
        })
        .expect("duplicated instance of copied master");

    let dup_copied_outer = dup_kids
        .iter()
        .copied()
        .find(|&id| doc.node(id).unwrap().kind == "SYMBOL" && id != dup_copied_sym)
        .expect("duplicated copied_outer");
    let dup_mid_inst = doc.children(dup_copied_outer)[0];
    let dup_inst_outer = dup_kids
        .iter()
        .copied()
        .find(|&id| {
            doc.node(id).unwrap().kind == "INSTANCE"
                && symbol_id(&doc.node(id).unwrap().data) == Some(dup_copied_outer)
        })
        .expect("duplicated instance of copied_outer");

    // 1. Duplicated instance keeping `ext_sym` must still match `ext_label`'s explicit key.
    let resolved_ext = resolve_path(
        &doc,
        &InstancePath::new(vec![dup_inst_of_ext, shared_key]).unwrap(),
    )
    .unwrap();
    assert_eq!(
        resolved_ext
            .data
            .path(&["textData", "characters"])
            .and_then(Val::as_str),
        Some("KeepExtOverride"),
        "instance keeping external master must preserve external override key"
    );

    // 2. Duplicated instance of `copied_sym` must remap to `dup_copied_label`.
    let resolved_copied = resolve_path(
        &doc,
        &InstancePath::new(vec![dup_inst_of_copied, dup_copied_label]).unwrap(),
    )
    .unwrap();
    assert_eq!(
        resolved_copied
            .data
            .path(&["textData", "characters"])
            .and_then(Val::as_str),
        Some("KeepCopiedOverride")
    );

    // 3. Mixed multi-segment path: segment 0 remaps (`mid_inst -> dup_mid_inst`), segment 1 keeps
    // external key (`shared_key`).
    let resolved_mixed = resolve_path(
        &doc,
        &InstancePath::new(vec![dup_inst_outer, dup_mid_inst, shared_key]).unwrap(),
    )
    .unwrap();
    assert_eq!(
        resolved_mixed
            .data
            .path(&["textData", "characters"])
            .and_then(Val::as_str),
        Some("MixedDeepOverride"),
        "mixed copied->external guidPath must remap segment 0 and preserve segment 1"
    );
}

/// Claim (B1): deleting a component referenced by a stored `componentPropAssignments` entry
/// masked by an explicit `overriddenSymbolID` swap (top-level or nested inside `symbolOverrides`
/// / `derivedSymbolData`) must fail atomically so resetting the explicit swap cannot leave a
/// dangling reference.
#[test]
fn deleting_component_referenced_by_masked_swap_assignment_rejects_atomically() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    let fallback_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 40.0, 40.0],
    );
    let _fallback_txt = create_text(&mut doc, &mut history, fallback_sym, "Fallback");
    let masking_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [60.0, 0.0, 40.0, 40.0],
    );
    let _masking_txt = create_text(&mut doc, &mut history, masking_sym, "Masking");
    let masked_top_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [120.0, 0.0, 40.0, 40.0],
    );
    let _masked_top_txt = create_text(&mut doc, &mut history, masked_top_sym, "MaskedTop");
    let masked_nested_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [180.0, 0.0, 40.0, 40.0],
    );
    let _masked_nested_txt = create_text(&mut doc, &mut history, masked_nested_sym, "MaskedNested");
    let inner_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 80.0, 80.0, 80.0],
    );
    let outer_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 180.0, 120.0, 120.0],
    );

    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::CreateComponent {
                frame: fallback_sym,
            },
            EditOp::CreateComponent { frame: masking_sym },
            EditOp::CreateComponent {
                frame: masked_top_sym,
            },
            EditOp::CreateComponent {
                frame: masked_nested_sym,
            },
            EditOp::CreateComponent { frame: inner_sym },
            EditOp::CreateComponent { frame: outer_sym },
        ],
    );

    let slot_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: fallback_sym,
            parent: inner_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];
    let mid_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: inner_sym,
            parent: outer_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];

    let prop_id = Guid(972, 1);
    let mut bind = Txn::new("bind inner swap prop");
    bind.set_field(
        inner_sym,
        "componentPropDefs",
        Val::Arr(vec![swap_prop_def(prop_id, "Icon", fallback_sym)]),
    );
    bind.set_field(slot_inst, "componentPropRefs", swap_prop_ref(prop_id));
    doc.apply_txn(&bind).unwrap();

    let slot_key = doc.node(slot_inst).unwrap().override_key();
    let mid_key = doc.node(mid_inst).unwrap().override_key();

    // Case 1: top-level assignment masked by explicit `overriddenSymbolID` on `[slot_key]`.
    let top_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: inner_sym,
            parent: page,
            x: 240.0,
            y: 0.0,
        }],
    )[0];
    let mut top_txn = Txn::new("mask top-level swap assignment");
    top_txn.set_field(
        top_inst,
        "componentPropAssignments",
        Val::Arr(vec![swap_prop_assignment(prop_id, masked_top_sym)]),
    );
    top_txn.set_field(
        top_inst,
        "symbolData",
        Val::Obj(Obj::from([
            ("symbolID", inner_sym.to_val()),
            (
                "symbolOverrides",
                Val::Arr(vec![Val::Obj(Obj::from([
                    (
                        "guidPath",
                        Val::Obj(Obj::from([("guids", Val::Arr(vec![slot_key.to_val()]))])),
                    ),
                    ("overriddenSymbolID", masking_sym.to_val()),
                ]))]),
            ),
        ])),
    );
    doc.apply_txn(&top_txn).unwrap();
    assert_eq!(resolved_texts(&doc, top_inst), vec!["Masking"]);

    // Case 2: nested assignment in `symbolOverrides` masked by explicit swap on `[mid_key, slot_key]`.
    let outer_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: outer_sym,
            parent: page,
            x: 340.0,
            y: 0.0,
        }],
    )[0];
    let mut nested_txn = Txn::new("mask nested swap assignment");
    nested_txn.set_field(
        outer_inst,
        "symbolData",
        Val::Obj(Obj::from([
            ("symbolID", outer_sym.to_val()),
            (
                "symbolOverrides",
                Val::Arr(vec![
                    Val::Obj(Obj::from([
                        (
                            "guidPath",
                            Val::Obj(Obj::from([("guids", Val::Arr(vec![mid_key.to_val()]))])),
                        ),
                        (
                            "componentPropAssignments",
                            Val::Arr(vec![swap_prop_assignment(prop_id, masked_nested_sym)]),
                        ),
                    ])),
                    Val::Obj(Obj::from([
                        (
                            "guidPath",
                            Val::Obj(Obj::from([(
                                "guids",
                                Val::Arr(vec![mid_key.to_val(), slot_key.to_val()]),
                            )])),
                        ),
                        ("overriddenSymbolID", masking_sym.to_val()),
                    ])),
                ]),
            ),
        ])),
    );
    doc.apply_txn(&nested_txn).unwrap();
    assert_eq!(resolved_texts(&doc, outer_inst), vec!["Masking"]);

    // Both masked targets must reject deletion atomically.
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode {
            target: masked_top_sym,
        }],
        "INSTANCE",
    );
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode {
            target: masked_nested_sym,
        }],
        "INSTANCE",
    );

    // Deleting the masking overrides exposes the stored assignments intact.
    let mut reset = Txn::new("reset masking swap");
    reset.set_field(
        top_inst,
        "symbolData",
        Val::Obj(Obj::from([("symbolID", inner_sym.to_val())])),
    );
    doc.apply_txn(&reset).unwrap();
    assert_eq!(resolved_texts(&doc, top_inst), vec!["MaskedTop"]);
}

/// Claim (B2): deleting a component referenced inside an instance whose expansion exceeds
/// `MAX_RESOLVED_NODES` must not silently allow deletion because traversal stopped at the cap.
#[test]
fn deleting_component_referenced_past_resolved_node_cap_rejects_atomically() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    // Build a 17-level binary fan-out chain (S0 -> ... -> S16): ~55 nodes total,
    // expanding to 2^18 - 1 = 262,143 > MAX_RESOLVED_NODES (100,000) nodes at depth 17 (< 24).
    let mut chain = Vec::with_capacity(17);
    for i in 0..17 {
        let f = create_shape(
            &mut doc,
            &mut history,
            "FRAME",
            page,
            [f64::from(i * 10), 0.0, 20.0, 20.0],
        );
        run_ops(
            &mut doc,
            &mut history,
            &[EditOp::CreateComponent { frame: f }],
        );
        chain.push(f);
    }
    let _leaf = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        chain[16],
        [0.0, 0.0, 10.0, 10.0],
    );
    for i in 0..16 {
        let next = chain[i + 1];
        run_ops(
            &mut doc,
            &mut history,
            &[
                EditOp::InstantiateComponent {
                    symbol: next,
                    parent: chain[i],
                    x: 0.0,
                    y: 0.0,
                },
                EditOp::InstantiateComponent {
                    symbol: next,
                    parent: chain[i],
                    x: 10.0,
                    y: 0.0,
                },
            ],
        );
    }

    let fallback_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 60.0, 40.0, 40.0],
    );
    let tail_target_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [60.0, 60.0, 40.0, 40.0],
    );
    let inner_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [120.0, 60.0, 40.0, 40.0],
    );
    let outer_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [180.0, 60.0, 80.0, 80.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::CreateComponent {
                frame: fallback_sym,
            },
            EditOp::CreateComponent {
                frame: tail_target_sym,
            },
            EditOp::CreateComponent { frame: inner_sym },
            EditOp::CreateComponent { frame: outer_sym },
        ],
    );

    let slot_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: fallback_sym,
            parent: inner_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];
    let prop_id = Guid(973, 1);
    let mut bind = Txn::new("bind tail swap prop");
    bind.set_field(
        inner_sym,
        "componentPropDefs",
        Val::Arr(vec![swap_prop_def(prop_id, "TailIcon", fallback_sym)]),
    );
    bind.set_field(slot_inst, "componentPropRefs", swap_prop_ref(prop_id));
    doc.apply_txn(&bind).unwrap();

    // Place the heavy fan-out instance FIRST so traversal hits MAX_RESOLVED_NODES before `mid_inst`.
    let _heavy_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: chain[0],
            parent: outer_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];
    let mid_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: inner_sym,
            parent: outer_sym,
            x: 40.0,
            y: 0.0,
        }],
    )[0];

    let outer_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: outer_sym,
            parent: page,
            x: 0.0,
            y: 160.0,
        }],
    )[0];
    let mid_key = doc.node(mid_inst).unwrap().override_key();
    let mut ov = Txn::new("assign tail swap target past node cap");
    ov.set_field(
        outer_inst,
        "symbolData",
        Val::Obj(Obj::from([
            ("symbolID", outer_sym.to_val()),
            (
                "symbolOverrides",
                Val::Arr(vec![Val::Obj(Obj::from([
                    (
                        "guidPath",
                        Val::Obj(Obj::from([("guids", Val::Arr(vec![mid_key.to_val()]))])),
                    ),
                    (
                        "componentPropAssignments",
                        Val::Arr(vec![swap_prop_assignment(prop_id, tail_target_sym)]),
                    ),
                ]))]),
            ),
        ])),
    );
    doc.apply_txn(&ov).unwrap();

    // Confirm the instance genuinely hits the resolver's node cap.
    assert!(
        resolve_instance(&doc, outer_inst).unwrap().truncated,
        "setup must exceed MAX_RESOLVED_NODES"
    );

    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode {
            target: tail_target_sym,
        }],
        "INSTANCE",
    );

    // Deleting the outer instance together with the tail target succeeds.
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::DeleteNode { target: outer_inst },
            EditOp::DeleteNode {
                target: tail_target_sym,
            },
        ],
    );
    assert!(doc.node(tail_target_sym).is_none());
}

/// Claim (C1): when a copied component's property definition links via `parentPropDefId` to an
/// external (uncopied) definition whose `initialValue` still points to the original target
/// component, duplicating the container must keep deeper overrides addressed to the original
/// target master rather than rewriting them to the copied target's child IDs.
#[test]
fn duplicate_group_preserves_deep_override_when_linked_default_stays_external() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    let fallback_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 40.0, 40.0],
    );
    let _fallback_txt = create_text(&mut doc, &mut history, fallback_sym, "Fallback");
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateComponent {
            frame: fallback_sym,
        }],
    );

    // External holder outside `group` defines the parent swap property.
    let ext_holder = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 60.0, 80.0, 40.0],
    );

    // Container to duplicate.
    let group = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 120.0, 320.0, 140.0],
    );
    let copied_leaf_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        group,
        [0.0, 0.0, 60.0, 40.0],
    );
    let leaf_label = create_text(&mut doc, &mut history, copied_leaf_sym, "DefaultLeaf");
    let copied_outer_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        group,
        [80.0, 0.0, 80.0, 60.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::CreateComponent {
                frame: copied_leaf_sym,
            },
            EditOp::CreateComponent {
                frame: copied_outer_sym,
            },
        ],
    );
    assert!(
        doc.node(leaf_label)
            .unwrap()
            .data
            .get("overrideKey")
            .is_none()
    );

    let slot_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: fallback_sym,
            parent: copied_outer_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];

    let parent_def_id = Guid(974, 1);
    let child_def_id = Guid(974, 2);
    let mut prop_txn = Txn::new("link copied child def to external parent def");
    prop_txn.set_field(
        ext_holder,
        "componentPropDefs",
        Val::Arr(vec![swap_prop_def(parent_def_id, "Icon", copied_leaf_sym)]),
    );
    prop_txn.set_field(
        copied_outer_sym,
        "componentPropDefs",
        Val::Arr(vec![Val::Obj(Obj::from([
            ("id", child_def_id.to_val()),
            ("name", Val::Str("Icon".into())),
            ("type", Val::Enum(intern("INSTANCE_SWAP"))),
            ("parentPropDefId", parent_def_id.to_val()),
        ]))]),
    );
    prop_txn.set_field(slot_inst, "componentPropRefs", swap_prop_ref(child_def_id));
    doc.apply_txn(&prop_txn).unwrap();

    let outer_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: copied_outer_sym,
            parent: group,
            x: 180.0,
            y: 0.0,
        }],
    )[0];
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetInstanceOverride {
            instance: outer_inst,
            override_path: vec![slot_inst, leaf_label],
            characters: Some("DeepFromLinkedDefault".into()),
            visible: None,
            fill_hex: None,
            opacity: None,
        }],
    );
    assert_eq!(
        resolved_texts(&doc, outer_inst),
        vec!["DeepFromLinkedDefault"]
    );

    let dup_group = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DuplicateNode {
            target: group,
            dx: 0.0,
            dy: 200.0,
        }],
    )[0];

    let dup_outer_inst = doc
        .children(dup_group)
        .iter()
        .copied()
        .find(|&id| doc.node(id).unwrap().kind == "INSTANCE")
        .unwrap();

    assert_eq!(
        resolved_texts(&doc, dup_outer_inst),
        vec!["DeepFromLinkedDefault"],
        "duplicate must keep deep override targeting original leaf master when linked default is external"
    );
}

/// Claim (C2): an unrelated override (scalar property or unrelated `componentPropAssignments`)
/// on a nested instance inside an external master must not reclassify the nested instance's
/// uncopied swap assignment or default as copied.
#[test]
fn duplicate_group_unrelated_override_does_not_reclassify_nested_swap() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    let fallback_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 40.0, 40.0],
    );
    let _fallback_txt = create_text(&mut doc, &mut history, fallback_sym, "Fallback");
    let ext_mid_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [60.0, 0.0, 80.0, 60.0],
    );
    let ext_outer_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [160.0, 0.0, 100.0, 80.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::CreateComponent {
                frame: fallback_sym,
            },
            EditOp::CreateComponent { frame: ext_mid_sym },
            EditOp::CreateComponent {
                frame: ext_outer_sym,
            },
        ],
    );

    let group = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 120.0, 320.0, 140.0],
    );
    let copied_leaf_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        group,
        [0.0, 0.0, 60.0, 40.0],
    );
    let leaf_label = create_text(&mut doc, &mut history, copied_leaf_sym, "DefaultLeaf");
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateComponent {
            frame: copied_leaf_sym,
        }],
    );

    let slot_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: fallback_sym,
            parent: ext_mid_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];
    let mid_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: ext_mid_sym,
            parent: ext_outer_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];

    let slot_prop = Guid(975, 1);
    let other_prop = Guid(975, 2);
    let mut setup = Txn::new("wire external nested swap prop");
    setup.set_field(
        ext_mid_sym,
        "componentPropDefs",
        Val::Arr(vec![
            swap_prop_def(slot_prop, "SlotIcon", fallback_sym),
            swap_prop_def(other_prop, "UnusedIcon", fallback_sym),
        ]),
    );
    setup.set_field(slot_inst, "componentPropRefs", swap_prop_ref(slot_prop));
    // Uncopied `mid_inst` assigns `slot_prop -> copied_leaf_sym`.
    setup.set_field(
        mid_inst,
        "componentPropAssignments",
        Val::Arr(vec![swap_prop_assignment(slot_prop, copied_leaf_sym)]),
    );
    doc.apply_txn(&setup).unwrap();

    // Case 2a: `outer_inst_opacity` adds an unrelated opacity override on `[mid_inst]`
    // plus a deeper override on `[mid_inst, slot_inst, leaf_label]`.
    let outer_inst_opacity = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: ext_outer_sym,
            parent: group,
            x: 80.0,
            y: 0.0,
        }],
    )[0];
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetInstanceOverride {
                instance: outer_inst_opacity,
                override_path: vec![mid_inst],
                characters: None,
                visible: None,
                fill_hex: None,
                opacity: Some(0.5),
            },
            EditOp::SetInstanceOverride {
                instance: outer_inst_opacity,
                override_path: vec![mid_inst, slot_inst, leaf_label],
                characters: Some("DeepWithOpacity".into()),
                visible: None,
                fill_hex: None,
                opacity: None,
            },
        ],
    );

    // Case 2b: `outer_inst_other_prop` overrides an UNRELATED `other_prop` on `[mid_inst]`
    // with the same `copied_leaf_sym` value, plus a deeper override on `[mid_inst, slot_inst, leaf_label]`.
    let outer_inst_other_prop = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: ext_outer_sym,
            parent: group,
            x: 180.0,
            y: 0.0,
        }],
    )[0];
    let mut ov_other = Txn::new("override unrelated prop on mid_inst");
    ov_other.set_field(
        outer_inst_other_prop,
        "symbolData",
        Val::Obj(Obj::from([
            ("symbolID", ext_outer_sym.to_val()),
            (
                "symbolOverrides",
                Val::Arr(vec![
                    Val::Obj(Obj::from([
                        (
                            "guidPath",
                            Val::Obj(Obj::from([("guids", Val::Arr(vec![mid_inst.to_val()]))])),
                        ),
                        (
                            "componentPropAssignments",
                            Val::Arr(vec![swap_prop_assignment(other_prop, copied_leaf_sym)]),
                        ),
                    ])),
                    Val::Obj(Obj::from([
                        (
                            "guidPath",
                            Val::Obj(Obj::from([(
                                "guids",
                                Val::Arr(vec![
                                    mid_inst.to_val(),
                                    slot_inst.to_val(),
                                    leaf_label.to_val(),
                                ]),
                            )])),
                        ),
                        (
                            "textData",
                            Val::Obj(Obj::from([(
                                "characters",
                                Val::Str("DeepWithOtherProp".into()),
                            )])),
                        ),
                    ])),
                ]),
            ),
        ])),
    );
    doc.apply_txn(&ov_other).unwrap();

    assert_eq!(
        resolved_texts(&doc, outer_inst_opacity),
        vec!["DeepWithOpacity"]
    );
    assert_eq!(
        resolved_texts(&doc, outer_inst_other_prop),
        vec!["DeepWithOtherProp"]
    );

    let dup_group = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DuplicateNode {
            target: group,
            dx: 0.0,
            dy: 200.0,
        }],
    )[0];

    let mut dup_texts: Vec<Vec<String>> = doc
        .children(dup_group)
        .iter()
        .copied()
        .filter(|&id| doc.node(id).unwrap().kind == "INSTANCE")
        .map(|id| resolved_texts(&doc, id))
        .collect();
    dup_texts.sort();

    assert_eq!(
        dup_texts,
        vec![vec!["DeepWithOpacity"], vec!["DeepWithOtherProp"]],
        "unrelated overrides must not reclassify uncopied nested swap assignments"
    );
}

/// B1: deleting a component (or state group) that owns a `componentPropDefs` entry inherited via
/// `parentPropDefId` by a surviving component must reject atomically so the surviving default does
/// not disappear.
#[test]
fn deleting_owner_of_parent_prop_def_rejects_atomically() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    let target_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 40.0, 40.0],
    );
    let _target_txt = create_text(&mut doc, &mut history, target_sym, "InheritedIcon");
    let fallback_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [50.0, 0.0, 40.0, 40.0],
    );
    let _fallback_txt = create_text(&mut doc, &mut history, fallback_sym, "Fallback");
    let owner_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [100.0, 0.0, 60.0, 60.0],
    );
    let child_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [180.0, 0.0, 60.0, 60.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::CreateComponent { frame: target_sym },
            EditOp::CreateComponent {
                frame: fallback_sym,
            },
            EditOp::CreateComponent { frame: owner_sym },
            EditOp::CreateComponent { frame: child_sym },
        ],
    );

    let slot_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: fallback_sym,
            parent: child_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];

    let parent_def = Guid(980, 1);
    let child_def = Guid(980, 2);
    let mut seed = Txn::new("wire parentPropDefId link");
    seed.set_field(
        owner_sym,
        "componentPropDefs",
        Val::Arr(vec![swap_prop_def(parent_def, "Icon", target_sym)]),
    );
    seed.set_field(
        child_sym,
        "componentPropDefs",
        Val::Arr(vec![Val::Obj(Obj::from([
            ("id", child_def.to_val()),
            ("name", Val::Str("Icon".into())),
            ("type", Val::Enum(intern("INSTANCE_SWAP"))),
            ("parentPropDefId", parent_def.to_val()),
        ]))]),
    );
    seed.set_field(slot_inst, "componentPropRefs", swap_prop_ref(child_def));
    doc.apply_txn(&seed).unwrap();

    let inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: child_sym,
            parent: page,
            x: 260.0,
            y: 0.0,
        }],
    )[0];
    assert_eq!(resolved_texts(&doc, inst), vec!["InheritedIcon"]);

    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode { target: owner_sym }],
        "property definition",
    );
    assert_eq!(resolved_texts(&doc, inst), vec!["InheritedIcon"]);

    // Once the inheriting component and its instance are also deleted, deleting `owner_sym` works.
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::DeleteNode { target: inst },
            EditOp::DeleteNode { target: child_sym },
            EditOp::DeleteNode { target: owner_sym },
        ],
    );
    assert!(doc.node(owner_sym).is_none());
}

/// B2: duplicating a group containing an instance whose override entry carries a nested
/// `symbolOverrides` list must preserve enclosing swap overrides from the outer instance so the
/// nested path resolves against the swapped copied master.
#[test]
fn duplicate_group_preserves_enclosing_swap_in_nested_override_list() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    let fallback_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 40.0, 40.0],
    );
    let _fallback_txt = create_text(&mut doc, &mut history, fallback_sym, "Fallback");
    let ext_mid_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [60.0, 0.0, 80.0, 60.0],
    );
    let ext_outer_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [160.0, 0.0, 100.0, 80.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::CreateComponent {
                frame: fallback_sym,
            },
            EditOp::CreateComponent { frame: ext_mid_sym },
            EditOp::CreateComponent {
                frame: ext_outer_sym,
            },
        ],
    );

    let slot_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: fallback_sym,
            parent: ext_mid_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];
    let mid_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: ext_mid_sym,
            parent: ext_outer_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];

    let group = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 120.0, 260.0, 120.0],
    );
    let copied_leaf_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        group,
        [0.0, 0.0, 60.0, 40.0],
    );
    let leaf_label = create_text(&mut doc, &mut history, copied_leaf_sym, "DefaultLeaf");
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateComponent {
            frame: copied_leaf_sym,
        }],
    );
    assert!(
        doc.node(leaf_label)
            .unwrap()
            .data
            .get("overrideKey")
            .is_none()
    );

    let outer_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: ext_outer_sym,
            parent: group,
            x: 100.0,
            y: 0.0,
        }],
    )[0];

    // `outer_inst` has an enclosing swap on `[mid_inst, slot_inst] -> copied_leaf_sym`, plus a
    // nested `symbolData.symbolOverrides` list inside the `[mid_inst]` override entry targeting
    // `[slot_inst, leaf_label]`.
    let mut ov = Txn::new("seed enclosing swap + nested override list");
    ov.set_field(
        outer_inst,
        "symbolData",
        Val::Obj(Obj::from([
            ("symbolID", ext_outer_sym.to_val()),
            (
                "symbolOverrides",
                Val::Arr(vec![
                    Val::Obj(Obj::from([
                        (
                            "guidPath",
                            Val::Obj(Obj::from([(
                                "guids",
                                Val::Arr(vec![mid_inst.to_val(), slot_inst.to_val()]),
                            )])),
                        ),
                        ("overriddenSymbolID", copied_leaf_sym.to_val()),
                    ])),
                    Val::Obj(Obj::from([
                        (
                            "guidPath",
                            Val::Obj(Obj::from([("guids", Val::Arr(vec![mid_inst.to_val()]))])),
                        ),
                        (
                            "symbolData",
                            Val::Obj(Obj::from([(
                                "symbolOverrides",
                                Val::Arr(vec![Val::Obj(Obj::from([
                                    (
                                        "guidPath",
                                        Val::Obj(Obj::from([(
                                            "guids",
                                            Val::Arr(vec![slot_inst.to_val(), leaf_label.to_val()]),
                                        )])),
                                    ),
                                    (
                                        "textData",
                                        Val::Obj(Obj::from([(
                                            "characters",
                                            Val::Str("ViaNestedList".into()),
                                        )])),
                                    ),
                                ]))]),
                            )])),
                        ),
                    ])),
                ]),
            ),
        ])),
    );
    doc.apply_txn(&ov).unwrap();
    assert_eq!(resolved_texts(&doc, outer_inst), vec!["ViaNestedList"]);

    let dup_group = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DuplicateNode {
            target: group,
            dx: 0.0,
            dy: 200.0,
        }],
    )[0];
    let dup_outer_inst = doc
        .children(dup_group)
        .iter()
        .copied()
        .find(|&id| doc.node(id).unwrap().kind == "INSTANCE")
        .unwrap();

    assert_eq!(
        resolved_texts(&doc, dup_outer_inst),
        vec!["ViaNestedList"],
        "nested override list must keep enclosing swap context and remap leaf_label to copied master"
    );
}

/// B4: `SetComponentProperty` with `InstanceSwap` must reject missing or non-`SYMBOL` targets.
#[test]
fn set_component_property_instance_swap_rejects_missing_or_non_symbol_target() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    let icon_a = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 32.0, 32.0],
    );
    let _txt_a = create_text(&mut doc, &mut history, icon_a, "IconA");
    let icon_b = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [40.0, 0.0, 32.0, 32.0],
    );
    let _txt_b = create_text(&mut doc, &mut history, icon_b, "IconB");
    let plain_rect = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [80.0, 0.0, 32.0, 32.0],
    );
    let outer_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [120.0, 0.0, 80.0, 48.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::CreateComponent { frame: icon_a },
            EditOp::CreateComponent { frame: icon_b },
            EditOp::CreateComponent { frame: outer_sym },
        ],
    );

    let slot = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: icon_a,
            parent: outer_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];

    let swap_def = Guid(982, 1);
    let mut wire = Txn::new("wire swap prop");
    wire.set_field(
        outer_sym,
        "componentPropDefs",
        Val::Arr(vec![swap_prop_def(swap_def, "Icon", icon_a)]),
    );
    wire.set_field(slot, "componentPropRefs", swap_prop_ref(swap_def));
    doc.apply_txn(&wire).unwrap();

    let inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: outer_sym,
            parent: page,
            x: 220.0,
            y: 0.0,
        }],
    )[0];

    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: "Icon".into(),
            val: ComponentPropVal::InstanceSwap(Guid(9999, 9999)),
        }],
        "SYMBOL",
    );
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: "Icon".into(),
            val: ComponentPropVal::InstanceSwap(plain_rect),
        }],
        "SYMBOL",
    );
    assert_eq!(resolved_texts(&doc, inst), vec!["IconA"]);

    // A valid SYMBOL target still succeeds.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: "Icon".into(),
            val: ComponentPropVal::InstanceSwap(icon_b),
        }],
    );
    assert_eq!(resolved_texts(&doc, inst), vec!["IconB"]);
}
