//! The right-click menu for one node: a header naming the layer (or the selection), the edit
//! commands for the selection, then the Copy items for the node. Rows come from `menu_egui`.
//!
//! A picked Copy item is written to `picked`, a slot the caller owns for the frame; the caller
//! stores it on the tab and `main.rs` copies it.

use egui::{CornerRadius, RichText, Sense, vec2};
use figstudio_fig::{Guid, Node};

use crate::copy::{self, Item};
use crate::icons::{self, Icon};
use crate::panels::display_name;
use crate::region_png::Job;
use crate::tab::Tab;
use crate::theme;

/// Width of the layer menu.
const WIDTH: f32 = 240.0;

/// The icon of a Copy row, by its label.
fn copy_icon(label: &str) -> Option<Icon> {
    Some(match label {
        "Copy as PNG" | "Copy as WebP" | "Copy as SVG" => Icon::Image,
        "Copy CSS animation" => Icon::Play,
        "Copy link" => Icon::Link,
        "Copy for agent" => Icon::Sparkle,
        _ => Icon::Copy,
    })
}

/// Shows the Copy items for node `id` inside an open context menu.
pub fn node_menu(ui: &mut egui::Ui, tab: &Tab, id: Guid, picked: &mut Option<Item>) {
    menu_items(ui, tab, copy::items(tab, id), id, picked, copy_row);
}

/// A Copy row in the layer menu: its icon and label; the caller closes the menu when picked.
fn copy_row(ui: &mut egui::Ui, icon: Option<Icon>, label: &str) -> egui::Response {
    crate::kit::menu_row(ui, icon, label, None, false)
}

/// The Copy rows for `items` and the node's image and CSS entries, each drawn by `row`.
fn menu_items(
    ui: &mut egui::Ui,
    tab: &Tab,
    items: Vec<Item>,
    id: Guid,
    picked: &mut Option<Item>,
    row: impl Fn(&mut egui::Ui, Option<Icon>, &str) -> egui::Response,
) {
    for item in items {
        let label = item.label;
        if row(ui, copy_icon(label), label).clicked() {
            *picked = Some(item);
            ui.close();
        }
    }
    if row(ui, Some(Icon::Image), "Copy as PNG").clicked() {
        *picked = Some(Item::png("Copy as PNG", "image", Job::Node(id)));
        ui.close();
    }
    if row(ui, Some(Icon::Image), "Copy as WebP").clicked() {
        *picked = Some(Item::png("Copy as WebP", "WebP image", Job::WebpNode(id)));
        ui.close();
    }
    if row(ui, Some(Icon::Image), "Copy as SVG").clicked() {
        *picked = Some(Item::png("Copy as SVG", "SVG", Job::SvgNode(id)));
        ui.close();
    }
    // Checked every frame the menu is open, so only the node's own bindings are looked at;
    // the CSS comes from the Properties cache (one document scan per layer, kept).
    if let Some(node) = tab
        .doc
        .node(id)
        .filter(|n| figstudio_mcp_core::motion::has_motion(&n.data))
        && row(ui, Some(Icon::Play), "Copy CSS animation").clicked()
    {
        let motion = tab.inspect.get(&tab.doc, node).motion;
        if let Some(css) = motion
            .as_ref()
            .and_then(|m| m["codeSnippets"]["css"].as_str())
        {
            *picked = Some(Item::text(
                "Copy CSS animation",
                "CSS animation",
                css.to_owned(),
            ));
        }
        ui.close();
    }
}

/// Right-click on `response` opens the layer menu: the header, the edit commands for the
/// selection, then the Copy items for `id`. A picked Copy item goes to `picked`, an edit
/// command to `tab.pending_action`.
pub fn on_context(response: &egui::Response, tab: &mut Tab, id: Guid, picked: &mut Option<Item>) {
    let mut action = None;
    let mut annotate = false;
    crate::chrome::context_menu(response, |ui| {
        ui.set_width(WIDTH);
        header(ui, tab, id);
        let edit = crate::menu::context_edit_items(tab);
        action = crate::menu_egui::context_items(ui, &edit);
        crate::kit::menu_separator(ui);
        if copy_row(ui, Some(Icon::Text), "Annotate").clicked() {
            annotate = true;
            ui.close();
        }
        crate::kit::menu_separator(ui);
        node_menu(ui, tab, id, picked);
    });
    tab.pending_action = action.or(tab.pending_action.take());
    if annotate {
        let op = crate::editor::design_annotations::add(id);
        if let Err(err) = crate::editor::apply_tab_ops(tab, &[op], Some("Annotate"), None) {
            tab.pending_edit_error = Some(err);
        }
    }
}

/// The menu's header: the layer's icon, its name, and its kind and size (or the selection's
/// count when several layers are selected).
fn header(ui: &mut egui::Ui, tab: &Tab, id: Guid) {
    let p = theme::of(ui);
    let Some(node) = tab.doc.node(id) else {
        return;
    };
    let (title, detail) = header_text(tab, node);
    ui.horizontal(|ui| {
        let (tile, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
        ui.painter()
            .rect_filled(tile, CornerRadius::same(8), p.well);
        icons::paint(
            ui.painter(),
            icons::for_kind(&node.kind),
            tile.shrink(7.0),
            p.text_dim,
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add(
                egui::Label::new(
                    RichText::new(title)
                        .font(theme::semibold(13.0))
                        .color(p.text),
                )
                .truncate(),
            );
            ui.label(RichText::new(detail).size(11.0).color(p.text_faint));
        });
    });
    ui.add_space(6.0);
    let (rule, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rule, 0.0, p.separator);
    ui.add_space(4.0);
}

/// The header's name and detail lines for `node`, or for the selection when it holds more
/// than one layer.
fn header_text(tab: &Tab, node: &Node) -> (String, String) {
    let count = tab.selected().len();
    if count > 1 {
        return (format!("{count} layers"), "Selection".to_owned());
    }
    let kind = node.kind.to_lowercase().replace('_', " ");
    let size = figstudio_render::node_bounds(&tab.doc, node.id)
        .map(|b| format!(" \u{b7} {:.0} \u{d7} {:.0}", b.width(), b.height()))
        .unwrap_or_default();
    (display_name(node), format!("{kind}{size}"))
}

/// Copies a picked item to the clipboard. Returns the toast text.
pub fn copy(ctx: &egui::Context, item: Item) -> String {
    let toast = format!("Copied {}", item.what);
    ctx.copy_text(item.text);
    toast
}
