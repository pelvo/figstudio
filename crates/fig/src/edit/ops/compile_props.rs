//! Appearance, Auto-Layout, constraint, and typography [`EditOp`] compilation.

use crate::edit::autolayout::{
    GridTrackSizing, check_grid_anchor, grid_cell_tracks, grid_sizing_with_track, grid_track_counts,
};
use std::collections::BTreeMap;

use crate::edit::schema_check::{intern_node_enum, intern_node_enum_path, require_finite_f32};
use crate::edit::styles_vars::{
    blur_effect, hex_paint, image_paint_with_scale_mode, shadow_effect,
};
use crate::edit::text_runs::{
    apply_text_range_style_with_schema, auto_resize_box, clear_font_settings, commit_text_data,
    ensure_text_node, font_setting_fields, set_text_plain, splice_text_utf16,
};
use crate::edit::{GuidAlloc, Txn};
use crate::{Document, FigError, Guid, Obj, Val, intern};

use super::EditOp;
use super::compile_components::compile_component_or_vector_op;
use super::compile_tree::ensure_exists;

pub(super) fn compile_prop_op(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
    op: &EditOp,
    created_ids: &mut Vec<Guid>,
    layout_touched: &mut Vec<Guid>,
) -> Result<(), FigError> {
    match op {
        EditOp::SetCornerRadii {
            target,
            radii,
            smoothing,
        } => {
            ensure_exists(doc, *target)?;
            for r in radii {
                require_finite_f32(f64::from(*r), "set_corner_radii radii")?;
            }
            if let Some(sm) = smoothing {
                require_finite_f32(f64::from(*sm), "set_corner_radii smoothing")?;
            }
            let uniform = (radii[0] - radii[1]).abs() < 1e-4
                && (radii[1] - radii[2]).abs() < 1e-4
                && (radii[2] - radii[3]).abs() < 1e-4;
            let mut set = Obj::new();
            set.insert("cornerRadius", Val::Float(f64::from(radii[0].max(0.0))));
            set.insert("rectangleCornerRadiiIndependent", Val::Bool(!uniform));
            set.insert(
                "rectangleTopLeftCornerRadius",
                Val::Float(f64::from(radii[0].max(0.0))),
            );
            set.insert(
                "rectangleTopRightCornerRadius",
                Val::Float(f64::from(radii[1].max(0.0))),
            );
            set.insert(
                "rectangleBottomRightCornerRadius",
                Val::Float(f64::from(radii[2].max(0.0))),
            );
            set.insert(
                "rectangleBottomLeftCornerRadius",
                Val::Float(f64::from(radii[3].max(0.0))),
            );
            if let Some(sm) = smoothing {
                set.insert("cornerSmoothing", Val::Float(f64::from(sm.clamp(0.0, 1.0))));
            }
            txn.modify(*target, set, Vec::new());
        }
        EditOp::SetConstraints {
            target,
            horizontal,
            vertical,
        } => {
            ensure_exists(doc, *target)?;
            let schema = doc.decoded_schema()?;
            let at = format!("node {target}");
            let mut set = Obj::new();
            if let Some(h) = horizontal {
                set.insert(
                    "horizontalConstraint",
                    intern_node_enum(&schema, "horizontalConstraint", h, &at)?,
                );
            }
            if let Some(v) = vertical {
                set.insert(
                    "verticalConstraint",
                    intern_node_enum(&schema, "verticalConstraint", v, &at)?,
                );
            }
            txn.modify(*target, set, Vec::new());
        }
        EditOp::SetAutoLayout {
            target,
            mode,
            spacing,
            counter_spacing,
            padding,
            primary_sizing,
            counter_sizing,
            primary_align,
            counter_align,
            wrap,
        } => {
            ensure_exists(doc, *target)?;
            let schema = doc.decoded_schema()?;
            let at = format!("node {target}");
            let mut set = Obj::new();
            set.insert(
                "stackMode",
                intern_node_enum(&schema, "stackMode", mode, &at)?,
            );
            let is_grid = mode == "GRID";
            if let Some(sp) = spacing {
                let val = Val::Float(require_finite_f32(*sp, "set_auto_layout spacing")?);
                set.insert(
                    if is_grid {
                        "gridColumnGap"
                    } else {
                        "stackSpacing"
                    },
                    val,
                );
            }
            if let Some(csp) = counter_spacing {
                let val = Val::Float(require_finite_f32(*csp, "set_auto_layout counter_spacing")?);
                set.insert(
                    if is_grid {
                        "gridRowGap"
                    } else {
                        "stackCounterSpacing"
                    },
                    val,
                );
            }
            if let Some([top, right, bottom, left]) = padding {
                set.insert(
                    "stackVerticalPadding",
                    Val::Float(require_finite_f32(*top, "set_auto_layout padding[0]")?),
                );
                set.insert(
                    "stackPaddingRight",
                    Val::Float(require_finite_f32(*right, "set_auto_layout padding[1]")?),
                );
                set.insert(
                    "stackPaddingBottom",
                    Val::Float(require_finite_f32(*bottom, "set_auto_layout padding[2]")?),
                );
                set.insert(
                    "stackHorizontalPadding",
                    Val::Float(require_finite_f32(*left, "set_auto_layout padding[3]")?),
                );
            }
            fn map_sizing(s: &str) -> &str {
                match s {
                    "HUG" => "RESIZE_TO_FIT_WITH_IMPLICIT_SIZE",
                    other => other,
                }
            }
            if let Some(ps) = primary_sizing {
                set.insert(
                    "stackPrimarySizing",
                    intern_node_enum(&schema, "stackPrimarySizing", map_sizing(ps), &at)?,
                );
            }
            if let Some(cs) = counter_sizing {
                set.insert(
                    "stackCounterSizing",
                    intern_node_enum(&schema, "stackCounterSizing", map_sizing(cs), &at)?,
                );
            }
            if let Some(pa) = primary_align {
                set.insert(
                    "stackPrimaryAlignItems",
                    intern_node_enum(&schema, "stackPrimaryAlignItems", pa, &at)?,
                );
            }
            if let Some(ca) = counter_align {
                set.insert(
                    "stackCounterAlignItems",
                    intern_node_enum(&schema, "stackCounterAlignItems", ca, &at)?,
                );
            }
            if let Some(w) = wrap {
                set.insert(
                    "stackWrap",
                    Val::Enum(intern(if *w { "WRAP" } else { "NO_WRAP" })),
                );
            }
            txn.modify(*target, set, Vec::new());
            layout_touched.push(*target);
        }
        EditOp::SetAutoLayoutChild {
            target,
            primary_fill,
            counter_stretch,
            positioning,
            min_size,
            max_size,
        } => {
            let node = ensure_exists(doc, *target)?;
            if node.kind == "BOOLEAN_OPERATION"
                && (*primary_fill == Some(true) || *counter_stretch == Some(true))
            {
                return Err(FigError::malformed(format!(
                    "cannot set Auto-Layout fill or stretch on BOOLEAN_OPERATION {target}: derived boolean geometry cannot be resized"
                )));
            }
            let mut set = Obj::new();
            let mut unset = Vec::new();
            if let Some(pf) = primary_fill {
                set.insert(
                    "stackChildPrimaryGrow",
                    Val::Float(if *pf { 1.0 } else { 0.0 }),
                );
            }
            if let Some(cs) = counter_stretch {
                set.insert(
                    "stackChildAlignSelf",
                    Val::Enum(intern(if *cs { "STRETCH" } else { "AUTO" })),
                );
            }
            if let Some(pos) = positioning {
                let schema = doc.decoded_schema()?;
                let at = format!("node {target}");
                set.insert(
                    "stackPositioning",
                    intern_node_enum(&schema, "stackPositioning", pos, &at)?,
                );
            }
            let min = min_size
                .map(|axes| bound_axes(axes, 0.0, "min_size"))
                .transpose()?;
            let max = max_size
                .map(|axes| bound_axes(axes, UNBOUNDED_SIZE, "max_size"))
                .transpose()?;
            let eff_min = min.unwrap_or_else(|| bound_pair(&node.data, "minSize", 0.0));
            let eff_max = max.unwrap_or_else(|| bound_pair(&node.data, "maxSize", UNBOUNDED_SIZE));
            for (axis, name) in [(0, "width"), (1, "height")] {
                if eff_min[axis] > eff_max[axis] {
                    return Err(FigError::malformed(format!(
                        "cannot set Auto-Layout bounds on {target}: min {name} {} exceeds max {name} {}",
                        eff_min[axis], eff_max[axis]
                    )));
                }
            }
            if let Some(axes) = min_size {
                if axes.iter().all(Option::is_none) {
                    unset.push("minSize".to_string());
                } else {
                    set.insert("minSize", bound_val(eff_min));
                }
            }
            if let Some(axes) = max_size {
                if axes.iter().all(Option::is_none) {
                    unset.push("maxSize".to_string());
                } else {
                    set.insert("maxSize", bound_val(eff_max));
                }
            }
            txn.modify(*target, set, unset);
            if let Some(p) = node.parent {
                layout_touched.push(p);
            }
        }
        EditOp::SetAutoLayoutGridChild {
            target,
            column,
            row,
            column_span,
            row_span,
            align_horizontal,
            align_vertical,
        } => {
            let node = ensure_exists(doc, *target)?;
            let parent = node.parent.ok_or_else(|| {
                FigError::malformed(format!("node {target} has no GRID Auto-Layout parent"))
            })?;
            let (cols, children) = grid_track_counts(doc, parent)?;
            let mut set = Obj::new();
            if column.is_some() || row.is_some() {
                let (columns, rows) = grid_cell_tracks(doc, *target).ok_or_else(|| {
                    FigError::malformed(
                        "grid placement requires a visible child with explicit tracks and anchors",
                    )
                })?;
                for (field, position, tracks) in [
                    ("gridColumnAnchor", column, columns),
                    ("gridRowAnchor", row, rows),
                ] {
                    if let Some(n) = position {
                        let id = n
                            .checked_sub(1)
                            .and_then(|i| tracks.get(i as usize))
                            .ok_or_else(|| {
                                FigError::malformed(format!("{field} position outside grid"))
                            })?;
                        set.insert(field, id.to_val());
                    }
                }
            }
            if let Some(cs) = column_span {
                if *cs < 1 || *cs as usize > cols {
                    return Err(FigError::malformed(format!(
                        "set_auto_layout_grid_child column_span {cs} must be between 1 and the {cols} columns of {parent}"
                    )));
                }
                set.insert("gridColumnSpan", Val::Int(i64::from(*cs)));
            }
            if let Some(rs) = row_span {
                // Rows are not fixed in a GRID, so a row span is bounded by the child count.
                if *rs < 1 || *rs as usize > children {
                    return Err(FigError::malformed(format!(
                        "set_auto_layout_grid_child row_span {rs} must be between 1 and the {children} children of {parent}"
                    )));
                }
                set.insert("gridRowSpan", Val::Int(i64::from(*rs)));
            }
            if align_horizontal.is_some() || align_vertical.is_some() {
                let schema = doc.decoded_schema()?;
                for (field, value) in [
                    ("gridChildHorizontalAlign", align_horizontal),
                    ("gridChildVerticalAlign", align_vertical),
                ] {
                    if let Some(value) = value {
                        set.insert(
                            field,
                            intern_node_enum(&schema, field, value, "grid child")?,
                        );
                    }
                }
            }
            txn.modify(*target, set, Vec::new());
            layout_touched.push(parent);
        }
        EditOp::SetAutoLayoutGridTrack {
            target,
            axis,
            sizing,
            value,
        } => {
            let columns = match axis.as_str() {
                "COLUMN" => true,
                "ROW" => false,
                other => {
                    return Err(FigError::malformed(format!(
                        "set_auto_layout_grid_track axis {other} must be COLUMN or ROW"
                    )));
                }
            };
            if !value.is_finite() || *value < 0.0 {
                return Err(FigError::malformed(format!(
                    "set_auto_layout_grid_track value {value} must be a finite, non-negative number"
                )));
            }
            let track = match sizing.as_str() {
                "FIXED" => GridTrackSizing::Fixed(*value),
                "FLEX" => GridTrackSizing::Flex(*value),
                "HUG" => GridTrackSizing::Hug,
                other => {
                    return Err(FigError::malformed(format!(
                        "set_auto_layout_grid_track sizing {other} must be FIXED, FLEX or HUG"
                    )));
                }
            };
            let parent = check_grid_anchor(doc, *target, columns)?;
            let field = if columns {
                "gridColumnsSizing"
            } else {
                "gridRowsSizing"
            };
            let parent_node = ensure_exists(doc, parent)?;
            let mut set = Obj::new();
            set.insert(
                field,
                grid_sizing_with_track(&parent_node.data, field, *target, track),
            );
            txn.modify(parent, set, Vec::new());
            layout_touched.push(parent);
        }
        EditOp::SetSolidFill { target, hex } => {
            let node = ensure_exists(doc, *target)?;
            let mut set = Obj::new();
            let mut unset = Vec::new();
            match hex {
                Some(h) => set.insert("fillPaints", Val::Arr(vec![hex_paint(h)?])),
                None => set.insert("fillPaints", Val::Arr(Vec::new())),
            };
            unset_present(
                &node.data,
                &["styleIdForFill", "inheritFillStyleID"],
                &mut unset,
            );
            txn.modify(*target, set, unset);
        }
        EditOp::SetImageFill {
            target,
            sha1_hex,
            scale_mode,
            opacity,
        } => {
            let node = ensure_exists(doc, *target)?;
            let schema = doc.decoded_schema()?;
            let at = format!("node {target}");
            let scale_enum = intern_node_enum_path(
                &schema,
                &["fillPaints", "imageScaleMode"],
                crate::edit::styles_vars::image_scale_mode(scale_mode),
                &at,
            )?;
            let paint = image_paint_with_scale_mode(sha1_hex, scale_enum, *opacity)?;
            let mut set = Obj::with_capacity(1);
            set.insert("fillPaints", Val::Arr(vec![paint]));
            let mut unset = Vec::new();
            unset_present(
                &node.data,
                &["styleIdForFill", "inheritFillStyleID"],
                &mut unset,
            );
            txn.modify(*target, set, unset);
        }
        EditOp::SetStroke {
            target,
            hex,
            weight,
            align,
        } => {
            let node = ensure_exists(doc, *target)?;
            let mut set = Obj::new();
            let mut unset = Vec::new();
            match hex {
                Some(h) => {
                    set.insert("strokePaints", Val::Arr(vec![hex_paint(h)?]));
                }
                None => {
                    set.insert("strokePaints", Val::Arr(Vec::new()));
                }
            }
            if let Some(w) = weight {
                let w = require_finite_f32(*w, "set_stroke weight")?;
                set.insert("strokeWeight", Val::Float(w.max(0.0)));
            }
            if let Some(a) = align {
                let schema = doc.decoded_schema()?;
                let at = format!("node {target}");
                set.insert(
                    "strokeAlign",
                    intern_node_enum(&schema, "strokeAlign", a, &at)?,
                );
            }
            unset_present(
                &node.data,
                &[
                    "styleIdForStrokeFill",
                    "inheritFillStyleIDForStroke",
                    "inheritStrokeStyleID",
                ],
                &mut unset,
            );
            if weight.is_some() || hex.is_none() {
                unset_present(
                    &node.data,
                    &[
                        "borderStrokeWeightsIndependent",
                        "borderTopWeight",
                        "borderRightWeight",
                        "borderBottomWeight",
                        "borderLeftWeight",
                    ],
                    &mut unset,
                );
            }
            txn.modify(*target, set, unset);
            if node.data.flag("bordersTakeSpace") == Some(true) {
                layout_touched.push(*target);
            }
        }
        EditOp::SetEffects {
            target,
            effects: Some(list),
            ..
        } => {
            super::compile_style::set_effect_list(doc, txn, *target, list)?;
        }
        EditOp::SetPaints { .. }
        | EditOp::AddPaint { .. }
        | EditOp::UpdatePaint { .. }
        | EditOp::SetShaderFillColor { .. }
        | EditOp::SetShaderFillNumber { .. }
        | EditOp::SetShaderFillSelect { .. }
        | EditOp::SetShaderFillCirclePoint { .. }
        | EditOp::RemovePaint { .. }
        | EditOp::MovePaint { .. }
        | EditOp::SetStrokeStyle { .. }
        | EditOp::SetStrokeBrush { .. }
        | EditOp::SetBrushType { .. }
        | EditOp::SetScatterStrokeSettings { .. }
        | EditOp::AddEffect { .. }
        | EditOp::UpdateEffect { .. }
        | EditOp::RemoveEffect { .. }
        | EditOp::MoveEffect { .. } => {
            super::compile_style::compile_style_op(doc, txn, op, layout_touched)?;
        }
        EditOp::SetEffects {
            target,
            drop_shadow,
            blur_radius,
            background_blur,
            effects: None,
        } => {
            let node = ensure_exists(doc, *target)?;
            let mut effs = Vec::new();
            if let Some(sh) = drop_shadow {
                for c in sh.rgba {
                    require_finite_f32(c, "set_effects drop_shadow rgba")?;
                }
                require_finite_f32(sh.offset[0], "set_effects drop_shadow offset[0]")?;
                require_finite_f32(sh.offset[1], "set_effects drop_shadow offset[1]")?;
                require_finite_f32(sh.radius, "set_effects drop_shadow radius")?;
                require_finite_f32(sh.spread, "set_effects drop_shadow spread")?;
                effs.push(shadow_effect(
                    sh.inner,
                    sh.rgba,
                    (sh.offset[0], sh.offset[1]),
                    sh.radius,
                    sh.spread,
                ));
            }
            if let Some(r) = blur_radius {
                let r = require_finite_f32(*r, "set_effects blur_radius")?;
                effs.push(blur_effect(*background_blur, r));
            }
            let mut set = Obj::with_capacity(1);
            set.insert("effects", Val::Arr(effs));
            let mut unset = Vec::new();
            unset_present(
                &node.data,
                &["styleIdForEffect", "inheritEffectStyleID"],
                &mut unset,
            );
            txn.modify(*target, set, unset);
        }
        EditOp::SetText { target, characters } => {
            set_text_plain(doc, txn, *target, characters)?;
            layout_touched.push(*target);
        }
        EditOp::SpliceText {
            target,
            utf16_start,
            utf16_delete_len,
            insert,
        } => {
            let node = ensure_text_node(doc, *target)?;
            let base = node
                .data
                .get("textData")
                .cloned()
                .unwrap_or_else(|| Val::Obj(Obj::new()));
            let next = splice_text_utf16(&base, *utf16_start, *utf16_delete_len, insert)?;
            commit_text_data(doc, txn, *target, next)?;
            layout_touched.push(*target);
        }
        EditOp::StyleTextRange {
            target,
            utf16_start,
            utf16_end,
            style,
        } => {
            let node = ensure_text_node(doc, *target)?;
            let schema = doc.decoded_schema()?;
            let base = node
                .data
                .get("textData")
                .cloned()
                .unwrap_or_else(|| Val::Obj(Obj::new()));
            let inherited_link = node.data.get("hyperlink").filter(|_| {
                utf16_start != utf16_end
                    && style
                        .link_url
                        .as_deref()
                        .is_some_and(|url| url.trim().is_empty())
            });
            let next = apply_text_range_style_with_schema(
                Some(&schema),
                &base,
                *utf16_start,
                *utf16_end,
                style,
                inherited_link,
            )?;
            commit_text_data(doc, txn, *target, next)?;
            if inherited_link.is_some() {
                txn.unset_field(*target, "hyperlink");
            }
            layout_touched.push(*target);
        }
        EditOp::SetTypography {
            target,
            font_family,
            font_style,
            font_size,
            align_horizontal,
            auto_resize,
            extra,
        } => {
            let node = ensure_text_node(doc, *target)?;
            let mut set = Obj::new();
            let fields = extra.fields()?;
            let has_font_settings =
                extra.font_variations.is_some() || extra.opentype_features.is_some();
            if (!fields.is_empty() || has_font_settings) && node.kind != "TEXT" {
                return Err(FigError::malformed(format!("{target} is not a TEXT layer")));
            }
            let font_tags: Vec<&str> = extra
                .font_variations
                .iter()
                .flat_map(BTreeMap::keys)
                .chain(extra.opentype_features.iter().flat_map(BTreeMap::keys))
                .map(String::as_str)
                .collect();
            // A whole-node setting replaces the same setting on every character run.
            if let Some(td) = node.data.get("textData")
                && td.get("styleOverrideTable").is_some()
                && (!fields.is_empty() || has_font_settings)
            {
                let mut td = td.clone().into_owned();
                let table: Vec<Val> = td
                    .get("styleOverrideTable")
                    .map(Val::items)
                    .unwrap_or_default()
                    .iter()
                    .map(|e| {
                        let mut e = e.clone().into_owned();
                        if let Val::Obj(o) = &mut e {
                            for (k, _) in &fields {
                                o.remove(k);
                            }
                            clear_font_settings(o, &font_tags);
                        }
                        e
                    })
                    .collect();
                td.set("styleOverrideTable", Val::Arr(table));
                set.insert("textData", td);
            }
            if has_font_settings {
                let schema = doc.decoded_schema()?;
                if let Val::Obj(current) = &node.data {
                    let font_fields = font_setting_fields(
                        Some(&schema),
                        current,
                        extra.font_variations.as_ref(),
                        extra.opentype_features.as_ref(),
                    )?;
                    for (k, v) in font_fields {
                        set.insert(k, v);
                    }
                }
            }
            for (k, v) in fields {
                set.insert(k, v);
            }
            if font_family.is_some() || font_style.is_some() {
                let fam = font_family
                    .clone()
                    .or_else(|| {
                        node.data
                            .path(&["fontName", "family"])
                            .and_then(Val::as_str)
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| "Inter".into());
                let sty = font_style
                    .clone()
                    .or_else(|| {
                        node.data
                            .path(&["fontName", "style"])
                            .and_then(Val::as_str)
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| "Regular".into());
                set.insert(
                    "fontName",
                    Val::Obj(Obj::from([
                        ("family", Val::Str(fam)),
                        ("style", Val::Str(sty)),
                        ("postscript", Val::Str(String::new())),
                    ])),
                );
            }
            if let Some(sz) = font_size {
                let sz = require_finite_f32(*sz, "set_typography font_size")?;
                set.insert("fontSize", Val::Float(sz.max(1.0)));
            }
            if align_horizontal.is_some() || auto_resize.is_some() {
                let schema = doc.decoded_schema()?;
                let at = format!("node {target}");
                if let Some(ah) = align_horizontal {
                    set.insert(
                        "textAlignHorizontal",
                        intern_node_enum(&schema, "textAlignHorizontal", ah, &at)?,
                    );
                }
                if let Some(ar) = auto_resize {
                    set.insert(
                        "textAutoResize",
                        intern_node_enum(&schema, "textAutoResize", ar, &at)?,
                    );
                }
            }
            if font_family.is_some()
                || font_style.is_some()
                || font_size.is_some()
                || auto_resize.is_some()
                || extra.line_height.is_some()
                || extra.letter_spacing.is_some()
                || extra.paragraph_spacing.is_some()
                || extra.paragraph_indent.is_some()
            {
                let mut preview = node.data.clone().into_owned();
                if let Val::Obj(ref mut map) = preview {
                    for (k, v) in set.iter() {
                        map.insert(k, v.clone());
                    }
                }
                if let Some(size) = auto_resize_box(&preview, preview.get("textData")) {
                    set.insert("size", size);
                }
            }
            txn.modify(*target, set, Vec::new());
            layout_touched.push(*target);
        }
        other => {
            compile_component_or_vector_op(doc, txn, alloc, other, created_ids, layout_touched)?
        }
    }
    Ok(())
}

fn unset_present(data: &Val, keys: &[&str], out: &mut Vec<String>) {
    for &key in keys {
        if data.get(key).is_some() {
            out.push(key.to_string());
        }
    }
}

/// The stored size of an unbounded `maxSize` axis.
// shortcut: an unbounded max axis is stored as f32::MAX, not omitted, because this writer has no per-axis absent Vector form; upgrade when Figma's OptionalVector per-axis shape is confirmed.
const UNBOUNDED_SIZE: f64 = f32::MAX as f64;

/// Resolves a `minSize` / `maxSize` argument: a `null` axis takes `absent`, a given axis must be
/// finite and not negative.
fn bound_axes(axes: [Option<f64>; 2], absent: f64, label: &str) -> Result<[f64; 2], FigError> {
    let mut out = [absent; 2];
    for (axis, value) in axes.into_iter().enumerate() {
        if let Some(v) = value {
            let v = require_finite_f32(v, &format!("set_auto_layout_child {label}[{axis}]"))?;
            if v < 0.0 {
                return Err(FigError::malformed(format!(
                    "set_auto_layout_child {label}[{axis}] must not be negative"
                )));
            }
            out[axis] = v;
        }
    }
    Ok(out)
}

/// The stored `minSize` or `maxSize` axes of a node, or `absent` for a missing axis.
fn bound_pair(data: &Val, field: &str, absent: f64) -> [f64; 2] {
    let axis = |name: &str| {
        data.path(&[field, "value", name])
            .and_then(Val::as_f32)
            .map_or(absent, f64::from)
    };
    [axis("x"), axis("y")]
}

fn bound_val(axes: [f64; 2]) -> Val {
    Val::Obj(Obj::from([(
        "value",
        Val::Obj(Obj::from([
            ("x", Val::Float(axes[0])),
            ("y", Val::Float(axes[1])),
        ])),
    )]))
}
