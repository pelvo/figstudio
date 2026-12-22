//! The Edit image math: a corner drag scales about the opposite corner, a pan translates, and the
//! stored transform round-trips through the renderer's placement.

use figstudio_fig::{Obj, Val};
use figstudio_render::geom::crop_placement;
use figstudio_render::kurbo::{Affine, Point, Vec2};

use super::*;

fn assert_close(a: Affine, b: Affine) {
    for (x, y) in a.as_coeffs().iter().zip(b.as_coeffs()) {
        assert!((x - y).abs() < 1e-9, "{a:?} != {b:?}");
    }
}

/// A 100 × 50 image whose top-left sits at (10, 20) in node units.
fn sample() -> (Affine, [Point; 4]) {
    let start = Affine::translate((10.0, 20.0));
    let corners = [(0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (0.0, 50.0)]
        .map(|(x, y)| start * Point::new(x, y));
    (start, corners)
}

#[test]
fn a_corner_drag_scales_uniformly_about_the_opposite_corner() {
    let (start, corners) = sample();
    // The bottom-right corner (index 2) is dragged onto the diagonal at twice its size.
    let placed = scale_about_opposite(start, corners, 2, Point::new(210.0, 120.0)).unwrap();
    assert_close(placed, Affine::translate((10.0, 20.0)) * Affine::scale(2.0));
    assert!(
        (placed * Point::ZERO).distance(corners[0]) < 1e-9,
        "the top-left stays put"
    );
}

#[test]
fn a_corner_dragged_off_the_diagonal_lands_on_it() {
    let (start, corners) = sample();
    // (210, 170) is (200, 150) from the anchor at (10, 20); it projects onto the diagonal at 2.2
    // times the size, so the corner lands at (230, 130).
    let placed = scale_about_opposite(start, corners, 2, Point::new(210.0, 170.0)).unwrap();
    assert!((placed * Point::new(100.0, 50.0)).distance(Point::new(230.0, 130.0)) < 1e-9);
    assert!((placed * Point::ZERO).distance(corners[0]) < 1e-9);
}

#[test]
fn a_corner_drag_past_the_anchor_stops_at_the_minimum_scale() {
    let (start, corners) = sample();
    let placed = scale_about_opposite(start, corners, 2, Point::new(0.0, 0.0)).unwrap();
    assert_close(
        placed,
        Affine::translate((10.0, 20.0)) * Affine::scale(MIN_SCALE),
    );
}

#[test]
fn a_pan_translates_the_image_and_keeps_its_size() {
    let (start, corners) = sample();
    let moved = pan(start, Vec2::new(5.0, -3.0));
    assert_close(moved, Affine::translate((15.0, 17.0)));
    assert!((moved * Point::new(100.0, 50.0)).distance(corners[2] + Vec2::new(5.0, -3.0)) < 1e-9);
}

#[test]
fn the_stored_transform_round_trips_through_the_renderers_placement() {
    let stored = [[0.5, 0.0, 0.25], [0.0, 0.5, 0.1]];
    let natural = (120.0, 80.0);
    let matrix = Affine::new([0.5, 0.0, 0.0, 0.5, 0.25, 0.1]);
    let placement = crop_placement(matrix, 60.0, 40.0, natural);
    let rows = stored_matrix(placement, 60.0, 40.0, natural);
    for (row, expected) in rows.iter().zip(stored) {
        for (x, y) in row.iter().zip(expected) {
            assert!((x - y).abs() < 1e-9, "{rows:?}");
        }
    }
}

/// A visible Figma IMAGE paint with a Crop scale.
fn crop_paint() -> Val {
    let mut paint = Obj::new();
    paint.insert("type", Val::Enum("IMAGE"));
    paint.insert("imageScaleMode", Val::Enum("STRETCH"));
    paint.insert("visible", Val::Bool(true));
    Val::Obj(paint)
}

fn solid_paint() -> Val {
    let mut paint = Obj::new();
    paint.insert("type", Val::Enum("SOLID"));
    paint.insert("visible", Val::Bool(true));
    Val::Obj(paint)
}

/// A layer whose fill list is `paints`, stored in file order (top paint last).
fn layer(paints: Vec<Val>) -> Val {
    let mut node = Obj::new();
    node.insert("fillPaints", Val::Arr(paints));
    Val::Obj(node)
}

#[test]
fn the_top_visible_fill_decides_whether_the_image_is_editable() {
    assert_eq!(editable_index(&layer(vec![crop_paint()])), Some(0));
    // Figma's top paint is the last stored: a solid above the image blocks Edit image.
    assert_eq!(
        editable_index(&layer(vec![crop_paint(), solid_paint()])),
        None
    );
    assert_eq!(
        editable_index(&layer(vec![solid_paint(), crop_paint()])),
        Some(1)
    );
    // A hidden paint above the image does not count.
    let mut hidden = Obj::new();
    hidden.insert("type", Val::Enum("SOLID"));
    hidden.insert("visible", Val::Bool(false));
    assert_eq!(
        editable_index(&layer(vec![crop_paint(), Val::Obj(hidden)])),
        Some(0)
    );
}

#[test]
fn a_fit_or_fill_image_is_not_editable_on_the_canvas() {
    let mut paint = Obj::new();
    paint.insert("type", Val::Enum("IMAGE"));
    paint.insert("imageScaleMode", Val::Enum("FIT"));
    assert_eq!(editable_index(&layer(vec![Val::Obj(paint)])), None);
}
