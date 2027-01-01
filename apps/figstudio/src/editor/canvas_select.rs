//! Selection gestures on the canvas: move, resize and rotate every selected layer, Alt-drag to
//! duplicate, snapping with guides and distances. Each gesture is one undo step (its ticks
//! share a coalesce key).

use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, Stroke, StrokeKind, pos2, vec2,
};
use figstudio_fig::edit::{EditOp, Pivot};
use figstudio_fig::{Document, Guid};
use figstudio_render::absolute_transform;
use figstudio_render::kurbo::{Affine, Point, Rect as KRect, Size, Vec2};

use super::canvas_gizmos::{
    CanvasDrag, GizmoFrame, Handle, moved_to, moved_to_from_page, page_point_to_parent_local,
    parent_abs_transform, vector_in_affine,
};
use super::design_gradient::{GradientPoint, Handles};
use super::image_edit;
use super::{apply_tab_ops_ui, local_xywh};
use crate::tab::Tab;
use crate::theme;

/// Figma's guide red.
const GUIDE: Color32 = Color32::from_rgb(242, 72, 34);
/// Snap distance, in screen points.
const SNAP_PX: f64 = 5.0;

/// One layer as its gesture started.
#[derive(Clone, Debug)]
pub struct Start {
    pub id: Guid,
    x: f64,
    y: f64,
    abs: Affine,
    local: Affine,
    w: f64,
    h: f64,
    rot: f64,
    /// Page space.
    centre: Point,
    bounds: KRect,
}

/// The pointer input of this frame.
pub(super) struct Pointer {
    pub pos: Option<Pos2>,
    pub pressed: bool,
    pub down: bool,
    pub released: bool,
    pub modifiers: egui::Modifiers,
}

/// The selected layers a gesture moves: unlocked, not the page, none inside another one.
fn movable(tab: &Tab) -> Vec<Guid> {
    let sel = tab.selected();
    sel.iter()
        .copied()
        .filter(|&id| {
            tab.doc.node(id).is_some_and(|n| {
                !matches!(n.kind.as_str(), "DOCUMENT" | "CANVAS")
                    && n.data.flag("locked") != Some(true)
            }) && !ancestors(&tab.doc, id).any(|a| sel.contains(&a))
        })
        .collect()
}

fn ancestors(doc: &Document, id: Guid) -> impl Iterator<Item = Guid> + '_ {
    let mut cur = doc.node(id).and_then(|n| n.parent);
    let mut left = 4096;
    std::iter::from_fn(move || {
        let c = cur.filter(|_| left > 0)?;
        left -= 1;
        cur = doc.node(c).and_then(|n| n.parent);
        Some(c)
    })
}

pub(super) fn starts(doc: &Document, ids: &[Guid]) -> Vec<Start> {
    ids.iter()
        .filter_map(|&id| {
            let n = doc.node(id)?;
            let (x, y, w, h) = local_xywh(&n.data);
            let b = figstudio_render::node_bounds(doc, id)?;
            Some(Start {
                id,
                abs: absolute_transform(doc, id),
                local: figstudio_render::geom::affine(n.data.get("transform")),
                x,
                y,
                w,
                h,
                rot: super::commands::current_rotation_of(doc, id),
                centre: absolute_transform(doc, id) * Point::new(w / 2.0, h / 2.0),
                bounds: b,
            })
        })
        .collect()
}

fn union(starts: &[Start]) -> Option<KRect> {
    starts.iter().map(|s| s.bounds).reduce(|a, b| a.union(b))
}

/// The selection box on screen as four corners (NW, NE, SE, SW): one layer's own rotated box,
/// or the page-aligned box around several.
fn quad(tab: &Tab, origin: Pos2, ids: &[Guid]) -> Option<[Pos2; 4]> {
    let to_screen = |p: Point| tab.view.to_screen(origin, pos2(p.x as f32, p.y as f32));
    if let [id] = ids {
        let n = tab.doc.node(*id)?;
        let (_, _, w, h) = local_xywh(&n.data);
        let t = absolute_transform(&tab.doc, *id);
        // Groups and others without a size use their drawn bounds.
        if w > 0.0 || h > 0.0 {
            return Some(
                [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]
                    .map(|(x, y)| to_screen(t * Point::new(x, y))),
            );
        }
    }
    let b = union(&starts(&tab.doc, ids))?;
    Some(
        [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)]
            .map(|(x, y)| to_screen(Point::new(x, y))),
    )
}

fn handle_pos(h: Handle, q: &[Pos2; 4]) -> Pos2 {
    let mid = |a: Pos2, b: Pos2| a + (b - a) * 0.5;
    match h {
        Handle::NW => q[0],
        Handle::N => mid(q[0], q[1]),
        Handle::NE => q[1],
        Handle::E => mid(q[1], q[2]),
        Handle::SE => q[2],
        Handle::S => mid(q[2], q[3]),
        Handle::SW => q[3],
        Handle::W => mid(q[3], q[0]),
    }
}

/// `p` inside the convex quad `q`.
fn inside(q: &[Pos2; 4], p: Pos2) -> bool {
    let side = |a: Pos2, b: Pos2| (b - a).x * (p - a).y - (b - a).y * (p - a).x;
    let s: Vec<f32> = (0..4).map(|i| side(q[i], q[(i + 1) % 4])).collect();
    s.iter().all(|v| *v >= 0.0) || s.iter().all(|v| *v <= 0.0)
}

fn paint_box(painter: &egui::Painter, q: &[Pos2; 4]) {
    let mut pts = q.to_vec();
    pts.push(q[0]);
    painter.add(egui::Shape::line(pts, Stroke::new(1.0, theme::ACCENT)));
    for h in Handle::ALL {
        let hr = Rect::from_center_size(handle_pos(h, q), vec2(7.0, 7.0));
        painter.rect_filled(hr, CornerRadius::same(1), Color32::WHITE);
        painter.rect_stroke(
            hr,
            CornerRadius::same(1),
            Stroke::new(1.5, theme::ACCENT),
            StrokeKind::Inside,
        );
    }
}

/// The page box `b` after dragging `handle` by `(dx, dy)`; the opposite side stays, and
/// `aspect` keeps the width-to-height ratio.
pub(super) fn box_resized(b: KRect, handle: Handle, dx: f64, dy: f64, aspect: bool) -> KRect {
    let (mut x0, mut y0, mut x1, mut y1) = (b.x0, b.y0, b.x1, b.y1);
    match handle {
        Handle::E | Handle::NE | Handle::SE => x1 = (x1 + dx).max(x0 + 1.0),
        Handle::W | Handle::NW | Handle::SW => x0 = (x0 + dx).min(x1 - 1.0),
        _ => {}
    }
    match handle {
        Handle::S | Handle::SE | Handle::SW => y1 = (y1 + dy).max(y0 + 1.0),
        Handle::N | Handle::NW | Handle::NE => y0 = (y0 + dy).min(y1 - 1.0),
        _ => {}
    }
    if aspect && b.width() > 0.0 && b.height() > 0.0 {
        let (sx, sy) = ((x1 - x0) / b.width(), (y1 - y0) / b.height());
        let s = match handle {
            Handle::E | Handle::W => sx,
            Handle::N | Handle::S => sy,
            _ if (sx - 1.0).abs() >= (sy - 1.0).abs() => sx,
            _ => sy,
        };
        let (w, h) = (b.width() * s, b.height() * s);
        match handle {
            Handle::W | Handle::NW | Handle::SW => x0 = x1 - w,
            _ => x1 = x0 + w,
        }
        match handle {
            Handle::N | Handle::NW | Handle::NE => y0 = y1 - h,
            _ => y1 = y0 + h,
        }
    }
    KRect::new(x0, y0, x1, y1)
}

/// A snapping guide: a line at `at` (x for vertical lines) from `from` to `to`, page space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Guide {
    pub vertical: bool,
    pub at: f64,
    pub from: f64,
    pub to: f64,
}

/// How far to shift `moving` so one of its edges or centre lines meets one of `others`
/// within `tol`, per axis, and the guides to draw.
pub(super) fn snap(moving: KRect, others: &[KRect], tol: f64) -> (f64, f64, Vec<Guide>) {
    let xs = |r: &KRect| [r.x0, (r.x0 + r.x1) / 2.0, r.x1];
    let ys = |r: &KRect| [r.y0, (r.y0 + r.y1) / 2.0, r.y1];
    let best = |mine: [f64; 3], theirs: &dyn Fn(&KRect) -> [f64; 3]| {
        let mut best: Option<f64> = None;
        for o in others {
            for t in theirs(o) {
                for m in mine {
                    let d = t - m;
                    if d.abs() <= tol && best.is_none_or(|b| d.abs() < b.abs()) {
                        best = Some(d);
                    }
                }
            }
        }
        best
    };
    let sx = best(xs(&moving), &xs).unwrap_or(0.0);
    let sy = best(ys(&moving), &ys).unwrap_or(0.0);
    let moved = moving + figstudio_render::kurbo::Vec2::new(sx, sy);
    let mut guides = Vec::new();
    for o in others {
        for t in xs(o) {
            if xs(&moved).iter().any(|m| (m - t).abs() < 1e-6) {
                guides.push(Guide {
                    vertical: true,
                    at: t,
                    from: moved.y0.min(o.y0),
                    to: moved.y1.max(o.y1),
                });
            }
        }
        for t in ys(o) {
            if ys(&moved).iter().any(|m| (m - t).abs() < 1e-6) {
                guides.push(Guide {
                    vertical: false,
                    at: t,
                    from: moved.x0.min(o.x0),
                    to: moved.x1.max(o.x1),
                });
            }
        }
    }
    (sx, sy, guides)
}

/// The gaps from `moving` to its nearest neighbour on each side that overlaps it across:
/// `(from, to)` page points of a measuring line.
pub(super) fn gaps(moving: KRect, others: &[KRect]) -> Vec<(Point, Point)> {
    let mut out = Vec::new();
    let across_y = |o: &KRect| o.y0 < moving.y1 && o.y1 > moving.y0;
    let across_x = |o: &KRect| o.x0 < moving.x1 && o.x1 > moving.x0;
    let mid = |a0: f64, a1: f64, b0: f64, b1: f64| (a0.max(b0) + a1.min(b1)) / 2.0;
    let near = |f: &dyn Fn(&KRect) -> Option<f64>| {
        others
            .iter()
            .filter_map(|o| f(o).map(|d| (d, *o)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, o)| o)
    };
    if let Some(o) = near(&|o| (across_y(o) && o.x0 >= moving.x1).then_some(o.x0 - moving.x1)) {
        let y = mid(moving.y0, moving.y1, o.y0, o.y1);
        out.push((Point::new(moving.x1, y), Point::new(o.x0, y)));
    }
    if let Some(o) = near(&|o| (across_y(o) && o.x1 <= moving.x0).then_some(moving.x0 - o.x1)) {
        let y = mid(moving.y0, moving.y1, o.y0, o.y1);
        out.push((Point::new(o.x1, y), Point::new(moving.x0, y)));
    }
    if let Some(o) = near(&|o| (across_x(o) && o.y0 >= moving.y1).then_some(o.y0 - moving.y1)) {
        let x = mid(moving.x0, moving.x1, o.x0, o.x1);
        out.push((Point::new(x, moving.y1), Point::new(x, o.y0)));
    }
    if let Some(o) = near(&|o| (across_x(o) && o.y1 <= moving.y0).then_some(moving.y0 - o.y1)) {
        let x = mid(moving.x0, moving.x1, o.x0, o.x1);
        out.push((Point::new(x, o.y1), Point::new(x, moving.y0)));
    }
    out
}

/// What the moving layers snap to: their siblings and the frame they sit in, page space.
fn snap_targets(doc: &Document, moving: &[Guid]) -> Vec<KRect> {
    let mut parents: Vec<Guid> = moving
        .iter()
        .filter_map(|id| doc.node(*id)?.parent)
        .collect();
    parents.dedup();
    let mut out = Vec::new();
    for p in parents {
        if doc.node(p).is_some_and(|n| n.kind != "CANVAS")
            && let Some(b) = figstudio_render::node_bounds(doc, p)
        {
            out.push(b);
        }
        for &c in doc.children(p) {
            if moving.contains(&c)
                || doc
                    .node(c)
                    .is_some_and(|n| n.data.flag("visible") == Some(false))
            {
                continue;
            }
            if let Some(b) = figstudio_render::node_bounds(doc, c) {
                out.push(b);
            }
        }
    }
    out
}

/// Neighbours for the distance lines: siblings only (not the parent frame).
fn siblings(doc: &Document, moving: &[Guid]) -> Vec<KRect> {
    let parent = moving.first().and_then(|id| doc.node(*id)?.parent);
    parent
        .map(|p| {
            doc.children(p)
                .iter()
                .filter(|c| {
                    !moving.contains(c)
                        && doc
                            .node(**c)
                            .is_some_and(|n| n.data.flag("visible") != Some(false))
                })
                .filter_map(|&c| figstudio_render::node_bounds(doc, c))
                .collect()
        })
        .unwrap_or_default()
}

fn paint_guides(
    painter: &egui::Painter,
    tab: &Tab,
    origin: Pos2,
    guides: &[Guide],
    gaps: &[(Point, Point)],
) {
    let s = |x: f64, y: f64| tab.view.to_screen(origin, pos2(x as f32, y as f32));
    let stroke = Stroke::new(1.0, GUIDE);
    for g in guides {
        let (a, b) = if g.vertical {
            (s(g.at, g.from), s(g.at, g.to))
        } else {
            (s(g.from, g.at), s(g.to, g.at))
        };
        painter.line_segment([a, b], stroke);
    }
    for (a, b) in gaps {
        let (sa, sb) = (s(a.x, a.y), s(b.x, b.y));
        painter.line_segment([sa, sb], stroke);
        let d = (b.x - a.x).abs().max((b.y - a.y).abs());
        let text = super::widgets::fmt((d * 10.0).round() / 10.0);
        let at = sa + (sb - sa) * 0.5;
        let galley = painter.layout_no_wrap(text, FontId::proportional(10.0), Color32::WHITE);
        let r = Align2::CENTER_CENTER.anchor_size(at, galley.size() + vec2(8.0, 4.0));
        painter.rect_filled(r, CornerRadius::same(3), GUIDE);
        painter.galley(r.center() - galley.size() / 2.0, galley, Color32::WHITE);
    }
}

/// Active image crop frame: the target, its node-unit-to-image transform, the crop corners and
/// the node size.
type CropFrame = (
    Guid,
    figstudio_fig::edit::PaintSlot,
    usize,
    [[f64; 3]; 2],
    [Pos2; 4],
    f64,
    f64,
);

fn image_crop_frame(tab: &Tab, origin: Pos2) -> Option<CropFrame> {
    let (id, slot, index) = tab.image_crop?;
    let node = tab.doc.node(id)?;
    if tab.selection != Some(id) || !tab.also.is_empty() || node.data.flag("locked") == Some(true) {
        return None;
    }
    let paint = node.data.get(slot.field())?.items().get(index)?;
    if paint.text("type") != Some("IMAGE") || paint.text("imageScaleMode") != Some("STRETCH") {
        return None;
    }
    let (w, h) = figstudio_render::geom::size(&node.data);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let quad = quad(tab, origin, &[id])?;
    Some((
        id,
        slot,
        index,
        super::design_gradient::image_transform(paint),
        quad,
        w,
        h,
    ))
}

/// The Edit image frame: the target paint, its placement in node units and the image's corners
/// on screen (the image may extend past the layer's box).
struct ImageEditFrame {
    target: Guid,
    slot: figstudio_fig::edit::PaintSlot,
    index: usize,
    placement: Affine,
    corners: [Pos2; 4],
}

fn image_edit_frame(tab: &Tab, origin: Pos2) -> Option<ImageEditFrame> {
    let (id, slot, index) = tab.image_edit?;
    let node = tab.doc.node(id)?;
    if tab.selection != Some(id)
        || !tab.also.is_empty()
        || image_edit::editable_index(&node.data) != Some(index)
    {
        return None;
    }
    let paint = node.data.get(slot.field())?.items().get(index)?;
    let (w, h) = figstudio_render::geom::size(&node.data);
    let abs = absolute_transform(&tab.doc, id);
    if w <= 0.0 || h <= 0.0 || abs.determinant().abs() < 1e-12 {
        return None;
    }
    let placement = image_edit::placement(paint, w, h);
    let corners = image_edit::corners(paint, w, h, placement).map(|at| {
        let p = abs * at;
        tab.view.to_screen(origin, pos2(p.x as f32, p.y as f32))
    });
    corners
        .iter()
        .all(|p| p.is_finite())
        .then_some(ImageEditFrame {
            target: id,
            slot,
            index,
            placement,
            corners,
        })
}

/// Selection gestures with the Select tool. Returns the cursor when one owns the pointer.
pub(super) fn paint(painter: &egui::Painter, tab: &Tab, origin: Pos2, frame: &GizmoFrame) {
    if let Some(edit) = image_edit_frame(tab, origin) {
        painter.add(egui::Shape::closed_line(
            edit.corners.to_vec(),
            Stroke::new(3.0, Color32::WHITE),
        ));
        painter.add(egui::Shape::closed_line(
            edit.corners.to_vec(),
            Stroke::new(1.5, theme::ACCENT),
        ));
        for corner in edit.corners {
            painter.circle_filled(corner, 4.0, Color32::WHITE);
            painter.circle_stroke(corner, 4.0, Stroke::new(1.5, theme::ACCENT));
        }
    } else if let Some((_, _, _, _, points, _, _)) = image_crop_frame(tab, origin) {
        painter.add(egui::Shape::closed_line(
            points.to_vec(),
            Stroke::new(3.0, Color32::WHITE),
        ));
        painter.add(egui::Shape::closed_line(
            points.to_vec(),
            Stroke::new(1.5, theme::ACCENT),
        ));
        let c = Pos2::new(
            points.iter().map(|p| p.x).sum::<f32>() / 4.0,
            points.iter().map(|p| p.y).sum::<f32>() / 4.0,
        );
        painter.circle_filled(c, 8.0, Color32::WHITE);
        painter.circle_stroke(c, 8.0, Stroke::new(1.5, theme::ACCENT));
        let p = c;
        painter.line_segment(
            [pos2(p.x - 4.0, p.y), pos2(p.x + 4.0, p.y)],
            Stroke::new(1.25, theme::ACCENT),
        );
        painter.line_segment(
            [pos2(p.x, p.y - 4.0), pos2(p.x, p.y + 4.0)],
            Stroke::new(1.25, theme::ACCENT),
        );
    } else if let Some((_, points)) = gradient_handles(tab, origin) {
        // Every handle is joined to the first: the start, or a radial's centre and its rim.
        if let Some(&(_, _, first)) = points.first() {
            for &(_, _, rim) in points.iter().skip(1) {
                painter.line_segment([first, rim], Stroke::new(3.0, Color32::WHITE));
                painter.line_segment([first, rim], Stroke::new(1.5, theme::ACCENT));
            }
        }
        for (i, (_, _, point)) in points.into_iter().enumerate() {
            painter.circle_filled(point, 6.0, Color32::WHITE);
            painter.circle_stroke(point, 6.0, Stroke::new(2.0, theme::ACCENT));
            if i == 0 {
                painter.circle_filled(point, 2.5, theme::ACCENT);
            }
        }
    } else if let Some(q) = quad(tab, origin, &movable(tab)) {
        paint_box(painter, &q);
    }
    paint_guides(painter, tab, origin, &frame.guides, &frame.gaps);
    if let Some((at, text)) = &frame.label {
        let galley =
            painter.layout_no_wrap(text.clone(), FontId::proportional(11.0), Color32::WHITE);
        let r = Rect::from_min_size(*at, galley.size() + vec2(8.0, 4.0));
        painter.rect_filled(r, CornerRadius::same(3), theme::ACCENT);
        painter.galley(r.min + vec2(4.0, 2.0), galley, Color32::WHITE);
    }
}

/// A gradient handle with its unit-square point and its screen point.
type GradientHits = Vec<(GradientPoint, [f64; 2], Pos2)>;

/// Every handle of the active paint, with its unit-square point and its screen point.
fn gradient_handles(tab: &Tab, origin: Pos2) -> Option<(Handles, GradientHits)> {
    let (id, slot, index) = tab.gradient?;
    let node = tab.doc.node(id)?;
    if tab.selection != Some(id) || !tab.also.is_empty() || node.data.flag("locked") == Some(true) {
        return None;
    }
    let paint = node.data.get(slot.field())?.items().get(index)?;
    let handles = super::design_gradient::handles(paint)?;
    let (w, h) = figstudio_render::geom::size(&node.data);
    let tf = absolute_transform(&tab.doc, id);
    if w <= 0. || h <= 0. || tf.determinant().abs() < 1e-12 {
        return None;
    }
    let points: Vec<_> = handles
        .points()
        .into_iter()
        .map(|(point, [x, y])| {
            let p = tf * Point::new(x * w, y * h);
            let screen = tab.view.to_screen(origin, pos2(p.x as f32, p.y as f32));
            (point, [x, y], screen)
        })
        .collect();
    points
        .iter()
        .all(|(_, _, p)| p.is_finite())
        .then_some((handles, points))
}

pub(super) fn gestures(
    rect: Rect,
    tab: &mut Tab,
    p: &Pointer,
    snapping: bool,
    click_dist: f64,
) -> GizmoFrame {
    let origin = rect.min;
    let mut frame = GizmoFrame::default();
    if let Some(mut drag) = tab.edit_drag.take() {
        let mut ok = true;
        if (p.down || p.released)
            && let Some(pos) = p.pos
        {
            ok = drag_tick(
                tab,
                &mut drag,
                tab.view.to_page(origin, pos),
                p.modifiers,
                snapping,
                click_dist,
                &mut frame,
            );
        }
        frame.consumed_click = match drag {
            CanvasDrag::Move { moved, .. } => moved,
            CanvasDrag::Resize { inside, state, .. } => !inside || state.is_some(),
            _ => true,
        };
        frame.blocks_marquee = true;
        frame.blocks_text = frame.consumed_click;
        if !ok || p.released || !p.down {
            tab.history.seal_coalesce();
        } else {
            tab.edit_drag = Some(drag);
        }
        return frame;
    }
    if tab.marquee.is_dragging() {
        return frame;
    }
    // 2. The selection box: handles resize, just outside a corner rotates, inside moves.
    let ids = movable(tab);
    let q = if ids.is_empty() {
        None
    } else {
        quad(tab, origin, &ids)
    };
    let Some(pos) = p.pos.filter(|pos| rect.contains(*pos)) else {
        return frame;
    };
    let page = tab.view.to_page(origin, pos);
    if let Some(edit) = image_edit_frame(tab, origin) {
        // A corner within 9 px scales; anywhere else inside the image pans; outside leaves the mode.
        let grab = edit
            .corners
            .iter()
            .enumerate()
            .map(|(corner, at)| (corner, pos.distance(*at)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|(_, distance)| *distance <= 9.)
            .map(|(corner, _)| corner);
        if grab.is_some() || inside(&edit.corners, pos) {
            if p.pressed {
                tab.history.seal_coalesce();
                tab.edit_drag = Some(CanvasDrag::ImageEdit {
                    start_pointer_page: page,
                    target: edit.target,
                    slot: edit.slot,
                    index: edit.index,
                    start: edit.placement,
                    grab,
                    state: None,
                });
            }
            frame.cursor = Some(CursorIcon::Grab);
            frame.consumed_click = true;
            frame.blocks_marquee = true;
            frame.blocks_text = true;
        } else if p.pressed {
            tab.image_edit = None;
        }
        return frame;
    }
    if let Some((target, slot, index, transform, crop, _, _)) = image_crop_frame(tab, origin) {
        if p.pressed && inside(&crop, pos) {
            tab.history.seal_coalesce();
            tab.edit_drag = Some(CanvasDrag::ImageCrop {
                start_pointer_page: page,
                target,
                slot,
                index,
                transform,
                state: None,
            });
            frame.cursor = Some(CursorIcon::Grab);
            frame.consumed_click = true;
            frame.blocks_marquee = true;
            frame.blocks_text = true;
        } else if p.pressed {
            tab.image_crop = None;
        }
        return frame;
    }
    if let Some((handles, points)) = gradient_handles(tab, origin) {
        let nearest = points
            .iter()
            .min_by(|a, b| pos.distance(a.2).total_cmp(&pos.distance(b.2)));
        if let Some(&(point, at, screen)) = nearest
            && pos.distance(screen) <= 9.
        {
            if p.pressed {
                tab.history.seal_coalesce();
                tab.edit_drag = Some(CanvasDrag::Gradient {
                    start_pointer_page: page,
                    point,
                    at,
                    handles,
                    last: page,
                    state: None,
                });
            }
            frame.cursor = Some(CursorIcon::Grab);
            frame.consumed_click = true;
            frame.blocks_marquee = true;
            frame.blocks_text = true;
        } else if p.pressed {
            tab.gradient = None;
        }
        return frame;
    }
    // An off-stroke press inside a hollow selection's box neither moves it nor drags what is beneath.
    let mut off_body = false;
    if let Some(q) = q {
        // A hollow layer (line, vector, group) is its painted stroke, not its box.
        let body = match ids.as_slice() {
            [one]
                if tab
                    .doc
                    .node(*one)
                    .is_some_and(|n| figstudio_render::is_hollow_layer(&n.kind, &n.data)) =>
            {
                figstudio_render::hits_layer(
                    &tab.doc,
                    *one,
                    absolute_transform(&tab.doc, *one),
                    Point::new(f64::from(page.x), f64::from(page.y)),
                    crate::canvas::hit_options(tab.view.zoom),
                )
            }
            _ => inside(&q, pos),
        };
        for h in Handle::ALL {
            if Rect::from_center_size(handle_pos(h, &q), vec2(10.0, 10.0)).contains(pos) {
                if p.pressed {
                    let inside = body;
                    tab.edit_drag = Some(CanvasDrag::Resize {
                        layers: starts(&tab.doc, &ids),
                        handle: h,
                        start_pointer_page: page,
                        inside,
                        last_box: None,
                        state: None,
                    });
                    frame.blocks_marquee = true;
                    frame.consumed_click = !inside;
                    frame.blocks_text = !inside;
                }
                frame.cursor = Some(h.cursor_for(selection_axes(&tab.doc, &ids)));
                return frame;
            }
        }
        let near_corner = [q[0], q[1], q[2], q[3]]
            .iter()
            .any(|c| c.distance(pos) <= 18.0);
        if near_corner && !inside(&q, pos) {
            if p.pressed {
                let layers = starts(&tab.doc, &ids);
                let centre = union(&layers).map_or(Point::ZERO, |b| b.center());
                // One layer turns about its own centre, which may differ from its bounds'.
                let centre = if let [one] = layers.as_slice() {
                    one.centre
                } else {
                    centre
                };
                tab.edit_drag = Some(CanvasDrag::Rotate {
                    layers,
                    start_pointer_page: page,
                    centre,
                    state: None,
                });
                frame.consumed_click = true;
                frame.blocks_text = true;
                frame.blocks_marquee = true;
            }
            frame.label = Some((pos + vec2(12.0, 12.0), "↻".into()));
            frame.cursor = Some(CursorIcon::Crosshair);
            return frame;
        }
        off_body = !body && inside(&q, pos);
        if p.pressed && body && !p.modifiers.shift {
            tab.edit_drag = new_move(&tab.doc, &ids, page, None);
            frame.blocks_marquee = true;
            return frame;
        }
    }
    // Pressing an unselected layer drags it (it is selected once the drag starts). As in
    // Figma, the empty area of a top-level frame or section with layers draws a box instead.
    if p.pressed
        && !p.modifiers.shift
        && !off_body
        && let Some(h) = tab.hover
        && !tab.selected().contains(&h)
        && !is_board(&tab.doc, h)
        && tab
            .doc
            .node(h)
            .is_some_and(|n| n.data.flag("locked") != Some(true))
    {
        tab.edit_drag = new_move(&tab.doc, &[h], page, Some(h));
        frame.blocks_marquee = true;
    }
    frame
}

fn selection_axes(doc: &Document, ids: &[Guid]) -> Affine {
    if let [id] = ids {
        absolute_transform(doc, *id)
    } else {
        Affine::IDENTITY
    }
}

/// A frame or section with layers right on the page or in a section.
fn is_board(doc: &Document, id: Guid) -> bool {
    let Some(n) = doc.node(id) else {
        return false;
    };
    let parent_kind = n.parent.and_then(|p| doc.node(p)).map(|p| p.kind.as_str());
    matches!(n.kind.as_str(), "FRAME" | "SECTION" | "SYMBOL")
        && !doc.children(id).is_empty()
        && matches!(parent_kind, Some("CANVAS" | "SECTION"))
}

pub(super) fn new_move(
    doc: &Document,
    ids: &[Guid],
    start_pointer_page: Pos2,
    select: Option<Guid>,
) -> Option<CanvasDrag> {
    let layers = starts(doc, ids);
    let key = format!("gui:move:{}", layers.first()?.id);
    Some(CanvasDrag::Move {
        layers,
        start_pointer_page,
        select,
        moved: false,
        key,
        last_delta: None,
        state: None,
    })
}

pub(super) fn drag_tick(
    tab: &mut Tab,
    drag: &mut CanvasDrag,
    cur: Pos2,
    modifiers: egui::Modifiers,
    snapping: bool,
    click_dist: f64,
    frame: &mut GizmoFrame,
) -> bool {
    let start = match drag {
        CanvasDrag::Move {
            start_pointer_page, ..
        }
        | CanvasDrag::Resize {
            start_pointer_page, ..
        }
        | CanvasDrag::Rotate {
            start_pointer_page, ..
        }
        | CanvasDrag::Gradient {
            start_pointer_page, ..
        }
        | CanvasDrag::ImageCrop {
            start_pointer_page, ..
        }
        | CanvasDrag::ImageEdit {
            start_pointer_page, ..
        } => *start_pointer_page,
        CanvasDrag::Create { .. } => return false,
    };
    let (mut dx, mut dy) = (f64::from(cur.x - start.x), f64::from(cur.y - start.y));
    let zoom = f64::from(tab.view.zoom);
    let distance = dx.hypot(dy) * zoom;
    let (ops, label, key, state) = match drag {
        CanvasDrag::Move {
            layers,
            moved,
            key,
            select,
            last_delta,
            state,
            ..
        } => {
            if !*moved && distance <= click_dist {
                return true;
            }
            tab.marquee.clear();
            if !*moved {
                if let Some(id) = select.take() {
                    tab.select(Some(id));
                }
                if modifiers.alt {
                    let ops: Vec<_> = layers
                        .iter()
                        .map(|s| EditOp::DuplicateNode {
                            target: s.id,
                            dx: 0.0,
                            dy: 0.0,
                        })
                        .collect();
                    let Some(copies) =
                        apply_tab_ops_ui(tab, &ops, Some("Duplicate layers"), Some(key))
                    else {
                        return false;
                    };
                    *state = Some(tab.history.state_id());
                    *layers = starts(&tab.doc, &copies);
                    tab.select_all_of(&copies);
                }
                *moved = true;
            }
            frame.cursor = Some(CursorIcon::Grabbing);
            let ids: Vec<_> = layers.iter().map(|s| s.id).collect();
            dx = dx.round();
            dy = dy.round();
            if let Some(b) = union(layers) {
                if snapping && !(modifiers.command || modifiers.ctrl) {
                    let moving = b + figstudio_render::kurbo::Vec2::new(dx, dy);
                    let (sx, sy, guides) =
                        snap(moving, &snap_targets(&tab.doc, &ids), SNAP_PX / zoom);
                    dx += sx;
                    dy += sy;
                    frame.guides = guides;
                }
                frame.gaps = gaps(
                    b + figstudio_render::kurbo::Vec2::new(dx, dy),
                    &siblings(&tab.doc, &ids),
                );
            }
            let prev = last_delta.unwrap_or_default();
            if (prev.0 - dx).abs() <= 1e-6 && (prev.1 - dy).abs() <= 1e-6 {
                return true;
            }
            *last_delta = Some((dx, dy));
            let ops = layers
                .iter()
                .map(|s| {
                    let (x, y) =
                        moved_to_from_page(&tab.doc, s.id, s.abs * Point::ZERO, (s.x, s.y), dx, dy);
                    EditOp::Move {
                        target: s.id,
                        x,
                        y,
                        relative: false,
                    }
                })
                .collect();
            (
                ops,
                if layers.len() == 1 {
                    "Move layer"
                } else {
                    "Move layers"
                },
                key.clone(),
                state,
            )
        }
        CanvasDrag::Resize {
            layers,
            handle,
            inside,
            state,
            last_box,
            ..
        } => {
            let Some(first) = layers.first() else {
                return false;
            };
            let axes = if layers.len() == 1 {
                first.abs
            } else {
                Affine::IDENTITY
            };
            frame.cursor = Some(handle.cursor_for(axes));
            if state.is_none() && distance <= if *inside { click_dist } else { 2.0 } {
                return true;
            }
            let scale = if modifiers.alt { 2.0 } else { 1.0 };
            let mut rect = resize_box(
                &tab.doc,
                layers,
                *handle,
                dx * scale,
                dy * scale,
                modifiers.shift,
            );
            let original = if let [layer] = layers.as_slice() {
                KRect::new(0.0, 0.0, layer.w, layer.h)
            } else {
                union(layers).unwrap_or_default()
            };
            if modifiers.alt {
                rect = KRect::from_center_size(original.center(), rect.size());
            }
            if snapping && !(modifiers.command || modifiers.ctrl) {
                let ids: Vec<_> = layers.iter().map(|s| s.id).collect();
                let mut mode = modifiers;
                mode.shift = keep_resize_aspect(&tab.doc, layers, modifiers.shift);
                (rect, frame.guides) = snap_resize(
                    rect,
                    original,
                    axes,
                    *handle,
                    mode,
                    &snap_targets(&tab.doc, &ids),
                    SNAP_PX / zoom,
                );
            }
            let size = (rect.x0, rect.y0, rect.x1, rect.y1);
            if *last_box == Some(size) {
                return true;
            }
            *last_box = Some(size);
            tab.marquee.clear();
            (
                resize_to_box(&tab.doc, layers, rect, frame.guides.is_empty()),
                if layers.len() == 1 {
                    "Resize layer"
                } else {
                    "Resize layers"
                },
                format!("gui:resize:{}", first.id),
                state,
            )
        }
        CanvasDrag::Rotate {
            layers,
            centre,
            state,
            ..
        } => {
            let Some(first) = layers.first() else {
                return false;
            };
            frame.cursor = Some(CursorIcon::Crosshair);
            if state.is_none() && distance <= click_dist {
                return true;
            }
            let angle = |p: Pos2| (f64::from(p.y) - centre.y).atan2(f64::from(p.x) - centre.x);
            let mut delta = (angle(cur) - angle(start)).to_degrees();
            if modifiers.shift {
                delta = ((first.rot + delta) / 15.0).round() * 15.0 - first.rot;
            }
            let at = tab
                .view
                .to_screen(tab.canvas_rect.map_or(Pos2::ZERO, |r| r.min), cur)
                + vec2(14.0, 14.0);
            frame.label = Some((
                at,
                format!(
                    "{}°",
                    super::widgets::fmt(normalised(first.rot + delta).round())
                ),
            ));
            (
                rotate_ops(&tab.doc, layers, *centre, delta),
                if layers.len() == 1 {
                    "Rotate layer"
                } else {
                    "Rotate layers"
                },
                format!("gui:rotate:{}", first.id),
                state,
            )
        }
        CanvasDrag::ImageCrop {
            target,
            slot,
            index,
            transform,
            state,
            ..
        } => {
            frame.cursor = Some(CursorIcon::Grabbing);
            if state.is_none() && distance <= click_dist {
                return true;
            }
            if tab.image_crop != Some((*target, *slot, *index))
                || state.is_some_and(|s| tab.history.state_id() != s)
            {
                return false;
            }
            let Some(node) = tab.doc.node(*target) else {
                return false;
            };
            if node.data.flag("locked") == Some(true) {
                return false;
            }
            let (w, h) = figstudio_render::geom::size(&node.data);
            let abs = absolute_transform(&tab.doc, *target);
            if w <= 0.0 || h <= 0.0 || abs.determinant().abs() < 1e-12 {
                return false;
            }
            let (lx, ly) = vector_in_affine(abs, dx, dy);
            let mut next = *transform;
            next[0][2] -= next[0][0] * lx / w + next[0][1] * ly / h;
            next[1][2] -= next[1][0] * lx / w + next[1][1] * ly / h;
            if next == *transform {
                return true;
            }
            let op = EditOp::UpdatePaint {
                target: *target,
                slot: *slot,
                index: *index,
                patch: figstudio_fig::edit::PaintPatch {
                    image_transform: Some(next),
                    ..Default::default()
                },
            };
            (
                vec![op],
                "Reposition image crop",
                format!("gui:image-crop:{target}:{slot:?}:{index}"),
                state,
            )
        }
        CanvasDrag::ImageEdit {
            target,
            slot,
            index,
            start,
            grab,
            state,
            ..
        } => {
            frame.cursor = Some(CursorIcon::Grabbing);
            if state.is_none() && distance <= click_dist {
                return true;
            }
            if tab.image_edit != Some((*target, *slot, *index))
                || state.is_some_and(|s| tab.history.state_id() != s)
            {
                return false;
            }
            let Some(node) = tab.doc.node(*target) else {
                return false;
            };
            let Some(paint) = node
                .data
                .get(slot.field())
                .and_then(|list| list.items().get(*index))
            else {
                return false;
            };
            if node.data.flag("locked") == Some(true) {
                return false;
            }
            let (w, h) = figstudio_render::geom::size(&node.data);
            let abs = absolute_transform(&tab.doc, *target);
            if w <= 0.0 || h <= 0.0 || abs.determinant().abs() < 1e-12 {
                return false;
            }
            let natural = image_edit::natural_size(paint, w, h);
            let placement = match *grab {
                Some(corner) => {
                    let to = abs.inverse() * Point::new(f64::from(cur.x), f64::from(cur.y));
                    let corners = image_edit::corners(paint, w, h, *start);
                    match image_edit::scale_about_opposite(*start, corners, corner, to) {
                        Some(placement) => placement,
                        None => return true,
                    }
                }
                None => {
                    let (lx, ly) = vector_in_affine(abs, dx, dy);
                    image_edit::pan(*start, Vec2::new(lx, ly))
                }
            };
            let transform = image_edit::stored_matrix(placement, w, h, natural);
            if transform == super::design_gradient::image_transform(paint) {
                return true;
            }
            let op = EditOp::UpdatePaint {
                target: *target,
                slot: *slot,
                index: *index,
                patch: figstudio_fig::edit::PaintPatch {
                    image_transform: Some(transform),
                    ..Default::default()
                },
            };
            let label = if grab.is_some() {
                "Scale image"
            } else {
                "Reposition image"
            };
            (
                vec![op],
                label,
                format!("gui:image-edit:{target}:{slot:?}:{index}"),
                state,
            )
        }
        CanvasDrag::Gradient {
            point,
            at,
            handles,
            last,
            state,
            ..
        } => {
            frame.cursor = Some(CursorIcon::Grabbing);
            if *last == cur || (state.is_none() && distance <= click_dist) {
                return true;
            }
            *last = cur;
            let Some((target, slot, index)) = tab.gradient else {
                return false;
            };
            let Some(node) = tab.doc.node(target) else {
                return false;
            };
            if tab.selection != Some(target)
                || node.data.flag("locked") == Some(true)
                || state.is_some_and(|s| tab.history.state_id() != s)
            {
                return false;
            }
            let (w, h) = figstudio_render::geom::size(&node.data);
            let tf = absolute_transform(&tab.doc, target);
            if w <= 0. || h <= 0. || tf.determinant().abs() < 1e-12 {
                return false;
            }
            let (lx, ly) = vector_in_affine(tf, dx, dy);
            let to = [at[0] + lx / w, at[1] + ly / h];
            // A move that would leave nothing to draw is skipped, as a no-op drag frame.
            let Some(patch) = handles.move_patch(*point, to) else {
                return true;
            };
            let op = EditOp::UpdatePaint {
                target,
                slot,
                index,
                patch,
            };
            (
                vec![op],
                "Move gradient handle",
                format!("gui:gradient:{target}:{slot:?}:{index}"),
                state,
            )
        }
        CanvasDrag::Create { .. } => return false,
    };
    let before = tab.history.state_id();
    if apply_tab_ops_ui(tab, &ops, Some(label), Some(&key)).is_none() {
        return false;
    }
    if before != tab.history.state_id() {
        *state = Some(tab.history.state_id());
    }
    true
}

/// An angle in (-180, 180].
fn normalised(deg: f64) -> f64 {
    let d = deg.rem_euclid(360.0);
    if d > 180.0 { d - 360.0 } else { d }
}

fn keep_resize_aspect(doc: &Document, layers: &[Start], shift: bool) -> bool {
    shift
        || matches!(layers, [layer] if doc.node(layer.id).is_some_and(|n| n.data.flag("proportionsLocked") == Some(true)))
}

/// Snap the dragged handle on its available page-space line (edge or aspect lock), or on both
/// axes for an unconstrained corner. Changing the dimensions leaves the resize anchor fixed.
fn snap_resize(
    rect: KRect,
    original: KRect,
    axes: Affine,
    handle: Handle,
    mode: egui::Modifiers,
    targets: &[KRect],
    tol: f64,
) -> (KRect, Vec<Guide>) {
    let (hx, hy) = handle.local_dir();
    let point = |r: KRect| {
        axes * Point::new(
            r.x0 + (hx + 1.0) * r.width() * 0.5,
            r.y0 + (hy + 1.0) * r.height() * 0.5,
        )
    };
    let anchor = |lo, hi, size, side| if side < 0.0 { hi - size } else { lo };
    let place = |size: Size| {
        if mode.alt {
            KRect::from_center_size(rect.center(), size)
        } else {
            KRect::from_origin_size(
                Point::new(
                    anchor(rect.x0, rect.x1, size.width, hx),
                    anchor(rect.y0, rect.y1, size.height, hy),
                ),
                size,
            )
        }
    };
    let handle_at = point(rect);
    let point_box = |p: Point| KRect::from_origin_size(p, Size::ZERO);
    let (sx, sy, hits) = snap(point_box(handle_at), targets, tol);
    if hits.is_empty() || axes.determinant().abs() < 1e-12 {
        return (rect, Vec::new());
    }
    let aspect = mode.shift && original.width() > 0.0 && original.height() > 0.0;
    let (delta, along) = if !aspect && hx != 0.0 && hy != 0.0 {
        let (x, y) = vector_in_affine(axes, sx, sy);
        let factor = if mode.alt { 2.0 } else { 1.0 };
        (
            Vec2::new(x * hx * factor, y * hy * factor),
            Vec2::new(1.0, 1.0),
        )
    } else {
        let (w, h) = (original.width(), original.height());
        let step = if aspect {
            Vec2::new(w, h) / w.max(h)
        } else {
            Vec2::new(hx.abs(), hy.abs())
        };
        let along = point(place(Size::new(
            rect.width() + step.x,
            rect.height() + step.y,
        ))) - handle_at;
        let scale = hits
            .iter()
            .filter_map(|hit| {
                let (component, offset) = if hit.vertical {
                    (along.x, sx)
                } else {
                    (along.y, sy)
                };
                (component.abs() > 1e-9).then(|| offset / component)
            })
            .filter(|step| step.abs() * along.hypot() <= tol)
            .min_by(|a, b| a.abs().total_cmp(&b.abs()));
        let Some(scale) = scale else {
            return (rect, Vec::new());
        };
        (step * scale, along)
    };
    let size = Size::new(rect.width() + delta.x, rect.height() + delta.y);
    if !size.is_finite()
        || (delta.x != 0.0 && size.width < 1.0)
        || (delta.y != 0.0 && size.height < 1.0)
    {
        return (rect, Vec::new());
    }
    let snapped = place(size);
    let (_, _, mut guides) = snap(point_box(point(snapped)), targets, 1e-6);
    let page = axes.transform_rect_bbox(snapped);
    guides.retain_mut(|guide| {
        let (lo, hi, direction) = if guide.vertical {
            (page.y0, page.y1, along.x)
        } else {
            (page.x0, page.x1, along.y)
        };
        guide.from = guide.from.min(lo);
        guide.to = guide.to.max(hi);
        direction.abs() > 1e-9
    });
    (snapped, guides)
}

/// One layer resizes along its own axes (rotated layers too); several scale inside their
/// shared page box.
fn resize_box(
    doc: &Document,
    layers: &[Start],
    handle: Handle,
    dx: f64,
    dy: f64,
    shift: bool,
) -> KRect {
    let aspect = keep_resize_aspect(doc, layers, shift);
    if let [s] = layers {
        if !aspect {
            let (x, y, w, h) =
                super::canvas_gizmos::resized_local_box(s.abs, handle, (s.w, s.h), dx, dy, true);
            return KRect::new(x, y, x + w, y + h);
        }
        let (lx, ly) = vector_in_affine(s.abs, dx, dy);
        let raw = box_resized(KRect::new(0.0, 0.0, s.w, s.h), handle, lx, ly, aspect);
        let (w, h) = (raw.width().round().max(1.0), raw.height().round().max(1.0));
        let x = if matches!(handle, Handle::W | Handle::NW | Handle::SW) {
            s.w - w
        } else {
            0.0
        };
        let y = if matches!(handle, Handle::N | Handle::NW | Handle::NE) {
            s.h - h
        } else {
            0.0
        };
        return KRect::new(x, y, x + w, y + h);
    }
    box_resized(union(layers).unwrap_or_default(), handle, dx, dy, aspect)
}

#[cfg(test)]
pub(super) fn resize_ops(
    doc: &Document,
    layers: &[Start],
    handle: Handle,
    dx: f64,
    dy: f64,
    shift: bool,
) -> Vec<EditOp> {
    resize_to_box(
        doc,
        layers,
        resize_box(doc, layers, handle, dx, dy, shift),
        true,
    )
}

fn resize_to_box(doc: &Document, layers: &[Start], new: KRect, round: bool) -> Vec<EditOp> {
    if let [s] = layers {
        let anchor = Point::new(new.x0, new.y0);
        let (x, y) = page_point_to_parent_local(doc, s.id, s.abs * anchor, s.local * anchor);
        return vec![
            EditOp::Move {
                target: s.id,
                x,
                y,
                relative: false,
            },
            EditOp::Resize {
                target: s.id,
                width: new.width(),
                height: new.height(),
            },
        ];
    }
    let Some(b0) = union(layers) else {
        return Vec::new();
    };
    let b1 = new;
    let (kx, ky) = (
        b1.width() / b0.width().max(1e-9),
        b1.height() / b0.height().max(1e-9),
    );
    let quantize = |v: f64| if round { v.round() } else { v };
    let page_scale = Affine::translate(b1.origin().to_vec2())
        * Affine::scale_non_uniform(kx, ky)
        * Affine::translate(-b0.origin().to_vec2());
    layers
        .iter()
        .flat_map(|s| {
            let [_, yx, xy, _, _, _] = s.abs.as_coeffs();
            if (kx - ky).abs() > 1e-9
                && (yx.abs() > 1e-9 || xy.abs() > 1e-9)
                && let Some(ops) = skewed_resize(doc, s, page_scale, quantize)
            {
                return ops;
            }
            let to = Point::new(
                b1.x0 + (s.bounds.x0 - b0.x0) * kx,
                b1.y0 + (s.bounds.y0 - b0.y0) * ky,
            );
            let (x, y) = moved_to_from_page(
                doc,
                s.id,
                s.abs * Point::ZERO,
                (s.x, s.y),
                to.x - s.bounds.x0,
                to.y - s.bounds.y0,
            );
            [
                EditOp::Move {
                    target: s.id,
                    x: quantize(x),
                    y: quantize(y),
                    relative: false,
                },
                EditOp::Resize {
                    target: s.id,
                    width: quantize(s.w * kx).max(1.0),
                    height: quantize(s.h * ky).max(1.0),
                },
            ]
        })
        .collect()
}

fn skewed_resize(
    doc: &Document,
    start: &Start,
    page_scale: Affine,
    quantize: impl Fn(f64) -> f64,
) -> Option<[EditOp; 2]> {
    let parent = parent_abs_transform(doc, start.id);
    if parent.determinant().abs() < 1e-12 {
        return None;
    }
    let scaled = page_scale * start.abs;
    let [a, b, c, d, _, _] = start.abs.as_coeffs();
    let [sa, sb, sc, sd, _, _] = scaled.as_coeffs();
    let (x, y) = (a.hypot(b), c.hypot(d));
    let (sx, sy) = (sa.hypot(sb), sc.hypot(sd));
    if [x, y, sx, sy]
        .into_iter()
        .any(|len| !len.is_finite() || len < 1e-12)
    {
        return None;
    }
    let width = quantize(start.w * (sx / x)).max(1.0);
    let height = quantize(start.h * (sy / y)).max(1.0);
    // Transfer edge growth into the size for constraints and vector geometry. Keep the
    // remaining skew and exact page corners in the transform, even after size rounding.
    let transform = parent.inverse()
        * scaled
        * Affine::scale_non_uniform(
            if start.w > 0.0 {
                start.w / width
            } else {
                x / sx
            },
            if start.h > 0.0 {
                start.h / height
            } else {
                y / sy
            },
        );
    let [m00, m10, m01, m11, m02, m12] = transform.as_coeffs();
    Some([
        EditOp::PatchRaw {
            target: start.id,
            set: serde_json::Map::from_iter([(
                "transform".into(),
                serde_json::json!({
                    "m00": m00, "m01": m01, "m02": m02, "m10": m10, "m11": m11, "m12": m12,
                }),
            )]),
            unset: Vec::new(),
        },
        EditOp::Resize {
            target: start.id,
            width,
            height,
        },
    ])
}

/// Each layer turns by `delta` degrees about its own centre, and that centre turns about
/// `centre` (page space), so several layers turn as one.
pub(super) fn rotate_ops(
    doc: &Document,
    layers: &[Start],
    centre: Point,
    delta: f64,
) -> Vec<EditOp> {
    let (sin, cos) = delta.to_radians().sin_cos();
    let mut ops = Vec::new();
    for s in layers {
        ops.push(EditOp::Rotate {
            target: s.id,
            degrees: normalised(s.rot + delta),
            pivot: Pivot::Center,
        });
        let v = s.centre - centre;
        let want = centre
            + figstudio_render::kurbo::Vec2::new(cos * v.x - sin * v.y, sin * v.x + cos * v.y);
        // Where the centre is now (the rotation keeps it), so the move is relative.
        let (w, h) = doc.node(s.id).map_or((0.0, 0.0), |n| {
            let (_, _, w, h) = local_xywh(&n.data);
            (w, h)
        });
        let now = absolute_transform(doc, s.id) * Point::new(w / 2.0, h / 2.0);
        let parent = doc
            .node(s.id)
            .and_then(|n| n.parent)
            .map_or(Affine::IDENTITY, |p| absolute_transform(doc, p));
        let (ox, oy) = vector_in_affine(parent, want.x - now.x, want.y - now.y);
        if ox.abs() > 1e-9 || oy.abs() > 1e-9 {
            ops.push(EditOp::Move {
                target: s.id,
                x: ox,
                y: oy,
                relative: true,
            });
        }
    }
    ops
}

/// Arrow keys move the selection by 1 (Shift: 10) page units, one undo step each.
pub(crate) fn nudge(tab: &mut Tab, dx: f64, dy: f64) {
    let ids = movable(tab);
    let ops: Vec<EditOp> = ids
        .iter()
        .filter_map(|&id| {
            let (x, y, _, _) = local_xywh(&tab.doc.node(id)?.data);
            let (nx, ny) = moved_to(&tab.doc, id, x, y, dx, dy);
            Some(EditOp::Move {
                target: id,
                x: nx,
                y: ny,
                relative: false,
            })
        })
        .collect();
    if !ops.is_empty() {
        let _ = apply_tab_ops_ui(tab, &ops, Some("Nudge"), None);
    }
}

#[cfg(test)]
#[path = "canvas_select_tests.rs"]
mod tests;
