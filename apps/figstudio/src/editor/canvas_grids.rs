//! Layout grids drawn over the selected frame. Figma shows them in the editor and never exports
//! them. Each grid uses its own colour (with alpha) and visibility.

use egui::{Color32, Painter, Rect, Shape, Stroke, pos2};
use figstudio_fig::Val;
use figstudio_render::absolute_transform;
use figstudio_render::kurbo::Point;

use super::widgets::rgba_of;
use crate::tab::Tab;

/// Most lines drawn along one axis of a square grid. A finer grid draws only this many.
/// shortcut: a square grid finer than this on a large frame is cut short, clip it to the
/// visible area when fine grids matter.
const MAX_LINES: usize = 400;

/// The `(start, end)` spans along an axis of length `extent` for `count` stripes of `size`
/// with `gutter` between them. `align` is Figma's stored alignment: stretch fills the axis
/// between `offset` margins, min starts at `offset`, max ends `offset` from the far edge,
/// and center centres the run.
pub(super) fn stripe_spans(
    count: usize,
    size: f64,
    gutter: f64,
    offset: f64,
    align: &str,
    extent: f64,
) -> Vec<(f64, f64)> {
    if count == 0 || ![size, gutter, offset, extent].iter().all(|v| v.is_finite()) || extent <= 0. {
        return Vec::new();
    }
    let count = count.min(1000);
    let n = count as f64;
    let total = n * size + (n - 1.0) * gutter;
    let (cell, start) = match align.to_ascii_uppercase().as_str() {
        "STRETCH" => (
            ((extent - 2.0 * offset - (n - 1.0) * gutter) / n).max(0.0),
            offset,
        ),
        "MAX" => (size, extent - offset - total),
        "CENTER" => (size, (extent - total) / 2.0),
        _ => (size, offset),
    };
    (0..count)
        .filter_map(|i| {
            let s = start + i as f64 * (cell + gutter);
            let clipped = (s.max(0.), (s + cell).min(extent));
            (clipped.1 > clipped.0).then_some(clipped)
        })
        .collect()
}

/// Draw the selected frame's visible guides within its local bounds.
pub(super) fn paint(painter: &Painter, rect: Rect, tab: &Tab) {
    let Some(id) = tab.selection else {
        return;
    };
    let Some(node) = tab.doc.node(id) else {
        return;
    };
    let grids = node
        .data
        .get("layoutGrids")
        .map(Val::items)
        .unwrap_or_default();
    let (w, h) = figstudio_render::geom::size(&node.data);
    if grids.is_empty() || w <= 0.0 || h <= 0.0 {
        return;
    }
    let tf = absolute_transform(&tab.doc, id);
    let to_screen = |x: f64, y: f64| {
        let p = tf * Point::new(x, y);
        tab.view.to_screen(rect.min, pos2(p.x as f32, p.y as f32))
    };
    for grid in grids {
        if grid.flag("visible") == Some(false) {
            continue;
        }
        let color = grid.get("color");
        let alpha = color.and_then(|c| c.num("a")).map_or(1.0, f64::from);
        let [r, g, b, a] = rgba_of(color, alpha);
        let tint = Color32::from_rgba_unmultiplied(r, g, b, a);
        let num = |key: &str| grid.num(key).map(f64::from);
        if grid.text("pattern") != Some("STRIPES") {
            let size = num("sectionSize").unwrap_or(10.0);
            if size <= 0.0 {
                continue;
            }
            let (nx, ny) = ((w / size).floor() as usize, (h / size).floor() as usize);
            let stroke = Stroke::new(1.0, tint);
            if nx <= MAX_LINES {
                for k in 0..=nx {
                    let x = k as f64 * size;
                    painter.line_segment([to_screen(x, 0.0), to_screen(x, h)], stroke);
                }
            }
            if ny <= MAX_LINES {
                for k in 0..=ny {
                    let y = k as f64 * size;
                    painter.line_segment([to_screen(0.0, y), to_screen(w, y)], stroke);
                }
            }
            continue;
        }
        let count = num("numSections").map_or(5, |n| n.max(1.0) as usize);
        let size = num("sectionSize").unwrap_or(10.0);
        let gutter = num("gutterSize").unwrap_or(0.0);
        let offset = num("offset").unwrap_or(0.0);
        let align = grid.text("type").unwrap_or("STRETCH");
        let vertical = grid.text("axis") == Some("Y");
        let extent = if vertical { h } else { w };
        for (s0, s1) in stripe_spans(count, size, gutter, offset, align, extent) {
            let corners = if vertical {
                [(0.0, s0), (w, s0), (w, s1), (0.0, s1)]
            } else {
                [(s0, 0.0), (s1, 0.0), (s1, h), (s0, h)]
            };
            let points = corners.map(|(x, y)| to_screen(x, y)).to_vec();
            painter.add(Shape::convex_polygon(points, tint, Stroke::NONE));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::stripe_spans;

    fn approx(spans: &[(f64, f64)], want: &[(f64, f64)]) {
        assert_eq!(spans.len(), want.len());
        for (a, b) in spans.iter().zip(want) {
            assert!(
                (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9,
                "{a:?} != {b:?}"
            );
        }
    }

    #[test]
    fn guide_bands_are_clipped_to_the_frame_and_bounded() {
        approx(
            &stripe_spans(3, 50., 10., 20., "MIN", 100.),
            &[(20., 70.), (80., 100.)],
        );
        approx(
            &stripe_spans(3, 50., 10., 20., "MAX", 100.),
            &[(0., 20.), (30., 80.)],
        );
        assert!(stripe_spans(1001, 1., 0., 0., "STRETCH", 4000.).len() <= 1000);
    }

    #[test]
    fn stretch_fills_the_axis_between_the_margins() {
        approx(
            &stripe_spans(4, 0.0, 20.0, 10.0, "STRETCH", 300.0),
            &[(10.0, 65.0), (85.0, 140.0), (160.0, 215.0), (235.0, 290.0)],
        );
    }

    #[test]
    fn max_ends_its_run_offset_from_the_far_edge() {
        approx(
            &stripe_spans(3, 50.0, 10.0, 10.0, "MAX", 200.0),
            &[(20.0, 70.0), (80.0, 130.0), (140.0, 190.0)],
        );
    }

    #[test]
    fn center_centres_the_run_and_min_starts_at_the_offset() {
        approx(
            &stripe_spans(3, 50.0, 10.0, 0.0, "CENTER", 200.0),
            &[(15.0, 65.0), (75.0, 125.0), (135.0, 185.0)],
        );
        approx(
            &stripe_spans(3, 50.0, 10.0, 10.0, "MIN", 200.0),
            &[(10.0, 60.0), (70.0, 120.0), (130.0, 180.0)],
        );
    }
}
