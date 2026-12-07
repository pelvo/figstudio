//! Nested instance, property, and override-list dependency checks for reused masters.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};

use crate::resolve::{
    MAX_INSTANCE_DEPTH, Overrides, bindings, find_override_child, property_value, symbol_id,
};
use crate::{Guid, Obj, Val};

use super::super::{enclosing_symbol_ancestor, stub_symbol_node};
use super::style_var::{reused_style_var_deps_compatible, val_has_style_or_var_dep_ref};
use super::{ReuseDepCtx, dep_guid_matches, map_dep_prop_def};

/// Conservatively checks that no other node-domain GUID inside `s_val` points to a payload node
/// that is being freshly copied (i.e., in `src_payload_nodes` but absent from `node_map`).
fn all_payload_node_refs_reused(ctx: &ReuseDepCtx<'_>, val: &Val, is_root: bool) -> bool {
    match val.view() {
        Val::Guid(g) => !ctx.src_payload_nodes.contains(g) || ctx.node_map.contains_key(g),
        Val::Obj(o) => {
            if let Some(g) = val.as_guid() {
                return !ctx.src_payload_nodes.contains(&g) || ctx.node_map.contains_key(&g);
            }
            for (k, v) in o.iter() {
                if (is_root && k == "guid")
                    || matches!(
                        k,
                        "parentIndex"
                            | "overrideKey"
                            | "guidPath"
                            | "symbolOverrides"
                            | "derivedSymbolData"
                            | "componentPropDefs"
                            | "componentPropRefs"
                            | "componentPropAssignments"
                            | "propRefValue"
                            | "propDefId"
                            | "modeID"
                            | "variableModeID"
                            | "variableSetDefaultModeID"
                            | "variableSetModes"
                    )
                {
                    continue;
                }
                if !all_payload_node_refs_reused(ctx, v, false) {
                    return false;
                }
            }
            true
        }
        Val::Arr(items) => items
            .iter()
            .all(|item| all_payload_node_refs_reused(ctx, item, false)),
        _ => true,
    }
}

pub(super) fn reused_node_deps_compatible(ctx: &ReuseDepCtx<'_>, s_id: Guid, d_id: Guid) -> bool {
    let (Some(s_node), Some(d_node)) = (ctx.src_doc.node(s_id), ctx.target_doc.node(d_id)) else {
        return false;
    };
    if !reused_val_deps_compatible(ctx, &s_node.data, &d_node.data) {
        return false;
    }

    // Check child property bindings against the global `src_payload_prop_defs` + `prop_map`.
    let s_binds = bindings(&s_node.data);
    let d_binds = bindings(&d_node.data);
    if s_binds.len() != d_binds.len() {
        return false;
    }
    for (field, s_ref) in s_binds {
        let Some(d_ref) = d_binds
            .iter()
            .find_map(|&(df, dr)| (df == field).then_some(dr))
        else {
            return false;
        };
        if map_dep_prop_def(s_ref, ctx.src_payload_prop_defs, ctx.prop_map) != Some(d_ref) {
            return false;
        }
    }

    // Check `componentPropDefs` swap defaults and `parentPropDefId` links (paired by global
    // `prop_map` so cross-dependency or visible-scene owners cannot bypass verification).
    let mut d_defs: HashMap<Guid, &Val> = HashMap::new();
    for d_def in d_node
        .data
        .get("componentPropDefs")
        .map(Val::items)
        .unwrap_or_default()
    {
        if let Some(did) = d_def.get("id").and_then(Val::as_guid) {
            d_defs.insert(did, d_def);
        }
    }
    for s_def in s_node
        .data
        .get("componentPropDefs")
        .map(Val::items)
        .unwrap_or_default()
    {
        let Some(sid) = s_def.get("id").and_then(Val::as_guid) else {
            continue;
        };
        let Some(did) = map_dep_prop_def(sid, ctx.src_payload_prop_defs, ctx.prop_map) else {
            return false;
        };
        let Some(&d_def) = d_defs.get(&did) else {
            return false;
        };
        match (
            s_def.get("parentPropDefId").and_then(Val::as_guid),
            d_def.get("parentPropDefId").and_then(Val::as_guid),
        ) {
            (Some(sp), Some(dp)) => {
                if map_dep_prop_def(sp, ctx.src_payload_prop_defs, ctx.prop_map) != Some(dp) {
                    return false;
                }
            }
            (None, None) => {}
            _ => return false,
        }
        let s_sym = property_value(s_def, "initialValue").and_then(|v| v.as_guid());
        let d_sym = property_value(d_def, "initialValue").and_then(|v| v.as_guid());
        if !dep_guid_matches(s_sym, d_sym, ctx.src_payload_nodes, ctx.node_map) {
            return false;
        }
    }

    // Check nested override lists on nested INSTANCE nodes inside the master.
    let s_ovs = s_node
        .data
        .path(&["symbolData", "symbolOverrides"])
        .map(Val::items)
        .unwrap_or_default();
    let d_ovs = d_node
        .data
        .path(&["symbolData", "symbolOverrides"])
        .map(Val::items)
        .unwrap_or_default();
    let s_der = s_node
        .data
        .get("derivedSymbolData")
        .map(Val::items)
        .unwrap_or_default();
    let d_der = d_node
        .data
        .get("derivedSymbolData")
        .map(Val::items)
        .unwrap_or_default();

    let s_ovs_has_deps = s_ovs.iter().any(|v| val_has_dep_ref(v, 0));
    let d_ovs_has_deps = d_ovs.iter().any(|v| val_has_dep_ref(v, 0));
    let s_der_has_deps = s_der.iter().any(|v| val_has_dep_ref(v, 0));
    let d_der_has_deps = d_der.iter().any(|v| val_has_dep_ref(v, 0));
    if !(s_ovs_has_deps || d_ovs_has_deps || s_der_has_deps || d_der_has_deps) {
        return true;
    }
    if s_ovs_has_deps != d_ovs_has_deps || s_der_has_deps != d_der_has_deps {
        return false;
    }

    let mut overrides = Overrides::new(ctx.defs().clone());
    let resolved_s = if let Some(enc) = enclosing_symbol_ancestor(ctx.src_doc, s_node.id) {
        // Push enclosing SYMBOL's `componentPropDefs` defaults so `s_node`'s effective master
        // observes `OVERRIDDEN_SYMBOL_ID` property bindings, then leave cleanly.
        overrides.enter(enc, &Val::Obj(Obj::new()), &[]);
        let res = overrides.resolve(ctx.src_doc, s_node, &[]).into_owned();
        overrides.leave();
        res
    } else {
        s_node.data.clone().into_owned()
    };
    let Some(m0) = symbol_id(&resolved_s) else {
        return false;
    };
    let root_scope = if let Some(sym0) = ctx.src_doc.node(m0) {
        if !overrides.can_enter(sym0.id) {
            return false;
        }
        overrides.enter(sym0, &resolved_s, &[]);
        PathScope::InDoc(sym0.id)
    } else if let Some(stub) = stub_symbol_node(m0)
        && overrides.can_enter(stub.id)
    {
        overrides.enter(&stub, &resolved_s, &[]);
        PathScope::External
    } else {
        return false;
    };

    let cursor = OverrideCursor {
        base: &[],
        scope: root_scope,
        depth: 0,
    };
    if s_ovs_has_deps
        && !reused_override_list_deps_compatible(ctx, &mut overrides, &cursor, s_ovs, d_ovs)
    {
        return false;
    }
    if s_der_has_deps
        && !reused_override_list_deps_compatible(ctx, &mut overrides, &cursor, s_der, d_der)
    {
        return false;
    }
    true
}

fn reused_val_deps_compatible(ctx: &ReuseDepCtx<'_>, s_val: &Val, d_val: &Val) -> bool {
    if !dep_guid_matches(
        s_val
            .path(&["symbolData", "symbolID"])
            .and_then(Val::as_guid),
        d_val
            .path(&["symbolData", "symbolID"])
            .and_then(Val::as_guid),
        ctx.src_payload_nodes,
        ctx.node_map,
    ) {
        return false;
    }
    if !dep_guid_matches(
        s_val.get("overriddenSymbolID").and_then(Val::as_guid),
        d_val.get("overriddenSymbolID").and_then(Val::as_guid),
        ctx.src_payload_nodes,
        ctx.node_map,
    ) {
        return false;
    }
    if !reused_style_var_deps_compatible(ctx, s_val, d_val) {
        return false;
    }
    if !all_payload_node_refs_reused(ctx, s_val, true) {
        return false;
    }
    let collect_assigns = |val: &Val| -> HashMap<Guid, Option<Guid>> {
        let mut map: HashMap<Guid, Option<Guid>> = HashMap::new();
        for a in val
            .get("componentPropAssignments")
            .map(Val::items)
            .unwrap_or_default()
        {
            if let Some(id) = a.get("defID").and_then(Val::as_guid) {
                let value = property_value(a, "value");
                let sym = value.as_ref().and_then(Val::as_guid);
                if value.is_some() || !map.contains_key(&id) {
                    map.insert(id, sym);
                }
            }
        }
        map
    };

    let s_assigns = collect_assigns(s_val);
    let d_assigns = collect_assigns(d_val);
    if s_assigns.len() != d_assigns.len() {
        return false;
    }
    let mut matched_d_assigns: HashSet<Guid> = HashSet::with_capacity(s_assigns.len());
    for (sid, s_sym) in s_assigns {
        let Some(did) = map_dep_prop_def(sid, ctx.src_payload_prop_defs, ctx.prop_map) else {
            return false;
        };
        let Some(&d_sym) = d_assigns.get(&did) else {
            return false;
        };
        if !dep_guid_matches(s_sym, d_sym, ctx.src_payload_nodes, ctx.node_map) {
            return false;
        }
        matched_d_assigns.insert(did);
    }
    matched_d_assigns.len() == d_assigns.len()
}

fn val_has_dep_ref(v: &Val, depth: usize) -> bool {
    if v.get("overriddenSymbolID").and_then(Val::as_guid).is_some()
        || v.path(&["symbolData", "symbolID"])
            .and_then(Val::as_guid)
            .is_some()
        || v.get("componentPropAssignments")
            .map(Val::items)
            .unwrap_or_default()
            .iter()
            .any(|a| a.get("defID").and_then(Val::as_guid).is_some())
        || val_has_style_or_var_dep_ref(v)
    {
        return true;
    }
    if depth >= MAX_INSTANCE_DEPTH {
        // Conservatively treat excessively deep nested override lists as dep-bearing so we never
        // silently skip nested swaps/styles/variables beyond the recursion cap.
        return v
            .path(&["symbolData", "symbolOverrides"])
            .is_some_and(|l| !l.items().is_empty())
            || v.get("derivedSymbolData")
                .is_some_and(|l| !l.items().is_empty());
    }
    v.path(&["symbolData", "symbolOverrides"])
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .any(|ov| val_has_dep_ref(ov, depth + 1))
        || v.get("derivedSymbolData")
            .map(Val::items)
            .unwrap_or_default()
            .iter()
            .any(|ov| val_has_dep_ref(ov, depth + 1))
}

fn extract_guid_path(entry: &Val) -> Option<Vec<Guid>> {
    let raw_guids = match entry.path(&["guidPath", "guids"])?.view() {
        Val::Arr(items) => items,
        _ => return None,
    };
    if raw_guids.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(raw_guids.len());
    for item in raw_guids {
        out.push(item.as_guid()?);
    }
    Some(out)
}

#[derive(Clone, Copy, Debug)]
enum PathScope {
    /// Walking inside an in-document master (`src_doc.node(m).is_some()`).
    InDoc(Guid),
    /// Walking inside an external master absent from `src_doc`.
    External,
    /// Encountered an unresolvable/stale segment inside an in-document master.
    Stale,
}

#[derive(Clone, Copy, Debug)]
struct OverrideCursor<'a> {
    base: &'a [Guid],
    scope: PathScope,
    depth: usize,
}

#[derive(Clone, Copy, Debug)]
enum ExpectedSegment {
    /// Canonical destination segment: explicit `overrideKey`, unkeyed node `id` remapped to
    /// `d_child.override_key()`, or literal external/stale segment.
    Exact(Guid),
    /// Source addressed `s_child` by raw `s_child.id != s_child.override_key()`: matches
    /// canonical `d_child.override_key()` (matching `build_guid_remap`) or unshadowed `d_child.id`.
    CanonicalOrRaw { canonical: Guid, raw: Option<Guid> },
}

impl ExpectedSegment {
    fn has_raw_alt(self) -> bool {
        matches!(self, Self::CanonicalOrRaw { raw: Some(_), .. })
    }

    fn canonical_guid(self) -> Guid {
        match self {
            Self::Exact(g) | Self::CanonicalOrRaw { canonical: g, .. } => g,
        }
    }

    fn raw_preferred_guid(self) -> Guid {
        match self {
            Self::Exact(g) => g,
            Self::CanonicalOrRaw { canonical, raw } => raw.unwrap_or(canonical),
        }
    }

    fn matches_any(self, d: Guid) -> bool {
        match self {
            Self::Exact(g) => d == g,
            Self::CanonicalOrRaw { canonical, raw } => d == canonical || raw == Some(d),
        }
    }
}

fn path_matches_any(expected: &[ExpectedSegment], d_path: &[Guid]) -> bool {
    expected.len() == d_path.len() && expected.iter().zip(d_path).all(|(&e, &d)| e.matches_any(d))
}

/// Resolves `guids` segment-by-segment in per-master scope on the live [`Overrides`] stack,
/// producing the remapped destination `ExpectedSegment` path and entering intermediate (and, when
/// `need_enter_last`, final) nested instances onto `overrides`. Returns `None` without leaking any
/// pushed frames on any unmapped/unreused/broken segment.
fn resolve_override_entry_path(
    ctx: &ReuseDepCtx<'_>,
    overrides: &mut Overrides,
    cursor: &OverrideCursor<'_>,
    guids: &[Guid],
    need_enter_last: bool,
) -> Option<(Vec<ExpectedSegment>, PathScope, Vec<Guid>, usize)> {
    let mut entered = 0usize;
    let res = (|| -> Option<(Vec<ExpectedSegment>, PathScope, Vec<Guid>)> {
        let mut scope = cursor.scope;
        let mut prefix = cursor.base.to_vec();
        let mut expected = Vec::with_capacity(guids.len());

        for (idx, &k) in guids.iter().enumerate() {
            let need_enter = idx + 1 < guids.len() || need_enter_last;
            match scope {
                PathScope::InDoc(cur_master) => {
                    if let Some(s_child) = find_override_child(ctx.src_doc, cur_master, k) {
                        let &d_child_id = ctx.node_map.get(&s_child.id)?;
                        let d_child = ctx.target_doc.node(d_child_id)?;
                        let s_key = s_child.override_key();
                        let d_key = d_child.override_key();

                        let seg = if k == s_key {
                            ExpectedSegment::Exact(d_key)
                        } else {
                            let unshadowed_raw = d_child.id != d_key
                                && ctx
                                    .node_map
                                    .get(&cur_master)
                                    .copied()
                                    .and_then(|dm| {
                                        find_override_child(ctx.target_doc, dm, d_child.id)
                                    })
                                    .is_some_and(|n| n.id == d_child.id);
                            ExpectedSegment::CanonicalOrRaw {
                                canonical: d_key,
                                raw: unshadowed_raw.then_some(d_child.id),
                            }
                        };
                        expected.push(seg);

                        let active_seg = if k != s_key {
                            let mut raw_try = prefix.clone();
                            raw_try.push(k);
                            if !overrides.matches(&raw_try).is_empty() {
                                k
                            } else {
                                s_key
                            }
                        } else {
                            s_key
                        };
                        prefix.push(active_seg);

                        if !need_enter {
                            continue;
                        }
                        if s_child.kind != "INSTANCE" {
                            return None;
                        }
                        let resolved = overrides
                            .resolve(ctx.src_doc, s_child, &prefix)
                            .into_owned();
                        let next_master = symbol_id(&resolved)?;
                        if let Some(nsym) = ctx.src_doc.node(next_master) {
                            if !overrides.can_enter(nsym.id) {
                                return None;
                            }
                            overrides.enter(nsym, &resolved, &prefix);
                            entered += 1;
                            scope = PathScope::InDoc(nsym.id);
                        } else if let Some(stub) = stub_symbol_node(next_master)
                            && overrides.can_enter(stub.id)
                        {
                            overrides.enter(&stub, &resolved, &prefix);
                            entered += 1;
                            scope = PathScope::External;
                        } else {
                            return None;
                        }
                    } else {
                        // Missing segment inside an in-document master: only allow literal
                        // stale-to-stale match when `k` is unknown to `src_doc` and does not
                        // match any layer of the paired destination master.
                        if ctx.known_guids().contains(&k) {
                            return None;
                        }
                        let d_master = ctx.node_map.get(&cur_master).copied()?;
                        if find_override_child(ctx.target_doc, d_master, k).is_some() {
                            return None;
                        }
                        expected.push(ExpectedSegment::Exact(k));
                        prefix.push(k);
                        scope = PathScope::Stale;
                    }
                }
                PathScope::External => {
                    expected.push(ExpectedSegment::Exact(k));
                    prefix.push(k);
                    if !need_enter {
                        continue;
                    }
                    let matches = overrides.matches(&prefix);
                    let mut merged = Val::Obj(Obj::new());
                    for p in &matches {
                        merged = merged.merged(&p.data);
                    }
                    if let Some(nm) = symbol_id(&merged) {
                        if let Some(nsym) = ctx.src_doc.node(nm) {
                            if !overrides.can_enter(nsym.id) {
                                return None;
                            }
                            overrides.enter(nsym, &merged, &prefix);
                            entered += 1;
                            scope = PathScope::InDoc(nsym.id);
                        } else if let Some(stub) = stub_symbol_node(nm)
                            && overrides.can_enter(stub.id)
                        {
                            overrides.enter(&stub, &merged, &prefix);
                            entered += 1;
                            scope = PathScope::External;
                        } else {
                            return None;
                        }
                    }
                }
                PathScope::Stale => {
                    if ctx.known_guids().contains(&k) {
                        return None;
                    }
                    expected.push(ExpectedSegment::Exact(k));
                    prefix.push(k);
                }
            }
        }

        Some((expected, scope, prefix))
    })();

    match res {
        Some((expected, scope, prefix)) => Some((expected, scope, prefix, entered)),
        None => {
            for _ in 0..entered {
                overrides.leave();
            }
            None
        }
    }
}

struct SrcOverrideEntry<'a> {
    val: &'a Val,
    nested_ovs: &'a [Val],
    nested_der: &'a [Val],
    has_nested_swaps: bool,
    expected_path: &'a [ExpectedSegment],
    next_cursor: OverrideCursor<'a>,
}

struct DestOverrideEntry<'a> {
    val: &'a Val,
    path: &'a [Guid],
    nested_ovs: &'a [Val],
    nested_der: &'a [Val],
    has_nested_deps: Cell<Option<bool>>,
    group: usize,
}

impl DestOverrideEntry<'_> {
    fn has_nested_deps(&self, next_depth: usize) -> bool {
        if let Some(cached) = self.has_nested_deps.get() {
            return cached;
        }
        let computed = self
            .nested_ovs
            .iter()
            .any(|v| val_has_dep_ref(v, next_depth))
            || self
                .nested_der
                .iter()
                .any(|v| val_has_dep_ref(v, next_depth));
        self.has_nested_deps.set(Some(computed));
        computed
    }
}

/// Precomputed per-call destination override index.
///
/// Entries targeting different `guidPath`s commute, while duplicate entries targeting the same
/// `guidPath` merge in array order (later wins). Storing each path's indices in ascending order
/// inside `path_queues[group]` makes `path_queues[group].front() == Some(&idx)` an $O(1)$
/// single source of truth for both "unused" and "earliest unused for this path".
struct DestOverrideTable<'a> {
    entries: Vec<DestOverrideEntry<'a>>,
    path_to_group: HashMap<&'a [Guid], usize>,
    path_queues: Vec<VecDeque<usize>>,
}

fn try_match_dest_idx(
    ctx: &ReuseDepCtx<'_>,
    overrides: &mut Overrides,
    src: &SrcOverrideEntry<'_>,
    dest: &mut DestOverrideTable<'_>,
    idx: usize,
) -> bool {
    let d = &dest.entries[idx];
    if !reused_val_deps_compatible(ctx, src.val, d.val) {
        return false;
    }
    if src.has_nested_swaps != d.has_nested_deps(src.next_cursor.depth) {
        return false;
    }
    if src.has_nested_swaps {
        if src.next_cursor.depth > MAX_INSTANCE_DEPTH {
            return false;
        }
        if !reused_override_list_deps_compatible(
            ctx,
            overrides,
            &src.next_cursor,
            src.nested_ovs,
            d.nested_ovs,
        ) || !reused_override_list_deps_compatible(
            ctx,
            overrides,
            &src.next_cursor,
            src.nested_der,
            d.nested_der,
        ) {
            return false;
        }
    }
    let group = d.group;
    let popped = dest.path_queues[group].pop_front();
    debug_assert_eq!(popped, Some(idx));
    true
}

fn try_match_path(
    ctx: &ReuseDepCtx<'_>,
    overrides: &mut Overrides,
    src: &SrcOverrideEntry<'_>,
    dest: &mut DestOverrideTable<'_>,
    path: &[Guid],
) -> bool {
    let Some(&group) = dest.path_to_group.get(path) else {
        return false;
    };
    let Some(&idx) = dest.path_queues[group].front() else {
        return false;
    };
    try_match_dest_idx(ctx, overrides, src, dest, idx)
}

fn match_dest_override_entry(
    ctx: &ReuseDepCtx<'_>,
    overrides: &mut Overrides,
    src: &SrcOverrideEntry<'_>,
    dest: &mut DestOverrideTable<'_>,
) -> bool {
    let raw_alt_count = src
        .expected_path
        .iter()
        .filter(|seg| seg.has_raw_alt())
        .count();
    match raw_alt_count {
        0 => {
            let exact: Vec<Guid> = src
                .expected_path
                .iter()
                .map(|seg| seg.canonical_guid())
                .collect();
            try_match_path(ctx, overrides, src, dest, &exact)
        }
        1 => {
            let raw_path: Vec<Guid> = src
                .expected_path
                .iter()
                .map(|seg| seg.raw_preferred_guid())
                .collect();
            if try_match_path(ctx, overrides, src, dest, &raw_path) {
                return true;
            }
            let canon_path: Vec<Guid> = src
                .expected_path
                .iter()
                .map(|seg| seg.canonical_guid())
                .collect();
            raw_path != canon_path && try_match_path(ctx, overrides, src, dest, &canon_path)
        }
        _ => {
            let raw_path: Vec<Guid> = src
                .expected_path
                .iter()
                .map(|seg| seg.raw_preferred_guid())
                .collect();
            if try_match_path(ctx, overrides, src, dest, &raw_path) {
                return true;
            }
            let raw_group = dest.path_to_group.get(raw_path.as_slice()).copied();
            for idx in 0..dest.entries.len() {
                let group = dest.entries[idx].group;
                if Some(group) == raw_group || dest.path_queues[group].front() != Some(&idx) {
                    continue;
                }
                if !path_matches_any(src.expected_path, dest.entries[idx].path) {
                    continue;
                }
                if try_match_dest_idx(ctx, overrides, src, dest, idx) {
                    return true;
                }
            }
            false
        }
    }
}

fn reused_override_list_deps_compatible(
    ctx: &ReuseDepCtx<'_>,
    overrides: &mut Overrides,
    cursor: &OverrideCursor<'_>,
    s_list: &[Val],
    d_list: &[Val],
) -> bool {
    let s_refs: Vec<&Val> = s_list
        .iter()
        .filter(|v| val_has_dep_ref(v, cursor.depth))
        .collect();
    let d_refs: Vec<&Val> = d_list
        .iter()
        .filter(|v| val_has_dep_ref(v, cursor.depth))
        .collect();
    if s_refs.len() != d_refs.len() {
        return false;
    }
    if s_refs.is_empty() {
        return true;
    }
    let mut d_paths = Vec::with_capacity(d_refs.len());
    for d_ov in &d_refs {
        let Some(path) = extract_guid_path(d_ov) else {
            return false;
        };
        d_paths.push(path);
    }

    let mut path_to_group: HashMap<&[Guid], usize> = HashMap::with_capacity(d_refs.len());
    let mut path_queues: Vec<VecDeque<usize>> = Vec::new();
    let mut d_entries: Vec<DestOverrideEntry<'_>> = Vec::with_capacity(d_refs.len());
    for (idx, (&d_ov, path)) in d_refs.iter().zip(&d_paths).enumerate() {
        let group = *path_to_group.entry(path.as_slice()).or_insert_with(|| {
            let g = path_queues.len();
            path_queues.push(VecDeque::new());
            g
        });
        path_queues[group].push_back(idx);
        d_entries.push(DestOverrideEntry {
            val: d_ov,
            path: path.as_slice(),
            nested_ovs: d_ov
                .path(&["symbolData", "symbolOverrides"])
                .map(Val::items)
                .unwrap_or_default(),
            nested_der: d_ov
                .get("derivedSymbolData")
                .map(Val::items)
                .unwrap_or_default(),
            has_nested_deps: Cell::new(None),
            group,
        });
    }
    let mut dest = DestOverrideTable {
        entries: d_entries,
        path_to_group,
        path_queues,
    };

    // Pair swap-bearing override entries by matching both their remapped `guidPath` (in per-master
    // scope, preserving order among duplicate entries on the same path) and their swap targets.
    let next_depth = cursor.depth + 1;
    for s_ov in s_refs {
        let Some(s_guids) = extract_guid_path(s_ov) else {
            return false;
        };
        let s_nested_ovs = s_ov
            .path(&["symbolData", "symbolOverrides"])
            .map(Val::items)
            .unwrap_or_default();
        let s_nested_der = s_ov
            .get("derivedSymbolData")
            .map(Val::items)
            .unwrap_or_default();
        let s_has_nested_deps = s_nested_ovs.iter().any(|v| val_has_dep_ref(v, next_depth))
            || s_nested_der.iter().any(|v| val_has_dep_ref(v, next_depth));
        if s_has_nested_deps && next_depth > MAX_INSTANCE_DEPTH {
            return false;
        }

        let Some((expected_path, next_scope, full_prefix, entered)) =
            resolve_override_entry_path(ctx, overrides, cursor, &s_guids, s_has_nested_deps)
        else {
            return false;
        };

        let src_entry = SrcOverrideEntry {
            val: s_ov,
            nested_ovs: s_nested_ovs,
            nested_der: s_nested_der,
            has_nested_swaps: s_has_nested_deps,
            expected_path: &expected_path,
            next_cursor: OverrideCursor {
                base: &full_prefix,
                scope: next_scope,
                depth: next_depth,
            },
        };
        let matched = match_dest_override_entry(ctx, overrides, &src_entry, &mut dest);

        for _ in 0..entered {
            overrides.leave();
        }
        if !matched {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use std::cell::OnceCell;
    use std::collections::BTreeMap;
    use std::sync::OnceLock;

    use crate::doc::Source;
    use crate::{Codec, Document, Node, intern};

    use super::*;

    fn empty_doc(nodes: Vec<Node>) -> Document {
        let mut doc = Document {
            instance: 0,
            lineage: 0,
            image_instance: 0,
            revision: 0,
            prelude: "fig-kiwi".into(),
            format_version: 0,
            file_name: None,
            nodes: Vec::new(),
            index: HashMap::new(),
            children: HashMap::new(),
            root: None,
            pages: Vec::new(),
            internal_pages: Vec::new(),
            blobs: Vec::new(),
            images: HashMap::new(),
            lazy_images: HashMap::new(),
            thumbnail: None,
            source: Source {
                schema: Vec::new(),
                codecs: vec![Codec::Deflate, Codec::Deflate],
                extra_chunks: Vec::new(),
                message_extra: BTreeMap::new(),
                had_blobs: false,
                archive_entries: None,
                lazy: false,
                lazy_identity: None,
                decoder: None,
                cached_schema: OnceLock::new(),
            },
        };
        doc.set_nodes(nodes).expect("synthetic doc must be valid");
        doc
    }

    fn make_node(
        id: Guid,
        kind: &str,
        name: &str,
        parent: Option<(Guid, &str)>,
        extra: &[(&str, Val)],
    ) -> Node {
        let mut obj = Obj::new();
        obj.insert("guid", id.to_val());
        obj.insert("type", Val::Enum(intern(kind)));
        obj.insert("name", Val::Str(name.into()));
        obj.insert("phase", Val::Enum(intern("CREATED")));
        if let Some((p, pos)) = parent {
            obj.insert(
                "parentIndex",
                Val::Obj(Obj::from([
                    ("guid", p.to_val()),
                    ("position", Val::Str(pos.into())),
                ])),
            );
        }
        for (k, v) in extra {
            obj.insert(k, v.clone());
        }
        Node::from_data(Val::Obj(obj)).expect("valid synthetic node")
    }

    fn guid_path_val(guids: &[Guid]) -> Val {
        Val::Obj(Obj::from([(
            "guids",
            Val::Arr(guids.iter().copied().map(Guid::to_val).collect()),
        )]))
    }

    fn swap_override(path: &[Guid], target_sym: Guid) -> Val {
        Val::Obj(Obj::from([
            ("guidPath", guid_path_val(path)),
            ("overriddenSymbolID", target_sym.to_val()),
        ]))
    }

    fn nested_swap_override(path: &[Guid], target_sym: Guid, nested_ovs: Vec<Val>) -> Val {
        Val::Obj(Obj::from([
            ("guidPath", guid_path_val(path)),
            ("overriddenSymbolID", target_sym.to_val()),
            (
                "symbolData",
                Val::Obj(Obj::from([("symbolOverrides", Val::Arr(nested_ovs))])),
            ),
        ]))
    }

    fn instance_extra(master: Guid, override_key: Option<Guid>) -> Vec<(&'static str, Val)> {
        let mut extra = vec![(
            "symbolData",
            Val::Obj(Obj::from([("symbolID", master.to_val())])),
        )];
        if let Some(k) = override_key {
            extra.push(("overrideKey", k.to_val()));
        }
        extra
    }

    fn run_list_check(
        src_doc: &Document,
        target_doc: &Document,
        root_master: Guid,
        node_map: &HashMap<Guid, Guid>,
        s_list: &[Val],
        d_list: &[Val],
    ) -> bool {
        let src_payload_nodes: HashSet<Guid> = node_map.keys().copied().collect();
        let src_payload_prop_defs = HashSet::new();
        let src_defs = OnceCell::new();
        let src_known_guids = OnceCell::new();
        let prop_map = HashMap::new();
        let ctx = ReuseDepCtx {
            src_doc,
            target_doc,
            src_payload_nodes: &src_payload_nodes,
            src_payload_prop_defs: &src_payload_prop_defs,
            src_defs: &src_defs,
            src_known_guids: &src_known_guids,
            node_map,
            prop_map: &prop_map,
        };
        let mut overrides = Overrides::new(ctx.defs().clone());
        let sym0 = src_doc.node(root_master).expect("root master exists");
        overrides.enter(sym0, &Val::Obj(Obj::new()), &[]);
        let cursor = OverrideCursor {
            base: &[],
            scope: PathScope::InDoc(sym0.id),
            depth: 0,
        };
        reused_override_list_deps_compatible(&ctx, &mut overrides, &cursor, s_list, d_list)
    }

    #[test]
    fn duplicate_path_order_preservation() {
        let (doc_id, page_id) = (Guid(0, 0), Guid(0, 1));
        let (s_m, s_slot1, s_slot2, s_a, s_b, s_c) = (
            Guid(1, 1),
            Guid(1, 10),
            Guid(1, 11),
            Guid(1, 20),
            Guid(1, 21),
            Guid(1, 22),
        );
        let (d_m, d_slot1, d_slot2, d_a, d_b, d_c) = (
            Guid(2, 1),
            Guid(2, 10),
            Guid(2, 11),
            Guid(2, 20),
            Guid(2, 21),
            Guid(2, 22),
        );
        let src_doc = empty_doc(vec![
            make_node(doc_id, "DOCUMENT", "Doc", None, &[]),
            make_node(page_id, "CANVAS", "Page", Some((doc_id, "!")), &[]),
            make_node(s_a, "SYMBOL", "A", Some((page_id, "!")), &[]),
            make_node(s_b, "SYMBOL", "B", Some((page_id, "\"")), &[]),
            make_node(s_c, "SYMBOL", "C", Some((page_id, "#")), &[]),
            make_node(s_m, "SYMBOL", "M", Some((page_id, "$")), &[]),
            make_node(
                s_slot1,
                "INSTANCE",
                "S1",
                Some((s_m, "!")),
                &instance_extra(s_a, None),
            ),
            make_node(
                s_slot2,
                "INSTANCE",
                "S2",
                Some((s_m, "\"")),
                &instance_extra(s_a, None),
            ),
        ]);
        let dst_doc = empty_doc(vec![
            make_node(doc_id, "DOCUMENT", "Doc", None, &[]),
            make_node(page_id, "CANVAS", "Page", Some((doc_id, "!")), &[]),
            make_node(d_a, "SYMBOL", "A", Some((page_id, "!")), &[]),
            make_node(d_b, "SYMBOL", "B", Some((page_id, "\"")), &[]),
            make_node(d_c, "SYMBOL", "C", Some((page_id, "#")), &[]),
            make_node(d_m, "SYMBOL", "M", Some((page_id, "$")), &[]),
            make_node(
                d_slot1,
                "INSTANCE",
                "S1",
                Some((d_m, "!")),
                &instance_extra(d_a, None),
            ),
            make_node(
                d_slot2,
                "INSTANCE",
                "S2",
                Some((d_m, "\"")),
                &instance_extra(d_a, None),
            ),
        ]);
        let node_map = HashMap::from([
            (s_m, d_m),
            (s_slot1, d_slot1),
            (s_slot2, d_slot2),
            (s_a, d_a),
            (s_b, d_b),
            (s_c, d_c),
        ]);

        // Duplicate entries on `slot1` commute with `slot2`, but must preserve order on `slot1`.
        let s_list = vec![
            swap_override(&[s_slot1], s_a),
            swap_override(&[s_slot2], s_c),
            swap_override(&[s_slot1], s_b),
        ];
        let d_same_order = vec![
            swap_override(&[d_slot2], d_c),
            swap_override(&[d_slot1], d_a),
            swap_override(&[d_slot1], d_b),
        ];
        let d_reversed_same_path = vec![
            swap_override(&[d_slot2], d_c),
            swap_override(&[d_slot1], d_b),
            swap_override(&[d_slot1], d_a),
        ];

        assert!(run_list_check(
            &src_doc,
            &dst_doc,
            s_m,
            &node_map,
            &s_list,
            &d_same_order
        ));
        assert!(!run_list_check(
            &src_doc,
            &dst_doc,
            s_m,
            &node_map,
            &s_list,
            &d_reversed_same_path
        ));
    }

    #[test]
    fn raw_alt_count_one_prefers_raw_and_falls_back_to_canonical_without_side_effects() {
        let (doc_id, page_id) = (Guid(0, 0), Guid(0, 1));
        let (s_m, s_slot, s_slot_key, s_a, s_b, s_inner, s_x) = (
            Guid(1, 1),
            Guid(1, 10),
            Guid(1, 90),
            Guid(1, 20),
            Guid(1, 21),
            Guid(1, 30),
            Guid(1, 40),
        );
        let (d_m, d_slot, d_slot_key, d_a, d_b, d_inner, d_x) = (
            Guid(2, 1),
            Guid(2, 10),
            Guid(2, 90),
            Guid(2, 20),
            Guid(2, 21),
            Guid(2, 30),
            Guid(2, 40),
        );
        let src_doc = empty_doc(vec![
            make_node(doc_id, "DOCUMENT", "Doc", None, &[]),
            make_node(page_id, "CANVAS", "Page", Some((doc_id, "!")), &[]),
            make_node(s_x, "SYMBOL", "X", Some((page_id, "!")), &[]),
            make_node(s_a, "SYMBOL", "A", Some((page_id, "\"")), &[]),
            make_node(
                s_inner,
                "INSTANCE",
                "Inner",
                Some((s_a, "!")),
                &instance_extra(s_x, None),
            ),
            make_node(s_b, "SYMBOL", "B", Some((page_id, "#")), &[]),
            make_node(s_m, "SYMBOL", "M", Some((page_id, "$")), &[]),
            make_node(
                s_slot,
                "INSTANCE",
                "Slot",
                Some((s_m, "!")),
                &instance_extra(s_a, Some(s_slot_key)),
            ),
        ]);
        let dst_doc = empty_doc(vec![
            make_node(doc_id, "DOCUMENT", "Doc", None, &[]),
            make_node(page_id, "CANVAS", "Page", Some((doc_id, "!")), &[]),
            make_node(d_x, "SYMBOL", "X", Some((page_id, "!")), &[]),
            make_node(d_a, "SYMBOL", "A", Some((page_id, "\"")), &[]),
            make_node(
                d_inner,
                "INSTANCE",
                "Inner",
                Some((d_a, "!")),
                &instance_extra(d_x, None),
            ),
            make_node(d_b, "SYMBOL", "B", Some((page_id, "#")), &[]),
            make_node(d_m, "SYMBOL", "M", Some((page_id, "$")), &[]),
            make_node(
                d_slot,
                "INSTANCE",
                "Slot",
                Some((d_m, "!")),
                &instance_extra(d_a, Some(d_slot_key)),
            ),
        ]);
        let node_map = HashMap::from([
            (s_m, d_m),
            (s_slot, d_slot),
            (s_a, d_a),
            (s_b, d_b),
            (s_inner, d_inner),
            (s_x, d_x),
        ]);

        // Case A: Pass 1 (raw `d_slot`) fails on `s_list[0]` without popping `d_list[0]`,
        // Pass 2 matches canonical `d_slot_key` (`d_list[1]`), and `s_list[1]` then matches
        // `d_list[0]` via Pass 1.
        let s_fallback = vec![
            nested_swap_override(&[s_slot], s_a, vec![swap_override(&[s_inner], s_x)]),
            swap_override(&[s_slot], s_b),
        ];
        let d_fallback = vec![
            swap_override(&[d_slot], d_b),
            nested_swap_override(&[d_slot_key], d_a, vec![swap_override(&[d_inner], d_x)]),
        ];
        assert!(run_list_check(
            &src_doc,
            &dst_doc,
            s_m,
            &node_map,
            &s_fallback,
            &d_fallback
        ));

        // Case B: Pass 1 prefers raw `d_slot` even when canonical `d_slot_key` appears earlier
        // in `d_list`, leaving the canonical entry free for the second source entry.
        let s_raw_pref = vec![
            swap_override(&[s_slot], s_a),
            swap_override(&[s_slot_key], s_a),
        ];
        let d_raw_pref = vec![
            swap_override(&[d_slot_key], d_a),
            swap_override(&[d_slot], d_a),
        ];
        assert!(run_list_check(
            &src_doc,
            &dst_doc,
            s_m,
            &node_map,
            &s_raw_pref,
            &d_raw_pref
        ));
    }

    #[test]
    fn raw_alt_count_two_or_more_preserves_ascending_idx_tie_breaking() {
        let (doc_id, page_id) = (Guid(0, 0), Guid(0, 1));
        let (s_m0, s_m1, s_m2, s_i1, s_k1, s_i2, s_k2, s_a) = (
            Guid(1, 1),
            Guid(1, 2),
            Guid(1, 3),
            Guid(1, 10),
            Guid(1, 90),
            Guid(1, 11),
            Guid(1, 91),
            Guid(1, 20),
        );
        let (d_m0, d_m1, d_m2, d_i1, d_k1, d_i2, d_k2, d_a) = (
            Guid(2, 1),
            Guid(2, 2),
            Guid(2, 3),
            Guid(2, 10),
            Guid(2, 90),
            Guid(2, 11),
            Guid(2, 91),
            Guid(2, 20),
        );
        let src_doc = empty_doc(vec![
            make_node(doc_id, "DOCUMENT", "Doc", None, &[]),
            make_node(page_id, "CANVAS", "Page", Some((doc_id, "!")), &[]),
            make_node(s_a, "SYMBOL", "A", Some((page_id, "!")), &[]),
            make_node(s_m2, "SYMBOL", "M2", Some((page_id, "\"")), &[]),
            make_node(s_m1, "SYMBOL", "M1", Some((page_id, "#")), &[]),
            make_node(
                s_i2,
                "INSTANCE",
                "I2",
                Some((s_m1, "!")),
                &instance_extra(s_m2, Some(s_k2)),
            ),
            make_node(s_m0, "SYMBOL", "M0", Some((page_id, "$")), &[]),
            make_node(
                s_i1,
                "INSTANCE",
                "I1",
                Some((s_m0, "!")),
                &instance_extra(s_m1, Some(s_k1)),
            ),
        ]);
        let dst_doc = empty_doc(vec![
            make_node(doc_id, "DOCUMENT", "Doc", None, &[]),
            make_node(page_id, "CANVAS", "Page", Some((doc_id, "!")), &[]),
            make_node(d_a, "SYMBOL", "A", Some((page_id, "!")), &[]),
            make_node(d_m2, "SYMBOL", "M2", Some((page_id, "\"")), &[]),
            make_node(d_m1, "SYMBOL", "M1", Some((page_id, "#")), &[]),
            make_node(
                d_i2,
                "INSTANCE",
                "I2",
                Some((d_m1, "!")),
                &instance_extra(d_m2, Some(d_k2)),
            ),
            make_node(d_m0, "SYMBOL", "M0", Some((page_id, "$")), &[]),
            make_node(
                d_i1,
                "INSTANCE",
                "I1",
                Some((d_m0, "!")),
                &instance_extra(d_m1, Some(d_k1)),
            ),
        ]);
        let node_map = HashMap::from([
            (s_m0, d_m0),
            (s_m1, d_m1),
            (s_m2, d_m2),
            (s_i1, d_i1),
            (s_i2, d_i2),
            (s_a, d_a),
        ]);

        // `s_list[0]` has 2 raw alternatives (`[s_i1, s_i2]`); `s_list[1]` requires canonical
        // first segment (`[s_k1, s_i2]`), matching only `[d_k1, d_i2]` (or `[d_k1, d_k2]`).
        let s_list = vec![
            swap_override(&[s_i1, s_i2], s_a),
            swap_override(&[s_k1, s_i2], s_a),
        ];

        // When `[d_i1, d_k2]` is at idx=0 and `[d_k1, d_i2]` is at idx=1, Pass 2's ascending-idx
        // scan consumes idx=0 for `s_list[0]`, leaving idx=1 for `s_list[1]`.
        let d_idx0_leaves_match = vec![
            swap_override(&[d_i1, d_k2], d_a),
            swap_override(&[d_k1, d_i2], d_a),
        ];
        assert!(run_list_check(
            &src_doc,
            &dst_doc,
            s_m0,
            &node_map,
            &s_list,
            &d_idx0_leaves_match
        ));

        // Reversing `d_list` places `[d_k1, d_i2]` at idx=0: ascending-idx tie-breaking consumes
        // idx=0 for `s_list[0]`, leaving `[d_i1, d_k2]` which cannot match `s_list[1]`.
        let d_idx0_steals_match = vec![
            swap_override(&[d_k1, d_i2], d_a),
            swap_override(&[d_i1, d_k2], d_a),
        ];
        assert!(!run_list_check(
            &src_doc,
            &dst_doc,
            s_m0,
            &node_map,
            &s_list,
            &d_idx0_steals_match
        ));

        // When all-raw `[d_i1, d_i2]` is present at idx=1, Pass 1 takes it before Pass 2 sees
        // `[d_k1, d_k2]` at idx=0, leaving idx=0 available for `s_list[1]`.
        let d_pass1_all_raw = vec![
            swap_override(&[d_k1, d_k2], d_a),
            swap_override(&[d_i1, d_i2], d_a),
        ];
        assert!(run_list_check(
            &src_doc,
            &dst_doc,
            s_m0,
            &node_map,
            &s_list,
            &d_pass1_all_raw
        ));

        // When Pass 1 all-raw `[d_i1, d_i2]` fails compatibility (different swap target), it
        // must remain unpopped so Pass 2 matches `[d_i1, d_k2]` and a subsequent source entry
        // can still match `[d_i1, d_i2]`.
        let s_pass1_fail = vec![
            swap_override(&[s_i1, s_i2], s_a),
            swap_override(&[s_i1, s_i2], s_m2),
        ];
        let d_pass1_fail = vec![
            swap_override(&[d_i1, d_i2], d_m2),
            swap_override(&[d_i1, d_k2], d_a),
        ];
        assert!(run_list_check(
            &src_doc,
            &dst_doc,
            s_m0,
            &node_map,
            &s_pass1_fail,
            &d_pass1_fail
        ));
    }

    #[test]
    fn large_nested_swap_list_completes_quickly() {
        const COUNT: u32 = 200;
        let (doc_id, page_id) = (Guid(0, 0), Guid(0, 1));
        let (s_m, s_inner_m, s_inner_slot, s_target, s_other) =
            (Guid(1, 1), Guid(1, 2), Guid(1, 3), Guid(1, 4), Guid(1, 5));
        let (d_m, d_inner_m, d_inner_slot, d_target, d_other) =
            (Guid(2, 1), Guid(2, 2), Guid(2, 3), Guid(2, 4), Guid(2, 5));

        let mut src_nodes = vec![
            make_node(doc_id, "DOCUMENT", "Doc", None, &[]),
            make_node(page_id, "CANVAS", "Page", Some((doc_id, "!")), &[]),
            make_node(s_target, "SYMBOL", "Target", Some((page_id, "!")), &[]),
            make_node(s_other, "SYMBOL", "Other", Some((page_id, "\"")), &[]),
            make_node(s_inner_m, "SYMBOL", "InnerM", Some((page_id, "#")), &[]),
            make_node(
                s_inner_slot,
                "INSTANCE",
                "InnerSlot",
                Some((s_inner_m, "!")),
                &instance_extra(s_target, None),
            ),
            make_node(s_m, "SYMBOL", "OuterM", Some((page_id, "$")), &[]),
        ];
        let mut dst_nodes = vec![
            make_node(doc_id, "DOCUMENT", "Doc", None, &[]),
            make_node(page_id, "CANVAS", "Page", Some((doc_id, "!")), &[]),
            make_node(d_target, "SYMBOL", "Target", Some((page_id, "!")), &[]),
            make_node(d_other, "SYMBOL", "Other", Some((page_id, "\"")), &[]),
            make_node(d_inner_m, "SYMBOL", "InnerM", Some((page_id, "#")), &[]),
            make_node(
                d_inner_slot,
                "INSTANCE",
                "InnerSlot",
                Some((d_inner_m, "!")),
                &instance_extra(d_target, None),
            ),
            make_node(d_m, "SYMBOL", "OuterM", Some((page_id, "$")), &[]),
        ];
        let mut node_map = HashMap::from([
            (s_m, d_m),
            (s_inner_m, d_inner_m),
            (s_inner_slot, d_inner_slot),
            (s_target, d_target),
            (s_other, d_other),
        ]);

        let mut s_list = Vec::with_capacity(COUNT as usize);
        let mut d_list = Vec::with_capacity(COUNT as usize);
        for i in 0..COUNT {
            let s_slot = Guid(1, 100 + i);
            let d_slot = Guid(2, 100 + i);
            let pos = format!("a{i:04}");
            src_nodes.push(make_node(
                s_slot,
                "INSTANCE",
                &format!("Slot{i}"),
                Some((s_m, &pos)),
                &instance_extra(s_inner_m, None),
            ));
            dst_nodes.push(make_node(
                d_slot,
                "INSTANCE",
                &format!("Slot{i}"),
                Some((d_m, &pos)),
                &instance_extra(d_inner_m, None),
            ));
            node_map.insert(s_slot, d_slot);
            s_list.push(nested_swap_override(
                &[s_slot],
                s_inner_m,
                vec![swap_override(&[s_inner_slot], s_target)],
            ));
            d_list.push(nested_swap_override(
                &[d_slot],
                d_inner_m,
                vec![swap_override(&[d_inner_slot], d_target)],
            ));
        }
        // Reverse `d_list` so a linear scan would walk O(N^2) entries on every lookup.
        d_list.reverse();

        let src_doc = empty_doc(src_nodes);
        let dst_doc = empty_doc(dst_nodes);
        assert!(run_list_check(
            &src_doc, &dst_doc, s_m, &node_map, &s_list, &d_list
        ));

        // Mutating one nested swap must be detected and rejected.
        d_list[COUNT as usize / 2] = nested_swap_override(
            &[Guid(2, 100 + (COUNT - 1 - COUNT / 2))],
            d_inner_m,
            vec![swap_override(&[d_inner_slot], d_other)],
        );
        assert!(!run_list_check(
            &src_doc, &dst_doc, s_m, &node_map, &s_list, &d_list
        ));
    }
}
