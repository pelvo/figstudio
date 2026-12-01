//! Headless egui regression tests for interactive canvas gizmos, overlay input isolation,
//! rotated resize handles, marquee coexistence, and UI edit error feedback.

use egui::{Event, PointerButton, Pos2, pos2, vec2};
use egui_kittest::kittest::Queryable;
use figstudio_fig::Guid;
use figstudio_fig::edit::EditOp;
use figstudio_render::kurbo::{Point, Vec2};
use figstudio_render::{absolute_transform, geom};

use super::*;
use crate::canvas::Tool;
use crate::menu::Action;

/// A standalone rounded rectangle ("social-twitter 1") on the fixture's page.
const NODE: Guid = Guid(1, 34);

fn node_local_screen(h: &Harness<'_, App>, id: Guid, local: Point) -> Pos2 {
    let tab = &h.state().tabs[0];
    let p = absolute_transform(&tab.doc, id) * local;
    tab.view.to_screen(
        tab.canvas_rect.expect("canvas laid out").min,
        pos2(p.x as f32, p.y as f32),
    )
}

fn node_page_point(h: &Harness<'_, App>, id: Guid, local: Point) -> Point {
    let tab = &h.state().tabs[0];
    absolute_transform(&tab.doc, id) * local
}

fn pointer_move(h: &mut Harness<'_, App>, pos: Pos2) {
    h.event(Event::PointerMoved(pos));
    h.step();
}

fn pointer_down(h: &mut Harness<'_, App>, pos: Pos2) {
    pointer_move(h, pos);
    press(h, pos, PointerButton::Primary, true);
    h.step();
}

fn pointer_up(h: &mut Harness<'_, App>, pos: Pos2) {
    press(h, pos, PointerButton::Primary, false);
    h.run_steps(2);
}

fn drag_frames(h: &mut Harness<'_, App>, from: Pos2, to: Pos2) {
    pointer_down(h, from);
    for i in 1..=3 {
        pointer_move(h, from + (to - from) * (i as f32 / 3.0));
    }
    press(h, to, PointerButton::Primary, false);
    h.step();
}

fn make_shape(
    h: &mut Harness<'_, App>,
    kind: &str,
    parent: Guid,
    x: f64,
    y: f64,
    w: f64,
    h_dim: f64,
) -> Guid {
    crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[EditOp::CreateShape {
            id: None,
            kind: kind.into(),
            parent,
            name: None,
            x,
            y,
            width: w,
            height: h_dim,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        }],
        Some("Create shape"),
        None,
    )
    .unwrap()[0]
}

#[test]
fn rotated_layer_resize_drags_oriented_edge_handle_and_keeps_opposite_edge() {
    for (degrees, w, h_dim, handle_local, keep_local, drag_local_delta) in [
        // 90° clockwise: local N edge (w/2, 0) lies on the right edge on screen; dragging
        // outward in page space expands height while keeping local S edge fixed.
        (
            90.0_f64,
            80.0_f64,
            40.0_f64,
            Point::new(40.0, 0.0),
            Point::new(40.0, 40.0),
            (0.0_f64, -20.0_f64),
        ),
        // 45° clockwise: local E edge (w, h/2) sits inside the AABB away from AABB handles;
        // dragging along local +X expands width while keeping local W edge fixed.
        (
            45.0_f64,
            100.0_f64,
            40.0_f64,
            Point::new(100.0, 20.0),
            Point::new(0.0, 20.0),
            (24.0_f64, 0.0_f64),
        ),
    ] {
        let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
        let page = h.state().tabs[0].page;
        let rect_id = make_shape(&mut h, "RECTANGLE", page, 200.0, 200.0, w, h_dim);
        crate::editor::apply_tab_ops(
            &mut h.state_mut().tabs[0],
            &[EditOp::Rotate {
                target: rect_id,
                degrees,
                pivot: Default::default(),
            }],
            Some("Rotate"),
            None,
        )
        .unwrap();
        h.state_mut().tabs[0].select(Some(rect_id));
        h.state_mut().tabs[0].fit_node = Some(rect_id);
        h.run_steps(4);

        let kept_before = node_page_point(&h, rect_id, keep_local);
        let handle_before = node_local_screen(&h, rect_id, handle_local);
        let target_local = Point::new(
            handle_local.x + drag_local_delta.0,
            handle_local.y + drag_local_delta.1,
        );
        let handle_after = node_local_screen(&h, rect_id, target_local);

        drag_frames(&mut h, handle_before, handle_after);

        let (nw, nh) = geom::size(&h.state().tabs[0].doc.node(rect_id).unwrap().data);
        let want_w = w + drag_local_delta.0.abs();
        let want_h = h_dim + drag_local_delta.1.abs();
        assert!(
            (nw - want_w).abs() <= 2.0 && (nh - want_h).abs() <= 2.0,
            "rot={degrees}°: expected ~{want_w}x{want_h}, got {nw}x{nh}"
        );
        let kept_local_after = Point::new(
            if keep_local.x > 0.0 && drag_local_delta.0 != 0.0 {
                nw
            } else if keep_local.x > 0.0 {
                nw / 2.0
            } else {
                0.0
            },
            if keep_local.y > 0.0 && drag_local_delta.1 != 0.0 {
                nh
            } else if keep_local.y > 0.0 {
                nh / 2.0
            } else {
                0.0
            },
        );
        let kept_after = node_page_point(&h, rect_id, kept_local_after);
        assert!(
            (kept_after - kept_before).hypot() <= 2.0,
            "rot={degrees}°: opposite edge moved from {kept_before:?} to {kept_after:?}"
        );
    }
}

#[test]
fn clicking_and_dragging_inside_settings_and_command_bar_does_not_edit_canvas() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    let ctx = h.ctx.clone();
    let canvas_rect = h.state().tabs[0].canvas_rect.unwrap();
    h.state_mut()
        .apply(Action::SelectTool(Tool::Rectangle), &ctx);
    h.state_mut().apply(Action::Settings, &ctx);
    h.run_steps(3);
    let nodes_before = h.state().tabs[0].doc.nodes.len();

    // Drag across the middle of Settings where it overlaps the canvas behind it.
    let inside_settings = canvas_rect.center();
    drag_frames(&mut h, inside_settings, inside_settings + vec2(40.0, 30.0));
    assert_eq!(h.state().tabs[0].doc.nodes.len(), nodes_before);
    assert!(!h.state().tabs[0].dirty_unsaved);
    assert!(h.state().tabs[0].edit_drag.is_none());

    // Close Settings, open Command Bar, and drag across it over the canvas.
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    h.state_mut().apply(Action::CommandBar, &ctx);
    h.run_steps(3);
    let inside_command = h
        .get_by_label("Search or paste a Figma link")
        .rect()
        .center();
    assert!(canvas_rect.contains(inside_command));
    drag_frames(&mut h, inside_command, inside_command + vec2(40.0, 20.0));
    assert_eq!(h.state().tabs[0].doc.nodes.len(), nodes_before);
    assert!(!h.state().tabs[0].dirty_unsaved);
    assert!(h.state().tabs[0].edit_drag.is_none());
}

#[test]
fn dragging_selected_layer_moves_it_without_leaving_a_stuck_marquee() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    h.state_mut().tabs[0].select(Some(NODE));
    h.run_steps(3);

    let before_pos = node_page_point(&h, NODE, Point::ZERO);
    let start = centre_of(&h, NODE);
    let mid = start + vec2(20.0, 10.0);
    let end = start + vec2(40.0, 20.0);

    pointer_down(&mut h, start);
    pointer_move(&mut h, mid);
    assert!(
        h.state().tabs[0].marquee.rect().is_none(),
        "dragging a selected layer must not populate tab.marquee.rect mid-drag"
    );
    pointer_move(&mut h, end);
    pointer_up(&mut h, end);

    let after_pos = node_page_point(&h, NODE, Point::ZERO);
    assert!(
        (after_pos - before_pos).hypot() > 5.0,
        "selected layer should have moved: {before_pos:?} -> {after_pos:?}"
    );
    assert!(
        h.state().tabs[0].marquee.rect().is_none(),
        "no stale marquee rectangle may remain after releasing a layer drag"
    );
}

#[test]
fn clicking_outer_half_of_resize_handle_keeps_layer_selected() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    h.state_mut().tabs[0].select(Some(NODE));
    h.run_steps(3);

    let (w, h_dim) = geom::size(&h.state().tabs[0].doc.node(NODE).unwrap().data);
    let se = node_local_screen(&h, NODE, Point::new(w, h_dim));
    // Inside the 10x10 handle hit rect centered on SE, strictly outside the node onto empty canvas.
    let outer_handle = se + vec2(3.0, 3.0);

    pointer_down(&mut h, outer_handle);
    pointer_up(&mut h, outer_handle);

    assert_eq!(
        h.state().tabs[0].selection,
        Some(NODE),
        "clicking a resize handle extending over empty canvas must not deselect the layer"
    );
}

#[test]
fn invalid_inspector_fill_hex_surfaces_an_error_toast() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[EditOp::SetSolidFill {
            target: NODE,
            hex: Some("#336699".into()),
        }],
        None,
        None,
    )
    .unwrap();
    h.state_mut().tabs[0].select(Some(NODE));
    h.run_steps(3);
    crate::ui_tests::reveal(&mut h, "Fill colour hex");
    assert!(h.state().toasts.is_empty());

    h.get_by_label("Fill colour hex").click();
    h.step();
    h.key_press(egui::Key::End);
    for _ in 0..8 {
        h.key_press(egui::Key::Backspace);
    }
    h.get_by_label("Fill colour hex").type_text("#ZZZZZZ");
    h.run_steps(3);

    assert!(
        h.state().toasts.iter().any(|t| t.error),
        "invalid fill hex in inspector must surface an error toast instead of dropping Err"
    );
}

#[test]
fn canvas_pills_do_not_leak_clicks_or_drags_to_canvas() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    let ctx = h.ctx.clone();
    let pan_before = h.state().tabs[0].view.pan;
    let nodes_before = h.state().tabs[0].doc.nodes.len();

    // 1. With Rectangle creation tool, clicking Select on tool_pill switches tool without creating.
    h.state_mut()
        .apply(Action::SelectTool(Tool::Rectangle), &ctx);
    h.run_steps(3);
    assert!(!h.state().tabs[0].dirty_unsaved);
    let select_btn = h.get_by_label("Select tool").rect().center();
    pointer_down(&mut h, select_btn);
    assert!(
        h.state().tabs[0].edit_drag.is_none(),
        "pressing Select on the tool pill must not start CanvasDrag::Create"
    );
    pointer_up(&mut h, select_btn);
    assert_eq!(h.state().tool, Tool::Select);
    assert_eq!(h.state().tabs[0].doc.nodes.len(), nodes_before);
    assert!(!h.state().tabs[0].dirty_unsaved);

    // 2. With Select tool, pressing on tool_pill and dragging > 6 pt must not start a marquee.
    drag_frames(&mut h, select_btn, select_btn + vec2(24.0, -24.0));
    assert!(
        h.state().tabs[0].marquee.rect().is_none(),
        "dragging off tool_pill must not leak a marquee drag onto the canvas"
    );
    assert_eq!(h.state().tabs[0].view.pan, pan_before);

    // 3. With Rectangle creation tool, clicking/dragging on status_pill must not create a shape.
    let status_pt = h.get_by_label_contains("layers drawn").rect().center();
    h.state_mut()
        .apply(Action::SelectTool(Tool::Rectangle), &ctx);
    h.run_steps(2);
    drag_frames(&mut h, status_pt, status_pt + vec2(30.0, -20.0));
    assert_eq!(
        h.state().tabs[0].doc.nodes.len(),
        nodes_before,
        "clicking or dragging status_pill with Rectangle tool must not create a shape"
    );
    assert!(h.state().tabs[0].edit_drag.is_none());
    assert!(!h.state().tabs[0].dirty_unsaved);

    // 4. With Select tool, dragging from status_pill must not start a marquee.
    h.state_mut().apply(Action::SelectTool(Tool::Select), &ctx);
    h.run_steps(2);
    drag_frames(&mut h, status_pt, status_pt + vec2(30.0, -20.0));
    assert!(
        h.state().tabs[0].marquee.rect().is_none(),
        "dragging from status_pill must not start a marquee on the canvas"
    );
}

#[test]
fn open_link_window_preserves_nonmodal_canvas_drag_and_modal_activation_blocks_same_frame_click() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    let ctx = h.ctx.clone();
    h.state_mut().tabs[0].select(Some(NODE));
    h.run_steps(3);

    // Open the non-modal "Open Figma link" window and place a layer drag outside it.
    h.state_mut().apply(Action::OpenLink, &ctx);
    h.run_steps(3);
    assert!(h.state().link.window);
    let link_rect = h
        .ctx
        .memory(|m| m.area_rect(egui::Id::new("open-figma-link")))
        .expect("Open Figma link window laid out");
    let mut start = centre_of(&h, NODE);
    if link_rect.contains(start) {
        h.state_mut().tabs[0].view.pan += vec2(0.0, 220.0);
        h.run_steps(2);
        start = centre_of(&h, NODE);
    }
    assert!(
        !link_rect.contains(start),
        "test setup requires NODE ({start:?}) outside Open Figma link ({link_rect:?})"
    );
    let before = node_page_point(&h, NODE, Point::ZERO);
    drag_frames(&mut h, start, start + vec2(30.0, 15.0));
    let after = node_page_point(&h, NODE, Point::ZERO);
    assert!(
        (after - before).hypot() > 5.0,
        "non-modal Open Figma link window must not disable dragging a selected layer on canvas"
    );
    assert!(
        h.state().tabs[0].marquee.rect().is_none(),
        "dragging a selected layer with Open Figma link open must move it, not draw a marquee"
    );

    // Close Open Figma link; now open CommandBar and send a canvas click in the SAME frame
    // before the command-backdrop layer has entered prev_pass.widgets.
    h.state_mut().link.window = false;
    h.run_steps(2);
    let selected_before = h.state().tabs[0].selection;
    let empty_pt = h.state().tabs[0].canvas_rect.unwrap().left_top() + vec2(20.0, 20.0);
    h.state_mut().apply(Action::CommandBar, &ctx);
    h.input_mut().events.push(Event::PointerMoved(empty_pt));
    h.input_mut().events.push(Event::PointerButton {
        pos: empty_pt,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.input_mut().events.push(Event::PointerButton {
        pos: empty_pt,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    assert_eq!(
        h.state().tabs[0].selection,
        selected_before,
        "a canvas click in the same frame CommandBar opens must not clear selection"
    );
}

#[test]
fn escape_cancels_active_create_move_and_resize_drags_without_clearing_selection() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    let ctx = h.ctx.clone();
    let canvas_rect = h.state().tabs[0].canvas_rect.unwrap();
    let nodes_before = h.state().tabs[0].doc.nodes.len();

    // 1. Escape mid-Create cancels creation without adding a node.
    h.state_mut()
        .apply(Action::SelectTool(Tool::Rectangle), &ctx);
    h.run_steps(2);
    let c0 = canvas_rect.left_top() + vec2(60.0, 60.0);
    let c1 = c0 + vec2(80.0, 50.0);
    pointer_down(&mut h, c0);
    pointer_move(&mut h, c1);
    assert!(h.state().tabs[0].edit_drag.is_some());
    h.key_press(egui::Key::Escape);
    h.step();
    pointer_up(&mut h, c1 + vec2(20.0, 20.0));
    assert_eq!(
        h.state().tabs[0].doc.nodes.len(),
        nodes_before,
        "Escape during Create must cancel without creating a shape"
    );
    assert!(h.state().tabs[0].edit_drag.is_none());
    assert!(!h.state().tabs[0].dirty_unsaved);

    // 2. Escape mid-Move reverts coordinates, preserves selection, and keeps undo clean.
    h.state_mut().apply(Action::SelectTool(Tool::Select), &ctx);
    h.state_mut().tabs[0].select(Some(NODE));
    h.run_steps(3);
    let orig_pos = node_page_point(&h, NODE, Point::ZERO);
    let start = centre_of(&h, NODE);
    pointer_down(&mut h, start);
    pointer_move(&mut h, start + vec2(30.0, 15.0));
    assert!((node_page_point(&h, NODE, Point::ZERO) - orig_pos).hypot() > 5.0);
    h.key_press(egui::Key::Escape);
    h.step();
    // Moving further while button stays held must not keep mutating the layer.
    pointer_move(&mut h, start + vec2(70.0, 40.0));
    pointer_up(&mut h, start + vec2(70.0, 40.0));
    assert!(
        (node_page_point(&h, NODE, Point::ZERO) - orig_pos).hypot() < 1e-3,
        "Escape mid-Move must revert the layer to its pre-drag coordinates"
    );
    assert_eq!(
        h.state().tabs[0].selection,
        Some(NODE),
        "Escape mid-Move must keep the layer selected"
    );
    assert_eq!(h.state().tabs[0].history.undo_len(), 0);
    assert!(!h.state().tabs[0].dirty_unsaved);
    assert!(h.state().tabs[0].edit_drag.is_none());

    // 3. Escape mid-Resize reverts size, preserves selection, and keeps undo clean.
    let (orig_w, orig_h) = geom::size(&h.state().tabs[0].doc.node(NODE).unwrap().data);
    let se = node_local_screen(&h, NODE, Point::new(orig_w, orig_h));
    pointer_down(&mut h, se);
    pointer_move(&mut h, se + vec2(30.0, 20.0));
    let (mid_w, _) = geom::size(&h.state().tabs[0].doc.node(NODE).unwrap().data);
    assert!((mid_w - orig_w).abs() > 5.0);
    h.key_press(egui::Key::Escape);
    h.step();
    pointer_move(&mut h, se + vec2(60.0, 40.0));
    pointer_up(&mut h, se + vec2(60.0, 40.0));
    let (after_w, after_h) = geom::size(&h.state().tabs[0].doc.node(NODE).unwrap().data);
    assert!(
        (after_w - orig_w).abs() < 1e-3 && (after_h - orig_h).abs() < 1e-3,
        "Escape mid-Resize must revert size ({orig_w}x{orig_h}), got {after_w}x{after_h}"
    );
    assert_eq!(h.state().tabs[0].selection, Some(NODE));
    assert_eq!(h.state().tabs[0].history.undo_len(), 0);
    assert!(!h.state().tabs[0].dirty_unsaved);
}

#[test]
fn two_frame_move_and_resize_drags_apply_final_release_position() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    h.state_mut().tabs[0].select(Some(NODE));
    h.run_steps(3);

    // 1. Two-frame Move: Frame 1 press at start, Frame 2 move + release at end.
    let before = node_page_point(&h, NODE, Point::ZERO);
    let start = centre_of(&h, NODE);
    let end = start + vec2(40.0, 20.0);
    let delta_page = {
        let tab = &h.state().tabs[0];
        let origin = tab.canvas_rect.unwrap().min;
        tab.view.to_page(origin, end) - tab.view.to_page(origin, start)
    };
    pointer_down(&mut h, start);
    h.input_mut().events.push(Event::PointerMoved(end));
    h.input_mut().events.push(Event::PointerButton {
        pos: end,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    let after = node_page_point(&h, NODE, Point::ZERO);
    assert!(
        ((after.x - before.x) - f64::from(delta_page.x)).abs() <= 1.5
            && ((after.y - before.y) - f64::from(delta_page.y)).abs() <= 1.5,
        "two-frame move must apply final release position: before={before:?} after={after:?} delta={delta_page:?}"
    );
    assert_eq!(h.state().tabs[0].history.undo_len(), 1);
    assert!(h.state().tabs[0].edit_drag.is_none());

    // 2. Two-frame Resize: Frame 1 press on SE handle, Frame 2 move + release.
    let (orig_w, orig_h) = geom::size(&h.state().tabs[0].doc.node(NODE).unwrap().data);
    let se = node_local_screen(&h, NODE, Point::new(orig_w, orig_h));
    let se_end = se + vec2(30.0, 20.0);
    let resize_page = {
        let tab = &h.state().tabs[0];
        let origin = tab.canvas_rect.unwrap().min;
        tab.view.to_page(origin, se_end) - tab.view.to_page(origin, se)
    };
    pointer_down(&mut h, se);
    h.input_mut().events.push(Event::PointerMoved(se_end));
    h.input_mut().events.push(Event::PointerButton {
        pos: se_end,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    let (after_w, after_h) = geom::size(&h.state().tabs[0].doc.node(NODE).unwrap().data);
    assert!(
        ((after_w - orig_w) - f64::from(resize_page.x)).abs() <= 1.5
            && ((after_h - orig_h) - f64::from(resize_page.y)).abs() <= 1.5,
        "two-frame resize must apply final release size: {orig_w}x{orig_h} -> {after_w}x{after_h}, delta={resize_page:?}"
    );
    assert_eq!(h.state().tabs[0].history.undo_len(), 2);
    assert!(h.state().tabs[0].edit_drag.is_none());
}

#[test]
fn interrupting_move_drag_with_space_or_tool_switch_seals_history_and_stops_drag() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    let ctx = h.ctx.clone();
    h.state_mut().tabs[0].select(Some(NODE));
    h.run_steps(3);

    // Drag NODE, then hold Space mid-drag to interrupt with panning.
    let start = centre_of(&h, NODE);
    pointer_down(&mut h, start);
    pointer_move(&mut h, start + vec2(20.0, 0.0));
    assert_eq!(h.state().tabs[0].history.undo_len(), 1);
    h.input_mut().events.push(Event::Key {
        key: egui::Key::Space,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    assert!(
        h.state().tabs[0].edit_drag.is_none(),
        "Space/panning mid-drag must clear active edit_drag"
    );
    h.input_mut().events.push(Event::Key {
        key: egui::Key::Space,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    pointer_up(&mut h, start + vec2(20.0, 0.0));

    // A second drag must create a second distinct undo entry.
    let start2 = centre_of(&h, NODE);
    drag_frames(&mut h, start2, start2 + vec2(20.0, 0.0));
    assert_eq!(
        h.state().tabs[0].history.undo_len(),
        2,
        "a move after a Space-interrupted drag must start a fresh undo step"
    );

    // Now interrupt a Move drag with a tool switch to Hand, then back to Select.
    let start3 = centre_of(&h, NODE);
    pointer_down(&mut h, start3);
    pointer_move(&mut h, start3 + vec2(20.0, 0.0));
    assert_eq!(h.state().tabs[0].history.undo_len(), 3);
    h.state_mut().apply(Action::SelectTool(Tool::Hand), &ctx);
    h.step();
    assert!(
        h.state().tabs[0].edit_drag.is_none(),
        "switching to Hand mid-drag must clear active edit_drag"
    );
    h.state_mut().apply(Action::SelectTool(Tool::Select), &ctx);
    pointer_up(&mut h, start3 + vec2(20.0, 0.0));

    let start4 = centre_of(&h, NODE);
    drag_frames(&mut h, start4, start4 + vec2(20.0, 0.0));
    assert_eq!(
        h.state().tabs[0].history.undo_len(),
        4,
        "a move after a tool-switch interrupt must start a fresh undo step"
    );
}

#[test]
fn escape_after_interleaved_mcp_mutation_does_not_undo_mcp_edit() {
    const OTHER: Guid = Guid(1, 25);

    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    let tab_id = h.state().tabs[0].id;
    let orig_other_name = h.state().tabs[0].doc.node(OTHER).unwrap().name.clone();
    h.state_mut().tabs[0].select(Some(NODE));
    h.run_steps(3);

    // 1. Wasm relay ApplyEdits arrives mid-Move; Escape must not undo it and drag must end.
    let orig_pos = node_page_point(&h, NODE, Point::ZERO);
    let start = centre_of(&h, NODE);
    pointer_down(&mut h, start);
    pointer_move(&mut h, start + vec2(30.0, 15.0));
    let pos_after_drag_step = node_page_point(&h, NODE, Point::ZERO);
    assert!((pos_after_drag_step - orig_pos).hypot() > 5.0);
    assert!(h.state().tabs[0].edit_drag.is_some());

    crate::editor::handle_wasm_mutation(
        &mut h.state_mut().tabs,
        tab_id,
        "apply_edits",
        &serde_json::json!({
            "ops": [{"op": "rename", "target": "1:25", "name": "mcp-renamed-wasm"}]
        }),
    )
    .expect("wasm apply_edits succeeds");
    assert_eq!(
        h.state().tabs[0].doc.node(OTHER).unwrap().name,
        "mcp-renamed-wasm"
    );
    assert!(
        h.state().tabs[0].edit_drag.is_none(),
        "committed MCP mutation must end active Move drag"
    );

    h.key_press(egui::Key::Escape);
    h.step();
    assert_eq!(
        h.state().tabs[0].doc.node(OTHER).unwrap().name,
        "mcp-renamed-wasm",
        "Escape must not undo an acknowledged MCP mutation"
    );
    pointer_move(&mut h, start + vec2(80.0, 40.0));
    pointer_up(&mut h, start + vec2(80.0, 40.0));
    assert!(
        (node_page_point(&h, NODE, Point::ZERO) - pos_after_drag_step).hypot() < 1e-3,
        "drag must not continue mutating NODE after external MCP commit ended it"
    );
    assert_ne!(orig_other_name, "mcp-renamed-wasm");

    // 2. Desktop LiveMutation::ApplyEdits arrives mid-Resize; Escape must not undo it.
    #[cfg(feature = "mcp")]
    {
        use figstudio_mcp::live::LiveMutation;

        h.state_mut().tabs[0].select(Some(NODE));
        h.run_steps(2);
        let (orig_w, orig_h) = geom::size(&h.state().tabs[0].doc.node(NODE).unwrap().data);
        let se = node_local_screen(&h, NODE, Point::new(orig_w, orig_h));
        pointer_down(&mut h, se);
        pointer_move(&mut h, se + vec2(24.0, 16.0));
        let size_after_step = geom::size(&h.state().tabs[0].doc.node(NODE).unwrap().data);
        assert!((size_after_step.0 - orig_w).abs() > 5.0);
        assert!(h.state().tabs[0].edit_drag.is_some());

        crate::editor::handle_live_mutation(
            &mut h.state_mut().tabs,
            tab_id,
            LiveMutation::ApplyEdits {
                ops: vec![EditOp::Rename {
                    target: OTHER,
                    name: "mcp-renamed-live".into(),
                }],
                label: None,
                dry_run: false,
            },
        )
        .expect("live apply_edits succeeds");
        assert!(
            h.state().tabs[0].edit_drag.is_none(),
            "committed LiveMutation must end active Resize drag"
        );

        h.key_press(egui::Key::Escape);
        h.step();
        assert_eq!(
            h.state().tabs[0].doc.node(OTHER).unwrap().name,
            "mcp-renamed-live",
            "Escape must not undo an acknowledged LiveMutation"
        );
        pointer_move(&mut h, se + vec2(60.0, 40.0));
        pointer_up(&mut h, se + vec2(60.0, 40.0));
        let size_after_release = geom::size(&h.state().tabs[0].doc.node(NODE).unwrap().data);
        assert!(
            (size_after_release.0 - size_after_step.0).abs() < 1e-3
                && (size_after_release.1 - size_after_step.1).abs() < 1e-3,
            "resize must not continue after external LiveMutation ended it"
        );
    }
}

#[test]
fn remote_read_only_and_rejected_calls_preserve_drag_while_undo_redo_end_it() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    let tab_id = h.state().tabs[0].id;
    h.state_mut().tabs[0].select(Some(NODE));
    h.run_steps(3);

    // Start Move drag past threshold.
    let orig_pos = node_page_point(&h, NODE, Point::ZERO);
    let start = centre_of(&h, NODE);
    pointer_down(&mut h, start);
    pointer_move(&mut h, start + vec2(25.0, 15.0));
    assert!(h.state().tabs[0].edit_drag.is_some());
    assert_eq!(h.state().tabs[0].history.undo_len(), 1);

    // Read-only and rejected remote calls must preserve the active drag.
    let call_ok = |h: &mut Harness<'_, App>, tool: &str, args: serde_json::Value| {
        crate::editor::handle_wasm_mutation(&mut h.state_mut().tabs, tab_id, tool, &args)
            .unwrap_or_else(|e| panic!("{tool} failed: {e}"));
    };
    call_ok(&mut h, "get_history", serde_json::json!({}));
    call_ok(
        &mut h,
        "apply_edits",
        serde_json::json!({
            "ops": [{"op": "rename", "target": "1:25", "name": "dry-run"}],
            "dryRun": true
        }),
    );
    call_ok(&mut h, "apply_edits", serde_json::json!({"ops": []}));
    for (tool, args) in [
        (
            "apply_edits",
            serde_json::json!({"ops": [{"op": "rename", "target": "999:999", "name": "bad"}]}),
        ),
        (
            "import_image",
            serde_json::json!({"dataBase64": "not-valid-image"}),
        ),
        (
            "paste_from_figma",
            serde_json::json!({"html": "not-figma-html"}),
        ),
    ] {
        assert!(
            crate::editor::handle_wasm_mutation(&mut h.state_mut().tabs, tab_id, tool, &args)
                .is_err(),
            "{tool} should be rejected"
        );
    }
    #[cfg(feature = "mcp")]
    {
        use figstudio_mcp::live::LiveMutation;
        let tmp = tempfile::tempdir().unwrap();
        let src_copy = tmp.path().join("src.fig");
        std::fs::copy(fixture(FIXTURE), &src_copy).unwrap();
        h.state_mut().tabs[0].real_path = src_copy;
        crate::editor::handle_live_mutation(
            &mut h.state_mut().tabs,
            tab_id,
            LiveMutation::SaveCopy {
                out_path: tmp.path().join("copy.fig"),
                overwrite: false,
            },
        )
        .expect("save_copy ok");
    }
    assert!(
        h.state().tabs[0].edit_drag.is_some(),
        "read-only and rejected calls must not clear active edit_drag"
    );

    // Escape still cancels the preserved drag cleanly.
    h.key_press(egui::Key::Escape);
    h.step();
    pointer_up(&mut h, start + vec2(25.0, 15.0));
    assert!((node_page_point(&h, NODE, Point::ZERO) - orig_pos).hypot() < 1e-3);
    assert_eq!(h.state().tabs[0].history.undo_len(), 0);

    // Remote Undo mid-drag ends the drag so subsequent pointer moves do not re-apply it.
    let start2 = centre_of(&h, NODE);
    pointer_down(&mut h, start2);
    pointer_move(&mut h, start2 + vec2(30.0, 0.0));
    assert_eq!(h.state().tabs[0].history.undo_len(), 1);
    call_ok(&mut h, "undo", serde_json::json!({}));
    assert!(h.state().tabs[0].edit_drag.is_none());
    assert_eq!(h.state().tabs[0].history.undo_len(), 0);
    assert_eq!(h.state().tabs[0].history.redo_len(), 1);
    pointer_move(&mut h, start2 + vec2(60.0, 0.0));
    pointer_up(&mut h, start2 + vec2(60.0, 0.0));
    assert!((node_page_point(&h, NODE, Point::ZERO) - orig_pos).hypot() < 1e-3);

    // Start a press (moved == false) while redo is available: empty Undo keeps drag, Redo ends it.
    let start3 = centre_of(&h, NODE);
    pointer_down(&mut h, start3);
    assert!(h.state().tabs[0].edit_drag.is_some());
    call_ok(&mut h, "undo", serde_json::json!({}));
    assert!(
        h.state().tabs[0].edit_drag.is_some(),
        "empty undo stack is a no-op and must not clear drag"
    );
    call_ok(&mut h, "redo", serde_json::json!({}));
    assert!(
        h.state().tabs[0].edit_drag.is_none(),
        "committed redo must end active drag"
    );
    pointer_move(&mut h, start3 + vec2(50.0, 20.0));
    pointer_up(&mut h, start3 + vec2(50.0, 20.0));
    assert_eq!(h.state().tabs[0].history.undo_len(), 1);
    assert_eq!(h.state().tabs[0].history.redo_len(), 0);
}

#[test]
fn stationary_resize_and_move_drags_do_not_commit_or_grow_blobs() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    h.state_mut().tabs[0].select(Some(NODE));
    h.run_steps(3);

    // 1. Stationary Resize ticks + stationary release must not commit or append blobs.
    let blobs_before = h.state().tabs[0].doc.blobs.len();
    let (orig_w, orig_h) = geom::size(&h.state().tabs[0].doc.node(NODE).unwrap().data);
    let se = node_local_screen(&h, NODE, Point::new(orig_w, orig_h));
    let se_drag = se + vec2(24.0, 16.0);
    pointer_down(&mut h, se);
    pointer_move(&mut h, se_drag);

    let blobs_1 = h.state().tabs[0].doc.blobs.len();
    let rev_1 = h.state().tabs[0].doc.revision;
    let undo_1 = h.state().tabs[0].history.undo_len();
    let (w_1, h_1) = geom::size(&h.state().tabs[0].doc.node(NODE).unwrap().data);
    assert!(blobs_1 > blobs_before, "real resize rebuilds fillGeometry");
    assert!((w_1 - orig_w).abs() > 5.0 && (h_1 - orig_h).abs() > 5.0);

    for _ in 0..10 {
        pointer_move(&mut h, se_drag);
    }
    pointer_move(&mut h, se_drag + vec2(0.05, -0.05));
    pointer_move(&mut h, se_drag);
    pointer_up(&mut h, se_drag);

    assert_eq!(
        h.state().tabs[0].doc.blobs.len(),
        blobs_1,
        "stationary resize frames and release must not append fillGeometry blobs"
    );
    assert_eq!(
        h.state().tabs[0].doc.revision,
        rev_1,
        "stationary resize frames and release must not bump revision"
    );
    assert_eq!(h.state().tabs[0].history.undo_len(), undo_1);

    // Dragging out and then back to the pre-drag size within one gesture still restores it.
    let se2 = node_local_screen(&h, NODE, Point::new(w_1, h_1));
    pointer_down(&mut h, se2);
    pointer_move(&mut h, se2 + vec2(20.0, 10.0));
    pointer_move(&mut h, se2);
    pointer_up(&mut h, se2);
    let (w_back, h_back) = geom::size(&h.state().tabs[0].doc.node(NODE).unwrap().data);
    assert!(
        (w_back - w_1).abs() <= 1.0 && (h_back - h_1).abs() <= 1.0,
        "returning to start size mid-resize must still commit: {w_1}x{h_1} vs {w_back}x{h_back}"
    );

    // 2. Stationary Move ticks + release must not bump document revision.
    let before_move = node_page_point(&h, NODE, Point::ZERO);
    let m_start = centre_of(&h, NODE);
    let m_drag = m_start + vec2(20.0, 10.0);
    pointer_down(&mut h, m_start);
    pointer_move(&mut h, m_drag);
    let rev_move = h.state().tabs[0].doc.revision;
    assert!((node_page_point(&h, NODE, Point::ZERO) - before_move).hypot() > 5.0);
    for _ in 0..6 {
        pointer_move(&mut h, m_drag);
    }
    pointer_up(&mut h, m_drag);
    assert_eq!(
        h.state().tabs[0].doc.revision,
        rev_move,
        "stationary move frames and release must not bump revision"
    );

    // 3. Rotated (45 deg) resize: stationary ticks after real resize do not grow blobs,
    // and opposite edge stays anchored.
    let page = h.state().tabs[0].page;
    let rot_id = crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[EditOp::CreateShape {
            id: None,
            kind: "RECTANGLE".into(),
            parent: page,
            name: None,
            x: 200.0,
            y: 200.0,
            width: 100.0,
            height: 40.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        }],
        Some("Create rect"),
        None,
    )
    .unwrap()[0];
    crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[EditOp::Rotate {
            target: rot_id,
            degrees: 45.0,
            pivot: Default::default(),
        }],
        Some("Rotate 45"),
        None,
    )
    .unwrap();
    h.state_mut().tabs[0].select(Some(rot_id));
    h.state_mut().tabs[0].fit_node = Some(rot_id);
    h.run_steps(4);

    let kept_before = node_page_point(&h, rot_id, Point::new(0.0, 20.0));
    let e_handle = node_local_screen(&h, rot_id, Point::new(100.0, 20.0));
    let e_target = node_local_screen(&h, rot_id, Point::new(124.0, 20.0));
    h.event(Event::PointerMoved(e_handle));
    h.step();
    press(&h, e_handle, PointerButton::Primary, true);
    h.step();
    h.event(Event::PointerMoved(e_target));
    h.step();
    let rot_blobs = h.state().tabs[0].doc.blobs.len();
    let rot_rev = h.state().tabs[0].doc.revision;
    for _ in 0..6 {
        h.event(Event::PointerMoved(e_target));
        h.step();
    }
    press(&h, e_target, PointerButton::Primary, false);
    h.run_steps(2);
    assert_eq!(h.state().tabs[0].doc.blobs.len(), rot_blobs);
    assert_eq!(h.state().tabs[0].doc.revision, rot_rev);
    let kept_after = node_page_point(&h, rot_id, Point::new(0.0, 20.0));
    assert!((kept_after - kept_before).hypot() <= 2.0);
}

#[test]
fn multi_tick_boolean_operand_move_and_resize_follow_pointer_in_page_space() {
    use figstudio_fig::edit::vector_net::BooleanOp;

    for parent_deg in [None, Some(90.0_f64), Some(45.0_f64)] {
        let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
        let page = h.state().tabs[0].page;
        let container = if let Some(deg) = parent_deg {
            let frame = make_shape(&mut h, "FRAME", page, 400.0, 400.0, 240.0, 240.0);
            crate::editor::apply_tab_ops(
                &mut h.state_mut().tabs[0],
                &[EditOp::Rotate {
                    target: frame,
                    degrees: deg,
                    pivot: Default::default(),
                }],
                Some("Rotate frame"),
                None,
            )
            .unwrap();
            frame
        } else {
            page
        };

        let rect_a = make_shape(&mut h, "RECTANGLE", container, 100.0, 100.0, 40.0, 40.0);
        let rect_b = make_shape(&mut h, "RECTANGLE", container, 120.0, 100.0, 40.0, 40.0);
        let bool_id = crate::editor::apply_tab_ops(
            &mut h.state_mut().tabs[0],
            &[EditOp::BooleanCombine {
                operation: BooleanOp::Union,
                targets: vec![rect_a, rect_b],
                name: None,
                ordered: false,
            }],
            Some("Boolean union"),
            None,
        )
        .unwrap()[0];

        let center_page = node_page_point(&h, bool_id, Point::new(30.0, 20.0));
        let canvas_rect = h.state().tabs[0].canvas_rect.unwrap();
        h.state_mut().tabs[0].view.zoom = 1.0;
        h.state_mut().tabs[0].view.pan =
            canvas_rect.size() * 0.5 - vec2(center_page.x as f32, center_page.y as f32);
        h.state_mut().tabs[0].select(Some(rect_a));
        h.run_steps(2);

        // Unit direction along rect_a's local -X axis in page/screen space (zoom == 1.0).
        let west_unit = node_page_point(&h, rect_a, Point::ZERO)
            - node_page_point(&h, rect_a, Point::new(1.0, 0.0));
        let resize_step = vec2((west_unit.x * 10.0) as f32, (west_unit.y * 10.0) as f32);
        // Move rounds page deltas to integers; at 45° use an integer page vector (-10, 0).
        let move_delta = if parent_deg == Some(45.0) {
            Vec2::new(-10.0, 0.0)
        } else {
            west_unit * 10.0
        };
        let move_step = vec2(move_delta.x as f32, move_delta.y as f32);

        // 1. Multi-tick Move of the leftmost boolean operand: no overshoot, stationary no-op, 1 undo step.
        let undo_before_move = h.state().tabs[0].history.undo_len();
        let origin_before = node_page_point(&h, rect_a, Point::ZERO);
        let start_move = node_local_screen(&h, rect_a, Point::new(20.0, 20.0));
        pointer_down(&mut h, start_move);

        let move_t1 = start_move + move_step;
        pointer_move(&mut h, move_t1);
        let origin_t1 = node_page_point(&h, rect_a, Point::ZERO);
        let want_t1 = origin_before + move_delta;
        assert!(
            (origin_t1 - want_t1).hypot() < 1e-2,
            "rot={parent_deg:?} move tick1: expected {want_t1:?}, got {origin_t1:?}"
        );

        let move_t2 = start_move + move_step * 2.0;
        pointer_move(&mut h, move_t2);
        let origin_t2 = node_page_point(&h, rect_a, Point::ZERO);
        let want_t2 = origin_before + move_delta * 2.0;
        assert!(
            (origin_t2 - want_t2).hypot() < 1e-2,
            "rot={parent_deg:?} move tick2: expected {want_t2:?}, got {origin_t2:?}"
        );

        let rev_move_t2 = h.state().tabs[0].doc.revision;
        let blobs_move_t2 = h.state().tabs[0].doc.blobs.len();
        for _ in 0..3 {
            pointer_move(&mut h, move_t2);
        }
        pointer_move(&mut h, move_t2 + vec2(0.05, -0.05));
        pointer_move(&mut h, move_t2);
        pointer_up(&mut h, move_t2);
        assert_eq!(h.state().tabs[0].doc.revision, rev_move_t2);
        assert_eq!(h.state().tabs[0].doc.blobs.len(), blobs_move_t2);
        assert_eq!(h.state().tabs[0].history.undo_len(), undo_before_move + 1);

        crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
        assert!(
            (node_page_point(&h, rect_a, Point::ZERO) - origin_before).hypot() < 1e-2,
            "rot={parent_deg:?} move undo must restore pre-drag page origin"
        );

        // 2. Multi-tick West-edge Resize: West tracks pointer, East stays fixed, stationary no-op, 1 undo step.
        let undo_before_resize = h.state().tabs[0].history.undo_len();
        let west_before = node_page_point(&h, rect_a, Point::new(0.0, 20.0));
        let east_before = node_page_point(&h, rect_a, Point::new(40.0, 20.0));
        let start_w = node_local_screen(&h, rect_a, Point::new(0.0, 20.0));
        pointer_down(&mut h, start_w);

        let resize_t1 = start_w + resize_step;
        pointer_move(&mut h, resize_t1);
        let (w1, _) = geom::size(&h.state().tabs[0].doc.node(rect_a).unwrap().data);
        let west_t1 = node_page_point(&h, rect_a, Point::new(0.0, 20.0));
        let east_t1 = node_page_point(&h, rect_a, Point::new(w1, 20.0));
        assert!(
            (w1 - 50.0).abs() < 1e-2
                && (west_t1 - (west_before + west_unit * 10.0)).hypot() < 1e-2
                && (east_t1 - east_before).hypot() < 1e-2,
            "rot={parent_deg:?} resize tick1: w={w1}, west={west_t1:?}, east={east_t1:?} (want east={east_before:?})"
        );

        let resize_t2 = start_w + resize_step * 2.0;
        pointer_move(&mut h, resize_t2);
        let (w2, _) = geom::size(&h.state().tabs[0].doc.node(rect_a).unwrap().data);
        let west_t2 = node_page_point(&h, rect_a, Point::new(0.0, 20.0));
        let east_t2 = node_page_point(&h, rect_a, Point::new(w2, 20.0));
        assert!(
            (w2 - 60.0).abs() < 1e-2
                && (west_t2 - (west_before + west_unit * 20.0)).hypot() < 1e-2
                && (east_t2 - east_before).hypot() < 1e-2,
            "rot={parent_deg:?} resize tick2: w={w2}, west={west_t2:?}, east={east_t2:?} (want east={east_before:?})"
        );

        let rev_resize_t2 = h.state().tabs[0].doc.revision;
        let blobs_resize_t2 = h.state().tabs[0].doc.blobs.len();
        for _ in 0..3 {
            pointer_move(&mut h, resize_t2);
        }
        pointer_move(&mut h, resize_t2 + vec2(0.05, -0.05));
        pointer_move(&mut h, resize_t2);
        pointer_up(&mut h, resize_t2);
        assert_eq!(h.state().tabs[0].doc.revision, rev_resize_t2);
        assert_eq!(h.state().tabs[0].doc.blobs.len(), blobs_resize_t2);
        assert_eq!(h.state().tabs[0].history.undo_len(), undo_before_resize + 1);

        crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
        let (w_undone, _) = geom::size(&h.state().tabs[0].doc.node(rect_a).unwrap().data);
        assert!((w_undone - 40.0).abs() < 1e-2);
        assert!((node_page_point(&h, rect_a, Point::new(0.0, 20.0)) - west_before).hypot() < 1e-2);
        assert!(
            (node_page_point(&h, rect_a, Point::new(w_undone, 20.0)) - east_before).hypot() < 1e-2
        );
    }
}
