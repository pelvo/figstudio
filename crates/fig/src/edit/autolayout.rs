//! Complete Figma Auto-Layout solver (`HORIZONTAL`, `VERTICAL`, `WRAP`, `GRID`).
//!
//! Performs bottom-up `HUG` (`RESIZE_TO_FIT` / `RESIZE_TO_FIT_WITH_IMPLICIT_SIZE`) measurement
//! with `minSize` / `maxSize` clamping, followed by top-down `FILL` (`stackChildPrimaryGrow`
//! and `stackChildAlignSelf == "STRETCH"`) space distribution, alignment (`MIN`, `CENTER`,
//! `MAX`, `SPACE_BETWEEN`, `SPACE_EVENLY`, `BASELINE`), multi-line `WRAP`, and `GRID` placement.

use std::collections::{HashMap, HashSet};

use crate::edit::Txn;
use crate::edit::geometry::{coord_changed, solve_1d_constraint, sync_node_derived_caches};
use crate::edit::schema_check::require_finite_f32;
use crate::{Document, FigError, Guid, Obj, Val, intern};

/// Computed geometry update for one node after solving Auto-Layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutUpdate {
    pub id: Guid,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub pos_changed: bool,
    pub size_changed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AxisMode {
    Horizontal,
    Vertical,
    Grid,
}

#[derive(Clone, Copy)]
struct Padding {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

/// Maximum bottom-up/top-down fixed-point passes when nested `WRAP` + `HUG` stacks change
/// width/height under their parents' allocation.
const MAX_WRAP_LAYOUT_PASSES: usize = 8;

fn compute_auto_layout_inner(
    doc: &Document,
    scope_root: Option<Guid>,
    touched: Option<&[Guid]>,
) -> Result<Vec<LayoutUpdate>, FigError> {
    let mut sizes: HashMap<Guid, (f64, f64)> = HashMap::new();
    let mut positions: HashMap<Guid, (f64, f64)> = HashMap::new();

    for n in &doc.nodes {
        sizes.insert(n.id, read_size(&n.data));
        positions.insert(n.id, read_pos(&n.data));
    }

    let roots: Vec<Guid> = match scope_root {
        Some(start) => vec![highest_stack_ancestor(doc, start)],
        None => doc.pages.clone(),
    };
    let require_all_grids = scope_root.is_none();
    let mut required_grids: HashSet<Guid> = HashSet::new();
    if !require_all_grids {
        let seeds: &[Guid] = match touched {
            Some(t) if !t.is_empty() => t,
            _ => scope_root.as_slice(),
        };
        for &seed in seeds {
            let mut cur = Some(seed);
            while let Some(id) = cur {
                if !required_grids.insert(id) {
                    break;
                }
                cur = doc.node(id).and_then(|n| n.parent);
            }
        }
    }

    let mut touched_order = Vec::new();
    for root in &roots {
        let (preorder, opaque_grids) =
            subtree_preorder_checking_grids(doc, *root, require_all_grids, &required_grids)?;
        let wrapped_hug: Vec<(Guid, AxisMode)> = preorder
            .iter()
            .copied()
            .filter(|id| !opaque_grids.contains(id))
            .filter_map(|id| is_wrapped_counter_hug(doc, id).map(|m| (id, m)))
            .collect();
        let mut assigned_primary: HashMap<Guid, f64> = HashMap::new();
        let mut measured_partitions: HashMap<Guid, Vec<usize>> = HashMap::new();
        let mut layout_partitions: HashMap<Guid, Vec<usize>> = HashMap::new();
        let mut pass_touched = Vec::new();
        let max_passes = if wrapped_hug.is_empty() {
            1
        } else {
            MAX_WRAP_LAYOUT_PASSES
        };

        let mut converged = true;
        for pass in 0..max_passes {
            if pass > 0 {
                for &id in &preorder {
                    if let Some(n) = doc.node(id) {
                        sizes.insert(id, read_size(&n.data));
                        positions.insert(id, read_pos(&n.data));
                    }
                }
            }
            measured_partitions.clear();
            for &id in preorder.iter().rev() {
                if opaque_grids.contains(&id) {
                    continue;
                }
                measure_node(
                    doc,
                    id,
                    &mut sizes,
                    &assigned_primary,
                    &mut measured_partitions,
                );
            }
            let measured_primary: Vec<(Guid, AxisMode, f64)> = wrapped_hug
                .iter()
                .map(|&(id, mode)| {
                    let (w, h) = sizes[&id];
                    let p = assigned_primary
                        .get(&id)
                        .copied()
                        .unwrap_or(if mode == AxisMode::Horizontal { w } else { h });
                    (id, mode, p)
                })
                .collect();
            pass_touched.clear();
            layout_partitions.clear();
            for &id in &preorder {
                if opaque_grids.contains(&id) {
                    pass_touched.push(id);
                    continue;
                }
                layout_node(
                    doc,
                    id,
                    &mut sizes,
                    &mut positions,
                    &mut pass_touched,
                    &mut layout_partitions,
                );
            }
            let mut changed = false;
            for (id, mode, meas_p) in measured_primary {
                let (w, h) = sizes[&id];
                let final_p = if mode == AxisMode::Horizontal { w } else { h };
                let partition_changed = measured_partitions.get(&id) != layout_partitions.get(&id);
                if coord_changed(meas_p, final_p, 1e-3) || partition_changed {
                    assigned_primary.insert(id, final_p);
                    changed = true;
                }
            }
            if !changed {
                converged = true;
                break;
            }
            converged = false;
        }
        if !converged {
            return Err(FigError::malformed(format!(
                "auto-layout WRAP solve under {root} did not converge within {max_passes} passes"
            )));
        }
        for &gid in &opaque_grids {
            if let Some(node) = doc.node(gid) {
                let (old_w, old_h) = read_size(&node.data);
                let (new_w, new_h) = sizes[&gid];
                if coord_changed(old_w, new_w, 1e-3) || coord_changed(old_h, new_h, 1e-3) {
                    validate_grid_support(doc, gid)?;
                }
            }
        }
        for &id in &preorder {
            if !opaque_grids.contains(&id) {
                validate_baseline_support(doc, id, &sizes)?;
            }
        }
        touched_order.extend(pass_touched);
    }

    let mut out = Vec::new();
    for id in touched_order {
        let Some(node) = doc.node(id) else { continue };
        let (old_w, old_h) = read_size(&node.data);
        let (old_x, old_y) = read_pos(&node.data);
        let (w, h) = sizes[&id];
        let (x, y) = positions[&id];
        let pos_changed = coord_changed(old_x, x, 1e-3) || coord_changed(old_y, y, 1e-3);
        let size_changed = coord_changed(old_w, w, 1e-3) || coord_changed(old_h, h, 1e-3);
        if pos_changed || size_changed {
            out.push(LayoutUpdate {
                id,
                x,
                y,
                width: w,
                height: h,
                pos_changed,
                size_changed,
            });
        }
    }
    Ok(out)
}

/// Fallible Auto-Layout patch builder: fails closed atomically (leaving `txn` untouched) if
/// Auto-Layout computes a size change on a `BOOLEAN_OPERATION` child whose derived geometry
/// cannot yet be rescaled, encounters an unsupported `BASELINE` alignment (non-horizontal
/// stack, a `TEXT` flow child without stored `derivedTextData.baselines`, or a baseline-aligned
/// `TEXT` child whose size would change and clear `derivedTextData`), encounters a `GRID`
/// container with invalid tracks or anchors, unsupported alignment or reflow, or fails
/// to converge a nested `WRAP` fixed-point solve.
pub fn try_append_auto_layout_patches(
    doc: &Document,
    scope_root: Option<Guid>,
    txn: &mut Txn,
) -> Result<usize, FigError> {
    try_append_auto_layout_patches_for_touched(doc, scope_root, None, txn)
}

pub(crate) fn try_append_auto_layout_patches_for_touched(
    doc: &Document,
    scope_root: Option<Guid>,
    touched: Option<&[Guid]>,
    txn: &mut Txn,
) -> Result<usize, FigError> {
    let updates = compute_auto_layout_inner(doc, scope_root, touched)?;
    for u in &updates {
        if u.pos_changed {
            require_finite_f32(u.x, "auto-layout x")?;
            require_finite_f32(u.y, "auto-layout y")?;
        }
        if u.size_changed {
            require_finite_f32(u.width, "auto-layout width")?;
            require_finite_f32(u.height, "auto-layout height")?;
            if let Some(node) = doc.node(u.id)
                && node.kind == "BOOLEAN_OPERATION"
            {
                return Err(FigError::malformed(format!(
                    "cannot resize BOOLEAN_OPERATION {} during Auto-Layout: derived boolean geometry cannot be resized without operand scaling",
                    u.id
                )));
            }
        }
    }
    Ok(apply_layout_updates(doc, &updates, txn))
}

fn apply_layout_updates(doc: &Document, updates: &[LayoutUpdate], txn: &mut Txn) -> usize {
    let mut count = 0usize;
    for u in updates {
        let Some(node) = doc.node(u.id) else { continue };
        if !u.pos_changed && !u.size_changed {
            continue;
        }
        let mut set = Obj::new();
        if u.pos_changed {
            let mut tf = node
                .data
                .get("transform")
                .cloned()
                .unwrap_or_else(|| crate::edit::geometry::matrix_2x3(0.0, 0.0, 0.0))
                .into_owned();
            tf.set("m02", Val::Float(u.x));
            tf.set("m12", Val::Float(u.y));
            set.insert("transform", tf);
        }
        let mut unset = Vec::new();
        if u.size_changed {
            set.insert(
                "size",
                Val::Obj(Obj::from([
                    ("x", Val::Float(u.width)),
                    ("y", Val::Float(u.height)),
                ])),
            );
            sync_node_derived_caches(
                doc,
                &node.kind,
                &node.data,
                &mut set,
                &mut unset,
                &mut txn.add_blobs,
            );
        }
        txn.modify(u.id, set, unset);
        count += 1;
    }
    count
}

/// Runs Auto-Layout on `doc` and commits the resulting patches immediately.
pub fn apply_auto_layout_to_doc(
    doc: &mut Document,
    scope_root: Option<Guid>,
) -> Result<Txn, FigError> {
    let mut txn = Txn::new("Solve Auto-Layout");
    try_append_auto_layout_patches(doc, scope_root, &mut txn)?;
    let (inv, _) = doc.apply_txn(&txn)?;
    Ok(inv)
}

fn highest_stack_ancestor(doc: &Document, start: Guid) -> Guid {
    let mut best = start;
    let mut cur = Some(start);
    while let Some(id) = cur {
        let Some(n) = doc.node(id) else { break };
        if n.kind == "CANVAS" || n.kind == "DOCUMENT" {
            break;
        }
        if !matches!(n.kind.as_str(), "INSTANCE" | "BOOLEAN_OPERATION")
            && stack_mode(&n.data).is_some()
        {
            best = id;
        }
        cur = n.parent;
    }
    best
}

fn stack_mode(data: &Val) -> Option<AxisMode> {
    match data.text("stackMode") {
        Some("HORIZONTAL") => Some(AxisMode::Horizontal),
        Some("VERTICAL") => Some(AxisMode::Vertical),
        Some("GRID") => Some(AxisMode::Grid),
        _ => None,
    }
}

fn is_hug(val: Option<&str>) -> bool {
    matches!(
        val,
        Some("RESIZE_TO_FIT" | "RESIZE_TO_FIT_WITH_IMPLICIT_SIZE")
    )
}

fn primary_is_hug(data: &Val, mode: AxisMode) -> bool {
    let sizing = data.text("stackPrimarySizing").or_else(|| match mode {
        AxisMode::Horizontal | AxisMode::Grid => data.text("stackWidth"),
        AxisMode::Vertical => data.text("stackHeight"),
    });
    is_hug(sizing)
}

fn counter_is_hug(data: &Val, mode: AxisMode) -> bool {
    let sizing = data.text("stackCounterSizing").or_else(|| match mode {
        AxisMode::Horizontal | AxisMode::Grid => data.text("stackHeight"),
        AxisMode::Vertical => data.text("stackWidth"),
    });
    is_hug(sizing)
}

fn padding_of(data: &Val) -> Padding {
    let base = f64::from(data.num("stackPadding").unwrap_or(0.0));
    let hp = data.num("stackHorizontalPadding").map_or(base, f64::from);
    let vp = data.num("stackVerticalPadding").map_or(base, f64::from);
    let mut left = hp;
    let mut top = vp;
    let mut right = data.num("stackPaddingRight").map_or(hp, f64::from);
    let mut bottom = data.num("stackPaddingBottom").map_or(vp, f64::from);

    let has_visible_stroke = data
        .get("strokePaints")
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .any(|p| p.flag("visible") != Some(false));
    if data.flag("bordersTakeSpace") == Some(true)
        && has_visible_stroke
        && data.text("strokeAlign").unwrap_or("INSIDE") == "INSIDE"
    {
        let sw = f64::from(data.num("strokeWeight").unwrap_or(0.0));
        if data.flag("borderStrokeWeightsIndependent") == Some(true) {
            left += data.num("borderLeftWeight").map_or(sw, f64::from);
            top += data.num("borderTopWeight").map_or(sw, f64::from);
            right += data.num("borderRightWeight").map_or(sw, f64::from);
            bottom += data.num("borderBottomWeight").map_or(sw, f64::from);
        } else {
            left += sw;
            top += sw;
            right += sw;
            bottom += sw;
        }
    }
    Padding {
        left,
        top,
        right,
        bottom,
    }
}

fn bound_dim(v: f64, min_opt: Option<f32>, max_opt: Option<f32>) -> f64 {
    let mut out = if v.is_finite() { v.max(0.0) } else { 0.0 };
    let lo = min_opt
        .map(f64::from)
        .filter(|x| x.is_finite() && *x >= 0.0);
    let hi = max_opt
        .map(f64::from)
        .filter(|x| x.is_finite() && *x >= 0.0);
    match (lo, hi) {
        (Some(mn), Some(mx)) if mn <= mx => out = out.max(mn).min(mx),
        // Inverted bounds in malformed file (`min > max`): honour `min` without panicking.
        (Some(mn), Some(_)) => out = out.max(mn),
        (Some(mn), None) => out = out.max(mn),
        (None, Some(mx)) => out = out.min(mx),
        (None, None) => {}
    }
    out
}

fn clamp_min_max(data: &Val, w: f64, h: f64) -> (f64, f64) {
    (
        bound_dim(
            w,
            data.path(&["minSize", "value", "x"]).and_then(Val::as_f32),
            data.path(&["maxSize", "value", "x"]).and_then(Val::as_f32),
        ),
        bound_dim(
            h,
            data.path(&["minSize", "value", "y"]).and_then(Val::as_f32),
            data.path(&["maxSize", "value", "y"]).and_then(Val::as_f32),
        ),
    )
}

fn flow_children(doc: &Document, parent: Guid) -> Vec<Guid> {
    doc.children(parent)
        .iter()
        .copied()
        .filter(|&cid| {
            doc.node(cid).is_some_and(|cn| {
                cn.data.flag("visible") != Some(false)
                    && cn.data.text("stackPositioning") != Some("ABSOLUTE")
            })
        })
        .collect()
}

/// Reject unsupported grids on a direct edit or whole-document solve. Treat unrelated
/// unsupported grids as opaque boxes so their imported geometry is preserved unless
/// their own size changes during layout.
fn subtree_preorder_checking_grids(
    doc: &Document,
    root: Guid,
    require_all_grids: bool,
    required_grids: &HashSet<Guid>,
) -> Result<(Vec<Guid>, HashSet<Guid>), FigError> {
    let mut order = Vec::new();
    let mut opaque_grids = HashSet::new();
    let mut seen = HashSet::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        order.push(id);
        if let Err(err) = validate_grid_support(doc, id) {
            if require_all_grids || required_grids.contains(&id) {
                return Err(err);
            }
            opaque_grids.insert(id);
            continue;
        }
        stack.extend(doc.children(id).iter().rev());
    }
    Ok((order, opaque_grids))
}

fn is_wrapped_counter_hug(doc: &Document, id: Guid) -> Option<AxisMode> {
    let node = doc.node(id)?;
    if matches!(node.kind.as_str(), "INSTANCE" | "BOOLEAN_OPERATION") {
        return None;
    }
    let mode = stack_mode(&node.data)?;
    if !matches!(mode, AxisMode::Horizontal | AxisMode::Vertical) {
        return None;
    }
    if node.data.text("stackWrap") == Some("WRAP") && counter_is_hug(&node.data, mode) {
        Some(mode)
    } else {
        None
    }
}

fn counter_align_of(data: &Val) -> &str {
    data.text("stackCounterAlignItems")
        .or_else(|| data.text("stackAlign"))
        .unwrap_or("MIN")
}

fn effective_self_align<'a>(doc: &'a Document, id: Guid, counter_align: &'a str) -> &'a str {
    doc.node(id)
        .and_then(|cn| cn.data.text("stackChildAlignSelf"))
        .filter(|&a| a != "AUTO")
        .unwrap_or(counter_align)
}

fn text_baseline_offset(data: &Val) -> Option<f64> {
    let first = data
        .path(&["derivedTextData", "baselines"])?
        .items()
        .first()?;
    let y = if let Some(py) = first.path(&["position", "y"]).and_then(Val::as_f32) {
        f64::from(py)
    } else {
        let line_y = f64::from(first.num("lineY")?);
        let line_ascent = f64::from(first.num("lineAscent")?);
        line_y + line_ascent
    };
    (y.is_finite() && y >= 0.0).then_some(y)
}

fn child_baseline_offset(doc: &Document, id: Guid, height: f64) -> f64 {
    doc.node(id)
        .filter(|n| n.kind == "TEXT")
        .and_then(|n| text_baseline_offset(&n.data))
        .unwrap_or(height)
}

fn explicit_grid_tracks(data: &Val, field: &str) -> Result<Option<Vec<Guid>>, ()> {
    let Some(entries) = data.path(&[field, "entries"]) else {
        return Ok(None);
    };
    if entries.items().is_empty() {
        return Ok(None);
    }
    let mut tracks = entries
        .items()
        .iter()
        .map(|entry| {
            let id = entry.get("id").and_then(Val::as_guid).ok_or(())?;
            let position = entry.text("position").filter(|p| !p.is_empty()).ok_or(())?;
            Ok((position.to_owned(), id))
        })
        .collect::<Result<Vec<_>, ()>>()?;
    tracks.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    if tracks.windows(2).any(|pair| pair[0].0 == pair[1].0)
        || tracks
            .iter()
            .map(|(_, id)| *id)
            .collect::<std::collections::HashSet<_>>()
            .len()
            != tracks.len()
    {
        return Err(());
    }
    Ok(Some(tracks.into_iter().map(|(_, id)| id).collect()))
}

fn validate_grid_support(doc: &Document, id: Guid) -> Result<(), FigError> {
    let Some(node) = doc.node(id) else {
        return Ok(());
    };
    if matches!(node.kind.as_str(), "INSTANCE" | "BOOLEAN_OPERATION") {
        return Ok(());
    }
    if stack_mode(&node.data) != Some(AxisMode::Grid) {
        return Ok(());
    }
    let axis = |name| {
        explicit_grid_tracks(&node.data, name)
            .map_err(|_| FigError::malformed(format!("invalid GRID {name} tracks on {id}")))
    };
    let columns = axis("gridColumns")?;
    let rows = axis("gridRows")?;
    if columns.is_some() != rows.is_some() {
        return Err(FigError::malformed(
            "explicit GRID requires both column and row lists",
        ));
    }
    if node
        .data
        .text("gridAutoTracks")
        .is_some_and(|v| v != "NONE")
    {
        return Err(FigError::malformed(format!(
            "cannot solve GRID Auto-Layout on container {id}: explicit gridAutoTracks is not supported"
        )));
    }
    let reflow = grid_reflows(&node.data);
    if reflow && (columns.is_none() || rows.is_none()) {
        return Err(FigError::malformed(format!(
            "cannot solve GRID Auto-Layout on container {id}: gridReflowEnabled needs explicit tracks"
        )));
    }
    // The single-size editor writes both bounds. Never collapse an imported range.
    for axis in ["gridColumnsSizing", "gridRowsSizing"] {
        for entry in node
            .data
            .path(&[axis, "entries"])
            .map_or(&[][..], Val::items)
        {
            if let Some(track) = entry.get("trackSize")
                && track.get("minSizing") != track.get("maxSizing")
            {
                return Err(FigError::malformed(format!(
                    "cannot solve GRID with independent {axis} bounds"
                )));
            }
        }
    }
    let mut occupied = HashSet::new();
    for cid in flow_children(doc, id) {
        let Some(cn) = doc.node(cid) else { continue };
        if reflow {
            // Reflow places children by sibling order; stored anchors are not authoritative.
        } else if let (Some(cols), Some(rows)) = (&columns, &rows) {
            let cell = |field: &str, tracks: &[Guid]| {
                cn.data
                    .get(field)
                    .and_then(Val::as_guid)
                    .and_then(|key| tracks.iter().position(|t| *t == key))
                    .ok_or_else(|| FigError::malformed(format!("invalid GRID {field} on {cid}")))
            };
            let col = cell("gridColumnAnchor", cols)?;
            let row = cell("gridRowAnchor", rows)?;
            let span =
                |key: &str| cn.data.get(key).map_or(Some(1), Val::as_u32).unwrap_or(0) as usize;
            let (cs, rs) = (span("gridColumnSpan"), span("gridRowSpan"));
            if cs == 0 || rs == 0 || cs > cols.len() - col || rs > rows.len() - row {
                return Err(FigError::malformed("GRID span exceeds explicit tracks"));
            }
            for x in col..col + cs {
                for y in row..row + rs {
                    if occupied.len() >= 1_000_000 || !occupied.insert((x, y)) {
                        return Err(FigError::malformed(
                            "overlapping or oversized explicit GRID",
                        ));
                    }
                }
            }
        } else if cn.data.get("gridColumnAnchor").is_some()
            || cn.data.get("gridRowAnchor").is_some()
        {
            return Err(FigError::malformed("GRID anchors require explicit tracks"));
        }
        for field in ["gridChildHorizontalAlign", "gridChildVerticalAlign"] {
            if let Some(value) = cn.data.get(field)
                && !matches!(value.as_str(), Some("AUTO" | "MIN" | "CENTER" | "MAX"))
            {
                return Err(FigError::malformed(format!(
                    "invalid {field} on grid child {cid}"
                )));
            }
        }
    }
    if reflow {
        let kids = flow_children(doc, id);
        let placement = place_grid_children(doc, &node.data, &kids);
        let stored_rows = rows.as_ref().map_or(0, Vec::len);
        if placement.rows > stored_rows.max(1) {
            return Err(FigError::malformed(format!(
                "cannot solve GRID Auto-Layout on container {id}: reflow needs more rows than the {stored_rows} stored"
            )));
        }
    }
    Ok(())
}

fn validate_baseline_support(
    doc: &Document,
    id: Guid,
    sizes: &HashMap<Guid, (f64, f64)>,
) -> Result<(), FigError> {
    let Some(node) = doc.node(id) else {
        return Ok(());
    };
    if matches!(node.kind.as_str(), "INSTANCE" | "BOOLEAN_OPERATION") {
        return Ok(());
    }
    let Some(mode) = stack_mode(&node.data) else {
        return Ok(());
    };
    let counter_align = counter_align_of(&node.data);
    let kids = flow_children(doc, id);
    let uses_baseline = counter_align == "BASELINE"
        || kids
            .iter()
            .any(|&cid| effective_self_align(doc, cid, counter_align) == "BASELINE");
    if !uses_baseline {
        return Ok(());
    }
    if mode != AxisMode::Horizontal {
        return Err(FigError::malformed(format!(
            "cannot solve BASELINE alignment on non-HORIZONTAL Auto-Layout container {id}"
        )));
    }
    for cid in kids {
        if effective_self_align(doc, cid, counter_align) == "BASELINE"
            && let Some(cn) = doc.node(cid)
            && cn.kind == "TEXT"
        {
            let (w, h) = read_size(&cn.data);
            let (new_w, new_h) = sizes[&cid];
            if coord_changed(w, new_w, 1e-3) || coord_changed(h, new_h, 1e-3) {
                return Err(FigError::malformed(format!(
                    "cannot solve BASELINE Auto-Layout on container {id}: resizing TEXT child {cid} invalidates its stored baselines"
                )));
            }
            if text_baseline_offset(&cn.data).is_none() {
                return Err(FigError::malformed(format!(
                    "cannot solve BASELINE Auto-Layout on container {id}: TEXT child {cid} has no stored derivedTextData.baselines"
                )));
            }
        }
    }
    Ok(())
}

fn measure_node(
    doc: &Document,
    id: Guid,
    sizes: &mut HashMap<Guid, (f64, f64)>,
    assigned_primary: &HashMap<Guid, f64>,
    measured_partitions: &mut HashMap<Guid, Vec<usize>>,
) {
    let Some(node) = doc.node(id) else { return };
    // An INSTANCE's children live under its SYMBOL master rather than `doc.children(id)`,
    // so treating it as an empty stack container would collapse HUG instances to padding.
    if matches!(node.kind.as_str(), "INSTANCE" | "BOOLEAN_OPERATION") {
        return;
    }
    let Some(mode) = stack_mode(&node.data) else {
        return;
    };
    let (cur_w, cur_h) = sizes[&id];
    let hug_p = primary_is_hug(&node.data, mode);
    let hug_c = counter_is_hug(&node.data, mode);
    if !hug_p && !hug_c {
        return;
    }

    let pad = padding_of(&node.data);
    let kids = flow_children(doc, id);
    let (hug_w, hug_h) = match mode {
        AxisMode::Horizontal | AxisMode::Grid => (hug_p, hug_c),
        AxisMode::Vertical => (hug_c, hug_p),
    };
    if kids.is_empty() {
        if matches!(mode, AxisMode::Horizontal | AxisMode::Vertical)
            && node.data.text("stackWrap") == Some("WRAP")
            && hug_c
        {
            measured_partitions.insert(id, Vec::new());
        }
        let nw = if hug_w { pad.left + pad.right } else { cur_w };
        let nh = if hug_h { pad.top + pad.bottom } else { cur_h };
        sizes.insert(id, clamp_min_max(&node.data, nw, nh));
        return;
    }

    match mode {
        AxisMode::Horizontal | AxisMode::Vertical => {
            let horiz = mode == AxisMode::Horizontal;
            let gap = f64::from(node.data.num("stackSpacing").unwrap_or(0.0));
            let is_wrap = node.data.text("stackWrap") == Some("WRAP");
            let c_gap = f64::from(node.data.num("stackCounterSpacing").unwrap_or(gap as f32));
            let counter_align = counter_align_of(&node.data);
            let pad_p = if horiz {
                pad.left + pad.right
            } else {
                pad.top + pad.bottom
            };
            let pad_c = if horiz {
                pad.top + pad.bottom
            } else {
                pad.left + pad.right
            };

            let raw_p = if hug_p {
                let kids_p: f64 = kids
                    .iter()
                    .map(|cid| hug_primary_size(doc, *cid, sizes[cid], horiz))
                    .sum();
                pad_p + kids_p + gap * kids.len().saturating_sub(1) as f64
            } else if horiz {
                cur_w
            } else {
                cur_h
            };
            let clamped_p = if horiz {
                clamp_min_max(&node.data, raw_p, cur_h).0
            } else {
                clamp_min_max(&node.data, cur_w, raw_p).1
            };
            let eff_p = assigned_primary.get(&id).copied().unwrap_or(clamped_p);
            let avail_p = (eff_p - pad_p).max(0.0);

            let lines = split_wrap_lines(&kids, sizes, horiz, gap, is_wrap, avail_p);
            if is_wrap && hug_c {
                measured_partitions.insert(id, lines.iter().map(Vec::len).collect());
            }
            let mut total_c = 0.0_f64;
            for (li, line) in lines.iter().enumerate() {
                if li > 0 {
                    total_c += c_gap;
                }
                total_c += line_natural_counter_size(doc, line, sizes, horiz, counter_align);
            }

            let mut nw = cur_w;
            let mut nh = cur_h;
            if horiz {
                if hug_p {
                    nw = clamped_p;
                }
                if hug_c {
                    nh = pad_c + total_c;
                }
            } else {
                if hug_p {
                    nh = clamped_p;
                }
                if hug_c {
                    nw = pad_c + total_c;
                }
            }
            sizes.insert(id, clamp_min_max(&node.data, nw, nh));
        }
        AxisMode::Grid => {
            let plan = grid_plan(
                doc,
                &node.data,
                &kids,
                sizes,
                grid_available(&node.data, (cur_w, cur_h)),
            );
            let total_w = pad.left
                + plan.col_w.iter().sum::<f64>()
                + plan.c_gap * plan.cols.saturating_sub(1) as f64
                + pad.right;
            let total_h = pad.top
                + plan.row_h.iter().sum::<f64>()
                + plan.r_gap * plan.row_h.len().saturating_sub(1) as f64
                + pad.bottom;
            let nw = if hug_p { total_w } else { cur_w };
            let nh = if hug_c { total_h } else { cur_h };
            sizes.insert(id, clamp_min_max(&node.data, nw, nh));
        }
    }
}

fn layout_node(
    doc: &Document,
    id: Guid,
    sizes: &mut HashMap<Guid, (f64, f64)>,
    positions: &mut HashMap<Guid, (f64, f64)>,
    touched: &mut Vec<Guid>,
    layout_partitions: &mut HashMap<Guid, Vec<usize>>,
) {
    let Some(node) = doc.node(id) else { return };
    touched.push(id);

    if matches!(node.kind.as_str(), "INSTANCE" | "BOOLEAN_OPERATION") {
        return;
    }

    let mode = stack_mode(&node.data);
    if let Some(mode) = mode {
        let (cont_w, cont_h) = sizes[&id];
        let pad = padding_of(&node.data);
        let kids = flow_children(doc, id);

        match mode {
            AxisMode::Horizontal | AxisMode::Vertical => {
                let horiz = mode == AxisMode::Horizontal;
                let gap = f64::from(node.data.num("stackSpacing").unwrap_or(0.0));
                let wrap = node.data.text("stackWrap") == Some("WRAP");
                let c_gap = f64::from(node.data.num("stackCounterSpacing").unwrap_or(gap as f32));
                let pad_p = if horiz {
                    pad.left + pad.right
                } else {
                    pad.top + pad.bottom
                };
                let pad_c = if horiz {
                    pad.top + pad.bottom
                } else {
                    pad.left + pad.right
                };
                let inner_p = (if horiz { cont_w } else { cont_h } - pad_p).max(0.0);
                let inner_c = (if horiz { cont_h } else { cont_w } - pad_c).max(0.0);

                let lines = split_wrap_lines(&kids, sizes, horiz, gap, wrap, inner_p);
                if wrap && counter_is_hug(&node.data, mode) {
                    layout_partitions.insert(id, lines.iter().map(Vec::len).collect());
                }
                let justify = node
                    .data
                    .text("stackPrimaryAlignItems")
                    .or_else(|| node.data.text("stackJustify"))
                    .unwrap_or("MIN");
                let counter_align = counter_align_of(&node.data);

                // Compute each line's counter size after resolving primary FILL sizes.
                let mut line_counter_sizes = Vec::with_capacity(lines.len());
                for line in &lines {
                    distribute_primary_fill(doc, line, sizes, horiz, inner_p, gap);
                    let lc = if lines.len() == 1 && !counter_is_hug(&node.data, mode) {
                        inner_c
                    } else {
                        line_natural_counter_size(doc, line, sizes, horiz, counter_align)
                    };
                    line_counter_sizes.push(lc);
                }

                let total_lines_c: f64 = line_counter_sizes.iter().sum::<f64>()
                    + c_gap * lines.len().saturating_sub(1) as f64;
                let mut cur_c = if horiz { pad.top } else { pad.left };
                if lines.len() > 1 {
                    match counter_align {
                        "CENTER" => cur_c += (inner_c - total_lines_c) * 0.5,
                        "MAX" => cur_c += inner_c - total_lines_c,
                        _ => {}
                    }
                }

                for (li, line) in lines.iter().enumerate() {
                    let line_c = line_counter_sizes[li];
                    // Stretch children with `stackChildAlignSelf == "STRETCH"`.
                    for &cid in line {
                        if let Some(cn) = doc.node(cid)
                            && cn.data.text("stackChildAlignSelf") == Some("STRETCH")
                        {
                            let (cw, ch) = sizes[&cid];
                            let stretched = if horiz {
                                clamp_min_max(&cn.data, cw, line_c)
                            } else {
                                clamp_min_max(&cn.data, line_c, ch)
                            };
                            sizes.insert(cid, stretched);
                        }
                    }

                    let sum_items_p: f64 = line
                        .iter()
                        .map(|cid| {
                            let (cw, ch) = sizes[cid];
                            if horiz { cw } else { ch }
                        })
                        .sum();
                    let base_gaps = gap * line.len().saturating_sub(1) as f64;
                    let leftover_p = (inner_p - sum_items_p - base_gaps).max(0.0);

                    let (mut cur_p, eff_gap) = match justify {
                        "CENTER" => (leftover_p * 0.5, gap),
                        "MAX" => (leftover_p, gap),
                        "SPACE_BETWEEN" if line.len() > 1 => (
                            0.0,
                            (inner_p - sum_items_p).max(0.0) / (line.len() - 1) as f64,
                        ),
                        "SPACE_EVENLY" => {
                            let step = (inner_p - sum_items_p).max(0.0) / (line.len() + 1) as f64;
                            (step, step)
                        }
                        _ => (0.0, gap),
                    };
                    cur_p += if horiz { pad.left } else { pad.top };

                    let baseline_ascent = if horiz {
                        line_baseline_metrics(doc, line, sizes, counter_align).map(|(a, _)| a)
                    } else {
                        None
                    };
                    for &cid in line {
                        let (cw, ch) = sizes[&cid];
                        let (cp, cc) = if horiz { (cw, ch) } else { (ch, cw) };
                        let self_align = effective_self_align(doc, cid, counter_align);
                        let offset_c = match self_align {
                            "CENTER" => (line_c - cc) * 0.5,
                            "MAX" => line_c - cc,
                            "BASELINE" if horiz => {
                                let bl = child_baseline_offset(doc, cid, cc);
                                baseline_ascent.map_or(0.0, |max_a| (max_a - bl).max(0.0))
                            }
                            "BASELINE" => line_c - cc,
                            _ => 0.0,
                        };
                        let pos = if horiz {
                            (cur_p, cur_c + offset_c)
                        } else {
                            (cur_c + offset_c, cur_p)
                        };
                        positions.insert(cid, pos);
                        cur_p += cp + eff_gap;
                    }
                    cur_c += line_c + c_gap;
                }
            }
            AxisMode::Grid => {
                let plan = grid_plan(
                    doc,
                    &node.data,
                    &kids,
                    sizes,
                    grid_available(&node.data, (cont_w, cont_h)),
                );
                let mut col_x = vec![pad.left; plan.cols];
                for c in 1..plan.cols {
                    col_x[c] = col_x[c - 1] + plan.col_w[c - 1] + plan.c_gap;
                }
                let mut row_y = vec![pad.top; plan.row_h.len()];
                for r in 1..plan.row_h.len() {
                    row_y[r] = row_y[r - 1] + plan.row_h[r - 1] + plan.r_gap;
                }
                for (i, &cid) in kids.iter().enumerate() {
                    let Some(child) = doc.node(cid) else { continue };
                    let (col, row) = plan.starts[i];
                    let (cols, rows) = plan.spans[i];
                    let (w, h) = sizes[&cid];
                    let right = col + cols - 1;
                    let bottom = row + rows - 1;
                    let offset = |field, space: f64| match child.data.text(field) {
                        Some("CENTER") => space * 0.5,
                        Some("MAX") => space,
                        _ => 0.0,
                    };
                    let dx = offset(
                        "gridChildHorizontalAlign",
                        col_x[right] + plan.col_w[right] - col_x[col] - w,
                    );
                    let dy = offset(
                        "gridChildVerticalAlign",
                        row_y[bottom] + plan.row_h[bottom] - row_y[row] - h,
                    );
                    // An axis flip moves the local origin to the opposite edge of the box.
                    let tf = crate::edit::space::Xform::of(&child.data);
                    let mut x = col_x[col] + dx;
                    let mut y = row_y[row] + dy;
                    if tf.m01 == 0.0 && tf.m10 == 0.0 {
                        if tf.m00 == -1.0 {
                            x += w;
                        }
                        if tf.m11 == -1.0 {
                            y += h;
                        }
                    }
                    positions.insert(cid, (x, y));
                }
            }
        }
    }

    let (old_w, old_h) = read_size(&node.data);
    let (new_w, new_h) = sizes[&id];
    if coord_changed(old_w, new_w, 1e-3) || coord_changed(old_h, new_h, 1e-3) {
        let is_stack = mode.is_some();
        for &child_id in doc.children(id) {
            let Some(child) = doc.node(child_id) else {
                continue;
            };
            if is_stack && child.data.text("stackPositioning") != Some("ABSOLUTE") {
                continue;
            }
            let (cx, cy) = positions[&child_id];
            let (cw, ch) = sizes[&child_id];
            let hc = child.data.text("horizontalConstraint").unwrap_or("MIN");
            let vc = child.data.text("verticalConstraint").unwrap_or("MIN");
            let (nx, nw) = solve_1d_constraint(hc, old_w, new_w, cx, cw);
            let (ny, nh) = solve_1d_constraint(vc, old_h, new_h, cy, ch);
            if coord_changed(cx, nx, 1e-4) || coord_changed(cy, ny, 1e-4) {
                positions.insert(child_id, (nx, ny));
            }
            if coord_changed(cw, nw, 1e-4) || coord_changed(ch, nh, 1e-4) {
                sizes.insert(child_id, (nw, nh));
            }
        }
    }
}

fn is_counter_stretch(doc: &Document, id: Guid) -> bool {
    doc.node(id)
        .is_some_and(|cn| cn.data.text("stackChildAlignSelf") == Some("STRETCH"))
}

fn counter_min(data: &Val, horiz: bool) -> f64 {
    let axis = if horiz { "y" } else { "x" };
    data.path(&["minSize", "value", axis])
        .and_then(Val::as_f32)
        .map(f64::from)
        .filter(|x| x.is_finite() && *x >= 0.0)
        .unwrap_or(0.0)
}

fn line_baseline_metrics(
    doc: &Document,
    line: &[Guid],
    sizes: &HashMap<Guid, (f64, f64)>,
    counter_align: &str,
) -> Option<(f64, f64)> {
    let mut found = false;
    let mut max_ascent = 0.0_f64;
    let mut max_descent = 0.0_f64;
    for &cid in line {
        if effective_self_align(doc, cid, counter_align) != "BASELINE" {
            continue;
        }
        let ch = sizes[&cid].1;
        let ascent = child_baseline_offset(doc, cid, ch);
        let descent = (ch - ascent).max(0.0);
        max_ascent = max_ascent.max(ascent);
        max_descent = max_descent.max(descent);
        found = true;
    }
    found.then_some((max_ascent, max_descent))
}

fn line_natural_counter_size(
    doc: &Document,
    line: &[Guid],
    sizes: &HashMap<Guid, (f64, f64)>,
    horiz: bool,
    counter_align: &str,
) -> f64 {
    let has_non_stretch = line.iter().any(|&cid| !is_counter_stretch(doc, cid));
    let mut lc = if horiz {
        line_baseline_metrics(doc, line, sizes, counter_align)
            .map_or(0.0, |(ascent, descent)| ascent + descent)
    } else {
        0.0_f64
    };
    for &cid in line {
        if horiz && effective_self_align(doc, cid, counter_align) == "BASELINE" {
            continue;
        }
        let c = if has_non_stretch && is_counter_stretch(doc, cid) {
            doc.node(cid).map_or(0.0, |cn| counter_min(&cn.data, horiz))
        } else {
            let (cw, ch) = sizes[&cid];
            if horiz { ch } else { cw }
        };
        lc = lc.max(c);
    }
    lc
}

fn split_wrap_lines(
    kids: &[Guid],
    sizes: &HashMap<Guid, (f64, f64)>,
    horiz: bool,
    gap: f64,
    wrap: bool,
    avail_p: f64,
) -> Vec<Vec<Guid>> {
    if kids.is_empty() {
        return Vec::new();
    }
    if !wrap {
        return vec![kids.to_vec()];
    }
    let avail_p = avail_p.max(0.0);
    let mut lines: Vec<Vec<Guid>> = Vec::new();
    let mut cur: Vec<Guid> = Vec::new();
    let mut cur_len = 0.0;
    for &cid in kids {
        let (cw, ch) = sizes[&cid];
        let cp = if horiz { cw } else { ch };
        let next_len = if cur.is_empty() {
            cp
        } else {
            cur_len + gap + cp
        };
        if !cur.is_empty() && next_len > avail_p + 1e-3 {
            lines.push(std::mem::take(&mut cur));
            cur.push(cid);
            cur_len = cp;
        } else {
            cur.push(cid);
            cur_len = next_len;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

fn primary_bounds(data: &Val, horiz: bool) -> (f64, f64) {
    let axis = if horiz { "x" } else { "y" };
    let lo = data
        .path(&["minSize", "value", axis])
        .and_then(Val::as_f32)
        .map(f64::from)
        .filter(|x| x.is_finite() && *x >= 0.0)
        .unwrap_or(0.0);
    let hi = data
        .path(&["maxSize", "value", axis])
        .and_then(Val::as_f32)
        .map(f64::from)
        .filter(|x| x.is_finite() && *x >= 0.0 && *x >= lo)
        .unwrap_or(f64::INFINITY);
    (lo, hi)
}

fn distribute_primary_fill(
    doc: &Document,
    line: &[Guid],
    sizes: &mut HashMap<Guid, (f64, f64)>,
    horiz: bool,
    inner_p: f64,
    gap: f64,
) {
    struct FillItem {
        id: Guid,
        g: f64,
        lo: f64,
        hi: f64,
        t_lo: f64,
        t_hi: f64,
    }

    let mut items: Vec<FillItem> = Vec::new();
    let mut fixed_sum = gap * line.len().saturating_sub(1) as f64;
    for &cid in line {
        let node = doc.node(cid);
        let grow = node
            .and_then(|n| n.data.num("stackChildPrimaryGrow"))
            .map_or(0.0, f64::from);
        if grow.is_finite() && grow > 0.0 {
            let (lo, hi) = node.map_or((0.0, f64::INFINITY), |n| primary_bounds(&n.data, horiz));
            items.push(FillItem {
                id: cid,
                g: grow,
                lo,
                hi,
                t_lo: lo / grow,
                t_hi: hi / grow,
            });
        } else {
            let (cw, ch) = sizes[&cid];
            fixed_sum += if horiz { cw } else { ch };
        }
    }
    if items.is_empty() {
        return;
    }

    // Order-independent exact solver for sum_i clamp(g_i * t, lo_i, hi_i) = available.
    items.sort_by(|a, b| {
        a.t_lo
            .total_cmp(&b.t_lo)
            .then_with(|| a.t_hi.total_cmp(&b.t_hi))
            .then_with(|| a.g.total_cmp(&b.g))
    });

    let available = (inner_p - fixed_sum).max(0.0);
    let set_primary = |sizes: &mut HashMap<Guid, (f64, f64)>, id: Guid, p: f64| {
        let (cw, ch) = sizes[&id];
        sizes.insert(id, if horiz { (p, ch) } else { (cw, p) });
    };

    let sum_lo: f64 = items.iter().map(|it| it.lo).sum();
    if sum_lo >= available {
        for it in &items {
            set_primary(sizes, it.id, it.lo);
        }
        return;
    }
    if items.iter().all(|it| it.hi.is_finite()) {
        let sum_hi: f64 = items.iter().map(|it| it.hi).sum();
        if sum_hi <= available {
            for it in &items {
                set_primary(sizes, it.id, it.hi);
            }
            return;
        }
    }

    let mut ts = Vec::with_capacity(items.len() * 2 + 1);
    ts.push(0.0);
    for it in &items {
        ts.push(it.t_lo);
        if it.t_hi.is_finite() {
            ts.push(it.t_hi);
        }
    }
    ts.sort_by(f64::total_cmp);
    ts.dedup();

    let eval = |t: f64| -> f64 { items.iter().map(|it| (it.g * t).clamp(it.lo, it.hi)).sum() };
    let idx = ts.partition_point(|&t| eval(t) <= available);
    let k = idx.saturating_sub(1);
    let t_a = ts[k];
    let t_b = ts.get(k + 1).copied().unwrap_or(f64::INFINITY);

    let mut clamped_sum = 0.0_f64;
    let mut free_grow = 0.0_f64;
    for it in &items {
        if it.t_hi <= t_a {
            clamped_sum += it.hi;
        } else if it.t_lo >= t_b {
            clamped_sum += it.lo;
        } else {
            free_grow += it.g;
        }
    }
    let t_star = if free_grow > 0.0 {
        ((available - clamped_sum) / free_grow).clamp(t_a, t_b)
    } else {
        t_a
    };
    for it in &items {
        set_primary(sizes, it.id, (it.g * t_star).clamp(it.lo, it.hi));
    }
}

/// A grid with `gridReflowEnabled` places children by sibling order, row by row; the anchors
/// stored on its children are then only hints, as Figma-authored files show after a move.
fn grid_reflows(data: &Val) -> bool {
    data.flag("gridReflowEnabled") == Some(true)
}

fn grid_col_count(data: &Val, n_items: usize) -> usize {
    if let Ok(Some(entries)) = explicit_grid_tracks(data, "gridColumns") {
        return entries.len().max(1);
    }
    (n_items as f64).sqrt().ceil().max(1.0) as usize
}

/// A child's primary size as its parent's `HUG` sum counts it: a `FILL` child counts within its
/// min and max bounds, the same bounds `distribute_primary_fill` applies.
fn hug_primary_size(doc: &Document, cid: Guid, size: (f64, f64), horiz: bool) -> f64 {
    let p = if horiz { size.0 } else { size.1 };
    match doc.node(cid) {
        Some(cn)
            if cn
                .data
                .num("stackChildPrimaryGrow")
                .is_some_and(|g| g.is_finite() && g > 0.0) =>
        {
            let (lo, hi) = primary_bounds(&cn.data, horiz);
            p.clamp(lo, hi)
        }
        _ => p,
    }
}

/// Ordered track IDs for a visible child of a grid with explicit columns and rows.
pub fn grid_cell_tracks(doc: &Document, child: Guid) -> Option<(Vec<Guid>, Vec<Guid>)> {
    let node = doc.node(child)?;
    let parent = doc.node(node.parent?)?;
    if stack_mode(&parent.data) != Some(AxisMode::Grid)
        || grid_reflows(&parent.data)
        || matches!(parent.kind.as_str(), "INSTANCE" | "BOOLEAN_OPERATION")
        || node.data.flag("visible") == Some(false)
        || node.data.text("stackPositioning") == Some("ABSOLUTE")
    {
        return None;
    }
    let columns = explicit_grid_tracks(&parent.data, "gridColumns").ok()??;
    let rows = explicit_grid_tracks(&parent.data, "gridRows").ok()??;
    if !columns.contains(&node.data.get("gridColumnAnchor")?.as_guid()?)
        || !rows.contains(&node.data.get("gridRowAnchor")?.as_guid()?)
    {
        return None;
    }
    Some((columns, rows))
}

/// The sibling index a reflowing `GRID` child takes when a Move drops it at `(x, y)`: the index
/// of the flow child whose stored origin is nearest. `None` when that child is the moved one (it
/// stays in its cell) or the parent does not place children by sibling order.
pub fn reflow_drop_index(
    doc: &Document,
    target: Guid,
    parent: Guid,
    (x, y): (f64, f64),
) -> Option<usize> {
    let node = doc.node(parent)?;
    if stack_mode(&node.data) != Some(AxisMode::Grid) || !grid_reflows(&node.data) {
        return None;
    }
    let flow = flow_children(doc, parent);
    if !flow.contains(&target) {
        return None;
    }
    let origin = |id: Guid| {
        let tf = doc.node(id)?.data.get("transform")?;
        Some((f64::from(tf.num("m02")?), f64::from(tf.num("m12")?)))
    };
    let nearest = flow
        .iter()
        .filter_map(|&id| {
            let (ox, oy) = origin(id)?;
            Some((id, (ox - x).powi(2) + (oy - y).powi(2)))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))?
        .0;
    if nearest == target {
        return None;
    }
    doc.children(parent).iter().position(|&id| id == nearest)
}

/// Column count and child count of a `GRID` parent, for validating a child's span.
pub(crate) fn grid_track_counts(doc: &Document, parent: Guid) -> Result<(usize, usize), FigError> {
    let node = doc
        .node(parent)
        .ok_or_else(|| FigError::malformed(format!("node {parent} does not exist")))?;
    if stack_mode(&node.data) != Some(AxisMode::Grid) {
        return Err(FigError::malformed(format!(
            "node {parent} is not a GRID Auto-Layout container"
        )));
    }
    let children = flow_children(doc, parent).len();
    let rows = explicit_grid_tracks(&node.data, "gridRows")
        .map_err(|_| FigError::malformed("invalid GRID rows"))?;
    Ok((
        grid_col_count(&node.data, children),
        rows.map_or(children, |tracks| tracks.len()),
    ))
}

/// Where a `GRID` container puts its children and how wide and tall each track is.
struct GridPlan {
    cols: usize,
    c_gap: f64,
    r_gap: f64,
    /// Top-left `(column, row)` cell of each child, in `kids` order.
    starts: Vec<(usize, usize)>,
    spans: Vec<(usize, usize)>,
    col_w: Vec<f64>,
    row_h: Vec<f64>,
}

/// Each child's top-left cell and span, in `kids` order, and the track counts.
struct GridPlacement {
    cols: usize,
    rows: usize,
    starts: Vec<(usize, usize)>,
    spans: Vec<(usize, usize)>,
}

/// Auto-places children row by row into `cols` columns; a child with a span takes that many
/// adjacent free cells in one row.
fn place_grid_children(doc: &Document, data: &Val, kids: &[Guid]) -> GridPlacement {
    let cols = grid_col_count(data, kids.len());
    let mut occupied: Vec<Vec<bool>> = Vec::new();
    let mut starts = Vec::with_capacity(kids.len());
    let mut spans = Vec::with_capacity(kids.len());
    let explicit_cols = explicit_grid_tracks(data, "gridColumns").ok().flatten();
    let explicit_rows = explicit_grid_tracks(data, "gridRows").ok().flatten();
    let stored_rows = explicit_rows.as_ref().map(Vec::len);
    let reflow = grid_reflows(data) && explicit_cols.is_some() && stored_rows.is_some();
    if let (Some(cols), Some(rows), false) = (&explicit_cols, &explicit_rows, reflow) {
        let (cols, rows) = (cols.clone(), rows.clone());
        for &cid in kids {
            let position = |field: &str, axis: &[Guid]| {
                doc.node(cid)
                    .and_then(|child| child.data.get(field))
                    .and_then(Val::as_guid)
                    .and_then(|key| axis.iter().position(|t| *t == key))
                    .unwrap_or(0)
            };
            starts.push((
                position("gridColumnAnchor", &cols),
                position("gridRowAnchor", &rows),
            ));
            spans.push(grid_span(doc, cid, cols.len(), rows.len()));
        }
        return GridPlacement {
            cols: cols.len(),
            rows: rows.len(),
            starts,
            spans,
        };
    }
    let (mut row, mut col) = (0_usize, 0_usize);
    for &cid in kids {
        let (cs, rs) = grid_span(doc, cid, cols, kids.len());
        loop {
            if col + cs > cols {
                col = 0;
                row += 1;
                continue;
            }
            while occupied.len() < row + rs {
                occupied.push(vec![false; cols]);
            }
            if (row..row + rs).all(|r| occupied[r][col..col + cs].iter().all(|taken| !taken)) {
                break;
            }
            col += 1;
        }
        for taken_row in &mut occupied[row..row + rs] {
            taken_row[col..col + cs].fill(true);
        }
        starts.push((col, row));
        spans.push((cs, rs));
        col += cs;
    }
    GridPlacement {
        cols,
        rows: occupied
            .len()
            .max(stored_rows.filter(|_| reflow).unwrap_or(0))
            .max(1),
        starts,
        spans,
    }
}

/// How a `GRID` track is sized. Figma stores it on the track's anchor child; `Fixed` is in px and
/// `Flex` is the weight of Figma's "Fill".
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GridTrackSizing {
    Fixed(f64),
    Flex(f64),
    Hug,
}

/// One `GRID` track: the child that anchors it (its first child placed there, the key its sizing is
/// stored under) and its sizing. `anchor` is `None` when no child starts in the track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridTrack {
    pub anchor: Option<Guid>,
    pub sizing: GridTrackSizing,
}

fn track_index(cell: (usize, usize), columns: bool) -> usize {
    if columns { cell.0 } else { cell.1 }
}

/// The tracks on one axis, each sized by its anchor's entry in `gridColumnsSizing` or
/// `gridRowsSizing`. `kids` and `starts` are in placement order.
fn grid_track_list(
    data: &Val,
    kids: &[Guid],
    starts: &[(usize, usize)],
    columns: bool,
    count: usize,
) -> Vec<GridTrack> {
    let field = if columns {
        "gridColumnsSizing"
    } else {
        "gridRowsSizing"
    };
    let explicit = explicit_grid_tracks(data, if columns { "gridColumns" } else { "gridRows" })
        .ok()
        .flatten();
    (0..count)
        .map(|track| {
            let track_id = explicit.as_ref().and_then(|ids| ids.get(track)).copied();
            let anchor = track_id.or_else(|| {
                kids.iter()
                    .zip(starts.iter())
                    .find(|&(_, &cell)| track_index(cell, columns) == track)
                    .map(|(&kid, _)| kid)
            });
            GridTrack {
                anchor,
                sizing: anchor.map_or(GridTrackSizing::Hug, |a| track_sizing_of(data, field, a)),
            }
        })
        .collect()
}

/// The sizing stored for the track anchored by `anchor`. A missing entry, or a type the engine does
/// not know, reads as `Hug`, which is how tracks were sized before track sizing existed.
fn track_sizing_of(data: &Val, field: &str, anchor: Guid) -> GridTrackSizing {
    let function = data
        .path(&[field, "entries"])
        .map_or(&[][..], Val::items)
        .iter()
        .find(|e| e.get("id").and_then(Val::as_guid) == Some(anchor))
        .and_then(|e| e.path(&["trackSize", "minSizing"]));
    let Some(function) = function else {
        return GridTrackSizing::Hug;
    };
    // validate_grid_support has confirmed that the two bounds match.
    let value = function.num("value").map_or(0.0, f64::from);
    let value = if value.is_finite() && value >= 0.0 {
        value
    } else {
        0.0
    };
    match function.text("type") {
        Some("FIXED") => GridTrackSizing::Fixed(value),
        Some("FLEX") => GridTrackSizing::Flex(value),
        _ => GridTrackSizing::Hug,
    }
}

/// The tracks of a `GRID` container on one axis (`columns` or rows), for the editor's track controls.
pub fn grid_tracks(
    doc: &Document,
    parent: Guid,
    columns: bool,
) -> Result<Vec<GridTrack>, FigError> {
    let node = doc
        .node(parent)
        .ok_or_else(|| FigError::malformed(format!("node {parent} does not exist")))?;
    if stack_mode(&node.data) != Some(AxisMode::Grid) {
        return Err(FigError::malformed(format!(
            "node {parent} is not a GRID Auto-Layout container"
        )));
    }
    validate_grid_support(doc, parent)?;
    let kids = flow_children(doc, parent);
    let placement = place_grid_children(doc, &node.data, &kids);
    let count = if columns {
        placement.cols
    } else {
        placement.rows
    };
    Ok(grid_track_list(
        &node.data,
        &kids,
        &placement.starts,
        columns,
        count,
    ))
}

/// The `GRID` container that `anchor` is a child of, after checking that `anchor` is the first
/// child placed in its column (or row, when `columns` is false): only that child anchors a track.
pub(crate) fn check_grid_anchor(
    doc: &Document,
    anchor: Guid,
    columns: bool,
) -> Result<Guid, FigError> {
    let axis = if columns { "gridColumns" } else { "gridRows" };
    if doc.node(anchor).is_none() {
        let mut parents = doc.nodes.iter().filter(|node| {
            stack_mode(&node.data) == Some(AxisMode::Grid)
                && node.data.path(&[axis, "entries"]).is_some_and(|entries| {
                    entries
                        .items()
                        .iter()
                        .any(|entry| entry.get("id").and_then(Val::as_guid) == Some(anchor))
                })
        });
        let parent = parents
            .next()
            .ok_or_else(|| FigError::malformed("unknown GRID track"))?;
        if parents.next().is_some() {
            return Err(FigError::malformed("ambiguous GRID track id"));
        }
        validate_grid_support(doc, parent.id)?;
        return Ok(parent.id);
    }
    let parent = doc.node(anchor).and_then(|n| n.parent).ok_or_else(|| {
        FigError::malformed(format!("node {anchor} has no GRID Auto-Layout parent"))
    })?;
    let node = doc
        .node(parent)
        .ok_or_else(|| FigError::malformed(format!("node {parent} does not exist")))?;
    if stack_mode(&node.data) != Some(AxisMode::Grid) {
        return Err(FigError::malformed(format!(
            "node {parent} is not a GRID Auto-Layout container"
        )));
    }
    validate_grid_support(doc, parent)?;
    if node
        .data
        .path(&[axis, "entries"])
        .is_some_and(|e| !e.items().is_empty())
    {
        return Err(FigError::malformed("explicit GRID tracks need a track id"));
    }
    let kids = flow_children(doc, parent);
    let index = kids.iter().position(|&kid| kid == anchor).ok_or_else(|| {
        FigError::malformed(format!("node {anchor} is not an in-flow child of {parent}"))
    })?;
    let placement = place_grid_children(doc, &node.data, &kids);
    let track = track_index(placement.starts[index], columns);
    if placement.starts[..index]
        .iter()
        .any(|&cell| track_index(cell, columns) == track)
    {
        let axis = if columns { "column" } else { "row" };
        return Err(FigError::malformed(format!(
            "node {anchor} is not the first child placed in {axis} {track} of {parent}"
        )));
    }
    Ok(parent)
}

/// The `field` (`gridColumnsSizing` or `gridRowsSizing`) object with the anchor's track set to
/// `sizing`. Other entries, and fields the engine does not read, are kept as they are.
pub(crate) fn grid_sizing_with_track(
    data: &Val,
    field: &str,
    anchor: Guid,
    sizing: GridTrackSizing,
) -> Val {
    let (kind, value) = match sizing {
        GridTrackSizing::Fixed(px) => ("FIXED", px),
        GridTrackSizing::Flex(weight) => ("FLEX", weight),
        GridTrackSizing::Hug => ("HUG", 0.0),
    };
    let mut root = data
        .get(field)
        .cloned()
        .unwrap_or_else(|| Val::Obj(Obj::new()));
    let mut entries = root
        .get("entries")
        .map_or_else(Vec::new, |e| e.items().to_vec());
    match entries
        .iter()
        .position(|e| e.get("id").and_then(Val::as_guid) == Some(anchor))
    {
        Some(i) => {
            let entry = &mut entries[i];
            let mut track = entry
                .get("trackSize")
                .cloned()
                .unwrap_or_else(|| Val::Obj(Obj::new()));
            for axis in ["minSizing", "maxSizing"] {
                let function = track_function(track.get(axis), kind, value);
                track.set(axis, function);
            }
            entry.set("trackSize", track);
        }
        None => {
            let function = track_function(None, kind, value);
            entries.push(Val::Obj(Obj::from([
                ("id", anchor.to_val()),
                (
                    "trackSize",
                    Val::Obj(Obj::from([
                        ("minSizing", function.clone()),
                        ("maxSizing", function),
                    ])),
                ),
            ])));
        }
    }
    root.set("entries", Val::Arr(entries));
    root
}

/// A `GridTrackSizingFunction` object with its `type` and `value` set, other fields kept.
fn track_function(existing: Option<&Val>, kind: &str, value: f64) -> Val {
    let mut function = existing.cloned().unwrap_or_else(|| Val::Obj(Obj::new()));
    function.set("type", Val::Enum(intern(kind)));
    function.set("value", Val::Float(value));
    function
}

/// The inner size flexible tracks share on each axis, or `None` on an axis that hugs its content.
/// `size` is the container's size before its own min and max bounds.
fn grid_available(data: &Val, size: (f64, f64)) -> (Option<f64>, Option<f64>) {
    let (w, h) = clamp_min_max(data, size.0, size.1);
    let pad = padding_of(data);
    let inner_w =
        (!primary_is_hug(data, AxisMode::Grid)).then(|| (w - pad.left - pad.right).max(0.0));
    let inner_h =
        (!counter_is_hug(data, AxisMode::Grid)).then(|| (h - pad.top - pad.bottom).max(0.0));
    (inner_w, inner_h)
}

/// Track sizes for a `GRID` container. Fixed tracks take their px; hug tracks grow to their
/// children; flexible tracks take what the fixed and hug tracks and the gaps leave, by weight.
/// `available` is the inner size per axis, `None` on a hugging axis (see `grid_available`).
fn grid_plan(
    doc: &Document,
    data: &Val,
    kids: &[Guid],
    sizes: &HashMap<Guid, (f64, f64)>,
    available: (Option<f64>, Option<f64>),
) -> GridPlan {
    let placement = place_grid_children(doc, data, kids);
    let c_gap = f64::from(data.num("gridColumnGap").unwrap_or(0.0));
    let r_gap = f64::from(data.num("gridRowGap").unwrap_or(0.0));
    let starts = placement.starts;
    let mut col_sizing: Vec<GridTrackSizing> =
        grid_track_list(data, kids, &starts, true, placement.cols)
            .iter()
            .map(|t| t.sizing)
            .collect();
    let mut row_sizing: Vec<GridTrackSizing> =
        grid_track_list(data, kids, &starts, false, placement.rows)
            .iter()
            .map(|t| t.sizing)
            .collect();
    let col_fixed: Vec<bool> = col_sizing
        .iter()
        .map(|s| matches!(s, GridTrackSizing::Fixed(_)))
        .collect();
    let row_fixed: Vec<bool> = row_sizing
        .iter()
        .map(|s| matches!(s, GridTrackSizing::Fixed(_)))
        .collect();
    let mut col_w = initial_track_sizes(&col_sizing);
    let mut row_h = initial_track_sizes(&row_sizing);
    // Single-track children first, so spanning children only grow what they still need.
    let mut by_col_span: Vec<usize> = (0..kids.len()).collect();
    by_col_span.sort_by_key(|&i| placement.spans[i].0);
    for i in by_col_span {
        let (cw, _) = sizes[&kids[i]];
        grow_tracks(
            &mut col_w,
            &col_fixed,
            starts[i].0,
            placement.spans[i].0,
            c_gap,
            cw,
        );
    }
    let mut by_row_span: Vec<usize> = (0..kids.len()).collect();
    by_row_span.sort_by_key(|&i| placement.spans[i].1);
    for i in by_row_span {
        let (_, ch) = sizes[&kids[i]];
        grow_tracks(
            &mut row_h,
            &row_fixed,
            starts[i].1,
            placement.spans[i].1,
            r_gap,
            ch,
        );
    }
    // In the public explicit grids, an empty Hug track alongside Fill tracks
    // takes one flexible share until a child occupies it.
    for (columns, sizing, extent, axis) in [
        (true, &mut col_sizing, available.0, "gridColumns"),
        (false, &mut row_sizing, available.1, "gridRows"),
    ] {
        if extent.is_some()
            && data
                .path(&[axis, "entries"])
                .is_some_and(|e| !e.items().is_empty())
            && sizing
                .iter()
                .any(|s| matches!(s, GridTrackSizing::Flex(w) if *w > 0.0))
            && sizing.contains(&GridTrackSizing::Hug)
        {
            let mut occupied = vec![false; sizing.len()];
            for (&start, &span) in starts.iter().zip(&placement.spans) {
                let first = track_index(start, columns);
                occupied[first..first + track_index(span, columns)].fill(true);
            }
            for (kind, used) in sizing.iter_mut().zip(occupied) {
                if !used && *kind == GridTrackSizing::Hug {
                    *kind = GridTrackSizing::Flex(1.0);
                }
            }
        }
    }
    share_flex_tracks(&mut col_w, &col_sizing, available.0, c_gap);
    share_flex_tracks(&mut row_h, &row_sizing, available.1, r_gap);
    GridPlan {
        cols: placement.cols,
        c_gap,
        r_gap,
        starts,
        spans: placement.spans,
        col_w,
        row_h,
    }
}

fn initial_track_sizes(sizing: &[GridTrackSizing]) -> Vec<f64> {
    sizing
        .iter()
        .map(|s| match s {
            GridTrackSizing::Fixed(px) => *px,
            GridTrackSizing::Flex(_) | GridTrackSizing::Hug => 0.0,
        })
        .collect()
}

/// Flexible tracks take their weight's share of the space the other tracks and the gaps leave. A
/// flexible track never shrinks below its children. On a hugging axis, the largest
/// content requirement per unit of weight sets the size of one flexible unit.
fn share_flex_tracks(
    tracks: &mut [f64],
    sizing: &[GridTrackSizing],
    available: Option<f64>,
    gap: f64,
) {
    let mut remaining = available.unwrap_or_default() - gap * tracks.len().saturating_sub(1) as f64;
    let mut flexible = Vec::new();
    for (size, kind) in tracks.iter_mut().zip(sizing) {
        match *kind {
            GridTrackSizing::Flex(weight) if weight > 0.0 => flexible.push((size, weight)),
            _ => remaining -= *size,
        }
    }
    // Reserve the most constrained tracks first. Once a share fits its minimum,
    // every smaller minimum per unit of weight also fits.
    flexible.sort_unstable_by(|(a, wa), (b, wb)| (**b / wb).total_cmp(&(**a / wa)));
    if available.is_none() {
        if let Some((size, weight)) = flexible.first() {
            let unit = **size / weight;
            for (size, w) in flexible {
                *size = size.max(unit * w);
            }
        }
        return;
    }
    let mut weight: f64 = flexible.iter().map(|(_, w)| w).sum();
    for (size, w) in flexible {
        if remaining <= 0.0 || weight <= 0.0 {
            break;
        }
        *size = size.max(remaining * (w / weight));
        remaining -= *size;
        weight -= w;
    }
}

/// Grows the tracks a child covers until they, with their gaps, fit `need`. As in CSS grid the
/// shortfall is split evenly across the spanned tracks that are not `Fixed`.
fn grow_tracks(tracks: &mut [f64], fixed: &[bool], start: usize, span: usize, gap: f64, need: f64) {
    let range = start..start + span;
    let have: f64 = tracks[range.clone()].iter().sum::<f64>() + gap * (span - 1) as f64;
    let growable = range.clone().filter(|&t| !fixed[t]).count();
    if need > have && growable > 0 {
        let add = (need - have) / growable as f64;
        for t in range.filter(|&t| !fixed[t]) {
            tracks[t] += add;
        }
    }
}

/// A child's column and row span, clamped to the grid. File data may hold any value, so a span
/// below 1 reads as 1 and a span past the grid is cut to it.
fn grid_span(doc: &Document, cid: Guid, cols: usize, kid_count: usize) -> (usize, usize) {
    let read = |key: &str, max: usize| {
        doc.node(cid)
            .and_then(|n| n.data.get(key))
            .and_then(Val::as_u32)
            .map_or(1, |s| (s as usize).clamp(1, max.max(1)))
    };
    (read("gridColumnSpan", cols), read("gridRowSpan", kid_count))
}

fn read_size(data: &Val) -> (f64, f64) {
    let x = data
        .path(&["size", "x"])
        .and_then(Val::as_f32)
        .map_or(0.0, f64::from);
    let y = data
        .path(&["size", "y"])
        .and_then(Val::as_f32)
        .map_or(0.0, f64::from);
    (x.max(0.0), y.max(0.0))
}

fn read_pos(data: &Val) -> (f64, f64) {
    let x = data
        .path(&["transform", "m02"])
        .and_then(Val::as_f32)
        .map_or(0.0, f64::from);
    let y = data
        .path(&["transform", "m12"])
        .and_then(Val::as_f32)
        .map_or(0.0, f64::from);
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Node;
    use crate::edit::geometry::matrix_2x3;
    use crate::intern;

    fn make_node(
        id: Guid,
        parent: Option<Guid>,
        pos: &str,
        kind: &str,
        w: f64,
        h: f64,
        extra: Obj,
    ) -> Node {
        let mut o = extra;
        o.insert("guid", id.to_val());
        o.insert("type", Val::Enum(intern(kind)));
        o.insert("visible", Val::Bool(true));
        o.insert("transform", matrix_2x3(0.0, 0.0, 0.0));
        o.insert(
            "size",
            Val::Obj(Obj::from([("x", Val::Float(w)), ("y", Val::Float(h))])),
        );
        if let Some(p) = parent {
            o.insert(
                "parentIndex",
                Val::Obj(Obj::from([
                    ("guid", p.to_val()),
                    ("position", Val::Str(pos.into())),
                ])),
            );
        }
        Node::from_data(Val::Obj(o)).unwrap()
    }

    #[test]
    fn horizontal_fill_with_min_max_clamping_and_vertical_hug() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/stacks_wrap.fig");
        let mut doc = Document::open(path).unwrap();
        let page = doc.pages[0];

        let stack_id = Guid(999, 1);
        let c1 = Guid(999, 2);
        let c2 = Guid(999, 3);
        let stack = make_node(
            stack_id,
            Some(page),
            "~1",
            "FRAME",
            320.0,
            10.0,
            Obj::from([
                ("stackMode", Val::Enum(intern("HORIZONTAL"))),
                ("stackPrimarySizing", Val::Enum(intern("FIXED"))),
                ("stackCounterSizing", Val::Enum(intern("RESIZE_TO_FIT"))),
                ("stackHorizontalPadding", Val::Float(10.0)),
                ("stackVerticalPadding", Val::Float(12.0)),
                ("stackSpacing", Val::Float(20.0)),
            ]),
        );
        // c1 has FILL + maxSize.x = 80; c2 has FILL uncapped -> remaining (300 - 20 = 280) => c1=80, c2=200!
        let n1 = make_node(
            c1,
            Some(stack_id),
            "a",
            "ROUNDED_RECTANGLE",
            40.0,
            44.0,
            Obj::from([
                ("stackChildPrimaryGrow", Val::Float(1.0)),
                (
                    "maxSize",
                    Val::Obj(Obj::from([(
                        "value",
                        Val::Obj(Obj::from([
                            ("x", Val::Float(80.0)),
                            ("y", Val::Float(1000.0)),
                        ])),
                    )])),
                ),
            ]),
        );
        let n2 = make_node(
            c2,
            Some(stack_id),
            "b",
            "ROUNDED_RECTANGLE",
            40.0,
            30.0,
            Obj::from([
                ("stackChildPrimaryGrow", Val::Float(1.0)),
                ("stackChildAlignSelf", Val::Enum(intern("STRETCH"))),
            ]),
        );
        let mut nodes = doc.nodes.clone();
        nodes.extend([stack, n1, n2]);
        doc.set_nodes(nodes).unwrap();

        apply_auto_layout_to_doc(&mut doc, Some(stack_id)).unwrap();
        assert_eq!(read_size(&doc.node(stack_id).unwrap().data), (320.0, 68.0));
        assert_eq!(read_size(&doc.node(c1).unwrap().data), (80.0, 44.0));
        assert_eq!(read_pos(&doc.node(c1).unwrap().data), (10.0, 12.0));
        assert_eq!(read_size(&doc.node(c2).unwrap().data), (200.0, 44.0));
        assert_eq!(read_pos(&doc.node(c2).unwrap().data), (110.0, 12.0));
    }
}
