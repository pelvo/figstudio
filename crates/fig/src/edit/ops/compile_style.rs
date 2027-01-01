//! Paint, stroke and effect [`EditOp`]s: fill and stroke lists, stroke style, effect lists.

use crate::edit::Txn;
use crate::edit::specs::{EffectSpec, PaintSlot, PaintSpec, validate_pattern_source};
use crate::{Document, FigError, Guid, Obj, Val, intern};

use super::EditOp;
use super::compile_tree::ensure_exists;

/// Stored outlines of strokes bound to this brush were drawn with its old settings.
fn unset_bound_outlines(doc: &Document, txn: &mut Txn, brush: Guid) {
    for node in &doc.nodes {
        let bound = node.data.get("strokeBrushGuid").and_then(Val::as_guid) == Some(brush);
        if bound && node.data.get("strokeGeometry").is_some() {
            txn.modify(node.id, Obj::new(), vec!["strokeGeometry".to_string()]);
        }
    }
}

pub(super) fn compile_style_op(
    doc: &Document,
    txn: &mut Txn,
    op: &EditOp,
    layout_touched: &mut Vec<Guid>,
) -> Result<(), FigError> {
    match op {
        EditOp::SetPaints {
            target,
            slot,
            paints,
        } => {
            for paint in paints {
                if let PaintSpec::Pattern { source, .. } = paint {
                    validate_pattern_source(doc, *source, Some(*target))?;
                }
            }
            let list = paints
                .iter()
                .map(|paint| paint.to_val_for_doc(doc))
                .collect::<Result<Vec<_>, _>>()?;
            edit_paints(doc, txn, *target, *slot, |l| {
                *l = list;
                Ok(())
            })?;
        }
        EditOp::AddPaint {
            target,
            slot,
            paint,
            index,
        } => {
            if let PaintSpec::Pattern { source, .. } = paint {
                validate_pattern_source(doc, *source, Some(*target))?;
            }
            let v = paint.to_val_for_doc(doc)?;
            edit_paints(doc, txn, *target, *slot, |l| {
                let at = index.unwrap_or(l.len());
                check_insert(at, l.len())?;
                l.insert(at, v);
                Ok(())
            })?;
        }
        EditOp::UpdatePaint {
            target,
            slot,
            index,
            patch,
        } => {
            if let Some(source) = patch.source {
                validate_pattern_source(doc, source, Some(*target))?;
            }
            edit_paints(doc, txn, *target, *slot, |l| patch.apply(item(l, *index)?))?
        }
        EditOp::SetShaderFillColor {
            target,
            index,
            prop,
            hex,
            opacity,
        } => {
            if hex.is_none() && opacity.is_none() {
                return Err(FigError::malformed(
                    "a shader color edit needs RGB or opacity",
                ));
            }
            edit_paints(doc, txn, *target, PaintSlot::Fill, |list| {
                let paint = item(list, *index)?;
                let parameter = crate::edit::component_props::shader_fill_colors(doc, paint)
                    .into_iter()
                    .find(|p| p.prop == *prop)
                    .ok_or_else(|| {
                        FigError::malformed("expected a unique literal shader fill color")
                    })?;
                let Some(Val::Arr(values)) = paint.get_mut("componentPropAssignments") else {
                    return Err(FigError::malformed("missing shader assignments"));
                };
                let color = values
                    .get_mut(parameter.assignment)
                    .and_then(|v| v.get_mut("varValue"))
                    .and_then(|v| v.get_mut("value"))
                    .and_then(|v| v.get_mut("colorValue"))
                    .ok_or_else(|| FigError::malformed("missing shader color"))?;
                if let Some(hex) = hex {
                    if hex.trim().trim_start_matches('#').len() != 6 {
                        return Err(FigError::malformed("expected #RRGGBB for shader color"));
                    }
                    let rgb = crate::edit::specs::color_val(hex)?;
                    for k in ["r", "g", "b"] {
                        if let Some(v) = rgb.get(k) {
                            color.set(k, v.clone());
                        }
                    }
                }
                if let Some(alpha) = opacity {
                    if !(0.0..=1.0).contains(alpha) {
                        return Err(FigError::malformed(
                            "shader opacity must be between 0 and 1",
                        ));
                    }
                    color.set("a", Val::Float(*alpha));
                }
                Ok(())
            })?;
        }
        EditOp::SetShaderFillNumber {
            target,
            index,
            prop,
            value,
        } => edit_paints(doc, txn, *target, PaintSlot::Fill, |list| {
            let paint = item(list, *index)?;
            let parameter = crate::edit::component_props::shader_fill_numbers(doc, paint)
                .into_iter()
                .find(|p| p.prop == *prop)
                .ok_or_else(|| {
                    FigError::malformed("expected a unique literal shader fill slider number")
                })?;
            // Validate the caller's number before narrowing; rounding must not admit out-of-range values.
            if !value.is_finite()
                || *value < f64::from(parameter.min)
                || *value > f64::from(parameter.max)
            {
                return Err(FigError::malformed(format!(
                    "shader number must be between {} and {}",
                    parameter.min, parameter.max
                )));
            }
            let Some(Val::Arr(values)) = paint.get_mut("componentPropAssignments") else {
                return Err(FigError::malformed("missing shader assignments"));
            };
            values
                .get_mut(parameter.assignment)
                .and_then(|v| v.get_mut("varValue"))
                .and_then(|v| v.get_mut("value"))
                .ok_or_else(|| FigError::malformed("missing shader number"))?
                .set("floatValue", Val::Float(f64::from(*value as f32)));
            Ok(())
        })?,
        EditOp::SetShaderFillCirclePoint {
            target,
            index,
            prop,
            center_x,
            center_y,
            radius,
            angle,
        } => edit_paints(doc, txn, *target, PaintSlot::Fill, |list| {
            let paint = item(list, *index)?;
            let parameter = crate::edit::component_props::shader_fill_circle_points(doc, paint)
                .into_iter()
                .find(|p| p.prop == *prop)
                .ok_or_else(|| {
                    FigError::malformed("expected a unique literal shader fill circle point")
                })?;
            // Check every number as the caller gave it, before narrowing to f32.
            let fits = |v: f64| v.is_finite() && (v as f32).is_finite();
            if ![center_x, center_y, radius, angle]
                .into_iter()
                .all(|v| fits(*v))
            {
                return Err(FigError::malformed("shader point values must be finite"));
            }
            let below = parameter.min_radius.is_some_and(|m| *radius < f64::from(m));
            let above = parameter.max_radius.is_some_and(|m| *radius > f64::from(m));
            if below || above {
                return Err(FigError::malformed(format!(
                    "shader point radius must be between {} and {}",
                    parameter
                        .min_radius
                        .map_or("-inf".into(), |v| v.to_string()),
                    parameter.max_radius.map_or("inf".into(), |v| v.to_string())
                )));
            }
            let Some(Val::Arr(values)) = paint.get_mut("componentPropAssignments") else {
                return Err(FigError::malformed("missing shader assignments"));
            };
            let point = values
                .get_mut(parameter.assignment)
                .and_then(|v| v.get_mut("varValue"))
                .and_then(|v| v.get_mut("value"))
                .and_then(|v| v.get_mut("circlePointValue"))
                .ok_or_else(|| FigError::malformed("missing shader point"))?;
            let narrow = |v: f64| Val::Float(f64::from(v as f32));
            point.set("radius", narrow(*radius));
            point.set("angle", narrow(*angle));
            let center = point
                .get_mut("center")
                .ok_or_else(|| FigError::malformed("missing shader point center"))?;
            center.set("x", narrow(*center_x));
            center.set("y", narrow(*center_y));
            Ok(())
        })?,
        EditOp::SetShaderFillSelect {
            target,
            index,
            prop,
            value,
        } => edit_paints(doc, txn, *target, PaintSlot::Fill, |list| {
            let paint = item(list, *index)?;
            let parameter = crate::edit::component_props::shader_fill_selects(doc, paint)
                .into_iter()
                .find(|p| p.prop == *prop)
                .ok_or_else(|| {
                    FigError::malformed("expected a unique literal shader fill select")
                })?;
            // Only an option's exact stored number is a choice; no rounding to the nearest.
            let chosen = parameter
                .options
                .iter()
                .find(|o| f64::from(o.value) == *value)
                .ok_or_else(|| {
                    FigError::malformed("shader select value is not one of its options")
                })?;
            let Some(Val::Arr(values)) = paint.get_mut("componentPropAssignments") else {
                return Err(FigError::malformed("missing shader assignments"));
            };
            values
                .get_mut(parameter.assignment)
                .and_then(|v| v.get_mut("varValue"))
                .and_then(|v| v.get_mut("value"))
                .ok_or_else(|| FigError::malformed("missing shader select"))?
                .set("floatValue", Val::Float(f64::from(chosen.value)));
            Ok(())
        })?,
        EditOp::RemovePaint {
            target,
            slot,
            index,
        } => edit_paints(doc, txn, *target, *slot, |l| {
            item(l, *index)?;
            l.remove(*index);
            Ok(())
        })?,
        EditOp::MovePaint {
            target,
            slot,
            from,
            to,
        } => edit_paints(doc, txn, *target, *slot, |l| move_item(l, *from, *to))?,
        EditOp::SetStrokeBrush { target, brush_guid } => {
            let node = ensure_exists(doc, *target)?;
            if !matches!(node.kind.as_str(), "LINE" | "VECTOR") {
                return Err(FigError::malformed(format!(
                    "stroke brush target {target} must be an open LINE or VECTOR"
                )));
            }
            if node.kind == "VECTOR" {
                let network = node
                    .data
                    .path(&["vectorData", "vectorNetworkBlob"])
                    .and_then(Val::as_u32)
                    .and_then(|index| doc.blobs.get(index as usize))
                    .and_then(|blob| crate::edit::vector_net::decode_vector_network(blob))
                    .ok_or_else(|| {
                        FigError::malformed(format!("VECTOR {target} has no valid vector network"))
                    })?;
                let mut degree = vec![0_u8; network.vertices.len()];
                for segment in &network.segments {
                    degree[segment.start as usize] =
                        degree[segment.start as usize].saturating_add(1);
                    degree[segment.end as usize] = degree[segment.end as usize].saturating_add(1);
                }
                if !degree.contains(&1) {
                    return Err(FigError::malformed(format!(
                        "stroke brush target VECTOR {target} must have an open endpoint"
                    )));
                }
            }
            let mut set = Obj::new();
            let mut unset = Vec::new();
            if let Some(brush_guid) = brush_guid {
                let Some(brush) = doc.node(*brush_guid) else {
                    return Err(FigError::malformed(format!(
                        "missing BRUSH node {brush_guid}"
                    )));
                };
                if brush.kind != "BRUSH" {
                    return Err(FigError::malformed(format!(
                        "stroke brush {brush_guid} must reference a BRUSH"
                    )));
                }
                set.insert("strokeBrushGuid", Val::Guid(*brush_guid));
            } else {
                unset.push("strokeBrushGuid".to_string());
            }
            if node.data.get("strokeGeometry").is_some() {
                unset.push("strokeGeometry".into());
            }
            txn.modify(*target, set, unset);
        }
        EditOp::SetBrushType { target, brush_type } => {
            let node = ensure_exists(doc, *target)?;
            if node.kind != "BRUSH" {
                return Err(FigError::malformed(format!(
                    "brush type target {target} must be a BRUSH"
                )));
            }
            let value = brush_type.to_ascii_uppercase();
            if !matches!(value.as_str(), "STRETCH" | "SCATTER") {
                return Err(FigError::malformed("brush type must be STRETCH or SCATTER"));
            }
            let mut set = Obj::new();
            set.insert("brushType", Val::Enum(intern(&value)));
            txn.modify(*target, set, Vec::new());
            unset_bound_outlines(doc, txn, *target);
        }
        EditOp::SetScatterStrokeSettings {
            target,
            gap,
            wiggle,
            angular_jitter,
            rotation,
            size_jitter,
        } => {
            let node = ensure_exists(doc, *target)?;
            if node.kind != "BRUSH" {
                return Err(FigError::malformed(format!(
                    "scatter settings target {target} must be a BRUSH"
                )));
            }
            let values = [*gap, *wiggle, *angular_jitter, *rotation, *size_jitter];
            if values.iter().any(|value| !(*value as f32).is_finite()) {
                return Err(FigError::malformed(
                    "scatter settings must be finite numbers",
                ));
            }
            unset_bound_outlines(doc, txn, *target);
            let mut settings = node
                .data
                .get("scatterStrokeSettings")
                .cloned()
                .unwrap_or_else(|| Val::Obj(Obj::new()));
            for (key, value) in [
                ("gap", *gap),
                ("wiggle", *wiggle),
                ("angularJitter", *angular_jitter),
                ("rotation", *rotation),
                ("sizeJitter", *size_jitter),
            ] {
                settings.set(key, Val::Float(value));
            }
            let mut set = Obj::new();
            set.insert("scatterStrokeSettings", settings);
            txn.modify(*target, set, Vec::new());
        }
        EditOp::SetStrokeStyle {
            target,
            weight,
            align,
            cap,
            join,
            miter_limit,
            dashes,
            sides,
        } => {
            let node = ensure_exists(doc, *target)?;
            let mut set = Obj::new();
            let mut unset = Vec::new();
            let num = |v: f64, what: &str| {
                if v.is_finite() && v >= 0.0 {
                    Ok(Val::Float(v))
                } else {
                    Err(FigError::malformed(format!(
                        "{what} must be a finite, non-negative number"
                    )))
                }
            };
            if let Some(w) = weight {
                set.insert("strokeWeight", num(*w, "weight")?);
            }
            if let Some(a) = align {
                set.insert("strokeAlign", Val::Enum(intern(&a.to_ascii_uppercase())));
            }
            if let Some(c) = cap {
                set.insert("strokeCap", Val::Enum(intern(&c.to_ascii_uppercase())));
            }
            if let Some(j) = join {
                set.insert("strokeJoin", Val::Enum(intern(&j.to_ascii_uppercase())));
            }
            if let Some(m) = miter_limit {
                set.insert("miterLimit", num(*m, "miter limit")?);
            }
            if let Some(d) = dashes {
                let list = d
                    .iter()
                    .map(|v| num(*v, "dash"))
                    .collect::<Result<Vec<_>, _>>()?;
                if list.is_empty() {
                    unset.push("dashPattern".to_string());
                } else {
                    set.insert("dashPattern", Val::Arr(list));
                }
            }
            match sides {
                Some([t, r, b, l]) => {
                    set.insert("borderStrokeWeightsIndependent", Val::Bool(true));
                    set.insert("borderTopWeight", num(*t, "top weight")?);
                    set.insert("borderRightWeight", num(*r, "right weight")?);
                    set.insert("borderBottomWeight", num(*b, "bottom weight")?);
                    set.insert("borderLeftWeight", num(*l, "left weight")?);
                }
                None if weight.is_some()
                    && node.data.flag("borderStrokeWeightsIndependent") == Some(true) =>
                {
                    // One weight for all sides again.
                    set.insert("borderStrokeWeightsIndependent", Val::Bool(false));
                }
                None => {}
            }
            // The stored outline is for the old style; the renderer restrokes without it.
            if node.data.get("strokeGeometry").is_some() {
                unset.push("strokeGeometry".to_string());
            }
            txn.modify(*target, set, unset);
            layout_touched.push(*target);
        }
        EditOp::AddEffect {
            target,
            effect,
            index,
        } => {
            let v = effect.to_val()?;
            edit_effects(doc, txn, *target, |l| {
                let at = index.unwrap_or(l.len());
                check_insert(at, l.len())?;
                l.insert(at, v);
                Ok(())
            })?;
        }
        EditOp::UpdateEffect {
            target,
            index,
            patch,
        } => edit_effects(doc, txn, *target, |l| patch.apply(item(l, *index)?))?,
        EditOp::RemoveEffect { target, index } => edit_effects(doc, txn, *target, |l| {
            item(l, *index)?;
            l.remove(*index);
            Ok(())
        })?,
        EditOp::MoveEffect { target, from, to } => {
            edit_effects(doc, txn, *target, |l| move_item(l, *from, *to))?;
        }
        _ => return Err(FigError::malformed("not a style op")),
    }
    Ok(())
}

/// Replaces the effect list with `effects` (the list form of `set_effects`).
pub(super) fn set_effect_list(
    doc: &Document,
    txn: &mut Txn,
    target: Guid,
    effects: &[EffectSpec],
) -> Result<(), FigError> {
    let list = effects
        .iter()
        .map(EffectSpec::to_val)
        .collect::<Result<Vec<_>, _>>()?;
    edit_effects(doc, txn, target, |l| {
        *l = list;
        Ok(())
    })
}

fn item(list: &mut [Val], index: usize) -> Result<&mut Val, FigError> {
    let len = list.len();
    list.get_mut(index).ok_or_else(|| {
        FigError::malformed(format!("index {index} is out of range (list has {len})"))
    })
}

fn check_insert(at: usize, len: usize) -> Result<(), FigError> {
    if at > len {
        return Err(FigError::malformed(format!(
            "index {at} is out of range (list has {len})"
        )));
    }
    Ok(())
}

fn move_item(list: &mut Vec<Val>, from: usize, to: usize) -> Result<(), FigError> {
    item(list, from)?;
    if to >= list.len() {
        return Err(FigError::malformed(format!(
            "index {to} is out of range (list has {})",
            list.len()
        )));
    }
    let v = list.remove(from);
    list.insert(to, v);
    Ok(())
}

/// Reads `field`'s list, lets `f` change it and writes it back, detaching `style_field`.
fn edit_list(
    doc: &Document,
    txn: &mut Txn,
    target: Guid,
    field: &str,
    style_field: &str,
    f: impl FnOnce(&mut Vec<Val>) -> Result<(), FigError>,
) -> Result<(), FigError> {
    let node = ensure_exists(doc, target)?;
    let mut list: Vec<Val> = node
        .data
        .get(field)
        .map(|v| v.items().iter().map(|i| i.clone().into_owned()).collect())
        .unwrap_or_default();
    f(&mut list)?;
    let mut set = Obj::new();
    set.insert(field, Val::Arr(list));
    // An edited list no longer matches the style it came from, as in Figma.
    let unset = if node.data.get(style_field).is_some() {
        vec![style_field.to_string()]
    } else {
        Vec::new()
    };
    txn.modify(target, set, unset);
    Ok(())
}

/// Embed one image and replace only the requested paint, in one undo step. Replacing
/// an image retains its crop and filters but must invalidate the previous thumbnail.
pub fn set_paint_image(
    doc: &mut Document,
    history: &mut crate::edit::History,
    targets: &[Guid],
    slot: PaintSlot,
    index: usize,
    bytes: Vec<u8>,
) -> Result<(), FigError> {
    if targets.is_empty() {
        return Err(FigError::malformed("Choose a layer first"));
    }
    if bytes.len() > crate::MAX_CHUNK_BYTES {
        return Err(FigError::malformed(
            "Image exceeds the document chunk size limit",
        ));
    }
    let dimensions = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|e| FigError::malformed(format!("Cannot read image header: {e}")))?
        .into_dimensions()
        .map_err(|e| FigError::malformed(format!("Cannot read image dimensions: {e}")))?;
    let mut txn = Txn::new("Set paint image");
    let hash = crate::edit::styles_vars::import_image_bytes(&mut txn, bytes)?;
    let image = crate::edit::styles_vars::image_paint(&hash, "FILL", 1.0)?;
    for &target in targets {
        edit_paints(doc, &mut txn, target, slot, |list| {
            let paint = item(list, index)?;
            if paint.text("type") == Some("IMAGE") {
                let mut updated = paint.clone().into_owned();
                if let Val::Obj(fields) = &mut updated {
                    fields.remove("imageThumbnail");
                }
                updated.set(
                    "image",
                    image
                        .get("image")
                        .cloned()
                        .ok_or_else(|| FigError::malformed("Missing image reference"))?,
                );
                updated.set("originalImageWidth", Val::Int(i64::from(dimensions.0)));
                updated.set("originalImageHeight", Val::Int(i64::from(dimensions.1)));
                *paint = updated;
            } else {
                let mut next = image.clone();
                next.set("originalImageWidth", Val::Int(i64::from(dimensions.0)));
                next.set("originalImageHeight", Val::Int(i64::from(dimensions.1)));
                for key in ["opacity", "visible", "blendMode"] {
                    if let Some(value) = paint.get(key) {
                        next.set(key, value.clone());
                    }
                }
                *paint = next;
            }
            Ok(())
        })?;
    }
    history.execute(doc, txn)?;
    Ok(())
}

fn edit_paints(
    doc: &Document,
    txn: &mut Txn,
    target: Guid,
    slot: PaintSlot,
    f: impl FnOnce(&mut Vec<Val>) -> Result<(), FigError>,
) -> Result<(), FigError> {
    edit_list(doc, txn, target, slot.field(), slot.style_field(), f)
}

fn edit_effects(
    doc: &Document,
    txn: &mut Txn,
    target: Guid,
    f: impl FnOnce(&mut Vec<Val>) -> Result<(), FigError>,
) -> Result<(), FigError> {
    edit_list(doc, txn, target, "effects", "styleIdForEffect", f)
}
