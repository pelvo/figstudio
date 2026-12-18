//! The canvas: pan / zoom input, background rendering, selection and hover outlines.

use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2};
use figstudio_fig::Guid;
use figstudio_render::kurbo::Point;
use figstudio_render::{
    absolute_transform, color::AlphaColor, content_bounds, geom, page_background,
};

use crate::copy_menu;
use crate::marquee;
use crate::tab::{Tab, View};
use crate::theme;
use crate::tiles_view::Tiles;
use crate::worker::Workers;

#[cfg(test)]
thread_local! {
    pub(crate) static HIT_CHAIN_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Screen-space hit slop (points) around thin strokes so 1–2 px lines stay easy to click at
/// any zoom level while off-stroke empty bounding-box interiors pass through.
const HIT_SLOP_PX: f64 = 4.0;

pub(crate) fn hit_options(zoom: f32) -> figstudio_render::HitOptions {
    figstudio_render::HitOptions {
        tolerance: HIT_SLOP_PX / f64::from(zoom).max(1e-3),
        skip_locked: true,
    }
}

fn hit_chain(tab: &Tab, point: Point) -> Vec<Guid> {
    #[cfg(test)]
    HIT_CHAIN_CALLS.with(|calls| calls.set(calls.get() + 1));
    tab.pick_cache.page_chain(tab, point)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Frame,
    Section,
    Rectangle,
    Ellipse,
    Line,
    /// A star: drag its bounds; five points, the inner ratio fixed (as Figma's default).
    Star,
    /// A regular polygon, three sides by default.
    Polygon,
    /// Drag a box to make a slice: an export area that draws no paint on the canvas.
    Slice,
    Text,
    /// Click points (drag for curves) to draw a path.
    Pen,
    /// Drag freehand: the stroke becomes one open vector with a 1 pt stroke and no fill.
    Pencil,
    Hand,
    Zoom,
}

impl Tool {
    pub fn is_creation(self) -> bool {
        matches!(
            self,
            Self::Frame
                | Self::Section
                | Self::Rectangle
                | Self::Ellipse
                | Self::Line
                | Self::Star
                | Self::Polygon
                | Self::Slice
                | Self::Text
        )
    }

    pub fn shape_kind(self) -> Option<&'static str> {
        match self {
            Self::Frame => Some("FRAME"),
            Self::Section => Some("SECTION"),
            Self::Rectangle => Some("ROUNDED_RECTANGLE"),
            Self::Ellipse => Some("ELLIPSE"),
            Self::Line => Some("LINE"),
            Self::Star => Some("STAR"),
            Self::Polygon => Some("REGULAR_POLYGON"),
            Self::Slice => Some("SLICE"),
            _ => None,
        }
    }
}

pub fn fit(tab: &mut Tab, rect: Rect) {
    let Some(b) = content_bounds(&tab.doc, tab.page) else {
        tab.view = View {
            zoom: 1.0,
            pan: rect.size() / 2.0,
        };
        return;
    };
    fit_rect(
        tab,
        rect,
        Rect::from_min_max(
            Pos2::new(b.x0 as f32, b.y0 as f32),
            Pos2::new(b.x1 as f32, b.y1 as f32),
        ),
    );
}

/// Fits node `id` into `rect`; nothing happens when it has no bounds.
pub(crate) fn fit_node(tab: &mut Tab, rect: Rect, id: Guid) {
    if let Some(b) = figstudio_render::node_bounds(&tab.doc, id) {
        let page = Rect::from_min_max(
            Pos2::new(b.x0 as f32, b.y0 as f32),
            Pos2::new(b.x1 as f32, b.y1 as f32),
        );
        fit_rect(tab, rect, page);
    }
}

pub fn fit_rect(tab: &mut Tab, rect: Rect, page_rect: Rect) {
    let margin = 40.0;
    let avail = (rect.size() - Vec2::splat(margin * 2.0)).max(Vec2::splat(10.0));
    let size = page_rect.size().max(Vec2::splat(1.0));
    let zoom = (avail.x / size.x)
        .min(avail.y / size.y)
        .clamp(crate::tab::MIN_ZOOM, crate::tab::MAX_ZOOM);
    let centre = page_rect.center().to_vec2() * zoom;
    tab.view = View {
        zoom,
        pan: rect.size() / 2.0 - centre,
    };
}

/// How the canvas behaves this frame.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub tool: Tool,
    /// Space is held: dragging pans.
    pub space_held: bool,
    /// A modal covers the app: ignore canvas gizmo pointer input.
    pub inert: bool,
    /// The card's corner radius.
    pub radius: f32,
    /// Names above top-level frames (Settings → Canvas).
    pub frame_labels: bool,
    /// A plain scroll wheel zooms, and pans with ⌘ / Ctrl (Settings → Canvas).
    pub scroll_zooms: bool,
    /// Moved layers snap to their siblings and frame (Settings → Canvas).
    pub snapping: bool,
    /// How Preview sizes its screen.
    pub scaling: crate::preview::Scaling,
}

/// Draws the canvas (with rounded corners) and handles its input. Returns the page-space
/// cursor position.
pub fn show(
    ui: &mut egui::Ui,
    tab: &mut Tab,
    workers: &mut Workers,
    tiles: &mut Tiles,
    options: Options,
) -> Option<Pos2> {
    let Options {
        tool,
        space_held,
        inert,
        radius,
        frame_labels,
        scroll_zooms,
        snapping,
        scaling,
    } = options;
    if tab.preview.is_some() {
        CanvasClick::clear(ui.ctx());
        return crate::preview::show(ui, tab, workers, tiles, radius, scaling);
    }
    let rect = ui.available_rect_before_wrap();
    let response = ui.allocate_rect(rect, Sense::click_and_drag());
    crate::a11y::describe_canvas(&response, tab);
    let a11y_pressed = !inert && crate::canvas_a11y::take_presses(ui, tab);
    let origin = rect.min;
    tab.canvas_rect = Some(rect);
    if tab.fit_pending && rect.width() > 10.0 {
        fit(tab, rect);
        tab.fit_pending = false;
    }
    if rect.width() > 10.0
        && let Some(id) = tab.fit_node.take()
    {
        fit_node(tab, rect, id);
    }

    // Input: pan and wheel/pinch zoom.
    let panning =
        !inert && (tool == Tool::Hand || space_held || ui.input(|i| i.pointer.middle_down()));
    let mut direct = false;
    if !inert {
        if response.dragged() && (panning || response.dragged_by(egui::PointerButton::Middle)) {
            tab.view.pan += response.drag_delta();
            direct = true;
        }
        if response.hovered() {
            let (scroll, zoom_delta, modifiers, pointer) = ui.input(|i| {
                (
                    i.smooth_scroll_delta,
                    i.zoom_delta(),
                    i.modifiers,
                    i.pointer.hover_pos(),
                )
            });
            let anchor = pointer.unwrap_or(rect.center());
            direct |= zoom_delta != 1.0 || scroll != Vec2::ZERO;
            if zoom_delta != 1.0 {
                tab.view.zoom_at(origin, anchor, zoom_delta);
            } else if scroll != Vec2::ZERO {
                if (modifiers.command || modifiers.ctrl) != scroll_zooms {
                    tab.view.zoom_at(origin, anchor, (scroll.y / 200.0).exp());
                } else {
                    tab.view.pan += scroll;
                }
            }
        }
    }

    // What is on screen this frame: the view, or the ease toward it after a jump. Hit tests,
    // hover, the marquee and the drawing all use it, so they match the pixels; changes (the
    // Zoom tool) go to the target.
    let mut target = tab.view;
    let shown = shown_view(ui, tab, direct);
    tab.view = shown;
    tab.shown = shown;

    let prototype = if !inert
        && !panning
        && tool == Tool::Select
        && tab.edit_drag.is_none()
        && !tab.marquee.is_dragging()
    {
        crate::editor::proto_connection_input(ui, tab, rect)
    } else {
        None
    };
    // Input: gizmos, selection, zoom tool, text selection, marquee and context menus.
    let mut active_tool = tool;
    let (cursor_page, point, deep, gizmo) = if inert
        || prototype.is_some_and(|handle| handle.captures_pointer)
    {
        CanvasClick::clear(ui.ctx());
        crate::editor::end_edit_drag(tab);
        tab.marquee.cancel_drag();
        tab.hover = None;
        (None, None, false, crate::editor::GizmoFrame::default())
    } else {
        let cursor_page = response.hover_pos().map(|p| tab.view.to_page(origin, p));
        let needs_chain = (response.hovered() && !response.dragged())
            || response.clicked()
            || response.double_clicked()
            || response.secondary_clicked();
        let chain = cursor_page
            .filter(|_| needs_chain)
            .map_or_else(Vec::new, |p| {
                hit_chain(tab, Point::new(f64::from(p.x), f64::from(p.y)))
            });
        if response.hovered() && !response.dragged() {
            tab.hover = crate::pick::click(
                &tab.doc,
                &chain,
                tab.selection,
                ui.input(|i| i.modifiers.command),
            );
        } else if !response.hovered() {
            tab.hover = None;
        }
        let point = cursor_page.map(|p| Point::new(f64::from(p.x), f64::from(p.y)));
        let deep = ui.input(|i| i.modifiers.command);
        let swallow = tab.ignore_click;
        if !ui.input(|i| i.pointer.primary_down()) {
            tab.ignore_click = false;
        }
        let gizmo = crate::editor::canvas_gizmos_input(
            ui,
            &response,
            rect,
            tab,
            &mut active_tool,
            panning,
            snapping,
        );
        if active_tool != tool && active_tool == Tool::Select {
            tab.reset_tool_to_select = true;
        }
        CanvasClick::keep_or_clear(
            ui.ctx(),
            &response,
            tab.id,
            !a11y_pressed && !direct && !panning && !gizmo.consumed_click && tool == Tool::Select,
        );
        let mut inner_changed = false;
        let mut double_clicked = false;
        if response.clicked() && !panning && !gizmo.consumed_click && !swallow {
            match tool {
                Tool::Select => {
                    let (paired, click_pos) = CanvasClick::pair(ui.ctx(), &response, tab, deep);
                    double_clicked = paired;
                    if ui.input(|i| i.modifiers.shift)
                        && let Some(id) = tab.hover
                    {
                        tab.toggle_selected(id);
                        double_clicked = false;
                    } else if double_clicked
                        && tab.also.is_empty()
                        && let Some(id) = tab.selection
                        && tab.hover == Some(id)
                        && crate::editor::vector_editable(tab, id)
                    {
                        crate::editor::enter_vector_edit(tab, id);
                    } else {
                        inner_changed =
                            crate::canvas_pick::click(tab, &chain, point, deep, double_clicked);
                    }
                    CanvasClick::record(
                        ui.ctx(),
                        tab,
                        click_pos,
                        double_clicked || deep || ui.input(|i| i.modifiers.shift),
                    );
                }
                Tool::Zoom => {
                    if let Some(p) = response.interact_pointer_pos() {
                        let alt = ui.input(|i| i.modifiers.alt);
                        let factor = if alt { 0.5 } else { 2.0 };
                        // The point clicked (as drawn) stays under the pointer when it settles.
                        let page = shown.to_page(origin, p);
                        target.zoom = (target.zoom * factor)
                            .clamp(crate::tab::MIN_ZOOM, crate::tab::MAX_ZOOM);
                        target.pan = (p - origin) - page.to_vec2() * target.zoom;
                    }
                }
                Tool::Hand
                | Tool::Frame
                | Tool::Section
                | Tool::Rectangle
                | Tool::Ellipse
                | Tool::Line
                | Tool::Star
                | Tool::Polygon
                | Tool::Slice
                | Tool::Text
                | Tool::Pen
                | Tool::Pencil => {}
            }
        }
        // Right-click selects the node under the pointer, then opens its Copy menu. Over empty
        // canvas nothing is selected, so no menu opens. Any tool, as the spec says.
        if response.secondary_clicked() {
            CanvasClick::clear(ui.ctx());
            if !marquee::right_click(&response, tab, origin)
                && !(!tab.also.is_empty()
                    && tab.hover.is_some_and(|id| tab.selected().contains(&id)))
            {
                crate::canvas_pick::click(tab, &chain, point, deep, false);
            }
        }
        crate::canvas_text::input(
            &response,
            tab,
            origin,
            tool == Tool::Select && !panning && !gizmo.blocks_text && tab.vector_edit.is_none(),
            double_clicked,
            !inner_changed,
        );
        marquee::update(
            ui,
            &response,
            tab,
            origin,
            tool == Tool::Select && !panning && tab.text_select.is_none() && !gizmo.blocks_marquee,
        );
        (cursor_page, point, deep, gizmo)
    };
    // Keep the canvas's own context menu drawn while open (`Popup::is_any_open` sets `inert`
    // so clicks outside the menu do not leak onto the canvas).
    if !inert || egui::Popup::is_any_open(ui.ctx()) {
        if tab.marquee.menu {
            marquee::context(&response, tab);
        } else if let Some(id) = tab.selection {
            let mut picked = None;
            copy_menu::on_context(&response, tab, id, &mut picked);
            tab.pending_copy = picked.or(tab.pending_copy.take());
        }
    }

    // Rendering: cached tiles for the view on screen; missing tiles are requested for the
    // target, so an ease does not cancel batches as it crosses tiles (tiles_view.rs).
    let painter = ui.painter_at(rect);
    let bg = page_background(&tab.doc, tab.page);
    painter.rect_filled(rect, radius, to_color32(bg));
    tiles.show(
        &painter,
        (rect, radius),
        tab,
        target,
        workers,
        ui.pixels_per_point(),
    );
    // A playing timeline over its layer, under the overlays.
    if let Some(preview) = tab.motion_preview.as_mut() {
        preview.paint(&painter, tab.page, tab.view, origin, ui.pixels_per_point());
    }

    // Overlays.
    let labels = if frame_labels {
        crate::labels::labels(&painter, &tab.doc, tab.page, tab.view, origin, rect)
    } else {
        Vec::new()
    };
    crate::labels::paint(&painter, &labels);
    find_highlights(&painter, tab, origin, &labels);
    // Outlines fade in when they move to another layer.
    let ctx = ui.ctx().clone();
    let inner_hover = crate::canvas_pick::hover(tab, point, deep);
    if let Some(path) = inner_hover
        .as_ref()
        .filter(|p| Some(*p) != tab.inner.as_ref())
    {
        crate::canvas_pick::outline(
            &painter,
            tab,
            origin,
            path,
            Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.8)),
        );
    } else if inner_hover.is_none()
        && let Some(h) = tab.hover.filter(|h| !tab.selected().contains(h))
    {
        let a = crate::anim::arrive(&ctx, egui::Id::new("hover-outline"), (tab.id, h), 0.12);
        outline(
            &painter,
            tab,
            origin,
            h,
            Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.8 * a)),
        );
    }
    if let Some(sel) = tab.selection {
        let a = crate::anim::arrive(
            &ctx,
            egui::Id::new("selection-outline"),
            (tab.id, sel),
            0.12,
        );
        let stroke = Stroke::new(1.5, theme::ACCENT.gamma_multiply(a));
        if let Some(path) = &tab.inner {
            crate::canvas_pick::outline(&painter, tab, origin, path, stroke);
        } else {
            outline(&painter, tab, origin, sel, stroke);
        }
        // The other selected layers, and the box around them all.
        for &id in &tab.also {
            outline(&painter, tab, origin, id, stroke);
        }
        if !tab.also.is_empty()
            && let Some(b) = tab
                .selected()
                .into_iter()
                .filter_map(|id| figstudio_render::node_bounds(&tab.doc, id))
                .reduce(|a, b| a.union(b))
        {
            let to_screen =
                |x: f64, y: f64| tab.view.to_screen(origin, egui::pos2(x as f32, y as f32));
            painter.rect_stroke(
                egui::Rect::from_two_pos(to_screen(b.x0, b.y0), to_screen(b.x1, b.y1)),
                0.0,
                Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.6 * a)),
                egui::StrokeKind::Outside,
            );
        }
    }
    slice_overlay(&painter, tab, origin);
    crate::canvas_text::overlay(&painter, tab, origin);
    crate::editor::canvas_gizmos_paint(&painter, rect, tab, active_tool, &gizmo);
    marquee::paint(&painter, tab, origin);
    crate::editor::proto_noodles(&painter, tab, origin);
    if let Some(handle) = prototype {
        handle.paint(&painter);
    }
    crate::icons::focus_ring(ui, &response, rect, radius as u8);
    crate::canvas_a11y::layers(ui, &response, tab, origin);
    crate::shader_code::markers(ui, &painter, tab, |id| corners(tab, origin, id));
    tab.view = target;

    let cursor = if let Some(gc) = gizmo.cursor {
        gc
    } else {
        match tool {
            _ if inert => egui::CursorIcon::Default,
            _ if panning => egui::CursorIcon::Grab,
            Tool::Zoom => egui::CursorIcon::ZoomIn,
            Tool::Hand => egui::CursorIcon::Grab,
            Tool::Frame
            | Tool::Section
            | Tool::Rectangle
            | Tool::Ellipse
            | Tool::Line
            | Tool::Star
            | Tool::Polygon
            | Tool::Slice
            | Tool::Text
            | Tool::Pen
            | Tool::Pencil => egui::CursorIcon::Crosshair,
            Tool::Select
                if tab.text_select.is_some()
                    && tab.selection == tab.hover
                    && (tab.inner.is_none() || inner_hover == tab.inner) =>
            {
                egui::CursorIcon::Text
            }
            Tool::Select => egui::CursorIcon::Default,
        }
    };
    if !inert && response.hovered() {
        ui.ctx().set_cursor_icon(if response.dragged() && panning {
            egui::CursorIcon::Grabbing
        } else {
            cursor
        });
    }
    cursor_page
}

/// The screen corners of a node's frame on the tab's page, following its rotation.
fn corners(tab: &Tab, origin: Pos2, id: Guid) -> Option<[Pos2; 4]> {
    let node = tab.doc.node(id)?;
    if tab.doc.page_of(id) != Some(tab.page) {
        return None;
    }
    let tf = absolute_transform(&tab.doc, id);
    let (w, h) = geom::size(&node.data);
    Some([(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].map(|(x, y)| {
        let p = tf * Point::new(x, y);
        tab.view
            .to_screen(origin, Pos2::new(p.x as f32, p.y as f32))
    }))
}

/// The find bar's matches: a soft highlight on each, a stronger one on the current match.
fn find_highlights(
    painter: &egui::Painter,
    tab: &Tab,
    origin: Pos2,
    labels: &[crate::labels::Label],
) {
    let quad = |r: Rect| {
        [
            r.left_top(),
            r.right_top(),
            r.right_bottom(),
            r.left_bottom(),
        ]
    };
    if tab.find_hits.is_empty() {
        return;
    }
    // New matches fade in; all of them fade out with the closing bar; the current one pops
    // (a little larger, settling), as Safari bounces the match it found.
    let ctx = painter.ctx();
    let alpha = tab.find_fade.clamp(0.0, 1.0)
        * crate::anim::arrive(ctx, egui::Id::new("find-hits-in"), tab.find_search, 0.18);
    let pop = crate::anim::pop_on(
        ctx,
        egui::Id::new("find-current-pop"),
        (tab.id, tab.find_search, tab.find_current),
    );
    for (i, hit) in tab.find_hits.iter().enumerate() {
        let c = match hit {
            crate::find::Hit::Node(id) => corners(tab, origin, *id),
            // A name: on its label when one is drawn, else round the frame.
            crate::find::Hit::Name(id) => match labels.iter().find(|l| l.id == *id) {
                Some(label) => Some(quad(crate::labels::rect(painter, label).expand(2.0))),
                None => corners(tab, origin, *id),
            },
            crate::find::Hit::Inside(page) => {
                let r = Rect::from_min_max(
                    tab.view.to_screen(origin, page.min),
                    tab.view.to_screen(origin, page.max),
                );
                Some([
                    r.left_top(),
                    r.right_top(),
                    r.right_bottom(),
                    r.left_bottom(),
                ])
            }
        };
        let Some(c) = c else {
            continue;
        };
        let current = tab.find_current == Some(i);
        let (fill, stroke) = if current {
            (
                crate::find::CURRENT.gamma_multiply(0.35 * alpha),
                Stroke::new(2.0, crate::find::CURRENT.gamma_multiply(alpha)),
            )
        } else {
            (
                crate::find::HIT.gamma_multiply(0.3 * alpha),
                Stroke::new(1.0, crate::find::HIT.gamma_multiply(alpha)),
            )
        };
        let c = if current {
            // Grown about its centre while it pops.
            let mid = c.iter().fold(egui::Vec2::ZERO, |a, p| a + p.to_vec2()) / 4.0;
            let grow = 1.0 + (1.0 - pop) * 0.35;
            c.map(|p| (mid + (p.to_vec2() - mid) * grow).to_pos2())
        } else {
            c
        };
        painter.add(egui::Shape::convex_polygon(c.to_vec(), fill, stroke));
    }
}

/// Editor only: a light dashed box for each slice on the page. A slice draws no paint, so the
/// render shows nothing where it is.
fn slice_overlay(painter: &egui::Painter, tab: &Tab, origin: Pos2) {
    let stroke = Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.6));
    for node in tab.doc.nodes.iter().filter(|n| n.kind == "SLICE") {
        let Some([a, b, c, d]) = corners(tab, origin, node.id) else {
            continue;
        };
        painter.extend(egui::Shape::dashed_line(&[a, b, c, d, a], stroke, 4.0, 3.0));
    }
}

/// Outline of a node's frame, following its rotation.
fn outline(painter: &egui::Painter, tab: &Tab, origin: Pos2, id: Guid, stroke: Stroke) {
    let Some(corners) = corners(tab, origin, id) else {
        return;
    };
    crate::canvas_pick::outline_corners(painter, corners, stroke);
}

/// How long a jump of the view (fit, zoom buttons and keys, the Zoom tool) eases; pans and
/// zooms the pointer drives follow it exactly.
const VIEW_EASE: f64 = 0.28;

/// Prior unpaired primary pointer click on the canvas, used to pair double-clicks without egui's
/// triple-click window dropping repeated nested-layer descents.
#[derive(Clone, Debug)]
struct CanvasClick {
    tab_id: u64,
    doc_rev: u64,
    time: f64,
    pos: Pos2,
    page: Guid,
    selection: Option<Guid>,
    inner: Option<figstudio_fig::resolve::InstancePath>,
}

impl CanvasClick {
    const ID: &'static str = "canvas-last-click";

    fn clear(ctx: &egui::Context) {
        ctx.data_mut(|d| d.insert_temp::<Option<Self>>(egui::Id::new(Self::ID), None));
    }

    fn keep_or_clear(ctx: &egui::Context, response: &egui::Response, tab_id: u64, keep: bool) {
        let pointer_click = response.clicked_by(egui::PointerButton::Primary);
        let foreign_pointer = ctx.input(|i| {
            let foreign_press = i.pointer.any_pressed()
                && !(i.pointer.button_pressed(egui::PointerButton::Primary)
                    && (response.is_pointer_button_down_on() || pointer_click));
            let non_click_release = i.pointer.any_released() && !pointer_click;
            foreign_press || non_click_release
        });
        let other_tab = ctx
            .data(|d| d.get_temp::<Option<Self>>(egui::Id::new(Self::ID)))
            .flatten()
            .is_some_and(|last| last.tab_id != tab_id);
        if !keep || foreign_pointer || other_tab || response.dragged() || response.drag_stopped() {
            Self::clear(ctx);
        }
    }

    fn pair(
        ctx: &egui::Context,
        response: &egui::Response,
        tab: &Tab,
        deep: bool,
    ) -> (bool, Option<Pos2>) {
        if !response.clicked_by(egui::PointerButton::Primary) {
            Self::clear(ctx);
            return (false, None);
        }
        let Some(pos) = response.interact_pointer_pos() else {
            Self::clear(ctx);
            return (false, None);
        };
        let now = ctx.input(|i| i.time);
        let (delay, max_dist) = ctx.options(|o| {
            (
                o.input_options.max_double_click_delay,
                o.input_options.max_click_dist,
            )
        });
        let paired = !deep
            && ctx
                .data(|d| d.get_temp::<Option<Self>>(egui::Id::new(Self::ID)))
                .flatten()
                .is_some_and(|last| {
                    last.tab_id == tab.id
                        && last.doc_rev == tab.doc.revision
                        && last.page == tab.page
                        && last.selection == tab.selection
                        && last.inner == tab.inner
                        && now >= last.time
                        && (now - last.time) < delay
                        && last.pos.distance(pos) <= max_dist
                });
        (paired, Some(pos))
    }

    fn record(ctx: &egui::Context, tab: &Tab, pos: Option<Pos2>, paired_or_deep: bool) {
        let next = if paired_or_deep {
            None
        } else {
            pos.map(|pos| Self {
                tab_id: tab.id,
                doc_rev: tab.doc.revision,
                time: ctx.input(|i| i.time),
                pos,
                page: tab.page,
                selection: tab.selection,
                inner: tab.inner.clone(),
            })
        };
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(Self::ID), next));
    }
}

/// A view on its way from `from` to `to`, started at `start` (egui time) on `page`.
#[derive(Clone, Copy, Debug)]
struct ViewMove {
    from: View,
    to: View,
    start: f64,
    page: Guid,
}

/// The view between `from` and `to` at `t` (0..1). The zoom changes geometrically around the
/// page point both views show at the same place (the Zoom tool's click stays put); views at
/// the same zoom pan in a straight line.
pub(crate) fn view_between(from: View, to: View, t: f32) -> View {
    if t >= 1.0 {
        return to;
    }
    let zoom = (from.zoom.ln() + (to.zoom.ln() - from.zoom.ln()) * t).exp();
    if (to.zoom / from.zoom - 1.0).abs() < 1e-3 {
        return View {
            zoom,
            pan: from.pan + (to.pan - from.pan) * t,
        };
    }
    // pan_a + q·za = pan_b + q·zb: the page point that does not move.
    let fixed = (from.pan - to.pan) / (to.zoom - from.zoom);
    let screen = from.pan + fixed * from.zoom;
    View {
        zoom,
        pan: screen - fixed * zoom,
    }
}

/// The view to draw this frame: the tab's, or one on the way to it after a jump. `direct`
/// means the pointer moved the view this frame, which is never eased.
fn shown_view(ui: &egui::Ui, tab: &Tab, direct: bool) -> View {
    let ctx = ui.ctx();
    let id = egui::Id::new(("canvas-view", tab.id));
    let now = ctx.input(|i| i.time);
    let target = tab.view;
    let settled = ViewMove {
        from: target,
        to: target,
        start: now - VIEW_EASE,
        page: tab.page,
    };
    let at = |m: &ViewMove| {
        let t = ((now - m.start) / VIEW_EASE).clamp(0.0, 1.0) as f32;
        view_between(m.from, m.to, egui::emath::easing::cubic_out(t))
    };
    let mut state = ctx.data(|d| d.get_temp::<ViewMove>(id)).unwrap_or(settled);
    if direct || crate::anim::reduced(ctx) || state.page != tab.page {
        state = settled;
    } else if state.to != target {
        state = ViewMove {
            from: at(&state),
            to: target,
            start: now,
            page: tab.page,
        };
    }
    ctx.data_mut(|d| d.insert_temp(id, state));
    let shown = at(&state);
    if shown != target {
        ctx.request_repaint();
    }
    shown
}

pub fn to_color32(c: AlphaColor<figstudio_render::color::Srgb>) -> Color32 {
    let [r, g, b, a] = c.components;
    Color32::from_rgba_unmultiplied(
        (r * 255.0) as u8,
        (g * 255.0) as u8,
        (b * 255.0) as u8,
        (a * 255.0) as u8,
    )
}

#[cfg(test)]
#[path = "canvas_find_tests.rs"]
mod find_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zoom_jump_keeps_its_anchor_still_and_ends_on_the_target() {
        let from = View {
            zoom: 1.0,
            pan: Vec2::new(10.0, 20.0),
        };
        let mut to = from;
        let anchor = Pos2::new(300.0, 200.0);
        to.zoom_at(Pos2::ZERO, anchor, 4.0);
        let page = from.to_page(Pos2::ZERO, anchor);
        for t in [0.0, 0.25, 0.5, 0.9] {
            let v = view_between(from, to, t);
            let at = v.to_screen(Pos2::ZERO, page);
            assert!((at - anchor).length() < 0.01, "t {t}: {at:?}");
            assert!(
                v.zoom >= from.zoom && v.zoom <= to.zoom,
                "t {t}: {}",
                v.zoom
            );
        }
        assert_eq!(view_between(from, to, 1.0), to);
        assert!(
            (view_between(from, to, 0.5).zoom - 2.0).abs() < 1e-4,
            "geometric"
        );
        let mut moved = from;
        moved.pan += Vec2::new(100.0, 0.0);
        assert_eq!(view_between(from, moved, 0.5).pan, Vec2::new(60.0, 20.0));
    }
}
