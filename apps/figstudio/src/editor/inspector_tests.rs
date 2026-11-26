//! Inspector edits: a new edit session starts a new undo step, drafts stay isolated across
//! tabs/revisions, and Auto-Layout controls preserve asymmetric padding, sizing, and gaps.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use figstudio_fig::resolve::InstancePath;
use figstudio_fig::{Document, Guid};

use crate::editor::apply_tab_ops;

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
    let mut h = Harness::new_ui_state(properties_edit_controls, tab);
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
