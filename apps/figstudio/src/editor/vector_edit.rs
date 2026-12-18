//! Vector edit mode (double-click a vector or press Enter: drag its points and their handles,
//! Delete removes a point, arrows nudge it, Q toggles the lasso that selects the points inside a
//! drawn loop, Enter or Escape leaves) and the Pen tool (click
//! adds a point, dragging pulls out its handles, clicking the first point closes the path,
//! Enter or Escape finishes it). Edits are `EditVectorNetwork` / `SetVectorNetwork` batches.

use egui::{Color32, CursorIcon, Key, Pos2, Rect, Stroke, Vec2, pos2, vec2};
use figstudio_fig::Guid;
use figstudio_fig::edit::vector_net::{
    VectorNetwork, VectorRegion, VectorSegment, VectorVertex, network_bounds,
};
use figstudio_fig::edit::{EditOp, GuidAlloc, PaintSlot, VectorEdit as Edit};
use figstudio_render::absolute_transform;
use figstudio_render::kurbo::{Affine, ParamCurveNearest, PathSeg, Point};

use super::apply_tab_ops_ui;
use super::canvas_select::Pointer;
use crate::tab::Tab;
use crate::theme;

/// Pick distance for points and handles, in screen points.
const HIT: f32 = 7.0;

/// Editing one vector's points.
#[derive(Clone, Debug, PartialEq)]
pub struct VectorEditing {
    pub node: Guid,
    /// The selected points; a lasso or Shift-lasso fills it with several.
    pub selected: Vec<u32>,
    /// Lasso mode (Q): a drag draws a loop, and its release selects the points inside it.
    pub lasso: bool,
    /// The loop being drawn, in screen points.
    lasso_path: Vec<Pos2>,
    drag: Option<Drag>,
}

impl VectorEditing {
    pub(super) fn is_dragging(&self) -> bool {
        self.drag.is_some() || !self.lasso_path.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    /// The selected points move with the pointer; `last` is its screen position last frame.
    Move {
        last: Pos2,
    },
    Bend {
        vertex: u32,
        press: Pos2,
    },
    /// A segment's handle at its start (`true`) or end.
    Handle(u32, bool),
}

/// The Pen tool's path so far: page points and each one's outgoing handle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PenPath {
    pub points: Vec<(Pos2, Vec2)>,
    pub dragging: bool,
}

/// The vector's network and the transform from network units to the page.
fn network(tab: &Tab, node: Guid) -> Option<(VectorNetwork, Affine)> {
    let n = tab.doc.node(node)?;
    let (net, scale) = figstudio_fig::edit::outline::network(&tab.doc, &n.data)?;
    Some((net, absolute_transform(&tab.doc, node) * scale))
}

/// Whether `node` can be edited point by point.
pub(crate) fn editable(tab: &Tab, node: Guid) -> bool {
    tab.doc.node(node).is_some_and(|n| n.kind == "VECTOR") && network(tab, node).is_some()
}

pub(crate) fn enter(tab: &mut Tab, node: Guid) {
    if editable(tab, node) {
        tab.edit_drag = None;
        tab.vector_edit = Some(VectorEditing {
            node,
            selected: Vec::new(),
            lasso: false,
            lasso_path: Vec::new(),
            drag: None,
        });
    }
}

fn apply(tab: &mut Tab, node: Guid, edits: Vec<Edit>, key: bool) -> bool {
    let key = key.then(|| format!("vector:{node}"));
    apply_tab_ops_ui(
        tab,
        &[EditOp::EditVectorNetwork {
            target: node,
            edits,
        }],
        Some("Edit vector"),
        key.as_deref(),
    )
    .is_some()
}

/// The handle points of the segments at `vertex`: `(segment, at_start, point)` in network units.
fn handles(net: &VectorNetwork, vertex: u32) -> Vec<(u32, bool, (f32, f32))> {
    let mut out = Vec::new();
    let Some(v) = net.vertices.get(vertex as usize) else {
        return out;
    };
    for (i, s) in net.segments.iter().enumerate() {
        if s.start == vertex {
            out.push((
                i as u32,
                true,
                (v.x + s.tangent_start.0, v.y + s.tangent_start.1),
            ));
        }
        if s.end == vertex {
            out.push((
                i as u32,
                false,
                (v.x + s.tangent_end.0, v.y + s.tangent_end.1),
            ));
        }
    }
    out
}

fn start_bend(net: &VectorNetwork, vertex: u32, press: Pos2) -> Option<Drag> {
    let v = net.vertices.get(vertex as usize)?;
    let connected = handles(net, vertex);
    let simple = match connected.as_slice() {
        [_] => true,
        [a, b] => a.0 != b.0,
        _ => false,
    };
    (simple && connected.iter().all(|&(_, _, point)| point == (v.x, v.y)))
        .then_some(Drag::Bend { vertex, press })
}

fn bend_edits(net: &VectorNetwork, vertex: u32, tangent: (f32, f32)) -> Vec<Edit> {
    let connected = handles(net, vertex);
    // The outgoing handle follows the pointer. For reverse-encoded segments, the two
    // handles still point in opposite directions even if both are stored as starts or ends.
    let forward = usize::from(matches!(
        connected.as_slice(),
        [(_, false, _), (_, true, _)]
    ));
    connected
        .into_iter()
        .enumerate()
        .filter_map(|(i, (segment, at_start, _))| {
            let edge = net.segments.get(segment as usize)?;
            let tangent = if i == forward {
                tangent
            } else {
                (-tangent.0, -tangent.1)
            };
            let (start, end) = if at_start {
                (tangent, edge.tangent_end)
            } else {
                (edge.tangent_start, tangent)
            };
            (start != edge.tangent_start || end != edge.tangent_end).then_some(Edit::SetHandles {
                segment,
                start: [start.0, start.1],
                end: [end.0, end.1],
            })
        })
        .collect()
}

fn network_screen(tab: &Tab, rect: Rect, tf: Affine) -> impl Fn(f32, f32) -> Pos2 + use<> {
    let view = tab.view;
    move |x, y| {
        let q = tf * Point::new(f64::from(x), f64::from(y));
        view.to_screen(rect.min, pos2(q.x as f32, q.y as f32))
    }
}

/// Whether `p` lies inside the closed `polygon`, by the even-odd rule: a concave loop leaves its notches out.
fn inside_loop(polygon: &[Pos2], p: Pos2) -> bool {
    let mut inside = false;
    for (a, b) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y) {
            inside = !inside;
        }
    }
    inside
}

fn visible_handles(
    net: &VectorNetwork,
    state: &VectorEditing,
    screen: impl Fn(f32, f32) -> Pos2,
) -> Vec<(u32, bool, (f32, f32))> {
    // A straight point's handles sit on it: they are not shown, and the point stays draggable.
    // Handles show for one selected point; a lasso selection of several shows none.
    let &[v] = state.selected.as_slice() else {
        return Vec::new();
    };
    net.vertices
        .get(v as usize)
        .map(|p| {
            handles(net, v)
                .into_iter()
                .filter(|(_, _, (x, y))| screen(*x, *y).distance(screen(p.x, p.y)) > HIT)
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn paint(painter: &egui::Painter, rect: Rect, tab: &Tab) {
    let Some(state) = tab.vector_edit.as_ref() else {
        return;
    };
    let Some((net, tf)) = network(tab, state.node) else {
        return;
    };
    let screen = network_screen(tab, rect, tf);
    // The path, its points, and the selected point's handles.
    let stroke = Stroke::new(1.0, theme::ACCENT);
    for s in &net.segments {
        let (Some(a), Some(b)) = (
            net.vertices.get(s.start as usize),
            net.vertices.get(s.end as usize),
        ) else {
            continue;
        };
        let pts = [
            screen(a.x, a.y),
            screen(a.x + s.tangent_start.0, a.y + s.tangent_start.1),
            screen(b.x + s.tangent_end.0, b.y + s.tangent_end.1),
            screen(b.x, b.y),
        ];
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
            pts,
            false,
            Color32::TRANSPARENT,
            stroke,
        ));
    }
    // The lasso loop, while it is drawn.
    if state.lasso_path.len() >= 2 {
        painter.add(egui::Shape::closed_line(state.lasso_path.clone(), stroke));
    }
    let hs = visible_handles(&net, state, &screen);
    if let Some(v) = state
        .selected
        .first()
        .and_then(|&i| net.vertices.get(i as usize))
    {
        for (_, _, (x, y)) in &hs {
            painter.line_segment([screen(v.x, v.y), screen(*x, *y)], stroke);
            painter.circle(screen(*x, *y), 3.5, Color32::WHITE, stroke);
        }
    }
    for (i, v) in net.vertices.iter().enumerate() {
        let r = Rect::from_center_size(screen(v.x, v.y), vec2(7.0, 7.0));
        let on = state.selected.contains(&(i as u32));
        painter.rect_filled(r, 1.0, if on { theme::ACCENT } else { Color32::WHITE });
        painter.rect_stroke(r, 1.0, stroke, egui::StrokeKind::Inside);
    }
}

/// Vector edit mode on the canvas: paints the points and handles and runs their drags.
pub(super) fn gestures(rect: Rect, tab: &mut Tab, p: &Pointer) -> Option<CursorIcon> {
    let mut state = tab.vector_edit.clone()?;
    if tab.selection != Some(state.node) {
        tab.vector_edit = None;
        return None;
    }
    let Some((net, tf)) = network(tab, state.node) else {
        tab.vector_edit = None;
        return None;
    };
    if state
        .selected
        .iter()
        .any(|&v| v as usize >= net.vertices.len())
    {
        state
            .selected
            .retain(|&v| (v as usize) < net.vertices.len());
        tab.vector_edit = Some(state.clone());
    }
    let origin = rect.min;
    let screen = network_screen(tab, rect, tf);
    let hs = visible_handles(&net, &state, &screen);
    if state.drag.is_some() && (!p.down && !p.released || p.pos.is_none()) {
        tab.history.seal_coalesce();
        state.drag = None;
        tab.vector_edit = Some(state);
        return None;
    }
    // Lasso mode: a drag draws the loop, and its release selects the points inside it.
    if state.lasso {
        let Some(pos) = p.pos else {
            state.lasso_path.clear();
            tab.vector_edit = Some(state);
            return None;
        };
        if p.pressed {
            state.lasso_path = vec![pos];
        } else if !state.lasso_path.is_empty() {
            if state
                .lasso_path
                .last()
                .is_some_and(|last| last.distance(pos) > 1.0)
            {
                state.lasso_path.push(pos);
            }
            if !p.down {
                let polygon = std::mem::take(&mut state.lasso_path);
                let inside: Vec<u32> = net
                    .vertices
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| inside_loop(&polygon, screen(v.x, v.y)))
                    .map(|(i, _)| i as u32)
                    .collect();
                if p.modifiers.shift {
                    for index in inside {
                        if !state.selected.contains(&index) {
                            state.selected.push(index);
                        }
                    }
                } else {
                    state.selected = inside;
                }
            }
        }
        tab.vector_edit = Some(state);
        return Some(CursorIcon::Crosshair);
    }
    let pos = p.pos?;
    let inv = tf.inverse();
    let local = |pos: Pos2| {
        let page = tab.view.to_page(origin, pos);
        let q = inv * Point::new(f64::from(page.x), f64::from(page.y));
        (q.x as f32, q.y as f32)
    };
    // A drag under way.
    if let Some(drag) = state.drag {
        if p.down || p.released {
            let (x, y) = local(pos);
            let edits: Vec<Edit> = match drag {
                Drag::Move { last } => {
                    state.drag = Some(Drag::Move { last: pos });
                    let (x0, y0) = local(last);
                    state
                        .selected
                        .iter()
                        .filter_map(|&index| {
                            let v = net.vertices.get(index as usize)?;
                            Some(Edit::MoveVertex {
                                index,
                                x: v.x + x - x0,
                                y: v.y + y - y0,
                            })
                        })
                        .collect()
                }
                Drag::Bend { vertex, press } => {
                    let (px, py) = local(press);
                    let tangent = if pos.distance(press) > 2.0 {
                        (x - px, y - py)
                    } else {
                        (0.0, 0.0)
                    };
                    bend_edits(&net, vertex, tangent)
                }
                Drag::Handle(segment, at_start) => {
                    let s = net.segments.get(segment as usize)?;
                    let v = net
                        .vertices
                        .get(if at_start { s.start } else { s.end } as usize)?;
                    let t = [x - v.x, y - v.y];
                    let (start, end) = if at_start {
                        (t, [s.tangent_end.0, s.tangent_end.1])
                    } else {
                        ([s.tangent_start.0, s.tangent_start.1], t)
                    };
                    vec![Edit::SetHandles {
                        segment,
                        start,
                        end,
                    }]
                }
            };
            if !edits.is_empty() {
                apply(tab, state.node, edits, true);
            }
            if !p.released {
                tab.vector_edit = Some(state);
                return Some(CursorIcon::Grabbing);
            }
        }
        tab.history.seal_coalesce();
        state.drag = None;
        tab.vector_edit = Some(state);
        return None;
    }
    let near = |x: f32, y: f32| screen(x, y).distance(pos) <= HIT;
    let on_handle = hs
        .iter()
        .find(|(_, _, (x, y))| near(*x, *y))
        .map(|(s, a, _)| Drag::Handle(*s, *a));
    let on_vertex = net
        .vertices
        .iter()
        .position(|v| near(v.x, v.y))
        .map(|i| i as u32);
    if p.pressed && p.modifiers.alt && on_handle.is_none() && on_vertex.is_none() {
        let page = tab.view.to_page(origin, pos);
        let point = Point::new(f64::from(page.x), f64::from(page.y));
        let zoom = f64::from(tab.view.zoom).max(1e-3);
        let tolerance = f64::from(HIT) / zoom;
        let nearest = net
            .segments
            .iter()
            .enumerate()
            .filter_map(|(index, _)| {
                let path: PathSeg = tf * net.segment_path(index)?;
                let nearest = path.nearest(point, 0.05 / zoom);
                (nearest.distance_sq <= tolerance * tolerance && nearest.t > 0.0 && nearest.t < 1.0)
                    .then_some((index as u32, nearest.t, nearest.distance_sq))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2));
        if let Some((segment, t, _)) = nearest {
            if apply(
                tab,
                state.node,
                vec![Edit::SplitSegment { segment, t }],
                false,
            ) {
                state.selected = vec![net.vertices.len() as u32];
                tab.vector_edit = Some(state);
            }
            return Some(CursorIcon::PointingHand);
        }
    }
    if p.pressed {
        if let Some(d) = on_handle {
            state.drag = Some(d);
        } else if let Some(i) = on_vertex {
            if p.modifiers.alt {
                state.selected = vec![i];
                state.drag = start_bend(&net, i, pos);
            } else {
                // A point already selected keeps the selection, so the drag moves all of it.
                if !state.selected.contains(&i) {
                    state.selected = vec![i];
                }
                state.drag = Some(Drag::Move { last: pos });
            }
        } else {
            // Away from the path's box: leave edit mode, as Figma does.
            let b = figstudio_render::node_bounds(&tab.doc, state.node);
            let page = tab.view.to_page(origin, pos);
            if b.is_none_or(|b| {
                !b.inflate(4.0, 4.0)
                    .contains(Point::new(f64::from(page.x), f64::from(page.y)))
            }) {
                tab.vector_edit = None;
                return None;
            }
            state.selected.clear();
        }
        tab.vector_edit = Some(state);
        return Some(CursorIcon::Grabbing);
    }
    (on_handle.is_some() || on_vertex.is_some()).then_some(CursorIcon::PointingHand)
}

/// Edit-mode and Pen keys, taken before the app's shortcuts. Returns whether one was used.
pub(crate) fn keys(ctx: &egui::Context, tab: &mut Tab, tool_pen: bool) -> bool {
    if ctx.egui_wants_keyboard_input() {
        return false;
    }
    let pressed = |k: Key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
    if tool_pen && tab.pen.is_some() {
        if pressed(Key::Enter) || pressed(Key::Escape) {
            finish_pen(tab, false);
            return true;
        }
        return false;
    }
    let Some(state) = tab.vector_edit.clone() else {
        // Enter on a selected vector starts editing its points.
        if let Some(id) = tab.selection
            && tab.also.is_empty()
            && editable(tab, id)
            && pressed(Key::Enter)
        {
            enter(tab, id);
            return true;
        }
        return false;
    };
    if pressed(Key::Enter) || pressed(Key::Escape) {
        tab.vector_edit = None;
        return true;
    }
    if pressed(Key::Q) {
        // The lasso belongs to this edit session: leaving edit mode drops it.
        tab.vector_edit = Some(VectorEditing {
            lasso: !state.lasso,
            lasso_path: Vec::new(),
            drag: None,
            ..state
        });
        return true;
    }
    if state.selected.is_empty() {
        return false;
    }
    if pressed(Key::Backspace) || pressed(Key::Delete) {
        // Highest index first: each removal renumbers the points after it.
        let mut removed = state.selected.clone();
        removed.sort_unstable_by(|a, b| b.cmp(a));
        let edits = removed
            .into_iter()
            .map(|index| Edit::RemoveVertex { index })
            .collect();
        apply(tab, state.node, edits, false);
        tab.vector_edit = Some(VectorEditing {
            selected: Vec::new(),
            ..state
        });
        return true;
    }
    let step = if ctx.input(|i| i.modifiers.shift) {
        10.0
    } else {
        1.0
    };
    for (k, d) in [
        (Key::ArrowLeft, vec2(-step, 0.0)),
        (Key::ArrowRight, vec2(step, 0.0)),
        (Key::ArrowUp, vec2(0.0, -step)),
        (Key::ArrowDown, vec2(0.0, step)),
    ] {
        let hit = ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, k) || i.consume_key(egui::Modifiers::SHIFT, k)
        });
        if hit && let Some((net, tf)) = network(tab, state.node) {
            // A page-space step, in network units.
            let inv = tf.inverse();
            let o = inv * Point::ZERO;
            let s = inv * Point::new(f64::from(d.x), f64::from(d.y));
            let (dx, dy) = ((s.x - o.x) as f32, (s.y - o.y) as f32);
            let edits = state
                .selected
                .iter()
                .filter_map(|&index| {
                    let vx = net.vertices.get(index as usize)?;
                    Some(Edit::MoveVertex {
                        index,
                        x: vx.x + dx,
                        y: vx.y + dy,
                    })
                })
                .collect();
            apply(tab, state.node, edits, false);
            return true;
        }
    }
    false
}

/// The Pen tool on the canvas. Returns the cursor.
pub(super) fn pen(rect: Rect, tab: &mut Tab, p: &Pointer) -> Option<CursorIcon> {
    let origin = rect.min;
    let pos = p.pos.filter(|pos| rect.contains(*pos));
    let mut path = tab.pen.clone().unwrap_or_default();
    let screen = |q: Pos2| tab.view.to_screen(origin, q);
    let near_first = path.points.len() >= 2
        && pos.is_some_and(|pos| screen(path.points[0].0).distance(pos) <= HIT);
    if let Some(pos) = pos {
        let page = tab.view.to_page(origin, pos);
        if p.pressed {
            if near_first {
                tab.pen = Some(path);
                finish_pen(tab, true);
                // Its release would otherwise pick the layer under the pointer.
                tab.ignore_click = p.down;
                return Some(CursorIcon::Crosshair);
            }
            path.points.push((page, Vec2::ZERO));
            path.dragging = true;
        } else if path.dragging && (p.down || p.released) {
            // Dragging pulls the new point's handles out (mirrored on both sides).
            if let Some(last) = path.points.last_mut()
                && screen(last.0).distance(pos) > 2.0
            {
                last.1 = page - last.0;
            }
        }
    }
    if !p.down {
        path.dragging = false;
    }
    tab.pen = (!path.points.is_empty()).then_some(path);
    Some(CursorIcon::Crosshair)
}

pub(super) fn paint_pen(painter: &egui::Painter, rect: Rect, tab: &Tab, pos: Option<Pos2>) {
    let Some(path) = &tab.pen else { return };
    let screen = |q: Pos2| tab.view.to_screen(rect.min, q);
    let near_first =
        path.points.len() >= 2 && pos.is_some_and(|p| screen(path.points[0].0).distance(p) <= HIT);
    // The path so far, and a line to the pointer.
    let stroke = Stroke::new(1.5, theme::ACCENT);
    for w in path.points.windows(2) {
        let (a, b) = (w[0], w[1]);
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
            [
                screen(a.0),
                screen(a.0 + a.1),
                screen(b.0 - b.1),
                screen(b.0),
            ],
            false,
            Color32::TRANSPARENT,
            stroke,
        ));
    }
    if let (Some(last), Some(pos)) = (path.points.last(), pos)
        && !path.dragging
    {
        painter.line_segment(
            [screen(last.0), pos],
            Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.6)),
        );
    }
    for (i, (q, h)) in path.points.iter().enumerate() {
        if *h != Vec2::ZERO && i + 1 == path.points.len() {
            painter.line_segment([screen(*q - *h), screen(*q + *h)], stroke);
        }
        let big = i == 0 && near_first;
        let r = Rect::from_center_size(
            screen(*q),
            vec2(if big { 10.0 } else { 7.0 }, if big { 10.0 } else { 7.0 }),
        );
        painter.rect_filled(r, 1.0, Color32::WHITE);
        painter.rect_stroke(r, 1.0, stroke, egui::StrokeKind::Inside);
    }
}

/// The network for page points with handles, relative to `origin`.
pub(super) fn pen_network(points: &[(Pos2, Vec2)], closed: bool, origin: Pos2) -> VectorNetwork {
    let vertices = points
        .iter()
        .map(|(q, _)| VectorVertex {
            style: 0,
            x: q.x - origin.x,
            y: q.y - origin.y,
        })
        .collect();
    let n = points.len() as u32;
    let seg = |a: u32, b: u32| VectorSegment {
        style: 0,
        start: a,
        tangent_start: (points[a as usize].1.x, points[a as usize].1.y),
        end: b,
        tangent_end: (-points[b as usize].1.x, -points[b as usize].1.y),
    };
    let mut segments: Vec<VectorSegment> =
        (0..n.saturating_sub(1)).map(|i| seg(i, i + 1)).collect();
    let mut regions = Vec::new();
    if closed && n >= 3 {
        segments.push(seg(n - 1, 0));
        regions.push(VectorRegion {
            winding_nonzero: true,
            style_id: 0,
            loops: vec![(0..n).collect()],
        });
    }
    VectorNetwork {
        vertices,
        segments,
        regions,
    }
}

/// Makes the pen path a vector layer (two points or more): a 1 pt black stroke, no fill.
pub(crate) fn finish_pen(tab: &mut Tab, closed: bool) {
    let Some(path) = tab.pen.take() else { return };
    tab.reset_tool_to_select = true;
    if path.points.len() < 2 {
        return;
    }
    add_stroke_layer(
        tab,
        pen_network(&path.points, closed, Pos2::ZERO),
        "Draw path",
    );
}

/// Adds `network` (page units) as a vector layer with a 1 pt black stroke and no fill, as one
/// undo step, and selects it.
pub(super) fn add_stroke_layer(tab: &mut Tab, mut network: VectorNetwork, label: &str) {
    let Some((x0, y0, x1, y1)) = network_bounds(&network) else {
        return;
    };
    for vertex in &mut network.vertices {
        vertex.x = (f64::from(vertex.x) - x0) as f32;
        vertex.y = (f64::from(vertex.y) - y0) as f32;
    }
    let id = GuidAlloc::for_document(&tab.doc).next_guid();
    let page = tab.page;
    let ops = [
        EditOp::CreateShape {
            id: Some(id),
            kind: "VECTOR".into(),
            parent: page,
            name: None,
            x: x0,
            y: y0,
            width: (x1 - x0).max(1.0),
            height: (y1 - y0).max(1.0),
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        },
        EditOp::SetVectorNetwork {
            target: id,
            network,
        },
        EditOp::SetPaints {
            target: id,
            slot: PaintSlot::Fill,
            paints: Vec::new(),
        },
        EditOp::SetStroke {
            target: id,
            hex: Some("#000000".into()),
            weight: Some(1.0),
            align: Some("CENTER".into()),
        },
    ];
    if apply_tab_ops_ui(tab, &ops, Some(label), None).is_some() {
        tab.select(Some(id));
    }
}

#[cfg(test)]
#[path = "vector_edit_tests.rs"]
mod tests;
