//! Interactive GUI editor: canvas gizmos, shape/text creation tools, bidirectional Properties
//! Inspector, two-way Figma HTML clipboard + plain-text paste fallback, and unified Live / Wasm
//! Relay MCP mutation dispatcher.

mod canvas_annotations;
mod canvas_gizmos;
mod canvas_grids;
mod canvas_select;
mod clipboard_io;
pub(crate) mod commands;
mod design;
pub(crate) mod design_annotations;
mod design_component;
mod design_gradient;
mod design_grids;
mod design_more;
pub(crate) mod design_motion;
mod design_pattern;
mod design_proto;
mod design_styles;
mod font_list;
mod history_view;
pub(crate) mod image_edit;
pub(crate) mod image_pick;
mod inspector;
mod mcp_dispatch;
mod pencil;
mod shape_builder;
mod vector_edit;
mod widgets;

use std::sync::Arc;

use figstudio_fig::edit::{EditOp, execute_edit_ops};
use figstudio_fig::{Guid, Val};

use crate::tab::Tab;

pub use canvas_gizmos::{
    CanvasDrag, GizmoFrame, cancel_edit_drag, canvas_gizmos_input, canvas_gizmos_paint,
    end_edit_drag,
};
pub(crate) use canvas_select::nudge;
#[cfg(any(target_os = "macos", windows, test))]
pub use clipboard_io::clipboard_text;
pub use clipboard_io::{copy_selection_for_figma, paste_from_clipboard_or_text};
pub use design::{design_header, design_sections, design_tab};
pub(crate) use design_component::local_components;
#[cfg(test)]
pub(crate) use design_proto::connections as proto_connections;
pub(crate) use design_proto::{
    connection_input as proto_connection_input, noodles as proto_noodles,
};
pub use history_view::card as history_card;
pub use inspector::properties_edit_controls;
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
pub use mcp_dispatch::handle_live_mutation;
#[cfg(any(test, target_arch = "wasm32"))]
pub use mcp_dispatch::handle_wasm_mutation;
pub(crate) use pencil::PencilStroke;
pub(crate) use shape_builder::{
    ShapeBuilder, begin as shape_builder_begin, keys as shape_builder_keys,
};
#[cfg(test)]
pub(crate) use vector_edit::finish_pen as vector_edit_finish_pen;
pub(crate) use vector_edit::keys as vector_keys;
pub(crate) use vector_edit::{PenPath, VectorEditing};
pub(crate) use vector_edit::{editable as vector_editable, enter as enter_vector_edit};
pub(crate) use widgets::{button, num_field, rgba_of, text_field};

/// Applies `ops` onto `tab.doc` via `tab.history`, invalidating derived caches and syncing
/// `dirty_unsaved` against `tab.saved_revision`.
pub fn apply_tab_ops(
    tab: &mut Tab,
    ops: &[EditOp],
    label: Option<&str>,
    coalesce_key: Option<&str>,
) -> Result<Vec<Guid>, String> {
    let doc_mut = Arc::make_mut(&mut tab.doc);
    let (report, _) = execute_edit_ops(doc_mut, &mut tab.history, ops, label, coalesce_key, false)
        .map_err(|e| e.to_string())?;
    if report.applied {
        tab.sync_unsaved();
        tab.motion_preview = None;
        tab.reconcile_page();
        tab.prune_selection();
    }
    Ok(report.created_ids)
}

/// Records an interactive UI edit failure on `tab.pending_edit_error` so the app shows a toast.
pub(super) fn record_tab_error<T>(tab: &mut Tab, res: Result<T, String>) -> Option<T> {
    match res {
        Ok(v) => Some(v),
        Err(err) => {
            tab.pending_edit_error = Some(err);
            None
        }
    }
}

/// Applies `ops` from an interactive canvas or inspector control, recording any error for toast display.
pub(super) fn apply_tab_ops_ui(
    tab: &mut Tab,
    ops: &[EditOp],
    label: Option<&str>,
    coalesce_key: Option<&str>,
) -> Option<Vec<Guid>> {
    let res = apply_tab_ops(tab, ops, label, coalesce_key);
    record_tab_error(tab, res)
}

/// Undoes the last edit on `tab` and updates `dirty_unsaved` against `tab.saved_revision`.
pub fn undo_tab(tab: &mut Tab) -> Result<Option<String>, String> {
    let doc_mut = Arc::make_mut(&mut tab.doc);
    let res = tab.history.undo(doc_mut).map_err(|e| e.to_string())?;
    if let Some((label, _)) = res {
        end_edit_drag(tab);
        tab.sync_unsaved();
        tab.motion_preview = None;
        tab.reconcile_page();
        tab.prune_selection();
        Ok(Some(label))
    } else {
        Ok(None)
    }
}

/// Redoes the last undone edit on `tab` and updates `dirty_unsaved` against `tab.saved_revision`.
pub fn redo_tab(tab: &mut Tab) -> Result<Option<String>, String> {
    let doc_mut = Arc::make_mut(&mut tab.doc);
    let res = tab.history.redo(doc_mut).map_err(|e| e.to_string())?;
    if let Some((label, _)) = res {
        end_edit_drag(tab);
        tab.sync_unsaved();
        tab.motion_preview = None;
        tab.reconcile_page();
        tab.prune_selection();
        Ok(Some(label))
    } else {
        Ok(None)
    }
}

/// The selected layers, or an error naming what needs a selection.
fn selection_for(tab: &Tab, what: &str) -> Result<Vec<Guid>, String> {
    let ids: Vec<Guid> = tab
        .selected()
        .into_iter()
        .filter(|&id| id != tab.page)
        .collect();
    if ids.is_empty() {
        return Err(format!("Select a layer first to {what}"));
    }
    Ok(ids)
}

/// `"“name”"` for one layer, `"n layers"` for several.
fn describe(tab: &Tab, ids: &[Guid]) -> String {
    match ids {
        [one] => format!(
            "“{}”",
            tab.doc.node(*one).map(|n| n.name.as_str()).unwrap_or("")
        ),
        many => format!("{} layers", many.len()),
    }
}

/// Duplicates the selected layers on `tab` with a `(24, 24)` offset and selects the copies.
pub fn duplicate_selection(tab: &mut Tab) -> Result<String, String> {
    let ids = selection_for(tab, "duplicate")?;
    let ops: Vec<EditOp> = ids
        .iter()
        .map(|&target| EditOp::DuplicateNode {
            target,
            dx: 24.0,
            dy: 24.0,
        })
        .collect();
    let label = if ids.len() == 1 {
        "Duplicate layer"
    } else {
        "Duplicate layers"
    };
    let copies = apply_tab_ops(tab, &ops, Some(label), None)?;
    end_edit_drag(tab);
    tab.select_all_of(&copies);
    Ok(format!("Duplicated {}", describe(tab, &ids)))
}

/// Deletes the selected layers on `tab`.
pub fn delete_selection(tab: &mut Tab) -> Result<String, String> {
    if tab.selection == Some(tab.page) {
        return Err("Cannot delete the current page root".into());
    }
    let ids = selection_for(tab, "delete")?;
    let what = describe(tab, &ids);
    // A layer inside another selected one goes with it; deleting it again would fail.
    let ops: Vec<EditOp> = ids
        .iter()
        .filter(|&&id| !has_selected_ancestor(tab, id, &ids))
        .map(|&target| EditOp::DeleteNode { target })
        .collect();
    let label = if ids.len() == 1 {
        "Delete layer"
    } else {
        "Delete layers"
    };
    apply_tab_ops(tab, &ops, Some(label), None)?;
    end_edit_drag(tab);
    tab.select(None);
    Ok(format!("Deleted {what}"))
}

fn has_selected_ancestor(tab: &Tab, id: Guid, ids: &[Guid]) -> bool {
    let mut seen = std::collections::HashSet::new();
    let mut cur = tab.doc.node(id).and_then(|n| n.parent);
    while let Some(p) = cur {
        if !seen.insert(p) {
            return false;
        }
        if ids.contains(&p) {
            return true;
        }
        cur = tab.doc.node(p).and_then(|n| n.parent);
    }
    false
}

pub(crate) fn local_xywh(data: &Val) -> (f64, f64, f64, f64) {
    let x = data
        .path(&["transform", "m02"])
        .and_then(Val::as_f32)
        .map_or(0.0, f64::from);
    let y = data
        .path(&["transform", "m12"])
        .and_then(Val::as_f32)
        .map_or(0.0, f64::from);
    let (w, h) = figstudio_render::geom::size(data);
    (x, y, w, h)
}

#[cfg(test)]
mod tab_reconcile_tests;
