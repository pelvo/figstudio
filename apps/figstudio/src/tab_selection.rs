//! Selection state shared by canvas gestures and keyboard commands.
use crate::tab::Tab;
use figstudio_fig::{
    Guid, Val,
    resolve::{self, InstancePath},
};
use figstudio_render::{absolute_transform, kurbo::Affine};

impl Tab {
    /// Transient text data and its node-local to page transform, exactly as rendered.
    pub fn text_layout(&self) -> Option<(Guid, Affine, Val)> {
        let (id, tf, mut data) = if let Some(path) = &self.inner {
            self.pick_cache.with(&self.doc, |renderer, definitions| {
                let resolved = resolve::resolve_path_with(&self.doc, definitions, path).ok()?;
                if self.doc.node(resolved.node)?.kind != "TEXT" {
                    return None;
                }
                let (tf, data) = renderer.path_layout(&self.doc, path)?;
                Some((resolved.node, tf, data))
            })?
        } else {
            let id = self.selection?;
            let node = self.doc.node(id)?;
            if node.kind != "TEXT" {
                return None;
            }
            (id, absolute_transform(&self.doc, id), node.data.clone())
        };
        // An edit drops the stored glyphs: lay the text out again for carets and hit tests.
        let stored = data
            .path(&["derivedTextData", "glyphs"])
            .is_some_and(|g| !g.items().is_empty());
        if !stored
            && let Some(layout) = self
                .pick_cache
                .with(&self.doc, |r, _| r.text_glyph_layout(&data))
            && let Val::Obj(fields) = &mut data
        {
            fields.insert("derivedTextData", layout);
        }
        Some((id, tf, data))
    }

    pub fn set_inner(&mut self, path: Option<InstancePath>) {
        if self.inner != path {
            self.text_select = None;
        }
        self.inner = path;
    }

    /// Copy the active range, or the resolved layer's characters outside text mode.
    pub fn selected_text(&self) -> Option<String> {
        let (id, _, data) = self.text_layout()?;
        let text = crate::text_select::characters(&data);
        let text = self.text_select.filter(|s| s.node == id).map_or(text, |s| {
            crate::text_select::range_text(text, s.anchor, s.head)
        });
        (!text.is_empty()).then(|| text.to_owned())
    }

    pub fn select_all_text(&mut self) {
        if let Some((_, _, data)) = self.text_layout()
            && let Some(selection) = &mut self.text_select
        {
            selection.anchor = 0;
            selection.head = crate::text_select::characters(&data).len();
        }
    }

    pub fn select_relative(&mut self, down: bool) {
        let Some(selected) = self.selection else {
            return;
        };
        if self.inner.is_some()
            || self
                .doc
                .node(selected)
                .is_some_and(|n| n.kind == "INSTANCE")
        {
            if down {
                let child = self.pick_cache.with(&self.doc, |renderer, _| {
                    crate::instance_pick::first_child(
                        &self.doc,
                        renderer,
                        selected,
                        self.inner.as_ref(),
                    )
                });
                if let Some(path) = child {
                    self.set_inner(Some(path));
                }
            } else if let Some(path) = &self.inner {
                let parent = self.pick_cache.with(&self.doc, |_, definitions| {
                    crate::instance_pick::parent(&self.doc, definitions, path)
                });
                self.set_inner(parent);
            } else if let Some(parent) = crate::pick::parent(&self.doc, self.page, selected) {
                self.select(Some(parent));
            }
            return;
        }
        let next = if down {
            crate::pick::child(&self.doc, selected)
        } else {
            crate::pick::parent(&self.doc, self.page, selected)
        };
        if let Some(next) = next {
            self.select(Some(next));
        }
    }

    /// Every selected layer: the primary one first, then the others in the order they joined.
    pub fn selected(&self) -> Vec<Guid> {
        self.selection
            .into_iter()
            .chain(self.also.iter().copied())
            .collect()
    }

    /// Adds `id` to the selection, or removes it when it is already in (Shift-click). Removing
    /// the primary layer promotes the next one. Layers of another page start a new selection.
    pub fn toggle_selected(&mut self, id: Guid) {
        self.gradient = None;
        self.image_crop = None;
        self.image_edit = None;
        let Some(primary) = self.selection else {
            self.select(Some(id));
            return;
        };
        if self.doc.page_of(id) != self.doc.page_of(primary) {
            self.select(Some(id));
            return;
        }
        self.text_select = None;
        self.inner = None;
        if primary == id {
            let next = (!self.also.is_empty()).then(|| self.also.remove(0));
            self.selection = next;
        } else if let Some(i) = self.also.iter().position(|g| *g == id) {
            self.also.remove(i);
        } else {
            self.also.push(id);
        }
    }

    /// Selects exactly `ids` (the first is the primary one); an empty list clears the selection.
    pub fn select_all_of(&mut self, ids: &[Guid]) {
        self.select(ids.first().copied());
        let mut seen: std::collections::HashSet<Guid> = ids.first().copied().into_iter().collect();
        self.also = ids[ids.len().min(1)..]
            .iter()
            .copied()
            .filter(|g| seen.insert(*g))
            .collect();
    }

    /// Enter on a layer with no children starts Edit image on its top image fill. `false` when
    /// the layer has no such fill, so Enter selects a child as before.
    pub fn start_image_edit(&mut self) -> bool {
        let Some(id) = self.selection else {
            return false;
        };
        if !self.also.is_empty() || !self.doc.children(id).is_empty() {
            return false;
        }
        let Some(index) = self
            .doc
            .node(id)
            .and_then(|node| crate::editor::image_edit::editable_index(&node.data))
        else {
            return false;
        };
        self.gradient = None;
        self.image_crop = None;
        self.image_edit = Some((id, figstudio_fig::edit::PaintSlot::Fill, index));
        true
    }

    /// Repair layer and text selections after document edits, undo, or redo.
    pub fn prune_selection(&mut self) {
        let doc = &self.doc;
        self.also.retain(|g| doc.node(*g).is_some());
        self.image_edit = self.image_edit.filter(|&(id, _, index)| {
            self.selection == Some(id)
                && self.also.is_empty()
                && doc
                    .node(id)
                    .and_then(|node| crate::editor::image_edit::editable_index(&node.data))
                    == Some(index)
        });
        self.image_crop = self.image_crop.filter(|&(id, slot, index)| {
            self.selection == Some(id)
                && self.also.is_empty()
                && doc
                    .node(id)
                    .and_then(|node| node.data.get(slot.field()))
                    .and_then(|list| list.items().get(index))
                    .is_some_and(|paint| {
                        paint.text("type") == Some("IMAGE")
                            && paint.text("imageScaleMode") == Some("STRETCH")
                    })
        });
        self.gradient = self.gradient.filter(|&(id, slot, index)| {
            self.selection == Some(id)
                && self.also.is_empty()
                && doc
                    .node(id)
                    .and_then(|node| node.data.get(slot.field()))
                    .and_then(|list| list.items().get(index))
                    .and_then(|p| p.text("type"))
                    .is_some_and(|kind| kind.starts_with("GRADIENT_"))
        });
        if self.selection.is_some_and(|g| doc.node(g).is_none()) {
            self.selection = (!self.also.is_empty()).then(|| self.also.remove(0));
            self.inner = None;
            self.text_select = None;
        }
        if let Some(sel) = self.text_select {
            let bounded = |data: &Val| sel.bounded(crate::text_select::characters(data));
            self.text_select = if let Some(path) = &self.inner {
                self.pick_cache.with(doc, |_, definitions| {
                    let resolved = resolve::resolve_path_with(doc, definitions, path).ok()?;
                    (resolved.node == sel.node).then(|| bounded(&resolved.data))
                })
            } else {
                doc.node(sel.node)
                    .filter(|node| node.kind == "TEXT")
                    .map(|node| bounded(&node.data))
            };
        }
    }

    /// Selects a node, switching page if needed and expanding its ancestors in the Layers tree.
    pub fn select(&mut self, id: Option<Guid>) {
        if self.selection != id {
            self.gradient = None;
            self.image_crop = None;
            self.image_edit = None;
            self.text_select = None;
            self.inner = None;
        }
        self.also.clear();
        self.selection = id;
        let Some(id) = id else { return };
        if let Some(page) = self.doc.page_of(id)
            && page != self.page
        {
            self.page = page;
            self.fit_pending = true;
        }
        let mut cur = self.doc.node(id).and_then(|n| n.parent);
        while let Some(p) = cur {
            self.expanded.insert(p);
            cur = self.doc.node(p).and_then(|n| n.parent);
        }
        self.reveal = Some(id);
    }
}
