//! Preferred values for `INSTANCE_SWAP` properties and the `SLOT` property type:
//! - `set_preferred_values` stores `{type, key}` entries for keyed local components and sets,
//!   refuses anything else whole, and keeps the fields of `preferredValues` it does not own.
//! - `add_prop` with `PropKind::Slot` writes an empty slot definition only when the file's
//!   schema has the `SLOT` property type.
//! - NUMBER properties store a finite 32-bit `floatValue`, round-trip through bytes and bind to
//!   no layer field.

mod common;

use common::{
    apply_field, assert_atomic_err_contains, create_component, create_named_shape, open_doc,
    run_ops,
};
use figstudio_fig::edit::component_props::{PropViewValue, component_props, instance_props};
use figstudio_fig::edit::instances::ComponentPropVal;
use figstudio_fig::edit::{ComponentPropKind, EditOp, History};
use figstudio_fig::{Document, Guid, Obj, Val};

const KEY_ICON: &str = "1111111111111111111111111111111111111111";

fn prop_def(doc: &Document, component: Guid, prop: Guid) -> Val {
    doc.node(component)
        .unwrap()
        .data
        .get("componentPropDefs")
        .unwrap()
        .items()
        .iter()
        .find(|d| d.get("id").and_then(Val::as_guid) == Some(prop))
        .unwrap()
        .clone()
        .into_owned()
}

/// The `(type, key)` of each stored preferred value of the `INSTANCE_SWAP` definition `prop`.
fn preferred_entries(doc: &Document, component: Guid, prop: Guid) -> Vec<(String, String)> {
    let def = prop_def(doc, component, prop);
    let Some(entries) = def.path(&["preferredValues", "instanceSwapValues"]) else {
        return Vec::new();
    };
    entries
        .items()
        .iter()
        .map(|e| {
            (
                e.text("type").unwrap_or_default().to_string(),
                e.text("key").unwrap_or_default().to_string(),
            )
        })
        .collect()
}

fn preferred_string_values(doc: &Document, component: Guid, prop: Guid) -> Vec<String> {
    prop_def(doc, component, prop)
        .path(&["preferredValues", "stringValues"])
        .map(|v| {
            v.items()
                .iter()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn swap_prop(doc: &mut Document, history: &mut History, component: Guid, default: Guid) -> Guid {
    run_ops(
        doc,
        history,
        &[EditOp::AddComponentProp {
            component,
            name: "Icon slot".into(),
            kind: ComponentPropKind::InstanceSwap,
            default: Some(ComponentPropVal::InstanceSwap(default)),
        }],
    )[0]
}

#[test]
fn preferred_values_round_trip_and_keep_fields_they_do_not_own() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let icon = create_component(
        &mut doc,
        &mut history,
        page,
        Some("Icon"),
        [0.0, 0.0, 16.0, 16.0],
    );
    apply_field(&mut doc, icon, "key", Val::Str(KEY_ICON.into()));
    let button = create_component(
        &mut doc,
        &mut history,
        page,
        Some("Button"),
        [0.0, 0.0, 40.0, 30.0],
    );
    let prop = swap_prop(&mut doc, &mut history, button, icon);

    // A `stringValues` entry the engine does not write must survive the edit.
    let mut defs = doc
        .node(button)
        .unwrap()
        .data
        .get("componentPropDefs")
        .unwrap()
        .items()
        .to_vec();
    for d in &mut defs {
        if d.get("id").and_then(Val::as_guid) == Some(prop) {
            d.set(
                "preferredValues",
                Val::Obj(Obj::from([(
                    "stringValues",
                    Val::Arr(vec![Val::Str("Small".into())]),
                )])),
            );
        }
    }
    apply_field(&mut doc, button, "componentPropDefs", Val::Arr(defs));

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetPreferredValues {
            component: button,
            prop: prop.to_string(),
            values: vec![icon],
        }],
    );
    assert_eq!(
        preferred_entries(&doc, button, prop),
        vec![("COMPONENT".to_string(), KEY_ICON.to_string())]
    );
    assert_eq!(preferred_string_values(&doc, button, prop), ["Small"]);
    let view = component_props(&doc, button)
        .into_iter()
        .find(|p| p.id == Some(prop))
        .unwrap();
    assert_eq!(view.preferred, vec![icon]);

    // The stored form reads back after a save and reopen.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preferred.fig");
    doc.save(&path).unwrap();
    let reopened = Document::open(&path).unwrap();
    assert_eq!(
        preferred_entries(&reopened, button, prop),
        vec![("COMPONENT".to_string(), KEY_ICON.to_string())]
    );

    // Clearing removes the entries and keeps the stored strings.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetPreferredValues {
            component: button,
            prop: prop.to_string(),
            values: Vec::new(),
        }],
    );
    assert!(preferred_entries(&doc, button, prop).is_empty());
    assert_eq!(preferred_string_values(&doc, button, prop), ["Small"]);
}

#[test]
fn preferred_values_refuse_keyless_non_components_and_other_kinds_whole() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let icon = create_component(
        &mut doc,
        &mut history,
        page,
        Some("Icon"),
        [0.0, 0.0, 16.0, 16.0],
    );
    let button = create_component(
        &mut doc,
        &mut history,
        page,
        Some("Button"),
        [0.0, 0.0, 40.0, 30.0],
    );
    let frame = create_named_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("Plain"),
        [0.0, 0.0, 8.0, 8.0],
    );
    apply_field(&mut doc, frame, "key", Val::Str(KEY_ICON.into()));
    let prop = swap_prop(&mut doc, &mut history, button, icon);
    let bool_prop = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::AddComponentProp {
            component: button,
            name: "Visible".into(),
            kind: ComponentPropKind::Bool,
            default: Some(ComponentPropVal::Bool(true)),
        }],
    )[0];

    // `icon` has no library key yet.
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::SetPreferredValues {
            component: button,
            prop: prop.to_string(),
            values: vec![icon],
        }],
        "library key",
    );
    // A keyed frame that is not a component.
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::SetPreferredValues {
            component: button,
            prop: prop.to_string(),
            values: vec![frame],
        }],
        "not a component",
    );
    // Only instance-swap properties have preferred values.
    apply_field(&mut doc, icon, "key", Val::Str(KEY_ICON.into()));
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::SetPreferredValues {
            component: button,
            prop: bool_prop.to_string(),
            values: vec![icon],
        }],
        "INSTANCE_SWAP",
    );
    // Each component at most once.
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::SetPreferredValues {
            component: button,
            prop: prop.to_string(),
            values: vec![icon, icon],
        }],
        "more than once",
    );
    assert!(preferred_entries(&doc, button, prop).is_empty());
}

#[test]
fn slot_property_is_added_with_its_empty_default_when_the_schema_has_slots() {
    let (mut doc, page, mut history) = open_doc("motion.fig");
    let set = create_component(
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
            component: set,
            name: "Content".into(),
            kind: ComponentPropKind::Slot,
            default: None,
        }],
    )[0];

    let def = prop_def(&doc, set, prop);
    assert_eq!(def.text("type"), Some("SLOT"));
    assert!(
        def.get("initialValue")
            .is_some_and(|v| matches!(v, Val::Obj(o) if o.is_empty()))
    );
    assert_eq!(
        def.path(&["varValue", "value", "slotContentIdValue", "guid"])
            .and_then(Val::as_guid),
        Some(Guid(u32::MAX, u32::MAX))
    );

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("slot.fig");
    doc.save(&path).unwrap();
    let reopened = Document::open(&path).unwrap();
    assert_eq!(prop_def(&reopened, set, prop).text("type"), Some("SLOT"));

    // A slot has no default value to give.
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::AddComponentProp {
            component: set,
            name: "Other".into(),
            kind: ComponentPropKind::Slot,
            default: Some(ComponentPropVal::Bool(true)),
        }],
        "no default",
    );
}

#[test]
fn slot_property_is_refused_when_the_schema_has_no_slot_type() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let set = create_component(
        &mut doc,
        &mut history,
        page,
        Some("Card"),
        [0.0, 0.0, 40.0, 30.0],
    );
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::AddComponentProp {
            component: set,
            name: "Content".into(),
            kind: ComponentPropKind::Slot,
            default: None,
        }],
        "SLOT",
    );
}

/// A NUMBER property: added with a default, assigned on an instance, and read back after a
/// byte round trip. It binds to no layer field.
#[test]
fn number_property_is_added_assigned_and_round_trips_through_bytes() {
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let component = create_component(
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
            component,
            name: "Gap".into(),
            kind: ComponentPropKind::Number,
            default: Some(ComponentPropVal::Number(4.5)),
        }],
    )[0];
    let def = prop_def(&doc, component, prop);
    assert_eq!(def.text("type"), Some("NUMBER"));
    assert_eq!(
        def.path(&["initialValue", "floatValue"])
            .and_then(Val::as_f32),
        Some(4.5)
    );

    let inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: component,
            parent: page,
            x: 0.0,
            y: 100.0,
        }],
    )[0];
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: prop.to_string(),
            val: ComponentPropVal::Number(12.0),
        }],
    );

    let bytes = doc.to_bytes().unwrap();
    let back = Document::from_bytes(&bytes).unwrap();
    let assigned = instance_props(&back, inst)
        .into_iter()
        .find(|p| p.id == Some(prop))
        .unwrap();
    assert_eq!(assigned.value, PropViewValue::Number(12.0));
    let default = component_props(&back, component)
        .into_iter()
        .find(|p| p.id == Some(prop))
        .unwrap();
    assert_eq!(default.value, PropViewValue::Number(4.5));
}

/// A NUMBER value must be finite and fit the file's 32-bit float; a type mismatch, an unknown
/// property and a layer bind are refused whole, leaving the instance's value unchanged.
#[test]
fn number_property_refuses_bad_values_and_leaves_the_document_unchanged() {
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let component = create_component(
        &mut doc,
        &mut history,
        page,
        Some("Card"),
        [0.0, 0.0, 40.0, 30.0],
    );
    let number = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::AddComponentProp {
            component,
            name: "Gap".into(),
            kind: ComponentPropKind::Number,
            default: Some(ComponentPropVal::Number(1.0)),
        }],
    )[0];
    let flag = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::AddComponentProp {
            component,
            name: "Visible".into(),
            kind: ComponentPropKind::Bool,
            default: Some(ComponentPropVal::Bool(true)),
        }],
    )[0];
    let dot = create_named_shape(
        &mut doc,
        &mut history,
        "ELLIPSE",
        component,
        Some("Dot"),
        [0.0, 0.0, 8.0, 8.0],
    );
    let inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: component,
            parent: page,
            x: 0.0,
            y: 100.0,
        }],
    )[0];
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: number.to_string(),
            val: ComponentPropVal::Number(12.0),
        }],
    );

    for bad in [f64::NAN, f64::INFINITY, 1e300] {
        assert_atomic_err_contains(
            &mut doc,
            &mut history,
            &[EditOp::SetComponentProp {
                instance: inst,
                prop: number.to_string(),
                val: ComponentPropVal::Number(bad),
            }],
            "finite 32-bit",
        );
    }
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: flag.to_string(),
            val: ComponentPropVal::Number(2.0),
        }],
        "has type BOOL, expected NUMBER",
    );
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: number.to_string(),
            val: ComponentPropVal::Bool(true),
        }],
        "has type NUMBER, expected BOOL",
    );
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: "9:9999".into(),
            val: ComponentPropVal::Number(1.0),
        }],
        "not found",
    );
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::AddComponentProp {
            component,
            name: "Other".into(),
            kind: ComponentPropKind::Number,
            default: Some(ComponentPropVal::Bool(true)),
        }],
        "needs a NUMBER default",
    );
    assert_atomic_err_contains(
        &mut doc,
        &mut history,
        &[EditOp::BindComponentProp {
            node: dot,
            prop: number.to_string(),
        }],
        "bind to layers",
    );

    let value = instance_props(&doc, inst)
        .into_iter()
        .find(|p| p.id == Some(number))
        .unwrap();
    assert_eq!(value.value, PropViewValue::Number(12.0));
}
