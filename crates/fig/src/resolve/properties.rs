//! Component properties are scoped to the instance that owns their references.
use std::collections::HashMap;
use std::sync::Arc;

use crate::{Document, Guid, Node, Obj, Val};

/// Property definitions by id across the whole document; built once per document.
pub type Definitions = HashMap<Guid, Val>;

/// Every `componentPropDefs` entry in `doc`, by id.
pub fn definitions(doc: &Document) -> Definitions {
    let mut definitions = HashMap::new();
    for node in &doc.nodes {
        for def in node
            .data
            .get("componentPropDefs")
            .map(Val::items)
            .unwrap_or_default()
        {
            if let Some(id) = def.get("id").and_then(Val::as_guid) {
                definitions.insert(id, def.clone());
            }
        }
    }
    definitions
}

/// Where a component-property value in the innermost scope came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PropertyOrigin {
    /// Supplied by an explicit `componentPropAssignments` entry for `def_id`.
    Assignment { def_id: Guid },
    /// Supplied by a `componentPropDefs` default via `parentPropDefId` chain
    /// `[def_id, ..., leaf_def_id]`.
    Default { chain: Vec<Guid> },
}

#[derive(Debug)]
pub(crate) struct Properties {
    definitions: Arc<Definitions>,
    scopes: Vec<HashMap<Guid, (Val, bool)>>,
    slots: Vec<HashMap<Guid, Option<Guid>>>,
}

impl Properties {
    pub fn new(definitions: Arc<Definitions>) -> Self {
        Self {
            definitions,
            scopes: Vec::new(),
            slots: Vec::new(),
        }
    }

    fn default_value_chain(&self, id: Guid) -> Option<(Val, Vec<Guid>)> {
        let mut cur = id;
        let mut chain = Vec::new();
        while chain.len() < 24 {
            let def = self.definitions.get(&cur)?;
            chain.push(cur);
            if let Some(parent) = def.get("parentPropDefId").and_then(Val::as_guid) {
                cur = parent;
                continue;
            }
            return property_value(def, "initialValue").map(|v| (v, chain));
        }
        None
    }

    fn default_value(&self, id: Guid) -> Option<Val> {
        self.default_value_chain(id).map(|(v, _)| v)
    }

    pub fn push(&mut self, symbol: &Node, data: &Val) {
        let mut scope = HashMap::new();
        let mut slots = HashMap::new();
        for def in symbol
            .data
            .get("componentPropDefs")
            .map(Val::items)
            .unwrap_or_default()
        {
            if let Some(id) = def.get("id").and_then(Val::as_guid) {
                if let Some(value) = self.default_value(id) {
                    scope.insert(id, (value, false));
                }
                if has_slot_value(def) {
                    let content = slot_value(def);
                    if content.is_some()
                        || def.get("parentPropDefId").and_then(Val::as_guid).is_none()
                    {
                        slots.insert(id, content);
                    }
                }
            }
        }
        for assignment in data
            .get("componentPropAssignments")
            .map(Val::items)
            .unwrap_or_default()
        {
            let Some(id) = assignment.get("defID").and_then(Val::as_guid) else {
                continue;
            };
            if self.definitions.get(&id).and_then(|d| d.text("type")) == Some("SLOT") {
                slots.insert(id, slot_value(assignment));
            } else if let Some(value) = property_value(assignment, "value") {
                scope.insert(id, (value, true));
            }
        }
        self.scopes.push(scope);
        self.slots.push(slots);
    }

    pub fn pop(&mut self) {
        self.scopes.pop();
        self.slots.pop();
    }

    pub fn slot_content(&self, data: &Val) -> Option<Guid> {
        let entry = data
            .path(&["parameterConsumptionMap", "entries"])?
            .items()
            .iter()
            .rev()
            .find(|e| e.text("variableField") == Some("SLOT_CONTENT_ID"))?;
        if entry
            .path(&["variableData", "dataType"])
            .and_then(Val::as_str)
            != Some("PROP_REF")
        {
            return None;
        }
        let mut id = entry
            .path(&["variableData", "value", "propRefValue", "defId"])?
            .as_guid()?;
        for _ in 0..24 {
            for scope in self.slots.iter().rev() {
                if let Some(content) = scope.get(&id) {
                    return *content;
                }
            }
            let definition = self.definitions.get(&id)?;
            id = definition.get("parentPropDefId").and_then(Val::as_guid)?;
        }
        None
    }

    pub fn patch(&self, data: &Val) -> Val {
        let mut patch = Val::Obj(Obj::new());
        let Some(scope) = self.scopes.last() else {
            return patch;
        };
        for (field, id) in bindings(data) {
            if let Some((value, _)) = scope.get(&id) {
                patch.set(field, value.clone());
            }
        }
        patch
    }

    pub fn field_origin(&self, data: &Val, target_field: &str) -> Option<(Val, PropertyOrigin)> {
        let scope = self.scopes.last()?;
        let id = bindings(data)
            .into_iter()
            .find_map(|(field, id)| (field == target_field).then_some(id))?;
        let (value, from_assignment) = scope.get(&id)?;
        if *from_assignment {
            Some((value.clone(), PropertyOrigin::Assignment { def_id: id }))
        } else {
            let (default_val, chain) = self.default_value_chain(id)?;
            Some((default_val, PropertyOrigin::Default { chain }))
        }
    }
}

/// The property each node field is bound to. Figma keeps the binding in both the legacy
/// `componentPropRefs` and `parameterConsumptionMap`; the legacy copy can be stale (a
/// duplicated layer rebound to another property), so the map wins per field.
pub(crate) fn bindings(data: &Val) -> Vec<(&'static str, Guid)> {
    let mut bindings: Vec<(&'static str, Guid)> = Vec::new();
    let mut bind = |field: Option<&str>, id: Option<Guid>| {
        let field = match field {
            Some("VISIBLE") => "visible",
            Some("TEXT_DATA") => "textData",
            Some("OVERRIDDEN_SYMBOL_ID") => "overriddenSymbolID",
            _ => return,
        };
        let Some(id) = id else { return };
        bindings.retain(|(f, _)| *f != field);
        bindings.push((field, id));
    };
    for reference in data
        .get("componentPropRefs")
        .map(Val::items)
        .unwrap_or_default()
    {
        bind(
            reference.text("componentPropNodeField"),
            reference.get("defID").and_then(Val::as_guid),
        );
    }
    for entry in data
        .path(&["parameterConsumptionMap", "entries"])
        .map(Val::items)
        .unwrap_or_default()
    {
        let Some(variable) = entry.get("variableData") else {
            continue;
        };
        if variable.text("dataType") == Some("PROP_REF") {
            bind(
                entry.text("variableField"),
                variable
                    .path(&["value", "propRefValue", "defId"])
                    .and_then(Val::as_guid),
            );
        }
    }
    bindings
}

fn has_slot_value(data: &Val) -> bool {
    data.path(&["varValue", "value", "slotContentIdValue", "guid"])
        .is_some()
}

fn slot_value(data: &Val) -> Option<Guid> {
    data.path(&["varValue", "value", "slotContentIdValue", "guid"])
        .and_then(Val::as_guid)
        .filter(|id| *id != Guid(u32::MAX, u32::MAX))
}

pub(crate) fn property_value(data: &Val, key: &str) -> Option<Val> {
    let value = data
        .path(&["varValue", "value"])
        .or_else(|| data.get(key))?;
    value
        .get("boolValue")
        .cloned()
        .or_else(|| value.get("textDataValue").cloned())
        .or_else(|| {
            value.get("textValue").map(|v| {
                if v.as_str().is_some() {
                    Val::Obj(Obj::from([("characters", v.clone())]))
                } else {
                    v.clone()
                }
            })
        })
        .or_else(|| value.path(&["symbolIdValue", "guid"]).cloned())
        .or_else(|| value.get("guidValue").cloned())
}
