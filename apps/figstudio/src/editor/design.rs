//! The Design panel's editable sections for the selection: Position, Layout, Appearance,
//! Fill, Stroke and Effects. Every control builds `EditOp`s for each selected layer as one
//! undo step; a value the layers do not share shows `Mixed`.

use egui::{Rect, Ui, vec2};
use figstudio_fig::edit::text_runs::TextStyleRunPatch;
use figstudio_fig::edit::variables::VarType;
use figstudio_fig::edit::{
    AlignEdge, Axis, BindField, EditOp, EffectPatch, EffectSpec, PaintPatch, PaintSlot, PaintSpec,
    Pivot,
};
use figstudio_fig::{Guid, Val};

use crate::icons::{self, Icon};
use crate::panels::design_section;
use crate::tab::Tab;

use super::commands::{self, EditCmd};
use super::design_gradient;
use super::design_styles::{self, Slot, StyleCard};
use super::widgets::{
    Badge, ColourChange, colour_hex, colour_row, num_field, num_field_badge, rgba_of, shared,
};
use super::{apply_tab_ops_ui, record_tab_error};

/// Figma's blend modes in its menu order (`PASS_THROUGH` only for containers).
const BLENDS: [(&str, &str); 17] = [
    ("PASS_THROUGH", "Pass through"),
    ("NORMAL", "Normal"),
    ("DARKEN", "Darken"),
    ("MULTIPLY", "Multiply"),
    ("COLOR_BURN", "Color burn"),
    ("LIGHTEN", "Lighten"),
    ("SCREEN", "Screen"),
    ("COLOR_DODGE", "Color dodge"),
    ("OVERLAY", "Overlay"),
    ("SOFT_LIGHT", "Soft light"),
    ("HARD_LIGHT", "Hard light"),
    ("DIFFERENCE", "Difference"),
    ("EXCLUSION", "Exclusion"),
    ("HUE", "Hue"),
    ("SATURATION", "Saturation"),
    ("COLOR", "Color"),
    ("LUMINOSITY", "Luminosity"),
];

/// The layers the panel edits: the selection, pages left out.
fn targets(tab: &Tab) -> Vec<Guid> {
    tab.selected()
        .into_iter()
        .filter(|&id| {
            tab.doc
                .node(id)
                .is_some_and(|n| n.kind != "CANVAS" && n.kind != "DOCUMENT")
        })
        .collect()
}

fn variable_binding(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let [target] = ids else { return };
    let Some(node) = tab.doc.node(*target) else {
        return;
    };
    let fields: Vec<(&str, BindField, VarType)> = [
        ("Opacity", BindField::Opacity, VarType::Number),
        ("Corner radius", BindField::CornerRadius, VarType::Number),
        ("Stroke weight", BindField::StrokeWeight, VarType::Number),
        ("Item spacing", BindField::ItemSpacing, VarType::Number),
        ("Padding left", BindField::PaddingLeft, VarType::Number),
        ("Padding top", BindField::PaddingTop, VarType::Number),
        ("Padding right", BindField::PaddingRight, VarType::Number),
        ("Padding bottom", BindField::PaddingBottom, VarType::Number),
        ("Width", BindField::Width, VarType::Number),
        ("Height", BindField::Height, VarType::Number),
        ("Font size", BindField::FontSize, VarType::Number),
        (
            "Paragraph spacing",
            BindField::ParagraphSpacing,
            VarType::Number,
        ),
        ("Visibility", BindField::Visible, VarType::Bool),
        ("Text", BindField::Characters, VarType::String),
    ]
    .into_iter()
    .filter(|(_, field, _)| {
        !matches!(
            field,
            BindField::FontSize | BindField::ParagraphSpacing | BindField::Characters
        ) || node.kind == "TEXT"
    })
    .filter(|(_, field, _)| {
        !matches!(
            field,
            BindField::ItemSpacing
                | BindField::PaddingLeft
                | BindField::PaddingTop
                | BindField::PaddingRight
                | BindField::PaddingBottom
        ) || node.data.text("stackMode").is_some()
    })
    .collect();
    if fields.is_empty() {
        return;
    }
    let id = egui::Id::new(("design-variable-field", tab.id, target));
    let selected = ui
        .ctx()
        .data(|data| data.get_temp::<usize>(id))
        .unwrap_or(0)
        .min(fields.len() - 1);
    let (label, field, kind) = fields[selected];
    let current = field.bound_variable(&node.data);
    let options = crate::assets::index(ui.ctx(), tab).binding_options(&tab.doc, kind, field);
    crate::kit::card_with(ui, "Variable binding", None, true, false, |ui| {
        let field_options: Vec<_> = fields
            .iter()
            .enumerate()
            .map(|(index, (label, _, _))| (index, (*label).to_string()))
            .collect();
        if let Some(index) = super::design_component::pick(
            ui,
            "Variable binding field",
            Some(&selected),
            &field_options,
        ) {
            ui.ctx().data_mut(|data| data.insert_temp(id, index));
        }
        let name = format!("Variable for {label}");
        if let Some(variable) = super::design_component::pick(ui, &name, Some(&current), &options) {
            let _ = apply_tab_ops_ui(
                tab,
                &[EditOp::BindVariable {
                    target: *target,
                    field,
                    variable,
                }],
                Some("Variable binding"),
                None,
            );
        }
    });
}

/// A number field with a variable control beside it, when one layer is selected and `bind`
/// names the field it drives. Several layers, or a field without `bind`, get the plain field.
pub(super) fn bind_beside(
    ui: &mut Ui,
    tab: &mut Tab,
    ids: &[Guid],
    bind: Option<(BindField, &str)>,
    field: impl FnOnce(&mut Ui) -> Option<f64>,
) -> Option<f64> {
    let (&[target], Some((bind, label))) = (ids, bind) else {
        return field(ui);
    };
    beside_control(ui, |ui| bind_menu(ui, tab, target, bind, label), field)
}

/// Lays `field` beside `control`. Two square slots (the control and unbind) stay reserved so
/// the field does not move.
fn beside_control<T>(
    ui: &mut Ui,
    control: impl FnOnce(&mut Ui),
    field: impl FnOnce(&mut Ui) -> Option<T>,
) -> Option<T> {
    let mut out = None;
    ui.horizontal(|ui| {
        let slots = 2.0 * crate::kit::FIELD_H + 2.0 * ui.spacing().item_spacing.x;
        let field_w = (ui.available_width() - slots).max(40.0);
        ui.allocate_ui(vec2(field_w, crate::kit::FIELD_H), |ui| out = field(ui));
        control(ui);
    });
    out
}

/// The variable control for one number field, offering the variables whose scopes allow `field`.
fn bind_menu(ui: &mut Ui, tab: &mut Tab, target: Guid, field: BindField, label: &str) {
    let Some(node) = tab.doc.node(target) else {
        return;
    };
    let current = field.bound_variable(&node.data);
    let options =
        crate::assets::index(ui.ctx(), tab).binding_options(&tab.doc, VarType::Number, field);
    if let Some(variable) = variable_control(ui, label, current, &options) {
        bind_field(tab, target, field, variable);
    }
}

/// The variable control for a paint's colour: the colour variables whose scopes allow the
/// paint list `slot` on `target`, the bound one marked.
fn paint_bind_menu(
    ui: &mut Ui,
    tab: &mut Tab,
    target: Guid,
    slot: PaintSlot,
    index: usize,
    label: &str,
    paint: &Val,
) {
    let Some(node) = tab.doc.node(target) else {
        return;
    };
    let list = slot.field();
    let current = paint
        .path(&["colorVar", "value", "alias", "guid"])
        .and_then(Val::as_guid);
    let options = crate::assets::index(ui.ctx(), tab).paint_binding_options(&tab.doc, node, list);
    if let Some(variable) = variable_control(ui, label, current, &options) {
        let _ = apply_tab_ops_ui(
            tab,
            &[EditOp::BindPaintVariable {
                target,
                field: list.to_string(),
                paint_index: index,
                variable,
            }],
            Some("Variable binding"),
            None,
        );
    }
}

/// The variable control on gradient stop `stop` (named `name`) of paint `index` of `slot` on
/// `target`, binding it through `EditOp::BindStopVariable`.
fn stop_bind_menu(
    ui: &mut Ui,
    tab: &mut Tab,
    (target, slot, index): (Guid, PaintSlot, usize),
    stop: usize,
    name: &str,
    current: Option<Guid>,
) {
    let Some(node) = tab.doc.node(target) else {
        return;
    };
    let list = slot.field();
    let options = crate::assets::index(ui.ctx(), tab).paint_binding_options(&tab.doc, node, list);
    if let Some(variable) = variable_control(ui, name, current, &options) {
        let _ = apply_tab_ops_ui(
            tab,
            &[EditOp::BindStopVariable {
                target,
                field: list.to_string(),
                paint_index: index,
                stop_index: stop,
                variable,
            }],
            Some("Variable binding"),
            None,
        );
    }
}

/// A toggle that opens a menu of `options` with `current` marked, and an unbind button when
/// bound. Returns `Some(Some(v))` to bind `v`, `Some(None)` to unbind, and `None` when nothing
/// was picked.
fn variable_control(
    ui: &mut Ui,
    label: &str,
    current: Option<Guid>,
    options: &[(Option<Guid>, String)],
) -> Option<Option<Guid>> {
    let shown = current
        .and_then(|c| options.iter().find(|(v, _)| *v == Some(c)))
        .map_or("Unbound", |(_, name)| name.as_str())
        .to_string();
    let mut picked = None;
    let opener = crate::kit::icon_toggle(
        ui,
        Icon::Variable,
        &format!("Bind variable to {label}"),
        current.is_some(),
    )
    .on_hover_text(shown);
    egui::Popup::from_toggle_button_response(&opener)
        .style(crate::theme::menu_style)
        .show(|ui| {
            for (variable, name) in options {
                if ui.radio(*variable == current, name.as_str()).clicked() {
                    picked = Some(*variable);
                    ui.close();
                }
            }
        });
    if current.is_some()
        && crate::kit::icon_action(ui, Icon::Close, &format!("Unbind {label}")).clicked()
    {
        picked = Some(None);
    }
    picked
}

fn bind_field(tab: &mut Tab, target: Guid, field: BindField, variable: Option<Guid>) {
    let _ = apply_tab_ops_ui(
        tab,
        &[EditOp::BindVariable {
            target,
            field,
            variable,
        }],
        Some("Variable binding"),
        None,
    );
}

/// A number from each target's data.
fn nums(tab: &Tab, ids: &[Guid], f: impl Fn(&Val) -> Option<f64>) -> Vec<f64> {
    ids.iter()
        .filter_map(|id| tab.doc.node(*id).map(|n| f(&n.data).unwrap_or(0.0)))
        .collect()
}

fn num(data: &Val, path: &[&str]) -> Option<f64> {
    data.path(path).and_then(Val::as_f32).map(f64::from)
}

/// Rotation as Figma shows it: degrees counter-clockwise.
fn rotation(data: &Val) -> f64 {
    let t = figstudio_fig::edit::space::Xform::of(data);
    (-t.m10).atan2(t.m00).to_degrees()
}

/// Runs one op per target as a single undo step. `key` coalesces scrubbing into one step.
fn each(
    tab: &mut Tab,
    ids: &[Guid],
    label: &str,
    key: Option<&str>,
    op: impl Fn(Guid, &Val) -> Option<EditOp>,
) {
    let ops: Vec<EditOp> = ids
        .iter()
        .filter_map(|&id| tab.doc.node(id).and_then(|n| op(id, &n.data)))
        .collect();
    if !ops.is_empty() {
        let _ = apply_tab_ops_ui(tab, &ops, Some(label), key);
    }
}

/// One layer setting changed: opacity, blend mode, clip content or aspect lock.
#[derive(Clone)]
enum Prop {
    Opacity(f64),
    Blend(String),
    Clip(bool),
    AspectLock(bool),
}

fn layer_props(target: Guid, prop: Prop) -> EditOp {
    let (mut opacity, mut blend_mode, mut clip_content, mut proportions_locked) =
        (None, None, None, None);
    match prop {
        Prop::Opacity(v) => opacity = Some(v),
        Prop::Blend(b) => blend_mode = Some(b),
        Prop::Clip(c) => clip_content = Some(c),
        Prop::AspectLock(l) => proportions_locked = Some(l),
    }
    EditOp::SetLayerProps {
        target,
        visible: None,
        locked: None,
        opacity,
        blend_mode,
        clip_content,
        proportions_locked,
    }
}

/// The tabs of the Design panel, in order.
const TABS: [&str; 3] = ["Design", "Prototype", "Export"];

fn tab_key(tab: &Tab) -> egui::Id {
    egui::Id::new(("design-tab", tab.id))
}

/// Which tab of the panel is showing for `tab`: 0 Design, 1 Prototype, 2 Export.
pub fn design_tab(ctx: &egui::Context, tab: &Tab) -> usize {
    ctx.data(|d| d.get_temp::<usize>(tab_key(tab)))
        .unwrap_or(0)
        .min(TABS.len() - 1)
}

/// The panel's pinned header: the layer's tile, its editable name and a caption, then the
/// Design / Prototype / Export tabs. Returns the tile's response (the layer menu opens on it),
/// or `None` when the selection has no Design panel (a page).
pub fn design_header(ui: &mut Ui, tab: &mut Tab) -> Option<egui::Response> {
    let ids = targets(tab);
    if ids.is_empty() {
        return None;
    }
    crate::kit::panel_style(ui);
    let p = crate::theme::of(ui);
    let (icon, caption) = match ids.as_slice() {
        [id] => tab.doc.node(*id).map_or((Icon::Dot, String::new()), |n| {
            let size = figstudio_render::node_bounds(&tab.doc, n.id)
                .map(|b| format!(" \u{b7} {:.0} \u{d7} {:.0}", b.width(), b.height()))
                .unwrap_or_default();
            let nested = tab.doc.descendant_count(n.id);
            let nested = if nested > 0 {
                format!(" \u{b7} {nested} layers")
            } else {
                String::new()
            };
            (
                icons::for_kind(&n.kind),
                format!("{}{size}{nested}", n.kind.to_lowercase().replace('_', " ")),
            )
        }),
        _ => (Icon::Layers, "Selection".to_owned()),
    };
    let mut tile = None;
    ui.push_id(("design-header", tab.id, &ids), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let (rect, response) = ui.allocate_exact_size(vec2(40.0, 40.0), egui::Sense::click());
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::same(12),
                crate::kit::field_fill(&p),
            );
            icons::paint(
                ui.painter(),
                icon,
                egui::Rect::from_center_size(rect.center(), vec2(18.0, 18.0)),
                p.text_dim,
            );
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Layer menu")
            });
            crate::a11y::author(&response, "design.layer-menu");
            icons::focus_ring(ui, &response, rect, 12);
            tile = Some(response);
            // Undo, redo and History sit at the right; the name takes what is left.
            let right = ui.available_width().min(crate::kit::FIELD_H + 4.0);
            let name_width = (ui.available_width() - right - 10.0).max(60.0);
            ui.allocate_ui(vec2(name_width, 40.0), |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    if ids.len() == 1 {
                        ui.scope(|ui| {
                            ui.visuals_mut().extreme_bg_color = egui::Color32::TRANSPARENT;
                            ui.style_mut().override_font_id = Some(crate::theme::semibold(15.0));
                            super::design_more::name(ui, tab, &ids);
                        });
                    } else {
                        ui.label(
                            egui::RichText::new(format!("{} layers", ids.len()))
                                .font(crate::theme::semibold(15.0)),
                        );
                    }
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&caption).size(11.5).color(p.text_faint),
                        )
                        .truncate(),
                    );
                });
            });
            ui.spacing_mut().item_spacing.x = 2.0;
            super::history_view::header_buttons(ui, tab);
        });
        ui.add_space(10.0);
        let current = design_tab(ui.ctx(), tab);
        if let Some(i) = crate::kit::segmented(ui, "design-tabs", &TABS, current) {
            ui.data_mut(|d| d.insert_temp(tab_key(tab), i));
        }
        ui.add_space(10.0);
    });
    tile
}

/// The Design panel's sections for the selection on the tab showing.
pub fn design_sections(ui: &mut Ui, tab: &mut Tab) {
    super::inspector::update_edit_session(ui, tab);
    let ids = targets(tab);
    if ids.is_empty() {
        return;
    }
    crate::kit::panel_style(ui);
    let which = design_tab(ui.ctx(), tab);
    ui.push_id(("design", tab.id, &ids), |ui| match which {
        0 if slices_only(tab, &ids) => {
            // A slice holds no paint, effects or grids: its position and size only.
            position(ui, tab, &ids);
            layout(ui, tab, &ids);
        }
        0 => {
            // Figma's order, with the layer-type sections after the geometry.
            position(ui, tab, &ids);
            layout(ui, tab, &ids);
            if ids.len() == 1
                && tab
                    .doc
                    .node(ids[0])
                    .is_some_and(|node| node.kind == "BRUSH")
            {
                brush_settings(ui, tab, &ids);
            }
            super::design_grids::section(ui, tab, &ids);
            super::design_annotations::section(ui, tab, &ids);
            appearance(ui, tab, &ids);
            variable_binding(ui, tab, &ids);
            super::design_proto::boolean_mask(ui, tab, &ids);
            super::design_more::kind_sections(ui, tab, &ids);
            if !text_range_fill(ui, tab, &ids) {
                paints(ui, tab, &ids, PaintSlot::Fill);
            }
            paints(ui, tab, &ids, PaintSlot::Stroke);
            effects(ui, tab, &ids);
        }
        1 => super::design_proto::prototype(ui, tab, &ids),
        _ => super::design_more::export(ui, tab, &ids),
    });
}

fn brush_settings(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let Some(data) = ids
        .first()
        .and_then(|id| tab.doc.node(*id))
        .map(|node| node.data.clone())
    else {
        return;
    };
    let brush_type = data.text("brushType").unwrap_or("STRETCH").to_string();
    let brush_types = vec![
        ("STRETCH".to_string(), "Stretch".to_string()),
        ("SCATTER".to_string(), "Scatter".to_string()),
    ];
    if let Some(value) = crate::kit::select(
        ui,
        "Brush type",
        &brush_type,
        Some(&brush_type),
        &brush_types,
        None,
    ) {
        each(tab, ids, "Brush type", None, |target, _| {
            Some(EditOp::SetBrushType {
                target,
                brush_type: value.clone(),
            })
        });
    }
    if brush_type == "SCATTER" {
        let settings = data.get("scatterStrokeSettings");
        let value = |key: &str| {
            settings
                .and_then(|object| object.get(key))
                .and_then(|entry| entry.as_f32())
                .map(f64::from)
                .unwrap_or(0.0)
        };
        let mut values = [
            value("gap"),
            value("wiggle"),
            value("angularJitter"),
            value("rotation"),
            value("sizeJitter"),
        ];
        let fields = [
            ("Gap", "gap"),
            ("Wiggle", "wiggle"),
            ("Angular jitter", "angular jitter"),
            ("Rotation", "rotation"),
            ("Size jitter", "size jitter"),
        ];
        let mut edited = false;
        for (index, (label, name)) in fields.iter().enumerate() {
            if let Some(next) = num_field(ui, label, name, Some(values[index]), 0.1, 100.0) {
                values[index] = next;
                edited = true;
            }
        }
        if edited {
            each(
                tab,
                ids,
                "Scatter brush settings",
                Some("design:scatter-brush"),
                |target, _| {
                    Some(EditOp::SetScatterStrokeSettings {
                        target,
                        gap: values[0],
                        wiggle: values[1],
                        angular_jitter: values[2],
                        rotation: values[3],
                        size_jitter: values[4],
                    })
                },
            );
        }
    }
}

/// Whether every layer in `ids` is a slice, which shows only its position and size.
fn slices_only(tab: &Tab, ids: &[Guid]) -> bool {
    ids.iter()
        .all(|id| tab.doc.node(*id).is_some_and(|n| n.kind == "SLICE"))
}

fn position(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    design_section(ui, "Position", |ui| {
        // Two capsules of icon buttons: the edges, then the centres.
        let aligns = [
            (Icon::AlignLeft, AlignEdge::Left, "Align left"),
            (
                Icon::AlignHCenter,
                AlignEdge::HCenter,
                "Align horizontal centers",
            ),
            (Icon::AlignRight, AlignEdge::Right, "Align right"),
            (Icon::AlignTop, AlignEdge::Top, "Align top"),
            (
                Icon::AlignVCenter,
                AlignEdge::VCenter,
                "Align vertical centers",
            ),
            (Icon::AlignBottom, AlignEdge::Bottom, "Align bottom"),
        ];
        ui.columns(2, |cols| {
            for (col, group) in cols.iter_mut().zip(aligns.chunks(3)) {
                let list: Vec<(Icon, &str, bool)> = group
                    .iter()
                    .map(|(icon, edge, name)| (*icon, *name, EditCmd::Align(*edge).enabled(tab)))
                    .collect();
                if let Some(k) = crate::kit::icon_group(col, &list, None) {
                    let res = commands::run(tab, EditCmd::Align(group[k].1));
                    record_tab_error(tab, res);
                }
            }
        });
        let x = shared(&nums(tab, ids, |d| num(d, &["transform", "m02"])));
        let y = shared(&nums(tab, ids, |d| num(d, &["transform", "m12"])));
        ui.columns(2, |cols| {
            if let Some(v) = num_field(&mut cols[0], "X", "X position", x, 1.0, 56.0) {
                each(tab, ids, "Move layer", Some("design:x"), |id, d| {
                    Some(EditOp::Move {
                        target: id,
                        x: v,
                        y: num(d, &["transform", "m12"]).unwrap_or(0.0),
                        relative: false,
                    })
                });
            }
            if let Some(v) = num_field(&mut cols[1], "Y", "Y position", y, 1.0, 56.0) {
                each(tab, ids, "Move layer", Some("design:y"), |id, d| {
                    Some(EditOp::Move {
                        target: id,
                        x: num(d, &["transform", "m02"]).unwrap_or(0.0),
                        y: v,
                        relative: false,
                    })
                });
            }
        });
        let r = shared(&nums(tab, ids, |d| Some(rotation(d))));
        ui.columns(2, |cols| {
            if let Some(v) = num_field_badge(
                &mut cols[0],
                Badge::Icon(Icon::Restart),
                "Layer rotation",
                r.map(|v| v.round()),
                1.0,
                44.0,
                "Mixed",
            ) {
                each(
                    tab,
                    ids,
                    "Rotate layer",
                    Some("design:rotation"),
                    |id, _| {
                        Some(EditOp::Rotate {
                            target: id,
                            degrees: -v,
                            pivot: Pivot::Center,
                        })
                    },
                );
            }
            let flips = [
                (Icon::FlipH, Axis::Horizontal, "Flip horizontal"),
                (Icon::FlipV, Axis::Vertical, "Flip vertical"),
            ];
            let list: Vec<(Icon, &str, bool)> =
                flips.iter().map(|(i, _, n)| (*i, *n, true)).collect();
            if let Some(k) = crate::kit::icon_group(&mut cols[1], &list, None) {
                let res = commands::run(tab, EditCmd::Flip(flips[k].1));
                record_tab_error(tab, res);
            }
        });
    });
}

fn layout(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    design_section(ui, "Layout", |ui| {
        let w = shared(&nums(tab, ids, |d| num(d, &["size", "x"])));
        let h = shared(&nums(tab, ids, |d| num(d, &["size", "y"])));
        let locked = ids.iter().all(|id| {
            tab.doc
                .node(*id)
                .is_some_and(|n| n.data.flag("proportionsConstrained") == Some(true))
        });
        let (mut new_w, mut new_h) = (None, None);
        ui.columns(2, |cols| {
            new_w = bind_beside(
                &mut cols[0],
                tab,
                ids,
                Some((BindField::Width, "Width")),
                |ui| num_field(ui, "W", "Width", w, 1.0, 56.0),
            );
            new_h = bind_beside(
                &mut cols[1],
                tab,
                ids,
                Some((BindField::Height, "Height")),
                |ui| num_field(ui, "H", "Height", h, 1.0, 56.0),
            );
        });
        if new_w.is_some() || new_h.is_some() {
            each(tab, ids, "Resize layer", Some("design:size"), |id, d| {
                let (cw, ch) = (
                    num(d, &["size", "x"]).unwrap_or(0.0),
                    num(d, &["size", "y"]).unwrap_or(0.0),
                );
                let (mut nw, mut nh) = (new_w.unwrap_or(cw), new_h.unwrap_or(ch));
                // The aspect lock keeps each layer's own ratio.
                if locked && cw > 0.0 && ch > 0.0 {
                    if new_w.is_some() {
                        nh = nw * ch / cw;
                    } else {
                        nw = nh * cw / ch;
                    }
                }
                Some(EditOp::Resize {
                    target: id,
                    width: nw.max(0.01),
                    height: nh.max(0.01),
                })
            });
        }
        let mut lock = locked;
        if crate::kit::switch(ui, "Lock aspect ratio", &mut lock).changed() {
            each(tab, ids, "Lock aspect ratio", None, |id, _| {
                Some(layer_props(id, Prop::AspectLock(!locked)))
            });
        }
        // Groups are stored as frames that fit their layers; they do not clip.
        let frames = ids.iter().all(|id| {
            tab.doc.node(*id).is_some_and(|n| {
                matches!(n.kind.as_str(), "FRAME" | "SYMBOL" | "INSTANCE")
                    && !figstudio_fig::edit::groups::is_group(n)
            })
        });
        if frames {
            let clips = ids.iter().all(|id| {
                tab.doc
                    .node(*id)
                    .is_some_and(|n| n.data.flag("frameMaskDisabled") != Some(true))
            });
            let mut on = clips;
            if crate::kit::switch(ui, "Clip content", &mut on).changed() {
                each(tab, ids, "Clip content", None, |id, _| {
                    Some(layer_props(id, Prop::Clip(on)))
                });
            }
        }
    });
}

/// Layers whose corners can be rounded.
fn has_corners(kind: &str) -> bool {
    matches!(
        kind,
        "ROUNDED_RECTANGLE"
            | "RECTANGLE"
            | "FRAME"
            | "SYMBOL"
            | "INSTANCE"
            | "REGULAR_POLYGON"
            | "STAR"
    )
}

fn appearance(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    design_section(ui, "Appearance", |ui| {
        let visible = ids.iter().all(|id| {
            tab.doc
                .node(*id)
                .is_some_and(|n| n.data.flag("visible") != Some(false))
        });
        let opacity = shared(&nums(tab, ids, |d| {
            Some(d.num("opacity").map_or(1.0, f64::from) * 100.0)
        }));
        ui.horizontal(|ui| {
            let gap = ui.spacing().item_spacing.x;
            let slider_w = ui.available_width() - 72.0 - crate::kit::FIELD_H - gap * 2.0;
            let mut set = crate::kit::slider(
                ui,
                "Opacity slider",
                opacity.unwrap_or(100.0),
                0.0,
                100.0,
                slider_w.max(40.0),
            );
            ui.allocate_ui(vec2(72.0, crate::kit::FIELD_H), |ui| {
                if let Some(v) = num_field_badge(
                    ui,
                    Badge::Icon(Icon::Opacity),
                    "Opacity",
                    opacity.map(f64::round),
                    1.0,
                    40.0,
                    "Mixed",
                ) {
                    set = Some(v);
                }
            });
            if let Some(v) = set {
                let v = (v / 100.0).clamp(0.0, 1.0);
                each(tab, ids, "Set opacity", Some("design:opacity"), |id, _| {
                    Some(layer_props(id, Prop::Opacity(v)))
                });
            }
            let eye = if visible { Icon::Eye } else { Icon::EyeOff };
            if crate::kit::icon_toggle(ui, eye, "Visible", visible).clicked() {
                let res = commands::run(tab, EditCmd::ToggleVisible);
                record_tab_error(tab, res);
            }
        });
        let blend = {
            let modes: Vec<&str> = ids
                .iter()
                .filter_map(|id| tab.doc.node(*id))
                .map(|n| n.data.text("blendMode").unwrap_or("PASS_THROUGH"))
                .collect();
            modes
                .first()
                .filter(|m| modes.iter().all(|x| x == *m))
                .map(|m| m.to_string())
        };
        let shown = blend
            .as_deref()
            .and_then(|b| BLENDS.iter().find(|(k, _)| *k == b))
            .map_or("Mixed", |(_, l)| *l);
        let options: Vec<(String, String)> = BLENDS
            .iter()
            .map(|(k, l)| (k.to_string(), l.to_string()))
            .collect();
        if let Some(k) = crate::kit::select(ui, "Blend mode", shown, blend.as_ref(), &options, None)
        {
            each(tab, ids, "Set blend mode", None, |id, _| {
                Some(layer_props(id, Prop::Blend(k.clone())))
            });
        }
        let corner_ids: Vec<Guid> = ids
            .iter()
            .copied()
            .filter(|id| tab.doc.node(*id).is_some_and(|n| has_corners(&n.kind)))
            .collect();
        if corner_ids.len() == ids.len() {
            corners(ui, tab, &corner_ids);
        }
    });
}

fn corner_values(d: &Val) -> [f64; 4] {
    let all = d.num("cornerRadius").map_or(0.0, f64::from);
    if d.flag("rectangleCornerRadiiIndependent") == Some(true) {
        [
            "rectangleTopLeftCornerRadius",
            "rectangleTopRightCornerRadius",
            "rectangleBottomRightCornerRadius",
            "rectangleBottomLeftCornerRadius",
        ]
        .map(|k| d.num(k).map_or(all, f64::from))
    } else {
        [all; 4]
    }
}

fn corners(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let sets: Vec<[f64; 4]> = ids
        .iter()
        .filter_map(|id| tab.doc.node(*id).map(|n| corner_values(&n.data)))
        .collect();
    let independent_id = ui.make_persistent_id("design-corners-split");
    let differ = sets
        .iter()
        .any(|c| c.iter().any(|v| (v - c[0]).abs() > 1e-6));
    let mut split: bool = ui.data(|d| d.get_temp(independent_id)).unwrap_or(differ);
    let set_all = |tab: &mut Tab, radii: &dyn Fn([f64; 4]) -> [f64; 4]| {
        each(
            tab,
            ids,
            "Set corner radius",
            Some("design:radius"),
            |id, d| {
                let r = radii(corner_values(d));
                Some(EditOp::SetCornerRadii {
                    target: id,
                    radii: r.map(|v| v.max(0.0) as f32),
                    smoothing: None,
                })
            },
        );
    };
    if split {
        let names = [
            ("TL", "Top left radius"),
            ("TR", "Top right radius"),
            ("BR", "Bottom right radius"),
            ("BL", "Bottom left radius"),
        ];
        for pair in [[0usize, 1], [3, 2]] {
            ui.columns(2, |cols| {
                for (col, i) in cols.iter_mut().zip(pair) {
                    let (label, name) = names[i];
                    let v = shared(&sets.iter().map(|c| c[i]).collect::<Vec<_>>());
                    if let Some(nv) = num_field(col, label, name, v, 0.5, 30.0) {
                        set_all(tab, &|mut c| {
                            c[i] = nv;
                            c
                        });
                    }
                }
            });
        }
    } else {
        let v = shared(&sets.iter().map(|c| c[0]).collect::<Vec<_>>());
        ui.columns(2, |cols| {
            if let Some(nv) = bind_beside(
                &mut cols[0],
                tab,
                ids,
                Some((BindField::CornerRadius, "Corner radius")),
                |ui| {
                    num_field_badge(
                        ui,
                        Badge::Icon(Icon::Corner),
                        "Corner radius",
                        v,
                        0.5,
                        44.0,
                        "Mixed",
                    )
                },
            ) {
                set_all(tab, &|_| [nv; 4]);
            }
        });
    }
    if crate::kit::switch(ui, "Independent corners", &mut split).changed() {
        ui.data_mut(|d| d.insert_temp(independent_id, split));
    }
}

fn paint_style_slot(slot: PaintSlot) -> Slot {
    match slot {
        PaintSlot::Fill => Slot::Fill,
        PaintSlot::Stroke => Slot::Stroke,
    }
}

fn slot_name(slot: PaintSlot) -> &'static str {
    match slot {
        PaintSlot::Fill => "Fill",
        PaintSlot::Stroke => "Stroke",
    }
}

/// Each target's paint list for `slot`.
fn paint_lists(tab: &Tab, ids: &[Guid], slot: PaintSlot) -> Vec<Vec<Val>> {
    ids.iter()
        .filter_map(|id| tab.doc.node(*id))
        .map(|n| {
            n.data
                .get(slot.field())
                .map(|v| v.items().iter().map(|p| p.clone().into_owned()).collect())
                .unwrap_or_default()
        })
        .collect()
}

fn same_lists(lists: &[Vec<Val>]) -> bool {
    lists.first().is_some_and(|f| lists.iter().all(|l| l == f))
}

/// The shared fill list for the selected UTF-16 units, with missing run fills inheriting the
/// layer's paint list. An error means the runs have different fills.
fn range_paints(data: &Val, start: usize, end: usize) -> Result<Option<&Val>, ()> {
    let base = data.get("fillPaints");
    let mut fills = crate::text_edit::range_styles(data, start, end)
        .map(|run| run.and_then(|entry| entry.get("fillPaints")).or(base));
    let first = fills.next().flatten();
    if fills.all(|fill| fill == first) {
        Ok(first)
    } else {
        Err(())
    }
}

/// A selected text range edits its own solid fill. Whole-layer paint lists use `paints`.
fn text_range_fill(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) -> bool {
    let Some((target, start, end)) = crate::text_edit::utf16_range(tab) else {
        return false;
    };
    if ids != [target] {
        return false;
    }
    let Some(node) = tab.doc.node(target) else {
        return false;
    };
    let fills = range_paints(&node.data, start, end);
    let rgba = fills.ok().flatten().and_then(|fill| {
        let [paint] = fill.items() else {
            return None;
        };
        (paint.text("type") == Some("SOLID") && paint.flag("visible") != Some(false))
            .then(|| rgba_of(paint.get("color"), 1.0))
    });
    let mixed = fills.is_err();
    let mut hex = None;
    design_section(ui, "Fill", |ui| {
        ui.push_id(("range-fill", tab.id, target, start, end), |ui| {
            hex = colour_hex(ui, "Fill", rgba, tab.doc.revision);
            if mixed {
                ui.label("Mixed");
            }
        });
    });
    if let Some(hex) = hex {
        let op = EditOp::StyleTextRange {
            target,
            utf16_start: start,
            utf16_end: end,
            style: TextStyleRunPatch {
                fill_hex: Some(hex),
                ..Default::default()
            },
        };
        let key = format!("design:range-fill:{target}:{start}:{end}");
        let _ = apply_tab_ops_ui(tab, &[op], Some("Edit text fill"), Some(&key));
    }
    true
}

fn paints(ui: &mut Ui, tab: &mut Tab, ids: &[Guid], slot: PaintSlot) {
    let lists = paint_lists(tab, ids, slot);
    let name = slot_name(slot);
    // An empty list shows only its title and +, as in Figma.
    let empty = lists.iter().all(Vec::is_empty);
    let style = StyleCard::new(tab, ids, paint_style_slot(slot));
    let add = format!("Add {}", name.to_lowercase());
    let add_button = (!style.locked()).then_some(add.as_str());
    let mut control = |ui: &mut Ui, at: Rect| style.control(ui, at);
    let clicked = crate::kit::card_with_control(
        ui,
        name,
        add_button,
        !empty || style.locked(),
        &mut control,
        |ui| {
            style.body(ui, |ui| {
                if !same_lists(&lists) {
                    ui.label(egui::RichText::new("Mixed").color(crate::theme::of(ui).text_faint));
                    return;
                }
                // Figma lists the top paint first; the file stores it last.
                let list = &lists[0];
                for index in (0..list.len()).rev() {
                    paint_row(ui, tab, ids, slot, index, &list[index], list.len());
                }
                if slot == PaintSlot::Stroke {
                    stroke_style(ui, tab, ids);
                }
            });
        },
    );
    if let Some(action) = style.take() {
        design_styles::apply(tab, paint_style_slot(slot), ids, action);
    }
    if clicked {
        let hex = if slot == PaintSlot::Fill {
            "#D9D9D9"
        } else {
            "#000000"
        };
        each(tab, ids, &add, None, |id, _| {
            Some(EditOp::AddPaint {
                target: id,
                slot,
                paint: PaintSpec::Solid {
                    hex: hex.into(),
                    opacity: None,
                    visible: None,
                    blend_mode: None,
                },
                index: None,
            })
        });
    }
}

/// Width left for a row's colour or value once its `buttons` icon buttons are placed.
fn beside_buttons(ui: &Ui, buttons: usize) -> f32 {
    let gap = ui.spacing().item_spacing.x;
    ui.available_width() - buttons as f32 * (crate::kit::SMALL_H + gap)
}

/// Return the destination in the visible list. Paints reverse this before storage.
fn reorder_buttons(ui: &mut Ui, label: &str, row: usize, count: usize) -> Option<usize> {
    let mut moved = None;
    for (icon, direction, to) in [
        (
            Icon::AlignBottom,
            "down",
            (row + 1 < count).then_some(row + 1),
        ),
        (Icon::AlignTop, "up", row.checked_sub(1)),
    ] {
        ui.add_enabled_ui(to.is_some(), |ui| {
            if crate::kit::icon_action_small(
                ui,
                icon,
                &format!("Move {} {direction}", label.to_lowercase()),
            )
            .clicked()
            {
                moved = to;
            }
        });
    }
    moved
}

fn item_blend<'a>(ui: &mut Ui, label: &str, item: &'a Val, width: Option<f32>) -> Option<&'a str> {
    let mode = item.text("blendMode").unwrap_or("NORMAL");
    let choices = &BLENDS[1..]; // Pass through is only for containers.
    let shown = choices
        .iter()
        .find(|(k, _)| *k == mode)
        .map_or(mode, |(_, text)| *text);
    let options: Vec<_> = choices
        .iter()
        .map(|(k, text)| (*k, text.to_string()))
        .collect();
    crate::kit::select(
        ui,
        &format!("{label} blend mode"),
        shown,
        Some(&mode),
        &options,
        width,
    )
}

fn paint_row(
    ui: &mut Ui,
    tab: &mut Tab,
    ids: &[Guid],
    slot: PaintSlot,
    index: usize,
    paint: &Val,
    count: usize,
) {
    let kind = paint.text("type").unwrap_or("SOLID");
    let visible = paint.flag("visible") != Some(false);
    let opacity = paint.num("opacity").map_or(1.0, f64::from);
    let gradient = design_gradient::read(paint);
    let switchable = matches!(kind, "SOLID" | "IMAGE" | "PATTERN") || gradient.is_some();
    let pending_id = ui.id().with(("pattern_source", slot_name(slot), index));
    let pending = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(pending_id).unwrap_or(false));
    // The first row keeps the plain label so screen readers and tests find "Fill colour hex".
    let label = if index + 1 == count {
        slot_name(slot).to_string()
    } else {
        format!("{} {}", slot_name(slot), count - index)
    };
    let update = |tab: &mut Tab, patch: PaintPatch, key: Option<&str>| {
        each(
            tab,
            ids,
            &format!("Edit {}", slot_name(slot).to_lowercase()),
            key,
            |id, _| {
                Some(EditOp::UpdatePaint {
                    target: id,
                    slot,
                    index,
                    patch: patch.clone(),
                })
            },
        );
    };
    ui.vertical(|ui| {
        // The type, the opacity of a non-solid paint, and the visibility and removal buttons.
        ui.horizontal(|ui| {
            let gap = ui.spacing().item_spacing.x;
            let opacity_w = if kind == "SOLID" { 0.0 } else { 52.0 + gap };
            let width = beside_buttons(ui, 2) - opacity_w;
            let shown = design_gradient::TYPES
                .iter()
                .find(|(k, _)| *k == kind)
                .map_or(kind, |(_, l)| *l)
                .trim_end_matches(" gradient")
                .trim_end_matches('…')
                .to_string();
            ui.allocate_ui(vec2(width.max(60.0), crate::kit::FIELD_H), |ui| {
                if switchable {
                    let options: Vec<(String, String)> = design_gradient::TYPES
                        .iter()
                        .map(|(k, l)| (k.to_string(), l.to_string()))
                        .collect();
                    let current = kind.to_string();
                    if let Some(to) = crate::kit::select(
                        ui,
                        &format!("{label} type"),
                        &shown,
                        Some(&current),
                        &options,
                        None,
                    ) {
                        ui.ctx()
                            .data_mut(|d| d.insert_temp(pending_id, to == "PATTERN"));
                        if to == "IMAGE" {
                            super::image_pick::choose(tab, ids, slot, index);
                        } else if to != "PATTERN" {
                            tab.gradient = None;
                            design_gradient::switch_type(tab, ids, slot, index, paint, &to);
                        }
                    }
                } else {
                    let what = match kind {
                        "CUSTOM" => "Shader",
                        "VIDEO" => "Video",
                        _ => "Paint",
                    };
                    ui.label(what);
                }
            });
            if kind != "SOLID" {
                ui.allocate_ui(vec2(52.0, crate::kit::FIELD_H), |ui| {
                    if let Some(v) = num_field(
                        ui,
                        "%",
                        &format!("{label} opacity"),
                        Some((opacity * 100.0).round()),
                        1.0,
                        34.0,
                    ) {
                        update(
                            tab,
                            PaintPatch {
                                opacity: Some((v / 100.0).clamp(0.0, 1.0)),
                                ..Default::default()
                            },
                            Some(&format!("design:{label}:opacity")),
                        );
                    }
                });
            }
            let eye = if visible { Icon::Eye } else { Icon::EyeOff };
            if crate::kit::icon_toggle_small(ui, eye, &format!("{label} visible"), visible)
                .clicked()
            {
                update(
                    tab,
                    PaintPatch {
                        visible: Some(!visible),
                        ..Default::default()
                    },
                    None,
                );
            }
            if crate::kit::icon_action_small(
                ui,
                Icon::Minus,
                &format!("Remove {}", label.to_lowercase()),
            )
            .clicked()
            {
                tab.gradient = None;
                each(
                    tab,
                    ids,
                    &format!("Remove {}", slot_name(slot).to_lowercase()),
                    None,
                    |id, _| {
                        Some(EditOp::RemovePaint {
                            target: id,
                            slot,
                            index,
                        })
                    },
                );
            }
        });
        ui.horizontal(|ui| {
            let width = beside_buttons(ui, if count > 1 { 2 } else { 0 });
            if let Some(mode) = item_blend(ui, &label, paint, Some(width)) {
                update(
                    tab,
                    PaintPatch {
                        blend_mode: Some(mode.into()),
                        ..Default::default()
                    },
                    None,
                );
            }
            if count > 1 {
                let to = ui
                    .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        reorder_buttons(ui, &label, count - 1 - index, count)
                    })
                    .inner;
                if let Some(row) = to {
                    let to = count - 1 - row;
                    // Canvas handles refer to paint indices, which now identify different paints.
                    tab.gradient = None;
                    tab.image_crop = None;
                    tab.image_edit = None;
                    each(
                        tab,
                        ids,
                        &format!("Move {}", slot_name(slot).to_lowercase()),
                        None,
                        |target, _| {
                            Some(EditOp::MovePaint {
                                target,
                                slot,
                                from: index,
                                to,
                            })
                        },
                    );
                }
            }
        });
        // The colour (solid) or the stops and handles (gradient).
        if kind == "SOLID" && !pending {
            let rgba = rgba_of(paint.get("color"), opacity);
            let revision = tab.doc.revision;
            let change = match ids {
                [target] => beside_control(
                    ui,
                    |ui| paint_bind_menu(ui, tab, *target, slot, index, &label, paint),
                    |ui| colour_row(ui, &label, rgba, revision),
                ),
                _ => colour_row(ui, &label, rgba, revision),
            };
            match change {
                Some(ColourChange::Hex(hex)) => update(
                    tab,
                    PaintPatch {
                        hex: Some(hex),
                        ..Default::default()
                    },
                    Some(&format!("design:{label}:hex")),
                ),
                Some(ColourChange::Opacity(o)) => update(
                    tab,
                    PaintPatch {
                        opacity: Some(o),
                        ..Default::default()
                    },
                    Some(&format!("design:{label}:opacity")),
                ),
                None => {}
            }
        } else if kind == "CUSTOM" && slot == PaintSlot::Fill {
            if let [target] = ids
                && let Some(node) = tab.doc.node(*target)
            {
                let details = tab.inspect.get(&tab.doc, node);
                for (i, (_, color)) in details
                    .shader_colors
                    .iter()
                    .filter(|(p, _)| *p == index)
                    .enumerate()
                {
                    ui.label(&color.label);
                    let name = format!("{label} shader color {}", i + 1);
                    if let Some(change) = colour_row(
                        ui,
                        &name,
                        color.rgba.map(|v| (v * 255.).round() as u8),
                        tab.doc.revision,
                    ) {
                        let (hex, opacity, field) = match change {
                            ColourChange::Hex(hex) => (Some(hex), None, "rgb"),
                            ColourChange::Opacity(a) => (None, Some(a), "opacity"),
                        };
                        let op = EditOp::SetShaderFillColor {
                            target: *target,
                            index,
                            prop: color.prop,
                            hex,
                            opacity,
                        };
                        let key = format!("design:shader:{index}:{}:{field}", color.prop);
                        let _ = apply_tab_ops_ui(tab, &[op], Some("Edit shader color"), Some(&key));
                    }
                }
                for (i, (_, number)) in details
                    .shader_numbers
                    .iter()
                    .filter(|(p, _)| *p == index)
                    .enumerate()
                {
                    ui.label(&number.label);
                    let (min, max) = (f64::from(number.min), f64::from(number.max));
                    if let Some(value) = num_field(
                        ui,
                        "#",
                        &format!("{label} shader number {}", i + 1),
                        Some(f64::from(number.value)),
                        (max - min) / 200.0,
                        34.0,
                    ) {
                        let op = EditOp::SetShaderFillNumber {
                            target: *target,
                            index,
                            prop: number.prop,
                            // A slider stops at its ends; the operation itself rejects.
                            value: value.clamp(min, max),
                        };
                        let key = format!("design:shader:{index}:{}:number", number.prop);
                        let _ =
                            apply_tab_ops_ui(tab, &[op], Some("Edit shader number"), Some(&key));
                    }
                }
                for (i, (_, point)) in details
                    .shader_circle_points
                    .iter()
                    .filter(|(p, _)| *p == index)
                    .enumerate()
                {
                    ui.label(&point.label);
                    let current = [point.center[0], point.center[1], point.radius, point.angle];
                    for (at, (axis, step)) in
                        [("x", 0.5), ("y", 0.5), ("radius", 0.5), ("angle", 1.0)]
                            .into_iter()
                            .enumerate()
                    {
                        let name = format!("{label} shader point {} {axis}", i + 1);
                        let Some(value) = num_field(
                            ui,
                            &axis[..1].to_uppercase(),
                            &name,
                            Some(f64::from(current[at])),
                            step,
                            34.0,
                        ) else {
                            continue;
                        };
                        let mut next = current.map(f64::from);
                        next[at] = value;
                        if at == 2 {
                            // A radius stops at its bounds, as the control it stands for does.
                            let lo = point.min_radius.map_or(f64::MIN, f64::from);
                            let hi = point.max_radius.map_or(f64::MAX, f64::from);
                            next[2] = value.clamp(lo, hi);
                        }
                        let op = EditOp::SetShaderFillCirclePoint {
                            target: *target,
                            index,
                            prop: point.prop,
                            center_x: next[0],
                            center_y: next[1],
                            radius: next[2],
                            angle: next[3],
                        };
                        let key = format!("design:shader:{index}:{}:point:{axis}", point.prop);
                        let _ = apply_tab_ops_ui(tab, &[op], Some("Edit shader point"), Some(&key));
                    }
                }
                for (i, (_, select)) in details
                    .shader_selects
                    .iter()
                    .filter(|(p, _)| *p == index)
                    .enumerate()
                {
                    ui.label(&select.label);
                    let options: Vec<(usize, String)> = select
                        .options
                        .iter()
                        .enumerate()
                        .map(|(at, o)| (at, o.label.clone()))
                        .collect();
                    let current = select.options.iter().position(|o| o.value == select.value);
                    let shown = current.map_or("", |at| options[at].1.as_str());
                    if let Some(at) = crate::kit::select(
                        ui,
                        &format!("{label} shader select {}", i + 1),
                        shown,
                        current.as_ref(),
                        &options,
                        None,
                    ) {
                        let op = EditOp::SetShaderFillSelect {
                            target: *target,
                            index,
                            prop: select.prop,
                            value: f64::from(select.options[at].value),
                        };
                        let _ = apply_tab_ops_ui(tab, &[op], Some("Edit shader select"), None);
                    }
                }
                for (i, (_, value)) in details
                    .shader_booleans
                    .iter()
                    .filter(|(paint_index, _)| *paint_index == index)
                    .enumerate()
                {
                    ui.label(&value.label);
                    let name = format!("{label} shader boolean default {} {}", i + 1, value.label);
                    if crate::editor::widgets::toggle(
                        ui,
                        if value.value { "On" } else { "Off" },
                        &name,
                        value.value,
                    )
                    .clicked()
                    {
                        let op = EditOp::SetShaderBoolDefault {
                            component: value.component,
                            prop: value.prop,
                            value: !value.value,
                        };
                        let _ =
                            apply_tab_ops_ui(tab, &[op], Some("Edit shader boolean default"), None);
                    }
                }
            }
        } else if let Some(g) = &gradient
            && !pending
        {
            if let [id] = ids
                && tab
                    .doc
                    .node(*id)
                    .is_some_and(|n| n.data.flag("locked") != Some(true))
            {
                let paint = (*id, slot, index);
                let mut on = tab.gradient == Some(paint);
                if crate::kit::switch(
                    ui,
                    &format!("Edit {} on canvas", label.to_lowercase()),
                    &mut on,
                )
                .changed()
                {
                    tab.gradient = on.then_some(paint);
                    if on {
                        tab.image_crop = None;
                        tab.image_edit = None;
                    }
                }
            }
            let revision = tab.doc.revision;
            // Stop bindings need one layer, as the on-canvas gradient does.
            let single = match ids {
                [target] => Some(*target),
                _ => None,
            };
            let mut bind_stop = |ui: &mut Ui, stop: usize, name: &str, current: Option<Guid>| {
                if let Some(target) = single {
                    stop_bind_menu(ui, tab, (target, slot, index), stop, name, current);
                }
            };
            let stop_bind = single
                .is_some()
                .then_some(&mut bind_stop as design_gradient::StopBind<'_>);
            if let Some((patch, key)) = design_gradient::editor(ui, &label, g, revision, stop_bind)
            {
                update(tab, patch, Some(&key));
            }
        } else if kind == "PATTERN" || pending {
            if let Some((source, patch, key)) =
                super::design_pattern::editor(ui, tab, ids, &label, paint, kind == "PATTERN")
            {
                if kind == "PATTERN" {
                    update(tab, patch, Some(&key));
                } else if let Some(source) = source {
                    let ops: Vec<_> = ids
                        .iter()
                        .flat_map(|&target| {
                            [
                                EditOp::RemovePaint {
                                    target,
                                    slot,
                                    index,
                                },
                                EditOp::AddPaint {
                                    target,
                                    slot,
                                    index: Some(index),
                                    paint: PaintSpec::Pattern {
                                        source,
                                        scale: 1.,
                                        spacing: None,
                                        tile_type: None,
                                        alignment: None,
                                        opacity: Some(opacity),
                                        visible: Some(visible),
                                        blend_mode: paint.text("blendMode").map(str::to_owned),
                                    },
                                },
                            ]
                        })
                        .collect();
                    if apply_tab_ops_ui(tab, &ops, Some("Change paint type"), None).is_some() {
                        ui.ctx().data_mut(|d| d.insert_temp(pending_id, false));
                    }
                }
            }
        } else if kind == "IMAGE" {
            if let Some((patch, key)) =
                design_gradient::image_editor(ui, tab, ids, slot, index, &label, paint)
            {
                update(tab, patch, Some(&key));
            }
            let name = if label == "Fill" {
                "Replace image…".to_owned()
            } else {
                format!("Replace {} image…", label.to_lowercase())
            };
            if super::widgets::button(ui, "Replace image…", &name).clicked() {
                super::image_pick::choose(tab, ids, slot, index);
            }
        }
    });
}

/// A stroke's edit, every field optional: only the set ones change.
#[derive(Default)]
struct StrokeEdit {
    weight: Option<f64>,
    align: Option<String>,
    cap: Option<String>,
    join: Option<String>,
    dashes: Option<Vec<f64>>,
    sides: Option<[f64; 4]>,
}

fn stroke_op(target: Guid, edit: StrokeEdit) -> EditOp {
    EditOp::SetStrokeStyle {
        target,
        weight: edit.weight,
        align: edit.align,
        cap: edit.cap,
        join: edit.join,
        miter_limit: None,
        dashes: edit.dashes,
        sides: edit.sides,
    }
}

/// The stroke's weight, position, caps, joins, dashes and (when switched on) its weight per side.
fn stroke_style(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let weight = shared(&nums(tab, ids, |d| d.num("strokeWeight").map(f64::from)));
    let aligns: Vec<String> = ids
        .iter()
        .filter_map(|id| tab.doc.node(*id))
        .map(|n| n.data.text("strokeAlign").unwrap_or("CENTER").to_string())
        .collect();
    let align = aligns
        .first()
        .filter(|a| aligns.iter().all(|x| x == *a))
        .cloned();
    let data = ids
        .first()
        .and_then(|id| tab.doc.node(*id))
        .map(|n| n.data.clone());
    let text = |key: &str, default: &str| -> String {
        data.as_ref()
            .and_then(|d| d.text(key))
            .unwrap_or(default)
            .to_owned()
    };
    let cap = text("strokeCap", "NONE");
    let join = text("strokeJoin", "MITER");
    let dashes: Vec<f64> = data
        .as_ref()
        .and_then(|d| d.get("dashPattern"))
        .map(|v| {
            v.items()
                .iter()
                .filter_map(|x| x.as_f32().map(f64::from))
                .collect()
        })
        .unwrap_or_default();
    let independent = data
        .as_ref()
        .and_then(|d| d.flag("borderStrokeWeightsIndependent"))
        == Some(true);
    let side = |key: &str| {
        data.as_ref()
            .and_then(|d| d.num(key))
            .map_or(0.0, f64::from)
    };
    let sides = [
        side("borderTopWeight"),
        side("borderRightWeight"),
        side("borderBottomWeight"),
        side("borderLeftWeight"),
    ];

    let shown = match align.as_deref() {
        Some("INSIDE") => "Inside",
        Some("OUTSIDE") => "Outside",
        Some(_) => "Center",
        None => "Mixed",
    };
    let positions: Vec<(String, String)> = [
        ("INSIDE", "Inside"),
        ("CENTER", "Center"),
        ("OUTSIDE", "Outside"),
    ]
    .iter()
    .map(|(k, l)| (k.to_string(), l.to_string()))
    .collect();
    ui.columns(2, |cols| {
        if let Some(k) = crate::kit::select(
            &mut cols[0],
            "Stroke position",
            shown,
            align.as_ref(),
            &positions,
            None,
        ) {
            each(tab, ids, "Stroke position", None, |id, _| {
                Some(stroke_op(
                    id,
                    StrokeEdit {
                        align: Some(k.clone()),
                        ..Default::default()
                    },
                ))
            });
        }
        if let Some(v) = num_field_badge(
            &mut cols[1],
            Badge::Icon(Icon::StrokeBox),
            "Stroke weight",
            weight,
            0.5,
            40.0,
            "Mixed",
        ) {
            each(
                tab,
                ids,
                "Stroke weight",
                Some("design:stroke-weight"),
                |id, _| {
                    Some(stroke_op(
                        id,
                        StrokeEdit {
                            weight: Some(v.max(0.0)),
                            ..Default::default()
                        },
                    ))
                },
            );
        }
    });

    let caps: Vec<(String, String)> = [
        ("NONE", "None"),
        ("ROUND", "Round"),
        ("SQUARE", "Square"),
        ("ARROW_LINES", "Arrow lines"),
        ("ARROW_EQUILATERAL", "Arrow equilateral"),
        ("TRIANGLE_FILLED", "Triangle filled"),
        ("CIRCLE_FILLED", "Circle filled"),
        ("DIAMOND_FILLED", "Diamond filled"),
    ]
    .iter()
    .map(|(k, l)| (k.to_string(), l.to_string()))
    .collect();
    // Line-end markers draw only at open ends, so only lines and open vectors offer them.
    let line_ends = ids.iter().all(|id| {
        tab.doc
            .node(*id)
            .is_some_and(|n| figstudio_render::is_open_path(&n.kind, &n.data, &tab.doc.blobs))
    });
    let offered: Vec<(String, String)> = caps
        .iter()
        .filter(|(k, _)| line_ends || matches!(k.as_str(), "NONE" | "ROUND" | "SQUARE"))
        .cloned()
        .collect();
    let joins: Vec<(String, String)> = [("MITER", "Miter"), ("BEVEL", "Bevel"), ("ROUND", "Round")]
        .iter()
        .map(|(k, l)| (k.to_string(), l.to_string()))
        .collect();
    let cap_shown = format!(
        "Caps: {}",
        caps.iter()
            .find(|(k, _)| *k == cap)
            .map_or("None", |(_, l)| l.as_str())
    );
    let join_shown = format!(
        "Joins: {}",
        joins
            .iter()
            .find(|(k, _)| *k == join)
            .map_or("Miter", |(_, l)| l.as_str())
    );
    ui.columns(2, |cols| {
        if let Some(v) = crate::kit::select(
            &mut cols[0],
            "Stroke caps",
            &cap_shown,
            Some(&cap),
            &offered,
            None,
        ) {
            each(tab, ids, "Stroke caps", None, |id, _| {
                Some(stroke_op(
                    id,
                    StrokeEdit {
                        cap: Some(v.clone()),
                        ..Default::default()
                    },
                ))
            });
        }
        if let Some(v) = crate::kit::select(
            &mut cols[1],
            "Stroke joins",
            &join_shown,
            Some(&join),
            &joins,
            None,
        ) {
            each(tab, ids, "Stroke joins", None, |id, _| {
                Some(stroke_op(
                    id,
                    StrokeEdit {
                        join: Some(v.clone()),
                        ..Default::default()
                    },
                ))
            });
        }
    });

    // Dashes: lengths of dash and gap, comma separated. Empty is a solid line.
    let shown_dashes = dashes
        .iter()
        .map(|d| super::widgets::fmt(*d))
        .collect::<Vec<_>>()
        .join(", ");
    let width = ui.available_width();
    if let Some(typed) = super::widgets::text_field_allow_empty(
        ui,
        "Dash pattern",
        &shown_dashes,
        width,
        "Dashes: dash, gap (e.g. 4, 2)",
    ) {
        let list: Vec<f64> = typed
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .collect();
        each(tab, ids, "Dash pattern", None, |id, _| {
            Some(stroke_op(
                id,
                StrokeEdit {
                    dashes: Some(list.clone()),
                    ..Default::default()
                },
            ))
        });
    }

    // Each side's own weight, when switched on; switching off returns to one weight.
    let mut on = independent;
    if crate::kit::switch(ui, "Independent sides", &mut on).changed() {
        if on {
            let w = weight.unwrap_or(0.0);
            each(tab, ids, "Independent sides", None, |id, _| {
                Some(stroke_op(
                    id,
                    StrokeEdit {
                        sides: Some([w; 4]),
                        ..Default::default()
                    },
                ))
            });
        } else {
            let w = weight.unwrap_or(0.0);
            each(tab, ids, "Independent sides", None, |id, _| {
                Some(stroke_op(
                    id,
                    StrokeEdit {
                        weight: Some(w),
                        ..Default::default()
                    },
                ))
            });
        }
    }
    if on {
        let names = [
            "Stroke top weight",
            "Stroke right weight",
            "Stroke bottom weight",
            "Stroke left weight",
        ];
        let labels = ["T", "R", "B", "L"];
        let mut next = sides;
        let mut edited = false;
        for pair in [[0usize, 1], [2, 3]] {
            ui.columns(2, |cols| {
                for (col, i) in cols.iter_mut().zip(pair) {
                    if let Some(v) = num_field(col, labels[i], names[i], Some(sides[i]), 0.5, 40.0)
                    {
                        next[i] = v.max(0.0);
                        edited = true;
                    }
                }
            });
        }
        if edited {
            each(
                tab,
                ids,
                "Stroke weight per side",
                Some("design:stroke-sides"),
                |id, _| {
                    Some(stroke_op(
                        id,
                        StrokeEdit {
                            sides: Some(next),
                            ..Default::default()
                        },
                    ))
                },
            );
        }
    }
    let open_paths = ids.iter().all(|id| {
        tab.doc.node(*id).is_some_and(|node| {
            figstudio_render::is_open_path(&node.kind, &node.data, &tab.doc.blobs)
        })
    });
    if open_paths {
        let mut options = vec![(None, "None".to_owned())];
        options.extend(
            tab.doc
                .nodes
                .iter()
                .filter(|n| n.kind == "BRUSH")
                .map(|n| (Some(n.id), n.name.clone())),
        );
        if options.len() == 1 {
            return;
        }
        let binding = |id: &Guid| {
            tab.doc
                .node(*id)
                .and_then(|n| n.data.get("strokeBrushGuid"))
                .and_then(Val::as_guid)
        };
        let current = ids
            .first()
            .map(binding)
            .filter(|v| ids.iter().all(|id| binding(id) == *v));
        let shown = current
            .and_then(|value| options.iter().find(|(id, _)| *id == value))
            .map_or("Mixed", |(_, label)| label.as_str());
        if let Some(brush_guid) =
            crate::kit::select(ui, "Stroke brush", shown, current.as_ref(), &options, None)
        {
            each(tab, ids, "Stroke brush", None, |target, _| {
                Some(EditOp::SetStrokeBrush { target, brush_guid })
            });
        }
    }
}

/// The effects the Effects card can add, as `(key, label)`.
const EFFECT_TYPES: [(&str, &str); 6] = [
    ("drop_shadow", "Drop shadow"),
    ("inner_shadow", "Inner shadow"),
    ("layer_blur", "Layer blur"),
    ("background_blur", "Background blur"),
    ("noise", "Noise"),
    ("texture", "Texture"),
];

/// A new effect of the kind `key` with the engine's defaults (blurs start at 4).
fn new_effect(key: &str) -> EffectSpec {
    match key {
        "inner_shadow" => EffectSpec::InnerShadow {
            hex: None,
            offset: None,
            radius: None,
            spread: None,
            visible: None,
            blend_mode: None,
        },
        "layer_blur" => EffectSpec::LayerBlur {
            radius: 4.0,
            visible: None,
        },
        "background_blur" => EffectSpec::BackgroundBlur {
            radius: 4.0,
            visible: None,
        },
        "noise" => EffectSpec::Noise {
            hex: None,
            secondary_hex: None,
            noise_type: None,
            size: None,
            density: None,
            seed: None,
            visible: None,
            blend_mode: None,
        },
        "texture" => EffectSpec::Texture {
            hex: None,
            size: None,
            radius: None,
            seed: None,
            visible: None,
            blend_mode: None,
        },
        _ => EffectSpec::DropShadow {
            hex: None,
            offset: None,
            radius: None,
            spread: None,
            show_behind: None,
            visible: None,
            blend_mode: None,
        },
    }
}

fn effects(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let lists: Vec<Vec<Val>> = ids
        .iter()
        .filter_map(|id| tab.doc.node(*id))
        .map(|n| {
            n.data
                .get("effects")
                .map(|v| v.items().iter().map(|p| p.clone().into_owned()).collect())
                .unwrap_or_default()
        })
        .collect();
    let empty = lists.iter().all(Vec::is_empty);
    let style = StyleCard::new(tab, ids, Slot::Effect);
    let add_button = (!style.locked()).then_some("Add effect");
    let mut control = |ui: &mut Ui, at: Rect| style.control(ui, at);
    let picked = crate::kit::card_menu(
        ui,
        "Effects",
        add_button,
        !empty || style.locked(),
        &EFFECT_TYPES.map(|(_, l)| l),
        &mut control,
        |ui| {
            style.body(ui, |ui| {
                if !same_lists(&lists) {
                    ui.label(egui::RichText::new("Mixed").color(crate::theme::of(ui).text_faint));
                    return;
                }
                for (index, effect) in lists[0].iter().enumerate() {
                    effect_row(ui, tab, ids, index, lists[0].len(), effect);
                }
            });
        },
    );
    if let Some(action) = style.take() {
        design_styles::apply(tab, Slot::Effect, ids, action);
    }
    if let Some(i) = picked {
        let effect = new_effect(EFFECT_TYPES[i].0);
        each(tab, ids, "Add effect", None, |id, _| {
            Some(EditOp::AddEffect {
                target: id,
                effect: effect.clone(),
                index: None,
            })
        });
    }
}

/// The size rows of a noise or texture effect, and a noise's density.
fn speckle_fields(
    ui: &mut Ui,
    tab: &mut Tab,
    ids: &[Guid],
    index: usize,
    effect: &Val,
    label: &str,
) {
    let update = |tab: &mut Tab, patch: EffectPatch, key: &str| {
        each(tab, ids, "Edit effect", Some(key), |id, _| {
            Some(EditOp::UpdateEffect {
                target: id,
                index,
                patch: patch.clone(),
            })
        });
    };
    let size = |axis: &str| {
        effect
            .path(&["noiseSize", axis])
            .and_then(Val::as_f32)
            .map(f64::from)
    };
    let (sx, sy) = (size("x"), size("y"));
    ui.columns(2, |cols| {
        let nx = num_field(&mut cols[0], "X", &format!("{label} size x"), sx, 0.5, 34.0);
        let ny = num_field(&mut cols[1], "Y", &format!("{label} size y"), sy, 0.5, 34.0);
        if nx.is_some() || ny.is_some() {
            update(
                tab,
                EffectPatch {
                    size: Some([nx.or(sx).unwrap_or(1.0), ny.or(sy).unwrap_or(1.0)]),
                    ..Default::default()
                },
                &format!("design:{label}:size"),
            );
        }
    });
    if effect.text("type") == Some("NOISE") {
        let density = effect.num("density").map(f64::from);
        if let Some(v) = num_field(ui, "D", &format!("{label} density"), density, 0.01, 34.0) {
            update(
                tab,
                EffectPatch {
                    density: Some(v),
                    ..Default::default()
                },
                &format!("design:{label}:density"),
            );
        }
    }
}

fn effect_row(ui: &mut Ui, tab: &mut Tab, ids: &[Guid], index: usize, count: usize, effect: &Val) {
    let kind = effect.text("type").unwrap_or("DROP_SHADOW");
    let visible = effect.flag("visible") != Some(false);
    let name = match kind {
        "DROP_SHADOW" => "Drop shadow",
        "INNER_SHADOW" => "Inner shadow",
        "FOREGROUND_BLUR" => "Layer blur",
        "BACKGROUND_BLUR" => "Background blur",
        "NOISE" => "Noise",
        "GRAIN" => "Texture",
        _ => "Effect",
    };
    let label = format!("{name} {}", index + 1);
    let update = |tab: &mut Tab, patch: EffectPatch, key: Option<&str>| {
        each(tab, ids, "Edit effect", key, |id, _| {
            Some(EditOp::UpdateEffect {
                target: id,
                index,
                patch: patch.clone(),
            })
        });
    };
    let faint = crate::theme::of(ui).text_dim;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(name).color(faint));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if crate::kit::icon_action_small(
                ui,
                Icon::Minus,
                &format!("Remove {}", label.to_lowercase()),
            )
            .clicked()
            {
                each(tab, ids, "Remove effect", None, |id, _| {
                    Some(EditOp::RemoveEffect { target: id, index })
                });
            }
            if let Some(to) = reorder_buttons(ui, &label, index, count) {
                each(tab, ids, "Move effect", None, |id, _| {
                    Some(EditOp::MoveEffect {
                        target: id,
                        from: index,
                        to,
                    })
                });
            }
            let eye = if visible { Icon::Eye } else { Icon::EyeOff };
            if crate::kit::icon_toggle_small(ui, eye, &format!("{label} visible"), visible)
                .clicked()
            {
                update(
                    tab,
                    EffectPatch {
                        visible: Some(!visible),
                        ..Default::default()
                    },
                    None,
                );
            }
        });
    });
    let ox = effect
        .path(&["offset", "x"])
        .and_then(Val::as_f32)
        .map(f64::from);
    let oy = effect
        .path(&["offset", "y"])
        .and_then(Val::as_f32)
        .map(f64::from);
    let shadow = kind.ends_with("_SHADOW");
    let speckle = matches!(kind, "NOISE" | "GRAIN");
    if shadow {
        ui.columns(2, |cols| {
            let nx = num_field(&mut cols[0], "X", &format!("{label} x"), ox, 0.5, 34.0);
            let ny = num_field(&mut cols[1], "Y", &format!("{label} y"), oy, 0.5, 34.0);
            if nx.is_some() || ny.is_some() {
                update(
                    tab,
                    EffectPatch {
                        offset: Some([nx.or(ox).unwrap_or(0.0), ny.or(oy).unwrap_or(0.0)]),
                        ..Default::default()
                    },
                    Some(&format!("design:{label}:offset")),
                );
            }
        });
    }
    if speckle {
        speckle_fields(ui, tab, ids, index, effect, &label);
    } else {
        ui.columns(2, |cols| {
            if let Some(v) = num_field_badge(
                &mut cols[0],
                Badge::Icon(Icon::Blur),
                &format!("{label} blur"),
                effect.num("radius").map(f64::from),
                0.5,
                34.0,
                "Mixed",
            ) {
                update(
                    tab,
                    EffectPatch {
                        radius: Some(v.max(0.0)),
                        ..Default::default()
                    },
                    Some(&format!("design:{label}:radius")),
                );
            }
            if shadow
                && let Some(v) = num_field(
                    &mut cols[1],
                    "S",
                    &format!("{label} spread"),
                    effect.num("spread").map(f64::from),
                    0.5,
                    34.0,
                )
            {
                update(
                    tab,
                    EffectPatch {
                        spread: Some(v),
                        ..Default::default()
                    },
                    Some(&format!("design:{label}:spread")),
                );
            }
        });
    }
    if shadow || speckle {
        if let Some(next) = item_blend(ui, &label, effect, None) {
            update(
                tab,
                EffectPatch {
                    blend_mode: Some(next.into()),
                    ..Default::default()
                },
                None,
            );
        }
        let alpha = effect
            .path(&["color", "a"])
            .and_then(Val::as_f32)
            .map_or(1.0, f64::from);
        let rgba = rgba_of(effect.get("color"), alpha);
        match colour_row(ui, &label, rgba, tab.doc.revision) {
            Some(ColourChange::Hex(hex)) => {
                let a = (alpha * 255.0).round() as u8;
                update(
                    tab,
                    EffectPatch {
                        hex: Some(format!("{hex}{a:02X}")),
                        ..Default::default()
                    },
                    Some(&format!("design:{label}:hex")),
                );
            }
            Some(ColourChange::Opacity(o)) => {
                let rgb = super::widgets::hex_of(rgba_of(effect.get("color"), 1.0));
                update(
                    tab,
                    EffectPatch {
                        hex: Some(format!("{rgb}{:02X}", (o * 255.0).round() as u8)),
                        ..Default::default()
                    },
                    Some(&format!("design:{label}:hex")),
                );
            }
            None => {}
        }
    }
}
