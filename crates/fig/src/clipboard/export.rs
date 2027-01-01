//! Subtree and dependency export into standalone `fig-kiwi` containers.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use crate::doc::Source;
use crate::edit::{GuidAlloc, fractional};
use crate::resolve::MAX_INSTANCE_DEPTH;
use crate::{Codec, Document, FigError, Guid, Node, Obj, Val};

use super::{collect_subtree_preorder, collect_subtree_set, is_slot_content};

/// Encodes `roots` and all of their transitive local dependencies (`SYMBOL` masters, styles,
/// variables, and referenced `blobs`) as a standalone `fig-kiwi` container.
pub fn encode_subset_kiwi(
    doc: &Document,
    roots: &[Guid],
    paste_id: i32,
    file_key: &str,
) -> Result<Vec<u8>, FigError> {
    encode_subset(doc, roots, paste_id, file_key).map(|(kiwi, _)| kiwi)
}

/// `roots` without repeats and without any node that lies inside another root (it is copied
/// with that root's subtree and must keep its parent).
fn outermost_roots(doc: &Document, roots: &[Guid]) -> Vec<Guid> {
    let selected: HashSet<Guid> = roots.iter().copied().collect();
    let inside_another = |root: Guid| {
        let mut parent = doc.node(root).and_then(|n| n.parent);
        let mut hops = 0;
        while let Some(p) = parent {
            if selected.contains(&p) {
                return true;
            }
            hops += 1;
            if hops > doc.nodes.len() {
                break;
            }
            parent = doc.node(p).and_then(|n| n.parent);
        }
        false
    };
    let mut seen = HashSet::new();
    roots
        .iter()
        .copied()
        .filter(|&r| seen.insert(r) && !inside_another(r))
        .collect()
}

#[derive(Clone, Copy, Debug)]
struct MaterializedPropDef<'a> {
    prop_type: Option<&'a Val>,
    name: Option<&'a Val>,
    initial_value: Option<&'a Val>,
    var_value: Option<&'a Val>,
}

/// `componentPropDefs` inheritance resolution for `encode_subset`: follows `parentPropDefId`
/// links (bounded against cycles) to collect the first defining ancestor's `type`/`name` and
/// the leaf definition's `initialValue`/`varValue` (if present).
fn resolve_materialized_prop_def<'a>(
    prop_defs_by_id: &HashMap<Guid, &'a Val>,
    start: Guid,
) -> MaterializedPropDef<'a> {
    let mut out = MaterializedPropDef {
        prop_type: None,
        name: None,
        initial_value: None,
        var_value: None,
    };
    let mut cur = start;
    let mut seen = HashSet::new();
    while seen.len() < MAX_INSTANCE_DEPTH && seen.insert(cur) {
        let Some(&def) = prop_defs_by_id.get(&cur) else {
            break;
        };
        if out.prop_type.is_none()
            && let Some(ty) = def.get("type")
            && ty.as_str().is_some()
        {
            out.prop_type = Some(ty);
        }
        if out.name.is_none()
            && let Some(name) = def.get("name")
            && name.as_str().is_some()
        {
            out.name = Some(name);
        }
        if let Some(parent) = def.get("parentPropDefId").and_then(Val::as_guid) {
            cur = parent;
            continue;
        }
        out.initial_value = def.get("initialValue");
        out.var_value = def.get("varValue");
        break;
    }
    out
}

/// Replaces `parentPropDefId` with the resolved ancestor chain's `type`/`name` (when absent on
/// `def`) and leaf `initialValue`/`varValue` on exported `componentPropDefs` whose owner cannot
/// be included as an internal dependency (e.g., a non-component container frame or an ancestor
/// enclosing a selected visible root).
fn apply_materialized_prop_defs(
    data: &mut Val,
    nid: Guid,
    materialize: &HashMap<(Guid, Guid), MaterializedPropDef<'_>>,
) {
    if materialize.is_empty() {
        return;
    }
    data.settle();
    let Some(Val::Arr(defs)) = data.get_mut("componentPropDefs") else {
        return;
    };
    for def in defs {
        def.settle();
        let Some(def_id) = def.get("id").and_then(Val::as_guid) else {
            continue;
        };
        let Some(&mat) = materialize.get(&(nid, def_id)) else {
            continue;
        };
        if let Val::Obj(o) = def {
            o.remove("parentPropDefId");
            if o.get("type").and_then(Val::as_str).is_none()
                && let Some(ty) = mat.prop_type
            {
                o.insert("type", ty.clone().into_owned());
            }
            if o.get("name").and_then(Val::as_str).is_none()
                && let Some(name) = mat.name
            {
                o.insert("name", name.clone().into_owned());
            }
            if let Some(iv) = mat.initial_value {
                o.insert("initialValue", iv.clone().into_owned());
            } else {
                o.remove("initialValue");
            }
            if let Some(vv) = mat.var_value {
                o.insert("varValue", vv.clone().into_owned());
            } else {
                o.remove("varValue");
            }
        }
    }
}

fn is_component_dep_node(node: &Node) -> bool {
    node.kind == "SYMBOL"
        || node.kind == "COMPONENT_SET"
        || node.data.flag("isStateGroup") == Some(true)
}

/// [`encode_subset_kiwi`], also returning the copied nodes.
pub(super) fn encode_subset(
    doc: &Document,
    roots: &[Guid],
    paste_id: i32,
    file_key: &str,
) -> Result<(Vec<u8>, Vec<Node>), FigError> {
    if roots.is_empty() {
        return Err(FigError::malformed("cannot copy an empty selection"));
    }
    for &r in roots {
        if doc.node(r).is_none() {
            return Err(FigError::malformed(format!("missing root node {r}")));
        }
    }

    let roots = &outermost_roots(doc, roots);

    // 1. Collect full subtrees of selected roots + transitive local dependencies.
    let mut selected_set = HashSet::new();
    let mut ordered_scene = Vec::new();
    for &r in roots {
        collect_subtree_preorder(doc, r, &mut selected_set, &mut ordered_scene);
    }

    // Strict ancestors of selected roots: no dependency may be promoted to an ancestor in this
    // set, or its subtree would enclose and collide with a visible selected root.
    let mut selected_ancestors = HashSet::new();
    for &r in roots {
        let mut parent = doc.node(r).and_then(|n| n.parent);
        let mut hops = 0usize;
        while let Some(p) = parent {
            if !selected_ancestors.insert(p) {
                break;
            }
            hops += 1;
            if hops > doc.nodes.len() {
                break;
            }
            parent = doc.node(p).and_then(|n| n.parent);
        }
    }

    // Index `componentPropDefs` across `doc` so `parentPropDefId` links resolve to their owning
    // node (and effective default when the owner cannot be exported).
    let mut prop_def_owner: HashMap<Guid, Guid> = HashMap::new();
    let mut prop_defs_by_id: HashMap<Guid, &Val> = HashMap::new();
    for node in &doc.nodes {
        for def in node
            .data
            .get("componentPropDefs")
            .map(Val::items)
            .unwrap_or_default()
        {
            if let Some(def_id) = def.get("id").and_then(Val::as_guid) {
                prop_def_owner.insert(def_id, node.id);
                prop_defs_by_id.insert(def_id, def);
            }
        }
    }

    let mut internal_roots = Vec::new();
    let mut visited_deps = HashSet::new();
    let mut queued_nodes: HashSet<Guid> = ordered_scene.iter().copied().collect();
    let mut dep_queue: VecDeque<Guid> = ordered_scene.iter().copied().collect();
    let mut materialize_prop_defs: HashMap<(Guid, Guid), MaterializedPropDef<'_>> = HashMap::new();

    while let Some(nid) = dep_queue.pop_front() {
        let Some(node) = doc.node(nid) else {
            continue;
        };
        let mut refs = Vec::new();
        collect_guid_references(&node.data, &mut refs);

        // Follow `componentPropDefs[*].parentPropDefId` to its owning `SYMBOL`/`STATE_GROUP`, or
        // materialize its effective default (and enqueue its swap targets) when the owner is a
        // non-component container or encloses a selected visible root.
        for def in node
            .data
            .get("componentPropDefs")
            .map(Val::items)
            .unwrap_or_default()
        {
            let Some(parent_def_id) = def.get("parentPropDefId").and_then(Val::as_guid) else {
                continue;
            };
            let Some(&owner_id) = prop_def_owner.get(&parent_def_id) else {
                continue;
            };
            if selected_set.contains(&owner_id) {
                continue;
            }
            if doc.node(owner_id).is_some_and(is_component_dep_node)
                && !selected_ancestors.contains(&owner_id)
            {
                refs.push(owner_id);
            } else if let Some(def_id) = def.get("id").and_then(Val::as_guid) {
                let mat = resolve_materialized_prop_def(&prop_defs_by_id, parent_def_id);
                if let Some(iv) = mat.initial_value {
                    collect_guid_references(iv, &mut refs);
                }
                if let Some(vv) = mat.var_value {
                    collect_guid_references(vv, &mut refs);
                }
                materialize_prop_defs.insert((nid, def_id), mat);
            }
        }

        for target_id in refs {
            if selected_set.contains(&target_id) || !visited_deps.insert(target_id) {
                continue;
            }
            let Some(target) = doc.node(target_id) else {
                continue;
            };
            // Include local SYMBOL masters / STATE_GROUPs (promoting only to component ancestors
            // that do not enclose any selected visible root), styles, and variables.
            let dep_root = if is_component_dep_node(target) {
                let mut root = target.id;
                let mut hops = 0usize;
                while let Some(p) = doc.node(root).and_then(|n| n.parent) {
                    hops += 1;
                    if hops > doc.nodes.len() {
                        break;
                    }
                    if selected_set.contains(&p) || selected_ancestors.contains(&p) {
                        break;
                    }
                    if doc.node(p).is_some_and(is_component_dep_node) {
                        root = p;
                    } else {
                        break;
                    }
                }
                root
            } else if target.data.get("styleType").is_some()
                || target.kind == "VARIABLE"
                || target.kind == "VARIABLE_SET"
                || is_slot_content(doc, target_id)
            {
                target.id
            } else {
                continue;
            };

            if !selected_set.contains(&dep_root) && !internal_roots.contains(&dep_root) {
                internal_roots.push(dep_root);
                let mut dep_sub = Vec::new();
                collect_subtree_preorder(doc, dep_root, &mut HashSet::new(), &mut dep_sub);
                for sub_id in dep_sub {
                    if queued_nodes.insert(sub_id) {
                        dep_queue.push_back(sub_id);
                    }
                }
            }
        }
    }

    // Deduplicate nested dependency roots so an inner SYMBOL/style discovered before its
    // enclosing SYMBOL/STATE_GROUP is never stripped out onto `internal_canvas_guid`.
    let internal_roots = outermost_roots(doc, &internal_roots);

    // 2. Build synthetic DOCUMENT, visible CANVAS, and optional internal CANVAS.
    // Prefer standard 0:0..2 when free, falling back to unused GUIDs if copied scene
    // nodes or dependencies already occupy them in a non-default-ID source document.
    let mut used_guids = selected_set.clone();
    for &iroot in &internal_roots {
        collect_subtree_set(doc, iroot, &mut used_guids);
    }
    let mut alloc = GuidAlloc::for_document(doc);
    let mut alloc_unused = |used: &mut HashSet<Guid>| -> Guid {
        loop {
            let fresh = alloc.next_guid();
            if used.insert(fresh) {
                return fresh;
            }
        }
    };
    let mut container_guid = |preferred: Guid| {
        if used_guids.insert(preferred) {
            preferred
        } else {
            alloc_unused(&mut used_guids)
        }
    };
    let doc_guid = container_guid(Guid(0, 0));
    let canvas_guid = container_guid(Guid(0, 1));
    let internal_canvas_guid = container_guid(Guid(0, 2));

    let mut out_nodes: Vec<Node> = Vec::new();
    let mut doc_obj = Obj::new();
    doc_obj.insert("guid", doc_guid.to_val());
    doc_obj.insert("type", Val::Enum(crate::intern("DOCUMENT")));
    doc_obj.insert("name", Val::Str("Document".into()));
    doc_obj.insert("phase", Val::Enum(crate::intern("CREATED")));
    out_nodes.push(
        Node::from_data(Val::Obj(doc_obj))
            .ok_or_else(|| FigError::malformed("cannot construct synthetic DOCUMENT node"))?,
    );

    let mut canvas_obj = Obj::new();
    canvas_obj.insert("guid", canvas_guid.to_val());
    canvas_obj.insert("type", Val::Enum(crate::intern("CANVAS")));
    canvas_obj.insert("name", Val::Str("Page 1".into()));
    canvas_obj.insert("phase", Val::Enum(crate::intern("CREATED")));
    canvas_obj.insert(
        "parentIndex",
        Val::Obj(Obj::from([
            ("guid", doc_guid.to_val()),
            ("position", Val::Str("!".into())),
        ])),
    );
    out_nodes.push(
        Node::from_data(Val::Obj(canvas_obj))
            .ok_or_else(|| FigError::malformed("cannot construct synthetic CANVAS node"))?,
    );

    if !internal_roots.is_empty() {
        let mut ic_obj = Obj::new();
        ic_obj.insert("guid", internal_canvas_guid.to_val());
        ic_obj.insert("type", Val::Enum(crate::intern("CANVAS")));
        ic_obj.insert("name", Val::Str("Internal Only Canvas".into()));
        ic_obj.insert("internalOnly", Val::Bool(true));
        ic_obj.insert("phase", Val::Enum(crate::intern("CREATED")));
        ic_obj.insert(
            "parentIndex",
            Val::Obj(Obj::from([
                ("guid", doc_guid.to_val()),
                ("position", Val::Str("~".into())),
            ])),
        );
        out_nodes.push(Node::from_data(Val::Obj(ic_obj)).ok_or_else(|| {
            FigError::malformed("cannot construct synthetic internal CANVAS node")
        })?);
    }

    // 3. Deduplicate & renumber all `*Blob` indices across included nodes.
    let mut new_blobs: Vec<Vec<u8>> = Vec::new();
    let mut blob_remap: HashMap<usize, usize> = HashMap::new();

    let internal_positions = fractional::n_between(None, None, internal_roots.len());
    let mut seen_internal = HashSet::new();
    for (idx, &iroot) in internal_roots.iter().enumerate() {
        let mut sub_ids = Vec::new();
        collect_subtree_preorder(doc, iroot, &mut seen_internal, &mut sub_ids);
        for nid in sub_ids {
            let Some(orig) = doc.node(nid) else { continue };
            let mut data = orig.data.clone().into_owned();
            apply_materialized_prop_defs(&mut data, nid, &materialize_prop_defs);
            remap_blobs_in_val(&mut data, &doc.blobs, &mut new_blobs, &mut blob_remap);
            if nid == iroot {
                data.set(
                    "parentIndex",
                    Val::Obj(Obj::from([
                        ("guid", internal_canvas_guid.to_val()),
                        ("position", Val::Str(internal_positions[idx].clone())),
                    ])),
                );
            }
            if let Some(n) = Node::from_data(data) {
                out_nodes.push(n);
            }
        }
    }

    // If a selected visible node also lies inside an exported internal master (e.g., copying both
    // a child inside a SYMBOL and an INSTANCE of that SYMBOL), keep the internal master's node
    // GUIDs intact and allocate fresh GUIDs for the detached visible copy so `out_nodes` never
    // contains duplicate GUIDs.
    let mut scene_clone_map: HashMap<Guid, Guid> = HashMap::new();
    for &nid in &ordered_scene {
        if seen_internal.contains(&nid) {
            scene_clone_map.insert(nid, alloc_unused(&mut used_guids));
        }
    }

    let root_positions = fractional::n_between(None, None, roots.len());
    let root_pos_map: HashMap<Guid, &str> = roots
        .iter()
        .enumerate()
        .map(|(i, &g)| (g, root_positions[i].as_str()))
        .collect();

    for nid in ordered_scene {
        let Some(orig) = doc.node(nid) else { continue };
        let mut data = orig.data.clone().into_owned();
        apply_materialized_prop_defs(&mut data, nid, &materialize_prop_defs);
        remap_blobs_in_val(&mut data, &doc.blobs, &mut new_blobs, &mut blob_remap);
        if let Some(&fresh) = scene_clone_map.get(&nid) {
            data.set("guid", fresh.to_val());
        }
        if let Some(&pos) = root_pos_map.get(&nid) {
            data.set(
                "parentIndex",
                Val::Obj(Obj::from([
                    ("guid", canvas_guid.to_val()),
                    ("position", Val::Str(pos.to_string())),
                ])),
            );
        } else if let Some(orig_parent) = orig.parent
            && let Some(&cloned_parent) = scene_clone_map.get(&orig_parent)
        {
            data.set(
                "parentIndex",
                Val::Obj(Obj::from([
                    ("guid", cloned_parent.to_val()),
                    ("position", Val::Str(orig.position.clone())),
                ])),
            );
        }
        if let Some(n) = Node::from_data(data) {
            out_nodes.push(n);
        }
    }

    let schema = doc.decoded_schema()?;
    let mut message_extra = BTreeMap::new();
    if let Some(msg_def) = schema.def("Message") {
        if msg_def.field("type").is_some() {
            message_extra.insert("type".into(), Val::Enum(crate::intern("NODE_CHANGES")));
        }
        if msg_def.field("sessionID").is_some() {
            message_extra.insert("sessionID".into(), Val::Int(0));
        }
        if msg_def.field("ackID").is_some() {
            message_extra.insert("ackID".into(), Val::Int(0));
        }
        if msg_def.field("pasteID").is_some() {
            message_extra.insert("pasteID".into(), Val::Int(i64::from(paste_id)));
        }
        if msg_def.field("pasteFileKey").is_some() && !file_key.is_empty() {
            message_extra.insert("pasteFileKey".into(), Val::Str(file_key.to_string()));
        }
    }

    let mut sub_doc = Document {
        instance: 0,
        lineage: 0,
        image_instance: 0,
        revision: 0,
        prelude: "fig-kiwi".into(),
        format_version: doc.format_version,
        file_name: doc.file_name.clone(),
        nodes: Vec::new(),
        index: HashMap::new(),
        children: HashMap::new(),
        root: None,
        pages: Vec::new(),
        internal_pages: Vec::new(),
        blobs: new_blobs,
        images: HashMap::new(),
        lazy_images: HashMap::new(),
        thumbnail: None,
        source: Source {
            schema: doc.source.schema.clone(),
            codecs: vec![Codec::Deflate, Codec::Deflate],
            extra_chunks: Vec::new(),
            message_extra,
            had_blobs: true,
            archive_entries: None,
            lazy: false,
            lazy_identity: None,
            decoder: None,
            cached_schema: std::sync::OnceLock::new(),
        },
    };
    sub_doc.set_nodes(out_nodes.clone())?;
    Ok((sub_doc.encode_canvas()?, out_nodes))
}

pub(super) fn collect_guid_references(val: &Val, out: &mut Vec<Guid>) {
    collect_guid_references_inner(val, out, true);
}

fn collect_guid_references_inner(val: &Val, out: &mut Vec<Guid>, is_root: bool) {
    match val.view() {
        Val::Guid(g) => out.push(*g),
        Val::Obj(o) => {
            if let Some(g) = val.as_guid() {
                out.push(g);
                return;
            }
            for (k, v) in o.iter() {
                if (is_root && k == "guid") || k == "parentIndex" {
                    continue;
                }
                collect_guid_references_inner(v, out, false);
            }
        }
        Val::Arr(items) => {
            for item in items {
                collect_guid_references_inner(item, out, false);
            }
        }
        _ => {}
    }
}

fn remap_blobs_in_val(
    val: &mut Val,
    src_blobs: &[Vec<u8>],
    new_blobs: &mut Vec<Vec<u8>>,
    remap: &mut HashMap<usize, usize>,
) {
    val.settle();
    match val {
        Val::Obj(o) => {
            let keys: Vec<&'static str> = o.keys().collect();
            for k in keys {
                let Some(fv) = o.get_mut(k) else { continue };
                if k.ends_with("Blob")
                    && let Val::Int(old_idx) = fv
                    && let Ok(u) = usize::try_from(*old_idx)
                    && let Some(bytes) = src_blobs.get(u)
                {
                    let mapped = *remap.entry(u).or_insert_with(|| {
                        let idx = new_blobs.len();
                        new_blobs.push(bytes.clone());
                        idx
                    });
                    *fv = Val::Int(mapped as i64);
                } else {
                    remap_blobs_in_val(fv, src_blobs, new_blobs, remap);
                }
            }
        }
        Val::Arr(items) => {
            for item in items {
                remap_blobs_in_val(item, src_blobs, new_blobs, remap);
            }
        }
        _ => {}
    }
}
