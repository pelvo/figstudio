//! Right-click Copy menus, the marquee, click-to-select and Hand-tool pan, through the real canvas.
use egui::{Modifiers, vec2};
use figstudio_mcp_core::link::parse_link;

use super::*;

/// A rounded rectangle ("social-twitter 1") on the only page, away from other nodes.
const NODE: Guid = Guid(1, 34);

/// The TEXT node "ABC" inside the SYMBOL "Component 1".
const TEXT_NODE: Guid = Guid(1, 42);

fn menu_items(h: &Harness<'_, App>) -> Vec<&'static str> {
    [
        "Copy name",
        "Copy node ID",
        "Copy link",
        "Copy for agent",
        "Copy as PNG",
        "Copy as WebP",
        "Copy as SVG",
        "Copy CSS animation",
        "Copy region",
        "Copy region as PNG",
    ]
    .into_iter()
    .filter(|l| h.query_by_label(l).is_some())
    .collect()
}

#[test]
fn right_click_on_a_node_offers_the_copy_items_and_copies_the_link() {
    let (mut h, mut c) = (harness(), Vec::new());
    let at = centre_of(&h, NODE);
    right_click(&mut h, &mut c, at);
    h.step();
    assert_eq!(
        h.state().tabs[0].selection,
        Some(NODE),
        "right-click selects"
    );
    assert_eq!(
        menu_items(&h),
        [
            "Copy name",
            "Copy node ID",
            "Copy link",
            "Copy for agent",
            "Copy as PNG",
            "Copy as WebP",
            "Copy as SVG"
        ]
    );
    click_label(&mut h, &mut c, "Copy link");
    assert_eq!(c, ["figstudio://structure?node-id=1-34"]);
}

#[test]
fn copy_for_agent_is_the_three_line_block_and_the_other_items_copy_their_text() {
    let (mut h, mut c) = (harness(), Vec::new());
    let at = centre_of(&h, NODE);
    for label in ["Copy for agent", "Copy name", "Copy node ID"] {
        right_click(&mut h, &mut c, at);
        h.step();
        click_label(&mut h, &mut c, label);
    }
    let [agent, name, id] = &c[..] else {
        panic!("{c:?}")
    };
    let lines: Vec<&str> = agent.lines().collect();
    assert_eq!(lines.len(), 3, "{agent}");
    assert_eq!(lines[0], "figstudio://structure?node-id=1-34");
    assert_eq!(lines[1], "file: structure.fig · page: Page 1");
    assert!(
        lines[2].starts_with(r#"node: 1:34 "social-twitter 1" (ROUNDED_RECTANGLE) x="#),
        "{}",
        lines[2]
    );
    assert_eq!((name.as_str(), id.as_str()), ("social-twitter 1", "1:34"));
}

#[test]
fn copy_as_png_puts_an_image_on_the_clipboard() {
    let (mut h, mut c) = (harness(), Vec::new());
    let at = centre_of(&h, NODE);
    right_click(&mut h, &mut c, at);
    h.step();
    click_label(&mut h, &mut c, "Copy as PNG");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !c.iter().any(|t| t.starts_with("image ")) {
        assert!(Instant::now() < deadline, "no image copied: {c:?}");
        step(&mut h, &mut c);
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Draws a marquee around `NODE`; returns its centre.
fn marquee_around_node(h: &mut Harness<'_, App>, c: &mut Vec<String>) -> Pos2 {
    let at = centre_of(h, NODE);
    drag(h, c, at - vec2(60.0, 60.0), at + vec2(60.0, 60.0));
    h.step();
    assert!(
        h.state().tabs[0].marquee.rect().is_some(),
        "a primary drag draws the marquee"
    );
    at
}

#[test]
fn a_marquee_offers_region_copy_with_a_region_link_and_its_nodes() {
    let (mut h, mut c) = (harness(), Vec::new());
    let at = marquee_around_node(&mut h, &mut c);
    right_click(&mut h, &mut c, at);
    h.step();
    assert_eq!(menu_items(&h), ["Copy region", "Copy region as PNG"]);
    click_label(&mut h, &mut c, "Copy region");
    let [text] = &c[..] else { panic!("{c:?}") };
    let link = parse_link(text.lines().next().unwrap()).unwrap();
    assert_eq!(link.page, Some(h.state().tabs[0].page));
    let rect = link.rect.expect("a rect");
    assert!(rect[2] > 100.0 && rect[3] > 100.0, "{rect:?}");
    assert!(
        text.contains("\nfile: structure.fig · page: Page 1\nnodes ("),
        "{text}"
    );
    assert!(
        text.contains("1:34 \"social-twitter 1\" (ROUNDED_RECTANGLE)"),
        "{text}"
    );
}

#[test]
fn region_png_copies_an_image_and_a_right_click_outside_the_marquee_opens_the_node_menu() {
    let (mut h, mut c) = (harness(), Vec::new());
    let at = marquee_around_node(&mut h, &mut c);
    right_click(&mut h, &mut c, at);
    h.step();
    click_label(&mut h, &mut c, "Copy region as PNG");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !c.iter().any(|t| t.starts_with("image ")) {
        assert!(Instant::now() < deadline, "no image copied: {c:?}");
        step(&mut h, &mut c);
        std::thread::sleep(Duration::from_millis(10));
    }
    // Far from the marquee, over another node: the node menu.
    let other = centre_of(&h, Guid(1, 2));
    assert!(other.distance(at) > 90.0);
    right_click(&mut h, &mut c, other);
    h.step();
    assert!(menu_items(&h).contains(&"Copy link") && !menu_items(&h).contains(&"Copy region"));
}

#[test]
fn a_plain_click_selects_and_does_not_start_a_marquee() {
    let (mut h, mut c) = (harness(), Vec::new());
    assert_eq!(h.state().tabs[0].selection, None);
    let at = centre_of(&h, NODE);
    h.event(Event::PointerMoved(at));
    step(&mut h, &mut c);
    press(&h, at, PointerButton::Primary, true);
    press(&h, at, PointerButton::Primary, false);
    h.run_steps(3);
    assert_eq!(h.state().tabs[0].selection, Some(NODE));
    assert!(h.state().tabs[0].marquee.rect().is_none());
}

#[test]
fn command_c_copies_the_characters_of_a_selected_text_layer() {
    let (mut h, mut c) = (harness(), Vec::new());
    let at = centre_of(&h, TEXT_NODE);
    pick::click(&mut h, at, Modifiers::COMMAND);
    assert_eq!(h.state().tabs[0].selection, Some(TEXT_NODE));
    h.event(Event::Copy);
    step(&mut h, &mut c);
    assert_eq!(c, ["ABC"], "⌘C copies the text layer's characters");
}

#[test]
fn command_c_does_nothing_without_a_text_layer_selected() {
    let (mut h, mut c) = (harness(), Vec::new());
    let at = centre_of(&h, NODE);
    h.event(Event::PointerMoved(at));
    step(&mut h, &mut c);
    press(&h, at, PointerButton::Primary, true);
    press(&h, at, PointerButton::Primary, false);
    h.run_steps(3);
    assert_eq!(h.state().tabs[0].selection, Some(NODE));
    h.event(Event::Copy);
    step(&mut h, &mut c);
    assert!(c.is_empty(), "a non-text selection copies nothing: {c:?}");
}

#[test]
fn a_hand_tool_drag_pans_without_a_marquee() {
    let (mut h, mut c) = (harness(), Vec::new());
    h.get_by_label("Hand tool").click();
    h.run_steps(3);
    let before = h.state().tabs[0].view;
    let at = centre_of(&h, NODE);
    drag(&mut h, &mut c, at, at + vec2(50.0, 30.0));
    h.step();
    let after = h.state().tabs[0].view;
    assert_eq!(after.zoom, before.zoom);
    assert!(
        (after.pan - before.pan - vec2(50.0, 30.0)).length() < 8.0,
        "{:?} -> {:?}",
        before.pan,
        after.pan
    );
    assert!(h.state().tabs[0].marquee.rect().is_none());
    assert_eq!(h.state().tabs[0].selection, None);
}

#[test]
fn copy_as_svg_puts_the_markup_on_the_clipboard() {
    let (mut h, mut c) = (harness(), Vec::new());
    let at = centre_of(&h, NODE);
    right_click(&mut h, &mut c, at);
    h.step();
    click_label(&mut h, &mut c, "Copy as SVG");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !c.iter().any(|t| t.starts_with("<svg xmlns=")) {
        assert!(Instant::now() < deadline, "no SVG copied: {c:?}");
        step(&mut h, &mut c);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn an_animated_layer_offers_and_copies_its_css_animation() {
    let mut h = harness_fixture("motion.fig", 1.0 / 60.0);
    let mut c = Vec::new();
    // Properties has the same button for the selection; this test is about the menu.
    h.state_mut().show_right = false;
    step(&mut h, &mut c);
    // The rotating "Object" on the playground page.
    let object = Guid(1, 1106);
    let at = centre_of(&h, object);
    right_click(&mut h, &mut c, at);
    h.step();
    assert_eq!(h.state().tabs[0].selection, Some(object));
    click_label(&mut h, &mut c, "Copy CSS animation");
    let css = c.last().expect("CSS copied");
    assert!(css.contains("@keyframes n1-1106-rotate"), "{css}");
    assert!(css.contains("animation: n1-1106-"), "{css}");
}

#[test]
fn the_properties_panel_shows_motion_tracks_and_copies_their_css() {
    let mut h = harness_fixture("motion.fig", 1.0 / 60.0);
    let mut c = Vec::new();
    h.state_mut().tabs[0].selection = Some(Guid(1, 1106));
    step(&mut h, &mut c);
    step(&mut h, &mut c);
    assert!(h.query_by_label("Motion").is_some(), "no Motion section");
    assert!(h.query_by_label("Timeline").is_some());
    assert!(h.query_by_label("Rotation").is_some());
    click_label(&mut h, &mut c, "Copy CSS animation");
    assert!(
        c.last()
            .is_some_and(|css| css.contains("@keyframes n1-1106-rotate")),
        "{c:?}"
    );
}

#[test]
fn the_motion_panel_edits_inserts_moves_and_removes_a_numeric_keyframe() {
    use super::design::type_into;
    let mut h = harness_fixture("motion-probe.fig", 1.0 / 60.0);
    let track = Guid(2, 4);
    h.state_mut().tabs[0].select(Some(Guid(2, 3)));
    h.run_steps(4);
    let mut copied = Vec::new();
    click_label(&mut h, &mut copied, "Keyframes");
    click_label(&mut h, &mut copied, "Add Position X keyframe");
    let key = |h: &Harness<'_, App>| {
        let doc = &h.state().tabs[0].doc;
        assert_eq!(doc.children(track).len(), 3);
        doc.node(doc.children(track)[1]).unwrap().clone()
    };
    let inserted = key(&h);
    assert_eq!(inserted.data.num("timelinePosition"), Some(500_000.0));
    type_into(&mut h, "Position X key 2 value", "320");
    type_into(&mut h, "Position X key 2 time", "600");
    let edited = key(&h);
    assert_eq!(edited.id, inserted.id);
    assert_eq!(edited.data.num("timelinePosition"), Some(600_000.0));
    assert_eq!(
        edited
            .data
            .path(&["keyframeValue", "value"])
            .unwrap()
            .num("floatValue"),
        Some(320.0)
    );
    click_label(&mut h, &mut copied, "Position X key 2 easing");
    click_label(&mut h, &mut copied, "Ease in");
    let saved = h.state().tabs[0].doc.to_bytes().unwrap();
    let reopened = figstudio_fig::Document::from_bytes(&saved).unwrap();
    let data = &reopened.node(inserted.id).unwrap().data;
    assert_eq!(data.num("timelinePosition"), Some(600_000.0));
    assert_eq!(
        data.path(&["easingData", "easingValue", "bezierEasing"])
            .unwrap()
            .num("p1x"),
        Some(0.42)
    );
    click_label(&mut h, &mut copied, "Remove Position X key 2");
    assert_eq!(h.state().tabs[0].doc.children(track).len(), 2);
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(key(&h).id, inserted.id);
}

#[test]
fn the_motion_panel_edits_the_point_of_a_vector_keyframe() {
    use super::design::type_into;
    use figstudio_fig::edit::keyframes;
    let mut h = harness_fixture("motion.fig", 1.0 / 60.0);
    let (layer, field, track, key) = {
        let doc = &h.state().tabs[0].doc;
        (doc.nodes.iter())
            .find_map(|n| {
                let (field, track) = *keyframes::tracks_of_type(&n.data, "VECTOR").first()?;
                let keys = keyframes::keyframes_by_time(doc, track).ok()?;
                Some((n.id, field.to_owned(), track, keys.first()?.1.id))
            })
            .expect("motion.fig drives a layer with a VECTOR track")
    };
    let point = |doc: &figstudio_fig::Document| {
        let p = doc
            .node(key)
            .unwrap()
            .data
            .path(&["keyframeValue", "value", "vectorValue"])
            .unwrap()
            .clone()
            .into_owned();
        (p.num("x"), p.num("y"))
    };
    let before = point(&h.state().tabs[0].doc);
    h.state_mut().tabs[0].select(Some(layer));
    h.run_steps(4);
    let mut copied = Vec::new();
    click_label(&mut h, &mut copied, "Keyframes");
    let name = crate::inspect::field_label(&field);
    type_into(&mut h, &format!("{name} key 1 x"), "0.75");
    let after = point(&h.state().tabs[0].doc);
    assert_eq!(after, (Some(0.75), before.1));
    let saved = h.state().tabs[0].doc.to_bytes().unwrap();
    let reopened = figstudio_fig::Document::from_bytes(&saved).unwrap();
    assert_eq!(point(&reopened), after);
    assert_eq!(
        h.state().tabs[0].doc.children(track).len(),
        keyframes::keyframes_by_time(&reopened, track)
            .unwrap()
            .len()
    );
    let time_label = format!("{} key 1 time", crate::inspect::field_label(&field));
    let original_time = keyframes::keyframes_by_time(&h.state().tabs[0].doc, track).unwrap()[0].0;
    let destination = keyframes::keyframes_by_time(&h.state().tabs[0].doc, track)
        .unwrap()
        .last()
        .unwrap()
        .0
        + 1_000_000;
    type_into(&mut h, &time_label, &(destination / 1_000).to_string());
    assert_eq!(
        keyframes::keyframes_by_time(&h.state().tabs[0].doc, track)
            .unwrap()
            .iter()
            .find(|(_, k)| k.id == key)
            .unwrap()
            .0,
        destination
    );
    let moved =
        figstudio_fig::Document::from_bytes(&h.state().tabs[0].doc.to_bytes().unwrap()).unwrap();
    assert_eq!(
        keyframes::keyframes_by_time(&moved, track)
            .unwrap()
            .iter()
            .find(|(_, k)| k.id == key)
            .unwrap()
            .0,
        destination
    );
    let moved_index = keyframes::keyframes_by_time(&h.state().tabs[0].doc, track)
        .unwrap()
        .iter()
        .position(|(_, frame)| frame.id == key)
        .unwrap()
        + 1;
    click_label(
        &mut h,
        &mut copied,
        &format!(
            "Remove {} key {moved_index}",
            crate::inspect::field_label(&field)
        ),
    );
    assert!(h.state().tabs[0].doc.node(key).is_none());
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert!(h.state().tabs[0].doc.node(key).is_some());
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(
        keyframes::keyframes_by_time(&h.state().tabs[0].doc, track).unwrap()[0].0,
        original_time
    );
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(point(&h.state().tabs[0].doc), before);
}

#[test]
fn the_motion_panel_adds_a_vector_keyframe_between_its_neighbours() {
    use figstudio_fig::edit::keyframes;
    let mut h = harness_fixture("motion.fig", 1.0 / 60.0);
    let (layer, field, track) = {
        let doc = &h.state().tabs[0].doc;
        doc.nodes
            .iter()
            .find_map(|n| {
                let (field, track) = *keyframes::tracks_of_type(&n.data, "VECTOR").first()?;
                Some((n.id, field.to_owned(), track))
            })
            .expect("motion.fig drives a layer with a VECTOR track")
    };
    let key_ids = |h: &Harness<'_, App>| -> Vec<Guid> {
        keyframes::keyframes_by_time(&h.state().tabs[0].doc, track)
            .unwrap()
            .iter()
            .map(|(_, k)| k.id)
            .collect()
    };
    h.state_mut().tabs[0].select(Some(layer));
    h.run_steps(4);
    let mut copied = Vec::new();
    click_label(&mut h, &mut copied, "Keyframes");
    let before = key_ids(&h);
    let name = crate::inspect::field_label(&field);
    click_label(&mut h, &mut copied, &format!("Add {name} keyframe"));

    let point = |key: &figstudio_fig::Node| {
        let p = key
            .data
            .path(&["keyframeValue", "value", "vectorValue"])
            .unwrap();
        [
            f64::from(p.num("x").unwrap()),
            f64::from(p.num("y").unwrap()),
        ]
    };
    let (time, added_id) = {
        let frames = keyframes::keyframes_by_time(&h.state().tabs[0].doc, track).unwrap();
        assert_eq!(frames.len(), before.len() + 1);
        let index = frames
            .iter()
            .position(|(_, k)| !before.contains(&k.id))
            .unwrap();
        assert!(index > 0 && index + 1 < frames.len(), "added at an end");
        let (time, added) = frames[index];
        assert!(frames[index - 1].0 < time && time < frames[index + 1].0);
        let (prev, next) = (point(frames[index - 1].1), point(frames[index + 1].1));
        let added_point = point(added);
        for axis in 0..2 {
            let midpoint = (prev[axis] + next[axis]) / 2.0;
            assert!(
                (added_point[axis] - midpoint).abs() < 1e-4,
                "{added_point:?}"
            );
        }
        assert_eq!(
            added.data.get("easingData"),
            frames[index - 1].1.data.get("easingData")
        );
        (time, added.id)
    };
    let saved = h.state().tabs[0].doc.to_bytes().unwrap();
    let reopened = figstudio_fig::Document::from_bytes(&saved).unwrap();
    let again = keyframes::keyframes_by_time(&reopened, track).unwrap();
    assert_eq!(again.len(), before.len() + 1);
    assert!(again.iter().any(|(t, k)| *t == time && k.id == added_id));

    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(key_ids(&h), before);
}

#[test]
fn the_properties_panel_shows_a_shader_fill_and_its_values() {
    let mut h = harness_fixture("shaders.fig", 1.0 / 60.0);
    let mut c = Vec::new();
    h.state_mut().tabs[0].selection = Some(Guid(1, 14622));
    step(&mut h, &mut c);
    step(&mut h, &mut c);
    assert!(
        h.query_by_label("Shader fill").is_some(),
        "no shader section"
    );
    assert!(h.query_by_label("Ring count").is_some());
    // A Properties row reads as one value, "key: value" (`a11y::key_value`).
    use egui_kittest::kittest::NodeT;
    assert!(
        h.root()
            .children_recursive()
            .any(|n| n.accesskit_node().value().as_deref() == Some("Shape: Triangle")),
        "no Shape: Triangle"
    );
}

#[test]
fn code_connect_suggests_connects_and_removes_a_component() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("local.fig");
    std::fs::copy(fixture(FIXTURE), &path).unwrap();
    let sidecar = dir.path().join("local.fig.codeconnect.json");
    let mut h = harness_fixture(path.to_str().unwrap(), 1.0 / 60.0);
    let mut c = Vec::new();
    step(&mut h, &mut c);
    assert!(
        h.query_by_label("1 component on this page is not connected")
            .is_some()
    );
    click_label(&mut h, &mut c, "Component 1  ·  2×");
    step(&mut h, &mut c);
    assert_eq!(h.state().tabs[0].selection, Some(Guid(1, 37)));
    assert!(h.query_by_label("Not connected").is_some());

    reveal(&mut h, "Source");
    h.get_by_label("Source").click();
    step(&mut h, &mut c);
    h.get_by_label("Source").type_text("src/Button.tsx");
    step(&mut h, &mut c);
    click_label(&mut h, &mut c, "Connect");
    step(&mut h, &mut c);
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&sidecar).unwrap()).unwrap();
    assert_eq!(stored["1:37"]["componentName"], "Component1");
    assert_eq!(stored["1:37"]["source"], "src/Button.tsx");
    assert_eq!(stored["1:37"]["label"], "React");
    assert!(h.query_by_label("Remove mapping").is_some());

    click_label(&mut h, &mut c, "Remove mapping");
    step(&mut h, &mut c);
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&sidecar).unwrap()).unwrap();
    assert_eq!(stored, serde_json::json!({}));
    assert!(h.query_by_label("Not connected").is_some());
}

#[test]
fn play_opens_a_motion_preview_that_draws_frames_and_pauses() {
    let mut h = harness_fixture("motion.fig", 1.0 / 60.0);
    let mut c = Vec::new();
    h.state_mut().tabs[0].selection = Some(Guid(1, 1106));
    step(&mut h, &mut c);
    step(&mut h, &mut c);
    click_label(&mut h, &mut c, "Play");
    let preview = |h: &Harness<'_, App>| {
        h.state().tabs[0]
            .motion_preview
            .as_ref()
            .map(|p| (p.root, p.playing, p.time_us, p.has_frame()))
    };
    assert_eq!(preview(&h).map(|p| p.0), Some(Guid(1, 1105)));
    // Its values read with words: the browser's UI font has no arrow glyph.
    assert!(h.query_all_by_label_contains(" to ").next().is_some());
    assert!(h.query_all_by_label_contains("→").next().is_none());
    // The worker draws frames while the clock runs.
    for _ in 0..400 {
        step(&mut h, &mut c);
        if preview(&h).is_some_and(|p| p.3 && p.2 > 0.0) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let (_, playing, time, framed) = preview(&h).unwrap();
    assert!(playing && time > 0.0 && framed, "{:?}", preview(&h));
    click_label(&mut h, &mut c, "Pause");
    let paused = preview(&h).unwrap();
    assert!(!paused.1);
    step(&mut h, &mut c);
    assert_eq!(preview(&h).unwrap().2, paused.2, "paused time stays");
    // On another page it pauses (nothing shows it there) and draws no more frames.
    if let Some(p) = h.state_mut().tabs[0].motion_preview.as_mut() {
        p.toggle();
    }
    step(&mut h, &mut c);
    assert!(preview(&h).unwrap().1);
    let page = h.state().tabs[0].page;
    let other = h.state().tabs[0].doc.internal_pages[0];
    h.state_mut().tabs[0].page = other;
    step(&mut h, &mut c);
    let off = preview(&h).unwrap();
    assert!(!off.1, "paused off its page");
    step(&mut h, &mut c);
    assert_eq!(preview(&h).unwrap().2, off.2, "its clock stands still");
    h.state_mut().tabs[0].page = page;
    step(&mut h, &mut c);
    // It plays on the canvas, not in a window, and its bar closes it.
    assert!(h.query_by_label_contains("Motion ·").is_none());
    click_label(&mut h, &mut c, "Close the player");
    assert!(preview(&h).is_none());
}

#[test]
fn export_in_the_motion_section_saves_the_animation() {
    let mut h = harness_fixture("motion.fig", 1.0 / 60.0);
    let mut c = Vec::new();
    h.state_mut().tabs[0].selection = Some(Guid(1, 1106));
    step(&mut h, &mut c);
    step(&mut h, &mut c);
    click_label(&mut h, &mut c, "Export…");
    // The menu lists what this build can write.
    for label in ["MP4 video", "WebM video", "GIF", "PNG frames (zip)"] {
        assert!(h.query_by_label(label).is_some(), "{label}");
    }
    click_label(&mut h, &mut c, "GIF");
    // The export runs on a worker; its toast says where the file went.
    for _ in 0..600 {
        if h.state()
            .toasts
            .iter()
            .any(|t| t.text.starts_with("Exported"))
        {
            break;
        }
        step(&mut h, &mut c);
        std::thread::sleep(Duration::from_millis(10));
    }
    let toast = h
        .state()
        .toasts
        .iter()
        .find(|t| t.text.starts_with("Exported"))
        .map(|t| t.text.clone())
        .expect("an export toast");
    let path = toast
        .trim_start_matches("Exported ")
        .split(". Not exact")
        .next()
        .unwrap()
        .to_owned();
    let bytes = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    assert!(bytes.starts_with(b"GIF89a"), "{toast}");
    assert!(path.ends_with(".gif"));
}

#[test]
fn a_menu_row_lights_up_under_the_pointer() {
    let mut h = harness();
    let at = centre_of(&h, figstudio_fig::Guid(1, 34));
    right_click(&mut h, &mut Vec::new(), at);
    h.run_steps(4);
    let row = h.get_by_label("Duplicate layer").rect();
    // The wash is a translucent rounded rect as tall as a row, on that row.
    let lit = |h: &Harness<'_, App>| {
        h.output().shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Rect(r)
                if r.fill.a() > 8
                    && (r.rect.height() - 30.0).abs() < 0.5
                    && (r.rect.center().y - row.center().y).abs() < 1.0)
        })
    };
    assert!(!lit(&h), "nothing is lit before the pointer arrives");
    h.get_by_label("Duplicate layer").hover();
    h.run_steps(8);
    assert!(lit(&h), "the hovered row is lit");
}

#[test]
fn the_motion_panel_adds_a_track_for_a_property_the_layer_does_not_key() {
    use figstudio_fig::edit::keyframes;
    let mut h = harness_fixture("motion.fig", 1.0 / 60.0);
    let layer = {
        let doc = &h.state().tabs[0].doc;
        doc.nodes
            .iter()
            .find(|n| {
                !keyframes::numeric_tracks(&n.data).is_empty()
                    && keyframes::addable_motion_properties(doc, n.id).contains(&"OPACITY")
            })
            .map(|n| n.id)
            .expect("motion.fig has an animated layer without an opacity track")
    };
    let opacity_track = |h: &Harness<'_, App>| {
        let doc = &h.state().tabs[0].doc;
        keyframes::numeric_tracks(&doc.node(layer).unwrap().data)
            .into_iter()
            .find(|(field, _)| *field == "OPACITY")
            .map(|(_, track)| track)
    };
    h.state_mut().tabs[0].select(Some(layer));
    h.run_steps(4);
    let mut copied = Vec::new();
    click_label(&mut h, &mut copied, "Keyframes");
    click_label(&mut h, &mut copied, "Add track");
    // The inspector also labels an "Opacity" field; the picker's row is the one drawn last.
    {
        use egui_kittest::kittest::Queryable;
        let row = h
            .query_all_by_label("Opacity")
            .last()
            .expect("the picker lists Opacity");
        row.click();
    }
    h.run_steps(4);

    let track = opacity_track(&h).expect("the picker added an opacity track");
    let frames = keyframes::keyframes_by_time(&h.state().tabs[0].doc, track).unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].0, 0);
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(opacity_track(&h), None);
}

#[test]
fn the_motion_panel_adds_the_first_track_to_an_unanimated_layer() {
    use figstudio_fig::edit::keyframes;
    let mut h = harness_fixture("shaders.fig", 1.0 / 60.0);
    let layer = h.state().tabs[0]
        .doc
        .nodes
        .iter()
        .find(|n| n.kind == "FRAME")
        .unwrap()
        .id;
    h.state_mut().tabs[0].select(Some(layer));
    h.run_steps(4);
    let mut copied = Vec::new();
    click_label(&mut h, &mut copied, "Keyframes");
    click_label(&mut h, &mut copied, "Add track");
    {
        use egui_kittest::kittest::Queryable;
        h.query_all_by_label("Opacity").last().unwrap().click();
    }
    h.run_steps(4);
    let doc = &h.state().tabs[0].doc;
    assert!(
        keyframes::numeric_tracks(&doc.node(layer).unwrap().data)
            .iter()
            .any(|(field, _)| *field == "OPACITY")
    );
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    let doc = &h.state().tabs[0].doc;
    assert!(keyframes::numeric_tracks(&doc.node(layer).unwrap().data).is_empty());
}
