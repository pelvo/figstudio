//! Regression tests for PR #90 round-8 review findings (#6143613867).

use std::path::PathBuf;

use figstudio_fig::edit::{EditOp, History, Txn, execute_edit_ops};
use figstudio_fig::resolve::{InstancePath, resolve_instance, resolve_path, symbol_id};
use figstudio_fig::{Document, Guid, Obj, Val, intern};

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

fn swap_prop_def(def_id: Guid, default_sym: Guid) -> Val {
    Val::Obj(Obj::from([
        ("id", def_id.to_val()),
        ("name", Val::Str("Icon".into())),
        ("type", Val::Enum(intern("INSTANCE_SWAP"))),
        (
            "initialValue",
            Val::Obj(Obj::from([("guidValue", default_sym.to_val())])),
        ),
    ]))
}

fn swap_prop_assignment(def_id: Guid, target_sym: Guid) -> Val {
    Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        (
            "value",
            Val::Obj(Obj::from([("guidValue", target_sym.to_val())])),
        ),
    ]))
}

fn swap_prop_ref(def_id: Guid) -> Val {
    Val::Arr(vec![Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        (
            "componentPropNodeField",
            Val::Enum(intern("OVERRIDDEN_SYMBOL_ID")),
        ),
    ]))])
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

fn resolved_texts(doc: &Document, instance: Guid) -> Vec<String> {
    let walk = resolve_instance(doc, instance).unwrap();
    assert_eq!(
        walk.skipped_instances, 0,
        "instance {instance} must expand without missing components"
    );
    walk.nodes
        .iter()
        .filter_map(|n| {
            n.data
                .path(&["textData", "characters"])
                .and_then(Val::as_str)
                .map(str::to_owned)
        })
        .collect()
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
        Val::Arr(vec![swap_prop_def(prop_id, fallback_sym)]),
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
        Val::Arr(vec![swap_prop_def(parent_def_id, comp_b)]),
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

/// Claim (D): `save_copy_checked` (both eager and lazy) must stage new files with owner-only
/// Unix permissions (`0600`) and preserve existing destination permissions on overwrite.
#[cfg(unix)]
#[test]
fn save_copy_checked_stages_owner_only_on_unix_and_preserves_existing_permissions() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src.fig");
    std::fs::copy(fixture("structure.fig"), &src).unwrap();

    // Eager save_copy_checked fresh destination must be 0600.
    let eager_doc = Document::open(&src).unwrap();
    let eager_out = dir.path().join("eager_fresh.fig");
    eager_doc
        .save_copy_checked(Some(&src), &eager_out, false, true)
        .unwrap();
    let eager_mode = std::fs::metadata(&eager_out).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        eager_mode, 0o600,
        "eager save_copy_checked must create owner-only 0600 file, got {:04o}",
        eager_mode
    );

    // Lazy save_copy_checked fresh destination must also be 0600.
    let lazy_doc = Document::open_lazy(&src).unwrap();
    let lazy_out = dir.path().join("lazy_fresh.fig");
    lazy_doc
        .save_copy_checked(Some(&src), &lazy_out, false, true)
        .unwrap();
    let lazy_mode = std::fs::metadata(&lazy_out).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        lazy_mode, 0o600,
        "lazy save_copy_checked must create owner-only 0600 file, got {:04o}",
        lazy_mode
    );

    // Overwriting an existing 0640 destination preserves 0640.
    std::fs::set_permissions(&eager_out, std::fs::Permissions::from_mode(0o640)).unwrap();
    eager_doc
        .save_copy_checked(Some(&src), &eager_out, true, true)
        .unwrap();
    let kept_mode = std::fs::metadata(&eager_out).unwrap().permissions().mode() & 0o777;
    assert_eq!(kept_mode, 0o640);
    assert!(Document::open(&eager_out).is_ok());

    // No-overwrite refusal still holds atomically.
    assert!(
        eager_doc
            .save_copy_checked(Some(&src), &eager_out, false, true)
            .is_err()
    );
}
