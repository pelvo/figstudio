//! Pasting `fig-kiwi` clipboard payloads and duplicating subtrees into a [`Document`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use kiwi_schema::{DefKind, Schema};

use crate::edit::{GuidAlloc, Txn, fractional};
use crate::resolve::definitions;
use crate::{Document, FigError, Guid, Obj, Val};

use super::remap::{ScopedRemapCtx, remap_copied_instance_node, remap_val_fields};
use super::reuse::select_reused_dependencies;
use super::{append_slot_content, collect_subtree_preorder, collect_subtree_set, is_slot_content};

/// Pastes a decoded [`ClipboardPayload`](super::ClipboardPayload) (or raw `fig-kiwi` bytes via
/// [`Document::from_bytes`]) into `target_doc` under `target_parent` (a `CANVAS`, `FRAME`,
/// `SECTION`, `GROUP`, `SYMBOL`, or `BOOLEAN_OPERATION`), shifting top-level pasted roots by
/// `offset = (dx, dy)`.
///
/// Returns `(txn, pasted_root_guids)` ready to execute via [`History::execute`](crate::edit::History::execute).
pub fn paste_kiwi_into(
    target_doc: &Document,
    kiwi_bytes: &[u8],
    target_parent: Guid,
    offset: (f64, f64),
) -> Result<(Txn, Vec<Guid>), FigError> {
    paste_kiwi_into_with(
        target_doc,
        kiwi_bytes,
        target_parent,
        offset,
        &mut GuidAlloc::for_document(target_doc),
    )
}

fn is_paste_container(kind: &str) -> bool {
    matches!(
        kind,
        "CANVAS" | "FRAME" | "SECTION" | "GROUP" | "SYMBOL" | "BOOLEAN_OPERATION"
    )
}

/// Duplicates `target`'s subtree inside `doc` under its current parent, shifted by `offset`.
///
/// Unlike cross-document clipboard paste, references to nodes outside the duplicated subtree
/// (local `SYMBOL` masters without an asset `key`, styles, variables, etc.) keep their existing
/// GUIDs so the duplicate remains linked to the document's existing definitions.
pub(crate) fn duplicate_subtree_in_doc(
    doc: &Document,
    target: Guid,
    offset: (f64, f64),
    alloc: &mut GuidAlloc,
) -> Result<(Txn, Guid, Guid), FigError> {
    let Some(orig) = doc.node(target) else {
        return Err(FigError::malformed(format!("missing node {target}")));
    };
    let parent = orig
        .parent
        .ok_or_else(|| FigError::malformed("cannot duplicate root node"))?;
    let Some(parent_node) = doc.node(parent) else {
        return Err(FigError::malformed(format!(
            "target parent {parent} does not exist"
        )));
    };
    if !is_paste_container(&parent_node.kind) {
        return Err(FigError::malformed(format!(
            "cannot duplicate into {} node {parent}; expected CANVAS, FRAME, SECTION, GROUP, SYMBOL, or BOOLEAN_OPERATION",
            parent_node.kind
        )));
    }

    let mut copied_set = HashSet::new();
    let mut sub = Vec::new();
    collect_subtree_preorder(doc, target, &mut copied_set, &mut sub);
    // Slot content sits on a canvas, outside the duplicated layer.
    let layer_len = sub.len();
    append_slot_content(doc, &mut copied_set, &mut sub);

    let mut copied_pairs = Vec::with_capacity(sub.len());
    for &sid in &sub {
        copied_pairs.push((sid, alloc.next_guid()));
    }

    // Only nodes inside a duplicated `SYMBOL` can be targeted by `guidPath` overrides for that
    // duplicated master. Excluding nodes outside duplicated `SYMBOL`s prevents a copied scene
    // node's GUID from shadowing an external master child's `overrideKey`.
    let mut copied_symbol_descendants = HashSet::new();
    for &sid in &sub {
        if doc.node(sid).is_some_and(|n| n.kind == "SYMBOL") {
            for &child in doc.children(sid) {
                collect_subtree_set(doc, child, &mut copied_symbol_descendants);
            }
        }
    }

    let mut nodes = HashMap::with_capacity(copied_pairs.len());
    for &(s_id, new_id) in &copied_pairs {
        nodes.insert(s_id, new_id);
    }
    let prop_defs = alloc_copied_prop_defs(doc, sub.iter().copied(), alloc);
    let defs = sub
        .iter()
        .any(|&id| doc.node(id).is_some_and(|n| n.kind == "INSTANCE"))
        .then(|| Arc::new(definitions(doc)));

    // If duplicating inside an existing `SYMBOL` (not itself part of the duplicated subtree),
    // drop explicit `overrideKey` on the copied nodes outside any nested copied `SYMBOL` so
    // the enclosing master never ends up with duplicate `overrideKey`s.
    let inside_external_symbol = has_ancestor_kind(doc, parent, "SYMBOL");

    let last_target_pos = doc
        .children(parent)
        .last()
        .and_then(|id| doc.node(*id))
        .map(|n| n.position.as_str());
    let root_pos = fractional::between(last_target_pos, None);

    let mut txn = Txn::new("Duplicate node");
    let new_root = nodes[&target];
    let scoped_ctx = ScopedRemapCtx {
        src_doc: doc,
        target_doc: doc,
        nodes: &nodes,
        reused_nodes: None,
        prop_defs: &prop_defs,
    };
    let mut content_positions = HashMap::new();
    for (index, &old_id) in sub.iter().enumerate() {
        let Some(orig_node) = doc.node(old_id) else {
            continue;
        };
        let new_id = nodes[&old_id];
        let mut data = orig_node.data.clone().into_owned();
        if orig_node.kind == "INSTANCE"
            && let Some(defs) = defs.as_ref()
        {
            remap_copied_instance_node(&mut data, orig_node, &scoped_ctx, defs);
        } else {
            remap_val_fields(&mut data, &nodes, &prop_defs, true);
        }
        data.set("guid", new_id.to_val());
        if inside_external_symbol
            && index < layer_len
            && !copied_symbol_descendants.contains(&old_id)
            && let Val::Obj(ref mut o) = data
        {
            o.remove("overrideKey");
        }
        if old_id == target {
            data.set(
                "parentIndex",
                Val::Obj(Obj::from([
                    ("guid", parent.to_val()),
                    ("position", Val::Str(root_pos.clone())),
                ])),
            );
            if offset.0 != 0.0 || offset.1 != 0.0 {
                shift_transform(&mut data, offset.0, offset.1);
            }
        } else if index >= layer_len
            && is_slot_content(doc, old_id)
            && let Some(canvas) = orig_node.parent
        {
            let last = content_positions.entry(canvas).or_insert_with(|| {
                doc.children(canvas)
                    .last()
                    .and_then(|id| doc.node(*id))
                    .map(|n| n.position.clone())
            });
            let position = fractional::between(last.as_deref(), None);
            data.set(
                "parentIndex",
                Val::Obj(Obj::from([
                    ("guid", canvas.to_val()),
                    ("position", Val::Str(position.clone())),
                ])),
            );
            *last = Some(position);
        }
        txn.create_node(new_id, data);
    }

    Ok((txn, new_root, parent))
}

fn has_ancestor_kind(doc: &Document, start: Guid, kind: &str) -> bool {
    let mut cur = Some(start);
    let mut seen = HashSet::new();
    while let Some(id) = cur {
        if !seen.insert(id) {
            break;
        }
        let Some(node) = doc.node(id) else {
            break;
        };
        if node.kind == kind {
            return true;
        }
        cur = node.parent;
    }
    false
}

/// [`paste_kiwi_into`] drawing new guids from `alloc`.
pub(crate) fn paste_kiwi_into_with(
    target_doc: &Document,
    kiwi_bytes: &[u8],
    target_parent: Guid,
    offset: (f64, f64),
    alloc: &mut GuidAlloc,
) -> Result<(Txn, Vec<Guid>), FigError> {
    let Some(parent_node) = target_doc.node(target_parent) else {
        return Err(FigError::malformed(format!(
            "target parent {target_parent} does not exist"
        )));
    };
    if !is_paste_container(&parent_node.kind) {
        return Err(FigError::malformed(format!(
            "cannot paste into {} node {target_parent}; expected CANVAS, FRAME, SECTION, GROUP, SYMBOL, or BOOLEAN_OPERATION",
            parent_node.kind
        )));
    }
    let src_doc = Document::from_bytes(kiwi_bytes)?;
    let target_schema = target_doc.decoded_schema()?;

    let mut txn = Txn::new("Paste from Figma clipboard");

    // Append source blobs at `blob_base`.
    let blob_base = target_doc.blobs.len();
    txn.add_blobs.clone_from(&src_doc.blobs);

    // Map existing local symbols/styles by `(kind, key)` so repeated pastes reuse any
    // compatible existing master even when multiple incompatible versions share a key.
    let mut existing_by_key: HashMap<(String, String), Vec<Guid>> = HashMap::new();
    for n in &target_doc.nodes {
        if let Some(key) = n.data.text("key")
            && !key.is_empty()
        {
            existing_by_key
                .entry((n.kind.clone(), key.to_string()))
                .or_default()
                .push(n.id);
        }
    }

    // First pass: collect internal canvas dependencies (`SYMBOL`, styles, variables) AND visible
    // scene roots so dependency reuse knows about every node in the clipboard payload (including
    // visible scene masters/styles/variables that will be copied fresh).
    let mut dep_roots = Vec::new();
    for &ic in &src_doc.internal_pages {
        for &dep_root in src_doc.children(ic) {
            if src_doc.node(dep_root).is_some() {
                dep_roots.push(dep_root);
            }
        }
    }

    // Collect visible scene roots from source pages (or non-DOCUMENT/non-CANVAS orphans).
    let mut src_scene_roots = Vec::new();
    if !src_doc.pages.is_empty() {
        for &page in &src_doc.pages {
            src_scene_roots.extend_from_slice(src_doc.children(page));
        }
    } else {
        for n in &src_doc.nodes {
            if n.kind != "DOCUMENT"
                && n.kind != "CANVAS"
                && n.parent.is_none_or(|p| {
                    // Children of an internal canvas are dependencies, copied above.
                    !src_doc.internal_pages.contains(&p)
                        && src_doc
                            .node(p)
                            .is_none_or(|pn| pn.kind == "DOCUMENT" || pn.kind == "CANVAS")
                })
            {
                src_scene_roots.push(n.id);
            }
        }
    }

    let reused_by_dep = select_reused_dependencies(
        &src_doc,
        target_doc,
        &dep_roots,
        &src_scene_roots,
        &existing_by_key,
    );

    let mut reused_pairs: Vec<(Guid, Guid)> = Vec::new();
    let mut reused_prop_defs: Vec<(Guid, Guid)> = Vec::new();
    let mut copied_pairs: Vec<(Guid, Guid)> = Vec::new();
    let mut skip_subtrees: HashSet<Guid> = HashSet::new();
    let mut internal_nodes_to_copy = Vec::new();

    for (dep_root, reused) in dep_roots.into_iter().zip(reused_by_dep) {
        if let Some(mapping) = reused {
            reused_pairs.extend(mapping.nodes);
            reused_prop_defs.extend(mapping.prop_defs);
            collect_subtree_set(&src_doc, dep_root, &mut skip_subtrees);
            continue;
        }
        let mut sub = Vec::new();
        collect_subtree_preorder(&src_doc, dep_root, &mut HashSet::new(), &mut sub);
        for sid in sub {
            let new_id = alloc.next_guid();
            copied_pairs.push((sid, new_id));
            internal_nodes_to_copy.push((sid, sid == dep_root));
        }
    }

    let mut scene_nodes_to_copy = Vec::new();
    for &sroot in &src_scene_roots {
        if skip_subtrees.contains(&sroot) {
            continue;
        }
        let mut sub = Vec::new();
        collect_subtree_preorder(&src_doc, sroot, &mut HashSet::new(), &mut sub);
        for sid in sub {
            let new_id = alloc.next_guid();
            copied_pairs.push((sid, new_id));
            scene_nodes_to_copy.push((sid, sid == sroot));
        }
    }

    let mut nodes = HashMap::with_capacity(reused_pairs.len() + copied_pairs.len());
    let mut reused_nodes = HashSet::with_capacity(reused_pairs.len());
    for &(s_id, d_id) in &reused_pairs {
        nodes.insert(s_id, d_id);
        reused_nodes.insert(s_id);
    }
    for &(s_id, new_id) in &copied_pairs {
        nodes.insert(s_id, new_id);
    }
    let mut prop_defs =
        alloc_copied_prop_defs(&src_doc, copied_pairs.iter().map(|&(s, _)| s), alloc);
    for &(s_def, d_def) in &reused_prop_defs {
        prop_defs.entry(s_def).or_insert(d_def);
    }

    let src_defs = internal_nodes_to_copy
        .iter()
        .chain(scene_nodes_to_copy.iter())
        .any(|&(id, _)| src_doc.node(id).is_some_and(|n| n.kind == "INSTANCE"))
        .then(|| Arc::new(definitions(&src_doc)));

    // If pasting into an existing `SYMBOL`, drop explicit `overrideKey` on pasted scene nodes
    // outside any pasted nested `SYMBOL` so the enclosing master never ends up with duplicate
    // `overrideKey`s (mirroring `duplicate_subtree_in_doc`).
    let inside_external_symbol = has_ancestor_kind(target_doc, target_parent, "SYMBOL");
    let mut copied_symbol_descendants = HashSet::new();
    if inside_external_symbol {
        for &(sid, _) in &scene_nodes_to_copy {
            if src_doc.node(sid).is_some_and(|n| n.kind == "SYMBOL") {
                for &child in src_doc.children(sid) {
                    collect_subtree_set(&src_doc, child, &mut copied_symbol_descendants);
                }
            }
        }
    }

    let scoped_ctx = ScopedRemapCtx {
        src_doc: &src_doc,
        target_doc,
        nodes: &nodes,
        reused_nodes: Some(&reused_nodes),
        prop_defs: &prop_defs,
    };

    // Ensure target document has an internal canvas if we need to paste internal dependencies.
    let target_internal_canvas = if !internal_nodes_to_copy.is_empty() {
        if let Some(&ic) = target_doc.internal_pages.first() {
            Some(ic)
        } else if let Some(root_id) = target_doc.root {
            let ic_id = alloc.next_guid();
            let last_pos = target_doc
                .children(root_id)
                .last()
                .and_then(|id| target_doc.node(*id))
                .map(|n| n.position.as_str());
            let pos = fractional::between(last_pos, None);
            let mut ic_obj = Obj::new();
            ic_obj.insert("guid", ic_id.to_val());
            ic_obj.insert("type", Val::Enum(crate::intern("CANVAS")));
            ic_obj.insert("name", Val::Str("Internal Only Canvas".into()));
            ic_obj.insert("internalOnly", Val::Bool(true));
            ic_obj.insert(
                "parentIndex",
                Val::Obj(Obj::from([
                    ("guid", root_id.to_val()),
                    ("position", Val::Str(pos)),
                ])),
            );
            let filtered = filter_node_to_schema(&target_schema, Val::Obj(ic_obj));
            txn.create_node(ic_id, filtered);
            Some(ic_id)
        } else {
            None
        }
    } else {
        None
    };

    if let Some(ic_target) = target_internal_canvas {
        let last_ic_pos = target_doc
            .children(ic_target)
            .last()
            .and_then(|id| target_doc.node(*id))
            .map(|n| n.position.as_str());
        let ic_root_count = internal_nodes_to_copy
            .iter()
            .filter(|(_, is_r)| *is_r)
            .count();
        let ic_positions = fractional::n_between(last_ic_pos, None, ic_root_count);
        let mut ic_pos_idx = 0;

        for (old_id, is_root) in internal_nodes_to_copy {
            let Some(orig) = src_doc.node(old_id) else {
                continue;
            };
            let new_id = nodes[&old_id];
            let mut data = orig.data.clone().into_owned();
            offset_blobs_in_val(&mut data, blob_base);
            if orig.kind == "INSTANCE"
                && let Some(defs) = src_defs.as_ref()
            {
                remap_copied_instance_node(&mut data, orig, &scoped_ctx, defs);
            } else {
                remap_val_fields(&mut data, &nodes, &prop_defs, true);
            }
            data.set("guid", new_id.to_val());
            if is_root {
                data.set(
                    "parentIndex",
                    Val::Obj(Obj::from([
                        ("guid", ic_target.to_val()),
                        ("position", Val::Str(ic_positions[ic_pos_idx].clone())),
                    ])),
                );
                ic_pos_idx += 1;
            }
            let filtered = filter_node_to_schema(&target_schema, data);
            txn.create_node(new_id, filtered);
        }
    }

    let last_target_pos = target_doc
        .children(target_parent)
        .last()
        .and_then(|id| target_doc.node(*id))
        .map(|n| n.position.as_str());
    let scene_root_count = scene_nodes_to_copy.iter().filter(|(_, is_r)| *is_r).count();
    let root_positions = fractional::n_between(last_target_pos, None, scene_root_count);
    let mut root_pos_idx = 0;
    let mut pasted_roots = Vec::with_capacity(scene_root_count);

    for (old_id, is_root) in scene_nodes_to_copy {
        let Some(orig) = src_doc.node(old_id) else {
            continue;
        };
        let new_id = nodes[&old_id];
        let mut data = orig.data.clone().into_owned();
        offset_blobs_in_val(&mut data, blob_base);
        if orig.kind == "INSTANCE"
            && let Some(defs) = src_defs.as_ref()
        {
            remap_copied_instance_node(&mut data, orig, &scoped_ctx, defs);
        } else {
            remap_val_fields(&mut data, &nodes, &prop_defs, true);
        }
        data.set("guid", new_id.to_val());
        if inside_external_symbol
            && !copied_symbol_descendants.contains(&old_id)
            && let Val::Obj(ref mut o) = data
        {
            o.remove("overrideKey");
        }
        if is_root {
            data.set(
                "parentIndex",
                Val::Obj(Obj::from([
                    ("guid", target_parent.to_val()),
                    ("position", Val::Str(root_positions[root_pos_idx].clone())),
                ])),
            );
            root_pos_idx += 1;
            if offset.0 != 0.0 || offset.1 != 0.0 {
                shift_transform(&mut data, offset.0, offset.1);
            }
            pasted_roots.push(new_id);
        }
        let filtered = filter_node_to_schema(&target_schema, data);
        txn.create_node(new_id, filtered);
    }

    Ok((txn, pasted_roots))
}

/// Allocates fresh property-definition IDs for every `componentPropDefs` entry defined on
/// `copied_node_ids` so duplicated or pasted masters never collide in the document-wide
/// `componentPropDefs` index.
fn alloc_copied_prop_defs(
    src_doc: &Document,
    copied_node_ids: impl IntoIterator<Item = Guid>,
    alloc: &mut GuidAlloc,
) -> HashMap<Guid, Guid> {
    let mut prop_defs = HashMap::new();
    for nid in copied_node_ids {
        let Some(node) = src_doc.node(nid) else {
            continue;
        };
        for def in node
            .data
            .get("componentPropDefs")
            .map(Val::items)
            .unwrap_or_default()
        {
            if let Some(old_id) = def.get("id").and_then(Val::as_guid) {
                prop_defs.entry(old_id).or_insert_with(|| alloc.next_guid());
            }
        }
    }
    prop_defs
}

fn offset_blobs_in_val(val: &mut Val, blob_base: usize) {
    if blob_base == 0 {
        return;
    }
    val.settle();
    match val {
        Val::Obj(o) => {
            let keys: Vec<&'static str> = o.keys().collect();
            for k in keys {
                let Some(fv) = o.get_mut(k) else { continue };
                if k.ends_with("Blob")
                    && let Val::Int(idx) = fv
                    && *idx >= 0
                {
                    *fv = Val::Int(*idx + blob_base as i64);
                } else {
                    offset_blobs_in_val(fv, blob_base);
                }
            }
        }
        Val::Arr(items) => {
            for item in items {
                offset_blobs_in_val(item, blob_base);
            }
        }
        _ => {}
    }
}

fn shift_transform(data: &mut Val, dx: f64, dy: f64) {
    if let Some(Val::Obj(tf)) = data.get_mut("transform") {
        for (k, delta) in [("m02", dx), ("m12", dy)] {
            let cur = tf.get(k).and_then(Val::as_f32).map_or(0.0, f64::from);
            tf.insert(k, Val::Float(cur + delta));
        }
    }
}

/// Strips any unknown fields or unknown enum variants not supported by `schema` so clipboard
/// payloads from newer Figma schemas paste cleanly into older documents.
fn filter_node_to_schema(schema: &Schema, data: Val) -> Val {
    let Some(nc_idx) = schema
        .defs
        .iter()
        .position(|d| d.name == "NodeChange" && d.kind == DefKind::Message)
    else {
        return data;
    };
    filter_val_by_type(schema, nc_idx as i32, data).unwrap_or_else(|| Val::Obj(Obj::new()))
}

fn filter_val_by_type(schema: &Schema, type_id: i32, mut val: Val) -> Option<Val> {
    val.settle();
    if type_id < 0 {
        return Some(val);
    }
    let def = schema.defs.get(usize::try_from(type_id).ok()?)?;
    match def.kind {
        DefKind::Enum => {
            if let Val::Enum(v) = val {
                def.field(v).map(|_| Val::Enum(v))
            } else {
                None
            }
        }
        DefKind::Struct if matches!(val, Val::Guid(_)) => Some(val),
        DefKind::Struct => {
            let Val::Obj(mut o) = val else { return None };
            let mut out = Obj::with_capacity(def.fields.len());
            for f in &def.fields {
                let fv = o.remove(&f.name)?;
                let cleaned = filter_field_val(schema, f, fv)?;
                out.insert(&f.name, cleaned);
            }
            Some(Val::Obj(out))
        }
        DefKind::Message => {
            let Val::Obj(mut o) = val else { return None };
            let keys: Vec<&'static str> = o.keys().collect();
            let mut out = Obj::with_capacity(keys.len());
            for k in keys {
                let Some(f) = def.field(k) else { continue };
                let Some(fv) = o.remove(k) else { continue };
                if let Some(cleaned) = filter_field_val(schema, f, fv) {
                    out.insert(k, cleaned);
                }
            }
            Some(Val::Obj(out))
        }
    }
}

fn filter_field_val(schema: &Schema, f: &kiwi_schema::Field, mut fv: Val) -> Option<Val> {
    fv.settle();
    if !f.is_array {
        return filter_val_by_type(schema, f.type_id, fv);
    }
    match fv {
        Val::Bytes(b) if f.type_id == kiwi_schema::TYPE_BYTE => Some(Val::Bytes(b)),
        Val::Arr(items) => {
            let cleaned: Vec<Val> = items
                .into_iter()
                .filter_map(|it| filter_val_by_type(schema, f.type_id, it))
                .collect();
            Some(Val::Arr(cleaned))
        }
        _ => None,
    }
}
