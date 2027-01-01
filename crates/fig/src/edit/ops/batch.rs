//! Batch execution, paste transaction merging, and ancestor-scoped Auto-Layout derive pass.

use std::cmp::Reverse;
use std::collections::HashSet;

use crate::clipboard::{decode_clipboard_html, paste_kiwi_into};
use crate::edit::autolayout::try_append_auto_layout_patches_for_touched;
use crate::edit::geometry::{
    SHAPE_GEOMETRY_INPUTS, TEXT_LAYOUT_INPUTS, patch_touches_any, sync_derived_caches_in_txn,
};
use crate::edit::groups::{is_group, refit};
use crate::edit::styles_vars::import_image_bytes;
use crate::edit::{Dirty, GuidAlloc, History, NodePatch, Txn};
use crate::{Document, FigError, Guid, Obj};

use super::compile_components::recompute_boolean_node;
use super::compile_tree::compile_single_op;
use super::{EditBatchReport, EditOp};

/// Executes `ops` atomically against `doc` and `history` (or simulates without mutating when
/// `dry_run` is `true`).
pub fn execute_edit_ops(
    doc: &mut Document,
    history: &mut History,
    ops: &[EditOp],
    label: Option<&str>,
    coalesce_key: Option<&str>,
    dry_run: bool,
) -> Result<(EditBatchReport, Dirty), FigError> {
    if ops.is_empty() {
        return Ok((
            EditBatchReport {
                applied: !dry_run,
                revision: doc.revision,
                undo_depth: history.undo_len(),
                redo_depth: history.redo_len(),
                ..Default::default()
            },
            Dirty::default(),
        ));
    }

    let mut staged = clone_document_shell(doc);
    let mut alloc = GuidAlloc::for_document(&staged);
    let mut batch_txn = Txn::new(label.unwrap_or("Apply edits"));
    if let Some(ck) = coalesce_key {
        batch_txn = batch_txn.with_coalesce(ck);
    }

    let mut created_ids = Vec::new();
    let mut touched_for_layout: Vec<Guid> = Vec::new();
    let mut groups_to_refit = HashSet::new();

    for op in ops {
        let mut step_txn = Txn::new("step");
        compile_single_op(
            &staged,
            &mut step_txn,
            &mut alloc,
            op,
            &mut created_ids,
            &mut touched_for_layout,
        )?;
        if !step_txn.is_empty() {
            apply_step(
                &mut staged,
                &mut batch_txn,
                step_txn,
                &mut touched_for_layout,
                Some(&mut groups_to_refit),
            )?;
        }
        if matches!(
            op,
            EditOp::SetVariableValue { .. }
                | EditOp::SetVariableColor { .. }
                | EditOp::SetVariableMode { .. }
                | EditOp::RemoveVariableMode { .. }
        ) {
            // The next op can read geometry or layout fields supplied by a binding.
            let mut refresh = Txn::new("variables");
            touched_for_layout.extend(crate::edit::variables::refresh_bound(
                &staged,
                &mut refresh,
            )?);
            if !refresh.is_empty() {
                apply_step(
                    &mut staged,
                    &mut batch_txn,
                    refresh,
                    &mut touched_for_layout,
                    Some(&mut groups_to_refit),
                )?;
            }
        }
    }

    // Refitting shifts the group's local origin. Keep it stable until all batch ops have run.
    repair_containers(
        &mut staged,
        &mut batch_txn,
        &groups_to_refit,
        &mut touched_for_layout,
        None,
    )?;
    let al_adjustments = run_autolayout_pass(&mut staged, &mut batch_txn, &touched_for_layout)?;

    if dry_run {
        let mut dirty_pages: Vec<Guid> = batch_txn
            .patches
            .iter()
            .flat_map(|(id, _)| [doc.page_of(*id), staged.page_of(*id)])
            .flatten()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        dirty_pages.sort();
        let mut touched: Vec<Guid> = batch_txn
            .patches
            .iter()
            .map(|(id, _)| *id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        touched.sort();
        return Ok((
            EditBatchReport {
                applied: false,
                revision: doc.revision,
                created_ids,
                touched_nodes: touched,
                dirty_pages,
                auto_layout_adjustments: al_adjustments,
                undo_depth: history.undo_len(),
                redo_depth: history.redo_len(),
            },
            Dirty::default(),
        ));
    }

    let dirty = history.execute(doc, batch_txn)?;
    let mut touched_nodes: Vec<Guid> = dirty.nodes.iter().copied().collect();
    touched_nodes.sort();
    let mut dirty_pages: Vec<Guid> = dirty.pages.iter().copied().collect();
    dirty_pages.sort();

    Ok((
        EditBatchReport {
            applied: true,
            revision: doc.revision,
            created_ids,
            touched_nodes,
            dirty_pages,
            auto_layout_adjustments: al_adjustments,
            undo_depth: history.undo_len(),
            redo_depth: history.redo_len(),
        },
        dirty,
    ))
}

/// Imports an image into `doc` via `history` and returns `(sha1_hex, Dirty)`.
pub fn execute_import_image(
    doc: &mut Document,
    history: &mut History,
    bytes: Vec<u8>,
) -> Result<(String, Dirty), FigError> {
    let mut txn = Txn::new("Import image");
    let hash = import_image_bytes(&mut txn, bytes)?;
    let dirty = history.execute(doc, txn)?;
    Ok((hash, dirty))
}

/// Pastes Figma HTML clipboard (or base64 kiwi) into `doc` via `history` as a single undoable
/// [`Txn`] (merging any resulting Auto-Layout adjustments into the same history entry).
pub fn execute_paste_html(
    doc: &mut Document,
    history: &mut History,
    html: &str,
    target_parent: Guid,
    offset: (f64, f64),
) -> Result<(Vec<Guid>, Dirty), FigError> {
    let payload = decode_clipboard_html(html)?;
    let (mut batch_txn, roots) = paste_kiwi_into(doc, &payload.kiwi_bytes, target_parent, offset)?;
    for (hash, bytes) in payload.images {
        if !doc.images.contains_key(&hash) && !doc.lazy_images.contains_key(&hash) {
            batch_txn.add_images.push((hash, bytes));
        }
    }
    let mut staged = clone_document_shell(doc);
    staged.apply_txn(&batch_txn)?;
    let mut layout_touched = vec![target_parent];
    let mut paste_dirty = HashSet::new();
    collect_group_ancestors(&staged, target_parent, &mut paste_dirty);
    for &root in &roots {
        collect_visible_boolean_ancestors(&staged, root, false, &mut paste_dirty);
    }
    repair_containers(
        &mut staged,
        &mut batch_txn,
        &paste_dirty,
        &mut layout_touched,
        None,
    )?;
    run_autolayout_pass(&mut staged, &mut batch_txn, &layout_touched)?;
    let dirty = history.execute(doc, batch_txn)?;
    Ok((roots, dirty))
}

const BOOLEAN_OPERAND_EXTRA_KEYS: &[&str] = &[
    "parentIndex",
    "transform",
    "visible",
    "fillGeometry",
    "booleanOperation",
    "type",
];

fn patch_affects_boolean_operand(set: &Obj, unset: &[String]) -> bool {
    patch_touches_any(set, unset, BOOLEAN_OPERAND_EXTRA_KEYS)
        || patch_touches_any(set, unset, SHAPE_GEOMETRY_INPUTS)
}

/// Collects `BOOLEAN_OPERATION` ancestors reachable from `start` without crossing a hidden node.
fn collect_visible_boolean_ancestors(
    doc: &Document,
    start: Guid,
    include_self: bool,
    out: &mut HashSet<Guid>,
) {
    let mut cur = Some(start);
    let mut seen = HashSet::new();
    let mut first = true;
    while let Some(id) = cur {
        if !seen.insert(id) {
            break;
        }
        let Some(node) = doc.node(id) else { break };
        if (!first || include_self) && node.kind == "BOOLEAN_OPERATION" {
            out.insert(id);
        }
        if node.data.flag("visible") == Some(false) {
            break;
        }
        first = false;
        cur = node.parent;
    }
}

fn collect_group_ancestors(doc: &Document, start: Guid, out: &mut HashSet<Guid>) {
    let mut cur = Some(start);
    let mut seen = HashSet::new();
    while let Some(node) = cur.and_then(|id| doc.node(id)) {
        if !seen.insert(node.id) {
            break;
        }
        if is_group(node) {
            out.insert(node.id);
        }
        cur = node.parent;
    }
}

fn collect_dirty_containers(
    doc: &Document,
    step_txn: &Txn,
    after: bool,
    out: &mut HashSet<Guid>,
) -> Result<(), FigError> {
    for (id, patch) in &step_txn.patches {
        let bounds_changed = match patch {
            NodePatch::Create { .. } => after,
            NodePatch::Delete => !after,
            NodePatch::Modify { set, unset } => patch_touches_any(
                set,
                unset,
                &["parentIndex", "type", "resizeToFit", "transform", "size"],
            ),
        };
        if bounds_changed {
            collect_group_ancestors(doc, *id, out);
        }
        match patch {
            NodePatch::Delete if !after => collect_visible_boolean_ancestors(doc, *id, false, out),
            NodePatch::Create { .. } if after => {
                collect_visible_boolean_ancestors(doc, *id, false, out);
            }
            NodePatch::Modify { set, unset } => {
                if doc.node(*id).is_some_and(|n| n.kind == "TEXT")
                    && patch_touches_any(set, unset, TEXT_LAYOUT_INPUTS)
                    && !set.contains_key("fillGeometry")
                {
                    let mut text_ancestors = HashSet::new();
                    collect_visible_boolean_ancestors(doc, *id, false, &mut text_ancestors);
                    if !text_ancestors.is_empty() {
                        return Err(FigError::malformed(format!(
                            "cannot edit TEXT operand {id} inside BOOLEAN_OPERATION without authoritative replacement fillGeometry"
                        )));
                    }
                }
                let mut ancestors = HashSet::new();
                if patch_affects_boolean_operand(set, unset) {
                    collect_visible_boolean_ancestors(doc, *id, false, &mut ancestors);
                }
                if !after
                    && !ancestors.is_empty()
                    && patch_touches_any(set, unset, &["size"])
                    && !set.contains_key("fillGeometry")
                    && !unset.iter().any(|u| u == "fillGeometry")
                    && doc
                        .node(*id)
                        .is_some_and(|n| n.kind == "VECTOR" && n.data.get("fillGeometry").is_some())
                {
                    return Err(FigError::malformed(format!(
                        "cannot resize VECTOR operand {id} inside BOOLEAN_OPERATION without vectorData.vectorNetworkBlob and normalizedSize"
                    )));
                }
                out.extend(ancestors);
                if doc.node(*id).is_some_and(|n| n.kind == "BOOLEAN_OPERATION")
                    && !set.contains_key("fillGeometry")
                {
                    if patch_touches_any(set, unset, &["size"]) {
                        return Err(FigError::malformed(format!(
                            "cannot resize BOOLEAN_OPERATION {id}: derived boolean geometry cannot be resized without operand scaling"
                        )));
                    }
                    if (after && set.contains_key("type"))
                        || patch_touches_any(set, unset, &["booleanOperation"])
                        || patch_touches_any(set, unset, SHAPE_GEOMETRY_INPUTS)
                    {
                        out.insert(*id);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn apply_step(
    staged: &mut Document,
    batch_txn: &mut Txn,
    mut step_txn: Txn,
    touched_for_layout: &mut Vec<Guid>,
    groups_to_refit: Option<&mut HashSet<Guid>>,
) -> Result<(), FigError> {
    sync_derived_caches_in_txn(staged, &mut step_txn);
    let mut dirty = HashSet::new();
    collect_dirty_containers(staged, &step_txn, false, &mut dirty)?;
    staged.apply_txn(&step_txn)?;

    let mut after = HashSet::new();
    collect_dirty_containers(staged, &step_txn, true, &mut after)?;
    let created: HashSet<Guid> = step_txn
        .patches
        .iter()
        .filter_map(|(id, p)| matches!(p, NodePatch::Create { .. }).then_some(*id))
        .collect();
    dirty.extend(after.into_iter().filter(|id| !created.contains(id)));

    merge_step_into_batch(batch_txn, step_txn);
    repair_containers(
        staged,
        batch_txn,
        &dirty,
        touched_for_layout,
        groups_to_refit,
    )
}

fn repair_containers(
    staged: &mut Document,
    batch_txn: &mut Txn,
    dirty: &HashSet<Guid>,
    touched_for_layout: &mut Vec<Guid>,
    mut groups_to_refit: Option<&mut HashSet<Guid>>,
) -> Result<(), FigError> {
    let mut closed = dirty.clone();
    for &id in dirty {
        collect_group_ancestors(staged, id, &mut closed);
        if staged
            .node(id)
            .is_some_and(|n| n.kind == "BOOLEAN_OPERATION")
        {
            collect_visible_boolean_ancestors(staged, id, true, &mut closed);
        }
    }
    let depth_of = |mut cur: Option<Guid>| -> usize {
        let (mut d, mut seen) = (0usize, HashSet::new());
        while let Some(pid) = cur.and_then(|id| staged.node(id)).and_then(|n| n.parent) {
            if !seen.insert(pid) {
                break;
            }
            d += 1;
            cur = Some(pid);
        }
        d
    };
    let mut ordered: Vec<(usize, Guid)> = closed
        .into_iter()
        .filter(|&id| {
            staged
                .node(id)
                .is_some_and(|n| is_group(n) || n.kind == "BOOLEAN_OPERATION")
        })
        .map(|id| (depth_of(Some(id)), id))
        .collect();
    ordered.sort_by_key(|&(depth, id)| (Reverse(depth), id));

    for (_, id) in ordered {
        let mut derived = Txn::new("update container geometry");
        if staged.node(id).is_some_and(is_group) {
            if let Some(groups) = groups_to_refit.as_deref_mut() {
                groups.insert(id);
                continue;
            }
            refit(staged, id, &mut derived);
            sync_derived_caches_in_txn(staged, &mut derived);
        } else {
            recompute_boolean_node(staged, id, &mut derived)?;
        }
        if !derived.is_empty() {
            staged.apply_txn(&derived)?;
            merge_step_into_batch(batch_txn, derived);
            touched_for_layout.push(id);
        }
    }
    Ok(())
}

fn run_autolayout_pass(
    staged: &mut Document,
    batch_txn: &mut Txn,
    initial_touched: &[Guid],
) -> Result<usize, FigError> {
    let mut al_adjustments = 0usize;
    let mut pending = initial_touched.to_vec();
    for _ in 0..4 {
        if pending.is_empty() {
            break;
        }
        let mut next_pending = Vec::new();
        for root in topmost_autolayout_ancestors(staged, &pending) {
            let mut al_txn = Txn::new("autolayout");
            al_adjustments += try_append_auto_layout_patches_for_touched(
                staged,
                Some(root),
                Some(&pending),
                &mut al_txn,
            )?;
            if !al_txn.is_empty() {
                apply_step(staged, batch_txn, al_txn, &mut next_pending, None)?;
            }
        }
        pending = next_pending;
    }
    if !pending.is_empty() {
        return Err(FigError::malformed(
            "auto-layout and container geometry updates did not converge",
        ));
    }
    Ok(al_adjustments)
}

/// Finds the deduplicated topmost Auto-Layout container ancestors covering `touched`.
fn topmost_autolayout_ancestors(doc: &Document, touched: &[Guid]) -> Vec<Guid> {
    let mut candidates: HashSet<Guid> = HashSet::new();
    for &start in touched {
        let mut cur = Some(start);
        let mut seen = HashSet::new();
        let mut highest_al: Option<Guid> = None;
        while let Some(id) = cur {
            if !seen.insert(id) {
                break;
            }
            let Some(node) = doc.node(id) else { break };
            if matches!(
                node.data.text("stackMode"),
                Some("HORIZONTAL" | "VERTICAL" | "GRID")
            ) {
                highest_al = Some(id);
            }
            cur = node.parent;
        }
        if let Some(top) = highest_al {
            candidates.insert(top);
        }
    }
    // Filter out any candidate that still has another candidate as an ancestor.
    let mut roots: Vec<Guid> = candidates
        .iter()
        .copied()
        .filter(|&id| {
            let mut p = doc.node(id).and_then(|n| n.parent);
            let mut seen = HashSet::new();
            while let Some(anc) = p {
                if !seen.insert(anc) {
                    break;
                }
                if candidates.contains(&anc) {
                    return false;
                }
                p = doc.node(anc).and_then(|n| n.parent);
            }
            true
        })
        .collect();
    roots.sort();
    roots
}

pub(crate) fn merge_step_into_batch(batch: &mut Txn, step: Txn) {
    batch.patches.extend(step.patches);
    batch.add_blobs.extend(step.add_blobs);
    for (h, b) in step.add_images {
        if !batch.add_images.iter().any(|(eh, _)| eh == &h) {
            batch.add_images.push((h, b));
        }
    }
}

fn clone_document_shell(doc: &Document) -> Document {
    Document {
        instance: doc.instance,
        lineage: doc.lineage,
        image_instance: doc.image_instance,
        revision: doc.revision,
        prelude: doc.prelude.clone(),
        format_version: doc.format_version,
        file_name: doc.file_name.clone(),
        nodes: doc.nodes.clone(),
        index: doc.index.clone(),
        children: doc.children.clone(),
        root: doc.root,
        pages: doc.pages.clone(),
        internal_pages: doc.internal_pages.clone(),
        blobs: doc.blobs.clone(),
        images: Default::default(),
        lazy_images: Default::default(),
        thumbnail: None,
        source: doc.source.clone(),
    }
}

/// Returns concise JSON-schema-like documentation of all supported [`EditOp`] variants for MCP agents.
pub fn describe_edit_ops_markdown() -> &'static str {
    concat!(
        "# Supported `apply_edits` Operations (`op` tag)\n\n",
        "- `create_shape`: `{ kind: FRAME|SECTION|GROUP|ROUNDED_RECTANGLE|ELLIPSE|LINE|REGULAR_POLYGON|STAR, parent, name?, x, y, width, height, corner_radius?, fill_hex?, count?, star_inner_scale? }`\n",
        "- `create_text`: `{ parent, x, y, characters, font_family?, font_style?, font_size?, fill_hex? }`\n",
        "- `create_page`: `{ name }`\n",
        "- `delete_node`: `{ target }`\n",
        "- `duplicate_node`: `{ target, dx?, dy? }`\n",
        "- `rename`: `{ target, name }`\n",
        "- `set_layer_props`: `{ target, visible?, locked?, opacity?, blend_mode?, clip_content?, proportions_locked? }`\n",
        "- `move`: `{ target, x, y, relative? }`\n",
        "- `resize`: `{ target, width, height }` (propagates constraints & rebuilds geometry)\n",
        "- `rotate`: `{ target, degrees }` (clockwise-positive in screen space; optional `pivot`: `top_left` (default) or `center`)\n",
        "- `reparent`: `{ target, new_parent, index?, keep_position? }` (keep_position: stays put on the page)\n",
        "- `group` / `frame_selection`: `{ targets: [sibling ids], name? }` (wraps in place; groups refit to their children after every edit)\n",
        "- `ungroup`: `{ target }`\n",
        "- `align`: `{ targets, edge: left|h_center|right|top|v_center|bottom, to?: selection|parent }` (one target aligns to its parent)\n",
        "- `distribute`: `{ targets, axis: horizontal|vertical, spacing? }` (equal gaps, or a fixed gap)\n",
        "- `flip`: `{ target, axis: horizontal|vertical }`\n",
        "- `reorder`: `{ target, to: front|back|forward|backward }`\n",
        "- `set_corner_radii`: `{ target, radii: [tl, tr, br, bl], smoothing? }`\n",
        "- `set_constraints`: `{ target, horizontal?: MIN|CENTER|MAX|STRETCH|SCALE, vertical? }`\n",
        "- `set_auto_layout`: `{ target, mode: NONE|HORIZONTAL|VERTICAL|GRID, spacing?, counter_spacing?, padding?: [top,right,bottom,left], primary_sizing?: FIXED|HUG, counter_sizing?: FIXED|HUG, primary_align?: MIN|CENTER|MAX|SPACE_BETWEEN, counter_align?: MIN|CENTER|MAX|BASELINE, wrap? }`\n",
        "- `set_auto_layout_child`: `{ target, primary_fill?, counter_stretch?, positioning?: AUTO|ABSOLUTE, min_size?: [w|null,h|null], max_size?: [w|null,h|null] }` (`null` clears that axis; min must not exceed max)\n",
        "- `set_auto_layout_grid_child`: `{ target, column?: n, row?: n (one-based, explicit grids only), column_span?: n (1 to the grid's columns), row_span?: n (1 to the row count or implicit child count), align_horizontal?: AUTO|MIN|CENTER|MAX, align_vertical?: AUTO|MIN|CENTER|MAX }`\n",
        "- `set_auto_layout_grid_track`: `{ target: anchor child (the first child placed in the track), axis: COLUMN|ROW, sizing: FIXED|FLEX|HUG, value? (px for FIXED, weight for FLEX, non-negative, ignored for HUG) }`\n",
        "- `set_shader_fill_color`: `{ target, index, prop, hex?: #RRGGBB, opacity?: 0..1 }` changes an existing literal custom fill color by paint index and definition ID. Omitted channels are preserved.\n",
        "- `set_shader_fill_select`: `{ target, index, prop, value }` picks an option of an existing numeric select on a custom fill by paint index and definition ID. The value must equal one option's number exactly; options need distinct labels and numbers, and the current value must be one of them. Nothing else is changed.\n",
        "- `set_shader_fill_number`: `{ target, index, prop, value }` changes an existing literal custom fill slider number by paint index and definition ID. The value must be within the definition's literal min and max.\n",
        "- `set_shader_fill_circle_point`: `{ target, index, prop, center_x, center_y, radius, angle }` changes an existing literal circle-point assignment of a custom fill. Only `varValue` is written; a legacy `value` copy is left as it is. The radius must be within the definition's literal bounds.\n",
        "- `set_shader_bool_default`: `{ component, prop, value }` changes an existing literal boolean default on a custom fill code component.\n",
        "- `set_solid_fill`: `{ target, hex: \"#RRGGBB\" | null }`\n",
        "- `set_image_fill`: `{ target, sha1_hex, scale_mode?: FILL|FIT|CROP|TILE, opacity? }`\n",
        "- `set_stroke`: `{ target, hex: \"#RRGGBB\" | null, weight?, align?: INSIDE|CENTER|OUTSIDE }`\n",
        "- `set_effects`: `{ target, effects?: [effect], drop_shadow?: { inner?, rgba:[r,g,b,a], offset:[x,y], radius, spread? }, blur_radius?, background_blur? }` (`effects` replaces the whole list)\n",
        "- `add_effect`: `{ target, effect, index? }` / `update_effect`: `{ target, index, patch: { visible?, hex?, offset?, radius?, spread?, show_behind?, blend_mode? } }` / `remove_effect`: `{ target, index }` / `move_effect`: `{ target, from, to }`\n",
        "  - effect: `{ type: drop_shadow|inner_shadow, hex?: \"#RRGGBBAA\", offset?: [x,y], radius?, spread?, show_behind?, visible?, blend_mode? }` or `{ type: layer_blur|background_blur, radius, visible? }`\n",
        "- `set_paints`: `{ target, slot: fill|stroke, paints: [paint] }` / `add_paint`: `{ target, slot, paint, index? }` / `update_paint`: `{ target, slot, index, patch: { visible?, opacity?, blend_mode?, hex?, stops?, handles?: [[x,y],[x,y]] (replace transform), handle?: { handle: centre|rim_x|rim_y, to: [x,y] } (radial, angular), scale?, rotation?, filters? } }` / `remove_paint`: `{ target, slot, index }` / `move_paint`: `{ target, slot, from, to }` (editing a styled list detaches the style)\n",
        "  - paint: `{ type: solid, hex, opacity?, visible?, blend_mode? }`, `{ type: gradient, kind: linear|radial|angular|diamond, stops: [{ position, hex }], from?: [x,y], to?: [x,y], ... }` (handles in the layer's unit square), or `{ type: image, hash, scale?: fill|fit|crop|tile, rotation?, tile_scale?, filters?: { exposure, contrast, saturation, temperature, tint, highlights, shadows } }`\n",
        "  - pattern paint: `{ type: pattern, source: \"session:local\", scale, spacing?: [x,y], tile_type?: rectangular|horizontal_hexagonal|vertical_hexagonal, alignment?: [horizontal,vertical], opacity?, visible?, blend_mode? }`. Spacing is a non-negative fraction of the tile on each axis; alignment values are start|center|end. Defaults are zero spacing, rectangular and start on both axes. Center, end and hexagonal settings are stored but not drawn yet; negative spacing is rejected.\n",
        "  - pattern `update_paint` patch fields: `{ source?, tile_scale?, spacing_x?, spacing_y?, tile_type?, horizontal_alignment?, vertical_alignment? }`; unset fields are preserved.\n",
        "- `set_stroke_brush`: `{ target, brush_guid }` (null clears) / `set_brush_type`: `{ target, brush_type: STRETCH|SCATTER }` / `set_scatter_stroke_settings`: `{ target, gap, wiggle, angular_jitter, rotation, size_jitter }`\n",
        "- `set_stroke_style`: `{ target, weight?, align?: INSIDE|CENTER|OUTSIDE, cap?: NONE|ROUND|SQUARE|..., join?: MITER|BEVEL|ROUND, miter_limit?, dashes?: [dash, gap, ...] ([] = solid), sides?: [top, right, bottom, left] }`\n",
        "- `set_text`: `{ target, characters }`\n",
        "- `splice_text`: `{ target, utf16_start, utf16_delete_len, insert }`\n",
        "- `style_text_range`: `{ target, utf16_start, utf16_end, style: { font_family?, font_style?, font_size?, fill_hex?, text_decoration?, text_case?, letter_spacing_px?, line_height_px?, link_url? (empty clears), list_type?: PLAIN|ORDERED_LIST|UNORDERED_LIST } }`\n",
        "- `set_typography`: `{ target, font_family?, font_style?, font_size?, align_horizontal?, auto_resize?, line_height?: \"auto\" | { px } | { percent }, letter_spacing?: { px } | { percent }, paragraph_spacing?, paragraph_indent?, hanging_punctuation?, hanging_list?, align_vertical?: TOP|CENTER|BOTTOM, decoration?: NONE|UNDERLINE|STRIKETHROUGH, case?: ORIGINAL|UPPER|LOWER|TITLE|SMALL_CAPS|SMALL_CAPS_FORCED, truncate?, max_lines? }` (text edits require a `TEXT` target; whole-text settings clear the same setting on character runs; outline-changing edits on a `TEXT` operand inside a visible `BOOLEAN_OPERATION` are rejected without replacement `fillGeometry`)\n",
        "  - Text edits require a `TEXT` target. Outline-changing edits on a `TEXT` operand inside a visible `BOOLEAN_OPERATION` require replacement `fillGeometry`.\n",
        "- `set_instance_override`: `{ instance, override_path: [\"1:2\", ...], characters?, visible?, fill_hex?, opacity?, fields?: { field: value } }` (`fields` in the `patch_raw` value form, schema-checked; structural fields refused)\n",
        "- `add_component_prop`: `{ component, name, kind: bool|text|instance_swap|slot, default?: { kind, value } }` (id in `created_ids`; `default` is required except for `slot`) / `edit_component_prop`: `{ component, prop, name?, default? }` / `remove_component_prop`: `{ component, prop }` / `set_preferred_values`: `{ component, prop, values: [guid] }` (instance_swap only; each value must be a local component or set with a library key; `[]` clears)\n",
        "- `bind_component_prop`: `{ node, prop }` (bool → visibility, text → characters of a TEXT layer, instance_swap → a nested instance) / `unbind_component_prop`: `{ node, kind }`\n",
        "- `combine_as_variants`: `{ components: [sibling component ids], name? }` (names like `Size=Large, State=Hover` become variant properties) / `add_variant`: `{ from }`\n",
        "- `reset_instance_override`: `{ instance, override_path?, field? }`\n",
        "- `set_component_prop`: `{ instance, prop, kind: bool|text|number|instance_swap|slot, value }` (`slot`: `value` is the `FRAME` id of an `isSlotContent` content frame on the internal canvas; it must not contain the instance)\n",
        "- `create_slot_content`: `{ instance, prop, component? }` (creates the content frame of a `SLOT` property on the internal canvas, fills the slot with it and places `component` (a local `SYMBOL`) inside when given; one undo step; the created frame id is in `created_ids`)\n",
        "- `switch_variant`: `{ instance, variants: [[\"Size\", \"Large\"]] }`\n",
        "- `swap_instance`: `{ instance, symbol }`\n",
        "- `detach_instance`: `{ instance }`\n",
        "- `create_component`: `{ frame }` / `instantiate_component`: `{ symbol, parent, x, y }`\n",
        "- `bind_style`: `{ target, slot: fill|stroke|text|effect|grid, style: \"1:2\" | null }` / `create_fill_style`: `{ name, hex }`\n",
        "- `bind_paint_variable`: `{ target, field?: fillPaints|strokePaints, paint_index?, variable: \"1:2\" | null }` / `bind_stop_variable`: `{ target, field?: fillPaints|strokePaints, paint_index?, stop_index, variable: \"1:2\" | null }` (one gradient stop; a COLOR variable only)\n",
        "- `set_variable_mode`: `{ container, collection, mode: \"1:2\" | null }`\n",
        "- `set_variable_color`: `{ variable, mode, hex }`\n",
        "- `set_vector_region_fill`: `{ target, region, hex }` replaces one vector network region's explicit, unlinked fill with a solid colour. `region` is the zero-based network region index. The region must have its own fill override.\n",
        "- `set_vector_network`: `{ target, network }` / `edit_vector_network`: `{ target, edits: [{ edit: move_vertex, index, x, y } | { edit: add_vertex, x, y } | { edit: remove_vertex, index } | { edit: set_handles, segment, start: [dx,dy], end: [dx,dy] } | { edit: add_segment, start, end } | { edit: remove_segment, index } | { edit: add_region, loops: [[segment ids]], even_odd? } | { edit: remove_region, index }] }`\n",
        "- `boolean_combine`: `{ operation: Union|Subtract|Intersect|Exclude, targets: [2+ sibling ids], name? }` (operand order follows sibling order)\n",
        "  - `boolean_combine`: `{ operation: Union|Subtract|Intersect|Exclude, a, b, name? }` (ordered pair)\n",
        "- `shape_builder`: `{ targets, regions }` (replace up to eight sibling outlines with the selected zero-based regions, in ascending overlap mask order)\n",
        "- `convert_to_vector`: `{ target }` (rectangle, ellipse, polygon, star, line) / `flatten`: `{ targets, name? }` / `outline_stroke`: `{ target }`\n",
        "- `create_style`: `{ kind: paint|text|effect|grid, name, from_node?, paints?: [paint], effects?: [effect] }` (id in `created_ids`) / `update_style`: `{ style, name?, from_node?, paints?, effects? }` (every layer using it updates) / `delete_style`: `{ style }` (layers keep the look, detached)\n",
        "- `create_variable_collection`: `{ name, modes?: [names] }` (`created_ids`: collection, then modes) / `add_variable_mode`: `{ collection, name }` / `rename_variable_mode`: `{ collection, mode, name }` / `remove_variable_mode`: `{ collection, mode }`\n",
        "- `create_variable`: `{ collection, name, kind: color|number|string|bool, value: { color: \"#hex\" } | { number } | { string } | { bool } | { alias: \"id\" } }` / `set_variable_value`: `{ variable, mode, value }` (also accepts `\"use_resolved\"` to replace that mode's alias with its resolved value; bound layers update) / `rename_variable`: `{ variable, name }` / `delete_variable`: `{ variable }` (users keep their values)\n",
        "- `set_keyframe`: `{ track, time_us, value, easing?: [p1x, p1y, p2x, p2y] }` (updates the keyframe of an existing `KEYFRAME_TRACK` at `time_us` in \u{b5}s, or inserts one, which needs `easing`; track keyframes must be FLOAT) / `set_keyframe_vector`: `{ track, time_us, x, y }` (sets the point of an existing keyframe of a VECTOR track, e.g. `MOTION_TRANSLATION_XY`; never inserts) / `insert_keyframe_vector`: `{ track, time_us, x, y }` (adds a keyframe to a VECTOR track at a time with no key, copying the nearest key's easing; refuses an occupied time) / `delete_keyframe`: `{ track, time_us }` (a track keeps at least one keyframe) / `move_keyframe`: `{ track, time_us, new_time_us }` (moves the existing keyframe with its id and fields intact; refuses occupied times) / `create_motion_track`: `{ layer, property }` (adds a track driving `property` of `layer`, one of OPACITY, WIDTH, MOTION_TRANSLATION_X/Y, MOTION_SCALE_X/Y, with a key at 0 \u{b5}s holding the layer's current value; refuses a property the layer already binds)\n",
        "- `bind_variable`: `{ target, field: corner_radius|opacity|stroke_weight|item_spacing|padding_left|padding_top|padding_right|padding_bottom|width|height|font_size|paragraph_spacing|visible|characters, variable: \"id\" | null }` (colours bind to paints with `bind_paint_variable`); a variable whose scopes exclude the field is refused\n",
        "- `set_variable_scopes`: `{ variable, scopes: [all_scopes|text_content|corner_radius|width_height|gap|all_fills|frame_fill|shape_fill|text_fill|stroke|stroke_float|effect_float|effect_color|opacity|font_style|font_family|font_size|line_height|letter_spacing|paragraph_spacing|paragraph_indent|font_variations|transform|color_opacity] }` (a non-empty list; absent scopes allow every field) / `set_variable_code_syntax`: `{ variable, platform: web|android|ios, value: \"text\" | null }` (null removes that platform)\n",
        "- `add_annotation`: `{ target, label, category? }` / `edit_annotation`: `{ target, index, label?, category? }` (keeps pinned properties) / `remove_annotation`: `{ target, index }`\n",
        "- `add_annotation_category`: `{ id?, label, color: yellow|orange|red|pink|violet|blue|teal|green }` (`id` is kept if given, else generated) / `edit_annotation_category`: `{ id, label?, color? }` (custom only) / `remove_annotation_category`: `{ id }` (refused while in use)\n",
        "- `add_measurement`: `{ from, to, side: top|bottom|left|right, same_side?, free_text? }` (same page; `from` holds the line) / `remove_measurement`: `{ target, index }`\n",
        "- `set_mask`: `{ target, mask: alpha|outline|luminance|null }` (masks the layers above it in its parent)\n",
        "- `set_layout_grids`: `{ target (frame), grids: [{ pattern: columns|rows, count?, align?: min|center|stretch|max, gutter?, offset?, size?, hex?, visible? } | { pattern: grid, size?, hex?, visible? }] }`\n",
        "- `edit_export_setting`: `{ target, index, setting }` (one export spec, null removes, list length appends)\n",
        "- `set_export_settings`: `{ target, settings: [{ format: png|jpg|svg|pdf|mp4|gif, scale? | width? | height?, suffix?, contents_only?, use_absolute_bounds?, background_type?: SOLID|TRANSPARENT|GRID }] }`; `contents_only: false` requests overlapping layers (preserved but not drawn); non-transparent `background_type` is preserved and reported as unsupported\n",
        "- `set_reactions`: `{ target, reactions: [{ trigger: { type: on_click|on_hover|on_press|on_drag|mouse_enter|mouse_leave|mouse_down|mouse_up } | { type: after_timeout, ms }, actions: [{ type: navigate|overlay|swap (swap overlay)|change_to (variant)|scroll_to, to, transition?: { transition?, duration?, easing? } (this action's own, else the reaction's) } | { type: back|close } | { type: url, url } | { type: set_variable, variable, value: { bool } | { number } | { string } | { color: \"#RRGGBB\" } } | { type: set_variable_mode, collection, mode } | { type: conditional, variable, comparison: equals|not_equals|less_than|less_or_equal|greater_than|greater_or_equal (ordering: number variable), value, then: [action], otherwise?: [action] } or { type: conditional, and|or: [condition, ...] (two or more) | not: condition, then, otherwise? }, where a condition is { variable, comparison, value } or another and/or/not (four levels at most)], transition?: instant|dissolve|smart_animate|slide_from_left|push_from_right|..., duration? (s), easing?: linear|ease_in|ease_out|ease_in_and_out|... }] }`\n",
        "- `set_flow_start`: `{ frame (top-level), name: \"Flow\" | null }` / `set_scroll_behavior`: `{ target, overflow?: none|horizontal|vertical|both, behavior?: scrolls|fixed|sticky }`\n",
        "- `set_overlay_settings`: `{ target (frame), position?: center|top_left|top_center|top_right|bottom_left|bottom_center|bottom_right|manual, close_on_click_outside?: bool }`\n",
        "- `patch_raw`: `{ target, set: {...}, unset: [...] }`\n"
    )
}
