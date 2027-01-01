//! Canvas gestures on the real app, frame by frame: moving and resizing the whole selection,
//! Alt-drag copies, dragging an unselected layer, the rotate corner, snapping and nudging.
#![expect(non_snake_case, reason = "A and B name the two rectangles")]
use egui::{Event, Key, Modifiers, PointerButton};

use super::multi_select::layout;
use super::*;

fn screen(h: &Harness<'_, App>, x: f64, y: f64) -> Pos2 {
    let tab = &h.state().tabs[0];
    tab.view.to_screen(
        tab.canvas_rect.expect("laid out").min,
        Pos2::new(x as f32, y as f32),
    )
}

/// Press at page point `from`, move to `to` over several frames, release, with `mods` held.
fn gesture(h: &mut Harness<'_, App>, from: (f64, f64), to: (f64, f64), mods: Modifiers) {
    let (from, to) = (screen(h, from.0, from.1), screen(h, to.0, to.1));
    let mut c = Vec::new();
    h.event(Event::ModifiersChanged(mods));
    h.event(Event::PointerMoved(from));
    step(h, &mut c);
    h.event(Event::PointerButton {
        pos: from,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: mods,
    });
    step(h, &mut c);
    for i in 1..=6 {
        h.event(Event::PointerMoved(from + (to - from) * (i as f32 / 6.0)));
        step(h, &mut c);
    }
    h.event(Event::PointerButton {
        pos: to,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: mods,
    });
    step(h, &mut c);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    step(h, &mut c);
}

fn xy(h: &Harness<'_, App>, id: Guid) -> (f64, f64) {
    let (x, y, _, _) = crate::editor::local_xywh(&h.state().tabs[0].doc.node(id).unwrap().data);
    (x, y)
}

fn wh(h: &Harness<'_, App>, id: Guid) -> (f64, f64) {
    let (_, _, w, hh) = crate::editor::local_xywh(&h.state().tabs[0].doc.node(id).unwrap().data);
    (w, hh)
}

fn undo(h: &mut Harness<'_, App>) {
    let tab = &mut h.state_mut().tabs[0];
    crate::editor::undo_tab(tab).unwrap();
    h.run_steps(2);
}

#[test]
fn gradient_handles_change_the_paint_in_one_step_and_escape_cancels() {
    let mut h = harness();
    let (a, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(3);
    fold(&mut h, &["Position", "Layout", "Appearance", "Constraints"]);
    for label in ["Fill type", "Linear gradient", "Edit fill on canvas"] {
        click_label(&mut h, &mut Vec::new(), label);
    }
    let paint = |h: &Harness<'_, App>| {
        h.state().tabs[0]
            .doc
            .node(a)
            .unwrap()
            .data
            .get("fillPaints")
            .unwrap()
            .clone()
    };
    let initial = paint(&h);
    let depth = h.state().tabs[0].history.undo_len();
    gesture(&mut h, (60., 20.), (45., 10.), Modifiers::NONE);
    let edited = paint(&h);
    let transform = figstudio_render::geom::affine(edited.items()[0].get("transform")).inverse();
    let end = transform * figstudio_render::kurbo::Point::new(1., 0.5);
    assert!(
        (end.x - 0.75).abs() < 0.002 && (end.y - 0.25).abs() < 0.002,
        "{end:?}"
    );
    assert_eq!(wh(&h, a), (60., 40.));
    assert_eq!(h.state().tabs[0].history.undo_len(), depth + 1);
    let from = screen(&h, 0., 20.);
    let to = screen(&h, 12., 30.);
    h.event(Event::PointerMoved(from));
    h.step();
    press(&h, from, PointerButton::Primary, true);
    h.step();
    h.event(Event::PointerMoved(to));
    h.step();
    assert_ne!(paint(&h), edited);
    h.key_press(Key::Escape);
    h.step();
    press(&h, to, PointerButton::Primary, false);
    h.run_steps(2);
    assert_eq!(paint(&h), edited);
    undo(&mut h);
    assert_eq!(paint(&h), initial);
}

#[test]
fn angular_gradient_drags_preserve_the_other_axis_and_undo() {
    use figstudio_render::kurbo::Point;
    let mut h = harness();
    let (a, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(3);
    fold(&mut h, &["Position", "Layout", "Appearance", "Constraints"]);
    for label in ["Fill type", "Angular gradient", "Edit fill on canvas"] {
        click_label(&mut h, &mut Vec::new(), label);
    }
    let matrix = |h: &Harness<'_, App>| {
        let paints = h.state().tabs[0]
            .doc
            .node(a)
            .unwrap()
            .data
            .get("fillPaints")
            .unwrap();
        figstudio_render::geom::affine(paints.items()[0].get("transform")).inverse()
    };
    let before = matrix(&h);
    // The centre can cross the line between the old rims. Both rims travel with it.
    gesture(&mut h, (30., 20.), (45., 30.), Modifiers::NONE);
    let moved = matrix(&h);
    let centre = Point::new(0.5, 0.5);
    assert!((moved * centre).distance(Point::new(0.75, 0.75)) < 0.002);
    let rim_y = Point::new(0.5, 1.);
    gesture(&mut h, (75., 30.), (63., 24.), Modifiers::NONE);
    let changed = matrix(&h);
    assert!((changed * Point::new(1., 0.5)).distance(Point::new(1.05, 0.6)) < 0.002);
    assert!((changed * centre).distance(moved * centre) < 0.002);
    assert!((changed * rim_y).distance(moved * rim_y) < 0.002);
    undo(&mut h);
    assert_eq!(matrix(&h), moved);
    undo(&mut h);
    assert_eq!(matrix(&h), before);
}

#[test]
fn dragging_image_crop_repositions_it_without_moving_the_layer_and_undoes() {
    use figstudio_fig::edit::{EditOp, PaintSlot, PaintSpec};
    let mut h = harness();
    let (a, _, _) = layout(&mut h);
    crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[EditOp::SetPaints {
            target: a,
            slot: PaintSlot::Fill,
            paints: vec![PaintSpec::Image {
                hash: "0".repeat(40),
                scale: figstudio_fig::edit::ImageScale::Crop,
                rotation: None,
                tile_scale: None,
                filters: None,
                opacity: None,
                visible: None,
                blend_mode: None,
            }],
        }],
        None,
        None,
    )
    .unwrap();
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(4);
    fold(&mut h, &["Position", "Layout", "Appearance", "Constraints"]);
    click_label(&mut h, &mut Vec::new(), "Edit fill crop on canvas");
    let paint = |h: &Harness<'_, App>| {
        h.state().tabs[0]
            .doc
            .node(a)
            .unwrap()
            .data
            .get("fillPaints")
            .unwrap()
            .clone()
    };
    let original = paint(&h);
    let before = xy(&h, a);
    let depth = h.state().tabs[0].history.undo_len();
    gesture(&mut h, (30.0, 20.0), (42.0, 28.0), Modifiers::NONE);
    let image = paint(&h);
    let matrix = image.items()[0].get("transform").unwrap();
    assert!((matrix.num("m02").unwrap_or_default() + 0.2).abs() < 1e-3);
    assert!((matrix.num("m12").unwrap_or_default() + 0.2).abs() < 1e-3);
    assert_eq!(xy(&h, a), before, "the layer did not move");
    assert_eq!(h.state().tabs[0].history.undo_len(), depth + 1);
    undo(&mut h);
    assert_eq!(paint(&h), original);
}

#[test]
fn dragging_moves_every_selected_layer_as_one_undo_step() {
    let mut h = harness();
    let (A, B, _) = layout(&mut h);
    h.state_mut().tabs[0].select_all_of(&[A, B]);
    h.run_steps(2);
    // Far from the others (below), so nothing snaps.
    gesture(&mut h, (30.0, 20.0), (30.0, 320.0), Modifiers::NONE);
    assert_eq!(xy(&h, A), (0.0, 300.0));
    assert_eq!(xy(&h, B), (100.0, 300.0));
    undo(&mut h);
    assert_eq!(xy(&h, A), (0.0, 0.0));
    assert_eq!(xy(&h, B), (100.0, 0.0));
}

#[test]
fn alt_drag_moves_a_copy_and_leaves_the_original() {
    let mut h = harness();
    let (A, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(A));
    h.run_steps(2);
    let page = h.state().tabs[0].page;
    let before = h.state().tabs[0].doc.children(page).len();
    gesture(&mut h, (30.0, 20.0), (30.0, 320.0), Modifiers::ALT);
    let tab = &h.state().tabs[0];
    assert_eq!(tab.doc.children(page).len(), before + 1);
    assert_eq!(xy(&h, A), (0.0, 0.0), "the original stays");
    let copy = tab.selection.expect("the copy is selected");
    assert_ne!(copy, A);
    assert_eq!(xy(&h, copy), (0.0, 300.0));
    undo(&mut h);
    assert_eq!(
        h.state().tabs[0].doc.children(page).len(),
        before,
        "one undo removes the copy"
    );
}

#[test]
fn dragging_an_unselected_layer_selects_and_moves_it() {
    let mut h = harness();
    let (_, B, _) = layout(&mut h);
    gesture(&mut h, (130.0, 20.0), (130.0, 320.0), Modifiers::NONE);
    assert_eq!(h.state().tabs[0].selection, Some(B));
    assert_eq!(xy(&h, B), (100.0, 300.0));
}

#[test]
fn the_right_handle_scales_several_layers_inside_their_box() {
    let mut h = harness();
    let (A, B, _) = layout(&mut h);
    h.state_mut().tabs[0].select_all_of(&[A, B]);
    h.run_steps(2);
    // The box is x 0..160; its right handle at (160, 20) dragged to 320 doubles it.
    gesture(&mut h, (160.0, 20.0), (320.0, 20.0), Modifiers::NONE);
    assert_eq!((xy(&h, A), wh(&h, A)), ((0.0, 0.0), (120.0, 40.0)));
    assert_eq!((xy(&h, B), wh(&h, B)), ((200.0, 0.0), (120.0, 40.0)));
}

#[test]
fn alt_resize_keeps_the_layer_centre_and_undoes_in_one_step() {
    let mut h = harness();
    let (A, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(A));
    h.run_steps(2);
    gesture(&mut h, (60.0, 20.0), (80.0, 20.0), Modifiers::ALT);
    assert_eq!((xy(&h, A), wh(&h, A)), ((-20.0, 0.0), (100.0, 40.0)));
    undo(&mut h);
    assert_eq!((xy(&h, A), wh(&h, A)), ((0.0, 0.0), (60.0, 40.0)));
}

#[test]
fn alt_shift_resize_scales_the_selection_about_its_centre() {
    let mut h = harness();
    let (A, B, _) = layout(&mut h);
    h.state_mut().tabs[0].select_all_of(&[A, B]);
    h.run_steps(2);
    gesture(
        &mut h,
        (160.0, 20.0),
        (200.0, 20.0),
        Modifiers::ALT | Modifiers::SHIFT,
    );
    assert_eq!((xy(&h, A), wh(&h, A)), ((-40.0, -10.0), (90.0, 60.0)));
    assert_eq!((xy(&h, B), wh(&h, B)), ((110.0, -10.0), (90.0, 60.0)));
    undo(&mut h);
    assert_eq!((xy(&h, B), wh(&h, B)), ((100.0, 0.0), (60.0, 40.0)));
}

#[test]
fn a_side_handle_skews_a_rotated_layer_in_a_multi_selection() {
    use figstudio_render::{
        absolute_transform,
        kurbo::{Point, Rect},
    };

    let mut h = harness();
    let (A, B, _) = layout(&mut h);
    let tab = &mut h.state_mut().tabs[0];
    crate::editor::apply_tab_ops(
        tab,
        &[figstudio_fig::edit::EditOp::Rotate {
            target: A,
            degrees: 45.0,
            pivot: figstudio_fig::edit::Pivot::TopLeft,
        }],
        None,
        None,
    )
    .unwrap();
    tab.select_all_of(&[A, B]);
    h.state_mut().prefs.snapping = false;
    h.run_steps(2);

    let corners = |h: &Harness<'_, App>| {
        let transform = absolute_transform(&h.state().tabs[0].doc, A);
        let (w, h) = wh(h, A);
        [
            Point::ZERO,
            Point::new(w, 0.0),
            Point::new(w, h),
            Point::new(0.0, h),
        ]
        .map(|point| transform * point)
    };
    let bounds =
        |id| -> Rect { figstudio_render::node_bounds(&h.state().tabs[0].doc, id).unwrap() };
    let original = bounds(A).union(bounds(B));
    let before = corners(&h);
    gesture(
        &mut h,
        (original.x1, original.center().y),
        (original.x1 + original.width(), original.center().y),
        Modifiers::NONE,
    );
    for (after, start) in corners(&h).into_iter().zip(before) {
        let expected = Point::new(original.x0 + 2.0 * (start.x - original.x0), start.y);
        assert!(
            after.distance(expected) < 0.05,
            "page-space resize maps all rotated corners: {after:?} != {expected:?}"
        );
    }
    undo(&mut h);
    assert_eq!(corners(&h), before);
    assert_eq!(wh(&h, B), (60.0, 40.0));
}

#[test]
fn dragging_just_outside_a_corner_rotates() {
    let mut h = harness();
    let (A, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(A));
    h.run_steps(2);
    // From just outside the top-right corner (8 points out), a quarter turn clockwise about
    // the centre (30, 20).
    let off = 8.0 / f64::from(h.state().tabs[0].view.zoom);
    let (vx, vy) = (30.0 + off, -20.0 - off);
    gesture(
        &mut h,
        (60.0 + off, -off),
        (30.0 - vy, 20.0 + vx),
        Modifiers::NONE,
    );
    let rot = crate::editor::commands::current_rotation_of(&h.state().tabs[0].doc, A);
    assert!((rot - 90.0).abs() < 1.0, "{rot}");
    // It turned about its centre.
    let b = figstudio_render::node_bounds(&h.state().tabs[0].doc, A).unwrap();
    assert!(
        (b.center().x - 30.0).abs() < 0.6 && (b.center().y - 20.0).abs() < 0.6,
        "{b:?}"
    );
}

#[test]
fn a_move_snaps_to_a_neighbour_edge_unless_snapping_is_off() {
    let mut h = harness();
    let (A, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(A));
    h.run_steps(2);
    // A's right edge (60) dragged to 99: one unit short of B's left edge (100).
    let from = (30.0, 20.0);
    gesture(&mut h, from, (69.0, 20.0), Modifiers::NONE);
    assert_eq!(xy(&h, A), (40.0, 0.0), "snapped to B");
    undo(&mut h);
    h.state_mut().prefs.snapping = false;
    gesture(&mut h, from, (69.0, 20.0), Modifiers::NONE);
    assert_eq!(xy(&h, A), (39.0, 0.0), "no snapping");
}

#[test]
fn resize_snaps_the_dragged_edge_and_can_be_bypassed() {
    let mut h = harness();
    let (A, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(A));
    h.run_steps(2);
    let from = (60.0, 20.0);
    let to = (99.0, 20.0);
    gesture(&mut h, from, to, Modifiers::NONE);
    assert_eq!((xy(&h, A), wh(&h, A)), ((0.0, 0.0), (100.0, 40.0)));
    undo(&mut h);
    assert_eq!(wh(&h, A), (60.0, 40.0));
    gesture(&mut h, from, to, Modifiers::COMMAND);
    assert_eq!(wh(&h, A), (99.0, 40.0));
    undo(&mut h);
    h.state_mut().prefs.snapping = false;
    gesture(&mut h, from, to, Modifiers::NONE);
    assert_eq!(wh(&h, A), (99.0, 40.0));
}

#[test]
fn centred_resize_snaps_without_moving_its_centre() {
    let mut h = harness();
    let (A, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(A));
    h.run_steps(2);
    gesture(&mut h, (60.0, 20.0), (99.0, 20.0), Modifiers::ALT);
    assert_eq!((xy(&h, A), wh(&h, A)), ((-40.0, 0.0), (140.0, 40.0)));
}

#[test]
fn arrow_keys_nudge_by_one_and_shift_by_ten() {
    let mut h = harness();
    let (A, B, _) = layout(&mut h);
    h.state_mut().tabs[0].select_all_of(&[A, B]);
    h.run_steps(2);
    let key = |h: &mut Harness<'_, App>, key: Key, modifiers: Modifiers| {
        h.event(Event::ModifiersChanged(modifiers));
        h.event(Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        });
        h.run_steps(2);
        h.event(Event::ModifiersChanged(Modifiers::NONE));
    };
    key(&mut h, Key::ArrowRight, Modifiers::NONE);
    key(&mut h, Key::ArrowDown, Modifiers::SHIFT);
    assert_eq!(xy(&h, A), (1.0, 10.0));
    assert_eq!(xy(&h, B), (101.0, 10.0));
}

#[test]
fn an_edit_keeps_the_last_complete_picture_under_the_new_tiles() {
    let mut h = harness();
    let (A, _, _) = layout(&mut h);
    super::wait(&mut h, &mut Vec::new(), "the page's tiles", |a| {
        a.tabs[0].complete_doc == Some(a.tabs[0].doc.instance)
    });
    let before = h.state().tabs[0].doc.instance;
    // An edit gives the document a new number, whose tiles are not rendered yet.
    crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[figstudio_fig::edit::EditOp::Move {
            target: A,
            x: 0.0,
            y: 300.0,
            relative: false,
        }],
        None,
        None,
    )
    .unwrap();
    h.step();
    assert_ne!(h.state().tabs[0].doc.instance, before);
    assert!(
        h.state().tiles.count(before).1 > 0,
        "the last complete picture's tiles are drawn under the edited document's"
    );
}

/// Layer A (60 × 40) filled with a Crop image, selected, with its Fill row open: the Edit image
/// button is shown. Returns layer A.
fn crop_image_selected(h: &mut Harness<'_, App>) -> Guid {
    use figstudio_fig::edit::{EditOp, PaintSlot, PaintSpec};
    let (a, _, _) = layout(h);
    crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[EditOp::SetPaints {
            target: a,
            slot: PaintSlot::Fill,
            paints: vec![PaintSpec::Image {
                hash: "0".repeat(40),
                scale: figstudio_fig::edit::ImageScale::Crop,
                rotation: None,
                tile_scale: None,
                filters: None,
                opacity: None,
                visible: None,
                blend_mode: None,
            }],
        }],
        None,
        None,
    )
    .unwrap();
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(4);
    fold(h, &["Position", "Layout", "Appearance", "Constraints"]);
    a
}

fn fill_paint(h: &Harness<'_, App>, a: Guid) -> figstudio_fig::Val {
    h.state().tabs[0]
        .doc
        .node(a)
        .unwrap()
        .data
        .get("fillPaints")
        .unwrap()
        .items()[0]
        .clone()
        .into_owned()
}

fn stored(h: &Harness<'_, App>, a: Guid, key: &str) -> f64 {
    fill_paint(h, a)
        .get("transform")
        .and_then(|t| t.num(key))
        .map_or(f64::NAN, f64::from)
}

#[test]
fn dragging_inside_edit_image_pans_the_image_in_one_undo_step_and_saves() {
    let mut h = harness();
    let a = crop_image_selected(&mut h);
    let original = fill_paint(&h, a);
    click_label(&mut h, &mut Vec::new(), "Edit image");
    assert_eq!(
        h.state().tabs[0].image_edit,
        Some((a, figstudio_fig::edit::PaintSlot::Fill, 0))
    );
    let before = xy(&h, a);
    let depth = h.state().tabs[0].history.undo_len();
    gesture(&mut h, (30.0, 20.0), (42.0, 28.0), Modifiers::NONE);
    // The image moves 12 × 8 px across a 60 × 40 layer: 0.2 of its size in each axis.
    assert!((stored(&h, a, "m02") + 0.2).abs() < 1e-3);
    assert!((stored(&h, a, "m12") + 0.2).abs() < 1e-3);
    assert_eq!(xy(&h, a), before, "the layer did not move");
    assert_eq!(h.state().tabs[0].history.undo_len(), depth + 1);
    let reopened =
        figstudio_fig::Document::from_bytes(&h.state().tabs[0].doc.to_bytes().unwrap()).unwrap();
    let saved = reopened
        .node(a)
        .unwrap()
        .data
        .get("fillPaints")
        .unwrap()
        .items()[0]
        .get("transform")
        .and_then(|t| t.num("m02"))
        .map(f64::from);
    assert!(saved.is_some_and(|v| (v + 0.2).abs() < 1e-3), "{saved:?}");
    undo(&mut h);
    assert_eq!(fill_paint(&h, a), original);
}

#[test]
fn dragging_an_edit_image_corner_scales_about_the_opposite_corner_in_one_step() {
    let mut h = harness();
    let a = crop_image_selected(&mut h);
    click_label(&mut h, &mut Vec::new(), "Edit image");
    let depth = h.state().tabs[0].history.undo_len();
    // The bottom-right corner of the 60 × 40 image, dragged to twice its size.
    gesture(&mut h, (60.0, 40.0), (120.0, 80.0), Modifiers::NONE);
    // The image is 2× the layer: the layer shows half of the image in each axis, anchored at
    // the top-left, which stays put.
    assert!((stored(&h, a, "m00") - 0.5).abs() < 1e-3);
    assert!((stored(&h, a, "m11") - 0.5).abs() < 1e-3);
    assert!(stored(&h, a, "m02").abs() < 1e-3);
    assert!(stored(&h, a, "m12").abs() < 1e-3);
    assert_eq!(h.state().tabs[0].history.undo_len(), depth + 1);
}

#[test]
fn enter_starts_edit_image_and_escape_leaves_it() {
    let mut h = harness();
    let a = crop_image_selected(&mut h);
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert_eq!(
        h.state().tabs[0].image_edit,
        Some((a, figstudio_fig::edit::PaintSlot::Fill, 0))
    );
    h.key_press(Key::Escape);
    h.run_steps(2);
    assert_eq!(h.state().tabs[0].image_edit, None);
    assert_eq!(
        h.state().tabs[0].selection,
        Some(a),
        "Escape keeps the layer"
    );
}
