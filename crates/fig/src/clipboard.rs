//! Two-way Figma canvas clipboard (`text/html` `figmeta` + `fig-kiwi` container).
//!
//! Supports copying any selection of nodes out of `figstudio` so it pastes straight into
//! Figma (`⌘V` or `⌘⌥A` + `⌘⇧R`), and pasting Figma clipboard HTML or raw `fig-kiwi` bytes
//! into an open [`Document`] as an undoable [`Txn`].

use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use kiwi_schema::{DefKind, Schema};
use serde::{Deserialize, Serialize};

use crate::doc::Source;
use crate::edit::{GuidAlloc, Txn, fractional};
use crate::resolve::{
    Definitions, MAX_INSTANCE_DEPTH, Overrides, Patch, PropertyOrigin, SymbolOrigin, bindings,
    definitions, find_override_child, property_value, symbol_id,
};
use crate::{Codec, Document, FigError, Guid, Node, Obj, Val};

/// Metadata carried in `<!--(figmeta)...(/figmeta)-->`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct FigMeta {
    #[serde(rename = "fileKey", default)]
    pub file_key: String,
    #[serde(rename = "pasteID", default)]
    pub paste_id: i32,
    #[serde(rename = "dataType", default = "default_data_type")]
    pub data_type: String,
}

fn default_data_type() -> String {
    "scene".into()
}

/// Decoded Figma clipboard payload (`figmeta` JSON + raw `fig-kiwi` binary).
#[derive(Clone, Debug)]
pub struct ClipboardPayload {
    pub meta: FigMeta,
    pub kiwi_bytes: Vec<u8>,
    /// Image bytes by lowercase SHA-1 hex, from figstudio's own `(figstudio-images)` span.
    /// Figma's clipboard carries only hashes, so this is empty for a paste from Figma.
    pub images: Vec<(String, Vec<u8>)>,
}

/// Reads a lazily opened archive image entry (`images/<sha1>`), returning `None` if unavailable.
pub type LazyImageReader<'a> = &'a dyn Fn(&crate::archive::Entry) -> Option<Vec<u8>>;

type LazyResultReader<'a> = &'a mut dyn FnMut(&crate::archive::Entry) -> Result<Vec<u8>, FigError>;

/// Image bytes referenced by `nodes`, by lowercase SHA-1 hex, read from `doc.images` or (for
/// a lazily opened document) via `lazy_reader`.
///
/// Known lazy assets (`doc.lazy_images`) propagate an error when `lazy_reader` is missing or
/// cannot read them, rather than silently dropping assets. Hashes present in neither `doc.images`
/// nor `doc.lazy_images` (undeclared/unembedded Figma assets) are omitted without fabricating
/// bytes.
fn referenced_images(
    doc: &Document,
    nodes: &[Node],
    mut lazy_reader: Option<LazyResultReader<'_>>,
) -> Result<Vec<(String, Vec<u8>)>, FigError> {
    let mut hashes: Vec<String> = Vec::new();
    let mut stack: Vec<&Val> = nodes.iter().map(|n| &n.data).collect();
    while let Some(v) = stack.pop() {
        match v.view() {
            Val::Obj(o) => {
                if let Some(h) = o.get("hash").and_then(Val::as_bytes)
                    && h.len() == 20
                {
                    let h = hex::encode(h);
                    if !hashes.contains(&h) {
                        hashes.push(h);
                    }
                }
                stack.extend(o.values());
            }
            Val::Arr(a) => stack.extend(a.iter()),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for h in hashes {
        if let Some(b) = doc.images.get(&h) {
            out.push((h, b.clone()));
            continue;
        }
        let Some(entry) = doc.lazy_images.get(&h) else {
            continue;
        };
        let Some(reader) = lazy_reader.as_deref_mut() else {
            return Err(FigError::malformed(format!(
                "cannot copy lazy image {h} without an image source"
            )));
        };
        let bytes = reader(entry)?;
        entry.verify_decoded(&bytes)?;
        out.push((h, bytes));
    }
    Ok(out)
}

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
fn encode_subset(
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

/// Encodes `roots` into the exact `text/html` clipboard string Figma reads on `⌘V` / `⌘⇧R`.
///
/// The bytes of referenced images go in an extra `(figstudio-images)` span (Figma ignores it)
/// so a paste into another figstudio document keeps them. `lazy_source` is the file a lazily
/// opened `doc` reads its images from.
pub fn encode_clipboard_html(
    doc: &Document,
    roots: &[Guid],
    paste_id: i32,
    file_key: Option<&str>,
    lazy_source: Option<&std::path::Path>,
) -> Result<String, FigError> {
    let mut lazy_file: Option<std::fs::File> = None;
    let html = {
        let mut read_from_disk = |entry: &crate::archive::Entry| -> Result<Vec<u8>, FigError> {
            let path = lazy_source.ok_or_else(|| {
                FigError::malformed("cannot copy lazy image without a source file")
            })?;
            let file = match lazy_file.as_mut() {
                Some(file) => file,
                None => {
                    let mut f = std::fs::File::open(path)
                        .map_err(|e| FigError::io("cannot read lazy image source", e))?;
                    doc.verify_lazy_source(&mut f)?;
                    lazy_file.insert(f)
                }
            };
            crate::archive::read_entry(file, entry)
        };
        let reader: Option<LazyResultReader<'_>> = lazy_source.map(|_| &mut read_from_disk as _);
        encode_clipboard_html_inner(doc, roots, paste_id, file_key, reader)?
    };
    if let Some(mut file) = lazy_file {
        doc.verify_lazy_source(&mut file)?;
    }
    Ok(html)
}

/// [`encode_clipboard_html`] reading any lazily opened image entries through `lazy_reader`.
///
/// When `lazy_reader` is `None` or returns `None` for a referenced entry in
/// [`Document::lazy_images`], encoding fails rather than silently dropping the image.
pub fn encode_clipboard_html_with_reader(
    doc: &Document,
    roots: &[Guid],
    paste_id: i32,
    file_key: Option<&str>,
    lazy_reader: Option<LazyImageReader<'_>>,
) -> Result<String, FigError> {
    let mut read_with_cb = |entry: &crate::archive::Entry| -> Result<Vec<u8>, FigError> {
        let reader = lazy_reader
            .ok_or_else(|| FigError::malformed(format!("cannot read lazy image {}", entry.name)))?;
        reader(entry)
            .ok_or_else(|| FigError::malformed(format!("cannot read lazy image {}", entry.name)))
    };
    let reader: Option<LazyResultReader<'_>> = lazy_reader.map(|_| &mut read_with_cb as _);
    encode_clipboard_html_inner(doc, roots, paste_id, file_key, reader)
}

fn encode_clipboard_html_inner(
    doc: &Document,
    roots: &[Guid],
    paste_id: i32,
    file_key: Option<&str>,
    lazy_reader: Option<LazyResultReader<'_>>,
) -> Result<String, FigError> {
    let key = file_key
        .map(str::to_owned)
        .or_else(|| {
            doc.source
                .message_extra
                .get("pasteFileKey")
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "figstudio".into());

    let (kiwi, nodes) = encode_subset(doc, roots, paste_id, &key)?;
    let images = referenced_images(doc, &nodes, lazy_reader)?;
    let images_span = if images.is_empty() {
        String::new()
    } else {
        let map: BTreeMap<&str, String> = images
            .iter()
            .map(|(h, b)| (h.as_str(), B64.encode(b)))
            .collect();
        let json = serde_json::to_vec(&map)
            .map_err(|e| FigError::malformed(format!("cannot serialize images: {e}")))?;
        format!(
            "<span data-figstudio-images=\"{IMAGES_START}{}{IMAGES_END}\"></span>",
            B64.encode(json)
        )
    };
    let meta = FigMeta {
        file_key: key,
        paste_id,
        data_type: "scene".into(),
    };
    let meta_json = serde_json::to_vec(&meta)
        .map_err(|e| FigError::malformed(format!("cannot serialize figmeta: {e}")))?;
    let meta_b64 = B64.encode(&meta_json);
    let kiwi_b64 = B64.encode(&kiwi);

    let fallback_label: Vec<&str> = roots
        .iter()
        .filter_map(|&id| doc.node(id).map(|n| n.name.as_str()))
        .filter(|s| !s.is_empty())
        .collect();
    let joined_label = fallback_label.join("\n");
    let plain = html_escape::encode_text(&joined_label);

    Ok(format!(
        "<meta charset=\"utf-8\"><span data-metadata=\"<!--(figmeta){meta_b64}(/figmeta)-->\"></span><span data-buffer=\"<!--(figma){kiwi_b64}(/figma)-->\"></span>{images_span}<span style=\"white-space:pre-wrap;\">{plain}</span>"
    ))
}

/// Decodes a Figma HTML clipboard string (or raw `fig-kiwi` bytes if passed as base64/text).
///
/// When HTML `data-buffer` attributes are present, reads `(figma)` and `(figmeta)` strictly from
/// `data-buffer` and `data-metadata` attributes so marker-like text in display labels cannot
/// spoof or corrupt decoding. Falls back to bare comment markers only when no `data-buffer`
/// attribute is present.
pub fn decode_clipboard_html(html: &str) -> Result<ClipboardPayload, FigError> {
    let data_buffers = extract_tag_attrs(html, "data-buffer");
    let (kiwi_b64, meta_b64) = if !data_buffers.is_empty() {
        let kiwi = extract_marker_from_attrs(
            &data_buffers,
            "<!--(figma)",
            "(/figma)-->",
            "(figma)",
            "(/figma)",
        )
        .ok_or_else(|| FigError::malformed("clipboard HTML has no (figma) data-buffer"))?;
        let data_metas = extract_tag_attrs(html, "data-metadata");
        let meta = extract_marker_from_attrs(
            &data_metas,
            "<!--(figmeta)",
            "(/figmeta)-->",
            "(figmeta)",
            "(/figmeta)",
        );
        (kiwi, meta)
    } else {
        let unescaped = html_escape::decode_html_entities(html);
        let kiwi = extract_marker(&unescaped, "<!--(figma)", "(/figma)-->")
            .or_else(|| extract_marker(&unescaped, "(figma)", "(/figma)"))
            .map(str::to_owned)
            .ok_or_else(|| FigError::malformed("clipboard HTML has no (figma) data-buffer"))?;
        let meta = extract_marker(&unescaped, "<!--(figmeta)", "(/figmeta)-->")
            .or_else(|| extract_marker(&unescaped, "(figmeta)", "(/figmeta)"))
            .map(str::to_owned);
        (kiwi, meta)
    };
    let kiwi_bytes = B64
        .decode(kiwi_b64.trim())
        .map_err(|e| FigError::malformed(format!("invalid base64 in (figma) buffer: {e}")))?;

    let meta = if let Some(meta_b64) = meta_b64 {
        let meta_bytes = B64
            .decode(meta_b64.trim())
            .map_err(|e| FigError::malformed(format!("invalid base64 in (figmeta): {e}")))?;
        serde_json::from_slice(&meta_bytes)
            .map_err(|e| FigError::malformed(format!("invalid figmeta JSON: {e}")))?
    } else {
        FigMeta::default()
    };

    let mut images = Vec::new();
    for attr in extract_tag_attrs(html, "data-figstudio-images") {
        let decoded_attr = html_escape::decode_html_entities(attr);
        if let Some(b64) = extract_marker(&decoded_attr, IMAGES_START, IMAGES_END) {
            let json = B64
                .decode(b64.trim())
                .map_err(|e| FigError::malformed(format!("invalid base64 in images span: {e}")))?;
            let map: BTreeMap<String, String> = serde_json::from_slice(&json)
                .map_err(|e| FigError::malformed(format!("invalid images span JSON: {e}")))?;
            for (hash, b64) in map {
                let bytes = B64.decode(b64).map_err(|e| {
                    FigError::malformed(format!("invalid base64 image {hash}: {e}"))
                })?;
                // Clipboard text is untrusted: an image is only accepted under its own hash.
                if crate::sha1::sha1_hex(&bytes) != hash {
                    return Err(FigError::malformed(format!(
                        "clipboard image does not match its hash {hash}"
                    )));
                }
                images.push((hash, bytes));
            }
            break;
        }
    }

    Ok(ClipboardPayload {
        meta,
        kiwi_bytes,
        images,
    })
}

fn is_valid_figma_buffer_b64(raw_b64: &str) -> bool {
    let trimmed = raw_b64.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Ok(bytes) = B64.decode(trimmed) else {
        return false;
    };
    bytes.starts_with(b"fig-") || bytes.starts_with(b"PK")
}

/// Returns `true` when `s` carries a complete Figma clipboard buffer envelope
/// (`<!--(figma)...(/figma)-->`, raw or HTML-entity-escaped including `&#47;`) containing a
/// valid base64-encoded Figma (`fig-*` or ZIP) payload, so UI paste handlers do not misroute
/// ordinary plain text quoting markers into the markup decoder.
pub fn has_clipboard_envelope(s: &str) -> bool {
    if !s.contains("figma") {
        return false;
    }
    let data_buffers = extract_tag_attrs(s, "data-buffer");
    if !data_buffers.is_empty() {
        return data_buffers.into_iter().any(|attr| {
            let decoded = html_escape::decode_html_entities(attr);
            extract_marker(&decoded, "<!--(figma)", "(/figma)-->")
                .is_some_and(is_valid_figma_buffer_b64)
        });
    }
    let unescaped = html_escape::decode_html_entities(s);
    let trimmed = unescaped.trim();
    if !(trimmed.starts_with("<!--(figma)") || trimmed.starts_with("<!--(figmeta)")) {
        return false;
    }
    extract_marker(trimmed, "<!--(figma)", "(/figma)-->").is_some_and(is_valid_figma_buffer_b64)
}

const IMAGES_START: &str = "<!--(figstudio-images)";
const IMAGES_END: &str = "(/figstudio-images)-->";

/// Pastes a decoded [`ClipboardPayload`] (or raw `fig-kiwi` bytes via [`Document::from_bytes`])
/// into `target_doc` under `target_parent` (a `CANVAS`, `FRAME`, `SECTION`, `GROUP`, `SYMBOL`,
/// or `BOOLEAN_OPERATION`), shifting top-level pasted roots by `offset = (dx, dy)`.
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
    for &old_id in &sub {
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
fn paste_kiwi_into_with(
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

fn explicit_override_key(node: &Node) -> Option<Guid> {
    node.data.get("overrideKey").and_then(Val::as_guid)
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

struct ReusedSubtree {
    nodes: Vec<(Guid, Guid)>,
    prop_defs: Vec<(Guid, Guid)>,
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

fn collect_subtree_preorder(
    doc: &Document,
    root: Guid,
    seen: &mut HashSet<Guid>,
    out: &mut Vec<Guid>,
) {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        out.push(id);
        for &child in doc.children(id).iter().rev() {
            stack.push(child);
        }
    }
}

fn collect_subtree_set(doc: &Document, root: Guid, set: &mut HashSet<Guid>) {
    let mut dummy = Vec::new();
    collect_subtree_preorder(doc, root, set, &mut dummy);
}

fn collect_guid_references(val: &Val, out: &mut Vec<Guid>) {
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

/// Chooses a mutually consistent reuse assignment across all internal dependencies of a pasted
/// clipboard document. A reused master is kept only when every nested component, property,
/// style, variable, and collection dependency reference inside its subtree agrees with the final
/// mapping (accounting for visible scene nodes in `src_scene_roots` that will be freshly copied);
/// otherwise we try the next matching candidate or demote that dependency to a fresh import and
/// re-check to a fixed point.
fn select_reused_dependencies(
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

fn ref_guid(v: &Val) -> Option<Guid> {
    v.as_guid().or_else(|| v.get("guid").and_then(Val::as_guid))
}

fn is_style_ref_key(k: &str) -> bool {
    k.starts_with("styleIdFor") || (k.starts_with("inherit") && k.contains("StyleID"))
}

fn collect_alias_guids(val: &Val, out: &mut Vec<Guid>) {
    match val.view() {
        Val::Obj(o) => {
            if let Some(alias) = o.get("alias")
                && let Some(g) = ref_guid(alias)
            {
                out.push(g);
            }
            for (k, v) in o.iter() {
                if k != "alias" {
                    collect_alias_guids(v, out);
                }
            }
        }
        Val::Arr(items) => {
            for item in items {
                collect_alias_guids(item, out);
            }
        }
        _ => {}
    }
}

fn extract_paint_effect_color_vars(
    val: &Val,
    field: &str,
) -> Vec<(usize, Option<usize>, Vec<Guid>)> {
    let mut out = Vec::new();
    for (idx, item) in val
        .get(field)
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        if let Some(cv) = item.get("colorVar") {
            let mut aliases = Vec::new();
            collect_alias_guids(cv, &mut aliases);
            if !aliases.is_empty() {
                out.push((idx, None, aliases));
            }
        }
        for (sidx, stop) in item
            .get("stops")
            .map(Val::items)
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            if let Some(cv) = stop.get("colorVar") {
                let mut aliases = Vec::new();
                collect_alias_guids(cv, &mut aliases);
                if !aliases.is_empty() {
                    out.push((idx, Some(sidx), aliases));
                }
            }
        }
    }
    out
}

fn extract_var_consumption_aliases(
    val: &Val,
    map_field: &str,
) -> Option<HashMap<String, Vec<Guid>>> {
    let mut map = HashMap::new();
    for entry in val
        .path(&[map_field, "entries"])
        .map(Val::items)
        .unwrap_or_default()
    {
        let Some(vd) = entry.get("variableData") else {
            continue;
        };
        if map_field == "parameterConsumptionMap" && vd.text("dataType") == Some("PROP_REF") {
            continue;
        }
        let mut aliases = Vec::new();
        collect_alias_guids(vd, &mut aliases);
        if aliases.is_empty() {
            continue;
        }
        let field = entry.text("variableField")?;
        if map.insert(field.to_string(), aliases).is_some() {
            return None;
        }
    }
    Some(map)
}

fn extract_var_data_value_aliases(val: &Val) -> Option<HashMap<Option<Guid>, Vec<Guid>>> {
    let mut map = HashMap::new();
    for entry in val
        .path(&["variableDataValues", "entries"])
        .map(Val::items)
        .unwrap_or_default()
    {
        let Some(vd) = entry.get("variableData") else {
            continue;
        };
        let mut aliases = Vec::new();
        collect_alias_guids(vd, &mut aliases);
        if aliases.is_empty() {
            continue;
        }
        let mode_id = entry.get("modeID").and_then(Val::as_guid);
        if map.insert(mode_id, aliases).is_some() {
            return None;
        }
    }
    Some(map)
}

fn extract_var_mode_sets(val: &Val) -> Vec<(Guid, Option<Guid>)> {
    val.path(&["variableModeBySetMap", "entries"])
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .filter_map(|e| {
            let set_id = e.get("variableSetID").and_then(ref_guid)?;
            Some((set_id, e.get("variableModeID").and_then(Val::as_guid)))
        })
        .collect()
}

fn alias_lists_compatible(ctx: &ReuseDepCtx<'_>, s_aliases: &[Guid], d_aliases: &[Guid]) -> bool {
    s_aliases.len() == d_aliases.len()
        && s_aliases.iter().zip(d_aliases).all(|(&sg, &dg)| {
            dep_guid_matches(Some(sg), Some(dg), ctx.src_payload_nodes, ctx.node_map)
        })
}

const PAINT_EFFECT_COLOR_VAR_FIELDS: [&str; 4] = [
    "fillPaints",
    "strokePaints",
    "textDecorationFillPaints",
    "effects",
];

const STYLE_OVERRIDE_TABLE_CONTAINERS: [&str; 2] = ["textData", "vectorData"];

fn val_has_style_or_var_dep_ref(val: &Val) -> bool {
    val_has_style_or_var_dep_ref_inner(val, true)
}

fn val_has_style_or_var_dep_ref_inner(val: &Val, check_tables: bool) -> bool {
    let Val::Obj(o) = val.view() else {
        return false;
    };
    if o.iter()
        .any(|(k, v)| is_style_ref_key(k) && ref_guid(v).is_some())
    {
        return true;
    }
    if o.get("variableSetID").and_then(ref_guid).is_some() {
        return true;
    }
    for field in PAINT_EFFECT_COLOR_VAR_FIELDS {
        if !extract_paint_effect_color_vars(val, field).is_empty() {
            return true;
        }
    }
    for map_field in ["variableConsumptionMap", "parameterConsumptionMap"] {
        if extract_var_consumption_aliases(val, map_field).is_none_or(|m| !m.is_empty()) {
            return true;
        }
    }
    if !extract_var_mode_sets(val).is_empty() {
        return true;
    }
    if extract_var_data_value_aliases(val).is_none_or(|m| !m.is_empty()) {
        return true;
    }
    if !check_tables {
        return false;
    }
    STYLE_OVERRIDE_TABLE_CONTAINERS.iter().any(|&container| {
        val.path(&[container, "styleOverrideTable"])
            .map(Val::items)
            .unwrap_or_default()
            .iter()
            .any(|entry| val_has_style_or_var_dep_ref_inner(entry, false))
    })
}

fn reused_style_var_deps_compatible(ctx: &ReuseDepCtx<'_>, s_val: &Val, d_val: &Val) -> bool {
    reused_style_var_deps_compatible_inner(ctx, s_val, d_val, true)
}

fn reused_style_var_deps_compatible_inner(
    ctx: &ReuseDepCtx<'_>,
    s_val: &Val,
    d_val: &Val,
    check_tables: bool,
) -> bool {
    let (Val::Obj(s_obj), Val::Obj(d_obj)) = (s_val.view(), d_val.view()) else {
        return !val_has_style_or_var_dep_ref_inner(s_val, check_tables)
            && !val_has_style_or_var_dep_ref_inner(d_val, check_tables);
    };

    // 1. Direct style references (`styleIdFor*`, `inherit*StyleID*`).
    for (k, sv) in s_obj.iter() {
        if !is_style_ref_key(k) {
            continue;
        }
        let sg = ref_guid(sv);
        let dg = d_obj.get(k).and_then(ref_guid);
        if !dep_guid_matches(sg, dg, ctx.src_payload_nodes, ctx.node_map) {
            return false;
        }
    }
    for (k, dv) in d_obj.iter() {
        if is_style_ref_key(k)
            && ref_guid(dv).is_some()
            && s_obj.get(k).and_then(ref_guid).is_none()
        {
            return false;
        }
    }

    // 2. Paint/effect/gradient-stop `colorVar` aliases.
    for field in PAINT_EFFECT_COLOR_VAR_FIELDS {
        let s_cv = extract_paint_effect_color_vars(s_val, field);
        let d_cv = extract_paint_effect_color_vars(d_val, field);
        if s_cv.len() != d_cv.len() {
            return false;
        }
        for ((si, sstop, sa), (di, dstop, da)) in s_cv.iter().zip(&d_cv) {
            if si != di || sstop != dstop || !alias_lists_compatible(ctx, sa, da) {
                return false;
            }
        }
    }

    // 3. `variableConsumptionMap` and non-`PROP_REF` `parameterConsumptionMap` aliases.
    for map_field in ["variableConsumptionMap", "parameterConsumptionMap"] {
        let (Some(s_map), Some(d_map)) = (
            extract_var_consumption_aliases(s_val, map_field),
            extract_var_consumption_aliases(d_val, map_field),
        ) else {
            return false;
        };
        if s_map.len() != d_map.len() {
            return false;
        }
        for (field, sa) in &s_map {
            let Some(da) = d_map.get(field) else {
                return false;
            };
            if !alias_lists_compatible(ctx, sa, da) {
                return false;
            }
        }
    }

    // 4. `variableModeBySetMap` collection references.
    let s_modes = extract_var_mode_sets(s_val);
    let d_modes = extract_var_mode_sets(d_val);
    if s_modes.len() != d_modes.len() {
        return false;
    }
    if !s_modes.is_empty() {
        let mut used_d = vec![false; d_modes.len()];
        for &(s_set, s_mode) in &s_modes {
            let Some(expected_d_set) = map_dep_guid(s_set, ctx.src_payload_nodes, ctx.node_map)
            else {
                return false;
            };
            let Some(idx) = d_modes
                .iter()
                .enumerate()
                .position(|(i, &(d_set, d_mode))| {
                    !used_d[i] && d_set == expected_d_set && d_mode == s_mode
                })
            else {
                return false;
            };
            used_d[idx] = true;
        }
    }

    // 5. `VARIABLE` collection ownership (`variableSetID`) and `variableDataValues` aliases.
    if !dep_guid_matches(
        s_obj.get("variableSetID").and_then(ref_guid),
        d_obj.get("variableSetID").and_then(ref_guid),
        ctx.src_payload_nodes,
        ctx.node_map,
    ) {
        return false;
    }
    let (Some(s_vd), Some(d_vd)) = (
        extract_var_data_value_aliases(s_val),
        extract_var_data_value_aliases(d_val),
    ) else {
        return false;
    };
    if s_vd.len() != d_vd.len() {
        return false;
    }
    for (mode_id, sa) in &s_vd {
        let Some(da) = d_vd.get(mode_id) else {
            return false;
        };
        if !alias_lists_compatible(ctx, sa, da) {
            return false;
        }
    }

    // 6. Per-run text and per-region vector style/variable references in
    //    `textData.styleOverrideTable` and `vectorData.styleOverrideTable` (non-recursive,
    //    matching `crates/render/src/variables.rs`).
    if !check_tables {
        return true;
    }
    fn extract_style_table<'a>(val: &'a Val, container: &str) -> Option<HashMap<u32, &'a Val>> {
        let mut map = HashMap::new();
        for entry in val
            .path(&[container, "styleOverrideTable"])
            .map(Val::items)
            .unwrap_or_default()
        {
            if !val_has_style_or_var_dep_ref_inner(entry, false) {
                continue;
            }
            let sid = entry.get("styleID").and_then(Val::as_u32)?;
            if map.insert(sid, entry).is_some() {
                return None;
            }
        }
        Some(map)
    }
    for container in STYLE_OVERRIDE_TABLE_CONTAINERS {
        let (Some(s_tbl), Some(d_tbl)) = (
            extract_style_table(s_val, container),
            extract_style_table(d_val, container),
        ) else {
            return false;
        };
        if s_tbl.len() != d_tbl.len() {
            return false;
        }
        for (sid, s_entry) in s_tbl {
            let Some(&d_entry) = d_tbl.get(&sid) else {
                return false;
            };
            if !reused_style_var_deps_compatible_inner(ctx, s_entry, d_entry, false) {
                return false;
            }
        }
    }

    true
}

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

fn enclosing_symbol_ancestor(doc: &Document, start: Guid) -> Option<&Node> {
    let mut cur = doc.node(start)?.parent;
    let mut seen = HashSet::new();
    while let Some(id) = cur {
        if !seen.insert(id) {
            break;
        }
        let node = doc.node(id)?;
        if node.kind == "SYMBOL" {
            return Some(node);
        }
        cur = node.parent;
    }
    None
}

fn stub_symbol_node(id: Guid) -> Option<Node> {
    let mut obj = Obj::new();
    obj.insert("guid", id.to_val());
    obj.insert("type", Val::Enum(crate::intern("SYMBOL")));
    Node::from_data(Val::Obj(obj))
}

fn reused_node_deps_compatible(ctx: &ReuseDepCtx<'_>, s_id: Guid, d_id: Guid) -> bool {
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

    fn matches_raw_preferred(self, d: Guid) -> bool {
        match self {
            Self::Exact(g) => d == g,
            Self::CanonicalOrRaw { canonical, raw } => raw.map_or(d == canonical, |r| d == r),
        }
    }

    fn matches_any(self, d: Guid) -> bool {
        match self {
            Self::Exact(g) => d == g,
            Self::CanonicalOrRaw { canonical, raw } => d == canonical || raw == Some(d),
        }
    }
}

fn path_matches(expected: &[ExpectedSegment], d_path: &[Guid], raw_preferred: bool) -> bool {
    expected.len() == d_path.len()
        && expected.iter().zip(d_path).all(|(&e, &d)| {
            if raw_preferred {
                e.matches_raw_preferred(d)
            } else {
                e.matches_any(d)
            }
        })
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

fn match_dest_override_entry(
    ctx: &ReuseDepCtx<'_>,
    overrides: &mut Overrides,
    src: &SrcOverrideEntry<'_>,
    d_refs: &[&Val],
    d_paths: &[Vec<Guid>],
    used_d: &mut [bool],
) -> bool {
    let passes: &[bool] = if src.expected_path.iter().any(|s| s.has_raw_alt()) {
        &[true, false]
    } else {
        &[false]
    };
    for &raw_preferred in passes {
        for (idx, d_ov) in d_refs.iter().enumerate() {
            if used_d[idx] || !path_matches(src.expected_path, &d_paths[idx], raw_preferred) {
                continue;
            }
            // Entries targeting different `guidPath`s commute, but duplicate entries targeting
            // the same `guidPath` are merged in array order (later wins), so only the earliest
            // unused destination entry for a given path may match.
            let is_first_unused_for_path =
                (0..idx).all(|prev| used_d[prev] || d_paths[prev] != d_paths[idx]);
            if !is_first_unused_for_path {
                continue;
            }
            if !reused_val_deps_compatible(ctx, src.val, d_ov) {
                continue;
            }
            let d_nested_ovs = d_ov
                .path(&["symbolData", "symbolOverrides"])
                .map(Val::items)
                .unwrap_or_default();
            let d_nested_der = d_ov
                .get("derivedSymbolData")
                .map(Val::items)
                .unwrap_or_default();
            let d_has_nested_deps = d_nested_ovs
                .iter()
                .any(|v| val_has_dep_ref(v, src.next_cursor.depth))
                || d_nested_der
                    .iter()
                    .any(|v| val_has_dep_ref(v, src.next_cursor.depth));
            if src.has_nested_swaps != d_has_nested_deps {
                continue;
            }
            if src.has_nested_swaps {
                if src.next_cursor.depth > MAX_INSTANCE_DEPTH {
                    continue;
                }
                if !reused_override_list_deps_compatible(
                    ctx,
                    overrides,
                    &src.next_cursor,
                    src.nested_ovs,
                    d_nested_ovs,
                ) || !reused_override_list_deps_compatible(
                    ctx,
                    overrides,
                    &src.next_cursor,
                    src.nested_der,
                    d_nested_der,
                ) {
                    continue;
                }
            }
            used_d[idx] = true;
            return true;
        }
    }
    false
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

    // Pair swap-bearing override entries by matching both their remapped `guidPath` (in per-master
    // scope, preserving order among duplicate entries on the same path) and their swap targets.
    let mut used_d = vec![false; d_refs.len()];
    for s_ov in s_refs {
        let Some(s_guids) = extract_guid_path(s_ov) else {
            return false;
        };
        let next_depth = cursor.depth + 1;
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
        let matched =
            match_dest_override_entry(ctx, overrides, &src_entry, &d_refs, &d_paths, &mut used_d);

        for _ in 0..entered {
            overrides.leave();
        }
        if !matched {
            return false;
        }
    }
    true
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
fn remap_val_fields(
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

struct ScopedRemapCtx<'a> {
    src_doc: &'a Document,
    target_doc: &'a Document,
    nodes: &'a HashMap<Guid, Guid>,
    reused_nodes: Option<&'a HashSet<Guid>>,
    prop_defs: &'a HashMap<Guid, Guid>,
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
fn remap_copied_instance_node(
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

fn extract_marker<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let i = s.find(start)? + start.len();
    let rest = &s[i..];
    let j = rest.find(end)?;
    Some(&rest[..j])
}

fn extract_marker_from_attrs(
    attrs: &[&str],
    comment_start: &str,
    comment_end: &str,
    bare_start: &str,
    bare_end: &str,
) -> Option<String> {
    for &attr in attrs {
        let decoded = html_escape::decode_html_entities(attr);
        if let Some(found) = extract_marker(&decoded, comment_start, comment_end) {
            return Some(found.to_owned());
        }
    }
    for &attr in attrs {
        let decoded = html_escape::decode_html_entities(attr);
        if let Some(found) = extract_marker(&decoded, bare_start, bare_end) {
            return Some(found.to_owned());
        }
    }
    None
}

/// Extracts all raw values of HTML attribute `attr` from inside opening tags
/// (`<tag ... attr="..." ...>`), ignoring text content outside tags and HTML comments.
fn extract_tag_attrs<'a>(html: &'a str, attr: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let bytes = html.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let Some(rel_lt) = html[i..].find('<') else {
            break;
        };
        i += rel_lt;
        if html[i..].starts_with("<!--") {
            let Some(end) = html[i + 4..].find("-->") else {
                break;
            };
            i += 4 + end + 3;
            continue;
        }
        i += 1;
        // Skip tag name (and closing/declaration tags).
        if bytes.get(i).is_none_or(|b| !b.is_ascii_alphabetic()) {
            continue;
        }
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
            i += 1;
        }
        while i < bytes.len() {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() || bytes[i] == b'>' {
                i = (i + 1).min(bytes.len());
                break;
            }
            if bytes[i] == b'/' {
                i += 1;
                continue;
            }
            let name_start = i;
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && bytes[i] != b'='
                && bytes[i] != b'>'
            {
                i += 1;
            }
            let name = &html[name_start..i];
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let val = if i < bytes.len() && bytes[i] == b'=' {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                    let quote = bytes[i];
                    i += 1;
                    let val_start = i;
                    while i < bytes.len() && bytes[i] != quote {
                        i += 1;
                    }
                    let slice = &html[val_start..i];
                    if i < bytes.len() {
                        i += 1;
                    }
                    Some(slice)
                } else {
                    let val_start = i;
                    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                        i += 1;
                    }
                    Some(&html[val_start..i])
                }
            } else {
                None
            };
            if name.eq_ignore_ascii_case(attr)
                && let Some(v) = val
            {
                out.push(v);
            }
        }
    }
    out
}
