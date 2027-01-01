//! Annotation, annotation category and measurement [`EditOp`]s.
//!
//! An annotation lives on the layer it labels (`annotations`), a measurement on the layer it
//! leaves from (`measurements`, with `toNode` naming the other layer), and the categories on
//! the document (`annotationCategories`). Items are edited field by field, so Figma's own
//! fields (pinned `properties`, rich-text labels, stable paths) survive an edit.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::edit::{GuidAlloc, Txn};
use crate::{Document, FigError, Guid, Node, Obj, Val, intern};

use super::EditOp;
use super::compile_tree::ensure_exists;

/// Figma's `annotationCategories.version` for files this engine writes.
const CATEGORIES_VERSION: i64 = 3;

/// The side of a layer a measurement line leaves from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationSide {
    Top,
    Bottom,
    Left,
    Right,
}

impl AnnotationSide {
    fn stored(self) -> &'static str {
        match self {
            Self::Top => "TOP",
            Self::Bottom => "BOTTOM",
            Self::Left => "LEFT",
            Self::Right => "RIGHT",
        }
    }
}

/// The colour of a custom annotation category.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationColor {
    Yellow,
    Orange,
    Red,
    Pink,
    Violet,
    Blue,
    Teal,
    Green,
}

impl AnnotationColor {
    fn stored(self) -> &'static str {
        match self {
            Self::Yellow => "YELLOW",
            Self::Orange => "ORANGE",
            Self::Red => "RED",
            Self::Pink => "PINK",
            Self::Violet => "VIOLET",
            Self::Blue => "BLUE",
            Self::Teal => "TEAL",
            Self::Green => "GREEN",
        }
    }
}

pub(super) fn compile_annotation_op(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
    op: &EditOp,
) -> Result<(), FigError> {
    match op {
        EditOp::AddAnnotation {
            target,
            label,
            category,
        } => {
            let node = ensure_exists(doc, *target)?;
            reject_page(node)?;
            check_label(label)?;
            if let Some(c) = category {
                require_category(doc, *c)?;
            }
            let mut o = Obj::from([("label", Val::Str(label.clone()))]);
            if let Some(c) = category {
                o.insert("categoryId", c.to_val());
            }
            let mut list = list_of(node, "annotations");
            list.push(Val::Obj(o));
            txn.set_field(*target, "annotations", Val::Arr(list));
        }
        EditOp::EditAnnotation {
            target,
            index,
            label,
            category,
        } => {
            let node = ensure_exists(doc, *target)?;
            let mut list = list_of(node, "annotations");
            let item = list
                .get_mut(*index)
                .ok_or_else(|| no_item(*target, "annotation", *index))?;
            if let Some(l) = label {
                check_label(l)?;
                item.set("label", Val::Str(l.clone()));
            }
            if let Some(c) = category {
                require_category(doc, *c)?;
                item.set("categoryId", c.to_val());
            }
            txn.set_field(*target, "annotations", Val::Arr(list));
        }
        EditOp::RemoveAnnotation { target, index } => {
            let node = ensure_exists(doc, *target)?;
            let mut list = list_of(node, "annotations");
            if *index >= list.len() {
                return Err(no_item(*target, "annotation", *index));
            }
            list.remove(*index);
            set_or_unset(txn, *target, "annotations", list);
        }
        EditOp::AddAnnotationCategory { id, label, color } => {
            check_label(label)?;
            let mut items = category_items(doc)?;
            if let Some(id) = id
                && category_index(&items, *id).is_some()
            {
                return Err(FigError::malformed(format!(
                    "annotation category {id} already exists"
                )));
            }
            let gid = alloc.take_or_next(*id);
            items.push(Val::Obj(Obj::from([
                ("id", gid.to_val()),
                ("custom", custom_val(label, *color)),
            ])));
            set_categories(doc, txn, items)?;
        }
        EditOp::EditAnnotationCategory { id, label, color } => {
            let mut items = category_items(doc)?;
            let at = category_index(&items, *id).ok_or_else(|| missing_category(*id))?;
            let mut custom = items[at].get("custom").cloned().ok_or_else(|| {
                FigError::malformed(format!(
                    "{id} is a preset category; only custom categories can be edited"
                ))
            })?;
            if let Some(l) = label {
                check_label(l)?;
                custom.set("label", Val::Str(l.clone()));
            }
            if let Some(c) = color {
                custom.set("color", Val::Enum(intern(c.stored())));
            }
            items[at].set("custom", custom);
            set_categories(doc, txn, items)?;
        }
        EditOp::RemoveAnnotationCategory { id } => {
            let mut items = category_items(doc)?;
            let at = category_index(&items, *id).ok_or_else(|| missing_category(*id))?;
            let uses = doc
                .nodes
                .iter()
                .flat_map(|n| list_of(n, "annotations"))
                .filter(|a| a.get("categoryId").and_then(Val::as_guid) == Some(*id))
                .count();
            if uses > 0 {
                return Err(FigError::malformed(format!(
                    "annotation category {id} is in use by {uses} annotation(s)"
                )));
            }
            items.remove(at);
            set_categories(doc, txn, items)?;
        }
        EditOp::AddMeasurement {
            from,
            to,
            side,
            same_side,
            free_text,
        } => {
            let from_node = ensure_exists(doc, *from)?;
            let to_node = ensure_exists(doc, *to)?;
            reject_page(from_node)?;
            reject_page(to_node)?;
            if from == to {
                return Err(FigError::malformed(
                    "a measurement needs two different layers",
                ));
            }
            match (doc.page_of(*from), doc.page_of(*to)) {
                (Some(a), Some(b)) if a == b => {}
                _ => {
                    return Err(FigError::malformed(
                        "a measurement joins two layers on the same page; these are on different pages",
                    ));
                }
            }
            let mut list = list_of(from_node, "measurements");
            list.push(Val::Obj(Obj::from([
                ("id", alloc.take_or_next(None).to_val()),
                ("toNode", to.to_val()),
                ("fromNodeSide", Val::Enum(intern(side.stored()))),
                ("toSameSide", Val::Bool(*same_side)),
                ("innerOffsetRelative", Val::Float(0.0)),
                ("outerOffsetFixed", Val::Float(0.0)),
                ("freeText", Val::Str(free_text.clone().unwrap_or_default())),
            ])));
            txn.set_field(*from, "measurements", Val::Arr(list));
        }
        EditOp::RemoveMeasurement { target, index } => {
            let node = ensure_exists(doc, *target)?;
            let mut list = list_of(node, "measurements");
            if *index >= list.len() {
                return Err(no_item(*target, "measurement", *index));
            }
            list.remove(*index);
            set_or_unset(txn, *target, "measurements", list);
        }
        _ => {
            return Err(FigError::malformed(
                "not an annotation, category or measurement op",
            ));
        }
    }
    Ok(())
}

/// Drops every measurement on a layer outside `deleted` whose `toNode` is in `deleted`.
/// Called after a delete so no measurement points at a missing layer.
pub(super) fn drop_measurements_to(doc: &Document, txn: &mut Txn, deleted: &[Guid]) {
    let deleted: HashSet<Guid> = deleted.iter().copied().collect();
    for node in &doc.nodes {
        if deleted.contains(&node.id) {
            continue;
        }
        let list = list_of(node, "measurements");
        let kept: Vec<Val> = list
            .iter()
            .filter(|m| {
                !m.get("toNode")
                    .and_then(Val::as_guid)
                    .is_some_and(|to| deleted.contains(&to))
            })
            .cloned()
            .collect();
        if kept.len() != list.len() {
            set_or_unset(txn, node.id, "measurements", kept);
        }
    }
}

fn list_of(node: &Node, key: &str) -> Vec<Val> {
    node.data
        .get(key)
        .map(|v| v.items().to_vec())
        .unwrap_or_default()
}

fn set_or_unset(txn: &mut Txn, id: Guid, key: &str, list: Vec<Val>) {
    if list.is_empty() {
        txn.unset_field(id, key);
    } else {
        txn.set_field(id, key, Val::Arr(list));
    }
}

fn reject_page(node: &Node) -> Result<(), FigError> {
    if matches!(node.kind.as_str(), "DOCUMENT" | "CANVAS") {
        return Err(FigError::malformed(format!(
            "{} {} cannot hold annotations or measurements; use a layer",
            node.kind, node.id
        )));
    }
    Ok(())
}

fn check_label(label: &str) -> Result<(), FigError> {
    if label.trim().is_empty() {
        return Err(FigError::malformed("annotation text must not be empty"));
    }
    Ok(())
}

fn no_item(target: Guid, what: &str, index: usize) -> FigError {
    FigError::malformed(format!("{target} has no {what} {index}"))
}

fn missing_category(id: Guid) -> FigError {
    FigError::malformed(format!("annotation category {id} does not exist"))
}

fn custom_val(label: &str, color: AnnotationColor) -> Val {
    Val::Obj(Obj::from([
        ("color", Val::Enum(intern(color.stored()))),
        ("label", Val::Str(label.to_string())),
    ]))
}

fn root_of(doc: &Document) -> Result<Guid, FigError> {
    doc.root
        .ok_or_else(|| FigError::malformed("document has no root"))
}

fn category_items(doc: &Document) -> Result<Vec<Val>, FigError> {
    let root = root_of(doc)?;
    Ok(doc
        .node(root)
        .and_then(|n| n.data.get("annotationCategories"))
        .and_then(|c| c.get("items"))
        .map(|v| v.items().to_vec())
        .unwrap_or_default())
}

fn category_index(items: &[Val], id: Guid) -> Option<usize> {
    items
        .iter()
        .position(|c| c.get("id").and_then(Val::as_guid) == Some(id))
}

fn require_category(doc: &Document, id: Guid) -> Result<(), FigError> {
    match category_index(&category_items(doc)?, id) {
        Some(_) => Ok(()),
        None => Err(missing_category(id)),
    }
}

/// Writes the category list back, keeping the document's own `version` and other fields.
fn set_categories(doc: &Document, txn: &mut Txn, items: Vec<Val>) -> Result<(), FigError> {
    let root = root_of(doc)?;
    let mut cats = doc
        .node(root)
        .and_then(|n| n.data.get("annotationCategories"))
        .cloned()
        .unwrap_or_else(|| Val::Obj(Obj::from([("version", Val::Int(CATEGORIES_VERSION))])));
    cats.set("items", Val::Arr(items));
    txn.set_field(root, "annotationCategories", cats);
    Ok(())
}
