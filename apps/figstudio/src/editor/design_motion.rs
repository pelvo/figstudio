//! Edit the original keyframes of a selected layer. Playback values include offsets and
//! multipliers, so writing resolved values from the Motion summary would apply them twice.

use egui::Ui;
use figstudio_fig::edit::{EditOp, keyframes};
use figstudio_fig::{Guid, Node, Val};

use super::{apply_tab_ops_ui, widgets::num_field};
use crate::{icons::Icon, inspect::field_label, kit, tab::Tab};

const CURVES: [(&str, [f64; 4]); 4] = [
    ("Linear", [0., 0., 1., 1.]),
    ("Ease in", [0.42, 0., 1., 1.]),
    ("Ease out", [0., 0., 0.58, 1.]),
    ("Ease in and out", [0.42, 0., 0.58, 1.]),
];

pub(crate) fn section(ui: &mut Ui, tab: &mut Tab, node: &Node) {
    if !tab.also.is_empty() || node.data.flag("locked") == Some(true) {
        return;
    }
    let tracks = keyframes::numeric_tracks(&node.data);
    let points = keyframes::tracks_of_type(&node.data, "VECTOR");
    let addable = keyframes::addable_motion_properties(&tab.doc, node.id);
    if tracks.is_empty() && points.is_empty() && addable.is_empty() {
        return;
    }
    let mut edit = None;
    kit::card_with(ui, "Keyframes", None, true, false, |ui| {
        for (field, track) in tracks {
            let Ok(keys) = keyframes::keyframes_by_time(&tab.doc, track) else {
                continue;
            };
            let name = field_label(field);
            ui.push_id((node.id, track), |ui| {
                ui.horizontal(|ui| {
                    ui.strong(&name);
                    if let Some(op) = insertion(track, &keys)
                        && kit::icon_action_small(ui, Icon::Plus, &format!("Add {name} keyframe"))
                            .on_hover_text("Insert halfway through the longest interval")
                            .clicked()
                    {
                        edit = Some((op, "Add keyframe"));
                    }
                });
                for (index, &(time, key)) in keys.iter().enumerate() {
                    let Some(value) = numeric_value(key) else {
                        continue;
                    };
                    let label = format!("{name} key {}", index + 1);
                    ui.push_id(key.id, |ui| {
                        ui.columns(2, |cols| {
                            if let Some(ms) = num_field(
                                &mut cols[0],
                                "ms",
                                &format!("{label} time"),
                                Some(time as f64 / 1000.),
                                1.,
                                55.,
                            ) {
                                edit = Some((
                                    EditOp::MoveKeyframe {
                                        track,
                                        time_us: time,
                                        new_time_us: (ms * 1000.).round() as i64,
                                    },
                                    "Move keyframe",
                                ));
                            }
                            if let Some(value) = num_field(
                                &mut cols[1],
                                "Value",
                                &format!("{label} value"),
                                Some(value),
                                0.1,
                                55.,
                            ) {
                                edit = Some((
                                    EditOp::SetKeyframe {
                                        track,
                                        time_us: time,
                                        value,
                                        easing: None,
                                    },
                                    "Keyframe value",
                                ));
                            }
                        });
                        ui.horizontal(|ui| {
                            let width =
                                ui.available_width() - kit::SMALL_H - ui.spacing().item_spacing.x;
                            let curve = curve_name(&key.data);
                            let options = CURVES.map(|(label, points)| (points, label.to_owned()));
                            if let Some(points) = kit::select(
                                ui,
                                &format!("{label} easing"),
                                curve,
                                None,
                                &options,
                                Some(width),
                            ) {
                                edit = Some((
                                    EditOp::SetKeyframe {
                                        track,
                                        time_us: time,
                                        value,
                                        easing: Some(points),
                                    },
                                    "Keyframe easing",
                                ));
                            }
                            if keys.len() > 1
                                && kit::icon_action_small(
                                    ui,
                                    Icon::Minus,
                                    &format!("Remove {label}"),
                                )
                                .clicked()
                            {
                                edit = Some((
                                    EditOp::DeleteKeyframe {
                                        track,
                                        time_us: time,
                                    },
                                    "Remove keyframe",
                                ));
                            }
                        });
                    });
                }
            });
        }
        for (field, track) in points {
            let Ok(keys) = keyframes::keyframes_by_time(&tab.doc, track) else {
                continue;
            };
            let name = field_label(field);
            ui.push_id((node.id, track), |ui| {
                ui.horizontal(|ui| {
                    ui.strong(&name);
                    if let Some(op) = vector_insertion(track, &keys)
                        && kit::icon_action_small(ui, Icon::Plus, &format!("Add {name} keyframe"))
                            .on_hover_text("Insert halfway through the longest interval")
                            .clicked()
                    {
                        edit = Some((op, "Add keyframe"));
                    }
                });
                for (index, &(time, key)) in keys.iter().enumerate() {
                    let Some([x, y]) = point_value(key) else {
                        continue;
                    };
                    let label = format!("{name} key {}", index + 1);
                    ui.push_id(key.id, |ui| {
                        ui.columns(3, |cols| {
                            if let Some(ms) = num_field(
                                &mut cols[0],
                                "ms",
                                &format!("{label} time"),
                                Some(time as f64 / 1000.),
                                1.,
                                55.,
                            ) {
                                edit = Some((
                                    EditOp::MoveKeyframe {
                                        track,
                                        time_us: time,
                                        new_time_us: (ms * 1000.).round() as i64,
                                    },
                                    "Move keyframe",
                                ));
                            }
                            for (col, axis, v, other) in [(1, "x", x, y), (2, "y", y, x)] {
                                if let Some(new) = num_field(
                                    &mut cols[col],
                                    &axis.to_uppercase(),
                                    &format!("{label} {axis}"),
                                    Some(v),
                                    0.01,
                                    55.,
                                ) {
                                    let (x, y) = if col == 1 { (new, other) } else { (other, new) };
                                    edit = Some((
                                        EditOp::SetKeyframeVector {
                                            track,
                                            time_us: time,
                                            x,
                                            y,
                                        },
                                        "Keyframe value",
                                    ));
                                }
                            }
                        });
                        if keys.len() > 1
                            && kit::icon_action_small(ui, Icon::Minus, &format!("Remove {label}"))
                                .clicked()
                        {
                            edit = Some((
                                EditOp::DeleteKeyframe {
                                    track,
                                    time_us: time,
                                },
                                "Remove keyframe",
                            ));
                        }
                    });
                }
            });
        }
        if !addable.is_empty() {
            let options: Vec<(&'static str, String)> = addable
                .into_iter()
                .map(|property| (property, field_label(property)))
                .collect();
            if let Some(property) = kit::select(ui, "Add track", "Add track", None, &options, None)
            {
                edit = Some((
                    EditOp::CreateMotionTrack {
                        layer: node.id,
                        property: property.to_owned(),
                    },
                    "Add track",
                ));
            }
        }
    });
    if let Some((op, label)) = edit {
        let _ = apply_tab_ops_ui(tab, &[op], Some(label), None);
    }
}

fn numeric_value(node: &Node) -> Option<f64> {
    let value = node.data.get("keyframeValue")?;
    if value.text("valueType") != Some("FLOAT") {
        return None;
    }
    value.get("value")?.num("floatValue").map(f64::from)
}

fn point_value(node: &Node) -> Option<[f64; 2]> {
    let value = node.data.get("keyframeValue")?;
    if value.text("valueType") != Some("VECTOR") {
        return None;
    }
    let p = value.path(&["value", "vectorValue"])?;
    Some([f64::from(p.num("x")?), f64::from(p.num("y")?)])
}

fn curve_name(data: &Val) -> &'static str {
    let Some(curve) = data.path(&["easingData", "easingValue", "bezierEasing"]) else {
        return if data
            .path(&["easingData", "easingType"])
            .and_then(Val::as_str)
            == Some("SPRING")
        {
            "Spring"
        } else {
            "Original easing"
        };
    };
    let handles = ["p1x", "p1y", "p2x", "p2y"].map(|key| curve.num(key).unwrap_or_default());
    CURVES
        .iter()
        .find(|(_, points)| points.map(|v| v as f32) == handles)
        .map_or("Custom curve", |(name, _)| *name)
}

fn insertion(track: Guid, keys: &[(i64, &Node)]) -> Option<EditOp> {
    let time_us = insertion_time(keys)?;
    let [value] = insertion_value::<1>(keys, time_us, |key| numeric_value(key).map(|v| [v]))?;
    Some(EditOp::SetKeyframe {
        track,
        time_us,
        value,
        easing: Some(CURVES[0].1),
    })
}

fn vector_insertion(track: Guid, keys: &[(i64, &Node)]) -> Option<EditOp> {
    let time_us = insertion_time(keys)?;
    let [x, y] = insertion_value::<2>(keys, time_us, point_value)?;
    Some(EditOp::InsertKeyframeVector {
        track,
        time_us,
        x,
        y,
    })
}

/// The middle of the longest interval, or a point 100 ms in (or at 0) beside a lone key.
fn insertion_time(keys: &[(i64, &Node)]) -> Option<i64> {
    if let [(time, _)] = keys {
        return Some(if *time > 0 { 0 } else { 100_000 });
    }
    let pair = keys
        .windows(2)
        .max_by_key(|pair| pair[1].0.saturating_sub(pair[0].0))?;
    let [(start, _), (end, _)] = *pair else {
        return None;
    };
    let mid = start.midpoint(end);
    (mid > start && mid < end).then_some(mid)
}

/// The value a key added at `time_us` starts with: a lone key's own value, else the midpoint of
/// the keys either side of `time_us`.
fn insertion_value<const N: usize>(
    keys: &[(i64, &Node)],
    time_us: i64,
    point: fn(&Node) -> Option<[f64; N]>,
) -> Option<[f64; N]> {
    if let [(_, key)] = keys {
        return point(key);
    }
    let before = keys.iter().rev().find(|(t, _)| *t < time_us)?.1;
    let after = keys.iter().find(|(t, _)| *t > time_us)?.1;
    let (a, b) = (point(before)?, point(after)?);
    Some(std::array::from_fn(|i| a[i].midpoint(b[i])))
}
