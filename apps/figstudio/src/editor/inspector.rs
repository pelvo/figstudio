//! History controls and inner-instance text editing for the Properties panel.

use egui::Ui;
use figstudio_fig::Val;
use figstudio_fig::edit::EditOp;

use crate::tab::Tab;

use super::apply_tab_ops_ui;

/// Seal the previous coalesced edit before drawing the next session's controls.
pub(super) fn update_edit_session(ui: &Ui, tab: &mut Tab) {
    // Canvas gestures seal their own step on release.
    if tab.edit_drag.is_some()
        || tab
            .vector_edit
            .as_ref()
            .is_some_and(super::VectorEditing::is_dragging)
    {
        return;
    }
    let focused = ui.ctx().memory(|m| m.focused());
    let dragged = ui.ctx().dragged_id();
    let inner = tab.inner.as_ref().map(|path| path.keys());
    let session = (focused.is_some() || dragged.is_some())
        .then(|| egui::Id::new((focused, dragged, tab.id, tab.selection, &tab.also, inner)));
    if tab.edit_session != session {
        tab.history.seal_coalesce();
        tab.edit_session = session;
    }
}

/// Draws the text override for a selected inner instance layer.
pub fn properties_edit_controls(ui: &mut Ui, tab: &mut Tab) {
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
        let resp = ui.add(
            egui::TextEdit::multiline(&mut text_buf)
                .id_salt(("inst-text", tab.id, inst_id, inner.keys()))
                // The panel's width, not egui's 280 point default, which would widen the panel.
                .desired_width(f32::INFINITY),
        );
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
    }
}

#[cfg(test)]
#[path = "inspector_tests.rs"]
mod tests;
