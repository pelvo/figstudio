//! Text: stored glyph outlines and decoration rectangles first, installed fonts as a fallback.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use figstudio_fig::{Val, tokens::Tokens};
use vello_cpu::kurbo::{Affine, Rect, Shape};
use vello_cpu::peniko::Fill;

use crate::geom::GeomPath;

/// Styled glyph outlines, decoration bars, and approximation status in local text-node space.
#[derive(Debug, Default)]
pub(crate) struct TextPaths {
    pub glyphs: Vec<GeomPath>,
    pub decorations: Vec<GeomPath>,
    /// True when a requested decoration was missing from stored `derivedTextData.decorations`,
    /// contained unusable stored rectangles, used an unsupported `textDecorationStyle`
    /// (`DOTTED`/`WAVY`), or carried an unknown `textDecoration` variant.
    pub decoration_approximated: bool,
    /// True when `textTruncation: ENDING` could not be drawn: `maxLines` on text that does not
    /// wrap, or no font draws the ellipsis.
    pub truncation_ignored: bool,
    /// True when a variable-font axis (node or run `fontVariations`) is missing from the face that
    /// drew the glyph, so that glyph uses the face's default for the axis.
    pub axes_unsupported: bool,
    /// True when the node or a run sets OpenType features that the fallback layout cannot apply:
    /// it substitutes no glyphs (no GSUB/GPOS shaping), so the features are not drawn.
    pub features_unapplied: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextDecoration {
    None,
    Underline,
    Strikethrough,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Default)]
struct LineMetricsEm {
    /// Positive distance above baseline in em units (`OS/2.yStrikeoutPosition / upem`).
    strike_pos: Option<f64>,
    /// Positive strikeout thickness in em units (`OS/2.yStrikeoutSize / upem`).
    strike_thick: Option<f64>,
    /// Positive distance below baseline in em units (`-post.underlinePosition / upem`).
    underline_pos: Option<f64>,
    /// Positive underline thickness in em units (`post.underlineThickness / upem`).
    underline_thick: Option<f64>,
}

/// Fallback ratios used only when the requested OpenType face omits `OS/2` or `post` metrics.
const DEFAULT_THICKNESS_EM: f64 = 0.068;
const DEFAULT_STRIKE_ABOVE_EM: f64 = 0.33;
const DEFAULT_UNDERLINE_BELOW_EM: f64 = 0.21;

/// Reads a text-style field from `scope`, preferring an attached local `TEXT` style over
/// cached fields on `scope`.
fn scope_field<'a>(scope: &'a Val, tokens: &'a Tokens, key: &str) -> Option<&'a Val> {
    scope
        .get("styleIdForText")
        .or_else(|| scope.get("inheritTextStyleID"))
        .and_then(|r| tokens.style(r))
        .and_then(|s| s.data.get(key))
        .or_else(|| scope.get(key))
}

fn parse_decoration(value: Option<&Val>) -> Option<TextDecoration> {
    match value.and_then(Val::as_str) {
        Some("NONE") => Some(TextDecoration::None),
        Some("UNDERLINE") => Some(TextDecoration::Underline),
        Some("STRIKETHROUGH") => Some(TextDecoration::Strikethrough),
        Some(_) => Some(TextDecoration::Unsupported),
        None => None,
    }
}

fn decoration_from_scope(scope: &Val, tokens: &Tokens) -> Option<TextDecoration> {
    parse_decoration(scope_field(scope, tokens, "textDecoration"))
}

fn effective_decoration(data: &Val, ov: Option<&Val>, tokens: &Tokens) -> TextDecoration {
    ov.and_then(|scope| decoration_from_scope(scope, tokens))
        .or_else(|| decoration_from_scope(data, tokens))
        .unwrap_or(TextDecoration::None)
}

fn decoration_style_approximated(data: &Val, ov: Option<&Val>, tokens: &Tokens) -> bool {
    let field = ov
        .and_then(|o| scope_field(o, tokens, "textDecorationStyle"))
        .or_else(|| scope_field(data, tokens, "textDecorationStyle"));
    field.and_then(Val::as_str).is_some_and(|s| s != "SOLID")
}

/// A list line's indent with hanging list: one first-level step comes off, so the text starts on
/// the box edge and the marker hangs outside it. The step is the one `list_markers` gives level 1.
fn hanging_list_indent(
    hanging: bool,
    font_size: f64,
    (marker, indent): (String, f64),
) -> (String, f64) {
    if hanging && !marker.is_empty() {
        (marker, (indent - font_size * 1.5).max(0.0))
    } else {
        (marker, indent)
    }
}

/// Marks that hang outside the left edge with hanging punctuation: quotation marks and
/// opening brackets.
// shortcut: CJK brackets and dashes do not hang, add them when a CJK file needs it.
fn hangs_at_line_start(ch: char) -> bool {
    matches!(
        ch,
        '"' | '\'' | '“' | '‘' | '„' | '‚' | '«' | '‹' | '(' | '[' | '{' | '¿' | '¡'
    )
}

/// Marks that hang outside the right edge with hanging punctuation: closing quotation marks and
/// closing brackets.
fn hangs_at_line_end(ch: char) -> bool {
    matches!(ch, '"' | '\'' | '”' | '’' | '»' | '›' | ')' | ']' | '}')
}

fn style_override_table(data: &Val) -> &[Val] {
    data.path(&["textData", "styleOverrideTable"])
        .map(Val::items)
        .unwrap_or_default()
}

use figstudio_fig::edit::text_runs::style_override_map;

fn lookup_style_override<'a>(
    overrides: Option<&HashMap<u32, &'a Val>>,
    style_id: u32,
) -> Option<&'a Val> {
    if style_id == 0 {
        return None;
    }
    overrides?.get(&style_id).copied()
}

#[derive(Debug, Default)]
struct RequestedDecorations {
    /// Active style IDs on visible characters whose effective decoration is non-`NONE`.
    styles: HashSet<u32>,
    /// True when any active visible style carries an unsupported `textDecoration` variant.
    has_unsupported: bool,
}

fn record_requested_style(
    out: &mut RequestedDecorations,
    data: &Val,
    style_id: u32,
    ov: Option<&Val>,
    tokens: &Tokens,
) {
    let style_key = if ov.is_some() { style_id } else { 0 };
    match effective_decoration(data, ov, tokens) {
        TextDecoration::None => {}
        TextDecoration::Underline | TextDecoration::Strikethrough => {
            out.styles.insert(style_key);
        }
        TextDecoration::Unsupported => {
            out.styles.insert(style_key);
            out.has_unsupported = true;
        }
    }
}

/// Maps each Unicode scalar ordinal in `text` to whether it can carry a decoration bar
/// (excluding hard line breaks and trailing whitespace on each line).
fn decoratable_scalars(text: &str) -> Vec<bool> {
    let mut flags = Vec::with_capacity(text.chars().count());
    let mut lines = text.split(['\n', '\r', '\u{2028}', '\u{2029}']).peekable();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_end_matches(char::is_whitespace);
        flags.extend(trimmed.chars().map(|_| true));
        flags.extend(line[trimmed.len()..].chars().map(|_| false));
        if lines.peek().is_some() {
            flags.push(false);
        }
    }
    flags
}

/// Active decorated style IDs on visible characters of `data`, plus whether any active visible
/// style carries an unknown `textDecoration` variant.
fn requested_decorations<'a>(
    data: &'a Val,
    visible: &[Val],
    is_truncated: bool,
    style_table: &'a [Val],
    overrides: Option<&HashMap<u32, &'a Val>>,
    tokens: &Tokens,
) -> RequestedDecorations {
    let mut out = RequestedDecorations::default();
    let text = characters(data);
    if !text.is_empty() && text.trim().is_empty() {
        return out;
    }
    let node_dec = decoration_from_scope(data, tokens).unwrap_or(TextDecoration::None);
    let char_ids = data
        .path(&["textData", "characterStyleIDs"])
        .map(Val::items)
        .unwrap_or_default();
    if style_table.is_empty() || char_ids.is_empty() || text.is_empty() {
        record_requested_style(&mut out, data, 0, None, tokens);
        return out;
    }
    let any_table_dec = style_table.iter().any(|entry| {
        decoration_from_scope(entry, tokens).is_some_and(|d| d != TextDecoration::None)
    });
    if node_dec == TextDecoration::None && !any_table_dec {
        return out;
    }
    let owned_overrides;
    let overrides = match overrides {
        Some(map) => Some(map),
        None => {
            owned_overrides = style_override_map(style_table);
            Some(&owned_overrides)
        }
    };
    if is_truncated {
        let scalar_to_utf16 = scalar_to_utf16_map(text);
        let decoratable = decoratable_scalars(text);
        let mut prev_style = 0u32;
        for glyph in visible {
            let sid = glyph_style_id(glyph, char_ids, scalar_to_utf16.as_deref(), prev_style);
            prev_style = sid;
            if let Some(fc) = glyph.get("firstCharacter").and_then(Val::as_u32)
                && decoratable.get(fc as usize).copied() == Some(false)
            {
                continue;
            }
            let ov = lookup_style_override(overrides, sid);
            record_requested_style(&mut out, data, sid, ov, tokens);
        }
        return out;
    }
    let mut utf16_idx = 0usize;
    for line in text.split(['\n', '\r', '\u{2028}', '\u{2029}']) {
        let trimmed = line.trim_end_matches(char::is_whitespace);
        for ch in trimmed.chars() {
            let style_id = char_ids.get(utf16_idx).and_then(Val::as_u32).unwrap_or(0);
            utf16_idx += ch.len_utf16();
            let ov = lookup_style_override(overrides, style_id);
            record_requested_style(&mut out, data, style_id, ov, tokens);
        }
        let trailing_ws = &line[trimmed.len()..];
        utf16_idx += trailing_ws.chars().map(char::len_utf16).sum::<usize>() + 1;
    }
    out
}

/// Maps Unicode scalar ordinals (`glyph.firstCharacter`) to UTF-16 code-unit indices
/// (`textData.characterStyleIDs`). Returns `None` for ASCII where the two indices are equal.
fn scalar_to_utf16_map(text: &str) -> Option<Vec<usize>> {
    if text.is_ascii() {
        return None;
    }
    let mut utf16 = 0usize;
    Some(
        text.chars()
            .map(|ch| {
                let at = utf16;
                utf16 += ch.len_utf16();
                at
            })
            .collect(),
    )
}

fn glyph_style_id(
    glyph: &Val,
    char_ids: &[Val],
    scalar_to_utf16: Option<&[usize]>,
    prev_style: u32,
) -> u32 {
    if let Some(sid) = glyph
        .get("styleID")
        .and_then(Val::as_u32)
        .filter(|&id| id != 0)
    {
        return sid;
    }
    let Some(scalar_idx) = glyph.get("firstCharacter").and_then(Val::as_u32) else {
        // A truncation ellipsis has no `firstCharacter` and inherits the preceding visible glyph.
        return prev_style;
    };
    let utf16_idx = match scalar_to_utf16 {
        Some(map) => match map.get(scalar_idx as usize).copied() {
            Some(i) => i,
            None => return 0,
        },
        None => scalar_idx as usize,
    };
    char_ids.get(utf16_idx).and_then(Val::as_u32).unwrap_or(0)
}

fn decoration_thickness(
    data: &Val,
    ov: Option<&Val>,
    tokens: &Tokens,
    font_size: f64,
    metric_em: Option<f64>,
) -> f64 {
    let field = ov
        .and_then(|o| scope_field(o, tokens, "textDecorationThickness"))
        .or_else(|| scope_field(data, tokens, "textDecorationThickness"));
    if let Some(v) = field {
        match (v.text("units"), v.num("value")) {
            (Some("PIXELS"), Some(n)) if n.is_finite() && n > 0.0 => return f64::from(n),
            (Some("PERCENT"), Some(n)) if n.is_finite() && n > 0.0 => {
                return f64::from(n) / 100.0 * font_size;
            }
            _ => {}
        }
    }
    let em = metric_em
        .filter(|&m| m.is_finite() && m > 0.0)
        .unwrap_or(DEFAULT_THICKNESS_EM);
    (em * font_size).max(0.5)
}

fn underline_offset(
    data: &Val,
    ov: Option<&Val>,
    tokens: &Tokens,
    font_size: f64,
    metric_em: Option<f64>,
) -> f64 {
    let field = ov
        .and_then(|o| scope_field(o, tokens, "textUnderlineOffset"))
        .or_else(|| scope_field(data, tokens, "textUnderlineOffset"));
    if let Some(v) = field {
        match (v.text("units"), v.num("value")) {
            (Some("PIXELS"), Some(n)) if n.is_finite() => return f64::from(n),
            (Some("PERCENT"), Some(n)) if n.is_finite() => {
                return f64::from(n) / 100.0 * font_size;
            }
            _ => {}
        }
    }
    let em = metric_em
        .filter(|&m| m.is_finite() && m > 0.0)
        .unwrap_or(DEFAULT_UNDERLINE_BELOW_EM);
    em * font_size
}

#[derive(Clone, Copy, Debug)]
struct DecorationSpan {
    x0: f64,
    x1: f64,
    baseline: f64,
    font_size: f64,
}

fn decoration_rect(
    dec: TextDecoration,
    data: &Val,
    ov: Option<&Val>,
    tokens: &Tokens,
    span: DecorationSpan,
    metrics: LineMetricsEm,
) -> Option<Rect> {
    if !(span.x0.is_finite()
        && span.x1.is_finite()
        && span.baseline.is_finite()
        && span.font_size.is_finite())
        || span.x1 <= span.x0
        || span.font_size <= 0.0
    {
        return None;
    }
    let (y_top, h) = match dec {
        TextDecoration::None | TextDecoration::Unsupported => return None,
        TextDecoration::Strikethrough => {
            let h = decoration_thickness(data, ov, tokens, span.font_size, metrics.strike_thick);
            let above = metrics
                .strike_pos
                .filter(|&m| m.is_finite() && m > 0.0)
                .unwrap_or(DEFAULT_STRIKE_ABOVE_EM)
                * span.font_size;
            (span.baseline - above, h)
        }
        TextDecoration::Underline => {
            let h = decoration_thickness(data, ov, tokens, span.font_size, metrics.underline_thick);
            let below = underline_offset(data, ov, tokens, span.font_size, metrics.underline_pos);
            (span.baseline + below, h)
        }
    };
    (y_top.is_finite() && h.is_finite() && h > 0.0).then_some(Rect::new(
        span.x0,
        y_top,
        span.x1,
        y_top + h,
    ))
}

/// Whether a `textData.styleOverrideTable` entry overrides run fill paints (directly or via an
/// attached fill style reference).
fn has_run_fill_override(entry: &Val) -> bool {
    entry.get("fillPaints").is_some()
        || entry.get("styleIdForFill").is_some()
        || entry.get("inheritFillStyleID").is_some()
}

/// `(tag, value)` variable-font axis values of a node or style-override entry, with `tag` as
/// Figma stores it: the four ASCII bytes packed big-endian into a `uint`.
fn axis_values(entry: &Val) -> Vec<(u32, f32)> {
    entry
        .get("fontVariations")
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .filter_map(|axis| {
            let tag = axis.get("axisTag").and_then(Val::as_u32)?;
            Some((tag, axis.num("value")?))
        })
        .collect()
}

/// The axis values for a run: its own value replaces the node's for each tag it sets.
fn run_axes<'a>(node: &'a [(u32, f32)], run: Option<&Val>) -> Cow<'a, [(u32, f32)]> {
    let Some(run) = run.map(axis_values).filter(|axes| !axes.is_empty()) else {
        return Cow::Borrowed(node);
    };
    let mut merged: Vec<(u32, f32)> = node
        .iter()
        .copied()
        .filter(|(tag, _)| run.iter().all(|(r, _)| r != tag))
        .collect();
    merged.extend(run);
    Cow::Owned(merged)
}

/// OpenType feature settings of a node or style-override entry. Figma keeps `liga`, `tnum` and the
/// rest as toggles or `fontVariant*` fields; any of them present counts as a setting.
const FEATURE_KEYS: &[&str] = &[
    "toggledOnOTFeatures",
    "toggledOffOTFeatures",
    "fontVariantCommonLigatures",
    "fontVariantContextualLigatures",
    "fontVariantSlashedZero",
    "fontVariantNumericSpacing",
    "fontVariantNumericFraction",
    "fontVariantCaps",
];

fn has_feature_settings(entry: &Val) -> bool {
    FEATURE_KEYS.iter().any(|key| {
        entry
            .get(key)
            .is_some_and(|v| !matches!(v, Val::Arr(items) if items.is_empty()))
    })
}

/// Stored glyph outlines (`derivedTextData.glyphs`) and authoritative stored decorations
/// (`derivedTextData.decorations`) in node space. Does not synthesize heuristic bars when
/// usable stored decorations are absent; instead flags `decoration_approximated` if any active
/// requested decoration style lacks usable stored rectangles, carries an unsupported
/// `textDecoration` or `textDecorationStyle`, or has an empty/unusable stored group.
pub(crate) fn stored(data: &Val, blobs: &[Vec<u8>], tokens: &Tokens) -> TextPaths {
    let all_glyphs = data
        .path(&["derivedTextData", "glyphs"])
        .map(Val::items)
        .unwrap_or_default();
    let glyphs = visible_glyph_slice(all_glyphs, data);
    if glyphs.is_empty() {
        return TextPaths::default();
    }
    let is_truncated = glyphs.len() < all_glyphs.len();
    let stored_decs = data
        .path(&["derivedTextData", "decorations"])
        .map(Val::items)
        .unwrap_or_default();
    let style_table = style_override_table(data);
    // Map per-glyph run style IDs whenever any text style override replaces fill paints
    // (directly or via a fill style reference); plain text without run fill overrides keeps
    // zero per-glyph overhead.
    let needs_glyph_styles = style_table.iter().any(has_run_fill_override);
    let char_ids = if needs_glyph_styles {
        data.path(&["textData", "characterStyleIDs"])
            .map(Val::items)
            .unwrap_or_default()
    } else {
        &[]
    };
    let scalar_to_utf16 = if needs_glyph_styles && !char_ids.is_empty() {
        scalar_to_utf16_map(characters(data))
    } else {
        None
    };

    let mut out = TextPaths::default();
    out.glyphs.reserve(glyphs.len());
    let mut has_emoji = false;
    let mut prev_style = 0u32;

    for glyph in glyphs {
        let style = if needs_glyph_styles {
            let sid = glyph_style_id(glyph, char_ids, scalar_to_utf16.as_deref(), prev_style);
            prev_style = sid;
            sid
        } else {
            0
        };
        if is_emoji(glyph) {
            has_emoji = true;
            continue;
        }
        let Some(index) = glyph.get("commandsBlob").and_then(Val::as_u32) else {
            continue;
        };
        let Some(mut path) = blobs
            .get(index as usize)
            .and_then(|b| crate::geom::blob_path(b))
        else {
            continue;
        };
        let size = f64::from(glyph.num("fontSize").unwrap_or(12.0));
        let pos = glyph.get("position");
        let x = f64::from(pos.and_then(|p| p.num("x")).unwrap_or(0.0));
        let y = f64::from(pos.and_then(|p| p.num("y")).unwrap_or(0.0));
        // Outlines are in em units with y pointing up.
        path.apply_affine(Affine::translate((x, y)) * Affine::scale_non_uniform(size, -size));
        out.glyphs.push(GeomPath {
            path,
            rule: Fill::NonZero,
            style,
        });
    }

    if out.glyphs.is_empty() && !has_emoji {
        return out;
    }

    let overrides = (!style_table.is_empty() && !stored_decs.is_empty())
        .then(|| style_override_map(style_table));
    let mut drawn_styles = HashSet::new();
    let mut bad_styles = HashSet::new();
    if !stored_decs.is_empty() {
        for dec in stored_decs {
            let style = dec.get("styleID").and_then(Val::as_u32).unwrap_or(0);
            let ov = lookup_style_override(overrides.as_ref(), style);
            let style_key = if ov.is_some() { style } else { 0 };
            let rects = dec.get("rects").map(Val::items).unwrap_or_default();
            if rects.is_empty() {
                bad_styles.insert(style_key);
                continue;
            }
            let mut group_drew = false;
            for r in rects {
                let (Some(x), Some(y), Some(w), Some(h)) =
                    (r.num("x"), r.num("y"), r.num("w"), r.num("h"))
                else {
                    bad_styles.insert(style_key);
                    continue;
                };
                let (x, y, w, h) = (f64::from(x), f64::from(y), f64::from(w), f64::from(h));
                if x.is_finite()
                    && y.is_finite()
                    && w.is_finite()
                    && h.is_finite()
                    && w > 0.0
                    && h > 0.0
                {
                    out.decorations.push(GeomPath {
                        path: Rect::new(x, y, x + w, y + h).to_path(0.1),
                        rule: Fill::NonZero,
                        style,
                    });
                    group_drew = true;
                } else {
                    bad_styles.insert(style_key);
                }
            }
            if group_drew {
                drawn_styles.insert(style_key);
                if effective_decoration(data, ov, tokens) == TextDecoration::Unsupported
                    || decoration_style_approximated(data, ov, tokens)
                {
                    out.decoration_approximated = true;
                }
            }
        }
    }
    let requested = requested_decorations(
        data,
        glyphs,
        is_truncated,
        style_table,
        overrides.as_ref(),
        tokens,
    );
    if requested.has_unsupported
        || requested
            .styles
            .iter()
            .any(|style| !drawn_styles.contains(style))
        || bad_styles
            .iter()
            .any(|style| drawn_styles.contains(style) || requested.styles.contains(style))
    {
        out.decoration_approximated = true;
    }
    out
}

fn visible_glyph_slice<'a>(glyphs: &'a [Val], data: &Val) -> &'a [Val] {
    // The visible run ends just past the stored ellipsis, including emoji markers.
    let visible = data
        .path(&["derivedTextData", "truncationStartIndex"])
        .and_then(Val::as_u32)
        .map_or(glyphs.len(), |i| glyphs.len().min(i as usize));
    &glyphs[..visible]
}

pub(crate) fn visible_glyphs(data: &Val) -> &[Val] {
    let glyphs = data
        .path(&["derivedTextData", "glyphs"])
        .map(Val::items)
        .unwrap_or_default();
    visible_glyph_slice(glyphs, data)
}

pub(crate) fn is_emoji(glyph: &Val) -> bool {
    glyph
        .get("emojiCodePoints")
        .is_some_and(|v| !v.items().is_empty())
}

pub fn characters(data: &Val) -> &str {
    data.path(&["textData", "characters"])
        .and_then(Val::as_str)
        .unwrap_or("")
}

pub use system::SystemFonts;
#[cfg(feature = "system-fonts")]
pub(crate) use system::{Builder, SYMBOL_FAMILIES};

mod system {
    #[cfg(test)]
    mod axes_tests;
    #[cfg(all(test, feature = "system-fonts"))]
    mod cache_tests;
    #[cfg(test)]
    mod supplied_tests;
    use std::collections::HashMap;
    #[cfg(feature = "system-fonts")]
    use std::collections::VecDeque;
    use std::sync::Arc;

    use figstudio_fig::{Val, tokens::Tokens};
    use fontdb::{Database, Family, ID, Query, Stretch, Style, Weight};
    use ttf_parser::{Face, OutlineBuilder, Tag};
    use vello_cpu::kurbo::{Affine, BezPath, Shape};
    use vello_cpu::peniko::Fill;

    use super::{
        DecorationSpan, LineMetricsEm, TextDecoration, TextPaths, axis_values,
        decoration_from_scope, decoration_rect, decoration_style_approximated,
        effective_decoration, hanging_list_indent, hangs_at_line_end, hangs_at_line_start,
        has_feature_settings, has_run_fill_override, lookup_style_override, run_axes,
        style_override_map, style_override_table,
    };
    use crate::geom::GeomPath;

    /// Families tried, in order, for characters the requested font lacks. Symbols and emoji
    /// need faces that carry them as outlines: `glyph_for` skips a face whose glyph does not
    /// outline (bitmap-only color emoji, empty glyphs). fontdb matches names exactly, so both
    /// spellings of Symbols 2 are listed.
    const FALLBACK_FAMILIES: &[&str] = &[
        "Inter",
        "Noto Sans",
        "Noto Sans CJK JP",
        "Noto Sans CJK TC",
        "Noto Sans CJK SC",
        "Source Han Sans",
        "Hiragino Sans",
        "PingFang TC",
    ];

    pub(crate) const SYMBOL_FAMILIES: &[&str] = &[
        "Noto Emoji",
        "Noto Sans Symbols",
        "Noto Sans Symbols 2",
        "Noto Sans Symbols2",
        "Noto Sans Math",
        "Segoe UI Symbol",
        "Apple Symbols",
        "Symbola",
        "DejaVu Sans",
        "Arial Unicode MS",
    ];

    /// Font file bytes and the face index inside it.
    type FaceData = (Arc<Vec<u8>>, u32);

    #[derive(Default)]
    pub struct SystemFonts {
        db: Option<Database>,
        faces: HashMap<ID, Option<FaceData>>,
        fallbacks: Option<Vec<ID>>,
        supplied: Vec<ID>,
        /// Whether `db` holds the installed fonts. Without them (the browser) the supplied
        /// faces are the fallbacks, in the order they were supplied.
        installed: bool,
        #[cfg(feature = "system-fonts")]
        emojis: HashMap<char, Option<crate::emoji_font::Resolved>>,
        #[cfg(feature = "system-fonts")]
        emoji_order: VecDeque<char>,
        #[cfg(feature = "system-fonts")]
        emoji_bytes: usize,
    }

    pub(crate) struct Builder(pub(crate) BezPath);

    /// Sets each `(tag, value)` axis on `face` and returns how many it does not have (a face
    /// without `fvar` has none). Those axes are drawn at the face's default. `set_variation`
    /// cannot tell a missing axis apart (it succeeds on any variable face), so `fvar` is checked.
    fn apply_axes(face: &mut Face<'_>, axes: &[(u32, f32)]) -> usize {
        let mut missing = 0;
        for &(tag, value) in axes {
            let tag = Tag(tag);
            if face
                .variation_axes()
                .into_iter()
                .any(|axis| axis.tag == tag)
            {
                face.set_variation(tag, value);
            } else {
                missing += 1;
            }
        }
        missing
    }

    impl OutlineBuilder for Builder {
        fn move_to(&mut self, x: f32, y: f32) {
            self.0.move_to((f64::from(x), f64::from(y)));
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.0.line_to((f64::from(x), f64::from(y)));
        }
        fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
            self.0
                .quad_to((f64::from(x1), f64::from(y1)), (f64::from(x), f64::from(y)));
        }
        fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
            self.0.curve_to(
                (f64::from(x1), f64::from(y1)),
                (f64::from(x2), f64::from(y2)),
                (f64::from(x), f64::from(y)),
            );
        }
        fn close(&mut self) {
            self.0.close_path();
        }
    }

    fn weight_of(style: &str) -> Weight {
        Weight(figstudio_fig::tokens::font_weight(style))
    }

    struct Placed {
        /// The glyph outline in font units, y up.
        path: BezPath,
        units_per_em: f64,
        font_size: f64,
        x: f64,
        advance: f64,
        spacing: f64,
        ch: char,
        style_id: u32,
        decoration: TextDecoration,
        /// The character's position in `characters`, in Unicode scalars (Figma's
        /// `firstCharacter`).
        ordinal: usize,
    }

    /// Where one character sits, in node space.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Caret {
        /// In Unicode scalars, as `derivedTextData.glyphs[].firstCharacter`.
        pub ordinal: usize,
        pub x: f64,
        pub baseline: f64,
        pub font_size: f64,
        /// In points (Figma stores it per unit of font size).
        pub advance: f64,
    }

    impl SystemFonts {
        /// Fonts from `db` instead of the installed ones.
        #[cfg(all(test, feature = "system-fonts"))]
        pub(crate) fn with_database(db: Database) -> Self {
            Self {
                db: Some(db),
                ..Self::default()
            }
        }

        pub fn add_font_data(&mut self, bytes: Arc<Vec<u8>>, index: u32) {
            self.db();
            if let Some(db) = &mut self.db {
                let ids = db.load_font_source(fontdb::Source::Binary(bytes.clone()));
                for id in ids {
                    if db.face(id).is_some_and(|face| face.index == index) {
                        self.supplied.push(id);
                        self.faces.insert(id, Some((bytes.clone(), index)));
                    } else {
                        db.remove_face(id);
                    }
                }
            }
            self.fallbacks = None;
        }

        #[cfg(not(feature = "system-fonts"))]
        pub(crate) fn emoji(&mut self, _ch: char, _pixels: u16) -> Option<crate::emoji::Glyph> {
            None
        }

        #[cfg(feature = "system-fonts")]
        pub(crate) fn emoji(&mut self, ch: char, pixels: u16) -> Option<crate::emoji::Glyph> {
            self.db();
            let db = self.db.as_ref()?;
            if !self.emojis.contains_key(&ch) {
                let resolved = crate::emoji_font::resolve(db, ch, pixels);
                self.emoji_bytes += resolved.as_ref().map_or(0, |r| r.bytes());
                self.emojis.insert(ch, resolved);
            }
            self.emoji_order.retain(|key| *key != ch);
            self.emoji_order.push_back(ch);
            // Font lookup is per character; decoded images live on their actual strike.
            let resolved = self.emojis.get_mut(&ch).and_then(Option::as_mut);
            let before = resolved.as_ref().map_or(0, |r| r.bytes());
            let (glyph, after) = resolved.map_or((None, 0), |r| (r.glyph(db, pixels), r.bytes()));
            self.emoji_bytes = self.emoji_bytes - before + after;
            while self.emojis.len() > 64 || self.emoji_bytes > crate::emoji_font::CACHED_BYTES {
                let Some(oldest) = self.emoji_order.pop_front() else {
                    break;
                };
                if let Some(Some(old)) = self.emojis.remove(&oldest) {
                    self.emoji_bytes -= old.bytes();
                }
            }
            glyph
        }

        fn db(&mut self) -> &Database {
            self.db.get_or_insert_with(|| {
                let db = Database::new();
                #[cfg(feature = "system-fonts")]
                let db = {
                    let mut db = db;
                    db.load_system_fonts();
                    self.installed = true;
                    db
                };
                db
            })
        }

        fn face_data(&mut self, id: ID) -> Option<(Arc<Vec<u8>>, u32)> {
            if let Some(cached) = self.faces.get(&id) {
                return cached.clone();
            }
            let loaded = self
                .db()
                .with_face_data(id, |data, index| (Arc::new(data.to_vec()), index));
            self.faces.insert(id, loaded.clone());
            loaded
        }

        fn query(&mut self, family: &str, weight: Weight, style: Style) -> Option<ID> {
            let families = [Family::Name(family)];
            self.db().query(&Query {
                families: &families,
                weight,
                stretch: Stretch::Normal,
                style,
            })
        }

        fn fallbacks(&mut self) -> Vec<ID> {
            if let Some(list) = &self.fallbacks {
                return list.clone();
            }
            self.db();
            // Without installed fonts, a name lookup would only find a supplied face out of
            // its supplied order (an emoji face ahead of the text face that sets line height).
            let mut list = if self.installed {
                Vec::new()
            } else {
                self.supplied.clone()
            };
            let mut found = Vec::new();
            for name in FALLBACK_FAMILIES.iter().chain(SYMBOL_FAMILIES) {
                found.extend(self.query(name, Weight::NORMAL, Style::Normal));
            }
            for generic in [Family::SansSerif, Family::Serif] {
                let families = [generic];
                found.extend(self.db().query(&Query {
                    families: &families,
                    ..Query::default()
                }));
            }
            found.extend(self.supplied.iter().copied());
            for id in found {
                if !list.contains(&id) {
                    list.push(id);
                }
            }
            self.fallbacks = Some(list.clone());
            list
        }

        /// The first face in `faces` that draws `ch`: its outline (font units), units per em,
        /// advance (em) and the number of `axes` that face lacks. `axes` are set on the drawing
        /// face first, so the outline and advance follow them. Faces without outline tables
        /// (bitmap-only color emoji) are never used. A face whose glyph for `ch` is empty is passed
        /// over for a later one that outlines it; when none does, the first empty glyph is used, so
        /// a blank character (a space, U+2800 braille blank) keeps its advance instead of being dropped.
        pub(super) fn glyph_for(
            &mut self,
            faces: &[ID],
            ch: char,
            axes: &[(u32, f32)],
        ) -> Option<(BezPath, f64, f64, usize)> {
            let mut blank = None;
            for &id in faces {
                let Some((data, index)) = self.face_data(id) else {
                    continue;
                };
                let Ok(mut face) = Face::parse(&data, index) else {
                    continue;
                };
                let t = face.tables();
                if t.glyf.is_none() && t.cff.is_none() && t.cff2.is_none() {
                    continue;
                }
                let Some(g) = face.glyph_index(ch) else {
                    continue;
                };
                let missing = apply_axes(&mut face, axes);
                let upem = f64::from(face.units_per_em());
                let adv = face.glyph_hor_advance(g).map_or(0.0, f64::from) / upem;
                let mut builder = Builder(BezPath::new());
                if face.outline_glyph(g, &mut builder).is_some() {
                    return Some((builder.0, upem, adv, missing));
                }
                // Whitespace never has an outline: the first face's blank is the answer.
                if ch.is_whitespace() {
                    return Some((BezPath::new(), upem, adv, missing));
                }
                blank.get_or_insert((BezPath::new(), upem, adv, missing));
            }
            blank
        }

        fn face_line_metrics(face: &Face<'_>, upem: f64) -> LineMetricsEm {
            let strike = face.strikeout_metrics();
            let ul = face.underline_metrics();
            LineMetricsEm {
                strike_pos: strike
                    .filter(|m| m.position > 0)
                    .map(|m| f64::from(m.position) / upem),
                strike_thick: strike
                    .filter(|m| m.thickness > 0)
                    .map(|m| f64::from(m.thickness) / upem),
                underline_pos: ul
                    .filter(|m| m.position < 0)
                    .map(|m| -f64::from(m.position) / upem),
                underline_thick: ul
                    .filter(|m| m.thickness > 0)
                    .map(|m| f64::from(m.thickness) / upem),
            }
        }

        fn font_name_line_metrics(
            &mut self,
            fn_val: &Val,
            default_family: &str,
            default_style: &str,
        ) -> Option<LineMetricsEm> {
            let fam = fn_val.text("family").unwrap_or(default_family);
            let sty_name = fn_val.text("style").unwrap_or(default_style);
            let sty = if sty_name.to_ascii_lowercase().contains("italic") {
                Style::Italic
            } else {
                Style::Normal
            };
            let id = self.query(fam, weight_of(sty_name), sty)?;
            let (data_bytes, index) = self.face_data(id)?;
            let face = Face::parse(&data_bytes, index).ok()?;
            let upem = f64::from(face.units_per_em());
            Some(Self::face_line_metrics(&face, upem))
        }

        /// Lays out `textData.characters` with installed fonts. Returns styled glyph outlines and
        /// decoration bars in node space, or `None` when no usable font was found.
        pub(crate) fn layout(&mut self, data: &Val, tokens: &Tokens) -> Option<TextPaths> {
            if super::characters(data).trim().is_empty() {
                return Some(TextPaths::default());
            }
            self.layout_placed(data, tokens, None)
        }

        /// Where each laid-out character sits (spaces too), for carets and hit testing of
        /// text whose stored glyphs an edit dropped. `None` when no usable font was found.
        pub fn carets(&mut self, data: &Val) -> Option<Vec<Caret>> {
            let mut carets = Vec::new();
            self.layout_placed(data, &Tokens::default(), Some(&mut carets))?;
            Some(carets)
        }

        fn layout_placed(
            &mut self,
            data: &Val,
            tokens: &Tokens,
            mut carets: Option<&mut Vec<Caret>>,
        ) -> Option<TextPaths> {
            let text = super::characters(data);
            let font_size = f64::from(data.num("fontSize").unwrap_or(12.0)).max(1.0);
            let family = data
                .path(&["fontName", "family"])
                .and_then(Val::as_str)
                .unwrap_or("Inter");
            let style_name = data
                .path(&["fontName", "style"])
                .and_then(Val::as_str)
                .unwrap_or("Regular");
            let style = if style_name.to_ascii_lowercase().contains("italic") {
                Style::Italic
            } else {
                Style::Normal
            };
            let mut faces = Vec::new();
            if let Some(id) = self.query(family, weight_of(style_name), style) {
                faces.push(id);
            }
            faces.extend(self.fallbacks());
            let primary = *faces.first()?;

            // Optional per-UTF-16-unit mixed style overrides (`characterStyleIDs` + `styleOverrideTable`).
            let char_style_ids = data
                .path(&["textData", "characterStyleIDs"])
                .map(Val::items)
                .unwrap_or_default();
            let override_map = style_override_map(style_override_table(data));
            let node_dec = decoration_from_scope(data, tokens).unwrap_or(TextDecoration::None);
            // Caret placement never draws, so it skips decoration work.
            let has_decorations = carets.is_none()
                && (node_dec != TextDecoration::None
                    || override_map.values().any(|ov| {
                        decoration_from_scope(ov, tokens).is_some_and(|d| d != TextDecoration::None)
                    }));
            let has_run_fills = override_map.values().copied().any(has_run_fill_override);

            let (data_bytes, index) = self.face_data(primary)?;
            let (ascent, descent, natural, primary_metrics) = {
                let face = Face::parse(&data_bytes, index).ok()?;
                let upem = f64::from(face.units_per_em());
                let asc = f64::from(face.ascender()) / upem * font_size;
                let desc = -f64::from(face.descender()) / upem * font_size;
                let metrics = if has_decorations {
                    Self::face_line_metrics(&face, upem)
                } else {
                    LineMetricsEm::default()
                };
                (
                    asc,
                    desc,
                    asc + desc + f64::from(face.line_gap()) / upem * font_size,
                    metrics,
                )
            };

            let line_height = match (
                data.path(&["lineHeight", "units"]).and_then(Val::as_str),
                data.path(&["lineHeight", "value"]).and_then(Val::as_f32),
            ) {
                (Some("PIXELS"), Some(v)) if v > 0.0 => f64::from(v),
                (Some("PERCENT"), Some(v)) if v > 0.0 => f64::from(v) / 100.0 * font_size,
                (Some("RAW"), Some(v)) if v > 0.0 => f64::from(v) * font_size,
                _ => natural,
            };
            let spacing =
                figstudio_fig::edit::text_runs::letter_spacing(data, font_size).unwrap_or_default();
            let paragraph_indent = f64::from(data.num("paragraphIndent").unwrap_or(0.0)).max(0.0);
            let paragraph_spacing = f64::from(data.num("paragraphSpacing").unwrap_or(0.0)).max(0.0);
            let hanging_punctuation = data.flag("hangingPunctuation") == Some(true);
            let hanging_list = data.flag("hangingList") == Some(true);
            let (w, h) = crate::geom::size(data);
            let wrap = data.text("textAutoResize") != Some("WIDTH_AND_HEIGHT") && w > 0.0;

            // Shape characters into lines (greedy wrap at spaces; CJK may break anywhere).
            let mut lines: Vec<Vec<Placed>> = vec![Vec::new()];
            let mut line_offsets = vec![0.0];
            let mut list =
                figstudio_fig::edit::text_runs::list_markers(data.get("textData"), font_size);
            let (marker, mut margin) =
                hanging_list_indent(hanging_list, font_size, list.next().unwrap_or_default());
            let mut markers = vec![(marker, margin)];
            let mut x = paragraph_indent + margin;
            let mut last_break: Option<usize> = None;
            let mut utf16_idx = 0usize;
            let mut decoration_approximated = false;
            let mut axes_unsupported = false;
            let node_axes = axis_values(data);
            let features_unapplied = has_feature_settings(data)
                || override_map.values().any(|ov| has_feature_settings(ov));
            for (ordinal, ch) in text.chars().enumerate() {
                let ch_u16 = ch.len_utf16();
                let style_id = char_style_ids
                    .get(utf16_idx)
                    .and_then(Val::as_u32)
                    .unwrap_or(0);
                utf16_idx += ch_u16;

                if ch == '\n' || ch == '\u{2028}' {
                    let mut next_offset = line_offsets.last().copied().unwrap_or(0.0) + line_height;
                    if ch == '\n' {
                        next_offset += paragraph_spacing;
                        let (marker, indent) = hanging_list_indent(
                            hanging_list,
                            font_size,
                            list.next().unwrap_or_default(),
                        );
                        margin = indent;
                        markers.push((marker, margin));
                        x = paragraph_indent + margin;
                    } else {
                        markers.push((String::new(), margin));
                        x = margin;
                    }
                    lines.push(Vec::new());
                    line_offsets.push(next_offset);
                    last_break = None;
                    continue;
                }
                let ov = lookup_style_override(Some(&override_map), style_id);
                let decoration = if has_decorations {
                    let dec = effective_decoration(data, ov, tokens);
                    if dec == TextDecoration::Unsupported {
                        decoration_approximated = true;
                    }
                    dec
                } else {
                    TextDecoration::None
                };
                let ch_font_size = ov
                    .and_then(|o| o.num("fontSize"))
                    .map_or(font_size, |s| f64::from(s).max(1.0));
                let ch_spacing = ov
                    .and_then(|o| figstudio_fig::edit::text_runs::letter_spacing(o, ch_font_size))
                    .unwrap_or(spacing);
                let custom_faces = ov.and_then(|o| o.get("fontName")).map(|fn_val| {
                    let fam = fn_val.text("family").unwrap_or(family);
                    let sty_name = fn_val.text("style").unwrap_or(style_name);
                    let sty = if sty_name.to_ascii_lowercase().contains("italic") {
                        Style::Italic
                    } else {
                        Style::Normal
                    };
                    let mut list = Vec::new();
                    if let Some(id) = self.query(fam, weight_of(sty_name), sty) {
                        list.push(id);
                    }
                    list.extend(self.fallbacks());
                    list
                });
                let use_faces = custom_faces.as_deref().unwrap_or(&faces);
                let ch_axes = run_axes(&node_axes, ov);
                let Some((path, units_per_em, adv, missing)) =
                    self.glyph_for(use_faces, ch, &ch_axes)
                else {
                    continue;
                };
                axes_unsupported |= missing > 0;
                let glyph_width = adv * ch_font_size;
                let advance = glyph_width + ch_spacing;
                let line = lines.last_mut().unwrap();
                if wrap && x + glyph_width > w + 0.5 && !line.is_empty() && !ch.is_whitespace() {
                    let cjk = ch > '\u{2e7f}';
                    let split = if cjk {
                        line.len()
                    } else {
                        last_break.map_or(line.len(), |b| b + 1)
                    };
                    let carried: Vec<Placed> = line.drain(split..).collect();
                    let shift = carried.first().map_or(0.0, |p| p.x);
                    let mut next: Vec<Placed> = carried
                        .into_iter()
                        .map(|mut p| {
                            p.x += margin - shift;
                            p
                        })
                        .collect();
                    x = next.last().map_or(margin, |p| p.x + p.advance);
                    next.retain(|p| !(p.x == margin && p.ch == ' '));
                    lines.push(next);
                    markers.push((String::new(), margin));
                    line_offsets.push(line_offsets.last().copied().unwrap_or(0.0) + line_height);
                    last_break = None;
                }
                let line = lines.last_mut().unwrap();
                if ch.is_whitespace() {
                    last_break = Some(line.len());
                }
                line.push(Placed {
                    path,
                    units_per_em,
                    font_size: ch_font_size,
                    x,
                    advance,
                    spacing: ch_spacing,
                    ch,
                    ordinal,
                    style_id,
                    decoration,
                });
                x += advance;
            }

            // `textTruncation: ENDING` keeps the first `limit` lines (`maxLines`, or the lines that
            // fit a fixed height). Drawing and caret layout share the same ellipsis.
            let mut truncation_ignored = false;
            if data.text("textTruncation") == Some("ENDING") {
                let auto_height = matches!(
                    data.text("textAutoResize"),
                    Some("HEIGHT" | "WIDTH_AND_HEIGHT")
                );
                let fixed_lines = (!auto_height && h > 0.0).then(|| {
                    line_offsets
                        .partition_point(|y| *y + line_height <= h + 1e-6)
                        .max(1)
                });
                let max_lines = data.num("maxLines").map(|n| n.max(1.0) as usize);
                let limit = match (max_lines, fixed_lines) {
                    (Some(m), Some(f)) => Some(m.min(f)),
                    (m, f) => m.or(f),
                };
                if let Some(limit) = limit.filter(|&limit| lines.len() > limit) {
                    if wrap {
                        lines.truncate(limit);
                        line_offsets.truncate(limit);
                        let line_end =
                            |line: &Vec<Placed>| line.last().map_or(0.0, |p| p.x + p.advance);
                        let ellipsis = self.glyph_for(&faces, '\u{2026}', &node_axes);
                        let ell_advance = ellipsis
                            .as_ref()
                            .map_or(0.0, |(_, _, adv, _)| adv * font_size);
                        let ell_drawn = ellipsis
                            .as_ref()
                            .is_some_and(|(path, _, _, _)| !path.elements().is_empty());
                        if let Some(line) = lines.last_mut() {
                            while line.last().is_some_and(|p| p.ch.is_whitespace()) {
                                line.pop();
                            }
                            while !line.is_empty() && line_end(line) + ell_advance > w + 0.5 {
                                line.pop();
                            }
                            match ellipsis {
                                Some((path, units_per_em, _, _))
                                    if ell_drawn && line_end(line) + ell_advance <= w + 0.5 =>
                                {
                                    let x = line_end(line);
                                    let style_id = line.last().map_or(0, |p| p.style_id);
                                    line.push(Placed {
                                        path,
                                        units_per_em,
                                        font_size,
                                        x,
                                        advance: ell_advance,
                                        spacing: 0.0,
                                        ch: '\u{2026}',
                                        ordinal: text.chars().count(),
                                        style_id,
                                        decoration: TextDecoration::None,
                                    });
                                }
                                _ => truncation_ignored = true,
                            }
                        }
                    } else {
                        truncation_ignored = true;
                    }
                }
            }

            let align = data.text("textAlignHorizontal").unwrap_or("LEFT");
            let total = line_offsets.last().copied().unwrap_or(0.0) + line_height;
            let top = match data.text("textAlignVertical").unwrap_or("TOP") {
                "CENTER" => (h - total) / 2.0,
                "BOTTOM" => h - total,
                _ => 0.0,
            };
            let mut out = TextPaths {
                decoration_approximated,
                truncation_ignored,
                axes_unsupported,
                features_unapplied,
                ..TextPaths::default()
            };
            for (row, line) in lines.into_iter().enumerate() {
                let last_non_ws = line.iter().rposition(|p| !p.ch.is_whitespace());
                let width = last_non_ws.map_or(0.0, |idx| {
                    let p = &line[idx];
                    // A hanging closing mark stays outside the right edge: the line ends at its start.
                    if hanging_punctuation && align == "RIGHT" && hangs_at_line_end(p.ch) {
                        p.x
                    } else {
                        p.x + p.advance - p.spacing
                    }
                });
                // A hanging opening mark moves out by its glyph width: the text after it starts on the edge.
                let lead_hang = line
                    .first()
                    .filter(|p| hanging_punctuation && hangs_at_line_start(p.ch))
                    .map_or(0.0, |p| p.advance - p.spacing);
                let dx = match align {
                    "CENTER" => (w - width) / 2.0,
                    "RIGHT" => w - width,
                    _ => -lead_hang,
                };
                let baseline =
                    top + line_offsets[row] + (line_height - (ascent + descent)) / 2.0 + ascent;
                let (marker, indent) = &markers[row];
                if carets.is_none() && !marker.is_empty() {
                    let mut right = dx + indent - font_size * 0.4;
                    for ch in marker.chars().rev() {
                        if let Some((mut path, upem, advance, _)) =
                            self.glyph_for(&faces, ch, &node_axes)
                        {
                            right -= advance * font_size;
                            let scale = font_size / upem;
                            path.apply_affine(
                                Affine::translate((right, baseline))
                                    * Affine::scale_non_uniform(scale, -scale),
                            );
                            out.glyphs.push(GeomPath::plain(path));
                        } else {
                            out.decoration_approximated = true;
                        }
                    }
                }
                if has_decorations && let Some(end_idx) = last_non_ws {
                    let mut i = 0;
                    while i <= end_idx {
                        let p = &line[i];
                        if !matches!(
                            p.decoration,
                            TextDecoration::Underline | TextDecoration::Strikethrough
                        ) {
                            i += 1;
                            continue;
                        }
                        let mut j = i + 1;
                        while j <= end_idx
                            && line[j].decoration == p.decoration
                            && line[j].style_id == p.style_id
                            && (line[j].font_size - p.font_size).abs() <= 0.05
                        {
                            j += 1;
                        }
                        let last = &line[j - 1];
                        let next_decorated = j <= end_idx
                            && matches!(
                                line[j].decoration,
                                TextDecoration::Underline | TextDecoration::Strikethrough
                            );
                        let x0 = dx + p.x;
                        let x1 = dx + last.x + last.advance
                            - if next_decorated { 0.0 } else { last.spacing };
                        let ov = lookup_style_override(Some(&override_map), p.style_id);
                        if decoration_style_approximated(data, ov, tokens) {
                            out.decoration_approximated = true;
                        }
                        let metrics = ov
                            .and_then(|o| o.get("fontName"))
                            .and_then(|fn_val| {
                                self.font_name_line_metrics(fn_val, family, style_name)
                            })
                            .unwrap_or(primary_metrics);
                        if let Some(rect) = decoration_rect(
                            p.decoration,
                            data,
                            ov,
                            tokens,
                            DecorationSpan {
                                x0,
                                x1,
                                baseline,
                                font_size: p.font_size,
                            },
                            metrics,
                        ) {
                            out.decorations.push(GeomPath {
                                path: rect.to_path(0.1),
                                rule: Fill::NonZero,
                                style: p.style_id,
                            });
                        }
                        i = j;
                    }
                }
                for placed in line {
                    if let Some(carets) = carets.as_deref_mut() {
                        carets.push(Caret {
                            ordinal: placed.ordinal,
                            x: dx + placed.x,
                            baseline,
                            font_size: placed.font_size,
                            advance: placed.advance,
                        });
                        continue;
                    }
                    if placed.path.elements().is_empty() {
                        continue;
                    }
                    let scale = placed.font_size / placed.units_per_em;
                    let mut path = placed.path;
                    path.apply_affine(
                        Affine::translate((dx + placed.x, baseline))
                            * Affine::scale_non_uniform(scale, -scale),
                    );
                    out.glyphs.push(GeomPath {
                        path,
                        rule: Fill::NonZero,
                        style: if has_decorations || has_run_fills {
                            placed.style_id
                        } else {
                            0
                        },
                    });
                }
            }
            Some(out)
        }
    }
}

#[cfg(all(test, feature = "system-fonts"))]
mod tests {
    use epaint_default_fonts::{EMOJI_ICON, HACK_REGULAR};

    use crate::text_test_font as test_font;
    use fontdb::{Database, ID};

    use super::{SystemFonts, TextPaths};

    /// A font set of exactly `fonts` (no installed fonts), and their face ids in that order.
    fn fonts(fonts: &[&[u8]]) -> (SystemFonts, Vec<ID>) {
        let mut db = Database::new();
        let mut ids = Vec::new();
        for data in fonts {
            let before = db.len();
            db.load_font_data(data.to_vec());
            ids.extend(db.faces().skip(before).map(|f| f.id));
        }
        (SystemFonts::with_database(db), ids)
    }

    #[test]
    fn a_face_that_maps_the_character_without_an_outline_is_skipped() {
        // emoji-icon-font maps U+FFFF to a glyph with no outline and Hack outlines it: the
        // same shape as a bitmap-only color emoji face ahead of an outline face.
        let (mut f, ids) = fonts(&[EMOJI_ICON, HACK_REGULAR]);
        let (path, upem, advance, _) = f.glyph_for(&ids, '\u{FFFF}', &[]).unwrap();
        assert!(!path.elements().is_empty(), "drawn by the second face");
        assert_eq!(upem, 2048.0, "Hack's units per em");
        assert!(advance > 0.0);
    }

    #[test]
    fn a_blank_glyph_no_face_outlines_keeps_its_advance() {
        // Hack maps U+FEFF (not `char::is_whitespace`) to a glyph with an advance and no
        // contours, the shape of U+2800 braille blank: it must take its width, not vanish.
        let (mut f, ids) = fonts(&[HACK_REGULAR]);
        let (path, upem, advance, _) = f.glyph_for(&ids, '\u{FEFF}', &[]).unwrap();
        assert!(path.elements().is_empty());
        assert_eq!(advance * upem, 1233.0, "Hack's advance for the glyph");
    }

    #[test]
    fn whitespace_has_no_outline_but_still_advances() {
        let (mut f, ids) = fonts(&[HACK_REGULAR]);
        let (path, _, advance, _) = f.glyph_for(&ids, ' ', &[]).unwrap();
        assert!(path.elements().is_empty());
        assert!(advance > 0.0);
    }

    #[test]
    fn styled_fallback_glyphs_and_carets_share_placement() {
        use figstudio_fig::{Obj, Val, tokens::Tokens};
        use vello_cpu::kurbo::Shape;

        let mut fonts = SystemFonts::with_database(Database::new());
        fonts.add_font_data(std::sync::Arc::new(HACK_REGULAR.to_vec()), 0);
        let data = Val::Obj(Obj::from([(
            "textData",
            Val::Obj(Obj::from([
                ("characters", Val::Str("A \nB".into())),
                (
                    "characterStyleIDs",
                    Val::Arr(vec![Val::Int(0), Val::Int(0), Val::Int(0), Val::Int(1)]),
                ),
                (
                    "styleOverrideTable",
                    Val::Arr(vec![Val::Obj(Obj::from([
                        ("styleID", Val::Int(1)),
                        ("fontSize", Val::Float(20.0)),
                        ("fillPaints", Val::Arr(Vec::new())),
                        ("textDecoration", Val::Enum("UNDERLINE")),
                    ]))]),
                ),
            ])),
        )]));
        let paths = fonts.layout(&data, &Tokens::default()).unwrap();
        let carets = fonts.carets(&data).unwrap();
        assert_eq!(paths.glyphs.len(), 2);
        assert_eq!(paths.glyphs[1].style, 1);
        assert_eq!(
            carets.iter().map(|c| c.ordinal).collect::<Vec<_>>(),
            [0, 1, 3]
        );
        assert!(carets[1].advance > 0.0);
        assert!(carets[2].baseline > carets[1].baseline);
        assert_eq!(carets[2].font_size, 20.0);
        assert_eq!(paths.decorations.len(), 1);
        let underline = &paths.decorations[0];
        assert_eq!(underline.style, 1);
        let bounds = underline.path.bounding_box();
        assert_eq!(bounds.x0, carets[2].x);
        assert_eq!(bounds.width(), carets[2].advance);
        assert!(bounds.y0 > carets[2].baseline);
    }

    #[test]
    fn paragraph_indent_and_spacing_move_fallback_glyphs_and_carets_together() {
        use figstudio_fig::{Obj, Val, tokens::Tokens};
        use vello_cpu::kurbo::Shape;

        let mut fonts = SystemFonts::with_database(Database::new());
        fonts.add_font_data(std::sync::Arc::new(HACK_REGULAR.to_vec()), 0);
        let data = Val::Obj(Obj::from([
            ("paragraphIndent", Val::Float(7.0)),
            ("paragraphSpacing", Val::Float(9.0)),
            (
                "textData",
                Val::Obj(Obj::from([("characters", Val::Str("A\nB".into()))])),
            ),
        ]));
        let paths = fonts.layout(&data, &Tokens::default()).unwrap();
        let carets = fonts.carets(&data).unwrap();

        assert_eq!(carets.len(), 2);
        assert!((carets[0].x - 7.0).abs() < 1e-6);
        assert!((carets[1].x - 7.0).abs() < 1e-6);
        assert!(
            (carets[1].baseline - carets[0].baseline - (carets[0].font_size * 1.2 + 9.0)).abs()
                < 1.0
        );
        let first = paths.glyphs[0].path.bounding_box();
        let second = paths.glyphs[1].path.bounding_box();
        assert!((first.x0 - carets[0].x).abs() < 1.0);
        assert!((second.x0 - carets[1].x).abs() < 1.0);
    }

    #[test]
    fn hanging_punctuation_moves_the_edge_quote_out_of_the_box() {
        use figstudio_fig::{Obj, Val};

        let mut fonts = SystemFonts::with_database(Database::new());
        fonts.add_font_data(std::sync::Arc::new(HACK_REGULAR.to_vec()), 0);
        let mut carets_of = |characters: &str, align: &'static str, hanging: bool| {
            let data = Val::Obj(Obj::from([
                ("fontSize", Val::Float(20.0)),
                (
                    "size",
                    Val::Obj(Obj::from([
                        ("x", Val::Float(100.0)),
                        ("y", Val::Float(0.0)),
                    ])),
                ),
                ("textAlignHorizontal", Val::Enum(align)),
                ("hangingPunctuation", Val::Bool(hanging)),
                (
                    "textData",
                    Val::Obj(Obj::from([("characters", Val::Str(characters.into()))])),
                ),
            ]));
            fonts.carets(&data).unwrap()
        };

        // Left: the opening quote hangs out by its own advance, the letter starts on the edge.
        let off = carets_of("\u{201c}A", "LEFT", false);
        let on = carets_of("\u{201c}A", "LEFT", true);
        let quote = off[0].advance;
        assert!(quote > 0.0);
        assert!((off[1].x - quote).abs() < 1e-6, "{off:?}");
        assert!((on[0].x + quote).abs() < 1e-6, "{on:?}");
        assert!(on[1].x.abs() < 1e-6, "{on:?}");

        // Right: the closing quote hangs past the edge, the letter ends on it.
        let off = carets_of("A\u{201d}", "RIGHT", false);
        let on = carets_of("A\u{201d}", "RIGHT", true);
        assert!((off[1].x + off[1].advance - 100.0).abs() < 1e-6, "{off:?}");
        assert!((on[0].x + on[0].advance - 100.0).abs() < 1e-6, "{on:?}");
        assert!((on[1].x - 100.0).abs() < 1e-6, "{on:?}");
    }

    #[test]
    fn hanging_list_moves_the_marker_out_and_the_text_onto_the_edge() {
        use figstudio_fig::{Obj, Val, tokens::Tokens};
        use vello_cpu::kurbo::Shape;

        let mut fonts = SystemFonts::with_database(Database::new());
        fonts.add_font_data(std::sync::Arc::new(HACK_REGULAR.to_vec()), 0);
        let data = |hanging: bool| {
            Val::Obj(Obj::from([
                ("fontSize", Val::Float(20.0)),
                ("hangingList", Val::Bool(hanging)),
                (
                    "textData",
                    Val::Obj(Obj::from([
                        ("characters", Val::Str("A".into())),
                        (
                            "lines",
                            Val::Arr(vec![Val::Obj(Obj::from([
                                ("lineType", Val::Enum("ORDERED_LIST")),
                                ("indentationLevel", Val::Float(1.0)),
                            ]))]),
                        ),
                    ])),
                ),
            ]))
        };
        // The glyphs are the marker "1." (drawn first, right to left) and then "A".
        let marker_right = |paths: &TextPaths| {
            let marker = &paths.glyphs[..paths.glyphs.len() - 1];
            marker
                .iter()
                .map(|g| g.path.bounding_box().x1)
                .fold(f64::MIN, f64::max)
        };
        let off = fonts.layout(&data(false), &Tokens::default()).unwrap();
        let on = fonts.layout(&data(true), &Tokens::default()).unwrap();
        let off_carets = fonts.carets(&data(false)).unwrap();
        let on_carets = fonts.carets(&data(true)).unwrap();
        // One indent step (1.5 em at 20 px) is the default text start.
        assert!((off_carets[0].x - 30.0).abs() < 1e-6, "{off_carets:?}");
        assert!(on_carets[0].x.abs() < 1e-6, "{on_carets:?}");
        assert!(marker_right(&off) > 0.0, "the marker sits inside the box");
        assert!(
            marker_right(&on) < 0.0,
            "the marker hangs outside: {}",
            marker_right(&on)
        );
    }

    #[test]
    fn a_bitmap_only_face_does_not_set_the_space_width() {
        // A face without outline tables maps the space to a wide advance (2.55 em), like
        // Noto Color Emoji; the space must come from the outline face after it.
        let bitmap = test_font::bitmap_only(2550);
        let (mut f, ids) = fonts(&[&bitmap, HACK_REGULAR]);
        assert_eq!(ids.len(), 2, "both faces load");
        let (_, upem, advance, _) = f.glyph_for(&ids, ' ', &[]).unwrap();
        assert_eq!(upem, 2048.0, "Hack's space, not the bitmap face's");
        assert!(advance < 1.0, "{advance} em");
    }

    #[test]
    fn a_truncated_last_line_ends_with_an_ellipsis_inside_the_width() {
        use figstudio_fig::{Obj, Val, tokens::Tokens};
        use vello_cpu::kurbo::Shape;

        let mut fonts = SystemFonts::with_database(Database::new());
        fonts.add_font_data(std::sync::Arc::new(HACK_REGULAR.to_vec()), 0);
        // A 100 px wide box that wraps; `maxLines` is the only limit.
        let text = |characters: &str, max_lines: Option<i64>| {
            let mut data = Val::Obj(Obj::from([
                (
                    "size",
                    Val::Obj(Obj::from([
                        ("x", Val::Float(100.0)),
                        ("y", Val::Float(0.0)),
                    ])),
                ),
                ("textAutoResize", Val::Enum("HEIGHT")),
                ("textTruncation", Val::Enum("ENDING")),
                (
                    "textData",
                    Val::Obj(Obj::from([("characters", Val::Str(characters.into()))])),
                ),
            ]));
            if let Some(n) = max_lines {
                data.set("maxLines", Val::Int(n));
            }
            data
        };
        let whole = "abcdefghij abcdefghij abcdefghij";
        let ellipsis = fonts
            .layout(&text("\u{2026}", None), &Tokens::default())
            .unwrap();
        let ellipsis_width = ellipsis.glyphs[0].path.bounding_box().width();
        let full = fonts
            .layout(&text(whole, None), &Tokens::default())
            .unwrap();
        let cut = fonts
            .layout(&text(whole, Some(1)), &Tokens::default())
            .unwrap();
        let last = cut.glyphs.last().unwrap().path.bounding_box();
        assert!(cut.glyphs.len() < full.glyphs.len(), "later lines are cut");
        assert!(
            (last.width() - ellipsis_width).abs() < 1e-6,
            "the last glyph is the ellipsis"
        );
        assert!(last.x1 <= 100.5, "the ellipsis fits: {}", last.x1);
        assert!(!cut.truncation_ignored);
    }
}
