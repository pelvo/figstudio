//! Dependency reuse matching (`SYMBOL` masters, styles, variables) during clipboard paste.

mod overrides;
mod style_var;

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::resolve::{Definitions, bindings, definitions};
use crate::{Document, Guid, Val};

use self::overrides::reused_node_deps_compatible;
use super::{collect_subtree_set, explicit_override_key};

pub(super) struct ReusedSubtree {
    pub(super) nodes: Vec<(Guid, Guid)>,
    pub(super) prop_defs: Vec<(Guid, Guid)>,
}

/// Pairs `componentPropDefs` across a matched `(src, dst)` master subtree.
///
/// Within each paired node, definitions pair first by exact `(id, type, name)`, then by unique
/// child binding evidence (`componentPropRefs` / `parameterConsumptionMap`, matching `type`),
/// then by unique `(type, name)` among remaining unmatched definitions. Returns `None` on any
/// count mismatch, ambiguity, binding disagreement, or `parentPropDefId` mismatch so the caller
/// conservatively imports the source master instead of guessing.
fn map_reused_prop_defs(
    src_doc: &Document,
    target_doc: &Document,
    pairs: &[(Guid, Guid)],
) -> Option<Vec<(Guid, Guid)>> {
    let mut binding_hints: HashMap<Guid, Guid> = HashMap::new();
    let mut binding_hints_rev: HashMap<Guid, Guid> = HashMap::new();
    for &(s_id, d_id) in pairs {
        let s_node = src_doc.node(s_id)?;
        let d_node = target_doc.node(d_id)?;
        let s_binds = bindings(&s_node.data);
        let d_binds = bindings(&d_node.data);
        if s_binds.len() != d_binds.len() {
            return None;
        }
        for (field, s_ref) in s_binds {
            let d_ref = d_binds
                .iter()
                .find_map(|&(df, dr)| (df == field).then_some(dr))?;
            if let Some(&prev) = binding_hints.get(&s_ref)
                && prev != d_ref
            {
                return None;
            }
            if let Some(&prev) = binding_hints_rev.get(&d_ref)
                && prev != s_ref
            {
                return None;
            }
            binding_hints.insert(s_ref, d_ref);
            binding_hints_rev.insert(d_ref, s_ref);
        }
    }

    let mut prop_map: HashMap<Guid, Guid> = HashMap::new();
    let mut seen_dst: HashSet<Guid> = HashSet::new();
    let mut paired_defs: Vec<(&Val, &Val)> = Vec::new();

    for &(s_id, d_id) in pairs {
        let s_defs = src_doc
            .node(s_id)?
            .data
            .get("componentPropDefs")
            .map(Val::items)
            .unwrap_or_default();
        let d_defs = target_doc
            .node(d_id)?
            .data
            .get("componentPropDefs")
            .map(Val::items)
            .unwrap_or_default();
        if s_defs.len() != d_defs.len() {
            return None;
        }
        if s_defs.is_empty() {
            continue;
        }

        let mut d_by_id: HashMap<Guid, &Val> = HashMap::with_capacity(d_defs.len());
        for d_def in d_defs {
            let did = d_def.get("id").and_then(Val::as_guid)?;
            if d_by_id.insert(did, d_def).is_some() {
                return None;
            }
        }
        let mut s_seen_local: HashSet<Guid> = HashSet::with_capacity(s_defs.len());
        for s_def in s_defs {
            let sid = s_def.get("id").and_then(Val::as_guid)?;
            if !s_seen_local.insert(sid) {
                return None;
            }
        }

        let mut matched_s: HashSet<Guid> = HashSet::with_capacity(s_defs.len());
        let mut matched_d: HashSet<Guid> = HashSet::with_capacity(d_defs.len());
        let mut node_pairs: Vec<(Guid, Guid, &Val, &Val)> = Vec::with_capacity(s_defs.len());

        // 1. If every definition on this node matches identically by `(id, type, name)` (e.g.
        // reusing the original master in same-document copy/paste), pair them 1-to-1 directly.
        // Avoid partial ID matching across documents so a coincidental ID collision cannot
        // disambiguate duplicate `(type, name)` definitions.
        let all_exact_id = s_defs.iter().all(|s_def| {
            s_def.get("id").and_then(Val::as_guid).is_some_and(|sid| {
                d_by_id.get(&sid).is_some_and(|d_def| {
                    s_def.text("type") == d_def.text("type")
                        && s_def.text("name") == d_def.text("name")
                })
            })
        });
        if all_exact_id {
            for s_def in s_defs {
                let sid = s_def.get("id").and_then(Val::as_guid)?;
                let d_def = *d_by_id.get(&sid)?;
                matched_s.insert(sid);
                matched_d.insert(sid);
                node_pairs.push((sid, sid, s_def, d_def));
            }
        }

        // 2. Pair definitions uniquely linked by paired child bindings (matching `type`).
        for s_def in s_defs {
            let sid = s_def.get("id").and_then(Val::as_guid)?;
            if matched_s.contains(&sid) {
                continue;
            }
            if let Some(&did) = binding_hints.get(&sid)
                && let Some(&d_def) = d_by_id.get(&did)
            {
                if s_def.text("type") != d_def.text("type") || !matched_d.insert(did) {
                    return None;
                }
                matched_s.insert(sid);
                node_pairs.push((sid, did, s_def, d_def));
            }
        }

        // 3. Pair remaining definitions only when `(type, name)` is unique on this node.
        let mut dst_by_type_name: HashMap<(Option<&str>, Option<&str>), Guid> = HashMap::new();
        for d_def in d_defs {
            let did = d_def.get("id").and_then(Val::as_guid)?;
            if matched_d.contains(&did) {
                continue;
            }
            if dst_by_type_name
                .insert((d_def.text("type"), d_def.text("name")), did)
                .is_some()
            {
                return None;
            }
        }
        for s_def in s_defs {
            let sid = s_def.get("id").and_then(Val::as_guid)?;
            if matched_s.contains(&sid) {
                continue;
            }
            let did = dst_by_type_name.remove(&(s_def.text("type"), s_def.text("name")))?;
            let d_def = *d_by_id.get(&did)?;
            matched_s.insert(sid);
            matched_d.insert(did);
            node_pairs.push((sid, did, s_def, d_def));
        }

        for (sid, did, s_def, d_def) in node_pairs {
            if prop_map.insert(sid, did).is_some() || !seen_dst.insert(did) {
                return None;
            }
            paired_defs.push((s_def, d_def));
        }
    }

    // Verify local child bindings and `parentPropDefId` links within this single subtree; links
    // targeting definitions outside this subtree are verified globally in
    // `reused_node_deps_compatible` once the full cross-dependency `prop_map` is assembled.
    for (s_ref, d_ref) in binding_hints {
        if let Some(&expected) = prop_map.get(&s_ref) {
            if expected != d_ref {
                return None;
            }
        } else if seen_dst.contains(&d_ref) {
            return None;
        }
    }
    for (s_def, d_def) in paired_defs {
        match (
            s_def.get("parentPropDefId").and_then(Val::as_guid),
            d_def.get("parentPropDefId").and_then(Val::as_guid),
        ) {
            (Some(sp), Some(dp)) => {
                if let Some(&expected) = prop_map.get(&sp) {
                    if expected != dp {
                        return None;
                    }
                } else if seen_dst.contains(&dp) {
                    return None;
                }
            }
            (None, None) => {}
            _ => return None,
        }
    }

    Some(prop_map.into_iter().collect())
}

/// Checks that every descendant under `root` has a unique effective `override_key()` within its
/// enclosing `SYMBOL` scope (and that the subtree is acyclic). Sibling variant `SYMBOL`s inside a
/// `STATE_GROUP` have independent override scopes.
fn has_unique_override_keys(doc: &Document, root: Guid) -> bool {
    let mut seen_nodes = HashSet::from([root]);
    let mut seen_keys: HashSet<(Guid, Guid)> = HashSet::new();
    let mut stack: Vec<(Guid, Guid)> = doc
        .children(root)
        .iter()
        .rev()
        .map(|&cid| (cid, root))
        .collect();
    while let Some((id, scope)) = stack.pop() {
        if !seen_nodes.insert(id) {
            return false;
        }
        let Some(node) = doc.node(id) else {
            return false;
        };
        if !seen_keys.insert((scope, node.override_key())) {
            return false;
        }
        let child_scope = if node.kind == "SYMBOL" { id } else { scope };
        for &cid in doc.children(id).iter().rev() {
            stack.push((cid, child_scope));
        }
    }
    true
}

/// Maps a source master and its descendants onto the existing master it would be reused as,
/// matching top-down within each parent scope. Siblings pair first by unique explicit
/// `overrideKey` (matching kind), then by unique `(kind, name)` among remaining unmatched
/// siblings under the same parent. Returns `None` on any ambiguity, duplicate or mismatched
/// explicit `overrideKey`, structural difference, or conflicting override-key remap, so the
/// caller conservatively imports the source master instead of guessing.
fn map_reused_subtree(
    src_doc: &Document,
    src_root: Guid,
    target_doc: &Document,
    target_root: Guid,
) -> Option<ReusedSubtree> {
    let s_root = src_doc.node(src_root)?;
    let d_root = target_doc.node(target_root)?;
    if s_root.kind != d_root.kind
        || s_root.data.flag("isStateGroup").unwrap_or(false)
            != d_root.data.flag("isStateGroup").unwrap_or(false)
        || s_root.data.text("styleType") != d_root.data.text("styleType")
    {
        return None;
    }
    if !has_unique_override_keys(src_doc, src_root)
        || !has_unique_override_keys(target_doc, target_root)
    {
        return None;
    }

    let mut pairs = vec![(src_root, target_root)];
    let mut seen_src = HashSet::from([src_root]);
    let mut seen_dst = HashSet::from([target_root]);
    let mut key_remap: HashMap<Guid, Guid> = HashMap::new();
    let mut stack = vec![(src_root, target_root)];

    while let Some((s_parent, d_parent)) = stack.pop() {
        let s_children = src_doc.children(s_parent);
        let d_children = target_doc.children(d_parent);
        if s_children.len() != d_children.len() {
            return None;
        }
        if s_children.is_empty() {
            continue;
        }

        let mut dst_by_key: HashMap<Guid, Guid> = HashMap::new();
        for &d in d_children {
            let d_node = target_doc.node(d)?;
            if let Some(k) = explicit_override_key(d_node)
                && dst_by_key.insert(k, d).is_some()
            {
                return None;
            }
        }

        let mut matched_src = HashSet::new();
        let mut matched_dst = HashSet::new();
        let mut child_pairs = Vec::with_capacity(s_children.len());

        // 1. Pair siblings that share an explicit `overrideKey` and `kind`.
        for &s in s_children {
            let s_node = src_doc.node(s)?;
            if let Some(k) = explicit_override_key(s_node) {
                if let Some(&d) = dst_by_key.get(&k) {
                    let d_node = target_doc.node(d)?;
                    if s_node.kind != d_node.kind || !matched_dst.insert(d) {
                        return None;
                    }
                    matched_src.insert(s);
                    child_pairs.push((s, d));
                } else if k != s {
                    return None;
                }
            }
        }

        // 2. Pair remaining siblings within this parent only when `(kind, name)` is unique.
        let mut dst_by_kind_name: HashMap<(&str, &str), Guid> = HashMap::new();
        for &d in d_children {
            if matched_dst.contains(&d) {
                continue;
            }
            let d_node = target_doc.node(d)?;
            if let Some(k) = explicit_override_key(d_node)
                && k != d
            {
                return None;
            }
            if dst_by_kind_name
                .insert((d_node.kind.as_str(), d_node.name.as_str()), d)
                .is_some()
            {
                return None;
            }
        }

        for &s in s_children {
            if matched_src.contains(&s) {
                continue;
            }
            let s_node = src_doc.node(s)?;
            let d = dst_by_kind_name.remove(&(s_node.kind.as_str(), s_node.name.as_str()))?;
            child_pairs.push((s, d));
        }

        for (s, d) in child_pairs {
            if !seen_src.insert(s) || !seen_dst.insert(d) {
                return None;
            }
            let s_key = src_doc.node(s)?.override_key();
            let d_key = target_doc.node(d)?.override_key();
            if let Some(&prev) = key_remap.get(&s_key)
                && prev != d_key
            {
                return None;
            }
            key_remap.insert(s_key, d_key);
            pairs.push((s, d));
            stack.push((s, d));
        }
    }

    let prop_defs = map_reused_prop_defs(src_doc, target_doc, &pairs)?;
    Some(ReusedSubtree {
        nodes: pairs,
        prop_defs,
    })
}

/// Chooses a mutually consistent reuse assignment across all internal dependencies of a pasted
/// clipboard document. A reused master is kept only when every nested component, property,
/// style, variable, and collection dependency reference inside its subtree agrees with the final
/// mapping (accounting for visible scene nodes in `src_scene_roots` that will be freshly copied);
/// otherwise we try the next matching candidate or demote that dependency to a fresh import and
/// re-check to a fixed point.
pub(super) fn select_reused_dependencies(
    src_doc: &Document,
    target_doc: &Document,
    dep_roots: &[Guid],
    src_scene_roots: &[Guid],
    existing_by_key: &HashMap<(String, String), Vec<Guid>>,
) -> Vec<Option<ReusedSubtree>> {
    // Track ALL nodes and property definitions carried by the clipboard payload (both internal
    // dependencies AND visible scene subtrees) so a reused dependency referencing a freshly-copied
    // visible node or prop def can never match an unmapped target GUID.
    let mut src_payload_nodes: HashSet<Guid> = HashSet::new();
    for &root in dep_roots.iter().chain(src_scene_roots.iter()) {
        collect_subtree_set(src_doc, root, &mut src_payload_nodes);
    }
    let mut src_payload_prop_defs: HashSet<Guid> = HashSet::new();
    for &nid in &src_payload_nodes {
        let Some(node) = src_doc.node(nid) else {
            continue;
        };
        for def in node
            .data
            .get("componentPropDefs")
            .map(Val::items)
            .unwrap_or_default()
        {
            if let Some(def_id) = def.get("id").and_then(Val::as_guid) {
                src_payload_prop_defs.insert(def_id);
            }
        }
    }
    let src_defs: OnceCell<Arc<Definitions>> = OnceCell::new();
    let src_known_guids: OnceCell<HashSet<Guid>> = OnceCell::new();

    let mut cand_lists: Vec<Vec<ReusedSubtree>> = Vec::with_capacity(dep_roots.len());
    for &dep_root in dep_roots {
        let mut cands = Vec::new();
        if let Some(dep_node) = src_doc.node(dep_root)
            && let Some(key) = dep_node.data.text("key")
            && let Some(existing_ids) =
                existing_by_key.get(&(dep_node.kind.clone(), key.to_string()))
        {
            for existing_id in existing_ids
                .iter()
                .copied()
                .filter(|&id| id == dep_root)
                .chain(existing_ids.iter().copied().filter(|&id| id != dep_root))
            {
                if let Some(mapped) = map_reused_subtree(src_doc, dep_root, target_doc, existing_id)
                {
                    cands.push(mapped);
                }
            }
        }
        cand_lists.push(cands);
    }

    let mut cursor: Vec<usize> = vec![0; dep_roots.len()];
    let mut chosen: Vec<Option<usize>> = vec![None; dep_roots.len()];

    let pick_next = |idx: usize,
                     cursor: &mut [usize],
                     chosen: &[Option<usize>],
                     cand_lists: &[Vec<ReusedSubtree>]|
     -> Option<usize> {
        let mut used_s_nodes: HashMap<Guid, Guid> = HashMap::new();
        let mut used_d_nodes: HashMap<Guid, Guid> = HashMap::new();
        let mut used_s_defs: HashMap<Guid, Guid> = HashMap::new();
        let mut used_d_defs: HashMap<Guid, Guid> = HashMap::new();
        for (other, &opt_c) in chosen.iter().enumerate() {
            if other == idx {
                continue;
            }
            if let Some(c) = opt_c {
                for &(sn, dn) in &cand_lists[other][c].nodes {
                    used_s_nodes.insert(sn, dn);
                    used_d_nodes.insert(dn, sn);
                }
                for &(sd, dd) in &cand_lists[other][c].prop_defs {
                    used_s_defs.insert(sd, dd);
                    used_d_defs.insert(dd, sd);
                }
            }
        }
        while cursor[idx] < cand_lists[idx].len() {
            let c = cursor[idx];
            cursor[idx] += 1;
            let nodes_ok = cand_lists[idx][c].nodes.iter().all(|&(sn, dn)| {
                used_s_nodes.get(&sn).is_none_or(|&prev| prev == dn)
                    && used_d_nodes.get(&dn).is_none_or(|&prev| prev == sn)
            });
            let defs_ok = cand_lists[idx][c].prop_defs.iter().all(|&(sd, dd)| {
                used_s_defs.get(&sd).is_none_or(|&prev| prev == dd)
                    && used_d_defs.get(&dd).is_none_or(|&prev| prev == sd)
            });
            if nodes_ok && defs_ok {
                return Some(c);
            }
        }
        None
    };

    for i in 0..dep_roots.len() {
        chosen[i] = pick_next(i, &mut cursor, &chosen, &cand_lists);
    }

    loop {
        let mut node_map: HashMap<Guid, Guid> = HashMap::new();
        let mut prop_map: HashMap<Guid, Guid> = HashMap::new();
        for (i, &opt_c) in chosen.iter().enumerate() {
            if let Some(c) = opt_c {
                for &(s, d) in &cand_lists[i][c].nodes {
                    node_map.insert(s, d);
                }
                for &(sd, dd) in &cand_lists[i][c].prop_defs {
                    prop_map.insert(sd, dd);
                }
            }
        }

        let dep_ctx = ReuseDepCtx {
            src_doc,
            target_doc,
            src_payload_nodes: &src_payload_nodes,
            src_payload_prop_defs: &src_payload_prop_defs,
            src_defs: &src_defs,
            src_known_guids: &src_known_guids,
            node_map: &node_map,
            prop_map: &prop_map,
        };

        let mut changed = false;
        for i in 0..dep_roots.len() {
            let Some(c) = chosen[i] else { continue };
            let compatible = cand_lists[i][c]
                .nodes
                .iter()
                .all(|&(s_id, d_id)| reused_node_deps_compatible(&dep_ctx, s_id, d_id));
            if !compatible {
                chosen[i] = pick_next(i, &mut cursor, &chosen, &cand_lists);
                changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }

    cand_lists
        .into_iter()
        .zip(chosen)
        .map(|(mut cands, opt_c)| opt_c.map(|c| cands.swap_remove(c)))
        .collect()
}

struct ReuseDepCtx<'a> {
    src_doc: &'a Document,
    target_doc: &'a Document,
    src_payload_nodes: &'a HashSet<Guid>,
    src_payload_prop_defs: &'a HashSet<Guid>,
    src_defs: &'a OnceCell<Arc<Definitions>>,
    src_known_guids: &'a OnceCell<HashSet<Guid>>,
    node_map: &'a HashMap<Guid, Guid>,
    prop_map: &'a HashMap<Guid, Guid>,
}

impl ReuseDepCtx<'_> {
    fn defs(&self) -> &Arc<Definitions> {
        self.src_defs
            .get_or_init(|| Arc::new(definitions(self.src_doc)))
    }

    fn known_guids(&self) -> &HashSet<Guid> {
        self.src_known_guids.get_or_init(|| {
            let mut set = HashSet::with_capacity(self.src_doc.nodes.len() * 2);
            for n in &self.src_doc.nodes {
                set.insert(n.id);
                if let Some(k) = explicit_override_key(n) {
                    set.insert(k);
                }
            }
            set
        })
    }
}

fn map_dep_guid(
    g: Guid,
    src_payload_nodes: &HashSet<Guid>,
    node_map: &HashMap<Guid, Guid>,
) -> Option<Guid> {
    if src_payload_nodes.contains(&g) {
        node_map.get(&g).copied()
    } else {
        Some(g)
    }
}

fn map_dep_prop_def(
    id: Guid,
    src_payload_prop_defs: &HashSet<Guid>,
    prop_map: &HashMap<Guid, Guid>,
) -> Option<Guid> {
    if src_payload_prop_defs.contains(&id) {
        prop_map.get(&id).copied()
    } else {
        Some(id)
    }
}

fn dep_guid_matches(
    s_guid: Option<Guid>,
    d_guid: Option<Guid>,
    src_payload_nodes: &HashSet<Guid>,
    node_map: &HashMap<Guid, Guid>,
) -> bool {
    match (s_guid, d_guid) {
        (Some(sg), Some(dg)) => map_dep_guid(sg, src_payload_nodes, node_map) == Some(dg),
        (None, None) => true,
        _ => false,
    }
}
