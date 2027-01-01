//! Paints, Effects, Embedded Image SHA-1 Import, Local Styles (`FILL`, `STROKE`, `TEXT`,
//! `EFFECT`, `GRID`), and Variables & Modes (`VARIABLE_SET`, `VARIABLE`, `colorVar`,
//! `variableConsumptionMap`, `variableModeBySetMap`).

use crate::edit::geometry::{parse_hex_rgba, parse_hex_solid_paint, sync_node_derived_caches};
use crate::edit::schema_check::{intern_node_enum, intern_node_enum_path, require_finite_f32};
use crate::edit::{GuidAlloc, Txn, fractional};
use crate::tokens::Tokens;
use crate::{Document, FigError, Guid, Obj, Val, intern, sha1};

/// Builds a `SOLID` paint `Val` from normalized `0.0..=1.0` RGBA components.
pub fn solid_paint(r: f64, g: f64, b: f64, a: f64) -> Val {
    Val::Obj(Obj::from([
        ("type", Val::Enum(intern("SOLID"))),
        ("visible", Val::Bool(true)),
        ("opacity", Val::Float(a.clamp(0.0, 1.0))),
        ("blendMode", Val::Enum(intern("NORMAL"))),
        (
            "color",
            Val::Obj(Obj::from([
                ("r", Val::Float(r.clamp(0.0, 1.0))),
                ("g", Val::Float(g.clamp(0.0, 1.0))),
                ("b", Val::Float(b.clamp(0.0, 1.0))),
                ("a", Val::Float(1.0)),
            ])),
        ),
    ]))
}

/// Parses `#RRGGBB` or `#RRGGBBAA` into a `SOLID` paint `Val`.
pub fn hex_paint(hex: &str) -> Result<Val, FigError> {
    parse_hex_solid_paint(hex)
        .ok_or_else(|| FigError::malformed(format!("invalid hex colour {hex:?}")))
}

/// Parses `#RRGGBB` or `#RRGGBBAA` into a `Color` struct `Val` (`{ r, g, b, a }`) preserving
/// alpha directly in `a` (used by `COLOR` variables).
pub(crate) fn hex_color(hex: &str) -> Result<Val, FigError> {
    let [r, g, b, a] = parse_hex_rgba(hex)
        .ok_or_else(|| FigError::malformed(format!("invalid hex colour {hex:?}")))?;
    Ok(Val::Obj(Obj::from([
        ("r", Val::Float(r)),
        ("g", Val::Float(g)),
        ("b", Val::Float(b)),
        ("a", Val::Float(a)),
    ])))
}

/// Builds a linear/radial/angular/diamond gradient paint `Val`.
pub fn gradient_paint(
    kind: &str,
    stops: &[(f64, [f64; 4])],
    opacity: f64,
) -> Result<Val, FigError> {
    if !matches!(
        kind,
        "GRADIENT_LINEAR" | "GRADIENT_RADIAL" | "GRADIENT_ANGULAR" | "GRADIENT_DIAMOND"
    ) {
        return Err(FigError::malformed(format!(
            "unsupported gradient type {kind}"
        )));
    }
    let stop_vals: Vec<Val> = stops
        .iter()
        .map(|(pos, [r, g, b, a])| {
            Val::Obj(Obj::from([
                ("position", Val::Float(pos.clamp(0.0, 1.0))),
                (
                    "color",
                    Val::Obj(Obj::from([
                        ("r", Val::Float(r.clamp(0.0, 1.0))),
                        ("g", Val::Float(g.clamp(0.0, 1.0))),
                        ("b", Val::Float(b.clamp(0.0, 1.0))),
                        ("a", Val::Float(a.clamp(0.0, 1.0))),
                    ])),
                ),
            ]))
        })
        .collect();
    Ok(Val::Obj(Obj::from([
        ("type", Val::Enum(intern(kind))),
        ("visible", Val::Bool(true)),
        ("opacity", Val::Float(opacity.clamp(0.0, 1.0))),
        ("blendMode", Val::Enum(intern("NORMAL"))),
        ("stops", Val::Arr(stop_vals)),
        (
            "transform",
            Val::Obj(Obj::from([
                ("m00", Val::Float(1.0)),
                ("m01", Val::Float(0.0)),
                ("m02", Val::Float(0.0)),
                ("m10", Val::Float(0.0)),
                ("m11", Val::Float(1.0)),
                ("m12", Val::Float(0.0)),
            ])),
        ),
    ])))
}

/// Imports raw PNG/JPEG/WebP/GIF bytes into `txn.add_images` addressed by lowercase SHA-1 hex
/// and returns the 40-char hash.
pub fn import_image_bytes(txn: &mut Txn, bytes: Vec<u8>) -> Result<String, FigError> {
    if bytes.is_empty() {
        return Err(FigError::malformed("cannot import empty image bytes"));
    }
    let hash = sha1::sha1_hex(&bytes);
    if !txn.add_images.iter().any(|(h, _)| h == &hash) {
        txn.add_images.push((hash.clone(), bytes));
    }
    Ok(hash)
}

/// Figma stores the Crop image scale mode as `STRETCH`.
pub(crate) fn image_scale_mode(mode: &str) -> &str {
    if mode.eq_ignore_ascii_case("CROP") {
        "STRETCH"
    } else {
        mode
    }
}

/// Builds an `IMAGE` paint referencing a 40-character lowercase hex SHA-1 hash.
pub fn image_paint(sha1_hex: &str, scale_mode: &str, opacity: f64) -> Result<Val, FigError> {
    let mode = match image_scale_mode(scale_mode) {
        mode @ ("STRETCH" | "FIT" | "FILL" | "TILE") => Val::Enum(intern(mode)),
        other => {
            return Err(FigError::malformed(format!(
                "unsupported imageScaleMode {other:?}"
            )));
        }
    };
    image_paint_with_scale_mode(sha1_hex, mode, opacity)
}

pub(crate) fn image_paint_with_scale_mode(
    sha1_hex: &str,
    scale_mode: Val,
    opacity: f64,
) -> Result<Val, FigError> {
    require_finite_f32(opacity, "image_paint opacity")?;
    let raw = parse_hex_bytes(sha1_hex)
        .ok_or_else(|| FigError::malformed(format!("invalid 40-hex image SHA-1 {sha1_hex:?}")))?;
    Ok(Val::Obj(Obj::from([
        ("type", Val::Enum(intern("IMAGE"))),
        ("visible", Val::Bool(true)),
        ("opacity", Val::Float(opacity.clamp(0.0, 1.0))),
        ("blendMode", Val::Enum(intern("NORMAL"))),
        ("imageScaleMode", scale_mode),
        (
            "image",
            Val::Obj(Obj::from([
                ("hash", Val::Bytes(raw)),
                ("name", Val::Str(sha1_hex.to_ascii_lowercase())),
            ])),
        ),
    ])))
}

/// Builds a `DROP_SHADOW` or `INNER_SHADOW` `Effect` `Val`.
pub fn shadow_effect(
    inner: bool,
    rgba: [f64; 4],
    offset: (f64, f64),
    radius: f64,
    spread: f64,
) -> Val {
    let kind = if inner { "INNER_SHADOW" } else { "DROP_SHADOW" };
    Val::Obj(Obj::from([
        ("type", Val::Enum(intern(kind))),
        ("visible", Val::Bool(true)),
        ("blendMode", Val::Enum(intern("NORMAL"))),
        (
            "color",
            Val::Obj(Obj::from([
                ("r", Val::Float(rgba[0].clamp(0.0, 1.0))),
                ("g", Val::Float(rgba[1].clamp(0.0, 1.0))),
                ("b", Val::Float(rgba[2].clamp(0.0, 1.0))),
                ("a", Val::Float(rgba[3].clamp(0.0, 1.0))),
            ])),
        ),
        (
            "offset",
            Val::Obj(Obj::from([
                ("x", Val::Float(offset.0)),
                ("y", Val::Float(offset.1)),
            ])),
        ),
        ("radius", Val::Float(radius.max(0.0))),
        ("spread", Val::Float(spread)),
        ("showShadowBehindNode", Val::Bool(true)),
    ]))
}

/// Builds a layer (`FOREGROUND_BLUR`) or background (`BACKGROUND_BLUR`) blur `Effect` `Val`.
pub fn blur_effect(background: bool, radius: f64) -> Val {
    let kind = if background {
        "BACKGROUND_BLUR"
    } else {
        "FOREGROUND_BLUR"
    };
    Val::Obj(Obj::from([
        ("type", Val::Enum(intern(kind))),
        ("visible", Val::Bool(true)),
        ("radius", Val::Float(radius.max(0.0))),
    ]))
}

/// Ensures an internal-only `CANVAS` exists (creating one in `txn` if needed) and returns its `Guid`.
pub fn ensure_internal_canvas(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
) -> Result<Guid, FigError> {
    if let Some(&ic) = doc.internal_pages.first() {
        return Ok(ic);
    }
    let root = doc
        .root
        .ok_or_else(|| FigError::malformed("document has no DOCUMENT root"))?;
    let ic = alloc.next_guid();
    let last_pos = doc
        .children(root)
        .last()
        .and_then(|id| doc.node(*id))
        .map(|n| n.position.as_str());
    let pos = fractional::between(last_pos, None);
    txn.create_node(
        ic,
        Val::Obj(Obj::from([
            ("guid", ic.to_val()),
            ("phase", Val::Enum(intern("CREATED"))),
            ("type", Val::Enum(intern("CANVAS"))),
            ("name", Val::Str("Internal Only Canvas".into())),
            ("visible", Val::Bool(true)),
            ("internalOnly", Val::Bool(true)),
            (
                "parentIndex",
                Val::Obj(Obj::from([
                    ("guid", root.to_val()),
                    ("position", Val::Str(pos)),
                ])),
            ),
        ])),
    );
    Ok(ic)
}

/// Creates a local style (`FILL`, `STROKE`, `TEXT`, `EFFECT`, `GRID`) on the internal canvas.
pub fn create_local_style(
    doc: &Document,
    txn: &mut Txn,
    alloc: &mut GuidAlloc,
    style_type: &str,
    name: &str,
    mut payload: Obj,
) -> Result<Guid, FigError> {
    let schema = doc.decoded_schema()?;
    let style_type_enum = intern_node_enum(&schema, "styleType", style_type, "create_local_style")?;
    let ic = ensure_internal_canvas(doc, txn, alloc)?;
    let sid = alloc.next_guid();
    let last_pos = doc
        .children(ic)
        .last()
        .and_then(|id| doc.node(*id))
        .map(|n| n.position.as_str());
    let pos = fractional::between(last_pos, None);

    let node_type = match style_type {
        "TEXT" => "TEXT",
        _ => "ROUNDED_RECTANGLE",
    };
    payload.insert("guid", sid.to_val());
    payload.insert("phase", Val::Enum(intern("CREATED")));
    payload.insert("type", Val::Enum(intern(node_type)));
    payload.insert("name", Val::Str(name.into()));
    payload.insert("visible", Val::Bool(true));
    payload.insert("styleType", style_type_enum);
    payload.insert(
        "parentIndex",
        Val::Obj(Obj::from([
            ("guid", ic.to_val()),
            ("position", Val::Str(pos)),
        ])),
    );
    txn.create_node(sid, Val::Obj(payload));
    Ok(sid)
}

/// Binds or unbinds (`style_id = None`) a local style on `node_id` for `slot`
/// (`"fill"`, `"stroke"`, `"text"`, `"effect"`, `"grid"`), syncing the cached paint/effect list.
pub fn bind_style(
    doc: &Document,
    txn: &mut Txn,
    node_id: Guid,
    slot: &str,
    style_id: Option<Guid>,
) -> Result<(), FigError> {
    let Some(node) = doc.node(node_id) else {
        return Err(FigError::malformed(format!("missing node {node_id}")));
    };
    let (style_field, legacy_field, cache_field) = match slot {
        "fill" => (
            "styleIdForFill",
            "inheritFillStyleID",
            Some(("fillPaints", "fillPaints")),
        ),
        "stroke" => (
            "styleIdForStrokeFill",
            "inheritFillStyleIDForStroke",
            Some(("fillPaints", "strokePaints")),
        ),
        "text" => ("styleIdForText", "inheritTextStyleID", None),
        "effect" => (
            "styleIdForEffect",
            "inheritEffectStyleID",
            Some(("effects", "effects")),
        ),
        "grid" => (
            "styleIdForGrid",
            "inheritGridStyleID",
            Some(("layoutGrids", "layoutGrids")),
        ),
        other => return Err(FigError::malformed(format!("unknown style slot {other:?}"))),
    };

    let mut set = Obj::new();
    let mut unset = Vec::new();
    match style_id {
        Some(sid) => {
            let Some(style_node) = doc.node(sid) else {
                return Err(FigError::malformed(format!("missing style node {sid}")));
            };
            let schema = doc.decoded_schema()?;
            let node_def = schema.def("NodeChange");
            if node_def.is_some_and(|d| d.field(style_field).is_some()) {
                set.insert(style_field, Val::Obj(Obj::from([("guid", sid.to_val())])));
            }
            if node_def.is_some_and(|d| d.field(legacy_field).is_some()) {
                set.insert(legacy_field, sid.to_val());
            }
            if let Some((src_f, dst_f)) = cache_field
                && let Some(cached) = style_node.data.get(src_f)
            {
                if matches!(slot, "fill" | "stroke") {
                    crate::edit::specs::reject_self_pattern(cached, node_id)?;
                }
                set.insert(dst_f, cached.clone());
            }
            if slot == "text" {
                // A layer stores the style's text settings itself, as Figma does.
                let (text, text_unset) = crate::edit::styles::text_fields(doc, sid, &node.data)?;
                for (k, v) in text.iter() {
                    set.insert(k, v.clone());
                }
                unset.extend(text_unset);
                if doc
                    .node(node_id)
                    .is_some_and(|n| n.data.get("derivedTextData").is_some())
                {
                    unset.push("derivedTextData".into());
                }
            }
        }
        None => {
            if node.data.get(style_field).is_some() {
                unset.push(style_field.into());
            }
            if node.data.get(legacy_field).is_some() {
                unset.push(legacy_field.into());
            }
        }
    }
    sync_node_derived_caches(
        doc,
        &node.kind,
        &node.data,
        &mut set,
        &mut unset,
        &mut txn.add_blobs,
    );
    txn.modify(node_id, set, unset);
    Ok(())
}

/// Resolves the effective mode `Guid` for `collection_id` at `node_id` by walking `node_id`
/// and its ancestors' `variableModeBySetMap`, falling back to `collection.default_mode`.
pub fn resolve_effective_mode(
    doc: &Document,
    tokens: &Tokens,
    node_id: Guid,
    collection_id: Guid,
) -> Option<Guid> {
    let mut cur = Some(node_id);
    while let Some(id) = cur {
        let node = doc.node(id)?;
        if let Some(entries) = node.data.path(&["variableModeBySetMap", "entries"]) {
            for e in entries.items() {
                let set_guid = e
                    .get("variableSetID")
                    .and_then(|v| v.as_guid().or_else(|| v.get("guid").and_then(Val::as_guid)));
                if set_guid == Some(collection_id)
                    && let Some(mid) = e.get("variableModeID").and_then(Val::as_guid)
                {
                    return Some(mid);
                }
            }
        }
        cur = node.parent;
    }
    tokens
        .collection(collection_id)
        .and_then(|c| c.default_mode)
}

/// Sets an explicit variable mode override on a container (`FRAME`, `SECTION`, `CANVAS`).
pub fn set_explicit_variable_mode(
    doc: &Document,
    txn: &mut Txn,
    container_id: Guid,
    collection_id: Guid,
    mode_id: Option<Guid>,
) -> Result<(), FigError> {
    let Some(node) = doc.node(container_id) else {
        return Err(FigError::malformed(format!("missing node {container_id}")));
    };
    let mut entries: Vec<Val> = node
        .data
        .path(&["variableModeBySetMap", "entries"])
        .map(|v| v.items().to_vec())
        .unwrap_or_default();
    entries.retain(|e| {
        let set_guid = e
            .get("variableSetID")
            .and_then(|v| v.as_guid().or_else(|| v.get("guid").and_then(Val::as_guid)));
        set_guid != Some(collection_id)
    });
    if let Some(mid) = mode_id {
        entries.push(Val::Obj(Obj::from([
            (
                "variableSetID",
                Val::Obj(Obj::from([("guid", collection_id.to_val())])),
            ),
            ("variableModeID", mid.to_val()),
        ])));
    }
    txn.set_field(
        container_id,
        "variableModeBySetMap",
        Val::Obj(Obj::from([("entries", Val::Arr(entries))])),
    );
    Ok(())
}

/// Binds a `COLOR` variable `var_id` onto paint `paint_index` of `fillPaints` or `strokePaints`.
pub fn bind_paint_color_variable(
    doc: &Document,
    txn: &mut Txn,
    node_id: Guid,
    paint_list_field: &str,
    paint_index: usize,
    var_id: Option<Guid>,
) -> Result<(), FigError> {
    if !matches!(paint_list_field, "fillPaints" | "strokePaints") {
        return Err(FigError::malformed(format!(
            "unsupported paint field {paint_list_field:?} (expected fillPaints or strokePaints)"
        )));
    }
    let Some(node) = doc.node(node_id) else {
        return Err(FigError::malformed(format!("missing node {node_id}")));
    };
    if let Some(var) = var_id.and_then(|vid| doc.node(vid))
        && !crate::edit::variables::paint_scopes_allow(var, node, paint_list_field)
    {
        return Err(FigError::malformed(format!(
            "{} is scoped to other paints than {paint_list_field}",
            var.id
        )));
    }
    let mut paints: Vec<Val> = node
        .data
        .get(paint_list_field)
        .map(|v| v.items().to_vec())
        .unwrap_or_default();
    let Some(paint) = paints.get_mut(paint_index) else {
        return Err(FigError::malformed(format!(
            "node {node_id} {paint_list_field}[{paint_index}] out of range"
        )));
    };
    *paint = paint.clone().into_owned();
    if let Val::Obj(ref mut po) = *paint {
        match var_id {
            Some(vid) => {
                po.insert("colorVar", color_var_alias(vid));
            }
            None => {
                po.remove("colorVar");
            }
        }
    }
    // Keep the stored colour in step with the variable, as Figma does.
    let mut staged = node.clone();
    staged.data.set(paint_list_field, Val::Arr(paints.clone()));
    let tokens = crate::tokens::Tokens::new(doc);
    if let Some(fresh) =
        crate::edit::variables::refreshed_paints(doc, &tokens, &staged, paint_list_field)
    {
        paints = fresh.items().to_vec();
    }
    txn.set_field(node_id, paint_list_field, Val::Arr(paints));
    Ok(())
}

/// The `colorVar` that binds the `COLOR` variable `vid` to a paint or a gradient stop.
fn color_var_alias(vid: Guid) -> Val {
    Val::Obj(Obj::from([
        ("dataType", Val::Enum(intern("ALIAS"))),
        ("resolvedDataType", Val::Enum(intern("COLOR"))),
        (
            "value",
            Val::Obj(Obj::from([(
                "alias",
                Val::Obj(Obj::from([("guid", vid.to_val())])),
            )])),
        ),
    ]))
}

/// Binds a `COLOR` variable `var_id` onto stop `stop_index` of paint `paint_index` of `fillPaints`
/// or `strokePaints`, through the paint's `stopsVar` (one entry per stop, as Figma stores it).
/// `None` unbinds the stop and keeps the colour it last had.
pub fn bind_stop_color_variable(
    doc: &Document,
    txn: &mut Txn,
    node_id: Guid,
    paint_list_field: &str,
    paint_index: usize,
    stop_index: usize,
    var_id: Option<Guid>,
) -> Result<(), FigError> {
    if !matches!(paint_list_field, "fillPaints" | "strokePaints") {
        return Err(FigError::malformed(format!(
            "unsupported paint field {paint_list_field:?} (expected fillPaints or strokePaints)"
        )));
    }
    let Some(node) = doc.node(node_id) else {
        return Err(FigError::malformed(format!("missing node {node_id}")));
    };
    if let Some(vid) = var_id {
        let Some(var) = doc.node(vid) else {
            return Err(FigError::malformed(format!("missing variable {vid}")));
        };
        if crate::edit::variables::VarType::of(var) != Some(crate::edit::variables::VarType::Color)
        {
            return Err(FigError::malformed(format!(
                "{vid} is not a COLOR variable"
            )));
        }
        if !crate::edit::variables::paint_scopes_allow(var, node, paint_list_field) {
            return Err(FigError::malformed(format!(
                "{vid} is scoped to other paints than {paint_list_field}"
            )));
        }
    }
    let mut paints: Vec<Val> = node
        .data
        .get(paint_list_field)
        .map(|v| v.items().to_vec())
        .unwrap_or_default();
    let Some(paint) = paints.get_mut(paint_index) else {
        return Err(FigError::malformed(format!(
            "node {node_id} {paint_list_field}[{paint_index}] out of range"
        )));
    };
    *paint = paint.clone().into_owned();
    let stops: Vec<Val> = paint
        .get("stops")
        .map(|v| v.items().to_vec())
        .unwrap_or_default();
    if stop_index >= stops.len() {
        return Err(FigError::malformed(format!(
            "node {node_id} {paint_list_field}[{paint_index}] has no stop {stop_index}"
        )));
    }
    // One `stopsVar` entry per stop: the stop's position and colour, with the binding it had.
    let previous: Vec<Val> = paint
        .get("stopsVar")
        .map(|v| v.items().to_vec())
        .unwrap_or_default();
    let mut stop_vars: Vec<Val> = stops
        .into_iter()
        .enumerate()
        .map(|(k, stop)| {
            let mut entry = stop;
            if let Some(cv) = previous.get(k).and_then(|e| e.get("colorVar")) {
                entry.set("colorVar", cv.clone());
            }
            entry
        })
        .collect();
    if let Some(entry) = stop_vars.get_mut(stop_index) {
        match var_id {
            Some(vid) => entry.set("colorVar", color_var_alias(vid)),
            None => {
                if let Val::Obj(o) = entry {
                    o.remove("colorVar");
                }
            }
        }
    }
    paint.set("stopsVar", Val::Arr(stop_vars));
    // Keep the stored colours in step with the variables, as Figma does.
    let mut staged = node.clone();
    staged.data.set(paint_list_field, Val::Arr(paints.clone()));
    let tokens = crate::tokens::Tokens::new(doc);
    if let Some(fresh) =
        crate::edit::variables::refreshed_paints(doc, &tokens, &staged, paint_list_field)
    {
        paints = fresh.items().to_vec();
    }
    txn.set_field(node_id, paint_list_field, Val::Arr(paints));
    Ok(())
}

/// Updates a `VARIABLE` node's value for `mode_id` (`COLOR` hex, `FLOAT`, `STRING`, `BOOL`, or alias).
pub fn set_variable_mode_value(
    doc: &Document,
    txn: &mut Txn,
    variable_id: Guid,
    mode_id: Guid,
    value_val: Val,
    data_type: &str,
    resolved_type: &str,
) -> Result<(), FigError> {
    let Some(var_node) = doc.node(variable_id) else {
        return Err(FigError::malformed(format!(
            "missing VARIABLE {variable_id}"
        )));
    };
    if var_node.kind != "VARIABLE" {
        return Err(FigError::malformed(format!(
            "node {variable_id} is {}, expected VARIABLE",
            var_node.kind
        )));
    }
    let schema = doc.decoded_schema()?;
    let data_type_enum = intern_node_enum_path(
        &schema,
        &["variableDataValues", "entries", "variableData", "dataType"],
        data_type,
        "set_variable_mode_value",
    )?;
    let resolved_type_enum = intern_node_enum_path(
        &schema,
        &[
            "variableDataValues",
            "entries",
            "variableData",
            "resolvedDataType",
        ],
        resolved_type,
        "set_variable_mode_value",
    )?;
    let mut entries: Vec<Val> = var_node
        .data
        .path(&["variableDataValues", "entries"])
        .map(|v| v.items().to_vec())
        .unwrap_or_default();

    let var_data = Val::Obj(Obj::from([
        ("dataType", data_type_enum),
        ("resolvedDataType", resolved_type_enum),
        ("value", value_val),
    ]));

    if let Some(existing) = entries
        .iter_mut()
        .find(|e| e.get("modeID").and_then(Val::as_guid) == Some(mode_id))
    {
        *existing = existing.clone().into_owned();
        existing.set("variableData", var_data);
    } else {
        entries.push(Val::Obj(Obj::from([
            ("modeID", mode_id.to_val()),
            ("variableData", var_data),
        ])));
    }

    txn.set_field(
        variable_id,
        "variableDataValues",
        Val::Obj(Obj::from([("entries", Val::Arr(entries))])),
    );
    Ok(())
}

fn parse_hex_bytes(hex_str: &str) -> Option<Vec<u8>> {
    let s = hex_str.trim();
    if !s.is_ascii() || s.len() != 40 {
        return None;
    }
    let bytes = hex::decode(s).ok()?;
    (bytes.len() == 20).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_paint_and_image_import_compute_valid_payloads() {
        let p = hex_paint("#33669980").expect("hex paint");
        assert_eq!(p.text("type"), Some("SOLID"));
        assert!((p.num("opacity").unwrap() - (128.0 / 255.0)).abs() < 1e-4);

        let mut txn = Txn::new("Import");
        let h = import_image_bytes(&mut txn, b"abc".to_vec()).expect("import");
        assert_eq!(h, "a9993e364706816aba3e25717850c26c9cd0d89d");
        let ip = image_paint(&h, "FILL", 1.0).expect("image paint");
        assert_eq!(ip.text("type"), Some("IMAGE"));
        let crop = image_paint(&h, "CROP", 1.0).expect("crop paint");
        assert_eq!(crop.text("imageScaleMode"), Some("STRETCH"));
        assert_eq!(
            ip.path(&["image", "hash"])
                .unwrap()
                .as_bytes()
                .unwrap()
                .len(),
            20
        );
    }

    #[test]
    fn multibyte_hex_and_sha1_inputs_return_err() {
        assert!(hex_paint("aé123").is_err());
        assert!(hex_paint("#aé12345").is_err());

        let bad_40_bytes = format!("é{}", "a".repeat(38));
        assert_eq!(bad_40_bytes.len(), 40);
        assert!(image_paint(&bad_40_bytes, "FILL", 1.0).is_err());
    }
}
