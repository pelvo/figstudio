//! The Annotations card in the Design panel: a single layer's annotations, each with its text,
//! its category and a remove button. Every edit is an `EditOp`, like the other cards.

use egui::Ui;
use figstudio_fig::edit::EditOp;
use figstudio_fig::{Guid, Val};

use crate::icons::Icon;
use crate::kit;
use crate::tab::Tab;

use super::apply_tab_ops_ui;
use super::widgets::text_field;

/// The text a new annotation starts with; the card's text field changes it.
const NEW_TEXT: &str = "Annotation";

/// The `AddAnnotation` op for a new annotation on `target`, as the card and the layer menu add it.
pub(crate) fn add(target: Guid) -> EditOp {
    EditOp::AddAnnotation {
        target,
        label: NEW_TEXT.to_string(),
        category: None,
    }
}

/// A category's name: the preset's name (`DEVELOPMENT` reads as "Development") or a custom label.
fn category_name(item: &Val) -> String {
    if let Some(Val::Enum(preset)) = item.get("preset") {
        let lower = preset.to_ascii_lowercase();
        let mut chars = lower.chars();
        return chars
            .next()
            .map(|c| c.to_ascii_uppercase().to_string() + chars.as_str())
            .unwrap_or_default();
    }
    item.get("custom")
        .and_then(|c| c.text("label"))
        .unwrap_or("Category")
        .to_string()
}

/// An annotation's text without the HTML tags Figma stores around it.
fn plain_text(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// The Annotations card of the selected layer. Shown for one layer only; the card lists its
/// annotations in order, so an index in an op is the row's number minus one.
pub(super) fn section(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let [target] = ids else {
        return;
    };
    let target = *target;
    let Some(node) = tab.doc.node(target) else {
        return;
    };
    if matches!(node.kind.as_str(), "DOCUMENT" | "CANVAS") {
        return;
    }
    let list = node
        .data
        .get("annotations")
        .map(|v| v.items().to_vec())
        .unwrap_or_default();
    let categories: Vec<(Guid, String)> = tab
        .doc
        .root
        .and_then(|r| tab.doc.node(r))
        .and_then(|n| n.data.get("annotationCategories"))
        .and_then(|c| c.get("items"))
        .map(|items| {
            items
                .items()
                .iter()
                .filter_map(|c| Some((c.get("id").and_then(Val::as_guid)?, category_name(c))))
                .collect()
        })
        .unwrap_or_default();

    let mut op: Option<EditOp> = None;
    let add_clicked = kit::card(
        ui,
        "Annotations",
        Some("Add annotation"),
        !list.is_empty(),
        |ui| {
            for (i, item) in list.iter().enumerate() {
                let n = i + 1;
                let text = plain_text(item.text("label").unwrap_or(""));
                ui.horizontal(|ui| {
                    let gap = ui.spacing().item_spacing.x;
                    let width = (ui.available_width() - kit::SMALL_H - gap).max(80.0);
                    if let Some(new) = text_field(ui, &format!("Annotation {n} text"), &text, width)
                    {
                        op = Some(EditOp::EditAnnotation {
                            target,
                            index: i,
                            label: Some(new),
                            category: None,
                        });
                    }
                    if kit::icon_action_small(ui, Icon::Minus, &format!("Remove annotation {n}"))
                        .clicked()
                    {
                        op = Some(EditOp::RemoveAnnotation { target, index: i });
                    }
                });
                let current = item.get("categoryId").and_then(Val::as_guid);
                let shown = current
                    .and_then(|c| categories.iter().find(|(id, _)| *id == c))
                    .map_or("No category", |(_, name)| name.as_str());
                ui.horizontal(|ui| {
                    let width = ui.available_width().max(80.0);
                    if let Some(category) = kit::select(
                        ui,
                        &format!("Annotation {n} category"),
                        shown,
                        current.as_ref(),
                        &categories,
                        Some(width),
                    ) {
                        op = Some(EditOp::EditAnnotation {
                            target,
                            index: i,
                            label: None,
                            category: Some(category),
                        });
                    }
                });
            }
        },
    );
    if add_clicked {
        op = Some(add(target));
    }
    if let Some(op) = op {
        apply_tab_ops_ui(tab, &[op], Some("Edit annotations"), None);
    }
}
