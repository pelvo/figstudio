//! Edit image: on-canvas placement of a Crop image fill. The placement comes from the renderer
//! (`geom::crop_placement`), so the outline shows where the pixels are drawn. This module only
//! moves that placement (pan) or scales it about a corner, and turns the result back into the
//! stored transform.

use figstudio_fig::Val;
use figstudio_fig::edit::PaintSlot;
use figstudio_render::geom::{affine, crop_matrix, crop_placement};
use figstudio_render::kurbo::{Affine, Point, Vec2};

/// shortcut: a corner drag cannot shrink the image past 1% of the size it began at (below that
/// the image would vanish or flip), upgrade if a drag has to shrink it further.
const MIN_SCALE: f64 = 0.01;

/// The index of the top visible paint in a fill list. Figma stores the top paint last.
fn top_visible(list: &Val) -> Option<usize> {
    list.items()
        .iter()
        .rposition(|paint| paint.flag("visible") != Some(false))
}

/// The paint the on-canvas image editor works on: the top visible Fill of an unlocked layer,
/// when that paint is a Crop image. Returns its index in the fill list.
pub(crate) fn editable_index(data: &Val) -> Option<usize> {
    if data.flag("locked") == Some(true) {
        return None;
    }
    let list = data.get(PaintSlot::Fill.field())?;
    let index = top_visible(list)?;
    let paint = list.items().get(index)?;
    (paint.text("type") == Some("IMAGE") && paint.text("imageScaleMode") == Some("STRETCH"))
        .then_some(index)
}

/// The image's size in pixels: Figma's stored original, else the layer's size.
/// shortcut: without `originalImageWidth`/`Height` the outline assumes the image fills the layer,
/// while the renderer reads the decoded file; upgrade by reading the decoded size here too.
pub(crate) fn natural_size(paint: &Val, w: f64, h: f64) -> (f64, f64) {
    match (
        paint.num("originalImageWidth"),
        paint.num("originalImageHeight"),
    ) {
        (Some(iw), Some(ih)) if iw >= 1.0 && ih >= 1.0 => (f64::from(iw), f64::from(ih)),
        _ => (w, h),
    }
}

/// Where the renderer places this Crop paint in a `w × h` layer.
pub(crate) fn placement(paint: &Val, w: f64, h: f64) -> Affine {
    crop_placement(
        affine(paint.get("transform")),
        w,
        h,
        natural_size(paint, w, h),
    )
}

/// The image's corners in node units, clockwise from the top-left.
pub(crate) fn corners(paint: &Val, w: f64, h: f64, placement: Affine) -> [Point; 4] {
    let (iw, ih) = natural_size(paint, w, h);
    [(0.0, 0.0), (iw, 0.0), (iw, ih), (0.0, ih)].map(|(x, y)| placement * Point::new(x, y))
}

/// The placement moved by `delta` node units.
pub(crate) fn pan(start: Affine, delta: Vec2) -> Affine {
    Affine::translate(delta) * start
}

/// The placement scaled uniformly about the corner opposite `corner` (an index into the array
/// [`corners`] returns). The grabbed corner follows `to` along its diagonal. `None` when the
/// image has no area to scale.
pub(crate) fn scale_about_opposite(
    start: Affine,
    corners: [Point; 4],
    corner: usize,
    to: Point,
) -> Option<Affine> {
    let anchor = corners[(corner + 2) % 4];
    let diagonal = corners[corner] - anchor;
    let len2 = diagonal.hypot2();
    if len2 < 1e-12 {
        return None;
    }
    let s = ((to - anchor).dot(diagonal) / len2).max(MIN_SCALE);
    Some(
        Affine::translate(anchor.to_vec2())
            * Affine::scale(s)
            * Affine::translate(-anchor.to_vec2())
            * start,
    )
}

/// The six matrix values Figma stores for `placement` (`m00 m01 m02 / m10 m11 m12`).
pub(crate) fn stored_matrix(
    placement: Affine,
    w: f64,
    h: f64,
    natural: (f64, f64),
) -> [[f64; 3]; 2] {
    let [a, b, c, d, e, f] = crop_matrix(placement, w, h, natural).as_coeffs();
    [[a, c, e], [b, d, f]]
}

#[cfg(test)]
#[path = "image_edit_tests.rs"]
mod tests;
