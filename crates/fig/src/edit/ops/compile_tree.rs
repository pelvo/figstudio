//! Structural and transform [`EditOp`] compilation (create, delete, duplicate, move, resize,
//! rotate, reparent) with iterative post-order subtree traversal.

use std::collections::HashSet;

use crate::clipboard::duplicate_subtree_in_doc;
use crate::edit::geometry::{
    CreateShapeParams, create_shape_node, matrix_2x3, resize_node_with_constraints,
    rotate_transform,
};
use crate::edit::schema_check::{intern_node_enum, require_finite_f32};
use crate::edit::text_runs::create_text_node;
use crate::edit::{GuidAlloc, NodePatch, Txn, fractional};
use crate::{Document, FigError, Guid, Obj, Val, intern};

use super::EditOp;
use super::batch::merge_step_into_batch;
use super::compile_props::compile_prop_op;

/// The node a fill, stroke or effect op styles. Slices hold none, so these ops refuse them.
fn paint_or_effect_target(op: &EditOp) -> Option<Guid> {
    match op {
        EditOp::SetSolidFill { target, .. }
        | EditOp::SetImageFill { target, .. }
        | EditOp::SetStroke { target, .. }
        | EditOp::SetStrokeStyle { target, .. }
        | EditOp::SetStrokeBrush { target, .. }
        | EditOp::SetBrushType { target, .. }
        | EditOp::SetScatterStrokeSettings { target, .. }
        | EditOp::SetEffects { target, .. }
        | EditOp::AddEffect { target, .. }
        | EditOp::UpdateEffect { target, .. }
        | EditOp::RemoveEffect { target, .. }
        | EditOp::MoveEffect { target, .. }
        | EditOp::SetPaints { target, .. }
        | EditOp::AddPaint { target, .. }
        | EditOp::UpdatePaint { target, .. }
        | EditOp::SetShaderFillColor { target, .. }
        | EditOp::SetShaderFillNumber { target, .. }
        | EditOp::SetShaderFillSelect { target, .. }
        | EditOp::SetShaderFillCirclePoint { target, .. }
        | EditOp::RemovePaint { target, .. }
        | EditOp::MovePaint { target, .. } => Some(*target),
        _ => None,
    }
}

pub(super) fn compile_single_op(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
    op: &EditOp,
    created_ids: &mut Vec<Guid>,
    layout_touched: &mut Vec<Guid>,
) -> Result<(), FigError> {
    if let Some(target) = paint_or_effect_target(op)
        && doc.node(target).is_some_and(|n| n.kind == "SLICE")
    {
        return Err(FigError::malformed(format!(
            "{target} is a slice; slices hold no fills, strokes or effects"
        )));
    }
    match op {
        EditOp::CreateShape {
            id,
            kind,
            parent,
            name,
            x,
            y,
            width,
            height,
            corner_radius,
            fill_hex,
            count,
            star_inner_scale,
        } => {
            let parent_node = ensure_exists(doc, *parent)?;
            if parent_node.kind == "DOCUMENT" {
                return Err(FigError::malformed(format!(
                    "cannot create {kind} directly under DOCUMENT {parent}; only CANVAS pages may live under DOCUMENT"
                )));
            }
            if matches!(kind.as_str(), "DOCUMENT" | "CANVAS") {
                return Err(FigError::malformed(format!(
                    "cannot create {kind} via create_shape"
                )));
            }
            let gid = alloc.take_or_next(*id);
            create_shape_node(
                doc,
                txn,
                gid,
                &CreateShapeParams {
                    kind: kind.clone(),
                    parent: *parent,
                    name: name.clone(),
                    x: *x,
                    y: *y,
                    width: *width,
                    height: *height,
                    corner_radius: *corner_radius,
                    fill_hex: fill_hex.clone(),
                    count: *count,
                    star_inner_scale: *star_inner_scale,
                },
            )?;
            created_ids.push(gid);
            layout_touched.push(*parent);
        }
        EditOp::CreateText {
            id,
            parent,
            x,
            y,
            characters,
            font_family,
            font_style,
            font_size,
            fill_hex,
        } => {
            let parent_node = ensure_exists(doc, *parent)?;
            if parent_node.kind == "DOCUMENT" {
                return Err(FigError::malformed(format!(
                    "cannot create TEXT directly under DOCUMENT {parent}; only CANVAS pages may live under DOCUMENT"
                )));
            }
            let gid = alloc.take_or_next(*id);
            create_text_node(
                doc,
                txn,
                gid,
                *parent,
                *x,
                *y,
                characters,
                font_family,
                font_style,
                *font_size,
                fill_hex,
            )?;
            created_ids.push(gid);
            layout_touched.push(*parent);
        }
        EditOp::CreatePage { id, name } => {
            let root = doc
                .root
                .ok_or_else(|| FigError::malformed("document has no root"))?;
            let gid = alloc.take_or_next(*id);
            let last_pos = doc
                .pages
                .last()
                .and_then(|pid| doc.node(*pid))
                .map(|n| n.position.as_str());
            let pos = fractional::between(last_pos, None);
            txn.create_node(
                gid,
                Val::Obj(Obj::from([
                    ("guid", gid.to_val()),
                    ("phase", Val::Enum(intern("CREATED"))),
                    ("type", Val::Enum(intern("CANVAS"))),
                    ("name", Val::Str(name.clone())),
                    ("visible", Val::Bool(true)),
                    // Figma's new-page background. Without all three fields Figma shows a
                    // transparent canvas.
                    ("backgroundColor", crate::edit::specs::color_val("#F5F5F5")?),
                    ("backgroundOpacity", Val::Float(1.0)),
                    ("backgroundEnabled", Val::Bool(true)),
                    (
                        "parentIndex",
                        Val::Obj(Obj::from([
                            ("guid", root.to_val()),
                            ("position", Val::Str(pos)),
                        ])),
                    ),
                ])),
            );
            created_ids.push(gid);
        }
        EditOp::DeleteNode { target } => {
            let Some(node) = doc.node(*target) else {
                return Err(FigError::malformed(format!("missing node {target}")));
            };
            if let Some(p) = node.parent {
                layout_touched.push(p);
            }
            // Delete descendants bottom-up then `target` iteratively (bounded against deep chains).
            let deleted = collect_postorder_iterative(doc, *target);
            for id in &deleted {
                txn.delete_node(*id);
            }
            super::compile_annotations::drop_measurements_to(doc, txn, &deleted);
        }
        EditOp::DuplicateNode { target, dx, dy } => {
            require_finite_f32(*dx, "duplicate dx")?;
            require_finite_f32(*dy, "duplicate dy")?;
            let (dup_txn, new_root, parent) =
                duplicate_subtree_in_doc(doc, *target, (*dx, *dy), alloc)?;
            created_ids.push(new_root);
            merge_step_into_batch(txn, dup_txn);
            layout_touched.push(parent);
        }
        EditOp::Rename { target, name } => {
            ensure_exists(doc, *target)?;
            txn.set_field(*target, "name", Val::Str(name.clone()));
        }
        EditOp::SetLayerProps {
            target,
            visible,
            locked,
            opacity,
            blend_mode,
            clip_content,
            proportions_locked,
        } => {
            let node = ensure_exists(doc, *target)?;
            let mut set = Obj::new();
            if let Some(v) = visible {
                set.insert("visible", Val::Bool(*v));
                if let Some(p) = node.parent {
                    layout_touched.push(p);
                }
            }
            if let Some(l) = locked {
                set.insert("locked", Val::Bool(*l));
            }
            if let Some(op) = opacity {
                let op = require_finite_f32(*op, "set_layer_props opacity")?;
                set.insert("opacity", Val::Float(op.clamp(0.0, 1.0)));
            }
            if let Some(bm) = blend_mode {
                let schema = doc.decoded_schema()?;
                let at = format!("node {target}");
                set.insert(
                    "blendMode",
                    intern_node_enum(&schema, "blendMode", bm, &at)?,
                );
            }
            if let Some(clip) = clip_content {
                set.insert("frameMaskDisabled", Val::Bool(!*clip));
            }
            if let Some(lock) = proportions_locked {
                set.insert("proportionsConstrained", Val::Bool(*lock));
            }
            txn.modify(*target, set, Vec::new());
        }
        EditOp::Move {
            target,
            x,
            y,
            relative,
        } => {
            require_finite_f32(*x, "move x")?;
            require_finite_f32(*y, "move y")?;
            let node = ensure_exists(doc, *target)?;
            let mut tf = node
                .data
                .get("transform")
                .cloned()
                .unwrap_or_else(|| matrix_2x3(0.0, 0.0, 0.0))
                .into_owned();
            let (nx, ny) = if *relative {
                let cx = tf.num("m02").map_or(0.0, f64::from);
                let cy = tf.num("m12").map_or(0.0, f64::from);
                (
                    require_finite_f32(cx + *x, "move x")?,
                    require_finite_f32(cy + *y, "move y")?,
                )
            } else {
                (*x, *y)
            };
            tf.set("m02", Val::Float(nx));
            tf.set("m12", Val::Float(ny));
            txn.set_field(*target, "transform", tf);
            // An Auto-Layout parent places its flow children; moving a container does not change
            // its own size or internal layout. A reflowing GRID takes the dropped cell's sibling index.
            if let Some(p) = node.parent {
                if let Some(index) =
                    crate::edit::autolayout::reflow_drop_index(doc, *target, p, (nx, ny))
                {
                    super::compile_arrange::place(doc, txn, *target, p, index)?;
                }
                layout_touched.push(p);
            }
        }
        EditOp::Resize {
            target,
            width,
            height,
        } => {
            let before_patches = txn.patches.len();
            resize_node_with_constraints(doc, txn, *target, *width, *height)?;
            layout_touched.push(*target);
            for (id, patch) in &txn.patches[before_patches..] {
                if *id != *target
                    && matches!(patch, NodePatch::Modify { set, .. } if set.contains_key("size"))
                {
                    layout_touched.push(*id);
                }
            }
        }
        EditOp::Rotate {
            target,
            degrees,
            pivot,
        } => {
            let node = ensure_exists(doc, *target)?;
            let pivot = match pivot {
                super::Pivot::TopLeft => (0.0, 0.0),
                super::Pivot::Center => {
                    let (w, h) = crate::edit::space::size(&node.data);
                    (w * 0.5, h * 0.5)
                }
            };
            let next_tf = rotate_transform(node.data.get("transform"), *degrees, pivot)?;
            txn.set_field(*target, "transform", next_tf);
            if let Some(p) = node.parent {
                layout_touched.push(p);
            }
        }
        EditOp::Reparent {
            target,
            new_parent,
            index,
            keep_position,
        } => {
            let node = ensure_exists(doc, *target)?;
            let parent = ensure_exists(doc, *new_parent)?;
            if node.kind == "DOCUMENT" {
                return Err(FigError::malformed(format!(
                    "cannot reparent DOCUMENT root {target}"
                )));
            }
            if node.kind == "CANVAS" && parent.kind != "DOCUMENT" {
                return Err(FigError::malformed(format!(
                    "cannot reparent CANVAS page {target} under {} {new_parent}; CANVAS pages must live directly under DOCUMENT",
                    parent.kind
                )));
            }
            if node.kind != "CANVAS" && parent.kind == "DOCUMENT" {
                return Err(FigError::malformed(format!(
                    "cannot reparent {} {target} directly under DOCUMENT {new_parent}; only CANVAS pages may live under DOCUMENT",
                    node.kind
                )));
            }
            if let Some(old_p) = node.parent {
                layout_touched.push(old_p);
            }
            layout_touched.push(*new_parent);
            let others = doc
                .children(*new_parent)
                .iter()
                .filter(|&&id| id != *target)
                .count();
            super::compile_arrange::place(doc, txn, *target, *new_parent, index.unwrap_or(others))?;
            if *keep_position && node.parent != Some(*new_parent) {
                let world = crate::edit::space::world_transform(doc, *target);
                let local = crate::edit::space::world_transform(doc, *new_parent)
                    .inverse()
                    .ok_or_else(|| FigError::malformed(format!("{new_parent} cannot be inverted")))?
                    .compose(world);
                txn.set_field(*target, "transform", local.to_val());
            }
        }
        EditOp::Group { .. }
        | EditOp::FrameSelection { .. }
        | EditOp::Ungroup { .. }
        | EditOp::Align { .. }
        | EditOp::Distribute { .. }
        | EditOp::Flip { .. }
        | EditOp::Reorder { .. } => super::compile_arrange::compile_arrange_op(
            doc,
            txn,
            alloc,
            op,
            created_ids,
            layout_touched,
        )?,
        EditOp::AddAnnotation { .. }
        | EditOp::EditAnnotation { .. }
        | EditOp::RemoveAnnotation { .. }
        | EditOp::AddAnnotationCategory { .. }
        | EditOp::EditAnnotationCategory { .. }
        | EditOp::RemoveAnnotationCategory { .. }
        | EditOp::AddMeasurement { .. }
        | EditOp::RemoveMeasurement { .. } => {
            super::compile_annotations::compile_annotation_op(doc, txn, alloc, op)?
        }
        EditOp::SetKeyframe { .. }
        | EditOp::SetKeyframeVector { .. }
        | EditOp::InsertKeyframeVector { .. }
        | EditOp::DeleteKeyframe { .. }
        | EditOp::MoveKeyframe { .. }
        | EditOp::CreateMotionTrack { .. } => {
            super::compile_motion::compile_motion_op(doc, txn, alloc, op, created_ids)?
        }
        other => compile_prop_op(doc, txn, alloc, other, created_ids, layout_touched)?,
    }
    Ok(())
}

pub(super) fn ensure_exists(doc: &Document, id: Guid) -> Result<&crate::Node, FigError> {
    doc.node(id)
        .ok_or_else(|| FigError::malformed(format!("node {id} does not exist")))
}

/// Iterative post-order traversal (children before parent) so deep hierarchies never overflow the
/// call stack (M-PANIC / Ground Rule 5).
fn collect_postorder_iterative(doc: &Document, root: Guid) -> Vec<Guid> {
    let mut out = Vec::new();
    let mut visited = HashSet::new();
    let mut stack: Vec<(Guid, bool)> = vec![(root, false)];
    while let Some((id, expanded)) = stack.pop() {
        if expanded {
            out.push(id);
            continue;
        }
        if !visited.insert(id) {
            continue;
        }
        stack.push((id, true));
        for &child in doc.children(id).iter().rev() {
            if !visited.contains(&child) {
                stack.push((child, false));
            }
        }
    }
    out
}
