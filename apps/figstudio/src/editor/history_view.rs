//! The panel's History: undo and redo, the revision number and the list of changes, which can
//! be jumped back to or forward through. The header carries the buttons and opens the list as
//! a popover; a document with nothing selected shows it as a card.

use egui::{Align2, CornerRadius, Id, Rect, Sense, Ui, WidgetInfo, WidgetType, pos2, vec2};

use crate::icons::Icon;
use crate::kit;
use crate::tab::Tab;
use crate::theme;

use super::{record_tab_error, redo_tab, undo_tab};

/// The History button for the panel's header: it opens the popover with Undo, Redo, the
/// revision and the list of changes.
pub fn header_buttons(ui: &mut Ui, tab: &mut Tab) {
    let clock = kit::icon_action(ui, Icon::Clock, "History");
    crate::a11y::author(&clock, "editor.history");
    egui::Popup::from_toggle_button_response(&clock)
        .style(theme::menu_style)
        .width(272.0)
        .show(|ui| popover(ui, tab));
}

/// The History as a card (a document with nothing selected).
pub fn card(ui: &mut Ui, tab: &mut Tab) {
    if !tab.history.can_undo() && !tab.history.can_redo() && !tab.dirty_unsaved {
        return;
    }
    kit::card(ui, "History", None, true, |ui| {
        summary(ui, tab);
        list(ui, tab);
    });
}

fn popover(ui: &mut Ui, tab: &mut Tab) {
    ui.set_min_width(260.0);
    let p = theme::of(ui);
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("History")
                .font(theme::semibold(13.0))
                .color(p.text),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            summary_chip(ui, tab);
        });
    });
    ui.add_space(2.0);
    let (can_u, can_r) = (tab.history.can_undo(), tab.history.can_redo());
    let undo = ui
        .add_enabled_ui(can_u, |ui| {
            kit::menu_row(ui, Some(Icon::Undo), "Undo", Some("\u{2318}Z"), false)
        })
        .inner;
    crate::a11y::author(&undo, "editor.undo");
    if undo.clicked() {
        let res = undo_tab(tab);
        record_tab_error(tab, res);
    }
    let redo = ui
        .add_enabled_ui(can_r, |ui| {
            kit::menu_row(
                ui,
                Some(Icon::Redo),
                "Redo",
                Some("\u{21e7}\u{2318}Z"),
                false,
            )
        })
        .inner;
    crate::a11y::author(&redo, "editor.redo");
    if redo.clicked() {
        let res = redo_tab(tab);
        record_tab_error(tab, res);
    }
    kit::menu_separator(ui);
    list(ui, tab);
}

/// "rev N" and whether the file has unsaved changes.
fn summary_chip(ui: &mut Ui, tab: &Tab) {
    let p = theme::of(ui);
    let text = if tab.dirty_unsaved {
        format!("rev {} \u{b7} unsaved", tab.doc.revision)
    } else {
        format!("rev {}", tab.doc.revision)
    };
    ui.label(egui::RichText::new(text).size(11.5).color(p.text_faint));
}

fn summary(ui: &mut Ui, tab: &mut Tab) {
    ui.horizontal(|ui| {
        let (can_u, can_r) = (tab.history.can_undo(), tab.history.can_redo());
        let undo = ui
            .add_enabled_ui(can_u, |ui| kit::icon_action(ui, Icon::Undo, "Undo"))
            .inner;
        crate::a11y::author(&undo, "editor.undo");
        if undo.clicked() {
            let res = undo_tab(tab);
            record_tab_error(tab, res);
        }
        let redo = ui
            .add_enabled_ui(can_r, |ui| kit::icon_action(ui, Icon::Redo, "Redo"))
            .inner;
        crate::a11y::author(&redo, "editor.redo");
        if redo.clicked() {
            let res = redo_tab(tab);
            record_tab_error(tab, res);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            summary_chip(ui, tab);
        });
    });
}

/// One change in the list: how it stands relative to the document as it is now.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// Applied; the newest applied one is the document's current state.
    Done,
    Current,
    /// Undone: Redo brings it back.
    Undone,
}

/// The changes newest first, then the document as it was opened. A click makes that change the
/// newest applied one, undoing or redoing as many steps as that takes.
fn list(ui: &mut Ui, tab: &mut Tab) {
    let undo: Vec<String> = tab
        .history
        .undo_labels()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let redo: Vec<String> = tab
        .history
        .redo_labels()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let applied = undo.len();
    // Oldest first: the applied changes, then the undone ones, next Redo first.
    let timeline: Vec<(String, Place)> = undo
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let place = if i + 1 == applied {
                Place::Current
            } else {
                Place::Done
            };
            (l.clone(), place)
        })
        .chain(redo.iter().rev().map(|l| (l.clone(), Place::Undone)))
        .collect();
    let mut target: Option<usize> = None;
    let mut rows = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        for (i, (label, place)) in timeline.iter().enumerate().rev() {
            if row(ui, i, label, *place, false).clicked() && *place != Place::Current {
                target = Some(i + 1);
            }
        }
        let origin = if applied == 0 {
            Place::Current
        } else {
            Place::Done
        };
        if row(ui, usize::MAX, "Opened document", origin, true).clicked()
            && origin != Place::Current
        {
            target = Some(0);
        }
    };
    // A long history scrolls; a short one is just its rows.
    if timeline.len() > 8 {
        egui::ScrollArea::vertical()
            .max_height(280.0)
            .auto_shrink([false, true])
            .show(ui, |ui| rows(ui));
    } else {
        rows(ui);
    }
    // `target` is how many changes should stay applied.
    if let Some(keep) = target {
        let res = if keep < applied {
            (0..applied - keep).try_for_each(|_| undo_tab(tab).map(|_| ()))
        } else {
            (0..keep - applied).try_for_each(|_| redo_tab(tab).map(|_| ()))
        };
        record_tab_error(tab, res);
    }
}

fn row(ui: &mut Ui, index: usize, label: &str, place: Place, origin: bool) -> egui::Response {
    let p = theme::of(ui);
    let accent = theme::accent(ui.ctx());
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    crate::a11y::author(&r, format!("history.{index}"));
    crate::icons::focus_ring(ui, &r, rect, 8);
    let hover =
        ui.ctx()
            .animate_bool_with_time(Id::new(("history-hover", index)), r.hovered(), 0.08);
    let wash = if place == Place::Current {
        accent.gamma_multiply(0.28)
    } else {
        kit::hover_fill(&p).gamma_multiply(hover)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), wash);
    // The timeline's dot, joined to its neighbours by a hairline.
    let dot = pos2(rect.left() + 14.0, rect.center().y);
    if !origin {
        ui.painter().line_segment(
            [
                pos2(dot.x, rect.bottom() - 1.0),
                pos2(dot.x, rect.bottom() + 1.0),
            ],
            egui::Stroke::new(1.0, p.separator),
        );
    }
    let (ink, dot_colour) = match place {
        Place::Current => (p.text, accent),
        Place::Done => (p.text_dim, p.text_faint),
        Place::Undone => (p.text_faint.gamma_multiply(0.8), p.separator),
    };
    ui.painter().circle_filled(dot, 3.5, dot_colour);
    let font = if place == Place::Current {
        theme::semibold(12.5)
    } else {
        egui::FontId::proportional(12.5)
    };
    let clip = ui.painter().with_clip_rect(Rect::from_min_max(
        pos2(rect.left() + 26.0, rect.top()),
        pos2(rect.right() - 8.0, rect.bottom()),
    ));
    clip.text(
        pos2(rect.left() + 28.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        ink,
    );
    r
}
