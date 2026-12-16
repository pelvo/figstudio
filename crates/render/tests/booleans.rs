//! Boolean operands remain editable but only their computed result is painted.
mod common;
use common::*;
use figstudio_fig::{Document, Val};
use figstudio_render::{Renderer, Viewport, kurbo::Affine};

fn boolean_doc(operation: &str, geometry: Option<&str>) -> Document {
    let mut result = node(2, 1, "BOOLEAN_OPERATION");
    result
        .data
        .set("booleanOperation", Val::Str(operation.into()));
    result.data.set("fillPaints", paint(1.0, 0.0, 0.0));
    result.data.set("strokePaints", paint(1.0, 0.0, 0.0));
    let mut first = node(3, 2, "RECTANGLE");
    first.data.set("fillPaints", paint(0.5, 0.5, 0.5));
    let mut second = node(4, 2, "BOOLEAN_OPERATION");
    second
        .data
        .set("booleanOperation", Val::Str("UNION".into()));
    second.data.set("fillPaints", paint(0.5, 0.5, 0.5));
    let mut operand = node(5, 4, "RECTANGLE");
    operand.data.set("fillPaints", paint(0.5, 0.5, 0.5));
    let mut doc = document(vec![node(1, 0, "CANVAS"), result, first, second, operand]);
    // Stored geometry uses node-local coordinates.
    let mut commands = Vec::new();
    for (op, x, y) in [
        (1, 0.0_f32, 0.0_f32),
        (2, 40.0, 0.0),
        (2, 40.0, 40.0),
        (2, 0.0, 40.0),
    ] {
        commands.push(op);
        commands.extend(x.to_le_bytes());
        commands.extend(y.to_le_bytes());
    }
    commands.push(0);
    let index = doc.blobs.len() as u32;
    doc.blobs.push(commands);
    if let Some(field) = geometry {
        let paths = Val::Arr(vec![obj(&[("commandsBlob", Val::Int(i64::from(index)))])]);
        doc.nodes[1].data.set(field, paths.clone());
        doc.nodes[3].data.set(field, paths);
    }
    doc
}

fn render(doc: &Document) -> figstudio_render::Frame {
    Renderer::new().render(
        doc,
        id(1),
        &Viewport {
            width: 80,
            height: 80,
            transform: Affine::IDENTITY,
            background: None,
        },
    )
}

#[test]
fn computed_boolean_uses_its_own_paints_without_operand_pixels() {
    for operation in ["UNION", "SUBTRACT", "INTERSECT", "EXCLUDE"] {
        for field in ["fillGeometry", "strokeGeometry"] {
            let mut doc = boolean_doc(operation, Some(field));
            let absent = if field == "fillGeometry" {
                "strokePaints"
            } else {
                "fillPaints"
            };
            for index in [1, 3] {
                doc.nodes[index].data.set(absent, Val::Arr(vec![]));
            }
            let frame = render(&doc);
            let px = frame.pixmap.data_as_u8_slice();
            assert_eq!(pixel(px, 20, 20), [255, 0, 0, 255], "{operation} {field}");
            assert!(
                !px.as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[3] > 0 && p[0] == p[1]),
                "operand pixels"
            );
            assert!(
                !frame.stats.to_string().contains("approximated"),
                "{}",
                frame.stats
            );
            #[cfg(feature = "parallel")]
            {
                let vp = Viewport {
                    width: 80,
                    height: 80,
                    transform: Affine::IDENTITY,
                    background: None,
                };
                let (recording, _) = Renderer::new().record(
                    &doc,
                    id(1),
                    Affine::IDENTITY,
                    figstudio_render::kurbo::Rect::new(0.0, 0.0, 80.0, 80.0),
                    usize::MAX,
                );
                let (tile, _) = recording.unwrap().render(&vp).unwrap();
                assert_eq!(
                    pixel(tile.pixmap.data_as_u8_slice(), 20, 20),
                    [255, 0, 0, 255]
                );
            }
            // Selection can still drill into the operands even though they are not painted.
            assert_eq!(
                figstudio_render::hit_test(&doc, id(1), (20.0, 20.0).into()),
                Some(id(5))
            );
        }
    }
}

#[test]
fn boolean_without_computed_geometry_computes_supported_operands() {
    let mut doc = boolean_doc("UNION", None);
    // Only the outer boolean is missing its result; the inner operand is an ordinary shape.
    let inner = &mut doc.nodes[3];
    inner.kind = "RECTANGLE".into();
    inner.data.set("type", Val::Str("RECTANGLE".into()));
    let frame = render(&doc);
    assert_eq!(
        pixel(frame.pixmap.data_as_u8_slice(), 20, 20),
        [255, 0, 0, 255]
    );
    assert_eq!(frame.stats.approximated_booleans, 0);
    let mut summary = figstudio_render::Stats::default();
    summary.max_with(&frame.stats);
    assert!(
        !summary
            .to_string()
            .contains("boolean operations approximated")
    );
}

#[test]
fn incomplete_boolean_paint_geometry_falls_back_to_operands() {
    for missing in ["fillGeometry", "strokeGeometry"] {
        for malformed in [false, true] {
            let present = if missing == "fillGeometry" {
                "strokeGeometry"
            } else {
                "fillGeometry"
            };
            let mut doc = boolean_doc("UNION", Some(present));
            doc.nodes[1].data.set("strokePaints", paint(0.0, 0.0, 1.0));
            // The stored result is away from the grey operand, with a different paint.
            let blob = doc.blobs.last_mut().unwrap();
            for offset in [1, 10, 19, 28] {
                let x = f32::from_le_bytes(blob[offset..offset + 4].try_into().unwrap());
                blob[offset..offset + 4].copy_from_slice(&(x + 45.0).to_le_bytes());
            }
            if malformed {
                let index = doc.blobs.len();
                doc.blobs.push(vec![255]);
                doc.nodes[1].data.set(
                    missing,
                    Val::Arr(vec![obj(&[("commandsBlob", Val::Int(index as i64))])]),
                );
            }
            doc.nodes[3].kind = "RECTANGLE".into();
            doc.nodes[3].data.set("type", Val::Str("RECTANGLE".into()));
            let frame = render(&doc);
            assert_eq!(
                pixel(frame.pixmap.data_as_u8_slice(), 20, 20),
                [128, 128, 128, 255],
                "missing {missing}, malformed={malformed}"
            );
            assert_eq!(
                frame.stats.approximated_booleans, 1,
                "missing {missing}, malformed={malformed}"
            );
        }
    }
}

#[test]
fn hidden_boolean_paint_does_not_require_geometry() {
    for hidden in [
        obj(&[("visible", Val::Bool(false))]),
        obj(&[("opacity", Val::Float(0.0))]),
        obj(&[
            ("type", Val::Str("SOLID".into())),
            (
                "color",
                obj(&[
                    ("r", Val::Float(1.0)),
                    ("g", Val::Float(0.0)),
                    ("b", Val::Float(0.0)),
                    ("a", Val::Float(0.0)),
                ]),
            ),
        ]),
    ] {
        let mut doc = boolean_doc("UNION", Some("fillGeometry"));
        for index in [1, 3] {
            doc.nodes[index]
                .data
                .set("strokePaints", Val::Arr(vec![hidden.clone()]));
        }
        let frame = render(&doc);
        assert_eq!(
            pixel(frame.pixmap.data_as_u8_slice(), 20, 20),
            [255, 0, 0, 255]
        );
        assert_eq!(frame.stats.approximated_booleans, 0);
    }
}

#[test]
fn computed_boolean_masks_use_result_geometry_not_operand_bounds() {
    let mut doc = boolean_doc("UNION", Some("fillGeometry"));
    doc.nodes[1].data.set("mask", Val::Bool(true));
    doc.nodes[1].data.set("strokePaints", Val::Arr(vec![]));
    doc.nodes[2].data.set("size", size(70.0, 70.0));
    let mut content = node(6, 1, "RECTANGLE");
    content.data.set("size", size(70.0, 70.0));
    content.data.set("fillPaints", paint(0.0, 1.0, 0.0));
    let mut nodes = doc.nodes.clone();
    nodes.push(content);
    doc.set_nodes(nodes).unwrap();
    let frame = render(&doc);
    let px = frame.pixmap.data_as_u8_slice();
    assert_eq!(pixel(px, 20, 20), [0, 255, 0, 255]);
    assert_eq!(pixel(px, 50, 20), [0, 0, 0, 0]);
    assert_eq!(frame.stats.masks, 1);
}

#[test]
fn decoded_empty_boolean_result_never_draws_operands() {
    for field in ["fillGeometry", "strokeGeometry"] {
        for empty_list in [false, true] {
            let mut doc = boolean_doc("SUBTRACT", Some(field));
            doc.blobs.last_mut().unwrap().clear();
            for index in [1, 3] {
                let unused = if field == "fillGeometry" {
                    "strokePaints"
                } else {
                    "fillPaints"
                };
                doc.nodes[index].data.set(unused, Val::Arr(vec![]));
                if empty_list {
                    doc.nodes[index].data.set(field, Val::Arr(vec![]));
                }
            }
            let frame = render(&doc);
            assert_eq!(
                frame.stats.approximated_booleans, 0,
                "{field}, list={empty_list}"
            );
            assert!(frame.pixmap.data_as_u8_slice().iter().all(|&b| b == 0));
        }
    }
}

#[test]
fn malformed_boolean_geometry_is_not_a_trusted_empty_result() {
    for geometry in [
        Val::Bool(false),
        Val::Arr(vec![obj(&[])]),
        Val::Arr(vec![obj(&[("commandsBlob", Val::Int(0))]), obj(&[])]),
    ] {
        let mut doc = boolean_doc("SUBTRACT", None);
        doc.nodes[1].data.set("fillGeometry", geometry);
        doc.nodes[1].data.set("strokePaints", Val::Arr(vec![]));
        doc.nodes[3].kind = "RECTANGLE".into();
        doc.nodes[3].data.set("type", Val::Str("RECTANGLE".into()));
        let frame = render(&doc);
        assert_eq!(frame.stats.approximated_booleans, 1);
        assert_eq!(
            pixel(frame.pixmap.data_as_u8_slice(), 20, 20),
            [128, 128, 128, 255]
        );
    }
}

#[test]
fn empty_boolean_masks_clip_all_following_content() {
    for empty_list in [false, true] {
        let mut doc = boolean_doc("SUBTRACT", Some("fillGeometry"));
        doc.blobs.last_mut().unwrap().clear();
        doc.nodes[1].data.set("mask", Val::Bool(true));
        if empty_list {
            doc.nodes[1].data.set("fillGeometry", Val::Arr(vec![]));
        }
        let mut content = node(6, 1, "RECTANGLE");
        content.data.set("fillPaints", paint(0.0, 1.0, 0.0));
        let mut nodes = doc.nodes.clone();
        nodes.push(content);
        doc.set_nodes(nodes).unwrap();
        let frame = render(&doc);
        assert!(
            frame.pixmap.data_as_u8_slice().iter().all(|&b| b == 0),
            "list={empty_list}"
        );
        assert_eq!(frame.stats.masks, 1);
        assert_eq!(frame.stats.approximated_booleans, 0);
        #[cfg(feature = "parallel")]
        {
            let (recording, _) = Renderer::new().record(
                &doc,
                id(1),
                Affine::IDENTITY,
                figstudio_render::kurbo::Rect::new(0.0, 0.0, 80.0, 80.0),
                usize::MAX,
            );
            let (tile, _) = recording
                .unwrap()
                .render(&Viewport {
                    width: 80,
                    height: 80,
                    transform: Affine::IDENTITY,
                    background: None,
                })
                .unwrap();
            assert!(tile.pixmap.data_as_u8_slice().iter().all(|&b| b == 0));
        }
    }
}

#[test]
fn a_boolean_mask_without_usable_geometry_is_counted() {
    for geometry in [None, Some(Val::Arr(vec![obj(&[])]))] {
        let mut doc = boolean_doc("UNION", None);
        doc.nodes[1].data.set("mask", Val::Bool(true));
        if let Some(geometry) = geometry.clone() {
            doc.nodes[1].data.set("fillGeometry", geometry);
        }
        let frame = render(&doc);
        assert_eq!(frame.stats.approximated_booleans, 1, "{geometry:?}");
    }
}

#[test]
fn stroke_geometry_on_an_unstroked_node_is_not_decoded() {
    let skipped = |stroked: bool| {
        let mut doc = boolean_doc("UNION", Some("fillGeometry"));
        let mut shape = node(6, 1, "RECTANGLE");
        shape.data.set("fillPaints", paint(0.0, 1.0, 0.0));
        // A stale entry that does not decode.
        shape.data.set("strokeGeometry", Val::Arr(vec![obj(&[])]));
        if stroked {
            shape.data.set("strokePaints", paint(0.0, 0.0, 1.0));
        }
        let mut nodes = doc.nodes.clone();
        nodes.push(shape);
        doc.set_nodes(nodes).unwrap();
        render(&doc).stats.unsupported_paints
    };
    assert_eq!(
        skipped(true),
        skipped(false) + 1,
        "counted only when stroked"
    );
}

#[test]
fn subtract_of_two_rectangles_without_stored_geometry_draws_the_difference() {
    let mut result = node(2, 1, "BOOLEAN_OPERATION");
    result
        .data
        .set("booleanOperation", Val::Str("SUBTRACT".into()));
    result.data.set("fillPaints", paint(1.0, 0.0, 0.0));
    result.data.set("strokePaints", Val::Arr(vec![]));
    let mut bottom = node(3, 2, "RECTANGLE");
    bottom.data.set("size", size(40.0, 40.0));
    bottom.data.set("fillPaints", paint(0.5, 0.5, 0.5));
    let mut top = node(4, 2, "RECTANGLE");
    top.data.set("size", size(40.0, 40.0));
    top.data.set("fillPaints", paint(0.5, 0.5, 0.5));
    top.data.set(
        "transform",
        obj(&[
            ("m00", Val::Float(1.0)),
            ("m01", Val::Float(0.0)),
            ("m02", Val::Float(20.0)),
            ("m10", Val::Float(0.0)),
            ("m11", Val::Float(1.0)),
            ("m12", Val::Float(0.0)),
        ]),
    );
    let doc = document(vec![node(1, 0, "CANVAS"), result, bottom, top]);
    let frame = render(&doc);
    let px = frame.pixmap.data_as_u8_slice();
    assert_eq!(pixel(px, 10, 20), [255, 0, 0, 255], "bottom minus top");
    assert_eq!(pixel(px, 30, 20), [0, 0, 0, 0], "the cut-out is empty");
    assert_eq!(frame.stats.approximated_booleans, 0);
}

#[test]
fn an_operand_outside_the_boolean_box_is_not_hit() {
    let mut doc = boolean_doc("SUBTRACT", Some("fillGeometry"));
    // Unstroked, so the stored fill is the whole result.
    doc.nodes[1].data.set("strokePaints", Val::Arr(vec![]));
    // The first operand reaches past the 40×40 result.
    doc.nodes[2].data.set("size", size(70.0, 70.0));
    let mut behind = node(6, 1, "RECTANGLE");
    behind.data.set("size", size(80.0, 80.0));
    behind.data.set("fillPaints", paint(0.0, 1.0, 0.0));
    // Below the boolean (position "002") in z-order.
    behind.data.set(
        "parentIndex",
        obj(&[
            ("guid", id(1).to_val()),
            ("position", Val::Str("001".into())),
        ]),
    );
    let behind = figstudio_fig::Node::from_data(behind.data).unwrap();
    let mut nodes = doc.nodes.clone();
    nodes.push(behind);
    doc.set_nodes(nodes).unwrap();
    assert_eq!(
        figstudio_render::hit_test(&doc, id(1), (60.0, 60.0).into()),
        Some(id(6)),
        "the layer behind, not the hidden operand"
    );
    assert_eq!(
        figstudio_render::hit_test(&doc, id(1), (20.0, 20.0).into()),
        Some(id(5)),
        "inside the result, selection still drills into the operands"
    );
}

#[test]
fn a_fallback_boolean_operand_outside_its_box_is_still_hit() {
    let mut doc = boolean_doc("SUBTRACT", None);
    // Without a stored result the operands are painted whole, past the 40×40 box.
    doc.nodes[2].data.set("size", size(70.0, 70.0));
    assert_eq!(
        figstudio_render::hit_test(&doc, id(1), (60.0, 60.0).into()),
        Some(id(3)),
        "the painted operand"
    );
}

#[test]
fn a_fallback_boolean_still_draws_its_whole_stored_stroke() {
    let mut doc = boolean_doc("UNION", Some("strokeGeometry"));
    doc.nodes[1].data.set("strokePaints", paint(0.0, 0.0, 1.0));
    // The stored stroke half overlaps the grey operands; the fill result is missing.
    let blob = doc.blobs.last_mut().unwrap();
    for offset in [1, 10, 19, 28] {
        let x = f32::from_le_bytes(blob[offset..offset + 4].try_into().unwrap());
        blob[offset..offset + 4].copy_from_slice(&(x + 20.0).to_le_bytes());
    }
    doc.nodes[3].kind = "RECTANGLE".into();
    doc.nodes[3].data.set("type", Val::Str("RECTANGLE".into()));
    let frame = render(&doc);
    let px = frame.pixmap.data_as_u8_slice();
    assert_eq!(pixel(px, 10, 20), [128, 128, 128, 255], "operands stand in");
    assert_eq!(
        pixel(px, 30, 20),
        [0, 0, 255, 255],
        "the stroke is above the operands"
    );
    assert_eq!(pixel(px, 50, 20), [0, 0, 255, 255], "the stored stroke");
    assert_eq!(frame.stats.approximated_booleans, 1);
}

#[test]
fn an_unstroked_boolean_does_not_count_its_stale_stroke_geometry() {
    let skipped = |stale: bool| {
        let mut doc = boolean_doc("UNION", Some("fillGeometry"));
        doc.nodes[1].data.set("strokePaints", Val::Arr(vec![]));
        if stale {
            doc.nodes[1]
                .data
                .set("strokeGeometry", Val::Arr(vec![obj(&[])]));
        }
        let frame = render(&doc);
        assert_eq!(frame.stats.approximated_booleans, 0, "stale={stale}");
        frame.stats.unsupported_paints
    };
    assert_eq!(skipped(true), skipped(false));
}

/// A boolean whose operand reaches to 70×70 past its 40×40 box, drawing its stored result
/// when `stored`, otherwise falling back to its operands.
fn reaching_boolean(stored: bool) -> Document {
    let mut doc = boolean_doc("SUBTRACT", stored.then_some("fillGeometry"));
    doc.nodes[1].data.set("strokePaints", Val::Arr(vec![]));
    doc.nodes[2].data.set("size", size(70.0, 70.0));
    doc
}

#[test]
fn a_boolean_is_culled_by_its_box_only_when_it_draws_its_stored_result() {
    // The view shows only the part of the operand past the box.
    let view = |stored: bool| {
        Renderer::new().render(
            &reaching_boolean(stored),
            id(1),
            &Viewport {
                width: 80,
                height: 80,
                transform: Affine::translate((-50.0, -50.0)),
                background: None,
            },
        )
    };
    let fallback = view(false);
    assert_eq!(
        pixel(fallback.pixmap.data_as_u8_slice(), 5, 5),
        [128, 128, 128, 255],
        "a fallback paints the operand past the box"
    );
    let stored = view(true);
    assert_eq!(pixel(stored.pixmap.data_as_u8_slice(), 5, 5), [0, 0, 0, 0]);
    assert_eq!(
        stored.stats.culled, 1,
        "a stored result is culled by its box"
    );
}

#[test]
fn page_bounds_cover_a_boolean_operand_only_when_it_is_drawn() {
    let right = |stored: bool| {
        figstudio_render::content_bounds(&reaching_boolean(stored), id(1))
            .unwrap()
            .x1
    };
    assert!(right(false) >= 70.0, "a fallback paints its operand whole");
    assert!(
        right(true) < 45.0,
        "a stored result paints only inside its box"
    );
}

#[test]
fn page_bounds_keep_a_stored_boolean_shadow() {
    let mut doc = reaching_boolean(true);
    let shadow = obj(&[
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
            obj(&[("x", Val::Float(20.0)), ("y", Val::Float(0.0))]),
        ),
        ("radius", Val::Float(0.0)),
        ("spread", Val::Float(0.0)),
    ]);
    doc.nodes[1].data.set("effects", Val::Arr(vec![shadow]));
    let bounds = figstudio_render::content_bounds(&doc, id(1)).unwrap();
    assert!(
        bounds.x1 >= 60.0,
        "the shadow past the box is painted: {bounds:?}"
    );
}

#[test]
fn a_stored_boolean_aligns_an_inside_stroke_to_its_result() {
    let mut doc = boolean_doc("UNION", Some("fillGeometry"));
    doc.nodes[1].data.set("strokePaints", paint(0.0, 0.0, 1.0));
    doc.nodes[1].data.set("strokeWeight", Val::Float(4.0));
    doc.nodes[1]
        .data
        .set("strokeAlign", Val::Str("INSIDE".into()));
    // Stored as Figma stores it: centred on the edge at twice the weight (here the right one).
    let mut band = Vec::new();
    for (op, x, y) in [
        (1, 36.0_f32, 0.0_f32),
        (2, 44.0, 0.0),
        (2, 44.0, 40.0),
        (2, 36.0, 40.0),
    ] {
        band.push(op);
        band.extend(x.to_le_bytes());
        band.extend(y.to_le_bytes());
    }
    band.push(0);
    let index = doc.blobs.len() as i64;
    doc.blobs.push(band);
    doc.nodes[1].data.set(
        "strokeGeometry",
        Val::Arr(vec![obj(&[("commandsBlob", Val::Int(index))])]),
    );
    let frame = render(&doc);
    let px = frame.pixmap.data_as_u8_slice();
    assert_eq!(pixel(px, 38, 20), [0, 0, 255, 255], "inside the result");
    assert_eq!(pixel(px, 42, 20)[3], 0, "nothing outside the result");
    assert_eq!(frame.stats.approximated_strokes, 0);
}
