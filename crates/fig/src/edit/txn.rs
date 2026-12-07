//! Low-level atomic transactions, mechanical inverse generation, dirty tracking, and
//! Undo/Redo history for [`Document`](crate::Document).

use std::collections::{HashMap, HashSet};

use crate::edit::schema_check::{FloatPolicy, validate_node_data_with, validate_node_field_with};
use crate::{Document, FigError, Guid, Node, Obj, Val};

/// Low-level mutation applied to a single [`Node`] inside a [`Txn`].
#[derive(Clone, Debug)]
pub enum NodePatch {
    /// Sets and/or removes top-level `NodeChange` fields on an existing node.
    Modify { set: Obj, unset: Vec<String> },
    /// Creates a new node (at `at_index` when restoring a deleted node during undo, or
    /// appended to `Document::nodes` when `None`).
    Create { at_index: Option<usize>, data: Val },
    /// Deletes an existing node from `Document::nodes`.
    Delete,
}

impl NodePatch {
    /// Convenience constructor for creating a new node at the end of `nodeChanges`.
    pub fn create(data: Val) -> Self {
        Self::Create {
            at_index: None,
            data,
        }
    }

    /// Convenience constructor for setting fields on an existing node.
    pub fn set_fields(set: Obj) -> Self {
        Self::Modify {
            set,
            unset: Vec::new(),
        }
    }
}

/// An atomic document transaction with mechanical undo support.
#[derive(Clone, Debug, Default)]
pub struct Txn {
    pub label: String,
    /// Optional key used by [`History`] to coalesce consecutive interactive drag ticks
    /// (for example `"drag:move:1:42"`) into a single undo entry.
    pub coalesce_key: Option<String>,
    pub patches: Vec<(Guid, NodePatch)>,
    /// Blobs appended to `Document::blobs` when this transaction is applied.
    pub add_blobs: Vec<Vec<u8>>,
    /// When set (on an inverse transaction), truncates `Document::blobs` back to this length.
    pub truncate_blobs_to: Option<usize>,
    /// Embedded images (`(sha1_hex, bytes)`) inserted into `Document::images`.
    pub add_images: Vec<(String, Vec<u8>)>,
    /// Image hashes removed when applying an inverse transaction.
    pub remove_images: Vec<String>,
}

impl Txn {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            ..Self::default()
        }
    }

    pub fn with_coalesce(mut self, key: impl Into<String>) -> Self {
        self.coalesce_key = Some(key.into());
        self
    }

    pub fn is_empty(&self) -> bool {
        self.patches.is_empty()
            && self.add_blobs.is_empty()
            && self.truncate_blobs_to.is_none()
            && self.add_images.is_empty()
            && self.remove_images.is_empty()
    }

    pub fn modify(&mut self, id: Guid, set: Obj, unset: Vec<String>) {
        if set.is_empty() && unset.is_empty() {
            return;
        }
        self.patches.push((id, NodePatch::Modify { set, unset }));
    }

    pub fn set_field(&mut self, id: Guid, key: &str, val: Val) {
        let mut set = Obj::with_capacity(1);
        set.insert(key, val);
        self.modify(id, set, Vec::new());
    }

    pub fn unset_field(&mut self, id: Guid, key: impl Into<String>) {
        self.modify(id, Obj::new(), vec![key.into()]);
    }

    pub fn create_node(&mut self, id: Guid, mut data: Val) {
        data.set("guid", id.to_val());
        self.patches.push((id, NodePatch::create(data)));
    }

    pub fn delete_node(&mut self, id: Guid) {
        self.patches.push((id, NodePatch::Delete));
    }

    /// Combines two inverse transactions for coalesced undo: `later_inv` was captured after
    /// `earlier_inv`, so during undo `later_inv` runs first and `earlier_inv` runs second
    /// (meaning `earlier_inv`'s final disposition for any image hash supersedes `later_inv`'s).
    pub fn prepend_earlier_inverse(mut later_inv: Txn, earlier_inv: Txn) -> Txn {
        later_inv.patches.extend(earlier_inv.patches);
        if earlier_inv.truncate_blobs_to.is_some() {
            later_inv.truncate_blobs_to = earlier_inv.truncate_blobs_to;
        }
        later_inv.add_blobs.extend(earlier_inv.add_blobs);
        // Within a single Txn, `apply_txn_with_policy` runs `remove_images` before `add_images`,
        // so process `earlier_inv.remove_images` first and `earlier_inv.add_images` second so
        // `earlier_inv`'s net image state supersedes `later_inv`'s for every touched hash.
        for h in earlier_inv.remove_images {
            later_inv.add_images.retain(|(eh, _)| eh != &h);
            if !later_inv.remove_images.contains(&h) {
                later_inv.remove_images.push(h);
            }
        }
        for (h, b) in earlier_inv.add_images {
            later_inv.remove_images.retain(|x| x != &h);
            later_inv.add_images.retain(|(eh, _)| eh != &h);
            later_inv.add_images.push((h, b));
        }
        later_inv
    }
}

/// Scope of changes produced by [`Document::apply_txn`], used to invalidate only affected
/// pages/tiles and avoid discarding decoded image caches when images did not change.
#[derive(Clone, Debug, Default)]
pub struct Dirty {
    pub nodes: HashSet<Guid>,
    pub pages: HashSet<Guid>,
    pub images_changed: bool,
}

/// Bounded undo/redo stack for an open [`Document`].
#[derive(Clone, Debug)]
struct UndoEntry {
    label: String,
    coalesce: Option<String>,
    inv: Txn,
    before_state: u64,
    after_state: u64,
}

#[derive(Clone, Debug)]
struct RedoEntry {
    label: String,
    txn: Txn,
    before_state: u64,
    after_state: u64,
}

#[derive(Clone, Debug)]
pub struct History {
    undo_stack: Vec<UndoEntry>,
    redo_stack: Vec<RedoEntry>,
    max_entries: usize,
    state_id: u64,
    next_state_id: u64,
}

impl Default for History {
    fn default() -> Self {
        Self::new(200)
    }
}

impl History {
    pub fn new(max_entries: usize) -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            max_entries: max_entries.max(1),
            state_id: 0,
            next_state_id: 1,
        }
    }

    /// Exact logical document state identifier across commits, Undos, and Redos (unlike
    /// [`Document::revision`], which increments monotonically to invalidate render caches).
    pub fn state_id(&self) -> u64 {
        self.state_id
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    pub fn undo_labels(&self) -> Vec<&str> {
        self.undo_stack.iter().map(|e| e.label.as_str()).collect()
    }

    pub fn redo_labels(&self) -> Vec<&str> {
        self.redo_stack.iter().map(|e| e.label.as_str()).collect()
    }

    /// Applies `txn` to `doc` and records its mechanical inverse on the undo stack,
    /// coalescing consecutive transactions that share a non-`None` `coalesce_key`.
    pub fn execute(&mut self, doc: &mut Document, txn: Txn) -> Result<Dirty, FigError> {
        if txn.is_empty() {
            return Ok(Dirty::default());
        }
        let label = txn.label.clone();
        let coalesce = txn.coalesce_key.clone();
        let (inv, dirty) = doc.apply_txn(&txn)?;
        self.redo_stack.clear();
        let prev_state = self.state_id;
        let new_state = self.next_state_id;
        self.next_state_id += 1;
        self.state_id = new_state;

        if let Some(ref key) = coalesce
            && let Some(last) = self.undo_stack.last_mut()
            && last.coalesce.as_ref() == Some(key)
        {
            let combined = Txn::prepend_earlier_inverse(inv, std::mem::take(&mut last.inv));
            last.inv = combined;
            last.after_state = new_state;
            return Ok(dirty);
        }

        if self.undo_stack.len() >= self.max_entries {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(UndoEntry {
            label,
            coalesce,
            inv,
            before_state: prev_state,
            after_state: new_state,
        });
        Ok(dirty)
    }

    /// Breaks coalescing so the next drag gesture starts a fresh undo entry.
    pub fn seal_coalesce(&mut self) {
        if let Some(last) = self.undo_stack.last_mut() {
            last.coalesce = None;
        }
    }

    /// Undoes the most recent committed entry.
    pub fn undo(&mut self, doc: &mut Document) -> Result<Option<(String, Dirty)>, FigError> {
        let Some(entry) = self.undo_stack.pop() else {
            return Ok(None);
        };
        let (redo_txn, dirty) =
            match doc.apply_txn_with_policy(&entry.inv, FloatPolicy::PreserveExisting) {
                Ok(res) => res,
                Err(e) => {
                    self.undo_stack.push(UndoEntry {
                        coalesce: None,
                        ..entry
                    });
                    return Err(e);
                }
            };
        self.state_id = entry.before_state;
        let label = entry.label;
        self.redo_stack.push(RedoEntry {
            label: label.clone(),
            txn: redo_txn,
            before_state: entry.before_state,
            after_state: entry.after_state,
        });
        Ok(Some((label, dirty)))
    }

    /// Redoes the most recently undone entry.
    pub fn redo(&mut self, doc: &mut Document) -> Result<Option<(String, Dirty)>, FigError> {
        let Some(entry) = self.redo_stack.pop() else {
            return Ok(None);
        };
        let (inv, dirty) =
            match doc.apply_txn_with_policy(&entry.txn, FloatPolicy::PreserveExisting) {
                Ok(res) => res,
                Err(e) => {
                    self.redo_stack.push(entry);
                    return Err(e);
                }
            };
        self.state_id = entry.after_state;
        let label = entry.label;
        self.undo_stack.push(UndoEntry {
            label: label.clone(),
            coalesce: None,
            inv,
            before_state: entry.before_state,
            after_state: entry.after_state,
        });
        Ok(Some((label, dirty)))
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }
}

impl Document {
    /// Validates `txn` against this document's Kiwi schema and parent-cycle rules, applies it
    /// atomically, and returns `(inverse_txn, dirty_scope)`.
    ///
    /// If validation or cycle checking fails, `self` is left completely untouched.
    pub fn apply_txn(&mut self, txn: &Txn) -> Result<(Txn, Dirty), FigError> {
        self.apply_txn_with_policy(txn, FloatPolicy::FiniteF32)
    }

    fn apply_txn_with_policy(
        &mut self,
        txn: &Txn,
        floats: FloatPolicy,
    ) -> Result<(Txn, Dirty), FigError> {
        if txn.is_empty() {
            return Ok((Txn::new(format!("Undo {}", txn.label)), Dirty::default()));
        }

        let schema = self.decoded_schema()?;

        // 1. Validate every patch up front against the file's Kiwi schema and existence rules.
        let mut simulated_exists = SimulatedExists::new(&self.index);
        for (id, patch) in &txn.patches {
            let at = format!("node {id}");
            match patch {
                NodePatch::Modify { set, unset } => {
                    if !simulated_exists.contains(id) {
                        return Err(FigError::malformed(format!(
                            "{at}: cannot modify missing node"
                        )));
                    }
                    if unset.iter().any(|k| k == "guid") {
                        return Err(FigError::malformed(format!("{at}: cannot unset guid")));
                    }
                    if let Some(g) = set.get("guid").and_then(Val::as_guid)
                        && g != *id
                    {
                        return Err(FigError::malformed(format!(
                            "{at}: cannot change node guid to {g}"
                        )));
                    }
                    for (k, v) in set.iter() {
                        validate_node_field_with(&schema, k, v, &at, floats)?;
                    }
                }
                NodePatch::Create { data, .. } => {
                    if simulated_exists.contains(id) {
                        return Err(FigError::malformed(format!(
                            "{at}: node with guid already exists"
                        )));
                    }
                    let data_guid = data.get("guid").and_then(Val::as_guid);
                    if data_guid != Some(*id) {
                        return Err(FigError::malformed(format!(
                            "{at}: created data guid {data_guid:?} does not match {id}"
                        )));
                    }
                    validate_node_data_with(&schema, data, &at, floats)?;
                    simulated_exists.insert(*id);
                }
                NodePatch::Delete => {
                    if !simulated_exists.remove(id) {
                        return Err(FigError::malformed(format!(
                            "{at}: cannot delete missing node"
                        )));
                    }
                    if self.root == Some(*id) {
                        return Err(FigError::malformed(format!(
                            "{at}: cannot delete DOCUMENT root"
                        )));
                    }
                }
            }
        }

        // 2. Stage nodes so parent-cycle checks run before committing any mutation to `self`.
        let mut staged_nodes = self.nodes.clone();
        let mut staged_index = self.index.clone();
        let mut hierarchy_touched: HashSet<Guid> = HashSet::new();
        let mut parent_touched: HashSet<Guid> = HashSet::new();
        let mut type_touched: HashSet<Guid> = HashSet::new();
        let mut deleted_ids: HashSet<Guid> = HashSet::new();
        let mut removed_symbols: HashSet<Guid> = HashSet::new();
        let mut removed_prop_defs: HashSet<Guid> = HashSet::new();
        let mut dirty = Dirty::default();
        let mut inv_patches: Vec<(Guid, NodePatch)> = Vec::with_capacity(txn.patches.len());

        // Record pre-edit pages of touched nodes so moved/deleted nodes mark their old page dirty.
        for (id, _) in &txn.patches {
            dirty.nodes.insert(*id);
            if let Some(p) = self.page_of(*id) {
                dirty.pages.insert(p);
            }
        }

        let mut patch_i = 0usize;
        let mut index_dirty = false;
        while patch_i < txn.patches.len() {
            if matches!(txn.patches[patch_i].1, NodePatch::Delete) {
                if index_dirty {
                    rebuild_index(&staged_nodes, &mut staged_index);
                    index_dirty = false;
                }
                let run_start = patch_i;
                while patch_i < txn.patches.len()
                    && matches!(txn.patches[patch_i].1, NodePatch::Delete)
                {
                    patch_i += 1;
                }
                let mut to_remove: Vec<usize> = txn.patches[run_start..patch_i]
                    .iter()
                    .map(|(id, _)| staged_index[id])
                    .collect();
                to_remove.sort_unstable();
                let mut remove_iter = to_remove.iter().copied().peekable();
                let mut kept = Vec::with_capacity(staged_nodes.len() - to_remove.len());
                let mut removed_nodes: Vec<(usize, Node)> = Vec::with_capacity(to_remove.len());
                for (idx, node) in staged_nodes.into_iter().enumerate() {
                    if remove_iter.peek().is_some_and(|&r_idx| r_idx == idx) {
                        remove_iter.next();
                        deleted_ids.insert(node.id);
                        if node.kind == "SYMBOL"
                            || self
                                .index
                                .get(&node.id)
                                .is_some_and(|&orig_i| self.nodes[orig_i].kind == "SYMBOL")
                        {
                            removed_symbols.insert(node.id);
                        }
                        record_prop_defs(&node.data, &mut removed_prop_defs);
                        if let Some(&orig_i) = self.index.get(&node.id) {
                            record_prop_defs(&self.nodes[orig_i].data, &mut removed_prop_defs);
                        }
                        removed_nodes.push((idx, node));
                    } else {
                        kept.push(node);
                    }
                }
                staged_nodes = kept;
                rebuild_index(&staged_nodes, &mut staged_index);
                // Push in descending original index so `inv_patches.reverse()` restores in
                // ascending original index order, putting every node back at its exact prior slot.
                for (orig_idx, removed) in removed_nodes.into_iter().rev() {
                    inv_patches.push((
                        removed.id,
                        NodePatch::Create {
                            at_index: Some(orig_idx),
                            data: removed.data,
                        },
                    ));
                }
                continue;
            }
            let (id, patch) = &txn.patches[patch_i];
            patch_i += 1;
            match patch {
                NodePatch::Modify { set, unset } => {
                    if index_dirty {
                        rebuild_index(&staged_nodes, &mut staged_index);
                        index_dirty = false;
                    }
                    let idx = staged_index[id];
                    let node = &mut staged_nodes[idx];
                    let old_kind = node.kind.clone();
                    let Val::Obj(ref mut map) = node.data else {
                        return Err(FigError::malformed(format!(
                            "node {id}: data is not an object"
                        )));
                    };
                    // The inverse restores each key's state from before this patch, so a
                    // patch that both unsets and sets a key still undoes to the original.
                    let mut inv_set = Obj::new();
                    let mut inv_unset = Vec::new();
                    let mut touched_keys = HashSet::new();
                    let keys: Vec<String> = unset
                        .iter()
                        .cloned()
                        .chain(set.keys().map(str::to_string))
                        .collect();
                    for key in &keys {
                        let key = key.as_str();
                        if !touched_keys.insert(key) {
                            continue;
                        }
                        match map.get_raw(key) {
                            Some(old_raw) => {
                                if key == "componentPropDefs" {
                                    record_removed_prop_defs(
                                        old_raw,
                                        set.get("componentPropDefs"),
                                        &mut removed_prop_defs,
                                    );
                                }
                                inv_set.insert(key, old_raw.clone());
                            }
                            None if set.contains_key(key) => inv_unset.push(key.to_string()),
                            None => {}
                        }
                    }
                    for key in unset {
                        map.remove(key);
                    }
                    for (key, new_val) in set.iter() {
                        map.insert(key, new_val.clone());
                    }
                    let rebuilt = Node::from_data(node.data.clone()).ok_or_else(|| {
                        FigError::malformed(format!("node {id}: invalid node after modify"))
                    })?;
                    if matches!(floats, FloatPolicy::FiniteF32) {
                        if old_kind == "DOCUMENT" && rebuilt.kind != "DOCUMENT" {
                            return Err(FigError::malformed(format!(
                                "node {id}: cannot change type of DOCUMENT root"
                            )));
                        }
                        if old_kind == "CANVAS" && rebuilt.kind != "CANVAS" {
                            return Err(FigError::malformed(format!(
                                "node {id}: cannot change type of CANVAS page"
                            )));
                        }
                    }
                    if touched_keys.contains("parentIndex") {
                        parent_touched.insert(*id);
                        hierarchy_touched.insert(*id);
                    }
                    if touched_keys.contains("type") {
                        type_touched.insert(*id);
                        hierarchy_touched.insert(*id);
                        if old_kind == "SYMBOL" && rebuilt.kind != "SYMBOL" {
                            removed_symbols.insert(*id);
                        }
                    }
                    *node = rebuilt;
                    inv_patches.push((
                        *id,
                        NodePatch::Modify {
                            set: inv_set,
                            unset: inv_unset,
                        },
                    ));
                }
                NodePatch::Create { at_index, data } => {
                    let node = Node::from_data(data.clone()).ok_or_else(|| {
                        FigError::malformed(format!("node {id}: invalid created node"))
                    })?;
                    hierarchy_touched.insert(*id);
                    parent_touched.insert(*id);
                    type_touched.insert(*id);
                    match at_index {
                        Some(pos) if *pos <= staged_nodes.len() => {
                            staged_nodes.insert(*pos, node);
                            index_dirty = true;
                        }
                        _ => {
                            if !index_dirty {
                                staged_index.insert(*id, staged_nodes.len());
                            }
                            staged_nodes.push(node);
                        }
                    }
                    inv_patches.push((*id, NodePatch::Delete));
                }
                NodePatch::Delete => unreachable!("handled in contiguous Delete batch"),
            }
        }
        if index_dirty {
            rebuild_index(&staged_nodes, &mut staged_index);
        }

        // Verify cycle-freedom and hierarchy integrity before committing staged state.
        crate::doc::check_parent_links(&staged_nodes, &staged_index)?;
        if matches!(floats, FloatPolicy::FiniteF32) {
            check_page_hierarchy(
                &staged_nodes,
                &staged_index,
                &hierarchy_touched,
                &parent_touched,
                &type_touched,
                &deleted_ids,
                &removed_symbols,
                &removed_prop_defs,
            )?;
        }

        // Inverse patches must run in reverse order of application!
        inv_patches.reverse();

        // 3. Apply blobs and images.
        let blobs_before = self.blobs.len();
        let mut inv_truncate_blobs = None;
        let mut inv_add_blobs = Vec::new();
        if let Some(trunc) = txn.truncate_blobs_to
            && trunc < self.blobs.len()
        {
            inv_add_blobs = self.blobs[trunc..].to_vec();
            self.blobs.truncate(trunc);
        }
        if !txn.add_blobs.is_empty() {
            if inv_truncate_blobs.is_none() {
                inv_truncate_blobs = Some(blobs_before.min(self.blobs.len()));
            }
            self.blobs.extend(txn.add_blobs.iter().cloned());
        }

        let mut inv_add_images = Vec::new();
        let mut inv_remove_images = Vec::new();
        for hash in &txn.remove_images {
            if let Some(prev_bytes) = self.images.remove(hash) {
                dirty.images_changed = true;
                inv_add_images.push((hash.clone(), prev_bytes));
            }
        }
        for (hash, bytes) in &txn.add_images {
            let key = hash.to_ascii_lowercase();
            match self.images.insert(key.clone(), bytes.clone()) {
                Some(prev_bytes) => {
                    if prev_bytes != *bytes {
                        dirty.images_changed = true;
                    }
                    inv_add_images.push((key, prev_bytes));
                }
                None => {
                    dirty.images_changed = true;
                    inv_remove_images.push(key);
                }
            }
        }

        // 4. Commit staged nodes and update revision / instance numbers.
        self.nodes = staged_nodes;
        self.index = staged_index;
        self.bump_after_edit(dirty.images_changed);

        // Also record post-edit pages of touched nodes (e.g. created or reparented across pages).
        for (id, _) in &txn.patches {
            if let Some(p) = self.page_of(*id) {
                dirty.pages.insert(p);
            }
        }

        let inv = Txn {
            label: format!("Undo {}", txn.label),
            coalesce_key: None,
            patches: inv_patches,
            add_blobs: inv_add_blobs,
            truncate_blobs_to: inv_truncate_blobs,
            add_images: inv_add_images,
            remove_images: inv_remove_images,
        };
        Ok((inv, dirty))
    }
}

/// Tracks node existence across a transaction's patch sequence as a delta over
/// `Document::index`, avoiding an O(N) clone of every node key on transactions that touch
/// only a subset of nodes.
///
/// Invariant: `created` contains only IDs absent from `base`, and `deleted` contains only IDs
/// present in `base`.
struct SimulatedExists<'a> {
    base: &'a HashMap<Guid, usize>,
    created: HashSet<Guid>,
    deleted: HashSet<Guid>,
}

impl<'a> SimulatedExists<'a> {
    fn new(base: &'a HashMap<Guid, usize>) -> Self {
        Self {
            base,
            created: HashSet::new(),
            deleted: HashSet::new(),
        }
    }

    fn contains(&self, id: &Guid) -> bool {
        self.created.contains(id) || (self.base.contains_key(id) && !self.deleted.contains(id))
    }

    fn insert(&mut self, id: Guid) {
        if self.base.contains_key(&id) {
            self.deleted.remove(&id);
        } else {
            self.created.insert(id);
        }
    }

    fn remove(&mut self, id: &Guid) -> bool {
        if self.created.remove(id) {
            return true;
        }
        self.base.contains_key(id) && self.deleted.insert(*id)
    }
}

fn cannot_draw_structural_children(kind: &str) -> bool {
    matches!(kind, "TEXT" | "INSTANCE" | "CONNECTOR")
}

fn record_prop_defs_val(val: &Val, out: &mut HashSet<Guid>) {
    for def in val.items() {
        if let Some(id) = def.get("id").and_then(Val::as_guid) {
            out.insert(id);
        }
    }
}

fn record_removed_prop_defs(old_val: &Val, new_val: Option<&Val>, out: &mut HashSet<Guid>) {
    let old_items = old_val.items();
    if old_items.is_empty() {
        return;
    }
    let Some(new_val) = new_val else {
        record_prop_defs_val(old_val, out);
        return;
    };
    let new_items = new_val.items();
    if new_items.is_empty() {
        record_prop_defs_val(old_val, out);
        return;
    }
    let mut kept = HashSet::with_capacity(new_items.len());
    record_prop_defs_val(new_val, &mut kept);
    for def in old_items {
        if let Some(id) = def.get("id").and_then(Val::as_guid)
            && !kept.contains(&id)
        {
            out.insert(id);
        }
    }
}

fn record_prop_defs(data: &Val, out: &mut HashSet<Guid>) {
    if let Some(defs) = data.get("componentPropDefs") {
        record_prop_defs_val(defs, out);
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal hierarchy validator threading staged transaction deltas"
)]
fn check_page_hierarchy(
    nodes: &[Node],
    index: &HashMap<Guid, usize>,
    touched: &HashSet<Guid>,
    parent_touched: &HashSet<Guid>,
    type_touched: &HashSet<Guid>,
    deleted_ids: &HashSet<Guid>,
    removed_symbols: &HashSet<Guid>,
    removed_prop_defs: &HashSet<Guid>,
) -> Result<(), FigError> {
    let gone_ids: HashSet<Guid> = deleted_ids
        .iter()
        .copied()
        .filter(|id| !index.contains_key(id))
        .collect();
    if !gone_ids.is_empty() {
        for node in nodes {
            if let Some(pid) = node.parent
                && gone_ids.contains(&pid)
            {
                return Err(FigError::malformed(format!(
                    "node {}: parent {pid} was deleted without deleting or reparenting its children",
                    node.id
                )));
            }
        }
    }
    let gone_symbols: HashSet<Guid> = removed_symbols
        .iter()
        .copied()
        .filter(|id| !index.get(id).is_some_and(|&i| nodes[i].kind == "SYMBOL"))
        .collect();
    let mut gone_prop_defs: HashSet<Guid> = removed_prop_defs.clone();
    if !gone_prop_defs.is_empty() {
        'nodes: for node in nodes {
            if let Some(defs) = node.data.get("componentPropDefs") {
                for def in defs.items() {
                    if let Some(id) = def.get("id").and_then(Val::as_guid)
                        && gone_prop_defs.remove(&id)
                        && gone_prop_defs.is_empty()
                    {
                        break 'nodes;
                    }
                }
            }
        }
    }
    if (!gone_ids.is_empty() || !gone_symbols.is_empty() || !gone_prop_defs.is_empty())
        && let Some((node_id, kind, ref_kind)) = crate::resolve::find_deleted_symbol_reference(
            nodes,
            &gone_ids,
            &gone_symbols,
            &gone_prop_defs,
        )
    {
        return match ref_kind {
            crate::resolve::DeletedRefKind::Symbol(sym_id) => {
                if gone_ids.contains(&sym_id) {
                    Err(FigError::malformed(format!(
                        "cannot delete component master {sym_id} while surviving {kind} {node_id} references it"
                    )))
                } else {
                    Err(FigError::malformed(format!(
                        "cannot change component master {sym_id} from SYMBOL while surviving {kind} {node_id} references it"
                    )))
                }
            }
            crate::resolve::DeletedRefKind::PropDef(def_id) => Err(FigError::malformed(format!(
                "cannot remove component property definition {def_id} while surviving {kind} {node_id} inherits from it"
            ))),
        };
    }
    if touched.is_empty() {
        return Ok(());
    }
    let indexed_root = nodes.iter().find(|n| n.kind == "DOCUMENT").map(|n| n.id);
    let is_indexed_root =
        |n: &Node| Some(n.id) == indexed_root && n.kind == "DOCUMENT" && n.parent.is_none();
    let mut reachable = HashSet::new();
    let mut check_type_touched_children = false;
    for &id in touched {
        let Some(&idx) = index.get(&id) else {
            continue;
        };
        let node = &nodes[idx];
        let parent = node
            .parent
            .and_then(|pid| index.get(&pid))
            .map(|&pi| &nodes[pi]);
        let parent_kind = parent.map(|p| p.kind.as_str());
        match node.kind.as_str() {
            "DOCUMENT" => {
                if node.parent.is_some() {
                    return Err(FigError::malformed(format!(
                        "node {id}: DOCUMENT root cannot have a parent"
                    )));
                }
                if nodes
                    .iter()
                    .filter(|n| n.kind == "DOCUMENT")
                    .take(2)
                    .count()
                    > 1
                {
                    return Err(FigError::malformed(format!(
                        "node {id}: document cannot contain more than one DOCUMENT root"
                    )));
                }
                if let Some(bad_child) = nodes
                    .iter()
                    .find(|c| c.parent == Some(id) && c.kind != "CANVAS")
                {
                    return Err(FigError::malformed(format!(
                        "node {}: {} cannot be parented directly under DOCUMENT {id}",
                        bad_child.id, bad_child.kind
                    )));
                }
            }
            "CANVAS" => {
                if !parent.is_some_and(is_indexed_root) {
                    return Err(FigError::malformed(format!(
                        "node {id}: CANVAS page must be parented directly under the indexed DOCUMENT root"
                    )));
                }
                if type_touched.contains(&id) {
                    check_type_touched_children = true;
                }
            }
            other => {
                if parent_kind == Some("DOCUMENT") {
                    return Err(FigError::malformed(format!(
                        "node {id}: {other} cannot be parented directly under DOCUMENT"
                    )));
                }
                if type_touched.contains(&id) {
                    check_type_touched_children = true;
                }
                if parent_touched.contains(&id) {
                    // Cycles have already been rejected. Check shared ancestors once per batch.
                    let mut ancestor = node;
                    while reachable.insert(ancestor.id) {
                        let parent = ancestor
                            .parent
                            .and_then(|p| index.get(&p))
                            .map(|&i| &nodes[i]);
                        let Some(parent) = parent else {
                            return Err(FigError::malformed(format!(
                                "node {id}: edited parent chain does not reach a page"
                            )));
                        };
                        if cannot_draw_structural_children(&parent.kind) {
                            return Err(FigError::malformed(format!(
                                "node {id}: cannot parent {other} under {} node {}",
                                parent.kind, parent.id
                            )));
                        }
                        if ancestor.kind == "CANVAS" && is_indexed_root(parent) {
                            break;
                        }
                        if ancestor.kind == "CANVAS" || parent.kind == "DOCUMENT" {
                            return Err(FigError::malformed(format!(
                                "node {id}: edited parent chain does not reach a page under the indexed DOCUMENT root"
                            )));
                        }
                        ancestor = parent;
                    }
                }
            }
        }
    }
    // Validate surviving children of created or retyped non-DOCUMENT nodes in one O(N) pass so
    // `Delete(P) + Create(P, ...)` and `Create(X, ...)` adopting pre-existing dangling orphans
    // cannot attach children to non-container kinds or leave CANVAS/DOCUMENT under a non-DOCUMENT.
    if check_type_touched_children {
        for child in nodes {
            let Some(pid) = child.parent else {
                continue;
            };
            if !type_touched.contains(&pid) {
                continue;
            }
            let Some(parent) = index.get(&pid).and_then(|&pi| nodes.get(pi)) else {
                continue;
            };
            if parent.kind == "DOCUMENT" {
                continue;
            }
            if cannot_draw_structural_children(&parent.kind) {
                return Err(FigError::malformed(format!(
                    "node {pid}: {} node cannot have child {}",
                    parent.kind, child.id
                )));
            }
            if child.kind == "DOCUMENT" {
                return Err(FigError::malformed(format!(
                    "node {}: DOCUMENT root cannot have a parent",
                    child.id
                )));
            }
            if child.kind == "CANVAS" {
                return Err(FigError::malformed(format!(
                    "node {}: CANVAS page must be parented directly under the indexed DOCUMENT root",
                    child.id
                )));
            }
        }
    }
    Ok(())
}

fn rebuild_index(nodes: &[Node], index: &mut HashMap<Guid, usize>) {
    index.clear();
    index.reserve(nodes.len());
    for (i, n) in nodes.iter().enumerate() {
        index.insert(n.id, i);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::intern;

    fn open_fixture() -> (Document, Guid) {
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig");
        let doc = Document::open(path).expect("structure.fig fixture opens");
        let page = doc.pages[0];
        (doc, page)
    }

    fn make_node_data(id: Guid, parent: Option<Guid>, kind: &str, name: &str, pos: &str) -> Val {
        let mut obj = Obj::new();
        obj.insert("guid", id.to_val());
        obj.insert("type", Val::Enum(intern(kind)));
        obj.insert("name", Val::Str(name.into()));
        obj.insert("visible", Val::Bool(true));
        if let Some(pid) = parent {
            obj.insert(
                "parentIndex",
                Val::Obj(Obj::from([
                    ("guid", pid.to_val()),
                    ("position", Val::Str(pos.into())),
                ])),
            );
        }
        Val::Obj(obj)
    }

    fn prop_def(id: Guid, name: &str, parent_def: Option<Guid>) -> Val {
        let mut obj = Obj::from([
            ("id", id.to_val()),
            ("name", Val::Str(name.into())),
            ("type", Val::Enum(intern("BOOL"))),
            (
                "initialValue",
                Val::Obj(Obj::from([("boolValue", Val::Bool(true))])),
            ),
        ]);
        if let Some(pid) = parent_def {
            obj.insert("parentPropDefId", pid.to_val());
        }
        Val::Obj(obj)
    }

    fn assert_txn_err_atomic(doc: &mut Document, txn: &Txn, needle: &str) {
        let rev_before = doc.revision;
        let len_before = doc.nodes.len();
        let err = doc
            .apply_txn(txn)
            .expect_err("expected transaction to fail atomically");
        let msg = err.to_string();
        assert!(
            msg.contains(needle),
            "expected error containing {needle:?}, got {msg:?}"
        );
        assert_eq!(doc.revision, rev_before);
        assert_eq!(doc.nodes.len(), len_before);
    }

    #[test]
    fn simulated_exists_delta_tracking_handles_all_patch_transitions() {
        let (mut doc, page) = open_fixture();
        let base_id = Guid(950, 1);
        let fresh_id = Guid(950, 2);
        let ephemeral_id = Guid(950, 3);
        let missing_id = Guid(950, 99);

        // Seed a committed base node.
        let mut seed = Txn::new("seed base frame");
        seed.create_node(
            base_id,
            make_node_data(base_id, Some(page), "FRAME", "Base", "!"),
        );
        doc.apply_txn(&seed).unwrap();

        // Modify-only on an existing node succeeds without whole-doc key copy.
        let mut modify_base = Txn::new("modify base");
        modify_base.set_field(base_id, "name", Val::Str("BaseRenamed".into()));
        doc.apply_txn(&modify_base).unwrap();
        assert_eq!(doc.node(base_id).unwrap().name, "BaseRenamed");

        // Create + Modify in one txn succeeds.
        let mut create_modify = Txn::new("create then modify");
        create_modify.create_node(
            fresh_id,
            make_node_data(fresh_id, Some(page), "FRAME", "Fresh", "\""),
        );
        create_modify.set_field(fresh_id, "name", Val::Str("FreshUpdated".into()));
        doc.apply_txn(&create_modify).unwrap();
        assert_eq!(doc.node(fresh_id).unwrap().name, "FreshUpdated");

        // Create + Delete of a fresh ID in one txn succeeds and leaves it absent.
        let mut create_delete = Txn::new("create then delete");
        create_delete.create_node(
            ephemeral_id,
            make_node_data(ephemeral_id, Some(page), "FRAME", "Temp", "#"),
        );
        create_delete.delete_node(ephemeral_id);
        doc.apply_txn(&create_delete).unwrap();
        assert!(doc.node(ephemeral_id).is_none());

        // Create + Delete + Create + Modify on a fresh ID succeeds.
        let mut create_delete_recreate = Txn::new("create delete recreate modify");
        create_delete_recreate.create_node(
            ephemeral_id,
            make_node_data(ephemeral_id, Some(page), "FRAME", "Temp1", "#"),
        );
        create_delete_recreate.delete_node(ephemeral_id);
        create_delete_recreate.create_node(
            ephemeral_id,
            make_node_data(ephemeral_id, Some(page), "FRAME", "Temp2", "#"),
        );
        create_delete_recreate.set_field(ephemeral_id, "name", Val::Str("TempFinal".into()));
        doc.apply_txn(&create_delete_recreate).unwrap();
        assert_eq!(doc.node(ephemeral_id).unwrap().name, "TempFinal");

        // Delete + Create + Modify on an existing base ID succeeds.
        let mut delete_recreate = Txn::new("delete recreate modify base");
        delete_recreate.delete_node(base_id);
        delete_recreate.create_node(
            base_id,
            make_node_data(base_id, Some(page), "FRAME", "BaseReborn", "!"),
        );
        delete_recreate.set_field(base_id, "name", Val::Str("BaseRebornEdited".into()));
        doc.apply_txn(&delete_recreate).unwrap();
        assert_eq!(doc.node(base_id).unwrap().name, "BaseRebornEdited");

        // Invalid transitions must fail atomically with matching errors:
        // 1. Modify missing node
        let mut mod_missing = Txn::new("modify missing");
        mod_missing.set_field(missing_id, "name", Val::Str("Nope".into()));
        assert_txn_err_atomic(&mut doc, &mod_missing, "cannot modify missing node");

        // 2. Delete missing node
        let mut del_missing = Txn::new("delete missing");
        del_missing.delete_node(missing_id);
        assert_txn_err_atomic(&mut doc, &del_missing, "cannot delete missing node");

        // 3. Duplicate Create on existing base node
        let mut dup_create_existing = Txn::new("dup create existing");
        dup_create_existing.create_node(
            base_id,
            make_node_data(base_id, Some(page), "FRAME", "Dup", "!"),
        );
        assert_txn_err_atomic(&mut doc, &dup_create_existing, "already exists");

        // 4. Duplicate Create on fresh node
        let mut dup_create_fresh = Txn::new("dup create fresh");
        dup_create_fresh.create_node(
            missing_id,
            make_node_data(missing_id, Some(page), "FRAME", "A", "$"),
        );
        dup_create_fresh.create_node(
            missing_id,
            make_node_data(missing_id, Some(page), "FRAME", "B", "$"),
        );
        assert_txn_err_atomic(&mut doc, &dup_create_fresh, "already exists");

        // 5. Double Delete on existing base node
        let mut double_del = Txn::new("double delete");
        double_del.delete_node(base_id);
        double_del.delete_node(base_id);
        assert_txn_err_atomic(&mut doc, &double_del, "cannot delete missing node");

        // 6. Delete + Modify on existing base node
        let mut del_then_mod = Txn::new("delete then modify");
        del_then_mod.delete_node(base_id);
        del_then_mod.set_field(base_id, "name", Val::Str("Ghost".into()));
        assert_txn_err_atomic(&mut doc, &del_then_mod, "cannot modify missing node");

        // 7. Delete + Create + Create on existing base node
        let mut del_create_dup = Txn::new("delete create create");
        del_create_dup.delete_node(base_id);
        del_create_dup.create_node(
            base_id,
            make_node_data(base_id, Some(page), "FRAME", "R1", "!"),
        );
        del_create_dup.create_node(
            base_id,
            make_node_data(base_id, Some(page), "FRAME", "R2", "!"),
        );
        assert_txn_err_atomic(&mut doc, &del_create_dup, "already exists");

        // 8. Delete + Create + Delete + Modify on existing base node (catches broken base/created
        //    invariant where a recreated base ID is placed in `created` instead of clearing `deleted`).
        let mut del_create_del_mod = Txn::new("delete create delete modify");
        del_create_del_mod.delete_node(base_id);
        del_create_del_mod.create_node(
            base_id,
            make_node_data(base_id, Some(page), "FRAME", "R1", "!"),
        );
        del_create_del_mod.delete_node(base_id);
        del_create_del_mod.set_field(base_id, "name", Val::Str("GhostAfterReborn".into()));
        assert_txn_err_atomic(&mut doc, &del_create_del_mod, "cannot modify missing node");

        // 9. Delete + Create + Delete + Delete on existing base node
        let mut del_create_del_del = Txn::new("delete create delete delete");
        del_create_del_del.delete_node(base_id);
        del_create_del_del.create_node(
            base_id,
            make_node_data(base_id, Some(page), "FRAME", "R1", "!"),
        );
        del_create_del_del.delete_node(base_id);
        del_create_del_del.delete_node(base_id);
        assert_txn_err_atomic(&mut doc, &del_create_del_del, "cannot delete missing node");

        // 10. Create + Delete + Modify and Create + Delete + Delete on fresh node
        let mut create_del_mod = Txn::new("create delete modify");
        create_del_mod.create_node(
            missing_id,
            make_node_data(missing_id, Some(page), "FRAME", "Tmp", "$"),
        );
        create_del_mod.delete_node(missing_id);
        create_del_mod.set_field(missing_id, "name", Val::Str("Ghost".into()));
        assert_txn_err_atomic(&mut doc, &create_del_mod, "cannot modify missing node");

        let mut create_del_del = Txn::new("create delete delete");
        create_del_del.create_node(
            missing_id,
            make_node_data(missing_id, Some(page), "FRAME", "Tmp", "$"),
        );
        create_del_del.delete_node(missing_id);
        create_del_del.delete_node(missing_id);
        assert_txn_err_atomic(&mut doc, &create_del_del, "cannot delete missing node");

        // 11. Valid Delete + Create + Delete on existing base node removes it cleanly.
        let mut del_create_del = Txn::new("delete create delete");
        del_create_del.delete_node(base_id);
        del_create_del.create_node(
            base_id,
            make_node_data(base_id, Some(page), "FRAME", "Transient", "!"),
        );
        del_create_del.delete_node(base_id);
        doc.apply_txn(&del_create_del).unwrap();
        assert!(doc.node(base_id).is_none());

        // 12. Deleting DOCUMENT root is still rejected.
        let root = doc.root.expect("fixture has DOCUMENT root");
        let mut del_root = Txn::new("delete root");
        del_root.delete_node(root);
        assert_txn_err_atomic(&mut doc, &del_root, "cannot delete DOCUMENT root");
    }

    #[test]
    fn modify_component_prop_defs_tracks_only_removed_ids_and_guards_inherited_refs() {
        let (mut doc, page) = open_fixture();
        let owner_sym = Guid(951, 1);
        let child_sym = Guid(951, 2);
        let peer_sym = Guid(951, 3);
        let def_inherited = Guid(951, 10);
        let def_extra = Guid(951, 11);
        let def_child = Guid(951, 12);

        let mut setup = Txn::new("setup owner and inheriting child symbols");
        setup.create_node(
            owner_sym,
            make_node_data(owner_sym, Some(page), "SYMBOL", "Owner", "!"),
        );
        setup.create_node(
            child_sym,
            make_node_data(child_sym, Some(page), "SYMBOL", "Child", "\""),
        );
        setup.create_node(
            peer_sym,
            make_node_data(peer_sym, Some(page), "SYMBOL", "Peer", "#"),
        );
        setup.set_field(
            owner_sym,
            "componentPropDefs",
            Val::Arr(vec![
                prop_def(def_inherited, "Visible", None),
                prop_def(def_extra, "Unused", None),
            ]),
        );
        setup.set_field(
            child_sym,
            "componentPropDefs",
            Val::Arr(vec![prop_def(def_child, "Visible", Some(def_inherited))]),
        );
        doc.apply_txn(&setup).unwrap();

        // Direct check on helper: keeping all old IDs records nothing; removing one records only
        // the absent ID; unset (`None`) and non-list values record all old IDs.
        let old_defs = Val::Arr(vec![
            prop_def(def_inherited, "Visible", None),
            prop_def(def_extra, "Unused", None),
        ]);
        let kept_all = Val::Arr(vec![
            prop_def(def_inherited, "VisibleRenamed", None),
            prop_def(def_extra, "Unused", None),
            prop_def(Guid(951, 99), "Added", None),
        ]);
        let mut out = HashSet::new();
        record_removed_prop_defs(&old_defs, Some(&kept_all), &mut out);
        assert!(
            out.is_empty(),
            "keeping every existing prop def ID should record zero removed IDs, got {out:?}"
        );

        let drop_one = Val::Arr(vec![prop_def(def_extra, "Unused", None)]);
        record_removed_prop_defs(&old_defs, Some(&drop_one), &mut out);
        assert_eq!(out, HashSet::from([def_inherited]));

        out.clear();
        record_removed_prop_defs(&old_defs, None, &mut out);
        assert_eq!(out, HashSet::from([def_inherited, def_extra]));

        out.clear();
        record_removed_prop_defs(&old_defs, Some(&Val::Bool(false)), &mut out);
        assert_eq!(out, HashSet::from([def_inherited, def_extra]));

        // 1. Updating `componentPropDefs` while keeping `def_inherited` (renaming + dropping
        //    unreferenced `def_extra`) succeeds.
        let mut update_keep = Txn::new("update prop defs keeping referenced ID");
        update_keep.set_field(
            owner_sym,
            "componentPropDefs",
            Val::Arr(vec![prop_def(def_inherited, "VisibleV2", None)]),
        );
        doc.apply_txn(&update_keep).unwrap();

        // 2. Patch that both unsets and sets `componentPropDefs` while keeping `def_inherited`
        //    succeeds (set runs after unset).
        let mut unset_and_keep = Txn::new("unset and set keeping referenced ID");
        let mut set_obj = Obj::with_capacity(1);
        set_obj.insert(
            "componentPropDefs",
            Val::Arr(vec![prop_def(def_inherited, "VisibleV3", None)]),
        );
        unset_and_keep.modify(owner_sym, set_obj, vec!["componentPropDefs".into()]);
        doc.apply_txn(&unset_and_keep).unwrap();

        // 3. Replacing `componentPropDefs` with a list missing `def_inherited` is rejected!
        let mut drop_ref_in_list = Txn::new("replace prop defs dropping referenced ID");
        drop_ref_in_list.set_field(
            owner_sym,
            "componentPropDefs",
            Val::Arr(vec![prop_def(def_extra, "OnlyOther", None)]),
        );
        assert_txn_err_atomic(&mut doc, &drop_ref_in_list, "property definition");

        // 4. Replacing `componentPropDefs` with an empty list is rejected!
        let mut clear_defs = Txn::new("clear prop defs");
        clear_defs.set_field(owner_sym, "componentPropDefs", Val::Arr(Vec::new()));
        assert_txn_err_atomic(&mut doc, &clear_defs, "property definition");

        // 5. Unsetting `componentPropDefs` is rejected!
        let mut unset_defs = Txn::new("unset prop defs");
        unset_defs.unset_field(owner_sym, "componentPropDefs");
        assert_txn_err_atomic(&mut doc, &unset_defs, "property definition");

        // 6. Moving `def_inherited` from `owner_sym` to surviving `peer_sym` in one atomic Txn
        //    succeeds (`gone_prop_defs` early-exits upon finding the surviving definition).
        let mut move_def = Txn::new("move referenced prop def to peer");
        move_def.unset_field(owner_sym, "componentPropDefs");
        move_def.set_field(
            peer_sym,
            "componentPropDefs",
            Val::Arr(vec![prop_def(def_inherited, "VisibleMoved", None)]),
        );
        doc.apply_txn(&move_def).unwrap();
        assert!(
            doc.node(owner_sym)
                .unwrap()
                .data
                .get("componentPropDefs")
                .is_none()
        );
        assert!(
            doc.node(peer_sym)
                .unwrap()
                .data
                .get("componentPropDefs")
                .is_some()
        );
    }

    #[test]
    fn delete_and_recreate_parent_same_id_handles_existing_child_cleanly() {
        let (mut doc, page) = open_fixture();
        let parent_id = Guid(952, 1);
        let child_id = Guid(952, 2);
        let other_id = Guid(952, 3);

        let mut setup = Txn::new("create parent and child");
        setup.create_node(
            parent_id,
            make_node_data(parent_id, Some(page), "FRAME", "Parent", "!"),
        );
        setup.create_node(
            child_id,
            make_node_data(child_id, Some(parent_id), "RECTANGLE", "Child", "!"),
        );
        doc.apply_txn(&setup).unwrap();

        // Deleting parent without recreating or deleting/reparenting its child is rejected.
        let mut orphan_del = Txn::new("delete parent leaving child orphaned");
        orphan_del.delete_node(parent_id);
        assert_txn_err_atomic(&mut doc, &orphan_del, "was deleted without deleting");

        // Deleting parent and creating an unrelated ID still rejects the orphaned child.
        let mut del_create_other = Txn::new("delete parent create other id");
        del_create_other.delete_node(parent_id);
        del_create_other.create_node(
            other_id,
            make_node_data(other_id, Some(page), "FRAME", "Other", "\""),
        );
        assert_txn_err_atomic(&mut doc, &del_create_other, "was deleted without deleting");

        // Delete + Create the SAME parent ID in one atomic Txn leaves the existing child valid
        // (orphan check gates on `gone_ids`, which is empty after recreation).
        let mut recreate_parent = Txn::new("delete and recreate parent with same id");
        recreate_parent.delete_node(parent_id);
        recreate_parent.create_node(
            parent_id,
            make_node_data(parent_id, Some(page), "FRAME", "ParentRebuilt", "!"),
        );
        doc.apply_txn(&recreate_parent).unwrap();
        assert_eq!(doc.node(parent_id).unwrap().name, "ParentRebuilt");
        assert_eq!(doc.node(child_id).unwrap().parent, Some(parent_id));
        assert_eq!(doc.children(parent_id), &[child_id]);
    }

    #[test]
    fn deleting_non_symbol_master_referenced_by_instance_is_rejected() {
        let (mut doc, page) = open_fixture();
        let frame_master = Guid(953, 1);
        let swap_frame_master = Guid(953, 2);
        let inst_id = Guid(953, 3);

        // Create two non-SYMBOL FRAME nodes and an INSTANCE referencing one via
        // `symbolData.symbolID` and the other via `overriddenSymbolID`.
        let mut setup = Txn::new("setup non-symbol masters and instance");
        setup.create_node(
            frame_master,
            make_node_data(frame_master, Some(page), "FRAME", "FrameMaster", "!"),
        );
        setup.create_node(
            swap_frame_master,
            make_node_data(swap_frame_master, Some(page), "FRAME", "SwapMaster", "\""),
        );
        setup.create_node(
            inst_id,
            make_node_data(inst_id, Some(page), "INSTANCE", "Inst", "#"),
        );
        setup.set_field(
            inst_id,
            "symbolData",
            Val::Obj(Obj::from([("symbolID", frame_master.to_val())])),
        );
        setup.set_field(inst_id, "overriddenSymbolID", swap_frame_master.to_val());
        doc.apply_txn(&setup).unwrap();

        // Deleting either non-SYMBOL master while the instance survives MUST be rejected via
        // `gone_ids` in `find_deleted_symbol_reference`.
        let mut del_primary = Txn::new("delete non-symbol primary master");
        del_primary.delete_node(frame_master);
        assert_txn_err_atomic(&mut doc, &del_primary, "cannot delete component master");

        let mut del_swap = Txn::new("delete non-symbol swap master");
        del_swap.delete_node(swap_frame_master);
        assert_txn_err_atomic(&mut doc, &del_swap, "cannot delete component master");

        // Deleting the referencing instance alongside the non-SYMBOL masters succeeds.
        let mut del_all = Txn::new("delete instance and non-symbol masters together");
        del_all.delete_node(inst_id);
        del_all.delete_node(frame_master);
        del_all.delete_node(swap_frame_master);
        doc.apply_txn(&del_all).unwrap();
        assert!(doc.node(frame_master).is_none());
        assert!(doc.node(swap_frame_master).is_none());
        assert!(doc.node(inst_id).is_none());
    }

    #[test]
    fn second_document_root_creation_or_retype_is_rejected() {
        let (mut doc, page) = open_fixture();
        let extra_doc = Guid(954, 1);
        let frame_id = Guid(954, 2);

        // Creating a second DOCUMENT root must still be rejected.
        let mut create_second_doc = Txn::new("create second document");
        create_second_doc.create_node(
            extra_doc,
            make_node_data(extra_doc, None, "DOCUMENT", "SecondRoot", ""),
        );
        assert_txn_err_atomic(&mut doc, &create_second_doc, "more than one DOCUMENT root");

        // Retyping an existing frame to DOCUMENT (and unsetting parentIndex) must also reject.
        let mut seed = Txn::new("seed frame");
        seed.create_node(
            frame_id,
            make_node_data(frame_id, Some(page), "FRAME", "Plain", "!"),
        );
        doc.apply_txn(&seed).unwrap();

        let mut retype_to_doc = Txn::new("retype frame to document");
        let mut set = Obj::with_capacity(1);
        set.insert("type", Val::Enum(intern("DOCUMENT")));
        retype_to_doc.modify(frame_id, set, vec!["parentIndex".into()]);
        assert_txn_err_atomic(&mut doc, &retype_to_doc, "more than one DOCUMENT root");
    }

    #[test]
    fn delete_and_recreate_parent_rejects_non_container_kinds_and_allows_frame() {
        let (mut doc, page) = open_fixture();
        let parent_id = Guid(955, 1);
        let child_id = Guid(955, 2);

        let mut setup = Txn::new("seed frame parent with surviving child");
        setup.create_node(
            parent_id,
            make_node_data(parent_id, Some(page), "FRAME", "Parent", "!"),
        );
        setup.create_node(
            child_id,
            make_node_data(child_id, Some(parent_id), "RECTANGLE", "Child", "!"),
        );
        doc.apply_txn(&setup).unwrap();

        // Recreating a parent that still has a surviving child as any kind that cannot draw
        // structural children must fail atomically and leave the document unchanged.
        for bad_kind in ["TEXT", "INSTANCE", "CONNECTOR"] {
            let mut txn = Txn::new(format!("delete and recreate parent as {bad_kind}"));
            txn.delete_node(parent_id);
            txn.create_node(
                parent_id,
                make_node_data(parent_id, Some(page), bad_kind, "RebornBad", "!"),
            );
            assert_txn_err_atomic(
                &mut doc,
                &txn,
                &format!("{bad_kind} node cannot have child"),
            );
            assert_eq!(doc.node(parent_id).unwrap().kind, "FRAME");
            assert_eq!(doc.node(parent_id).unwrap().name, "Parent");
            assert_eq!(doc.node(child_id).unwrap().parent, Some(parent_id));
            assert_eq!(doc.children(parent_id), &[child_id]);
        }

        // Recreating the same parent ID as FRAME still succeeds and preserves the surviving child.
        let mut recreate_frame = Txn::new("delete and recreate parent as FRAME");
        recreate_frame.delete_node(parent_id);
        recreate_frame.create_node(
            parent_id,
            make_node_data(parent_id, Some(page), "FRAME", "ParentReborn", "!"),
        );
        doc.apply_txn(&recreate_frame).unwrap();
        assert_eq!(doc.node(parent_id).unwrap().kind, "FRAME");
        assert_eq!(doc.node(parent_id).unwrap().name, "ParentReborn");
        assert_eq!(doc.node(child_id).unwrap().parent, Some(parent_id));
        assert_eq!(doc.children(parent_id), &[child_id]);
    }

    #[test]
    fn create_node_rejects_adopting_dangling_orphan_under_invalid_parent_kind() {
        let (mut doc, page) = open_fixture();
        let root = doc.root.expect("fixture has DOCUMENT root");
        let missing_for_rect = Guid(956, 1);
        let orphan_rect = Guid(956, 2);
        let missing_for_canvas = Guid(956, 3);
        let orphan_canvas = Guid(956, 4);
        let extra_doc = Guid(956, 5);
        let extra_canvas = Guid(956, 6);
        let missing_for_doc = Guid(956, 7);
        let orphan_doc = Guid(956, 8);

        // Seed pre-existing detached/malformed nodes pointing to missing parents (and a
        // non-indexed extra DOCUMENT with a CANVAS child), as imported files can contain.
        let mut nodes = doc.nodes.clone();
        nodes.push(
            Node::from_data(make_node_data(
                orphan_rect,
                Some(missing_for_rect),
                "RECTANGLE",
                "DanglingRect",
                "!",
            ))
            .unwrap(),
        );
        nodes.push(
            Node::from_data(make_node_data(
                orphan_canvas,
                Some(missing_for_canvas),
                "CANVAS",
                "DanglingCanvas",
                "!",
            ))
            .unwrap(),
        );
        nodes.push(
            Node::from_data(make_node_data(extra_doc, None, "DOCUMENT", "ExtraDoc", "")).unwrap(),
        );
        nodes.push(
            Node::from_data(make_node_data(
                extra_canvas,
                Some(extra_doc),
                "CANVAS",
                "ExtraCanvas",
                "!",
            ))
            .unwrap(),
        );
        nodes.push(
            Node::from_data(make_node_data(
                orphan_doc,
                Some(missing_for_doc),
                "DOCUMENT",
                "DanglingDoc",
                "!",
            ))
            .unwrap(),
        );
        doc.set_nodes(nodes).unwrap();

        // 1. Creating TEXT/INSTANCE/CONNECTOR at an ID referenced by a pre-existing detached node
        //    must fail atomically so the node cannot adopt structural children.
        for bad_kind in ["TEXT", "INSTANCE", "CONNECTOR"] {
            let mut txn = Txn::new(format!("create {bad_kind} adopting dangling rect"));
            txn.create_node(
                missing_for_rect,
                make_node_data(missing_for_rect, Some(page), bad_kind, "Adopter", "!"),
            );
            assert_txn_err_atomic(
                &mut doc,
                &txn,
                &format!("{bad_kind} node cannot have child"),
            );
            assert!(doc.node(missing_for_rect).is_none());
            assert_eq!(
                doc.node(orphan_rect).unwrap().parent,
                Some(missing_for_rect)
            );
        }

        // Creating a FRAME at that ID is valid and adopts the detached rectangle onto the page.
        let mut adopt_frame = Txn::new("create FRAME adopting dangling rect");
        adopt_frame.create_node(
            missing_for_rect,
            make_node_data(missing_for_rect, Some(page), "FRAME", "ValidAdopter", "!"),
        );
        doc.apply_txn(&adopt_frame).unwrap();
        assert_eq!(doc.node(missing_for_rect).unwrap().kind, "FRAME");
        assert_eq!(doc.children(missing_for_rect), &[orphan_rect]);
        assert_eq!(doc.page_of(orphan_rect), Some(page));

        // 2. Creating a non-DOCUMENT node at an ID referenced by a detached CANVAS (as FRAME or
        //    CANVAS), or deleting a non-indexed DOCUMENT and recreating it as FRAME while its
        //    CANVAS child survives, must fail atomically.
        let mut adopt_canvas_as_frame = Txn::new("create FRAME adopting dangling CANVAS");
        adopt_canvas_as_frame.create_node(
            missing_for_canvas,
            make_node_data(
                missing_for_canvas,
                Some(page),
                "FRAME",
                "BadCanvasParent",
                "\"",
            ),
        );
        assert_txn_err_atomic(
            &mut doc,
            &adopt_canvas_as_frame,
            "CANVAS page must be parented directly under the indexed DOCUMENT root",
        );
        assert!(doc.node(missing_for_canvas).is_none());

        let mut adopt_canvas_as_canvas = Txn::new("create CANVAS adopting dangling CANVAS");
        adopt_canvas_as_canvas.create_node(
            missing_for_canvas,
            make_node_data(
                missing_for_canvas,
                Some(root),
                "CANVAS",
                "NestedCanvasParent",
                "~",
            ),
        );
        assert_txn_err_atomic(
            &mut doc,
            &adopt_canvas_as_canvas,
            "CANVAS page must be parented directly under the indexed DOCUMENT root",
        );
        assert!(doc.node(missing_for_canvas).is_none());

        let mut replace_extra_doc = Txn::new("delete extra DOCUMENT and recreate as FRAME");
        replace_extra_doc.delete_node(extra_doc);
        replace_extra_doc.create_node(
            extra_doc,
            make_node_data(extra_doc, Some(page), "FRAME", "DemotedDoc", "#"),
        );
        assert_txn_err_atomic(
            &mut doc,
            &replace_extra_doc,
            "CANVAS page must be parented directly under the indexed DOCUMENT root",
        );
        assert_eq!(doc.node(extra_doc).unwrap().kind, "DOCUMENT");
        assert_eq!(doc.node(extra_canvas).unwrap().parent, Some(extra_doc));

        // 3. Creating a non-DOCUMENT node at an ID referenced by a detached DOCUMENT child must
        //    fail atomically.
        let mut adopt_doc_as_frame = Txn::new("create FRAME adopting dangling DOCUMENT");
        adopt_doc_as_frame.create_node(
            missing_for_doc,
            make_node_data(missing_for_doc, Some(page), "FRAME", "BadDocParent", "$"),
        );
        assert_txn_err_atomic(
            &mut doc,
            &adopt_doc_as_frame,
            "DOCUMENT root cannot have a parent",
        );
        assert!(doc.node(missing_for_doc).is_none());
    }
}
