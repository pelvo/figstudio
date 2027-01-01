//! Editing from the Layers panel on the real app: Cmd and Shift selection, double-click to
//! rename, the eye and lock buttons, and dragging a row into a frame.
#![expect(non_snake_case, reason = "A, B and F name the layers")]
use egui::{Event, Key, Modifiers, PointerButton};
use egui_kittest::kittest::NodeT;

use super::multi_select::layout;
use super::*;

/// The centre of the panel control whose automation id is `author`.
fn at(h: &Harness<'_, App>, author: &str) -> Pos2 {
    let node = h
        .root()
        .children_recursive()
        .map(|n| n.accesskit_node())
        .find(|a| a.data().author_id() == Some(author))
        .unwrap_or_else(|| panic!("no control {author}"));
    let b = node.bounding_box().expect("bounds");
    Pos2::new(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32)
}

/// Clicks the control `author` with `modifiers` held.
fn click_on(h: &mut Harness<'_, App>, author: &str, modifiers: Modifiers) {
    let pos = at(h, author);
    h.event(Event::ModifiersChanged(modifiers));
    h.event(Event::PointerMoved(pos));
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        });
    }
    h.run_steps(1);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(1);
}

fn row(id: Guid) -> String {
    format!("layers.{id}")
}

#[test]
fn cmd_click_adds_a_row_and_shift_click_selects_the_rows_between() {
    let mut h = harness();
    let (A, B, F) = layout(&mut h);
    // Listed front first: F, B, A.
    click_on(&mut h, &row(A), Modifiers::NONE);
    click_on(&mut h, &row(F), Modifiers::COMMAND);
    let mut sel = h.state().tabs[0].selected();
    sel.sort();
    let mut want = vec![A, F];
    want.sort();
    assert_eq!(sel, want);
    click_on(&mut h, &row(A), Modifiers::NONE);
    click_on(&mut h, &row(F), Modifiers::SHIFT);
    let sel = h.state().tabs[0].selected();
    assert_eq!(sel[0], A, "the anchor stays primary");
    let mut sel = sel;
    sel.sort();
    let mut want = vec![A, B, F];
    want.sort();
    assert_eq!(sel, want, "the rows between are selected");
}

#[test]
fn double_click_renames_and_escape_keeps_the_name() {
    // Real frame times: egui's double-click window is 0.3 s.
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    let (A, _, _) = layout(&mut h);
    let name = |h: &Harness<'_, App>| h.state().tabs[0].doc.node(A).unwrap().name.clone();
    let before = name(&h);
    let double = |h: &mut Harness<'_, App>| {
        let pos = at(h, &row(A));
        super::text_select::double_click(h, &mut Vec::new(), pos);
        h.run_steps(2);
    };
    let key = |h: &mut Harness<'_, App>, key: Key| {
        h.event(Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        h.run_steps(2);
    };
    double(&mut h);
    assert!(
        h.query_by_label("Rename layer").is_some(),
        "a double-click opens the name field"
    );
    h.event(Event::Key {
        key: Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    });
    h.event(Event::Text("Hero".into()));
    h.run_steps(1);
    key(&mut h, Key::Escape);
    assert_eq!(name(&h), before, "Escape keeps the old name");
    double(&mut h);
    h.event(Event::Key {
        key: Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    });
    h.event(Event::Text("Hero".into()));
    h.run_steps(1);
    key(&mut h, Key::Enter);
    assert_eq!(name(&h), "Hero");
}

#[test]
fn the_eye_and_lock_buttons_hide_and_lock_one_layer() {
    let mut h = harness();
    let (A, _, _) = layout(&mut h);
    let flag = |h: &Harness<'_, App>, f: &str| h.state().tabs[0].doc.node(A).unwrap().data.flag(f);
    // The buttons show while the row is hovered.
    let pos = at(&h, &row(A));
    h.event(Event::PointerMoved(pos));
    h.run_steps(2);
    click_on(&mut h, &format!("layers.{A}.visible"), Modifiers::NONE);
    assert_eq!(flag(&h, "visible"), Some(false));
    // Hidden, the eye stays without hovering.
    h.event(Event::PointerMoved(Pos2::new(5.0, 5.0)));
    h.run_steps(2);
    click_on(&mut h, &format!("layers.{A}.visible"), Modifiers::NONE);
    assert_eq!(flag(&h, "visible"), Some(true));
    h.event(Event::PointerMoved(pos));
    h.run_steps(2);
    click_on(&mut h, &format!("layers.{A}.lock"), Modifiers::NONE);
    assert_eq!(flag(&h, "locked"), Some(true));
}

#[test]
fn dragging_a_row_onto_a_frame_moves_the_layer_into_it_in_place() {
    let mut h = harness();
    let (A, _, F) = layout(&mut h);
    let before = figstudio_render::node_bounds(&h.state().tabs[0].doc, A).unwrap();
    let (from, to) = (at(&h, &row(A)), at(&h, &row(F)));
    h.event(Event::PointerMoved(from));
    h.run_steps(1);
    h.event(Event::PointerButton {
        pos: from,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(1);
    for i in 1..=6 {
        h.event(Event::PointerMoved(from + (to - from) * (i as f32 / 6.0)));
        h.run_steps(1);
    }
    h.event(Event::PointerButton {
        pos: to,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(2);
    let tab = &h.state().tabs[0];
    assert_eq!(tab.doc.node(A).unwrap().parent, Some(F));
    assert_eq!(
        tab.doc.children(F).last(),
        Some(&A),
        "at the top of the frame"
    );
    assert_eq!(
        figstudio_render::node_bounds(&tab.doc, A).unwrap(),
        before,
        "in place"
    );
    assert_eq!(tab.selection, Some(A));
}

#[test]
fn holding_a_layer_drag_near_the_bottom_scrolls_the_list() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    layout(&mut h);
    let tab = &mut h.state_mut().tabs[0];
    let page = tab.page;
    let shapes: Vec<_> = (0..28)
        .map(|n| figstudio_fig::edit::EditOp::CreateShape {
            id: None,
            kind: "RECTANGLE".into(),
            parent: page,
            name: Some(format!("Layer {n}")),
            x: 0.0,
            y: 0.0,
            width: 30.0,
            height: 20.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        })
        .collect();
    let ids = crate::editor::apply_tab_ops(tab, &shapes, None, None).unwrap();
    let revision = tab.doc.revision;
    h.run_steps(4);
    let from = at(&h, &row(ids[27]));
    let tracked = row(ids[20]);
    let before = at(&h, &tracked).y;
    let edge = Pos2::new(from.x, SIZE.y - 52.0);
    h.event(Event::PointerMoved(from));
    h.step();
    press(&h, from, PointerButton::Primary, true);
    h.step();
    h.event(Event::PointerMoved(edge));
    h.run_steps(24);
    let after = at(&h, &tracked).y;
    assert!(after < before - 10.0, "drag should scroll the list");
    let top = Pos2::new(from.x, from.y - 8.0);
    h.event(Event::PointerMoved(top));
    h.run_steps(24);
    assert!(
        at(&h, &tracked).y > after + 10.0,
        "drag at the top should scroll back"
    );
    assert_eq!(h.state().tabs[0].doc.revision, revision);
    let outside = Pos2::new(from.x + 400.0, edge.y);
    h.event(Event::PointerMoved(outside));
    h.step();
    press(&h, outside, PointerButton::Primary, false);
    h.run_steps(3);
    assert_eq!(
        h.state().tabs[0].doc.revision,
        revision,
        "release outside the list cancels the drop"
    );
}

#[test]
fn hovering_a_dragged_row_over_a_closed_frame_opens_the_frame() {
    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    let (A, _, F) = layout(&mut h);
    h.state_mut().tabs[0].expanded.remove(&F);
    h.run_steps(3);
    let revision = h.state().tabs[0].doc.revision;
    let from = at(&h, &row(A));
    let to = at(&h, &row(F));
    h.event(Event::PointerMoved(from));
    h.step();
    press(&h, from, PointerButton::Primary, true);
    h.step();
    h.event(Event::PointerMoved(to));
    h.run_steps(10);
    assert!(
        !h.state().tabs[0].expanded.contains(&F),
        "a quick pass leaves the frame closed"
    );
    h.event(Event::PointerMoved(from));
    h.step();
    h.event(Event::PointerMoved(to));
    h.run_steps(25);
    assert!(
        !h.state().tabs[0].expanded.contains(&F),
        "leaving the target resets the hover timer"
    );
    h.run_steps(12);
    assert!(
        h.state().tabs[0].expanded.contains(&F),
        "a sustained drag hover opens the frame"
    );
    assert_eq!(h.state().tabs[0].doc.revision, revision);
    press(&h, to, PointerButton::Primary, false);
    h.run_steps(2);
    let tab = &mut h.state_mut().tabs[0];
    assert_eq!(tab.doc.node(A).unwrap().parent, Some(F));
    crate::editor::undo_tab(tab).unwrap();
    assert_eq!(tab.doc.node(A).unwrap().parent, Some(tab.page));
}

#[test]
fn dragging_filtered_rows_keeps_the_unmatched_siblings_in_the_tree() {
    use figstudio_fig::edit::EditOp;

    let mut h = harness();
    let (A, B, F) = layout(&mut h);
    let tab = &mut h.state_mut().tabs[0];
    let page = tab.page;
    crate::editor::apply_tab_ops(
        tab,
        &[
            EditOp::Rename {
                target: A,
                name: "Match A".into(),
            },
            EditOp::Rename {
                target: B,
                name: "Match B".into(),
            },
            EditOp::Reparent {
                target: F,
                new_parent: page,
                index: Some(1),
                keep_position: false,
            },
        ],
        None,
        None,
    )
    .unwrap();
    assert_eq!(tab.doc.children(page), &[A, F, B]);
    h.run_steps(2);
    h.get_by_label("Filter layers").click();
    h.run_steps(2);
    h.event(Event::Text("Match".into()));
    h.run_steps(3);
    assert_eq!(h.state().layer_filter, "Match");
    let unmatched = row(F);
    assert!(
        !h.root()
            .children_recursive()
            .any(|n| n.accesskit_node().data().author_id() == Some(unmatched.as_str())),
        "the unmatched sibling is hidden in Layers"
    );
    let from = at(&h, &row(A));
    let to = at(&h, &row(B)) - egui::vec2(0.0, 6.0);
    h.event(Event::PointerMoved(from));
    h.step();
    press(&h, from, PointerButton::Primary, true);
    h.step();
    for step in 1..=6 {
        h.event(Event::PointerMoved(
            from + (to - from) * (step as f32 / 6.0),
        ));
        h.step();
    }
    press(&h, to, PointerButton::Primary, false);
    h.run_steps(3);
    let tab = &mut h.state_mut().tabs[0];
    assert_eq!(
        tab.doc.children(page),
        &[F, B, A],
        "filtered drop reorders using the full sibling list"
    );
    crate::editor::undo_tab(tab).unwrap();
    assert_eq!(tab.doc.children(page), &[A, F, B]);
}

#[test]
fn the_tree_lists_the_frontmost_layer_first() {
    let mut h = harness();
    // Made in this order, so F is in front of B, which is in front of A.
    let (A, B, F) = layout(&mut h);
    let y = |h: &Harness<'_, App>, id: Guid| at(h, &row(id)).y;
    assert!(y(&h, F) < y(&h, B) && y(&h, B) < y(&h, A), "front first");
    // Dropping A just above F (in the list) brings it to the front.
    let page = h.state().tabs[0].page;
    let ops = crate::layers_edit::drop_ops(
        &h.state().tabs[0].doc,
        &[A],
        crate::layers_edit::Drop::Above(F),
        &|_| false,
    );
    crate::editor::apply_tab_ops(&mut h.state_mut().tabs[0], &ops, None, None).unwrap();
    h.run_steps(2);
    assert_eq!(h.state().tabs[0].doc.children(page).last(), Some(&A));
    assert!(y(&h, A) < y(&h, F), "and to the top of the list");
}
