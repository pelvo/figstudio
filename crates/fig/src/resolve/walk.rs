//! Walks an instance's resolved children and looks up one child by its Figma-style id path.
use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::ControlFlow;
use std::sync::Arc;

use super::types::Kind;
pub use super::types::{InstancePath, ResolveError};
use super::{
    Definitions, NodeTree, Overrides, definitions, definitions_in, property_value, symbol_id,
};
use crate::{Document, Guid, Node, Val};

/// One node inside an instance with every override applied.
#[derive(Clone, Debug)]
pub struct Resolved {
    /// Figma-style id of this node.
    pub path: InstancePath,
    /// The component node this one is drawn from.
    pub node: Guid,
    /// The component node's data with overrides, properties and swaps applied.
    pub data: Val,
    /// Tree depth below where the walk started: an instance's children are level 1, the
    /// target of [`walk_path`] or [`resolve_path`] is level 0. Every tree level counts.
    pub level: usize,
    /// Product of the `uniformScaleFactor`s of the instances enclosing this node, already
    /// applied to its inherited position, size, strokes and glyphs ([`super::scale_inherited`]).
    pub scale: f64,
}

/// The resolved children of one instance, in document (back to front) pre-order.
#[derive(Clone, Debug, Default)]
pub struct Walk {
    pub nodes: Vec<Resolved>,
    /// The node cap stopped the walk before every node was listed.
    pub truncated: bool,
    /// Nested instances not expanded: missing component, cycle or [`super::MAX_INSTANCE_DEPTH`].
    pub skipped_instances: usize,
}

/// One step of the walk's explicit stack (no recursion, so deep files cannot overflow it).
/// Children are queued one at a time, so a huge component costs nothing past the node cap.
#[derive(Debug)]
enum Step {
    Visit(Guid, Vec<Guid>, usize),
    Children(Guid, Vec<Guid>, usize, usize),
    Leave,
}

/// Default node cap of [`resolve_instance`]; bounds work on hostile, exponentially nested files.
pub const MAX_RESOLVED_NODES: usize = 100_000;

/// Every node inside `instance`, at most [`MAX_RESOLVED_NODES`].
pub fn resolve_instance(doc: &Document, instance: Guid) -> Result<Walk, ResolveError> {
    let definitions = Arc::new(definitions(doc));
    walk_instance(doc, &definitions, instance, None, MAX_RESOLVED_NODES)
}

/// Nodes inside `instance` down to `max_level` (unbounded when `None`; its children are level
/// 1, every tree level counts), at most `max_nodes`. `definitions` is [`definitions`]`(doc)`,
/// built once when many instances are walked.
pub fn walk_instance(
    doc: &Document,
    definitions: &Arc<Definitions>,
    instance: Guid,
    max_level: Option<usize>,
    max_nodes: usize,
) -> Result<Walk, ResolveError> {
    let node = doc
        .node(instance)
        .ok_or_else(|| ResolveError::new(Kind::UnknownNode))?;
    if node.kind != "INSTANCE" {
        return Err(ResolveError::new(Kind::NotInstance));
    }
    let mut overrides = Overrides::new(definitions.clone());
    let mut stack = Vec::new();
    if max_level.is_none_or(|limit| limit >= 1) {
        enter_in(doc, &mut overrides, &node.data, Vec::new(), 1, &mut stack)?;
    }
    Ok(run(doc, overrides, instance, stack, max_level, max_nodes))
}

/// The node at `path` (level 0) and its descendants down to `max_level`, at most `max_nodes`.
/// The node is found by its position in the tree, so ordinary frames between the nested
/// instances of the path do not count against `max_level`.
pub fn walk_path(
    doc: &Document,
    definitions: &Arc<Definitions>,
    path: &InstancePath,
    max_level: Option<usize>,
    max_nodes: usize,
) -> Result<Walk, ResolveError> {
    let mut overrides = Overrides::new(definitions.clone());
    let (_, node, _) = descend(doc, &mut overrides, path)?;
    let base = path.keys()[..path.keys().len() - 1].to_vec();
    let stack = vec![Step::Visit(node.id, base, 0)];
    Ok(run(
        doc,
        overrides,
        path.instance(),
        stack,
        max_level,
        max_nodes,
    ))
}

fn run(
    doc: &Document,
    overrides: Overrides,
    instance: Guid,
    stack: Vec<Step>,
    max_level: Option<usize>,
    max_nodes: usize,
) -> Walk {
    let mut walk = Walk::default();
    let (truncated, skipped_instances) = run_in(
        doc,
        overrides,
        stack,
        max_level,
        max_nodes,
        |child, data, path, level, scale| {
            let mut guids = vec![instance];
            guids.extend(path);
            walk.nodes.push(Resolved {
                path: InstancePath(guids),
                node: child.id,
                data: data.into_owned(),
                level,
                scale,
            });
            ControlFlow::Continue(())
        },
    );
    walk.truncated = truncated;
    walk.skipped_instances = skipped_instances;
    walk
}

fn run_in(
    tree: &impl NodeTree,
    mut overrides: Overrides,
    mut stack: Vec<Step>,
    max_level: Option<usize>,
    max_nodes: usize,
    mut on_visit: impl FnMut(&Node, Cow<'_, Val>, Vec<Guid>, usize, f64) -> ControlFlow<()>,
) -> (bool, usize) {
    let mut visited = 0usize;
    let mut truncated = false;
    let mut skipped_instances = 0usize;
    while let Some(step) = stack.pop() {
        #[cfg(test)]
        tests::PEAK.with(|peak| peak.set(peak.get().max(stack.len())));
        match step {
            Step::Leave => overrides.leave(),
            Step::Children(parent, base, level, index) => {
                if let Some(child) = tree.children(parent).get(index) {
                    stack.push(Step::Children(parent, base.clone(), level, index + 1));
                    stack.push(Step::Visit(*child, base, level));
                }
            }
            Step::Visit(id, base, level) => {
                let Some(child) = tree.node(id) else {
                    continue;
                };
                if visited >= max_nodes {
                    truncated = true;
                    break;
                }
                visited += 1;
                let mut path = base.clone();
                path.push(child.override_key());
                let data = overrides.resolve_in(tree, child, &path);
                let scale = overrides.scale();
                let deeper = max_level.is_none_or(|limit| level < limit);
                if deeper && child.kind == "INSTANCE" {
                    let entered = enter_in(
                        tree,
                        &mut overrides,
                        data.as_ref(),
                        path.clone(),
                        level + 1,
                        &mut stack,
                    );
                    skipped_instances += usize::from(entered.is_err());
                } else if deeper {
                    stack.push(Step::Children(id, base, level + 1, 0));
                }
                if on_visit(child, data, path, level, scale).is_break() {
                    break;
                }
            }
        }
    }
    (truncated, skipped_instances)
}

/// Checks whether any surviving instance (walking through the exact same override, property, and
/// swap traversal as [`walk_instance`]) or surviving `componentPropDefs` default still references
/// a deleted node. Returns `(surviving_node_id, surviving_kind, deleted_symbol_id)`.
pub(crate) fn find_deleted_symbol_reference(
    tree: &impl NodeTree,
    deleted_ids: &HashSet<Guid>,
    deleted_symbols: &HashSet<Guid>,
) -> Option<(Guid, String, Guid)> {
    let direct_symbol_ref = |base: &Val, resolved: &Val| -> Option<Guid> {
        if let Some(sym) = symbol_id(resolved)
            && deleted_ids.contains(&sym)
        {
            return Some(sym);
        }
        if let Some(sym) = base
            .path(&["symbolData", "symbolID"])
            .and_then(Val::as_guid)
            && deleted_ids.contains(&sym)
        {
            return Some(sym);
        }
        None
    };

    if !deleted_ids.is_empty() && tree.nodes().iter().any(|n| n.kind == "INSTANCE") {
        let defs = Arc::new(definitions_in(tree));
        for inst in tree.nodes() {
            if inst.kind != "INSTANCE" {
                continue;
            }
            if let Some(sym) = direct_symbol_ref(&inst.data, &inst.data) {
                return Some((inst.id, inst.kind.clone(), sym));
            }
            let mut overrides = Overrides::new(defs.clone());
            let mut stack = Vec::new();
            if enter_in(tree, &mut overrides, &inst.data, Vec::new(), 1, &mut stack).is_err() {
                continue;
            }
            let mut hit = None;
            run_in(
                tree,
                overrides,
                stack,
                None,
                MAX_RESOLVED_NODES,
                |child, data, _path, _level, _scale| {
                    if child.kind == "INSTANCE"
                        && let Some(sym) = direct_symbol_ref(&child.data, data.as_ref())
                    {
                        hit = Some(sym);
                        return ControlFlow::Break(());
                    }
                    ControlFlow::Continue(())
                },
            );
            if let Some(sym) = hit {
                return Some((inst.id, inst.kind.clone(), sym));
            }
        }
    }

    if !deleted_symbols.is_empty() {
        for node in tree.nodes() {
            for def in node
                .data
                .get("componentPropDefs")
                .map(Val::items)
                .unwrap_or_default()
            {
                if let Some(sym) = property_value(def, "initialValue").and_then(|v| v.as_guid())
                    && deleted_symbols.contains(&sym)
                {
                    return Some((node.id, node.kind.clone(), sym));
                }
            }
        }
    }

    None
}

/// Enters the instance with resolved `data` at override path `base` and queues its children.
fn enter_in(
    tree: &impl NodeTree,
    overrides: &mut Overrides,
    data: &Val,
    base: Vec<Guid>,
    level: usize,
    stack: &mut Vec<Step>,
) -> Result<(), ResolveError> {
    let symbol = enter_symbol_in(tree, overrides, data, &base)?;
    stack.push(Step::Leave);
    stack.push(Step::Children(symbol.id, base, level, 0));
    Ok(())
}

fn enter_symbol_in<'d>(
    tree: &'d impl NodeTree,
    overrides: &mut Overrides,
    data: &Val,
    base: &[Guid],
) -> Result<&'d Node, ResolveError> {
    let symbol = symbol_id(data)
        .and_then(|id| tree.node(id))
        .ok_or_else(|| ResolveError::new(Kind::MissingComponent))?;
    if !overrides.can_enter(symbol.id) {
        return Err(ResolveError::new(Kind::TooDeep));
    }
    overrides.enter(symbol, data, base);
    Ok(symbol)
}

/// The node at `path` with every override applied.
pub fn resolve_path(doc: &Document, path: &InstancePath) -> Result<Resolved, ResolveError> {
    resolve_path_with(doc, &Arc::new(definitions(doc)), path)
}

/// [`resolve_path`] with a definitions index shared by readers of the same document.
pub fn resolve_path_with(
    doc: &Document,
    definitions: &Arc<Definitions>,
    path: &InstancePath,
) -> Result<Resolved, ResolveError> {
    let mut overrides = Overrides::new(definitions.clone());
    let (_, node, data) = descend(doc, &mut overrides, path)?;
    Ok(Resolved {
        path: path.clone(),
        node: node.id,
        data,
        level: 0,
        scale: overrides.scale(),
    })
}

/// The document nodes from the instance down to the node at `path`, both included: ordinary
/// frames and groups, nested instances and the target, in tree order.
pub fn tree_path(doc: &Document, path: &InstancePath) -> Result<Vec<Guid>, ResolveError> {
    tree_path_with(doc, &Arc::new(definitions(doc)), path)
}

/// [`tree_path`] with a definitions index shared by readers of the same document.
pub fn tree_path_with(
    doc: &Document,
    definitions: &Arc<Definitions>,
    path: &InstancePath,
) -> Result<Vec<Guid>, ResolveError> {
    let mut overrides = Overrides::new(definitions.clone());
    descend(doc, &mut overrides, path).map(|(chain, _, _)| chain)
}

/// Enters every instance along `path` (left entered in `overrides`) and returns the tree
/// chain (as [`tree_path`]), the target node and its resolved data.
fn descend<'d>(
    doc: &'d Document,
    overrides: &mut Overrides,
    path: &InstancePath,
) -> Result<(Vec<Guid>, &'d Node, Val), ResolveError> {
    let mut node = doc
        .node(path.instance())
        .ok_or_else(|| ResolveError::new(Kind::UnknownNode))?;
    if node.kind != "INSTANCE" {
        return Err(ResolveError::new(Kind::NotInstance));
    }
    let mut chain = vec![node.id];
    let mut data = node.data.clone();
    for (index, key) in path.keys().iter().enumerate() {
        if node.kind != "INSTANCE" {
            return Err(ResolveError::new(Kind::UnknownPath));
        }
        let symbol = enter_symbol_in(doc, overrides, &data, &path.keys()[..index])?;
        let trail =
            find_key(doc, symbol.id, *key).ok_or_else(|| ResolveError::new(Kind::UnknownPath))?;
        node = trail
            .last()
            .and_then(|id| doc.node(*id))
            .ok_or_else(|| ResolveError::new(Kind::UnknownPath))?;
        chain.extend(trail);
        data = overrides
            .resolve(doc, node, &path.keys()[..=index])
            .into_owned();
    }
    Ok((chain, node, data))
}

/// The descendant of `root` matching override key (or raw guid) `key`, not looking inside nested
/// instances. Prefers an exact `override_key()` match over a raw `id` fallback.
pub(crate) fn find_override_child(doc: &Document, root: Guid, key: Guid) -> Option<&Node> {
    let mut stack: Vec<Guid> = doc.children(root).to_vec();
    let mut budget = doc.nodes.len();
    let mut raw_fallback = None;
    while let Some(id) = stack.pop() {
        budget = budget.checked_sub(1)?;
        let node = doc.node(id)?;
        if node.override_key() == key {
            return Some(node);
        }
        if node.id == key && raw_fallback.is_none() {
            raw_fallback = Some(node);
        }
        if node.kind != "INSTANCE" {
            stack.extend_from_slice(doc.children(id));
        }
    }
    raw_fallback
}

/// The chain of descendants of `root` down to the one with override key (or guid) `key`, not
/// looking inside instances.
fn find_key(doc: &Document, root: Guid, key: Guid) -> Option<Vec<Guid>> {
    let mut stack: Vec<(Guid, usize)> = doc.children(root).iter().map(|id| (*id, 0)).collect();
    let mut trail = Vec::new();
    // Each node is visited at most once in a tree; the budget also ends any malformed loop.
    let mut budget = doc.nodes.len();
    while let Some((id, depth)) = stack.pop() {
        budget = budget.checked_sub(1)?;
        let node = doc.node(id)?;
        trail.truncate(depth);
        trail.push(id);
        if node.override_key() == key || node.id == key {
            return Some(trail);
        }
        if node.kind != "INSTANCE" {
            stack.extend(doc.children(id).iter().map(|id| (*id, depth + 1)));
        }
    }
    None
}

#[cfg(test)]
#[path = "walk_tests.rs"]
mod tests;
