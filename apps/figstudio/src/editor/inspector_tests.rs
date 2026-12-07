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
    let mut tab = open_tab("structure.fig");
    let target = tab
        .doc
        .nodes
        .iter()
        .find(|n| n.kind == "RECTANGLE" && first_solid_srgba(&n.data).is_some())
        .or_else(|| {
            tab.doc
                .nodes
                .iter()
                .find(|n| first_solid_srgba(&n.data).is_some())
        })
        .map(|n| n.id)
        .expect("the fixture has a layer with a solid fill");
    let before = first_solid_srgba(&tab.doc.node(target).unwrap().data).unwrap();
    tab.select(Some(target));
    let mut h = Harness::new_ui_state(properties_edit_controls, tab);
    open_edit_layer(&mut h);
    let hex = format!("#{:02X}{:02X}{:02X}", before[0], before[1], before[2]);
    let value = |h: &Harness<'_, Tab>| h.get_by_label("Fill colour hex").value();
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
    let fill = |h: &Harness<'_, Tab>| first_solid_srgba(&h.state().doc.node(target).unwrap().data);
    assert_eq!(fill(&h), Some(before));

    // Completing it commits the new colour.
    h.get_by_label("Fill colour hex").type_text("1234");
    h.run_steps(3);
    let after = fill(&h).unwrap();
    assert_eq!((after[0], after[1], after[2]), (before[0], 0x12, 0x34));
}

#[test]
fn autolayout_gap_and_direction_preserve_asymmetric_padding_and_fixed_sizing() {
    let mut tab = open_tab("structure.fig");
    let frame = make_frame(&mut tab, 10.0, 10.0, 240.0, 120.0);
    set_autolayout(
        &mut tab,
        frame,
        "HORIZONTAL",
        Some(8.0),
        None,
        Some([4.0, 20.0, 16.0, 8.0]),
        true,
    );
    tab.select(Some(frame));

    let mut h = Harness::new_ui_state(properties_edit_controls, tab);
    open_edit_layer(&mut h);

    // Edit Gap only: asymmetric right/bottom padding and FIXED sizing must survive.
    drag_widget(&mut h, "Auto-layout gap", 10.0);
    let data = &h.state().doc.node(frame).unwrap().data;
    assert_ne!(
        data.num("stackSpacing"),
        Some(8.0),
        "gap should have changed"
    );
    assert_eq!(data.num("stackVerticalPadding"), Some(4.0));
    assert_eq!(data.num("stackPaddingRight"), Some(20.0));
    assert_eq!(data.num("stackPaddingBottom"), Some(16.0));
    assert_eq!(data.num("stackHorizontalPadding"), Some(8.0));
    assert_eq!(data.text("stackPrimarySizing"), Some("FIXED"));
    assert_eq!(data.text("stackCounterSizing"), Some("FIXED"));

    // Switching Horiz -> Vert must also preserve FIXED sizing and asymmetric padding.
    h.get_by_label("Vert").click();
    h.run_steps(2);
    let data = &h.state().doc.node(frame).unwrap().data;
    assert_eq!(data.text("stackMode"), Some("VERTICAL"));
    assert_eq!(data.num("stackVerticalPadding"), Some(4.0));
    assert_eq!(data.num("stackPaddingRight"), Some(20.0));
    assert_eq!(data.num("stackPaddingBottom"), Some(16.0));
    assert_eq!(data.num("stackHorizontalPadding"), Some(8.0));
    assert_eq!(data.text("stackPrimarySizing"), Some("FIXED"));
    assert_eq!(data.text("stackCounterSizing"), Some("FIXED"));
}

#[test]
fn fill_hex_draft_is_isolated_across_tabs_and_document_revisions() {
    let target = Guid(1, 34);
    let set_fill = |tab: &mut Tab, hex: &str| {
        apply_tab_ops(
            tab,
            &[EditOp::SetSolidFill {
                target,
                hex: Some(hex.into()),
            }],
            None,
            None,
        )
        .unwrap();
    };
    let mut h = TwoTabs::open(
        target,
        |t1| set_fill(t1, "#112233"),
        |t2| set_fill(t2, "#AA5500"),
    )
    .harness();
    assert_eq!(
        h.get_by_label("Fill colour hex").value().as_deref(),
        Some("#112233")
    );

    let trim_four = |h: &mut Harness<'_, TwoTabs>| {
        h.get_by_label("Fill colour hex").click();
        h.run();
        h.key_press(egui::Key::End);
        for _ in 0..4 {
            h.key_press(egui::Key::Backspace);
        }
        h.run_steps(3);
    };

    // Leave a partial draft in tab 1's Fill hex field.
    trim_four(&mut h);
    assert_eq!(
        h.get_by_label("Fill colour hex").value().as_deref(),
        Some("#11")
    );

    // Switch to tab 2 (same node Guid): must show tab 2's fill, not tab 1's draft.
    h.state_mut().active = 1;
    h.run_steps(2);
    assert_eq!(
        h.get_by_label("Fill colour hex").value().as_deref(),
        Some("#AA5500"),
        "tab 2 must not inherit tab 1's partial fill hex draft"
    );

    // Return to tab 1, focus a partial draft, then apply an external fill edit (new revision).
    h.state_mut().active = 0;
    h.run_steps(2);
    trim_four(&mut h);
    assert_eq!(
        h.get_by_label("Fill colour hex").value().as_deref(),
        Some("#11")
    );

    set_fill(&mut h.state_mut().tabs[0], "#44CC88");
    h.run_steps(2);
    assert_eq!(
        h.get_by_label("Fill colour hex").value().as_deref(),
        Some("#44CC88"),
        "a document revision change must supersede a stale fill hex draft"
    );
}

#[test]
fn switching_inner_instance_text_starts_a_new_undo_step() {
    let mut tab = open_tab("structure.fig");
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

    let mut h = Harness::new_ui_state(properties_edit_controls, tab);
    h.run();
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

#[test]
fn dragging_numeric_fields_while_text_field_has_focus_keeps_separate_undo_steps() {
    let mut tab = open_tab("structure.fig");
    let frame = make_frame(&mut tab, 100.0, 120.0, 240.0, 120.0);
    set_autolayout(
        &mut tab,
        frame,
        "HORIZONTAL",
        Some(8.0),
        None,
        Some([12.0; 4]),
        false,
    );
    tab.history = figstudio_fig::edit::History::new(20);
    tab.select(Some(frame));

    let mut h = Harness::new_ui_state(properties_edit_controls, tab);
    open_edit_layer(&mut h);

    // Focus Layer name so ctx.memory().focused() stays Some(layer_name) across DragValue drags.
    h.get_by_label("Layer name").click();
    h.run_steps(2);

    drag_widget(&mut h, "Position X", 12.0);
    assert_eq!(h.state().history.undo_len(), 1);
    drag_widget(&mut h, "Position Y", 12.0);
    assert_eq!(
        h.state().history.undo_len(),
        2,
        "dragging Position Y after Position X while Layer name has focus must be a separate undo step"
    );
    drag_widget(&mut h, "Position X", 10.0);
    assert_eq!(
        h.state().history.undo_len(),
        3,
        "a second drag of Position X while Layer name has focus must be a separate undo step"
    );
    drag_widget(&mut h, "Auto-layout gap", 10.0);
    assert_eq!(h.state().history.undo_len(), 4);
    let gap_after = h.state().doc.node(frame).unwrap().data.num("stackSpacing");
    drag_widget(&mut h, "Auto-layout horizontal padding", 10.0);
    assert_eq!(
        h.state().history.undo_len(),
        5,
        "dragging PadX after Gap while Layer name has focus must be a separate undo step"
    );

    // Undoing once restores only PadX and preserves the Gap edit.
    undo_tab(h.state_mut()).unwrap();
    let data = &h.state().doc.node(frame).unwrap().data;
    assert_eq!(data.num("stackHorizontalPadding"), Some(12.0));
    assert_eq!(data.num("stackSpacing"), gap_after);
}

#[test]
fn switching_tabs_isolates_in_progress_drag_value_and_name_edits() {
    let target = Guid(1, 34);
    let move_x = |tab: &mut Tab, x: f64| {
        apply_tab_ops(
            tab,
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
    };
    let mut h = TwoTabs::open(target, |t1| move_x(t1, 100.0), |t2| move_x(t2, 250.0)).harness();

    // 1. Click Position X on Tab 1 and type an uncommitted draft ("-") without pressing Enter.
    h.get_by_label("Position X").click();
    h.run_steps(2);
    h.event(egui::Event::Text("-".into()));
    h.run_steps(2);
    assert!(
        h.get_by_label("Position X").is_focused(),
        "Tab 1's Position X should have keyboard focus while editing"
    );

    // Switch to Tab 2 (as Ctrl+Tab does, without clicking away from the inspector).
    h.state_mut().active = 1;
    h.run_steps(2);
    assert!(
        !h.get_by_label("Position X").is_focused(),
        "switching tabs must not transfer Tab 1's Position X focus onto Tab 2"
    );
    h.event(egui::Event::Text("999".into()));
    h.run_steps(2);
    let (tab2_x, ..) = local_xywh(&h.state().tabs[1].doc.node(target).unwrap().data);
    assert!(
        (tab2_x - 250.0).abs() < 1e-3,
        "Tab 2's X coordinate must remain 250, got {tab2_x}"
    );

    // 2. Focus Layer name on Tab 1 and switch to Tab 2: typing must not rename Tab 2's layer.
    h.state_mut().active = 0;
    h.run_steps(2);
    let tab2_name = h.state().tabs[1].doc.node(target).unwrap().name.clone();
    h.get_by_label("Layer name").click();
    h.run_steps(2);
    assert!(
        h.get_by_label("Layer name").is_focused(),
        "Tab 1's Layer name should have keyboard focus"
    );
    h.state_mut().active = 1;
    h.run_steps(2);
    assert!(
        !h.get_by_label("Layer name").is_focused(),
        "switching tabs must not transfer Tab 1's Layer name focus onto Tab 2"
    );
    h.event(egui::Event::Text("leaked".into()));
    h.run_steps(2);
    assert_eq!(
        h.state().tabs[1].doc.node(target).unwrap().name,
        tab2_name,
        "Tab 2's layer name must not be modified through leaked focus"
    );
}

#[test]
fn autolayout_grid_inspector_reads_and_edits_column_and_row_gaps() {
    let mut tab = open_tab("stacks_wrap.fig");
    let frame = make_frame(&mut tab, 10.0, 10.0, 240.0, 160.0);
    set_autolayout(
        &mut tab,
        frame,
        "GRID",
        Some(24.0),
        Some(16.0),
        Some([12.0; 4]),
        true,
    );
    tab.history = figstudio_fig::edit::History::new(20);
    tab.select(Some(frame));

    let mut h = Harness::new_ui_state(properties_edit_controls, tab);
    open_edit_layer(&mut h);

    // Dragging Auto-layout gap right by +10 increments gridColumnGap from 24 (not default 8).
    drag_widget(&mut h, "Auto-layout gap", 10.0);
    let data = &h.state().doc.node(frame).unwrap().data;
    let col_gap_after = data.num("gridColumnGap").expect("gridColumnGap set");
    assert!(
        col_gap_after > 24.0,
        "dragging GRID gap right must increase gridColumnGap from 24.0, got {col_gap_after}"
    );
    assert_eq!(data.num("gridRowGap"), Some(16.0));
    assert_eq!(data.num("stackSpacing"), None);
    assert_eq!(h.state().history.undo_len(), 1);

    // Dragging Auto-layout row gap right increments gridRowGap from 16 as undo step #2.
    drag_widget(&mut h, "Auto-layout row gap", 10.0);
    let data = &h.state().doc.node(frame).unwrap().data;
    let row_gap_after = data.num("gridRowGap").expect("gridRowGap set");
    assert!(
        row_gap_after > 16.0,
        "dragging GRID row gap right must increase gridRowGap from 16.0, got {row_gap_after}"
    );
    assert_eq!(data.num("gridColumnGap"), Some(col_gap_after));
    assert_eq!(data.num("stackSpacing"), None);
    assert_eq!(h.state().history.undo_len(), 2);

    // A GRID frame with unset gridColumnGap / gridRowGap starts from 0 (not 8).
    let unset_frame = make_frame(h.state_mut(), 300.0, 10.0, 200.0, 120.0);
    set_autolayout(
        h.state_mut(),
        unset_frame,
        "GRID",
        None,
        None,
        Some([12.0; 4]),
        true,
    );
    h.state_mut().select(Some(unset_frame));
    h.run_steps(3);
    drag_widget(&mut h, "Auto-layout gap", 10.0);
    let unset_col_gap = h
        .state()
        .doc
        .node(unset_frame)
        .unwrap()
        .data
        .num("gridColumnGap")
        .expect("gridColumnGap written after drag");
    assert!(
        unset_col_gap > 0.0 && unset_col_gap <= 12.0,
        "unset GRID gap must start from 0.0 rather than 8.0 (+10 drag -> ~10, not ~18), got {unset_col_gap}"
    );
}

#[test]
fn switching_active_autolayout_with_unset_gap_to_horiz_or_vert_keeps_zero_gap() {
    let mut tab = open_tab("stacks_wrap.fig");
    let specs = [
        (
            Some(("HORIZONTAL", None, None)),
            "Vert",
            "VERTICAL",
            0.0_f32,
            "switching active HORIZONTAL with unset gap to Vert must preserve 0.0, not jump to 8.0",
        ),
        (
            Some(("GRID", None, None)),
            "Horiz",
            "HORIZONTAL",
            0.0_f32,
            "switching active GRID with unset gap to Horiz must preserve 0.0, not jump to 8.0",
        ),
        (
            Some(("GRID", Some(24.0), Some(16.0))),
            "Horiz",
            "HORIZONTAL",
            24.0_f32,
            "switching active GRID with gridColumnGap=24 to Horiz must carry over 24.0",
        ),
        (
            None,
            "Horiz",
            "HORIZONTAL",
            8.0_f32,
            "enabling Auto-Layout from NONE with unset gap must still default to 8.0",
        ),
    ];

    let frames: Vec<Guid> = specs
        .iter()
        .enumerate()
        .map(|(i, &(initial, ..))| {
            let f = make_frame(&mut tab, 10.0 + (i as f64) * 230.0, 10.0, 200.0, 120.0);
            if let Some((mode, spacing, counter)) = initial {
                set_autolayout(&mut tab, f, mode, spacing, counter, Some([12.0; 4]), true);
            }
            f
        })
        .collect();
    assert_eq!(
        tab.doc.node(frames[0]).unwrap().data.num("stackSpacing"),
        None
    );

    tab.select(Some(frames[0]));
    let mut h = Harness::new_ui_state(properties_edit_controls, tab);
    open_edit_layer(&mut h);

    for (frame, &(_, button, want_mode, want_gap, msg)) in frames.into_iter().zip(&specs) {
        h.state_mut().select(Some(frame));
        h.run_steps(3);
        h.get_by_label(button).click();
        h.run_steps(2);
        let data = &h.state().doc.node(frame).unwrap().data;
        assert_eq!(data.text("stackMode"), Some(want_mode));
        assert_eq!(data.num("stackSpacing"), Some(want_gap), "{msg}");
    }
}
