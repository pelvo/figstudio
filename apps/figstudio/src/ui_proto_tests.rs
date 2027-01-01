//! Boolean and mask buttons and the Prototype section on the real app.
#![expect(non_snake_case, reason = "A, B and F name the layers")]
use figstudio_fig::edit::{Action, Condition, Trigger, reactions_of};

use super::design::type_into;
use super::multi_select::layout;
use super::*;

fn click(h: &mut Harness<'_, App>, label: &str) {
    reveal(h, label);
    h.get_by_label(label).click();
    h.run_steps(3);
}

fn pick(h: &mut Harness<'_, App>, combo: &str, option: &str) {
    click(h, combo);
    h.get_by_label(option).click();
    h.run_steps(3);
}

fn select(h: &mut Harness<'_, App>, ids: &[Guid]) {
    h.state_mut().tabs[0].select_all_of(ids);
    h.run_steps(3);
}

#[test]
fn boolean_buttons_combine_and_a_mask_changes_kind_and_stops() {
    let mut h = harness();
    let (A, B, _) = layout(&mut h);
    select(&mut h, &[A, B]);
    click(&mut h, "Union selection");
    let sel = h.state().tabs[0].selection.unwrap();
    assert_eq!(
        h.state().tabs[0].doc.node(sel).unwrap().kind,
        "BOOLEAN_OPERATION"
    );
    h.state_mut().tabs[0].history.seal_coalesce();
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    select(&mut h, &[A, B]);
    click(&mut h, "Mask with the bottom layer");
    let flag = |h: &Harness<'_, App>, f: &str| h.state().tabs[0].doc.node(A).unwrap().data.flag(f);
    assert_eq!(flag(&h, "mask"), Some(true), "the bottom layer masks");
    select(&mut h, &[A]);
    pick(&mut h, "Mask type", "Outline");
    assert_eq!(flag(&h, "maskIsOutline"), Some(true));
    click(&mut h, "Stop masking");
    assert_eq!(flag(&h, "mask"), Some(false));
}

#[test]
fn interactions_are_added_and_edited_from_the_panel() {
    let mut h = harness();
    let (A, _, F) = layout(&mut h);
    select(&mut h, &[A]);
    click(&mut h, "Add interaction");
    let read = |h: &Harness<'_, App>| reactions_of(&h.state().tabs[0].doc, A).unwrap();
    assert_eq!(read(&h).len(), 1);
    assert_eq!(read(&h)[0].trigger, Trigger::OnClick);
    assert_eq!(
        read(&h)[0].actions,
        vec![Action::Navigate {
            to: F,
            transition: None
        }]
    );
    pick(&mut h, "Interaction 1 trigger", "While hovering");
    assert_eq!(read(&h)[0].trigger, Trigger::OnHover);
    pick(&mut h, "Interaction 1 animation", "Dissolve");
    assert_eq!(read(&h)[0].transition.as_deref(), Some("dissolve"));
    type_into(&mut h, "Interaction 1 duration", "500");
    assert!((read(&h)[0].duration.unwrap() - 0.5).abs() < 1e-6);
    pick(&mut h, "Interaction 1 action", "Back");
    assert_eq!(read(&h)[0].actions, vec![Action::Back]);
    // A second one keeps the first.
    click(&mut h, "Add interaction");
    assert_eq!(read(&h).len(), 2);
    assert_eq!(read(&h)[0].actions, vec![Action::Back]);
    click(&mut h, "Remove interaction 1");
    assert_eq!(read(&h).len(), 1);
    assert_eq!(
        read(&h)[0].actions,
        vec![Action::Navigate {
            to: F,
            transition: None
        }]
    );
}

#[test]
fn a_second_action_is_added_changed_and_removed_within_one_interaction() {
    let mut h = harness();
    let (A, _, F) = layout(&mut h);
    select(&mut h, &[A]);
    click(&mut h, "Add interaction");
    click(&mut h, "Add action to interaction 1");
    let read = |h: &Harness<'_, App>| reactions_of(&h.state().tabs[0].doc, A).unwrap();
    assert_eq!(
        read(&h).len(),
        1,
        "the second action joins the same interaction"
    );
    assert_eq!(
        read(&h)[0].actions,
        vec![
            Action::Navigate {
                to: F,
                transition: None
            },
            Action::Navigate {
                to: F,
                transition: None
            }
        ]
    );
    pick(&mut h, "Interaction 1 action 2 action", "Back");
    assert_eq!(
        read(&h)[0].actions,
        vec![
            Action::Navigate {
                to: F,
                transition: None
            },
            Action::Back
        ]
    );
    click(&mut h, "Remove action 2 of interaction 1");
    assert_eq!(
        read(&h)[0].actions,
        vec![Action::Navigate {
            to: F,
            transition: None
        }]
    );
}

#[test]
fn set_variable_takes_a_variable_and_a_value_from_the_panel() {
    use figstudio_fig::edit::{EditOp, VarType, VarValue};
    let mut h = harness();
    let (A, _, _) = layout(&mut h);
    let tab = &mut h.state_mut().tabs[0];
    let set = crate::editor::apply_tab_ops(
        tab,
        &[EditOp::CreateVariableCollection {
            name: "Flow".into(),
            modes: vec!["Default".into()],
        }],
        None,
        None,
    )
    .unwrap()[0];
    let show = crate::editor::apply_tab_ops(
        tab,
        &[EditOp::CreateVariable {
            collection: set,
            name: "show".into(),
            kind: VarType::Bool,
            value: VarValue::Bool(false),
        }],
        None,
        None,
    )
    .unwrap()[0];
    select(&mut h, &[A]);
    click(&mut h, "Add interaction");
    pick(&mut h, "Interaction 1 action", "Set variable");
    pick(&mut h, "Interaction 1 variable", "show");
    pick(&mut h, "Interaction 1 value", "True");
    let read = reactions_of(&h.state().tabs[0].doc, A).unwrap();
    assert_eq!(
        read[0].actions,
        vec![Action::SetVariable {
            variable: show,
            value: VarValue::Bool(true),
        }]
    );
}

#[test]
fn set_variable_mode_takes_a_collection_and_a_mode_from_the_panel() {
    use figstudio_fig::edit::EditOp;
    let mut h = harness();
    let (A, _, _) = layout(&mut h);
    let tab = &mut h.state_mut().tabs[0];
    let ids = crate::editor::apply_tab_ops(
        tab,
        &[EditOp::CreateVariableCollection {
            name: "Theme".into(),
            modes: vec!["Light".into(), "Dark".into()],
        }],
        None,
        None,
    )
    .unwrap();
    let (theme, dark) = (ids[0], ids[2]);
    select(&mut h, &[A]);
    click(&mut h, "Add interaction");
    pick(&mut h, "Interaction 1 action", "Set variable mode");
    pick(&mut h, "Interaction 1 collection", "Theme");
    pick(&mut h, "Interaction 1 mode", "Dark");
    let read = reactions_of(&h.state().tabs[0].doc, A).unwrap();
    assert_eq!(
        read[0].actions,
        vec![Action::SetVariableMode {
            collection: theme,
            mode: dark,
        }]
    );
}

#[test]
fn a_condition_is_added_and_saved_from_the_panel() {
    use figstudio_fig::edit::{EditOp, VarType, VarValue};
    let mut h = harness();
    let (A, _, F) = layout(&mut h);
    let tab = &mut h.state_mut().tabs[0];
    let set = crate::editor::apply_tab_ops(
        tab,
        &[EditOp::CreateVariableCollection {
            name: "Flow".into(),
            modes: vec!["Default".into()],
        }],
        None,
        None,
    )
    .unwrap()[0];
    let show = crate::editor::apply_tab_ops(
        tab,
        &[EditOp::CreateVariable {
            collection: set,
            name: "show".into(),
            kind: VarType::Bool,
            value: VarValue::Bool(false),
        }],
        None,
        None,
    )
    .unwrap()[0];
    select(&mut h, &[A]);
    click(&mut h, "Add interaction");
    pick(&mut h, "Interaction 1 action", "Add condition");
    let read = reactions_of(&h.state().tabs[0].doc, A).unwrap();
    assert!(
        matches!(read[0].actions.as_slice(), [Action::Conditional { condition: Condition::Compare { variable, .. }, then, .. }] if *variable == show && *then == vec![Action::Navigate { to: F, transition: None }])
    );
    pick(&mut h, "Interaction 1 Then 1 action", "Back");
    click(&mut h, "Interaction 1 add Else action");
    pick(&mut h, "Interaction 1 Else 1 action", "Close overlay");
    let read = reactions_of(&h.state().tabs[0].doc, A).unwrap();
    assert!(
        matches!(&read[0].actions[0], Action::Conditional { then, otherwise, .. }
        if then == &[Action::Back] && otherwise == &[Action::Close])
    );
    click(&mut h, "Remove Interaction 1 Else 1");
    let read = reactions_of(&h.state().tabs[0].doc, A).unwrap();
    assert!(
        matches!(&read[0].actions[0], Action::Conditional { then, otherwise, .. }
        if then == &[Action::Back] && otherwise.is_empty())
    );
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    let saved = h.state().tabs[0].doc.to_bytes().unwrap();
    let reopened = figstudio_fig::Document::from_bytes(&saved).unwrap();
    assert!(
        matches!(&reactions_of(&reopened, A).unwrap()[0].actions[0], Action::Conditional { then, otherwise, .. }
        if then == &[Action::Back] && otherwise == &[Action::Close])
    );
}

#[test]
fn dragging_a_canvas_connection_creates_one_navigation_and_undoes() {
    use egui::{Event, Key, Modifiers, PointerButton};

    let mut h = harness_fixture(FIXTURE, 1.0 / 60.0);
    let (A, B, F) = layout(&mut h);
    select(&mut h, &[A]);
    let tab = &h.state().tabs[0];
    let b = figstudio_render::node_bounds(&tab.doc, A).unwrap();
    let origin = tab.canvas_rect.unwrap().min;
    let from = tab
        .view
        .to_screen(origin, Pos2::new(b.x1 as f32, b.center().y as f32))
        + egui::vec2(18.0, 0.0);
    let frame_target = centre_of(&h, F);
    let invalid_target = centre_of(&h, B);
    let depth = tab.history.undo_len();
    let drag_to = |h: &mut Harness<'_, App>, to| {
        h.event(Event::PointerMoved(from));
        h.step();
        press(h, from, PointerButton::Primary, true);
        h.step();
        for i in 1..=6 {
            h.event(Event::PointerMoved(from + (to - from) * (i as f32 / 6.0)));
            h.step();
        }
        press(h, to, PointerButton::Primary, false);
        h.run_steps(3);
    };
    drag_to(&mut h, invalid_target);
    assert!(reactions_of(&h.state().tabs[0].doc, A).unwrap().is_empty());
    assert_eq!(h.state().tabs[0].selection, Some(A));
    drag_to(&mut h, frame_target);
    let tab = &h.state().tabs[0];
    let reactions = reactions_of(&tab.doc, A).unwrap();
    assert_eq!(
        reactions.len(),
        1,
        "dragging the handle creates a navigation reaction"
    );
    assert_eq!(reactions[0].trigger, Trigger::OnClick);
    assert_eq!(
        reactions[0].actions,
        vec![Action::Navigate {
            to: F,
            transition: None
        }]
    );
    assert_eq!(tab.history.undo_len(), depth + 1);
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(3);
    assert!(reactions_of(&h.state().tabs[0].doc, A).unwrap().is_empty());
}

#[test]
fn easing_is_saved_for_an_animated_prototype_interaction() {
    let mut h = harness();
    let (A, _, _) = layout(&mut h);
    select(&mut h, &[A]);
    click(&mut h, "Add interaction");
    assert!(!crate::ui_tests::has_label(&mut h, "Interaction 1 easing"));
    pick(&mut h, "Interaction 1 animation", "Dissolve");
    assert!(
        crate::ui_tests::has_label(&mut h, "Interaction 1 easing"),
        "animated interactions expose an easing control"
    );
    pick(&mut h, "Interaction 1 easing", "Ease in and out");
    let tab = &mut h.state_mut().tabs[0];
    let reopened = figstudio_fig::Document::from_bytes(&tab.doc.to_bytes().unwrap()).unwrap();
    let reactions = reactions_of(&reopened, A).unwrap();
    assert_eq!(reactions[0].easing.as_deref(), Some("ease_in_and_out"));
    assert_eq!(reactions[0].transition.as_deref(), Some("dissolve"));
    crate::editor::undo_tab(tab).unwrap();
    assert_eq!(reactions_of(&tab.doc, A).unwrap()[0].easing, None);
}

#[test]
fn overlay_frame_position_and_outside_click_save_and_undo() {
    let mut h = harness();
    let (_, _, frame) = layout(&mut h);
    select(&mut h, &[frame]);
    assert!(
        crate::ui_tests::has_label(&mut h, "Overlay position"),
        "frame exposes overlay position"
    );
    pick(&mut h, "Overlay position", "Top left");
    click(&mut h, "Close overlay when clicking outside");
    let tab = &mut h.state_mut().tabs[0];
    let reopened = figstudio_fig::Document::from_bytes(&tab.doc.to_bytes().unwrap()).unwrap();
    let data = &reopened.node(frame).unwrap().data;
    assert_eq!(data.text("overlayPositionType"), Some("TOP_LEFT"));
    assert_eq!(
        data.text("overlayBackgroundInteraction"),
        Some("CLOSE_ON_CLICK_OUTSIDE")
    );
    crate::editor::undo_tab(tab).unwrap();
    assert_ne!(
        tab.doc
            .node(frame)
            .unwrap()
            .data
            .text("overlayBackgroundInteraction"),
        Some("CLOSE_ON_CLICK_OUTSIDE")
    );
    assert_eq!(
        tab.doc
            .node(frame)
            .unwrap()
            .data
            .text("overlayPositionType"),
        Some("TOP_LEFT")
    );
}

#[test]
fn a_frame_starts_a_flow_and_scrolls() {
    let mut h = harness();
    let (_, _, F) = layout(&mut h);
    select(&mut h, &[F]);
    click(&mut h, "Flow starting point");
    let data = |h: &Harness<'_, App>| h.state().tabs[0].doc.node(F).unwrap().data.clone();
    assert!(data(&h).get("prototypeStartingPoint").is_some());
    pick(&mut h, "Overflow scrolling", "Vertical");
    assert_eq!(data(&h).text("scrollDirection"), Some("VERTICAL"));
}

#[test]
fn the_selection_connects_to_its_destination_on_the_canvas() {
    let mut h = harness();
    let (A, _, F) = layout(&mut h);
    crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[figstudio_fig::edit::EditOp::SetReactions {
            target: A,
            reactions: vec![figstudio_fig::edit::ReactionSpec {
                trigger: Trigger::OnClick,
                actions: vec![Action::Navigate {
                    to: F,
                    transition: None,
                }],
                transition: None,
                duration: None,
                easing: None,
            }],
        }],
        None,
        None,
    )
    .unwrap();
    select(&mut h, &[A]);
    let tab = &h.state().tabs[0];
    let origin = tab.canvas_rect.unwrap().min;
    let lines = crate::editor::proto_connections(tab, origin);
    assert_eq!(lines.len(), 1);
    let (a, z) = lines[0];
    let to_screen = |x: f64, y: f64| tab.view.to_screen(origin, Pos2::new(x as f32, y as f32));
    let (ba, bf) = (
        figstudio_render::node_bounds(&tab.doc, A).unwrap(),
        figstudio_render::node_bounds(&tab.doc, F).unwrap(),
    );
    assert_eq!(a, to_screen(ba.x1, ba.center().y));
    assert_eq!(z, to_screen(bf.x0, bf.center().y));
    // Nothing selected: nothing drawn.
    h.state_mut().tabs[0].select(None);
    let tab = &h.state().tabs[0];
    assert!(crate::editor::proto_connections(tab, origin).is_empty());
}

#[test]
fn a_change_to_interaction_is_kept_and_swap_overlay_is_offered_by_name() {
    let mut h = harness();
    let (A, _, F) = layout(&mut h);
    select(&mut h, &[A]);
    click(&mut h, "Add interaction");
    // Figma's "Change to" is stored as SWAP_STATE; the panel used to treat it as unknown.
    let tab = &mut h.state_mut().tabs[0];
    let mut r = tab
        .doc
        .node(A)
        .unwrap()
        .data
        .get("prototypeInteractions")
        .unwrap()
        .items()[0]
        .clone()
        .into_owned();
    let mut act = r.get("actions").unwrap().items()[0].clone().into_owned();
    act.set(
        "navigationType",
        figstudio_fig::Val::Enum(figstudio_fig::intern("SWAP_STATE")),
    );
    r.set("actions", figstudio_fig::Val::Arr(vec![act]));
    let mut txn = figstudio_fig::edit::Txn::new("change to");
    txn.set_field(A, "prototypeInteractions", figstudio_fig::Val::Arr(vec![r]));
    let doc = std::sync::Arc::make_mut(&mut tab.doc);
    tab.history.execute(doc, txn).unwrap();
    h.run_steps(3);
    let read = |h: &Harness<'_, App>| reactions_of(&h.state().tabs[0].doc, A).unwrap();
    assert_eq!(
        read(&h)[0].actions,
        vec![Action::ChangeTo {
            to: F,
            transition: None
        }]
    );
    assert!(
        crate::ui_tests::has_label(&mut h, "Add interaction"),
        "it can be edited"
    );
    click(&mut h, "Add interaction");
    assert_eq!(read(&h).len(), 2);
    assert_eq!(
        read(&h)[0].actions[0],
        Action::ChangeTo {
            to: F,
            transition: None
        },
        "kept as it was"
    );
    click(&mut h, "Remove interaction 2");
    pick(&mut h, "Interaction 1 action", "Swap overlay");
    assert_eq!(
        read(&h)[0].actions,
        vec![Action::Swap {
            to: F,
            transition: None
        }]
    );
}

#[test]
fn interactions_the_panel_cannot_say_are_shown_and_kept() {
    let mut h = harness();
    let (A, _, F) = layout(&mut h);
    select(&mut h, &[A]);
    click(&mut h, "Add interaction");
    // Make the stored action a conditional (Figma can; the panel cannot edit that).
    let tab = &mut h.state_mut().tabs[0];
    let mut r = tab
        .doc
        .node(A)
        .unwrap()
        .data
        .get("prototypeInteractions")
        .unwrap()
        .items()[0]
        .clone()
        .into_owned();
    let mut act = r.get("actions").unwrap().items()[0].clone().into_owned();
    act.set(
        "connectionType",
        figstudio_fig::Val::Enum(figstudio_fig::intern("CONDITIONAL")),
    );
    r.set("actions", figstudio_fig::Val::Arr(vec![act]));
    let mut txn = figstudio_fig::edit::Txn::new("two actions");
    txn.set_field(
        A,
        "prototypeInteractions",
        figstudio_fig::Val::Arr(vec![r.clone()]),
    );
    let doc = std::sync::Arc::make_mut(&mut tab.doc);
    tab.history.execute(doc, txn).unwrap();
    h.run_steps(3);
    assert!(
        !crate::ui_tests::has_label(&mut h, "Add interaction"),
        "no editing"
    );
    assert!(!crate::ui_tests::has_label(
        &mut h,
        "Drag prototype connection"
    ));
    crate::ui_tests::show_tab(&mut h, "Prototype");
    assert!(h.query_by_label_contains("cannot edit").is_some());
    let kept = h.state().tabs[0]
        .doc
        .node(A)
        .unwrap()
        .data
        .get("prototypeInteractions")
        .unwrap()
        .items()[0]
        .get("actions")
        .unwrap()
        .items()
        .len();
    assert_eq!(kept, 1);
    let _ = F;
}

#[test]
fn a_connection_to_a_frame_on_the_left_runs_between_the_facing_sides() {
    let mut h = harness();
    let (_, B, F) = layout(&mut h);
    crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[figstudio_fig::edit::EditOp::SetReactions {
            target: F,
            reactions: vec![figstudio_fig::edit::ReactionSpec {
                trigger: Trigger::OnClick,
                actions: vec![Action::Navigate {
                    to: B,
                    transition: None,
                }],
                transition: None,
                duration: None,
                easing: None,
            }],
        }],
        None,
        None,
    )
    .unwrap();
    select(&mut h, &[F]);
    let tab = &h.state().tabs[0];
    let origin = tab.canvas_rect.unwrap().min;
    let (a, z) = crate::editor::proto_connections(tab, origin)[0];
    let to_screen = |x: f64| tab.view.to_screen(origin, Pos2::new(x as f32, 0.0)).x;
    let (bf, bb) = (
        figstudio_render::node_bounds(&tab.doc, F).unwrap(),
        figstudio_render::node_bounds(&tab.doc, B).unwrap(),
    );
    assert_eq!((a.x, z.x), (to_screen(bf.x0), to_screen(bb.x1)));
}

#[test]
fn a_layer_in_a_group_has_no_scroll_position_but_one_in_a_frame_does() {
    let mut h = harness();
    let (A, B, F) = layout(&mut h);
    let child = h.state().tabs[0].doc.children(F)[0];
    select(&mut h, &[child]);
    assert!(
        crate::ui_tests::has_label(&mut h, "Position when scrolling"),
        "in a frame"
    );
    let group = crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[figstudio_fig::edit::EditOp::Group {
            targets: vec![A, B],
            name: None,
        }],
        None,
        None,
    )
    .unwrap()[0];
    assert!(h.state().tabs[0].doc.node(group).is_some());
    select(&mut h, &[A]);
    assert!(
        !crate::ui_tests::has_label(&mut h, "Position when scrolling"),
        "in a group"
    );
}

#[test]
fn a_group_offers_no_frame_settings() {
    let mut h = harness();
    let (A, B, F) = layout(&mut h);
    let group = crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[figstudio_fig::edit::EditOp::Group {
            targets: vec![A, B],
            name: None,
        }],
        None,
        None,
    )
    .unwrap()[0];
    select(&mut h, &[group]);
    for frame_only in ["Clip content", "Add auto layout", "Overflow scrolling"] {
        assert!(
            !crate::ui_tests::has_label(&mut h, frame_only),
            "{frame_only} on a group"
        );
    }
    // A frame has them.
    select(&mut h, &[F]);
    for frame_only in ["Clip content", "Add auto layout", "Overflow scrolling"] {
        assert!(
            crate::ui_tests::has_label(&mut h, frame_only),
            "{frame_only} on a frame"
        );
    }
}

#[test]
fn a_number_condition_offers_every_operator_and_a_switch_to_a_flag_resets_an_ordering_one() {
    use figstudio_fig::edit::{Comparison, EditOp, VarType, VarValue};
    let mut h = harness();
    let (A, _, F) = layout(&mut h);
    let tab = &mut h.state_mut().tabs[0];
    let set = crate::editor::apply_tab_ops(
        tab,
        &[EditOp::CreateVariableCollection {
            name: "Flow".into(),
            modes: vec!["Default".into()],
        }],
        None,
        None,
    )
    .unwrap()[0];
    let count = crate::editor::apply_tab_ops(
        tab,
        &[EditOp::CreateVariable {
            collection: set,
            name: "count".into(),
            kind: VarType::Number,
            value: VarValue::Number(0.0),
        }],
        None,
        None,
    )
    .unwrap()[0];
    let show = crate::editor::apply_tab_ops(
        tab,
        &[EditOp::CreateVariable {
            collection: set,
            name: "show".into(),
            kind: VarType::Bool,
            value: VarValue::Bool(false),
        }],
        None,
        None,
    )
    .unwrap()[0];
    select(&mut h, &[A]);
    click(&mut h, "Add interaction");
    pick(&mut h, "Interaction 1 action", "Add condition");
    click(&mut h, "Interaction 1 operator");
    for label in [
        "Equals",
        "Does not equal",
        "Is less than",
        "Is less than or equal to",
        "Is greater than",
        "Is greater than or equal to",
    ] {
        assert!(
            h.query_by_label(label).is_some(),
            "{label} is offered for a number"
        );
    }
    h.get_by_label("Is less than or equal to").click();
    h.run_steps(3);
    let read = reactions_of(&h.state().tabs[0].doc, A).unwrap();
    assert!(
        matches!(read[0].actions.as_slice(), [Action::Conditional { condition: Condition::Compare { variable, comparison: Comparison::LessOrEqual, .. }, then, .. }] if *variable == count && *then == vec![Action::Navigate { to: F, transition: None }])
    );
    pick(&mut h, "Interaction 1 variable", "show");
    let read = reactions_of(&h.state().tabs[0].doc, A).unwrap();
    assert!(
        matches!(read[0].actions.as_slice(), [Action::Conditional { condition: Condition::Compare { variable, comparison: Comparison::Equals, .. }, .. }] if *variable == show),
        "a flag cannot be ordered, so the operator falls back to Equals"
    );
}

#[test]
fn a_flag_condition_offers_only_equality_operators() {
    use figstudio_fig::edit::{Comparison, EditOp, VarType, VarValue};
    let mut h = harness();
    let (A, _, _) = layout(&mut h);
    let tab = &mut h.state_mut().tabs[0];
    let set = crate::editor::apply_tab_ops(
        tab,
        &[EditOp::CreateVariableCollection {
            name: "Flow".into(),
            modes: vec!["Default".into()],
        }],
        None,
        None,
    )
    .unwrap()[0];
    crate::editor::apply_tab_ops(
        tab,
        &[EditOp::CreateVariable {
            collection: set,
            name: "show".into(),
            kind: VarType::Bool,
            value: VarValue::Bool(false),
        }],
        None,
        None,
    )
    .unwrap();
    select(&mut h, &[A]);
    click(&mut h, "Add interaction");
    pick(&mut h, "Interaction 1 action", "Add condition");
    click(&mut h, "Interaction 1 operator");
    assert!(h.query_by_label("Is less than").is_none());
    assert!(h.query_by_label("Is greater than or equal to").is_none());
    h.get_by_label("Does not equal").click();
    h.run_steps(3);
    let read = reactions_of(&h.state().tabs[0].doc, A).unwrap();
    assert!(matches!(
        read[0].actions.as_slice(),
        [Action::Conditional {
            condition: Condition::Compare {
                comparison: Comparison::NotEquals,
                ..
            },
            ..
        }]
    ));
}

#[test]
fn an_action_gets_its_own_transition_among_several_actions_from_the_panel() {
    let mut h = harness();
    let (A, _, _) = layout(&mut h);
    select(&mut h, &[A]);
    click(&mut h, "Add interaction");
    click(&mut h, "Add action to interaction 1");
    let read = |h: &Harness<'_, App>| reactions_of(&h.state().tabs[0].doc, A).unwrap();
    pick(&mut h, "Interaction 1 action 2 transition", "Dissolve");
    let own = |h: &Harness<'_, App>| {
        read(h)[0].actions[1]
            .transition()
            .and_then(|t| t.transition.clone())
    };
    assert_eq!(own(&h).as_deref(), Some("dissolve"));
    assert_eq!(
        read(&h)[0].transition.as_deref(),
        Some("instant"),
        "the interaction keeps its own transition"
    );
    assert_eq!(read(&h)[0].actions[0].transition(), None);
    pick(
        &mut h,
        "Interaction 1 action 2 transition",
        "Same as interaction",
    );
    assert_eq!(read(&h)[0].actions[1].transition(), None);
}

#[test]
fn a_condition_combines_comparisons_with_and_or_and_not_from_the_panel() {
    use figstudio_fig::edit::{Comparison, Condition, EditOp, VarType, VarValue};
    let mut h = harness();
    let (A, _, _) = layout(&mut h);
    let tab = &mut h.state_mut().tabs[0];
    let set = crate::editor::apply_tab_ops(
        tab,
        &[EditOp::CreateVariableCollection {
            name: "Flow".into(),
            modes: vec!["Default".into()],
        }],
        None,
        None,
    )
    .unwrap()[0];
    let mut bool_variable = |name: &str| {
        crate::editor::apply_tab_ops(
            tab,
            &[EditOp::CreateVariable {
                collection: set,
                name: name.into(),
                kind: VarType::Bool,
                value: VarValue::Bool(false),
            }],
            None,
            None,
        )
        .unwrap()[0]
    };
    let show = bool_variable("show");
    let other = bool_variable("other");
    let condition = |h: &Harness<'_, App>| match &reactions_of(&h.state().tabs[0].doc, A).unwrap()
        [0]
    .actions[0]
    {
        Action::Conditional { condition, .. } => condition.clone(),
        other => panic!("not a conditional: {other:?}"),
    };
    let is_false = |variable| Condition::Compare {
        variable,
        comparison: Comparison::Equals,
        value: VarValue::Bool(false),
    };
    select(&mut h, &[A]);
    click(&mut h, "Add interaction");
    pick(&mut h, "Interaction 1 action", "Add condition");
    let Condition::Compare {
        variable: first, ..
    } = condition(&h)
    else {
        panic!("a single comparison first");
    };
    let (second, second_name) = if first == show {
        (other, "other")
    } else {
        (show, "show")
    };
    // Combine it with a comparison of the other variable: first AND second.
    click(&mut h, "Interaction 1 add condition");
    pick(&mut h, "Interaction 1 condition 2 variable", second_name);
    let both = Condition::And {
        and: vec![is_false(first), is_false(second)],
    };
    assert_eq!(condition(&h), both);
    pick(&mut h, "Interaction 1 combinator", "Any of");
    let either = Condition::Or {
        or: vec![is_false(first), is_false(second)],
    };
    assert_eq!(condition(&h), either);
    click(&mut h, "Interaction 1 not");
    assert_eq!(
        condition(&h),
        Condition::Not {
            not: Box::new(either.clone())
        }
    );
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(condition(&h), either, "undo takes back the not");
}
