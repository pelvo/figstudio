//! Stroke join, cap, dash pattern and per-side border weights (KNOWN-GAPS A11).
mod common;
use common::*;
use figstudio_fig::{Document, Val};

/// A 40x40 frame at (20,20) with a red stroke and no stored stroke geometry.
fn frame(weight: f64, align: &str, fields: &[(&str, Val)]) -> figstudio_fig::Node {
    framed(1, weight, align, fields)
}

fn framed(parent: u32, weight: f64, align: &str, fields: &[(&str, Val)]) -> figstudio_fig::Node {
    let mut frame = node(2, parent, "FRAME");
    frame.data.set(
        "transform",
        obj(&[("m02", Val::Float(20.0)), ("m12", Val::Float(20.0))]),
    );
    frame.data.set("strokePaints", paint(1.0, 0.0, 0.0));
    frame.data.set("strokeWeight", Val::Float(weight));
    frame.data.set("strokeAlign", Val::Str(align.into()));
    for (k, v) in fields {
        frame.data.set(k, v.clone());
    }
    frame
}

fn render(frame: figstudio_fig::Node) -> Vec<u8> {
    pixels(&document(vec![node(1, 0, "CANVAS"), frame]))
}

fn red(px: &[u8], x: usize, y: usize) -> bool {
    pixel(px, x, y) == [255, 0, 0, 255]
}

fn text(s: &str) -> Val {
    Val::Str(s.into())
}

fn dashed(cap: &str) -> Vec<u8> {
    let dash = Val::Arr(vec![Val::Float(4.0), Val::Float(4.0)]);
    render(frame(
        2.0,
        "CENTER",
        &[("dashPattern", dash), ("strokeCap", text(cap))],
    ))
}

/// Red pixels on the top edge's centre row, away from the corners.
fn top_edge_red(px: &[u8]) -> usize {
    (24..56).filter(|x| red(px, *x, 20)).count()
}

#[test]
fn a_stretched_brush_uses_its_taper_and_scatter_leaves_gaps() {
    use figstudio_fig::edit::geometry::{PathCmd::*, encode_path_commands, make_path_entry};
    let mut line = node(2, 1, "LINE");
    line.data.set(
        "transform",
        obj(&[("m02", Val::Float(10.)), ("m12", Val::Float(30.))]),
    );
    line.data.set("size", size(60., 0.));
    line.data.set("strokePaints", paint(1., 0., 0.));
    line.data.set("strokeWeight", Val::Float(12.));
    line.data.set("strokeBrushGuid", id(3).to_val());
    let mut brush = node(3, 0, "BRUSH");
    brush.data.set("brushType", text("STRETCH"));
    brush.data.set("size", size(12., 12.));
    let mut doc = document(vec![node(1, 0, "CANVAS"), line, brush]);
    let index = doc.blobs.len();
    doc.blobs.push(encode_path_commands(&[
        MoveTo(0., 0.),
        LineTo(12., 6.),
        LineTo(0., 12.),
        Close,
    ]));
    doc.nodes[2].data.set(
        "fillGeometry",
        Val::Arr(vec![make_path_entry(index, false)]),
    );
    let px = pixels(&doc);
    assert!(red(&px, 14, 26));
    assert_eq!(pixel(&px, 64, 26)[3], 0, "the tip narrows");
    doc.nodes[2].data.set("brushType", text("SCATTER"));
    doc.nodes[2]
        .data
        .set("scatterStrokeSettings", obj(&[("gap", Val::Float(1.))]));
    let px = pixels(&doc);
    assert!(red(&px, 12, 30));
    assert_eq!(pixel(&px, 28, 30)[3], 0, "gap between stamps");
    assert!(red(&px, 36, 30));
}

#[test]
fn bound_brush_is_counted_as_an_approximation() {
    let mut line = node(2, 1, "LINE");
    line.data.set("size", size(40.0, 0.0));
    line.data.set("strokePaints", paint(1.0, 0.0, 0.0));
    line.data.set("strokeWeight", Val::Float(4.0));
    line.data.set("strokeBrushGuid", id(3).to_val());
    let doc = document(vec![node(1, 0, "CANVAS"), line]);
    let mut renderer = figstudio_render::Renderer::new();
    renderer.system_fonts = false;
    let frame = renderer.render(
        &doc,
        id(1),
        &figstudio_render::Viewport {
            width: 80,
            height: 80,
            transform: vello_cpu::kurbo::Affine::IDENTITY,
            background: None,
        },
    );
    assert_eq!(frame.stats.approximated_strokes, 1);
}

#[test]
fn miter_joins_keep_the_outer_corner_square() {
    let px = render(frame(8.0, "CENTER", &[("strokeJoin", text("MITER"))]));

    assert!(red(&px, 16, 16), "corner filled out to the miter point");
}

#[test]
fn round_and_bevel_joins_cut_the_outer_corner() {
    for join in ["ROUND", "BEVEL"] {
        let px = render(frame(8.0, "CENTER", &[("strokeJoin", text(join))]));

        assert!(!red(&px, 16, 16), "{join}: corner cut");
        assert!(red(&px, 16, 40), "{join}: edge still stroked");
    }
}

#[test]
fn a_dash_pattern_leaves_gaps_along_the_edge() {
    let px = dashed("NONE");

    let on = top_edge_red(&px);
    assert!(
        on > 8 && on < 24,
        "about half the edge is dashed, got {on}/32"
    );
}

#[test]
fn square_caps_lengthen_every_dash() {
    let butt = top_edge_red(&dashed("NONE"));
    let square = top_edge_red(&dashed("SQUARE"));

    assert!(square > butt, "square {square} vs butt {butt}");
}

/// A horizontal LINE from x = 20 to x = 60 at y = 40, a 12-unit red stroke with `cap`.
fn line(cap: &str) -> Vec<u8> {
    let mut line = node(2, 1, "LINE");
    line.data.set(
        "transform",
        obj(&[("m02", Val::Float(20.0)), ("m12", Val::Float(40.0))]),
    );
    line.data.set("size", size(40.0, 0.0));
    line.data.set("strokePaints", paint(1.0, 0.0, 0.0));
    line.data.set("strokeWeight", Val::Float(12.0));
    line.data.set("strokeCap", text(cap));
    pixels(&document(vec![node(1, 0, "CANVAS"), line]))
}

/// Red pixels in the strip just past the line's end at x = 60, where a butt cap stops.
fn ink_past_end(px: &[u8]) -> usize {
    (60..64)
        .flat_map(|x| (28..52).map(move |y| (x, y)))
        .filter(|(x, y)| red(px, *x, *y))
        .count()
}

#[test]
fn an_arrow_line_cap_draws_ink_past_the_end_of_the_line() {
    let butt = ink_past_end(&line("NONE"));
    let arrow = ink_past_end(&line("ARROW_LINES"));

    assert_eq!(butt, 0, "butt cap stops at the line end");
    assert!(arrow > 0, "arrow head draws past the line end, got {arrow}");
}

#[test]
fn a_closed_frame_takes_no_line_end_markers() {
    let none = render(frame(2.0, "CENTER", &[("strokeCap", text("NONE"))]));
    let arrow = render(frame(2.0, "CENTER", &[("strokeCap", text("ARROW_LINES"))]));

    assert!(none == arrow, "closed outline has no ends to mark");
}

fn sides(top: f64, right: Option<f64>, bottom: f64, left: f64) -> Vec<(&'static str, Val)> {
    let mut f = vec![
        ("borderStrokeWeightsIndependent", Val::Bool(true)),
        ("borderTopWeight", Val::Float(top)),
        ("borderBottomWeight", Val::Float(bottom)),
        ("borderLeftWeight", Val::Float(left)),
    ];
    // Figma omits a side whose weight is zero.
    f.extend(right.map(|r| ("borderRightWeight", Val::Float(r))));
    f
}

#[test]
fn independent_border_weights_draw_each_side_at_its_own_weight() {
    let px = render(frame(1.0, "INSIDE", &sides(4.0, None, 1.0, 2.0)));

    assert!(red(&px, 40, 20) && red(&px, 40, 23), "top 4 units");
    assert!(!red(&px, 40, 24), "top no deeper");
    assert!(
        red(&px, 20, 40) && red(&px, 21, 40) && !red(&px, 22, 40),
        "left 2"
    );
    assert!(red(&px, 40, 59) && !red(&px, 40, 58), "bottom 1");
    assert!(!red(&px, 59, 40), "no right side");
}

#[test]
fn outside_independent_border_weights_grow_outward() {
    let px = render(frame(1.0, "OUTSIDE", &sides(3.0, Some(0.0), 0.0, 0.0)));

    assert!(red(&px, 40, 17) && red(&px, 40, 19) && !red(&px, 40, 16));
    assert!(!red(&px, 40, 20), "nothing inside");
    assert!(!red(&px, 60, 40) && !red(&px, 40, 60), "zero sides");
}

fn rect_cmds(out: &mut Vec<u8>, x0: f32, y0: f32, x1: f32, y1: f32) {
    for (cmd, x, y) in [(1, x0, y0), (2, x1, y0), (2, x1, y1), (2, x0, y1)] {
        out.push(cmd);
        out.extend(x.to_le_bytes());
        out.extend(y.to_le_bytes());
    }
    out.push(0);
}

/// Component 3 holds frame 2 whose stored geometry is a 2-unit band on all four sides;
/// instance 10 overrides the frame's border weights to a top-only border.
fn overridden_doc(extra: &[(&str, Val)]) -> Document {
    let mut doc: Document = document(vec![]);
    let band = doc.blobs.len() as i64;
    let mut b = Vec::new();
    rect_cmds(&mut b, -1.0, -1.0, 41.0, 41.0);
    rect_cmds(&mut b, 1.0, 1.0, 39.0, 39.0);
    doc.blobs.push(b);
    let geom = Val::Arr(vec![obj(&[
        ("commandsBlob", Val::Int(band)),
        ("windingRule", text("ODD")),
    ])]);
    let child = framed(3, 2.0, "CENTER", &[("strokeGeometry", geom)]);
    let mut fields = sides(2.0, None, 0.0, 0.0);
    fields.extend(extra.iter().cloned());
    let mut inst = instance(10, 1, 3, vec![patch(&[2], &fields)]);
    inst.data.set("transform", obj(&[]));
    doc.set_nodes(vec![
        node(1, 0, "CANVAS"),
        node(3, 0, "SYMBOL"),
        child,
        inst,
    ])
    .unwrap();
    doc
}

fn overridden(extra: &[(&str, Val)]) -> Vec<u8> {
    pixels(&overridden_doc(extra))
}

#[test]
fn a_border_weight_override_replaces_stale_stroke_geometry() {
    let px = overridden(&[]);

    assert!(red(&px, 40, 20), "overridden top border");
    assert!(!red(&px, 20, 40), "stored left side is stale");
}

/// A 40-unit LINE bound to brush 3. With `stored`, it carries a 4-unit band at y 10..14 as
/// its stored `strokeGeometry`, which is what Figma writes for a brush stroke.
fn bound_line(stored: bool) -> Document {
    let mut line = node(2, 1, "LINE");
    line.data.set("size", size(40.0, 0.0));
    line.data.set("strokePaints", paint(1.0, 0.0, 0.0));
    line.data.set("strokeWeight", Val::Float(4.0));
    line.data.set("strokeBrushGuid", id(3).to_val());
    let mut doc = document(vec![node(1, 0, "CANVAS"), line]);
    if stored {
        let mut band = Vec::new();
        rect_cmds(&mut band, 0.0, 10.0, 40.0, 14.0);
        let index = doc.blobs.len() as i64;
        doc.blobs.push(band);
        doc.nodes[1].data.set(
            "strokeGeometry",
            Val::Arr(vec![obj(&[
                ("commandsBlob", Val::Int(index)),
                ("windingRule", text("NONZERO")),
            ])]),
        );
    }
    doc
}

fn approximations(doc: &Document) -> usize {
    let mut renderer = figstudio_render::Renderer::new();
    renderer.system_fonts = false;
    renderer
        .render(
            doc,
            id(1),
            &figstudio_render::Viewport {
                width: 80,
                height: 80,
                transform: vello_cpu::kurbo::Affine::IDENTITY,
                background: None,
            },
        )
        .stats
        .approximated_strokes
}

#[test]
fn a_stored_brush_outline_is_drawn_as_stored_and_not_counted() {
    let doc = bound_line(true);
    let px = pixels(&doc);

    assert!(red(&px, 20, 12), "stored band drawn");
    assert!(
        !red(&px, 20, 30),
        "no brush placement beside the stored band"
    );
    assert_eq!(approximations(&doc), 0);
}

#[test]
fn a_bound_line_without_stored_outline_is_counted() {
    assert_eq!(approximations(&bound_line(false)), 1);
}

#[test]
fn a_brush_override_drops_the_stale_stored_outline_and_is_counted() {
    let doc = overridden_doc(&[("strokeBrushGuid", id(9).to_val())]);

    assert_eq!(approximations(&doc), 1);
}
