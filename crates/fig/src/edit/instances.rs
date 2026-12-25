//! Components (`SYMBOL`), Variants (`STATE_GROUP`), Component Properties, Instance Overrides
//! (`symbolData.symbolOverrides`), Instance Swap, and Detach Instance.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::edit::geometry::{
    SHAPE_GEOMETRY_INPUTS, STROKE_SHAPE_INPUTS, TEXT_LAYOUT_INPUTS, encode_path_commands,
    has_visible_paints, make_path_entry, matrix_2x3, rebuild_shape_geometry, vector_is_rescalable,
};
use crate::edit::styles_vars::ensure_internal_canvas;
use crate::edit::{GuidAlloc, Txn, fractional};
use crate::resolve::{
    MAX_RESOLVED_NODES, Overrides, SHAPE_GEOMETRY, STYLED_PAINTS, SWAP_INHERITED, definitions,
    inherit_swapped, merge, scale_inherited, swap_inherited_patch, symbol_id,
};
use crate::{Document, FigError, Guid, Node, Obj, Val, intern};

/// Typed component property value for `componentPropAssignments`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ComponentPropVal {
    Bool(bool),
    Text(String),
    Number(f64),
    InstanceSwap(#[serde(with = "crate::edit::ops::guid_wire")] Guid),
    Slot(#[serde(with = "crate::edit::ops::guid_wire")] Guid),
}

/// The `ComponentPropValue` of a NUMBER: a finite value that the file's 32-bit float holds.
pub(crate) fn number_value(n: f64) -> Result<Obj, FigError> {
    if !(n as f32).is_finite() {
        return Err(FigError::malformed(format!(
            "a NUMBER property needs a finite 32-bit value, got {n}"
        )));
    }
    Ok(Obj::from([("floatValue", Val::Float(n))]))
}

/// Sets or merges fields on an inner node inside `outermost_instance` via `symbolOverrides`.
/// `override_path` is the sequence of `Node::override_key()` GUIDs from inside the outermost
/// instance down to the target node (matching [`crate::resolve::Overrides`]).
pub fn set_instance_override(
    doc: &Document,
    txn: &mut Txn,
    outermost_instance: Guid,
    override_path: &[Guid],
    fields: Obj,
    unset: &[String],
) -> Result<(), FigError> {
    if override_path.is_empty() {
        return Err(FigError::malformed("override_path cannot be empty"));
    }
    let Some(inst) = doc.node(outermost_instance) else {
        return Err(FigError::malformed(format!(
            "missing instance {outermost_instance}"
        )));
    };
    if inst.kind != "INSTANCE" {
        return Err(FigError::malformed(format!(
            "node {outermost_instance} is {}, expected INSTANCE",
            inst.kind
        )));
    }

    let mut sym_data = inst
        .data
        .get("symbolData")
        .cloned()
        .unwrap_or_else(|| Val::Obj(Obj::new()))
        .into_owned();
    let mut list: Vec<Val> = sym_data
        .get("symbolOverrides")
        .map(|v| v.items().to_vec())
        .unwrap_or_default();

    let target_guids: Vec<Val> = override_path.iter().map(|g| g.to_val()).collect();
    let existing_pos = list
        .iter()
        .position(|entry| path_guids(entry) == override_path);

    let mut entry_obj = match existing_pos {
        Some(idx) => match list.remove(idx).into_owned() {
            Val::Obj(o) => o,
            _ => Obj::new(),
        },
        None => Obj::new(),
    };
    entry_obj.insert(
        "guidPath",
        Val::Obj(Obj::from([("guids", Val::Arr(target_guids))])),
    );
    for u in unset {
        if u != "guidPath" {
            entry_obj.remove(u);
        }
    }
    for (k, v) in fields.iter() {
        if k == "guidPath" {
            continue;
        }
        entry_obj.insert(k, v.clone());
        for (style_key, paint_key) in STYLED_PAINTS {
            if k == paint_key && fields.get(style_key).is_none() {
                entry_obj.remove(style_key);
            }
        }
    }
    if entry_obj.len() > 1 {
        list.push(Val::Obj(entry_obj));
    }
    sym_data.set("symbolOverrides", Val::Arr(list));

    let mut set = Obj::new();
    set.insert("symbolData", sym_data);

    strip_stale_derived(inst, override_path, &mut set);
    txn.modify(outermost_instance, set, Vec::new());
    Ok(())
}

/// Drops the `derivedSymbolData` entry of `override_path` (stale once its override changes)
/// so layout and ink recompute cleanly; entries of other paths stay.
fn strip_stale_derived(inst: &Node, override_path: &[Guid], set: &mut Obj) {
    if let Some(derived) = inst.data.get("derivedSymbolData") {
        let kept: Vec<Val> = derived
            .items()
            .iter()
            .filter(|e| path_guids(e) != override_path)
            .cloned()
            .collect();
        set.insert("derivedSymbolData", Val::Arr(kept));
    }
}

/// Resets one field, one `override_path`, or all overrides on `outermost_instance`.
pub fn reset_instance_override(
    doc: &Document,
    txn: &mut Txn,
    outermost_instance: Guid,
    override_path: Option<&[Guid]>,
    field: Option<&str>,
) -> Result<(), FigError> {
    let Some(inst) = doc.node(outermost_instance) else {
        return Err(FigError::malformed(format!(
            "missing instance {outermost_instance}"
        )));
    };
    if inst.kind != "INSTANCE" {
        return Err(FigError::malformed(format!(
            "node {outermost_instance} is {}, expected INSTANCE",
            inst.kind
        )));
    }

    let mut set = Obj::new();
    let mut unset = Vec::new();
    let mut sym_data = inst
        .data
        .get("symbolData")
        .cloned()
        .unwrap_or_else(|| Val::Obj(Obj::new()))
        .into_owned();

    match (override_path, field) {
        (None, _) => {
            sym_data.set("symbolOverrides", Val::Arr(Vec::new()));
            set.insert("symbolData", sym_data);
            if let (Some(cur_sym), Some(orig_sym)) = (
                inst.data.get("overriddenSymbolID").and_then(Val::as_guid),
                inst.data
                    .path(&["symbolData", "symbolID"])
                    .and_then(Val::as_guid),
            ) {
                swap_inherited_patch(
                    doc,
                    &inst.data,
                    cur_sym,
                    orig_sym,
                    &AUTO_LAYOUT_CONTAINER,
                    &mut set,
                    &mut unset,
                );
            }
            for k in [
                "overriddenSymbolID",
                "componentPropAssignments",
                "derivedSymbolData",
            ] {
                if inst.data.get(k).is_some() && !unset.iter().any(|u| u == k) {
                    unset.push(k.to_string());
                }
            }
        }
        (Some(path), None) => {
            let kept: Vec<Val> = sym_data
                .get("symbolOverrides")
                .map(Val::items)
                .unwrap_or_default()
                .iter()
                .filter(|e| path_guids(e) != path)
                .cloned()
                .collect();
            sym_data.set("symbolOverrides", Val::Arr(kept));
            set.insert("symbolData", sym_data);
            strip_stale_derived(inst, path, &mut set);
        }
        (Some(path), Some(f)) => {
            let mut out = Vec::new();
            for item in sym_data
                .get("symbolOverrides")
                .map(Val::items)
                .unwrap_or_default()
            {
                if path_guids(item) == path {
                    if let Val::Obj(mut o) = item.clone().into_owned() {
                        o.remove(f);
                        if o.len() > 1 {
                            out.push(Val::Obj(o));
                        }
                    }
                } else {
                    out.push(item.clone());
                }
            }
            sym_data.set("symbolOverrides", Val::Arr(out));
            set.insert("symbolData", sym_data);
            strip_stale_derived(inst, path, &mut set);
        }
    }
    txn.modify(outermost_instance, set, unset);
    Ok(())
}

/// Whether `root`'s content reaches `target`: through its children, the components its
/// instances show, and the slot or swap values it holds.
fn depends_on(doc: &Document, root: Guid, target: Guid) -> bool {
    let mut pending = vec![root];
    let mut seen = HashSet::new();
    while let Some(id) = pending.pop() {
        if id == target {
            return true;
        }
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = doc.node(id) else { continue };
        pending.extend(doc.children(id).iter().copied());
        pending.extend(referenced_ids(&node.data));
    }
    false
}

/// The nodes a node's data draws: the component of an instance and of its nested swaps, and the
/// slot content or swapped component of its property assignments.
fn referenced_ids(data: &Val) -> Vec<Guid> {
    let mut ids: Vec<Guid> = symbol_id(data).into_iter().collect();
    for entry in data
        .path(&["symbolData", "symbolOverrides"])
        .map(Val::items)
        .unwrap_or_default()
    {
        ids.extend(referenced_ids(entry));
    }
    for assignment in data
        .get("componentPropAssignments")
        .map(Val::items)
        .unwrap_or_default()
    {
        ids.extend(
            assignment
                .path(&["varValue", "value", "slotContentIdValue", "guid"])
                .and_then(Val::as_guid)
                .filter(|id| *id != Guid(u32::MAX, u32::MAX)),
        );
        ids.extend(
            assignment
                .path(&["value", "guidValue"])
                .and_then(Val::as_guid),
        );
    }
    ids
}

/// Checks that `content_id` may fill a slot of `instance_id`: a `FRAME` flagged `isSlotContent`
/// on a canvas, whose content does not reach the instance (it would draw itself).
fn check_slot_content(doc: &Document, instance_id: Guid, content_id: Guid) -> Result<(), FigError> {
    let valid = doc.node(content_id).is_some_and(|content| {
        content.kind == "FRAME"
            && content.data.flag("isSlotContent") == Some(true)
            && content
                .parent
                .and_then(|p| doc.node(p))
                .is_some_and(|p| p.kind == "CANVAS")
    });
    if !valid {
        return Err(FigError::malformed(format!(
            "node {content_id} is not a slot content FRAME"
        )));
    }
    if depends_on(doc, content_id, instance_id) {
        return Err(FigError::malformed("slot assignment creates a cycle"));
    }
    Ok(())
}

/// A `ComponentPropAssignment` whose `value` holds `value` (`boolValue`, `textValue`, ...).
fn prop_assignment(def_id: Guid, value: Obj) -> Val {
    Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        ("value", Val::Obj(value)),
    ]))
}

/// The `ComponentPropAssignment` that fills slot `def_id` with the content frame `content_id`,
/// in the shape Figma stores: the content id sits in `varValue` and `value` is empty.
pub(crate) fn slot_assignment(def_id: Guid, content_id: Guid) -> Val {
    let slot_value = Obj::from([(
        "slotContentIdValue",
        Val::Obj(Obj::from([("guid", content_id.to_val())])),
    )]);
    let var_value = Obj::from([
        ("value", Val::Obj(slot_value)),
        ("dataType", Val::Enum(intern("SLOT_CONTENT_ID"))),
        ("resolvedDataType", Val::Enum(intern("SLOT_CONTENT_ID"))),
    ]);
    Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        ("value", Val::Obj(Obj::new())),
        ("varValue", Val::Obj(var_value)),
    ]))
}

/// Replaces the assignment for `def_id` on `inst` with `assignment` (one edit, stale derived
/// caches cleared).
fn write_prop_assignment(inst: &Node, txn: &mut Txn, def_id: Guid, assignment: Val) {
    let mut list: Vec<Val> = inst
        .data
        .get("componentPropAssignments")
        .map(|v| v.items().to_vec())
        .unwrap_or_default();
    list.retain(|a| a.get("defID").and_then(Val::as_guid) != Some(def_id));
    list.push(assignment);
    let mut set = Obj::with_capacity(1);
    set.insert("componentPropAssignments", Val::Arr(list));
    let unset = if inst.data.get("derivedSymbolData").is_some() {
        vec!["derivedSymbolData".to_string()]
    } else {
        Vec::new()
    };
    txn.modify(inst.id, set, unset);
}

/// Assigns a `ComponentPropAssignment` (`BOOL`, `TEXT`, `NUMBER`, `INSTANCE_SWAP`, or `SLOT`) on
/// `instance_id` by property `defID` string (`"12:34"`) or human property name.
pub fn set_component_prop_assignment(
    doc: &Document,
    txn: &mut Txn,
    instance_id: Guid,
    prop_name_or_id: &str,
    val: ComponentPropVal,
) -> Result<(), FigError> {
    let Some(inst) = doc.node(instance_id) else {
        return Err(FigError::malformed(format!(
            "missing instance {instance_id}"
        )));
    };
    if inst.kind != "INSTANCE" {
        return Err(FigError::malformed(format!(
            "node {instance_id} is not INSTANCE"
        )));
    }

    let (def_id, def) = resolve_prop_def(doc, inst, prop_name_or_id).ok_or_else(|| {
        FigError::malformed(format!(
            "component property {prop_name_or_id:?} not found on instance {instance_id}"
        ))
    })?;
    let expected_type = match &val {
        ComponentPropVal::Bool(_) => "BOOL",
        ComponentPropVal::Text(_) => "TEXT",
        ComponentPropVal::Number(_) => "NUMBER",
        ComponentPropVal::InstanceSwap(_) => "INSTANCE_SWAP",
        ComponentPropVal::Slot(_) => "SLOT",
    };
    let actual_type = resolve_prop_def_type(doc, def);
    if actual_type != Some(expected_type) {
        return Err(FigError::malformed(format!(
            "component property {prop_name_or_id:?} ({def_id}) has type {}, expected {expected_type}",
            actual_type.unwrap_or("<missing>")
        )));
    }

    let assignment = match val {
        ComponentPropVal::Bool(b) => {
            prop_assignment(def_id, Obj::from([("boolValue", Val::Bool(b))]))
        }
        ComponentPropVal::Text(s) => prop_assignment(
            def_id,
            Obj::from([(
                "textValue",
                Val::Obj(Obj::from([("characters", Val::Str(s))])),
            )]),
        ),
        ComponentPropVal::Number(n) => prop_assignment(def_id, number_value(n)?),
        ComponentPropVal::InstanceSwap(sym) => {
            if doc.node(sym).is_none_or(|n| n.kind != "SYMBOL") {
                return Err(FigError::malformed(format!("node {sym} is not SYMBOL")));
            }
            prop_assignment(def_id, Obj::from([("guidValue", sym.to_val())]))
        }
        ComponentPropVal::Slot(content_id) => {
            check_slot_content(doc, instance_id, content_id)?;
            slot_assignment(def_id, content_id)
        }
    };
    write_prop_assignment(inst, txn, def_id, assignment);
    Ok(())
}

/// The node inside `symbol` whose slot content is bound to property `def_id`.
fn slot_placeholder(doc: &Document, symbol: Guid, def_id: Guid) -> Option<&Node> {
    let mut pending = vec![symbol];
    let mut seen = HashSet::new();
    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = doc.node(id) else { continue };
        if binds_slot(&node.data, def_id) {
            return Some(node);
        }
        pending.extend(doc.children(id).iter().copied());
    }
    None
}

/// Whether `data` (a placeholder) takes its slot content from property `def_id`.
fn binds_slot(data: &Val, def_id: Guid) -> bool {
    let by_ref = data
        .get("componentPropRefs")
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .any(|r| {
            r.text("componentPropNodeField") == Some("SLOT_CONTENT_ID")
                && r.get("defID").and_then(Val::as_guid) == Some(def_id)
        });
    let by_consumption = data
        .path(&["parameterConsumptionMap", "entries"])
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .any(|e| {
            e.text("variableField") == Some("SLOT_CONTENT_ID")
                && e.path(&["variableData", "value", "propRefValue", "defId"])
                    .and_then(Val::as_guid)
                    == Some(def_id)
        });
    by_ref || by_consumption
}

/// The content frame Figma adds for a slot: an `isSlotContent` `FRAME` on the internal canvas
/// that takes the shape and fills of the placeholder it fills.
fn content_frame(placeholder: &Node, content_id: Guid, canvas: Guid, position: &str) -> Obj {
    let mut obj = Obj::new();
    obj.insert("guid", content_id.to_val());
    obj.insert("phase", Val::Enum(intern("CREATED")));
    obj.insert("type", Val::Enum(intern("FRAME")));
    obj.insert("name", Val::Str(placeholder.name.clone()));
    obj.insert("visible", Val::Bool(true));
    obj.insert("opacity", Val::Float(1.0));
    obj.insert("isSlotContent", Val::Bool(true));
    obj.insert("overrideKey", Guid(u32::MAX, u32::MAX).to_val());
    for field in ["size", "transform"].into_iter().chain(
        SWAP_INHERITED
            .into_iter()
            .filter(|field| *field != "opacity"),
    ) {
        if let Some(value) = placeholder.data.get(field).cloned() {
            obj.insert(field, value);
        }
    }
    obj.insert(
        "parentIndex",
        Val::Obj(Obj::from([
            ("guid", canvas.to_val()),
            ("position", Val::Str(position.into())),
        ])),
    );
    obj
}

/// Creates the content frame for the slot `prop` of `instance_id` on the internal-only canvas,
/// assigns it to the slot and, when `component` is given, places an instance of it inside. All
/// of it is one edit. Returns the content frame.
pub fn create_slot_content(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
    instance_id: Guid,
    prop: &str,
    component: Option<Guid>,
) -> Result<Guid, FigError> {
    let Some(inst) = doc.node(instance_id).filter(|n| n.kind == "INSTANCE") else {
        return Err(FigError::malformed(format!(
            "node {instance_id} is not INSTANCE"
        )));
    };
    let (def_id, def) = resolve_prop_def(doc, inst, prop).ok_or_else(|| {
        FigError::malformed(format!(
            "component property {prop:?} not found on instance {instance_id}"
        ))
    })?;
    if resolve_prop_def_type(doc, def) != Some("SLOT") {
        return Err(FigError::malformed(format!(
            "component property {prop:?} is not a SLOT"
        )));
    }
    let placeholder = symbol_id(&inst.data)
        .and_then(|symbol| slot_placeholder(doc, symbol, def_id))
        .ok_or_else(|| {
            FigError::malformed(format!(
                "component property {prop:?} has no slot placeholder"
            ))
        })?;
    let component = match component {
        Some(id) => {
            let Some(sym) = doc.node(id).filter(|n| n.kind == "SYMBOL") else {
                return Err(FigError::malformed(format!("node {id} is not SYMBOL")));
            };
            // Checked before anything is created, so a refusal leaves the document as it was.
            if depends_on(doc, id, instance_id) {
                return Err(FigError::malformed("slot assignment creates a cycle"));
            }
            Some(sym)
        }
        None => None,
    };

    let canvas = ensure_internal_canvas(doc, txn, alloc)?;
    let content_id = alloc.next_guid();
    let last_pos = doc
        .children(canvas)
        .last()
        .and_then(|id| doc.node(*id))
        .map(|n| n.position.as_str());
    let pos = fractional::between(last_pos, None);
    txn.create_node(
        content_id,
        Val::Obj(content_frame(placeholder, content_id, canvas, &pos)),
    );
    if let Some(sym) = component {
        let child_id = alloc.next_guid();
        let child_pos = fractional::between(None, None);
        txn.create_node(
            child_id,
            Val::Obj(instance_fields(
                sym, child_id, content_id, &child_pos, 0.0, 0.0,
            )),
        );
    }
    write_prop_assignment(inst, txn, def_id, slot_assignment(def_id, content_id));
    Ok(content_id)
}

/// Switches `instance_id` to a sibling variant matching `variant_pairs` (`("Size", "Large")`)
/// inside its `STATE_GROUP`, migrating overrides by inner layer `(name, kind)` when `overrideKey`
/// differs across variants.
pub fn switch_instance_variant(
    doc: &Document,
    txn: &mut Txn,
    instance_id: Guid,
    variant_pairs: &[(String, String)],
) -> Result<Guid, FigError> {
    let Some(inst) = doc.node(instance_id) else {
        return Err(FigError::malformed(format!(
            "missing instance {instance_id}"
        )));
    };
    if inst.kind != "INSTANCE" {
        return Err(FigError::malformed(format!(
            "node {instance_id} is {}, expected INSTANCE",
            inst.kind
        )));
    }
    let cur_sym_id = crate::resolve::symbol_id(&inst.data)
        .ok_or_else(|| FigError::malformed("instance has no symbolID"))?;
    let Some(cur_sym) = doc.node(cur_sym_id) else {
        return Err(FigError::malformed(format!("missing symbol {cur_sym_id}")));
    };
    if cur_sym.kind != "SYMBOL" {
        return Err(FigError::malformed(format!(
            "node {cur_sym_id} is {}, expected SYMBOL",
            cur_sym.kind
        )));
    }
    let Some(group_id) = cur_sym.parent else {
        return Err(FigError::malformed("symbol has no parent state group"));
    };
    let Some(group) = doc.node(group_id) else {
        return Err(FigError::malformed(format!(
            "missing parent state group {group_id}"
        )));
    };
    if !is_state_group(group) {
        return Err(FigError::malformed(format!(
            "parent {group_id} of symbol {cur_sym_id} is not a state group"
        )));
    }

    let mut desired = parse_variant_name(&cur_sym.name);
    for (k, v) in variant_pairs {
        desired.insert(k.clone(), v.clone());
    }

    let target_sym = doc
        .children(group_id)
        .iter()
        .filter_map(|&cid| doc.node(cid))
        .filter(|n| n.kind == "SYMBOL")
        .find(|cand| {
            let props = parse_variant_name(&cand.name);
            desired.iter().all(|(k, v)| props.get(k) == Some(v))
        })
        .ok_or_else(|| FigError::malformed("no matching variant SYMBOL found in component set"))?;

    let target_id = target_sym.id;
    let old_key_by_sig = collect_layer_signatures(doc, cur_sym_id);
    let new_key_by_sig = collect_layer_signatures(doc, target_id);
    let mut key_remap: HashMap<Guid, Guid> = HashMap::new();
    for (sig, old_k) in old_key_by_sig {
        if let Some(&new_k) = new_key_by_sig.get(&sig) {
            key_remap.insert(old_k, new_k);
        }
    }

    let mut set = Obj::new();
    let mut unset = if inst.data.get("derivedSymbolData").is_some() {
        vec!["derivedSymbolData".to_string()]
    } else {
        Vec::new()
    };
    swap_inherited_patch(
        doc,
        &inst.data,
        cur_sym_id,
        target_id,
        &AUTO_LAYOUT_CONTAINER,
        &mut set,
        &mut unset,
    );
    set.insert("overriddenSymbolID", target_id.to_val());
    if let Some(mut sym_data) = inst.data.get("symbolData").cloned().map(Val::into_owned) {
        if let Some(Val::Arr(overrides)) = sym_data.get_mut("symbolOverrides") {
            for ov in overrides.iter_mut() {
                if let Some(Val::Arr(guids)) =
                    ov.get_mut("guidPath").and_then(|gp| gp.get_mut("guids"))
                    && !guids.is_empty()
                    && let Some(old_g) = guids[0].as_guid()
                    && let Some(&mapped_g) = key_remap.get(&old_g)
                {
                    guids[0] = mapped_g.to_val();
                }
            }
        }
        set.insert("symbolData", sym_data);
    }
    txn.modify(instance_id, set, unset);
    Ok(target_id)
}

/// Swaps `instance_id` to point at `new_symbol_id`.
pub fn swap_instance_symbol(
    doc: &Document,
    txn: &mut Txn,
    instance_id: Guid,
    new_symbol_id: Guid,
) -> Result<(), FigError> {
    let Some(inst) = doc.node(instance_id).filter(|n| n.kind == "INSTANCE") else {
        return Err(FigError::malformed(format!(
            "node {instance_id} is not INSTANCE"
        )));
    };
    if doc.node(new_symbol_id).is_none_or(|n| n.kind != "SYMBOL") {
        return Err(FigError::malformed(format!(
            "node {new_symbol_id} is not SYMBOL"
        )));
    }
    let mut unset = if inst.data.get("derivedSymbolData").is_some() {
        vec!["derivedSymbolData".to_string()]
    } else {
        Vec::new()
    };
    let mut set = Obj::new();
    if let Some(cur_sym_id) = symbol_id(&inst.data) {
        swap_inherited_patch(
            doc,
            &inst.data,
            cur_sym_id,
            new_symbol_id,
            &AUTO_LAYOUT_CONTAINER,
            &mut set,
            &mut unset,
        );
    }
    set.insert("overriddenSymbolID", new_symbol_id.to_val());
    txn.modify(instance_id, set, unset);
    Ok(())
}

/// Detaches `instance_id` into an independent `FRAME` subtree with every override, swap,
/// component property, and uniform scale materialized via the shared [`Overrides`] merge,
/// dropping or rebuilding stale derived text and path caches.
pub fn detach_instance(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
    instance_id: Guid,
) -> Result<Guid, FigError> {
    let Some(inst) = doc.node(instance_id) else {
        return Err(FigError::malformed(format!(
            "missing instance {instance_id}"
        )));
    };
    if inst.kind != "INSTANCE" {
        return Err(FigError::malformed(format!(
            "node {instance_id} is not INSTANCE"
        )));
    }

    let resolved = walk_instance_for_detach(doc, instance_id)?;

    let new_root_id = alloc.next_guid();
    let mut root_data = inst.data.clone().into_owned();
    materialize_instance_as_frame(doc, &inst.data, &mut root_data);
    if let Val::Obj(ref mut o) = root_data {
        o.insert("guid", new_root_id.to_val());
    }
    txn.create_node(new_root_id, root_data);

    // Materialize every resolved descendant in pre-order using a level stack + per-parent
    // sibling counters for fractional positions.
    let mut parent_stack: Vec<Guid> = vec![new_root_id];
    let mut sibling_prev: HashMap<Guid, Option<String>> = HashMap::new();
    for (idx, r) in resolved.iter().enumerate() {
        let depth = r.level.max(1);
        parent_stack.truncate(depth);
        let parent_guid = *parent_stack.last().unwrap_or(&new_root_id);

        let cid = alloc.next_guid();
        let mut data = r.data.clone();
        let has_expanded_kids = resolved
            .get(idx + 1)
            .is_some_and(|next| next.level > r.level);

        if data.text("type") == Some("INSTANCE") && has_expanded_kids {
            let base = doc.node(r.source).map_or(&r.data, |n| &n.data);
            materialize_instance_as_frame(doc, base, &mut data);
        }
        sanitize_detached_derived_caches(doc, txn, &mut data, r.stale);
        if let Val::Obj(ref mut o) = data {
            o.insert("guid", cid.to_val());
            o.remove("overrideKey");
            let prev_entry = sibling_prev.entry(parent_guid).or_insert(None);
            let pos = fractional::between(prev_entry.as_deref(), None);
            *prev_entry = Some(pos.clone());
            o.insert(
                "parentIndex",
                Val::Obj(Obj::from([
                    ("guid", parent_guid.to_val()),
                    ("position", Val::Str(pos)),
                ])),
            );
        }
        txn.create_node(cid, data);
        parent_stack.push(cid);
    }

    txn.delete_node(instance_id);
    Ok(new_root_id)
}

#[derive(Clone, Copy, Debug, Default)]
struct DetachStaleness {
    derived_text: bool,
    text_decorations: bool,
    fill_geometry: bool,
    stroke_geometry: bool,
    vector_data_changed: bool,
}

#[derive(Debug)]
struct DetachedNode {
    source: Guid,
    data: Val,
    level: usize,
    stale: DetachStaleness,
}

#[derive(Debug)]
enum DetachStep {
    Visit(Guid, Vec<Guid>, usize),
    Children(Guid, Vec<Guid>, usize, usize),
    Leave,
}

/// Decoration / text-style fields whose non-derived override invalidates `derivedTextData.decorations`
/// while preserving exact stored glyphs (mirrors `crates/render/src/lib.rs`).
const DECORATION_OVERRIDE_KEYS: [&str; 7] = [
    "textDecoration",
    "textDecorationThickness",
    "textUnderlineOffset",
    "textDecorationStyle",
    "textDecorationSkipInk",
    "styleIdForText",
    "inheritTextStyleID",
];

fn walk_instance_for_detach(
    doc: &Document,
    instance_id: Guid,
) -> Result<Vec<DetachedNode>, FigError> {
    let inst = doc
        .node(instance_id)
        .ok_or_else(|| FigError::malformed(format!("missing instance {instance_id}")))?;
    let root_sym = symbol_id(&inst.data)
        .and_then(|id| doc.node(id))
        .ok_or_else(|| {
            FigError::malformed(format!(
                "cannot resolve instance {instance_id}: missing component master"
            ))
        })?;

    let mut overrides = Overrides::new(Arc::new(definitions(doc)));
    if !overrides.can_enter(root_sym.id) {
        return Err(FigError::malformed(format!(
            "cannot resolve instance {instance_id}: component cycle or depth limit"
        )));
    }
    overrides.enter(root_sym, &inst.data, &[]);

    let mut stack = vec![
        DetachStep::Leave,
        DetachStep::Children(root_sym.id, Vec::new(), 1, 0),
    ];
    let mut nodes = Vec::new();
    while let Some(step) = stack.pop() {
        match step {
            DetachStep::Leave => overrides.leave(),
            DetachStep::Children(parent, base, level, index) => {
                // An assigned slot's children live in its content frame.
                if let Some(node) = doc.node(parent)
                    && let Some(&child) = overrides.children(doc, node).get(index)
                {
                    stack.push(DetachStep::Children(parent, base.clone(), level, index + 1));
                    stack.push(DetachStep::Visit(child, base, level));
                }
            }
            DetachStep::Visit(id, base, level) => {
                let Some(child) = doc.node(id) else {
                    continue;
                };
                if nodes.len() >= MAX_RESOLVED_NODES {
                    // Deleting the instance after copying a partial tree would lose the rest.
                    return Err(FigError::malformed(format!(
                        "instance {instance_id} is too large to detach"
                    )));
                }
                let mut path = base.clone();
                path.push(child.override_key());
                let (data, stale) = resolve_node_for_detach(doc, &overrides, child, &path);
                if child.kind == "INSTANCE" {
                    if let Some(nested_sym) = symbol_id(&data).and_then(|sid| doc.node(sid))
                        && overrides.can_enter(nested_sym.id)
                    {
                        overrides.enter(nested_sym, &data, &path);
                        stack.push(DetachStep::Leave);
                        stack.push(DetachStep::Children(nested_sym.id, path, level + 1, 0));
                    }
                } else {
                    stack.push(DetachStep::Children(id, base, level + 1, 0));
                }
                nodes.push(DetachedNode {
                    source: id,
                    data,
                    level,
                    stale,
                });
            }
        }
    }
    Ok(nodes)
}

fn resolve_node_for_detach(
    doc: &Document,
    overrides: &Overrides,
    child: &Node,
    path: &[Guid],
) -> (Val, DetachStaleness) {
    let matches = overrides.matches(path);
    let property_patch = overrides.property_patch(&child.data);
    let mut derived_text_stale = child.kind == "TEXT"
        && property_patch
            .get("textData")
            .is_some_and(|t| child.data.get("textData") != Some(t));
    let mut text_decorations_stale = false;
    let mut fill_geom_stale = derived_text_stale;
    let mut stroke_geom_stale = derived_text_stale;
    let mut vector_data_changed = false;

    let mut data = merge(&child.data, &property_patch, &matches, |data, p| {
        if SHAPE_GEOMETRY_INPUTS
            .iter()
            .any(|k| p.data.get(k).is_some_and(|v| data.get(k) != Some(v)))
        {
            fill_geom_stale = true;
            stroke_geom_stale = true;
            if p.data
                .get("vectorData")
                .is_some_and(|v| data.get("vectorData") != Some(v))
            {
                vector_data_changed = true;
            }
        }
        if let Some(next_fill_geom) = p.data.get("fillGeometry") {
            if data.get("fillGeometry") != Some(next_fill_geom) {
                stroke_geom_stale = true;
            }
            fill_geom_stale = false;
        }
        if !p.derived
            && STROKE_SHAPE_INPUTS
                .iter()
                .any(|k| p.data.get(k).is_some_and(|v| data.get(k) != Some(v)))
        {
            stroke_geom_stale = true;
        }
        if !p.derived
            && let Some(next_paints) = p.data.get("strokePaints")
            && data.get("strokePaints") != Some(next_paints)
        {
            let had_vis = has_visible_paints(data.get("strokePaints"));
            let has_vis = has_visible_paints(Some(next_paints));
            if !had_vis || !has_vis {
                stroke_geom_stale = true;
            }
        }
        if p.data.get("strokeGeometry").is_some() {
            stroke_geom_stale = false;
        }
        if child.kind == "TEXT" {
            if !p.derived {
                let text_glyph_changed = p.data.get("textData").is_some()
                    || TEXT_LAYOUT_INPUTS.iter().any(|k| {
                        !DECORATION_OVERRIDE_KEYS.contains(k)
                            && p.data.get(k).is_some_and(|v| data.get(k) != Some(v))
                    });
                if text_glyph_changed {
                    derived_text_stale = true;
                    fill_geom_stale = true;
                    stroke_geom_stale = true;
                }
                let detaches_text_style = p.data.get("styleIdForText").is_none()
                    && p.data.get("inheritTextStyleID").is_none()
                    && (data.get("styleIdForText").is_some()
                        || data.get("inheritTextStyleID").is_some())
                    && DECORATION_OVERRIDE_KEYS[..5]
                        .iter()
                        .any(|k| p.data.get(k).is_some());
                if detaches_text_style
                    || DECORATION_OVERRIDE_KEYS
                        .iter()
                        .any(|k| p.data.get(k).is_some_and(|v| data.get(k) != Some(v)))
                {
                    text_decorations_stale = true;
                }
            }
            if p.derived && p.data.get("derivedTextData").is_some() {
                derived_text_stale = false;
                text_decorations_stale = false;
            }
        }
    });

    scale_inherited(&mut data, |field| overrides.outer_scale(&matches, field));
    if data.get("fillGeometry").is_some()
        && (overrides.outer_scale(&matches, "fillGeometry") - 1.0).abs() > 1e-6
    {
        fill_geom_stale = true;
    }
    if data.get("strokeGeometry").is_some()
        && (overrides.outer_scale(&matches, "strokeGeometry") - 1.0).abs() > 1e-6
    {
        stroke_geom_stale = true;
    }
    inherit_swapped(doc, &child.data, &mut data);

    (
        data.into_owned(),
        DetachStaleness {
            derived_text: derived_text_stale,
            text_decorations: text_decorations_stale,
            fill_geometry: fill_geom_stale,
            stroke_geometry: stroke_geom_stale,
            vector_data_changed,
        },
    )
}

fn sanitize_detached_derived_caches(
    doc: &Document,
    txn: &mut Txn,
    data: &mut Val,
    stale: DetachStaleness,
) {
    let eff_kind = data.text("type").unwrap_or("").to_string();
    if eff_kind == "TEXT" {
        if stale.derived_text {
            if let Val::Obj(o) = data {
                o.remove("derivedTextData");
            }
        } else if stale.text_decorations
            && let Some(Val::Obj(derived)) = data.get_mut("derivedTextData")
        {
            derived.remove("decorations");
        }
    }

    if stale.fill_geometry && data.get("fillGeometry").is_some() {
        if let Some(cmds) = rebuild_shape_geometry(&eff_kind, data) {
            let blob_idx = doc.blobs.len() + txn.add_blobs.len();
            txn.add_blobs.push(encode_path_commands(&cmds));
            if let Val::Obj(o) = data {
                o.insert(
                    "fillGeometry",
                    Val::Arr(vec![make_path_entry(blob_idx, false)]),
                );
            }
        } else if (eff_kind == "INSTANCE"
            || eff_kind == "TEXT"
            || (eff_kind == "VECTOR" && (stale.vector_data_changed || vector_is_rescalable(data))))
            && let Val::Obj(o) = data
        {
            o.remove("fillGeometry");
        }
    }

    if stale.stroke_geometry && data.get("strokeGeometry").is_some() {
        let can_drop_stroke = rebuild_shape_geometry(&eff_kind, data).is_some()
            || eff_kind == "INSTANCE"
            || (eff_kind == "TEXT" && (stale.derived_text || stale.fill_geometry))
            || (eff_kind == "VECTOR"
                && (stale.vector_data_changed
                    || (stale.fill_geometry && vector_is_rescalable(data))));
        if can_drop_stroke && let Val::Obj(o) = data {
            o.remove("strokeGeometry");
        }
    }
}

/// Converts a `FRAME` node into a reusable `SYMBOL` master component in place.
pub fn convert_frame_to_component(
    doc: &Document,
    txn: &mut Txn,
    node_id: Guid,
) -> Result<Guid, FigError> {
    let Some(node) = doc.node(node_id) else {
        return Err(FigError::malformed(format!("missing node {node_id}")));
    };
    if node.kind != "FRAME" {
        return Err(FigError::malformed(format!(
            "only FRAME can convert to SYMBOL, found {}",
            node.kind
        )));
    }
    txn.set_field(node_id, "type", Val::Enum(intern("SYMBOL")));
    Ok(node_id)
}

/// Instantiates `symbol_id` as a new `INSTANCE` under `parent_id` at `(x, y)`.
pub fn instantiate_component(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
    symbol_id: Guid,
    parent_id: Guid,
    x: f64,
    y: f64,
) -> Result<Guid, FigError> {
    let Some(sym) = doc.node(symbol_id) else {
        return Err(FigError::malformed(format!("missing SYMBOL {symbol_id}")));
    };
    if sym.kind != "SYMBOL" {
        return Err(FigError::malformed(format!(
            "node {symbol_id} is {}, expected SYMBOL",
            sym.kind
        )));
    }
    if doc.node(parent_id).is_none() {
        return Err(FigError::malformed(format!("missing parent {parent_id}")));
    }

    let inst_id = alloc.next_guid();
    let last_pos = doc
        .children(parent_id)
        .last()
        .and_then(|id| doc.node(*id))
        .map(|n| n.position.as_str());
    let pos = fractional::between(last_pos, None);
    txn.create_node(
        inst_id,
        Val::Obj(instance_fields(sym, inst_id, parent_id, &pos, x, y)),
    );
    Ok(inst_id)
}

/// The fields of a new `INSTANCE` of `sym` (id `inst_id`) under `parent_id` at `(x, y)`, placed at
/// the fractional `position` among its siblings.
fn instance_fields(
    sym: &Node,
    inst_id: Guid,
    parent_id: Guid,
    position: &str,
    x: f64,
    y: f64,
) -> Obj {
    let size = sym.data.get("size").cloned().unwrap_or_else(|| {
        Val::Obj(Obj::from([
            ("x", Val::Float(100.0)),
            ("y", Val::Float(40.0)),
        ]))
    });

    // An instance draws its own fills, strokes, corners and effects around the component's
    // children, so it starts with the master's (as `inherit_swapped` expects). Pre-baked
    // `SHAPE_GEOMETRY` (`fillGeometry`/`strokeGeometry`) is deliberately omitted so the
    // renderer derives the box from `size` and corner radii through resize, stretch, and swap.
    let mut obj = Obj::new();
    inherit_missing(&mut obj, sym, &SWAP_INHERITED);
    obj.insert("guid", inst_id.to_val());
    obj.insert("phase", Val::Enum(intern("CREATED")));
    obj.insert("type", Val::Enum(intern("INSTANCE")));
    obj.insert("name", Val::Str(sym.name.clone()));
    obj.insert("visible", Val::Bool(true));
    if obj.get("opacity").is_none() {
        obj.insert("opacity", Val::Float(1.0));
    }
    obj.insert("transform", matrix_2x3(x, y, 0.0));
    obj.insert("size", size);
    obj.insert(
        "parentIndex",
        Val::Obj(Obj::from([
            ("guid", parent_id.to_val()),
            ("position", Val::Str(position.into())),
        ])),
    );
    obj.insert(
        "symbolData",
        Val::Obj(Obj::from([
            ("symbolID", sym.id.to_val()),
            ("symbolOverrides", Val::Arr(Vec::new())),
            ("uniformScaleFactor", Val::Float(1.0)),
        ])),
    );
    obj
}

/// Auto-Layout container fields (not the child fields): a detached frame needs them, an
/// instance does not (its children are laid out inside the component).
const AUTO_LAYOUT_CONTAINER: [&str; 24] = [
    "stackMode",
    "stackSpacing",
    "stackCounterSpacing",
    "stackPadding",
    "stackHorizontalPadding",
    "stackVerticalPadding",
    "stackPaddingRight",
    "stackPaddingBottom",
    "stackPrimaryAlignItems",
    "stackCounterAlignItems",
    "stackJustify",
    "stackAlign",
    "stackPrimarySizing",
    "stackCounterSizing",
    "stackWidth",
    "stackHeight",
    "stackWrap",
    "stackReverseZIndex",
    "bordersTakeSpace",
    "gridColumns",
    "gridColumnGap",
    "gridRowGap",
    "minSize",
    "maxSize",
];

/// Converts an `INSTANCE` payload (`data`, with its pre-override `base`) into a standalone
/// `FRAME`, preserving active-master appearance and Auto-Layout container fields without
/// snapping explicitly resized axes back to HUG.
fn materialize_instance_as_frame(doc: &Document, base: &Val, data: &mut Val) {
    inherit_swapped(doc, base, data);
    let old_sym = base
        .path(&["symbolData", "symbolID"])
        .and_then(Val::as_guid);
    let master = symbol_id(data).and_then(|id| doc.node(id));

    if let Val::Obj(ref mut o) = *data {
        if let Some(master) = master {
            if let Some(old_id) = old_sym
                && old_id != master.id
                && let Some(old_master) = doc.node(old_id)
            {
                for &key in &AUTO_LAYOUT_CONTAINER {
                    let own = base.get(key);
                    if own == old_master.data.get(key)
                        && o.get(key) == own
                        && own != master.data.get(key)
                    {
                        match master.data.get(key) {
                            Some(v) => {
                                o.insert(key, v.clone());
                            }
                            None => {
                                o.remove(key);
                            }
                        }
                    }
                }
            }
            let inherited_shape = inherit_missing_tracking(o, master, &SWAP_INHERITED);
            if inherited_shape.0 {
                for key in SHAPE_GEOMETRY {
                    o.remove(key);
                }
            } else if inherited_shape.1 {
                o.remove("strokeGeometry");
            }
            inherit_missing(o, master, &AUTO_LAYOUT_CONTAINER);
            fix_resized_hug_axes(o, master);
        }
        o.insert("type", Val::Enum(intern("FRAME")));
        for strip in [
            "symbolData",
            "derivedSymbolData",
            "derivedSymbolDataLayoutVersion",
            "overriddenSymbolID",
            "componentPropAssignments",
            "overrideKey",
        ] {
            o.remove(strip);
        }
    }
}

/// Switches inherited HUG sizing to `FIXED` on any axis where the detached instance was
/// resized away from its master, so the post-detach Auto-Layout pass keeps the user's size.
fn fix_resized_hug_axes(o: &mut Obj, master: &Node) {
    let horiz = match o.get("stackMode").and_then(Val::as_str) {
        Some("HORIZONTAL" | "GRID") => true,
        Some("VERTICAL") => false,
        _ => return,
    };
    let Some((inst_w, inst_h)) = read_size_obj(o) else {
        return;
    };
    let Some((master_w, master_h)) = read_size_val(&master.data) else {
        return;
    };
    let w_resized = (inst_w - master_w).abs() > 1e-3;
    let h_resized = (inst_h - master_h).abs() > 1e-3;
    if !w_resized && !h_resized {
        return;
    }
    let (primary_resized, counter_resized) = if horiz {
        (w_resized, h_resized)
    } else {
        (h_resized, w_resized)
    };
    if primary_resized {
        fix_hug_field(o, "stackPrimarySizing");
    }
    if counter_resized {
        fix_hug_field(o, "stackCounterSizing");
    }
    if w_resized {
        fix_hug_field(o, "stackWidth");
    }
    if h_resized {
        fix_hug_field(o, "stackHeight");
    }
    for key in SHAPE_GEOMETRY {
        o.remove(key);
    }
}

fn fix_hug_field(o: &mut Obj, key: &'static str) {
    if matches!(
        o.get(key).and_then(Val::as_str),
        Some("RESIZE_TO_FIT" | "RESIZE_TO_FIT_WITH_IMPLICIT_SIZE")
    ) {
        o.insert(key, Val::Enum(intern("FIXED")));
    }
}

fn read_size_val(data: &Val) -> Option<(f64, f64)> {
    let x = f64::from(data.path(&["size", "x"]).and_then(Val::as_f32)?);
    let y = f64::from(data.path(&["size", "y"]).and_then(Val::as_f32)?);
    Some((x, y))
}

fn read_size_obj(o: &Obj) -> Option<(f64, f64)> {
    let size = o.get("size")?;
    let x = f64::from(size.get("x").and_then(Val::as_f32)?);
    let y = f64::from(size.get("y").and_then(Val::as_f32)?);
    Some((x, y))
}

/// Copies each of `keys` that `master` has and `obj` lacks.
fn inherit_missing(obj: &mut Obj, master: &Node, keys: &[&'static str]) {
    for &key in keys {
        if obj.get(key).is_none()
            && let Some(value) = master.data.get(key)
        {
            obj.insert(key, value.clone());
        }
    }
}

/// Copies missing keys from `master` and returns `(shape_inherited, stroke_inherited)`.
fn inherit_missing_tracking(obj: &mut Obj, master: &Node, keys: &[&'static str]) -> (bool, bool) {
    let mut shape_changed = false;
    let mut stroke_changed = false;
    for &key in keys {
        if obj.get(key).is_none()
            && let Some(value) = master.data.get(key)
        {
            obj.insert(key, value.clone());
            shape_changed |= SHAPE_GEOMETRY_INPUTS.contains(&key);
            stroke_changed |= STROKE_SHAPE_INPUTS.contains(&key);
        }
    }
    (shape_changed, stroke_changed)
}

/// The value of `field` in `instance`'s override entry for `override_path`, if set.
pub(crate) fn existing_override_field(
    doc: &Document,
    instance: Guid,
    override_path: &[Guid],
    field: &str,
) -> Option<Val> {
    doc.node(instance)?
        .data
        .path(&["symbolData", "symbolOverrides"])?
        .items()
        .iter()
        .find(|e| path_guids(e) == override_path)?
        .get(field)
        .map(|v| v.clone().into_owned())
}

fn path_guids(entry: &Val) -> Vec<Guid> {
    entry
        .path(&["guidPath", "guids"])
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .filter_map(Val::as_guid)
        .collect()
}

fn is_state_group(node: &Node) -> bool {
    node.kind == "COMPONENT_SET" || node.data.flag("isStateGroup") == Some(true)
}

fn resolve_prop_def<'a>(doc: &'a Document, inst: &Node, query: &str) -> Option<(Guid, &'a Val)> {
    let sym_id = crate::resolve::symbol_id(&inst.data)?;
    let sym = doc.node(sym_id)?;
    let mut holders = vec![sym];
    if let Some(p) = sym.parent.and_then(|pid| doc.node(pid))
        && is_state_group(p)
    {
        holders.push(p);
    }
    if let Ok(query_guid) = query.parse::<Guid>() {
        for h in &holders {
            for def in h
                .data
                .get("componentPropDefs")
                .map(Val::items)
                .unwrap_or_default()
            {
                if def.get("id").and_then(Val::as_guid) == Some(query_guid) {
                    return Some((query_guid, def));
                }
            }
        }
        return None;
    }
    for h in holders {
        for def in h
            .data
            .get("componentPropDefs")
            .map(Val::items)
            .unwrap_or_default()
        {
            let Some(id) = def.get("id").and_then(Val::as_guid) else {
                continue;
            };
            let name = def.text("name").unwrap_or("");
            let base_name = name.split('#').next().unwrap_or(name).trim();
            if name == query || base_name.eq_ignore_ascii_case(query) {
                return Some((id, def));
            }
        }
    }
    None
}

fn resolve_prop_def_type<'a>(doc: &'a Document, def: &'a Val) -> Option<&'a str> {
    if let Some(ty) = def.text("type") {
        return Some(ty);
    }
    let mut cur = def.get("parentPropDefId").and_then(Val::as_guid);
    let mut steps = 0usize;
    while let Some(parent_id) = cur
        && steps < 24
    {
        steps += 1;
        let parent_def = doc.nodes.iter().find_map(|n| {
            n.data
                .get("componentPropDefs")
                .map(Val::items)
                .unwrap_or_default()
                .iter()
                .find(|d| d.get("id").and_then(Val::as_guid) == Some(parent_id))
        })?;
        if let Some(ty) = parent_def.text("type") {
            return Some(ty);
        }
        cur = parent_def.get("parentPropDefId").and_then(Val::as_guid);
    }
    None
}

pub fn parse_variant_name(name: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for part in name.split(',') {
        if let Some((k, v)) = part.split_once('=') {
            out.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    out
}

/// Collects unambiguous `(kind, name) -> override_key` signatures within `root`, stopping at
/// nested `INSTANCE` / `SYMBOL` boundaries and omitting duplicate `(kind, name)` collisions.
fn collect_layer_signatures(doc: &Document, root: Guid) -> HashMap<(String, String), Guid> {
    let mut map: HashMap<(String, String), Option<Guid>> = HashMap::new();
    let mut stack: Vec<Guid> = doc.children(root).to_vec();
    let mut seen: HashSet<Guid> = HashSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(n) = doc.node(id) else {
            continue;
        };
        if n.kind == "SYMBOL" {
            continue;
        }
        let sig = (n.kind.clone(), n.name.clone());
        map.entry(sig)
            .and_modify(|slot| *slot = None)
            .or_insert_with(|| Some(n.override_key()));
        if n.kind != "INSTANCE" {
            stack.extend_from_slice(doc.children(id));
        }
    }
    map.into_iter()
        .filter_map(|(sig, key)| key.map(|k| (sig, k)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variant_name_parser_splits_key_value_pairs() {
        let m = parse_variant_name("Size=Large, State=Hover, Icon=True");
        assert_eq!(m.get("Size").map(String::as_str), Some("Large"));
        assert_eq!(m.get("State").map(String::as_str), Some("Hover"));
        assert_eq!(m.get("Icon").map(String::as_str), Some("True"));
    }
}
