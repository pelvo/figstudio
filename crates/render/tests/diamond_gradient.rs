//! A diamond gradient colours a point by its L1 distance from the centre, is drawn exactly (not
//! counted as approximated), and a singular paint transform draws nothing without panicking.
mod common;
use common::*;
use figstudio_fig::{Document, Val};
use figstudio_render::{Renderer, Stats, Viewport};
use vello_cpu::kurbo::Affine;

fn stop(position: f64, grey: f64) -> Val {
    obj(&[
        ("position", Val::Float(position)),
        (
            "color",
            obj(&[
                ("r", Val::Float(grey)),
                ("g", Val::Float(grey)),
                ("b", Val::Float(grey)),
                ("a", Val::Float(1.0)),
            ]),
        ),
    ])
}

/// An 80x80 rectangle filled with a black-to-white diamond gradient, with `transform` on the
/// paint if given.
fn doc(transform: Option<Val>) -> Document {
    let mut paint = obj(&[
        ("type", Val::Str("GRADIENT_DIAMOND".into())),
        ("stops", Val::Arr(vec![stop(0.0, 0.0), stop(1.0, 1.0)])),
    ]);
    if let Some(transform) = transform {
        paint.set("transform", transform);
    }
    let mut rect = node(2, 1, "RECTANGLE");
    rect.data.set("size", size(80.0, 80.0));
    rect.data.set("fillPaints", Val::Arr(vec![paint]));
    document(vec![node(1, 0, "CANVAS"), rect])
}

fn render(doc: &Document) -> (Vec<u8>, Stats) {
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
fn points_at_equal_l1_distance_from_the_centre_share_a_colour() {
    let (px, _) = render(&doc(None));
    // From the centre (40, 40) by L1 distance all three are 30 units, so t = 30 / 40 = 0.75 and
    // the grey is 0.75 * 255. Their Euclidean distances are 29.5, 22.2 and 29.5: a radial
    // gradient would colour the middle one differently.
    for (x, y) in [(10, 40), (20, 29), (40, 10)] {
        let grey = pixel(&px, x, y)[0];
        assert!(
            grey.abs_diff(191) <= 3,
            "pixel ({x}, {y}) should be grey 191 (t = 0.75), got {grey}"
        );
    }
}

#[test]
fn a_diamond_gradient_is_not_counted_as_approximated() {
    let (_, stats) = render(&doc(None));
    assert_eq!(stats.approximated_paints, 0, "{stats:?}");
    assert_eq!(stats.unsupported_paints, 0, "{stats:?}");
}

#[test]
fn a_diamond_gradient_exports_to_svg_as_an_embedded_image() {
    let svg = Renderer::new()
        .render_export_svg_complete(&doc(None), id(1), 1.0, None, usize::MAX, |_| None)
        .unwrap();
    assert!(svg.markup.contains("<image "), "{}", svg.markup);
    assert!(!svg.markup.contains("Gradient"), "{}", svg.markup);
}

#[test]
fn a_singular_paint_transform_draws_nothing_and_does_not_panic() {
    let singular = obj(&[
        ("m00", Val::Float(0.0)),
        ("m01", Val::Float(0.0)),
        ("m10", Val::Float(0.0)),
        ("m11", Val::Float(0.0)),
    ]);
    let (px, stats) = render(&doc(Some(singular)));
    assert_eq!(stats.unsupported_paints, 1, "{stats:?}");
    assert_eq!(stats.approximated_paints, 0, "{stats:?}");
    assert_eq!(pixel(&px, 40, 40)[3], 0, "nothing should be drawn");
}
