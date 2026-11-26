//! Accessible bidirectional Properties Inspector (`Edit Layer` collapsible section & history bar).

use egui::Ui;
use figstudio_fig::Val;
use figstudio_fig::edit::EditOp;

use crate::tab::Tab;
use crate::theme;

use super::inspector_sections::autolayout_text_and_component_controls;
use super::{apply_tab_ops, redo_tab, undo_tab};

/// Renders Undo / Redo buttons when the tab has edit history.
pub fn properties_history_bar(ui: &mut Ui, tab: &mut Tab) {
    let can_u = tab.history.can_undo();
    let can_r = tab.history.can_redo();
    if !can_u && !can_r && !tab.dirty_unsaved {
        return;
    }
    let p = theme::of(ui);
    ui.horizontal(|ui| {
        let u_btn = ui.add_enabled(can_u, egui::Button::new("↶ Undo"));
        crate::a11y::author(&u_btn, "editor.undo");
        if u_btn.clicked() {
            let res = undo_tab(tab);
            let _ = record_tab_error(tab, res);
        }
        let r_btn = ui.add_enabled(can_r, egui::Button::new("↷ Redo"));
        crate::a11y::author(&r_btn, "editor.redo");
        if r_btn.clicked() {
            let res = redo_tab(tab);
            let _ = record_tab_error(tab, res);
        }
        if tab.dirty_unsaved {
            ui.colored_label(p.text_dim, format!("• rev {}", tab.doc.revision));
        }
    });
}

/// Renders the interactive Edit controls section inside the right Properties panel.
pub fn properties_edit_controls(ui: &mut Ui, tab: &mut Tab) {
    // One undo step per edit session: when the focused field or the dragged control changes
    // (to another one or to none), or the selection/inner path does, the last coalesced entry is
    // sealed. While a canvas drag is active, `canvas_gizmos` owns sealing it on release so the
    // Properties panel (drawn before the canvas) does not split the drag on its release frame.
    if tab.edit_drag.is_none() {
        let inner_keys = tab
            .inner
            .as_ref()
            .map(figstudio_fig::resolve::InstancePath::keys);
        let focused = ui.ctx().memory(|m| m.focused());
        let dragged = ui.ctx().dragged_id();
        let session = (focused.is_some() || dragged.is_some())
            .then(|| egui::Id::new((focused, dragged, tab.id, tab.selection, inner_keys)));
        if tab.edit_session != session {
            tab.history.seal_coalesce();
            tab.edit_session = session;
        }
    }
    properties_history_bar(ui, tab);

    // Inner-instance text override quick editor when an inner node inside an INSTANCE is selected.
    if let (Some(inst_id), Some(inner)) = (tab.selection, tab.inner.clone())
        && let Ok(resolved) = tab.pick_cache.with(&tab.doc, |_, defs| {
            figstudio_fig::resolve::resolve_path_with(&tab.doc, defs, &inner)
        })
        && let Some(chars) = resolved
            .data
            .path(&["textData", "characters"])
            .and_then(Val::as_str)
    {
        let mut text_buf = chars.to_string();
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("Instance Text Override")
                .strong()
                .size(11.5),
        );
        let resp = ui.add(egui::TextEdit::multiline(&mut text_buf).id_salt((
            "inst-text",
            tab.id,
            inst_id,
            inner.keys(),
        )));
        crate::a11y::name_field(&resp, "Instance text override");
        crate::a11y::author(&resp, "editor.instance-text");
        if resp.changed() {
            let ov_path = inner.keys().to_vec();
            let key = format!("gui:inst:text:{inst_id}:{ov_path:?}");
            let _ = apply_tab_ops_ui(
                tab,
                &[EditOp::SetInstanceOverride {
                    instance: inst_id,
                    override_path: ov_path,
                    characters: Some(text_buf),
                    visible: None,
                    fill_hex: None,
                    opacity: None,
                    fields: None,
                }],
                Some("Edit instance text"),
                Some(&key),
            );
        }
        return;
    }

    let Some(sel) = tab.selection else {
        return;
    };
    let Some(node_snapshot) = tab.doc.node(sel).cloned() else {
        return;
    };
    if matches!(node_snapshot.kind.as_str(), "DOCUMENT" | "CANVAS") {
        return;
    }

    let hdr = egui::CollapsingHeader::new(egui::RichText::new("More").strong().size(12.0))
        .default_open(false)
        .show(ui, |ui| {
            // Name. Position, size, fills and the rest are the Design sections above.
            let mut name_buf = node_snapshot.name.clone();
            ui.horizontal(|ui| {
                ui.label("Name");
                let resp = ui.text_edit_singleline(&mut name_buf);
                crate::a11y::name_field(&resp, "Layer name");
                crate::a11y::author(&resp, "editor.layer-name");
                if resp.changed() {
                    let _ = apply_tab_ops(
                        tab,
                        &[EditOp::Rename {
                            target: sel,
                            name: name_buf,
                        }],
                        Some("Rename layer"),
                        Some(&format!("gui:rename:{sel}")),
                    );
                }
            });

            autolayout_text_and_component_controls(ui, tab, sel, &node_snapshot);
        });
    crate::a11y::author(&hdr.header_response, "editor.toggle-section");
}

#[cfg(test)]
#[path = "inspector_tests.rs"]
mod tests;
