//! Integration tests for component master deletion/demotion guards, scoped subtree duplication,
//! and inherited property definition lifecycle invariants.

mod common;

use common::{
    apply_field, assert_atomic_err_contains as assert_atomic_err, build_fanout_chain,
    create_component, create_shape, create_text_component, inherited_prop_def, instantiate,
    open_doc, override_entry, prop_assign_override, resolved_text_at, resolved_texts, run_ops,
    set_chars, swap_override, swap_prop_assignment, swap_prop_def, swap_prop_ref, symbol_data,
    text_override,
};
use figstudio_fig::edit::instances::ComponentPropVal;
use figstudio_fig::edit::{EditOp, History, Txn};
use figstudio_fig::resolve::{resolve_instance, symbol_id};
use figstudio_fig::{Document, Guid, Obj, Val, intern};

fn duplicate(doc: &mut Document, history: &mut History, target: Guid, [dx, dy]: [f64; 2]) -> Guid {
    run_ops(doc, history, &[EditOp::DuplicateNode { target, dx, dy }])[0]
}

fn delete_nodes(doc: &mut Document, history: &mut History, targets: &[Guid]) {
    let ops: Vec<EditOp> = targets
        .iter()
        .map(|&target| EditOp::DeleteNode { target })
        .collect();
    run_ops(doc, history, &ops);
}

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

/// Three-level component hierarchy (`outer_sym` -> `mid_inst` of `inner_sym` -> `slot_inst` of
/// `fallback_sym`) shared by nested swap deletion and duplication tests.
struct NestedSwapFixture {
    fallback_sym: Guid,
    inner_sym: Guid,
    outer_sym: Guid,
    slot_inst: Guid,
    mid_inst: Guid,
}

impl NestedSwapFixture {
    fn new(
        doc: &mut Document,
        history: &mut History,
        page: Guid,
        fallback_text: &str,
        heavy_prefix: Option<Guid>,
    ) -> Self {
        let (fallback_sym, _) =
            create_text_component(doc, history, page, [0.0, 0.0, 40.0, 40.0], fallback_text);
        let inner_sym = create_component(doc, history, page, None, [0.0, 80.0, 80.0, 80.0]);
        let outer_sym = create_component(doc, history, page, None, [0.0, 180.0, 120.0, 120.0]);
        let slot_inst = instantiate(doc, history, fallback_sym, inner_sym, [0.0, 0.0]);
        if let Some(heavy_sym) = heavy_prefix {
            let _ = instantiate(doc, history, heavy_sym, outer_sym, [0.0, 0.0]);
        }
        let mid_inst = instantiate(doc, history, inner_sym, outer_sym, [40.0, 0.0]);
        Self {
            fallback_sym,
            inner_sym,
            outer_sym,
            slot_inst,
            mid_inst,
        }
    }

    fn with_swap_prop(
        doc: &mut Document,
        history: &mut History,
        page: Guid,
        fallback_text: &str,
        prop_id: Guid,
        prop_name: &str,
        heavy_prefix: Option<Guid>,
    ) -> Self {
        let f = Self::new(doc, history, page, fallback_text, heavy_prefix);
        let mut bind = Txn::new("bind inner swap prop");
        bind.set_field(
            f.inner_sym,
            "componentPropDefs",
            Val::Arr(vec![swap_prop_def(prop_id, prop_name, f.fallback_sym)]),
        );
        bind.set_field(f.slot_inst, "componentPropRefs", swap_prop_ref(prop_id));
        doc.apply_txn(&bind).unwrap();
        f
    }
}

/// Deleting a component master (directly, via an enclosing frame, or via raw `Txn::delete_node`)
/// while a surviving instance still resolves to it must fail atomically, while co-deleting both
/// or detaching first succeeds.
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
    let (master, _) = create_text_component(
        &mut doc,
        &mut history,
        holder,
        [10.0, 10.0, 100.0, 40.0],
        "Button",
    );
    let inst = instantiate(&mut doc, &mut history, master, page, [240.0, 0.0]);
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

    // 4. Detaching the instance first lets deleting the holder succeed in one batch.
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

    // 5. Deleting a container holding BOTH a master and its only instance succeeds atomically.
    let group = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 160.0, 300.0, 120.0],
    );
    let (co_master, _) = create_text_component(
        &mut doc,
        &mut history,
        group,
        [0.0, 0.0, 80.0, 40.0],
        "Chip",
    );
    let co_inst = instantiate(&mut doc, &mut history, co_master, group, [100.0, 0.0]);
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode { target: group }],
    );
    assert!(doc.node(group).is_none());
    assert!(doc.node(co_master).is_none());
    assert!(doc.node(co_inst).is_none());
}

/// Duplicating an instance of a local component without an asset `key` keeps the duplicate linked
/// to the existing master, while duplicating a bundle containing both master and instance rewires
/// the duplicated instance and its overrides to the duplicated master.
#[test]
fn duplicate_instance_of_unkeyed_local_master_stays_linked_to_original_master() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let (master, label) = create_text_component(
        &mut doc,
        &mut history,
        page,
        [0.0, 0.0, 120.0, 44.0],
        "Initial",
    );
    assert!(
        doc.node(master).unwrap().data.text("key").is_none(),
        "local CreateComponent master has no asset key"
    );
    let symbols_before = doc.nodes.iter().filter(|n| n.kind == "SYMBOL").count();
    let internal_before = doc.internal_pages.len();

    let inst = instantiate(&mut doc, &mut history, master, page, [160.0, 0.0]);
    let dup = duplicate(&mut doc, &mut history, inst, [20.0, 10.0]);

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
        assert_eq!(
            resolved_text_at(&doc, &[id, label_key]).as_deref(),
            Some("Updated")
        );
    }

    // Duplicating a container owning BOTH a local master and an instance rewires internal links.
    let bundle = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 200.0, 300.0, 100.0],
    );
    let (inner_master, inner_label) = create_text_component(
        &mut doc,
        &mut history,
        bundle,
        [0.0, 0.0, 80.0, 40.0],
        "Base",
    );
    let inner_inst = instantiate(&mut doc, &mut history, inner_master, bundle, [100.0, 0.0]);
    let inner_key = doc.node(inner_label).unwrap().override_key();
    set_chars(
        &mut doc,
        &mut history,
        inner_inst,
        &[inner_key],
        "Overridden",
    );

    let dup_bundle = duplicate(&mut doc, &mut history, bundle, [0.0, 120.0]);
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
    assert_eq!(
        resolved_text_at(&doc, &[dup_inst, dup_label_key]).as_deref(),
        Some("Overridden")
    );
}

/// Deleting a swap target referenced via nested `componentPropAssignments` in `symbolOverrides`
/// or `derivedSymbolData`, or via top-level/nested assignments masked by an explicit
/// `overriddenSymbolID` swap, must reject atomically; resetting the mask exposes the assignment
/// intact and co-deletion succeeds.
#[test]
fn deleting_swap_target_in_override_derived_or_masked_prop_assignments_rejects_atomically() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let prop_id = Guid(950, 1);
    let fx = NestedSwapFixture::with_swap_prop(
        &mut doc,
        &mut history,
        page,
        "FallbackIcon",
        prop_id,
        "Icon",
        None,
    );
    let (target_sym, _) = create_text_component(
        &mut doc,
        &mut history,
        page,
        [60.0, 0.0, 40.0, 40.0],
        "TargetIcon",
    );
    let (derived_target_sym, _) = create_text_component(
        &mut doc,
        &mut history,
        page,
        [120.0, 0.0, 40.0, 40.0],
        "DerivedIcon",
    );
    let (masking_sym, _) = create_text_component(
        &mut doc,
        &mut history,
        page,
        [180.0, 0.0, 40.0, 40.0],
        "Masking",
    );
    let (masked_top_sym, _) = create_text_component(
        &mut doc,
        &mut history,
        page,
        [240.0, 0.0, 40.0, 40.0],
        "MaskedTop",
    );
    let (masked_nested_sym, _) = create_text_component(
        &mut doc,
        &mut history,
        page,
        [300.0, 0.0, 40.0, 40.0],
        "MaskedNested",
    );

    let slot_key = doc.node(fx.slot_inst).unwrap().override_key();
    let mid_key = doc.node(fx.mid_inst).unwrap().override_key();

    // 1. Nested `componentPropAssignments` via `symbolOverrides`.
    let outer_inst = instantiate(&mut doc, &mut history, fx.outer_sym, page, [200.0, 80.0]);
    apply_field(
        &mut doc,
        outer_inst,
        "symbolData",
        symbol_data(
            fx.outer_sym,
            vec![prop_assign_override(
                &[mid_key],
                vec![swap_prop_assignment(prop_id, target_sym)],
            )],
        ),
    );

    // 2. Nested `componentPropAssignments` via `derivedSymbolData`.
    let derived_outer_inst = instantiate(&mut doc, &mut history, fx.outer_sym, page, [340.0, 80.0]);
    apply_field(
        &mut doc,
        derived_outer_inst,
        "derivedSymbolData",
        Val::Arr(vec![prop_assign_override(
            &[mid_key],
            vec![swap_prop_assignment(prop_id, derived_target_sym)],
        )]),
    );

    // 3. Top-level assignment masked by explicit `overriddenSymbolID` on `[slot_key]`.
    let top_inst = instantiate(&mut doc, &mut history, fx.inner_sym, page, [200.0, 200.0]);
    let mut top_txn = Txn::new("mask top-level swap assignment");
    top_txn.set_field(
        top_inst,
        "componentPropAssignments",
        Val::Arr(vec![swap_prop_assignment(prop_id, masked_top_sym)]),
    );
    top_txn.set_field(
        top_inst,
        "symbolData",
        symbol_data(fx.inner_sym, vec![swap_override(&[slot_key], masking_sym)]),
    );
    doc.apply_txn(&top_txn).unwrap();

    // 4. Nested assignment in `symbolOverrides` masked by explicit swap on `[mid_key, slot_key]`.
    let masked_outer_inst = instantiate(&mut doc, &mut history, fx.outer_sym, page, [340.0, 200.0]);
    apply_field(
        &mut doc,
        masked_outer_inst,
        "symbolData",
        symbol_data(
            fx.outer_sym,
            vec![
                prop_assign_override(
                    &[mid_key],
                    vec![swap_prop_assignment(prop_id, masked_nested_sym)],
                ),
                swap_override(&[mid_key, slot_key], masking_sym),
            ],
        ),
    );

    assert_eq!(resolved_texts(&doc, outer_inst), vec!["TargetIcon"]);
    assert_eq!(
        resolved_texts(&doc, derived_outer_inst),
        vec!["DerivedIcon"]
    );
    assert_eq!(resolved_texts(&doc, top_inst), vec!["Masking"]);
    assert_eq!(resolved_texts(&doc, masked_outer_inst), vec!["Masking"]);

    // All four referenced targets must reject deletion atomically.
    for target in [
        target_sym,
        derived_target_sym,
        masked_top_sym,
        masked_nested_sym,
    ] {
        assert_atomic_err(
            &mut doc,
            &mut history,
            &[EditOp::DeleteNode { target }],
            "INSTANCE",
        );
    }
    assert_eq!(resolved_texts(&doc, outer_inst), vec!["TargetIcon"]);
    assert_eq!(
        resolved_texts(&doc, derived_outer_inst),
        vec!["DerivedIcon"]
    );

    // Clearing the masking override exposes the stored assignment intact.
    apply_field(
        &mut doc,
        top_inst,
        "symbolData",
        symbol_data(fx.inner_sym, Vec::new()),
    );
    assert_eq!(resolved_texts(&doc, top_inst), vec!["MaskedTop"]);

    // Co-deleting instances together with their swap targets succeeds atomically.
    delete_nodes(
        &mut doc,
        &mut history,
        &[
            outer_inst,
            target_sym,
            derived_outer_inst,
            derived_target_sym,
        ],
    );
    assert!(doc.node(target_sym).is_none());
    assert!(doc.node(derived_target_sym).is_none());
}

/// Duplicating a container holding two components where one defines an instance-swap property
/// defaulting to the other allocates fresh property definition IDs and remaps all copied
/// bindings/assignments/parent refs so instances outside the copy keep their original target.
#[test]
fn duplicate_group_with_linked_component_prop_defs_preserves_outside_instance_target() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let (fallback_sym, _) = create_text_component(
        &mut doc,
        &mut history,
        page,
        [0.0, 0.0, 40.0, 40.0],
        "Fallback",
    );

    let group = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 60.0, 300.0, 140.0],
    );
    let (comp_b, _) = create_text_component(
        &mut doc,
        &mut history,
        group,
        [0.0, 0.0, 60.0, 40.0],
        "OriginalB",
    );
    let comp_a = create_component(&mut doc, &mut history, group, None, [80.0, 0.0, 80.0, 60.0]);
    let slot = instantiate(&mut doc, &mut history, fallback_sym, comp_a, [0.0, 0.0]);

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
        Val::Arr(vec![inherited_prop_def(
            child_def_id,
            Some("Icon"),
            Some("INSTANCE_SWAP"),
            parent_def_id,
        )]),
    );
    prop_txn.set_field(slot, "componentPropRefs", swap_prop_ref(child_def_id));
    prop_txn.set_field(
        slot,
        "parameterConsumptionMap",
        swap_param_consumption(child_def_id),
    );
    doc.apply_txn(&prop_txn).unwrap();

    // Instance of `comp_a` OUTSIDE `group` (uses default swap target `comp_b`).
    let outside_inst = instantiate(&mut doc, &mut history, comp_a, page, [0.0, 220.0]);
    // Instance of `comp_a` INSIDE `group` with an explicit assignment to `comp_b`.
    let inside_inst = instantiate(&mut doc, &mut history, comp_a, group, [180.0, 0.0]);
    apply_field(
        &mut doc,
        inside_inst,
        "componentPropAssignments",
        Val::Arr(vec![swap_prop_assignment(child_def_id, comp_b)]),
    );
    assert_eq!(resolved_texts(&doc, outside_inst), vec!["OriginalB"]);

    let dup_group = duplicate(&mut doc, &mut history, group, [320.0, 0.0]);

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

    assert_eq!(
        resolved_texts(&doc, outside_inst),
        vec!["OriginalB"],
        "outside instance must not switch to copied component after duplicating group"
    );

    let fresh_dup_inst = instantiate(&mut doc, &mut history, dup_comp_a, page, [320.0, 220.0]);
    assert_eq!(resolved_texts(&doc, fresh_dup_inst), vec!["CopiedB"]);
    assert_eq!(resolved_texts(&doc, dup_inside_inst), vec!["CopiedB"]);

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

/// Duplicating a container holding both a copied master and an instance of an external master
/// scopes each `guidPath` segment to the master it addresses, so an external master's explicit
/// `overrideKey` is never rewritten even when it equals a copied master child ID.
#[test]
fn duplicate_group_scopes_override_keys_per_addressed_master() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    let group = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 320.0, 160.0],
    );
    let (copied_sym, copied_label) = create_text_component(
        &mut doc,
        &mut history,
        group,
        [0.0, 0.0, 80.0, 40.0],
        "DefaultCopied",
    );
    assert!(
        doc.node(copied_label)
            .unwrap()
            .data
            .get("overrideKey")
            .is_none()
    );
    let shared_key = copied_label;

    // External master OUTSIDE `group` whose child has explicit `overrideKey == shared_key`.
    let (ext_sym, ext_label) = create_text_component(
        &mut doc,
        &mut history,
        page,
        [0.0, 200.0, 80.0, 40.0],
        "DefaultExt",
    );
    apply_field(&mut doc, ext_label, "overrideKey", shared_key.to_val());

    let inst_of_ext = instantiate(&mut doc, &mut history, ext_sym, group, [100.0, 0.0]);
    set_chars(
        &mut doc,
        &mut history,
        inst_of_ext,
        &[shared_key],
        "KeepExtOverride",
    );

    let inst_of_copied = instantiate(&mut doc, &mut history, copied_sym, group, [200.0, 0.0]);
    set_chars(
        &mut doc,
        &mut history,
        inst_of_copied,
        &[shared_key],
        "KeepCopiedOverride",
    );

    // Mixed multi-segment case: `copied_outer` contains unkeyed `mid_inst -> ext_sym`.
    let copied_outer = create_component(
        &mut doc,
        &mut history,
        group,
        None,
        [0.0, 60.0, 100.0, 60.0],
    );
    let mid_inst = instantiate(&mut doc, &mut history, ext_sym, copied_outer, [0.0, 0.0]);
    let inst_outer = instantiate(&mut doc, &mut history, copied_outer, group, [120.0, 60.0]);
    set_chars(
        &mut doc,
        &mut history,
        inst_outer,
        &[mid_inst, shared_key],
        "MixedDeepOverride",
    );

    let dup_group = duplicate(&mut doc, &mut history, group, [0.0, 300.0]);

    let dup_kids = doc.children(dup_group);
    let find_inst = |sym: Guid| {
        dup_kids
            .iter()
            .copied()
            .find(|&id| {
                doc.node(id).unwrap().kind == "INSTANCE"
                    && symbol_id(&doc.node(id).unwrap().data) == Some(sym)
            })
            .unwrap()
    };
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
        .unwrap();
    let dup_copied_label = doc.children(dup_copied_sym)[0];
    let dup_copied_outer = dup_kids
        .iter()
        .copied()
        .find(|&id| doc.node(id).unwrap().kind == "SYMBOL" && id != dup_copied_sym)
        .unwrap();
    let dup_mid_inst = doc.children(dup_copied_outer)[0];

    assert_eq!(
        resolved_text_at(&doc, &[find_inst(ext_sym), shared_key]).as_deref(),
        Some("KeepExtOverride"),
        "instance keeping external master must preserve external override key"
    );
    assert_eq!(
        resolved_text_at(&doc, &[find_inst(dup_copied_sym), dup_copied_label]).as_deref(),
        Some("KeepCopiedOverride")
    );
    assert_eq!(
        resolved_text_at(
            &doc,
            &[find_inst(dup_copied_outer), dup_mid_inst, shared_key]
        )
        .as_deref(),
        Some("MixedDeepOverride"),
        "mixed copied->external guidPath must remap segment 0 and preserve segment 1"
    );
}

/// Deleting a component referenced inside an instance whose expansion exceeds
/// `MAX_RESOLVED_NODES` must not silently allow deletion because traversal stopped at the cap.
#[test]
fn deleting_component_referenced_past_resolved_node_cap_rejects_atomically() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let heavy_root = build_fanout_chain(&mut doc, &mut history, page, 17);
    let tail_target_sym =
        create_component(&mut doc, &mut history, page, None, [60.0, 60.0, 40.0, 40.0]);
    let prop_id = Guid(973, 1);
    let fx = NestedSwapFixture::with_swap_prop(
        &mut doc,
        &mut history,
        page,
        "Fallback",
        prop_id,
        "TailIcon",
        Some(heavy_root),
    );

    let outer_inst = instantiate(&mut doc, &mut history, fx.outer_sym, page, [0.0, 160.0]);
    let mid_key = doc.node(fx.mid_inst).unwrap().override_key();
    apply_field(
        &mut doc,
        outer_inst,
        "symbolData",
        symbol_data(
            fx.outer_sym,
            vec![prop_assign_override(
                &[mid_key],
                vec![swap_prop_assignment(prop_id, tail_target_sym)],
            )],
        ),
    );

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

    delete_nodes(&mut doc, &mut history, &[outer_inst, tail_target_sym]);
    assert!(doc.node(tail_target_sym).is_none());
}

/// When a copied component's property definition links via `parentPropDefId` to an external
/// (uncopied) definition whose `initialValue` still points to the original target component,
/// duplicating the container keeps deeper overrides addressed to the original target master.
#[test]
fn duplicate_group_preserves_deep_override_when_linked_default_stays_external() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let (fallback_sym, _) = create_text_component(
        &mut doc,
        &mut history,
        page,
        [0.0, 0.0, 40.0, 40.0],
        "Fallback",
    );
    let ext_holder = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 60.0, 80.0, 40.0],
    );
    let group = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 120.0, 320.0, 140.0],
    );
    let (copied_leaf_sym, leaf_label) = create_text_component(
        &mut doc,
        &mut history,
        group,
        [0.0, 0.0, 60.0, 40.0],
        "DefaultLeaf",
    );
    let copied_outer_sym =
        create_component(&mut doc, &mut history, group, None, [80.0, 0.0, 80.0, 60.0]);
    assert!(
        doc.node(leaf_label)
            .unwrap()
            .data
            .get("overrideKey")
            .is_none()
    );
    let slot_inst = instantiate(
        &mut doc,
        &mut history,
        fallback_sym,
        copied_outer_sym,
        [0.0, 0.0],
    );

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
        Val::Arr(vec![inherited_prop_def(
            child_def_id,
            Some("Icon"),
            Some("INSTANCE_SWAP"),
            parent_def_id,
        )]),
    );
    prop_txn.set_field(slot_inst, "componentPropRefs", swap_prop_ref(child_def_id));
    doc.apply_txn(&prop_txn).unwrap();

    let outer_inst = instantiate(
        &mut doc,
        &mut history,
        copied_outer_sym,
        group,
        [180.0, 0.0],
    );
    set_chars(
        &mut doc,
        &mut history,
        outer_inst,
        &[slot_inst, leaf_label],
        "DeepFromLinkedDefault",
    );
    assert_eq!(
        resolved_texts(&doc, outer_inst),
        vec!["DeepFromLinkedDefault"]
    );

    let dup_group = duplicate(&mut doc, &mut history, group, [0.0, 200.0]);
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

/// An unrelated override (scalar property or unrelated `componentPropAssignments`) on a nested
/// instance inside an external master must not reclassify the nested instance's uncopied swap
/// assignment or default as copied.
#[test]
fn duplicate_group_unrelated_override_does_not_reclassify_nested_swap() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let fx = NestedSwapFixture::new(&mut doc, &mut history, page, "Fallback", None);

    let group = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 120.0, 320.0, 140.0],
    );
    let (copied_leaf_sym, leaf_label) = create_text_component(
        &mut doc,
        &mut history,
        group,
        [0.0, 0.0, 60.0, 40.0],
        "DefaultLeaf",
    );

    let slot_prop = Guid(975, 1);
    let other_prop = Guid(975, 2);
    let mut setup = Txn::new("wire external nested swap prop");
    setup.set_field(
        fx.inner_sym,
        "componentPropDefs",
        Val::Arr(vec![
            swap_prop_def(slot_prop, "SlotIcon", fx.fallback_sym),
            swap_prop_def(other_prop, "UnusedIcon", fx.fallback_sym),
        ]),
    );
    setup.set_field(fx.slot_inst, "componentPropRefs", swap_prop_ref(slot_prop));
    setup.set_field(
        fx.mid_inst,
        "componentPropAssignments",
        Val::Arr(vec![swap_prop_assignment(slot_prop, copied_leaf_sym)]),
    );
    doc.apply_txn(&setup).unwrap();

    // Case 1: unrelated opacity override on `[mid_inst]` + deeper override on `[mid, slot, leaf]`.
    let outer_inst_opacity = instantiate(&mut doc, &mut history, fx.outer_sym, group, [80.0, 0.0]);
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetInstanceOverride {
            fields: None,
            instance: outer_inst_opacity,
            override_path: vec![fx.mid_inst],
            characters: None,
            visible: None,
            fill_hex: None,
            opacity: Some(0.5),
        }],
    );
    set_chars(
        &mut doc,
        &mut history,
        outer_inst_opacity,
        &[fx.mid_inst, fx.slot_inst, leaf_label],
        "DeepWithOpacity",
    );

    // Case 2: unrelated `other_prop` assignment on `[mid_inst]` + deeper override.
    let outer_inst_other_prop =
        instantiate(&mut doc, &mut history, fx.outer_sym, group, [180.0, 0.0]);
    apply_field(
        &mut doc,
        outer_inst_other_prop,
        "symbolData",
        symbol_data(
            fx.outer_sym,
            vec![
                prop_assign_override(
                    &[fx.mid_inst],
                    vec![swap_prop_assignment(other_prop, copied_leaf_sym)],
                ),
                text_override(
                    &[fx.mid_inst, fx.slot_inst, leaf_label],
                    "DeepWithOtherProp",
                ),
            ],
        ),
    );

    assert_eq!(
        resolved_texts(&doc, outer_inst_opacity),
        vec!["DeepWithOpacity"]
    );
    assert_eq!(
        resolved_texts(&doc, outer_inst_other_prop),
        vec!["DeepWithOtherProp"]
    );

    let dup_group = duplicate(&mut doc, &mut history, group, [0.0, 200.0]);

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

/// Deleting or demoting a referenced `SYMBOL` or a component owning an inherited
/// `parentPropDefId` definition — via `DeleteNode`, standalone `PatchRaw`, combined
/// `[PatchRaw, DeleteNode]` batches, or raw `Txn` — must reject atomically.
#[test]
fn deleting_or_demoting_symbol_or_parent_prop_def_rejects_atomically() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let (target_sym, target_txt) = create_text_component(
        &mut doc,
        &mut history,
        page,
        [0.0, 0.0, 40.0, 40.0],
        "InheritedIcon",
    );
    let (fallback_sym, _) = create_text_component(
        &mut doc,
        &mut history,
        page,
        [50.0, 0.0, 40.0, 40.0],
        "Fallback",
    );
    let owner_sym = create_component(&mut doc, &mut history, page, None, [100.0, 0.0, 60.0, 60.0]);
    let child_sym = create_component(&mut doc, &mut history, page, None, [180.0, 0.0, 60.0, 60.0]);
    let slot_inst = instantiate(&mut doc, &mut history, fallback_sym, child_sym, [0.0, 0.0]);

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
        Val::Arr(vec![inherited_prop_def(
            child_def,
            Some("Icon"),
            Some("INSTANCE_SWAP"),
            parent_def,
        )]),
    );
    seed.set_field(slot_inst, "componentPropRefs", swap_prop_ref(child_def));
    doc.apply_txn(&seed).unwrap();

    let inst = instantiate(&mut doc, &mut history, child_sym, page, [260.0, 0.0]);
    assert_eq!(resolved_texts(&doc, inst), vec!["InheritedIcon"]);

    // 1. Pure DeleteNode(owner_sym) rejects atomically while child_sym inherits parentPropDefId.
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode { target: owner_sym }],
        "property definition",
    );
    assert_eq!(resolved_texts(&doc, inst), vec!["InheritedIcon"]);

    // Assign target_sym explicitly as well, then verify PatchRaw and raw Txn bypass guards.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: "Icon".into(),
            val: ComponentPropVal::InstanceSwap(target_sym),
        }],
    );

    // 2. Raw Txn: Modify(target_sym.type = FRAME) + Delete(target_sym subtree) must reject.
    let mut raw_demote_delete = Txn::new("bypass symbol delete guard");
    raw_demote_delete.set_field(target_sym, "type", Val::Enum(intern("FRAME")));
    raw_demote_delete.delete_node(target_txt);
    raw_demote_delete.delete_node(target_sym);
    let err = doc
        .apply_txn(&raw_demote_delete)
        .expect_err("Modify(type=FRAME) + Delete must not bypass deleted_symbols guard");
    assert!(err.to_string().contains("component master"), "got: {err}");
    assert!(doc.node(target_sym).is_some());

    // 3. Batch [PatchRaw(type=FRAME), DeleteNode] and standalone PatchRaw(type=FRAME) must reject.
    let demote_target_op: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": target_sym.to_string(),
        "set": { "type": "FRAME" }
    }))
    .unwrap();
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[
            demote_target_op.clone(),
            EditOp::DeleteNode { target: target_sym },
        ],
        "component master",
    );
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[demote_target_op],
        "component master",
    );

    // 4. PatchRaw(unset componentPropDefs) standalone, batched with DeleteNode, raw Txn, and
    // overwriting componentPropDefs with [] must all reject atomically.
    let unset_defs_op: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": owner_sym.to_string(),
        "set": {},
        "unset": ["componentPropDefs"]
    }))
    .unwrap();
    assert_atomic_err(
        &mut doc,
        &mut history,
        std::slice::from_ref(&unset_defs_op),
        "property definition",
    );
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[unset_defs_op, EditOp::DeleteNode { target: owner_sym }],
        "property definition",
    );

    let mut raw_unset_del = Txn::new("bypass prop def guard");
    raw_unset_del.unset_field(owner_sym, "componentPropDefs");
    raw_unset_del.delete_node(owner_sym);
    let err = doc
        .apply_txn(&raw_unset_del)
        .expect_err("Modify(unset componentPropDefs) + Delete must reject");
    assert!(
        err.to_string().contains("property definition"),
        "got: {err}"
    );

    let clear_defs_op: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": owner_sym.to_string(),
        "set": { "componentPropDefs": [] }
    }))
    .unwrap();
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[clear_defs_op],
        "property definition",
    );

    // 5. Co-deleting inst, child_sym, and owner_sym succeeds atomically.
    delete_nodes(&mut doc, &mut history, &[inst, child_sym, owner_sym]);
    assert!(doc.node(owner_sym).is_none());
}

/// Duplicating a group containing an instance whose override entry carries a nested
/// `symbolOverrides` list preserves enclosing swap overrides from the outer instance so the
/// nested path resolves against the swapped copied master.
#[test]
fn duplicate_group_preserves_enclosing_swap_in_nested_override_list() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let fx = NestedSwapFixture::new(&mut doc, &mut history, page, "Fallback", None);

    let group = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 120.0, 260.0, 120.0],
    );
    let (copied_leaf_sym, leaf_label) = create_text_component(
        &mut doc,
        &mut history,
        group,
        [0.0, 0.0, 60.0, 40.0],
        "DefaultLeaf",
    );
    assert!(
        doc.node(leaf_label)
            .unwrap()
            .data
            .get("overrideKey")
            .is_none()
    );
    let outer_inst = instantiate(&mut doc, &mut history, fx.outer_sym, group, [100.0, 0.0]);

    // Enclosing swap on `[mid_inst, slot_inst] -> copied_leaf_sym` plus a nested
    // `symbolData.symbolOverrides` list inside `[mid_inst]` targeting `[slot_inst, leaf_label]`.
    apply_field(
        &mut doc,
        outer_inst,
        "symbolData",
        symbol_data(
            fx.outer_sym,
            vec![
                swap_override(&[fx.mid_inst, fx.slot_inst], copied_leaf_sym),
                override_entry(
                    &[fx.mid_inst],
                    &[(
                        "symbolData",
                        Val::Obj(Obj::from([(
                            "symbolOverrides",
                            Val::Arr(vec![text_override(
                                &[fx.slot_inst, leaf_label],
                                "ViaNestedList",
                            )]),
                        )])),
                    )],
                ),
            ],
        ),
    );
    assert_eq!(resolved_texts(&doc, outer_inst), vec!["ViaNestedList"]);

    let dup_group = duplicate(&mut doc, &mut history, group, [0.0, 200.0]);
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
