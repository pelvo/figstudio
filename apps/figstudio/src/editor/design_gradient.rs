//! Paint types in the Design panel: a fill or stroke is solid or a gradient, and a gradient
//! shows its kind, its stops (colour and position) and its handles in the layer's unit square.
//! The engine stores a gradient as `stops` and a `transform`; this module reads both back and
//! writes them through `PaintSpec` and `PaintPatch`.

use egui::{Color32, CornerRadius, Mesh, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};
use figstudio_fig::edit::{
    EditOp, GradientKind, ImageScale, PaintPatch, PaintSlot, PaintSpec, StopSpec,
};
use figstudio_fig::{Guid, Val};
use figstudio_render::geom::affine;
use figstudio_render::kurbo::Point;

use crate::icons::Icon;
use crate::kit;
use crate::tab::Tab;
use crate::theme;

use super::apply_tab_ops_ui;
use super::widgets::{ColourChange, colour_row, num_field, rgba_of};

/// The paint types a fill or stroke can switch between, as `(stored type, label)`.
pub(super) const TYPES: [(&str, &str); 6] = [
    ("SOLID", "Solid"),
    ("GRADIENT_LINEAR", "Linear gradient"),
    ("GRADIENT_RADIAL", "Radial gradient"),
    ("GRADIENT_ANGULAR", "Angular gradient"),
    ("GRADIENT_DIAMOND", "Diamond gradient"),
    ("IMAGE", "Image…"),
];

/// Most stops a gradient is given in the panel.
const MAX_STOPS: usize = 16;

/// A gradient as the panel reads it: each stop's position and colour (with alpha), and the two
/// handles in the layer's unit square.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Gradient {
    pub stops: Vec<(f64, [u8; 4])>,
    pub from: [f64; 2],
    pub to: [f64; 2],
}

/// Reads a gradient paint's stops and handles; `None` for any other paint.
pub(super) fn read(paint: &Val) -> Option<Gradient> {
    let [from, to] = handles(paint)?;
    let stops = paint
        .get("stops")
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .map(|stop| {
            let color = stop.get("color");
            let alpha = color.and_then(|c| c.num("a")).map_or(1.0, f64::from);
            (
                stop.num("position").map_or(0.0, f64::from),
                rgba_of(color, alpha),
            )
        })
        .collect();
    Some(Gradient { stops, from, to })
}

/// The canvas only needs the handles, even for a gradient with many stops.
pub(super) fn handles(paint: &Val) -> Option<[[f64; 2]; 2]> {
    if !paint.text("type")?.starts_with("GRADIENT_") {
        return None;
    }
    let inverse = affine(paint.get("transform")).inverse();
    let points = [0.0, 1.0].map(|x| {
        let p = inverse * Point::new(x, 0.5);
        [p.x, p.y]
    });
    points
        .iter()
        .flatten()
        .all(|v| v.is_finite())
        .then_some(points)
}

fn hex6(rgb: [u8; 4]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

pub(super) fn hex8(rgba: [u8; 4]) -> String {
    format!("{}{:02X}", hex6(rgba), rgba[3])
}

/// The `#RRGGBB` colour of a hex string, keeping `alpha`.
fn with_hex(hex: &str, alpha: u8) -> [u8; 4] {
    let digits = hex.trim_start_matches('#');
    let channel = |i: usize| {
        digits
            .get(i..i + 2)
            .and_then(|s| u8::from_str_radix(s, 16).ok())
            .unwrap_or(0)
    };
    [channel(0), channel(2), channel(4), alpha]
}

fn stop_specs(stops: &[(f64, [u8; 4])]) -> Vec<StopSpec> {
    stops
        .iter()
        .map(|(position, rgba)| StopSpec {
            position: *position,
            hex: hex8(*rgba),
        })
        .collect()
}

fn gradient_kind(to: &str) -> GradientKind {
    match to {
        "GRADIENT_RADIAL" => GradientKind::Radial,
        "GRADIENT_ANGULAR" => GradientKind::Angular,
        "GRADIENT_DIAMOND" => GradientKind::Diamond,
        _ => GradientKind::Linear,
    }
}

/// The paint that `to` (a stored type from [`TYPES`]) makes from `current`. A solid keeps its
/// colour and opacity; a gradient keeps its stops and handles. A new gradient runs from the
/// solid's colour to the same colour with no alpha, across the layer.
pub(super) fn spec_for(current: &Val, to: &str) -> PaintSpec {
    let opacity = Some(current.num("opacity").map_or(1.0, f64::from));
    let visible = Some(current.flag("visible") != Some(false));
    let blend_mode = current.text("blendMode").map(str::to_owned);
    let existing = read(current);
    if to == "SOLID" {
        let rgba = match &existing {
            Some(g) => g.stops.first().map_or([0, 0, 0, 255], |s| s.1),
            None => rgba_of(current.get("color"), 1.0),
        };
        return PaintSpec::Solid {
            hex: hex6(rgba),
            opacity,
            visible,
            blend_mode,
        };
    }
    let gradient = existing.unwrap_or_else(|| {
        let c = rgba_of(current.get("color"), 1.0);
        Gradient {
            stops: vec![(0.0, c), (1.0, [c[0], c[1], c[2], 0])],
            from: [0.0, 0.5],
            to: [1.0, 0.5],
        }
    });
    PaintSpec::Gradient {
        kind: gradient_kind(to),
        stops: stop_specs(&gradient.stops),
        from: Some(gradient.from),
        to: Some(gradient.to),
        opacity,
        visible,
        blend_mode,
    }
}

/// Changes the paint at `index` of `slot` on every target to the type `to`. The engine has no
/// patch for a paint's type, so the paint is removed and added again at the same place, as one
/// undo step.
pub(super) fn switch_type(
    tab: &mut Tab,
    ids: &[Guid],
    slot: PaintSlot,
    index: usize,
    current: &Val,
    to: &str,
) {
    let ops: Vec<EditOp> = ids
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
                    paint: spec_for(current, to),
                    index: Some(index),
                },
            ]
        })
        .collect();
    let _ = apply_tab_ops_ui(tab, &ops, Some("Change fill type"), None);
}

/// A strip showing the gradient's colours along its length (the stops, left to right).
fn preview(ui: &mut Ui, stops: &[(f64, [u8; 4])]) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
    let mut sorted = stops.to_vec();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (Some(first), Some(last)) = (sorted.first().copied(), sorted.last().copied()) else {
        return;
    };
    // Hold the end colours out to the edges.
    let mut points = vec![(0.0, first.1)];
    points.extend(sorted.iter().copied());
    points.push((1.0, last.1));
    let mut mesh = Mesh::default();
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let x = |p: f64| rect.left() + rect.width() * p.clamp(0.0, 1.0) as f32;
        let colour = |c: [u8; 4]| Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]);
        let (x0, x1) = (x(a.0), x(b.0));
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(pos2(x0, rect.top()), colour(a.1));
        mesh.colored_vertex(pos2(x0, rect.bottom()), colour(a.1));
        mesh.colored_vertex(pos2(x1, rect.top()), colour(b.1));
        mesh.colored_vertex(pos2(x1, rect.bottom()), colour(b.1));
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 2, i + 3);
    }
    ui.painter().add(Shape::mesh(mesh));
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, theme::of(ui).separator),
        StrokeKind::Inside,
    );
}

/// The gradient's stops, its add and remove buttons, and its handles. Returns the patch for the
/// first edit made this frame and the undo key that coalesces its drags.
pub(super) fn editor(
    ui: &mut Ui,
    label: &str,
    gradient: &Gradient,
    revision: u64,
) -> Option<(PaintPatch, String)> {
    preview(ui, &gradient.stops);
    let mut stops = gradient.stops.clone();
    let mut stops_key: Option<String> = None;
    let mut remove = None;
    let mut add = false;
    for i in 0..stops.len() {
        let name = format!("{label} stop {}", i + 1);
        let rgba = stops[i].1;
        ui.horizontal(|ui| {
            // Tight spacing: hex, opacity, position and remove share one row.
            ui.spacing_mut().item_spacing.x = 4.0;
            let colour_w = ui.available_width() - 44.0 - kit::SMALL_H - 4.0 - 4.0 * 2.0;
            let change = ui
                .allocate_ui(vec2(colour_w.max(100.0), kit::FIELD_H), |ui| {
                    colour_row(ui, &name, rgba, revision)
                })
                .inner;
            match change {
                Some(ColourChange::Hex(hex)) => {
                    stops[i].1 = with_hex(&hex, rgba[3]);
                    stops_key.get_or_insert(format!("design:{label}:stops"));
                }
                Some(ColourChange::Opacity(o)) => {
                    stops[i].1[3] = (o * 255.0).round() as u8;
                    stops_key.get_or_insert(format!("design:{label}:stops"));
                }
                None => {}
            }
            // The position along the gradient, in percent: the bare number after the opacity.
            let at = ui
                .allocate_ui(vec2(44.0, kit::FIELD_H), |ui| {
                    num_field(
                        ui,
                        "",
                        &format!("{name} position"),
                        Some((stops[i].0 * 100.0).round()),
                        1.0,
                        34.0,
                    )
                })
                .inner;
            if let Some(v) = at {
                stops[i].0 = (v / 100.0).clamp(0.0, 1.0);
                stops_key.get_or_insert(format!("design:{label}:stops"));
            }
            let enabled = stops.len() > 2;
            let r = ui
                .add_enabled_ui(enabled, |ui| {
                    kit::icon_action_small(ui, Icon::Minus, &format!("Remove {name}"))
                })
                .inner;
            if r.clicked() {
                remove = Some(i);
            }
        });
    }
    ui.horizontal(|ui| {
        if kit::icon_action_small(ui, Icon::Plus, &format!("Add {label} stop")).clicked()
            && stops.len() < MAX_STOPS
        {
            add = true;
        }
    });
    if let Some(i) = remove {
        stops.remove(i);
        stops_key.get_or_insert(format!("design:{label}:stops"));
    }
    if add {
        // A new stop halfway along, in the colour of the stop nearest to it.
        let nearest = stops
            .iter()
            .min_by(|a, b| (a.0 - 0.5).abs().total_cmp(&(b.0 - 0.5).abs()))
            .map_or([0, 0, 0, 255], |s| s.1);
        stops.push((0.5, nearest));
        stops_key.get_or_insert(format!("design:{label}:stops"));
    }
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut handles = [gradient.from, gradient.to];
    let mut handles_changed = false;
    for (which, point) in [(0usize, "start"), (1, "end")] {
        let faint = theme::of(ui).text_faint;
        ui.label(
            egui::RichText::new(if which == 0 {
                "Start point"
            } else {
                "End point"
            })
            .size(11.5)
            .color(faint),
        );
        ui.columns(2, |cols| {
            let x = num_field(
                &mut cols[0],
                "X",
                &format!("{label} {point} X"),
                Some(handles[which][0]),
                0.01,
                60.0,
            );
            let y = num_field(
                &mut cols[1],
                "Y",
                &format!("{label} {point} Y"),
                Some(handles[which][1]),
                0.01,
                60.0,
            );
            if let Some(v) = x {
                handles[which][0] = v;
                handles_changed = true;
            }
            if let Some(v) = y {
                handles[which][1] = v;
                handles_changed = true;
            }
        });
    }

    let mut patch = PaintPatch::default();
    let mut key = None;
    if stops_key.is_some() {
        patch.stops = Some(stop_specs(&stops));
        key = stops_key;
    }
    if handles_changed {
        patch.handles = Some(handles);
        key.get_or_insert(format!("design:{label}:handles"));
    }
    key.map(|k| (patch, k))
}

/// The scale modes an image paint can take, as `(option key, label, engine value)`.
const IMAGE_SCALES: [(&str, &str, ImageScale); 4] = [
    ("fill", "Fill", ImageScale::Fill),
    ("fit", "Fit", ImageScale::Fit),
    ("crop", "Crop", ImageScale::Crop),
    ("tile", "Tile", ImageScale::Tile),
];

/// An image paint's scale mode and rotation. Returns the patch for the edit made this frame and
/// its undo key; `None` for other paints or when nothing changed.
pub(super) fn image_editor(ui: &mut Ui, label: &str, paint: &Val) -> Option<(PaintPatch, String)> {
    if paint.text("type") != Some("IMAGE") {
        return None;
    }
    let stored = match paint.text("imageScaleMode") {
        Some("FIT") => "fit",
        Some("STRETCH") => "crop",
        Some("TILE") => "tile",
        _ => "fill",
    };
    let shown = IMAGE_SCALES
        .iter()
        .find(|(k, _, _)| *k == stored)
        .map_or("Fill", |(_, l, _)| *l);
    let options: Vec<(String, String)> = IMAGE_SCALES
        .iter()
        .map(|(k, l, _)| (k.to_string(), l.to_string()))
        .collect();
    let current = stored.to_string();
    let mut out = None;
    ui.horizontal(|ui| {
        let gap = ui.spacing().item_spacing.x;
        let width = ui.available_width() - 56.0 - gap;
        ui.allocate_ui(vec2(width.max(60.0), kit::FIELD_H), |ui| {
            if let Some(key) = kit::select(
                ui,
                &format!("{label} image scale"),
                shown,
                Some(&current),
                &options,
                None,
            ) && let Some((_, _, scale)) = IMAGE_SCALES.iter().find(|(k, _, _)| *k == key)
            {
                out = Some((
                    PaintPatch {
                        scale: Some(*scale),
                        ..Default::default()
                    },
                    format!("design:{label}:scale"),
                ));
            }
        });
        ui.allocate_ui(vec2(56.0, kit::FIELD_H), |ui| {
            let turn = paint.num("rotation").map_or(0.0, f64::from);
            if let Some(v) = num_field(ui, "↻", &format!("{label} rotation"), Some(turn), 1.0, 40.0)
            {
                out = Some((
                    PaintPatch {
                        rotation: Some(v),
                        ..Default::default()
                    },
                    format!("design:{label}:rotation"),
                ));
            }
        });
    });
    out
}
