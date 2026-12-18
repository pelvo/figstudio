//! Every visible drop shadow is drawn behind the node; inner shadows stay inside the shape.
mod common;
use common::*;
use figstudio_fig::{Document, Val};
use figstudio_render::{Renderer, Viewport};
use vello_cpu::kurbo::Affine;

fn shadow(kind: &str, dx: f64, dy: f64, radius: f64) -> Val {
    obj(&[
        ("type", Val::Str(kind.into())),
        ("visible", Val::Bool(true)),
        ("blendMode", Val::Str("NORMAL".into())),
        (
            "color",
            obj(&[
                ("r", Val::Float(0.0)),
                ("g", Val::Float(0.0)),
                ("b", Val::Float(0.0)),
                ("a", Val::Float(1.0)),
            ]),
        ),
        (
            "offset",
            obj(&[("x", Val::Float(dx)), ("y", Val::Float(dy))]),
        ),
        ("radius", Val::Float(radius)),
        ("spread", Val::Float(0.0)),
    ])
}

/// A white 40x40 rectangle at (20,20) with the given effects.
fn with_effects(effects: Vec<Val>) -> Document {
    let mut rect = node(2, 1, "RECTANGLE");
    rect.data.set(
        "transform",
        obj(&[("m02", Val::Float(20.0)), ("m12", Val::Float(20.0))]),
    );
    rect.data.set("fillPaints", paint(1.0, 1.0, 1.0));
    rect.data.set("effects", Val::Arr(effects));
    document(vec![node(1, 0, "CANVAS"), rect])
}

fn render(doc: &Document) -> (Vec<u8>, figstudio_render::Stats) {
    let mut renderer = Renderer::new();
    renderer.system_fonts = false;
    let frame = renderer.render(
        doc,
        id(1),
        &Viewport {
            width: 80,
            height: 80,
            transform: Affine::IDENTITY,
            background: None,
        },
    );
    (frame.pixmap.data_as_u8_slice().to_vec(), frame.stats)
}

#[test]
fn overlapping_drop_shadows_follow_list_order() {
    let mut red = shadow("DROP_SHADOW", 10.0, 0.0, 0.0);
    red.set(
        "color",
        obj(&[("r", Val::Float(1.0)), ("a", Val::Float(1.0))]),
    );
    let mut blue = shadow("DROP_SHADOW", 12.0, 0.0, 0.0);
    blue.set(
        "color",
        obj(&[("b", Val::Float(1.0)), ("a", Val::Float(1.0))]),
    );
    let doc = with_effects(vec![red.clone(), blue.clone()]);
    let (px, stats) = render(&doc);
    assert_eq!(
        pixel(&px, 65, 40),
        [0, 0, 255, 255],
        "later blue covers red"
    );
    let (reversed, _) = render(&with_effects(vec![blue, red]));
    assert_eq!(
        pixel(&reversed, 65, 40),
        [255, 0, 0, 255],
        "reversing order exposes red"
    );
    assert_eq!(
        pixel(&px, 40, 40),
        [255, 255, 255, 255],
        "node stays on top"
    );
    assert_eq!((stats.shadows, stats.skipped_effects), (2, 0));
}

#[test]
fn inner_shadow_darkens_the_inside_edge_only() {
    let doc = with_effects(vec![shadow("INNER_SHADOW", 6.0, 0.0, 0.0)]);
    let (px, stats) = render(&doc);
    // Offset right: the shadow falls on the left inside edge.
    assert_eq!(pixel(&px, 23, 40), [0, 0, 0, 255], "inside the left edge");
    assert_eq!(pixel(&px, 40, 40), [255, 255, 255, 255], "centre untouched");
    assert_eq!(pixel(&px, 15, 40)[3], 0, "nothing outside the shape");
    assert_eq!(pixel(&px, 65, 40)[3], 0, "nothing outside the shape");
    assert_eq!((stats.inner_shadows, stats.skipped_effects), (1, 0));
}

fn compound(effects: Vec<Val>, rule: &str, overlap: bool) -> Document {
    let mut doc = with_effects(effects);
    let mut commands = Vec::new();
    for (x0, y0, x1, y1) in [
        (0.0_f32, 0.0_f32, 40.0_f32, 40.0_f32),
        if overlap {
            (10.0, 0.0, 30.0, 40.0)
        } else {
            (10.0, 10.0, 30.0, 30.0)
        },
    ] {
        for (cmd, x, y) in [(1, x0, y0), (2, x1, y0), (2, x1, y1), (2, x0, y1)] {
            commands.push(cmd);
            commands.extend(x.to_le_bytes());
            commands.extend(y.to_le_bytes());
        }
        commands.push(0);
    }
    let blob = doc.blobs.len() as i64;
    doc.blobs.push(commands);
    let mut nodes = doc.nodes.clone();
    nodes[1].data.set(
        "fillGeometry",
        Val::Arr(vec![obj(&[
            ("commandsBlob", Val::Int(blob)),
            ("windingRule", Val::Str(rule.into())),
        ])]),
    );
    doc.set_nodes(nodes).unwrap();
    doc
}

#[test]
fn each_inner_shadow_installs_the_compound_shapes_clip_rule() {
    let mut transparent = shadow("INNER_SHADOW", 0.0, 0.0, 0.0);
    transparent.set("color", obj(&[("a", Val::Float(0.0))]));
    let doc = compound(
        vec![transparent, shadow("INNER_SHADOW", 50.0, 0.0, 0.0)],
        "NONZERO",
        false,
    );
    let (px, stats) = render(&doc);
    assert_eq!(
        pixel(&px, 40, 40),
        [0, 0, 0, 255],
        "second clip includes nested nonzero contour"
    );
    assert_eq!(stats.inner_shadows, 2);
}

#[test]
fn overlapping_nonzero_inner_mask_is_reported_as_approximate() {
    let doc = compound(vec![shadow("INNER_SHADOW", 0.0, 0.0, 0.0)], "NONZERO", true);
    let (_, stats) = render(&doc);
    assert_eq!((stats.inner_shadows, stats.approximated_effects), (1, 1));
}

#[test]
fn drop_mask_keeps_each_paths_own_rule() {
    let mut doc = compound(vec![shadow("DROP_SHADOW", 10.0, 0.0, 0.0)], "ODD", false);
    let mut nodes = doc.nodes.clone();
    let first = nodes[1].data.get("fillGeometry").unwrap().items()[0].clone();
    let mut second = first.clone();
    second.set("windingRule", Val::Str("NONZERO".into()));
    nodes[1]
        .data
        .set("fillGeometry", Val::Arr(vec![first, second]));
    doc.set_nodes(nodes).unwrap();
    let (px, stats) = render(&doc);
    assert_eq!(
        pixel(&px, 65, 40),
        [0, 0, 0, 255],
        "union must not cancel identical outer contours"
    );
    assert_eq!(stats.approximated_effects, 0);
}

#[test]
fn transparent_fills_do_not_cast_opaque_shadows() {
    for field in ["visible", "opacity", "alpha"] {
        let mut doc = with_effects(vec![shadow("DROP_SHADOW", 10.0, 0.0, 0.0)]);
        let mut nodes = doc.nodes.clone();
        let mut fill = nodes[1].data.get("fillPaints").unwrap().items()[0].clone();
        match field {
            "visible" => fill.set("visible", Val::Bool(false)),
            "opacity" => fill.set("opacity", Val::Float(0.0)),
            _ => {
                let mut color = fill.get("color").unwrap().clone();
                color.set("a", Val::Float(0.0));
                fill.set("color", color);
            }
        }
        nodes[1].data.set("fillPaints", Val::Arr(vec![fill]));
        doc.set_nodes(nodes).unwrap();
        let (px, _) = render(&doc);
        assert_eq!(pixel(&px, 65, 40)[3], 0, "{field}: no shadow without alpha");
    }
}

#[test]
fn complex_fill_shadows_follow_the_whole_layer() {
    for case in [
        "translucent",
        "gradient",
        "image",
        "stroke",
        "child",
        "style",
    ] {
        let mut doc = with_effects(vec![shadow("DROP_SHADOW", 10.0, 0.0, 0.0)]);
        let mut nodes = doc.nodes.clone();
        let mut fill = nodes[1].data.get("fillPaints").unwrap().items()[0].clone();
        match case {
            "translucent" => fill.set("opacity", Val::Float(0.5)),
            "gradient" => fill.set("type", Val::Str("GRADIENT_LINEAR".into())),
            "image" => fill.set("type", Val::Str("IMAGE".into())),
            "stroke" => {
                nodes[1].data.set("strokePaints", paint(1.0, 0.0, 0.0));
                nodes[1].data.set("strokeWeight", Val::Float(8.0));
            }
            "child" => {
                nodes[1].kind = "FRAME".into();
                let mut child = node(3, 2, "RECTANGLE");
                child.data.set("fillPaints", paint(1.0, 1.0, 1.0));
                child
                    .data
                    .set("transform", obj(&[("m02", Val::Float(30.0))]));
                nodes.push(child);
            }
            _ => nodes[1].data.set(
                "vectorData",
                obj(&[(
                    "styleOverrideTable",
                    Val::Arr(vec![obj(&[("styleID", Val::Int(1))])]),
                )]),
            ),
        }
        nodes[1].data.set("fillPaints", Val::Arr(vec![fill]));
        doc.set_nodes(nodes).unwrap();
        let (_, stats) = render(&doc);
        assert_eq!(
            stats.approximated_effects, 0,
            "{case}: shadow is cast from the drawn layer"
        );
    }
}

#[test]
fn fallback_counts_unsupported_properties_and_each_skipped_shadow() {
    for stroke_only in [true, false] {
        let mut first = shadow("DROP_SHADOW", 10.0, 0.0, 0.0);
        first.set("blendMode", Val::Str("MULTIPLY".into()));
        first.set("spread", Val::Float(3.0));
        let mut doc = with_effects(vec![
            first,
            shadow("DROP_SHADOW", -10.0, 0.0, 0.0),
            shadow("INNER_SHADOW", 1.0, 0.0, 0.0),
        ]);
        let mut nodes = doc.nodes.clone();
        nodes[1].data.set("fillPaints", Val::Arr(vec![]));
        if stroke_only {
            nodes[1].data.set("strokePaints", paint(1.0, 1.0, 1.0));
            nodes[1].data.set("strokeWeight", Val::Float(4.0));
        } else {
            nodes[1].kind = "GROUP".into();
            let mut child = node(3, 2, "RECTANGLE");
            child.data.set("fillPaints", paint(1.0, 1.0, 1.0));
            nodes.push(child);
        }
        doc.set_nodes(nodes).unwrap();
        let (px, stats) = render(&doc);
        assert_eq!(
            (
                stats.shadows,
                stats.skipped_effects,
                stats.approximated_effects
            ),
            (1, 2, 1)
        );
        assert_eq!(pixel(&px, 69, 40)[3], 255, "fallback still draws a shadow");
    }
}

#[test]
fn many_shadows_are_bounded_and_each_omission_is_counted() {
    let effects = (0..64)
        .map(|i| {
            shadow(
                if i % 2 == 0 {
                    "DROP_SHADOW"
                } else {
                    "INNER_SHADOW"
                },
                2.0,
                0.0,
                2.0,
            )
        })
        .collect();
    let (px, stats) = render(&with_effects(effects));
    assert_eq!(
        (stats.shadows, stats.inner_shadows, stats.skipped_effects),
        (4, 4, 56)
    );
    let (_, baseline) = render(&with_effects(vec![]));
    assert_eq!(
        stats.attempted_work,
        baseline.attempted_work + 64,
        "each shadow uses the traversal budget"
    );
    assert!(pixel(&px, 61, 40)[3] > 0, "admitted shadows still render");
}

#[test]
fn anisotropic_blur_is_counted_for_fill_and_fallback_shadows() {
    for filled in [true, false] {
        for scale in [1.0, 0.5] {
            let mut doc = with_effects(vec![shadow("DROP_SHADOW", 4.0, 0.0, 6.0)]);
            let mut nodes = doc.nodes.clone();
            nodes[1].data.set(
                "transform",
                obj(&[
                    ("m00", Val::Float(scale)),
                    ("m02", Val::Float(20.0)),
                    ("m12", Val::Float(20.0)),
                ]),
            );
            if !filled {
                nodes[1].data.set("fillPaints", Val::Arr(vec![]));
                nodes[1].data.set("strokePaints", paint(1.0, 1.0, 1.0));
                nodes[1].data.set("strokeWeight", Val::Float(2.0));
            }
            doc.set_nodes(nodes).unwrap();
            let (_, stats) = render(&doc);
            assert_eq!(stats.approximated_effects, usize::from(scale != 1.0));
        }
    }
}

#[test]
fn blur_softens_the_shadow_edge_and_spread_expands_it() {
    let (hard, _) = render(&with_effects(vec![shadow("DROP_SHADOW", 10.0, 0.0, 0.0)]));
    let (blurred, _) = render(&with_effects(vec![shadow("DROP_SHADOW", 10.0, 0.0, 8.0)]));
    assert_eq!(pixel(&hard, 72, 40)[3], 0);
    let alpha = pixel(&blurred, 72, 40)[3];
    assert!(
        alpha > 0 && alpha < 255,
        "blur extends with partial alpha: {alpha}"
    );
    let mut spread = shadow("DROP_SHADOW", 10.0, 0.0, 0.0);
    spread.set("spread", Val::Float(4.0));
    let (expanded, _) = render(&with_effects(vec![spread]));
    assert_eq!(pixel(&expanded, 72, 40)[3], 255);
}

#[test]
fn one_effect_with_multiple_limitations_is_counted_once() {
    let mut effect = shadow("INNER_SHADOW", 2.0, 0.0, 4.0);
    effect.set("blendMode", Val::Str("MULTIPLY".into()));
    effect.set("spread", Val::Float(-2.0));
    let mut doc = compound(vec![effect], "NONZERO", true);
    let mut nodes = doc.nodes.clone();
    nodes[1]
        .data
        .set("transform", obj(&[("m00", Val::Float(0.5))]));
    doc.set_nodes(nodes).unwrap();
    let (_, stats) = render(&doc);
    assert_eq!(stats.approximated_effects, 1);
}

#[test]
fn supported_shadow_blends_use_the_backdrop_and_keep_the_inner_clip() {
    let mut red = shadow("DROP_SHADOW", 10.0, 0.0, 0.0);
    red.set(
        "color",
        obj(&[("r", Val::Float(1.0)), ("a", Val::Float(1.0))]),
    );
    let mut blue = shadow("DROP_SHADOW", 14.0, 0.0, 0.0);
    blue.set(
        "color",
        obj(&[("b", Val::Float(1.0)), ("a", Val::Float(1.0))]),
    );
    blue.set("blendMode", Val::Str("MULTIPLY".into()));
    let mut inner = shadow("INNER_SHADOW", 6.0, 0.0, 0.0);
    inner.set("blendMode", Val::Str("SCREEN".into()));
    let (px, stats) = render(&with_effects(vec![red, blue, inner]));
    assert_eq!(
        pixel(&px, 65, 40),
        [0, 0, 0, 255],
        "blue multiplied over red"
    );
    assert_eq!(
        pixel(&px, 72, 40),
        [0, 0, 255, 255],
        "blue over transparency"
    );
    assert_eq!(
        pixel(&px, 23, 40),
        [255, 255, 255, 255],
        "black screened over white"
    );
    assert_eq!(pixel(&px, 15, 40)[3], 0, "inner shadow stays clipped");
    assert_eq!(stats.approximated_effects, 0);
}

#[test]
fn unapplied_blend_mode_is_counted() {
    let mut burn = shadow("DROP_SHADOW", 10.0, 0.0, 0.0);
    burn.set("blendMode", Val::Str("LINEAR_BURN".into()));
    let (_, stats) = render(&with_effects(vec![burn]));
    assert_eq!(stats.approximated_effects, 1);
}

/// A white 40x40 frame at (20,20) whose unclipped black 30x30 child sticks out past its right edge.
fn frame_with_child(effects: Vec<Val>) -> Document {
    let mut frame = node(2, 1, "FRAME");
    frame.data.set(
        "transform",
        obj(&[("m02", Val::Float(20.0)), ("m12", Val::Float(20.0))]),
    );
    frame.data.set("size", size(40.0, 40.0));
    frame.data.set("fillPaints", paint(1.0, 1.0, 1.0));
    frame.data.set("frameMaskDisabled", Val::Bool(true));
    frame.data.set("effects", Val::Arr(effects));
    let mut child = node(3, 2, "RECTANGLE");
    child
        .data
        .set("transform", obj(&[("m02", Val::Float(20.0))]));
    child.data.set("size", size(30.0, 30.0));
    child.data.set("fillPaints", paint(0.0, 0.0, 0.0));
    document(vec![node(1, 0, "CANVAS"), frame, child])
}

fn blended_group(opacity: f64, mode: &str) -> Document {
    let mut background = node(2, 1, "RECTANGLE");
    background.data.set("size", size(52., 80.));
    background.data.set("fillPaints", paint(1., 0., 0.));
    let mut group = node(3, 1, "GROUP");
    group.data.set("opacity", Val::Float(opacity));
    let mut drop = shadow("DROP_SHADOW", 30., 0., 0.);
    drop.set("blendMode", Val::Str(mode.into()));
    drop.set(
        "color",
        obj(&[("b", Val::Float(1.)), ("a", Val::Float(1.))]),
    );
    group.data.set("effects", Val::Arr(vec![drop]));
    let mut child = node(4, 3, "RECTANGLE");
    child.data.set("size", size(20., 20.));
    child.data.set(
        "transform",
        obj(&[("m02", Val::Float(10.)), ("m12", Val::Float(20.))]),
    );
    child.data.set("fillPaints", paint(1., 1., 1.));
    document(vec![node(1, 0, "CANVAS"), background, group, child])
}

#[test]
fn group_shadow_blends_only_the_offset_alpha_once() {
    let (normal, baseline) = render(&blended_group(1., "NORMAL"));
    let doc = blended_group(1., "MULTIPLY");
    let (px, stats) = render(&doc);
    assert_eq!(pixel(&normal, 45, 30), &[0, 0, 255, 255]);
    assert_eq!(
        pixel(&px, 45, 30),
        &[0, 0, 0, 255],
        "multiply shadow over red"
    );
    assert_eq!(
        pixel(&px, 55, 30),
        &[0, 0, 255, 255],
        "shadow over transparent"
    );
    assert_eq!(pixel(&px, 15, 30), &[255; 4], "source stays white");
    assert_eq!(pixel(&px, 35, 30), &[255, 0, 0, 255], "no frame silhouette");
    assert_eq!(
        (stats.nodes, stats.attempted_work),
        (baseline.nodes, baseline.attempted_work)
    );
    assert_eq!((stats.shadows, stats.approximated_effects), (1, 0));
    let (half, _) = render(&blended_group(0.5, "MULTIPLY"));
    assert!(pixel(&half, 15, 30)[1].abs_diff(128) <= 1);
    assert!(pixel(&half, 45, 30)[0].abs_diff(128) <= 1);
    assert_eq!(pixel(&half, 45, 30)[2], 0);
    let (_, unsupported) = render(&blended_group(1., "LINEAR_BURN"));
    assert_eq!(unsupported.approximated_effects, 1);
}

#[test]
fn nested_blended_shadows_keep_the_source_and_count_only_the_inner_fallback() {
    let mut doc = blended_group(1., "MULTIPLY");
    let mut nodes = doc.nodes.clone();
    let mut nested = node(5, 3, "GROUP");
    nested
        .data
        .set("effects", nodes[2].data.get("effects").unwrap().clone());
    nodes[3].parent = Some(id(5));
    nodes.push(nested);
    doc.set_nodes(nodes).unwrap();
    let (px, stats) = render(&doc);
    assert_eq!(pixel(&px, 15, 30), &[255; 4]);
    assert_eq!(
        (stats.nodes, stats.shadows, stats.approximated_effects),
        (4, 2, 1)
    );
}

#[test]
fn oversized_shadow_keeps_the_first_and_last_child_and_counts_the_fallback() {
    let mut doc = blended_group(0.5, "MULTIPLY");
    let mut nodes = doc.nodes.clone();
    for i in 5..4005 {
        let mut child = node(i, 3, "RECTANGLE");
        child.data.set("size", size(1., 1.));
        child.data.set("fillPaints", paint(1., 1., 1.));
        nodes.push(child);
    }
    let mut last = node(4005, 3, "RECTANGLE");
    last.data.set(
        "transform",
        obj(&[("m02", Val::Float(10.)), ("m12", Val::Float(50.))]),
    );
    last.data.set("size", size(10., 10.));
    last.data.set("fillPaints", paint(1., 1., 1.));
    nodes.push(last);
    doc.set_nodes(nodes).unwrap();
    let (px, stats) = render(&doc);
    for y in [25, 55] {
        assert!(pixel(&px, 15, y)[1].abs_diff(128) <= 1);
        assert!(pixel(&px, 45, y)[2].abs_diff(128) <= 1);
    }
    assert_eq!(
        (
            stats.shadows,
            stats.approximated_effects,
            stats.budget_exhausted
        ),
        (1, 1, 0)
    );
}

#[cfg(feature = "parallel")]
#[test]
fn clipped_group_shadow_reaches_a_tile_without_its_source() {
    use figstudio_render::kurbo::Rect;
    let mut doc = blended_group(1., "MULTIPLY");
    let mut nodes = doc.nodes.clone();
    let mut frame = node(5, 1, "FRAME");
    frame.data.set("size", size(48., 80.));
    frame.data.set("frameMaskDisabled", Val::Bool(false));
    nodes[2].parent = Some(id(5));
    nodes.push(frame);
    doc.set_nodes(nodes).unwrap();
    let vp = Viewport {
        width: 40,
        height: 80,
        transform: Affine::translate((-40., 0.)),
        background: None,
    };
    let mut renderer = Renderer::new();
    let direct = renderer.render(&doc, id(1), &vp);
    let px = direct.pixmap.data_as_u8_slice();
    assert_eq!(px[(30 * 40 + 5) * 4..(30 * 40 + 6) * 4], [0, 0, 0, 255]);
    assert_eq!(px[(30 * 40 + 10) * 4..(30 * 40 + 11) * 4], [255, 0, 0, 255]);
    let (recording, _) = renderer.record(
        &doc,
        id(1),
        Affine::IDENTITY,
        Rect::new(0., 0., 80., 80.),
        1 << 20,
    );
    let (tile, _) = recording.unwrap().render(&vp).unwrap();
    assert_eq!(tile.pixmap.data_as_u8_slice(), px);
    let parallel = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap()
        .install(|| Renderer::new().render_parallel(&doc, id(1), &vp));
    assert_eq!(parallel.pixmap.data_as_u8_slice(), px);
}

#[test]
fn blended_group_shadow_exports_separately_from_its_source() {
    let doc = blended_group(1., "MULTIPLY");
    let vp = Viewport {
        width: 80,
        height: 80,
        transform: Affine::IDENTITY,
        background: None,
    };
    let svg = Renderer::new().render_svg_complete(&doc, id(1), &vp, 100_000, |_| None);
    assert!(svg.markup.contains("mix-blend-mode:multiply"));
    assert!(!svg.markup.contains("<feMerge"));
    assert_eq!(svg.approximated, 0);
}

#[test]
fn stroke_only_shadow_follows_the_stroke_alpha() {
    let mut doc = with_effects(vec![shadow("DROP_SHADOW", 10.0, 0.0, 0.0)]);
    let mut nodes = doc.nodes.clone();
    nodes[1].data.set("fillPaints", Val::Arr(vec![]));
    nodes[1].data.set("strokePaints", paint(0.0, 0.0, 0.0));
    nodes[1].data.set("strokeWeight", Val::Float(16.0));
    doc.set_nodes(nodes).unwrap();
    let (px, stats) = render(&doc);
    assert_eq!(pixel(&px, 75, 40)[3], 255, "shadow of the stroke band");
    assert_eq!(
        pixel(&px, 40, 40)[3],
        0,
        "no fill silhouette inside the outline"
    );
    assert_eq!(stats.approximated_effects, 0);
}

#[test]
fn stroke_outside_the_fill_casts_the_shadow() {
    let mut doc = with_effects(vec![shadow("DROP_SHADOW", 10.0, 0.0, 0.0)]);
    let mut nodes = doc.nodes.clone();
    nodes[1].data.set("strokePaints", paint(0.0, 0.0, 0.0));
    nodes[1].data.set("strokeWeight", Val::Float(16.0));
    doc.set_nodes(nodes).unwrap();
    let (px, stats) = render(&doc);
    assert_eq!(
        pixel(&px, 75, 40)[3],
        255,
        "the centred stroke reaches x 68, so its shadow reaches x 78"
    );
    assert_eq!(stats.approximated_effects, 0, "the whole layer is exact");
}

#[test]
fn child_shadow_follows_the_whole_layer() {
    let (px, stats) = render(&frame_with_child(vec![shadow(
        "DROP_SHADOW",
        10.0,
        0.0,
        0.0,
    )]));
    assert_eq!(
        pixel(&px, 75, 30)[3],
        255,
        "the child reaches x 70, its shadow x 80"
    );
    assert_eq!((stats.shadows, stats.approximated_effects), (1, 0));
}

#[test]
fn two_shadows_on_a_child_layer_both_draw_and_stay_counted() {
    let effects = vec![
        shadow("DROP_SHADOW", 10.0, 0.0, 0.0),
        shadow("DROP_SHADOW", 0.0, 0.0, 0.0),
    ];
    let (_, stats) = render(&frame_with_child(effects));
    assert_eq!((stats.shadows, stats.approximated_effects), (2, 2));
}

#[test]
fn a_blur_listed_after_a_drop_shadow_still_blurs_the_layer() {
    // A translucent fill casts its shadow from the whole layer; the blur after it must still apply.
    let mut doc = with_effects(vec![
        shadow("DROP_SHADOW", 10.0, 0.0, 0.0),
        shadow("LAYER_BLUR", 0.0, 0.0, 16.0),
    ]);
    let mut nodes = doc.nodes.clone();
    let mut fill = nodes[1].data.get("fillPaints").unwrap().items()[0].clone();
    fill.set("opacity", Val::Float(0.5));
    nodes[1].data.set("fillPaints", Val::Arr(vec![fill]));
    doc.set_nodes(nodes).unwrap();
    let (_, stats) = render(&doc);
    assert_eq!((stats.blurs, stats.skipped_effects), (1, 0));
}

#[test]
fn a_clipping_frame_clips_its_childs_shadow_and_blur() {
    let mut frame = node(3, 1, "FRAME");
    frame.data.set("frameMaskDisabled", Val::Bool(false));
    frame.data.set("size", size(50.0, 50.0));
    let mut rect = node(2, 3, "RECTANGLE");
    rect.data.set("size", size(30.0, 30.0));
    rect.data.set("fillPaints", paint(0.0, 0.0, 0.0));
    let mut blur = shadow("LAYER_BLUR", 0.0, 0.0, 16.0);
    blur.set("type", Val::Str("LAYER_BLUR".into()));
    let cases = [
        (shadow("DROP_SHADOW", 30.0, 30.0, 8.0), (45, 45)),
        (blur, (35, 10)),
    ];
    for (effect, inside) in cases {
        rect.data.set("effects", Val::Arr(vec![effect]));
        let doc = document(vec![node(1, 0, "CANVAS"), frame.clone(), rect.clone()]);
        let (px, _) = render(&doc);
        assert!(
            pixel(&px, inside.0, inside.1)[3] > 0,
            "drawn inside the frame"
        );
        for (x, y) in [(55, 55), (52, 20), (20, 52)] {
            assert_eq!(pixel(&px, x, y)[3], 0, "outside the frame at ({x},{y})");
        }
    }
}

#[test]
fn a_mask_clips_its_siblings_shadow_and_blur() {
    let mut group = node(2, 1, "FRAME");
    group.data.set("size", size(80.0, 80.0));
    let mut mask = node(3, 2, "RECTANGLE");
    mask.data.set("size", size(30.0, 30.0));
    mask.data.set("fillPaints", paint(0.0, 0.0, 0.0));
    mask.data.set("mask", Val::Bool(true));
    let mut rect = node(4, 2, "RECTANGLE");
    rect.data.set("size", size(30.0, 30.0));
    rect.data.set("fillPaints", paint(0.0, 0.0, 0.0));
    let mut blur = shadow("LAYER_BLUR", 0.0, 0.0, 16.0);
    blur.set("type", Val::Str("LAYER_BLUR".into()));
    for effect in [shadow("DROP_SHADOW", 30.0, 30.0, 8.0), blur] {
        rect.data.set("effects", Val::Arr(vec![effect]));
        let doc = document(vec![
            node(1, 0, "CANVAS"),
            group.clone(),
            mask.clone(),
            rect.clone(),
        ]);
        let (px, _) = render(&doc);
        assert!(pixel(&px, 15, 15)[3] > 0, "drawn inside the mask");
        for (x, y) in [(45, 45), (34, 15), (15, 34)] {
            assert_eq!(pixel(&px, x, y)[3], 0, "outside the mask at ({x},{y})");
        }
    }
}

fn spread_shadow(spread: f64) -> Val {
    let mut effect = shadow("DROP_SHADOW", 0.0, 0.0, 0.0);
    effect.set("spread", Val::Float(spread));
    effect
}

/// The white frame at (20,20) with its black child moved inside it (local 5..35).
fn frame_with_inner_child(filled: bool, effects: Vec<Val>) -> Document {
    let mut doc = frame_with_child(effects);
    let mut nodes = doc.nodes.clone();
    if !filled {
        nodes[1].data.set("fillPaints", Val::Arr(vec![]));
    }
    nodes[2].data.set(
        "transform",
        obj(&[("m02", Val::Float(5.0)), ("m12", Val::Float(5.0))]),
    );
    doc.set_nodes(nodes).unwrap();
    doc
}

#[test]
fn positive_spread_grows_a_frame_shadow_by_its_spread_past_its_children() {
    // The filled frame covers 20..60, so an 8 px spread shadow covers 12..68 on each axis.
    let (px, stats) = render(&frame_with_inner_child(true, vec![spread_shadow(8.0)]));
    assert_eq!(pixel(&px, 11, 40)[3], 0, "outside the grown left edge");
    assert_eq!(pixel(&px, 12, 40)[3], 255, "grown left edge");
    assert_eq!(pixel(&px, 67, 40)[3], 255, "grown right edge");
    assert_eq!(pixel(&px, 68, 40)[3], 0, "outside the grown right edge");
    assert_eq!(pixel(&px, 40, 12)[3], 255, "grown top edge");
    assert_eq!(pixel(&px, 40, 11)[3], 0, "outside the grown top edge");
    assert_eq!((stats.shadows, stats.approximated_effects), (1, 0));
    let (flat, _) = render(&frame_with_inner_child(true, vec![spread_shadow(0.0)]));
    assert_eq!(
        pixel(&flat, 12, 40)[3],
        0,
        "no spread: nothing past the frame"
    );
}

#[test]
fn positive_spread_on_a_frame_without_fill_grows_the_children_shadow() {
    // Only the child (25..55) casts, so 8 px of spread covers 17..63.
    let (px, stats) = render(&frame_with_inner_child(false, vec![spread_shadow(8.0)]));
    assert_eq!(pixel(&px, 16, 40)[3], 0, "outside the grown left edge");
    assert_eq!(pixel(&px, 17, 40)[3], 255, "grown left edge");
    assert_eq!(pixel(&px, 62, 40)[3], 255, "grown right edge");
    assert_eq!(pixel(&px, 63, 40)[3], 0, "outside the grown right edge");
    assert_eq!((stats.shadows, stats.approximated_effects), (1, 0));
}

#[test]
fn negative_spread_shrinks_a_drop_shadow_by_its_spread() {
    // The 40x40 rectangle at 20..60 casts a shadow 20 px to the right. Eroded by 8 it covers
    // 48..72, so the shadow ends at 72 instead of 80.
    let mut shrink = shadow("DROP_SHADOW", 20.0, 0.0, 0.0);
    shrink.set("spread", Val::Float(-8.0));
    let (px, stats) = render(&with_effects(vec![shrink]));
    assert_eq!(pixel(&px, 71, 40)[3], 255, "inside the eroded shadow");
    assert_eq!(pixel(&px, 72, 40)[3], 0, "eroded edge");
    assert_eq!((stats.shadows, stats.approximated_effects), (1, 0));
}

#[test]
fn spread_past_the_shadow_grid_is_counted_as_approximate() {
    // The unclipped child reaches local 50 while the grid stops at 49, so the shadow is cut.
    let (_, stats) = render(&frame_with_child(vec![spread_shadow(8.0)]));
    assert_eq!((stats.shadows, stats.approximated_effects), (1, 1));
}
