//! UTF-16 code-unit `TextRuns` editing (`characters`, `characterStyleIDs`,
//! `styleOverrideTable` GC/compaction, `derivedTextData` invalidation, and `textAutoResize`
//! intrinsic box estimation).

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::edit::geometry::{matrix_2x3, sync_node_derived_caches};
use crate::edit::schema_check::{intern_node_enum, require_finite_f32};
use crate::edit::styles_vars::hex_paint;
use crate::edit::{Txn, fractional};
use crate::{Document, FigError, Guid, Obj, Val, intern};
use kiwi_schema::Schema;

/// Style patch applied to a UTF-16 character range in a `TEXT` layer.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TextStyleRunPatch {
    pub font_family: Option<String>,
    pub font_style: Option<String>,
    pub font_size: Option<f64>,
    pub fill_hex: Option<String>,
    pub text_decoration: Option<String>,
    pub text_case: Option<String>,
    pub letter_spacing_px: Option<f64>,
    pub line_height_px: Option<f64>,
    /// Variable-font axis values by 4-letter tag (`fontVariations`) for this range.
    pub font_variations: Option<BTreeMap<String, f64>>,
    /// OpenType feature switches by 4-letter tag for this range: `true` on, `false` off.
    pub opentype_features: Option<BTreeMap<String, bool>>,
    /// An HTTP(S) URL for the run. Empty clears the link.
    pub link_url: Option<String>,
    /// List style of paragraphs intersected by this range.
    pub list_type: Option<String>,
}

impl TextStyleRunPatch {
    /// Writes the set fields onto a `styleOverrideTable` entry. An invalid `fill_hex`,
    /// non-finite float, or unknown enum variant is an error and leaves `obj` untouched.
    pub fn apply_to_override_obj(&self, obj: &mut Obj) -> Result<(), FigError> {
        self.apply_to_override_obj_with_schema(None, obj)
    }

    pub(crate) fn apply_to_override_obj_with_schema(
        &self,
        schema: Option<&Schema>,
        obj: &mut Obj,
    ) -> Result<(), FigError> {
        let fill = self.fill_hex.as_deref().map(hex_paint).transpose()?;
        let font_fields = font_setting_fields(
            schema,
            obj,
            self.font_variations.as_ref(),
            self.opentype_features.as_ref(),
        )?;
        if let Some(sz) = self.font_size {
            require_finite_f32(sz, "style_text_range font_size")?;
        }
        if let Some(ls) = self.letter_spacing_px {
            require_finite_f32(ls, "style_text_range letter_spacing_px")?;
        }
        if let Some(lh) = self.line_height_px {
            require_finite_f32(lh, "style_text_range line_height_px")?;
        }
        let dec_val = match self.text_decoration.as_deref() {
            Some(dec) => Some(match schema {
                Some(s) => intern_node_enum(s, "textDecoration", dec, "style_text_range")?,
                None => match dec {
                    "NONE" | "UNDERLINE" | "STRIKETHROUGH" => Val::Enum(intern(dec)),
                    other => {
                        return Err(FigError::malformed(format!(
                            "unsupported textDecoration {other:?}"
                        )));
                    }
                },
            }),
            None => None,
        };
        let case_val = match self.text_case.as_deref() {
            Some(tc) => Some(match schema {
                Some(s) => intern_node_enum(s, "textCase", tc, "style_text_range")?,
                None => match tc {
                    "ORIGINAL" | "UPPER" | "LOWER" | "TITLE" | "SMALL_CAPS"
                    | "SMALL_CAPS_FORCED" => Val::Enum(intern(tc)),
                    other => {
                        return Err(FigError::malformed(format!(
                            "unsupported textCase {other:?}"
                        )));
                    }
                },
            }),
            None => None,
        };
        if let Some(url) = self.link_url.as_deref().map(str::trim) {
            if url.is_empty() {
                obj.remove("hyperlink");
            } else {
                if !url::Url::parse(url)
                    .is_ok_and(|v| matches!(v.scheme(), "http" | "https") && v.host().is_some())
                {
                    return Err(FigError::malformed("Expected an HTTP or HTTPS link"));
                }
                obj.insert(
                    "hyperlink",
                    Val::Obj(Obj::from([("url", Val::Str(url.into()))])),
                );
            }
        }
        if self.font_family.is_some() || self.font_style.is_some() {
            let fam = self
                .font_family
                .clone()
                .or_else(|| {
                    obj.get("fontName")
                        .and_then(|f| f.text("family"))
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| "Inter".into());
            let sty = self
                .font_style
                .clone()
                .or_else(|| {
                    obj.get("fontName")
                        .and_then(|f| f.text("style"))
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| "Regular".into());
            obj.insert(
                "fontName",
                Val::Obj(Obj::from([
                    ("family", Val::Str(fam)),
                    ("style", Val::Str(sty)),
                    ("postscript", Val::Str(String::new())),
                ])),
            );
        }
        if let Some(sz) = self.font_size {
            obj.insert("fontSize", Val::Float(sz.max(1.0)));
        }
        if let Some(paint) = fill {
            obj.insert("fillPaints", Val::Arr(vec![paint]));
        }
        if let Some(dec) = dec_val {
            obj.insert("textDecoration", dec);
        }
        if let Some(tc) = case_val {
            obj.insert("textCase", tc);
        }
        if let Some(ls) = self.letter_spacing_px {
            obj.insert(
                "letterSpacing",
                Val::Obj(Obj::from([
                    ("value", Val::Float(ls)),
                    ("units", Val::Enum(intern("PIXELS"))),
                ])),
            );
        }
        if let Some(lh) = self.line_height_px {
            obj.insert(
                "lineHeight",
                Val::Obj(Obj::from([
                    ("value", Val::Float(lh.max(1.0))),
                    ("units", Val::Enum(intern("PIXELS"))),
                ])),
            );
        }
        for (k, v) in font_fields {
            obj.insert(k, v);
        }
        Ok(())
    }
}

/// How Figma stores an OpenType feature in a `fontVariant*` field instead of in
/// `toggledOnOTFeatures`/`toggledOffOTFeatures` (`tnum` is `fontVariantNumericSpacing`).
enum FeatureField {
    /// A boolean field: `true` turns the feature on.
    Flag(&'static str),
    /// An enum field with one variant for "on" and one for "off".
    Variant {
        field: &'static str,
        on: &'static str,
        off: &'static str,
    },
}

fn feature_field(tag: &str) -> Option<FeatureField> {
    Some(match tag {
        "liga" => FeatureField::Flag("fontVariantCommonLigatures"),
        "calt" => FeatureField::Flag("fontVariantContextualLigatures"),
        "zero" => FeatureField::Flag("fontVariantSlashedZero"),
        "tnum" => FeatureField::Variant {
            field: "fontVariantNumericSpacing",
            on: "TABULAR",
            off: "NORMAL",
        },
        "frac" => FeatureField::Variant {
            field: "fontVariantNumericFraction",
            on: "DIAGONAL",
            off: "NORMAL",
        },
        "smcp" => FeatureField::Variant {
            field: "fontVariantCaps",
            on: "SMALL",
            off: "NORMAL",
        },
        _ => return None,
    })
}

/// A 4-letter tag made of ASCII letters or digits (`wght`, `liga`, `SS01`).
fn check_font_tag(tag: &str) -> Result<(), FigError> {
    if tag.len() == 4 && tag.bytes().all(|b| b.is_ascii_alphanumeric()) {
        Ok(())
    } else {
        Err(FigError::malformed(format!(
            "font tag {tag:?} is not 4 ASCII letters or digits"
        )))
    }
}

/// The tag as Figma stores `fontVariations[].axisTag` (a `uint`): its four bytes, big-endian.
fn pack_tag(tag: &str) -> u32 {
    tag.bytes().fold(0, |acc, b| (acc << 8) | u32::from(b))
}

fn axis_tag(entry: &Val) -> Option<u32> {
    entry.get("axisTag").and_then(Val::as_u32)
}

/// The `fontVariations` and OpenType toggle fields that `axes` and `features` set on `current`
/// (a node, or a `styleOverrideTable` entry). Tags not listed keep their values. Nothing is
/// written when an error is returned. Feature tags other than the `fontVariant` ones need the
/// file's `schema`, which checks the name against Figma's `OpenTypeFeature` enum.
pub(crate) fn font_setting_fields(
    schema: Option<&Schema>,
    current: &Obj,
    axes: Option<&BTreeMap<String, f64>>,
    features: Option<&BTreeMap<String, bool>>,
) -> Result<Vec<(&'static str, Val)>, FigError> {
    let mut out = Vec::new();
    if let Some(axes) = axes {
        let mut list = current
            .get("fontVariations")
            .map(Val::items)
            .unwrap_or_default()
            .to_vec();
        for (tag, value) in axes {
            check_font_tag(tag)?;
            let value = require_finite_f32(*value, "font variation value")?;
            let packed = pack_tag(tag);
            match list.iter().position(|e| axis_tag(e) == Some(packed)) {
                Some(i) => {
                    if let Val::Obj(entry) = &mut list[i] {
                        entry.insert("value", Val::Float(value));
                    }
                }
                None => list.push(Val::Obj(Obj::from([
                    ("axisTag", Val::Int(i64::from(packed))),
                    ("value", Val::Float(value)),
                ]))),
            }
        }
        out.push(("fontVariations", Val::Arr(list)));
    }
    if let Some(features) = features {
        let mut on_list = current
            .get("toggledOnOTFeatures")
            .map(Val::items)
            .unwrap_or_default()
            .to_vec();
        let mut off_list = current
            .get("toggledOffOTFeatures")
            .map(Val::items)
            .unwrap_or_default()
            .to_vec();
        let mut toggled = false;
        for (tag, enabled) in features {
            check_font_tag(tag)?;
            if let Some(field) = feature_field(tag) {
                match field {
                    FeatureField::Flag(name) => out.push((name, Val::Bool(*enabled))),
                    FeatureField::Variant { field, on, off } => {
                        let variant = if *enabled { on } else { off };
                        out.push((field, Val::Enum(intern(variant))));
                    }
                }
                continue;
            }
            let schema = schema.ok_or_else(|| {
                FigError::malformed(format!("OpenType feature {tag:?} needs the file's schema"))
            })?;
            let name = intern_node_enum(
                schema,
                "toggledOnOTFeatures",
                &tag.to_ascii_uppercase(),
                "set_typography opentype_features",
            )?;
            on_list.retain(|v| v != &name);
            off_list.retain(|v| v != &name);
            if *enabled {
                on_list.push(name);
            } else {
                off_list.push(name);
            }
            toggled = true;
        }
        if toggled {
            out.push(("toggledOnOTFeatures", Val::Arr(on_list)));
            out.push(("toggledOffOTFeatures", Val::Arr(off_list)));
        }
    }
    Ok(out)
}

/// Removes the axis and OpenType settings of `tags` from a `styleOverrideTable` entry, so a
/// whole-node setting applies to every run (other tags on the entry are kept).
pub(crate) fn clear_font_settings(obj: &mut Obj, tags: &[&str]) {
    for key in [
        "fontVariations",
        "toggledOnOTFeatures",
        "toggledOffOTFeatures",
    ] {
        if let Some(Val::Arr(list)) = obj.get_mut(key) {
            list.retain(|v| {
                !tags.iter().any(|t| {
                    axis_tag(v) == Some(pack_tag(t))
                        || v.as_str() == Some(t.to_ascii_uppercase().as_str())
                })
            });
        }
    }
    for tag in tags {
        match feature_field(tag) {
            Some(FeatureField::Flag(field) | FeatureField::Variant { field, .. }) => {
                obj.remove(field);
            }
            None => {}
        }
    }
}

/// Whether a node (or a run) turns OpenType feature `tag` on (`Some(true)`) or off
/// (`Some(false)`). `None` when it sets nothing, so the font's default applies.
pub fn opentype_feature_state(data: &Val, tag: &str) -> Option<bool> {
    match feature_field(tag) {
        Some(FeatureField::Flag(field)) => data.get(field).and_then(Val::as_bool),
        Some(FeatureField::Variant { field, on, off }) => {
            let current = data.get(field).and_then(Val::as_str)?;
            (current == on)
                .then_some(true)
                .or((current == off).then_some(false))
        }
        None => {
            let name = tag.to_ascii_uppercase();
            let listed = |key: &str| {
                data.get(key)
                    .is_some_and(|list| list.items().iter().any(|v| v.as_str() == Some(&name)))
            };
            if listed("toggledOnOTFeatures") {
                Some(true)
            } else if listed("toggledOffOTFeatures") {
                Some(false)
            } else {
                None
            }
        }
    }
}

/// The value a node (or a run) sets for variable-font axis `tag`, if it sets one.
pub fn font_axis_value(data: &Val, tag: &str) -> Option<f64> {
    let packed = pack_tag(tag);
    data.get("fontVariations")?
        .items()
        .iter()
        .find(|axis| axis_tag(axis) == Some(packed))?
        .num("value")
        .map(f64::from)
}

/// Creates a brand-new `TEXT` node under `parent`.
#[expect(clippy::too_many_arguments)]
pub fn create_text_node(
    doc: &Document,
    txn: &mut Txn,
    new_id: Guid,
    parent: Guid,
    x: f64,
    y: f64,
    characters: &str,
    font_family: &str,
    font_style: &str,
    font_size: f64,
    fill_hex: &str,
) -> Result<Guid, FigError> {
    if doc.node(parent).is_none() {
        return Err(FigError::malformed(format!(
            "parent {parent} does not exist"
        )));
    }
    require_finite_f32(x, "create_text x")?;
    require_finite_f32(y, "create_text y")?;
    require_finite_f32(font_size, "create_text font_size")?;
    let last_pos = doc
        .children(parent)
        .last()
        .and_then(|id| doc.node(*id))
        .map(|n| n.position.as_str());
    let pos = fractional::between(last_pos, None);

    let mut obj = Obj::new();
    obj.insert("guid", new_id.to_val());
    obj.insert("phase", Val::Enum(intern("CREATED")));
    obj.insert("type", Val::Enum(intern("TEXT")));
    obj.insert(
        "name",
        Val::Str(
            characters
                .lines()
                .next()
                .unwrap_or("Text")
                .chars()
                .take(40)
                .collect(),
        ),
    );
    obj.insert("visible", Val::Bool(true));
    obj.insert("opacity", Val::Float(1.0));
    obj.insert("autoRename", Val::Bool(true));
    obj.insert("transform", matrix_2x3(x, y, 0.0));
    obj.insert(
        "parentIndex",
        Val::Obj(Obj::from([
            ("guid", parent.to_val()),
            ("position", Val::Str(pos)),
        ])),
    );
    obj.insert("horizontalConstraint", Val::Enum(intern("MIN")));
    obj.insert("verticalConstraint", Val::Enum(intern("MIN")));
    obj.insert("strokeWeight", Val::Float(1.0));
    obj.insert("strokeAlign", Val::Enum(intern("OUTSIDE")));
    obj.insert("strokeJoin", Val::Enum(intern("MITER")));
    obj.insert(
        "fontName",
        Val::Obj(Obj::from([
            ("family", Val::Str(font_family.into())),
            ("style", Val::Str(font_style.into())),
            ("postscript", Val::Str(String::new())),
        ])),
    );
    obj.insert("fontSize", Val::Float(font_size.max(1.0)));
    obj.insert("textAutoResize", Val::Enum(intern("WIDTH_AND_HEIGHT")));
    obj.insert("textAlignHorizontal", Val::Enum(intern("LEFT")));
    obj.insert("textAlignVertical", Val::Enum(intern("TOP")));
    obj.insert(
        "lineHeight",
        Val::Obj(Obj::from([
            ("value", Val::Float(120.0)),
            ("units", Val::Enum(intern("PERCENT"))),
        ])),
    );
    obj.insert(
        "letterSpacing",
        Val::Obj(Obj::from([
            ("value", Val::Float(0.0)),
            ("units", Val::Enum(intern("PERCENT"))),
        ])),
    );
    let paint = crate::edit::styles_vars::hex_paint(fill_hex)?;
    obj.insert("fillPaints", Val::Arr(vec![paint]));
    obj.insert(
        "textData",
        Val::Obj(Obj::from([("characters", Val::Str(characters.into()))])),
    );

    let mut data = Val::Obj(obj);
    if let Some(size) = auto_resize_box(&data, data.get("textData")) {
        data.set("size", size);
    }
    txn.create_node(new_id, data);
    Ok(new_id)
}

/// Sets `characters` in a `textData` object, keeping its other fields and the style runs
/// outside the changed span (only the span between the common prefix and suffix of the old
/// and new text is replaced, as [`splice_text_utf16`] does) and dropping the glyph caches
/// that indexed the old text.
pub(crate) fn replace_characters(td: &mut Obj, new_text: &str) -> Result<(), FigError> {
    let old = td.get("characters").and_then(Val::as_str).unwrap_or("");
    let (start, delete_len, insert) = changed_span(old, new_text);
    let spliced = splice_text_utf16(&Val::Obj(td.clone()), start, delete_len, insert)?;
    if let Val::Obj(next) = spliced {
        *td = next;
    }
    Ok(())
}

/// `(utf16_start, utf16_delete_len, insert)` turning `old` into `new`: everything between the
/// longest common prefix and the longest common suffix (cut on `char` boundaries).
fn changed_span<'n>(old: &str, new: &'n str) -> (usize, usize, &'n str) {
    let prefix = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum::<usize>();
    let suffix = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum::<usize>();
    let utf16 = |s: &str| s.encode_utf16().count();
    (
        utf16(&old[..prefix]),
        utf16(&old[prefix..old.len() - suffix]),
        &new[prefix..new.len() - suffix],
    )
}

/// Ensures `node_id` exists in `doc` and has kind `TEXT`.
pub(crate) fn ensure_text_node(doc: &Document, node_id: Guid) -> Result<&crate::Node, FigError> {
    let Some(node) = doc.node(node_id) else {
        return Err(FigError::malformed(format!("missing TEXT node {node_id}")));
    };
    if node.kind != "TEXT" {
        return Err(FigError::malformed(format!(
            "node {node_id} is {}, expected TEXT",
            node.kind
        )));
    }
    Ok(node)
}

/// Replaces the full text of `node_id`, dropping stale `derivedTextData` and resizing the box
/// according to `textAutoResize`.
pub fn set_text_plain(
    doc: &Document,
    txn: &mut Txn,
    node_id: Guid,
    new_text: &str,
) -> Result<(), FigError> {
    let node = ensure_text_node(doc, node_id)?;
    let mut set = Obj::new();
    let mut td = node
        .data
        .get("textData")
        .cloned()
        .unwrap_or_else(|| Val::Obj(Obj::new()))
        .into_owned();
    if let Val::Obj(ref mut tdo) = td {
        replace_characters(tdo, new_text)?;
    }
    if let Some(size) = auto_resize_box(&node.data, Some(&td)) {
        set.insert("size", size);
    }
    set.insert("textData", td);
    if node.data.flag("autoRename") == Some(true) {
        let auto_name: String = new_text
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(48)
            .collect();
        if !auto_name.is_empty() {
            set.insert("name", Val::Str(auto_name));
        }
    }
    let mut unset = Vec::new();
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

fn is_utf16_boundary(code_units: &[u16], idx: usize) -> bool {
    idx == 0 || idx == code_units.len() || !(0xDC00..=0xDFFF).contains(&code_units[idx])
}

/// Splices `[utf16_start .. utf16_start + utf16_delete_len]` in `textData` and inserts `insert`,
/// shifting `characterStyleIDs` and compacting unused entries in `styleOverrideTable`.
pub fn splice_text_utf16(
    text_data: &Val,
    utf16_start: usize,
    utf16_delete_len: usize,
    insert: &str,
) -> Result<Val, FigError> {
    let chars_str = text_data.text("characters").unwrap_or("");
    let mut code_units: Vec<u16> = chars_str.encode_utf16().collect();
    if utf16_start > code_units.len()
        || utf16_start.saturating_add(utf16_delete_len) > code_units.len()
    {
        return Err(FigError::malformed("UTF-16 splice range out of bounds"));
    }
    let end = utf16_start + utf16_delete_len;
    if !is_utf16_boundary(&code_units, utf16_start) || !is_utf16_boundary(&code_units, end) {
        return Err(FigError::malformed("splice split a UTF-16 surrogate pair"));
    }

    let mut style_ids = expanded_style_ids(text_data, code_units.len());
    let inherited_style = if utf16_start > 0 {
        style_ids[utf16_start - 1]
    } else {
        style_ids.first().copied().unwrap_or(0)
    };

    let ins_units: Vec<u16> = insert.encode_utf16().collect();
    code_units.splice(utf16_start..end, ins_units.iter().copied());
    if utf16_delete_len > 0 && ins_units.len() == utf16_delete_len {
        // Equal-length UTF-16 replacements keep each slot's style ID by position while
        // keeping every 2-unit surrogate pair on its leading unit's style ID.
        let mut pos = utf16_start;
        for ch in insert.chars() {
            let len = ch.len_utf16();
            if len == 2 {
                style_ids[pos + 1] = style_ids[pos];
            }
            pos += len;
        }
    } else {
        style_ids.splice(
            utf16_start..end,
            std::iter::repeat_n(inherited_style, ins_units.len()),
        );
    }

    let new_str = String::from_utf16(&code_units)
        .map_err(|_| FigError::malformed("splice split a UTF-16 surrogate pair"))?;
    let table: Vec<Val> = text_data
        .get("styleOverrideTable")
        .map(|v| v.items().to_vec())
        .unwrap_or_default();

    let mut packed = pack_text_data(text_data, &new_str, style_ids, table);
    if let Some(Val::Arr(lines)) = packed.get_mut("lines") {
        let breaks = |units: &[u16]| units.iter().filter(|&&u| u == 10).count();
        let old: Vec<_> = chars_str.encode_utf16().collect();
        let index = breaks(&old[..utf16_start]);
        let removed = breaks(&old[utf16_start..end]);
        let added = breaks(&ins_units);
        if removed != added && index < lines.len() {
            let inherited = lines[index].clone();
            let until = (index + 1 + removed).min(lines.len());
            lines.splice(index + 1..until, std::iter::repeat_n(inherited, added));
        }
    }
    Ok(packed)
}

/// Applies `patch` onto UTF-16 range `[utf16_start .. utf16_end]` of `text_data` and compacts
/// `styleOverrideTable`.
pub fn apply_text_range_style(
    text_data: &Val,
    utf16_start: usize,
    utf16_end: usize,
    patch: &TextStyleRunPatch,
) -> Result<Val, FigError> {
    apply_text_range_style_with_schema(None, text_data, utf16_start, utf16_end, patch, None)
}

pub(crate) fn apply_text_range_style_with_schema(
    schema: Option<&Schema>,
    text_data: &Val,
    utf16_start: usize,
    utf16_end: usize,
    patch: &TextStyleRunPatch,
    inherited_link: Option<&Val>,
) -> Result<Val, FigError> {
    let mut probe = Obj::new();
    patch.apply_to_override_obj_with_schema(schema, &mut probe)?;
    let chars_str = text_data.text("characters").unwrap_or("");
    let code_units: Vec<u16> = chars_str.encode_utf16().collect();
    if utf16_start > utf16_end || utf16_end > code_units.len() {
        return Err(FigError::malformed("UTF-16 style range out of bounds"));
    }
    if !is_utf16_boundary(&code_units, utf16_start) || !is_utf16_boundary(&code_units, utf16_end) {
        return Err(FigError::malformed(
            "style range split a UTF-16 surrogate pair",
        ));
    }
    if utf16_start == utf16_end {
        return Ok(text_data.clone().into_owned());
    }

    let mut updated = text_data.clone().into_owned();
    if let Some(kind) = patch.list_type.as_deref() {
        if !matches!(kind, "PLAIN" | "ORDERED_LIST" | "UNORDERED_LIST") {
            return Err(FigError::malformed("unsupported list style"));
        }
        let mut lines = updated
            .get("lines")
            .map_or_else(Vec::new, |v| v.items().to_vec());
        let count = code_units.iter().filter(|&&u| u == 10).count() + 1;
        lines.resize_with(lines.len().max(count), || {
            Val::Obj(Obj::from([("lineType", Val::Enum(intern("PLAIN")))]))
        });
        let start_line = code_units[..utf16_start]
            .iter()
            .filter(|&&u| u == 10)
            .count();
        let end_line = start_line
            + code_units[utf16_start..utf16_end - 1]
                .iter()
                .filter(|&&u| u == 10)
                .count();
        for line in &mut lines[start_line..=end_line] {
            line.set("lineType", Val::Enum(intern(kind)));
        }
        updated.set("lines", Val::Arr(lines));
        if probe.is_empty() && patch.link_url.is_none() {
            return Ok(updated);
        }
    }
    let text_data = &updated;
    let mut style_ids = expanded_style_ids(text_data, code_units.len());
    let mut table: Vec<Val> = text_data
        .get("styleOverrideTable")
        .map(|v| v.items().to_vec())
        .unwrap_or_default();

    let mut next_id = table
        .iter()
        .filter_map(|e| e.get("styleID").and_then(Val::as_u32))
        .max()
        .unwrap_or(0);
    let overflow = || FigError::malformed("text style IDs exhausted (styleID at u32::MAX)");

    // Removing a run link would expose the node link. Move that default to the other runs.
    if let Some(link) = inherited_link {
        for entry in &mut table {
            if entry.get("hyperlink").is_none() {
                entry.set("hyperlink", link.clone());
            }
        }
        let (before, tail) = style_ids.split_at_mut(utf16_start);
        let after = &mut tail[utf16_end - utf16_start..];
        if before.contains(&0) || after.contains(&0) {
            next_id = next_id.checked_add(1).ok_or_else(overflow)?;
            table.push(Val::Obj(Obj::from([
                ("styleID", Val::Int(i64::from(next_id))),
                ("hyperlink", link.clone()),
            ])));
            for slot in before.iter_mut().chain(after).filter(|slot| **slot == 0) {
                *slot = next_id;
            }
        }
    }

    // Cache derived style ID per base style ID within the range so contiguous runs share one entry.
    let mut derived_for_base: HashMap<u32, u32> = HashMap::new();
    for slot in &mut style_ids[utf16_start..utf16_end] {
        let base_id = *slot;
        if let Some(&mapped) = derived_for_base.get(&base_id) {
            *slot = mapped;
            continue;
        }
        let mapped = {
            let mut obj = table
                .iter()
                .find(|e| e.get("styleID").and_then(Val::as_u32) == Some(base_id))
                .and_then(|e| match e.clone().into_owned() {
                    Val::Obj(o) => Some(o),
                    _ => None,
                })
                .unwrap_or_default();
            // 0 is the unstyled sentinel, so a wrap would silently drop the style.
            next_id = next_id.checked_add(1).ok_or_else(overflow)?;
            obj.insert("styleID", Val::Int(i64::from(next_id)));
            patch.apply_to_override_obj_with_schema(schema, &mut obj)?;
            table.push(Val::Obj(obj));
            next_id
        };
        derived_for_base.insert(base_id, mapped);
        *slot = mapped;
    }

    Ok(pack_text_data(text_data, chars_str, style_ids, table))
}

/// Applies `new_text_data` onto `node_id` in `txn`, clearing stale glyph caches and resizing.
pub fn commit_text_data(
    doc: &Document,
    txn: &mut Txn,
    node_id: Guid,
    new_text_data: Val,
) -> Result<(), FigError> {
    let node = ensure_text_node(doc, node_id)?;
    let mut set = Obj::new();
    if let Some(size) = auto_resize_box(&node.data, Some(&new_text_data)) {
        set.insert("size", size);
    }
    set.insert("textData", new_text_data);
    let mut unset = Vec::new();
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

fn expanded_style_ids(text_data: &Val, len: usize) -> Vec<u32> {
    let mut ids: Vec<u32> = text_data
        .get("characterStyleIDs")
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .map(|v| v.as_u32().unwrap_or(0))
        .collect();
    ids.resize(len, 0);
    ids
}

fn pack_text_data(
    base_text_data: &Val,
    characters: &str,
    style_ids: Vec<u32>,
    raw_table: Vec<Val>,
) -> Val {
    let mut out = match base_text_data.clone().into_owned() {
        Val::Obj(mut o) => {
            // Drop stale derived glyph/line caches while keeping every other `textData` field!
            o.remove("characterStyleIDs");
            o.remove("styleOverrideTable");
            o.remove("glyphs");
            o.remove("baselines");
            o.remove("derivedLines");
            o.remove("layoutSize");
            o.remove("logicalIndexToCharacterOffsetMap");
            o.remove("fontMetaData");
            o
        }
        _ => Obj::new(),
    };
    out.insert("characters", Val::Str(characters.into()));

    if style_ids.iter().all(|&id| id == 0) {
        return Val::Obj(out);
    }

    // Deduplicate and compact used non-zero style entries to 1..=k!
    let mut old_by_id: HashMap<u32, Obj> = HashMap::new();
    for entry in raw_table {
        if let Val::Obj(mut o) = entry.into_owned()
            && let Some(sid) = o.get("styleID").and_then(Val::as_u32)
            && sid != 0
        {
            o.remove("styleID");
            old_by_id.insert(sid, o);
        }
    }

    let mut canonical: Vec<Obj> = Vec::new();
    let mut remap: HashMap<u32, u32> = HashMap::new();
    let mut new_ids = Vec::with_capacity(style_ids.len());
    for old_sid in style_ids {
        if old_sid == 0 {
            new_ids.push(0);
            continue;
        }
        let Some(body) = old_by_id.get(&old_sid) else {
            new_ids.push(0);
            continue;
        };
        let mapped = *remap.entry(old_sid).or_insert_with(|| {
            if let Some(pos) = canonical.iter().position(|c| c == body) {
                (pos + 1) as u32
            } else {
                canonical.push(body.clone());
                canonical.len() as u32
            }
        });
        new_ids.push(mapped);
    }

    // Trim trailing zeros like Figma does to save space.
    while new_ids.last() == Some(&0) {
        new_ids.pop();
    }

    if !new_ids.is_empty() && !canonical.is_empty() {
        out.insert(
            "characterStyleIDs",
            Val::Arr(
                new_ids
                    .into_iter()
                    .map(|i| Val::Int(i64::from(i)))
                    .collect(),
            ),
        );
        let table_vals: Vec<Val> = canonical
            .into_iter()
            .enumerate()
            .map(|(idx, mut o)| {
                o.insert("styleID", Val::Int((idx + 1) as i64));
                Val::Obj(o)
            })
            .collect();
        out.insert("styleOverrideTable", Val::Arr(table_vals));
    }
    Val::Obj(out)
}

pub(crate) fn auto_resize_box(node_data: &Val, text_data: Option<&Val>) -> Option<Val> {
    let mode = node_data.text("textAutoResize")?;
    if !matches!(mode, "WIDTH_AND_HEIGHT" | "HEIGHT") {
        return None;
    }
    let font_size = f64::from(node_data.num("fontSize").unwrap_or(12.0)).max(1.0);
    let cur_w = node_data
        .path(&["size", "x"])
        .and_then(Val::as_f32)
        .map(f64::from);
    let line_height_px = match (
        node_data
            .path(&["lineHeight", "units"])
            .and_then(Val::as_str),
        node_data
            .path(&["lineHeight", "value"])
            .and_then(Val::as_f32),
    ) {
        (Some("PIXELS"), Some(v)) if v > 0.0 => Some(f64::from(v)),
        (Some("PERCENT"), Some(v)) if v > 0.0 => Some(f64::from(v) / 100.0 * font_size),
        _ => None,
    };
    let width =
        (mode == "HEIGHT").then(|| cur_w.filter(|w| w.is_finite()).unwrap_or(200.0).max(0.0));
    let (nw, nh) = estimate_text_box(font_size, line_height_px, width, node_data, text_data);
    Some(Val::Obj(Obj::from([
        ("x", Val::Float(nw)),
        ("y", Val::Float(nh)),
    ])))
}

/// Index nonzero character styles, using the first record for duplicate IDs.
pub fn style_override_map(table: &[Val]) -> HashMap<u32, &Val> {
    let mut map = HashMap::with_capacity(table.len());
    for entry in table {
        if let Some(sid) = entry.get("styleID").and_then(Val::as_u32)
            && sid != 0
        {
            map.entry(sid).or_insert(entry);
        }
    }
    map
}

/// Resolve pixel or percentage tracking in the given text style.
pub fn letter_spacing(style: &Val, font_size: f64) -> Option<f64> {
    let spacing = style.get("letterSpacing")?;
    let value = f64::from(spacing.num("value")?);
    Some(if spacing.text("units") == Some("PERCENT") {
        value / 100.0 * font_size
    } else {
        value
    })
}

/// List markers and estimated left margins, shared by auto-sizing and fallback rendering.
///
/// Ordered lines count per level (`indentationLevel` 1 is the top level): a deeper level
/// restarts after a shallower line. Figma repeats the decimal, alphabetic and Roman styles.
/// A list's offset is repeated on its lines, so apply it once at the start of each run.
pub fn list_markers(
    text_data: Option<&Val>,
    font_size: f64,
) -> impl Iterator<Item = (String, f64)> {
    let mut counts: Vec<u64> = Vec::new();
    text_data
        .and_then(|td| td.get("lines"))
        .map_or(&[][..], Val::items)
        .iter()
        .map(move |line| {
            let kind = line.text("lineType");
            let level = line
                .num("indentationLevel")
                .unwrap_or_default()
                .clamp(0., 100.);
            let marker = if kind == Some("ORDERED_LIST") {
                let depth = (level as usize).max(1) - 1;
                counts.resize(depth + 1, 0);
                if counts[depth] == 0 || line.flag("isFirstLineOfList") == Some(true) {
                    counts[depth] = u64::from(
                        line.get("listStartOffset")
                            .and_then(Val::as_u32)
                            .unwrap_or(0),
                    );
                }
                counts[depth] += 1;
                ordered_marker(counts[depth], depth)
            } else {
                counts.clear();
                if kind == Some("UNORDERED_LIST") {
                    "•".into()
                } else {
                    String::new()
                }
            };
            // Markers sit inside the indent. A newly styled list may omit its level.
            let indent = if marker.is_empty() {
                level
            } else {
                level.max(1.)
            };
            (marker, font_size * f64::from(indent) * 1.5)
        })
}

/// `n` (from 1) as the marker of list level `depth` (from 0): 1., a., i., then the cycle again.
fn ordered_marker(n: u64, depth: usize) -> String {
    match depth % 3 {
        1 => {
            let mut letters = Vec::new();
            let mut rest = n;
            while rest > 0 {
                rest -= 1;
                letters.push(b'a' + (rest % 26) as u8);
                rest /= 26;
            }
            letters.reverse();
            format!("{}.", String::from_utf8_lossy(&letters))
        }
        2 if n < 4000 => {
            let mut rest = n;
            let mut out = String::new();
            for (value, symbol) in [
                (1000, "m"),
                (900, "cm"),
                (500, "d"),
                (400, "cd"),
                (100, "c"),
                (90, "xc"),
                (50, "l"),
                (40, "xl"),
                (10, "x"),
                (9, "ix"),
                (5, "v"),
                (4, "iv"),
                (1, "i"),
            ] {
                while rest >= value {
                    out.push_str(symbol);
                    rest -= value;
                }
            }
            format!("{out}.")
        }
        _ => format!("{n}."),
    }
}

fn estimate_text_box(
    font_size: f64,
    line_height_px: Option<f64>,
    fixed_width: Option<f64>,
    data: &Val,
    text_data: Option<&Val>,
) -> (f64, f64) {
    let text = text_data.and_then(|td| td.text("characters")).unwrap_or("");
    let lh = line_height_px.unwrap_or(font_size * 1.25);
    let indent = f64::from(data.num("paragraphIndent").unwrap_or_default()).max(0.);
    let spacing = f64::from(data.num("paragraphSpacing").unwrap_or_default()).max(0.);
    let tracking = letter_spacing(data, font_size).unwrap_or_default();
    let ids = text_data
        .and_then(|td| td.get("characterStyleIDs"))
        .map_or(&[][..], Val::items);
    let styles = style_override_map(
        text_data
            .and_then(|td| td.get("styleOverrideTable"))
            .map_or(&[][..], Val::items),
    );
    let mut utf16 = 0;
    let mut list = list_markers(text_data, font_size);
    let mut max_w = 0.0_f64;
    let mut height = 0.0;
    for (index, para) in text.split('\n').enumerate() {
        let (_, margin) = list.next().unwrap_or_default();
        let mut x = margin + indent;
        height += lh;
        if index > 0 {
            height += spacing;
        }
        let mut gap = None;
        for ch in para.chars() {
            let style = ids
                .get(utf16)
                .and_then(Val::as_u32)
                .and_then(|id| styles.get(&id));
            utf16 += ch.len_utf16();
            if ch == '\u{2028}' {
                max_w = max_w.max(x);
                height += lh;
                x = margin;
                gap = None;
                continue;
            }
            let size = style
                .and_then(|s| s.num("fontSize"))
                .map_or(font_size, |v| f64::from(v).max(1.));
            let adv = size
                * if ch > '\u{2E7F}' {
                    1.0
                } else if ch.is_whitespace() {
                    0.32
                } else {
                    0.65
                };
            if let Some(previous) = gap {
                if fixed_width.is_some_and(|w| x + previous + adv > w.max(font_size)) {
                    height += lh;
                    x = margin;
                } else {
                    x += previous;
                }
            }
            x += adv;
            gap = Some(
                style
                    .and_then(|s| letter_spacing(s, size))
                    .unwrap_or(tracking),
            );
        }
        utf16 += 1; // Paragraph separator.
        max_w = max_w.max(x);
    }
    (
        fixed_width.unwrap_or_else(|| max_w.ceil().max(1.0)),
        height.ceil().max(lh),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_splice_and_style_override_compaction_handle_emoji_and_cjk() {
        // "A🦀中B": 'A' (1 u16), '🦀' (2 u16 surrogates), '中' (1 u16), 'B' (1 u16) -> total 5 u16!
        let base = Val::Obj(Obj::from([("characters", Val::Str("A🦀中B".into()))]));
        let styled = apply_text_range_style(
            &base,
            1,
            4,
            &TextStyleRunPatch {
                font_style: Some("Bold".into()),
                font_size: Some(24.0),
                ..Default::default()
            },
        )
        .expect("apply range style");

        assert_eq!(styled.get("styleOverrideTable").unwrap().items().len(), 1);
        let spliced = splice_text_utf16(&styled, 1, 2, "X").expect("replace emoji with X");
        assert_eq!(spliced.text("characters"), Some("AX中B"));
        // Style 1 is still used by 'X' and '中' -> table still has 1 entry.
        assert_eq!(spliced.get("styleOverrideTable").unwrap().items().len(), 1);

        // Delete the entire styled range ("X中") -> styleOverrideTable compacts to empty!
        let cleaned = splice_text_utf16(&spliced, 1, 2, "").expect("delete styled range");
        assert_eq!(cleaned.text("characters"), Some("AB"));
        assert!(cleaned.get("styleOverrideTable").is_none());
    }

    #[test]
    fn a_style_id_at_the_top_of_u32_is_an_error_not_a_wrap() {
        let td = Val::Obj(Obj::from([
            ("characters", Val::Str("ab".into())),
            (
                "characterStyleIDs",
                Val::Arr(vec![Val::Int(i64::from(u32::MAX)), Val::Int(0)]),
            ),
            (
                "styleOverrideTable",
                Val::Arr(vec![Val::Obj(Obj::from([(
                    "styleID",
                    Val::Int(i64::from(u32::MAX)),
                )]))]),
            ),
        ]));
        let patch = TextStyleRunPatch {
            font_size: Some(20.0),
            ..Default::default()
        };
        assert!(apply_text_range_style(&td, 0, 2, &patch).is_err());
    }
}
