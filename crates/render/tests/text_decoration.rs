//! Text decorations (strikethrough and underline) for authoritative stored rects,
//! instance scaling and overrides, post-edit fallback shaping, paint inheritance,
//! clipping, and approximation counters.
mod common;
use std::path::PathBuf;
use std::sync::Arc;

use common::*;
use figstudio_fig::edit::Txn;
use figstudio_fig::edit::text_runs::{TextStyleRunPatch, apply_text_range_style, commit_text_data};
use figstudio_fig::{Document, Guid, Node, Val};
use figstudio_render::color::AlphaColor;
use figstudio_render::kurbo::Affine;
use figstudio_render::{Renderer, Viewport, node_bounds};

fn open_fixture(name: &str) -> Document {
    Document::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures")
            .join(format!("{name}.fig")),
    )
    .unwrap()
}

fn rgba_paint(r: f64, g: f64, b: f64, a: f64, opacity: f64) -> Val {
    Val::Arr(vec![obj(&[
        ("type", Val::Str("SOLID".into())),
        ("visible", Val::Bool(true)),
        ("opacity", Val::Float(opacity)),
        (
            "color",
            obj(&[
                ("r", Val::Float(r)),
                ("g", Val::Float(g)),
                ("b", Val::Float(b)),
                ("a", Val::Float(a)),
            ]),
        ),
    ])])
}

fn dec_rect(x: f64, y: f64, w: f64, h: f64) -> Val {
    obj(&[
        ("x", Val::Float(x)),
        ("y", Val::Float(y)),
        ("w", Val::Float(w)),
        ("h", Val::Float(h)),
    ])
}

fn dec_group(style_id: i64, rects: Vec<Val>) -> Val {
    obj(&[("styleID", Val::Int(style_id)), ("rects", Val::Arr(rects))])
}

fn bar_group(style_id: i64, x: f64, y: f64, w: f64, h: f64) -> Val {
    dec_group(style_id, vec![dec_rect(x, y, w, h)])
}

fn ov(style_id: i64, dec: &'static str) -> Val {
    obj(&[
        ("styleID", Val::Int(style_id)),
        ("textDecoration", Val::Enum(dec)),
    ])
}

fn ov_styled(style_id: i64, dec: &'static str, style: &'static str) -> Val {
    obj(&[
        ("styleID", Val::Int(style_id)),
        ("textDecoration", Val::Enum(dec)),
        ("textDecorationStyle", Val::Enum(style)),
    ])
}

fn text_style_node(n: u32, dec: &'static str) -> Node {
    let mut s = node(n, 0, "STYLE");
    s.data.set("styleType", Val::Enum("TEXT"));
    s.data.set("textDecoration", Val::Enum(dec));
    s
}

fn hidden_symbol(n: u32, w: f64, h: f64) -> Node {
    let mut s = node(n, 1, "SYMBOL");
    s.data.set("size", size(w, h));
    s.data.set("visible", Val::Bool(false));
    s
}

/// Thin vertical pillar outline in em units (`x: 0.0..0.2`, `y: 0.0..0.8`, y-up) so the
/// horizontal gap between consecutive glyphs has no glyph ink.
fn push_pillar_blob(doc: &mut Document) -> i64 {
    let idx = doc.blobs.len() as i64;
    let mut cmds = Vec::new();
    for (cmd, x, y) in [
        (1, 0.0f32, 0.0f32),
        (2, 0.2, 0.0),
        (2, 0.2, 0.8),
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

fn pillar_glyphs(
    blob: i64,
    font_size: f64,
    baseline: f64,
    advance: f64,
    specs: &[(f64, Option<i64>)],
) -> Vec<Val> {
    specs
        .iter()
        .map(|&(x, fc)| {
            let mut g = obj(&[
                ("commandsBlob", Val::Int(blob)),
                ("fontSize", Val::Float(font_size)),
                ("position", size(x, baseline)),
                ("advance", Val::Float(advance)),
            ]);
            if let Some(first_char) = fc {
                g.set("firstCharacter", Val::Int(first_char));
            }
            g
        })
        .collect()
}

fn hack_font_name() -> Val {
    obj(&[
        ("family", Val::Str("Hack".into())),
        ("style", Val::Str("Regular".into())),
    ])
}

fn fallback_renderer() -> Renderer {
    let mut r = Renderer::new();
    r.add_font_data(Arc::new(epaint_default_fonts::HACK_REGULAR.to_vec()), 0);
    r
}

fn vp(width: u16, height: u16) -> Viewport {
    Viewport {
        width,
        height,
        transform: Affine::IDENTITY,
        background: None,
    }
}

struct TextBuilder(Node);

impl TextBuilder {
    fn new(n: u32, parent: u32, w: f64, h: f64, font_size: f64) -> Self {
        let mut t = node(n, parent, "TEXT");
        t.data.set("size", size(w, h));
        t.data.set("fontSize", Val::Float(font_size));
        Self(t)
    }
    fn at_y(mut self, y: f64) -> Self {
        self.0.data.set("transform", obj(&[("m12", Val::Float(y))]));
        self
    }
    fn fill(mut self, paints: Val) -> Self {
        self.0.data.set("fillPaints", paints);
        self
    }
    fn dec(mut self, dec: &'static str) -> Self {
        self.0.data.set("textDecoration", Val::Enum(dec));
        self
    }
    fn dec_style(mut self, style: &'static str) -> Self {
        self.0.data.set("textDecorationStyle", Val::Enum(style));
        self
    }
    fn dec_fill(mut self, paints: Val) -> Self {
        self.0.data.set("textDecorationFillPaints", paints);
        self
    }
    fn hack(mut self) -> Self {
        self.0.data.set("fontName", hack_font_name());
        self
    }
    fn text_style(mut self, style_ref: Val) -> Self {
        self.0.data.set("styleIdForText", style_ref);
        self
    }
    fn chars(mut self, chars: &str) -> Self {
        self.0
            .data
            .set("textData", obj(&[("characters", Val::Str(chars.into()))]));
        self
    }
    fn runs(mut self, chars: &str, char_ids: &[i64], overrides: Vec<Val>) -> Self {
        self.0.data.set(
            "textData",
            obj(&[
                ("characters", Val::Str(chars.into())),
                (
                    "characterStyleIDs",
                    Val::Arr(char_ids.iter().copied().map(Val::Int).collect()),
                ),
                ("styleOverrideTable", Val::Arr(overrides)),
            ]),
        );
        self
    }
    fn derived(mut self, glyphs: Vec<Val>, decs: Option<Vec<Val>>, trunc: Option<i64>) -> Self {
        let mut d = obj(&[("glyphs", Val::Arr(glyphs))]);
        if let Some(decs) = decs {
            d.set("decorations", Val::Arr(decs));
        }
        if let Some(t) = trunc {
            d.set("truncationStartIndex", Val::Int(t));
        }
        self.0.data.set("derivedTextData", d);
        self
    }
    fn set(mut self, key: &str, val: Val) -> Self {
        self.0.data.set(key, val);
        self
    }
    fn build(self) -> Node {
        self.0
    }
}

fn px_at(px: &[u8], w: u16, x: usize, y: usize) -> [u8; 4] {
    let i = (y * usize::from(w) + x) * 4;
    [px[i], px[i + 1], px[i + 2], px[i + 3]]
}

fn count_in_rect(
    px: &[u8],
    w: u16,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    pred: impl Fn([u8; 4]) -> bool,
) -> usize {
    let mut n = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            if pred(px_at(px, w, x, y)) {
                n += 1;
            }
        }
    }
    n
}

const G1: &[(f64, Option<i64>)] = &[(0.0, Some(0))];
const G2: &[(f64, Option<i64>)] = &[(0.0, Some(0)), (20.0, Some(1))];
const G3: &[(f64, Option<i64>)] = &[(0.0, Some(0)), (20.0, Some(1)), (40.0, Some(2))];
const G_TRUNC: &[(f64, Option<i64>)] = &[
    (0.0, Some(0)),
    (15.0, Some(1)),
    (30.0, None),
    (45.0, Some(3)),
    (60.0, Some(4)),
];

struct StoredDecCase {
    label: &'static str,
    node_dec: &'static str,
    node_dec_style: Option<&'static str>,
    local_style_dec: Option<&'static str>,
    chars: &'static str,
    char_ids: &'static [i64],
    overrides: Vec<Val>,
    glyphs: &'static [(f64, Option<i64>)],
    truncation_start: Option<i64>,
    decorations: Option<Vec<Val>>,
    expect_bar_xs: &'static [usize],
    expect_clear_x: Option<usize>,
    expected_approx: usize,
    check_replay: bool,
}

impl StoredDecCase {
    fn new(
        label: &'static str,
        node_dec: &'static str,
        chars: &'static str,
        char_ids: &'static [i64],
        overrides: Vec<Val>,
        decorations: Option<Vec<Val>>,
        expected_approx: usize,
    ) -> Self {
        Self {
            label,
            node_dec,
            node_dec_style: None,
            local_style_dec: None,
            chars,
            char_ids,
            overrides,
            glyphs: G2,
            truncation_start: None,
            decorations,
            expect_bar_xs: &[],
            expect_clear_x: None,
            expected_approx,
            check_replay: expected_approx > 0,
        }
    }
    fn glyphs(mut self, glyphs: &'static [(f64, Option<i64>)]) -> Self {
        self.glyphs = glyphs;
        self
    }
    fn bars(mut self, xs: &'static [usize]) -> Self {
        self.expect_bar_xs = xs;
        self
    }
    fn clear(mut self, x: usize) -> Self {
        self.expect_clear_x = Some(x);
        self
    }
    fn trunc(mut self, start: i64) -> Self {
        self.truncation_start = Some(start);
        self.glyphs = G_TRUNC;
        self
    }
    fn dec_style(mut self, style: &'static str) -> Self {
        self.node_dec_style = Some(style);
        self
    }
    fn local_style(mut self, dec: &'static str) -> Self {
        self.local_style_dec = Some(dec);
        self
    }
}

fn run_stored_dec_case(renderer: &mut Renderer, viewport: &Viewport, case: StoredDecCase) {
    let mut doc = document(vec![node(1, 0, "CANVAS")]);
    let blob = push_pillar_blob(&mut doc);
    let mut tb = TextBuilder::new(2, 1, 80.0, 30.0, 20.0)
        .fill(paint(0.0, 0.0, 1.0))
        .dec(case.node_dec)
        .runs(case.chars, case.char_ids, case.overrides)
        .derived(
            pillar_glyphs(blob, 20.0, 20.0, 0.5, case.glyphs),
            case.decorations,
            case.truncation_start,
        );
    if let Some(ds) = case.node_dec_style {
        tb = tb.dec_style(ds);
    }
    let mut nodes = vec![node(1, 0, "CANVAS")];
    if let Some(sdec) = case.local_style_dec {
        nodes.push(text_style_node(20, sdec));
        tb = tb.text_style(obj(&[("guid", id(20).to_val())]));
    }
    nodes.push(tb.build());
    doc.set_nodes(nodes).unwrap();

    let frame = renderer.render(&doc, id(1), viewport);
    let px = frame.pixmap.data_as_u8_slice();
    assert_eq!(
        frame.stats.text_stored_glyphs, 1,
        "{}: stored glyphs",
        case.label
    );
    for &x in case.expect_bar_xs {
        assert_eq!(
            px_at(px, viewport.width, x, 22),
            [0, 0, 255, 255],
            "{}: expected stored bar at x={x}",
            case.label
        );
    }
    if let Some(x) = case.expect_clear_x {
        assert_eq!(
            px_at(px, viewport.width, x, 22),
            [0, 0, 0, 0],
            "{}: expected clear pixel at x={x}",
            case.label
        );
    }
    assert_eq!(
        frame.stats.approximated_text_decorations, case.expected_approx,
        "{}: approximated_text_decorations",
        case.label
    );

    #[cfg(feature = "parallel")]
    if case.check_replay {
        let area = figstudio_render::kurbo::Rect::new(
            0.0,
            0.0,
            f64::from(viewport.width),
            f64::from(viewport.height),
        );
        let (rec, _) = renderer.record(&doc, id(1), viewport.transform, area, usize::MAX);
        let (replayed, _) = rec.unwrap().render(viewport).unwrap();
        assert_eq!(
            replayed.stats.approximated_text_decorations, case.expected_approx,
            "{}: replay lost approximated_text_decorations",
            case.label
        );
        assert_eq!(
            px,
            replayed.pixmap.data_as_u8_slice(),
            "{}: replay pixels",
            case.label
        );
    }
    #[cfg(not(feature = "parallel"))]
    let _ = case.check_replay;
}

#[test]
fn public_fixtures_render_stored_strikethrough_and_underline() {
    // 1. Public fixture `shaders.fig` node `1:12968`: 90%-alpha numeric "24" with stored
    // STRIKETHROUGH in `derivedTextData.decorations`.
    let shaders = open_fixture("shaders");
    let strike_id: Guid = "1:12968".parse().unwrap();
    let strike_bounds = node_bounds(&shaders, strike_id).unwrap();
    let scale = 4.0;
    let sw = (strike_bounds.width() * scale).ceil() as u16 + 4;
    let sh = (strike_bounds.height() * scale).ceil() as u16 + 4;
    let svp = Viewport {
        width: sw,
        height: sh,
        transform: Affine::scale(scale) * Affine::translate((-strike_bounds.x0, -strike_bounds.y0)),
        background: Some(AlphaColor::WHITE),
    };
    let mut r = Renderer::new();
    r.system_fonts = false;
    let direct = r.render(&shaders, strike_id, &svp);
    assert_eq!(direct.stats.text_stored_glyphs, 1);
    assert!(!direct.stats.to_string().contains("text decorations"));
    let spx = direct.pixmap.data_as_u8_slice();

    // Gap between '2' and '4' at node x ~= 6.0 (px 24), strikethrough y ~= 8.77 (px 34..37).
    let mut bar_min_r = u8::MAX;
    for y in 33..38 {
        for x in 23..26 {
            bar_min_r = bar_min_r.min(px_at(spx, sw, x, y)[0]);
        }
    }
    assert!(
        bar_min_r <= 45,
        "expected 90%-alpha strikethrough bar (~25 on white) in shaders.fig 1:12968 gap, got r={bar_min_r}"
    );
    // Above the bar in the same gap stays white.
    let gap_clear = count_in_rect(spx, sw, 23, 19, 26, 23, |p| p[0] < 245);
    assert_eq!(
        gap_clear, 0,
        "inter-digit gap outside strike band should stay white"
    );
    // Crossing uniformity: 90%-alpha black on white is ~25; double-composited crossings drop to ~2.
    let global_min_r = spx.as_chunks::<4>().0.iter().map(|p| p[0]).min().unwrap();
    assert!(
        global_min_r >= bar_min_r.saturating_sub(3),
        "translucent strikethrough crossing darkened: global_min_r={global_min_r}, bar_min_r={bar_min_r}"
    );

    #[cfg(feature = "parallel")]
    {
        let parallel = r.render_parallel(&shaders, strike_id, &svp);
        assert_eq!(spx, parallel.pixmap.data_as_u8_slice());
        let area = figstudio_render::kurbo::Rect::new(0.0, 0.0, f64::from(sw), f64::from(sh));
        let (rec, _) = r.record(&shaders, strike_id, svp.transform, area, usize::MAX);
        let (replayed, _) = rec.unwrap().render(&svp).unwrap();
        assert_eq!(spx, replayed.pixmap.data_as_u8_slice());
    }

    // 2. Public fixture `motion.fig` node `1:525`: stored UNDERLINE with skip-ink cutouts.
    let motion = open_fixture("motion");
    let ul_id: Guid = "1:525".parse().unwrap();
    let ul_bounds = node_bounds(&motion, ul_id).unwrap();
    let uw = ul_bounds.width().ceil() as u16 + 4;
    let uh = ul_bounds.height().ceil() as u16 + 4;
    let uvp = Viewport {
        width: uw,
        height: uh,
        transform: Affine::translate((-ul_bounds.x0, -ul_bounds.y0)),
        background: None,
    };
    let ul = r.render(&motion, ul_id, &uvp);
    assert_eq!(ul.stats.text_stored_glyphs, 1);
    assert!(!ul.stats.to_string().contains("text decorations"));
    let upx = ul.pixmap.data_as_u8_slice();
    let ul_ink = count_in_rect(upx, uw, 85, 77, 185, 82, |p| p[3] > 80);
    assert!(
        ul_ink > 100,
        "expected stored underline pixels in motion.fig 1:525, got {ul_ink}"
    );
    let skip_gap = count_in_rect(upx, uw, 67, 79, 72, 80, |p| p[3] > 200);
    assert_eq!(
        skip_gap, 0,
        "skip-ink gap from stored decorations must remain clear"
    );
}

#[test]
fn stored_decorations_paint_inheritance_utf16_clipping_and_stats() {
    let mut doc = document(vec![node(1, 0, "CANVAS")]);
    let blob = push_pillar_blob(&mut doc);
    let two_pillars = [(0.0, Some(0)), (30.0, Some(1))];

    // 1. Half-alpha stored bar crossing pillars inside a clipping frame (width 24).
    let mut clip_frame = node(2, 1, "FRAME");
    clip_frame.data.set("size", size(24.0, 24.0));
    clip_frame.data.set("frameMaskDisabled", Val::Bool(false));
    let clipped_text = TextBuilder::new(3, 2, 60.0, 24.0, 20.0)
        .dec("STRIKETHROUGH")
        .fill(rgba_paint(0.0, 0.0, 1.0, 1.0, 0.5))
        .chars("AB")
        .derived(
            pillar_glyphs(blob, 20.0, 20.0, 0.5, &two_pillars),
            Some(vec![bar_group(0, 0.0, 5.0, 40.0, 3.0)]),
            None,
        )
        .build();

    // 2. External library style (not in local tokens) with stale textDecoration: NONE still
    // renders authoritative stored decorations.
    let ext_text = TextBuilder::new(4, 1, 60.0, 24.0, 20.0)
        .at_y(30.0)
        .dec("NONE")
        .text_style(obj(&[("key", Val::Str("external-lib-key".into()))]))
        .fill(paint(0.0, 0.7, 0.0))
        .chars("AB")
        .derived(
            pillar_glyphs(blob, 20.0, 20.0, 0.5, &two_pillars),
            Some(vec![bar_group(0, 0.0, 8.0, 40.0, 3.0)]),
            None,
        )
        .build();

    // 3. UTF-16 scalar `firstCharacter` + explicit empty `textDecorationFillPaints: []` inherits
    // RED run fill rather than GREEN node decoration paint.
    let utf16_text = TextBuilder::new(5, 1, 90.0, 24.0, 20.0)
        .at_y(60.0)
        .fill(paint(0.0, 0.0, 1.0))
        .dec_fill(paint(0.0, 0.8, 0.0))
        .runs(
            "😀12",
            &[0, 0, 1, 1],
            vec![obj(&[
                ("styleID", Val::Int(1)),
                ("fillPaints", paint(1.0, 0.0, 0.0)),
                ("textDecoration", Val::Enum("STRIKETHROUGH")),
                ("textDecorationFillPaints", Val::Arr(vec![])),
            ])],
        )
        .derived(
            pillar_glyphs(
                blob,
                20.0,
                20.0,
                0.5,
                &[(0.0, Some(0)), (20.0, Some(1)), (40.0, Some(2))],
            ),
            Some(vec![bar_group(1, 20.0, 10.0, 30.0, 3.0)]),
            None,
        )
        .build();

    doc.set_nodes(vec![
        node(1, 0, "CANVAS"),
        clip_frame,
        clipped_text,
        ext_text,
        utf16_text,
    ])
    .unwrap();

    let mut r = Renderer::new();
    r.system_fonts = false;
    let viewport = vp(90, 90);
    let frame = r.render(&doc, id(1), &viewport);
    assert!(!frame.stats.to_string().contains("text decorations"));
    let px = frame.pixmap.data_as_u8_slice();

    // 1. Half-alpha crossing uniformity + clipping at x=24.
    let bar = px_at(px, 90, 12, 6);
    let crossing = px_at(px, 90, 2, 6);
    assert!(
        (115..=140).contains(&bar[3]),
        "half-alpha bar should draw once, got {bar:?}"
    );
    assert!(
        bar[3].abs_diff(crossing[3]) <= 2,
        "clipped translucent crossing darkened: bar={bar:?} crossing={crossing:?}"
    );
    assert_eq!(
        count_in_rect(px, 90, 25, 0, 60, 24, |p| p[3] > 0),
        0,
        "clipping frame must clip decorated text beyond x=24"
    );

    // 2. External library style stored decoration stays rendered.
    let ext_bar = px_at(px, 90, 16, 39);
    assert!(
        ext_bar[1] > 140 && ext_bar[3] > 200,
        "external library stored decoration was dropped: {ext_bar:?}"
    );

    // 3. UTF-16 scalar mapping & explicit empty [] override.
    let g0 = px_at(px, 90, 2, 70);
    let g1 = px_at(px, 90, 22, 70);
    let d1 = px_at(px, 90, 32, 71);
    assert!(
        g0[2] > 200 && g0[0] < 40,
        "glyph 0 should be blue, got {g0:?}"
    );
    assert!(
        g1[0] > 200 && g1[2] < 40,
        "glyph '1' (scalar 1 -> UTF-16 2 -> style 1) should be red, got {g1:?}"
    );
    assert!(
        d1[0] > 200 && d1[1] < 40 && d1[2] < 40,
        "explicit empty textDecorationFillPaints: [] must inherit red run fill, not green node paint, got {d1:?}"
    );

    // 4. Stats policy: stored glyphs missing stored decorations, and WAVY stored decorations,
    // are counted instead of silently approximated.
    let one_glyph = pillar_glyphs(blob, 20.0, 20.0, 0.5, &[(0.0, Some(0))]);
    let missing_dec = TextBuilder::new(6, 1, 60.0, 24.0, 20.0)
        .dec("STRIKETHROUGH")
        .fill(paint(0.2, 0.2, 0.2))
        .chars("AB")
        .derived(one_glyph.clone(), None, None)
        .build();
    let wavy_dec = TextBuilder::new(7, 1, 60.0, 24.0, 20.0)
        .dec("STRIKETHROUGH")
        .dec_style("WAVY")
        .fill(paint(0.2, 0.2, 0.2))
        .chars("AB")
        .derived(
            one_glyph,
            Some(vec![bar_group(0, 0.0, 10.0, 20.0, 2.0)]),
            None,
        )
        .build();
    doc.set_nodes(vec![node(1, 0, "CANVAS"), missing_dec, wavy_dec])
        .unwrap();
    let stats_frame = r.render(&doc, id(1), &viewport);
    assert_eq!(stats_frame.stats.approximated_text_decorations, 2);
    assert!(
        stats_frame
            .stats
            .to_string()
            .contains("2 text decorations approximated"),
        "expected 2 approximated text decorations in Stats, got: {}",
        stats_frame.stats
    );
}

#[test]
fn instance_overrides_and_uniform_scaling_on_stored_decorations() {
    let mut doc = document(vec![node(1, 0, "CANVAS")]);
    let blob = push_pillar_blob(&mut doc);
    let small_glyphs = pillar_glyphs(blob, 10.0, 10.0, 1.0, &[(0.0, Some(0)), (15.0, Some(1))]);

    // Components 1 & 2: direct STRIKETHROUGH and attached local TEXT style STRIKETHROUGH.
    let sym1 = hidden_symbol(2, 40.0, 20.0);
    let text1 = TextBuilder::new(3, 2, 40.0, 20.0, 10.0)
        .dec("STRIKETHROUGH")
        .fill(paint(0.0, 0.6, 0.0))
        .hack()
        .chars("1   1")
        .derived(
            small_glyphs.clone(),
            Some(vec![bar_group(0, 0.0, 6.0, 25.0, 2.0)]),
            None,
        )
        .build();
    let sym2 = hidden_symbol(4, 40.0, 20.0);
    let text2 = TextBuilder::new(5, 4, 40.0, 20.0, 10.0)
        .dec("NONE")
        .text_style(obj(&[("guid", id(20).to_val())]))
        .fill(paint(0.0, 0.6, 0.0))
        .hack()
        .chars("1   1")
        .derived(
            small_glyphs.clone(),
            Some(vec![bar_group(0, 0.0, 6.0, 25.0, 2.0)]),
            None,
        )
        .build();

    // Instance A (0, 0): explicit NONE removes bar, keeps stored glyphs.
    let inst_none_direct = instance(
        6,
        1,
        2,
        vec![patch(&[3], &[("textDecoration", Val::Enum("NONE"))])],
    );
    // Instance B (0, 25): explicit NONE detaching local TEXT style removes bar, keeps stored glyphs.
    let mut inst_none_styled = instance(
        7,
        1,
        4,
        vec![patch(&[5], &[("textDecoration", Val::Enum("NONE"))])],
    );
    inst_none_styled
        .data
        .set("transform", obj(&[("m12", Val::Float(25.0))]));
    // Instance C (40, 0): uniformScaleFactor: 2.0 scales stored decoration rect 2x.
    let mut inst_scaled = instance(8, 1, 2, vec![]);
    inst_scaled.data.set(
        "symbolData",
        obj(&[
            ("symbolID", id(2).to_val()),
            ("uniformScaleFactor", Val::Float(2.0)),
        ]),
    );
    inst_scaled.data.set("size", size(80.0, 40.0));
    inst_scaled
        .data
        .set("transform", obj(&[("m02", Val::Float(40.0))]));
    // Instance D (0, 50): fresh derivedSymbolData.derivedTextData draws fresh bar at y=2..4.
    let mut inst_fresh = instance(
        9,
        1,
        2,
        vec![patch(&[3], &[("textDecoration", Val::Enum("UNDERLINE"))])],
    );
    inst_fresh
        .data
        .set("transform", obj(&[("m12", Val::Float(50.0))]));
    inst_fresh.data.set(
        "derivedSymbolData",
        Val::Arr(vec![patch(
            &[3],
            &[(
                "derivedTextData",
                obj(&[
                    ("glyphs", Val::Arr(small_glyphs)),
                    (
                        "decorations",
                        Val::Arr(vec![bar_group(0, 0.0, 2.0, 25.0, 2.0)]),
                    ),
                ]),
            )],
        )]),
    );

    doc.set_nodes(vec![
        node(1, 0, "CANVAS"),
        text_style_node(20, "STRIKETHROUGH"),
        sym1,
        text1,
        sym2,
        text2,
        inst_none_direct,
        inst_none_styled,
        inst_scaled,
        inst_fresh,
    ])
    .unwrap();

    let mut r = Renderer::new();
    r.system_fonts = false;
    let frame = r.render(&doc, id(1), &vp(120, 80));
    assert_eq!(frame.stats.text_stored_glyphs, 4);
    assert_eq!(frame.stats.text_system_fonts, 0);
    let px = frame.pixmap.data_as_u8_slice();

    // Instance A & B: pillars stay drawn, stale bars removed.
    assert!(
        count_in_rect(px, 120, 0, 2, 2, 10, |p| p[3] > 200) > 8,
        "explicit NONE override must preserve stored custom-font pillar glyphs"
    );
    assert_eq!(
        count_in_rect(px, 120, 5, 4, 13, 10, |p| p[3] > 0),
        0,
        "explicit NONE override must suppress stale stored decoration"
    );
    assert!(
        count_in_rect(px, 120, 0, 27, 2, 35, |p| p[3] > 200) > 8,
        "explicit NONE detaching local TEXT style must preserve stored glyphs"
    );
    assert_eq!(
        count_in_rect(px, 120, 5, 29, 13, 35, |p| p[3] > 0),
        0,
        "explicit NONE detaching local TEXT style must suppress stale decoration"
    );

    // Instance C (scale 2x): (0, 6, 25, 2) -> (40..90, 12..16).
    let scaled_bar = count_in_rect(px, 120, 48, 12, 66, 16, |p| p[1] > 100 && p[3] > 200);
    assert!(
        scaled_bar >= 60,
        "uniformScaleFactor must scale stored decoration rects, got {scaled_bar}"
    );
    assert_eq!(
        count_in_rect(px, 120, 48, 6, 66, 9, |p| p[3] > 0),
        0,
        "unscaled decoration coordinates must not be drawn"
    );

    // Instance D: fresh derived bar at y=52..54, old y=56..59 empty.
    assert!(
        count_in_rect(px, 120, 5, 52, 13, 54, |p| p[3] > 200) >= 12,
        "fresh derivedSymbolData.derivedTextData must preserve fresh stored decorations"
    );
    assert_eq!(
        count_in_rect(px, 120, 5, 56, 13, 59, |p| p[3] > 0),
        0,
        "old component decoration position must not remain after fresh derived override"
    );

    // Decoration-only overrides (NONE -> UNDERLINE and UNDERLINE -> STRIKETHROUGH) without fresh
    // derivedTextData keep stored custom-font glyphs even when a matching font is loaded, drop
    // stale underline rects, count in approximated_text_decorations, and match record/replay.
    let big_glyphs = pillar_glyphs(blob, 20.0, 20.0, 1.0, &[(0.0, Some(0)), (20.0, Some(1))]);
    let text_plain = TextBuilder::new(3, 2, 80.0, 24.0, 20.0)
        .dec("NONE")
        .fill(paint(0.0, 0.6, 0.0))
        .hack()
        .chars("1   1")
        .derived(big_glyphs.clone(), None, None)
        .build();
    let inst_add = instance(
        4,
        1,
        2,
        vec![patch(&[3], &[("textDecoration", Val::Enum("UNDERLINE"))])],
    );
    let text_ul = TextBuilder::new(6, 5, 80.0, 24.0, 20.0)
        .dec("UNDERLINE")
        .fill(paint(0.0, 0.6, 0.0))
        .hack()
        .chars("1   1")
        .derived(
            big_glyphs,
            Some(vec![bar_group(0, 0.0, 21.0, 30.0, 2.0)]),
            None,
        )
        .build();
    let mut inst_change = instance(
        7,
        1,
        5,
        vec![patch(
            &[6],
            &[("textDecoration", Val::Enum("STRIKETHROUGH"))],
        )],
    );
    inst_change
        .data
        .set("transform", obj(&[("m12", Val::Float(30.0))]));
    doc.set_nodes(vec![
        node(1, 0, "CANVAS"),
        hidden_symbol(2, 80.0, 24.0),
        text_plain,
        inst_add,
        hidden_symbol(5, 80.0, 24.0),
        text_ul,
        inst_change,
    ])
    .unwrap();
    let ov_vp = vp(80, 60);
    for (with_fonts, mut r) in [(false, Renderer::new()), (true, fallback_renderer())] {
        r.system_fonts = with_fonts;
        let frame = r.render(&doc, id(1), &ov_vp);
        assert_eq!(frame.stats.text_missing, 0, "with_fonts={with_fonts}");
        assert_eq!(frame.stats.text_system_fonts, 0, "with_fonts={with_fonts}");
        assert_eq!(frame.stats.text_stored_glyphs, 2, "with_fonts={with_fonts}");
        assert_eq!(
            frame.stats.approximated_text_decorations, 2,
            "with_fonts={with_fonts}"
        );
        let px = frame.pixmap.data_as_u8_slice();
        assert!(
            count_in_rect(px, 80, 0, 4, 4, 20, |p| p[1] > 100 && p[3] > 200) >= 40,
            "NONE -> UNDERLINE override must preserve stored glyphs (with_fonts={with_fonts})"
        );
        assert!(
            count_in_rect(px, 80, 0, 34, 4, 50, |p| p[1] > 100 && p[3] > 200) >= 40,
            "UNDERLINE -> STRIKETHROUGH override must preserve stored glyphs (with_fonts={with_fonts})"
        );
        assert_eq!(
            count_in_rect(px, 80, 6, 51, 18, 53, |p| p[3] > 0),
            0,
            "stale stored underline must not remain after STRIKETHROUGH override"
        );

        #[cfg(feature = "parallel")]
        {
            let area = figstudio_render::kurbo::Rect::new(0.0, 0.0, 80.0, 60.0);
            let (rec, _) = r.record(&doc, id(1), ov_vp.transform, area, usize::MAX);
            let (replayed, _) = rec.unwrap().render(&ov_vp).unwrap();
            assert_eq!(replayed.stats.text_missing, 0);
            assert_eq!(replayed.stats.text_stored_glyphs, 2);
            assert_eq!(replayed.stats.approximated_text_decorations, 2);
            assert_eq!(px, replayed.pixmap.data_as_u8_slice());
        }
    }

    // Instance E: non-NONE override on instance without stored glyphs renders via fallback shaping.
    let text_no_stored = TextBuilder::new(3, 2, 120.0, 36.0, 24.0)
        .dec("NONE")
        .fill(paint(0.0, 0.6, 0.0))
        .hack()
        .chars("1   1")
        .build();
    let inst_fallback = instance(
        10,
        1,
        2,
        vec![patch(
            &[3],
            &[("textDecoration", Val::Enum("STRIKETHROUGH"))],
        )],
    );
    doc.set_nodes(vec![
        node(1, 0, "CANVAS"),
        hidden_symbol(2, 120.0, 36.0),
        text_no_stored,
        inst_fallback,
    ])
    .unwrap();
    let mut rf = fallback_renderer();
    let add_frame = rf.render(&doc, id(1), &vp(120, 40));
    assert_eq!(add_frame.stats.text_system_fonts, 1);
    assert!(
        count_in_rect(
            add_frame.pixmap.data_as_u8_slice(),
            120,
            20,
            8,
            52,
            21,
            |p| p[3] > 80
        ) > 20,
        "non-NONE override without stored glyphs must render via fallback shaping"
    );
}

#[test]
fn edited_text_and_fallback_shaping_decorations_and_precedence() {
    // 1. Real edit path: stored-glyph TEXT edited via `apply_text_range_style` +
    // `commit_text_data` clears `derivedTextData` and renders via fallback shaping.
    let mut edit_doc = document(vec![node(1, 0, "CANVAS")]);
    let blob = push_pillar_blob(&mut edit_doc);
    let edited = TextBuilder::new(2, 1, 220.0, 36.0, 24.0)
        .fill(paint(0.4, 0.4, 0.4))
        .hack()
        .chars("1   1   1")
        .derived(
            pillar_glyphs(blob, 24.0, 20.0, 0.6, &[(0.0, Some(0))]),
            None,
            None,
        )
        .build();
    edit_doc
        .set_nodes(vec![node(1, 0, "CANVAS"), edited])
        .unwrap();

    let before_td = edit_doc
        .node(id(2))
        .unwrap()
        .data
        .get("textData")
        .unwrap()
        .clone();
    let new_td = apply_text_range_style(
        &before_td,
        0,
        5,
        &TextStyleRunPatch {
            fill_hex: Some("#ff0000".into()),
            text_decoration: Some("STRIKETHROUGH".into()),
            ..TextStyleRunPatch::default()
        },
    )
    .unwrap();
    let mut txn = Txn::new("strikethrough run");
    commit_text_data(&edit_doc, &mut txn, id(2), new_td).unwrap();
    edit_doc.apply_txn(&txn).unwrap();
    assert!(
        edit_doc
            .node(id(2))
            .unwrap()
            .data
            .get("derivedTextData")
            .is_none(),
        "real text edit must clear derivedTextData"
    );

    let mut r = fallback_renderer();
    let edit_frame = r.render(&edit_doc, id(1), &vp(220, 40));
    assert_eq!(edit_frame.stats.text_system_fonts, 1);
    let epx = edit_frame.pixmap.data_as_u8_slice();
    assert!(
        count_in_rect(epx, 220, 20, 8, 52, 21, |p| p[0] > 180 && p[3] > 80) > 20,
        "edited run 0..5 must render red strikethrough bar"
    );
    assert_eq!(
        count_in_rect(epx, 220, 78, 8, 110, 21, |p| p[3] > 20),
        0,
        "unedited suffix run 5..9 must stay clear"
    );

    // 2. Fallback shaping cases: local TEXT style precedence over stale cached NONE, explicit
    // underline_offset = 0, NONE hole override, tracked adjacent decorated runs (letterSpacing),
    // DOTTED Stats count, and 90-degree rotation.
    let base = |n: u32, y: f64| {
        TextBuilder::new(n, 1, 260.0, 36.0, 24.0)
            .at_y(y)
            .fill(paint(0.5, 0.5, 0.5))
            .hack()
            .chars("1   1")
    };

    let styled = base(2, 0.0)
        .dec("NONE")
        .text_style(obj(&[("guid", id(30).to_val())]))
        .build();
    let ul_zero = base(3, 40.0)
        .dec("UNDERLINE")
        .set(
            "textUnderlineOffset",
            obj(&[("units", Val::Enum("PIXELS")), ("value", Val::Float(0.0))]),
        )
        .build();
    let ul_default = base(4, 80.0).dec("UNDERLINE").build();
    let hole = base(5, 120.0)
        .dec("STRIKETHROUGH")
        .runs(
            "1   1   1   1",
            &[0, 0, 0, 0, 0, 1, 1, 1, 0, 0, 0, 0, 0],
            vec![ov(1, "NONE")],
        )
        .build();
    let tracked = base(6, 160.0)
        .set(
            "letterSpacing",
            obj(&[("units", Val::Enum("PIXELS")), ("value", Val::Float(12.0))]),
        )
        .runs(
            "11",
            &[1, 2],
            vec![
                obj(&[
                    ("styleID", Val::Int(1)),
                    ("fillPaints", paint(1.0, 0.0, 0.0)),
                    ("textDecoration", Val::Enum("STRIKETHROUGH")),
                ]),
                obj(&[
                    ("styleID", Val::Int(2)),
                    ("fillPaints", paint(0.0, 0.0, 1.0)),
                    ("textDecoration", Val::Enum("STRIKETHROUGH")),
                ]),
            ],
        )
        .build();
    let dotted = base(7, 200.0)
        .dec("STRIKETHROUGH")
        .dec_style("DOTTED")
        .build();
    let rotated = base(8, 0.0)
        .set("size", size(100.0, 36.0))
        .dec("STRIKETHROUGH")
        .set(
            "transform",
            obj(&[
                ("m00", Val::Float(0.0)),
                ("m01", Val::Float(-1.0)),
                ("m02", Val::Float(230.0)),
                ("m10", Val::Float(1.0)),
                ("m11", Val::Float(0.0)),
                ("m12", Val::Float(5.0)),
            ]),
        )
        .build();

    let doc = document(vec![
        node(1, 0, "CANVAS"),
        text_style_node(30, "STRIKETHROUGH"),
        styled,
        ul_zero,
        ul_default,
        hole,
        tracked,
        dotted,
        rotated,
    ]);
    let viewport = vp(260, 240);
    let frame = r.render(&doc, id(1), &viewport);
    assert_eq!(frame.stats.approximated_text_decorations, 1);
    assert!(
        frame
            .stats
            .to_string()
            .contains("1 text decorations approximated"),
        "DOTTED fallback decoration must be counted in Stats, got: {}",
        frame.stats
    );
    let px = frame.pixmap.data_as_u8_slice();

    assert!(
        count_in_rect(px, 260, 20, 8, 52, 21, |p| p[3] > 80) > 20,
        "attached local TEXT style must override stale cached textDecoration: NONE"
    );
    let first_bar_row = |y_base: usize| -> usize {
        (0..34)
            .find(|&dy| {
                count_in_rect(px, 260, 20, y_base + dy, 52, y_base + dy + 1, |p| p[3] > 80) > 20
            })
            .expect("underline bar row")
    };
    let (zero_row, def_row) = (first_bar_row(40), first_bar_row(80));
    assert!(
        zero_row + 2 <= def_row,
        "explicit 0 px underline offset ({zero_row}) must sit higher than default ({def_row})"
    );
    assert!(count_in_rect(px, 260, 20, 128, 52, 141, |p| p[3] > 80) > 20);
    assert_eq!(count_in_rect(px, 260, 78, 128, 110, 141, |p| p[3] > 20), 0);
    assert!(count_in_rect(px, 260, 136, 128, 168, 141, |p| p[3] > 80) > 20);
    assert!(
        count_in_rect(px, 260, 16, 168, 24, 181, |p| p[0] > 180 && p[3] > 80) >= 8,
        "tracked letterSpacing between adjacent decorated runs must not leave a crack"
    );
    assert!(
        count_in_rect(px, 260, 209, 25, 222, 57, |p| p[3] > 80) > 20,
        "rotated text must rotate its strikethrough bar into page coordinates"
    );

    #[cfg(feature = "parallel")]
    {
        let par = r.render_parallel(&doc, id(1), &viewport);
        assert_eq!(px, par.pixmap.data_as_u8_slice());
    }
}

#[test]
fn run_only_fill_paints_render_without_decoration_geometry() {
    let mut doc = document(vec![node(1, 0, "CANVAS")]);
    let blob = push_pillar_blob(&mut doc);
    let two_glyphs = pillar_glyphs(blob, 20.0, 20.0, 0.5, &[(0.0, Some(0)), (20.0, Some(1))]);
    let red_blue_runs = vec![
        obj(&[
            ("styleID", Val::Int(1)),
            ("fillPaints", paint(1.0, 0.0, 0.0)),
        ]),
        obj(&[
            ("styleID", Val::Int(2)),
            ("fillPaints", paint(0.0, 0.0, 1.0)),
        ]),
    ];

    // 1. Instance with empty node fillPaints and cleared decorations keeps red run-only glyphs.
    let master_text = TextBuilder::new(3, 2, 80.0, 24.0, 20.0)
        .dec("UNDERLINE")
        .fill(Val::Arr(vec![]))
        .runs(
            "AB",
            &[1, 1],
            vec![obj(&[
                ("styleID", Val::Int(1)),
                ("fillPaints", paint(1.0, 0.0, 0.0)),
            ])],
        )
        .derived(
            two_glyphs.clone(),
            Some(vec![bar_group(1, 0.0, 21.0, 24.0, 2.0)]),
            None,
        )
        .build();
    let inst = instance(
        4,
        1,
        2,
        vec![patch(
            &[3],
            &[("textDecoration", Val::Enum("STRIKETHROUGH"))],
        )],
    );

    // 2. Undecorated stored-glyph TEXT with empty node fillPaints draws red/blue run fills.
    let undecorated_stored = TextBuilder::new(5, 1, 80.0, 24.0, 20.0)
        .at_y(30.0)
        .fill(Val::Arr(vec![]))
        .runs("AB", &[1, 2], red_blue_runs.clone())
        .derived(two_glyphs, None, None)
        .build();

    // 3. Shadowed undecorated stored-glyph TEXT with run fill override counts shadow approximation.
    let mut shadowed = undecorated_stored.clone();
    shadowed.id = id(6);
    shadowed.data.set("guid", id(6).to_val());
    shadowed
        .data
        .set("transform", obj(&[("m12", Val::Float(60.0))]));
    shadowed.data.set("fillPaints", paint(0.0, 0.0, 0.0));
    shadowed.data.set(
        "effects",
        Val::Arr(vec![obj(&[
            ("type", Val::Str("DROP_SHADOW".into())),
            ("visible", Val::Bool(true)),
            ("offset", size(4.0, 4.0)),
            ("radius", Val::Float(0.0)),
            (
                "color",
                obj(&[
                    ("r", Val::Float(0.0)),
                    ("g", Val::Float(0.0)),
                    ("b", Val::Float(0.0)),
                    ("a", Val::Float(0.5)),
                ]),
            ),
        ])]),
    );

    doc.set_nodes(vec![
        node(1, 0, "CANVAS"),
        hidden_symbol(2, 80.0, 24.0),
        master_text,
        inst,
        undecorated_stored,
        shadowed,
    ])
    .unwrap();

    let mut r = Renderer::new();
    r.system_fonts = false;
    let frame = r.render(&doc, id(1), &vp(80, 90));
    assert_eq!(frame.stats.text_stored_glyphs, 3);
    assert_eq!(frame.stats.approximated_text_decorations, 1);
    assert_eq!(frame.stats.approximated_effects, 1);
    let px = frame.pixmap.data_as_u8_slice();

    let inst_g = px_at(px, 80, 2, 10);
    assert!(
        inst_g[0] > 200 && inst_g[2] < 40 && inst_g[3] > 200,
        "instance with cleared decorations must keep red run fill, got {inst_g:?}"
    );
    let g_red = px_at(px, 80, 2, 40);
    let g_blue = px_at(px, 80, 22, 40);
    assert!(
        g_red[0] > 200 && g_red[2] < 40 && g_red[3] > 200,
        "undecorated stored run 1 must render red, got {g_red:?}"
    );
    assert!(
        g_blue[2] > 200 && g_blue[0] < 40 && g_blue[3] > 200,
        "undecorated stored run 2 must render blue, got {g_blue:?}"
    );

    // 4. Fallback shaping: undecorated TEXT with empty node fillPaints draws red/blue run fills.
    let fallback_text = TextBuilder::new(7, 1, 120.0, 36.0, 24.0)
        .fill(Val::Arr(vec![]))
        .hack()
        .runs("1   1", &[1, 0, 0, 0, 2], red_blue_runs)
        .build();
    doc.set_nodes(vec![node(1, 0, "CANVAS"), fallback_text])
        .unwrap();
    let mut rf = fallback_renderer();
    let fframe = rf.render(&doc, id(1), &vp(120, 40));
    assert_eq!(fframe.stats.text_system_fonts, 1);
    assert_eq!(fframe.stats.approximated_text_decorations, 0);
    let fpx = fframe.pixmap.data_as_u8_slice();
    assert!(
        count_in_rect(fpx, 120, 0, 0, 20, 36, |p| p[0] > 200
            && p[2] < 40
            && p[3] > 200)
            > 10,
        "fallback undecorated run 1 must render red"
    );
    assert!(
        count_in_rect(fpx, 120, 50, 0, 85, 36, |p| p[2] > 200
            && p[0] < 40
            && p[3] > 200)
            > 10,
        "fallback undecorated run 2 must render blue"
    );
}

#[test]
fn partially_missing_stored_decoration_groups_are_counted() {
    let mut renderer = Renderer::new();
    renderer.system_fonts = false;
    let viewport = vp(80, 30);
    let bar = |sid: i64| bar_group(sid, 2.0, 21.0, 12.0, 2.0);
    let bar_at = |sid: i64, x: f64| bar_group(sid, x, 21.0, 12.0, 2.0);
    let case = |label, dec, chars, ids, ovs, decs| {
        StoredDecCase::new(label, dec, chars, ids, ovs, decs, 1)
    };

    let cases = [
        // (a1)/(a2) Base 0 or override 1 missing when the other is stored.
        case(
            "base-0-missing-when-override-1-stored",
            "UNDERLINE",
            "AB",
            &[0, 1],
            vec![ov(1, "STRIKETHROUGH")],
            Some(vec![bar(1)]),
        )
        .bars(&[8]),
        case(
            "override-1-missing-when-base-0-stored",
            "UNDERLINE",
            "AB",
            &[0, 1],
            vec![ov(1, "STRIKETHROUGH")],
            Some(vec![bar(0)]),
        )
        .bars(&[8]),
        // (b)/(b2) Override 2 missing on NONE node (ASCII and UTF-16 surrogate pair).
        case(
            "override-2-missing-when-override-1-stored",
            "NONE",
            "AB",
            &[1, 2],
            vec![ov(1, "UNDERLINE"), ov(2, "STRIKETHROUGH")],
            Some(vec![bar(1)]),
        )
        .bars(&[8]),
        case(
            "utf16-override-2-missing-when-override-1-stored",
            "NONE",
            "😀AB",
            &[0, 0, 1, 2],
            vec![ov(1, "UNDERLINE"), ov(2, "STRIKETHROUGH")],
            Some(vec![bar(1)]),
        )
        .glyphs(G3)
        .bars(&[8]),
        // (e1)/(e2) Unsupported DOUBLE decoration at node or override level with stored rects.
        case(
            "unsupported-node-decoration-with-stored-rect",
            "DOUBLE",
            "AB",
            &[],
            vec![],
            Some(vec![bar(0)]),
        )
        .bars(&[8]),
        case(
            "unsupported-override-decoration-with-stored-rects",
            "UNDERLINE",
            "AB",
            &[0, 1],
            vec![ov(1, "DOUBLE")],
            Some(vec![bar(0), bar(1)]),
        )
        .bars(&[8]),
        // (t) Truncated text with visible missing override style 1.
        case(
            "truncated-visible-override-1-missing",
            "UNDERLINE",
            "AB CD",
            &[0, 1, 0, 2, 2],
            vec![ov(1, "STRIKETHROUGH"), ov(2, "UNDERLINE")],
            Some(vec![bar(0)]),
        )
        .trunc(3)
        .bars(&[8]),
        // (s) Attached local TEXT style requests UNDERLINE on base 0 (stale cached NONE).
        case(
            "local-text-style-base-0-missing",
            "NONE",
            "AB",
            &[0, 1],
            vec![ov(1, "STRIKETHROUGH")],
            Some(vec![bar(1)]),
        )
        .local_style("UNDERLINE")
        .bars(&[8]),
        // Unusable stored rects: zero-width, empty rects, and mixed usable + zero/NaN.
        case(
            "zero-width-stored-rect",
            "UNDERLINE",
            "AB",
            &[],
            vec![],
            Some(vec![dec_group(0, vec![dec_rect(2.0, 21.0, 0.0, 2.0)])]),
        )
        .glyphs(G1)
        .clear(8),
        case(
            "empty-stored-rects",
            "STRIKETHROUGH",
            "AB",
            &[],
            vec![],
            Some(vec![dec_group(0, vec![])]),
        )
        .glyphs(G1)
        .clear(8),
        case(
            "mixed-usable-and-unusable-rects",
            "UNDERLINE",
            "AB",
            &[],
            vec![],
            Some(vec![dec_group(
                0,
                vec![
                    dec_rect(2.0, 21.0, 12.0, 2.0),
                    dec_rect(2.0, 25.0, 0.0, 2.0),
                    dec_rect(2.0, 29.0, f64::NAN, 2.0),
                ],
            )]),
        )
        .glyphs(G1)
        .bars(&[8])
        .clear(24),
        // Two empty/missing-rects groups on one node count once while style 0 draws.
        case(
            "multiple-empty-or-missing-rects-groups-count-once",
            "UNDERLINE",
            "ABC",
            &[0, 1, 2],
            vec![ov(1, "STRIKETHROUGH"), ov(2, "STRIKETHROUGH")],
            Some(vec![
                dec_group(1, vec![]),
                bar_at(0, 0.0),
                obj(&[("styleID", Val::Int(2))]),
            ]),
        )
        .glyphs(G1)
        .bars(&[8])
        .clear(24),
        // Duplicate styleID 1 (WAVY first, SOLID second): first entry wins -> approximated.
        case(
            "duplicate-style-id-wavy-first-wins",
            "NONE",
            "ABC",
            &[0, 1, 2],
            vec![
                ov_styled(1, "UNDERLINE", "WAVY"),
                ov_styled(1, "UNDERLINE", "SOLID"),
                ov_styled(2, "STRIKETHROUGH", "SOLID"),
            ],
            Some(vec![bar_at(1, 2.0), bar_at(2, 22.0)]),
        )
        .glyphs(G3)
        .bars(&[8, 28]),
        // Absent derivedTextData.decorations with decorated overrides triggers lazy map build.
        case(
            "absent-decorations-with-decorated-overrides",
            "NONE",
            "ABC",
            &[0, 1, 2],
            vec![
                ov_styled(0, "UNDERLINE", "WAVY"),
                ov_styled(1, "UNDERLINE", "SOLID"),
                ov_styled(1, "UNDERLINE", "WAVY"),
                ov_styled(2, "STRIKETHROUGH", "SOLID"),
            ],
            None,
        )
        .glyphs(G3)
        .clear(8),
    ];

    for c in cases {
        run_stored_dec_case(&mut renderer, &viewport, c);
    }
}

#[test]
fn complete_and_inactive_multi_style_decorations_are_not_counted() {
    let mut renderer = Renderer::new();
    renderer.system_fonts = false;
    let viewport = vp(80, 30);
    let bar_at = |sid: i64, x: f64| bar_group(sid, x, 21.0, 12.0, 2.0);
    let case = |label, dec, chars, ids, ovs, decs| {
        StoredDecCase::new(label, dec, chars, ids, ovs, decs, 0)
    };

    let cases = [
        // (f1)/(f2) All active decorated styles present (ASCII and UTF-16).
        case(
            "all-active-styles-present",
            "UNDERLINE",
            "AB",
            &[0, 1],
            vec![ov(1, "STRIKETHROUGH")],
            Some(vec![bar_at(0, 2.0), bar_at(1, 22.0)]),
        )
        .bars(&[8, 28]),
        case(
            "utf16-all-active-overrides-present",
            "NONE",
            "😀AB",
            &[0, 0, 1, 2],
            vec![ov(1, "UNDERLINE"), ov(2, "STRIKETHROUGH")],
            Some(vec![bar_at(1, 2.0), bar_at(2, 22.0)]),
        )
        .glyphs(G3)
        .bars(&[8, 28]),
        // (c) Explicit NONE override needs no bar.
        case(
            "explicit-none-override-needs-no-bar",
            "UNDERLINE",
            "AB",
            &[0, 1],
            vec![ov(1, "NONE")],
            Some(vec![bar_at(0, 2.0)]),
        )
        .bars(&[8]),
        // (d1)/(d2)/(d3) Unused styleOverrideTable entries never count.
        case(
            "unused-table-entry-with-drawn-base-0",
            "UNDERLINE",
            "AB",
            &[0, 0],
            vec![ov(2, "UNDERLINE")],
            Some(vec![bar_at(0, 2.0)]),
        )
        .bars(&[8]),
        case(
            "unused-table-entry-without-decorations",
            "NONE",
            "AB",
            &[0, 0],
            vec![ov(2, "UNDERLINE")],
            Some(vec![]),
        ),
        case(
            "unused-table-entry-with-stale-empty-group",
            "NONE",
            "AB",
            &[0, 0],
            vec![ov(2, "UNDERLINE")],
            Some(vec![dec_group(2, vec![])]),
        ),
        // (t-neg) Truncated-away decorated style after truncationStartIndex needs no bar.
        case(
            "truncated-away-decorated-style",
            "UNDERLINE",
            "AB CD",
            &[0, 0, 0, 1, 1],
            vec![ov(1, "STRIKETHROUGH")],
            Some(vec![bar_at(0, 2.0)]),
        )
        .trunc(3)
        .bars(&[8]),
        // (ws-neg) Base style 0 only on trailing space and newline; visible chars use style 1.
        case(
            "newline-and-trailing-space-only-base-style",
            "UNDERLINE",
            "A \nB",
            &[1, 0, 0, 1],
            vec![ov(1, "UNDERLINE")],
            Some(vec![bar_at(1, 2.0)]),
        )
        .glyphs(&[(0.0, Some(0)), (20.0, Some(3))])
        .bars(&[8]),
        // (none-wavy-neg) & plain NONE with zero-width rect do not count.
        case(
            "none-with-leftover-wavy-and-zero-width-rect",
            "NONE",
            "AB",
            &[],
            vec![],
            Some(vec![dec_group(0, vec![dec_rect(2.0, 21.0, 0.0, 2.0)])]),
        )
        .dec_style("WAVY"),
        case(
            "none-with-zero-width-rect",
            "NONE",
            "AB",
            &[],
            vec![],
            Some(vec![dec_group(0, vec![dec_rect(2.0, 21.0, 0.0, 2.0)])]),
        )
        .glyphs(G1),
        // Empty/missing-rects groups on NONE-overridden styles do not count while style 0 draws.
        case(
            "empty-or-missing-rects-groups-on-none-overrides",
            "UNDERLINE",
            "ABC",
            &[0, 1, 2],
            vec![ov(1, "NONE"), ov(2, "NONE")],
            Some(vec![
                dec_group(1, vec![]),
                bar_at(0, 0.0),
                obj(&[("styleID", Val::Int(2))]),
            ]),
        )
        .glyphs(G1)
        .bars(&[8])
        .clear(24),
        // Duplicate styleID 1 (SOLID first, WAVY second) + ignored styleID 0 + missing styleID.
        case(
            "duplicate-style-id-solid-first-ignores-zero-and-missing-id",
            "NONE",
            "ABC",
            &[0, 1, 2],
            vec![
                ov_styled(0, "UNDERLINE", "WAVY"),
                obj(&[
                    ("textDecoration", Val::Enum("UNDERLINE")),
                    ("textDecorationStyle", Val::Enum("WAVY")),
                ]),
                ov_styled(1, "UNDERLINE", "SOLID"),
                ov_styled(1, "UNDERLINE", "WAVY"),
                ov_styled(2, "STRIKETHROUGH", "SOLID"),
            ],
            Some(vec![bar_at(1, 2.0), bar_at(2, 22.0)]),
        )
        .glyphs(G3)
        .bars(&[8, 28]),
        // Absent derivedTextData.decorations with non-decoration override stays exact.
        case(
            "absent-decorations-with-non-decoration-override",
            "NONE",
            "ABC",
            &[0, 1, 2],
            vec![obj(&[
                ("styleID", Val::Int(1)),
                ("fontSize", Val::Float(24.0)),
            ])],
            None,
        )
        .glyphs(G3),
    ];

    for c in cases {
        run_stored_dec_case(&mut renderer, &viewport, c);
    }
}
