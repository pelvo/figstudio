//! The Design panel's layer-type sections: name, auto layout (and how a child sits in one),
//! constraints, text, instance and export. Like `design.rs`, every control builds `EditOp`s
//! for each selected layer as one undo step.

use std::collections::BTreeMap;
use std::f64::consts::TAU;

use egui::{Rect, Ui, vec2};
use figstudio_fig::edit::autolayout::{GridTrackSizing, grid_cell_tracks, grid_tracks};
use figstudio_fig::edit::text_runs::{font_axis_value, opentype_feature_state};
use figstudio_fig::edit::{BindField, EditOp, ExportSpec, TextLength, TypographyExtra};
use figstudio_fig::{Guid, Val};

use crate::panels::design_section;
use crate::tab::Tab;

use super::apply_tab_ops_ui;
use super::design::bind_beside;
use super::design_styles::{self, Slot, StyleCard};
use super::widgets::{
    Badge, num_field, num_field_badge, num_field_or, shared, text_field_with, toggle,
};
use crate::icons::Icon;

/// The value every target has for `f`, or `None` when they differ.
fn same<T: PartialEq + Clone>(tab: &Tab, ids: &[Guid], f: impl Fn(&Val) -> T) -> Option<T> {
    let vals: Vec<T> = ids
        .iter()
        .filter_map(|id| tab.doc.node(*id).map(|n| f(&n.data)))
        .collect();
    let first = vals.first()?.clone();
    vals.iter().all(|v| *v == first).then_some(first)
}

fn nums(tab: &Tab, ids: &[Guid], f: impl Fn(&Val) -> f64) -> Option<f64> {
    shared(
        &ids.iter()
            .filter_map(|id| tab.doc.node(*id).map(|n| f(&n.data)))
            .collect::<Vec<_>>(),
    )
}

fn kinds_all(tab: &Tab, ids: &[Guid], kinds: &[&str]) -> bool {
    ids.iter().all(|id| {
        tab.doc
            .node(*id)
            .is_some_and(|n| kinds.contains(&n.kind.as_str()))
    })
}

/// One op per target as one undo step (`key` coalesces scrubbing).
fn each(tab: &mut Tab, ids: &[Guid], label: &str, key: Option<&str>, op: impl Fn(Guid) -> EditOp) {
    let ops: Vec<EditOp> = ids.iter().map(|&id| op(id)).collect();
    if !ops.is_empty() {
        let _ = apply_tab_ops_ui(tab, &ops, Some(label), key);
    }
}

/// A select of `(stored, label)` options; returns the stored value picked.
fn combo(
    ui: &mut Ui,
    name: &str,
    current: Option<&str>,
    options: &[(&'static str, &'static str)],
    width: f32,
) -> Option<&'static str> {
    let shown = current
        .and_then(|c| options.iter().find(|(k, _)| *k == c))
        .map_or("Mixed", |(_, l)| *l);
    let list: Vec<(&'static str, String)> = options
        .iter()
        .map(|(k, l)| (*k, (*l).to_string()))
        .collect();
    let chosen = current
        .and_then(|c| options.iter().find(|(k, _)| *k == c))
        .map(|(k, _)| k);
    let badge = axis_badge(name);
    crate::kit::select_badged(ui, name, badge, shown, chosen, &list, Some(width.max(64.0)))
}

/// The axis tag a select shows before its value.
fn axis_badge(name: &str) -> Option<&'static str> {
    match name {
        "Width sizing" => Some("W"),
        "Height sizing" => Some("H"),
        "Main axis alignment" => Some("\u{2195}"),
        "Cross axis alignment" | "Horizontal constraint" | "Horizontal cell alignment" => {
            Some("\u{2194}")
        }
        "Vertical constraint" | "Vertical cell alignment" => Some("\u{2195}"),
        _ => None,
    }
}

/// The sections that depend on what the selected layers are: auto layout, how they sit in
/// their parent, text, instance.
pub(super) fn kind_sections(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let no_group = ids.iter().all(|id| {
        tab.doc
            .node(*id)
            .is_some_and(|n| !figstudio_fig::edit::groups::is_group(n))
    });
    if no_group && kinds_all(tab, ids, &["FRAME", "SYMBOL", "INSTANCE"]) {
        auto_layout(ui, tab, ids);
    }
    child(ui, tab, ids);
    child_bounds(ui, tab, ids);
    if kinds_all(tab, ids, &["TEXT"]) {
        text(ui, tab, ids);
    }
    if kinds_all(tab, ids, &["STAR", "REGULAR_POLYGON"]) {
        shape_points(ui, tab, ids);
    }
    if kinds_all(tab, ids, &["ELLIPSE"]) {
        arc(ui, tab, ids);
    }
    if kinds_all(tab, ids, &["INSTANCE"]) {
        super::design_component::instance(ui, tab, ids);
    }
    let set = |tab: &Tab, id: Guid| {
        tab.doc
            .node(id)
            .is_some_and(figstudio_fig::edit::component_props::is_variant_set)
    };
    match ids {
        [id] if kinds_all(tab, ids, &["SYMBOL"]) || set(tab, *id) => {
            super::design_component::component(ui, tab, *id);
        }
        [_, _, ..] if kinds_all(tab, ids, &["SYMBOL"]) => {
            super::design_component::combine(ui, tab, ids);
        }
        _ => {}
    }
    if let [id] = ids {
        super::design_component::bindings(ui, tab, *id);
    }
}

pub(super) fn name(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let [id] = ids else { return };
    let id = *id;
    let current = tab.doc.node(id).map(|n| n.name.clone()).unwrap_or_default();
    // Scoped by tab and selection (`design_sections` pushes both), so drafts do not leak.
    // No inset: the name lines up with the caption under it.
    if let Some(name) = text_field_with(
        ui,
        "Layer name",
        &current,
        f32::INFINITY,
        egui::Margin::ZERO,
    ) {
        let _ = apply_tab_ops_ui(
            tab,
            &[EditOp::Rename { target: id, name }],
            Some("Rename layer"),
            None,
        );
    }
}

/// A raw patch to either shape input also rebuilds the stored outline.
fn shape_points(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let stars = kinds_all(tab, ids, &["STAR"]);
    let polygons = kinds_all(tab, ids, &["REGULAR_POLYGON"]);
    let title = if stars {
        "Star"
    } else if polygons {
        "Polygon"
    } else {
        "Shape"
    };
    let count = nums(tab, ids, |d| {
        d.get("count").and_then(Val::as_u32).map_or_else(
            || {
                if d.text("type") == Some("STAR") {
                    5.0
                } else {
                    3.0
                }
            },
            f64::from,
        )
    });
    let inner = nums(tab, ids, |d| {
        f64::from(d.num("starInnerScale").unwrap_or(0.381_966)) * 100.0
    });
    let mut patch: Option<(&str, serde_json::Value, &str)> = None;
    design_section(ui, title, |ui| {
        let count_name = if polygons { "Sides" } else { "Points" };
        ui.columns(2, |cols| {
            crate::a11y::hide(&cols[0].label(count_name));
            if stars {
                crate::a11y::hide(&cols[1].label("Inner radius"));
            }
            if let Some(v) = num_field(&mut cols[0], "#", count_name, count, 1.0, 40.0) {
                let v = v.round().clamp(3.0, 512.0) as u32;
                patch = Some(("count", serde_json::json!(v), count_name));
            }
            if stars
                && let Some(v) = num_field(
                    &mut cols[1],
                    "%",
                    "Inner radius",
                    inner.map(f64::round),
                    0.5,
                    40.0,
                )
            {
                let v = (v / 100.0).clamp(0.01, 1.0);
                patch = Some(("starInnerScale", serde_json::json!(v), "Inner radius"));
            }
        });
    });
    if let Some((field, value, label)) = patch {
        let mut set = serde_json::Map::new();
        set.insert(field.to_owned(), value);
        each(tab, ids, label, Some(&format!("design:{field}")), |id| {
            EditOp::PatchRaw {
                target: id,
                set: set.clone(),
                unset: Vec::new(),
            }
        });
    }
}

/// An ellipse's `arcData` in radians: start, end and inner radius (0..1), with the engine's
/// defaults for absent fields (a whole ellipse, no hole).
fn arc_of(d: &Val) -> (f64, f64, f64) {
    let arc = d.get("arcData");
    let num = |k: &str, default: f64| arc.and_then(|a| a.num(k)).map_or(default, f64::from);
    (
        num("startingAngle", 0.0),
        num("endingAngle", TAU),
        num("innerRadius", 0.0),
    )
}

/// The sweep as a percent of a full turn: the engine's sweep magnitude, capped at a full turn.
fn sweep_percent(start: f64, end: f64) -> f64 {
    ((end - start).abs() / TAU).min(1.0) * 100.0
}

#[derive(Clone, Copy)]
enum ArcField {
    Start,
    Sweep,
    Ratio,
}

/// The arc after one typed value. Start keeps the sweep, Sweep and Ratio clamp to 0..100.
fn arc_edit((start, end, inner): (f64, f64, f64), field: ArcField, value: f64) -> (f64, f64, f64) {
    match field {
        ArcField::Start => {
            let next = value.rem_euclid(360.0).to_radians();
            (next, next + (end - start), inner)
        }
        ArcField::Sweep => (start, start + value.clamp(0.0, 100.0) / 100.0 * TAU, inner),
        ArcField::Ratio => (start, end, value.clamp(0.0, 100.0) / 100.0),
    }
}

/// The Arc card for ellipses: start angle (degrees), sweep (percent of a turn), ratio (inner
/// radius percent). Each edit writes all of `arcData` as one undo step.
fn arc(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let start = nums(tab, ids, |d| arc_of(d).0.to_degrees().rem_euclid(360.0));
    let sweep = nums(tab, ids, |d| {
        let (s, e, _) = arc_of(d);
        sweep_percent(s, e)
    });
    let ratio = nums(tab, ids, |d| arc_of(d).2 * 100.0);
    let mut edit: Option<(ArcField, f64)> = None;
    design_section(ui, "Arc", |ui| {
        ui.columns(3, |cols| {
            if let Some(v) = num_field(&mut cols[0], "Start", "Arc start", start, 1.0, 40.0) {
                edit = Some((ArcField::Start, v));
            }
            if let Some(v) = num_field(&mut cols[1], "Sweep", "Arc sweep", sweep, 1.0, 40.0) {
                edit = Some((ArcField::Sweep, v));
            }
            if let Some(v) = num_field(&mut cols[2], "Ratio", "Arc ratio", ratio, 1.0, 40.0) {
                edit = Some((ArcField::Ratio, v));
            }
        });
    });
    if let Some((field, value)) = edit {
        let (label, key) = match field {
            ArcField::Start => ("Arc start", "design:arcStart"),
            ArcField::Sweep => ("Arc sweep", "design:arcSweep"),
            ArcField::Ratio => ("Arc ratio", "design:arcRatio"),
        };
        let ops: Vec<EditOp> = ids
            .iter()
            .filter_map(|&id| {
                let current = arc_of(&tab.doc.node(id)?.data);
                let (next_start, next_end, next_inner) = arc_edit(current, field, value);
                let mut set = serde_json::Map::new();
                set.insert(
                    "arcData".to_owned(),
                    serde_json::json!({
                        "startingAngle": next_start,
                        "endingAngle": next_end,
                        "innerRadius": next_inner,
                    }),
                );
                Some(EditOp::PatchRaw {
                    target: id,
                    set,
                    unset: Vec::new(),
                })
            })
            .collect();
        if !ops.is_empty() {
            let _ = apply_tab_ops_ui(tab, &ops, Some(label), Some(key));
        }
    }
}

fn stack_mode(d: &Val) -> String {
    d.text("stackMode").unwrap_or("NONE").to_string()
}

/// The auto-layout mode of a node's parent, if it has one.
fn parent_stack_mode(tab: &Tab, id: Guid) -> Option<String> {
    tab.doc
        .node(id)
        .and_then(|n| n.parent)
        .and_then(|p| tab.doc.node(p))
        .map(|p| stack_mode(&p.data))
}

/// One axis of a child's stored `minSize` or `maxSize`; `None` when unset. The unbounded max
/// stored as `f32::MAX` reads as unset.
fn bound_axis(d: &Val, field: &str, axis: &str) -> Option<f64> {
    d.path(&[field, "value", axis])
        .and_then(Val::as_f32)
        .map(f64::from)
        .filter(|v| *v < f64::from(f32::MAX))
}

/// Sets one axis of each child's min or max size and keeps its other axis as stored.
fn set_child_bound(
    tab: &mut Tab,
    ids: &[Guid],
    key: &str,
    (max, width): (bool, bool),
    value: Option<f64>,
) {
    let field = if max { "maxSize" } else { "minSize" };
    let ops: Vec<EditOp> = ids
        .iter()
        .filter_map(|&id| {
            let d = &tab.doc.node(id)?.data;
            let mut axes = [bound_axis(d, field, "x"), bound_axis(d, field, "y")];
            axes[if width { 0 } else { 1 }] = value;
            Some(EditOp::SetAutoLayoutChild {
                target: id,
                primary_fill: None,
                counter_stretch: None,
                positioning: None,
                min_size: (!max).then_some(axes),
                max_size: max.then_some(axes),
            })
        })
        .collect();
    if !ops.is_empty() {
        let _ = apply_tab_ops_ui(tab, &ops, Some("Child size bounds"), Some(key));
    }
}

/// Min and max size of children of an auto-layout parent, shown as Figma's "Add min/max" fields.
/// The Auto layout card body is drawn only for containers, so this sits in its own section.
fn child_bounds(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let in_stack = ids
        .iter()
        .all(|id| parent_stack_mode(tab, *id).is_some_and(|m| m != "NONE"));
    if in_stack {
        design_section(ui, "Min and max", |ui| child_bound_fields(ui, tab, ids));
    }
}

/// The min and max fields, and grid spans when the parent is a `GRID`.
fn child_bound_fields(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    // (badge, accessible name, key, (max, width))
    let bounds = [
        ("Min W", "Min width", "design:min-width", (false, true)),
        ("Max W", "Max width", "design:max-width", (true, true)),
        ("Min H", "Min height", "design:min-height", (false, false)),
        ("Max H", "Max height", "design:max-height", (true, false)),
    ];
    for row in bounds.chunks(2) {
        ui.columns(2, |cols| {
            for (col, &(badge, name, key, flags)) in cols.iter_mut().zip(row) {
                let (max, width) = flags;
                let field = if max { "maxSize" } else { "minSize" };
                let axis = if width { "x" } else { "y" };
                let v = same(tab, ids, |d| bound_axis(d, field, axis)).flatten();
                if let Some(nv) = num_field_or(col, badge, name, v, 1.0, 44.0, "None") {
                    set_child_bound(tab, ids, key, flags, Some(nv.max(0.0)));
                }
            }
        });
    }
    let in_grid = ids
        .iter()
        .all(|id| parent_stack_mode(tab, *id).as_deref() == Some("GRID"));
    if in_grid {
        if let [target] = ids
            && let Some((columns, rows)) = grid_cell_tracks(&tab.doc, *target)
        {
            ui.columns(2, |cols| {
                for (col, (badge, name, field, tracks, horizontal)) in cols.iter_mut().zip([
                    ("Column", "Grid column", "gridColumnAnchor", columns, true),
                    ("Row", "Grid row", "gridRowAnchor", rows, false),
                ]) {
                    let position = tab
                        .doc
                        .node(*target)
                        .and_then(|n| n.data.get(field))
                        .and_then(Val::as_guid)
                        .and_then(|id| tracks.iter().position(|t| *t == id))
                        .map(|i| (i + 1) as f64);
                    if let Some(n) = num_field(col, badge, name, position, 1.0, 44.0) {
                        let index = n.round().clamp(1., tracks.len() as f64) as u32;
                        let op = EditOp::SetAutoLayoutGridChild {
                            target: *target,
                            column: horizontal.then_some(index),
                            row: (!horizontal).then_some(index),
                            column_span: None,
                            row_span: None,
                            align_horizontal: None,
                            align_vertical: None,
                        };
                        let _ = apply_tab_ops_ui(tab, &[op], Some("Grid position"), None);
                    }
                }
            });
        }
        ui.columns(2, |cols| {
            for (col, (label, field, start, end, horizontal)) in cols.iter_mut().zip([
                (
                    "Horizontal cell alignment",
                    "gridChildHorizontalAlign",
                    "Left",
                    "Right",
                    true,
                ),
                (
                    "Vertical cell alignment",
                    "gridChildVerticalAlign",
                    "Top",
                    "Bottom",
                    false,
                ),
            ]) {
                let current = same(tab, ids, |d| d.text(field).unwrap_or("AUTO").to_owned());
                let choices = [
                    ("AUTO", "Auto"),
                    ("MIN", start),
                    ("CENTER", "Center"),
                    ("MAX", end),
                ];
                if let Some(value) = combo(
                    col,
                    label,
                    current.as_deref(),
                    &choices,
                    col.available_width(),
                ) {
                    each(tab, ids, "Grid alignment", None, |target| {
                        EditOp::SetAutoLayoutGridChild {
                            target,
                            column: None,
                            row: None,
                            column_span: None,
                            row_span: None,
                            align_horizontal: horizontal.then(|| value.to_owned()),
                            align_vertical: (!horizontal).then(|| value.to_owned()),
                        }
                    });
                }
            }
        });
        // (accessible name, field, is column span)
        let spans = [
            ("Column span", "gridColumnSpan", true),
            ("Row span", "gridRowSpan", false),
        ];
        ui.columns(2, |cols| {
            for (col, (name, field, column)) in cols.iter_mut().zip(spans) {
                let v = same(tab, ids, |d| {
                    d.get(field).and_then(Val::as_u32).unwrap_or(1)
                })
                .map(f64::from);
                if let Some(nv) = num_field_or(col, name, name, v, 1.0, 44.0, "1") {
                    let span = nv.round().max(1.0) as u32;
                    each(tab, ids, "Grid span", None, move |id| {
                        EditOp::SetAutoLayoutGridChild {
                            target: id,
                            column: None,
                            row: None,
                            column_span: column.then_some(span),
                            row_span: (!column).then_some(span),
                            align_horizontal: None,
                            align_vertical: None,
                        }
                    });
                }
            }
        });
    }
}

/// The sizing of each column and row of a `GRID` frame: Fixed (px), Fill (a weight) or Hug. A track
/// is set through its anchor, the first child placed in it. Each change is one undo step.
fn grid_track_rows(ui: &mut Ui, tab: &mut Tab, parent: Guid) {
    for (columns, label) in [(true, "Column"), (false, "Row")] {
        let Ok(tracks) = grid_tracks(&tab.doc, parent, columns) else {
            ui.weak("Grid track sizes are read-only for this layout.");
            return;
        };
        for (index, track) in tracks.iter().enumerate() {
            let Some(anchor) = track.anchor else {
                continue;
            };
            let name = format!("{label} {}", index + 1);
            let (kind, value) = match track.sizing {
                GridTrackSizing::Fixed(px) => ("FIXED", px),
                GridTrackSizing::Flex(weight) => ("FLEX", weight),
                GridTrackSizing::Hug => ("HUG", 0.0),
            };
            ui.horizontal(|ui| {
                ui.label(name.as_str());
                for (mode, text, default) in [
                    ("FIXED", "Fixed", 100.0),
                    ("FLEX", "Fill", 1.0),
                    ("HUG", "Hug", 0.0),
                ] {
                    if ui.selectable_label(kind == mode, text).clicked() {
                        let next = if kind == mode { value } else { default };
                        set_grid_track(tab, columns, anchor, mode, next, None);
                    }
                }
            });
            if kind != "HUG"
                && let Some(size) = num_field_or(
                    ui,
                    "Size",
                    &format!("{name} size"),
                    Some(value),
                    1.0,
                    44.0,
                    "0",
                )
            {
                let key = format!("design:grid-track:{name}");
                set_grid_track(
                    tab,
                    columns,
                    anchor,
                    kind,
                    size.max(0.0),
                    Some(key.as_str()),
                );
            }
        }
    }
}

fn set_grid_track(
    tab: &mut Tab,
    columns: bool,
    anchor: Guid,
    sizing: &str,
    value: f64,
    key: Option<&str>,
) {
    let op = EditOp::SetAutoLayoutGridTrack {
        target: anchor,
        axis: if columns { "COLUMN" } else { "ROW" }.into(),
        sizing: sizing.into(),
        value,
    };
    let _ = apply_tab_ops_ui(tab, &[op], Some("Grid track"), key);
}

fn sizing(d: &Val, field: &str) -> &'static str {
    match d.text(field) {
        Some("RESIZE_TO_FIT" | "RESIZE_TO_FIT_WITH_IMPLICIT_SIZE") => "HUG",
        _ => "FIXED",
    }
}

/// `SetAutoLayout` keeping everything but the given changes.
#[derive(Default, Clone)]
struct Stack {
    add_defaults: bool,
    mode: Option<String>,
    spacing: Option<f64>,
    /// A grid's row gap (`spacing` is its column gap).
    counter_spacing: Option<f64>,
    padding: Option<[Option<f64>; 4]>,
    primary_sizing: Option<&'static str>,
    counter_sizing: Option<&'static str>,
    primary_align: Option<&'static str>,
    counter_align: Option<&'static str>,
    wrap: Option<bool>,
}

fn padding_of(d: &Val) -> [f64; 4] {
    let n = |k: &str, or: f64| d.num(k).map_or(or, f64::from);
    let left = n("stackHorizontalPadding", 0.0);
    let top = n("stackVerticalPadding", 0.0);
    [
        top,
        n("stackPaddingRight", left),
        n("stackPaddingBottom", top),
        left,
    ]
}

fn set_stack(tab: &mut Tab, ids: &[Guid], label: &str, key: Option<&str>, s: Stack) {
    let ops: Vec<EditOp> = ids
        .iter()
        .filter_map(|&id| {
            let d = &tab.doc.node(id)?.data;
            let pad = padding_of(d);
            let add_pad = s.add_defaults
                && [
                    "stackVerticalPadding",
                    "stackHorizontalPadding",
                    "stackPaddingRight",
                    "stackPaddingBottom",
                ]
                .into_iter()
                .all(|field| d.num(field).is_none());
            let sizing = |value: Option<&str>, field| {
                value
                    .or_else(|| (s.add_defaults && d.text(field).is_none()).then_some("HUG"))
                    .map(str::to_string)
            };
            Some(EditOp::SetAutoLayout {
                target: id,
                mode: s.mode.clone().unwrap_or_else(|| stack_mode(d)),
                spacing: s.spacing.or_else(|| {
                    (s.add_defaults && d.num("stackSpacing").is_none()).then_some(10.0)
                }),
                counter_spacing: s.counter_spacing,
                padding: s
                    .padding
                    .map(|p| [0, 1, 2, 3].map(|i| p[i].unwrap_or(pad[i])))
                    .or_else(|| add_pad.then_some([10.0; 4])),
                primary_sizing: sizing(s.primary_sizing, "stackPrimarySizing"),
                counter_sizing: sizing(s.counter_sizing, "stackCounterSizing"),
                primary_align: s.primary_align.map(str::to_string),
                counter_align: s.counter_align.map(str::to_string),
                wrap: s.wrap,
            })
        })
        .collect();
    if !ops.is_empty() {
        let _ = apply_tab_ops_ui(tab, &ops, Some(label), key);
    }
}

fn auto_layout(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let mode = same(tab, ids, stack_mode);
    let on = mode.as_deref().is_some_and(|m| m != "NONE");
    let add = if on { None } else { Some("Add auto layout") };
    let clicked = crate::kit::card(ui, "Auto layout", add, on, |ui| {
        let modes = [
            (Icon::ArrowDown, "VERTICAL", "Vertical layout"),
            (Icon::ArrowRight, "HORIZONTAL", "Horizontal layout"),
            (Icon::Grid, "GRID", "Grid layout"),
        ];
        let wrap = same(tab, ids, |d| d.text("stackWrap") == Some("WRAP")).unwrap_or(false);
        ui.horizontal(|ui| {
            let gap = ui.spacing().item_spacing.x;
            let width = ui.available_width() - 2.0 * (crate::kit::FIELD_H + gap);
            ui.allocate_ui(vec2(width, crate::kit::FIELD_H + 2.0), |ui| {
                let list: Vec<(Icon, &str, bool)> =
                    modes.iter().map(|(i, _, n)| (*i, *n, true)).collect();
                let selected = modes
                    .iter()
                    .position(|(_, m, _)| mode.as_deref() == Some(*m));
                if let Some(k) = crate::kit::icon_group(ui, &list, selected) {
                    set_stack(
                        tab,
                        ids,
                        "Auto layout direction",
                        None,
                        Stack {
                            mode: Some(modes[k].1.into()),
                            ..Stack::default()
                        },
                    );
                }
            });
            if crate::kit::icon_toggle(ui, Icon::Wrap, "Wrap", wrap).clicked() {
                set_stack(
                    tab,
                    ids,
                    "Wrap",
                    None,
                    Stack {
                        wrap: Some(!wrap),
                        ..Stack::default()
                    },
                );
            }
            if crate::kit::icon_action(ui, Icon::Minus, "Remove auto layout").clicked() {
                set_stack(
                    tab,
                    ids,
                    "Remove auto layout",
                    None,
                    Stack {
                        mode: Some("NONE".into()),
                        ..Stack::default()
                    },
                );
            }
        });
        let grid = mode.as_deref() == Some("GRID");
        let gap = nums(tab, ids, |d| {
            let field = if grid {
                "gridColumnGap"
            } else {
                "stackSpacing"
            };
            d.num(field).map_or(0.0, f64::from)
        });
        let rows = nums(tab, ids, |d| d.num("gridRowGap").map_or(0.0, f64::from));
        ui.columns(2, |cols| {
            let icon = if mode.as_deref() == Some("VERTICAL") {
                Icon::ArrowDown
            } else {
                Icon::ArrowRight
            };
            let name = if grid { "Column gap" } else { "Gap" };
            // A grid's column gap is not the stack spacing, so it takes no variable.
            let bind = (!grid).then_some((BindField::ItemSpacing, name));
            if let Some(v) = bind_beside(&mut cols[0], tab, ids, bind, |ui| {
                num_field_badge(ui, Badge::Icon(icon), name, gap, 1.0, 44.0, "Mixed")
            }) {
                set_stack(
                    tab,
                    ids,
                    "Auto layout gap",
                    Some("design:gap"),
                    Stack {
                        spacing: Some(v.max(0.0)),
                        ..Stack::default()
                    },
                );
            }
            if grid
                && let Some(v) = num_field_badge(
                    &mut cols[1],
                    Badge::Icon(Icon::ArrowDown),
                    "Row gap",
                    rows,
                    1.0,
                    44.0,
                    "Mixed",
                )
            {
                set_stack(
                    tab,
                    ids,
                    "Auto layout row gap",
                    Some("design:row-gap"),
                    Stack {
                        counter_spacing: Some(v.max(0.0)),
                        ..Stack::default()
                    },
                );
            }
        });
        if grid && ids.len() == 1 {
            grid_track_rows(ui, tab, ids[0]);
        }
        let pads: Vec<[f64; 4]> = ids
            .iter()
            .filter_map(|id| tab.doc.node(*id).map(|n| padding_of(&n.data)))
            .collect();
        let sides = [
            ("T", "Top padding"),
            ("R", "Right padding"),
            ("B", "Bottom padding"),
            ("L", "Left padding"),
        ];
        for pair in [[0usize, 1], [2, 3]] {
            ui.columns(2, |cols| {
                for (col, i) in cols.iter_mut().zip(pair) {
                    let (label, name) = sides[i];
                    let v = shared(&pads.iter().map(|p| p[i]).collect::<Vec<_>>());
                    let field = [
                        BindField::PaddingTop,
                        BindField::PaddingRight,
                        BindField::PaddingBottom,
                        BindField::PaddingLeft,
                    ][i];
                    if let Some(nv) = bind_beside(col, tab, ids, Some((field, name)), |ui| {
                        num_field(ui, label, name, v, 1.0, 28.0)
                    }) {
                        let mut p = [None; 4];
                        p[i] = Some(nv.max(0.0));
                        set_stack(
                            tab,
                            ids,
                            "Auto layout padding",
                            Some("design:padding"),
                            Stack {
                                padding: Some(p),
                                ..Stack::default()
                            },
                        );
                    }
                }
            });
        }
        // Alignment and sizing are tagged by screen axis; the file stores them per layout axis.
        let vertical = mode.as_deref() == Some("VERTICAL");
        let aligns: [(&str, &str); 4] = [
            ("MIN", "Start"),
            ("CENTER", "Center"),
            ("MAX", "End"),
            ("SPACE_BETWEEN", "Space between"),
        ];
        let counter: [(&str, &str); 3] = [("MIN", "Start"), ("CENTER", "Center"), ("MAX", "End")];
        ui.columns(2, |cols| {
            let pa = same(tab, ids, |d| {
                d.text("stackPrimaryAlignItems")
                    .unwrap_or("MIN")
                    .to_string()
            });
            let width = cols[0].available_width();
            if let Some(v) = combo(
                &mut cols[0],
                "Main axis alignment",
                pa.as_deref(),
                &aligns,
                width,
            ) {
                set_stack(
                    tab,
                    ids,
                    "Auto layout alignment",
                    None,
                    Stack {
                        primary_align: Some(v),
                        ..Stack::default()
                    },
                );
            }
            let ca = same(tab, ids, |d| {
                d.text("stackCounterAlignItems")
                    .unwrap_or("MIN")
                    .to_string()
            });
            let width = cols[1].available_width();
            if let Some(v) = combo(
                &mut cols[1],
                "Cross axis alignment",
                ca.as_deref(),
                &counter,
                width,
            ) {
                set_stack(
                    tab,
                    ids,
                    "Auto layout alignment",
                    None,
                    Stack {
                        counter_align: Some(v),
                        ..Stack::default()
                    },
                );
            }
        });
        let _ = vertical;
        // Width and height: Figma names them by axis; the file by primary/counter.
        let sizes: [(&str, &str); 2] = [("FIXED", "Fixed"), ("HUG", "Hug")];
        let (w_field, h_field) = if vertical {
            ("stackCounterSizing", "stackPrimarySizing")
        } else {
            ("stackPrimarySizing", "stackCounterSizing")
        };
        let w = same(tab, ids, |d| sizing(d, w_field));
        let h = same(tab, ids, |d| sizing(d, h_field));
        let (mut pw, mut ph) = (None, None);
        ui.columns(2, |cols| {
            let width = cols[0].available_width();
            pw = combo(&mut cols[0], "Width sizing", w, &sizes, width);
            let width = cols[1].available_width();
            ph = combo(&mut cols[1], "Height sizing", h, &sizes, width);
        });
        let (primary, counter) = if vertical { (ph, pw) } else { (pw, ph) };
        if primary.is_some() || counter.is_some() {
            set_stack(
                tab,
                ids,
                "Auto layout sizing",
                None,
                Stack {
                    primary_sizing: primary,
                    counter_sizing: counter,
                    ..Stack::default()
                },
            );
        }
    });
    if clicked {
        // New layouts start vertical with a gap, padding, and hugging on both axes.
        set_stack(
            tab,
            ids,
            "Add auto layout",
            None,
            Stack {
                add_defaults: true,
                mode: Some("VERTICAL".into()),
                ..Stack::default()
            },
        );
    }
}

/// How each layer sits in its parent: inside auto layout (fill, absolute), else constraints.
fn child(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let parent_stack = |id: &Guid| {
        tab.doc
            .node(*id)
            .and_then(|n| n.parent)
            .and_then(|p| tab.doc.node(p))
            .map(|p| (p.kind.clone(), stack_mode(&p.data)))
    };
    let parents: Vec<_> = ids.iter().map(parent_stack).collect();
    if parents.iter().any(Option::is_none) {
        return;
    }
    let in_stack = parents.iter().flatten().all(|(_, m)| m != "NONE");
    let in_frame = parents.iter().flatten().all(|(k, m)| {
        m == "NONE" && matches!(k.as_str(), "FRAME" | "SYMBOL" | "INSTANCE" | "SECTION")
    });
    if in_stack {
        design_section(ui, "In auto layout", |ui| {
            ui.horizontal(|ui| {
                let fill = same(tab, ids, |d| {
                    d.num("stackChildPrimaryGrow").unwrap_or(0.0) > 0.0
                })
                .unwrap_or(false);
                if toggle(ui, "Fill", "Fill container", fill).clicked() {
                    each(tab, ids, "Fill container", None, |id| {
                        EditOp::SetAutoLayoutChild {
                            target: id,
                            primary_fill: Some(!fill),
                            counter_stretch: None,
                            positioning: None,
                            min_size: None,
                            max_size: None,
                        }
                    });
                }
                let stretch = same(tab, ids, |d| {
                    d.text("stackChildAlignSelf") == Some("STRETCH")
                })
                .unwrap_or(false);
                if toggle(ui, "Stretch", "Stretch across", stretch).clicked() {
                    each(tab, ids, "Stretch across", None, |id| {
                        EditOp::SetAutoLayoutChild {
                            target: id,
                            primary_fill: None,
                            counter_stretch: Some(!stretch),
                            positioning: None,
                            min_size: None,
                            max_size: None,
                        }
                    });
                }
                let absolute = same(tab, ids, |d| d.text("stackPositioning") == Some("ABSOLUTE"))
                    .unwrap_or(false);
                if toggle(ui, "Absolute", "Absolute position", absolute).clicked() {
                    each(tab, ids, "Absolute position", None, |id| {
                        EditOp::SetAutoLayoutChild {
                            target: id,
                            primary_fill: None,
                            counter_stretch: None,
                            positioning: Some(if absolute { "AUTO" } else { "ABSOLUTE" }.into()),
                            min_size: None,
                            max_size: None,
                        }
                    });
                }
            });
        });
    } else if in_frame {
        design_section(ui, "Constraints", |ui| {
            let h = same(tab, ids, |d| {
                d.text("horizontalConstraint").unwrap_or("MIN").to_string()
            });
            let v = same(tab, ids, |d| {
                d.text("verticalConstraint").unwrap_or("MIN").to_string()
            });
            let horizontal = [
                ("MIN", "Left"),
                ("MAX", "Right"),
                ("STRETCH", "Left & right"),
                ("CENTER", "Center"),
                ("SCALE", "Scale"),
            ];
            let vertical = [
                ("MIN", "Top"),
                ("MAX", "Bottom"),
                ("STRETCH", "Top & bottom"),
                ("CENTER", "Center"),
                ("SCALE", "Scale"),
            ];
            let (mut nh, mut nv) = (None, None);
            ui.columns(2, |cols| {
                let width = cols[0].available_width();
                nh = combo(
                    &mut cols[0],
                    "Horizontal constraint",
                    h.as_deref(),
                    &horizontal,
                    width,
                );
                let width = cols[1].available_width();
                nv = combo(
                    &mut cols[1],
                    "Vertical constraint",
                    v.as_deref(),
                    &vertical,
                    width,
                );
            });
            if nh.is_some() || nv.is_some() {
                each(tab, ids, "Set constraints", None, |id| {
                    EditOp::SetConstraints {
                        target: id,
                        horizontal: nh.map(str::to_string),
                        vertical: nv.map(str::to_string),
                    }
                });
            }
        });
    }
}

fn type_op(target: Guid) -> EditOp {
    EditOp::SetTypography {
        target,
        font_family: None,
        font_style: None,
        font_size: None,
        align_horizontal: None,
        auto_resize: None,
        extra: TypographyExtra::default(),
    }
}

/// `type_op` with one change applied by `f`.
fn type_with(target: Guid, f: impl FnOnce(&mut EditOp)) -> EditOp {
    let mut op = type_op(target);
    f(&mut op);
    op
}

/// `each` for the Text section: with part of one layer's text selected on the canvas, the
/// typography a run can hold (font, size, line height, letter spacing, decoration, case)
/// goes to that range only; alignment and resizing stay the layer's.
fn each_text(
    tab: &mut Tab,
    ids: &[Guid],
    label: &str,
    key: Option<&str>,
    op: impl Fn(Guid) -> EditOp,
) {
    if let Some((target, start, end)) = crate::text_edit::utf16_range(tab)
        && ids == [target]
        && let Some(range) = to_range(&tab.doc, op(target), start, end)
    {
        let _ = apply_tab_ops_ui(tab, &[range], Some(label), key);
        return;
    }
    each(tab, ids, label, key, op);
}

/// A `SetTypography` as a `StyleTextRange` over `start..end` (UTF-16), when every field it
/// sets is one a text run can hold.
fn to_range(doc: &figstudio_fig::Document, op: EditOp, start: usize, end: usize) -> Option<EditOp> {
    let EditOp::SetTypography {
        target,
        font_family,
        font_style,
        font_size,
        align_horizontal: None,
        auto_resize: None,
        extra,
    } = op
    else {
        return None;
    };
    let TypographyExtra {
        line_height,
        letter_spacing,
        paragraph_spacing: None,
        paragraph_indent: None,
        hanging_punctuation: None,
        hanging_list: None,
        align_vertical: None,
        decoration,
        case,
        truncate: None,
        max_lines: None,
        font_variations,
        opentype_features,
        ..
    } = extra
    else {
        return None;
    };
    let size = doc
        .node(target)
        .and_then(|n| n.data.num("fontSize"))
        .map_or(12.0, f64::from);
    let px = |l: TextLength| match l {
        TextLength::Px(v) => Some(v),
        TextLength::Percent(p) => Some(p / 100.0 * size),
        TextLength::Auto => None,
    };
    Some(EditOp::StyleTextRange {
        target,
        utf16_start: start,
        utf16_end: end,
        style: figstudio_fig::edit::text_runs::TextStyleRunPatch {
            font_family,
            font_style,
            font_size,
            line_height_px: line_height.and_then(px),
            letter_spacing_px: letter_spacing.and_then(px),
            text_decoration: decoration,
            text_case: case,
            font_variations,
            opentype_features,
            ..Default::default()
        },
    })
}

/// The OpenType switches of the Text section's Details, by tag and label.
const OPENTYPE_SWITCHES: &[(&str, &str)] = &[
    ("liga", "Standard ligatures"),
    ("calt", "Contextual alternates"),
    ("tnum", "Tabular figures"),
    ("smcp", "Small caps"),
    ("ss01", "Stylistic set 1"),
    ("ss02", "Stylistic set 2"),
    ("ss03", "Stylistic set 3"),
    ("ss04", "Stylistic set 4"),
    ("ss05", "Stylistic set 5"),
    ("frac", "Fractions"),
    ("zero", "Slashed zero"),
];

/// Details: the OpenType switches, and one slider per variable-font axis of `family`. Like the
/// other typography controls, a text range selected in the layer styles only that range.
fn type_details(ui: &mut Ui, tab: &mut Tab, ids: &[Guid], family: Option<&str>) {
    ui.collapsing("Details", |ui| {
        for &(tag, label) in OPENTYPE_SWITCHES {
            let mut on = same(tab, ids, |d| {
                opentype_feature_state(d, tag).unwrap_or(false)
            })
            .unwrap_or(false);
            if crate::kit::switch(ui, label, &mut on).changed() {
                each_text(tab, ids, label, None, |id| {
                    type_with(id, |op| {
                        if let EditOp::SetTypography { extra, .. } = op {
                            extra.opentype_features = Some(BTreeMap::from([(tag.to_owned(), on)]));
                        }
                    })
                });
            }
        }
        for axis in family.map_or_else(Vec::new, super::font_list::axes) {
            let default = f64::from(axis.default);
            let mut value = nums(tab, ids, |d| {
                font_axis_value(d, &axis.tag).unwrap_or(default)
            })
            .unwrap_or(default);
            let range = f64::from(axis.min)..=f64::from(axis.max);
            if ui
                .add(egui::Slider::new(&mut value, range).text(axis.tag.clone()))
                .changed()
            {
                each_text(tab, ids, &axis.tag, None, |id| {
                    type_with(id, |op| {
                        if let EditOp::SetTypography { extra, .. } = op {
                            extra.font_variations =
                                Some(BTreeMap::from([(axis.tag.clone(), value)]));
                        }
                    })
                });
            }
        }
    });
}

#[derive(Clone, Copy)]
struct TextRun<'a> {
    layer: &'a Val,
    style: Option<&'a Val>,
}

impl<'a> TextRun<'a> {
    fn field(self, name: &str) -> Option<&'a Val> {
        self.style
            .and_then(|s| s.get(name))
            .or_else(|| self.layer.get(name))
    }

    fn font(self, name: &str) -> String {
        let path = ["fontName", name];
        self.style
            .and_then(|s| s.path(&path))
            .or_else(|| self.layer.path(&path))
            .and_then(Val::as_str)
            .unwrap_or("")
            .to_owned()
    }

    fn size(self) -> f64 {
        self.field("fontSize")
            .and_then(Val::as_f32)
            .map_or(12.0, f64::from)
    }
}

fn shared_run_value<T: PartialEq>(
    runs: &[TextRun<'_>],
    read: impl Fn(TextRun<'_>) -> T,
) -> Option<T> {
    let mut values = runs.iter().copied().map(read);
    let first = values.next()?;
    values.all(|value| value == first).then_some(first)
}

fn text(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let range = crate::text_edit::utf16_range(tab).filter(|(target, _, _)| ids == [*target]);
    ui.push_id(("text-range", range), |ui| text_fields(ui, tab, ids, range));
}

/// Paragraph lists use the selected paragraphs. Hyperlinks use the exact character range.
fn text_links_and_lists(
    ui: &mut Ui,
    tab: &mut Tab,
    ids: &[Guid],
    range: Option<(Guid, usize, usize)>,
) {
    let [id] = ids else { return };
    let Some(layer) = tab.doc.node(*id) else {
        return;
    };
    let data = &layer.data;
    let text = crate::text_select::characters(data);
    if text.is_empty() {
        return;
    }
    let (_, start, end) = range.unwrap_or_else(|| (*id, 0, text.encode_utf16().count()));
    let paragraph = text.encode_utf16().take(start).filter(|u| *u == 10).count();
    let list = data
        .path(&["textData", "lines"])
        .and_then(|v| v.items().get(paragraph))
        .and_then(|line| line.text("lineType"))
        .unwrap_or("PLAIN");
    let link = {
        let mut links = crate::text_edit::range_styles(data, start, end).map(|run| {
            run.and_then(|s| s.get("hyperlink"))
                .or_else(|| data.get("hyperlink"))
                .and_then(|l| l.text("url"))
                .unwrap_or_default()
        });
        let first = links.next().unwrap_or_default();
        if links.all(|v| v == first) { first } else { "" }
    };
    let kinds = [
        ("PLAIN", "No list"),
        ("UNORDERED_LIST", "Bulleted"),
        ("ORDERED_LIST", "Numbered"),
    ];
    let kind = combo(ui, "List style", Some(list), &kinds, ui.available_width());
    let url = super::widgets::text_field_allow_empty(
        ui,
        "Link URL",
        link,
        ui.available_width(),
        "Link URL",
    );
    if kind.is_some() || url.is_some() {
        let op = EditOp::StyleTextRange {
            target: *id,
            utf16_start: start,
            utf16_end: end,
            style: figstudio_fig::edit::text_runs::TextStyleRunPatch {
                list_type: kind.map(str::to_owned),
                link_url: url,
                ..Default::default()
            },
        };
        let _ = apply_tab_ops_ui(tab, &[op], Some("Text list or link"), None);
    }
}

fn text_fields(ui: &mut Ui, tab: &mut Tab, ids: &[Guid], range: Option<(Guid, usize, usize)>) {
    let runs: Vec<_> = if let Some((target, start, end)) = range
        && let Some(node) = tab.doc.node(target)
    {
        crate::text_edit::range_styles(&node.data, start, end)
            .map(|style| TextRun {
                layer: &node.data,
                style,
            })
            .collect()
    } else {
        ids.iter()
            .filter_map(|id| tab.doc.node(*id))
            .map(|node| TextRun {
                layer: &node.data,
                style: None,
            })
            .collect()
    };
    let family = shared_run_value(&runs, |run| run.font("family"));
    let style = shared_run_value(&runs, |run| run.font("style"));
    let size = shared(&runs.iter().map(|run| run.size()).collect::<Vec<_>>());
    // In pixels; Figma's Auto (100%) is -1, shown empty with an "Auto" hint.
    let line = shared(
        &runs
            .iter()
            .map(|run| {
                let value = run.field("lineHeight");
                match (
                    value.and_then(|v| v.text("units")),
                    value.and_then(|v| v.num("value")).map(f64::from),
                ) {
                    (Some("PIXELS"), Some(v)) => v,
                    (Some("PERCENT"), Some(v)) if v != 100.0 => v / 100.0 * run.size(),
                    (Some("RAW"), Some(v)) if v != 1.0 => v * run.size(),
                    _ => -1.0,
                }
            })
            .collect::<Vec<_>>(),
    );
    let spacing = shared(
        &runs
            .iter()
            .map(|run| {
                let value = run.field("letterSpacing");
                let amount = value.and_then(|v| v.num("value")).map_or(0.0, f64::from);
                if range.is_none() {
                    return amount;
                }
                // Range edits in `to_range` convert the field's percentage using the layer size.
                let pixels = if value.and_then(|v| v.text("units")) == Some("PERCENT") {
                    amount / 100.0 * run.size()
                } else {
                    amount
                };
                let layer_size = run.layer.num("fontSize").map_or(12.0, f64::from).max(1.0);
                pixels / layer_size * 100.0
            })
            .collect::<Vec<_>>(),
    );
    let paragraph_indent = if range.is_none() {
        shared(
            &runs
                .iter()
                .map(|run| {
                    run.layer
                        .num("paragraphIndent")
                        .map(f64::from)
                        .unwrap_or(0.0)
                })
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };
    let paragraph_spacing = if range.is_none() {
        shared(
            &runs
                .iter()
                .map(|run| {
                    run.layer
                        .num("paragraphSpacing")
                        .map(f64::from)
                        .unwrap_or(0.0)
                })
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };
    let deco = shared_run_value(&runs, |run| {
        run.field("textDecoration")
            .and_then(Val::as_str)
            .unwrap_or("NONE")
            .to_owned()
    });
    let case = shared_run_value(&runs, |run| {
        run.field("textCase")
            .and_then(Val::as_str)
            .unwrap_or("ORIGINAL")
            .to_owned()
    });
    // A range edit styles its runs, not whole layers, so it has no style controls.
    let text_card = StyleCard::new(tab, if range.is_none() { ids } else { &[] }, Slot::Text);
    let mut control = |ui: &mut Ui, at: Rect| text_card.control(ui, at);
    crate::kit::card_with_control(ui, "Text", None, true, &mut control, |ui| {
        text_card.body(ui, |ui| {
            // Family: a searchable list of what is installed (and the layer's own font).
            let mut family_names = super::font_list::families();
            if let Some(f) = &family
                && !family_names.iter().any(|n| n == f)
            {
                family_names.insert(0, f.clone());
            }
            let family_options: Vec<(String, String)> = family_names
                .iter()
                .map(|n| (n.clone(), n.clone()))
                .collect();
            let family_label = family.clone().unwrap_or_else(|| "Mixed".into());
            let picked_family = crate::kit::select_badged(
                ui,
                "Font",
                None,
                &family_label,
                family.as_ref(),
                &family_options,
                None,
            );
            if let Some(v) = picked_family {
                // A style the new family lacks falls back to its first one.
                let keep = style
                    .clone()
                    .filter(|s| super::font_list::styles(&v).iter().any(|n| n == s));
                let fallback = keep
                    .is_none()
                    .then(|| super::font_list::styles(&v).first().cloned());
                each_text(tab, ids, "Font", None, |id| {
                    type_with(id, |op| {
                        if let EditOp::SetTypography {
                            font_family,
                            font_style,
                            ..
                        } = op
                        {
                            *font_family = Some(v.clone());
                            if let Some(Some(first)) = &fallback {
                                *font_style = Some(first.clone());
                            }
                        }
                    })
                });
            }
            let style_options: Vec<(String, String)> =
                super::font_list::style_options(family.as_deref(), style.as_deref())
                    .into_iter()
                    .map(|n| (n.clone(), n))
                    .collect();
            let style_label = style.clone().unwrap_or_else(|| "Mixed".into());
            let size_field = |ui: &mut Ui| num_field(ui, "Aa", "Font size", size, 0.5, 36.0);
            let (mut new_style, mut new_size) = (None, None);
            ui.columns(2, |cols| {
                let width = cols[0].available_width();
                new_style = crate::kit::select_badged(
                    &mut cols[0],
                    "Font style",
                    None,
                    &style_label,
                    style.as_ref(),
                    &style_options,
                    Some(width),
                );
                new_size = size_field(&mut cols[1]);
            });
            if let Some(v) = new_style {
                each_text(tab, ids, "Font style", None, |id| {
                    type_with(id, |op| {
                        if let EditOp::SetTypography { font_style, .. } = op {
                            *font_style = Some(v.clone());
                        }
                    })
                });
            }
            if let Some(v) = new_size {
                each_text(tab, ids, "Font size", Some("design:font-size"), |id| {
                    type_with(id, |op| {
                        if let EditOp::SetTypography { font_size, .. } = op {
                            *font_size = Some(v.clamp(1.0, 1000.0));
                        }
                    })
                });
            }
            ui.columns(2, |cols| {
                let cols = &mut cols[..];
                let shown = line.filter(|v| *v >= 0.0);
                let hint = if line.is_some() { "Auto" } else { "Mixed" };
                if let Some(v) =
                    num_field_or(&mut cols[0], "↕", "Line height", shown, 0.5, 36.0, hint)
                {
                    each_text(tab, ids, "Line height", Some("design:line-height"), |id| {
                        type_with(id, |op| {
                            if let EditOp::SetTypography { extra, .. } = op {
                                extra.line_height = Some(TextLength::Px(v.max(0.0)));
                            }
                        })
                    });
                }
                if let Some(v) =
                    num_field(&mut cols[1], "|A|", "Letter spacing", spacing, 0.1, 36.0)
                {
                    each_text(
                        tab,
                        ids,
                        "Letter spacing",
                        Some("design:letter-spacing"),
                        |id| {
                            type_with(id, |op| {
                                if let EditOp::SetTypography { extra, .. } = op {
                                    extra.letter_spacing = Some(TextLength::Percent(v));
                                }
                            })
                        },
                    );
                }
            });
            ui.columns(2, |cols| {
                if let Some(v) = num_field(
                    &mut cols[0],
                    "↦",
                    "Paragraph indent",
                    paragraph_indent,
                    0.5,
                    36.0,
                ) {
                    each(tab, ids, "Paragraph indent", None, |id| {
                        type_with(id, |op| {
                            if let EditOp::SetTypography { extra, .. } = op {
                                extra.paragraph_indent = Some(v.max(0.0));
                            }
                        })
                    });
                }
                if let Some(v) = num_field(
                    &mut cols[1],
                    "↕",
                    "Paragraph spacing",
                    paragraph_spacing,
                    0.5,
                    36.0,
                ) {
                    each(tab, ids, "Paragraph spacing", None, |id| {
                        type_with(id, |op| {
                            if let EditOp::SetTypography { extra, .. } = op {
                                extra.paragraph_spacing = Some(v.max(0.0));
                            }
                        })
                    });
                }
            });
            if range.is_none() {
                let hanging_punctuation =
                    same(tab, ids, |d| d.flag("hangingPunctuation") == Some(true));
                let hanging_list = same(tab, ids, |d| d.flag("hangingList") == Some(true));
                ui.columns(2, |cols| {
                    let mut on = hanging_punctuation.unwrap_or(false);
                    if crate::kit::switch(&mut cols[0], "Hanging punctuation", &mut on).changed() {
                        each(tab, ids, "Hanging punctuation", None, |id| {
                            type_with(id, |op| {
                                if let EditOp::SetTypography { extra, .. } = op {
                                    extra.hanging_punctuation = Some(on);
                                }
                            })
                        });
                    }
                    let mut on = hanging_list.unwrap_or(false);
                    if crate::kit::switch(&mut cols[1], "Hanging list", &mut on).changed() {
                        each(tab, ids, "Hanging list", None, |id| {
                            type_with(id, |op| {
                                if let EditOp::SetTypography { extra, .. } = op {
                                    extra.hanging_list = Some(on);
                                }
                            })
                        });
                    }
                });
            }
            let align = same(tab, ids, |d| {
                d.text("textAlignHorizontal").unwrap_or("LEFT").to_string()
            });
            let valign = same(tab, ids, |d| {
                d.text("textAlignVertical").unwrap_or("TOP").to_string()
            });
            let h_items = [
                (Icon::TextLeft, "LEFT", "Align text left"),
                (Icon::TextCenter, "CENTER", "Align text center"),
                (Icon::TextRight, "RIGHT", "Align text right"),
                (Icon::TextJustify, "JUSTIFIED", "Justify text"),
            ];
            let v_items = [
                (Icon::AlignTop, "TOP", "Align text top"),
                (Icon::AlignVCenter, "CENTER", "Align text middle"),
                (Icon::AlignBottom, "BOTTOM", "Align text bottom"),
            ];
            ui.columns(2, |cols| {
                let list: Vec<(Icon, &str, bool)> =
                    h_items.iter().map(|(i, _, n)| (*i, *n, true)).collect();
                let sel = h_items
                    .iter()
                    .position(|(_, a, _)| align.as_deref() == Some(*a));
                if let Some(k) = crate::kit::icon_group(&mut cols[0], &list, sel) {
                    let a = h_items[k].1;
                    each_text(tab, ids, "Text alignment", None, |id| {
                        type_with(id, |op| {
                            if let EditOp::SetTypography {
                                align_horizontal, ..
                            } = op
                            {
                                *align_horizontal = Some(a.into());
                            }
                        })
                    });
                }
                let list: Vec<(Icon, &str, bool)> =
                    v_items.iter().map(|(i, _, n)| (*i, *n, true)).collect();
                let sel = v_items
                    .iter()
                    .position(|(_, a, _)| valign.as_deref() == Some(*a));
                if let Some(k) = crate::kit::icon_group(&mut cols[1], &list, sel) {
                    let a = v_items[k].1;
                    each_text(tab, ids, "Text alignment", None, |id| {
                        type_with(id, |op| {
                            if let EditOp::SetTypography { extra, .. } = op {
                                extra.align_vertical = Some(a.into());
                            }
                        })
                    });
                }
            });
            let resize = same(tab, ids, |d| {
                d.text("textAutoResize").unwrap_or("NONE").to_string()
            });
            let modes = [
                ("WIDTH_AND_HEIGHT", "Auto width"),
                ("HEIGHT", "Auto height"),
                ("NONE", "Fixed size"),
            ];
            let decos = [
                ("NONE", "No line"),
                ("UNDERLINE", "Underline"),
                ("STRIKETHROUGH", "Strikethrough"),
            ];
            ui.columns(2, |cols| {
                let width = cols[0].available_width();
                if let Some(v) = combo(
                    &mut cols[0],
                    "Text resizing",
                    resize.as_deref(),
                    &modes,
                    width,
                ) {
                    each_text(tab, ids, "Text resizing", None, |id| {
                        type_with(id, |op| {
                            if let EditOp::SetTypography { auto_resize, .. } = op {
                                *auto_resize = Some(v.into());
                            }
                        })
                    });
                }
                let width = cols[1].available_width();
                if let Some(v) = combo(
                    &mut cols[1],
                    "Text decoration",
                    deco.as_deref(),
                    &decos,
                    width,
                ) {
                    each_text(tab, ids, "Text decoration", None, |id| {
                        type_with(id, |op| {
                            if let EditOp::SetTypography { extra, .. } = op {
                                extra.decoration = Some(v.into());
                            }
                        })
                    });
                }
            });
            let cases = [
                ("ORIGINAL", "As typed"),
                ("UPPER", "Uppercase"),
                ("LOWER", "Lowercase"),
                ("TITLE", "Title case"),
            ];
            let width = ui.available_width();
            if let Some(v) = combo(ui, "Letter case", case.as_deref(), &cases, width) {
                each_text(tab, ids, "Letter case", None, |id| {
                    type_with(id, |op| {
                        if let EditOp::SetTypography { extra, .. } = op {
                            extra.case = Some(v.into());
                        }
                    })
                });
            }
            // Truncation is a whole-layer setting: a text range cannot hold it.
            let truncated = same(tab, ids, |d| d.text("textTruncation") == Some("ENDING"));
            let mut on = truncated == Some(true);
            if crate::kit::switch(ui, "Truncate text", &mut on).changed() {
                each(tab, ids, "Truncate text", None, |id| {
                    type_with(id, |op| {
                        if let EditOp::SetTypography { extra, .. } = op {
                            extra.truncate = Some(on);
                        }
                    })
                });
            }
            if on {
                let lines = same(tab, ids, |d| d.num("maxLines").map(f64::from)).flatten();
                if let Some(v) = num_field_or(ui, "Ln", "Max lines", lines, 0.1, 36.0, "None") {
                    each(tab, ids, "Max lines", Some("design:max-lines"), |id| {
                        type_with(id, |op| {
                            if let EditOp::SetTypography { extra, .. } = op {
                                extra.max_lines = Some(v.round().max(1.0) as u32);
                            }
                        })
                    });
                }
            }
            text_links_and_lists(ui, tab, ids, range);
            type_details(ui, tab, ids, family.as_deref());
        });
    });
    if let Some(action) = text_card.take() {
        design_styles::apply(tab, Slot::Text, ids, action);
    }
}

/// Export settings are edited by row so unknown options and adjacent rows survive.
pub(super) fn export(ui: &mut Ui, tab: &mut Tab, ids: &[Guid]) {
    let rows = |id: &Guid| {
        tab.doc
            .node(*id)
            .and_then(|n| n.data.get("exportSettings"))
            .map_or(&[][..], Val::items)
    };
    let Some(id) = ids.first() else { return };
    let list = rows(id);
    if ids.iter().skip(1).any(|other| rows(other) != list) {
        ui.weak("Different export settings. Select one layer to edit.");
        return;
    }
    let mut edit = None;
    let mut export = false;
    let add = crate::kit::card(
        ui,
        "Export",
        Some("Add export setting"),
        !list.is_empty(),
        |ui| {
            let mut available = true;
            let mut formats = vec![
                ("png", "PNG"),
                ("jpg", "JPG"),
                ("svg", "SVG"),
                ("pdf", "PDF"),
            ];
            if let Ok(schema) = tab.doc.decoded_schema()
                && let Some(types) = schema.def("ImageType")
            {
                for (key, label) in [("mp4", "MP4"), ("gif", "GIF")] {
                    if types.field(label).is_some() {
                        formats.push((key, label));
                    }
                }
            }
            for (i, row) in list.iter().enumerate() {
                let label = format!("Export {}", i + 1);
                let Some(mut spec) = crate::export_settings::spec(row) else {
                    ui.weak(format!("{label} uses unsupported settings"));
                    available = false;
                    continue;
                };
                let original = spec.clone();
                let mut remove = false;
                ui.horizontal(|ui| {
                    if let Some(format) = combo(
                        ui,
                        &format!("{label} format"),
                        Some(&spec.format),
                        &formats,
                        72.,
                    ) {
                        spec.format = format.into();
                    }
                    let width =
                        ui.available_width() - crate::kit::SMALL_H - ui.spacing().item_spacing.x;
                    if let Some(suffix) = super::widgets::text_field_allow_empty(
                        ui,
                        &format!("{label} suffix"),
                        spec.suffix.as_deref().unwrap_or_default(),
                        width.max(40.),
                        "Suffix",
                    ) {
                        spec.suffix = Some(suffix);
                    }
                    remove = crate::kit::icon_action_small(
                        ui,
                        Icon::Minus,
                        &format!("Remove export {}", i + 1),
                    )
                    .clicked();
                });
                let (mut kind, mut size) = if let Some(w) = spec.width {
                    ("width", w)
                } else if let Some(h) = spec.height {
                    ("height", h)
                } else {
                    ("scale", spec.scale.unwrap_or(1.))
                };
                ui.columns(2, |cols| {
                    let options = [("scale", "Scale"), ("width", "Width"), ("height", "Height")];
                    let width = cols[0].available_width();
                    if let Some(next) = combo(
                        &mut cols[0],
                        &format!("{label} sizing"),
                        Some(kind),
                        &options,
                        width,
                    ) {
                        kind = next;
                        let (w, h) = tab
                            .doc
                            .node(*id)
                            .map(|n| figstudio_render::geom::size(&n.data))
                            .unwrap_or_default();
                        size = match kind {
                            "width" => w.max(1.),
                            "height" => h.max(1.),
                            _ => 1.,
                        };
                    }
                    let unit = if kind == "scale" { "×" } else { "px" };
                    if let Some(v) = num_field(
                        &mut cols[1],
                        unit,
                        &format!("{label} size"),
                        Some(size),
                        if kind == "scale" { 0.1 } else { 1. },
                        64.,
                    ) {
                        size = v;
                    }
                });
                spec.scale = (kind == "scale").then_some(size);
                spec.width = (kind == "width").then_some(size);
                spec.height = (kind == "height").then_some(size);
                ui.horizontal(|ui| {
                    if row
                        .text("backgroundType")
                        .is_some_and(|kind| kind != "TRANSPARENT")
                    {
                        ui.weak(format!(
                            "{label} background mode is preserved but not applied locally"
                        ));
                    }
                    if matches!(spec.format.as_str(), "png" | "jpg" | "svg") {
                        let mut ignore = spec.contents_only.unwrap_or(true);
                        let r = ui.checkbox(&mut ignore, "Ignore overlapping layers");
                        crate::a11y::name_field(&r, &format!("{label} ignore overlapping layers"));
                        if r.changed() {
                            spec.contents_only = Some(ignore);
                        }
                    }
                    if tab.doc.node(*id).is_some_and(|node| node.kind == "TEXT") {
                        let mut absolute = spec.use_absolute_bounds == Some(true);
                        let r = ui
                            .checkbox(&mut absolute, "Include bounding box")
                            .on_hover_text(
                                "Keep and clip to the text layer box in PNG, JPG, and SVG exports.",
                            );
                        crate::a11y::name_field(&r, &format!("{label} include bounding box"));
                        if r.changed() {
                            spec.use_absolute_bounds = Some(absolute);
                        }
                    }
                });
                if cfg!(target_arch = "wasm32") && spec.format == "pdf" {
                    available = false;
                    ui.weak("PDF export requires the desktop app.");
                }
                if spec.format == "mp4" && !figstudio_video::Format::Mp4.available() {
                    available &= ids.len() * list.len() > 1;
                    ui.weak("MP4 requires the desktop app. ZIP exports skip this row.");
                }
                if remove || spec != original {
                    edit = Some((i, (!remove).then_some(spec)));
                }
            }
            let label = match (ids.len(), list.len()) {
                (1, 1) => "Export layer".to_owned(),
                (n, m) => format!("Export {} files as ZIP", n * m),
            };
            let r = ui.add_enabled(available, egui::Button::new(label));
            crate::a11y::author(&r, "design.export");
            export = r.clicked();
        },
    );
    if add {
        edit = Some((
            list.len(),
            Some(ExportSpec {
                format: "png".into(),
                scale: Some(if list.is_empty() { 1. } else { 2. }),
                width: None,
                height: None,
                suffix: None,
                contents_only: Some(true),
                background_type: None,
                use_absolute_bounds: None,
            }),
        ));
    }
    if let Some((index, setting)) = edit {
        each(tab, ids, "Export settings", None, |target| {
            EditOp::EditExportSetting {
                target,
                index,
                setting: setting.clone(),
            }
        });
    } else if export {
        tab.pending_action = Some(crate::menu::Action::ExportSettings);
    }
}
