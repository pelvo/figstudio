//! Regression tests for PR #90 round-9 review findings (#6146410045).

use std::path::PathBuf;

use figstudio_fig::clipboard::{encode_subset_kiwi, paste_kiwi_into};
use figstudio_fig::edit::{EditOp, History, Txn, execute_edit_ops};
use figstudio_fig::resolve::{resolve_instance, symbol_id};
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

fn text_prop_def(def_id: Guid, name: &str, default_text: &str) -> Val {
    Val::Obj(Obj::from([
        ("id", def_id.to_val()),
        ("name", Val::Str(name.into())),
        ("type", Val::Enum(intern("TEXT"))),
        (
            "initialValue",
            Val::Obj(Obj::from([(
                "textValue",
                Val::Obj(Obj::from([("characters", Val::Str(default_text.into()))])),
            )])),
        ),
    ]))
}

fn text_prop_assignment(def_id: Guid, text: &str) -> Val {
    Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        (
            "value",
            Val::Obj(Obj::from([(
                "textValue",
                Val::Obj(Obj::from([("characters", Val::Str(text.into()))])),
            )])),
        ),
    ]))
}

fn text_prop_ref(def_id: Guid) -> Val {
    Val::Arr(vec![Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        ("componentPropNodeField", Val::Enum(intern("TEXT_DATA"))),
    ]))])
}

fn swap_prop_def(def_id: Guid, name: &str, default_sym: Guid) -> Val {
    Val::Obj(Obj::from([
        ("id", def_id.to_val()),
        ("name", Val::Str(name.into())),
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

/// Claim (A): pasting the same instance twice into a target document so the second paste reuses
/// the keyed master imported by the first paste must carry the property-definition mapping so
/// non-default component property assignments survive on both copies.
#[test]
fn repeated_paste_reusing_imported_master_preserves_non_default_component_properties() {
    let (mut src, src_page, mut src_hist) = open_doc("structure.fig");

    let master = create_shape(
        &mut src,
        &mut src_hist,
        "FRAME",
        src_page,
        [0.0, 0.0, 140.0, 44.0],
    );
    let label = create_text(&mut src, &mut src_hist, master, "DefaultLabel");
    run_ops(
        &mut src,
        &mut src_hist,
        &[EditOp::CreateComponent { frame: master }],
    );

    let prop_id = Guid(970, 1);
    let mut setup = Txn::new("seed keyed master prop");
    setup.set_field(master, "key", Val::Str("shared-card-key-r9".into()));
    setup.set_field(
        master,
        "componentPropDefs",
        Val::Arr(vec![text_prop_def(prop_id, "Label", "DefaultLabel")]),
    );
    setup.set_field(label, "componentPropRefs", text_prop_ref(prop_id));
    src.apply_txn(&setup).unwrap();

    let src_inst = run_ops(
        &mut src,
        &mut src_hist,
        &[EditOp::InstantiateComponent {
            symbol: master,
            parent: src_page,
            x: 180.0,
            y: 0.0,
        }],
    )[0];
    let mut assign = Txn::new("assign non-default label");
    assign.set_field(
        src_inst,
        "componentPropAssignments",
        Val::Arr(vec![text_prop_assignment(prop_id, "CustomLabel")]),
    );
    src.apply_txn(&assign).unwrap();
    assert_eq!(resolved_texts(&src, src_inst), vec!["CustomLabel"]);

    let kiwi = encode_subset_kiwi(&src, &[src_inst], 1, "src-file").unwrap();

    let (mut dst, dst_page, mut dst_hist) = open_doc("stacks_wrap.fig");
    let (txn1, roots1) = paste_kiwi_into(&dst, &kiwi, dst_page, (0.0, 0.0)).unwrap();
    dst_hist.execute(&mut dst, txn1).unwrap();
    let paste1 = roots1[0];
    let master_after_1 = symbol_id(&dst.node(paste1).unwrap().data).unwrap();

    let (txn2, roots2) = paste_kiwi_into(&dst, &kiwi, dst_page, (0.0, 80.0)).unwrap();
    dst_hist.execute(&mut dst, txn2).unwrap();
    let paste2 = roots2[0];
    let master_after_2 = symbol_id(&dst.node(paste2).unwrap().data).unwrap();

    assert_eq!(
        master_after_2, master_after_1,
        "second paste should reuse the unambiguous imported master"
    );
    assert_eq!(resolved_texts(&dst, paste1), vec!["CustomLabel"]);
    assert_eq!(
        resolved_texts(&dst, paste2),
        vec!["CustomLabel"],
        "second paste reusing imported master must preserve non-default property assignment"
    );
}

/// Claim (A, ambiguity): when a reused candidate master has ambiguous `componentPropDefs`
/// (same type and name, no distinguishing ID or binding), paste must import a fresh master
/// instead of reusing and dropping/misbinding assignments.
#[test]
fn repeated_paste_with_ambiguous_prop_defs_imports_fresh_master() {
    let (mut src, src_page, mut src_hist) = open_doc("structure.fig");

    let master = create_shape(
        &mut src,
        &mut src_hist,
        "FRAME",
        src_page,
        [0.0, 0.0, 140.0, 44.0],
    );
    let _label = create_text(&mut src, &mut src_hist, master, "Static");
    run_ops(
        &mut src,
        &mut src_hist,
        &[EditOp::CreateComponent { frame: master }],
    );

    let prop_a = Guid(971, 1);
    let prop_b = Guid(971, 2);
    let mut setup = Txn::new("seed ambiguous unbound props");
    setup.set_field(master, "key", Val::Str("ambig-card-key-r9".into()));
    setup.set_field(
        master,
        "componentPropDefs",
        Val::Arr(vec![
            text_prop_def(prop_a, "Note", "A"),
            text_prop_def(prop_b, "Note", "B"),
        ]),
    );
    src.apply_txn(&setup).unwrap();

    let src_inst = run_ops(
        &mut src,
        &mut src_hist,
        &[EditOp::InstantiateComponent {
            symbol: master,
            parent: src_page,
            x: 180.0,
            y: 0.0,
        }],
    )[0];
    let mut assign = Txn::new("assign ambiguous props");
    assign.set_field(
        src_inst,
        "componentPropAssignments",
        Val::Arr(vec![text_prop_assignment(prop_b, "OverrideB")]),
    );
    src.apply_txn(&assign).unwrap();

    let kiwi = encode_subset_kiwi(&src, &[src_inst], 1, "src-file").unwrap();

    let (mut dst, dst_page, mut dst_hist) = open_doc("stacks_wrap.fig");
    let (txn1, roots1) = paste_kiwi_into(&dst, &kiwi, dst_page, (0.0, 0.0)).unwrap();
    dst_hist.execute(&mut dst, txn1).unwrap();
    let paste1 = roots1[0];
    let master1 = symbol_id(&dst.node(paste1).unwrap().data).unwrap();

    let (txn2, roots2) = paste_kiwi_into(&dst, &kiwi, dst_page, (0.0, 80.0)).unwrap();
    dst_hist.execute(&mut dst, txn2).unwrap();
    let paste2 = roots2[0];
    let master2 = symbol_id(&dst.node(paste2).unwrap().data).unwrap();

    assert_ne!(
        master2, master1,
        "ambiguous componentPropDefs mapping must import a fresh master instead of guessing"
    );
    let master2_def_ids: Vec<Guid> = dst
        .node(master2)
        .unwrap()
        .data
        .get("componentPropDefs")
        .unwrap()
        .items()
        .iter()
        .filter_map(|d| d.get("id").and_then(Val::as_guid))
        .collect();
    let paste2_assigned_id = dst
        .node(paste2)
        .unwrap()
        .data
        .get("componentPropAssignments")
        .unwrap()
        .items()[0]
        .get("defID")
        .and_then(Val::as_guid)
        .unwrap();
    assert!(
        master2_def_ids.contains(&paste2_assigned_id),
        "pasted assignment defID must match a definition on the freshly imported master"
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
