//! Master-scoped GUID and property-definition remapping during duplication and paste.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::resolve::{
    Definitions, Overrides, Patch, PropertyOrigin, SymbolOrigin, find_override_child,
    property_value, symbol_id,
};
use crate::{Document, Guid, Node, Obj, Val};

use super::{enclosing_symbol_ancestor, explicit_override_key, stub_symbol_node};

fn remap_single_guid(val: &mut Val, map: &HashMap<Guid, Guid>) {
    val.settle();
    match val {
        Val::Guid(g) => {
            if let Some(&new_g) = map.get(g) {
                *g = new_g;
            }
        }
        Val::Obj(o) => {
            if let Some(g) = o
                .get("sessionID")
                .zip(o.get("localID"))
                .and_then(|(s, l)| Some(Guid(s.as_u32()?, l.as_u32()?)))
                && let Some(&new_g) = map.get(&g)
            {
                *val = new_g.to_val();
            }
        }
        _ => {}
    }
}

/// Remaps GUIDs inside `val` across the node and property-definition domains. `overrideKey` is
/// preserved (or stripped at the call site when pasting/duplicating into an existing `SYMBOL`),
/// and `guidPath` / `symbolOverrides` / `derivedSymbolData` on `INSTANCE` nodes are handled by
/// the master-scoped remapper (`remap_copied_instance_node`).
pub(super) fn remap_val_fields(
    val: &mut Val,
    nodes: &HashMap<Guid, Guid>,
    prop_defs: &HashMap<Guid, Guid>,
    remap_prop_assignments: bool,
) {
    val.settle();
    match val {
        Val::Guid(g) => {
            if let Some(&new_g) = nodes.get(g) {
                *g = new_g;
            }
        }
        Val::Obj(o) => {
            if let Some(g) = o
                .get("sessionID")
                .zip(o.get("localID"))
                .and_then(|(s, l)| Some(Guid(s.as_u32()?, l.as_u32()?)))
            {
                if let Some(&new_g) = nodes.get(&g) {
                    *val = new_g.to_val();
                }
                return;
            }
            let keys: Vec<&'static str> = o.keys().collect();
            for k in keys {
                if k == "overrideKey" || k == "guidPath" {
                    continue;
                }
                let Some(fv) = o.get_mut(k) else {
                    continue;
                };
                match k {
                    "componentPropDefs" => {
                        remap_prop_def_list(fv, nodes, prop_defs);
                        continue;
                    }
                    "componentPropRefs" => {
                        remap_prop_id_list(fv, "defID", nodes, prop_defs, true);
                        continue;
                    }
                    "componentPropAssignments" => {
                        remap_prop_id_list(fv, "defID", nodes, prop_defs, remap_prop_assignments);
                        continue;
                    }
                    "propRefValue" => {
                        fv.settle();
                        if let Val::Obj(po) = fv {
                            if let Some(def_id) = po.get_mut("defId") {
                                remap_single_guid(def_id, prop_defs);
                            }
                            let pkeys: Vec<&'static str> = po.keys().collect();
                            for pk in pkeys {
                                if pk != "defId"
                                    && let Some(pfv) = po.get_mut(pk)
                                {
                                    remap_val_fields(pfv, nodes, prop_defs, remap_prop_assignments);
                                }
                            }
                        }
                        continue;
                    }
                    "propDefId" => {
                        remap_single_guid(fv, prop_defs);
                        continue;
                    }
                    _ => {}
                }
                remap_val_fields(fv, nodes, prop_defs, remap_prop_assignments);
            }
        }
        Val::Arr(items) => {
            for item in items {
                remap_val_fields(item, nodes, prop_defs, remap_prop_assignments);
            }
        }
        _ => {}
    }
}

fn remap_prop_def_list(
    list: &mut Val,
    nodes: &HashMap<Guid, Guid>,
    prop_defs: &HashMap<Guid, Guid>,
) {
    list.settle();
    let Val::Arr(items) = list else {
        return;
    };
    for item in items {
        item.settle();
        let Val::Obj(o) = item else {
            continue;
        };
        let keys: Vec<&'static str> = o.keys().collect();
        for k in keys {
            let Some(fv) = o.get_mut(k) else {
                continue;
            };
            if k == "id" || k == "parentPropDefId" {
                remap_single_guid(fv, prop_defs);
            } else {
                remap_val_fields(fv, nodes, prop_defs, true);
            }
        }
    }
}

fn remap_prop_id_list(
    list: &mut Val,
    id_key: &str,
    nodes: &HashMap<Guid, Guid>,
    prop_defs: &HashMap<Guid, Guid>,
    remap_id: bool,
) {
    list.settle();
    let Val::Arr(items) = list else {
        return;
    };
    for item in items {
        item.settle();
        let Val::Obj(o) = item else {
            continue;
        };
        let keys: Vec<&'static str> = o.keys().collect();
        for k in keys {
            let Some(fv) = o.get_mut(k) else {
                continue;
            };
            if k == id_key {
                if remap_id {
                    remap_single_guid(fv, prop_defs);
                }
            } else {
                remap_val_fields(fv, nodes, prop_defs, remap_id);
            }
        }
    }
}

/// How a master `SYMBOL` in `src_doc` maps into `target_doc` during duplication or paste.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MasterFate {
    /// Master is freshly copied into `target_doc`: explicit `overrideKey` stays verbatim while
    /// unkeyed descendants (and raw-ID fallbacks) remap to `nodes[&child.id]`.
    Copied,
    /// Master is reused as an existing `target_doc` master: every matched descendant remaps to
    /// `target_doc.node(nodes[&child.id]).override_key()`.
    Reused,
    /// Master is uncopied (existing master in same-doc duplication) or external (absent from
    /// `src_doc`): override segments and property-definition IDs stay literal.
    Unchanged,
}

impl MasterFate {
    fn is_remapped(self) -> bool {
        !matches!(self, Self::Unchanged)
    }
}

#[derive(Clone, Copy, Debug)]
enum RemapScope {
    /// Walking inside an in-document master (`src_doc.node(m).is_some()`).
    InDoc(Guid, MasterFate),
    /// Walking inside an external master absent from `src_doc`.
    External,
    /// Path left known master structure (unknown segment or non-instance leaf).
    None,
}

/// Per-frame remap provenance tracked alongside [`Overrides`] while walking a `guidPath` during
/// duplication or clipboard paste. Each field records independently whether its winning value
/// maps into destination GUID space (from a copied node/patch or a verified reused master), so
/// an unrelated override never reclassifies another field or property assignment.
#[derive(Clone, Debug)]
struct FrameProvenance {
    symbol_overrides_remapped: bool,
    derived_symbol_data_remapped: bool,
    assignment_remapped: HashMap<Guid, bool>,
}

impl FrameProvenance {
    fn from_node(data: &Val, remapped: bool) -> Self {
        let mut assignment_remapped = HashMap::new();
        for a in data
            .get("componentPropAssignments")
            .map(Val::items)
            .unwrap_or_default()
        {
            if let Some(def_id) = a.get("defID").and_then(Val::as_guid)
                && property_value(a, "value").is_some()
            {
                assignment_remapped.insert(def_id, remapped);
            }
        }
        Self {
            symbol_overrides_remapped: remapped,
            derived_symbol_data_remapped: remapped,
            assignment_remapped,
        }
    }

    fn patch_remapped(frames: &[Self], owner_depth: usize, derived: bool) -> bool {
        frames.get(owner_depth).is_some_and(|fp| {
            if derived {
                fp.derived_symbol_data_remapped
            } else {
                fp.symbol_overrides_remapped
            }
        })
    }

    /// Computes provenance for a resolved nested instance (`base` merged with `matches` in
    /// [`Val::merged`] order).
    fn merged(base: &Val, base_remapped: bool, matches: &[&Patch], frames: &[Self]) -> Self {
        let mut out = Self::from_node(base, base_remapped);
        for p in matches {
            let pc = Self::patch_remapped(frames, p.owner_depth, p.derived);
            if p.data.path(&["symbolData", "symbolOverrides"]).is_some() {
                out.symbol_overrides_remapped = pc;
            }
            if p.data.get("derivedSymbolData").is_some() {
                out.derived_symbol_data_remapped = pc;
            }
            if let Some(Val::Arr(items)) = p.data.get("componentPropAssignments").map(Val::view) {
                for a in items {
                    if let Some(def_id) = a.get("defID").and_then(Val::as_guid) {
                        out.assignment_remapped.remove(&def_id);
                    }
                }
                for a in items {
                    if let Some(def_id) = a.get("defID").and_then(Val::as_guid)
                        && property_value(a, "value").is_some()
                    {
                        out.assignment_remapped.insert(def_id, pc);
                    }
                }
            }
        }
        out
    }
}

pub(super) struct ScopedRemapCtx<'a> {
    pub(super) src_doc: &'a Document,
    pub(super) target_doc: &'a Document,
    pub(super) nodes: &'a HashMap<Guid, Guid>,
    pub(super) reused_nodes: Option<&'a HashSet<Guid>>,
    pub(super) prop_defs: &'a HashMap<Guid, Guid>,
}

impl ScopedRemapCtx<'_> {
    fn master_fate(&self, master_id: Guid) -> MasterFate {
        if self.reused_nodes.is_some_and(|r| r.contains(&master_id)) {
            MasterFate::Reused
        } else if self.nodes.contains_key(&master_id) {
            MasterFate::Copied
        } else {
            MasterFate::Unchanged
        }
    }
}

/// Remaps a copied `INSTANCE` node (used by both `duplicate_subtree_in_doc` and
/// `paste_kiwi_into_with`), resolving any enclosing `SYMBOL` `OVERRIDDEN_SYMBOL_ID` default chain
/// (with chain provenance) so nested instances inside a copied `SYMBOL` remap their own
/// `symbolOverrides` / `derivedSymbolData` against the effective master.
pub(super) fn remap_copied_instance_node(
    data: &mut Val,
    orig_node: &Node,
    ctx: &ScopedRemapCtx<'_>,
    defs: &Arc<Definitions>,
) {
    let mut overrides = Overrides::new(defs.clone());
    let (resolved_root, root_master, root_source_remapped) =
        if let Some(enc) = enclosing_symbol_ancestor(ctx.src_doc, orig_node.id) {
            overrides.enter(enc, &Val::Obj(Obj::new()), &[]);
            let resolved = overrides.resolve(ctx.src_doc, orig_node, &[]).into_owned();
            let origin = overrides.symbol_origin(orig_node, &[]);
            overrides.leave();
            let source_remapped = match origin {
                Some(SymbolOrigin::Base) => true,
                Some(SymbolOrigin::Property(PropertyOrigin::Default { chain })) => {
                    chain.iter().all(|id| ctx.prop_defs.contains_key(id))
                }
                _ => false,
            };
            let master = symbol_id(&resolved);
            (resolved, master, source_remapped)
        } else {
            (
                orig_node.data.clone().into_owned(),
                symbol_id(&orig_node.data),
                true,
            )
        };

    let root_fate = if root_source_remapped {
        root_master.map_or(MasterFate::Unchanged, |m| ctx.master_fate(m))
    } else {
        MasterFate::Unchanged
    };

    let mut frame_prov = Vec::new();
    let root_scope = if let Some(m0) = root_master {
        if let Some(sym0) = ctx.src_doc.node(m0) {
            overrides.enter(sym0, &resolved_root, &[]);
            frame_prov.push(FrameProvenance::from_node(&orig_node.data, true));
            RemapScope::InDoc(sym0.id, root_fate)
        } else if let Some(stub) = stub_symbol_node(m0) {
            overrides.enter(&stub, &resolved_root, &[]);
            frame_prov.push(FrameProvenance::from_node(&orig_node.data, true));
            RemapScope::External
        } else {
            RemapScope::None
        }
    } else {
        RemapScope::None
    };

    remap_instance_val_scoped(
        data,
        ctx,
        &mut overrides,
        &mut frame_prov,
        &[],
        root_scope,
        root_fate,
    );
}

/// Remaps a copied `INSTANCE`'s fields and override lists, scoping each `guidPath` segment and
/// nested `componentPropAssignments` entry to the master it addresses while keeping the live
/// enclosing [`Overrides`] stack intact so nested override lists observe outer swaps.
fn remap_instance_val_scoped(
    data: &mut Val,
    ctx: &ScopedRemapCtx<'_>,
    overrides: &mut Overrides,
    frame_prov: &mut Vec<FrameProvenance>,
    base: &[Guid],
    owner_scope: RemapScope,
    owner_fate: MasterFate,
) {
    data.settle();
    let Val::Obj(o) = data else {
        return;
    };
    let remap_props = owner_fate.is_remapped();
    let keys: Vec<&'static str> = o.keys().collect();
    for k in keys {
        if k == "overrideKey" || k == "guidPath" {
            continue;
        }
        let Some(fv) = o.get_mut(k) else {
            continue;
        };
        match k {
            "symbolData" => {
                fv.settle();
                if let Val::Obj(sd) = fv {
                    let sd_keys: Vec<&'static str> = sd.keys().collect();
                    for sk in sd_keys {
                        let Some(sfv) = sd.get_mut(sk) else {
                            continue;
                        };
                        if sk == "symbolOverrides" {
                            remap_override_list_scoped(
                                sfv,
                                ctx,
                                overrides,
                                frame_prov,
                                base,
                                owner_scope,
                            );
                        } else {
                            remap_val_fields(sfv, ctx.nodes, ctx.prop_defs, remap_props);
                        }
                    }
                }
            }
            "derivedSymbolData" => {
                remap_override_list_scoped(fv, ctx, overrides, frame_prov, base, owner_scope);
            }
            "componentPropAssignments" => {
                remap_prop_id_list(fv, "defID", ctx.nodes, ctx.prop_defs, remap_props);
            }
            "componentPropDefs" => {
                remap_prop_def_list(fv, ctx.nodes, ctx.prop_defs);
            }
            "componentPropRefs" => {
                remap_prop_id_list(fv, "defID", ctx.nodes, ctx.prop_defs, true);
            }
            "propDefId" => {
                remap_single_guid(fv, ctx.prop_defs);
            }
            _ => {
                remap_val_fields(fv, ctx.nodes, ctx.prop_defs, remap_props);
            }
        }
    }
}

fn remap_override_list_scoped(
    list: &mut Val,
    ctx: &ScopedRemapCtx<'_>,
    overrides: &mut Overrides,
    frame_prov: &mut Vec<FrameProvenance>,
    base: &[Guid],
    owner_scope: RemapScope,
) {
    list.settle();
    let Val::Arr(items) = list else {
        return;
    };
    for entry in items {
        entry.settle();
        let orig_guids: Vec<Guid> = entry
            .path(&["guidPath", "guids"])
            .map(Val::items)
            .unwrap_or_default()
            .iter()
            .filter_map(Val::as_guid)
            .collect();

        let (remapped_guids, target_scope, target_fate, full_prefix, entered) =
            resolve_and_remap_guid_path(ctx, overrides, frame_prov, base, owner_scope, &orig_guids);

        if let Some(Val::Obj(gp)) = entry.get_mut("guidPath")
            && let Some(Val::Arr(raw_guids)) = gp.get_mut("guids")
        {
            let mut idx = 0;
            for raw in raw_guids.iter_mut() {
                if let Some(old_g) = raw.as_guid() {
                    if let Some(&new_g) = remapped_guids.get(idx)
                        && new_g != old_g
                    {
                        match raw {
                            Val::Guid(g) => *g = new_g,
                            _ => *raw = new_g.to_val(),
                        }
                    }
                    idx += 1;
                }
            }
        }

        remap_instance_val_scoped(
            entry,
            ctx,
            overrides,
            frame_prov,
            &full_prefix,
            target_scope,
            target_fate,
        );
        for _ in 0..entered {
            overrides.leave();
            frame_prov.pop();
        }
    }
}

/// Walks `guids` segment by segment from `owner_scope` on the live enclosing [`Overrides`] stack
/// and [`Overrides::symbol_origin`]. Enters each resolved nested instance onto `overrides` /
/// `frame_prov` and returns the count of pushed frames so the caller can recurse into nested
/// override lists under the full enclosing context and then pop them cleanly.
fn resolve_and_remap_guid_path(
    ctx: &ScopedRemapCtx<'_>,
    overrides: &mut Overrides,
    frame_prov: &mut Vec<FrameProvenance>,
    base: &[Guid],
    owner_scope: RemapScope,
    guids: &[Guid],
) -> (Vec<Guid>, RemapScope, MasterFate, Vec<Guid>, usize) {
    let mut prefix = base.to_vec();
    if matches!(owner_scope, RemapScope::None) {
        prefix.extend_from_slice(guids);
        return (
            guids.to_vec(),
            RemapScope::None,
            MasterFate::Unchanged,
            prefix,
            0,
        );
    }

    let mut scope = owner_scope;
    let mut remapped = Vec::with_capacity(guids.len());
    let mut final_scope = RemapScope::None;
    let mut final_fate = MasterFate::Unchanged;
    let mut entered = 0usize;

    for (idx, &k) in guids.iter().enumerate() {
        let is_last = idx + 1 == guids.len();
        match scope {
            RemapScope::InDoc(cur_master, cur_fate) => {
                let target_node = find_override_child(ctx.src_doc, cur_master, k);
                let new_k = match (cur_fate, target_node) {
                    (MasterFate::Copied, Some(target)) => {
                        if let Some(ek) = explicit_override_key(target) {
                            if k == ek {
                                ek
                            } else {
                                ctx.nodes.get(&target.id).copied().unwrap_or(k)
                            }
                        } else {
                            ctx.nodes.get(&target.id).copied().unwrap_or(k)
                        }
                    }
                    (MasterFate::Reused, Some(target)) => ctx
                        .nodes
                        .get(&target.id)
                        .and_then(|&d_id| ctx.target_doc.node(d_id))
                        .map_or(k, Node::override_key),
                    _ => k,
                };
                remapped.push(new_k);

                let active_seg = if let Some(target) = target_node {
                    let s_key = target.override_key();
                    if k != s_key {
                        let mut raw_try = prefix.clone();
                        raw_try.push(k);
                        if !overrides.matches(&raw_try).is_empty() {
                            k
                        } else {
                            s_key
                        }
                    } else {
                        s_key
                    }
                } else {
                    k
                };
                prefix.push(active_seg);

                let Some(target) = target_node else {
                    scope = RemapScope::None;
                    continue;
                };
                if target.kind != "INSTANCE" {
                    scope = RemapScope::None;
                    continue;
                }

                let matches = overrides.matches(&prefix);
                let resolved = overrides.resolve(ctx.src_doc, target, &prefix).into_owned();
                let next_master = symbol_id(&resolved);

                let source_remapped = match overrides.symbol_origin(target, &prefix) {
                    Some(SymbolOrigin::Patch {
                        owner_depth,
                        derived,
                    }) => FrameProvenance::patch_remapped(frame_prov, owner_depth, derived),
                    Some(SymbolOrigin::Property(PropertyOrigin::Assignment { def_id })) => {
                        frame_prov
                            .last()
                            .and_then(|fp| fp.assignment_remapped.get(&def_id).copied())
                            .unwrap_or(false)
                    }
                    Some(SymbolOrigin::Property(PropertyOrigin::Default { chain })) => {
                        cur_fate.is_remapped()
                            && chain.iter().all(|id| ctx.prop_defs.contains_key(id))
                    }
                    Some(SymbolOrigin::Base) => cur_fate.is_remapped(),
                    None => false,
                };
                let next_fate = if source_remapped {
                    next_master.map_or(MasterFate::Unchanged, |nm| ctx.master_fate(nm))
                } else {
                    MasterFate::Unchanged
                };
                let next_prov = FrameProvenance::merged(
                    &target.data,
                    cur_fate.is_remapped(),
                    &matches,
                    frame_prov,
                );

                let next_scope = if let Some(nm) = next_master {
                    if let Some(nsym) = ctx.src_doc.node(nm)
                        && overrides.can_enter(nsym.id)
                    {
                        overrides.enter(nsym, &resolved, &prefix);
                        frame_prov.push(next_prov);
                        entered += 1;
                        RemapScope::InDoc(nsym.id, next_fate)
                    } else if ctx.src_doc.node(nm).is_none()
                        && let Some(stub) = stub_symbol_node(nm)
                        && overrides.can_enter(stub.id)
                    {
                        overrides.enter(&stub, &resolved, &prefix);
                        frame_prov.push(next_prov);
                        entered += 1;
                        RemapScope::External
                    } else {
                        RemapScope::None
                    }
                } else {
                    RemapScope::None
                };

                if is_last {
                    final_scope = next_scope;
                    final_fate = next_fate;
                } else {
                    scope = next_scope;
                }
            }
            RemapScope::External => {
                remapped.push(k);
                prefix.push(k);

                let matches = overrides.matches(&prefix);
                let mut merged = Val::Obj(Obj::new());
                for p in &matches {
                    merged = merged.merged(&p.data);
                }
                let (next_master, source_remapped) = if let Some(p) = matches
                    .iter()
                    .rev()
                    .find(|p| p.data.get("overriddenSymbolID").is_some())
                {
                    (
                        p.data.get("overriddenSymbolID").and_then(Val::as_guid),
                        FrameProvenance::patch_remapped(frame_prov, p.owner_depth, p.derived),
                    )
                } else if let Some(p) = matches
                    .iter()
                    .rev()
                    .find(|p| p.data.path(&["symbolData", "symbolID"]).is_some())
                {
                    (
                        p.data
                            .path(&["symbolData", "symbolID"])
                            .and_then(Val::as_guid),
                        FrameProvenance::patch_remapped(frame_prov, p.owner_depth, p.derived),
                    )
                } else {
                    (None, false)
                };

                let next_fate = if source_remapped {
                    next_master.map_or(MasterFate::Unchanged, |nm| ctx.master_fate(nm))
                } else {
                    MasterFate::Unchanged
                };
                let next_prov =
                    FrameProvenance::merged(&Val::Obj(Obj::new()), false, &matches, frame_prov);

                let next_scope = if let Some(nm) = next_master {
                    if let Some(nsym) = ctx.src_doc.node(nm)
                        && overrides.can_enter(nsym.id)
                    {
                        overrides.enter(nsym, &merged, &prefix);
                        frame_prov.push(next_prov);
                        entered += 1;
                        RemapScope::InDoc(nsym.id, next_fate)
                    } else if ctx.src_doc.node(nm).is_none()
                        && let Some(stub) = stub_symbol_node(nm)
                        && overrides.can_enter(stub.id)
                    {
                        overrides.enter(&stub, &merged, &prefix);
                        frame_prov.push(next_prov);
                        entered += 1;
                        RemapScope::External
                    } else {
                        RemapScope::External
                    }
                } else {
                    RemapScope::External
                };

                if is_last {
                    final_scope = next_scope;
                    final_fate = next_fate;
                } else {
                    scope = next_scope;
                }
            }
            RemapScope::None => {
                remapped.push(k);
                prefix.push(k);
            }
        }
    }

    (remapped, final_scope, final_fate, prefix, entered)
}
