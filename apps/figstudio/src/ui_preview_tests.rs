//! Prototype Preview driven through the app: keys, clicks on links, Back and Esc.
#[path = "../../../crates/render/tests/common/prototype.rs"]
mod proto;

use std::sync::Arc;

use egui::{Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use super::{harness, step};
use crate::App;
use crate::ui_tests::pick::click;
use proto::{BACK, FIRST, LINK, SECOND};

fn previewing() -> Harness<'static, App> {
    let mut h = harness();
    h.state_mut().tabs[0].doc = Arc::new(proto::prototype_doc());
    h.run_steps(4);
    h
}

fn screen(h: &Harness<'_, App>) -> Option<figstudio_fig::Guid> {
    h.state().tabs[0]
        .preview
        .as_ref()
        .map(|p| p.player.screen())
}

#[test]
fn preview_follows_links_goes_back_and_esc_returns_to_the_canvas() {
    let mut h = previewing();
    let canvas_view = h.state().tabs[0].view;
    h.key_press_modifiers(Modifiers::SHIFT, Key::Space);
    h.run_steps(4);
    assert_eq!(screen(&h), Some(FIRST), "⇧Space starts at the flow");
    let tab = &h.state().tabs[0];
    assert_eq!(tab.root(), FIRST);
    assert!(
        !tab.tile_requests.is_empty() && tab.tile_requests.iter().all(|k| k.page == FIRST),
        "the tiles draw the screen alone"
    );
    let _ = h.get_by_label("Close");

    let link = super::centre_of(&h, LINK);
    click(&mut h, link, Modifiers::NONE);
    assert_eq!(screen(&h), Some(SECOND), "a click on the link navigates");

    let corner = h.state().tabs[0].canvas_rect.unwrap().left_top() + egui::vec2(4.0, 4.0);
    click(&mut h, corner, Modifiers::NONE);
    assert_eq!(screen(&h), Some(SECOND), "a click on no link stays");
    assert!(
        h.state().tabs[0].preview.as_ref().unwrap().missed.is_some(),
        "and flashes the links"
    );

    let back = super::centre_of(&h, BACK);
    click(&mut h, back, Modifiers::NONE);
    assert_eq!(screen(&h), Some(FIRST), "the Back link goes back");

    click(&mut h, link, Modifiers::NONE);
    h.key_press(Key::Backspace);
    h.run_steps(2);
    assert_eq!(screen(&h), Some(FIRST), "Backspace goes back too");

    h.key_press(Key::Escape);
    h.run_steps(2);
    let tab = &h.state().tabs[0];
    assert_eq!(screen(&h), None, "Esc stops the preview");
    assert_eq!(tab.view, canvas_view, "the canvas view comes back");
    step(&mut h, &mut Vec::new());
}

#[test]
fn preview_starts_at_the_selected_screen_and_the_menu_toggles_it() {
    let mut h = previewing();
    h.state_mut().tabs[0].select(Some(BACK));
    let ctx = h.ctx.clone();
    h.state_mut().apply(crate::menu::Action::Preview, &ctx);
    h.run_steps(2);
    assert_eq!(screen(&h), Some(SECOND));
    assert_eq!(
        h.state().tabs[0].selection,
        None,
        "nothing is selected while previewing"
    );
    h.state_mut().apply(crate::menu::Action::Preview, &ctx);
    assert_eq!(screen(&h), None);
}

#[test]
fn esc_restores_the_canvas_after_preview_crossed_pages() {
    use figstudio_fig::{Guid, Node, Val};
    let mut h = previewing();
    let original_page = h.state().tabs[0].page;
    let original_view = h.state().tabs[0].view;
    let other_page = Guid(99, 100);
    let mut doc = proto::prototype_doc();
    let mut nodes = doc.nodes.clone();
    nodes.push(
        Node::from_data(proto::fields(&[
            ("guid", other_page.to_val()),
            ("type", proto::name("CANVAS")),
            ("name", Val::Str("Other page".into())),
            (
                "parentIndex",
                proto::fields(&[
                    ("guid", doc.root.unwrap().to_val()),
                    ("position", Val::Str("b".into())),
                ]),
            ),
        ]))
        .unwrap(),
    );
    let target = nodes.iter_mut().find(|n| n.id == SECOND).unwrap();
    target.data.set(
        "parentIndex",
        proto::fields(&[
            ("guid", other_page.to_val()),
            ("position", Val::Str("a".into())),
        ]),
    );
    *target = Node::from_data(target.data.clone()).unwrap();
    doc.set_nodes(nodes).unwrap();
    h.state_mut().tabs[0].doc = Arc::new(doc);
    h.key_press_modifiers(Modifiers::SHIFT, Key::Space);
    h.run_steps(4);
    assert_eq!(screen(&h), Some(FIRST));
    let link = super::centre_of(&h, LINK);
    click(&mut h, link, Modifiers::NONE);
    assert_eq!(screen(&h), Some(SECOND));
    assert_eq!(h.state().tabs[0].page, other_page);
    h.key_press(Key::Escape);
    h.run_steps(2);
    let tab = &h.state().tabs[0];
    assert_eq!(screen(&h), None);
    assert_eq!(
        (tab.page, tab.view),
        (original_page, original_view),
        "Esc restores the canvas we entered Preview from"
    );
}

#[test]
fn scaling_sizes_the_screen_as_figma_does() {
    use crate::preview::{Scaling, view_for};
    let screen = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(400.0, 1000.0));
    let window = egui::vec2(800.0, 500.0);
    let at = |s| {
        let v = view_for(screen, window, s);
        (v.zoom, v.to_screen(egui::Pos2::ZERO, screen.min))
    };
    // Figma's Fit keeps 48 points at the sides and 60 at the top and bottom.
    assert_eq!(
        at(Scaling::Fit),
        (0.38, egui::pos2(324.0, 60.0)),
        "whole screen inside the margins, centred"
    );
    assert_eq!(
        at(Scaling::FitWidth),
        (1.0, egui::pos2(200.0, 0.0)),
        "a screen narrower than the window is not enlarged"
    );
    let small = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 50.0));
    assert_eq!(
        view_for(small, window, Scaling::Fit).zoom,
        1.0,
        "Fit only scales down, as Figma's"
    );
    assert_eq!(at(Scaling::Fill), (2.0, egui::pos2(0.0, 0.0)));
    assert_eq!(
        at(Scaling::ActualSize),
        (1.0, egui::pos2(200.0, 0.0)),
        "1:1, centred across"
    );
}

#[test]
fn arrows_step_through_the_page_frames_and_present_hides_the_editor() {
    // Real frame times, so the panels slide away over several frames as they do on screen.
    let mut h = super::harness_fixture(super::FIXTURE, 1.0 / 60.0);
    h.state_mut().tabs[0].doc = Arc::new(proto::prototype_doc());
    h.run_steps(4);
    let ctx = h.ctx.clone();
    h.state_mut().apply(crate::menu::Action::Present, &ctx);
    h.run_steps(60);
    let tab = &h.state().tabs[0];
    assert!(tab.preview.as_ref().is_some_and(|p| p.present));
    let canvas = tab.canvas_rect.unwrap();
    assert!(
        canvas.width() >= super::SIZE.x - 1.0,
        "Present fills the window: {canvas:?}"
    );
    assert_eq!(screen(&h), Some(FIRST));
    let b = figstudio_render::node_bounds(&tab.doc, FIRST).unwrap();
    let first = egui::Rect::from_min_max(
        egui::pos2(b.x0 as f32, b.y0 as f32),
        egui::pos2(b.x1 as f32, b.y1 as f32),
    );
    assert_eq!(
        tab.view,
        crate::preview::view_for(first, canvas.size(), crate::preview::Scaling::Fit),
        "fitted to the canvas Present ends up with, after the panels are gone"
    );
    h.key_press(Key::ArrowRight);
    h.run_steps(2);
    assert_eq!(screen(&h), Some(SECOND), "→ is the next frame");
    h.key_press(Key::ArrowRight);
    h.run_steps(2);
    assert_eq!(screen(&h), Some(SECOND), "the last frame stays");
    h.key_press(Key::ArrowLeft);
    h.run_steps(2);
    assert_eq!(screen(&h), Some(FIRST), "← is the previous frame");
    h.key_press(Key::Escape);
    h.run_steps(4);
    assert_eq!(screen(&h), None);
    assert!(
        h.state().tabs[0].canvas_rect.unwrap().width() < super::SIZE.x - 100.0,
        "the editor is back"
    );
}

#[test]
fn arrows_work_after_a_text_field_had_the_keys() {
    let mut h = previewing();
    // As after the link dialog: a field it closed still holds the keyboard.
    h.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("closed-field")));
    h.key_press_modifiers(Modifiers::SHIFT, Key::Space);
    h.run_steps(4);
    assert_eq!(screen(&h), Some(FIRST));
    h.key_press(Key::ArrowRight);
    h.run_steps(2);
    assert_eq!(
        screen(&h),
        Some(SECOND),
        "→ steps even though a field had the keys"
    );
}

#[test]
fn hovering_a_button_shows_its_hover_variant_and_leaving_restores_it() {
    let mut h = harness();
    h.state_mut().tabs[0].doc = Arc::new(proto::hover_doc());
    h.run_steps(4);
    let ctx = h.ctx.clone();
    h.state_mut().apply(crate::menu::Action::Preview, &ctx);
    h.run_steps(4);
    let own = h.state().tabs[0].doc.instance;
    assert_eq!(h.state().tabs[0].tile_doc(), own);
    super::wait(&mut h, &mut Vec::new(), "the screen's tiles", |a| {
        a.tabs[0]
            .preview
            .as_ref()
            .is_some_and(|p| p.complete.contains_key(&crate::tab::LayerId::Screen))
    });
    let button = super::centre_of(&h, proto::BUTTON);
    h.event(egui::Event::PointerMoved(button));
    h.run_steps(2);
    let tab = &h.state().tabs[0];
    assert_eq!(
        tab.prototype_state().swaps.get(&vec![proto::BUTTON]),
        Some(&proto::HOVERED),
        "hovered: the button shows its hover variant"
    );
    assert_ne!(tab.tile_doc(), own, "the tiles draw the hover state");
    assert_eq!(
        tab.preview
            .as_ref()
            .and_then(|p| p.complete.get(&crate::tab::LayerId::Screen).copied()),
        Some(own),
        "the last complete state's tiles stay underneath until the hover state's arrive"
    );
    let away = tab.canvas_rect.unwrap().left_top() + egui::vec2(4.0, 4.0);
    h.event(egui::Event::PointerMoved(away));
    h.run_steps(2);
    assert!(
        h.state().tabs[0].prototype_state().swaps.is_empty(),
        "left: back to the default"
    );
    assert_eq!(
        h.state().tabs[0].tile_doc(),
        own,
        "and the document's own tiles"
    );
}

#[test]
fn the_canvas_has_a_present_button_and_a_menu_with_preview() {
    let mut h = previewing();
    h.get_by_label("Present").click();
    h.run_steps(4);
    assert!(
        h.state().tabs[0]
            .preview
            .as_ref()
            .is_some_and(|p| p.present),
        "the play button starts Present"
    );
    h.key_press(Key::Escape);
    h.run_steps(4);
    h.get_by_label("Prototype options").click();
    h.run_steps(2);
    h.get_by_label_contains("Preview").click();
    h.run_steps(4);
    assert!(
        h.state().tabs[0]
            .preview
            .as_ref()
            .is_some_and(|p| !p.present),
        "the menu's Preview starts Preview"
    );
}

#[test]
fn the_wheel_scrolls_a_scrolling_frame_and_never_moves_the_screen_off_the_window() {
    let mut h = harness();
    h.state_mut().tabs[0].doc = Arc::new(proto::scroll_proto_doc());
    h.run_steps(4);
    let ctx = h.ctx.clone();
    h.state_mut().apply(crate::menu::Action::Preview, &ctx);
    h.run_steps(4);
    let wheel = |h: &mut Harness<'static, App>, at: egui::Pos2| {
        h.event(egui::Event::PointerMoved(at));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -10.0),
            modifiers: Modifiers::NONE,
            phase: egui::TouchPhase::Move,
        });
        h.run_steps(3);
    };
    let frame = super::centre_of(&h, proto::SCROLLER);
    let pan = h.state().tabs[0].view.pan;
    wheel(&mut h, frame);
    let tab = &h.state().tabs[0];
    let scrolled = tab
        .prototype_state()
        .scrolls
        .get(&vec![proto::SCROLLER])
        .copied();
    assert!(
        scrolled.is_some_and(|(_, y)| y > 0),
        "the frame scrolled: {scrolled:?}"
    );
    assert_eq!(tab.view.pan, pan, "and the view did not pan");
    h.run_steps(30);
    assert!(
        h.state().tabs[0]
            .preview
            .as_ref()
            .is_some_and(|p| p.stale_since.is_none()),
        "the links were read again once the scroll paused"
    );
    for _ in 0..40 {
        wheel(&mut h, frame);
    }
    let tab = &h.state().tabs[0];
    assert_eq!(
        tab.prototype_state()
            .scrolls
            .get(&vec![proto::SCROLLER])
            .copied(),
        Some((0, 80)),
        "scrolled to the end of its content"
    );
    assert_eq!(
        tab.view.pan, pan,
        "past the end the screen does not move off the window"
    );
    let corner = tab.canvas_rect.unwrap().left_top() + egui::vec2(8.0, 8.0);
    wheel(&mut h, corner);
    assert_eq!(
        h.state().tabs[0].view.pan,
        pan,
        "a screen that fits the window stays put, as in Figma's Present"
    );
}

#[test]
fn present_controls_fade_out_while_the_pointer_rests_and_come_back_when_it_moves() {
    let mut h = super::harness_fixture(super::FIXTURE, 1.0 / 60.0);
    h.state_mut().tabs[0].doc = Arc::new(proto::prototype_doc());
    h.run_steps(4);
    let ctx = h.ctx.clone();
    h.state_mut().apply(crate::menu::Action::Present, &ctx);
    h.run_steps(30);
    assert!(
        h.query_by_label("Next frame").is_some(),
        "the controls show at first"
    );
    h.run_steps(200);
    assert!(
        h.query_by_label("Next frame").is_none(),
        "after the pointer rested for over 2 s they are gone"
    );
    h.event(egui::Event::PointerMoved(egui::pos2(300.0, 300.0)));
    h.run_steps(30);
    assert!(
        h.query_by_label("Next frame").is_some(),
        "moving the pointer brings them back"
    );
}

#[test]
fn preview_counts_unsupported_interactions_in_the_warning_chip_and_present_hides_it() {
    let mut h = previewing();
    h.state_mut().tabs[0].select(Some(BACK));
    let ctx = h.ctx.clone();
    h.state_mut().apply(crate::menu::Action::Preview, &ctx);
    h.run_steps(4);
    assert_eq!(screen(&h), Some(SECOND), "the screen with a hover overlay");
    assert!(
        h.query_by_label_contains("1 interaction not supported")
            .is_some(),
        "Preview names what it does not play"
    );
    h.state_mut().apply(crate::menu::Action::Present, &ctx);
    h.run_steps(4);
    assert!(
        h.query_by_label_contains("not supported").is_none(),
        "Present shows the screen alone"
    );
}

#[test]
fn scrolling_moves_the_frames_layer_and_re_renders_nothing() {
    let mut h = harness();
    h.state_mut().tabs[0].doc = Arc::new(proto::scroll_proto_doc());
    h.run_steps(4);
    let ctx = h.ctx.clone();
    h.state_mut().apply(crate::menu::Action::Preview, &ctx);
    h.run_steps(4);
    let layers = |h: &Harness<'static, App>| h.state().tabs[0].draw_layers();
    let before = layers(&h);
    assert_eq!(
        before.len(),
        2,
        "the screen without the frame's content, and the content"
    );
    assert_eq!(
        before[1].id,
        crate::tab::LayerId::Content(vec![proto::SCROLLER])
    );
    let frame = super::centre_of(&h, proto::SCROLLER);
    h.event(egui::Event::PointerMoved(frame));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -10.0),
        modifiers: Modifiers::NONE,
        phase: egui::TouchPhase::Move,
    });
    h.run_steps(3);
    let after = layers(&h);
    let docs = |l: &[crate::tab::DrawLayer]| l.iter().map(|l| l.doc).collect::<Vec<_>>();
    assert_eq!(
        docs(&after),
        docs(&before),
        "the same pictures: nothing to render again"
    );
    assert!(
        after[1].shift.y < 0.0,
        "the content is drawn moved up: {:?}",
        after[1].shift
    );
    assert_eq!(
        after[0].shift,
        egui::Vec2::ZERO,
        "the rest of the screen stays"
    );
}

#[test]
fn a_link_with_a_push_transition_slides_the_new_screen_in_and_then_settles() {
    use figstudio_fig::Val;
    let mut doc = proto::prototype_doc();
    let mut nodes = doc.nodes.clone();
    for node in &mut nodes {
        if node.id == LINK {
            node.data.set(
                "prototypeInteractions",
                proto::interaction(
                    "ON_CLICK",
                    &[
                        ("transitionNodeID", SECOND.to_val()),
                        ("connectionType", proto::name("INTERNAL_NODE")),
                        ("navigationType", proto::name("NAVIGATE")),
                        ("transitionType", proto::name("PUSH_FROM_RIGHT")),
                        ("transitionDuration", Val::Float(1.0)),
                        ("easingType", proto::name("LINEAR")),
                    ],
                ),
            );
        }
    }
    doc.set_nodes(nodes).unwrap();
    let mut h = harness();
    h.state_mut().tabs[0].doc = Arc::new(doc);
    h.run_steps(4);
    h.key_press_modifiers(Modifiers::SHIFT, Key::Space);
    h.run_steps(4);
    let link = super::centre_of(&h, LINK);
    click(&mut h, link, Modifiers::NONE);
    h.run_steps(2);
    assert_eq!(screen(&h), Some(SECOND));
    let tab = &h.state().tabs[0];
    let frame = figstudio_render::node_bounds(&tab.doc, SECOND).unwrap();
    let slide = tab
        .preview
        .as_ref()
        .and_then(|p| p.slide)
        .expect("a push is animated");
    assert!(
        slide.shift.x > 0.0 && f64::from(slide.shift.x) < frame.width(),
        "the new screen is on its way in from the right: {:?}",
        slide.shift
    );
    assert_eq!(slide.shift.y, 0.0);
    let layers = tab.draw_layers();
    assert_eq!(layers[0].shift, slide.shift, "the picture is drawn moved");
    assert_eq!(
        layers[0].clip,
        Some(slide.clip),
        "and seen through the frame's final place"
    );

    h.run_steps(8);
    let tab = &h.state().tabs[0];
    assert!(
        tab.preview.as_ref().unwrap().slide.is_none(),
        "after its duration the screen is in place"
    );
    assert_eq!(tab.draw_layers()[0].shift, egui::Vec2::ZERO);
}

#[test]
fn a_slide_darkens_the_screen_it_passes_over_and_a_move_does_not() {
    use figstudio_fig::Val;
    // A translucent black fill laid exactly over a clip: the darkened screen.
    let darkened = |kind: &str| {
        let mut doc = proto::prototype_doc();
        let mut nodes = doc.nodes.clone();
        for node in &mut nodes {
            if node.id == LINK {
                node.data.set(
                    "prototypeInteractions",
                    proto::interaction(
                        "ON_CLICK",
                        &[
                            ("transitionNodeID", SECOND.to_val()),
                            ("connectionType", proto::name("INTERNAL_NODE")),
                            ("navigationType", proto::name("NAVIGATE")),
                            ("transitionType", proto::name(kind)),
                            ("transitionDuration", Val::Float(1.0)),
                            ("easingType", proto::name("LINEAR")),
                        ],
                    ),
                );
            }
        }
        doc.set_nodes(nodes).unwrap();
        let mut h = harness();
        h.state_mut().tabs[0].doc = Arc::new(doc);
        h.run_steps(4);
        h.key_press_modifiers(Modifiers::SHIFT, Key::Space);
        h.run_steps(4);
        let link = super::centre_of(&h, LINK);
        click(&mut h, link, Modifiers::NONE);
        h.run_steps(2);
        assert_eq!(screen(&h), Some(SECOND));
        assert!(
            h.state().tabs[0].preview.as_ref().unwrap().slide.is_some(),
            "still on its way"
        );
        h.output().shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Rect(r)
                if r.rect == shape.clip_rect
                    && r.fill.r() == 0 && r.fill.g() == 0 && r.fill.b() == 0
                    && r.fill.a() > 0 && r.fill.a() <= 128)
        })
    };
    assert!(
        darkened("SLIDE_FROM_RIGHT"),
        "the old screen, under the new"
    );
    assert!(
        darkened("SLIDE_OUT_TO_RIGHT"),
        "the new screen, under the old"
    );
    assert!(
        !darkened("MOVE_FROM_RIGHT"),
        "a move leaves both screens as they are"
    );
}

#[test]
fn an_overlay_link_draws_the_frame_over_the_screen_takes_the_pointer_and_closes() {
    let mut h = harness();
    h.state_mut().tabs[0].doc = Arc::new(proto::overlay_doc("BOTTOM_RIGHT", true));
    h.run_steps(4);
    h.key_press_modifiers(Modifiers::SHIFT, Key::Space);
    h.run_steps(4);
    let link = super::centre_of(&h, LINK);
    click(&mut h, link, Modifiers::NONE);
    h.run_steps(2);

    let tab = &h.state().tabs[0];
    let player = &tab.preview.as_ref().unwrap().player;
    assert_eq!((player.screen(), player.overlay()), (FIRST, Some(SECOND)));
    let layers = tab.draw_layers();
    let overlay = layers.last().unwrap();
    assert_eq!(
        overlay.root,
        Some(SECOND),
        "the overlay draws its own frame"
    );
    let base = figstudio_render::node_bounds(&tab.doc, FIRST).unwrap();
    let clip = overlay.clip.unwrap();
    assert!(
        (f64::from(clip.max.x) - base.x1).abs() < 1e-3
            && (f64::from(clip.max.y) - base.y1).abs() < 1e-3,
        "placed at the screen's bottom right: {clip:?}"
    );
    assert_eq!(
        tab.preview.as_ref().unwrap().screen.frame,
        SECOND,
        "the overlay's links take the pointer"
    );
    assert!(
        tab.tile_requests.iter().any(|k| k.page == SECOND),
        "its tiles are requested"
    );

    // A click outside the overlay (its settings close on that) closes it.
    let outside = tab.canvas_rect.unwrap().left_top() + egui::vec2(4.0, 4.0);
    click(&mut h, outside, Modifiers::NONE);
    h.run_steps(2);
    let tab = &h.state().tabs[0];
    assert_eq!(tab.preview.as_ref().unwrap().player.overlay(), None);
    assert_eq!(tab.draw_layers().len(), 1, "back to the screen alone");
    assert_eq!(tab.preview.as_ref().unwrap().screen.frame, FIRST);
}

#[test]
fn an_overlay_with_a_background_dims_the_screen_under_it() {
    let mut h = harness();
    h.state_mut().tabs[0].doc = Arc::new(proto::with_dim(proto::overlay_doc("CENTER", false)));
    h.run_steps(4);
    h.key_press_modifiers(Modifiers::SHIFT, Key::Space);
    h.run_steps(4);
    let link = super::centre_of(&h, LINK);
    click(&mut h, link, Modifiers::NONE);
    h.run_steps(2);
    let tab = &h.state().tabs[0];
    let layers = tab.draw_layers();
    assert_eq!(layers.len(), 2);
    assert_eq!(layers[0].dim, None, "the screen is not dimmed");
    let (area, colour) = layers[1]
        .dim
        .expect("the overlay's background dims the screen");
    let base = figstudio_render::node_bounds(&tab.doc, FIRST).unwrap();
    assert_eq!(
        (f64::from(area.min.x), f64::from(area.max.y)),
        (base.x0, base.y1),
        "over the whole screen"
    );
    assert_eq!(colour, egui::Color32::from_rgba_unmultiplied(0, 0, 0, 64));
}

#[test]
fn an_animated_overlay_slides_in_from_the_screen_edge_and_keeps_drawing_while_it_closes() {
    // A long transition keeps the first frames at its start whatever the frame time is.
    let mut h = harness();
    h.state_mut().tabs[0].doc = Arc::new(proto::animated_overlay_doc("MOVE_FROM_BOTTOM", 1000.0));
    h.run_steps(4);
    h.key_press_modifiers(Modifiers::SHIFT, Key::Space);
    h.run_steps(4);
    let link = super::centre_of(&h, LINK);
    click(&mut h, link, Modifiers::NONE);
    h.run_steps(2);

    let tab = &h.state().tabs[0];
    let base = figstudio_render::node_bounds(&tab.doc, FIRST).unwrap();
    let layers = tab.draw_layers();
    let overlay = layers.last().unwrap();
    assert_eq!(overlay.root, Some(SECOND));
    assert_eq!(overlay.alpha, 1.0, "a slide does not fade");
    let clip = overlay.clip.unwrap();
    assert!(
        f64::from(clip.min.y) >= base.y1 - 1.0,
        "just starting: it is below the screen, cut at its edge, so nothing of it shows: {clip:?}"
    );
    assert!(
        tab.preview
            .as_ref()
            .unwrap()
            .player
            .motion_end(1.0)
            .is_some(),
        "the app keeps repainting while it moves"
    );

    // Closing: no pointer, but still drawn on its way out.
    let outside = tab.canvas_rect.unwrap().left_top() + egui::vec2(4.0, 4.0);
    click(&mut h, outside, Modifiers::NONE);
    h.run_steps(2);
    let tab = &h.state().tabs[0];
    assert_eq!(tab.preview.as_ref().unwrap().player.overlay(), None);
    assert_eq!(
        tab.draw_layers().len(),
        2,
        "the closing overlay is still drawn"
    );
    assert_eq!(tab.preview.as_ref().unwrap().screen.frame, FIRST);
}

#[test]
fn a_dissolving_overlay_fades_and_takes_its_dim_with_it() {
    let mut h = harness();
    h.state_mut().tabs[0].doc = Arc::new(proto::with_dim(proto::animated_overlay_doc(
        "DISSOLVE", 1000.0,
    )));
    h.run_steps(4);
    h.key_press_modifiers(Modifiers::SHIFT, Key::Space);
    h.run_steps(4);
    let link = super::centre_of(&h, LINK);
    click(&mut h, link, Modifiers::NONE);
    h.run_steps(2);
    let layers = h.state().tabs[0].draw_layers();
    let overlay = layers.last().unwrap();
    assert!(
        overlay.alpha < 0.05,
        "just starting: nearly transparent, not {}",
        overlay.alpha
    );
    let (_, dim) = overlay.dim.expect("the dim is there");
    assert!(dim.a() <= 2, "and so is its dim: {dim:?}");
}

#[test]
fn a_link_fits_the_new_screen_in_the_frame_that_takes_it() {
    use egui::{Event, PointerButton};
    use figstudio_fig::Val;
    // The frame that fires the link starts the transition, and the view must already show the
    // new screen there, or the leaving screen is placed off the canvas for that frame.
    let mut doc = proto::prototype_doc();
    let mut nodes = doc.nodes.clone();
    for node in &mut nodes {
        if node.id == LINK {
            node.data.set(
                "prototypeInteractions",
                proto::interaction(
                    "ON_CLICK",
                    &[
                        ("transitionNodeID", SECOND.to_val()),
                        ("connectionType", proto::name("INTERNAL_NODE")),
                        ("navigationType", proto::name("NAVIGATE")),
                        ("transitionType", proto::name("DISSOLVE")),
                        ("transitionDuration", Val::Float(1.0)),
                        ("easingType", proto::name("LINEAR")),
                    ],
                ),
            );
        }
    }
    doc.set_nodes(nodes).unwrap();
    let mut h = harness();
    h.state_mut().tabs[0].doc = Arc::new(doc);
    h.run_steps(4);
    h.key_press_modifiers(Modifiers::SHIFT, Key::Space);
    h.run_steps(60);
    let at = super::centre_of(&h, LINK);
    h.event(Event::PointerMoved(at));
    h.step();
    let mut on_transition_frame = None;
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        h.step();
        let tab = &h.state().tabs[0];
        let running = tab
            .preview
            .as_ref()
            .is_some_and(|p| p.player.transition(p.now).is_some());
        if running && on_transition_frame.is_none() {
            on_transition_frame = Some(tab.view);
        }
    }
    h.run_steps(6);
    assert_eq!(screen(&h), Some(SECOND), "the link fired");
    let first = on_transition_frame.expect("the link starts a transition");
    assert_eq!(
        first,
        h.state().tabs[0].view,
        "the view already shows the new screen on the frame that starts the transition"
    );
}

/// The Smart Animate scene, in ids of its own: screen `SMART_OLD` links to `SMART_NEW`. A red
/// box moves from x 0 to x 100 and turns blue; a group with a layer only on the old screen is
/// an estimate. The link plays `kind` for eight seconds, linearly: the harness steps a quarter
/// second at a time, so it is long enough to reach mid-way between steps.
const SMART_OLD: figstudio_fig::Guid = figstudio_fig::Guid(99, 2);
const SMART_NEW: figstudio_fig::Guid = figstudio_fig::Guid(99, 3);
const SMART_LINK: figstudio_fig::Guid = figstudio_fig::Guid(99, 40);
const SMART_PAGE: figstudio_fig::Guid = figstudio_fig::Guid(99, 1);

/// Layer `n` in `parent`, named `label`, at `at`, `square` wide and high, with a solid `fill`.
fn smart_layer(
    n: u32,
    parent: u32,
    kind: &str,
    label: &str,
    at: (f64, f64),
    square: Option<f64>,
    fill: Option<[f64; 3]>,
) -> figstudio_fig::Node {
    use figstudio_fig::{Guid, Node, Val};
    let mut fields = vec![
        ("guid", Guid(99, n).to_val()),
        ("type", Val::Str(kind.into())),
        ("name", Val::Str(label.into())),
        (
            "parentIndex",
            proto::fields(&[
                ("guid", Guid(99, parent).to_val()),
                ("position", Val::Str(format!("{n:03}"))),
            ]),
        ),
        (
            "transform",
            proto::fields(&[("m02", Val::Float(at.0)), ("m12", Val::Float(at.1))]),
        ),
        ("frameMaskDisabled", Val::Bool(true)),
    ];
    if let Some(s) = square {
        fields.push((
            "size",
            proto::fields(&[("x", Val::Float(s)), ("y", Val::Float(s))]),
        ));
    }
    if let Some([r, g, b]) = fill {
        let color = proto::fields(&[
            ("r", Val::Float(r)),
            ("g", Val::Float(g)),
            ("b", Val::Float(b)),
            ("a", Val::Float(1.0)),
        ]);
        let paint = proto::fields(&[("type", Val::Str("SOLID".into())), ("color", color)]);
        fields.push(("fillPaints", Val::Arr(vec![paint])));
    }
    let mut node = Node::from_data(proto::fields(&fields)).unwrap();
    node.name = label.into();
    node
}

fn smart_doc(kind: &str) -> figstudio_fig::Document {
    use figstudio_fig::{Document, Val};
    let mut link = smart_layer(
        40,
        2,
        "RECTANGLE",
        "Link",
        (150.0, 150.0),
        Some(20.0),
        Some([0.5, 0.5, 0.5]),
    );
    link.data.set(
        "prototypeInteractions",
        proto::interaction(
            "ON_CLICK",
            &[
                ("transitionNodeID", SMART_NEW.to_val()),
                ("connectionType", proto::name("INTERNAL_NODE")),
                ("navigationType", proto::name("NAVIGATE")),
                ("transitionType", proto::name(kind)),
                ("transitionDuration", Val::Float(8.0)),
                ("easingType", proto::name("LINEAR")),
            ],
        ),
    );
    let mut old = smart_layer(2, 1, "FRAME", "Old", (0.0, 0.0), Some(200.0), None);
    old.data.set(
        "prototypeStartingPoint",
        proto::fields(&[
            ("name", Val::Str("Start".into())),
            ("description", Val::Str(String::new())),
            ("position", Val::Str("a".into())),
        ]),
    );
    let nodes = vec![
        smart_layer(1, 0, "CANVAS", "Page", (0.0, 0.0), None, None),
        old,
        smart_layer(3, 1, "FRAME", "New", (0.0, 0.0), Some(200.0), None),
        smart_layer(
            10,
            2,
            "RECTANGLE",
            "Box",
            (0.0, 0.0),
            Some(20.0),
            Some([1.0, 0.0, 0.0]),
        ),
        smart_layer(11, 2, "GROUP", "Panel", (0.0, 100.0), None, None),
        smart_layer(
            12,
            11,
            "RECTANGLE",
            "Dot",
            (0.0, 0.0),
            Some(20.0),
            Some([0.0, 1.0, 0.0]),
        ),
        smart_layer(
            20,
            3,
            "RECTANGLE",
            "Box",
            (100.0, 0.0),
            Some(20.0),
            Some([0.0, 0.0, 1.0]),
        ),
        smart_layer(21, 3, "GROUP", "Panel", (0.0, 100.0), None, None),
        link,
    ];
    let mut doc = Document::open(proto::fixture("structure.fig")).unwrap();
    doc.set_nodes(nodes).unwrap();
    doc
}

/// The app with the Smart Animate scene open and Preview started on its flow.
fn smart_harness(kind: &str) -> Harness<'static, App> {
    let mut h = harness();
    h.state_mut().tabs[0].doc = Arc::new(smart_doc(kind));
    h.state_mut().tabs[0].page = SMART_PAGE;
    h.run_steps(4);
    h.key_press_modifiers(Modifiers::SHIFT, Key::Space);
    h.run_steps(4);
    h
}

/// The progress of the composite the preview shows, if one is.
fn smart_shown(h: &Harness<'_, App>) -> Option<f64> {
    h.state().tabs[0]
        .preview
        .as_ref()?
        .smart
        .as_ref()?
        .shown()
        .map(|(progress, _)| progress)
}

#[test]
fn a_smart_animate_link_draws_the_composite_of_both_screens_mid_transition() {
    let mut h = smart_harness("SMART_ANIMATE");
    let link = super::centre_of(&h, SMART_LINK);
    click(&mut h, link, Modifiers::NONE);
    h.run_steps(2);
    assert_eq!(screen(&h), Some(SMART_NEW));
    // A worker draws the composite: step until it is shown at mid-way, pausing between steps
    // so the worker keeps up with the clock.
    for _ in 0..600 {
        if smart_shown(&h).is_some_and(|p| p >= 0.5) {
            break;
        }
        h.run_steps(1);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let progress = smart_shown(&h).expect("the composite is drawn");
    assert!(
        (0.5..0.8).contains(&progress),
        "shown at mid-transition, not {progress}"
    );
    let tab = &h.state().tabs[0];
    assert_eq!(
        tab.stats.smart_animate_approximated, 1,
        "the layer only on the old screen is counted as an estimate"
    );
    assert!(
        crate::region_png::gaps(&tab.stats).contains("smart animate layers approximated"),
        "and the warning chip lists it"
    );
}

#[test]
fn a_link_that_is_not_smart_animate_keeps_the_tile_transition() {
    let mut h = smart_harness("DISSOLVE");
    let link = super::centre_of(&h, SMART_LINK);
    click(&mut h, link, Modifiers::NONE);
    h.run_steps(2);
    assert_eq!(screen(&h), Some(SMART_NEW));
    let tab = &h.state().tabs[0];
    let preview = tab.preview.as_ref().unwrap();
    assert!(preview.smart.is_none(), "no composite for a dissolve");
    assert!(
        preview
            .player
            .transition(preview.now)
            .is_some_and(|t| t.kind == "DISSOLVE"),
        "the dissolve plays with the tiles"
    );
    assert_eq!(tab.stats.smart_animate_approximated, 0);
}

#[test]
fn the_composite_draws_the_moving_box_between_its_two_poses() {
    use figstudio_render::smart_animate;
    let doc = smart_doc("SMART_ANIMATE");
    let plan = smart_animate::plan(&doc, SMART_OLD, SMART_NEW);
    let images = figstudio_render::images::Images::default();
    let mut renderer = crate::renderer(images.clone());
    let composite = crate::smart_animate_preview::composite(
        &mut renderer,
        &doc,
        &plan,
        0.5,
        1.0,
        None,
        &images,
    )
    .expect("both screens have bounds");
    let image = composite.image;
    let width = image.size[0];
    let pixel = |x: usize, y: usize| image.pixels[y * width + x];
    let mid = pixel(60, 10);
    assert!(
        mid.r() > 0 && mid.b() > 0 && mid.g() == 0 && mid.a() == 255,
        "the box halfway between red and blue: {mid:?}"
    );
    assert_eq!(pixel(5, 10).a(), 0, "nothing at its old place");
    assert_eq!(pixel(105, 10).a(), 0, "nothing yet at its new place");
    assert_eq!(composite.approximated, 1);
}
