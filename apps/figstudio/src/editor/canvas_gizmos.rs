//! Interactive canvas gizmos: 8-handle resize, direct layer drag, and shape/text creation tools.

use egui::{CursorIcon, Pos2, Rect, Stroke, StrokeKind, Ui, pos2};
use figstudio_fig::edit::EditOp;
use figstudio_fig::{Document, Guid};
use figstudio_render::absolute_transform;
#[cfg(test)]
use figstudio_render::geom;
use figstudio_render::kurbo::{Affine, Point};

use crate::canvas::Tool;
use crate::tab::Tab;
use crate::theme;

use super::apply_tab_ops_ui;
use super::canvas_select::{self, Pointer, Start};
use super::design_gradient::{GradientPoint, Handles};

/// Which of the 8 resize handles around a selected layer is being dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    NW,
    N,
    NE,
    E,
    SE,
    S,
    SW,
    W,
}

impl Handle {
    pub const ALL: [Self; 8] = [
        Self::NW,
        Self::N,
        Self::NE,
        Self::E,
        Self::SE,
        Self::S,
        Self::SW,
        Self::W,
    ];

    pub fn cursor(self) -> CursorIcon {
        match self {
            Self::NW | Self::SE => CursorIcon::ResizeNwSe,
            Self::NE | Self::SW => CursorIcon::ResizeNeSw,
            Self::N | Self::S => CursorIcon::ResizeVertical,
            Self::E | Self::W => CursorIcon::ResizeHorizontal,
        }
    }

    pub(super) fn local_dir(self) -> (f64, f64) {
        match self {
            Self::NW => (-1.0, -1.0),
            Self::N => (0.0, -1.0),
            Self::NE => (1.0, -1.0),
            Self::E => (1.0, 0.0),
            Self::SE => (1.0, 1.0),
            Self::S => (0.0, 1.0),
            Self::SW => (-1.0, 1.0),
            Self::W => (-1.0, 0.0),
        }
    }

    /// Resize cursor rotated into screen space for a node with absolute transform `tf`.
    pub(super) fn cursor_for(self, tf: Affine) -> CursorIcon {
        let (ux, uy) = self.local_dir();
        let d = tf * Point::new(ux, uy) - tf * Point::ZERO;
        if d.hypot() < 1e-9 {
            return self.cursor();
        }
        let angle = d.y.atan2(d.x).rem_euclid(std::f64::consts::PI);
        let octant = (angle / std::f64::consts::FRAC_PI_4).round() as i32 % 4;
        match octant {
            0 => CursorIcon::ResizeHorizontal,
            1 => CursorIcon::ResizeNwSe,
            2 => CursorIcon::ResizeVertical,
            _ => CursorIcon::ResizeNeSw,
        }
    }
}

/// The page-space gesture and its last successful edit, used to avoid repeated writes and
/// to ensure that Escape can undo only this gesture's transaction.
#[derive(Clone, Debug)]
pub enum CanvasDrag {
    Move {
        layers: Vec<Start>,
        start_pointer_page: Pos2,
        select: Option<Guid>,
        key: String,
        moved: bool,
        last_delta: Option<(f64, f64)>,
        state: Option<u64>,
    },
    Resize {
        layers: Vec<Start>,
        start_pointer_page: Pos2,
        handle: Handle,
        inside: bool,
        last_box: Option<(f64, f64, f64, f64)>,
        state: Option<u64>,
    },
    Rotate {
        layers: Vec<Start>,
        start_pointer_page: Pos2,
        centre: Point,
        state: Option<u64>,
    },
    ImageCrop {
        start_pointer_page: Pos2,
        target: Guid,
        slot: figstudio_fig::edit::PaintSlot,
        index: usize,
        transform: [[f64; 3]; 2],
        state: Option<u64>,
    },
    /// Edit image: a pan (`grab` is `None`) or a corner scale (`grab` is the corner index).
    ImageEdit {
        start_pointer_page: Pos2,
        target: Guid,
        slot: figstudio_fig::edit::PaintSlot,
        index: usize,
        /// The placement when the drag began, in node units.
        start: Affine,
        grab: Option<usize>,
        state: Option<u64>,
    },
    Gradient {
        start_pointer_page: Pos2,
        /// The handle grabbed, and its unit-square point when the drag began.
        point: GradientPoint,
        at: [f64; 2],
        handles: Handles,
        last: Pos2,
        state: Option<u64>,
    },
    Create {
        tool: Tool,
        start_page: Pos2,
        cur_page: Pos2,
    },
}

/// Per-frame gizmo arbitration outcome returned to `canvas::show` before click, text, and marquee handling.
#[derive(Debug, Default)]
pub struct GizmoFrame {
    pub cursor: Option<CursorIcon>,
    /// True when gizmos owned the click (creation tool, resize handle, or completed move drag).
    pub consumed_click: bool,
    /// True when canvas marquee dragging must not run this frame.
    pub blocks_marquee: bool,
    /// True when canvas text-selection input must not run this frame.
    pub blocks_text: bool,
    pub(super) guides: Vec<canvas_select::Guide>,
    pub(super) gaps: Vec<(Point, Point)>,
    pub(super) label: Option<(Pos2, String)>,
    pub(super) pointer: Option<Pos2>,
}

/// Finishes any active canvas drag and seals coalesced undo history so the next drag
/// begins a fresh undo entry.
pub fn end_edit_drag(tab: &mut Tab) {
    if tab.edit_drag.take().is_some() {
        tab.history.seal_coalesce();
    }
}

/// Cancels an active canvas drag on Escape, reverting any in-progress Move or Resize
/// mutation owned by this drag while preserving the current selection. Returns whether a drag
/// was active.
pub fn cancel_edit_drag(tab: &mut Tab) -> bool {
    let Some(drag) = tab.edit_drag.take() else {
        return false;
    };
    let drag_state = match drag {
        CanvasDrag::Move { state, .. }
        | CanvasDrag::Resize { state, .. }
        | CanvasDrag::Rotate { state, .. }
        | CanvasDrag::Gradient { state, .. }
        | CanvasDrag::ImageCrop { state, .. }
        | CanvasDrag::ImageEdit { state, .. } => state,
        CanvasDrag::Create { .. } => None,
    };
    if drag_state.is_some_and(|id| id == tab.history.state_id()) {
        let res = super::undo_tab(tab);
        let _ = super::record_tab_error(tab, res);
    }
    tab.history.seal_coalesce();
    true
}

/// Handles canvas creation tools, 8-handle resize dragging, and direct selection dragging
/// ahead of `canvas::show`'s click, text-selection, and marquee handlers.
pub fn canvas_gizmos_input(
    ui: &mut Ui,
    response: &egui::Response,
    rect: Rect,
    tab: &mut Tab,
    tool: &mut Tool,
    panning: bool,
    snapping: bool,
) -> GizmoFrame {
    if panning || tab.preview.is_some() {
        end_edit_drag(tab);
        return GizmoFrame::default();
    }
    super::shape_builder::cancel_stale(tab);
    // Another tool picked mid-path: the path so far is kept.
    if *tool != Tool::Pen && tab.pen.is_some() {
        super::vector_edit::finish_pen(tab, false);
    }
    // Another tool picked mid-drag: the stroke is dropped.
    if *tool != Tool::Pencil {
        tab.pencil = None;
    }
    if tab.edit_drag.is_some() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        cancel_edit_drag(tab);
        return GizmoFrame {
            cursor: None,
            consumed_click: true,
            blocks_marquee: true,
            blocks_text: true,
            ..Default::default()
        };
    }

    let pointer_pos = ui.input(|i| i.pointer.interact_pos());
    let primary_pressed = ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary));
    let primary_down = ui.input(|i| i.pointer.button_down(egui::PointerButton::Primary));
    let primary_released = ui.input(|i| i.pointer.button_released(egui::PointerButton::Primary));
    let canvas_hovered = response.hovered();
    let canvas_owns_press =
        response.is_pointer_button_down_on() || response.clicked_by(egui::PointerButton::Primary);
    let canvas_owns_drag =
        response.is_pointer_button_down_on() || response.dragged_by(egui::PointerButton::Primary);

    let pointer = Pointer {
        pos: pointer_pos.filter(|_| {
            canvas_hovered
                || ((canvas_owns_drag || primary_released)
                    && (tab.edit_drag.is_some()
                        || tab.vector_edit.as_ref().is_some_and(|s| s.is_dragging())
                        || tab.pen.as_ref().is_some_and(|p| p.dragging)
                        || tab.pencil.is_some()))
        }),
        pressed: primary_pressed && canvas_owns_press && canvas_hovered,
        down: primary_down && canvas_owns_drag,
        released: primary_released,
        modifiers: ui.input(|i| i.modifiers),
    };
    if tab.shape_builder.is_some() {
        if primary_pressed
            && pointer.pressed
            && let Some(pos) = pointer.pos
        {
            super::shape_builder::click(tab, rect.min, pos, pointer.modifiers.alt);
        }
        return GizmoFrame {
            consumed_click: true,
            blocks_marquee: true,
            blocks_text: true,
            pointer: pointer.pos,
            ..Default::default()
        };
    }
    if *tool == Tool::Pencil {
        end_edit_drag(tab);
        let cursor = super::pencil::gesture(rect, tab, tool, &pointer);
        return GizmoFrame {
            cursor,
            consumed_click: true,
            blocks_marquee: true,
            blocks_text: true,
            pointer: pointer.pos,
            ..Default::default()
        };
    }
    if *tool == Tool::Pen || (*tool == Tool::Select && tab.vector_edit.is_some()) {
        end_edit_drag(tab);
        let cursor = if *tool == Tool::Pen {
            super::vector_edit::pen(rect, tab, &pointer)
        } else {
            super::vector_edit::gestures(rect, tab, &pointer)
        };
        return GizmoFrame {
            cursor,
            consumed_click: true,
            blocks_marquee: true,
            blocks_text: true,
            pointer: pointer.pos,
            ..Default::default()
        };
    }
    // 1. Creation tools (`Frame`, `Section`, `Rectangle`, `Ellipse`, `Line`, `Text`).
    if tool.is_creation() {
        if !matches!(tab.edit_drag, Some(CanvasDrag::Create { .. })) {
            end_edit_drag(tab);
        }
        if primary_pressed
            && canvas_owns_press
            && let Some(pos) = pointer_pos
            && rect.contains(pos)
        {
            tab.marquee.clear();
            let p = tab.view.to_page(rect.min, pos);
            tab.edit_drag = Some(CanvasDrag::Create {
                tool: *tool,
                start_page: p,
                cur_page: p,
            });
        }
        if let Some(CanvasDrag::Create {
            tool: create_tool,
            start_page,
            ref mut cur_page,
        }) = tab.edit_drag
        {
            if let Some(pos) = pointer_pos {
                *cur_page = tab.view.to_page(rect.min, pos);
            }
            if primary_released {
                let end_p = *cur_page;
                tab.edit_drag = None;
                let w =
                    f64::from((end_p.x - start_page.x).abs()).max(if create_tool == Tool::Text {
                        120.0
                    } else {
                        80.0
                    });
                let h = f64::from((end_p.y - start_page.y).abs())
                    .max(if create_tool == Tool::Line { 0.0 } else { 60.0 });
                let x = f64::from(start_page.x.min(end_p.x));
                let y = f64::from(start_page.y.min(end_p.y));
                let op = match create_tool {
                    Tool::Text => EditOp::CreateText {
                        id: None,
                        parent: tab.page,
                        x,
                        y,
                        characters: "Text".into(),
                        font_family: "Inter".into(),
                        font_style: "Regular".into(),
                        font_size: 20.0,
                        fill_hex: "#111827".into(),
                    },
                    other => EditOp::CreateShape {
                        id: None,
                        kind: other.shape_kind().unwrap_or("FRAME").into(),
                        parent: tab.page,
                        name: None,
                        x,
                        y,
                        width: w,
                        height: h,
                        corner_radius: 0.0,
                        fill_hex: None,
                        // Figma's defaults: five points at 38% inner radius, three sides.
                        count: match create_tool {
                            Tool::Star => Some(5),
                            Tool::Polygon => Some(3),
                            _ => None,
                        },
                        star_inner_scale: (create_tool == Tool::Star).then_some(0.38),
                    },
                };
                if let Some(ids) = apply_tab_ops_ui(tab, &[op], Some("Create layer"), None)
                    && let Some(&new_id) = ids.first()
                {
                    tab.select(Some(new_id));
                }
                *tool = Tool::Select;
            } else if !primary_down || !canvas_owns_drag {
                tab.edit_drag = None;
            }
        }
        return GizmoFrame {
            cursor: canvas_hovered.then_some(CursorIcon::Crosshair),
            consumed_click: true,
            blocks_marquee: true,
            blocks_text: true,
            ..Default::default()
        };
    }

    if matches!(tab.edit_drag, Some(CanvasDrag::Create { .. })) {
        end_edit_drag(tab);
    }

    if *tool != Tool::Select || tab.text_select.is_some() || tab.inner.is_some() {
        end_edit_drag(tab);
        return GizmoFrame::default();
    }

    canvas_select::gestures(
        rect,
        tab,
        &pointer,
        snapping,
        f64::from(ui.ctx().options(|o| o.input_options.max_click_dist)),
    )
}

/// Paints the creation preview rectangle and oriented 8-handle selection gizmo on top of outlines.
pub fn canvas_gizmos_paint(
    painter: &egui::Painter,
    rect: Rect,
    tab: &Tab,
    tool: Tool,
    frame: &GizmoFrame,
) {
    if tab.preview.is_some() {
        return;
    }
    if tab.shape_builder.is_some() {
        super::shape_builder::paint(painter, rect.min, tab);
        return;
    }
    if let Some(CanvasDrag::Create {
        start_page,
        cur_page,
        ..
    }) = tab.edit_drag
    {
        let min_p = pos2(start_page.x.min(cur_page.x), start_page.y.min(cur_page.y));
        let max_p = pos2(start_page.x.max(cur_page.x), start_page.y.max(cur_page.y));
        let s0 = tab.view.to_screen(rect.min, min_p);
        let s1 = tab.view.to_screen(rect.min, max_p);
        painter.rect_stroke(
            Rect::from_min_max(s0, s1),
            0.0,
            Stroke::new(1.5, theme::ACCENT),
            StrokeKind::Outside,
        );
        return;
    }
    if tool == Tool::Pen {
        super::vector_edit::paint_pen(painter, rect, tab, frame.pointer);
        return;
    }
    if tool == Tool::Pencil {
        super::pencil::paint(painter, rect, tab);
        return;
    }
    if tool == Tool::Select && tab.vector_edit.is_some() {
        super::vector_edit::paint(painter, rect, tab);
        return;
    }
    if tool != Tool::Select || tab.text_select.is_some() || tab.inner.is_some() {
        return;
    }
    super::canvas_grids::paint(painter, rect, tab);
    super::canvas_annotations::paint(painter, rect, tab);
    canvas_select::paint(painter, tab, rect.min, frame);
}

pub(super) fn parent_abs_transform(doc: &Document, target: Guid) -> Affine {
    doc.node(target)
        .and_then(|n| n.parent)
        .map_or(Affine::IDENTITY, |parent| absolute_transform(doc, parent))
}

pub(super) fn page_point_to_parent_local(
    doc: &Document,
    target: Guid,
    page_point: Point,
    fallback: Point,
) -> (f64, f64) {
    let parent_abs = parent_abs_transform(doc, target);
    if parent_abs.determinant().abs() < 1e-12 {
        (fallback.x, fallback.y)
    } else {
        let local = parent_abs.inverse() * page_point;
        (local.x, local.y)
    }
}

pub(super) fn vector_in_affine(abs: Affine, dx: f64, dy: f64) -> (f64, f64) {
    if abs.determinant().abs() < 1e-12 {
        return (dx, dy);
    }
    let inv = abs.inverse();
    let v = inv * Point::new(dx, dy) - inv * Point::ZERO;
    (v.x, v.y)
}

/// Where a Move drag by page vector `(dx, dy)` puts `target`'s parent-local translation,
/// projecting the anchored page-space origin through the target's current parent transform so
/// parent rebasing (booleans, Auto-Layout) never compounds across ticks.
pub(super) fn moved_to_from_page(
    doc: &Document,
    target: Guid,
    orig_origin_page: Point,
    orig_local: (f64, f64),
    dx: f64,
    dy: f64,
) -> (f64, f64) {
    page_point_to_parent_local(
        doc,
        target,
        Point::new(orig_origin_page.x + dx, orig_origin_page.y + dy),
        Point::new(orig_local.0 + dx, orig_local.1 + dy),
    )
}

pub(super) fn moved_to(
    doc: &Document,
    target: Guid,
    orig_x: f64,
    orig_y: f64,
    dx: f64,
    dy: f64,
) -> (f64, f64) {
    let orig_origin_page = absolute_transform(doc, target) * Point::ZERO;
    moved_to_from_page(doc, target, orig_origin_page, (orig_x, orig_y), dx, dy)
}

pub(super) fn resized_local_box(
    orig_abs: Affine,
    handle: Handle,
    (orig_w, orig_h): (f64, f64),
    dx: f64,
    dy: f64,
    snap_size: bool,
) -> (f64, f64, f64, f64) {
    let (lx, ly) = vector_in_affine(orig_abs, dx, dy);
    let snap = |v: f64| if snap_size { v.round() } else { v };
    let (mut nw, mut nh) = (orig_w, orig_h);
    let (mut sx, mut sy) = (0.0, 0.0);
    match handle {
        Handle::E | Handle::NE | Handle::SE => nw = snap(orig_w + lx).max(1.0),
        Handle::W | Handle::NW | Handle::SW => {
            nw = snap(orig_w - lx).max(1.0);
            sx = orig_w - nw;
        }
        _ => {}
    }
    match handle {
        Handle::S | Handle::SE | Handle::SW => nh = snap(orig_h + ly).max(1.0),
        Handle::N | Handle::NW | Handle::NE => {
            nh = snap(orig_h - ly).max(1.0);
            sy = orig_h - nh;
        }
        _ => {}
    }
    (sx, sy, nw, nh)
}

#[cfg(test)]
fn resized_with(
    doc: &Document,
    target: Guid,
    handle: Handle,
    orig: (f64, f64, f64, f64),
    dx: f64,
    dy: f64,
    snap_size: bool,
) -> (f64, f64, f64, f64) {
    let (_, _, orig_w, orig_h) = orig;
    let orig_abs = absolute_transform(doc, target);
    let orig_local = doc
        .node(target)
        .map_or(Affine::IDENTITY, |n| geom::affine(n.data.get("transform")));
    let (sx, sy, nw, nh) = resized_local_box(orig_abs, handle, (orig_w, orig_h), dx, dy, snap_size);
    let (nx, ny) = page_point_to_parent_local(
        doc,
        target,
        orig_abs * Point::new(sx, sy),
        orig_local * Point::new(sx, sy),
    );
    (nx, ny, nw, nh)
}

#[cfg(test)]
#[path = "canvas_gizmos_tests.rs"]
mod tests;
