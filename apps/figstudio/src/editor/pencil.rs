//! The Pencil tool: a drag collects page points; on release they become one open vector with
//! a 1 pt stroke and no fill. The geometry (simplify, fit) is pure and tested in `pencil_tests`.

use egui::{CursorIcon, Pos2, Rect, Stroke, Vec2};
use figstudio_fig::edit::vector_net::{VectorNetwork, VectorSegment, VectorVertex};

use super::canvas_select::Pointer;
use super::vector_edit::add_stroke_layer;
use crate::canvas::Tool;
use crate::tab::Tab;
use crate::theme;

/// A drag shorter than this many screen points makes no layer.
const MIN_DRAG_PX: f32 = 4.0;
/// How far the simplified path may stray from the pointer's path, in screen points.
const TOLERANCE_PX: f32 = 1.0;
/// Pointer samples closer than this many screen points to the last one are skipped.
const SAMPLE_PX: f32 = 1.0;

/// The stroke being drawn: page points in pointer order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PencilStroke {
    pub points: Vec<Pos2>,
}

/// The Pencil tool on the canvas. A press starts a stroke, its release makes the layer and
/// returns the toolbar to Select (as the creation tools do).
pub(super) fn gesture(
    rect: Rect,
    tab: &mut Tab,
    tool: &mut Tool,
    p: &Pointer,
) -> Option<CursorIcon> {
    let origin = rect.min;
    let zoom = tab.view.zoom;
    if p.pressed
        && let Some(pos) = p.pos
    {
        tab.pencil = Some(PencilStroke {
            points: vec![tab.view.to_page(origin, pos)],
        });
    } else if let Some(pos) = p.pos
        && let Some(stroke) = tab.pencil.as_mut()
        && (p.down || p.released)
    {
        let page = tab.view.to_page(origin, pos);
        if stroke
            .points
            .last()
            .is_none_or(|last| last.distance(page) * zoom >= SAMPLE_PX)
        {
            stroke.points.push(page);
        }
    }
    let ended = p.released || (!p.pressed && !p.down);
    if ended && let Some(stroke) = tab.pencil.take() {
        *tool = Tool::Select;
        add_layer(tab, &stroke.points);
    }
    Some(CursorIcon::Crosshair)
}

/// The stroke so far, as a polyline.
pub(super) fn paint(painter: &egui::Painter, rect: Rect, tab: &Tab) {
    let Some(stroke) = &tab.pencil else { return };
    let screen = stroke
        .points
        .iter()
        .map(|q| tab.view.to_screen(rect.min, *q))
        .collect();
    painter.add(egui::Shape::line(screen, Stroke::new(1.0, theme::ACCENT)));
}

/// Makes the stroke a vector layer, unless the drag is too short.
fn add_layer(tab: &mut Tab, points: &[Pos2]) {
    if length(points) * tab.view.zoom < MIN_DRAG_PX {
        return;
    }
    let simplified = simplify(points, TOLERANCE_PX / tab.view.zoom);
    add_stroke_layer(tab, network(&simplified), "Draw pencil stroke");
}

/// The length of the polyline through `points`.
fn length(points: &[Pos2]) -> f32 {
    points.windows(2).map(|w| w[0].distance(w[1])).sum()
}

/// Ramer–Douglas–Peucker: keeps the points whose removal would move the path more than
/// `tolerance` away from the input. The first and last points are always kept.
fn simplify(points: &[Pos2], tolerance: f32) -> Vec<Pos2> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    // A stack instead of recursion: a long stroke must not overflow the thread's stack.
    let mut spans = vec![(0, points.len() - 1)];
    while let Some((a, b)) = spans.pop() {
        let mut farthest: Option<(usize, f32)> = None;
        for (i, &p) in points.iter().enumerate().take(b).skip(a + 1) {
            let d = distance_to_segment(p, points[a], points[b]);
            if farthest.is_none_or(|(_, best)| d > best) {
                farthest = Some((i, d));
            }
        }
        if let Some((i, d)) = farthest
            && d > tolerance
        {
            keep[i] = true;
            spans.push((a, i));
            spans.push((i, b));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(p, k)| k.then_some(*p))
        .collect()
}

fn distance_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab: Vec2 = b - a;
    let len_sq = ab.length_sq();
    let t = if len_sq > 0.0 {
        ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + ab * t)
}

/// An open network through `points` (page units). Each segment is a cubic whose handles
/// follow the Catmull-Rom spline through the points, so the curve passes through every point
/// with no corners. Fewer than two points give an empty network.
fn network(points: &[Pos2]) -> VectorNetwork {
    let vertices = points
        .iter()
        .map(|q| VectorVertex {
            style: 0,
            x: q.x,
            y: q.y,
        })
        .collect();
    let n = points.len();
    let segments = if n < 2 {
        Vec::new()
    } else {
        let at = |i: isize| points[i.clamp(0, n as isize - 1) as usize];
        (0..n - 1)
            .map(|i| {
                let i = i as isize;
                let (prev, from, to, next) = (at(i - 1), at(i), at(i + 1), at(i + 2));
                let start = (to - prev) / 6.0;
                let end = (from - next) / 6.0;
                VectorSegment {
                    style: 0,
                    start: i as u32,
                    tangent_start: (start.x, start.y),
                    end: i as u32 + 1,
                    tangent_end: (end.x, end.y),
                }
            })
            .collect()
    };
    VectorNetwork {
        vertices,
        segments,
        regions: Vec::new(),
    }
}

#[cfg(test)]
#[path = "pencil_tests.rs"]
mod tests;
