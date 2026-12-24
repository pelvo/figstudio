//! A slice exports the content under its box, clipped to that box at the requested scale. On
//! the canvas it draws nothing of its own.

#[path = "common/edit.rs"]
mod edit_common;

use edit_common::{create_shape, empty_page_doc};
use figstudio_render::{Frame, Renderer, Viewport, kurbo::Affine};

/// The RGBA bytes of pixel `(x, y)` in premultiplied form.
fn pixel(frame: &Frame, x: usize, y: usize) -> [u8; 4] {
    let w = usize::from(frame.pixmap.width());
    let at = (y * w + x) * 4;
    frame.pixmap.data_as_u8_slice()[at..at + 4]
        .try_into()
        .unwrap()
}

#[test]
fn slice_export_shows_the_content_under_its_box_at_scale() {
    let (mut doc, page, mut history) = empty_page_doc("Slices");
    create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [0.0, 0.0, 120.0, 120.0],
        Some("#FF0000"),
    );
    let slice = create_shape(
        &mut doc,
        &mut history,
        "SLICE",
        page,
        [100.0, 100.0, 80.0, 60.0],
        None,
    );

    let mut renderer = Renderer::new();
    let frame = renderer
        .render_export_complete(&doc, slice, 1.0, None, |_| None)
        .expect("a slice over a red rectangle exports");
    assert_eq!(
        (frame.pixmap.width(), frame.pixmap.height()),
        (80, 60),
        "the export is the slice size at scale 1"
    );
    // Page (100, 100) is inside the red box; page (140, 130) is past its edge.
    assert_eq!(pixel(&frame, 0, 0), [255, 0, 0, 255]);
    assert_eq!(
        pixel(&frame, 40, 30)[3],
        0,
        "content past the red box stays clear"
    );

    let frame = renderer
        .render_export_complete(&doc, slice, 2.0, None, |_| None)
        .expect("a slice exports at 2x");
    assert_eq!((frame.pixmap.width(), frame.pixmap.height()), (160, 120));
    assert_eq!(pixel(&frame, 0, 0), [255, 0, 0, 255]);
    assert_eq!(
        pixel(&frame, 100, 0)[3],
        0,
        "page x 150 is past the red box"
    );
}

#[test]
fn slice_svg_export_is_the_slice_box_with_the_content_under_it() {
    let (mut doc, page, mut history) = empty_page_doc("Slices");
    create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [0.0, 0.0, 120.0, 120.0],
        Some("#FF0000"),
    );
    let slice = create_shape(
        &mut doc,
        &mut history,
        "SLICE",
        page,
        [100.0, 100.0, 80.0, 60.0],
        None,
    );

    let svg = Renderer::new()
        .render_export_svg_complete(&doc, slice, 1.0, None, usize::MAX, |_| None)
        .expect("a slice exports as SVG");
    assert_eq!((svg.width, svg.height), (80.0, 60.0));
    assert!(
        svg.markup.to_ascii_lowercase().contains("#ff0000"),
        "the red box under the slice is in the markup"
    );
}

#[test]
fn a_slice_draws_nothing_on_the_canvas() {
    let (mut doc, page, mut history) = empty_page_doc("Slices");
    create_shape(
        &mut doc,
        &mut history,
        "SLICE",
        page,
        [20.0, 20.0, 100.0, 100.0],
        None,
    );

    let frame = Renderer::new().render(
        &doc,
        page,
        &Viewport {
            width: 200,
            height: 200,
            transform: Affine::IDENTITY,
            background: None,
        },
    );
    let drawn = frame
        .pixmap
        .data_as_u8_slice()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] > 0)
        .count();
    assert_eq!(drawn, 0, "a slice is not paint");
}

#[test]
fn still_exports_can_scale_below_one_percent_without_losing_the_short_side() {
    let (mut doc, page, mut history) = empty_page_doc("Small exports");
    let mut renderer = Renderer::new();
    for (kind, height, expected) in [("FRAME", 500., 2), ("SLICE", 500., 2), ("FRAME", 0.25, 1)] {
        let id = create_shape(
            &mut doc,
            &mut history,
            kind,
            page,
            [0., 0., 1000., height],
            None,
        );
        let frame = renderer
            .render_export_complete(&doc, id, 0.004, None, |_| None)
            .unwrap();
        assert_eq!(
            (frame.pixmap.width(), frame.pixmap.height()),
            (4, expected),
            "{kind}"
        );
        let svg = renderer
            .render_export_svg_complete(&doc, id, 0.004, None, usize::MAX, |_| None)
            .unwrap();
        let dimensions = format!(r#"width="4" height="{expected}" viewBox="#);
        assert!(svg.markup.contains(&dimensions), "{kind}: {}", svg.markup);
    }
}

#[test]
fn still_export_rejects_invalid_scales_and_keeps_the_side_cap() {
    let (mut doc, page, mut history) = empty_page_doc("Scale limits");
    let id = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0., 0., 1000., 500.],
        None,
    );
    let mut renderer = Renderer::new();
    for scale in [0., -1., f64::NAN, f64::INFINITY] {
        assert!(
            renderer
                .render_export_complete(&doc, id, scale, None, |_| None)
                .is_none()
        );
        assert!(
            renderer
                .render_export_svg_complete(&doc, id, scale, None, usize::MAX, |_| None)
                .is_none()
        );
    }
    let svg = renderer
        .render_export_svg_complete(&doc, id, 100., None, usize::MAX, |_| None)
        .unwrap();
    assert!(svg.width <= f64::from(figstudio_render::MAX_SIDE));
    let preview = renderer.render_fit(&doc, id, 0.004, 0., None).unwrap();
    // The fitted view rounds up the padded content at its 1% zoom floor.
    assert_eq!((preview.pixmap.width(), preview.pixmap.height()), (11, 6));
}
