//! Component, instance, style, variable, vector network, and Boolean [`EditOp`] compilation.

use crate::edit::component_props;
use crate::edit::geometry::{encode_path_commands, make_styled_path_entry};
use crate::edit::instances::{
    convert_frame_to_component, create_slot_content, detach_instance, existing_override_field,
    instantiate_component, reset_instance_override, set_component_prop_assignment,
    set_instance_override, swap_instance_symbol, switch_instance_variant,
};
use crate::edit::schema_check::{coerce_json_node_field, require_finite_f32};
use crate::edit::styles_vars::{
    bind_paint_color_variable, bind_stop_color_variable, bind_style, create_local_style, hex_color,
    hex_paint, set_explicit_variable_mode, set_variable_mode_value,
};
use crate::edit::text_runs::replace_characters;
use crate::edit::vector_net::{
    network_bounds, network_to_styled_fill_paths, try_encode_vector_network,
};
use crate::edit::vector_ops;
pub(super) use crate::edit::vector_ops::recompute_boolean_node;
use crate::edit::{GuidAlloc, Txn};
use crate::resolve::{InstancePath, resolve_path};
use crate::{Document, FigError, Guid, Obj, Val};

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
        EditOp::SetShaderBoolDefault {
            component,
            prop,
            value,
        } => {
            let owner = doc
                .node(*component)
                .ok_or_else(|| FigError::malformed("missing shader component"))?;
            let default = component_props::shader_code_boolean_defaults(owner)
                .into_iter()
                .find(|v| v.prop == *prop)
                .ok_or_else(|| {
                    FigError::malformed("expected a unique literal custom-fill boolean default")
                })?;
            let mut defs = owner
                .data
                .get("componentPropDefs")
                .ok_or_else(|| FigError::malformed("missing component property definitions"))?
                .items()
                .to_vec();
            defs.get_mut(default.definition)
                .ok_or_else(|| FigError::malformed("missing shader boolean definition"))?
                .get_mut("varValue")
                .and_then(|v| v.get_mut("value"))
                .ok_or_else(|| FigError::malformed("missing shader boolean default"))?
                .set("boolValue", Val::Bool(*value));
            txn.set_field(*component, "componentPropDefs", Val::Arr(defs));
        }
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
        EditOp::CreateSlotContent {
            instance,
            prop,
            component,
        } => {
            let content = create_slot_content(doc, txn, alloc, *instance, prop, *component)?;
            created_ids.push(content);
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
            crate::edit::styles::check_bind(doc, *target, slot, *style)?;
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
        EditOp::BindStopVariable {
            target,
            field,
            paint_index,
            stop_index,
            variable,
        } => {
            bind_stop_color_variable(
                doc,
                txn,
                *target,
                field,
                *paint_index,
                *stop_index,
                *variable,
            )?;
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
                crate::edit::outline::check_path(&crate::edit::outline::to_bez(&fp.cmds))?;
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
            targets,
            name,
            ordered,
        } => {
            let id = vector_ops::make_boolean(
                doc,
                txn,
                alloc,
                *operation,
                targets,
                name.as_deref(),
                *ordered,
            )?;
            created_ids.push(id);
            layout_touched.push(id);
            layout_touched.extend(targets.iter().filter_map(|id| doc.node(*id)?.parent));
        }
        EditOp::ConvertToVector { target } => {
            vector_ops::convert_to_vector(doc, txn, *target)?;
            layout_touched.push(*target);
        }
        EditOp::Flatten { targets, name } => {
            let id = vector_ops::flatten(doc, txn, alloc, targets, name.as_deref())?;
            created_ids.push(id);
            layout_touched.push(id);
        }
        EditOp::ShapeBuilder { targets, regions } => {
            let id = vector_ops::shape_builder(doc, txn, alloc, targets, regions)?;
            created_ids.push(id);
            layout_touched.push(id);
        }
        EditOp::OutlineStroke { target } => {
            let id = vector_ops::outline_stroke(doc, txn, alloc, *target)?;
            created_ids.push(id);
            layout_touched.push(id);
        }
        EditOp::EditVectorNetwork { target, edits } => {
            vector_ops::edit_network(doc, txn, *target, edits)?;
            layout_touched.push(*target);
        }
        EditOp::SetVectorRegionFill {
            target,
            region,
            hex,
        } => {
            vector_ops::set_region_fill(doc, txn, *target, *region, hex)?;
        }
        EditOp::AddComponentProp {
            component,
            name,
            kind,
            default,
        } => {
            let id = component_props::add_prop(
                doc,
                txn,
                alloc,
                *component,
                name,
                *kind,
                default.as_ref(),
            )?;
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
        EditOp::SetPreferredValues {
            component,
            prop,
            values,
        } => {
            component_props::set_preferred_values(doc, txn, *component, prop, values)?;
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
        | EditOp::SetVariableScopes { .. }
        | EditOp::SetVariableCodeSyntax { .. }
        | EditOp::BindVariable { .. } => super::compile_design::compile_design_op(
            doc,
            txn,
            alloc,
            op,
            created_ids,
            layout_touched,
        )?,
        EditOp::SetMask { .. }
        | EditOp::SetLayoutGrids { .. }
        | EditOp::SetExportSettings { .. }
        | EditOp::EditExportSetting { .. }
        | EditOp::SetReactions { .. }
        | EditOp::SetFlowStart { .. }
        | EditOp::SetScrollBehavior { .. }
        | EditOp::SetOverlaySettings { .. } => {
            super::compile_proto::compile_proto_op(doc, txn, alloc, op, layout_touched)?;
        }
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

/// The `textData` the instance shows at `override_path` (master text with overrides applied).
fn shown_text_data(doc: &Document, instance: Guid, override_path: &[Guid]) -> Obj {
    let guids = std::iter::once(instance)
        .chain(override_path.iter().copied())
        .collect();
    InstancePath::new(guids)
        .and_then(|path| resolve_path(doc, &path).ok())
        .and_then(|shown| shown.data.get("textData").cloned().map(Val::into_owned))
        .and_then(|td| match td {
            Val::Obj(o) => Some(o),
            _ => None,
        })
        .unwrap_or_default()
}
