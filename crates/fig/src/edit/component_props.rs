//! Defining components: component properties (definitions, bindings) and variant sets.
//!
//! Figma stores a property definition in the component's `componentPropDefs` (`id`, `name`,
//! `type`, `initialValue`, `sortPosition`), binds a layer field to it with an entry in that
//! layer's `componentPropRefs` (`defID`, `componentPropNodeField`), and sets it per instance in
//! `componentPropAssignments`. A variant set is a `FRAME` with `isStateGroup: true` holding the
//! variant `SYMBOL`s; its `VARIANT` definitions name the properties, and each variant lists its
//! values in `variantPropSpecs` and in its name (`Size=Large, State=Hover`).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::edit::instances::{ComponentPropVal, number_value, parse_variant_name};
use crate::edit::{GuidAlloc, Txn, fractional};
use crate::{Document, FigError, Guid, Node, Obj, Val, intern};

#[derive(Clone, Debug, PartialEq)]
pub struct ShaderBooleanDefault {
    pub component: Guid,
    pub prop: Guid,
    pub label: String,
    pub(crate) definition: usize,
    pub value: bool,
}

/// Literal boolean defaults on one custom-fill code component, refusing duplicate definition IDs.
pub(crate) fn shader_code_boolean_defaults(owner: &Node) -> Vec<ShaderBooleanDefault> {
    if owner.kind != "CODE_COMPONENT" || owner.data.text("codeObjectType") != Some("CUSTOM_FILL") {
        return Vec::new();
    }
    let defs = owner
        .data
        .get("componentPropDefs")
        .map_or(&[][..], Val::items);
    let mut seen = HashSet::new();
    let mut duplicates = HashSet::new();
    for id in defs
        .iter()
        .filter_map(|d| d.get("id").and_then(Val::as_guid))
    {
        if !seen.insert(id) {
            duplicates.insert(id);
        }
    }
    defs.iter()
        .enumerate()
        .filter_map(|(definition, def)| {
            let prop = def.get("id")?.as_guid()?;
            if def.text("type") != Some("BOOL") || duplicates.contains(&prop) {
                return None;
            }
            let value = literal(def.get("varValue")?, "BOOLEAN", "boolValue")?.as_bool()?;
            Some(ShaderBooleanDefault {
                component: owner.id,
                prop,
                label: parameter_label(def, "Boolean"),
                definition,
                value,
            })
        })
        .collect()
}

/// Resolve literal `BOOLEAN` defaults on the unique custom-fill code component referenced by a paint.
pub fn shader_fill_boolean_defaults(doc: &Document, paint: &Val) -> Vec<ShaderBooleanDefault> {
    if paint.text("type") != Some("CUSTOM") {
        return Vec::new();
    }
    let Some(reference) = paint.get("customEffectId") else {
        return Vec::new();
    };
    let key = reference
        .path(&["assetRef", "key"])
        .and_then(Val::as_str)
        .filter(|k| !k.is_empty());
    let guid = reference.get("guid").and_then(Val::as_guid);
    let mut owners = doc.nodes.iter().filter(|n| {
        n.kind == "CODE_COMPONENT"
            && (guid == Some(n.id) || key.is_some_and(|k| n.data.text("key") == Some(k)))
    });
    let Some(owner) = owners.next() else {
        return Vec::new();
    };
    if owners.next().is_some()
        || owner.data.text("codeObjectType") != Some("CUSTOM_FILL")
        || guid.is_some_and(|g| g != owner.id)
        || key.is_some_and(|k| owner.data.text("key") != Some(k))
    {
        return Vec::new();
    }
    shader_code_boolean_defaults(owner)
}

/// An existing literal parameter on a custom fill. The assignment index is local to the paint.
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderColor {
    pub prop: Guid,
    pub label: String,
    pub(crate) assignment: usize,
    pub rgba: [f32; 4],
}

/// An existing literal slider parameter on a custom fill, with the range its definition gives.
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderNumber {
    pub prop: Guid,
    pub label: String,
    pub(crate) assignment: usize,
    pub value: f32,
    pub min: f32,
    pub max: f32,
}

/// An existing literal circle-point parameter on a custom fill, with the radius range its
/// definition gives (either bound may be absent).
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderCirclePoint {
    pub prop: Guid,
    pub label: String,
    pub(crate) assignment: usize,
    pub center: [f32; 2],
    pub radius: f32,
    pub angle: f32,
    pub min_radius: Option<f32>,
    pub max_radius: Option<f32>,
}

/// One choice of an existing numeric select parameter on a custom fill.
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderSelectOption {
    pub label: String,
    pub value: f32,
}

/// An existing literal numeric select parameter on a custom fill. Every option is a named,
/// distinct literal and the current value is one of them.
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderSelect {
    pub prop: Guid,
    pub label: String,
    pub(crate) assignment: usize,
    pub value: f32,
    pub options: Vec<ShaderSelectOption>,
}

/// Each definition of the paint's custom fill that the paint assigns exactly once, with the
/// assignment's index. Empty unless one `CUSTOM_FILL` owner matches the paint's reference.
fn shader_fill_assignments<'a>(
    doc: &'a Document,
    paint: &'a Val,
) -> Vec<(&'a Val, Guid, usize, &'a Val)> {
    shader_fill_assignments_with(doc, paint, false)
}

/// As [`shader_fill_assignments`]; `legacy_ok` also keeps assignments that carry a legacy
/// `value` beside `varValue`. Only circle points need it: Figma writes a zeroed legacy copy
/// there and reads `varValue`.
fn shader_fill_assignments_with<'a>(
    doc: &'a Document,
    paint: &'a Val,
    legacy_ok: bool,
) -> Vec<(&'a Val, Guid, usize, &'a Val)> {
    if paint.text("type") != Some("CUSTOM") {
        return Vec::new();
    }
    let Some(reference) = paint.get("customEffectId") else {
        return Vec::new();
    };
    let key = reference
        .path(&["assetRef", "key"])
        .and_then(Val::as_str)
        .filter(|s| !s.is_empty());
    let guid = reference.get("guid").and_then(Val::as_guid);
    let mut owners = doc.nodes.iter().filter(|n| {
        n.kind == "CODE_COMPONENT"
            && (guid == Some(n.id) || key.is_some_and(|k| n.data.text("key") == Some(k)))
    });
    let Some(owner) = owners.next() else {
        return Vec::new();
    };
    if owners.next().is_some()
        || owner.data.text("codeObjectType") != Some("CUSTOM_FILL")
        || guid.is_some_and(|id| id != owner.id)
        || key.is_some_and(|k| owner.data.text("key") != Some(k))
    {
        return Vec::new();
    }
    let mut assignments = std::collections::HashMap::new();
    for (index, item) in paint
        .get("componentPropAssignments")
        .map_or(&[][..], Val::items)
        .iter()
        .enumerate()
    {
        if let Some(id) = item.get("defID").and_then(Val::as_guid) {
            assignments
                .entry(id)
                .and_modify(|v| *v = None)
                .or_insert(Some((index, item)));
        }
    }
    let defs = owner
        .data
        .get("componentPropDefs")
        .map_or(&[][..], Val::items);
    let mut seen = HashSet::new();
    let mut duplicates = HashSet::new();
    for id in defs
        .iter()
        .filter_map(|d| d.get("id").and_then(Val::as_guid))
    {
        if !seen.insert(id) {
            duplicates.insert(id);
        }
    }
    defs.iter()
        .filter_map(|def| {
            let prop = def.get("id")?.as_guid()?;
            let (assignment, item) = assignments.get(&prop).copied().flatten()?;
            // A legacy `value` beside `varValue` is never replaced.
            (!duplicates.contains(&prop) && (legacy_ok || item.get("value").is_none()))
                .then_some((def, prop, assignment, item))
        })
        .collect()
}

/// `field` of a literal variable value of `data_type`. An alias or any other shape is `None`.
fn literal<'a>(var: &'a Val, data_type: &str, field: &str) -> Option<&'a Val> {
    if var.text("dataType") != Some(data_type) || var.text("resolvedDataType") != Some(data_type) {
        return None;
    }
    let Val::Obj(value) = var.get("value")? else {
        return None;
    };
    if value.len() != 1 {
        return None;
    }
    value.get(field)
}

fn parameter_label(def: &Val, fallback: &str) -> String {
    def.path(&["parameterConfig", "label", "value", "textValue"])
        .and_then(Val::as_str)
        .or_else(|| def.text("name"))
        .unwrap_or(fallback)
        .to_owned()
}

/// Resolve only unambiguous literal colors. Never replace an alias or a legacy value.
pub fn shader_fill_colors(doc: &Document, paint: &Val) -> Vec<ShaderColor> {
    shader_fill_assignments(doc, paint)
        .into_iter()
        .filter_map(|(def, prop, assignment, item)| {
            if def.text("type") != Some("COLOR") {
                return None;
            }
            let c = literal(item.get("varValue")?, "COLOR", "colorValue")?;
            let rgba = [c.num("r")?, c.num("g")?, c.num("b")?, c.num("a")?];
            if !rgba.iter().all(|v| (0.0..=1.0).contains(v)) {
                return None;
            }
            Some(ShaderColor {
                prop,
                label: parameter_label(def, "Color"),
                assignment,
                rgba,
            })
        })
        .collect()
}

/// The finite number of a literal `FLOAT` variable value.
fn finite_float(var: &Val) -> Option<f32> {
    literal(var, "FLOAT", "floatValue")?
        .as_f32()
        .filter(|v| v.is_finite())
}

/// Resolve only unambiguous literal numbers whose definition is a slider with a literal,
/// finite `min < max`. Never replace an alias or a legacy value.
pub fn shader_fill_numbers(doc: &Document, paint: &Val) -> Vec<ShaderNumber> {
    let float = finite_float;
    shader_fill_assignments(doc, paint)
        .into_iter()
        .filter_map(|(def, prop, assignment, item)| {
            let config = def.get("parameterConfig")?;
            if def.text("type") != Some("NUMBER") || config.text("control") != Some("SLIDER") {
                return None;
            }
            let value = float(item.get("varValue")?)?;
            let min = float(config.path(&["sliderConfig", "min"])?)?;
            let max = float(config.path(&["sliderConfig", "max"])?)?;
            (min < max).then(|| ShaderNumber {
                prop,
                label: parameter_label(def, "Number"),
                assignment,
                value,
                min,
                max,
            })
        })
        .collect()
}

/// Resolve only unambiguous literal circle points: a `CIRCLE_POINT` definition and a literal
/// `varValue` whose center, radius and angle are finite numbers. A legacy `value` beside it is
/// allowed and never read or written, as Figma-authored files keep a zeroed copy there.
pub fn shader_fill_circle_points(doc: &Document, paint: &Val) -> Vec<ShaderCirclePoint> {
    shader_fill_assignments_with(doc, paint, true)
        .into_iter()
        .filter_map(|(def, prop, assignment, item)| {
            if def.text("type") != Some("CIRCLE_POINT") {
                return None;
            }
            let point = literal(item.get("varValue")?, "CIRCLE_POINT", "circlePointValue")?;
            let number = |v: Option<&Val>| v?.as_f32().filter(|n| n.is_finite());
            let (min_radius, max_radius) = {
                let config = def.path(&["parameterConfig", "circlePointConfig"]);
                let bound = |key: &str| match config.and_then(|c| c.get(key)) {
                    None => Ok(None),
                    Some(v) => number(Some(v)).map(Some).ok_or(()),
                };
                (bound("minRadius").ok()?, bound("maxRadius").ok()?)
            };
            if min_radius.zip(max_radius).is_some_and(|(lo, hi)| lo > hi) {
                return None;
            }
            Some(ShaderCirclePoint {
                prop,
                label: parameter_label(def, "Point"),
                assignment,
                center: [
                    number(point.path(&["center", "x"]))?,
                    number(point.path(&["center", "y"]))?,
                ],
                radius: number(point.get("radius"))?,
                angle: number(point.get("angle"))?,
                min_radius,
                max_radius,
            })
        })
        .collect()
}

/// Resolve only unambiguous literal numeric selects: a `NUMBER` definition with a `SELECT`
/// control, at least one option, every option a nonempty, distinct label with a distinct finite
/// literal `FLOAT`, and a current value that is one of them. Never replace an alias or a
/// legacy value.
pub fn shader_fill_selects(doc: &Document, paint: &Val) -> Vec<ShaderSelect> {
    shader_fill_assignments(doc, paint)
        .into_iter()
        .filter_map(|(def, prop, assignment, item)| {
            let config = def.get("parameterConfig")?;
            if def.text("type") != Some("NUMBER") || config.text("control") != Some("SELECT") {
                return None;
            }
            let value = finite_float(item.get("varValue")?)?;
            let mut options: Vec<ShaderSelectOption> = Vec::new();
            for option in config.path(&["selectConfig", "options"])?.items() {
                let label = option.text("label").filter(|l| !l.trim().is_empty())?;
                let value = finite_float(option.get("value")?)?;
                if options.iter().any(|o| o.label == label || o.value == value) {
                    return None;
                }
                options.push(ShaderSelectOption {
                    label: label.to_owned(),
                    value,
                });
            }
            options
                .iter()
                .any(|o| o.value == value)
                .then(|| ShaderSelect {
                    prop,
                    label: parameter_label(def, "Choice"),
                    assignment,
                    value,
                    options,
                })
        })
        .collect()
}

/// The kind of a component property.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PropKind {
    Bool,
    Text,
    Number,
    InstanceSwap,
    /// A slot: content that instances fill. Only definitions are written; it is not assigned.
    Slot,
}

impl PropKind {
    fn stored(self) -> &'static str {
        match self {
            PropKind::Bool => "BOOL",
            PropKind::Text => "TEXT",
            PropKind::Number => "NUMBER",
            PropKind::InstanceSwap => "INSTANCE_SWAP",
            PropKind::Slot => "SLOT",
        }
    }

    /// The layer field a property of this kind binds to; the schema has none for NUMBER.
    fn node_field(self) -> Option<&'static str> {
        match self {
            PropKind::Bool => Some("VISIBLE"),
            PropKind::Text => Some("TEXT_DATA"),
            PropKind::InstanceSwap => Some("OVERRIDDEN_SYMBOL_ID"),
            PropKind::Slot => Some("SLOT_CONTENT_ID"),
            PropKind::Number => None,
        }
    }

    fn of(def: &Val) -> Option<PropKind> {
        match def.text("type")? {
            "BOOL" => Some(PropKind::Bool),
            "TEXT" => Some(PropKind::Text),
            "NUMBER" => Some(PropKind::Number),
            "INSTANCE_SWAP" => Some(PropKind::InstanceSwap),
            "SLOT" => Some(PropKind::Slot),
            _ => None,
        }
    }
}

/// A `ComponentPropValue` for `value`, checked against `kind`.
fn prop_value(kind: PropKind, value: &ComponentPropVal) -> Result<Val, FigError> {
    let v = match (kind, value) {
        (PropKind::Bool, ComponentPropVal::Bool(b)) => Obj::from([("boolValue", Val::Bool(*b))]),
        (PropKind::Text, ComponentPropVal::Text(s)) => Obj::from([(
            "textValue",
            Val::Obj(Obj::from([("characters", Val::Str(s.clone()))])),
        )]),
        (PropKind::InstanceSwap, ComponentPropVal::InstanceSwap(g)) => {
            Obj::from([("guidValue", g.to_val())])
        }
        (PropKind::Number, ComponentPropVal::Number(n)) => number_value(*n)?,
        (PropKind::Slot, _) => {
            return Err(FigError::malformed("a SLOT property has no default value"));
        }
        _ => {
            return Err(FigError::malformed(format!(
                "a {} property needs a {} default",
                kind.stored(),
                kind.stored()
            )));
        }
    };
    Ok(Val::Obj(v))
}

/// The node that owns properties for `component`: the variant set for a variant, else itself.
fn owner(doc: &Document, component: Guid) -> Result<&Node, FigError> {
    let node = doc
        .node(component)
        .ok_or_else(|| FigError::malformed(format!("node {component} does not exist")))?;
    if is_variant_set(node) {
        return Ok(node);
    }
    if node.kind != "SYMBOL" {
        return Err(FigError::malformed(format!(
            "{component} is {}, not a component or variant set",
            node.kind
        )));
    }
    match node.parent.and_then(|p| doc.node(p)) {
        Some(set) if is_variant_set(set) => Ok(set),
        _ => Ok(node),
    }
}

/// Whether `node` is a variant set (Figma's "component set").
pub fn is_variant_set(node: &Node) -> bool {
    node.data.flag("isStateGroup") == Some(true)
}

fn defs(node: &Node) -> Vec<Val> {
    node.data
        .get("componentPropDefs")
        .map(|v| v.items().iter().map(|d| d.clone().into_owned()).collect())
        .unwrap_or_default()
}

/// The definition's display name (Figma appends `#id` to non-variant names).
fn base_name(def: &Val) -> &str {
    let name = def.text("name").unwrap_or("");
    name.split('#').next().unwrap_or(name).trim()
}

/// The index of the definition matching `prop` (an id or a name).
fn find_def(defs: &[Val], prop: &str) -> Option<usize> {
    let by_id = prop.parse::<Guid>().ok();
    defs.iter().position(|d| {
        d.flag("isDeleted") != Some(true)
            && match by_id {
                Some(id) => d.get("id").and_then(Val::as_guid) == Some(id),
                None => base_name(d) == prop,
            }
    })
}

fn next_sort_position(defs: &[Val]) -> String {
    let last = defs.iter().filter_map(|d| d.text("sortPosition")).max();
    fractional::between(last, None)
}

/// The `varValue` a slot definition starts with: no slot content (a null `SLOT_CONTENT_ID`).
fn empty_slot_var_value() -> Val {
    let content_id = Val::Obj(Obj::from([("guid", Guid(u32::MAX, u32::MAX).to_val())]));
    Val::Obj(Obj::from([
        (
            "value",
            Val::Obj(Obj::from([("slotContentIdValue", content_id)])),
        ),
        ("dataType", Val::Enum(intern("SLOT_CONTENT_ID"))),
        ("resolvedDataType", Val::Enum(intern("SLOT_CONTENT_ID"))),
    ]))
}

/// Whether the file's schema has the `ComponentPropType` `ty` (`SLOT`, `NUMBER`). Older files
/// may lack a type.
pub fn stores_prop_type(doc: &Document, ty: &str) -> bool {
    doc.decoded_schema().is_ok_and(|s| {
        s.def("ComponentPropType")
            .is_some_and(|d| d.field(ty).is_some())
    })
}

/// Adds a property to `component` and returns its id. A `SLOT` takes no default (`None`);
/// every other kind needs one.
pub fn add_prop(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
    component: Guid,
    name: &str,
    kind: PropKind,
    default: Option<&ComponentPropVal>,
) -> Result<Guid, FigError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(FigError::malformed("a property needs a name"));
    }
    if matches!(kind, PropKind::Slot | PropKind::Number) && !stores_prop_type(doc, kind.stored()) {
        return Err(FigError::malformed(format!(
            "this file's schema has no {} property type",
            kind.stored()
        )));
    }
    let owner = owner(doc, component)?;
    let mut list = defs(owner);
    if find_def(&list, name).is_some() {
        return Err(FigError::malformed(format!(
            "{} already has a property named {name:?}",
            owner.id
        )));
    }
    let initial = match (default, kind) {
        (Some(v), _) => prop_value(kind, v)?,
        (None, PropKind::Slot) => Val::Obj(Obj::new()),
        (None, _) => {
            return Err(FigError::malformed(format!(
                "a {} property needs a default",
                kind.stored()
            )));
        }
    };
    let id = alloc.next_guid();
    let mut def = Obj::from([
        ("id", id.to_val()),
        ("name", Val::Str(name.to_string())),
        ("initialValue", initial),
        ("sortPosition", Val::Str(next_sort_position(&list))),
        ("type", Val::Enum(intern(kind.stored()))),
    ]);
    if kind == PropKind::Slot {
        def.insert("varValue", empty_slot_var_value());
    }
    list.push(Val::Obj(def));
    txn.set_field(owner.id, "componentPropDefs", Val::Arr(list));
    Ok(id)
}

/// Renames a property and/or changes its default.
pub fn edit_prop(
    doc: &Document,
    txn: &mut Txn,
    component: Guid,
    prop: &str,
    name: Option<&str>,
    default: Option<&ComponentPropVal>,
) -> Result<(), FigError> {
    let owner = owner(doc, component)?;
    let mut list = defs(owner);
    let i = find_def(&list, prop).ok_or_else(|| missing(owner.id, prop))?;
    if let Some(name) = name {
        let name = name.trim();
        if name.is_empty() {
            return Err(FigError::malformed("a property needs a name"));
        }
        if find_def(&list, name).is_some_and(|j| j != i) {
            return Err(FigError::malformed(format!(
                "{} already has a property named {name:?}",
                owner.id
            )));
        }
        list[i].set("name", Val::Str(name.to_string()));
    }
    if let Some(default) = default {
        let kind = PropKind::of(&list[i]).ok_or_else(|| {
            FigError::malformed("only BOOL, TEXT, NUMBER and INSTANCE_SWAP defaults can be edited")
        })?;
        list[i].set("initialValue", prop_value(kind, default)?);
    }
    txn.set_field(owner.id, "componentPropDefs", Val::Arr(list));
    Ok(())
}

fn missing(owner: Guid, prop: &str) -> FigError {
    FigError::malformed(format!("{owner} has no property {prop:?}"))
}

/// Removes a property, its bindings inside the component and its assignments on instances.
pub fn remove_prop(
    doc: &Document,
    txn: &mut Txn,
    component: Guid,
    prop: &str,
) -> Result<(), FigError> {
    let owner = owner(doc, component)?;
    let mut list = defs(owner);
    let i = find_def(&list, prop).ok_or_else(|| missing(owner.id, prop))?;
    if list[i].text("type") == Some("VARIANT") {
        return Err(FigError::malformed(
            "variant properties are removed by renaming or removing variants",
        ));
    }
    let id = list[i]
        .get("id")
        .and_then(Val::as_guid)
        .ok_or_else(|| missing(owner.id, prop))?;
    list.remove(i);
    txn.set_field(owner.id, "componentPropDefs", Val::Arr(list));
    let without = |field: &str, key: &str, node: &Node| -> Option<Val> {
        let items = node.data.get(field)?.items();
        let kept: Vec<Val> = items
            .iter()
            .filter(|e| e.get(key).and_then(Val::as_guid) != Some(id))
            .map(|e| e.clone().into_owned())
            .collect();
        (kept.len() != items.len()).then_some(Val::Arr(kept))
    };
    for node in &doc.nodes {
        if let Some(refs) = without("componentPropRefs", "defID", node) {
            txn.set_field(node.id, "componentPropRefs", refs);
        }
        if node.kind == "INSTANCE"
            && let Some(a) = without("componentPropAssignments", "defID", node)
        {
            txn.set_field(node.id, "componentPropAssignments", a);
        }
    }
    Ok(())
}

/// The local components and sets an `INSTANCE_SWAP` definition prefers, found by library key.
fn preferred_nodes(doc: &Document, def: &Val) -> Vec<Guid> {
    let Some(entries) = def.path(&["preferredValues", "instanceSwapValues"]) else {
        return Vec::new();
    };
    entries
        .items()
        .iter()
        .filter_map(|e| {
            let key = e.text("key")?;
            doc.nodes
                .iter()
                .find(|n| {
                    (n.kind == "SYMBOL" || is_variant_set(n)) && n.data.text("key") == Some(key)
                })
                .map(|n| n.id)
        })
        .collect()
}

/// Sets the preferred values of the `INSTANCE_SWAP` property `prop` to the components or sets
/// `values` (empty clears them). Each must carry a library `key`, the only way the file names a
/// component; one bad value refuses the whole change. Other fields of `preferredValues` stay.
pub fn set_preferred_values(
    doc: &Document,
    txn: &mut Txn,
    component: Guid,
    prop: &str,
    values: &[Guid],
) -> Result<(), FigError> {
    let owner = owner(doc, component)?;
    let mut list = defs(owner);
    let i = find_def(&list, prop).ok_or_else(|| missing(owner.id, prop))?;
    if PropKind::of(&list[i]) != Some(PropKind::InstanceSwap) {
        return Err(FigError::malformed(
            "only INSTANCE_SWAP properties have preferred values",
        ));
    }
    let mut entries = Vec::with_capacity(values.len());
    for (n, &v) in values.iter().enumerate() {
        if values[..n].contains(&v) {
            return Err(FigError::malformed(format!(
                "{v} is a preferred value more than once"
            )));
        }
        let node = doc
            .node(v)
            .ok_or_else(|| FigError::malformed(format!("node {v} does not exist")))?;
        if node.kind != "SYMBOL" && !is_variant_set(node) {
            return Err(FigError::malformed(format!(
                "{v} is {}, not a component or component set",
                node.kind
            )));
        }
        let key = node
            .data
            .text("key")
            .filter(|k| !k.is_empty())
            .ok_or_else(|| {
                FigError::malformed(format!(
                    "{v} has no library key, so it cannot be a preferred value"
                ))
            })?;
        let ty = if is_variant_set(node) {
            "STATE_GROUP"
        } else {
            "COMPONENT"
        };
        entries.push(Val::Obj(Obj::from([
            ("type", Val::Enum(intern(ty))),
            ("key", Val::Str(key.to_string())),
        ])));
    }
    let mut pref = match list[i]
        .get("preferredValues")
        .map(|p| p.clone().into_owned())
    {
        Some(Val::Obj(o)) => o,
        _ => Obj::new(),
    };
    pref.insert("instanceSwapValues", Val::Arr(entries));
    list[i].set("preferredValues", Val::Obj(pref));
    txn.set_field(owner.id, "componentPropDefs", Val::Arr(list));
    Ok(())
}

const BINDABLE: &str = "only BOOL, TEXT and INSTANCE_SWAP properties bind to layers";

/// Binds `node`'s field for `prop`'s kind to `prop` (or, with `prop: None`, unbinds `field`).
pub fn bind_prop(
    doc: &Document,
    txn: &mut Txn,
    node_id: Guid,
    prop: Option<&str>,
    unbind_kind: Option<PropKind>,
) -> Result<(), FigError> {
    let node = doc
        .node(node_id)
        .ok_or_else(|| FigError::malformed(format!("node {node_id} does not exist")))?;
    let mut refs: Vec<Val> = node
        .data
        .get("componentPropRefs")
        .map(|v| v.items().iter().map(|r| r.clone().into_owned()).collect())
        .unwrap_or_default();
    let (field, new_ref) = match prop {
        Some(prop) => {
            let component = enclosing_component(doc, node_id).ok_or_else(|| {
                FigError::malformed(format!("{node_id} is not inside a component"))
            })?;
            let owner = owner(doc, component)?;
            let list = defs(owner);
            let i = find_def(&list, prop).ok_or_else(|| missing(owner.id, prop))?;
            let kind = PropKind::of(&list[i])
                .filter(|k| *k != PropKind::Slot)
                .ok_or_else(|| FigError::malformed(BINDABLE))?;
            let field = kind
                .node_field()
                .ok_or_else(|| FigError::malformed(BINDABLE))?;
            match kind {
                PropKind::Text if node.kind != "TEXT" => {
                    return Err(FigError::malformed(format!(
                        "{node_id} is not a TEXT layer"
                    )));
                }
                PropKind::InstanceSwap if node.kind != "INSTANCE" => {
                    return Err(FigError::malformed(format!("{node_id} is not an instance")));
                }
                _ => {}
            }
            let id = list[i].get("id").cloned().map(Val::into_owned);
            let r = Val::Obj(Obj::from([
                ("defID", id.unwrap_or_else(|| Guid(0, 0).to_val())),
                ("componentPropNodeField", Val::Enum(intern(field))),
            ]));
            (field, Some(r))
        }
        None => {
            let kind = unbind_kind
                .ok_or_else(|| FigError::malformed("unbinding needs the field's kind"))?;
            let field = kind
                .node_field()
                .ok_or_else(|| FigError::malformed(BINDABLE))?;
            (field, None)
        }
    };
    refs.retain(|r| r.text("componentPropNodeField") != Some(field));
    refs.extend(new_ref);
    txn.set_field(node_id, "componentPropRefs", Val::Arr(refs));
    // The newer binding map wins over `componentPropRefs` when both exist: drop its entry.
    if let Some(map) = node.data.get("parameterConsumptionMap") {
        let mut map = map.clone().into_owned();
        if let Some(Val::Arr(entries)) = map.get_mut("entries") {
            entries.retain(|e| e.text("variableField") != Some(field));
        }
        txn.set_field(node_id, "parameterConsumptionMap", map);
    }
    Ok(())
}

/// The nearest component (or variant) above `id`.
fn enclosing_component(doc: &Document, id: Guid) -> Option<Guid> {
    let mut seen = HashSet::new();
    let mut cur = doc.node(id)?.parent;
    while let Some(c) = cur {
        if !seen.insert(c) {
            return None;
        }
        let node = doc.node(c)?;
        if node.kind == "SYMBOL" {
            return Some(c);
        }
        cur = node.parent;
    }
    None
}

/// `Prop=Value` pairs of a variant: from its name, or `Property 1=<name>` for a plain name.
fn variant_pairs(name: &str) -> Vec<(String, String)> {
    let parsed = parse_variant_name(name);
    if parsed.is_empty() {
        return vec![("Property 1".to_string(), name.trim().to_string())];
    }
    // Keep the order the name gives.
    name.split(',')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

fn variant_name(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether the file's schema stores variant properties (`VARIANT` definitions and
/// `variantPropSpecs`). Older files name variants only, which is all their Figma reads.
fn stores_variant_props(doc: &Document) -> bool {
    doc.decoded_schema().is_ok_and(|s| {
        s.def("ComponentPropType")
            .is_some_and(|d| d.field("VARIANT").is_some())
            && s.def("NodeChange")
                .is_some_and(|d| d.field("variantPropSpecs").is_some())
    })
}

/// Writes `variantPropSpecs` (when the file stores them) and the name of variant `id` for
/// `pairs`, given the set's `VARIANT` definitions.
fn write_variant(txn: &mut Txn, id: Guid, pairs: &[(String, String)], defs: &[Val]) {
    let specs: Vec<Val> = pairs
        .iter()
        .filter_map(|(k, v)| {
            let def = defs
                .iter()
                .find(|d| d.text("type") == Some("VARIANT") && base_name(d) == k)?;
            Some(Val::Obj(Obj::from([
                ("propDefId", def.get("id")?.clone().into_owned()),
                ("value", Val::Str(v.clone())),
            ])))
        })
        .collect();
    let mut set = Obj::new();
    set.insert("name", Val::Str(variant_name(pairs)));
    if !defs.is_empty() {
        set.insert("variantPropSpecs", Val::Arr(specs));
    }
    txn.modify(id, set, Vec::new());
}

/// The `VARIANT` definitions for every property the variants name, existing ones kept.
fn variant_defs(
    mut list: Vec<Val>,
    alloc: &mut GuidAlloc,
    all_pairs: &[Vec<(String, String)>],
) -> Vec<Val> {
    for pairs in all_pairs {
        for (k, v) in pairs {
            let exists = list
                .iter()
                .any(|d| d.text("type") == Some("VARIANT") && base_name(d) == k);
            if !exists {
                let pos = next_sort_position(&list);
                list.push(Val::Obj(Obj::from([
                    ("id", alloc.next_guid().to_val()),
                    ("name", Val::Str(k.clone())),
                    (
                        "initialValue",
                        Val::Obj(Obj::from([(
                            "textValue",
                            Val::Obj(Obj::from([("characters", Val::Str(v.clone()))])),
                        )])),
                    ),
                    ("sortPosition", Val::Str(pos)),
                    ("type", Val::Enum(intern("VARIANT"))),
                ])));
            }
        }
    }
    list
}

/// Turns the frame `set` (just created around the components) into a variant set: marks it,
/// adds the `VARIANT` definitions and writes each variant's values and name.
pub fn make_variant_set(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
    set: Guid,
    components: &[Guid],
) -> Result<(), FigError> {
    let mut all = Vec::with_capacity(components.len());
    let mut seen = HashSet::new();
    for &c in components {
        let node = doc
            .node(c)
            .ok_or_else(|| FigError::malformed(format!("node {c} does not exist")))?;
        if node.kind != "SYMBOL" {
            return Err(FigError::malformed(format!(
                "{c} is {}, not a component",
                node.kind
            )));
        }
        if node
            .parent
            .and_then(|p| doc.node(p))
            .is_some_and(is_variant_set)
        {
            return Err(FigError::malformed(format!("{c} is already a variant")));
        }
        let mut pairs = variant_pairs(&node.name);
        // Identical values would make two variants indistinguishable: number the repeats.
        let mut n = 2;
        let base = pairs.last().map(|p| p.1.clone()).unwrap_or_default();
        while !seen.insert(variant_name(&pairs)) {
            if let Some(last) = pairs.last_mut() {
                last.1 = format!("{base} {n}");
            }
            n += 1;
        }
        all.push(pairs);
    }
    let list = if stores_variant_props(doc) {
        variant_defs(Vec::new(), alloc, &all)
    } else {
        Vec::new()
    };
    let mut s = Obj::new();
    s.insert("isStateGroup", Val::Bool(true));
    if !list.is_empty() {
        s.insert("componentPropDefs", Val::Arr(list.clone()));
    }
    // A component set draws no fill of its own.
    s.insert("fillPaints", Val::Arr(Vec::new()));
    txn.modify(set, s, Vec::new());
    for (&c, pairs) in components.iter().zip(&all) {
        write_variant(txn, c, pairs, &list);
    }
    Ok(())
}

/// After `new_id` was pasted as a copy of variant `from` in `set`, gives it a value no
/// variant has yet for the set's first property, and grows the set to show it.
pub fn finish_added_variant(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
    set: Guid,
    from: Guid,
    new_id: Guid,
) -> Result<(), FigError> {
    let set_node = doc
        .node(set)
        .ok_or_else(|| FigError::malformed(format!("node {set} does not exist")))?;
    let from_node = doc
        .node(from)
        .ok_or_else(|| FigError::malformed(format!("node {from} does not exist")))?;
    let mut pairs = variant_pairs(&from_node.name);
    let names: HashSet<String> = doc
        .children(set)
        .iter()
        .filter_map(|&c| doc.node(c))
        .map(|n| variant_name(&variant_pairs(&n.name)))
        .collect();
    let base = pairs.first().map(|p| p.1.clone()).unwrap_or_default();
    let mut n = 2;
    loop {
        if let Some(first) = pairs.first_mut() {
            first.1 = format!("{base} {n}");
        }
        if !names.contains(&variant_name(&pairs)) {
            break;
        }
        n += 1;
    }
    let list = if stores_variant_props(doc) {
        let list = variant_defs(defs(set_node), alloc, std::slice::from_ref(&pairs));
        txn.set_field(set, "componentPropDefs", Val::Arr(list.clone()));
        list
    } else {
        Vec::new()
    };
    write_variant(txn, new_id, &pairs, &list);
    Ok(())
}

/// A component property as an editor shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct PropView {
    /// The definition's id (`prop` in the ops); a variant property may have none.
    pub id: Option<Guid>,
    pub name: String,
    pub value: PropViewValue,
    /// The local components and sets an instance-swap property prefers, in the file's order.
    pub preferred: Vec<Guid>,
}

/// A property's value, and for a variant property the values its set offers.
#[derive(Clone, Debug, PartialEq)]
pub enum PropViewValue {
    Bool(bool),
    Text(String),
    Number(f64),
    InstanceSwap(Option<Guid>),
    Variant {
        value: String,
        options: Vec<String>,
    },
    /// A slot: its content is set in Figma, so an editor only lists it.
    Slot,
}

fn stored_value(def_type: &str, v: Option<&Val>) -> Option<PropViewValue> {
    Some(match def_type {
        "BOOL" => PropViewValue::Bool(v.and_then(|v| v.flag("boolValue")).unwrap_or(false)),
        "TEXT" => PropViewValue::Text(
            v.and_then(|v| v.path(&["textValue", "characters"]))
                .and_then(Val::as_str)
                .unwrap_or("")
                .to_string(),
        ),
        "INSTANCE_SWAP" => {
            PropViewValue::InstanceSwap(v.and_then(|v| v.get("guidValue")).and_then(Val::as_guid))
        }
        "NUMBER" => PropViewValue::Number(f64::from(
            v.and_then(|v| v.num("floatValue")).unwrap_or(0.0),
        )),
        "SLOT" => PropViewValue::Slot,
        _ => return None,
    })
}

/// The properties of `component` (a component, a variant, or a variant set) in their order:
/// defaults, and for a variant its own variant values (a set shows its first variant's).
pub fn component_props(doc: &Document, component: Guid) -> Vec<PropView> {
    let Ok(owner) = owner(doc, component) else {
        return Vec::new();
    };
    let variant_name = doc
        .node(component)
        .filter(|n| n.kind == "SYMBOL")
        .or_else(|| {
            doc.children(owner.id)
                .iter()
                .filter_map(|c| doc.node(*c))
                .find(|c| c.kind == "SYMBOL")
        })
        .map(|n| n.name.clone())
        .unwrap_or_default();
    props(doc, owner, &variant_name, |_| None)
}

/// The properties of `instance` with its values: its assignments, else the defaults; its
/// variant values come from its main component's name.
pub fn instance_props(doc: &Document, instance: Guid) -> Vec<PropView> {
    let Some(inst) = doc.node(instance).filter(|n| n.kind == "INSTANCE") else {
        return Vec::new();
    };
    let Some(main) = crate::resolve::symbol_id(&inst.data).and_then(|s| doc.node(s)) else {
        return Vec::new();
    };
    let Ok(owner) = owner(doc, main.id) else {
        return Vec::new();
    };
    let assigned: Vec<Val> = inst
        .data
        .get("componentPropAssignments")
        .map(|v| v.items().iter().map(|a| a.clone().into_owned()).collect())
        .unwrap_or_default();
    props(doc, owner, &main.name, |id| {
        assigned
            .iter()
            .find(|a| a.get("defID").and_then(Val::as_guid) == Some(id))
            .and_then(|a| a.get("value"))
            .map(|v| v.clone().into_owned())
    })
}

fn props(
    doc: &Document,
    owner: &Node,
    variant_name: &str,
    assigned: impl Fn(Guid) -> Option<Val>,
) -> Vec<PropView> {
    let mut defs: Vec<Val> = defs(owner)
        .into_iter()
        .filter(|d| d.flag("isDeleted") != Some(true))
        .collect();
    defs.sort_by(|a, b| a.text("sortPosition").cmp(&b.text("sortPosition")));
    let mine = parse_variant_name(variant_name);
    let variants: Vec<std::collections::HashMap<String, String>> = doc
        .children(owner.id)
        .iter()
        .filter_map(|c| doc.node(*c))
        .filter(|c| c.kind == "SYMBOL")
        .map(|c| parse_variant_name(&c.name))
        .collect();
    defs.iter()
        .filter_map(|d| {
            let id = d.get("id").and_then(Val::as_guid);
            let name = base_name(d).to_string();
            let ty = d.text("type").unwrap_or("");
            let value = if ty == "VARIANT" {
                let mut options: Vec<String> = Vec::new();
                for v in variants.iter().filter_map(|m| m.get(&name)) {
                    if !options.contains(v) {
                        options.push(v.clone());
                    }
                }
                PropViewValue::Variant {
                    value: mine.get(&name).cloned().unwrap_or_default(),
                    options,
                }
            } else {
                let stored = id.and_then(&assigned);
                stored_value(ty, stored.as_ref().or(d.get("initialValue")))?
            };
            let preferred = preferred_nodes(doc, d);
            Some(PropView {
                id,
                name,
                value,
                preferred,
            })
        })
        .collect()
}
