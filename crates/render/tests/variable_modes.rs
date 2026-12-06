//! A variable mode set on a page or a frame reaches everything below it, including a layer
//! drawn on its own (a selection, an export) and a layer inside an instance.
mod common;
use common::*;
use figstudio_fig::resolve::InstancePath;
use figstudio_fig::{Document, Guid, Node, Val};
use figstudio_render::{Renderer, Viewport};
use std::sync::Arc;
use vello_cpu::kurbo::Affine;

const SET: u32 = 300;
const VARIABLE: u32 = 100;
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const RED: [u8; 4] = [255, 0, 0, 255];

fn colour(r: f64, g: f64, b: f64) -> Val {
    obj(&[(
        "value",
        obj(&[(
            "colorValue",
            obj(&[
                ("r", Val::Float(r)),
                ("g", Val::Float(g)),
                ("b", Val::Float(b)),
                ("a", Val::Float(1.0)),
            ]),
        )]),
    )])
}

/// Mode 301 (the collection's first, so its default) is green, 302 blue and 303 red.
fn tokens() -> Vec<Node> {
    let mut variable = node(VARIABLE, 0, "VARIABLE");
    variable.parent = None;
    variable
        .data
        .set("variableSetID", obj(&[("guid", id(SET).to_val())]));
    let values = [
        (301, colour(0.0, 1.0, 0.0)),
        (302, colour(0.0, 0.0, 1.0)),
        (303, colour(1.0, 0.0, 0.0)),
    ]
    .into_iter()
    .map(|(mode, value)| {
        let mut entry = obj(&[("variableData", value)]);
        entry.set("modeID", id(mode).to_val());
        entry
    })
    .collect();
    variable
        .data
        .set("variableDataValues", obj(&[("entries", Val::Arr(values))]));
    let mut set = node(SET, 0, "VARIABLE_SET");
    set.parent = None;
    set.data.set(
        "variableSetModes",
        Val::Arr(
            [301, 302, 303]
                .into_iter()
                .enumerate()
                .map(|(i, mode)| {
                    obj(&[
                        ("id", id(mode).to_val()),
                        ("sortPosition", Val::Str(format!("{i}"))),
                    ])
                })
                .collect(),
        ),
    );
    vec![variable, set]
}

/// `node` explicitly in `mode` of the collection.
fn in_mode(mut node: Node, mode: u32) -> Node {
    let entry = obj(&[
        ("variableSetID", obj(&[("guid", id(SET).to_val())])),
        ("variableModeID", id(mode).to_val()),
    ]);
    node.data.set(
        "variableModeBySetMap",
        obj(&[("entries", Val::Arr(vec![entry]))]),
    );
    node
}

/// A 20 x 20 rectangle at the origin of `parent`, filled by the variable.
fn bound_rectangle(n: u32, parent: u32) -> Node {
    let mut r = node(n, parent, "RECTANGLE");
    r.data.set("size", size(20.0, 20.0));
    let mut paints = paint(1.0, 1.0, 1.0);
    if let Val::Arr(p) = &mut paints {
        let alias = obj(&[("guid", id(VARIABLE).to_val())]);
        p[0].set("colorVar", obj(&[("value", obj(&[("alias", alias)]))]));
    }
    r.data.set("fillPaints", paints);
    r
}

fn viewport() -> Viewport {
    Viewport {
        width: 80,
        height: 80,
        transform: Affine::IDENTITY,
        background: None,
    }
}

fn top_left(frame: figstudio_render::Frame) -> [u8; 4] {
    let px = frame.pixmap.data_as_u8_slice();
    pixel(px, 10, 10).try_into().unwrap()
}

fn drawn(doc: &Document, root: u32) -> [u8; 4] {
    let mut renderer = Renderer::new();
    renderer.system_fonts = false;
    top_left(renderer.render(doc, id(root), &viewport()))
}

fn build(nodes: Vec<Node>) -> Document {
    document([nodes, tokens()].concat())
}

#[test]
fn a_mode_set_on_a_page_applies_to_its_layers() {
    let page = |mode: Option<u32>| {
        let canvas = node(1, 0, "CANVAS");
        let canvas = mode.map_or(canvas.clone(), |m| in_mode(canvas, m));
        build(vec![canvas, bound_rectangle(2, 1)])
    };
    assert_eq!(
        drawn(&page(None), 1),
        GREEN,
        "the default mode without one set"
    );
    assert_eq!(drawn(&page(Some(302)), 1), BLUE, "the page's mode");
}

#[test]
fn a_layer_drawn_alone_keeps_the_modes_of_the_frames_and_page_above_it() {
    // Page in red, frame in blue, group untouched: the nearest explicit mode wins.
    let doc = build(vec![
        in_mode(node(1, 0, "CANVAS"), 303),
        in_mode(node(3, 1, "FRAME"), 302),
        node(4, 3, "GROUP"),
        bound_rectangle(2, 4),
    ]);
    assert_eq!(
        drawn(&doc, 1),
        BLUE,
        "inside the page, as the page shows it"
    );
    assert_eq!(drawn(&doc, 2), BLUE, "the layer alone");
    // Only the page sets a mode: the layer alone follows it too.
    let doc = build(vec![
        in_mode(node(1, 0, "CANVAS"), 303),
        node(3, 1, "FRAME"),
        bound_rectangle(2, 3),
    ]);
    assert_eq!(
        drawn(&doc, 2),
        RED,
        "the page's mode reaches a layer drawn alone"
    );
}

#[test]
fn a_node_inside_an_instance_keeps_the_modes_of_the_frame_the_instance_sits_in() {
    let mut symbol = node(5, 1, "SYMBOL");
    symbol
        .data
        .set("transform", obj(&[("m02", Val::Float(40.0))]));
    let doc = build(vec![
        node(1, 0, "CANVAS"),
        in_mode(node(3, 1, "FRAME"), 302),
        instance(4, 3, 5, vec![]),
        symbol,
        bound_rectangle(6, 5),
    ]);
    assert_eq!(drawn(&doc, 3), BLUE, "the frame as the page shows it");
    let path = InstancePath::new(vec![id(4), id(6)]).unwrap();
    let mut renderer = Renderer::new();
    renderer.system_fonts = false;
    let alone = top_left(renderer.render_path(&doc, &path, &viewport()));
    assert_eq!(alone, BLUE, "the node alone, inside its instance");
}

fn drawn_path(doc: &Document, ids: &[u32]) -> [u8; 4] {
    let path = InstancePath::new(ids.iter().copied().map(id).collect()).unwrap();
    let mut renderer = Renderer::new();
    renderer.system_fonts = false;
    top_left(renderer.render_path(doc, &path, &viewport()))
}

fn mode_map(mode: Option<u32>) -> Val {
    let entries = mode
        .map(|mode| {
            obj(&[
                ("variableSetID", obj(&[("guid", id(SET).to_val())])),
                ("variableModeID", id(mode).to_val()),
            ])
        })
        .into_iter()
        .collect();
    obj(&[("entries", Val::Arr(entries))])
}

#[test]
fn a_node_inside_an_instance_uses_overridden_ancestor_variable_modes() {
    // 1. Set override on intermediate frame inside component.
    let mut symbol = node(5, 1, "SYMBOL");
    symbol
        .data
        .set("transform", obj(&[("m02", Val::Float(40.0))]));
    let set_doc = build(vec![
        node(1, 0, "CANVAS"),
        instance(
            4,
            1,
            5,
            vec![patch(
                &[7],
                &[("variableModeBySetMap", mode_map(Some(302)))],
            )],
        ),
        symbol.clone(),
        node(7, 5, "FRAME"),
        bound_rectangle(6, 7),
    ]);
    assert_eq!(drawn(&set_doc, 1), BLUE, "set override on page");
    assert_eq!(drawn(&set_doc, 4), BLUE, "set override on instance");
    assert_eq!(
        drawn_path(&set_doc, &[4, 6]),
        BLUE,
        "set override on focused instance path"
    );

    // 2. Clear-to-inherit override ({ entries: [] }) lets outer page mode win over master frame.
    let clear_doc = build(vec![
        in_mode(node(1, 0, "CANVAS"), 302),
        instance(
            4,
            1,
            5,
            vec![patch(&[7], &[("variableModeBySetMap", mode_map(None))])],
        ),
        symbol.clone(),
        in_mode(node(7, 5, "FRAME"), 303),
        bound_rectangle(6, 7),
    ]);
    assert_eq!(drawn(&clear_doc, 1), BLUE, "clear override on page");
    assert_eq!(drawn(&clear_doc, 4), BLUE, "clear override on instance");
    assert_eq!(
        drawn_path(&clear_doc, &[4, 6]),
        BLUE,
        "clear override on focused instance path"
    );

    // 3. Replace override changes master frame mode (Red -> Green).
    let replace_doc = build(vec![
        in_mode(node(1, 0, "CANVAS"), 302),
        instance(
            4,
            1,
            5,
            vec![patch(
                &[7],
                &[("variableModeBySetMap", mode_map(Some(301)))],
            )],
        ),
        symbol.clone(),
        in_mode(node(7, 5, "FRAME"), 303),
        bound_rectangle(6, 7),
    ]);
    assert_eq!(drawn(&replace_doc, 1), GREEN, "replace override on page");
    assert_eq!(
        drawn(&replace_doc, 4),
        GREEN,
        "replace override on instance"
    );
    assert_eq!(
        drawn_path(&replace_doc, &[4, 6]),
        GREEN,
        "replace override on focused instance path"
    );

    // 4. Nested instance override with overriddenSymbolID swap.
    let mut inner_default = node(8, 1, "SYMBOL");
    inner_default
        .data
        .set("transform", obj(&[("m02", Val::Float(80.0))]));
    let mut inner_swapped = node(9, 1, "SYMBOL");
    inner_swapped
        .data
        .set("transform", obj(&[("m02", Val::Float(120.0))]));
    let nested_doc = build(vec![
        node(1, 0, "CANVAS"),
        instance(
            4,
            1,
            5,
            vec![
                patch(
                    &[7],
                    &[
                        ("overriddenSymbolID", id(9).to_val()),
                        ("variableModeBySetMap", mode_map(Some(302))),
                    ],
                ),
                patch(&[7, 10], &[("variableModeBySetMap", mode_map(Some(303)))]),
            ],
        ),
        symbol,
        instance(7, 5, 8, vec![]),
        inner_default,
        inner_swapped,
        node(10, 9, "FRAME"),
        bound_rectangle(6, 10),
    ]);
    assert_eq!(drawn(&nested_doc, 1), RED, "nested swap override on page");
    assert_eq!(
        drawn(&nested_doc, 4),
        RED,
        "nested swap override on outer instance"
    );
    assert_eq!(
        drawn_path(&nested_doc, &[4, 7, 6]),
        RED,
        "nested swap override on focused instance path"
    );

    // Nested instance mode itself (without overriding inner frame 10).
    let nested_instance_mode_doc = build(vec![
        node(1, 0, "CANVAS"),
        instance(
            4,
            1,
            5,
            vec![patch(
                &[7],
                &[
                    ("overriddenSymbolID", id(9).to_val()),
                    ("variableModeBySetMap", mode_map(Some(302))),
                ],
            )],
        ),
        {
            let mut s = node(5, 1, "SYMBOL");
            s.data.set("transform", obj(&[("m02", Val::Float(40.0))]));
            s
        },
        instance(7, 5, 8, vec![]),
        {
            let mut s = node(8, 1, "SYMBOL");
            s.data.set("transform", obj(&[("m02", Val::Float(80.0))]));
            s
        },
        {
            let mut s = node(9, 1, "SYMBOL");
            s.data.set("transform", obj(&[("m02", Val::Float(120.0))]));
            s
        },
        node(10, 9, "FRAME"),
        bound_rectangle(6, 10),
    ]);
    assert_eq!(
        drawn(&nested_instance_mode_doc, 1),
        BLUE,
        "nested instance mode override on page"
    );
    assert_eq!(
        drawn_path(&nested_instance_mode_doc, &[4, 7, 6]),
        BLUE,
        "nested instance mode override on focused instance path"
    );
}

const BLACK: [u8; 4] = [0, 0, 0, 255];

fn bound_paint(r: f64, g: f64, b: f64, var_id: u32) -> Val {
    let mut paints = paint(r, g, b);
    if let Val::Arr(p) = &mut paints {
        let alias = obj(&[("guid", id(var_id).to_val())]);
        p[0].set("colorVar", obj(&[("value", obj(&[("alias", alias)]))]));
    }
    paints
}

fn push_square_blob(doc: &mut Document) -> i64 {
    let idx = doc.blobs.len() as i64;
    let mut cmds = Vec::new();
    for (cmd, x, y) in [
        (1u8, 0.0f32, 0.0f32),
        (2, 0.8, 0.0),
        (2, 0.8, 0.8),
        (2, 0.0, 0.8),
    ] {
        cmds.push(cmd);
        cmds.extend(x.to_le_bytes());
        cmds.extend(y.to_le_bytes());
    }
    cmds.push(0);
    doc.blobs.push(cmds);
    idx
}

fn square_glyph(blob: i64, x: f64, first_char: i64) -> Val {
    obj(&[
        ("commandsBlob", Val::Int(blob)),
        ("fontSize", Val::Float(20.0)),
        ("position", size(x, 20.0)),
        ("firstCharacter", Val::Int(first_char)),
    ])
}

fn dec_rect(x: f64, y: f64, w: f64, h: f64) -> Val {
    obj(&[
        ("x", Val::Float(x)),
        ("y", Val::Float(y)),
        ("w", Val::Float(w)),
        ("h", Val::Float(h)),
    ])
}

fn fill_style(n: u32, paints: Val) -> Node {
    let mut s = node(n, 0, "RECTANGLE");
    s.parent = None;
    s.data.set("styleType", Val::Str("FILL".into()));
    s.data.set("fillPaints", paints);
    s
}

fn render_frame(doc: &Document, root: u32) -> figstudio_render::Frame {
    let mut renderer = Renderer::new();
    renderer.system_fonts = false;
    let frame = renderer.render(doc, id(root), &viewport());
    #[cfg(feature = "parallel")]
    {
        let vp = viewport();
        let parallel = renderer.render_parallel(doc, id(root), &vp);
        assert_eq!(frame.stats, parallel.stats, "parallel stats parity");
        assert_eq!(
            frame.pixmap.data_as_u8_slice(),
            parallel.pixmap.data_as_u8_slice(),
            "parallel pixel parity"
        );
    }
    frame
}

fn px(frame: &figstudio_render::Frame, x: usize, y: usize) -> [u8; 4] {
    pixel(frame.pixmap.data_as_u8_slice(), x, y)
        .try_into()
        .unwrap()
}

#[test]
fn text_decoration_fill_paints_resolve_bound_color_variables_and_count_unresolved() {
    let build_doc = |mode: Option<u32>, dec_paints: Val| {
        let mut doc = build(vec![node(1, 0, "CANVAS")]);
        let blob = push_square_blob(&mut doc);
        let canvas = node(1, 0, "CANVAS");
        let canvas = mode.map_or(canvas.clone(), |m| in_mode(canvas, m));
        let mut text = node(2, 1, "TEXT");
        text.data.set("size", size(80.0, 40.0));
        text.data.set("fontSize", Val::Float(20.0));
        text.data.set("fillPaints", paint(0.0, 0.0, 0.0));
        text.data.set("textDecoration", Val::Enum("UNDERLINE"));
        text.data.set("textDecorationFillPaints", dec_paints);
        text.data
            .set("textData", obj(&[("characters", Val::Str("A".into()))]));
        text.data.set(
            "derivedTextData",
            obj(&[
                ("glyphs", Val::Arr(vec![square_glyph(blob, 0.0, 0)])),
                (
                    "decorations",
                    Val::Arr(vec![obj(&[
                        ("styleID", Val::Int(0)),
                        ("rects", Val::Arr(vec![dec_rect(0.0, 26.0, 16.0, 8.0)])),
                    ])]),
                ),
            ]),
        );
        let mut nodes = vec![canvas, text];
        nodes.extend(tokens());
        doc.set_nodes(nodes).unwrap();
        doc
    };

    // Active mode resolution on node-level textDecorationFillPaints (stale cached white).
    let default_frame = render_frame(&build_doc(None, bound_paint(1.0, 1.0, 1.0, VARIABLE)), 1);
    assert_eq!(px(&default_frame, 8, 12), BLACK, "glyph stays black");
    assert_eq!(
        px(&default_frame, 8, 30),
        GREEN,
        "textDecorationFillPaints uses default variable mode"
    );
    assert_eq!(default_frame.stats.approximated_paints, 0);

    let blue_frame = render_frame(
        &build_doc(Some(302), bound_paint(1.0, 1.0, 1.0, VARIABLE)),
        1,
    );
    assert_eq!(
        px(&blue_frame, 8, 30),
        BLUE,
        "textDecorationFillPaints follows active page variable mode"
    );
    assert_eq!(blue_frame.stats.approximated_paints, 0);

    // Unresolved colorVar alias on textDecorationFillPaints keeps cached color and counts in Stats.
    let unresolved = render_frame(&build_doc(Some(302), bound_paint(1.0, 0.0, 0.0, 999)), 1);
    assert_eq!(
        px(&unresolved, 8, 30),
        RED,
        "unresolved textDecorationFillPaints falls back to cached color"
    );
    assert_eq!(
        unresolved.stats.approximated_paints, 1,
        "unresolved colorVar on textDecorationFillPaints must count in approximated_paints"
    );
}

#[test]
fn text_style_override_table_resolves_variables_and_counts_unresolved() {
    let build_doc = |mode: Option<u32>, run1_var: u32, run2_var: u32, cached: (f64, f64, f64)| {
        let mut doc = build(vec![node(1, 0, "CANVAS")]);
        let blob = push_square_blob(&mut doc);
        let canvas = node(1, 0, "CANVAS");
        let canvas = mode.map_or(canvas.clone(), |m| in_mode(canvas, m));
        let mut text = node(2, 1, "TEXT");
        text.data.set("size", size(80.0, 40.0));
        text.data.set("fontSize", Val::Float(20.0));
        text.data.set("fillPaints", paint(0.0, 0.0, 0.0));
        text.data.set("textDecoration", Val::Enum("NONE"));
        text.data.set(
            "textData",
            obj(&[
                ("characters", Val::Str("ABC".into())),
                (
                    "characterStyleIDs",
                    Val::Arr(vec![Val::Int(0), Val::Int(1), Val::Int(2)]),
                ),
                (
                    "styleOverrideTable",
                    Val::Arr(vec![
                        obj(&[
                            ("styleID", Val::Int(1)),
                            (
                                "fillPaints",
                                bound_paint(cached.0, cached.1, cached.2, run1_var),
                            ),
                        ]),
                        obj(&[
                            ("styleID", Val::Int(2)),
                            ("textDecoration", Val::Enum("UNDERLINE")),
                            (
                                "textDecorationFillPaints",
                                bound_paint(cached.0, cached.1, cached.2, run2_var),
                            ),
                        ]),
                    ]),
                ),
            ]),
        );
        text.data.set(
            "derivedTextData",
            obj(&[
                (
                    "glyphs",
                    Val::Arr(vec![
                        square_glyph(blob, 0.0, 0),
                        square_glyph(blob, 24.0, 1),
                        square_glyph(blob, 48.0, 2),
                    ]),
                ),
                (
                    "decorations",
                    Val::Arr(vec![obj(&[
                        ("styleID", Val::Int(2)),
                        ("rects", Val::Arr(vec![dec_rect(48.0, 26.0, 16.0, 8.0)])),
                    ])]),
                ),
            ]),
        );
        let mut nodes = vec![canvas, text];
        nodes.extend(tokens());
        doc.set_nodes(nodes).unwrap();
        doc
    };

    // Active mode resolution on run fillPaints and run textDecorationFillPaints.
    let blue = render_frame(
        &build_doc(Some(302), VARIABLE, VARIABLE, (1.0, 1.0, 1.0)),
        1,
    );
    assert_eq!(px(&blue, 8, 12), BLACK, "base run 0 stays black");
    assert_eq!(
        px(&blue, 32, 12),
        BLUE,
        "run 1 fillPaints resolves colorVar in active mode"
    );
    assert_eq!(px(&blue, 56, 12), BLACK, "run 2 glyph inherits node fill");
    assert_eq!(
        px(&blue, 56, 30),
        BLUE,
        "run 2 textDecorationFillPaints resolves colorVar in active mode"
    );
    assert_eq!(blue.stats.approximated_paints, 0);

    let default_mode = render_frame(&build_doc(None, VARIABLE, VARIABLE, (1.0, 1.0, 1.0)), 1);
    assert_eq!(px(&default_mode, 32, 12), GREEN, "run 1 default mode");
    assert_eq!(px(&default_mode, 56, 30), GREEN, "run 2 default mode");
    assert_eq!(default_mode.stats.approximated_paints, 0);

    // Unresolved colorVar aliases in both fillPaints and textDecorationFillPaints count in Stats.
    let unresolved = render_frame(&build_doc(Some(302), 998, 999, (1.0, 0.0, 0.0)), 1);
    assert_eq!(
        px(&unresolved, 32, 12),
        RED,
        "unresolved run fillPaints keeps cached color"
    );
    assert_eq!(
        px(&unresolved, 56, 30),
        RED,
        "unresolved run textDecorationFillPaints keeps cached color"
    );
    assert_eq!(
        unresolved.stats.approximated_paints, 2,
        "both unresolved run colorVars must count in approximated_paints"
    );

    // Fallback system-font layout without derivedTextData also resolves run colorVar in active mode.
    let mut fallback_text = node(2, 1, "TEXT");
    fallback_text.data.set("size", size(80.0, 40.0));
    fallback_text.data.set("fontSize", Val::Float(28.0));
    fallback_text.data.set(
        "fontName",
        obj(&[
            ("family", Val::Str("Hack".into())),
            ("style", Val::Str("Regular".into())),
        ]),
    );
    fallback_text.data.set("fillPaints", paint(0.0, 0.0, 0.0));
    fallback_text.data.set(
        "textData",
        obj(&[
            ("characters", Val::Str("MM".into())),
            (
                "characterStyleIDs",
                Val::Arr(vec![Val::Int(0), Val::Int(1)]),
            ),
            (
                "styleOverrideTable",
                Val::Arr(vec![obj(&[
                    ("styleID", Val::Int(1)),
                    ("fillPaints", bound_paint(1.0, 1.0, 1.0, VARIABLE)),
                ])]),
            ),
        ]),
    );
    let fallback_doc = build(vec![in_mode(node(1, 0, "CANVAS"), 302), fallback_text]);
    let mut fallback_renderer = Renderer::new();
    fallback_renderer.add_font_data(Arc::new(epaint_default_fonts::HACK_REGULAR.to_vec()), 0);
    let fallback_frame = fallback_renderer.render(&fallback_doc, id(1), &viewport());
    assert_eq!(fallback_frame.stats.text_system_fonts, 1);
    assert_eq!(fallback_frame.stats.approximated_paints, 0);
    let blue_glyph_pixels = fallback_frame
        .pixmap
        .data()
        .iter()
        .filter(|p| p.b > 200 && p.r < 40 && p.g < 40 && p.a > 200)
        .count();
    assert!(
        blue_glyph_pixels > 20,
        "fallback text run must render active mode blue, got {blue_glyph_pixels} px"
    );
}

#[test]
fn text_style_override_table_resolves_fill_styles_and_legacy_inherit_fill_style_id() {
    // Part 1: Document with NO colorVar at all — pure styleIdForFill and legacy inheritFillStyleID.
    let mut doc = document(vec![node(1, 0, "CANVAS")]);
    let blob = push_square_blob(&mut doc);
    let mut text = node(2, 1, "TEXT");
    text.data.set("size", size(80.0, 40.0));
    text.data.set("fontSize", Val::Float(20.0));
    text.data.set("fillPaints", paint(0.0, 0.0, 0.0));
    text.data
        .set("textDecorationFillPaints", paint(1.0, 0.0, 0.0));
    text.data.set(
        "textData",
        obj(&[
            ("characters", Val::Str("ABC".into())),
            (
                "characterStyleIDs",
                Val::Arr(vec![Val::Int(0), Val::Int(1), Val::Int(2)]),
            ),
            (
                "styleOverrideTable",
                Val::Arr(vec![
                    // Run 1: modern styleIdForFill with NO cached fillPaints field at all, plus
                    // explicit empty textDecorationFillPaints so its underline inherits style 50.
                    obj(&[
                        ("styleID", Val::Int(1)),
                        ("styleIdForFill", obj(&[("guid", id(50).to_val())])),
                        ("textDecoration", Val::Enum("UNDERLINE")),
                        ("textDecorationFillPaints", Val::Arr(vec![])),
                    ]),
                    // Run 2: legacy inheritFillStyleID (bare Guid) overriding stale cached red.
                    obj(&[
                        ("styleID", Val::Int(2)),
                        ("inheritFillStyleID", id(51).to_val()),
                        ("fillPaints", paint(1.0, 0.0, 0.0)),
                    ]),
                ]),
            ),
        ]),
    );
    text.data.set(
        "derivedTextData",
        obj(&[
            (
                "glyphs",
                Val::Arr(vec![
                    square_glyph(blob, 0.0, 0),
                    square_glyph(blob, 24.0, 1),
                    square_glyph(blob, 48.0, 2),
                ]),
            ),
            (
                "decorations",
                Val::Arr(vec![obj(&[
                    ("styleID", Val::Int(1)),
                    ("rects", Val::Arr(vec![dec_rect(24.0, 26.0, 16.0, 8.0)])),
                ])]),
            ),
        ]),
    );
    // Detached modern styleIdForFill alongside legacy inheritFillStyleID must keep cached red.
    let mut detached = node(3, 1, "RECTANGLE");
    detached.data.set("size", size(16.0, 16.0));
    detached
        .data
        .set("transform", obj(&[("m12", Val::Float(44.0))]));
    detached.data.set("fillPaints", paint(1.0, 0.0, 0.0));
    detached.data.set(
        "styleIdForFill",
        obj(&[("guid", Guid(u32::MAX, u32::MAX).to_val())]),
    );
    detached.data.set("inheritFillStyleID", id(51).to_val());
    doc.set_nodes(vec![
        node(1, 0, "CANVAS"),
        text,
        detached,
        fill_style(50, paint(0.0, 1.0, 0.0)),
        fill_style(51, paint(0.0, 0.0, 1.0)),
    ])
    .unwrap();

    let styled_frame = render_frame(&doc, 1);
    assert_eq!(px(&styled_frame, 8, 12), BLACK, "run 0 stays black");
    assert_eq!(
        px(&styled_frame, 32, 12),
        GREEN,
        "run 1 resolves styleIdForFill without cached fillPaints"
    );
    assert_eq!(
        px(&styled_frame, 32, 30),
        GREEN,
        "run 1 underline with explicit [] textDecorationFillPaints inherits resolved styleIdForFill"
    );
    assert_eq!(
        px(&styled_frame, 56, 12),
        BLUE,
        "run 2 resolves legacy inheritFillStyleID over stale cached fillPaints"
    );
    assert_eq!(
        px(&styled_frame, 8, 52),
        RED,
        "detached modern styleIdForFill must not fall back to stale inheritFillStyleID"
    );
    assert_eq!(styled_frame.stats.approximated_paints, 0);

    // Part 2: Standalone document whose ONLY paint reference is legacy inheritFillStyleID.
    let mut legacy_rect = node(2, 1, "RECTANGLE");
    legacy_rect.data.set("size", size(20.0, 20.0));
    legacy_rect.data.set("fillPaints", paint(1.0, 0.0, 0.0));
    legacy_rect.data.set("inheritFillStyleID", id(51).to_val());
    let legacy_doc = document(vec![
        node(1, 0, "CANVAS"),
        legacy_rect,
        fill_style(51, paint(0.0, 0.0, 1.0)),
    ]);
    assert_eq!(
        px(&render_frame(&legacy_doc, 1), 10, 10),
        BLUE,
        "standalone legacy inheritFillStyleID activates Variables and replaces stale fillPaints"
    );

    // Part 3: Run styleIdForFill pointing to a FILL style whose own paint has a bound colorVar
    // (both resolved in active mode and unresolved counted in Stats).
    let mut var_style_doc = build(vec![node(1, 0, "CANVAS")]);
    let vblob = push_square_blob(&mut var_style_doc);
    let mut vtext = node(2, 1, "TEXT");
    vtext.data.set("size", size(80.0, 40.0));
    vtext.data.set("fontSize", Val::Float(20.0));
    vtext.data.set("fillPaints", paint(0.0, 0.0, 0.0));
    vtext.data.set(
        "textData",
        obj(&[
            ("characters", Val::Str("ABC".into())),
            (
                "characterStyleIDs",
                Val::Arr(vec![Val::Int(0), Val::Int(1), Val::Int(2)]),
            ),
            (
                "styleOverrideTable",
                Val::Arr(vec![
                    obj(&[
                        ("styleID", Val::Int(1)),
                        ("styleIdForFill", obj(&[("guid", id(52).to_val())])),
                    ]),
                    obj(&[
                        ("styleID", Val::Int(2)),
                        ("inheritFillStyleID", id(53).to_val()),
                    ]),
                ]),
            ),
        ]),
    );
    vtext.data.set(
        "derivedTextData",
        obj(&[(
            "glyphs",
            Val::Arr(vec![
                square_glyph(vblob, 0.0, 0),
                square_glyph(vblob, 24.0, 1),
                square_glyph(vblob, 48.0, 2),
            ]),
        )]),
    );
    let mut vnodes = vec![
        in_mode(node(1, 0, "CANVAS"), 302),
        vtext,
        fill_style(52, bound_paint(1.0, 1.0, 1.0, VARIABLE)),
        fill_style(53, bound_paint(1.0, 0.0, 0.0, 999)),
    ];
    vnodes.extend(tokens());
    var_style_doc.set_nodes(vnodes).unwrap();

    let vframe = render_frame(&var_style_doc, 1);
    assert_eq!(
        px(&vframe, 32, 12),
        BLUE,
        "run styleIdForFill resolves bound colorVar inside style in active mode"
    );
    assert_eq!(
        px(&vframe, 56, 12),
        RED,
        "run inheritFillStyleID with unresolved style colorVar keeps style cached color"
    );
    assert_eq!(
        vframe.stats.approximated_paints, 1,
        "unresolved colorVar inside run-referenced style must count in approximated_paints"
    );
}
