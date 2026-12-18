//! The real `App` driven headlessly with egui_kittest: no window, GPU, display or OS clipboard.
//!
//! `harness()` opens `structure.fig` on the CPU tile path (kittest gives no wgpu state). The
//! sibling files hold the tests: `ui_mcp_tests.rs` (View menu), `ui_copy_tests.rs` (Copy menus,
//! marquee, click and Hand-tool drag), `ui_chrome_tests.rs` (sidebar, file switcher, tool pill,
//! command bar), `ui_onboarding_tests.rs` (welcome sheet, tips), `ui_recents_tests.rs` (the
//! Recents page).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{Event, OutputCommand, PointerButton, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use figstudio_fig::Guid;

use crate::App;

#[derive(Debug, Default)]
pub(crate) struct Memory(pub(crate) std::collections::HashMap<String, String>);

impl eframe::Storage for Memory {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }
    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.to_owned(), value);
    }
    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }
    fn flush(&mut self) {}
}

#[path = "ui_a11y_tests.rs"]
mod a11y;
#[path = "ui_annotation_tests.rs"]
mod annotations;
#[path = "ui_canvas_gesture_tests.rs"]
mod canvas_gestures;
#[path = "ui_chrome_tests.rs"]
mod chrome;
#[path = "ui_components_tests.rs"]
mod components;
#[path = "ui_copy_tests.rs"]
mod copy;
#[path = "ui_copy_shortcut_tests.rs"]
mod copy_shortcuts;
#[path = "ui_pick_cousins.rs"]
mod cousins;
#[path = "ui_design_tests.rs"]
mod design;
#[path = "ui_design_style_tests.rs"]
mod design_style;
#[path = "ui_document_lifecycle_tests.rs"]
mod document_lifecycle;
#[path = "ui_editor_tests.rs"]
mod editor;
#[path = "ui_inner_tests.rs"]
mod inner;
#[path = "ui_inner_fixture.rs"]
mod inner_fixture;
#[path = "ui_inner_hover_tests.rs"]
mod inner_hover;
#[path = "ui_inner_nested_tests.rs"]
mod inner_nested;
#[path = "ui_layers_edit_tests.rs"]
mod layers_edit;
#[path = "ui_multi_select_tests.rs"]
mod multi_select;
#[path = "ui_onboarding_tests.rs"]
mod onboarding;
#[path = "ui_pick_tests.rs"]
pub(crate) mod pick;
#[path = "ui_pick_bench.rs"]
mod pick_bench;
#[path = "ui_pick_cache_tests.rs"]
mod pick_cache;
#[path = "ui_pick_drag_tests.rs"]
mod pick_drag;
#[path = "ui_pick_order_tests.rs"]
mod pick_order;
#[path = "ui_pick_overlap_tests.rs"]
mod pick_overlap;
#[path = "ui_preview_tests.rs"]
mod preview;
#[path = "ui_proto_tests.rs"]
mod proto;
#[path = "ui_recents_tests.rs"]
mod recents;
#[path = "ui_shader_tests.rs"]
mod shader_code;
#[path = "ui_text_drag_tests.rs"]
mod text_drag;
#[path = "ui_text_edit_tests.rs"]
mod text_edit;
#[path = "ui_text_select_tests.rs"]
mod text_select;
#[path = "ui_vector_tests.rs"]
mod vector;
// Without the `mcp` feature there is no View item (mcp_off.rs) and no tokio to test it with.
#[cfg(feature = "mcp")]
#[path = "ui_mcp_tests.rs"]
mod mcp;

pub const FIXTURE: &str = "structure.fig";
pub const SIZE: egui::Vec2 = egui::vec2(1200.0, 800.0);

pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

/// Steps `h` once and appends what the frame put on the clipboard to `copied`: the text, or
/// `image WxH` for a picture. kittest has no OS clipboard; this reads egui's output commands.
pub fn step(h: &mut Harness<'_, App>, copied: &mut Vec<String>) {
    h.step();
    for cmd in &h.output().platform_output.commands {
        match cmd {
            OutputCommand::CopyText(t) => copied.push(t.clone()),
            OutputCommand::CopyImage(i) => {
                copied.push(format!("image {}x{}", i.width(), i.height()))
            }
            _ => {}
        }
    }
}

/// Steps until `done` holds, at most 10 s; the render and load workers need real time.
pub fn wait(
    h: &mut Harness<'_, App>,
    copied: &mut Vec<String>,
    what: &str,
    done: fn(&App) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(h.state()) {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        step(h, copied);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The app on `structure.fig`, laid out and fitted (the canvas rect is known).
pub fn harness() -> Harness<'static, App> {
    fixture_harness(FIXTURE, Harness::builder().with_size(SIZE))
}

pub fn harness_fixture(name: &str, step_dt: f32) -> Harness<'static, App> {
    fixture_harness(
        name,
        Harness::builder().with_size(SIZE).with_step_dt(step_dt),
    )
}

fn fixture_harness(
    name: &str,
    builder: egui_kittest::HarnessBuilder<App>,
) -> Harness<'static, App> {
    let mut h = builder.build_eframe(|cc| App::new(cc, vec![fixture(name)]));
    wait(&mut h, &mut Vec::new(), "the file to load", |a| {
        a.tabs
            .first()
            .is_some_and(|t| t.canvas_rect.is_some() && !t.fit_pending)
    });
    h
}

pub fn press(h: &Harness<'_, App>, pos: Pos2, button: PointerButton, pressed: bool) {
    h.event(Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    });
}

/// Primary press at `from`, a few moves, release at `to`.
pub fn drag(h: &mut Harness<'_, App>, copied: &mut Vec<String>, from: Pos2, to: Pos2) {
    h.event(Event::PointerMoved(from));
    press(h, from, PointerButton::Primary, true);
    for i in 1..=4 {
        h.event(Event::PointerMoved(from + (to - from) * (i as f32 / 4.0)));
    }
    press(h, to, PointerButton::Primary, false);
    step(h, copied);
}

pub fn right_click(h: &mut Harness<'_, App>, copied: &mut Vec<String>, at: Pos2) {
    h.event(Event::PointerMoved(at));
    press(h, at, PointerButton::Secondary, true);
    press(h, at, PointerButton::Secondary, false);
    step(h, copied);
}

/// Scrolls the control `label` into the window, as a person would before using a control
/// below the fold of a scrolling panel.
/// Folds the Design panel's cards `titles`, so the ones below them come into view.
pub fn fold(h: &mut Harness<'_, App>, titles: &[&str]) {
    use egui_kittest::kittest::Queryable;
    for title in titles {
        if h.query_by_label(title).is_some() {
            h.get_by_label(title).click();
            h.run_steps(2);
        }
    }
}

/// Shows the Design panel's tab `name` ("Design", "Prototype" or "Export").
pub fn show_tab(h: &mut Harness<'_, App>, name: &str) {
    use egui_kittest::kittest::Queryable;
    let found = h
        .query_all_by_role_and_label(egui::accesskit::Role::RadioButton, name)
        .next()
        .map(|tab| tab.click())
        .is_some();
    if found {
        h.run_steps(2);
    }
}

/// Whether `label` is on the Design panel, switching to the tab that holds it first.
pub fn has_label(h: &mut Harness<'_, App>, label: &str) -> bool {
    use egui_kittest::kittest::Queryable;
    show_tab_with(h, label);
    h.query_by_label(label).is_some()
}

/// Switches the Design panel to the tab that holds `label`, when it is on another one.
pub fn show_tab_with(h: &mut Harness<'_, App>, label: &str) {
    use egui_kittest::kittest::Queryable;
    for name in ["Design", "Prototype", "Export"] {
        if h.query_by_label(label).is_some() {
            return;
        }
        show_tab(h, name);
    }
}

pub fn reveal(h: &mut Harness<'_, App>, label: &str) {
    show_tab_with(h, label);
    // Inside the window with room to spare: panels clip a little short of its edges.
    let window = h.ctx.content_rect().shrink(32.0);
    for _ in 0..8 {
        if window.contains_rect(h.get_by_label(label).rect()) {
            return;
        }
        h.get_by_label(label).scroll_to_me();
        h.run_steps(2);
    }
}

/// Frame-stepped primary click(s) from `at` to `at + delta` without a prior cooldown wait.
pub fn primary_clicks(h: &mut Harness<'_, App>, at: Pos2, delta: egui::Vec2, count: usize) {
    let end = at + delta;
    for i in 0..count {
        if i > 0 {
            h.run_steps(3);
        }
        h.event(Event::PointerMoved(at));
        h.step();
        for (pos, pressed) in [(at, true), (end, false)] {
            if !pressed && delta != egui::Vec2::ZERO {
                h.event(Event::PointerMoved(pos));
                h.step();
            }
            press(h, pos, PointerButton::Primary, pressed);
            h.step();
        }
    }
}

/// Clicks the menu entry `label` and lets the frame that copies it run.
pub fn click_label(h: &mut Harness<'_, App>, copied: &mut Vec<String>, label: &str) {
    reveal(h, label);
    h.get_by_label(label).click();
    for _ in 0..4 {
        step(h, copied);
    }
}

/// Screen position of the centre of node `id`'s bounds on the active tab.
pub fn centre_of(h: &Harness<'_, App>, id: Guid) -> Pos2 {
    let tab = &h.state().tabs[0];
    let b = figstudio_render::node_bounds(&tab.doc, id).expect("node has bounds");
    let page = Pos2::new(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32);
    tab.view
        .to_screen(tab.canvas_rect.expect("laid out").min, page)
}
