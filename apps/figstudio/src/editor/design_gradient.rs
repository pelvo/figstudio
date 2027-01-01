//! Paint types in the Design panel: a fill or stroke is solid or a gradient, and a gradient
//! shows its kind, its stops (colour and position) and its handles in the layer's unit square.
//! The engine stores a gradient as `stops` and a `transform`; this module reads both back and
//! writes them through `PaintSpec` and `PaintPatch`.

use egui::{Color32, CornerRadius, Mesh, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};
use figstudio_fig::edit::{
    EditOp, GradientHandle, GradientKind, HandleMove, ImageScale, PaintPatch, PaintSlot, PaintSpec,
    StopSpec,
};
use figstudio_fig::{Guid, Val};
use figstudio_render::geom::affine;
use figstudio_render::kurbo::Point;
use std::collections::BTreeMap;

use crate::icons::Icon;
use crate::kit;
use crate::tab::Tab;
use crate::theme;

use super::apply_tab_ops_ui;
use super::image_edit;
use super::widgets::{ColourChange, colour_row, num_field, rgba_of};

/// The paint types a fill or stroke can switch between, as `(stored type, label)`.
pub(super) const TYPES: [(&str, &str); 7] = [
    ("SOLID", "Solid"),
    ("GRADIENT_LINEAR", "Linear gradient"),
    ("GRADIENT_RADIAL", "Radial gradient"),
    ("GRADIENT_ANGULAR", "Angular gradient"),
    ("GRADIENT_DIAMOND", "Diamond gradient"),
    ("IMAGE", "Image…"),
    ("PATTERN", "Pattern…"),
];

/// Most stops a gradient is given in the panel.
const MAX_STOPS: usize = 16;

/// A gradient as the panel reads it: each stop's position and colour (with alpha), and its handles.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Gradient {
    pub stops: Vec<(f64, [u8; 4])>,
    /// The colour variable each stop is bound to, by stop index (`stopsVar`); `None` when unbound.
    pub stop_vars: Vec<Option<Guid>>,
    pub handles: Handles,
}

/// A gradient's handles in the layer's unit square.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Handles {
    /// Linear and diamond gradients: the start and the end of the gradient.
    Endpoints { start: [f64; 2], end: [f64; 2] },
    /// Radial and angular gradients: the centre, and the rim point one radius out along each of
    /// the gradient's own axes.
    Radial {
        centre: [f64; 2],
        rim_x: [f64; 2],
        rim_y: [f64; 2],
    },
}

/// One handle of a gradient, as the canvas and the panel address it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GradientPoint {
    Start,
    End,
    Centre,
    RimX,
    RimY,
}

impl Handles {
    /// Each handle with its point, in the order the panel lists them.
    pub fn points(&self) -> Vec<(GradientPoint, [f64; 2])> {
        match *self {
            Handles::Endpoints { start, end } => {
                vec![(GradientPoint::Start, start), (GradientPoint::End, end)]
            }
            Handles::Radial {
                centre,
                rim_x,
                rim_y,
            } => vec![
                (GradientPoint::Centre, centre),
                (GradientPoint::RimX, rim_x),
                (GradientPoint::RimY, rim_y),
            ],
        }
    }

    /// The `(from, to)` pair the two-point gradient kinds take: the start and end, or for a
    /// radial one the ends of its x axis.
    pub fn endpoints(&self) -> ([f64; 2], [f64; 2]) {
        match *self {
            Handles::Endpoints { start, end } => (start, end),
            Handles::Radial { centre, rim_x, .. } => (
                [2.0 * centre[0] - rim_x[0], 2.0 * centre[1] - rim_x[1]],
                rim_x,
            ),
        }
    }

    /// The patch that moves `point` to `to`, with the other handles where they are. `None` when
    /// the move leaves nothing to draw (coincident endpoints, or radial axes on one line) or the
    /// point is not this gradient's.
    pub fn move_patch(&self, point: GradientPoint, to: [f64; 2]) -> Option<PaintPatch> {
        match (*self, point) {
            (Handles::Endpoints { end, .. }, GradientPoint::Start) => (distance(to, end) >= 1e-6)
                .then(|| PaintPatch {
                    handles: Some([to, end]),
                    ..Default::default()
                }),
            (Handles::Endpoints { start, .. }, GradientPoint::End) => (distance(start, to) >= 1e-6)
                .then(|| PaintPatch {
                    handles: Some([start, to]),
                    ..Default::default()
                }),
            (
                Handles::Radial {
                    centre,
                    rim_x,
                    rim_y,
                },
                GradientPoint::Centre | GradientPoint::RimX | GradientPoint::RimY,
            ) => {
                let (rim_x, rim_y, handle) = match point {
                    GradientPoint::RimX => (to, rim_y, GradientHandle::RimX),
                    GradientPoint::RimY => (rim_x, to, GradientHandle::RimY),
                    _ => (rim_x, rim_y, GradientHandle::Centre),
                };
                let ([ux, uy], [vx, vy]) = (
                    [rim_x[0] - centre[0], rim_x[1] - centre[1]],
                    [rim_y[0] - centre[0], rim_y[1] - centre[1]],
                );
                let collapsed = (ux * vy - uy * vx).abs() < 1e-9;
                (!collapsed).then(|| PaintPatch {
                    handle: Some(HandleMove { handle, to }),
                    ..Default::default()
                })
            }
            _ => None,
        }
    }
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Reads a gradient paint's stops and handles; `None` for any other paint.
pub(super) fn read(paint: &Val) -> Option<Gradient> {
    let handles = handles(paint)?;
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
    let stop_vars = paint
        .get("stopsVar")
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .map(|stop| {
            stop.path(&["colorVar", "value", "alias", "guid"])
                .and_then(Val::as_guid)
        })
        .collect();
    Some(Gradient {
        stops,
        stop_vars,
        handles,
    })
}

/// The canvas only needs the handles, even for a gradient with many stops.
pub(super) fn handles(paint: &Val) -> Option<Handles> {
    let kind = paint.text("type")?;
    if !kind.starts_with("GRADIENT_") {
        return None;
    }
    // The stored transform maps the layer's unit square into gradient space.
    let inverse = affine(paint.get("transform")).inverse();
    let at = |x: f64, y: f64| {
        let p = inverse * Point::new(x, y);
        [p.x, p.y]
    };
    let handles = if matches!(kind, "GRADIENT_RADIAL" | "GRADIENT_ANGULAR") {
        Handles::Radial {
            centre: at(0.5, 0.5),
            rim_x: at(1.0, 0.5),
            rim_y: at(0.5, 1.0),
        }
    } else {
        Handles::Endpoints {
            start: at(0.0, 0.5),
            end: at(1.0, 0.5),
        }
    };
    handles
        .points()
        .iter()
        .flat_map(|(_, p)| p)
        .all(|v| v.is_finite())
        .then_some(handles)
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
            from: None,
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
            stop_vars: Vec::new(),
            handles: Handles::Endpoints {
                start: [0.0, 0.5],
                end: [1.0, 0.5],
            },
        }
    });
    let (from, to_point) = gradient.handles.endpoints();
    PaintSpec::Gradient {
        kind: gradient_kind(to),
        stops: stop_specs(&gradient.stops),
        from: Some(from),
        to: Some(to_point),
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

/// Draws one gradient stop's variable control: the stop's index, its name and the colour variable
/// it is bound to.
pub(super) type StopBind<'a> = &'a mut dyn FnMut(&mut Ui, usize, &str, Option<Guid>);

/// The gradient's stops, its add and remove buttons, and its handles. Returns the patch for the
/// first edit made this frame and the undo key that coalesces its drags. `stop_bind`, when given,
/// draws each stop's variable control.
pub(super) fn editor(
    ui: &mut Ui,
    label: &str,
    gradient: &Gradient,
    revision: u64,
    mut stop_bind: Option<StopBind<'_>>,
) -> Option<(PaintPatch, String)> {
    preview(ui, &gradient.stops);
    let mut stops = gradient.stops.clone();
    // The index each stop had in `gradient`, so the engine moves its binding with it.
    let mut origins: Vec<Option<usize>> = (0..stops.len()).map(Some).collect();
    let mut stops_key: Option<String> = None;
    let mut remove = None;
    let mut add = false;
    for i in 0..stops.len() {
        let name = format!("{label} stop {}", i + 1);
        let rgba = stops[i].1;
        ui.horizontal(|ui| {
            // Tight spacing: hex, opacity, position and remove share one row.
            ui.spacing_mut().item_spacing.x = 4.0;
            let colour_w = ui.available_width() - 44.0 - kit::FIELD_H - kit::SMALL_H - 4.0 * 4.0;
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
            if let Some(bind) = stop_bind.as_deref_mut() {
                bind(ui, i, &name, gradient.stop_vars.get(i).copied().flatten());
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
        origins.remove(i);
        stops_key.get_or_insert(format!("design:{label}:stops"));
    }
    if add {
        // A new stop halfway along, in the colour of the stop nearest to it.
        let nearest = stops
            .iter()
            .min_by(|a, b| (a.0 - 0.5).abs().total_cmp(&(b.0 - 0.5).abs()))
            .map_or([0, 0, 0, 255], |s| s.1);
        stops.push((0.5, nearest));
        origins.push(None);
        stops_key.get_or_insert(format!("design:{label}:stops"));
    }
    let mut order: Vec<usize> = (0..stops.len()).collect();
    order.sort_by(|&a, &b| stops[a].0.total_cmp(&stops[b].0));
    origins = order.iter().map(|&i| origins[i]).collect();
    stops = order.iter().map(|&i| stops[i]).collect();

    let mut moved = None;
    for (point, at) in gradient.handles.points() {
        let (title, name) = match point {
            GradientPoint::Start => ("Start point", "start"),
            GradientPoint::End => ("End point", "end"),
            GradientPoint::Centre => ("Centre", "centre"),
            GradientPoint::RimX => ("Rim X", "rim x"),
            GradientPoint::RimY => ("Rim Y", "rim y"),
        };
        let faint = theme::of(ui).text_faint;
        ui.label(egui::RichText::new(title).size(11.5).color(faint));
        let mut to = at;
        let mut changed = false;
        ui.columns(2, |cols| {
            let x = num_field(
                &mut cols[0],
                "X",
                &format!("{label} {name} X"),
                Some(at[0]),
                0.01,
                60.0,
            );
            let y = num_field(
                &mut cols[1],
                "Y",
                &format!("{label} {name} Y"),
                Some(at[1]),
                0.01,
                60.0,
            );
            if let Some(v) = x {
                to[0] = v;
                changed = true;
            }
            if let Some(v) = y {
                to[1] = v;
                changed = true;
            }
        });
        if changed {
            moved = gradient.handles.move_patch(point, to);
        }
    }

    let mut patch = PaintPatch::default();
    let mut key = None;
    if stops_key.is_some() {
        patch.stops = Some(
            stop_specs(&stops)
                .into_iter()
                .zip(origins)
                .map(|(spec, from)| StopSpec { from, ..spec })
                .collect(),
        );
        key = stops_key;
    }
    if let Some(handle_patch) = moved {
        patch.handles = handle_patch.handles;
        patch.handle = handle_patch.handle;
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

/// The image adjustment labels map to Figma's `paintFilter` keys.
const IMAGE_FILTERS: [(&str, &str); 7] = [
    ("exposure", "Exposure"),
    ("contrast", "Contrast"),
    ("saturation", "Saturation"),
    ("temperature", "Temperature"),
    ("tint", "Tint"),
    ("highlights", "Highlights"),
    ("shadows", "Shadows"),
];

/// The default crop mapping: the image covers the frame with its aspect ratio preserved, centered.
pub(super) fn centered_crop(w: f64, h: f64, iw: f64, ih: f64) -> [[f64; 3]; 2] {
    let scale = (w / iw.max(1.0)).max(h / ih.max(1.0));
    let x = (w - iw * scale) * 0.5;
    let y = (h - ih * scale) * 0.5;
    [
        [w / (iw * scale), 0.0, -x / (iw * scale)],
        [0.0, h / (ih * scale), -y / (ih * scale)],
    ]
}

/// Current Figma image transform as six matrix coefficients; absent means identity.
pub(super) fn image_transform(paint: &Val) -> [[f64; 3]; 2] {
    let t = paint.get("transform");
    let n = |k: &str, default: f64| t.and_then(|v| v.num(k)).map_or(default, f64::from);
    [
        [n("m00", 1.0), n("m01", 0.0), n("m02", 0.0)],
        [n("m10", 0.0), n("m11", 1.0), n("m12", 0.0)],
    ]
}

/// Figma's image adjustment fields, using `saturation` as its display name for stored `vibrance`.
fn image_filters(paint: &Val) -> BTreeMap<String, f64> {
    let mut filters = BTreeMap::new();
    if let Some(filter) = paint.get("paintFilter") {
        for (key, _) in IMAGE_FILTERS {
            let stored = if key == "saturation" { "vibrance" } else { key };
            if let Some(value) = filter.get(stored).and_then(Val::as_f32) {
                filters.insert(key.to_owned(), f64::from(value).clamp(-1.0, 1.0));
            }
        }
    }
    filters
}

/// Image scale mode, crop reposition, rotation, tiling, and image adjustments. A crop transform
/// is only written when Crop is entered or the source is dragged.
pub(super) fn image_editor(
    ui: &mut Ui,
    tab: &mut Tab,
    ids: &[Guid],
    slot: PaintSlot,
    index: usize,
    label: &str,
    paint: &Val,
) -> Option<(PaintPatch, String)> {
    let bounds = ids.first().and_then(|id| {
        let node = tab.doc.node(*id)?;
        let (w, h) = figstudio_render::geom::size(&node.data);
        Some((w, h))
    });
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
    let mut scale_patch = None;
    ui.horizontal(|ui| {
        let gap = ui.spacing().item_spacing.x;
        let tile = stored == "tile";
        let width = ui.available_width() - 52.0 - if tile { 56.0 + gap } else { 0.0 } - gap;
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
                let image_transform = if key == "crop" && stored != "crop" {
                    bounds.map(|(w, h)| {
                        centered_crop(
                            w,
                            h,
                            f64::from(paint.num("originalImageWidth").unwrap_or(w as f32)),
                            f64::from(paint.num("originalImageHeight").unwrap_or(h as f32)),
                        )
                    })
                } else {
                    None
                };
                scale_patch = Some((*scale, image_transform));
            }
        });
        if tile {
            let scale = f64::from(paint.num("scale").unwrap_or(1.0));
            if let Some(v) = ui
                .allocate_ui(vec2(56.0, kit::FIELD_H), |ui| {
                    num_field(
                        ui,
                        "Tile",
                        &format!("{label} tile size"),
                        Some((scale * 100.0).round()),
                        1.0,
                        40.0,
                    )
                })
                .inner
            {
                out = Some((
                    PaintPatch {
                        tile_scale: Some((v / 100.0).max(0.01)),
                        ..Default::default()
                    },
                    format!("design:{label}:tile-scale"),
                ));
            }
        } else {
            let rotation = f64::from(paint.num("rotation").unwrap_or(0.0));
            if let Some(v) = ui
                .allocate_ui(vec2(56.0, kit::FIELD_H), |ui| {
                    num_field(
                        ui,
                        "↻",
                        &format!("{label} rotation"),
                        Some(rotation),
                        1.0,
                        40.0,
                    )
                })
                .inner
            {
                out = Some((
                    PaintPatch {
                        rotation: Some(v),
                        ..Default::default()
                    },
                    format!("design:{label}:rotation"),
                ));
            }
        }
    });
    if let Some((scale, image_transform)) = scale_patch {
        if scale != ImageScale::Crop {
            tab.image_crop = None;
            tab.image_edit = None;
        }
        out = Some((
            PaintPatch {
                scale: Some(scale),
                image_transform,
                ..Default::default()
            },
            format!("design:{label}:scale"),
        ));
    }
    if stored == "crop"
        && let [id] = ids
        && let Some(node) = tab.doc.node(*id)
        && node.data.flag("locked") != Some(true)
    {
        let key = (*id, slot, index);
        let mut on = tab.image_crop == Some(key);
        if kit::switch(
            ui,
            &format!("Edit {} crop on canvas", label.to_lowercase()),
            &mut on,
        )
        .changed()
        {
            tab.image_crop = on.then_some(key);
            if on {
                tab.gradient = None;
                tab.image_edit = None;
            }
        }
    }
    if slot == PaintSlot::Fill
        && let [id] = ids
        && tab
            .doc
            .node(*id)
            .and_then(|node| image_edit::editable_index(&node.data))
            == Some(index)
        && ui.button("Edit image").clicked()
    {
        tab.image_edit = Some((*id, slot, index));
        tab.image_crop = None;
        tab.gradient = None;
    }

    // Seven Figma image adjustments. Update only the touched filter key so unfamiliar fields
    // survive older figstudio versions editing a newer file.
    let filters = image_filters(paint);
    kit::card_with(
        ui,
        "Image adjustments",
        None,
        true,
        filters.values().any(|v| v.abs() > f64::EPSILON),
        |ui| {
            for (key, title) in IMAGE_FILTERS {
                let value = filters.get(key).copied().unwrap_or(0.0);
                ui.horizontal(|ui| {
                    let width = ui.available_width() - 46.0;
                    ui.label(title);
                    if let Some(v) = kit::slider(
                        ui,
                        &format!("{label} {title}"),
                        (value * 100.0).round(),
                        -100.0,
                        100.0,
                        width.max(45.0),
                    ) {
                        out = Some((
                            PaintPatch {
                                filter_updates: Some(BTreeMap::from([(
                                    key.to_owned(),
                                    Some(v / 100.0),
                                )])),
                                ..Default::default()
                            },
                            format!("design:{label}:filter:{key}"),
                        ));
                    }
                });
            }
        },
    );
    out
}

#[cfg(test)]
#[path = "design_gradient_tests.rs"]
mod tests;
