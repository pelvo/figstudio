//! Paths on the real app: the Pen tool draws one, a double-click edits its points.
use egui::{Event, Key, Modifiers, PointerButton};

use super::*;

fn screen(h: &Harness<'_, App>, x: f32, y: f32) -> Pos2 {
    let tab = &h.state().tabs[0];
    tab.view
        .to_screen(tab.canvas_rect.expect("laid out").min, Pos2::new(x, y))
}

fn button(h: &mut Harness<'_, App>, at: Pos2, pressed: bool) {
    h.event(Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(1);
}

fn click(h: &mut Harness<'_, App>, at: Pos2) {
    h.event(Event::PointerMoved(at));
    h.run_steps(1);
    button(h, at, true);
    button(h, at, false);
}

fn network(h: &Harness<'_, App>, id: Guid) -> figstudio_fig::edit::vector_net::VectorNetwork {
    let tab = &h.state().tabs[0];
    figstudio_fig::edit::outline::network(&tab.doc, &tab.doc.node(id).unwrap().data)
        .unwrap()
        .0
}

/// Draws a closed triangle with the Pen tool (P) on an empty page; returns the vector.
fn draw_triangle(h: &mut Harness<'_, App>) -> Guid {
    crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[figstudio_fig::edit::EditOp::CreatePage {
            id: None,
            name: "Paths".into(),
        }],
        None,
        None,
    )
    .map(|ids| h.state_mut().tabs[0].set_page(ids[0]))
    .unwrap();
    h.run_steps(3);
    h.key_press(Key::P);
    h.run_steps(1);
    assert_eq!(h.state().tool, crate::canvas::Tool::Pen);
    for (x, y) in [
        (100.0, 100.0),
        (200.0, 100.0),
        (150.0, 180.0),
        (100.0, 100.0),
    ] {
        let at = screen(h, x, y);
        click(h, at);
    }
    h.run_steps(2);
    let tab = &h.state().tabs[0];
    let id = tab.selection.expect("the path is selected");
    assert_eq!(tab.doc.node(id).unwrap().kind, "VECTOR");
    id
}

#[test]
fn the_pen_draws_a_closed_path_and_returns_to_select() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    let id = draw_triangle(&mut h);
    let net = network(&h, id);
    assert_eq!(
        (net.vertices.len(), net.segments.len(), net.regions.len()),
        (3, 3, 1)
    );
    assert_eq!(h.state().tool, crate::canvas::Tool::Select);
    assert!(h.state().tabs[0].pen.is_none());
}

#[test]
fn double_click_edits_points_and_a_click_away_leaves() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    let id = draw_triangle(&mut h);
    h.run_steps(30);
    // On the top edge: an unfilled path is hit on its stroke only.
    let inside = screen(&h, 150.0, 100.0);
    super::text_select::double_click(&mut h, &mut Vec::new(), inside);
    h.run_steps(2);
    assert!(h.state().tabs[0].vector_edit.is_some(), "edit mode");
    let original = figstudio_render::node_bounds(&h.state().tabs[0].doc, id).unwrap();
    // Drag the right point (200, 100) to (240, 90). Begin with a movement smaller than
    // egui's drag threshold, so the edit starts before egui marks the canvas as dragged.
    let (from, to) = (screen(&h, 200.0, 100.0), screen(&h, 240.0, 90.0));
    h.event(Event::PointerMoved(from));
    h.run_steps(1);
    button(&mut h, from, true);
    h.event(Event::PointerMoved(from + egui::vec2(1.0, 0.0)));
    h.run_steps(1);
    for i in 1..=4 {
        h.event(Event::PointerMoved(from + (to - from) * (i as f32 / 4.0)));
        h.run_steps(1);
    }
    button(&mut h, to, false);
    let v = network(&h, id).vertices[1];
    // In layer units: the layer box starts at (100, 100), then grows to fit the point.
    let b = figstudio_render::node_bounds(&h.state().tabs[0].doc, id).unwrap();
    assert!(
        (b.x1 - 240.0).abs() < 0.6 && (b.y0 - 90.0).abs() < 0.6,
        "{b:?} {v:?}"
    );
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(3);
    let restored = figstudio_render::node_bounds(&h.state().tabs[0].doc, id).unwrap();
    assert_eq!(restored, original, "one undo restores the original bounds");

    // A click on empty canvas away from the path leaves edit mode (presses off the canvas
    // belong to the panels).
    let away = screen(&h, 250.0, 250.0);
    assert!(h.state().tabs[0].canvas_rect.unwrap().contains(away));
    click(&mut h, away);
    assert!(h.state().tabs[0].vector_edit.is_none());
}

#[test]
fn option_clicking_a_segment_in_vector_mode_splits_it_and_keeps_the_region() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    let id = draw_triangle(&mut h);
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert!(h.state().tabs[0].vector_edit.is_some());
    let before = network(&h, id);
    let bounds = figstudio_render::node_bounds(&h.state().tabs[0].doc, id).unwrap();
    let depth = h.state().tabs[0].history.undo_len();
    let on_segment = screen(&h, 150.0, 100.0);
    h.event(Event::ModifiersChanged(Modifiers::ALT));
    h.event(Event::PointerMoved(on_segment));
    h.step();
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos: on_segment,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::ALT,
        });
        h.step();
    }
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(2);
    let after = network(&h, id);
    assert_eq!(
        after.vertices.len(),
        before.vertices.len() + 1,
        "Option-click adds a point on the segment"
    );
    assert_eq!(after.segments.len(), before.segments.len() + 1);
    assert_eq!(after.regions.len(), before.regions.len());
    assert_eq!(after.regions[0].loops[0].len(), 4);
    let added = after.vertices.last().unwrap();
    assert!(
        (added.x - 50.0).abs() < 1.0 && added.y.abs() < 1.0,
        "point lies on the clicked edge"
    );
    assert_eq!(
        h.state().tabs[0].vector_edit.as_ref().unwrap().selected,
        vec![3]
    );
    assert_eq!(
        figstudio_render::node_bounds(&h.state().tabs[0].doc, id),
        Some(bounds)
    );
    assert_eq!(h.state().tabs[0].history.undo_len(), depth + 1);
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(3);
    assert_eq!(network(&h, id), before);
    assert_ne!(
        h.state().tabs[0]
            .vector_edit
            .as_ref()
            .map(|s| s.selected.clone()),
        Some(vec![3]),
        "undo clears the inserted point's selection"
    );
}

#[test]
fn option_click_splits_a_cubic_segment_without_changing_its_curve() {
    use figstudio_render::kurbo::{ParamCurve, ParamCurveNearest};

    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    let tab = &mut h.state_mut().tabs[0];
    tab.pen = Some(crate::editor::PenPath {
        points: vec![
            (Pos2::new(100.0, 100.0), egui::vec2(30.0, 20.0)),
            (Pos2::new(200.0, 100.0), egui::Vec2::ZERO),
            (Pos2::new(150.0, 180.0), egui::Vec2::ZERO),
        ],
        ..Default::default()
    });
    crate::editor::vector_edit_finish_pen(tab, false);
    let id = tab.selection.unwrap();
    h.run_steps(2);
    let tab = &mut h.state_mut().tabs[0];
    crate::editor::enter_vector_edit(tab, id);
    let original = network(&h, id);
    let before_path = original.segment_path(0).unwrap();
    let tf = figstudio_render::absolute_transform(&h.state().tabs[0].doc, id);
    let midpoint = tf * before_path.eval(0.5);
    let bounds = figstudio_render::node_bounds(&h.state().tabs[0].doc, id).unwrap();
    let at = screen(&h, midpoint.x as f32, midpoint.y as f32);
    h.event(Event::ModifiersChanged(Modifiers::ALT));
    h.event(Event::PointerMoved(at));
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::ALT,
        });
        h.step();
    }
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    let after = network(&h, id);
    assert_eq!(after.segments.len(), original.segments.len() + 1);
    assert_eq!(after.regions, original.regions);
    let left = after.segment_path(0).unwrap();
    let right = after.segment_path(after.segments.len() - 1).unwrap();
    let split = before_path.nearest(left.eval(1.0), 1e-9).t;
    // Picking starts from screen coordinates, which need not map to exactly t=0.5.
    assert!((split - 0.5).abs() < 1e-4);
    for i in 0..=16 {
        let t = f64::from(i) / 16.0;
        let expected = before_path.eval(t * split);
        let actual = left.eval(t);
        assert!(
            actual.distance(expected) < 1e-4,
            "left half {t}: {actual:?} != {expected:?}"
        );
        let expected = before_path.eval(split + t * (1.0 - split));
        let actual = right.eval(t);
        assert!(
            actual.distance(expected) < 1e-4,
            "right half {t}: {actual:?} != {expected:?}"
        );
    }
    let after_bounds = figstudio_render::node_bounds(&h.state().tabs[0].doc, id).unwrap();
    for (before, after) in [
        (bounds.x0, after_bounds.x0),
        (bounds.y0, after_bounds.y0),
        (bounds.x1, after_bounds.x1),
        (bounds.y1, after_bounds.y1),
    ] {
        assert!(
            (before - after).abs() < 1e-4,
            "split changed the path bounds"
        );
    }
}

#[test]
fn option_dragging_a_straight_vertex_pulls_out_handles_without_moving_it() {
    use figstudio_render::kurbo::Point;

    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    let id = draw_triangle(&mut h);
    h.key_press(Key::Enter);
    h.run_steps(2);
    let before = network(&h, id);
    let depth = h.state().tabs[0].history.undo_len();
    let (from, to) = (screen(&h, 200.0, 100.0), screen(&h, 224.0, 118.0));
    h.event(Event::ModifiersChanged(Modifiers::ALT));
    h.event(Event::PointerMoved(from));
    h.step();
    h.event(Event::PointerButton {
        pos: from,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::ALT,
    });
    h.step();
    for i in 1..=6 {
        h.event(Event::PointerMoved(from + (to - from) * (i as f32 / 6.0)));
        h.step();
    }
    h.event(Event::PointerButton {
        pos: to,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::ALT,
    });
    h.step();
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(2);

    let tab = &h.state().tabs[0];
    let (net, scale) =
        figstudio_fig::edit::outline::network(&tab.doc, &tab.doc.node(id).unwrap().data).unwrap();
    let tf = figstudio_render::absolute_transform(&tab.doc, id) * scale;
    let v = net.vertices[1];
    let page = tf * Point::new(f64::from(v.x), f64::from(v.y));
    assert!(
        page.distance(Point::new(200.0, 100.0)) < 0.5,
        "Option-drag leaves the vertex in place"
    );
    let incoming = net.segments[0].tangent_end;
    let outgoing = net.segments[1].tangent_start;
    assert!(incoming.0.hypot(incoming.1) > 10.0);
    assert!((incoming.0 + outgoing.0).abs() < 0.5 && (incoming.1 + outgoing.1).abs() < 0.5);
    assert_eq!(tab.history.undo_len(), depth + 1);
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(3);
    assert_eq!(network(&h, id), before);
}

fn drag(h: &mut Harness<'_, App>, from: Pos2, to: Pos2) {
    h.event(Event::PointerMoved(from));
    h.run_steps(1);
    button(h, from, true);
    for i in 1..=4 {
        h.event(Event::PointerMoved(from + (to - from) * (i as f32 / 4.0)));
        h.run_steps(1);
    }
    button(h, to, false);
}

#[test]
fn a_selected_point_drags_again_and_a_curve_handle_bends_its_segment() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    // A path whose first point was dragged into a curve: its handle sticks out 30 to the right.
    let tab = &mut h.state_mut().tabs[0];
    tab.pen = Some(crate::editor::PenPath {
        points: vec![
            (Pos2::new(100.0, 100.0), egui::vec2(30.0, 0.0)),
            (Pos2::new(200.0, 100.0), egui::Vec2::ZERO),
            (Pos2::new(150.0, 180.0), egui::Vec2::ZERO),
        ],
        ..Default::default()
    });
    crate::editor::vector_edit_finish_pen(tab, false);
    let id = tab.selection.unwrap();
    h.run_steps(3);
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert!(h.state().tabs[0].vector_edit.is_some());
    // Clicking a point selects it and stays in edit mode, also just outside the shape (where
    // picking layers would find none).
    let p1 = screen(&h, 200.0, 100.0);
    click(&mut h, p1 + egui::vec2(4.0, -4.0));
    assert_eq!(
        h.state().tabs[0].vector_edit.as_ref().unwrap().selected,
        vec![1]
    );
    // A selected straight point drags again (its handles sit on it and are not picked).
    let to = screen(&h, 210.0, 100.0);
    drag(&mut h, p1, to);
    let net = network(&h, id);
    assert!(
        (net.vertices[1].x - net.vertices[0].x - 110.0).abs() < 0.6,
        "{net:?}"
    );
    // Select the first point, then drag its handle down.
    let p0 = screen(&h, 100.0, 100.0);
    click(&mut h, p0);
    let (from, to) = (screen(&h, 130.0, 100.0), screen(&h, 130.0, 130.0));
    drag(&mut h, from, to);
    let t = network(&h, id).segments[0].tangent_start;
    assert!(
        (t.0 - 30.0).abs() < 0.6 && (t.1 - 30.0).abs() < 0.6,
        "{t:?}"
    );
}

#[test]
fn escape_finishes_an_open_pen_path() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    h.key_press(Key::P);
    h.run_steps(1);
    for (x, y) in [(100.0, 100.0), (200.0, 150.0)] {
        let at = screen(&h, x, y);
        click(&mut h, at);
    }
    h.key_press(Key::Escape);
    h.run_steps(2);
    let tab = &h.state().tabs[0];
    let id = tab.selection.expect("the open path is selected");
    let net = network(&h, id);
    assert_eq!(
        (net.vertices.len(), net.segments.len(), net.regions.len()),
        (2, 1, 0)
    );
    assert_eq!(h.state().tool, crate::canvas::Tool::Select);
}

#[test]
fn closing_a_path_with_a_real_click_keeps_the_new_path_selected() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[figstudio_fig::edit::EditOp::CreatePage {
            id: None,
            name: "Paths".into(),
        }],
        None,
        None,
    )
    .map(|ids| h.state_mut().tabs[0].set_page(ids[0]))
    .unwrap();
    // A frame under the path: a stray pick would select it.
    let page = h.state().tabs[0].page;
    crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[figstudio_fig::edit::EditOp::CreateShape {
            id: None,
            kind: "FRAME".into(),
            parent: page,
            name: None,
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 400.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        }],
        None,
        None,
    )
    .unwrap();
    h.run_steps(3);
    h.key_press(Key::P);
    h.run_steps(1);
    // Press and release in separate frames, as a person clicks; the closing click lands just
    // outside the shape (within the first point's reach), over the frame.
    for (x, y, off) in [
        (100.0, 100.0, 0.0),
        (200.0, 100.0, 0.0),
        (150.0, 180.0, 0.0),
        (100.0, 100.0, -4.0),
    ] {
        let at = screen(&h, x, y) + egui::vec2(off, off);
        h.event(Event::PointerMoved(at));
        h.run_steps(1);
        button(&mut h, at, true);
        h.run_steps(2);
        button(&mut h, at, false);
        h.run_steps(1);
    }
    let tab = &h.state().tabs[0];
    let sel = tab.selection.expect("selected");
    assert_eq!(
        tab.doc.node(sel).unwrap().kind,
        "VECTOR",
        "the new path, not the frame"
    );
}

/// Creates an empty page and selects the Pencil with Shift+P.
fn pencil_on_empty_page(h: &mut Harness<'_, App>) {
    crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[figstudio_fig::edit::EditOp::CreatePage {
            id: None,
            name: "Strokes".into(),
        }],
        None,
        None,
    )
    .map(|ids| h.state_mut().tabs[0].set_page(ids[0]))
    .unwrap();
    h.run_steps(3);
    h.key_press_modifiers(Modifiers::SHIFT, Key::P);
    h.run_steps(1);
    assert_eq!(h.state().tool, crate::canvas::Tool::Pencil);
}

/// One drag: the press at the first point, a frame at each point after it, release at the last.
fn pencil_drag(h: &mut Harness<'_, App>, points: &[Pos2]) {
    let (first, last) = (
        *points.first().expect("a stroke"),
        *points.last().expect("a stroke"),
    );
    h.event(Event::PointerMoved(first));
    h.run_steps(1);
    button(h, first, true);
    for &at in &points[1..] {
        h.event(Event::PointerMoved(at));
        h.run_steps(1);
    }
    button(h, last, false);
    h.run_steps(2);
}

#[test]
fn a_pencil_drag_makes_one_open_stroke_that_survives_saving_and_undoes_in_one_step() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    pencil_on_empty_page(&mut h);
    let undo_before = h.state().tabs[0].history.undo_len();
    let stroke: Vec<Pos2> = [
        (100.0, 100.0),
        (150.0, 60.0),
        (200.0, 100.0),
        (250.0, 140.0),
        (300.0, 100.0),
    ]
    .into_iter()
    .map(|(x, y)| screen(&h, x, y))
    .collect();
    pencil_drag(&mut h, &stroke);

    let tab = &h.state().tabs[0];
    assert_eq!(tab.history.undo_len(), undo_before + 1, "one undo step");
    assert_eq!(h.state().tool, crate::canvas::Tool::Select);
    assert!(tab.pencil.is_none());
    let id = tab.selection.expect("the new stroke is selected");
    let node = tab.doc.node(id).unwrap();
    assert_eq!(node.kind, "VECTOR");
    assert_eq!(node.data.num("strokeWeight"), Some(1.0));
    assert_eq!(
        node.data.get("strokePaints").map(|p| p.items().len()),
        Some(1)
    );
    assert!(
        node.data
            .get("fillPaints")
            .is_none_or(|p| p.items().is_empty())
    );
    // The collinear middle point is simplified away: four vertices, three curves, open.
    let net = network(&h, id);
    assert_eq!(
        (net.vertices.len(), net.segments.len(), net.regions.len()),
        (4, 3, 0)
    );
    let b = figstudio_render::node_bounds(&tab.doc, id).unwrap();
    assert!(
        (b.x0 - 100.0).abs() < 1.0 && (b.x1 - 300.0).abs() < 1.0,
        "{b:?}"
    );
    assert!(
        (b.y0 - 60.0).abs() < 2.0 && (b.y1 - 140.0).abs() < 6.0,
        "{b:?}"
    );

    // Save and reopen: the stroke comes back as the same open vector.
    let saved = tab.doc.to_bytes().unwrap();
    let reopened = figstudio_fig::Document::from_bytes(&saved).unwrap();
    let back = reopened.node(id).expect("the stroke survives saving");
    assert_eq!(back.kind, "VECTOR");
    assert_eq!(back.data.num("strokeWeight"), Some(1.0));
    let (reopened_net, _) = figstudio_fig::edit::outline::network(&reopened, &back.data).unwrap();
    assert_eq!(reopened_net.vertices.len(), 4);
    assert!(reopened_net.regions.is_empty());

    // Undo removes the whole stroke.
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert!(h.state().tabs[0].doc.node(id).is_none());
}

#[test]
fn a_pencil_click_without_a_drag_makes_no_layer() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    pencil_on_empty_page(&mut h);
    let undo_before = h.state().tabs[0].history.undo_len();
    let at = screen(&h, 120.0, 120.0);
    pencil_drag(&mut h, &[at, at + egui::vec2(1.0, 1.0)]);
    let tab = &h.state().tabs[0];
    assert_eq!(
        tab.history.undo_len(),
        undo_before,
        "no layer, no undo step"
    );
    assert!(tab.pencil.is_none());
    assert_eq!(h.state().tool, crate::canvas::Tool::Select);
}
