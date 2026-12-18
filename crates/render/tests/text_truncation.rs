//! Truncated text draws only the glyphs before `truncationStartIndex` (the ellipsis included),
//! and fallback-laid-out text stops at `maxLines` (or the fixed height) with an ellipsis.
mod common;
use std::sync::Arc;

use common::*;
use figstudio_fig::{Document, Val};
use figstudio_render::kurbo::Affine;
use figstudio_render::{Renderer, Stats, Viewport};

#[test]
fn glyphs_after_the_truncation_index_are_not_drawn() {
    let mut text = node(3, 1, "TEXT");
    text.data.set("fillPaints", paint(0.0, 0.0, 1.0));
    let mut doc = document(vec![node(1, 0, "CANVAS"), text.clone()]);
    // A unit square glyph outline, scaled to 20 px by the glyph font size.
    let blob = doc.blobs.len() as i64;
    let mut commands = Vec::new();
    for (cmd, x, y) in [(1, 0f32, 0f32), (2, 1.0, 0.0), (2, 1.0, 1.0), (2, 0.0, 1.0)] {
        commands.push(cmd);
        commands.extend(x.to_le_bytes());
        commands.extend(y.to_le_bytes());
    }
    commands.push(0);
    doc.blobs.push(commands);
    let glyph = |x: f64, y: f64| {
        obj(&[
            ("commandsBlob", Val::Int(blob)),
            ("fontSize", Val::Float(20.0)),
            ("position", size(x, y)),
        ])
    };
    // Line one: glyph at x 0, then the ellipsis at x 20 (index 1); line two at y 60 (index 2).
    let mut stored = obj(&[(
        "glyphs",
        Val::Arr(vec![glyph(0.0, 20.0), glyph(20.0, 20.0), glyph(0.0, 60.0)]),
    )]);
    stored.set("truncationStartIndex", Val::Int(2));
    text.data.set("derivedTextData", stored);
    let mut nodes = doc.nodes.clone();
    *nodes.iter_mut().find(|n| n.id == id(3)).unwrap() = text;
    doc.set_nodes(nodes).unwrap();
    let px = pixels(&doc);
    assert_eq!(pixel(&px, 10, 10), &[0, 0, 255, 255]);
    assert_eq!(
        pixel(&px, 30, 10),
        &[0, 0, 255, 255],
        "ellipsis glyph is drawn"
    );
    assert_eq!(pixel(&px, 10, 50), &[0, 0, 0, 0], "overflow line is hidden");
}

const LONG_TEXT: &str =
    "The quick brown fox jumps over the lazy dog and keeps running far past the edge of the box.";

/// A 120 px wide auto-height TEXT (Hack, stored as no glyphs) with 40 px lines.
fn long_text_doc(truncation: &'static str, max_lines: Option<i64>) -> Document {
    let mut text = node(2, 1, "TEXT");
    text.data.set("size", size(120.0, 300.0));
    text.data.set("textAutoResize", Val::Enum("HEIGHT"));
    text.data.set("fontSize", Val::Float(20.0));
    text.data.set(
        "lineHeight",
        obj(&[
            ("units", Val::Str("PIXELS".into())),
            ("value", Val::Float(40.0)),
        ]),
    );
    text.data.set(
        "fontName",
        obj(&[
            ("family", Val::Str("Hack".into())),
            ("style", Val::Str("Regular".into())),
        ]),
    );
    text.data.set(
        "textData",
        obj(&[("characters", Val::Str(LONG_TEXT.into()))]),
    );
    text.data.set("fillPaints", paint(1.0, 0.0, 0.0));
    text.data.set("textTruncation", Val::Enum(truncation));
    if let Some(n) = max_lines {
        text.data.set("maxLines", Val::Int(n));
    }
    document(vec![node(1, 0, "CANVAS"), text])
}

/// Pixels of the 120 x 300 canvas and the frame's stats, with the Hack fallback font only.
fn render_text(doc: &Document) -> (Vec<u8>, Stats) {
    let mut renderer = Renderer::new();
    renderer.add_font_data(Arc::new(epaint_default_fonts::HACK_REGULAR.to_vec()), 0);
    let frame = renderer.render(
        doc,
        id(1),
        &Viewport {
            width: 120,
            height: 300,
            transform: Affine::IDENTITY,
            background: None,
        },
    );
    (frame.pixmap.data_as_u8_slice().to_vec(), frame.stats)
}

/// Separate runs of rows that contain any ink (alpha above zero).
fn ink_bands(px: &[u8]) -> usize {
    let mut bands = 0;
    let mut inside = false;
    for y in 0..300 {
        let ink = (0..120).any(|x| px[(y * 120 + x) * 4 + 3] > 0);
        if ink && !inside {
            bands += 1;
        }
        inside = ink;
    }
    bands
}

#[test]
fn wrapping_charges_letter_spacing_only_between_glyphs() {
    let mut renderer = Renderer::new();
    renderer.add_font_data(Arc::new(epaint_default_fonts::HACK_REGULAR.to_vec()), 0);
    let doc = long_text_doc("DISABLED", None);
    let mut text = doc.node(id(2)).unwrap().data.clone().into_owned();
    text.get_mut("textData")
        .unwrap()
        .set("characters", Val::Str("ABC".into()));
    text.set(
        "letterSpacing",
        obj(&[("units", Val::Enum("PIXELS")), ("value", Val::Float(10.))]),
    );
    // Two 12 px advances and one 10 px gap fit in 35 px.
    text.set("size", size(35., 120.));
    let glyphs = renderer.text_glyphs(&text).unwrap();
    let y = |i: usize| glyphs.items()[i].get("position").unwrap().num("y").unwrap();
    assert_eq!(y(0), y(1));
    assert!(y(2) > y(1));
}

#[test]
fn soft_break_continues_the_list_item_until_a_new_paragraph() {
    let mut renderer = Renderer::new();
    renderer.add_font_data(Arc::new(epaint_default_fonts::HACK_REGULAR.to_vec()), 0);
    let doc = long_text_doc("DISABLED", None);
    let mut text = doc.node(id(2)).unwrap().data.clone().into_owned();
    text.set("paragraphSpacing", Val::Float(12.));
    let td = text.get_mut("textData").unwrap();
    td.set("characters", Val::Str("A\u{2028}B\nC".into()));
    td.set(
        "lines",
        Val::Arr(vec![
            obj(&[("lineType", Val::Enum("ORDERED_LIST"))]),
            obj(&[("lineType", Val::Enum("PLAIN"))]),
        ]),
    );
    let glyphs = renderer.text_glyphs(&text).unwrap();
    let pos = |i: usize, key| glyphs.items()[i].get("position").unwrap().num(key).unwrap();
    assert_eq!(pos(1, "x"), pos(0, "x"));
    assert!(pos(2, "x") < pos(1, "x"));
    assert!((pos(1, "y") - pos(0, "y") - 40.).abs() < 0.01);
    assert!((pos(2, "y") - pos(1, "y") - 52.).abs() < 0.01);
}

#[test]
fn numbered_paragraphs_reserve_room_for_markers_without_adding_source_characters() {
    let mut renderer = Renderer::new();
    renderer.add_font_data(Arc::new(epaint_default_fonts::HACK_REGULAR.to_vec()), 0);
    let doc = long_text_doc("DISABLED", None);
    let mut text = doc.node(id(2)).unwrap().data.clone().into_owned();
    let td = text.get_mut("textData").unwrap();
    td.set("characters", Val::Str("A\nB".into()));
    td.set(
        "lines",
        Val::Arr(vec![obj(&[("lineType", Val::Enum("ORDERED_LIST"))]); 2]),
    );
    let glyphs = renderer.text_glyphs(&text).unwrap();
    assert_eq!(glyphs.items().len(), 2);
    assert!(glyphs.items()[0].get("position").unwrap().num("x").unwrap() > 10.);
    assert_eq!(glyphs.items()[1].num("firstCharacter"), Some(2.));
}

#[test]
fn caret_layout_reserves_the_drawn_ellipsis_for_both_limits() {
    let mut renderer = Renderer::new();
    renderer.add_font_data(Arc::new(epaint_default_fonts::HACK_REGULAR.to_vec()), 0);
    for limit in [None, Some(2)] {
        let doc = long_text_doc("ENDING", limit);
        let mut text = doc.node(id(2)).unwrap().data.clone().into_owned();
        if limit.is_none() {
            text.set("textAutoResize", Val::Enum("NONE"));
            text.set("size", size(120.0, 80.0));
        }
        let layout = renderer.text_glyph_layout(&text).unwrap();
        let glyphs = layout.get("glyphs").unwrap().items();
        assert_eq!(
            layout.num("truncationStartIndex"),
            Some(glyphs.len() as f32)
        );
        let ellipsis = glyphs.last().unwrap();
        assert!(ellipsis.get("firstCharacter").is_none());
        assert!(ellipsis.num("advance").unwrap() > 0.0);
        let position = ellipsis.get("position").unwrap();
        assert!(position.num("x").unwrap() + 20.0 * ellipsis.num("advance").unwrap() <= 120.5);
        let first_y = glyphs[0].get("position").unwrap().num("y").unwrap();
        assert!((position.num("y").unwrap() - first_y - 40.0).abs() < 0.01);
    }
}

#[test]
fn fallback_text_stops_at_max_lines_with_an_ellipsis() {
    let (px, stats) = render_text(&long_text_doc("ENDING", Some(2)));
    assert_eq!(ink_bands(&px), 2, "only two lines are drawn");
    assert_eq!(
        stats.text_truncation_ignored, 0,
        "drawn truncation is not counted"
    );
    assert_eq!(stats.text_system_fonts, 1);
    let (full, _) = render_text(&long_text_doc("DISABLED", Some(2)));
    assert!(ink_bands(&full) > 2, "without truncation the text runs on");
}

#[test]
fn max_lines_zero_or_negative_draws_one_line_without_panic() {
    for n in [0, -3] {
        let (px, stats) = render_text(&long_text_doc("ENDING", Some(n)));
        assert_eq!(ink_bands(&px), 1, "maxLines {n} is clamped to one line");
        assert_eq!(stats.text_truncation_ignored, 0);
    }
}
