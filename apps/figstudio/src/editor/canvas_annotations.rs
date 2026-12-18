//! Annotation badges and measurement lines drawn over the selected layers. Like layout grids,
//! these are editor-only: they are never exported.
//!
//! A measurement belongs to the layer it leaves from, so only the selected layers' own lines
//! are drawn. Each line joins the midpoints of two sides in page space and is labelled with
//! its length, so it follows the layers when they move.

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, pos2};
use figstudio_fig::{Document, Guid, Val};
use figstudio_render::absolute_transform;
use figstudio_render::kurbo::Point;

use crate::tab::Tab;
use crate::theme;

/// Radius of an annotation badge, in screen pixels.
const BADGE_RADIUS: f32 = 9.0;
/// Vertical screen gap between the badges of one layer.
const BADGE_STEP: f32 = 20.0;

/// The midpoint of `side` on a `w` by `h` box, in that box's own space.
fn side_point(side: &str, w: f64, h: f64) -> Option<(f64, f64)> {
    Some(match side {
        "TOP" => (w / 2.0, 0.0),
        "BOTTOM" => (w / 2.0, h),
        "LEFT" => (0.0, h / 2.0),
        "RIGHT" => (w, h / 2.0),
        _ => return None,
    })
}

/// The side across from `side`: the far edge of the other layer when a line is not to the
/// same side.
fn opposite(side: &str) -> &'static str {
    match side {
        "TOP" => "BOTTOM",
        "BOTTOM" => "TOP",
        "LEFT" => "RIGHT",
        _ => "LEFT",
    }
}

/// `point` of layer `id` (in its own space) as a page-space point.
fn page_point(doc: &Document, id: Guid, (x, y): (f64, f64)) -> Point {
    absolute_transform(doc, id) * Point::new(x, y)
}

/// A distance as the line's label: whole numbers without a decimal point.
fn length_text(d: f64) -> String {
    format!("{d:.1}").trim_end_matches(".0").to_string()
}

fn enum_text(v: Option<&Val>) -> Option<&str> {
    match v? {
        Val::Enum(s) => Some(s),
        _ => None,
    }
}

/// Draws badges and measurement lines of the selected layers.
pub(super) fn paint(painter: &Painter, rect: Rect, tab: &Tab) {
    let to_screen =
        |p: Point| -> Pos2 { tab.view.to_screen(rect.min, pos2(p.x as f32, p.y as f32)) };
    for id in tab.selected() {
        let Some(node) = tab.doc.node(id) else {
            continue;
        };
        let (w, h) = figstudio_render::geom::size(&node.data);
        let annotations = node
            .data
            .get("annotations")
            .map(Val::items)
            .unwrap_or_default();
        for (i, _) in annotations.iter().enumerate() {
            let corner = to_screen(page_point(&tab.doc, id, (w, 0.0)));
            let at = corner + egui::vec2(0.0, BADGE_STEP * i as f32);
            painter.circle_filled(at, BADGE_RADIUS, theme::ACCENT);
            painter.text(
                at,
                Align2::CENTER_CENTER,
                (i + 1).to_string(),
                FontId::proportional(10.0),
                Color32::WHITE,
            );
        }
        let measurements = node
            .data
            .get("measurements")
            .map(Val::items)
            .unwrap_or_default();
        for m in measurements {
            let Some(to) = m.get("toNode").and_then(Val::as_guid) else {
                continue;
            };
            let Some(to_node) = tab.doc.node(to) else {
                continue;
            };
            let Some(side) = enum_text(m.get("fromNodeSide")) else {
                continue;
            };
            let same = m.flag("toSameSide") == Some(true);
            let to_side = if same { side } else { opposite(side) };
            let (tw, th) = figstudio_render::geom::size(&to_node.data);
            let (Some(from_local), Some(to_local)) =
                (side_point(side, w, h), side_point(to_side, tw, th))
            else {
                continue;
            };
            let a = page_point(&tab.doc, id, from_local);
            let b = page_point(&tab.doc, to, to_local);
            let distance = (a.x - b.x).hypot(a.y - b.y);
            let (sa, sb) = (to_screen(a), to_screen(b));
            painter.line_segment([sa, sb], Stroke::new(1.0, theme::ACCENT));
            painter.text(
                sa.lerp(sb, 0.5),
                Align2::CENTER_BOTTOM,
                length_text(distance),
                FontId::proportional(11.0),
                theme::ACCENT,
            );
        }
    }
}
