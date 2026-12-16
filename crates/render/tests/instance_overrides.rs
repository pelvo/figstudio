//! Synthetic override path and geometry regressions.
mod common;
use common::*;
use figstudio_fig::Val;

#[test]
fn uniform_instance_scale_updates_omitted_translation_but_not_precomputed_geometry() {
    let mut rect = node(4, 3, "RECTANGLE");
    rect.data.set("size", size(10.0, 10.0));
    rect.data.set("fillPaints", paint(0.0, 1.0, 0.0));
    rect.data.set(
        "transform",
        obj(&[
            ("m00", Val::Float(-1.0)),
            ("m02", Val::Float(15.0)),
            ("m12", Val::Float(5.0)),
        ]),
    );
    let mut top = instance(5, 1, 2, vec![]);
    top.data
        .get_mut("symbolData")
        .unwrap()
        .set("uniformScaleFactor", Val::Float(2.0));
    let mut doc = document(vec![
        node(1, 0, "CANVAS"),
        node(2, 0, "SYMBOL"),
        node(3, 2, "FRAME"),
        rect,
        top.clone(),
    ]);
    let blob = doc.blobs.len() as i64;
    let mut commands = Vec::new();
    for (cmd, x, y) in [
        (1, 0f32, 0f32),
        (2, 10.0, 0.0),
        (2, 10.0, 20.0),
        (2, 0.0, 20.0),
    ] {
        commands.push(cmd);
        commands.extend(x.to_le_bytes());
        commands.extend(y.to_le_bytes());
    }
    commands.push(0);
    doc.blobs.push(commands);
    top.data.set(
        "derivedSymbolData",
        Val::Arr(vec![patch(
            &[4],
            &[
                ("size", size(10.0, 20.0)),
                (
                    "fillGeometry",
                    Val::Arr(vec![obj(&[("commandsBlob", Val::Int(blob))])]),
                ),
            ],
        )]),
    );
    let mut nodes = doc.nodes.clone();
    *nodes.iter_mut().find(|n| n.id == id(5)).unwrap() = top;
    doc.set_nodes(nodes).unwrap();
    let px = pixels(&doc);
    assert_eq!(pixel(&px, 25, 25), &[0, 255, 0, 255]);
    assert_eq!(pixel(&px, 15, 15), &[0, 0, 0, 0]);
    assert_eq!(pixel(&px, 25, 35), &[0, 0, 0, 0]);
}

#[test]
fn override_paths_skip_frames_but_keep_instance_ancestors() {
    let mut rect = node(5, 4, "RECTANGLE");
    rect.data.set("fillPaints", paint(1.0, 0.0, 0.0));
    let doc = document(vec![
        node(1, 0, "CANVAS"),
        node(2, 0, "SYMBOL"),
        node(3, 2, "FRAME"),
        instance(6, 3, 7, vec![]),
        node(7, 0, "SYMBOL"),
        node(4, 7, "FRAME"),
        rect,
        instance(
            8,
            1,
            2,
            vec![patch(&[6, 5], &[("fillPaints", paint(0.0, 1.0, 0.0))])],
        ),
    ]);
    assert_eq!(pixel(&pixels(&doc), 10, 10), &[0, 255, 0, 255]);
}

#[test]
fn resized_frames_move_centered_children_without_replacing_rotations_or_fresh_transforms() {
    let mut rect = node(4, 3, "RECTANGLE");
    rect.data.set("size", size(10.0, 10.0));
    rect.data.set("fillPaints", paint(0.0, 1.0, 0.0));
    rect.data
        .set("horizontalConstraint", Val::Str("CENTER".into()));
    rect.data
        .set("verticalConstraint", Val::Str("CENTER".into()));
    rect.data.set(
        "transform",
        obj(&[
            ("m00", Val::Float(0.0)),
            ("m01", Val::Float(-1.0)),
            ("m10", Val::Float(1.0)),
            ("m11", Val::Float(0.0)),
            ("m02", Val::Float(20.0)),
            ("m12", Val::Float(10.0)),
        ]),
    );
    let top = instance(5, 1, 2, vec![patch(&[3], &[("size", size(80.0, 80.0))])]);
    let mut doc = document(vec![
        node(1, 0, "CANVAS"),
        node(2, 0, "SYMBOL"),
        node(3, 2, "FRAME"),
        rect,
        top,
    ]);
    let px = pixels(&doc);
    assert_eq!(pixel(&px, 35, 35), &[0, 255, 0, 255]);
    assert_eq!(pixel(&px, 15, 15), &[0, 0, 0, 0]);
    let mut nodes = doc.nodes.clone();
    nodes.iter_mut().find(|n| n.id == id(5)).unwrap().data.set(
        "derivedSymbolData",
        Val::Arr(vec![patch(
            &[4],
            &[(
                "transform",
                obj(&[("m02", Val::Float(50.0)), ("m12", Val::Float(50.0))]),
            )],
        )]),
    );
    doc.set_nodes(nodes).unwrap();
    assert_eq!(pixel(&pixels(&doc), 55, 55), &[0, 255, 0, 255]);
}

#[test]
fn scaled_instance_scales_stored_fill_geometry_like_direct_outline() {
    fn commands(width: f32, height: f32) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (cmd, x, y) in [
            (1, 0.0f32, 0.0f32),
            (2, width, 0.0),
            (2, width, height),
            (2, 0.0, height),
        ] {
            bytes.push(cmd);
            bytes.extend(x.to_le_bytes());
            bytes.extend(y.to_le_bytes());
        }
        bytes.push(0);
        bytes
    }

    let mut child = node(4, 3, "VECTOR");
    child.data.set("size", size(10.0, 20.0));
    child.data.set("fillPaints", paint(0.0, 1.0, 0.0));
    child.data.set(
        "transform",
        obj(&[
            ("m00", Val::Float(-1.0)),
            ("m02", Val::Float(15.0)),
            ("m12", Val::Float(5.0)),
        ]),
    );
    let mut scaled = document(vec![
        node(1, 0, "CANVAS"),
        node(2, 0, "SYMBOL"),
        node(3, 2, "FRAME"),
        child,
        scaled_instance(5, 1, 2, 2.0),
    ]);
    let blob_idx = scaled.blobs.len() as i64;
    scaled.blobs.push(commands(10.0, 20.0));
    let stored_blobs = scaled.blobs.clone();
    let mut nodes = scaled.nodes.clone();
    nodes.iter_mut().find(|n| n.id == id(4)).unwrap().data.set(
        "fillGeometry",
        Val::Arr(vec![obj(&[("commandsBlob", Val::Int(blob_idx))])]),
    );
    let mut instance = scaled.nodes.iter().find(|n| n.id == id(5)).unwrap().clone();
    instance.data.set(
        "derivedSymbolData",
        Val::Arr(vec![patch(&[4], &[("size", size(10.0, 20.0))])]),
    );
    *nodes.iter_mut().find(|n| n.id == id(5)).unwrap() = instance;
    scaled.set_nodes(nodes).unwrap();

    let mut direct_shape = node(3, 1, "VECTOR");
    direct_shape.data.set("size", size(20.0, 40.0));
    direct_shape.data.set("fillPaints", paint(0.0, 1.0, 0.0));
    direct_shape.data.set(
        "transform",
        obj(&[
            ("m00", Val::Float(-1.0)),
            ("m02", Val::Float(30.0)),
            ("m12", Val::Float(10.0)),
        ]),
    );
    let mut direct = document(vec![node(1, 0, "CANVAS"), direct_shape]);
    let direct_blob_idx = direct.blobs.len() as i64;
    direct.blobs.push(commands(20.0, 40.0));
    direct
        .nodes
        .iter_mut()
        .find(|n| n.id == id(3))
        .unwrap()
        .data
        .set(
            "fillGeometry",
            Val::Arr(vec![obj(&[("commandsBlob", Val::Int(direct_blob_idx))])]),
        );

    let (scaled_px, scaled_ink) = render_with_ink_count(&scaled);
    let direct_px = pixels(&direct);
    let differing = scaled_px
        .chunks(4)
        .zip(direct_px.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    let bounds = |px: &[u8]| {
        let mut points = px
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, p)| p[3] != 0)
            .map(|(i, _)| (i % 80, i / 80));
        let first = points.next();
        points.fold(first.map(|(x, y)| (x, y, x, y)), |bounds, (x, y)| {
            let (x0, y0, x1, y1) = bounds.unwrap();
            Some((x0.min(x), y0.min(y), x1.max(x), y1.max(y)))
        })
    };
    assert_eq!(
        differing,
        0,
        "2x instance stored outline differs from direct 20x40 outline at {differing} pixels; scaled={:?}, direct={:?}",
        bounds(&scaled_px),
        bounds(&direct_px)
    );
    assert_eq!(scaled_ink, 0, "scaled stored geometry should be exact");
    let mut renderer = figstudio_render::Renderer::new();
    let path = figstudio_fig::resolve::InstancePath::new(vec![id(5), id(4)]).unwrap();
    let parent = figstudio_fig::resolve::InstancePath::new(vec![id(5), id(3)]).unwrap();
    let children = renderer.child_layouts(&scaled, id(5), Some(&parent), 8);
    let child = children.iter().find(|c| c.path == path).unwrap();
    // The override controls layout bounds even when the painted outline extends past them.
    assert_eq!(renderer.path_bounds(&scaled, &path), Some(child.bounds));
    let direct_shape = direct.nodes.iter().find(|n| n.id == id(3)).unwrap();
    let direct_world = vello_cpu::kurbo::Affine::new([-1.0, 0.0, 0.0, 1.0, 30.0, 10.0]);
    for point in [
        vello_cpu::kurbo::Point::new(15.0, 15.0),
        vello_cpu::kurbo::Point::new(25.0, 45.0),
        vello_cpu::kurbo::Point::new(5.0, 15.0),
    ] {
        assert_eq!(
            child.hits(&scaled, point, figstudio_render::HitOptions::default(), &[]),
            figstudio_render::hits_node(
                &direct,
                "VECTOR",
                &direct_shape.data,
                direct_world,
                point,
                figstudio_render::HitOptions::default(),
                &[],
            ),
            "scaled and direct stored-outline hit results differ at {point:?}"
        );
    }
    assert_eq!(
        scaled.blobs, stored_blobs,
        "rendering must not mutate source blobs"
    );
}

#[test]
fn scaled_instance_does_not_rescale_geometry_from_its_own_override() {
    fn commands(width: f32, height: f32) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (cmd, x, y) in [
            (1, 0.0f32, 0.0f32),
            (2, width, 0.0),
            (2, width, height),
            (2, 0.0, height),
        ] {
            bytes.push(cmd);
            bytes.extend(x.to_le_bytes());
            bytes.extend(y.to_le_bytes());
        }
        bytes.push(0);
        bytes
    }

    let mut child = node(4, 3, "VECTOR");
    child.data.set("size", size(10.0, 20.0));
    child.data.set("fillPaints", paint(0.0, 1.0, 0.0));
    child.data.set("transform", at(10.0, 10.0));
    let mut scaled = document(vec![
        node(1, 0, "CANVAS"),
        node(2, 0, "SYMBOL"),
        node(3, 2, "FRAME"),
        child,
        scaled_instance(5, 1, 2, 2.0),
    ]);
    let blob = scaled.blobs.len() as i64;
    scaled.blobs.push(commands(20.0, 40.0));
    let mut nodes = scaled.nodes.clone();
    nodes.iter_mut().find(|n| n.id == id(5)).unwrap().data.set(
        "derivedSymbolData",
        Val::Arr(vec![patch(
            &[4],
            &[
                ("size", size(20.0, 40.0)),
                (
                    "fillGeometry",
                    Val::Arr(vec![obj(&[("commandsBlob", Val::Int(blob))])]),
                ),
            ],
        )]),
    );
    scaled.set_nodes(nodes).unwrap();

    let mut direct_shape = node(6, 1, "VECTOR");
    direct_shape.data.set("size", size(20.0, 40.0));
    direct_shape.data.set("fillPaints", paint(0.0, 1.0, 0.0));
    direct_shape.data.set("transform", at(20.0, 20.0));
    let mut direct = document(vec![node(1, 0, "CANVAS"), direct_shape]);
    let blob = direct.blobs.len() as i64;
    direct.blobs.push(commands(20.0, 40.0));
    direct
        .nodes
        .iter_mut()
        .find(|n| n.id == id(6))
        .unwrap()
        .data
        .set(
            "fillGeometry",
            Val::Arr(vec![obj(&[("commandsBlob", Val::Int(blob))])]),
        );
    let (scaled_px, scaled_ink) = render_with_ink_count(&scaled);
    let (direct_px, _) = render_with_ink_count(&direct);
    assert_eq!(scaled_px, direct_px, "derived geometry was scaled twice");
    assert_eq!(scaled_ink, 0);
}

#[test]
fn malformed_scaled_geometry_stays_counted_as_unsupported() {
    let mut vector = node(3, 2, "VECTOR");
    vector.data.set("fillPaints", paint(0.0, 1.0, 0.0));
    vector.data.set(
        "fillGeometry",
        Val::Arr(vec![obj(&[("commandsBlob", Val::Int(i64::MAX))])]),
    );
    let doc = document(vec![
        node(1, 0, "CANVAS"),
        node(2, 0, "SYMBOL"),
        vector,
        scaled_instance(4, 1, 2, 2.0),
    ]);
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
    assert!(frame.stats.unsupported_paints > 0);
}

#[test]
fn scaled_instance_scales_drop_shadow_ink_like_direct_outline() {
    fn shadow(offset: f64, radius: f64, spread: f64) -> Val {
        obj(&[
            ("type", Val::Str("DROP_SHADOW".into())),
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
                obj(&[("x", Val::Float(offset)), ("y", Val::Float(offset / 2.0))]),
            ),
            ("radius", Val::Float(radius)),
            ("spread", Val::Float(spread)),
        ])
    }

    let mut child = node(3, 2, "RECTANGLE");
    child.data.set("size", size(10.0, 10.0));
    child.data.set("fillPaints", paint(1.0, 1.0, 1.0));
    child.data.set("transform", at(10.0, 10.0));
    child
        .data
        .set("effects", Val::Arr(vec![shadow(4.0, 2.0, 1.0)]));
    let scaled = document(vec![
        node(1, 0, "CANVAS"),
        node(2, 0, "SYMBOL"),
        child,
        scaled_instance(4, 1, 2, 2.0),
    ]);
    let mut direct = node(3, 1, "RECTANGLE");
    direct.data.set("size", size(20.0, 20.0));
    direct.data.set("fillPaints", paint(1.0, 1.0, 1.0));
    direct.data.set("transform", at(20.0, 20.0));
    direct
        .data
        .set("effects", Val::Arr(vec![shadow(8.0, 4.0, 2.0)]));
    let direct = document(vec![node(1, 0, "CANVAS"), direct]);
    let (scaled_px, scaled_ink) = render_with_ink_count(&scaled);
    let (direct_px, _) = render_with_ink_count(&direct);
    let differing = scaled_px
        .chunks(4)
        .zip(direct_px.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(
        differing, 0,
        "2x instance shadow differs at {differing} pixels"
    );
    assert_eq!(scaled_ink, 0, "scaled shadow ink should be exact");
}

fn scaled_instance(n: u32, parent: u32, symbol: u32, factor: f64) -> figstudio_fig::Node {
    let mut result = instance(n, parent, symbol, vec![]);
    result
        .data
        .get_mut("symbolData")
        .unwrap()
        .set("uniformScaleFactor", Val::Float(factor));
    result
}

fn at(x: f64, y: f64) -> Val {
    let mut result = obj(&[]);
    result.set("m02", Val::Float(x));
    result.set("m12", Val::Float(y));
    result
}

/// A rounded rectangle with a green fill and a red stroke, dashed with `dash` on and off.
fn rounded_dashed(
    n: u32,
    parent: u32,
    x: f64,
    side: f64,
    radius: f64,
    weight: f64,
    dash: f64,
) -> figstudio_fig::Node {
    let mut rect = node(n, parent, "RECTANGLE");
    rect.data.set("size", size(side, side));
    rect.data.set("transform", at(x, x));
    rect.data.set("cornerRadius", Val::Float(radius));
    rect.data.set("fillPaints", paint(0.0, 1.0, 0.0));
    rect.data.set("strokePaints", paint(1.0, 0.0, 0.0));
    rect.data.set("strokeWeight", Val::Float(weight));
    rect.data.set(
        "dashPattern",
        Val::Arr(vec![Val::Float(dash), Val::Float(dash)]),
    );
    rect
}

/// Pixels of `doc` and its `approximated_instance_ink` count.
fn render_with_ink_count(doc: &figstudio_fig::Document) -> (Vec<u8>, usize) {
    let mut renderer = figstudio_render::Renderer::new();
    renderer.system_fonts = false;
    let rendered = renderer.render(
        doc,
        id(1),
        &figstudio_render::Viewport {
            width: 80,
            height: 80,
            transform: vello_cpu::kurbo::Affine::IDENTITY,
            background: None,
        },
    );
    (
        rendered.pixmap.data_as_u8_slice().to_vec(),
        rendered.stats.approximated_instance_ink,
    )
}

#[test]
fn scaled_instance_scales_corner_radius_and_dashes_like_unscaled_geometry() {
    // A 20-unit child at (10, 10) in a 2x instance must draw exactly like a 40-unit rectangle at
    // (20, 20) whose radius, stroke weight and dashes are all doubled.
    let scaled = document(vec![
        node(1, 0, "CANVAS"),
        node(2, 0, "SYMBOL"),
        rounded_dashed(3, 2, 10.0, 20.0, 4.0, 1.0, 2.0),
        scaled_instance(5, 1, 2, 2.0),
    ]);
    let unscaled = document(vec![
        node(1, 0, "CANVAS"),
        rounded_dashed(4, 1, 20.0, 40.0, 8.0, 2.0, 4.0),
    ]);
    let (scaled_px, approximated) = render_with_ink_count(&scaled);
    let (unscaled_px, _) = render_with_ink_count(&unscaled);
    assert!(
        unscaled_px.chunks(4).any(|p| p[3] != 0),
        "the unscaled reference draws nothing"
    );
    let differing = scaled_px
        .chunks(4)
        .zip(unscaled_px.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(
        differing, 0,
        "scaled child differs from its unscaled equivalent at {differing} pixels"
    );
    assert_eq!(
        approximated, 0,
        "a scaled corner radius and dash pattern are no longer approximate ink"
    );
}

#[test]
fn nested_constraints_run_before_outer_scaling_without_overriding_stated_placement() {
    for (constraint, stack, absolute, explicit, outer_size, expected_x) in [
        ("CENTER", false, false, false, false, 30),
        ("MAX", false, false, false, false, 50),
        ("SCALE", false, false, false, false, 15),
        ("CENTER", true, false, false, false, 10),
        ("CENTER", true, true, false, false, 30),
        ("CENTER", false, false, true, false, 10),
        ("CENTER", false, false, false, true, 25),
    ] {
        let mut frame = node(5, 4, "FRAME");
        if stack {
            frame.data.set("stackMode", Val::Str("HORIZONTAL".into()));
        }
        let mut rect = node(6, 5, "RECTANGLE");
        rect.data.set("size", size(10.0, 10.0));
        rect.data.set("transform", at(5.0, 5.0));
        rect.data.set("fillPaints", paint(0.0, 1.0, 0.0));
        rect.data
            .set("horizontalConstraint", Val::Str(constraint.into()));
        if absolute {
            rect.data
                .set("stackPositioning", Val::Str("ABSOLUTE".into()));
        }
        let mut nested = scaled_instance(3, 2, 4, 1.0);
        let mut patches = vec![patch(&[5], &[("size", size(60.0, 40.0))])];
        if explicit {
            patches.push(patch(&[6], &[("transform", at(5.0, 5.0))]));
        }
        nested.data.set("derivedSymbolData", Val::Arr(patches));
        let mut top = scaled_instance(7, 1, 2, 2.0);
        if outer_size {
            top.data.set(
                "derivedSymbolData",
                Val::Arr(vec![patch(&[3, 6], &[("size", size(30.0, 20.0))])]),
            );
        }
        let doc = document(vec![
            node(1, 0, "CANVAS"),
            node(2, 0, "SYMBOL"),
            nested,
            node(4, 0, "SYMBOL"),
            frame,
            rect,
            top,
        ]);
        let px = pixels(&doc);
        assert_eq!(
            pixel(&px, expected_x + 1, 11),
            &[0, 255, 0, 255],
            "{constraint} stack={stack} explicit={explicit}"
        );
        let width = if outer_size { 30 } else { 20 };
        assert_eq!(pixel(&px, expected_x + width - 1, 29), &[0, 255, 0, 255]);
        assert_eq!(pixel(&px, expected_x + width + 1, 11), &[0, 0, 0, 0]);
        assert_eq!(pixel(&px, expected_x - 1, 11), &[0, 0, 0, 0]);
    }
}

#[test]
fn inherited_inside_stroke_scales_but_outer_stated_weight_does_not() {
    for (independent, outer_weight) in [(false, false), (true, false), (false, true), (true, true)]
    {
        let mut rect = node(5, 4, "RECTANGLE");
        rect.data.set("size", size(10.0, 10.0));
        rect.data.set("transform", at(5.0, 5.0));
        rect.data.set("strokePaints", paint(1.0, 0.0, 0.0));
        rect.data.set("strokeAlign", Val::Str("INSIDE".into()));
        rect.data.set("strokeWeight", Val::Float(2.0));
        rect.data
            .set("borderStrokeWeightsIndependent", Val::Bool(independent));
        for key in [
            "borderTopWeight",
            "borderRightWeight",
            "borderBottomWeight",
            "borderLeftWeight",
        ] {
            rect.data.set(key, Val::Float(2.0));
        }
        let mut nested = scaled_instance(3, 2, 4, 3.0);
        nested.data.set(
            "derivedSymbolData",
            Val::Arr(vec![patch(
                &[5],
                &[
                    ("size", size(10.0, 10.0)),
                    ("transform", at(5.0, 5.0)),
                    ("strokeWeight", Val::Float(2.0)),
                    ("borderTopWeight", Val::Float(2.0)),
                    ("borderRightWeight", Val::Float(2.0)),
                    ("borderBottomWeight", Val::Float(2.0)),
                    ("borderLeftWeight", Val::Float(2.0)),
                ],
            )]),
        );
        let mut top = scaled_instance(7, 1, 2, 2.0);
        let mut fields = vec![];
        if outer_weight {
            for key in [
                "strokeWeight",
                "borderTopWeight",
                "borderRightWeight",
                "borderBottomWeight",
                "borderLeftWeight",
            ] {
                fields.push((key, Val::Float(2.0)));
            }
        }
        top.data
            .set("derivedSymbolData", Val::Arr(vec![patch(&[3, 5], &fields)]));
        let doc = document(vec![
            node(1, 0, "CANVAS"),
            node(2, 0, "SYMBOL"),
            nested,
            node(4, 0, "SYMBOL"),
            rect,
            top,
        ]);
        let px = pixels(&doc);
        assert_eq!(pixel(&px, 11, 20), &[255, 0, 0, 255]);
        assert_eq!(
            pixel(&px, 13, 20),
            if outer_weight {
                &[0, 0, 0, 0]
            } else {
                &[255, 0, 0, 255]
            }
        );
        assert_eq!(pixel(&px, 9, 20), &[0, 0, 0, 0]);
    }
}

#[test]
fn inherited_glyph_em_size_and_position_scale_unless_outer_owner_states_them() {
    for outer_glyphs in [false, true] {
        let mut text = node(5, 4, "TEXT");
        text.data.set("fillPaints", paint(0.0, 0.0, 1.0));
        let mut doc = document(vec![
            node(1, 0, "CANVAS"),
            node(2, 0, "SYMBOL"),
            scaled_instance(3, 2, 4, 3.0),
            node(4, 0, "SYMBOL"),
            text,
            scaled_instance(7, 1, 2, 2.0),
        ]);
        let blob = doc.blobs.len() as i64;
        let mut commands = Vec::new();
        for (cmd, x, y) in [
            (1, 0f32, 0f32),
            (2, 1.0, 0.0),
            (2, 1.0, -1.0),
            (2, 0.0, -1.0),
        ] {
            commands.push(cmd);
            commands.extend(x.to_le_bytes());
            commands.extend(y.to_le_bytes());
        }
        commands.push(0);
        doc.blobs.push(commands);
        let glyphs = obj(&[(
            "glyphs",
            Val::Arr(vec![obj(&[
                ("commandsBlob", Val::Int(blob)),
                ("fontSize", Val::Float(10.0)),
                ("position", size(2.0, 2.0)),
            ])]),
        )]);
        let mut nodes = doc.nodes.clone();
        nodes.iter_mut().find(|n| n.id == id(3)).unwrap().data.set(
            "derivedSymbolData",
            Val::Arr(vec![patch(
                &[5],
                &[
                    ("size", size(14.0, 14.0)),
                    ("transform", at(5.0, 5.0)),
                    ("derivedTextData", glyphs.clone()),
                ],
            )]),
        );
        if outer_glyphs {
            nodes.iter_mut().find(|n| n.id == id(7)).unwrap().data.set(
                "derivedSymbolData",
                Val::Arr(vec![patch(&[3, 5], &[("derivedTextData", glyphs)])]),
            );
        }
        doc.set_nodes(nodes).unwrap();
        let px = pixels(&doc);
        assert_eq!(pixel(&px, 15, 15), &[0, 0, 255, 255]);
        assert_eq!(
            pixel(&px, 25, 25),
            if outer_glyphs {
                &[0, 0, 0, 0]
            } else {
                &[0, 0, 255, 255]
            }
        );
        assert_eq!(
            pixel(&px, 13, 13),
            if outer_glyphs {
                &[0, 0, 255, 255]
            } else {
                &[0, 0, 0, 0]
            }
        );
        assert_eq!(pixel(&px, 35, 35), &[0, 0, 0, 0]);
    }
}

#[test]
fn inherited_stored_geometry_is_exact_in_status() {
    for (outer_geometry, inherited_only, mask) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, true, true),
    ] {
        let mut rect = node(5, 4, "RECTANGLE");
        rect.data.set("fillPaints", paint(0.0, 1.0, 0.0));
        rect.data.set("mask", Val::Bool(mask));
        let mut doc = document(vec![
            node(1, 0, "CANVAS"),
            node(2, 0, "SYMBOL"),
            scaled_instance(3, 2, 4, 1.0),
            node(4, 0, "SYMBOL"),
            rect,
            scaled_instance(7, 1, 2, 2.0),
        ]);
        let blob = doc.blobs.len() as i64;
        let mut commands = Vec::new();
        for (cmd, x, y) in [
            (1, 0f32, 0f32),
            (2, 10.0, 0.0),
            (2, 10.0, 10.0),
            (2, 0.0, 10.0),
        ] {
            commands.push(cmd);
            commands.extend(x.to_le_bytes());
            commands.extend(y.to_le_bytes());
        }
        commands.push(0);
        doc.blobs.push(commands);
        let geometry = Val::Arr(vec![obj(&[("commandsBlob", Val::Int(blob))])]);
        let mut nodes = doc.nodes.clone();
        if inherited_only {
            nodes
                .iter_mut()
                .find(|n| n.id == id(5))
                .unwrap()
                .data
                .set("fillGeometry", geometry.clone());
        } else {
            nodes.iter_mut().find(|n| n.id == id(3)).unwrap().data.set(
                "derivedSymbolData",
                Val::Arr(vec![patch(
                    &[5],
                    &[
                        ("size", size(10.0, 10.0)),
                        ("fillGeometry", geometry.clone()),
                    ],
                )]),
            );
        }
        if outer_geometry {
            nodes.iter_mut().find(|n| n.id == id(7)).unwrap().data.set(
                "derivedSymbolData",
                Val::Arr(vec![patch(&[3, 5], &[("fillGeometry", geometry)])]),
            );
        }
        doc.set_nodes(nodes).unwrap();
        let mut renderer = figstudio_render::Renderer::new();
        renderer.system_fonts = false;
        let rendered = renderer.render(
            &doc,
            id(1),
            &figstudio_render::Viewport {
                width: 80,
                height: 80,
                transform: vello_cpu::kurbo::Affine::IDENTITY,
                background: None,
            },
        );
        assert_eq!(rendered.stats.approximated_instance_ink, 0,);
        assert!(
            !rendered
                .stats
                .to_string()
                .contains("instance ink approximated")
        );
    }
}

#[test]
fn mixed_override_sources_keep_each_fields_owner() {
    for derived in [false, true] {
        for outer_position in [Some(false), Some(true), None] {
            let mut rect = node(5, 4, "RECTANGLE");
            rect.data.set("fillPaints", paint(0.0, 1.0, 0.0));
            let mut nested = scaled_instance(3, 2, 4, 3.0);
            let inner = Val::Arr(vec![patch(
                &[5],
                &[("transform", at(4.0, 4.0)), ("size", size(4.0, 4.0))],
            )]);
            if derived {
                nested.data.set("derivedSymbolData", inner);
            } else {
                nested
                    .data
                    .get_mut("symbolData")
                    .unwrap()
                    .set("symbolOverrides", inner);
            }
            let mut top = scaled_instance(7, 1, 2, 2.0);
            // Both owners target the same child, but the winning fields come from different depths.
            let fields = match outer_position {
                Some(true) => vec![("transform", at(24.0, 24.0))],
                Some(false) => vec![("size", size(16.0, 16.0))],
                None => vec![("transform", at(32.0, 32.0)), ("size", size(12.0, 12.0))],
            };
            if derived {
                top.data
                    .get_mut("symbolData")
                    .unwrap()
                    .set("symbolOverrides", Val::Arr(vec![patch(&[3, 5], &fields)]));
            } else {
                top.data
                    .set("derivedSymbolData", Val::Arr(vec![patch(&[3, 5], &fields)]));
            }
            let doc = document(vec![
                node(1, 0, "CANVAS"),
                node(2, 0, "SYMBOL"),
                nested,
                node(4, 0, "SYMBOL"),
                rect,
                top,
            ]);
            let (start, width) = match outer_position {
                Some(true) => (24, 8),
                Some(false) => (8, 16),
                None => (32, 12),
            };
            let px = pixels(&doc);
            assert_eq!(pixel(&px, start + 1, start + 1), &[0, 255, 0, 255]);
            assert_eq!(
                pixel(&px, start + width - 1, start + width - 1),
                &[0, 255, 0, 255]
            );
            assert_eq!(
                pixel(&px, start + width + 1, start + width + 1),
                &[0, 0, 0, 0]
            );
        }
    }
}

#[test]
fn three_level_scaling_uses_only_factors_outside_the_field_owner() {
    let mut rect = node(7, 6, "RECTANGLE");
    rect.data.set("fillPaints", paint(0.0, 1.0, 0.0));
    let mut inner = scaled_instance(5, 4, 6, 4.0);
    inner.data.set(
        "derivedSymbolData",
        Val::Arr(vec![patch(
            &[7],
            &[("transform", at(4.0, 4.0)), ("size", size(4.0, 4.0))],
        )]),
    );
    let mut inherited = node(9, 6, "RECTANGLE");
    inherited.data.set("fillPaints", paint(1.0, 0.0, 0.0));
    inherited.data.set("transform", at(1.0, 2.0));
    inherited.data.set("size", size(1.0, 1.0));
    let doc = document(vec![
        node(1, 0, "CANVAS"),
        node(2, 0, "SYMBOL"),
        scaled_instance(3, 2, 4, 3.0),
        node(4, 0, "SYMBOL"),
        inner,
        node(6, 0, "SYMBOL"),
        rect,
        inherited,
        scaled_instance(8, 1, 2, 2.0),
    ]);
    let px = pixels(&doc);
    assert_eq!(pixel(&px, 25, 25), &[0, 255, 0, 255]);
    assert_eq!(pixel(&px, 47, 47), &[0, 255, 0, 255]);
    assert_eq!(pixel(&px, 23, 23), &[0, 0, 0, 0]);
    assert_eq!(pixel(&px, 49, 49), &[0, 0, 0, 0]);
    assert_eq!(pixel(&px, 25, 49), &[255, 0, 0, 255]);
    assert_eq!(pixel(&px, 47, 71), &[255, 0, 0, 255]);
    assert_eq!(pixel(&px, 25, 73), &[0, 0, 0, 0]);
}

#[test]
fn uniform_scale_applies_to_values_stated_by_nested_instances_but_not_by_itself() {
    let mut inner_rect = node(5, 4, "RECTANGLE");
    inner_rect.data.set("fillPaints", paint(0.0, 1.0, 0.0));
    let mut outer_rect = node(6, 4, "RECTANGLE");
    outer_rect.data.set("fillPaints", paint(1.0, 0.0, 0.0));
    let at = |x: f64, y: f64| obj(&[("m02", Val::Float(x)), ("m12", Val::Float(y))]);
    let mut nested = instance(3, 2, 4, vec![]);
    // The nested instance restates its child's place and size in its own, unscaled space.
    nested.data.set(
        "derivedSymbolData",
        Val::Arr(vec![patch(
            &[5],
            &[("transform", at(5.0, 5.0)), ("size", size(10.0, 10.0))],
        )]),
    );
    let mut top = instance(7, 1, 2, vec![]);
    top.data
        .get_mut("symbolData")
        .unwrap()
        .set("uniformScaleFactor", Val::Float(2.0));
    // The scaled instance itself states the other child already in scaled space.
    top.data.set(
        "derivedSymbolData",
        Val::Arr(vec![patch(
            &[3, 6],
            &[("transform", at(50.0, 50.0)), ("size", size(10.0, 10.0))],
        )]),
    );
    let doc = document(vec![
        node(1, 0, "CANVAS"),
        node(2, 0, "SYMBOL"),
        nested,
        node(4, 0, "SYMBOL"),
        inner_rect,
        outer_rect,
        top,
    ]);
    let px = pixels(&doc);
    assert_eq!(pixel(&px, 11, 11), &[0, 255, 0, 255]);
    assert_eq!(pixel(&px, 28, 28), &[0, 255, 0, 255]);
    assert_eq!(pixel(&px, 32, 32), &[0, 0, 0, 0]);
    assert_eq!(pixel(&px, 55, 55), &[255, 0, 0, 255]);
    assert_eq!(pixel(&px, 62, 62), &[0, 0, 0, 0]);
}
