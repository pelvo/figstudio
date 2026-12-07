//! Style, variable, and collection dependency compatibility checks for reused masters.

use std::collections::HashMap;

use crate::{Guid, Val};

use super::{ReuseDepCtx, dep_guid_matches, map_dep_guid};

const PAINT_EFFECT_COLOR_VAR_FIELDS: [&str; 4] = [
    "fillPaints",
    "strokePaints",
    "textDecorationFillPaints",
    "effects",
];

const STYLE_OVERRIDE_TABLE_CONTAINERS: [&str; 2] = ["textData", "vectorData"];

fn ref_guid(v: &Val) -> Option<Guid> {
    v.as_guid().or_else(|| v.get("guid").and_then(Val::as_guid))
}

fn is_style_ref_key(k: &str) -> bool {
    k.starts_with("styleIdFor") || (k.starts_with("inherit") && k.contains("StyleID"))
}

fn collect_alias_guids(val: &Val, out: &mut Vec<Guid>) {
    match val.view() {
        Val::Obj(o) => {
            if let Some(alias) = o.get("alias")
                && let Some(g) = ref_guid(alias)
            {
                out.push(g);
            }
            for (k, v) in o.iter() {
                if k != "alias" {
                    collect_alias_guids(v, out);
                }
            }
        }
        Val::Arr(items) => {
            for item in items {
                collect_alias_guids(item, out);
            }
        }
        _ => {}
    }
}

fn extract_paint_effect_color_vars(
    val: &Val,
    field: &str,
) -> Vec<(usize, Option<usize>, Vec<Guid>)> {
    let mut out = Vec::new();
    for (idx, item) in val
        .get(field)
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        if let Some(cv) = item.get("colorVar") {
            let mut aliases = Vec::new();
            collect_alias_guids(cv, &mut aliases);
            if !aliases.is_empty() {
                out.push((idx, None, aliases));
            }
        }
        for (sidx, stop) in item
            .get("stops")
            .map(Val::items)
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            if let Some(cv) = stop.get("colorVar") {
                let mut aliases = Vec::new();
                collect_alias_guids(cv, &mut aliases);
                if !aliases.is_empty() {
                    out.push((idx, Some(sidx), aliases));
                }
            }
        }
    }
    out
}

fn extract_var_consumption_aliases(
    val: &Val,
    map_field: &str,
) -> Option<HashMap<String, Vec<Guid>>> {
    let mut map = HashMap::new();
    for entry in val
        .path(&[map_field, "entries"])
        .map(Val::items)
        .unwrap_or_default()
    {
        let Some(vd) = entry.get("variableData") else {
            continue;
        };
        if map_field == "parameterConsumptionMap" && vd.text("dataType") == Some("PROP_REF") {
            continue;
        }
        let mut aliases = Vec::new();
        collect_alias_guids(vd, &mut aliases);
        if aliases.is_empty() {
            continue;
        }
        let field = entry.text("variableField")?;
        if map.insert(field.to_string(), aliases).is_some() {
            return None;
        }
    }
    Some(map)
}

fn extract_var_data_value_aliases(val: &Val) -> Option<HashMap<Option<Guid>, Vec<Guid>>> {
    let mut map = HashMap::new();
    for entry in val
        .path(&["variableDataValues", "entries"])
        .map(Val::items)
        .unwrap_or_default()
    {
        let Some(vd) = entry.get("variableData") else {
            continue;
        };
        let mut aliases = Vec::new();
        collect_alias_guids(vd, &mut aliases);
        if aliases.is_empty() {
            continue;
        }
        let mode_id = entry.get("modeID").and_then(Val::as_guid);
        if map.insert(mode_id, aliases).is_some() {
            return None;
        }
    }
    Some(map)
}

fn extract_var_mode_sets(val: &Val) -> Vec<(Guid, Option<Guid>)> {
    val.path(&["variableModeBySetMap", "entries"])
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .filter_map(|e| {
            let set_id = e.get("variableSetID").and_then(ref_guid)?;
            Some((set_id, e.get("variableModeID").and_then(Val::as_guid)))
        })
        .collect()
}

fn alias_lists_compatible(ctx: &ReuseDepCtx<'_>, s_aliases: &[Guid], d_aliases: &[Guid]) -> bool {
    s_aliases.len() == d_aliases.len()
        && s_aliases.iter().zip(d_aliases).all(|(&sg, &dg)| {
            dep_guid_matches(Some(sg), Some(dg), ctx.src_payload_nodes, ctx.node_map)
        })
}

pub(super) fn val_has_style_or_var_dep_ref(val: &Val) -> bool {
    val_has_style_or_var_dep_ref_inner(val, true)
}

fn val_has_style_or_var_dep_ref_inner(val: &Val, check_tables: bool) -> bool {
    let Val::Obj(o) = val.view() else {
        return false;
    };
    if o.iter()
        .any(|(k, v)| is_style_ref_key(k) && ref_guid(v).is_some())
    {
        return true;
    }
    if o.get("variableSetID").and_then(ref_guid).is_some() {
        return true;
    }
    for field in PAINT_EFFECT_COLOR_VAR_FIELDS {
        if !extract_paint_effect_color_vars(val, field).is_empty() {
            return true;
        }
    }
    for map_field in ["variableConsumptionMap", "parameterConsumptionMap"] {
        if extract_var_consumption_aliases(val, map_field).is_none_or(|m| !m.is_empty()) {
            return true;
        }
    }
    if !extract_var_mode_sets(val).is_empty() {
        return true;
    }
    if extract_var_data_value_aliases(val).is_none_or(|m| !m.is_empty()) {
        return true;
    }
    if !check_tables {
        return false;
    }
    STYLE_OVERRIDE_TABLE_CONTAINERS.iter().any(|&container| {
        val.path(&[container, "styleOverrideTable"])
            .map(Val::items)
            .unwrap_or_default()
            .iter()
            .any(|entry| val_has_style_or_var_dep_ref_inner(entry, false))
    })
}

pub(super) fn reused_style_var_deps_compatible(
    ctx: &ReuseDepCtx<'_>,
    s_val: &Val,
    d_val: &Val,
) -> bool {
    reused_style_var_deps_compatible_inner(ctx, s_val, d_val, true)
}

fn reused_style_var_deps_compatible_inner(
    ctx: &ReuseDepCtx<'_>,
    s_val: &Val,
    d_val: &Val,
    check_tables: bool,
) -> bool {
    let (Val::Obj(s_obj), Val::Obj(d_obj)) = (s_val.view(), d_val.view()) else {
        return !val_has_style_or_var_dep_ref_inner(s_val, check_tables)
            && !val_has_style_or_var_dep_ref_inner(d_val, check_tables);
    };

    // 1. Direct style references (`styleIdFor*`, `inherit*StyleID*`).
    for (k, sv) in s_obj.iter() {
        if !is_style_ref_key(k) {
            continue;
        }
        let sg = ref_guid(sv);
        let dg = d_obj.get(k).and_then(ref_guid);
        if !dep_guid_matches(sg, dg, ctx.src_payload_nodes, ctx.node_map) {
            return false;
        }
    }
    for (k, dv) in d_obj.iter() {
        if is_style_ref_key(k)
            && ref_guid(dv).is_some()
            && s_obj.get(k).and_then(ref_guid).is_none()
        {
            return false;
        }
    }

    // 2. Paint/effect/gradient-stop `colorVar` aliases.
    for field in PAINT_EFFECT_COLOR_VAR_FIELDS {
        let s_cv = extract_paint_effect_color_vars(s_val, field);
        let d_cv = extract_paint_effect_color_vars(d_val, field);
        if s_cv.len() != d_cv.len() {
            return false;
        }
        for ((si, sstop, sa), (di, dstop, da)) in s_cv.iter().zip(&d_cv) {
            if si != di || sstop != dstop || !alias_lists_compatible(ctx, sa, da) {
                return false;
            }
        }
    }

    // 3. `variableConsumptionMap` and non-`PROP_REF` `parameterConsumptionMap` aliases.
    for map_field in ["variableConsumptionMap", "parameterConsumptionMap"] {
        let (Some(s_map), Some(d_map)) = (
            extract_var_consumption_aliases(s_val, map_field),
            extract_var_consumption_aliases(d_val, map_field),
        ) else {
            return false;
        };
        if s_map.len() != d_map.len() {
            return false;
        }
        for (field, sa) in &s_map {
            let Some(da) = d_map.get(field) else {
                return false;
            };
            if !alias_lists_compatible(ctx, sa, da) {
                return false;
            }
        }
    }

    // 4. `variableModeBySetMap` collection references.
    let s_modes = extract_var_mode_sets(s_val);
    let d_modes = extract_var_mode_sets(d_val);
    if s_modes.len() != d_modes.len() {
        return false;
    }
    if !s_modes.is_empty() {
        let mut used_d = vec![false; d_modes.len()];
        for &(s_set, s_mode) in &s_modes {
            let Some(expected_d_set) = map_dep_guid(s_set, ctx.src_payload_nodes, ctx.node_map)
            else {
                return false;
            };
            let Some(idx) = d_modes
                .iter()
                .enumerate()
                .position(|(i, &(d_set, d_mode))| {
                    !used_d[i] && d_set == expected_d_set && d_mode == s_mode
                })
            else {
                return false;
            };
            used_d[idx] = true;
        }
    }

    // 5. `VARIABLE` collection ownership (`variableSetID`) and `variableDataValues` aliases.
    if !dep_guid_matches(
        s_obj.get("variableSetID").and_then(ref_guid),
        d_obj.get("variableSetID").and_then(ref_guid),
        ctx.src_payload_nodes,
        ctx.node_map,
    ) {
        return false;
    }
    let (Some(s_vd), Some(d_vd)) = (
        extract_var_data_value_aliases(s_val),
        extract_var_data_value_aliases(d_val),
    ) else {
        return false;
    };
    if s_vd.len() != d_vd.len() {
        return false;
    }
    for (mode_id, sa) in &s_vd {
        let Some(da) = d_vd.get(mode_id) else {
            return false;
        };
        if !alias_lists_compatible(ctx, sa, da) {
            return false;
        }
    }

    // 6. Per-run text and per-region vector style/variable references in
    //    `textData.styleOverrideTable` and `vectorData.styleOverrideTable` (non-recursive,
    //    matching `crates/render/src/variables.rs`).
    if !check_tables {
        return true;
    }
    fn extract_style_table<'a>(val: &'a Val, container: &str) -> Option<HashMap<u32, &'a Val>> {
        let mut map = HashMap::new();
        for entry in val
            .path(&[container, "styleOverrideTable"])
            .map(Val::items)
            .unwrap_or_default()
        {
            if !val_has_style_or_var_dep_ref_inner(entry, false) {
                continue;
            }
            let sid = entry.get("styleID").and_then(Val::as_u32)?;
            if map.insert(sid, entry).is_some() {
                return None;
            }
        }
        Some(map)
    }
    for container in STYLE_OVERRIDE_TABLE_CONTAINERS {
        let (Some(s_tbl), Some(d_tbl)) = (
            extract_style_table(s_val, container),
            extract_style_table(d_val, container),
        ) else {
            return false;
        };
        if s_tbl.len() != d_tbl.len() {
            return false;
        }
        for (sid, s_entry) in s_tbl {
            let Some(&d_entry) = d_tbl.get(&sid) else {
                return false;
            };
            if !reused_style_var_deps_compatible_inner(ctx, s_entry, d_entry, false) {
                return false;
            }
        }
    }

    true
}
