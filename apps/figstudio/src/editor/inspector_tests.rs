//! Inspector edits: a new edit session starts a new undo step, drafts stay isolated across
//! tabs/revisions, and Auto-Layout controls preserve asymmetric padding, sizing, and gaps.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use figstudio_fig::resolve::InstancePath;
use figstudio_fig::{Document, Guid};

use crate::editor::{apply_tab_ops, local_xywh};

use super::*;

fn fixture_path(name: &str) -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn open_tab(fixture: &str) -> Tab {
    let path = fixture_path(fixture);
    let doc = Arc::new(Document::open(&path).unwrap());
    Tab::new(1, path, doc, None, Duration::ZERO)
}

fn make_frame(tab: &mut Tab, x: f64, y: f64, w: f64, h: f64) -> Guid {
    let page = tab.page;
    apply_tab_ops(
        tab,
        &[EditOp::CreateShape {
            id: None,
            kind: "FRAME".into(),
            parent: page,
            name: None,
            x,
            y,
            width: w,
            height: h,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        }],
        None,
        None,
    )
    .unwrap()[0]
}

fn set_autolayout(
    tab: &mut Tab,
    target: Guid,
    mode: &str,
    spacing: Option<f64>,
    counter_spacing: Option<f64>,
    padding: Option<[f64; 4]>,
    fixed_sizing: bool,
) {
    let sizing = fixed_sizing.then(|| "FIXED".to_string());
    apply_tab_ops(
        tab,
        &[EditOp::SetAutoLayout {
            target,
            mode: mode.into(),
            spacing,
            counter_spacing,
            padding,
            primary_sizing: sizing.clone(),
            counter_sizing: sizing,
            primary_align: None,
            counter_align: None,
            wrap: None,
        }],
        None,
        None,
    )
    .unwrap();
}

struct TwoTabs {
    active: usize,
    tabs: [Tab; 2],
}

impl TwoTabs {
    fn open(target: Guid, setup1: impl FnOnce(&mut Tab), setup2: impl FnOnce(&mut Tab)) -> Self {
        let path = fixture_path("structure.fig");
        let doc = Arc::new(Document::open(&path).unwrap());
        let mut tab1 = Tab::new(1, path.clone(), doc.clone(), None, Duration::ZERO);
        setup1(&mut tab1);
        tab1.select(Some(target));
        let mut tab2 = Tab::new(2, path, doc, None, Duration::ZERO);
        setup2(&mut tab2);
        tab2.select(Some(target));
        Self {
            active: 0,
            tabs: [tab1, tab2],
        }
    }

    fn harness(self) -> Harness<'static, Self> {
        let mut h = Harness::new_ui_state(
            |ui, state: &mut TwoTabs| {
                properties_edit_controls(ui, &mut state.tabs[state.active]);
            },
            self,
        );
        open_edit_layer(&mut h);
        h
    }
}

fn open_edit_layer<S>(h: &mut Harness<'_, S>) {
    h.run();
    h.get_by_label("Edit Layer").click();
    h.run_steps(3);
}

fn rename(tab: &mut Tab, name: &str) {
    let sel = tab.selection.unwrap();
    apply_tab_ops(
        tab,
        &[EditOp::Rename {
            target: sel,
            name: name.into(),
        }],
        Some("Rename layer"),
        Some(&format!("gui:rename:{sel}")),
    )
    .unwrap();
}

fn drag_widget(h: &mut Harness<'_, Tab>, label: &str, dx: f32) {
    let start = h.get_by_label(label).rect().center();
    h.event(egui::Event::PointerMoved(start));
    h.step();
    h.event(egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    h.event(egui::Event::PointerMoved(start + egui::vec2(dx, 0.0)));
    h.step();
    h.event(egui::Event::PointerButton {
        pos: start + egui::vec2(dx, 0.0),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
}

#[test]
fn a_changed_edit_session_seals_the_coalesced_undo_step() {
    let mut tab = open_tab("structure.fig");
    tab.select(Some(Guid(1, 25)));
    rename(&mut tab, "a");
    rename(&mut tab, "ab");
    assert_eq!(tab.history.undo_len(), 1, "typing in one field coalesces");

    // The field that was focused lost focus: the next edit is a separate step.
    tab.edit_session = Some(egui::Id::new("a field"));
    let mut h = Harness::new_ui_state(|ui, tab| update_edit_session(ui, tab), tab);
    h.run();
    rename(h.state_mut(), "abc");
    assert_eq!(h.state().history.undo_len(), 2);
}

#[test]
fn a_partial_fill_hex_is_kept_while_its_field_has_focus() {
    use egui_kittest::kittest::Queryable;
    // The whole app, so the panel has its fonts and layout.
    let mut h = crate::ui_tests::harness();
    let target = h.state().tabs[0]
        .doc
        .nodes
        .iter()
        .find(|n| n.kind == "ROUNDED_RECTANGLE" && first_solid_srgba(&n.data).is_some())
        .map(|n| n.id)
        .expect("the fixture has a rectangle with a solid fill");
    let before = first_solid_srgba(&h.state().tabs[0].doc.node(target).unwrap().data).unwrap();
    h.state_mut().tabs[0].select(Some(target));
    h.run_steps(3);
    let hex = format!("#{:02X}{:02X}{:02X}", before[0], before[1], before[2]);
    let value =
        |h: &egui_kittest::Harness<'_, crate::App>| h.get_by_label("Fill colour hex").value();
    assert_eq!(value(&h).as_deref(), Some(hex.as_str()));

    // Delete four digits: the field keeps the partial text and the fill does not change.
    h.get_by_label("Fill colour hex").click();
    h.run();
    h.key_press(egui::Key::End);
    for _ in 0..4 {
        h.key_press(egui::Key::Backspace);
    }
    h.run_steps(3);
    assert_eq!(value(&h).as_deref(), Some(&hex[..3]));
    let fill = |h: &egui_kittest::Harness<'_, crate::App>| {
        first_solid_srgba(&h.state().tabs[0].doc.node(target).unwrap().data)
    };
    assert_eq!(fill(&h), Some(before));

    // Completing it commits the new colour.
    h.get_by_label("Fill colour hex").type_text("1234");
    h.run_steps(3);
    let after = fill(&h).unwrap();
    assert_eq!((after[0], after[1], after[2]), (before[0], 0x12, 0x34));
}

/// The first visible solid fill of `data` as sRGB bytes.
fn first_solid_srgba(data: &Val) -> Option<[u8; 4]> {
    let p = data.get("fillPaints")?.items().first()?;
    if p.text("type") != Some("SOLID") {
        return None;
    }
    let c = p.get("color")?;
    let op = p.num("opacity").unwrap_or(1.0);
    Some([
        (c.num("r")? * 255.0).round() as u8,
        (c.num("g")? * 255.0).round() as u8,
        (c.num("b")? * 255.0).round() as u8,
        (c.num("a").unwrap_or(1.0) * op * 255.0).round() as u8,
    ])
}

fn fixture_tab(id: u64) -> Tab {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig");
    let doc = Arc::new(Document::open(&path).unwrap());
    Tab::new(id, path, doc, None, Duration::ZERO)
}

/// The Properties panel's editing parts as the app draws them: Design sections, then history.
fn panel(ui: &mut egui::Ui, tab: &mut Tab) {
    crate::editor::design_sections(ui, tab);
    properties_edit_controls(ui, tab);
}

/// A harness tall enough to show the whole Design panel, with the app's fonts.
fn panel_harness<'a, S: 'a>(
    mut app: impl FnMut(&mut egui::Ui, &mut S) + 'a,
    state: S,
) -> Harness<'a, S> {
    // The builder draws a frame at once; fonts set then take effect from the next one.
    let mut fonts = false;
    let mut h = Harness::builder()
        .with_size(egui::vec2(360.0, 2400.0))
        .build_ui_state(
            move |ui, s| {
                if fonts {
                    app(ui, s);
                } else {
                    crate::theme::install_fonts(ui.ctx());
                    fonts = true;
                }
            },
            state,
        );
    h.run();
    h
}

/// A frame at the page root with horizontal auto layout and the given padding and sizing.
fn auto_layout_frame(tab: &mut Tab, padding: [f64; 4], sizing: Option<&str>) -> Guid {
    let page = tab.page;
    let frame = apply_tab_ops(
        tab,
        &[EditOp::CreateShape {
            id: None,
            kind: "FRAME".into(),
            parent: page,
            name: None,
            x: 100.0,
            y: 120.0,
            width: 240.0,
            height: 120.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        }],
        None,
        None,
    )
    .unwrap()[0];
    apply_tab_ops(
        tab,
        &[EditOp::SetAutoLayout {
            target: frame,
            mode: "HORIZONTAL".into(),
            spacing: Some(8.0),
            counter_spacing: None,
            padding: Some(padding),
            primary_sizing: sizing.map(str::to_string),
            counter_sizing: sizing.map(str::to_string),
            primary_align: None,
            counter_align: None,
            wrap: None,
        }],
        None,
        None,
    )
    .unwrap();
    frame
}

#[test]
fn autolayout_gap_and_direction_preserve_asymmetric_padding_and_fixed_sizing() {
    use egui_kittest::kittest::Queryable;
    let mut tab = fixture_tab(1);
    let frame = auto_layout_frame(&mut tab, [4.0, 20.0, 16.0, 8.0], Some("FIXED"));
    tab.select(Some(frame));
    let mut h = panel_harness(panel, tab);

    let keeps_padding_and_sizing = |data: &Val| {
        assert_eq!(data.num("stackVerticalPadding"), Some(4.0));
        assert_eq!(data.num("stackPaddingRight"), Some(20.0));
        assert_eq!(data.num("stackPaddingBottom"), Some(16.0));
        assert_eq!(data.num("stackHorizontalPadding"), Some(8.0));
        assert_eq!(data.text("stackPrimarySizing"), Some("FIXED"));
        assert_eq!(data.text("stackCounterSizing"), Some("FIXED"));
    };
    // Edit Gap only: asymmetric right/bottom padding and FIXED sizing must survive.
    drag_widget(&mut h, "Gap scrub", 10.0);
    let data = &h.state().doc.node(frame).unwrap().data;
    assert_ne!(
        data.num("stackSpacing"),
        Some(8.0),
        "gap should have changed"
    );
    keeps_padding_and_sizing(data);

    // Switching horizontal -> vertical must keep them too.
    h.get_by_label("Vertical layout").click();
    h.run_steps(2);
    let data = &h.state().doc.node(frame).unwrap().data;
    assert_eq!(data.text("stackMode"), Some("VERTICAL"));
    keeps_padding_and_sizing(data);
    let gap = data.num("stackSpacing");

    h.get_by_label("Remove auto layout").click();
    h.run_steps(2);
    assert_eq!(
        h.state().doc.node(frame).unwrap().data.text("stackMode"),
        Some("NONE")
    );
    h.get_by_label("Add auto layout").click();
    h.run_steps(2);
    let data = &h.state().doc.node(frame).unwrap().data;
    assert_eq!(data.text("stackMode"), Some("VERTICAL"));
    assert_eq!(data.num("stackSpacing"), gap);
    keeps_padding_and_sizing(data);
}

#[test]
fn fill_hex_draft_is_isolated_across_tabs_and_document_revisions() {
    use egui_kittest::kittest::Queryable;
    let target = Guid(1, 34);
    let filled = |id, hex: &str| {
        let mut tab = fixture_tab(id);
        apply_tab_ops(
            &mut tab,
            &[EditOp::SetSolidFill {
                target,
                hex: Some(hex.into()),
            }],
            None,
            None,
        )
        .unwrap();
        tab.select(Some(target));
        tab
    };

    struct TwoTabs {
        active: usize,
        tabs: [Tab; 2],
    }
    let mut h = panel_harness(
        |ui, state: &mut TwoTabs| panel(ui, &mut state.tabs[state.active]),
        TwoTabs {
            active: 0,
            tabs: [filled(1, "#112233"), filled(2, "#AA5500")],
        },
    );
    let value = |h: &Harness<'_, TwoTabs>| h.get_by_label("Fill colour hex").value();
    let partial = |h: &mut Harness<'_, TwoTabs>| {
        h.get_by_label("Fill colour hex").click();
        h.run();
        h.key_press(egui::Key::End);
        for _ in 0..4 {
            h.key_press(egui::Key::Backspace);
        }
        h.run_steps(3);
    };
    assert_eq!(value(&h).as_deref(), Some("#112233"));

    // Leave a partial draft in tab 1's Fill hex field.
    partial(&mut h);
    assert_eq!(value(&h).as_deref(), Some("#11"));

    // Switch to tab 2 (same node Guid): must show tab 2's fill, not tab 1's draft.
    h.state_mut().active = 1;
    h.run_steps(2);
    assert_eq!(
        value(&h).as_deref(),
        Some("#AA5500"),
        "tab 2 must not inherit tab 1's partial fill hex draft"
    );

    // Return to tab 1, focus a partial draft, then apply an external fill edit (new revision).
    h.state_mut().active = 0;
    h.run_steps(2);
    partial(&mut h);
    assert_eq!(value(&h).as_deref(), Some("#11"));
    apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[EditOp::SetSolidFill {
            target,
            hex: Some("#44CC88".into()),
        }],
        None,
        None,
    )
    .unwrap();
    h.run_steps(2);
    assert_eq!(
        value(&h).as_deref(),
        Some("#44CC88"),
        "a document revision change must supersede a stale fill hex draft"
    );
}

#[test]
fn switching_inner_instance_text_starts_a_new_undo_step() {
    use egui_kittest::kittest::Queryable;
    use figstudio_fig::resolve::InstancePath;

    let mut tab = fixture_tab(1);
    // Duplicate the TEXT node (1:42) inside the SYMBOL so instance 1:38 has two inner texts.
    let second_text = apply_tab_ops(
        &mut tab,
        &[EditOp::DuplicateNode {
            target: Guid(1, 42),
            dx: 0.0,
            dy: 20.0,
        }],
        None,
        None,
    )
    .unwrap()[0];
    tab.history = figstudio_fig::edit::History::new(20);

    let instance = Guid(1, 38);
    let path_a = InstancePath::new(vec![instance, Guid(1, 42)]).unwrap();
    let path_b = InstancePath::new(vec![instance, second_text]).unwrap();
    tab.select(Some(instance));
    tab.set_inner(Some(path_a));

    let mut h = panel_harness(panel, tab);
    h.get_by_label("Instance text override").click();
    h.run();
    h.get_by_label("Instance text override").type_text("1");
    h.run_steps(2);
    assert_eq!(h.state().history.undo_len(), 1);

    // Switch inner target inside the SAME instance and type without changing outer selection.
    h.state_mut().set_inner(Some(path_b));
    h.run_steps(2);
    h.get_by_label("Instance text override").click();
    h.run();
    h.get_by_label("Instance text override").type_text("2");
    h.run_steps(2);
    assert_eq!(
        h.state().history.undo_len(),
        2,
        "editing a different inner text node in the same instance must not coalesce with the previous inner text"
    );
}

fn drag_widget<S>(h: &mut Harness<'_, S>, label: &str, dx: f32) {
    use egui_kittest::kittest::Queryable;
    // kittest matches a `Label` node by its text, so the scrub's accessible name is checked here.
    let start = h
        .get_by(|n| n.label().as_deref() == Some(label))
        .rect()
        .center();
    h.event(egui::Event::PointerMoved(start));
    h.step();
    h.event(egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    h.event(egui::Event::PointerMoved(start + egui::vec2(dx, 0.0)));
    h.step();
    h.event(egui::Event::PointerButton {
        pos: start + egui::vec2(dx, 0.0),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
}

#[test]
fn dragging_numeric_fields_while_text_field_has_focus_keeps_separate_undo_steps() {
    use egui_kittest::kittest::Queryable;
    let mut tab = fixture_tab(1);
    let frame = auto_layout_frame(&mut tab, [12.0; 4], None);
    tab.history = figstudio_fig::edit::History::new(20);
    tab.select(Some(frame));
    let mut h = panel_harness(panel, tab);

    // Focus Layer name so a focused field is part of the session across the scrubs.
    h.get_by_label("Layer name").click();
    h.run_steps(2);

    drag_widget(&mut h, "X position scrub", 12.0);
    assert_eq!(h.state().history.undo_len(), 1);
    drag_widget(&mut h, "Y position scrub", 12.0);
    assert_eq!(
        h.state().history.undo_len(),
        2,
        "scrubbing Y after X must be a separate undo step"
    );
    drag_widget(&mut h, "X position scrub", 10.0);
    assert_eq!(
        h.state().history.undo_len(),
        3,
        "a second scrub of X must be a separate undo step"
    );
    drag_widget(&mut h, "Gap scrub", 10.0);
    assert_eq!(h.state().history.undo_len(), 4);
    let gap_after = h.state().doc.node(frame).unwrap().data.num("stackSpacing");
    drag_widget(&mut h, "Left padding scrub", 10.0);
    assert_eq!(
        h.state().history.undo_len(),
        5,
        "scrubbing a padding after Gap must be a separate undo step"
    );

    // Undoing once restores only the padding and preserves the Gap edit.
    undo_tab(h.state_mut()).unwrap();
    let data = &h.state().doc.node(frame).unwrap().data;
    assert_eq!(data.num("stackHorizontalPadding"), Some(12.0));
    assert_eq!(data.num("stackSpacing"), gap_after);
}

#[test]
fn switching_tabs_isolates_in_progress_drag_value_and_name_edits() {
    use egui_kittest::kittest::Queryable;
    let target = Guid(1, 34);
    let moved = |id, x| {
        let mut tab = fixture_tab(id);
        apply_tab_ops(
            &mut tab,
            &[EditOp::Move {
                target,
                x,
                y: 50.0,
                relative: false,
            }],
            None,
            None,
        )
        .unwrap();
        tab.select(Some(target));
        tab
    };

    struct TwoTabs {
        active: usize,
        tabs: [Tab; 2],
    }
    let mut h = panel_harness(
        |ui, state: &mut TwoTabs| panel(ui, &mut state.tabs[state.active]),
        TwoTabs {
            active: 0,
            tabs: [moved(1, 100.0), moved(2, 250.0)],
        },
    );

    // Click X position on Tab 1 and type an uncommitted draft ("-") without pressing Enter.
    h.get_by_label("X position").click();
    h.run_steps(2);
    h.event(egui::Event::Text("-".into()));
    h.run_steps(2);
    assert!(
        h.get_by_label("X position").is_focused(),
        "Tab 1's X position should have keyboard focus while editing"
    );

    // Switch to Tab 2 (as Ctrl+Tab does, without clicking away from the panel).
    h.state_mut().active = 1;
    h.run_steps(2);
    assert!(
        !h.get_by_label("X position").is_focused(),
        "switching tabs must not transfer Tab 1's X position focus onto Tab 2"
    );
    // Typing after switching tabs must not edit Tab 2's X coordinate through leaked focus.
    h.event(egui::Event::Text("999".into()));
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    let (tab2_x, ..) = local_xywh(&h.state().tabs[1].doc.node(target).unwrap().data);
    assert!(
        (tab2_x - 250.0).abs() < 1e-3,
        "Tab 2's X coordinate must remain 250, got {tab2_x}"
    );

    h.state_mut().active = 0;
    h.run_steps(2);
    let name = h.state().tabs[1].doc.node(target).unwrap().name.clone();
    h.get_by_label("Layer name").click();
    h.run_steps(2);
    h.get_by_label("Layer name").type_text("draft");
    h.run_steps(2);
    assert!(h.get_by_label("Layer name").is_focused());

    h.state_mut().active = 1;
    h.run_steps(2);
    let field = h.get_by_label("Layer name");
    assert!(!field.is_focused());
    assert_eq!(field.value().as_deref(), Some(name.as_str()));
}
