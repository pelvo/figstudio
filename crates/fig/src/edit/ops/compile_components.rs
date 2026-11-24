//! Component, instance, style, variable, vector network, and Boolean [`EditOp`] compilation.

use crate::edit::component_props;
use crate::edit::geometry::{
    PathCmd, corner_radii_of, cubic_extrema, decode_path_commands, encode_path_commands,
    has_visible_paints, make_path_entry, make_styled_path_entry, matrix_2x3, quad_extrema,
    rebuild_shape_geometry,
};
use crate::edit::instances::{
    convert_frame_to_component, detach_instance, existing_override_field, instantiate_component,
    reset_instance_override, set_component_prop_assignment, set_instance_override,
    swap_instance_symbol, switch_instance_variant,
};
use crate::edit::schema_check::{coerce_json_node_field, require_finite_f32};
use crate::edit::styles_vars::{
    bind_paint_color_variable, bind_style, create_local_style, hex_color, hex_paint,
    set_explicit_variable_mode, set_variable_mode_value,
};
use crate::edit::text_runs::replace_characters;
use crate::edit::vector_net::{
    BooleanOp, BooleanPath, boolean_combine_paths, decode_vector_network, network_bounds,
    network_to_styled_fill_paths, try_encode_vector_network,
};
use crate::edit::{GuidAlloc, Txn, fractional};
use crate::resolve::{InstancePath, resolve_path};
use crate::{Document, FigError, Guid, Obj, Val, intern};

use super::EditOp;
use super::compile_tree::ensure_exists;

pub(super) fn compile_component_or_vector_op(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
    op: &EditOp,
    created_ids: &mut Vec<Guid>,
    layout_touched: &mut Vec<Guid>,
) -> Result<(), FigError> {
    match op {
        EditOp::SetInstanceOverride {
            instance,
            override_path,
            characters,
            visible,
            fill_hex,
            opacity,
            fields: extra,
        } => {
            let mut fields = Obj::new();
            let mut unset = Vec::new();
            for (k, jv) in extra.iter().flatten() {
                // Fields that place or identify a layer are not overridable in Figma.
                if matches!(
                    k.as_str(),
                    "guid"
                        | "guidPath"
                        | "parentIndex"
                        | "type"
                        | "phase"
                        | "transform"
                        | "overrideKey"
                        | "symbolData"
                        | "componentPropDefs"
                        | "key"
                ) {
                    return Err(FigError::malformed(format!("{k} cannot be overridden")));
                }
                let v: Val = serde_json::from_value(jv.clone())
                    .map_err(|e| FigError::malformed(format!("invalid Val for {k}: {e}")))?;
                crate::edit::schema_check::validate_node_field(
                    &*doc.decoded_schema()?,
                    k,
                    &v,
                    "override",
                )?;
                fields.insert(k, v);
            }
            if let Some(chars) = characters {
                // Start from the override's current textData so its other fields survive;
                // a first override starts from the text as the instance shows it now, so
                // the master's style runs are kept.
                let mut td =
                    match existing_override_field(doc, *instance, override_path, "textData") {
                        Some(Val::Obj(o)) => o,
                        _ => shown_text_data(doc, *instance, override_path),
                    };
                replace_characters(&mut td, chars)?;
                fields.insert("textData", Val::Obj(td));
                unset.push("derivedTextData".into());
            }
            if let Some(v) = visible {
                fields.insert("visible", Val::Bool(*v));
            }
            if let Some(h) = fill_hex {
                fields.insert("fillPaints", Val::Arr(vec![hex_paint(h)?]));
            }
            if let Some(op) = opacity {
                let op = require_finite_f32(*op, "set_instance_override opacity")?;
                fields.insert("opacity", Val::Float(op.clamp(0.0, 1.0)));
            }
            set_instance_override(doc, txn, *instance, override_path, fields, &unset)?;
            layout_touched.push(*instance);
        }
        EditOp::ResetInstanceOverride {
            instance,
            override_path,
            field,
        } => {
            reset_instance_override(
                doc,
                txn,
                *instance,
                override_path.as_deref(),
                field.as_deref(),
            )?;
            layout_touched.push(*instance);
        }
        EditOp::SetComponentProp {
            instance,
            prop,
            val,
        } => {
            set_component_prop_assignment(doc, txn, *instance, prop, val.clone())?;
            layout_touched.push(*instance);
        }
        EditOp::SwitchVariant { instance, variants } => {
            switch_instance_variant(doc, txn, *instance, variants)?;
            layout_touched.push(*instance);
        }
        EditOp::SwapInstance { instance, symbol } => {
            swap_instance_symbol(doc, txn, *instance, *symbol)?;
            layout_touched.push(*instance);
        }
        EditOp::DetachInstance { instance } => {
            let new_frame = detach_instance(doc, txn, alloc, *instance)?;
            created_ids.push(new_frame);
            layout_touched.push(new_frame);
        }
        EditOp::CreateComponent { frame } => {
            convert_frame_to_component(doc, txn, *frame)?;
        }
        EditOp::InstantiateComponent {
            symbol,
            parent,
            x,
            y,
        } => {
            require_finite_f32(*x, "instantiate_component x")?;
            require_finite_f32(*y, "instantiate_component y")?;
            let inst_id = instantiate_component(doc, txn, alloc, *symbol, *parent, *x, *y)?;
            created_ids.push(inst_id);
            layout_touched.push(*parent);
        }
        EditOp::BindStyle {
            target,
            slot,
            style,
        } => {
            let node = ensure_exists(doc, *target)?;
            let borders_take_space = node.data.flag("bordersTakeSpace") == Some(true);
            let is_text = node.kind == "TEXT";
            bind_style(doc, txn, *target, slot, *style)?;
            if (slot == "stroke" && borders_take_space) || (slot == "text" && is_text) {
                layout_touched.push(*target);
            }
        }
        EditOp::CreateFillStyle { name, hex } => {
            let paint = hex_paint(hex)?;
            let sid = create_local_style(
                doc,
                txn,
                alloc,
                "FILL",
                name,
                Obj::from([("fillPaints", Val::Arr(vec![paint]))]),
            )?;
            created_ids.push(sid);
        }
        EditOp::BindPaintVariable {
            target,
            field,
            paint_index,
            variable,
        } => {
            bind_paint_color_variable(doc, txn, *target, field, *paint_index, *variable)?;
        }
        EditOp::SetVariableMode {
            container,
            collection,
            mode,
        } => {
            set_explicit_variable_mode(doc, txn, *container, *collection, *mode)?;
        }
        EditOp::SetVariableColor {
            variable,
            mode,
            hex,
        } => {
            let color = hex_color(hex)?;
            set_variable_mode_value(
                doc,
                txn,
                *variable,
                *mode,
                Val::Obj(Obj::from([("colorValue", color)])),
                "COLOR",
                "COLOR",
            )?;
        }
        EditOp::SetVectorNetwork { target, network } => {
            let node = ensure_exists(doc, *target)?;
            if node.kind != "VECTOR" {
                return Err(FigError::malformed(format!(
                    "node {target} is {}, expected VECTOR",
                    node.kind
                )));
            }
            let encoded_net = try_encode_vector_network(network)?;
            let styled_paths = network_to_styled_fill_paths(network);
            for fp in &styled_paths {
                require_finite_cmds(&fp.cmds, "set_vector_network fillGeometry")?;
            }
            let (new_w, new_h) = network_bounds(network)
                .map_or((0.0, 0.0), |(_, _, max_x, max_y)| {
                    (max_x.max(0.0), max_y.max(0.0))
                });
            require_finite_f32(new_w, "set_vector_network width")?;
            require_finite_f32(new_h, "set_vector_network height")?;
            let net_blob_idx = doc.blobs.len() + txn.add_blobs.len();
            txn.add_blobs.push(encoded_net);
            let mut fill_entries = Vec::new();
            for fp in styled_paths {
                let fidx = doc.blobs.len() + txn.add_blobs.len();
                txn.add_blobs.push(encode_path_commands(&fp.cmds));
                fill_entries.push(make_styled_path_entry(fidx, fp.even_odd, fp.style_id));
            }
            let mut vector_data = match node.data.get("vectorData").cloned().map(Val::into_owned) {
                Some(Val::Obj(o)) => o,
                _ => Obj::new(),
            };
            vector_data.insert("vectorNetworkBlob", Val::Int(net_blob_idx as i64));
            if new_w > 0.0 && new_h > 0.0 {
                vector_data.insert(
                    "normalizedSize",
                    Val::Obj(Obj::from([
                        ("x", Val::Float(new_w)),
                        ("y", Val::Float(new_h)),
                    ])),
                );
            } else {
                vector_data.remove("normalizedSize");
            }
            let mut set = Obj::new();
            set.insert("vectorData", Val::Obj(vector_data));
            set.insert("fillGeometry", Val::Arr(fill_entries));
            set.insert(
                "size",
                Val::Obj(Obj::from([
                    ("x", Val::Float(new_w)),
                    ("y", Val::Float(new_h)),
                ])),
            );
            txn.modify(*target, set, Vec::new());
            layout_touched.push(*target);
        }
        EditOp::BooleanCombine {
            operation,
            a,
            b,
            name,
        } => {
            compile_boolean_combine(
                doc,
                txn,
                alloc,
                *operation,
                *a,
                *b,
                name.as_deref(),
                created_ids,
                layout_touched,
            )?;
        }
        EditOp::AddComponentProp {
            component,
            name,
            kind,
            default,
        } => {
            let id = component_props::add_prop(doc, txn, alloc, *component, name, *kind, default)?;
            created_ids.push(id);
            layout_touched.push(*component);
        }
        EditOp::EditComponentProp {
            component,
            prop,
            name,
            default,
        } => {
            component_props::edit_prop(
                doc,
                txn,
                *component,
                prop,
                name.as_deref(),
                default.as_ref(),
            )?;
            layout_touched.push(*component);
        }
        EditOp::RemoveComponentProp { component, prop } => {
            component_props::remove_prop(doc, txn, *component, prop)?;
            layout_touched.push(*component);
        }
        EditOp::BindComponentProp { node, prop } => {
            component_props::bind_prop(doc, txn, *node, Some(prop), None)?;
            layout_touched.push(*node);
        }
        EditOp::UnbindComponentProp { node, kind } => {
            component_props::bind_prop(doc, txn, *node, None, Some(*kind))?;
            layout_touched.push(*node);
        }
        EditOp::CombineAsVariants { components, name } => {
            let set = super::compile_arrange::wrap(
                doc,
                txn,
                alloc,
                components,
                Some(name.as_deref().unwrap_or("Component set")),
                false,
            )?;
            component_props::make_variant_set(doc, txn, alloc, set, components)?;
            created_ids.push(set);
            layout_touched.push(set);
        }
        EditOp::AddVariant { from } => {
            let node = ensure_exists(doc, *from)?;
            let set = node
                .parent
                .filter(|p| doc.node(*p).is_some_and(component_props::is_variant_set))
                .ok_or_else(|| FigError::malformed(format!("{from} is not a variant")))?;
            let (w, _) = crate::edit::space::size(&node.data);
            let kiwi = crate::clipboard::encode_subset_kiwi(doc, &[*from], 0, "variant")?;
            let (paste, roots) =
                crate::clipboard::paste_kiwi_into_with(doc, &kiwi, set, (w + 20.0, 0.0), alloc)?;
            super::merge_step_into_batch(txn, paste);
            let new_id = *roots
                .first()
                .ok_or_else(|| FigError::malformed("the variant copy was empty"))?;
            // A component's library key identifies it: the copy is a new component.
            txn.modify(new_id, Obj::new(), vec!["key".into()]);
            component_props::finish_added_variant(doc, txn, alloc, set, *from, new_id)?;
            grow_to_fit(doc, txn, set, *from, w + 20.0)?;
            created_ids.push(new_id);
            layout_touched.push(set);
        }
        EditOp::CreateStyle { .. }
        | EditOp::UpdateStyle { .. }
        | EditOp::DeleteStyle { .. }
        | EditOp::CreateVariableCollection { .. }
        | EditOp::AddVariableMode { .. }
        | EditOp::RenameVariableMode { .. }
        | EditOp::RemoveVariableMode { .. }
        | EditOp::CreateVariable { .. }
        | EditOp::SetVariableValue { .. }
        | EditOp::RenameVariable { .. }
        | EditOp::DeleteVariable { .. }
        | EditOp::BindVariable { .. } => super::compile_design::compile_design_op(
            doc,
            txn,
            alloc,
            op,
            created_ids,
            layout_touched,
        )?,
        EditOp::PatchRaw { target, set, unset } => {
            let old_parent = ensure_exists(doc, *target)?.parent;
            let schema = doc.decoded_schema()?;
            let at = format!("node {target}");
            let mut obj = Obj::new();
            for (k, jv) in set {
                let (field_name, coerced) = coerce_json_node_field(&schema, k, jv, &at)?;
                obj.insert(field_name, coerced);
            }
            let touches_parent =
                obj.contains_key("parentIndex") || unset.iter().any(|k| k == "parentIndex");
            txn.modify(*target, obj, unset.clone());
            if touches_parent && let Some(old_p) = old_parent {
                layout_touched.push(old_p);
            }
            layout_touched.push(*target);
        }
        other => {
            return Err(FigError::malformed(format!(
                "edit op not handled: {other:?}"
            )));
        }
    }
    Ok(())
}

/// Grows the (fixed-size) variant `set` so a copy of `from` moved by `dx` stays inside it.
fn grow_to_fit(
    doc: &Document,
    txn: &mut Txn,
    set: Guid,
    from: Guid,
    dx: f64,
) -> Result<(), FigError> {
    let set_node = ensure_exists(doc, set)?;
    let b = crate::edit::space::bounds_in_parent(&ensure_exists(doc, from)?.data)
        .ok_or_else(|| FigError::malformed(format!("{from} has no bounds")))?;
    let (w, h) = crate::edit::space::size(&set_node.data);
    let need_w = b.x1 + dx + 20.0;
    if need_w > w {
        txn.set_field(
            set,
            "size",
            Val::Obj(Obj::from([("x", Val::Float(need_w)), ("y", Val::Float(h))])),
        );
    }
    Ok(())
}

fn extract_world_or_local_cmds(doc: &Document, node: &crate::Node) -> Vec<PathCmd> {
    let dx = node
        .data
        .path(&["transform", "m02"])
        .and_then(Val::as_f32)
        .unwrap_or(0.0);
    let dy = node
        .data
        .path(&["transform", "m12"])
        .and_then(Val::as_f32)
        .unwrap_or(0.0);
    let mut cmds = node
        .data
        .get("fillGeometry")
        .and_then(|fg| fg.items().first())
        .and_then(|p| p.get("commandsBlob"))
        .and_then(Val::as_u32)
        .and_then(|idx| doc.blobs.get(idx as usize))
        .and_then(|b| crate::edit::geometry::decode_path_commands(b))
        .or_else(|| {
            node.data
                .path(&["vectorData", "vectorNetworkBlob"])
                .and_then(Val::as_u32)
                .and_then(|idx| doc.blobs.get(idx as usize))
                .and_then(|blob| decode_path_commands(blob));
            let Some(cmds) = decoded else {
                fg_err = Some(FigError::malformed(format!(
                    "boolean operand {} has missing or undecodable fillGeometry commandsBlob",
                    node.id
                )));
                all.clear();
                break;
            };
            if !cmds.is_empty() {
                all.push(BooleanPath {
                    cmds,
                    even_odd: p.text("windingRule") == Some("ODD"),
                });
            }
        }
        if fg_err.is_none() {
            if !all.is_empty() {
                return Ok(all);
            }
            if node.kind == "BOOLEAN_OPERATION"
                || (node.kind == "VECTOR"
                    && node
                        .data
                        .path(&["vectorData", "vectorNetworkBlob"])
                        .is_none())
            {
                return Ok(Vec::new());
            }
        }
    }
    finish_operand_fallback(doc, node, fg_err)
}

fn finish_operand_fallback(
    doc: &Document,
    node: &crate::Node,
    fg_err: Option<FigError>,
) -> Result<Vec<BooleanPath>, FigError> {
    if let Some(blob_val) = node.data.path(&["vectorData", "vectorNetworkBlob"]) {
        if let Some(net) = blob_val
            .as_u32()
            .and_then(|idx| doc.blobs.get(idx as usize))
            .and_then(|blob| decode_vector_network(blob))
        {
            let mut all: Vec<BooleanPath> = network_to_styled_fill_paths(&net)
                .into_iter()
                .map(|fp| BooleanPath {
                    cmds: fp.cmds,
                    even_odd: fp.even_odd,
                })
                .collect();
            if !all.is_empty() {
                if let Some(norm) = node.data.path(&["vectorData", "normalizedSize"])
                    && let (Some(nw), Some(nh), Some(w), Some(h)) = (
                        norm.num("x").map(f64::from),
                        norm.num("y").map(f64::from),
                        node.data
                            .path(&["size", "x"])
                            .and_then(Val::as_f32)
                            .map(f64::from),
                        node.data
                            .path(&["size", "y"])
                            .and_then(Val::as_f32)
                            .map(f64::from),
                    )
                    && nw > 0.0
                    && nh > 0.0
                    && w.is_finite()
                    && h.is_finite()
                {
                    let sx = w / nw;
                    let sy = h / nh;
                    if !sx.is_finite() || !sy.is_finite() {
                        return Err(FigError::malformed(format!(
                            "boolean operand {} has non-finite normalizedSize scale",
                            node.id
                        )));
                    }
                    let scale = Affine2D {
                        m00: sx,
                        m11: sy,
                        ..Affine2D::IDENTITY
                    };
                    for p in &mut all {
                        p.cmds = try_transform_cmds(&p.cmds, scale)?;
                    }
                }
                return Ok(all);
            }
            if node.kind == "VECTOR" {
                return Ok(Vec::new());
            }
        } else {
            return Err(FigError::malformed(format!(
                "boolean operand {} has missing or undecodable vectorNetworkBlob",
                node.id
            )));
        }
    }
    if let Some(err) = fg_err {
        return Err(err);
    }
    if let Some(cmds) = rebuild_shape_geometry(&node.kind, &node.data) {
        return Ok(if cmds.is_empty() {
            Vec::new()
        } else {
            vec![BooleanPath {
                cmds,
                even_odd: false,
            }]
        });
    }
    Err(FigError::malformed(format!(
        "boolean operand {} ({}) has no safely recomputable fill geometry",
        node.id, node.kind
    )))
}

fn try_transform_boolean_paths(
    paths: &[BooleanPath],
    tf: Affine2D,
) -> Result<Vec<BooleanPath>, FigError> {
    paths
        .iter()
        .map(|p| {
            Ok(BooleanPath {
                cmds: try_transform_cmds(&p.cmds, tf)?,
                even_odd: p.even_odd,
            })
        })
        .collect()
}

fn try_boolean_paths_bounds(
    paths: &[BooleanPath],
    at: &str,
) -> Result<Option<(f64, f64, f64, f64)>, FigError> {
    let mut acc: Option<(f64, f64, f64, f64)> = None;
    for p in paths {
        if let Some((x0, y0, x1, y1)) = try_cmds_bounds(&p.cmds, at)? {
            acc = Some(match acc {
                None => (x0, y0, x1, y1),
                Some((ax0, ay0, ax1, ay1)) => (ax0.min(x0), ay0.min(y0), ax1.max(x1), ay1.max(y1)),
            });
        }
    }
    Ok(acc)
}

fn try_transform_cmds(cmds: &[PathCmd], tf: Affine2D) -> Result<Vec<PathCmd>, FigError> {
    cmds.iter()
        .map(|&c| {
            Ok(match c {
                PathCmd::MoveTo(x, y) => {
                    let (nx, ny) = tf.try_apply(x, y)?;
                    PathCmd::MoveTo(nx, ny)
                }
                PathCmd::LineTo(x, y) => {
                    let (nx, ny) = tf.try_apply(x, y)?;
                    PathCmd::LineTo(nx, ny)
                }
                PathCmd::QuadTo(cx, cy, x, y) => {
                    let (ncx, ncy) = tf.try_apply(cx, cy)?;
                    let (nx, ny) = tf.try_apply(x, y)?;
                    PathCmd::QuadTo(ncx, ncy, nx, ny)
                }
                PathCmd::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                    let (nc1x, nc1y) = tf.try_apply(c1x, c1y)?;
                    let (nc2x, nc2y) = tf.try_apply(c2x, c2y)?;
                    let (nx, ny) = tf.try_apply(x, y)?;
                    PathCmd::CubicTo(nc1x, nc1y, nc2x, nc2y, nx, ny)
                }
                PathCmd::Close => PathCmd::Close,
            })
        })
        .collect()
}

fn require_finite_cmds(cmds: &[PathCmd], at: &str) -> Result<(), FigError> {
    for &cmd in cmds {
        let coords: &[f32] = match cmd {
            PathCmd::MoveTo(x, y) | PathCmd::LineTo(x, y) => &[x, y],
            PathCmd::QuadTo(cx, cy, x, y) => &[cx, cy, x, y],
            PathCmd::CubicTo(c1x, c1y, c2x, c2y, x, y) => &[c1x, c1y, c2x, c2y, x, y],
            PathCmd::Close => &[],
        };
        for &v in coords {
            if !v.is_finite() {
                return Err(FigError::malformed(format!(
                    "{at}: derived path contains non-finite coordinate"
                )));
            }
        }
    }
    Ok(())
}

fn try_cmds_bounds(cmds: &[PathCmd], at: &str) -> Result<Option<(f64, f64, f64, f64)>, FigError> {
    require_finite_cmds(cmds, at)?;
    let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
    let (mut max_x, mut max_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut cur = (0.0_f64, 0.0_f64);
    let mut start = (0.0_f64, 0.0_f64);
    let mut any = false;
    for &cmd in cmds {
        match cmd {
            PathCmd::MoveTo(x, y) => {
                cur = (f64::from(x), f64::from(y));
                start = cur;
                include_pt(
                    cur, &mut min_x, &mut min_y, &mut max_x, &mut max_y, &mut any,
                );
            }
            PathCmd::LineTo(x, y) => {
                cur = (f64::from(x), f64::from(y));
                include_pt(
                    cur, &mut min_x, &mut min_y, &mut max_x, &mut max_y, &mut any,
                );
            }
            PathCmd::QuadTo(cx, cy, x, y) => {
                let (cx, cy, x, y) = (f64::from(cx), f64::from(cy), f64::from(x), f64::from(y));
                include_pt(
                    (x, y),
                    &mut min_x,
                    &mut min_y,
                    &mut max_x,
                    &mut max_y,
                    &mut any,
                );
                quad_extrema(cur.0, cx, x, &mut min_x, &mut max_x);
                quad_extrema(cur.1, cy, y, &mut min_y, &mut max_y);
                cur = (x, y);
            }
            PathCmd::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                let (c1x, c1y, c2x, c2y, x, y) = (
                    f64::from(c1x),
                    f64::from(c1y),
                    f64::from(c2x),
                    f64::from(c2y),
                    f64::from(x),
                    f64::from(y),
                );
                include_pt(
                    (x, y),
                    &mut min_x,
                    &mut min_y,
                    &mut max_x,
                    &mut max_y,
                    &mut any,
                );
                cubic_extrema(cur.0, c1x, c2x, x, &mut min_x, &mut max_x);
                cubic_extrema(cur.1, c1y, c2y, y, &mut min_y, &mut max_y);
                cur = (x, y);
            }
            PathCmd::Close => cur = start,
        }
    }
    if !any {
        return Ok(None);
    }
    require_finite_f32(min_x, at)?;
    require_finite_f32(min_y, at)?;
    require_finite_f32(max_x, at)?;
    require_finite_f32(max_y, at)?;
    Ok(Some((min_x, min_y, max_x, max_y)))
}

fn include_pt(
    (x, y): (f64, f64),
    min_x: &mut f64,
    min_y: &mut f64,
    max_x: &mut f64,
    max_y: &mut f64,
    any: &mut bool,
) {
    if x.is_finite() && y.is_finite() {
        *min_x = min_x.min(x);
        *min_y = min_y.min(y);
        *max_x = max_x.max(x);
        *max_y = max_y.max(y);
        *any = true;
    }
}
