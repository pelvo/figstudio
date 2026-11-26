//! Interactive canvas gizmos: 8-handle resize, direct layer drag, and shape/text creation tools.

use egui::{CursorIcon, Pos2, Rect, Stroke, StrokeKind, Ui, pos2};
use figstudio_fig::edit::EditOp;
use figstudio_fig::{Document, Guid};
use figstudio_render::kurbo::{Affine, Point};
use figstudio_render::{absolute_transform, geom};

use crate::canvas::Tool;
use crate::tab::{Tab, View};
use crate::theme;

use super::apply_tab_ops;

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
}

/// Active interactive gesture on the canvas.
#[derive(Clone, Debug)]
pub enum CanvasDrag {
    /// Moving the selection (or, once it moves, the unselected layer `select` pressed).
    Move {
        layers: Vec<super::canvas_select::Start>,
        start_pointer_page: Pos2,
        moved: bool,
        /// The undo step's coalesce key (an Alt-drag's copies share it).
        key: String,
        select: Option<Guid>,
    },
    Resize {
        layers: Vec<super::canvas_select::Start>,
        handle: Handle,
        start_pointer_page: Pos2,
    },
    /// Turning the selection about `centre` (page space).
    Rotate {
        layers: Vec<super::canvas_select::Start>,
        start_pointer_page: Pos2,
        centre: figstudio_render::kurbo::Point,
    },
    Create {
        tool: Tool,
        start_page: Pos2,
        cur_page: Pos2,
    },
}

impl CanvasDrag {
    fn start_move(doc: &Document, target: Guid, start_pointer_page: Pos2) -> Option<Self> {
        let node = doc.node(target)?;
        let (ox, oy, _, _) = local_xywh(&node.data);
        Some(Self::Move {
            target,
            start_pointer_page,
            orig_origin_page: absolute_transform(doc, target) * Point::ZERO,
            orig_local: (ox, oy),
            moved: false,
            last_applied: None,
            drag_state_id: None,
        })
    }

    fn start_resize(
        doc: &Document,
        target: Guid,
        handle: Handle,
        start_pointer_page: Pos2,
        inside_node: bool,
    ) -> Option<Self> {
        let node = doc.node(target)?;
        let (_, _, orig_w, orig_h) = local_xywh(&node.data);
        Some(Self::Resize {
            target,
            handle,
            start_pointer_page,
            orig_abs: absolute_transform(doc, target),
            orig_local: geom::affine(node.data.get("transform")),
            orig_w,
            orig_h,
            mutated: false,
            inside_node,
            last_applied: None,
            drag_state_id: None,
        })
    }
}

/// Per-frame gizmo arbitration outcome returned to `canvas::show` before click, text, and marquee handling.
#[derive(Clone, Copy, Debug, Default)]
pub struct GizmoFrame {
    pub cursor: Option<CursorIcon>,
    /// True when gizmos owned the click (creation tool, resize handle, or completed move drag).
    pub consumed_click: bool,
    /// True when canvas marquee dragging must not run this frame.
    pub blocks_marquee: bool,
    /// True when canvas text-selection input must not run this frame.
    pub blocks_text: bool,
}

struct SelectionHandles {
    tf: Affine,
    w: f64,
    h: f64,
    points: [Pos2; 8],
}

impl SelectionHandles {
    fn for_node(canvas_rect: Rect, tab: &Tab, node_id: Guid) -> Option<Self> {
        let node = tab.doc.node(node_id)?;
        if tab.doc.page_of(node_id) != Some(tab.page) {
            return None;
        }
        let tf = absolute_transform(&tab.doc, node_id);
        let (w, h) = geom::size(&node.data);
        let points = Handle::ALL.map(|handle| {
            let (u, v) = handle.local_uv();
            let p = tf * Point::new(u * w, v * h);
            tab.view
                .to_screen(canvas_rect.min, pos2(p.x as f32, p.y as f32))
        });
        Some(Self { tf, w, h, points })
    }

    fn contains_screen(&self, canvas_rect: Rect, view: View, pos: Pos2) -> bool {
        if self.tf.determinant().abs() > 1e-12 {
            let page = view.to_page(canvas_rect.min, pos);
            let local = self.tf.inverse() * Point::new(f64::from(page.x), f64::from(page.y));
            let axis_pad = |axis: Point, size: f64| -> f64 {
                if size >= 1.0 {
                    return 0.0;
                }
                let scale = (self.tf * axis - self.tf * Point::ZERO).hypot();
                if scale > 1e-9 {
                    4.0 / (f64::from(view.zoom) * scale)
                } else {
                    0.0
                }
            };
            let px = axis_pad(Point::new(1.0, 0.0), self.w);
            let py = axis_pad(Point::new(0.0, 1.0), self.h);
            return local.x >= -px
                && local.x <= self.w + px
                && local.y >= -py
                && local.y <= self.h + py;
        }
        let mut bounds = Rect::NOTHING;
        for p in self.points {
            bounds.extend_with(p);
        }
        bounds.contains(pos)
    }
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
        CanvasDrag::Move {
            moved: true,
            drag_state_id: Some(id),
            ..
        }
        | CanvasDrag::Resize {
            mutated: true,
            drag_state_id: Some(id),
            ..
        } => Some(id),
        _ => None,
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
) -> Option<CursorIcon> {
    if panning || tab.preview.is_some() {
        end_edit_drag(tab);
        return GizmoFrame::default();
    }
    if tab.edit_drag.is_some() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        cancel_edit_drag(tab);
        return GizmoFrame {
            cursor: None,
            consumed_click: true,
            blocks_marquee: true,
            blocks_text: true,
        };
    }
    // Another tool picked mid-path: the path so far is kept.
    if *tool != Tool::Pen && tab.pen.is_some() {
        super::vector_edit::finish_pen(tab, false);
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

    let pointer = super::canvas_select::Pointer {
        pos: pointer_pos,
        pressed: primary_pressed,
        down: primary_down,
        released: primary_released,
        modifiers: ui.input(|i| i.modifiers),
        double: ui.input(|i| {
            i.pointer
                .button_double_clicked(egui::PointerButton::Primary)
        }),
    };
    if *tool == Tool::Pen {
        let cursor = super::vector_edit::pen(painter, rect, tab, &pointer);
        if tab.reset_tool_to_select {
            *tool = Tool::Select;
        }
        return cursor;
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
                        count: None,
                        star_inner_scale: None,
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
        };
    }

    if matches!(tab.edit_drag, Some(CanvasDrag::Create { .. })) {
        end_edit_drag(tab);
    }

    super::canvas_select::gestures(painter, rect, tab, &pointer, snapping)
}

/// Applies one pointer update to an active Move or Resize drag. Returns `false` when an edit
/// operation fails and the caller must abort the drag.
fn step_edit_drag(
    tab: &mut Tab,
    drag: &mut CanvasDrag,
    cur_page: Pos2,
    click_dist: f64,
    cursor: &mut Option<CursorIcon>,
) -> bool {
    let start = match drag {
        CanvasDrag::Move {
            start_pointer_page, ..
        }
        | CanvasDrag::Resize {
            start_pointer_page, ..
        } => *start_pointer_page,
        CanvasDrag::Create { .. } => return true,
    };
    let dx = f64::from(cur_page.x - start.x);
    let dy = f64::from(cur_page.y - start.y);
    let screen_dist = dx.hypot(dy) * f64::from(tab.view.zoom);

    match drag {
        CanvasDrag::Move {
            target,
            orig_origin_page,
            orig_local,
            moved,
            last_applied,
            drag_state_id,
            ..
        } => {
            if !*moved && screen_dist <= click_dist {
                return true;
            }
            tab.marquee.clear();
            let sdx = dx.round();
            let sdy = dy.round();
            let prev = last_applied.unwrap_or((0.0, 0.0));
            if (sdx - prev.0).abs() <= 1e-6 && (sdy - prev.1).abs() <= 1e-6 {
                if *moved {
                    *cursor = Some(CursorIcon::Grabbing);
                }
                return true;
            }
            let (x, y) =
                moved_to_from_page(&tab.doc, *target, *orig_origin_page, *orig_local, sdx, sdy);
            let key = format!("gui:move:{target}");
            let ok = apply_tab_ops_ui(
                tab,
                &[EditOp::Move {
                    target: *target,
                    x,
                    y,
                    relative: false,
                }],
                Some("Move layer"),
                Some(&key),
            )
            .is_some();
            if ok {
                *moved = true;
                *last_applied = Some((sdx, sdy));
                *drag_state_id = Some(tab.history.state_id());
                *cursor = Some(CursorIcon::Grabbing);
            }
            ok
        }
        CanvasDrag::Resize {
            target,
            handle,
            orig_abs,
            orig_local,
            orig_w,
            orig_h,
            mutated,
            inside_node,
            last_applied,
            drag_state_id,
            ..
        } => {
            *cursor = Some(handle.cursor_for(absolute_transform(&tab.doc, *target)));
            let threshold = if *inside_node { click_dist } else { 2.0 };
            if !*mutated && screen_dist <= threshold {
                return true;
            }
            tab.marquee.clear();
            let (sx, sy, nw, nh) =
                resized_local_box(*orig_abs, *handle, (*orig_w, *orig_h), dx, dy, true);
            let prev = last_applied.unwrap_or((0.0, 0.0, *orig_w, *orig_h));
            let changed = (sx - prev.0).abs() > 1e-6
                || (sy - prev.1).abs() > 1e-6
                || (nw - prev.2).abs() > 1e-6
                || (nh - prev.3).abs() > 1e-6;
            if !changed {
                return true;
            }
            let (nx, ny) = page_point_to_parent_local(
                &tab.doc,
                *target,
                *orig_abs * Point::new(sx, sy),
                *orig_local * Point::new(sx, sy),
            );
            let key = format!("gui:resize:{target}");
            let ok = apply_tab_ops_ui(
                tab,
                &[
                    EditOp::Move {
                        target: *target,
                        x: nx,
                        y: ny,
                        relative: false,
                    },
                    EditOp::Resize {
                        target: *target,
                        width: nw,
                        height: nh,
                    },
                ],
                Some("Resize layer"),
                Some(&key),
            )
            .is_some();
            if ok {
                *mutated = true;
                *last_applied = Some((sx, sy, nw, nh));
                *drag_state_id = Some(tab.history.state_id());
            }
            ok
        }
        CanvasDrag::Create { .. } => true,
    }
}

/// Where a Move drag by page vector `(dx, dy)` puts `target`'s parent-local translation,
/// starting at `(orig_x, orig_y)`: the pointer delta goes through the parent's transform, so
/// the layer follows the pointer under rotated or scaled ancestors.
pub(super) fn moved_to(
    doc: &Document,
    target: Guid,
    orig_x: f64,
    orig_y: f64,
    dx: f64,
    dy: f64,
) -> (f64, f64) {
    let parent = doc.node(target).and_then(|n| n.parent);
    let (px, py) = page_vector_in(doc, parent, dx, dy);
    (orig_x + px, orig_y + py)
}

/// The translation and size after dragging `handle` by page vector `(dx, dy)`, from `orig`
/// `(x, y, w, h)`. The delta is measured along the layer's own axes, and a left or top handle
/// moves the translation along those axes so the opposite edge stays put; `aspect` keeps the
/// width-to-height ratio.
pub(super) fn resized_to(
    doc: &Document,
    target: Guid,
    handle: Handle,
    orig: (f64, f64, f64, f64),
    dx: f64,
    dy: f64,
    aspect: bool,
) -> (f64, f64, f64, f64) {
    let (orig_x, orig_y, orig_w, orig_h) = orig;
    let (lx, ly) = page_vector_in(doc, Some(target), dx, dy);
    // The layer's box in its own axes, resized like a page box, then read back.
    let b = super::canvas_select::box_resized(
        figstudio_render::kurbo::Rect::new(0.0, 0.0, orig_w, orig_h),
        handle,
        lx,
        ly,
        aspect,
    );
    let (nw, nh) = (b.width(), b.height());
    let (sx, sy) = (b.x0, b.y0);
    // The shift along the layer's axes, in its parent's coordinates (the layer's own
    // rotation and scale, without its translation).
    let parent = doc.node(target).and_then(|n| n.parent);
    let own = absolute_transform(doc, target);
    let local = match parent.map(|p| absolute_transform(doc, p)) {
        Some(p) if p.determinant().abs() > 1e-12 => p.inverse() * own,
        _ => own,
    };
    let shift = local * Point::new(sx, sy) - local * Point::ZERO;
    (orig_x + shift.x, orig_y + shift.y, nw, nh)
}

#[cfg(test)]
#[path = "canvas_gizmos_tests.rs"]
mod tests;
