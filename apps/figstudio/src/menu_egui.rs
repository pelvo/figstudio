//! Drawn menu for Linux, web, headless tests and native-attach fallback.
use crate::{App, menu::Item};

impl App {
    /// The "⋯" button in the sidebar: the File, View and Help menus where there is no native
    /// menu bar (Linux, the browser, tests).
    pub(crate) fn menu_button(&mut self, ui: &mut egui::Ui) {
        // No tooltip: egui's tooltip on the same response would keep the menu from opening.
        let response = crate::icons::raw_button(ui, crate::icons::Icon::More, "Menu", false, 28.0);
        let tree = crate::menu::tree(self);
        let menu = egui::Popup::menu(&response)
            .style(crate::theme::menu_style)
            .show(|ui| {
                ui.set_min_width(170.0);
                for group in tree {
                    crate::a11y::submenu(ui, group.label, |ui| {
                        self.menu_items(ui, &group.children);
                    });
                }
            });
        if let Some(menu) = menu {
            crate::a11y::name_menu(&menu.response, "Menu");
        }
    }

    fn menu_items(&mut self, ui: &mut egui::Ui, items: &[Item]) {
        for item in items {
            if item.label.is_empty() {
                ui.separator();
                continue;
            }
            let Some(action) = item.action else {
                ui.add_enabled_ui(item.enabled, |ui| {
                    crate::a11y::submenu(ui, item.label, |ui| {
                        self.menu_items(ui, &item.children);
                    });
                });
                continue;
            };
            #[cfg(target_arch = "wasm32")]
            if let crate::menu::Action::CjkFont(v) = action {
                let radio = ui.radio(item.checked == Some(true), item.label);
                crate::a11y::author(&radio, format!("menu.{}", crate::a11y::slug(item.label)));
                if radio.clicked() {
                    self.apply(action, ui.ctx());
                }
                let why = match self.web.face.reason {
                    crate::cjk::FaceFor::HangulFile => Some("a file has only Hangul"),
                    crate::cjk::FaceFor::HangulName => Some("a recent file name has Hangul"),
                    _ => None,
                };
                if let Some(why) = why
                    && v == *crate::cjk::Variant::ALL.last().unwrap_or(&v)
                {
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!("Korean (KR) in use: {why}"))
                            .color(crate::theme::of(ui).text_dim),
                    );
                }
                continue;
            }
            let clicked = if let Some(mut checked) = item.checked {
                let response =
                    ui.add_enabled(item.enabled, egui::Checkbox::new(&mut checked, item.label));
                crate::a11y::author(&response, format!("menu.{}", crate::a11y::slug(item.label)));
                if let Some(shortcut) = self.prefs.keymap.for_action(action) {
                    response
                        .on_hover_text(ui.ctx().format_shortcut(&shortcut))
                        .clicked()
                } else {
                    response.clicked()
                }
            } else {
                let mut button = egui::Button::new(item.label);
                // Labels with a typed hint ("Zoom to fit   ⇧1") already show it.
                if !item.label.contains("   ")
                    && let Some(shortcut) = self.prefs.keymap.for_action(action)
                {
                    button = button.shortcut_text(ui.ctx().format_shortcut(&shortcut));
                }
                let response = ui.add_enabled(item.enabled, button);
                crate::a11y::author(&response, format!("menu.{}", crate::a11y::slug(item.label)));
                response.clicked()
            };
            if clicked {
                ui.close();
                self.apply(action, ui.ctx());
            }
        }
    }
}

/// Where the App leaves this frame's keymap for menus drawn outside it (the right-click menus).
pub(crate) fn keymap_id() -> egui::Id {
    egui::Id::new("menu-keymap")
}

/// Draws `items` in an open context menu: a row per command with its icon and shortcut chip,
/// a hairline per separator, and a real submenu per group. Returns the action picked.
pub(crate) fn context_items(ui: &mut egui::Ui, items: &[Item]) -> Option<crate::menu::Action> {
    let keymap: Option<crate::keymap::Keymap> = ui.data(|d| d.get_temp(keymap_id()));
    let mut picked = None;
    for item in items {
        if item.label.is_empty() {
            crate::kit::menu_separator(ui);
            continue;
        }
        let Some(action) = item.action else {
            if let Some(inner) =
                crate::kit::submenu_row(ui, row_icon(item.label), item.label, item.enabled, |ui| {
                    context_items(ui, &item.children)
                })
            {
                picked = picked.or(inner);
            }
            continue;
        };
        let shortcut = keymap
            .as_ref()
            .and_then(|k| k.for_action(action))
            .map(|s| ui.ctx().format_shortcut(&s));
        let response = ui
            .add_enabled_ui(item.enabled, |ui| {
                crate::kit::menu_row(
                    ui,
                    row_icon(item.label),
                    item.label,
                    shortcut.as_deref(),
                    item.label.starts_with("Delete"),
                )
            })
            .inner;
        if response.clicked() {
            ui.close();
            picked = Some(action);
        }
    }
    picked
}

/// The icon of a context-menu command or group, by its label.
fn row_icon(label: &str) -> Option<crate::icons::Icon> {
    use crate::icons::Icon;
    Some(match label {
        "Duplicate layer" => Icon::Duplicate,
        "Delete layer" => Icon::Trash,
        "Group selection" | "Ungroup" => Icon::Group,
        "Frame selection" => Icon::Frame,
        "Create component" | "Detach instance" => Icon::Component,
        "Show/Hide" => Icon::Eye,
        "Lock/Unlock" => Icon::Lock,
        "Boolean" => Icon::Boolean,
        "Arrange" => Icon::Layers,
        "Align" => Icon::AlignLeft,
        "Bring to front" | "Send to back" | "Bring forward" | "Send backward" => Icon::Layers,
        "Flip horizontal" => Icon::FlipH,
        "Flip vertical" => Icon::FlipV,
        "Rotate 90\u{b0} right" | "Rotate 90\u{b0} left" => Icon::Restart,
        l if l.starts_with("Align left") => Icon::AlignLeft,
        l if l.starts_with("Align right") => Icon::AlignRight,
        l if l.starts_with("Align top") => Icon::AlignTop,
        l if l.starts_with("Align bottom") => Icon::AlignBottom,
        l if l.contains("horizontal centers") => Icon::AlignHCenter,
        l if l.contains("vertical centers") => Icon::AlignVCenter,
        "Union" | "Subtract" | "Intersect" | "Exclude" | "Flatten" => Icon::Boolean,
        _ => return None,
    })
}
