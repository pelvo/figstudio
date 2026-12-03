//! Round-10 PR #90 regressions:
//! - B1: deleting a node owning a `parentPropDefId` inherited by a surviving component rejects.
//! - B2: scoped duplication keeps enclosing `Overrides` swaps when remapping nested override lists.
//! - B3: clipboard export collects modern `varValue.value.symbolIdValue.guid` swap targets.
//! - B4: `SetComponentProperty(InstanceSwap)` validates the target resolves to a `SYMBOL`.
//! - F3: contiguous `NodePatch::Delete` runs preserve exact node order on undo/redo.
//! - F7: `decode_clipboard_html` reads `data-figstudio-images` only from its attribute.
//! - F10: `WRAP` + `HUG` convergence checks row-partition agreement across sub-epsilon shifts.
//! - F11: `SetAutoLayout` in `GRID` mode writes `gridColumnGap`/`gridRowGap`.
//! - F13: unrelated `FIXED` explicit grids do not block sibling layout edits, while touched or
//!   resized explicit grids still reject atomically.
//! - F14: repeated paste checks nested dependency references before reusing an existing master.

use std::path::PathBuf;

use figstudio_fig::clipboard::{decode_clipboard_html, encode_clipboard_html};
use figstudio_fig::edit::autolayout::apply_auto_layout_to_doc;
use figstudio_fig::edit::instances::ComponentPropVal;
use figstudio_fig::edit::{EditOp, History, Txn, execute_edit_ops, execute_paste_html};
use figstudio_fig::resolve::resolve_instance;
use figstudio_fig::{Document, Guid, Obj, Val, intern};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn open_doc(name: &str) -> (Document, Guid, History) {
    let doc = Document::open(fixture(name)).unwrap();
    let page = doc.pages[0];
    (doc, page, History::new(64))
}

fn run_ops(doc: &mut Document, history: &mut History, ops: &[EditOp]) -> Vec<Guid> {
    let (report, _) = execute_edit_ops(doc, history, ops, Some("test"), None, false).unwrap();
    assert!(report.applied);
    report.created_ids
}

fn create_shape(
    doc: &mut Document,
    history: &mut History,
    kind: &str,
    parent: Guid,
    rect: [f64; 4],
) -> Guid {
    run_ops(
        doc,
        history,
        &[EditOp::CreateShape {
            id: None,
            kind: kind.into(),
            parent,
            name: None,
            x: rect[0],
            y: rect[1],
            width: rect[2],
            height: rect[3],
            fill_hex: Some("#ffffff".into()),
            corner_radius: 0.0,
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
            font_size: 14.0,
            fill_hex: "#111827".into(),
        }],
    )[0]
}

fn assert_atomic_err(doc: &mut Document, history: &mut History, ops: &[EditOp], needle: &str) {
    let before_rev = doc.revision;
    let before_nodes = doc.nodes.len();
    let before_undo = history.undo_len();
    let err = execute_edit_ops(doc, history, ops, Some("bad"), None, false)
        .expect_err("expected operation to fail atomically");
    let msg = err.to_string();
    assert!(
        msg.contains(needle),
        "expected error containing {needle:?}, got {msg:?}"
    );
    assert_eq!(doc.revision, before_rev);
    assert_eq!(doc.nodes.len(), before_nodes);
    assert_eq!(history.undo_len(), before_undo);
}

fn pos_of(doc: &Document, id: Guid) -> (f64, f64) {
    let n = doc.node(id).unwrap();
    let x = f64::from(
        n.data
            .path(&["transform", "m02"])
            .and_then(Val::as_f32)
            .unwrap(),
    );
    let y = f64::from(
        n.data
            .path(&["transform", "m12"])
            .and_then(Val::as_f32)
            .unwrap(),
    );
    (x, y)
}

fn size_of(doc: &Document, id: Guid) -> (f64, f64) {
    let n = doc.node(id).unwrap();
    let w = f64::from(n.data.path(&["size", "x"]).and_then(Val::as_f32).unwrap());
    let h = f64::from(n.data.path(&["size", "y"]).and_then(Val::as_f32).unwrap());
    (w, h)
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
    walk.nodes
        .iter()
        .filter(|r| r.data.text("type") == Some("TEXT"))
        .filter_map(|r| {
            r.data
                .path(&["textData", "characters"])
                .and_then(Val::as_str)
                .map(str::to_owned)
        })
        .collect()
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

/// B3: clipboard dependency collection must include modern `varValue.value.symbolIdValue.guid`
/// component swap targets even when they are the sole reference to the master.
#[test]
fn clipboard_export_collects_modern_symbol_id_value_swap_target() {
    let (mut src_doc, src_page, mut src_hist) = open_doc("structure.fig");

    let fallback_sym = create_shape(
        &mut src_doc,
        &mut src_hist,
        "FRAME",
        src_page,
        [0.0, 0.0, 40.0, 40.0],
    );
    let _fallback_txt = create_text(&mut src_doc, &mut src_hist, fallback_sym, "Fallback");
    let target_sym = create_shape(
        &mut src_doc,
        &mut src_hist,
        "FRAME",
        src_page,
        [60.0, 0.0, 40.0, 40.0],
    );
    let _target_txt = create_text(&mut src_doc, &mut src_hist, target_sym, "ModernSwapTarget");
    let outer_sym = create_shape(
        &mut src_doc,
        &mut src_hist,
        "FRAME",
        src_page,
        [120.0, 0.0, 80.0, 60.0],
    );
    run_ops(
        &mut src_doc,
        &mut src_hist,
        &[
            EditOp::CreateComponent {
                frame: fallback_sym,
            },
            EditOp::CreateComponent { frame: target_sym },
            EditOp::CreateComponent { frame: outer_sym },
        ],
    );

    let slot_inst = run_ops(
        &mut src_doc,
        &mut src_hist,
        &[EditOp::InstantiateComponent {
            symbol: fallback_sym,
            parent: outer_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];

    let swap_def = Guid(981, 1);
    let mut wire = Txn::new("wire modern symbolIdValue swap");
    wire.set_field(
        outer_sym,
        "componentPropDefs",
        Val::Arr(vec![swap_prop_def(swap_def, "Icon", fallback_sym)]),
    );
    wire.set_field(slot_inst, "componentPropRefs", swap_prop_ref(swap_def));
    src_doc.apply_txn(&wire).unwrap();

    let outer_inst = run_ops(
        &mut src_doc,
        &mut src_hist,
        &[EditOp::InstantiateComponent {
            symbol: outer_sym,
            parent: src_page,
            x: 220.0,
            y: 0.0,
        }],
    )[0];

    // Store the swap ONLY via modern `varValue.value.symbolIdValue.guid`.
    let mut assign = Txn::new("set modern varValue.value.symbolIdValue.guid assignment");
    assign.set_field(
        outer_inst,
        "componentPropAssignments",
        Val::Arr(vec![Val::Obj(Obj::from([
            ("defID", swap_def.to_val()),
            (
                "varValue",
                Val::Obj(Obj::from([(
                    "value",
                    Val::Obj(Obj::from([(
                        "symbolIdValue",
                        Val::Obj(Obj::from([("guid", target_sym.to_val())])),
                    )])),
                )])),
            ),
        ]))]),
    );
    src_doc.apply_txn(&assign).unwrap();
    assert_eq!(
        resolved_texts(&src_doc, outer_inst),
        vec!["ModernSwapTarget"]
    );

    let html = encode_clipboard_html(&src_doc, &[outer_inst], 1, None, None).unwrap();
    let (mut dst_doc, dst_page, mut dst_hist) = open_doc("structure.fig");
    let (pasted, _) =
        execute_paste_html(&mut dst_doc, &mut dst_hist, &html, dst_page, (0.0, 0.0)).unwrap();
    assert_eq!(pasted.len(), 1);
    assert_eq!(
        resolved_texts(&dst_doc, pasted[0]),
        vec!["ModernSwapTarget"],
        "cross-document paste must include the modern symbolIdValue.guid swap master"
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

/// F7: an image-free clipboard export whose layer name contains the `(figstudio-images)` marker
/// pair must decode cleanly because images are read only from `data-figstudio-images`.
#[test]
fn clipboard_decode_ignores_images_marker_in_layer_name() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let rect = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [0.0, 0.0, 40.0, 40.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Rename {
            target: rect,
            name: "Note <!--(figstudio-images)not-base64(/figstudio-images)--> end".into(),
        }],
    );

    let html = encode_clipboard_html(&doc, &[rect], 1, None, None).unwrap();
    assert!(!html.contains("data-figstudio-images="));
    let payload = decode_clipboard_html(&html)
        .expect("image marker inside escaped display label must not break clipboard decode");
    assert!(payload.images.is_empty());
}

/// F10: a `WRAP` + `HUG` container whose allocated width shifts by `<= 1e-3` across a row-split
/// boundary must converge on the same row partition for both HUG measurement and child placement.
#[test]
fn autolayout_wrap_hug_converges_on_same_row_partition_across_sub_epsilon_width_shift() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");

    // Outer HORIZONTAL FIXED frame of width 199.9994 (no padding) with one FILL wrapped child
    // whose initial width is 200.0 (difference 0.0006 <= 1e-3). Two 100.00025-wide items sum to
    // 200.0005, which fits on 1 row at width 200.0 (200.0005 <= 200.001) but splits into 2 rows
    // at allocated width 199.9994 (200.0005 > 200.0004).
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
    assert!(
        y2 > y1 + 30.0,
        "expected item2 to wrap onto row 2 (y1={y1}, y2={y2})"
    );
    assert!(
        (wrap_h - 90.0).abs() < 1e-2,
        "wrapped HUG height must match 2 rows (40 + 10 + 40 = 90), got {wrap_h}"
    );
}

/// F11: `SetAutoLayout` in `GRID` mode must write `gridColumnGap` and `gridRowGap` so the grid
/// solver applies visible spacing.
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
    let c0 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0.0, 0.0, 40.0, 30.0],
    );
    let c1 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0.0, 0.0, 40.0, 30.0],
    );
    let c2 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0.0, 0.0, 40.0, 30.0],
    );
    let c3 = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        grid,
        [0.0, 0.0, 40.0, 30.0],
    );

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayout {
            target: grid,
            mode: "GRID".into(),
            spacing: Some(16.0),
            counter_spacing: Some(12.0),
            padding: Some([0.0, 0.0, 0.0, 0.0]),
            primary_sizing: Some("HUG".into()),
            counter_sizing: Some("HUG".into()),
            primary_align: None,
            counter_align: None,
            wrap: None,
        }],
    );

    assert_eq!(pos_of(&doc, c0), (0.0, 0.0));
    assert_eq!(pos_of(&doc, c1), (56.0, 0.0));
    assert_eq!(pos_of(&doc, c2), (0.0, 42.0));
    assert_eq!(pos_of(&doc, c3), (56.0, 42.0));
    assert_eq!(size_of(&doc, grid), (96.0, 72.0));
}

/// F13: an untouched `FIXED`-size explicit `GRID` (whether a flow sibling or under an `ABSOLUTE`
/// sibling) must not block normal sibling edits under a shared Auto-Layout ancestor, while edits
/// that touch the grid's interior or resize the grid still reject atomically.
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
        &[EditOp::SetAutoLayout {
            target: shell,
            mode: "VERTICAL".into(),
            spacing: Some(10.0),
            counter_spacing: None,
            padding: Some([0.0, 0.0, 0.0, 0.0]),
            primary_sizing: Some("HUG".into()),
            counter_sizing: Some("FIXED".into()),
            primary_align: None,
            counter_align: None,
            wrap: None,
        }],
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
        [0.0, 0.0, 120.0, 80.0],
    );
    let abs_cell = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        abs_grid,
        [60.0, 0.0, 50.0, 30.0],
    );

    let col1 = Guid(983, 1);
    let col2 = Guid(983, 2);
    let make_cols = || {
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
        )]))
    };
    let mut seed = Txn::new("seed fixed explicit grids");
    seed.modify(
        grid,
        Obj::from([
            ("stackMode", Val::Enum(intern("GRID"))),
            ("stackPrimarySizing", Val::Enum(intern("FIXED"))),
            ("stackCounterSizing", Val::Enum(intern("FIXED"))),
            ("gridColumns", make_cols()),
        ]),
        Vec::new(),
    );
    seed.set_field(cell, "gridColumnAnchor", col2.to_val());
    seed.set_field(abs_wrap, "stackPositioning", Val::Enum(intern("ABSOLUTE")));
    seed.modify(
        abs_grid,
        Obj::from([
            ("stackMode", Val::Enum(intern("GRID"))),
            ("stackPrimarySizing", Val::Enum(intern("FIXED"))),
            ("stackCounterSizing", Val::Enum(intern("FIXED"))),
            ("gridColumns", make_cols()),
        ]),
        Vec::new(),
    );
    seed.set_field(abs_cell, "gridColumnAnchor", col2.to_val());
    doc.apply_txn(&seed).unwrap();

    // Resizing `header` repositions `grid` vertically without changing either grid's size or
    // touching their interiors -> must succeed and preserve imported cell positions.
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

    // Editing a child INSIDE `grid` must still reject atomically.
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

    // If `grid` is stretched by `shell` (so solving `shell` would resize `grid`), resizing
    // `shell` must still reject atomically rather than silently resizing an explicit grid.
    let mut stretch_grid = Txn::new("mark grid counter stretch");
    stretch_grid.set_field(grid, "stackChildAlignSelf", Val::Enum(intern("STRETCH")));
    doc.apply_txn(&stretch_grid).unwrap();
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

/// F14: repeated paste must not reuse an outer master whose nested component reference disagrees
/// with the final dependency mapping (e.g. when the nested master changed structurally and must be
/// imported fresh).
#[test]
fn repeated_paste_checks_nested_dependencies_before_reusing_master() {
    let (mut src_doc, src_page, mut src_hist) = open_doc("structure.fig");
    let src_inner = create_shape(
        &mut src_doc,
        &mut src_hist,
        "FRAME",
        src_page,
        [0.0, 0.0, 40.0, 40.0],
    );
    let src_badge = create_text(&mut src_doc, &mut src_hist, src_inner, "DefaultBadge");
    let _src_glyph = create_text(&mut src_doc, &mut src_hist, src_inner, "Glyph");
    let src_outer = create_shape(
        &mut src_doc,
        &mut src_hist,
        "FRAME",
        src_page,
        [60.0, 0.0, 80.0, 60.0],
    );
    run_ops(
        &mut src_doc,
        &mut src_hist,
        &[
            EditOp::CreateComponent { frame: src_inner },
            EditOp::CreateComponent { frame: src_outer },
        ],
    );
    let src_slot = run_ops(
        &mut src_doc,
        &mut src_hist,
        &[EditOp::InstantiateComponent {
            symbol: src_inner,
            parent: src_outer,
            x: 0.0,
            y: 0.0,
        }],
    )[0];
    let mut keys = Txn::new("assign keys on src masters");
    keys.set_field(src_inner, "key", Val::Str("shared-icon-key".into()));
    keys.set_field(src_outer, "key", Val::Str("shared-card-key".into()));
    keys.set_field(src_slot, "name", Val::Str("Slot".into()));
    src_doc.apply_txn(&keys).unwrap();

    let src_inst = run_ops(
        &mut src_doc,
        &mut src_hist,
        &[EditOp::InstantiateComponent {
            symbol: src_outer,
            parent: src_page,
            x: 160.0,
            y: 0.0,
        }],
    )[0];
    run_ops(
        &mut src_doc,
        &mut src_hist,
        &[EditOp::SetInstanceOverride {
            instance: src_inst,
            override_path: vec![src_slot, src_badge],
            characters: Some("UpdatedBadge".into()),
            visible: None,
            fill_hex: None,
            opacity: None,
        }],
    );

    // Target doc already contains an older `dst_outer` (`key = shared-card-key`) referencing an
    // incompatible 1-child `dst_inner` (`key = shared-icon-key`).
    let (mut dst_doc, dst_page, mut dst_hist) = open_doc("structure.fig");
    let dst_inner = create_shape(
        &mut dst_doc,
        &mut dst_hist,
        "FRAME",
        dst_page,
        [0.0, 0.0, 40.0, 40.0],
    );
    let _dst_old_txt = create_text(&mut dst_doc, &mut dst_hist, dst_inner, "OldIcon");
    let dst_outer = create_shape(
        &mut dst_doc,
        &mut dst_hist,
        "FRAME",
        dst_page,
        [60.0, 0.0, 80.0, 60.0],
    );
    run_ops(
        &mut dst_doc,
        &mut dst_hist,
        &[
            EditOp::CreateComponent { frame: dst_inner },
            EditOp::CreateComponent { frame: dst_outer },
        ],
    );
    let dst_slot = run_ops(
        &mut dst_doc,
        &mut dst_hist,
        &[EditOp::InstantiateComponent {
            symbol: dst_inner,
            parent: dst_outer,
            x: 0.0,
            y: 0.0,
        }],
    )[0];
    let mut dst_keys = Txn::new("assign keys on dst masters");
    dst_keys.set_field(dst_inner, "key", Val::Str("shared-icon-key".into()));
    dst_keys.set_field(dst_outer, "key", Val::Str("shared-card-key".into()));
    dst_keys.set_field(dst_slot, "name", Val::Str("Slot".into()));
    dst_doc.apply_txn(&dst_keys).unwrap();

    let html = encode_clipboard_html(&src_doc, &[src_inst], 1, None, None).unwrap();
    let (pasted1, _) =
        execute_paste_html(&mut dst_doc, &mut dst_hist, &html, dst_page, (0.0, 100.0)).unwrap();
    assert_eq!(
        resolved_texts(&dst_doc, pasted1[0]),
        vec!["UpdatedBadge", "Glyph"],
        "outer master must not reuse an existing master wired to an incompatible nested master"
    );

    // A second paste of the same payload MUST reuse the freshly imported compatible pair instead
    // of duplicating masters again.
    let symbols_after_first = dst_doc.nodes.iter().filter(|n| n.kind == "SYMBOL").count();
    let (pasted2, _) =
        execute_paste_html(&mut dst_doc, &mut dst_hist, &html, dst_page, (100.0, 100.0)).unwrap();
    let symbols_after_second = dst_doc.nodes.iter().filter(|n| n.kind == "SYMBOL").count();
    assert_eq!(
        symbols_after_second, symbols_after_first,
        "second paste must reuse the compatible nested master pair"
    );
    assert_eq!(
        resolved_texts(&dst_doc, pasted2[0]),
        vec!["UpdatedBadge", "Glyph"]
    );
}
