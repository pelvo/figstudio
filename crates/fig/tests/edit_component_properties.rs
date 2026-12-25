//! Integration tests for component properties, detach cache sanitization, variant switching,
//! and override-key path resolution precedence:
//! - `set_component_prop_assignment` clears stale `derivedSymbolData`.
//! - `detach_instance` drops or rebuilds stale `derivedTextData`, `derivedTextData.decorations`,
//!   `fillGeometry`, and `strokeGeometry` on overridden or uniformly scaled descendants.
//! - `switch_instance_variant` validates `INSTANCE` and `isStateGroup`, migrates multi-segment
//!   `guidPath` overrides, stops at nested `INSTANCE`/`SYMBOL` boundaries, and skips ambiguous
//!   duplicate `(kind, name)` collisions.
//! - `resolve_path` and `tree_path` prefer exact `override_key()` over raw `id` fallback.
//! - `set_component_prop_assignment` validates prop GUID existence, value types, and `SYMBOL`
//!   swap targets across master `SYMBOL` and parent `STATE_GROUP` definitions.

mod common;

use common::{
    apply_field, assert_atomic_err_contains as assert_atomic_err, bool_prop_def, bool_prop_ref,
    create_component, create_named_shape as create_shape, create_named_text as create_text,
    instantiate, open_doc_with_new_page, override_entry, override_paths, resolved_text_at,
    resolved_texts, run_ops, set_chars, swap_prop_def, swap_prop_ref, symbol_data_scaled,
    text_data, text_prop_def, text_prop_ref, try_run_ops,
};
use figstudio_fig::clipboard::{encode_subset_kiwi, paste_kiwi_into};
use figstudio_fig::edit::geometry::{
    PathCmd, decode_path_commands, encode_path_commands, make_path_entry, rounded_rect_commands,
};
use figstudio_fig::edit::instances::ComponentPropVal;
use figstudio_fig::edit::vector_net::{
    VectorNetwork, VectorRegion, VectorSegment, VectorVertex, try_encode_vector_network,
};
use figstudio_fig::edit::{ComponentPropKind, EditOp, History, Txn};
use figstudio_fig::resolve::{InstancePath, resolve_instance, resolve_path, tree_path};
use figstudio_fig::{Document, Guid, Node, Obj, Val, intern};

fn open_doc(name: &str) -> (Document, Guid, History) {
    open_doc_with_new_page(name, "Components")
}

fn sample_derived_text_data(blob_idx: usize, with_decorations: bool) -> Val {
    let mut obj = Obj::from([(
        "glyphs",
        Val::Arr(vec![Val::Obj(Obj::from([
            ("commandsBlob", Val::Int(blob_idx as i64)),
            ("fontSize", Val::Float(14.0)),
            (
                "position",
                Val::Obj(Obj::from([("x", Val::Float(0.0)), ("y", Val::Float(14.0))])),
            ),
        ]))]),
    )]);
    if with_decorations {
        obj.insert(
            "decorations",
            Val::Arr(vec![Val::Obj(Obj::from([(
                "rects",
                Val::Arr(vec![Val::Obj(Obj::from([
                    ("x", Val::Float(0.0)),
                    ("y", Val::Float(16.0)),
                    ("w", Val::Float(40.0)),
                    ("h", Val::Float(2.0)),
                ]))]),
            )]))]),
        );
    }
    Val::Obj(obj)
}

fn push_dummy_rect_blob(doc: &mut Document, w: f32, h: f32) -> usize {
    let idx = doc.blobs.len();
    let mut t = Txn::new("add path blob");
    t.add_blobs
        .push(encode_path_commands(&rounded_rect_commands(
            w, h, [0.0; 4], 0.0,
        )));
    doc.apply_txn(&t).unwrap();
    idx
}

fn max_coord(cmds: &[PathCmd]) -> (f32, f32) {
    let mut mx = 0.0f32;
    let mut my = 0.0f32;
    for &c in cmds {
        match c {
            PathCmd::Close => {}
            PathCmd::MoveTo(x, y) | PathCmd::LineTo(x, y) => {
                mx = mx.max(x);
                my = my.max(y);
            }
            PathCmd::QuadTo(cx, cy, x, y) => {
                mx = mx.max(cx).max(x);
                my = my.max(cy).max(y);
            }
            PathCmd::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                mx = mx.max(c1x).max(c2x).max(x);
                my = my.max(c1y).max(c2y).max(y);
            }
        }
    }
    (mx, my)
}

fn first_fill_blob(node: &Node) -> Option<u32> {
    node.data
        .get("fillGeometry")
        .and_then(|v| v.items().first())
        .and_then(|e| e.get("commandsBlob"))
        .and_then(Val::as_u32)
}

/// Component card with bound `TEXT`, `BOOL`, and `INSTANCE_SWAP` properties (optionally split
/// across a parent `STATE_GROUP` and its variant `SYMBOL`), plus two icon masters and an instance.
struct PropCardFixture {
    icon_a: Guid,
    icon_b: Guid,
    label: Guid,
    badge: Guid,
    slot: Guid,
    inst: Guid,
    def_text: Guid,
    def_bool: Guid,
    def_swap: Guid,
}

impl PropCardFixture {
    fn new(
        doc: &mut Document,
        history: &mut History,
        page: Guid,
        in_state_group: bool,
        def_session: u32,
    ) -> Self {
        let icon_a = create_shape(
            doc,
            history,
            "FRAME",
            page,
            Some("IconA"),
            [0.0, 0.0, 24.0, 24.0],
        );
        let _ = create_text(doc, history, icon_a, "Glyph", "IconA");
        let icon_b = create_shape(
            doc,
            history,
            "FRAME",
            page,
            Some("IconB"),
            [30.0, 0.0, 24.0, 24.0],
        );
        let _ = create_text(doc, history, icon_b, "Glyph", "IconB");

        let state_group = in_state_group.then(|| {
            create_shape(
                doc,
                history,
                "FRAME",
                page,
                Some("Set"),
                [70.0, 0.0, 140.0, 60.0],
            )
        });
        let (card_parent, card_name, card_rect) = match state_group {
            Some(sg) => (sg, "Size=M", [0.0, 0.0, 100.0, 40.0]),
            None => (page, "Card", [70.0, 0.0, 120.0, 48.0]),
        };
        let card = create_shape(
            doc,
            history,
            "FRAME",
            card_parent,
            Some(card_name),
            card_rect,
        );
        let label = create_text(doc, history, card, "Label", "Default");
        let badge = create_shape(
            doc,
            history,
            "RECTANGLE",
            card,
            Some("Badge"),
            [80.0, 4.0, 12.0, 12.0],
        );
        run_ops(
            doc,
            history,
            &[
                EditOp::CreateComponent { frame: icon_a },
                EditOp::CreateComponent { frame: icon_b },
                EditOp::CreateComponent { frame: card },
            ],
        );
        let slot = instantiate(doc, history, icon_a, card, [4.0, 4.0]);

        let def_text = Guid(def_session, 1);
        let def_bool = Guid(def_session, 2);
        let def_swap = Guid(def_session, 3);
        let mut wire = Txn::new("wire component props");
        if let Some(sg) = state_group {
            wire.set_field(sg, "isStateGroup", Val::Bool(true));
            wire.set_field(
                sg,
                "componentPropDefs",
                Val::Arr(vec![bool_prop_def(def_bool, "ShowBadge", true)]),
            );
            wire.set_field(
                card,
                "componentPropDefs",
                Val::Arr(vec![
                    text_prop_def(def_text, "Title", "Default"),
                    swap_prop_def(def_swap, "Icon", icon_a),
                ]),
            );
        } else {
            wire.set_field(
                card,
                "componentPropDefs",
                Val::Arr(vec![
                    text_prop_def(def_text, "Title", "Default"),
                    bool_prop_def(def_bool, "ShowBadge", true),
                    swap_prop_def(def_swap, "Icon", icon_a),
                ]),
            );
        }
        wire.set_field(label, "componentPropRefs", text_prop_ref(def_text));
        wire.set_field(badge, "componentPropRefs", bool_prop_ref(def_bool));
        wire.set_field(slot, "componentPropRefs", swap_prop_ref(def_swap));
        doc.apply_txn(&wire).unwrap();

        let inst = instantiate(doc, history, card, page, [240.0, 0.0]);
        Self {
            icon_a,
            icon_b,
            label,
            badge,
            slot,
            inst,
            def_text,
            def_bool,
            def_swap,
        }
    }
}

#[test]
fn slot_assignment_writes_round_trips_and_undoes() {
    let (mut doc, page, mut history) = open_doc("motion.fig");
    let symbol = create_component(
        &mut doc,
        &mut history,
        page,
        Some("Card"),
        [0.0, 0.0, 40.0, 30.0],
    );
    let prop = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::AddComponentProp {
            component: symbol,
            name: "Content".into(),
            kind: ComponentPropKind::Slot,
            default: None,
        }],
    )[0];
    let instance = instantiate(&mut doc, &mut history, symbol, page, [100.0, 0.0]);
    let content = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("Content"),
        [200.0, 0.0, 30.0, 20.0],
    );
    apply_field(&mut doc, content, "isSlotContent", Val::Bool(true));
    let assign = EditOp::SetComponentProp {
        instance,
        prop: prop.to_string(),
        val: ComponentPropVal::Slot(content),
    };
    run_ops(&mut doc, &mut history, std::slice::from_ref(&assign));
    let assignment = doc
        .node(instance)
        .unwrap()
        .data
        .get("componentPropAssignments")
        .unwrap()
        .items()
        .last()
        .unwrap();
    assert_eq!(
        assignment
            .path(&["varValue", "value", "slotContentIdValue", "guid"])
            .and_then(Val::as_guid),
        Some(content)
    );

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("assigned-slot.fig");
    doc.save(&path).unwrap();
    let reopened = Document::open(&path).unwrap();
    assert_eq!(
        reopened
            .node(instance)
            .unwrap()
            .data
            .get("componentPropAssignments")
            .unwrap(),
        doc.node(instance)
            .unwrap()
            .data
            .get("componentPropAssignments")
            .unwrap()
    );
    history.undo(&mut doc).unwrap();
    assert!(
        doc.node(instance)
            .unwrap()
            .data
            .get("componentPropAssignments")
            .is_none()
    );
    history.redo(&mut doc).unwrap();
    assert_eq!(
        doc.node(instance)
            .unwrap()
            .data
            .get("componentPropAssignments")
            .unwrap()
            .items()
            .last()
            .unwrap()
            .path(&["varValue", "value", "slotContentIdValue", "guid"])
            .and_then(Val::as_guid),
        Some(content)
    );
}

#[test]
fn slot_assignment_rejects_non_slot_content_targets() {
    let (mut doc, page, mut history) = open_doc("motion.fig");
    let symbol = create_component(
        &mut doc,
        &mut history,
        page,
        Some("Card"),
        [0.0, 0.0, 40.0, 30.0],
    );
    let prop = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::AddComponentProp {
            component: symbol,
            name: "Content".into(),
            kind: ComponentPropKind::Slot,
            default: None,
        }],
    )[0];
    let instance = instantiate(&mut doc, &mut history, symbol, page, [100.0, 0.0]);
    let target = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("Target"),
        [200.0, 0.0, 30.0, 20.0],
    );
    let before = doc.to_bytes().unwrap();
    let result = try_run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance,
            prop: prop.to_string(),
            val: ComponentPropVal::Slot(target),
        }],
    );
    assert!(result.is_err());
    assert_eq!(doc.to_bytes().unwrap(), before);
}

#[test]
fn slot_assignment_rejects_cyclic_content() {
    let (mut doc, page, mut history) = open_doc("motion.fig");
    let symbol = create_component(
        &mut doc,
        &mut history,
        page,
        Some("Card"),
        [0.0, 0.0, 40.0, 30.0],
    );
    let prop = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::AddComponentProp {
            component: symbol,
            name: "Content".into(),
            kind: ComponentPropKind::Slot,
            default: None,
        }],
    )[0];
    let content = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("Content"),
        [200.0, 0.0, 30.0, 20.0],
    );
    apply_field(&mut doc, content, "isSlotContent", Val::Bool(true));
    let instance = instantiate(&mut doc, &mut history, symbol, content, [0.0, 0.0]);
    let before = doc.to_bytes().unwrap();
    let result = try_run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance,
            prop: prop.to_string(),
            val: ComponentPropVal::Slot(content),
        }],
    );
    assert!(result.is_err());
    assert_eq!(doc.to_bytes().unwrap(), before);
}

#[test]
fn slot_assignment_rejects_content_that_reaches_the_instance_through_a_component() {
    let (mut doc, page, mut history) = open_doc("motion.fig");
    let slot_card = create_component(
        &mut doc,
        &mut history,
        page,
        Some("Slot Card"),
        [0.0, 0.0, 40.0, 30.0],
    );
    let prop = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::AddComponentProp {
            component: slot_card,
            name: "Content".into(),
            kind: ComponentPropKind::Slot,
            default: None,
        }],
    )[0];
    // Outer contains an instance `inner` of Slot Card; the content frame holds an instance of Outer.
    let outer = create_component(
        &mut doc,
        &mut history,
        page,
        Some("Outer"),
        [0.0, 100.0, 80.0, 60.0],
    );
    let inner = instantiate(&mut doc, &mut history, slot_card, outer, [0.0, 0.0]);
    let content = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("Content"),
        [200.0, 0.0, 30.0, 20.0],
    );
    apply_field(&mut doc, content, "isSlotContent", Val::Bool(true));
    instantiate(&mut doc, &mut history, outer, content, [0.0, 0.0]);
    let before = doc.to_bytes().unwrap();
    let result = try_run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inner,
            prop: prop.to_string(),
            val: ComponentPropVal::Slot(content),
        }],
    );
    assert!(result.is_err());
    assert_eq!(doc.to_bytes().unwrap(), before);
}

/// A Slot Card component: a `SLOT` property `Content` and a placeholder bound to it.
fn slot_card_with_placeholder(
    doc: &mut Document,
    history: &mut History,
    page: Guid,
) -> (Guid, Guid) {
    let symbol = create_component(
        doc,
        history,
        page,
        Some("Slot Card"),
        [0.0, 0.0, 40.0, 30.0],
    );
    let prop = run_ops(
        doc,
        history,
        &[EditOp::AddComponentProp {
            component: symbol,
            name: "Content".into(),
            kind: ComponentPropKind::Slot,
            default: None,
        }],
    )[0];
    let placeholder = create_shape(
        doc,
        history,
        "FRAME",
        symbol,
        Some("Content"),
        [4.0, 4.0, 30.0, 20.0],
    );
    let entry = Val::Obj(Obj::from([
        ("variableField", Val::Enum(intern("SLOT_CONTENT_ID"))),
        (
            "variableData",
            Val::Obj(Obj::from([
                ("dataType", Val::Enum(intern("PROP_REF"))),
                (
                    "value",
                    Val::Obj(Obj::from([(
                        "propRefValue",
                        Val::Obj(Obj::from([("defId", prop.to_val())])),
                    )])),
                ),
            ])),
        ),
    ]));
    apply_field(
        doc,
        placeholder,
        "parameterConsumptionMap",
        Val::Obj(Obj::from([("entries", Val::Arr(vec![entry]))])),
    );
    (symbol, prop)
}

fn slot_content_of(doc: &Document, instance: Guid) -> Option<Guid> {
    doc.node(instance)?
        .data
        .path(&["componentPropAssignments"])?
        .items()
        .last()?
        .path(&["varValue", "value", "slotContentIdValue", "guid"])
        .and_then(Val::as_guid)
}

#[test]
fn slot_content_is_created_and_filled_in_one_undo_step() {
    let (mut doc, page, mut history) = open_doc("motion.fig");
    let (slot_card, prop) = slot_card_with_placeholder(&mut doc, &mut history, page);
    let instance = instantiate(&mut doc, &mut history, slot_card, page, [100.0, 0.0]);
    let picked = create_component(
        &mut doc,
        &mut history,
        page,
        Some("Picked"),
        [0.0, 200.0, 20.0, 20.0],
    );
    let before = doc.to_bytes().unwrap();

    let created = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateSlotContent {
            instance,
            prop: prop.to_string(),
            component: Some(picked),
        }],
    );
    let content = created[0];
    let node = doc.node(content).unwrap();
    assert_eq!(node.kind, "FRAME");
    assert_eq!(node.data.flag("isSlotContent"), Some(true));
    assert_eq!(
        node.data.get("overrideKey").and_then(Val::as_guid),
        Some(Guid(u32::MAX, u32::MAX))
    );
    assert_eq!(node.name, "Content");
    assert!(doc.internal_pages.contains(&node.parent.unwrap()));
    assert_eq!(slot_content_of(&doc, instance), Some(content));
    let children = doc.children(content);
    assert_eq!(children.len(), 1);
    let placed = doc.node(children[0]).unwrap();
    assert_eq!(placed.kind, "INSTANCE");
    assert_eq!(
        placed
            .data
            .path(&["symbolData", "symbolID"])
            .and_then(Val::as_guid),
        Some(picked)
    );

    // The content frame takes the placeholder's size and transform, so it is drawn where the slot is.
    let placeholder = doc
        .children(slot_card)
        .iter()
        .copied()
        .find(|c| doc.node(*c).unwrap().name == "Content")
        .unwrap();
    let placeholder_data = &doc.node(placeholder).unwrap().data;
    assert_eq!(
        placeholder_data.path(&["transform", "m02"]),
        Some(&Val::Float(4.0))
    );
    assert_eq!(node.data.get("size"), placeholder_data.get("size"));
    assert_eq!(
        node.data.get("transform"),
        placeholder_data.get("transform")
    );

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("slot-content.fig");
    doc.save(&path).unwrap();
    let reopened = Document::open(&path).unwrap();
    assert_eq!(
        reopened
            .node(instance)
            .unwrap()
            .data
            .get("componentPropAssignments")
            .unwrap(),
        doc.node(instance)
            .unwrap()
            .data
            .get("componentPropAssignments")
            .unwrap()
    );
    let reopened_content = reopened.node(content).unwrap();
    assert_eq!(
        reopened_content.data.get("size"),
        placeholder_data.get("size")
    );
    assert_eq!(
        reopened_content.data.get("transform"),
        placeholder_data.get("transform")
    );

    history.undo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), before);
    history.redo(&mut doc).unwrap();
    assert_eq!(slot_content_of(&doc, instance), Some(content));
}

#[test]
fn slot_content_refuses_a_component_that_reaches_the_instance() {
    let (mut doc, page, mut history) = open_doc("motion.fig");
    let (slot_card, prop) = slot_card_with_placeholder(&mut doc, &mut history, page);
    // `outer` holds the instance, so filling the instance's slot with `outer` would nest it in itself.
    let outer = create_component(
        &mut doc,
        &mut history,
        page,
        Some("Outer"),
        [0.0, 100.0, 80.0, 60.0],
    );
    let instance = instantiate(&mut doc, &mut history, slot_card, outer, [0.0, 0.0]);
    let before = doc.to_bytes().unwrap();
    let result = try_run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateSlotContent {
            instance,
            prop: prop.to_string(),
            component: Some(outer),
        }],
    );
    assert!(result.is_err());
    assert_eq!(doc.to_bytes().unwrap(), before);
}

/// `set_component_prop_assignment` unsets stale `derivedSymbolData` so updated `TEXT`, `BOOL`,
/// and `INSTANCE_SWAP` properties are not shadowed on resolve, and undo restores it.
#[test]
fn set_component_prop_clears_stale_derived_symbol_data() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let fx = PropCardFixture::new(&mut doc, &mut history, page, false, 910);

    let label_key = doc.node(fx.label).unwrap().override_key();
    let badge_key = doc.node(fx.badge).unwrap().override_key();
    let slot_key = doc.node(fx.slot).unwrap().override_key();
    let stale_blob = push_dummy_rect_blob(&mut doc, 20.0, 14.0);
    let seed_derived = |doc: &mut Document| {
        apply_field(
            doc,
            fx.inst,
            "derivedSymbolData",
            Val::Arr(vec![
                override_entry(
                    &[label_key],
                    &[
                        ("textData", text_data("StaleCached")),
                        (
                            "derivedTextData",
                            sample_derived_text_data(stale_blob, false),
                        ),
                    ],
                ),
                override_entry(&[badge_key], &[("visible", Val::Bool(true))]),
                override_entry(&[slot_key], &[("overriddenSymbolID", fx.icon_a.to_val())]),
            ]),
        );
    };

    // 1. TEXT assignment clears derivedSymbolData and resolves new characters; undo restores it.
    seed_derived(&mut doc);
    set_prop(
        &mut doc,
        &mut history,
        fx.inst,
        "Title",
        ComponentPropVal::Text("UpdatedTitle".into()),
    );
    assert!(
        doc.node(fx.inst)
            .unwrap()
            .data
            .get("derivedSymbolData")
            .is_none(),
        "SetComponentProp(Text) left stale derivedSymbolData"
    );
    assert_eq!(
        resolved_text_at(&doc, &[fx.inst, label_key]).as_deref(),
        Some("UpdatedTitle")
    );
    history.undo(&mut doc).unwrap();
    assert!(
        doc.node(fx.inst)
            .unwrap()
            .data
            .get("derivedSymbolData")
            .is_some(),
        "Undo did not restore prior derivedSymbolData"
    );

    // 2. BOOL assignment clears derivedSymbolData and hides badge.
    set_prop(
        &mut doc,
        &mut history,
        fx.inst,
        "ShowBadge",
        ComponentPropVal::Bool(false),
    );
    assert!(
        doc.node(fx.inst)
            .unwrap()
            .data
            .get("derivedSymbolData")
            .is_none(),
        "SetComponentProp(Bool) left stale derivedSymbolData"
    );
    let badge_resolved =
        resolve_path(&doc, &InstancePath::new(vec![fx.inst, badge_key]).unwrap()).unwrap();
    assert_eq!(badge_resolved.data.flag("visible"), Some(false));

    // 3. INSTANCE_SWAP assignment clears derivedSymbolData and resolves swapped icon.
    seed_derived(&mut doc);
    set_prop(
        &mut doc,
        &mut history,
        fx.inst,
        "Icon",
        ComponentPropVal::InstanceSwap(fx.icon_b),
    );
    assert!(
        doc.node(fx.inst)
            .unwrap()
            .data
            .get("derivedSymbolData")
            .is_none(),
        "SetComponentProp(InstanceSwap) left stale derivedSymbolData"
    );
    assert!(
        resolved_texts(&doc, fx.inst).contains(&"IconB".to_string()),
        "stale derivedSymbolData shadowed INSTANCE_SWAP property"
    );
}

#[expect(
    clippy::too_many_arguments,
    reason = "local test helper compacting 6 detach override scenarios"
)]
fn detach_with_override(
    doc: &mut Document,
    history: &mut History,
    master: Guid,
    page: Guid,
    pos: [f64; 2],
    uniform_scale: f64,
    overrides: Vec<Val>,
    derived: Option<Vec<Val>>,
) -> Guid {
    let inst = instantiate(doc, history, master, page, pos);
    let mut t = Txn::new("seed instance overrides and derived data");
    t.set_field(
        inst,
        "symbolData",
        symbol_data_scaled(master, overrides, uniform_scale),
    );
    if let Some(entries) = derived {
        t.set_field(inst, "derivedSymbolData", Val::Arr(entries));
    }
    doc.apply_txn(&t).unwrap();
    run_ops(doc, history, &[EditOp::DetachInstance { instance: inst }])[0]
}

fn set_prop(
    doc: &mut Document,
    history: &mut History,
    instance: Guid,
    prop: impl Into<String>,
    val: ComponentPropVal,
) {
    run_ops(
        doc,
        history,
        &[EditOp::SetComponentProp {
            instance,
            prop: prop.into(),
            val,
        }],
    );
}

fn assert_prop_err(
    doc: &mut Document,
    history: &mut History,
    instance: Guid,
    prop: impl Into<String>,
    val: ComponentPropVal,
    expected_substr: &str,
) {
    assert_atomic_err(
        doc,
        history,
        &[EditOp::SetComponentProp {
            instance,
            prop: prop.into(),
            val,
        }],
        expected_substr,
    );
}

fn find_child(doc: &Document, parent: Guid, pred: impl Fn(&Node) -> bool) -> &Node {
    doc.children(parent)
        .iter()
        .filter_map(|&id| doc.node(id))
        .find(|n| pred(n))
        .unwrap()
}

/// `detach_instance` invalidates or rebuilds stale `derivedTextData`,
/// `derivedTextData.decorations`, `fillGeometry`, and `strokeGeometry` while keeping fresh ones.
#[test]
fn detach_instance_drops_or_rebuilds_stale_derived_caches() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    // Master with TEXT (glyphs + decorations + fill/stroke geom), ROUNDED_RECTANGLE, and VECTOR.
    let master = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("Master"),
        [0.0, 0.0, 200.0, 120.0],
    );
    let text_id = create_text(&mut doc, &mut history, master, "Heading", "Master");
    let box_id = create_shape(
        &mut doc,
        &mut history,
        "ROUNDED_RECTANGLE",
        master,
        Some("Box"),
        [0.0, 30.0, 100.0, 40.0],
    );
    let vec_id = create_shape(
        &mut doc,
        &mut history,
        "VECTOR",
        master,
        Some("IconVec"),
        [110.0, 30.0, 20.0, 20.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetStroke {
                target: box_id,
                hex: Some("#000000".into()),
                weight: Some(2.0),
                align: Some("INSIDE".into()),
            },
            EditOp::CreateComponent { frame: master },
        ],
    );

    let blob_glyph = push_dummy_rect_blob(&mut doc, 10.0, 14.0);
    let blob_box = push_dummy_rect_blob(&mut doc, 100.0, 40.0);
    let blob_vec_fill = push_dummy_rect_blob(&mut doc, 20.0, 20.0);
    let v = |x, y| VectorVertex { style: 0, x, y };
    let seg = |start, end| VectorSegment {
        style: 0,
        start,
        tangent_start: (0.0, 0.0),
        end,
        tangent_end: (0.0, 0.0),
    };
    let net_bytes = try_encode_vector_network(&VectorNetwork {
        vertices: vec![v(0.0, 0.0), v(20.0, 0.0), v(20.0, 20.0)],
        segments: vec![seg(0, 1), seg(1, 2), seg(2, 0)],
        regions: vec![VectorRegion {
            winding_nonzero: true,
            style_id: 0,
            loops: vec![vec![0, 1, 2]],
        }],
    })
    .unwrap();
    let net_blob = doc.blobs.len();
    let def_label = Guid(912, 1);
    let mut seed = Txn::new("seed derived caches on master children");
    seed.add_blobs.push(net_bytes);
    seed.set_field(
        master,
        "componentPropDefs",
        Val::Arr(vec![text_prop_def(def_label, "Heading", "Master")]),
    );
    seed.set_field(text_id, "componentPropRefs", text_prop_ref(def_label));
    seed.set_field(text_id, "textDecoration", Val::Enum(intern("UNDERLINE")));
    seed.set_field(
        text_id,
        "derivedTextData",
        sample_derived_text_data(blob_glyph, true),
    );
    seed.set_field(
        text_id,
        "fillGeometry",
        Val::Arr(vec![make_path_entry(blob_glyph, false)]),
    );
    seed.set_field(
        text_id,
        "strokeGeometry",
        Val::Arr(vec![make_path_entry(blob_glyph, true)]),
    );
    seed.set_field(
        box_id,
        "fillGeometry",
        Val::Arr(vec![make_path_entry(blob_box, false)]),
    );
    seed.set_field(
        box_id,
        "strokeGeometry",
        Val::Arr(vec![make_path_entry(blob_box, true)]),
    );
    seed.set_field(
        vec_id,
        "vectorData",
        Val::Obj(Obj::from([
            ("vectorNetworkBlob", Val::Int(net_blob as i64)),
            (
                "normalizedSize",
                Val::Obj(Obj::from([
                    ("x", Val::Float(20.0)),
                    ("y", Val::Float(20.0)),
                ])),
            ),
        ])),
    );
    seed.set_field(
        vec_id,
        "fillGeometry",
        Val::Arr(vec![make_path_entry(blob_vec_fill, false)]),
    );
    doc.apply_txn(&seed).unwrap();

    let text_key = doc.node(text_id).unwrap().override_key();
    let box_key = doc.node(box_id).unwrap().override_key();

    // 2a. Text override without fresh derivedTextData drops derivedTextData, fillGeometry, strokeGeometry.
    let inst_text = instantiate(&mut doc, &mut history, master, page, [0.0, 150.0]);
    set_prop(
        &mut doc,
        &mut history,
        inst_text,
        "Heading",
        ComponentPropVal::Text("DetachedText".into()),
    );
    let detached_text_root = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DetachInstance {
            instance: inst_text,
        }],
    )[0];
    let detached_text = find_child(&doc, detached_text_root, |n| n.kind == "TEXT");
    assert_eq!(
        detached_text
            .data
            .path(&["textData", "characters"])
            .and_then(Val::as_str),
        Some("DetachedText")
    );
    assert!(
        detached_text.data.get("derivedTextData").is_none(),
        "detached overridden TEXT kept stale master derivedTextData"
    );
    assert!(
        detached_text.data.get("fillGeometry").is_none(),
        "detached overridden TEXT kept stale master fillGeometry"
    );
    assert!(
        detached_text.data.get("strokeGeometry").is_none(),
        "detached overridden TEXT kept stale master strokeGeometry"
    );

    // 2b. Decoration-only override without fresh derivedTextData drops ONLY decorations, keeps glyphs.
    let detached_dec_root = detach_with_override(
        &mut doc,
        &mut history,
        master,
        page,
        [250.0, 150.0],
        1.0,
        vec![override_entry(
            &[text_key],
            &[("textDecoration", Val::Enum(intern("STRIKETHROUGH")))],
        )],
        None,
    );
    let dtd = find_child(&doc, detached_dec_root, |n| n.kind == "TEXT")
        .data
        .get("derivedTextData")
        .expect("decoration-only override should preserve derivedTextData.glyphs");
    assert!(
        dtd.get("glyphs").is_some(),
        "decoration-only override dropped exact stored glyphs"
    );
    assert!(
        dtd.get("decorations").is_none(),
        "decoration-only override kept stale derivedTextData.decorations"
    );

    // 2b2. Typography override (`fontSize`) without fresh derivedTextData drops whole derivedTextData.
    let detached_font_root = detach_with_override(
        &mut doc,
        &mut history,
        master,
        page,
        [380.0, 150.0],
        1.0,
        vec![override_entry(
            &[text_key],
            &[("fontSize", Val::Float(24.0))],
        )],
        None,
    );
    assert!(
        find_child(&doc, detached_font_root, |n| n.kind == "TEXT")
            .data
            .get("derivedTextData")
            .is_none(),
        "fontSize-overridden detached TEXT kept stale derivedTextData"
    );

    // 2c. Text override WITH fresh derivedSymbolData.derivedTextData preserves fresh derivedTextData.
    let fresh_glyph_blob = push_dummy_rect_blob(&mut doc, 30.0, 14.0);
    let detached_fresh_root = detach_with_override(
        &mut doc,
        &mut history,
        master,
        page,
        [500.0, 150.0],
        1.0,
        vec![override_entry(
            &[text_key],
            &[("textData", text_data("Fresh"))],
        )],
        Some(vec![override_entry(
            &[text_key],
            &[(
                "derivedTextData",
                sample_derived_text_data(fresh_glyph_blob, false),
            )],
        )]),
    );
    assert_eq!(
        find_child(&doc, detached_fresh_root, |n| n.kind == "TEXT")
            .data
            .path(&["derivedTextData", "glyphs"])
            .and_then(|v| v.items().first())
            .and_then(|g| g.get("commandsBlob"))
            .and_then(Val::as_u32),
        Some(fresh_glyph_blob as u32),
        "detach dropped fresh derivedTextData supplied by derivedSymbolData"
    );

    // 2d. Uniform scale 2x without fresh derived geometry rebuilds parametric fillGeometry to
    // 200x80, drops stale strokeGeometry on box, and drops stale fillGeometry on rescalable VECTOR.
    let detached_scaled_root = detach_with_override(
        &mut doc,
        &mut history,
        master,
        page,
        [0.0, 320.0],
        2.0,
        Vec::new(),
        None,
    );
    let detached_box = find_child(&doc, detached_scaled_root, |n| n.name == "Box");
    assert_eq!(
        detached_box.data.path(&["size", "x"]).and_then(Val::as_f32),
        Some(200.0)
    );
    assert_eq!(
        detached_box.data.path(&["size", "y"]).and_then(Val::as_f32),
        Some(80.0)
    );
    assert!(
        detached_box.data.get("strokeGeometry").is_none(),
        "scaled detached box kept stale unscaled strokeGeometry"
    );
    let fg_blob =
        first_fill_blob(detached_box).expect("parametric box should have rebuilt fillGeometry");
    let cmds = decode_path_commands(&doc.blobs[fg_blob as usize]).unwrap();
    let (mx, my) = max_coord(&cmds);
    assert!(
        (mx - 200.0).abs() < 1e-2 && (my - 80.0).abs() < 1e-2,
        "scaled detached box fillGeometry stayed unscaled: max=({mx}, {my})"
    );
    assert!(
        find_child(&doc, detached_scaled_root, |n| n.kind == "VECTOR")
            .data
            .get("fillGeometry")
            .is_none(),
        "scaled detached rescalable VECTOR kept stale unscaled fillGeometry"
    );

    // 2e. Stroke-only override on box drops stale strokeGeometry while keeping valid fillGeometry.
    let detached_stroke_root = detach_with_override(
        &mut doc,
        &mut history,
        master,
        page,
        [300.0, 320.0],
        1.0,
        vec![override_entry(
            &[box_key],
            &[("strokeWeight", Val::Float(8.0))],
        )],
        None,
    );
    let detached_stroke_box = find_child(&doc, detached_stroke_root, |n| n.name == "Box");
    assert!(
        detached_stroke_box.data.get("strokeGeometry").is_none(),
        "stroke-overridden detached box kept stale strokeGeometry"
    );
    assert_eq!(
        first_fill_blob(detached_stroke_box),
        Some(blob_box as u32),
        "stroke-only override unnecessarily invalidated valid fillGeometry"
    );

    // 2f. Uniformly scaled instance WITH fresh outer derivedSymbolData.fillGeometry preserves it.
    let fresh_scaled_blob = push_dummy_rect_blob(&mut doc, 200.0, 80.0);
    let detached_sf_root = detach_with_override(
        &mut doc,
        &mut history,
        master,
        page,
        [520.0, 320.0],
        2.0,
        Vec::new(),
        Some(vec![override_entry(
            &[box_key],
            &[
                (
                    "size",
                    Val::Obj(Obj::from([
                        ("x", Val::Float(200.0)),
                        ("y", Val::Float(80.0)),
                    ])),
                ),
                (
                    "fillGeometry",
                    Val::Arr(vec![make_path_entry(fresh_scaled_blob, false)]),
                ),
            ],
        )]),
    );
    let detached_sf_box = find_child(&doc, detached_sf_root, |n| n.name == "Box");
    assert_eq!(
        first_fill_blob(detached_sf_box),
        Some(fresh_scaled_blob as u32),
        "detach discarded fresh outer derivedSymbolData.fillGeometry"
    );
}

/// `switch_instance_variant` validates `INSTANCE` and `isStateGroup`, migrates multi-segment
/// `guidPath` overrides, stops at nested `INSTANCE`/`SYMBOL` boundaries, and skips ambiguous
/// duplicate `(kind, name)` collisions.
#[test]
fn switch_variant_validation_nested_paths_and_signatures() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    // 1. Non-INSTANCE target rejects atomically.
    let plain_frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("NotAnInstance"),
        [0.0, 0.0, 60.0, 40.0],
    );
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::SwitchVariant {
            instance: plain_frame,
            variants: vec![("State".into(), "Hover".into())],
        }],
        "INSTANCE",
    );

    // 2. Parent FRAME without `isStateGroup: true` rejects atomically.
    let plain_group = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("PlainGroup"),
        [0.0, 60.0, 200.0, 60.0],
    );
    let v1_bad = create_component(
        &mut doc,
        &mut history,
        plain_group,
        Some("State=Default"),
        [0.0, 0.0, 80.0, 40.0],
    );
    let _v2_bad = create_component(
        &mut doc,
        &mut history,
        plain_group,
        Some("State=Hover"),
        [100.0, 0.0, 80.0, 40.0],
    );
    let bad_inst = instantiate(&mut doc, &mut history, v1_bad, page, [0.0, 140.0]);
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::SwitchVariant {
            instance: bad_inst,
            variants: vec![("State".into(), "Hover".into())],
        }],
        "state group",
    );

    // 3. Real state group (`isStateGroup: true`) with nested INSTANCE boundary stop,
    // multi-segment `[icon_key, leaf_key]` migration, and ambiguous duplicate `(TEXT, "Dup")`.
    let icon_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("IconMaster"),
        [300.0, 0.0, 24.0, 24.0],
    );
    let icon_leaf = create_text(&mut doc, &mut history, icon_sym, "Title", "Star");
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateComponent { frame: icon_sym }],
    );

    let state_group = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("ButtonSet"),
        [300.0, 50.0, 260.0, 80.0],
    );
    apply_field(&mut doc, state_group, "isStateGroup", Val::Bool(true));

    let build_variant = |doc: &mut Document, history: &mut History, name: &str, x: f64| {
        let sym = create_shape(
            doc,
            history,
            "FRAME",
            state_group,
            Some(name),
            [x, 0.0, 120.0, 48.0],
        );
        let title = create_text(doc, history, sym, "Title", "DefaultTitle");
        let dup_a = create_text(doc, history, sym, "Dup", "DupA");
        let _dup_b = create_text(doc, history, sym, "Dup", "DupB");
        run_ops(doc, history, &[EditOp::CreateComponent { frame: sym }]);
        let icon_inst = instantiate(doc, history, icon_sym, sym, [4.0, 4.0]);
        run_ops(
            doc,
            history,
            &[EditOp::Rename {
                target: icon_inst,
                name: "Icon".into(),
            }],
        );
        (sym, title, dup_a, icon_inst)
    };

    let (var_def, def_title, def_dup_a, def_icon) =
        build_variant(&mut doc, &mut history, "State=Default", 0.0);
    let (var_hov, hov_title, _hov_dup_a, hov_icon) =
        build_variant(&mut doc, &mut history, "State=Hover", 130.0);

    let inst = instantiate(&mut doc, &mut history, var_def, page, [300.0, 160.0]);
    let def_icon_key = doc.node(def_icon).unwrap().override_key();
    let hov_icon_key = doc.node(hov_icon).unwrap().override_key();
    let leaf_key = doc.node(icon_leaf).unwrap().override_key();
    let def_title_key = doc.node(def_title).unwrap().override_key();
    let hov_title_key = doc.node(hov_title).unwrap().override_key();
    let def_dup_key = doc.node(def_dup_a).unwrap().override_key();

    set_chars(
        &mut doc,
        &mut history,
        inst,
        &[def_icon_key, leaf_key],
        "CustomStar",
    );
    set_chars(
        &mut doc,
        &mut history,
        inst,
        &[def_title_key],
        "CustomTitle",
    );
    set_chars(
        &mut doc,
        &mut history,
        inst,
        &[def_dup_key],
        "AmbiguousEdit",
    );

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SwitchVariant {
            instance: inst,
            variants: vec![("State".into(), "Hover".into())],
        }],
    );

    assert_eq!(
        doc.node(inst)
            .unwrap()
            .data
            .get("overriddenSymbolID")
            .and_then(Val::as_guid),
        Some(var_hov)
    );
    assert_eq!(
        resolved_text_at(&doc, &[inst, hov_icon_key, leaf_key]).as_deref(),
        Some("CustomStar"),
        "multi-segment nested override did not survive SwitchVariant"
    );
    assert_eq!(
        resolved_text_at(&doc, &[inst, hov_title_key]).as_deref(),
        Some("CustomTitle"),
        "unique Title override did not migrate"
    );
    let ov_paths = override_paths(&doc, inst, &["symbolData", "symbolOverrides"]);
    assert!(
        ov_paths.contains(&vec![def_dup_key]),
        "ambiguous duplicate (kind, name) override was arbitrarily remapped: {ov_paths:?}"
    );
}

/// `resolve_path` and `tree_path` prefer exact `override_key()` over a raw `id` fallback,
/// matching `resolve_instance` in both child orders.
#[test]
fn resolve_path_prefers_exact_override_key_over_raw_id_fallback() {
    for raw_id_first_in_children in [false, true] {
        let (mut doc, page, mut history) = open_doc("structure.fig");
        let sym = create_component(
            &mut doc,
            &mut history,
            page,
            Some("KeyedMaster"),
            [0.0, 0.0, 120.0, 40.0],
        );

        let (raw_node, exact_node) = if raw_id_first_in_children {
            let a = create_text(&mut doc, &mut history, sym, "RawIdNode", "WrongRawId");
            let b = create_text(&mut doc, &mut history, sym, "ExactKeyNode", "ExactKey");
            (a, b)
        } else {
            let b = create_text(&mut doc, &mut history, sym, "ExactKeyNode", "ExactKey");
            let a = create_text(&mut doc, &mut history, sym, "RawIdNode", "WrongRawId");
            (a, b)
        };

        // Give `raw_node` another `overrideKey`, and give `exact_node` `overrideKey == raw_node`.
        let mut keys_txn = Txn::new("wire colliding overrideKey");
        keys_txn.set_field(raw_node, "overrideKey", Guid(916, 99).to_val());
        keys_txn.set_field(exact_node, "overrideKey", raw_node.to_val());
        doc.apply_txn(&keys_txn).unwrap();

        let inst = instantiate(&mut doc, &mut history, sym, page, [150.0, 0.0]);
        let query_path = InstancePath::new(vec![inst, raw_node]).unwrap();
        let walk = resolve_instance(&doc, inst).unwrap();
        let walked = walk.nodes.iter().find(|r| r.path == query_path).unwrap();
        let resolved = resolve_path(&doc, &query_path).unwrap();
        let chain = tree_path(&doc, &query_path).unwrap();

        assert_eq!(walked.node, exact_node);
        assert_eq!(
            resolved.node, exact_node,
            "resolve_path picked raw-id fallback over exact overrideKey (order={raw_id_first_in_children})"
        );
        assert_eq!(
            resolved_text_at(&doc, &[inst, raw_node]).as_deref(),
            Some("ExactKey")
        );
        assert_eq!(
            chain,
            vec![inst, exact_node],
            "tree_path picked raw-id fallback over exact overrideKey"
        );
    }
}

/// `set_component_prop_assignment` validates GUID prop existence, `ComponentPropVal` type match
/// across master `SYMBOL` and parent `STATE_GROUP` definitions, and `SYMBOL` target validity for
/// `InstanceSwap`.
#[test]
fn set_component_prop_validates_prop_existence_types_and_swap_targets() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let fx = PropCardFixture::new(&mut doc, &mut history, page, true, 917);
    let plain_rect = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        Some("NotASymbol"),
        [0.0, 80.0, 32.0, 32.0],
    );

    // 1. Unknown GUID rejects atomically.
    assert_prop_err(
        &mut doc,
        &mut history,
        fx.inst,
        "999:999",
        ComponentPropVal::Bool(false),
        "not found",
    );

    // 2. Mismatched types (by GUID and by name) reject atomically.
    assert_prop_err(
        &mut doc,
        &mut history,
        fx.inst,
        fx.def_text.to_string(),
        ComponentPropVal::Bool(true),
        "TEXT",
    );
    assert_prop_err(
        &mut doc,
        &mut history,
        fx.inst,
        fx.def_bool.to_string(),
        ComponentPropVal::Text("wrong".into()),
        "BOOL",
    );
    assert_prop_err(
        &mut doc,
        &mut history,
        fx.inst,
        "Icon",
        ComponentPropVal::Bool(false),
        "INSTANCE_SWAP",
    );

    // 3. InstanceSwap rejects missing GUID and non-SYMBOL targets atomically.
    assert_prop_err(
        &mut doc,
        &mut history,
        fx.inst,
        "Icon",
        ComponentPropVal::InstanceSwap(Guid(9999, 9999)),
        "SYMBOL",
    );
    assert_prop_err(
        &mut doc,
        &mut history,
        fx.inst,
        "Icon",
        ComponentPropVal::InstanceSwap(plain_rect),
        "SYMBOL",
    );
    assert!(
        resolved_texts(&doc, fx.inst).contains(&"IconA".to_string()),
        "rejected InstanceSwap must leave IconA intact"
    );

    // 4. Matching GUID queries on both master SYMBOL and parent STATE_GROUP succeed.
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetComponentProp {
                instance: fx.inst,
                prop: fx.def_text.to_string(),
                val: ComponentPropVal::Text("ValidGuidText".into()),
            },
            EditOp::SetComponentProp {
                instance: fx.inst,
                prop: fx.def_bool.to_string(),
                val: ComponentPropVal::Bool(false),
            },
            EditOp::SetComponentProp {
                instance: fx.inst,
                prop: fx.def_swap.to_string(),
                val: ComponentPropVal::InstanceSwap(fx.icon_b),
            },
        ],
    );
    let label_key = doc.node(fx.label).unwrap().override_key();
    let badge_key = doc.node(fx.badge).unwrap().override_key();
    assert_eq!(
        resolved_text_at(&doc, &[fx.inst, label_key]).as_deref(),
        Some("ValidGuidText")
    );
    assert_eq!(
        resolve_path(&doc, &InstancePath::new(vec![fx.inst, badge_key]).unwrap())
            .unwrap()
            .data
            .flag("visible"),
        Some(false)
    );
    assert!(
        resolved_texts(&doc, fx.inst).contains(&"IconB".to_string()),
        "valid InstanceSwap did not resolve to IconB"
    );
}

/// Figma gives a duplicated or pasted instance its own slot content, nested slots included.
#[test]
fn a_duplicated_or_pasted_instance_gets_its_own_slot_content() {
    let (mut doc, page, mut history) = open_doc("motion.fig");
    let (outer, outer_prop) = slot_card_with_placeholder(&mut doc, &mut history, page);
    let (inner, inner_prop) = slot_card_with_placeholder(&mut doc, &mut history, page);
    let instance = instantiate(&mut doc, &mut history, outer, page, [100.0, 0.0]);
    let content = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateSlotContent {
            instance,
            prop: outer_prop.to_string(),
            component: Some(inner),
        }],
    )[0];
    let nested = doc.children(content)[0];
    let nested_content = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateSlotContent {
            instance: nested,
            prop: inner_prop.to_string(),
            component: None,
        }],
    )[0];

    let assert_own_content = |doc: &Document, copy: Guid| {
        let copy_content = slot_content_of(doc, copy).expect("the copy keeps its assignment");
        assert_ne!(
            copy_content, content,
            "the copy shares the original's content"
        );
        let node = doc.node(copy_content).unwrap();
        assert_eq!(node.data.flag("isSlotContent"), Some(true));
        assert_eq!(
            node.data.get("overrideKey").and_then(Val::as_guid),
            Some(Guid(u32::MAX, u32::MAX))
        );
        assert_eq!(node.parent, doc.node(content).unwrap().parent);
        let copy_nested = doc.children(copy_content)[0];
        assert_ne!(copy_nested, nested);
        let copy_nested_content = slot_content_of(doc, copy_nested).unwrap();
        assert_ne!(copy_nested_content, nested_content);
        assert_eq!(
            doc.node(copy_nested_content)
                .unwrap()
                .data
                .flag("isSlotContent"),
            Some(true)
        );
    };

    let before = doc.to_bytes().unwrap();
    let copy = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DuplicateNode {
            target: instance,
            dx: 0.0,
            dy: 50.0,
        }],
    )[0];
    assert_own_content(&doc, copy);
    assert_eq!(slot_content_of(&doc, instance), Some(content));

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("slot-copy.fig");
    doc.save(&path).unwrap();
    assert_own_content(&Document::open(&path).unwrap(), copy);
    history.undo(&mut doc).unwrap().unwrap();
    assert_eq!(doc.to_bytes().unwrap(), before);

    let kiwi = encode_subset_kiwi(&doc, &[instance], 1, "").unwrap();
    let (txn, pasted) = paste_kiwi_into(&doc, &kiwi, page, (0.0, 50.0)).unwrap();
    history.execute(&mut doc, txn).unwrap();
    assert_own_content(&doc, pasted[0]);

    // Into another file, the content has to travel with the layer.
    let (mut other, other_page, mut other_history) = open_doc("motion.fig");
    let (txn, pasted) = paste_kiwi_into(&other, &kiwi, other_page, (0.0, 0.0)).unwrap();
    other_history.execute(&mut other, txn).unwrap();
    let travelled = slot_content_of(&other, pasted[0]).unwrap();
    let frame = other.node(travelled).expect("the content frame was pasted");
    assert_eq!(frame.data.flag("isSlotContent"), Some(true));
    assert!(other.internal_pages.contains(&frame.parent.unwrap()));
    let travelled_nested = other.children(travelled)[0];
    let nested_frame = slot_content_of(&other, travelled_nested).unwrap();
    assert!(other.node(nested_frame).is_some());
}

/// Detaching keeps what the slot showed, not the component's default content.
#[test]
fn detaching_an_instance_keeps_its_slot_content() {
    let (mut doc, page, mut history) = open_doc("motion.fig");
    let (slot_card, prop) = slot_card_with_placeholder(&mut doc, &mut history, page);
    let instance = instantiate(&mut doc, &mut history, slot_card, page, [100.0, 0.0]);
    let picked = create_component(
        &mut doc,
        &mut history,
        page,
        Some("Picked"),
        [0.0, 200.0, 20.0, 20.0],
    );
    let content = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateSlotContent {
            instance,
            prop: prop.to_string(),
            component: Some(picked),
        }],
    )[0];
    let before = doc.to_bytes().unwrap();
    let frame = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DetachInstance { instance }],
    )[0];

    let slot = doc.children(frame)[0];
    let placed: Vec<Guid> = doc.children(slot).to_vec();
    assert_eq!(placed.len(), 1, "the slot content is gone after detach");
    let child = doc.node(placed[0]).unwrap();
    assert_eq!(child.kind, "INSTANCE");
    assert_eq!(
        child
            .data
            .path(&["symbolData", "symbolID"])
            .and_then(Val::as_guid),
        Some(picked)
    );
    // The content frame stays, as it does when Figma deletes an instance.
    assert!(doc.node(content).is_some());
    history.undo(&mut doc).unwrap().unwrap();
    assert_eq!(doc.to_bytes().unwrap(), before);
}
