//! The Arc-style kit the Design panel and the right-click menus are built from: section cards,
//! a pill tab switcher, capsule icon groups, selects, switches, sliders and glass menu rows
//! with real submenus. Everything reads the palette and the space's accent
//! ([`theme::accent`]) and keeps the a11y names the tests and screen readers use.

use egui::{
    Align2, Color32, CornerRadius, Frame, Id, Margin, Rect, Response, Sense, Stroke, Ui,
    WidgetInfo, WidgetType, pos2, vec2,
};

use crate::icons::{self, Icon};
use crate::theme::{self, Palette};

/// Width of a right-click submenu.
const SUBMENU_WIDTH: f32 = 216.0;
/// Radius of a section card.
const CARD_RADIUS: u8 = 14;
/// Radius of a field, a select and a pill button.
pub(crate) const FIELD_RADIUS: u8 = 9;
/// Height of a field, a select and an icon group.
pub(crate) const FIELD_H: f32 = 28.0;

/// The fill of a field sitting on a section card.
pub(crate) fn field_fill(p: &Palette) -> Color32 {
    if p.dark {
        Color32::from_black_alpha(70)
    } else {
        Color32::WHITE
    }
}

/// A soft wash for a hovered row or button on a card.
pub(crate) fn hover_fill(p: &Palette) -> Color32 {
    if p.dark {
        Color32::from_white_alpha(20)
    } else {
        Color32::from_black_alpha(14)
    }
}

/// The accent wash of a hovered menu row.
fn row_wash(p: &Palette, accent: Color32) -> Color32 {
    accent.gamma_multiply(if p.dark { 0.42 } else { 0.28 })
}

/// Styles the raw egui widgets inside the Design panel (text boxes, buttons, drag fields) as
/// the kit's: rounded wells, soft hover, no outlines, roomy rows.
pub(crate) fn panel_style(ui: &mut Ui) {
    let p = theme::of(ui);
    let accent = theme::accent(ui.ctx());
    let fill = field_fill(&p);
    let radius = CornerRadius::same(FIELD_RADIUS);
    let hover = fill.lerp_to_gamma(hover_fill(&p), 0.6);
    let v = ui.visuals_mut();
    v.extreme_bg_color = fill;
    v.selection.bg_fill = accent.gamma_multiply(0.45);
    v.selection.stroke = Stroke::new(1.0, p.text);
    for w in [
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = radius;
        w.bg_stroke = Stroke::NONE;
        w.expansion = 0.0;
    }
    v.widgets.inactive.weak_bg_fill = fill;
    v.widgets.inactive.bg_fill = fill;
    v.widgets.hovered.weak_bg_fill = hover;
    v.widgets.hovered.bg_fill = hover;
    v.widgets.active.weak_bg_fill = hover;
    v.widgets.active.bg_fill = hover;
    v.widgets.open.weak_bg_fill = hover;
    let s = ui.spacing_mut();
    s.interact_size.y = FIELD_H;
    s.button_padding = vec2(10.0, 5.0);
    s.item_spacing = vec2(8.0, 8.0);
}

/// The icon of a Design-panel section, by its title.
pub(crate) fn section_icon(title: &str) -> Option<Icon> {
    Some(match title {
        "Position" => Icon::Move,
        "Layout" | "Size" => Icon::Resize,
        "Appearance" => Icon::Drop,
        "Fill" => Icon::Fill,
        "Stroke" => Icon::StrokeBox,
        "Effects" => Icon::Sparkle,
        "Variable binding" => Icon::Variable,
        "Layout grid" => Icon::Grid,
        "Star" => Icon::Star,
        "Polygon" => Icon::Polygon,
        "Boolean & mask" => Icon::Boolean,
        "Auto layout" | "In auto layout" => Icon::AutoLayout,
        "Constraints" => Icon::Constraints,
        "Text" => Icon::Text,
        "Instance" | "Component" | "Components" | "Component property" | "Component properties" => {
            Icon::Component
        }
        "Export" => Icon::Export,
        "Prototype" => Icon::Play,
        _ => return None,
    })
}

/// A section card: an icon and title that fold the body away when clicked, a `+` at the right
/// when `add` names it, and the body in a rounded well. `has_body` false shows the header
/// alone (an empty list). Returns the `+` click.
pub(crate) fn card(
    ui: &mut Ui,
    title: &str,
    add: Option<&str>,
    has_body: bool,
    body: impl FnOnce(&mut Ui),
) -> bool {
    card_with(ui, title, add, has_body, true, body)
}

/// [`card`] that starts folded when `default_open` is false (a section most layers never use).
pub(crate) fn card_with(
    ui: &mut Ui,
    title: &str,
    add: Option<&str>,
    has_body: bool,
    default_open: bool,
    body: impl FnOnce(&mut Ui),
) -> bool {
    card_inner(ui, title, add, has_body, default_open, body, None, None)
}

/// [`card`] with `control` drawn in its header, left of the `+` (or at the right when there is
/// no `+`): a small button such as a style picker. Returns the `+` click.
pub(crate) fn card_with_control(
    ui: &mut Ui,
    title: &str,
    add: Option<&str>,
    has_body: bool,
    control: &mut dyn FnMut(&mut Ui, Rect),
    body: impl FnOnce(&mut Ui),
) -> bool {
    card_inner(ui, title, add, has_body, true, body, None, Some(control))
}

/// A card whose "+" opens a menu of `items` (labels) instead of adding at once; `add` None
/// hides the "+". Returns the index of the item picked this frame.
pub(crate) fn card_menu(
    ui: &mut Ui,
    title: &str,
    add: Option<&str>,
    has_body: bool,
    items: &[&str],
    control: &mut dyn FnMut(&mut Ui, Rect),
    body: impl FnOnce(&mut Ui),
) -> Option<usize> {
    let mut picked = None;
    card_inner(
        ui,
        title,
        add,
        has_body,
        true,
        body,
        Some((items, &mut picked)),
        Some(control),
    );
    picked
}

/// A card header's control, drawn left of the `+`.
type HeaderControl<'a> = &'a mut dyn FnMut(&mut Ui, Rect);

#[expect(
    clippy::too_many_arguments,
    reason = "the menu and the control are the header's optional extras"
)]
fn card_inner(
    ui: &mut Ui,
    title: &str,
    add: Option<&str>,
    has_body: bool,
    default_open: bool,
    body: impl FnOnce(&mut Ui),
    menu: Option<(&[&str], &mut Option<usize>)>,
    control: Option<HeaderControl<'_>>,
) -> bool {
    let p = theme::of(ui);
    let open_id = Id::new(("design-card-open", title));
    let mut open = ui
        .data(|d| d.get_temp::<bool>(open_id))
        .unwrap_or(default_open);
    let mut add_clicked = false;
    let fill = ui.visuals().faint_bg_color;
    Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(CARD_RADIUS))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (rect, head) =
                ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
            head.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, title));
            crate::a11y::author(&head, card_id(ui, title));
            icons::focus_ring(ui, &head, rect, 8);
            if head.clicked() {
                open = !open;
            }
            let hover = ui
                .ctx()
                .animate_bool_with_time(head.id.with("hover"), head.hovered(), 0.1);
            let mut x = rect.left();
            if let Some(icon) = section_icon(title) {
                let r = Rect::from_center_size(pos2(x + 8.0, rect.center().y), vec2(16.0, 16.0));
                icons::paint(ui.painter(), icon, r, p.text_dim);
                x += 24.0;
            }
            let galley =
                ui.painter()
                    .layout_no_wrap(title.to_owned(), theme::semibold(13.0), p.text);
            let text_w = galley.size().x;
            ui.painter().galley(
                pos2(x, rect.center().y - galley.size().y / 2.0),
                galley,
                p.text,
            );
            let turn = ui
                .ctx()
                .animate_bool_with_time(head.id.with("open"), open, 0.15);
            let chevron =
                Rect::from_center_size(pos2(x + text_w + 12.0, rect.center().y), vec2(12.0, 12.0));
            icons::chevron(
                ui.painter(),
                chevron,
                p.text_faint.gamma_multiply(0.45 + 0.55 * hover),
                turn,
            );
            if let Some(name) = add {
                let plus = Rect::from_center_size(
                    pos2(rect.right() - 11.0, rect.center().y),
                    vec2(22.0, 22.0),
                );
                let r = ui.put(plus, |ui: &mut Ui| {
                    icons::raw_button(ui, Icon::Plus, name, false, 22.0)
                });
                crate::a11y::author(&r, format!("design.{}", crate::a11y::slug(name)));
                let r = r.on_hover_text(name);
                add_clicked = r.clicked();
                if let Some((items, picked)) = menu {
                    egui::Popup::from_toggle_button_response(&r)
                        .style(theme::menu_style)
                        .width(200.0)
                        .show(|ui| {
                            for (i, label) in items.iter().enumerate() {
                                if menu_row(ui, Some(Icon::Plus), label, None, false).clicked() {
                                    *picked = Some(i);
                                    ui.close();
                                }
                            }
                        });
                }
            }
            if let Some(control) = control {
                // Left of the "+" when there is one, so the two never overlap.
                let right = rect.right() - if add.is_some() { 22.0 } else { 0.0 };
                control(
                    ui,
                    Rect::from_center_size(pos2(right - 11.0, rect.center().y), vec2(22.0, 22.0)),
                );
            }
            if open && has_body {
                ui.add_space(8.0);
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    body(ui);
                });
            }
        });
    ui.data_mut(|d| d.insert_temp(open_id, open));
    ui.add_space(8.0);
    add_clicked
}

/// A pill tab switcher filling the width; returns the tab clicked.
pub(crate) fn segmented(ui: &mut Ui, name: &str, items: &[&str], selected: usize) -> Option<usize> {
    let p = theme::of(ui);
    let accent = theme::accent(ui.ctx());
    let height = 30.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(15), field_fill(&p));
    let w = (rect.width() - 4.0) / items.len().max(1) as f32;
    let mut picked = None;
    for (i, label) in items.iter().enumerate() {
        let cell = Rect::from_min_size(
            rect.min + vec2(2.0 + w * i as f32, 2.0),
            vec2(w, height - 4.0),
        );
        let r = ui.interact(cell, Id::new((name, "tab", i)), Sense::click());
        r.widget_info(|| {
            WidgetInfo::selected(WidgetType::RadioButton, true, selected == i, *label)
        });
        crate::a11y::author(&r, format!("design.tab.{}", crate::a11y::slug(label)));
        icons::focus_ring(ui, &r, cell, 13);
        let on = ui
            .ctx()
            .animate_bool_with_time(r.id.with("on"), selected == i, 0.16);
        let hover =
            ui.ctx()
                .animate_bool_with_time(r.id.with("hover"), r.hovered() && selected != i, 0.1);
        ui.painter().rect_filled(
            cell,
            CornerRadius::same(13),
            accent
                .gamma_multiply(on)
                .lerp_to_gamma(hover_fill(&p), 0.0 * hover),
        );
        if hover > 0.0 {
            ui.painter().rect_filled(
                cell,
                CornerRadius::same(13),
                hover_fill(&p).gamma_multiply(hover),
            );
        }
        let ink = p.text_dim.lerp_to_gamma(theme::on_accent(accent), on);
        ui.painter().text(
            cell.center(),
            Align2::CENTER_CENTER,
            label,
            theme::semibold(12.5),
            ink,
        );
        if r.clicked() {
            picked = Some(i);
        }
    }
    picked
}

/// A capsule of icon buttons sharing one well, each `(icon, name, enabled)`, filling the
/// width. Returns the index clicked.
pub(crate) fn icon_group(
    ui: &mut Ui,
    items: &[(Icon, &str, bool)],
    selected: Option<usize>,
) -> Option<usize> {
    let p = theme::of(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), FIELD_H), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(FIELD_RADIUS), field_fill(&p));
    let w = (rect.width() - 4.0) / items.len().max(1) as f32;
    let mut picked = None;
    for (i, (icon, name, enabled)) in items.iter().enumerate() {
        let cell = Rect::from_min_size(
            rect.min + vec2(2.0 + w * i as f32, 2.0),
            vec2(w, FIELD_H - 4.0),
        );
        let sense = if *enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let r = ui.interact(cell, Id::new(("icon-group", *name)), sense);
        r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, *enabled, *name));
        crate::a11y::author(&r, format!("design.{}", crate::a11y::slug(name)));
        icons::focus_ring(ui, &r, cell, FIELD_RADIUS);
        let hover =
            ui.ctx()
                .animate_bool_with_time(r.id.with("hover"), r.hovered() && *enabled, 0.1);
        let press = r.is_pointer_button_down_on() && *enabled;
        let on = selected == Some(i);
        let wash = if on {
            theme::accent(ui.ctx()).gamma_multiply(0.30)
        } else {
            hover_fill(&p).gamma_multiply(hover)
        };
        ui.painter().rect_filled(
            cell.shrink(if press { 1.5 } else { 0.0 }),
            CornerRadius::same(FIELD_RADIUS),
            wash,
        );
        let ink = if on {
            p.text
        } else if !enabled {
            p.text_faint.gamma_multiply(0.5)
        } else {
            p.text_dim.lerp_to_gamma(p.text, hover)
        };
        icons::paint(
            ui.painter(),
            *icon,
            Rect::from_center_size(cell.center(), vec2(16.0, 16.0)),
            ink,
        );
        if *enabled {
            r.clone().on_hover_text(*name);
        }
        if r.clicked() {
            picked = Some(i);
        }
    }
    picked
}

/// A select: a pill showing `shown` that opens a glass list of `options`, each
/// `(value, label)`. Returns the value picked when it differs from `current`.
pub(crate) fn select<T: Clone + PartialEq>(
    ui: &mut Ui,
    name: &str,
    shown: &str,
    current: Option<&T>,
    options: &[(T, String)],
    width: Option<f32>,
) -> Option<T> {
    select_badged(ui, name, None, shown, current, options, width)
}

/// [`select`] with a small `badge` (an axis letter) before the value.
pub(crate) fn select_badged<T: Clone + PartialEq>(
    ui: &mut Ui,
    name: &str,
    badge: Option<&str>,
    shown: &str,
    current: Option<&T>,
    options: &[(T, String)],
    width: Option<f32>,
) -> Option<T> {
    let p = theme::of(ui);
    let w = width.unwrap_or_else(|| ui.available_width());
    let (rect, r) = ui.allocate_exact_size(vec2(w, FIELD_H), Sense::click());
    r.widget_info(|| WidgetInfo {
        current_text_value: Some(shown.to_owned()),
        ..WidgetInfo::labeled(WidgetType::ComboBox, true, name)
    });
    crate::a11y::name_field(&r, name);
    crate::a11y::author(&r, format!("design.{}", crate::a11y::slug(name)));
    icons::focus_ring(ui, &r, rect, FIELD_RADIUS);
    let hover = ui
        .ctx()
        .animate_bool_with_time(r.id.with("hover"), r.hovered(), 0.1);
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(FIELD_RADIUS),
        field_fill(&p).lerp_to_gamma(hover_fill(&p), 0.5 * hover),
    );
    let clip = ui
        .painter()
        .with_clip_rect(rect.shrink2(vec2(8.0, 0.0)).with_max_x(rect.right() - 26.0));
    let mut text_x = rect.left() + 10.0;
    if let Some(badge) = badge {
        clip.text(
            pos2(text_x, rect.center().y),
            Align2::LEFT_CENTER,
            badge,
            theme::semibold(12.0),
            p.text_faint,
        );
        text_x += 20.0;
    }
    clip.text(
        pos2(text_x, rect.center().y),
        Align2::LEFT_CENTER,
        shown,
        egui::FontId::proportional(13.0),
        p.text,
    );
    icons::chevron(
        ui.painter(),
        Rect::from_center_size(pos2(rect.right() - 14.0, rect.center().y), vec2(12.0, 12.0)),
        p.text_faint,
        1.0,
    );
    let mut picked = None;
    egui::Popup::from_toggle_button_response(&r)
        .style(theme::menu_style)
        .width(rect.width().max(140.0))
        .show(|ui| {
            // A long list (fonts, components) gets a filter box on top.
            let filter_id = r.id.with("filter");
            let mut filter: String = ui.data(|d| d.get_temp(filter_id)).unwrap_or_default();
            if options.len() > 12 {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut filter)
                        .hint_text("Search")
                        .desired_width(f32::INFINITY)
                        .margin(Margin::symmetric(10, 6)),
                );
                crate::a11y::name_field(&edit, &format!("{name} search"));
                edit.request_focus();
                ui.data_mut(|d| d.insert_temp(filter_id, filter.clone()));
                ui.add_space(4.0);
            }
            let needle = filter.trim().to_lowercase();
            egui::ScrollArea::vertical()
                // Tall enough for the prototype action menu (ten or eleven rows) to show its
                // last entry without scrolling.
                .max_height(360.0)
                .auto_shrink([true, true])
                .show(ui, |ui| {
                    for (value, label) in options {
                        if !needle.is_empty() && !label.to_lowercase().contains(&needle) {
                            continue;
                        }
                        let on = Some(value) == current;
                        if menu_row(ui, on.then_some(Icon::Check), label, None, false).clicked() {
                            picked = Some(value.clone());
                            ui.data_mut(|d| d.remove::<String>(filter_id));
                            ui.close();
                        }
                    }
                });
        });
    picked.filter(|v| Some(v) != current)
}

/// A labelled switch: `label` at the left, a pill at the right. Returns whether it changed.
pub(crate) fn switch(ui: &mut Ui, label: &str, on: &mut bool) -> Response {
    let p = theme::of(ui);
    let accent = theme::accent(ui.ctx());
    let (rect, mut r) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, *on, label));
    crate::a11y::author(&r, format!("design.{}", crate::a11y::slug(label)));
    if r.clicked() {
        *on = !*on;
        r.mark_changed();
    }
    icons::focus_ring(ui, &r, rect, 8);
    let t = ui.ctx().animate_bool_with_time(r.id.with("on"), *on, 0.14);
    ui.painter()
        .with_clip_rect(Rect::from_min_max(
            rect.min,
            pos2(rect.right() - 36.0, rect.bottom()),
        ))
        .text(
            pos2(rect.left(), rect.center().y),
            Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(13.0),
            p.text,
        );
    let track =
        Rect::from_center_size(pos2(rect.right() - 15.0, rect.center().y), vec2(30.0, 18.0));
    ui.painter().rect_filled(
        track,
        CornerRadius::same(9),
        field_fill(&p).lerp_to_gamma(accent, t),
    );
    let knob_x = egui::lerp((track.left() + 9.0)..=(track.right() - 9.0), t);
    ui.painter().circle_filled(
        pos2(knob_x, track.center().y),
        6.5,
        if p.dark {
            Color32::WHITE
        } else {
            Color32::from_gray(250)
        },
    );
    r
}

/// A slider over `min..=max`: a track filled to the value in the accent, and a knob.
/// Returns the new value while it is dragged.
pub(crate) fn slider(
    ui: &mut Ui,
    name: &str,
    value: f64,
    min: f64,
    max: f64,
    width: f32,
) -> Option<f64> {
    let p = theme::of(ui);
    let accent = theme::accent(ui.ctx());
    let (rect, r) = ui.allocate_exact_size(vec2(width, FIELD_H), Sense::click_and_drag());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Slider, true, name));
    crate::a11y::author(&r, format!("design.{}.slider", crate::a11y::slug(name)));
    icons::focus_ring(ui, &r, rect, 8);
    let track = Rect::from_center_size(rect.center(), vec2(rect.width() - 14.0, 4.0));
    let t = ((value - min) / (max - min)).clamp(0.0, 1.0) as f32;
    let mut out = None;
    if (r.dragged() || r.clicked())
        && let Some(pos) = r.interact_pointer_pos()
    {
        let f = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
        let v = (min + f64::from(f) * (max - min)).round();
        if (v - value).abs() > f64::EPSILON {
            out = Some(v);
        }
    }
    ui.painter()
        .rect_filled(track, CornerRadius::same(2), field_fill(&p));
    let filled = Rect::from_min_max(
        track.min,
        pos2(track.left() + track.width() * t, track.bottom()),
    );
    ui.painter()
        .rect_filled(filled, CornerRadius::same(2), accent);
    let hover =
        ui.ctx()
            .animate_bool_with_time(r.id.with("hover"), r.hovered() || r.dragged(), 0.1);
    ui.painter().circle_filled(
        pos2(filled.right(), track.center().y),
        6.5 + hover,
        Color32::WHITE,
    );
    ui.painter().circle_stroke(
        pos2(filled.right(), track.center().y),
        6.5 + hover,
        Stroke::new(1.0, Color32::from_black_alpha(60)),
    );
    out
}

/// A hairline between menu groups.
pub(crate) fn menu_separator(ui: &mut Ui) {
    ui.add_space(3.0);
    let (rule, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .rect_filled(rule.shrink2(vec2(6.0, 0.0)), 0.0, theme::of(ui).separator);
    ui.add_space(3.0);
}

/// One menu row: `icon`, `label`, and the shortcut as a chip at the right, on an accent wash
/// while hovered. `danger` tints a destructive row.
pub(crate) fn menu_row(
    ui: &mut Ui,
    icon: Option<Icon>,
    label: &str,
    shortcut: Option<&str>,
    danger: bool,
) -> Response {
    row(ui, icon, label, shortcut, danger, false)
}

/// A menu row that opens `content` as a submenu beside it (on hover, or the right arrow).
pub(crate) fn submenu_row<R>(
    ui: &mut Ui,
    icon: Option<Icon>,
    label: &str,
    enabled: bool,
    content: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let response = ui
        .add_enabled_ui(enabled, |ui| row(ui, icon, label, None, false, true))
        .inner;
    let popup = egui::containers::menu::SubMenu::new().show(ui, &response, |ui| {
        // A fixed width: a justified popup would otherwise stretch its rows to the screen.
        ui.set_width(SUBMENU_WIDTH);
        content(ui)
    });
    popup.map(|popup| {
        crate::a11y::name_menu(&popup.response, label);
        popup.inner
    })
}

fn row(
    ui: &mut Ui,
    icon: Option<Icon>,
    label: &str,
    shortcut: Option<&str>,
    danger: bool,
    submenu: bool,
) -> Response {
    let p = theme::of(ui);
    let accent = theme::accent(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
    crate::a11y::author(&response, format!("menu.{}", crate::a11y::slug(label)));
    icons::focus_ring(ui, &response, rect, 8);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    // The submenu this row opens is the open one of its menu (what egui's own submenu
    // buttons read).
    let open = submenu
        && egui::containers::menu::MenuState::from_ui(ui, |state, _| {
            state.open_item
                == Some(egui::containers::menu::SubMenu::id_from_widget_id(
                    response.id,
                ))
        });
    // `contains_pointer` as well as `hovered`: the row lights while the pointer is over it even
    // when a submenu's popup sits on top of its neighbours, and while the keyboard is on it.
    let hover = ui.ctx().animate_bool_with_time(
        response.id.with("hover"),
        (response.hovered() || response.contains_pointer() || response.has_focus() || open)
            && enabled,
        0.06,
    );
    ui.painter().rect_filled(
        rect.shrink2(vec2(2.0, 0.0)),
        CornerRadius::same(8),
        row_wash(&p, accent).gamma_multiply(hover),
    );
    let ink = if !enabled {
        p.text_faint.gamma_multiply(0.7)
    } else if danger {
        p.danger
    } else {
        p.text
    };
    let mut x = rect.left() + 10.0;
    {
        // Icon column: a row without an icon still lines up with its neighbours.
        if let Some(icon) = icon {
            let tint = if !enabled {
                p.text_faint.gamma_multiply(0.7)
            } else if danger {
                p.danger
            } else {
                p.text_dim.lerp_to_gamma(p.text, hover)
            };
            icons::paint(
                ui.painter(),
                icon,
                Rect::from_center_size(pos2(x + 8.0, rect.center().y), vec2(16.0, 16.0)),
                tint,
            );
        }
        x += 26.0;
    }
    ui.painter().text(
        pos2(x, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(13.0),
        ink,
    );
    if submenu {
        icons::chevron(
            ui.painter(),
            Rect::from_center_size(pos2(rect.right() - 14.0, rect.center().y), vec2(12.0, 12.0)),
            p.text_faint,
            0.0,
        );
    } else if let Some(keys) = shortcut {
        let galley = ui.painter().layout_no_wrap(
            keys.to_owned(),
            egui::FontId::proportional(11.5),
            p.text_faint,
        );
        let chip = Rect::from_min_size(
            pos2(
                rect.right() - 10.0 - galley.size().x - 12.0,
                rect.center().y - 10.0,
            ),
            vec2(galley.size().x + 12.0, 20.0),
        );
        ui.painter().rect_filled(
            chip,
            CornerRadius::same(6),
            if p.dark {
                Color32::from_white_alpha(14)
            } else {
                Color32::from_black_alpha(10)
            },
        );
        ui.painter().galley(
            pos2(chip.left() + 6.0, chip.center().y - galley.size().y / 2.0),
            galley,
            p.text_faint,
        );
    }
    response
}

/// A square icon button that stays lit while `on` (visibility, an aspect lock, a mode).
pub(crate) fn icon_toggle(ui: &mut Ui, icon: Icon, name: &str, on: bool) -> Response {
    square_button(ui, icon, name, on, true, FIELD_H)
}

/// Side of the small square buttons that sit beside a colour field.
pub(crate) const SMALL_H: f32 = 24.0;

/// [`icon_toggle`] at [`SMALL_H`], for a row that is short of width.
pub(crate) fn icon_toggle_small(ui: &mut Ui, icon: Icon, name: &str, on: bool) -> Response {
    square_button(ui, icon, name, on, true, SMALL_H)
}

/// [`icon_action`] at [`SMALL_H`].
pub(crate) fn icon_action_small(ui: &mut Ui, icon: Icon, name: &str) -> Response {
    square_button(ui, icon, name, false, false, SMALL_H)
}

/// A square icon button for a command (undo, remove a row, open History).
pub(crate) fn icon_action(ui: &mut Ui, icon: Icon, name: &str) -> Response {
    square_button(ui, icon, name, false, false, FIELD_H)
}

fn square_button(
    ui: &mut Ui,
    icon: Icon,
    name: &str,
    on: bool,
    toggle: bool,
    side: f32,
) -> Response {
    let p = theme::of(ui);
    let accent = theme::accent(ui.ctx());
    let (rect, r) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    if toggle {
        r.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, on, name));
    } else {
        r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), name));
    }
    crate::a11y::author(&r, format!("design.{}", crate::a11y::slug(name)));
    icons::focus_ring(ui, &r, rect, FIELD_RADIUS);
    let hover = ui
        .ctx()
        .animate_bool_with_time(r.id.with("hover"), r.hovered(), 0.1);
    let wash = if on {
        accent.gamma_multiply(0.30)
    } else {
        hover_fill(&p).gamma_multiply(hover)
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(FIELD_RADIUS), wash);
    let ink = if !ui.is_enabled() {
        p.text_faint.gamma_multiply(0.5)
    } else if on {
        p.text
    } else {
        p.text_dim.lerp_to_gamma(p.text, hover)
    };
    icons::paint(
        ui.painter(),
        icon,
        Rect::from_center_size(rect.center(), vec2(16.0, 16.0)),
        ink,
    );
    r.on_hover_text(name)
}

/// The automation id of a card's header: its title, with a count when the same title is drawn
/// twice in one frame (a layer with two shaders has two "Shader fill" cards).
fn card_id(ui: &Ui, title: &str) -> String {
    let base = format!("design.{}.section", crate::a11y::slug(title));
    let key = Id::new(("card-count", title));
    let pass = ui.ctx().cumulative_pass_nr();
    let n = ui.ctx().data_mut(|d| {
        let (seen, count): (u64, u32) = d.get_temp(key).unwrap_or((pass, 0));
        let count = if seen == pass { count + 1 } else { 1 };
        d.insert_temp(key, (pass, count));
        count
    });
    if n <= 1 { base } else { format!("{base}.{n}") }
}

/// A compact colour picker: a saturation and brightness square over a hue bar, `PICKER_W` wide.
/// Returns whether the colour changed.
pub(crate) fn colour_picker(ui: &mut Ui, colour: &mut Color32) -> bool {
    use egui::ecolor::Hsva;
    let key = Id::new("colour-picker-hsva");
    let mut hsva: Hsva = ui
        .data(|d| d.get_temp::<Hsva>(key))
        .filter(|h| Color32::from(*h) == *colour)
        .unwrap_or_else(|| Hsva::from(*colour));
    let mut changed = false;
    ui.set_width(PICKER_W);
    ui.spacing_mut().item_spacing.y = 10.0;
    // Saturation across, brightness up.
    let (square, response) = ui.allocate_exact_size(vec2(PICKER_W, 148.0), Sense::click_and_drag());
    if let Some(pos) = response.interact_pointer_pos() {
        hsva.s = ((pos.x - square.left()) / square.width()).clamp(0.0, 1.0);
        hsva.v = (1.0 - (pos.y - square.top()) / square.height()).clamp(0.0, 1.0);
        changed = true;
    }
    let hue = Color32::from(Hsva::new(hsva.h, 1.0, 1.0, 1.0));
    let mut mesh = egui::Mesh::default();
    for (pos, c) in [
        (square.left_top(), Color32::WHITE),
        (square.right_top(), hue),
        (square.right_bottom(), hue),
        (square.left_bottom(), Color32::WHITE),
    ] {
        mesh.colored_vertex(pos, c);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    let mut shade = egui::Mesh::default();
    for (pos, c) in [
        (square.left_top(), Color32::TRANSPARENT),
        (square.right_top(), Color32::TRANSPARENT),
        (square.right_bottom(), Color32::BLACK),
        (square.left_bottom(), Color32::BLACK),
    ] {
        shade.colored_vertex(pos, c);
    }
    shade.add_triangle(0, 1, 2);
    shade.add_triangle(0, 2, 3);
    ui.painter().add(egui::Shape::mesh(mesh));
    ui.painter().add(egui::Shape::mesh(shade));
    let knob = pos2(
        square.left() + hsva.s * square.width(),
        square.bottom() - hsva.v * square.height(),
    );
    ui.painter()
        .circle_stroke(knob, 6.0, Stroke::new(2.0, Color32::WHITE));
    ui.painter()
        .circle_stroke(knob, 7.5, Stroke::new(1.0, Color32::from_black_alpha(90)));
    // The hue bar.
    let (bar, response) = ui.allocate_exact_size(vec2(PICKER_W, 14.0), Sense::click_and_drag());
    if let Some(pos) = response.interact_pointer_pos() {
        hsva.h = ((pos.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
        changed = true;
    }
    let mut hues = egui::Mesh::default();
    for i in 0..=6u32 {
        let x = bar.left() + bar.width() * i as f32 / 6.0;
        let c = Color32::from(Hsva::new(i as f32 / 6.0, 1.0, 1.0, 1.0));
        hues.colored_vertex(pos2(x, bar.top()), c);
        hues.colored_vertex(pos2(x, bar.bottom()), c);
        if i > 0 {
            let k = i * 2;
            hues.add_triangle(k - 2, k - 1, k);
            hues.add_triangle(k - 1, k, k + 1);
        }
    }
    ui.painter().add(egui::Shape::mesh(hues));
    let thumb = pos2(bar.left() + hsva.h * bar.width(), bar.center().y);
    ui.painter()
        .circle_filled(thumb, 8.0, Color32::from(Hsva::new(hsva.h, 1.0, 1.0, 1.0)));
    ui.painter()
        .circle_stroke(thumb, 8.0, Stroke::new(2.0, Color32::WHITE));
    if changed {
        *colour = Color32::from(hsva);
    }
    ui.data_mut(|d| d.insert_temp(key, hsva));
    changed
}

/// Width of the colour picker's square and hue bar.
const PICKER_W: f32 = 216.0;
