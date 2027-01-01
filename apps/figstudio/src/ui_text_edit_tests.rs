//! Editing text on the canvas in the real app: typing goes to the text (not to the tool and
//! delete shortcuts), and the Design panel styles a selected range.
use egui::{Event, Key, Modifiers};

use super::design::type_into;
use super::text_select::{double_click, key};
use super::*;

const TEXT: Guid = Guid(1, 42);

fn characters(h: &Harness<'_, App>) -> String {
    crate::text_select::characters(&h.state().tabs[0].doc.node(TEXT).unwrap().data).to_string()
}

fn edit_text() -> (Harness<'static, App>, Vec<String>) {
    let (mut h, mut c) = (harness_fixture(FIXTURE, 1.0 / 60.0), Vec::new());
    let at = centre_of(&h, TEXT);
    double_click(&mut h, &mut c, at);
    assert!(h.state().tabs[0].text_select.is_some(), "text mode");
    (h, c)
}

#[test]
fn typing_edits_the_text_and_backspace_never_deletes_the_layer() {
    let (mut h, mut c) = edit_text();
    key(&mut h, &mut c, Key::End, Modifiers::NONE);
    // "r" is the Rectangle tool's key; here it is a letter.
    h.event(Event::Key {
        key: Key::R,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    h.event(Event::Text("r".into()));
    h.run_steps(2);
    assert_eq!(characters(&h), "ABCr");
    assert_eq!(
        h.state().tool,
        crate::canvas::Tool::Select,
        "no tool picked"
    );
    key(&mut h, &mut c, Key::Backspace, Modifiers::NONE);
    key(&mut h, &mut c, Key::Backspace, Modifiers::NONE);
    assert_eq!(characters(&h), "AB");
    assert!(
        h.state().tabs[0].doc.node(TEXT).is_some(),
        "the layer stays"
    );
    // ⌘Z still undoes (the whole typing run).
    key(&mut h, &mut c, Key::Z, Modifiers::COMMAND);
    assert_eq!(characters(&h), "ABC");
}

#[test]
fn canvas_ime_commit_updates_text_and_undoes_as_one_edit() {
    let (mut h, mut c) = edit_text();
    key(&mut h, &mut c, Key::End, Modifiers::NONE);
    let ime = h.output().platform_output.ime.expect("canvas IME output");
    let canvas = h.state().tabs[0].canvas_rect.unwrap();
    assert!(canvas.contains(ime.cursor_rect.center()));
    let before = h.state().tabs[0].history.undo_len();
    let original = characters(&h);
    // Synthetic Japanese composition and commit, delivered as egui IME events.
    h.event(Event::Ime(egui::ImeEvent::Preedit {
        text: "にほん".into(),
        active_range_chars: Some(0..3),
    }));
    h.run_steps(2);
    assert_eq!(characters(&h), original);
    assert_eq!(h.state().tabs[0].history.undo_len(), before);
    h.event(Event::Ime(egui::ImeEvent::Commit("日本".into())));
    h.run_steps(2);
    assert_eq!(characters(&h), format!("{original}日本"));
    assert_eq!(h.state().tabs[0].history.undo_len(), before + 1);
    key(&mut h, &mut c, Key::Z, Modifiers::COMMAND);
    assert_eq!(characters(&h), original);
}

#[test]
fn word_arrows_move_and_extend_the_caret_without_editing_text() {
    use egui::os::OperatingSystem;

    let (mut h, mut c) = edit_text();
    let text = "café  λambda";
    key(&mut h, &mut c, Key::A, Modifiers::COMMAND);
    h.event(Event::Text(text.into()));
    h.run_steps(2);
    assert_eq!(characters(&h), text);
    let revision = h.state().tabs[0].doc.revision;
    let caret = |h: &Harness<'_, App>| {
        let selection = h.state().tabs[0].text_select.unwrap();
        (selection.anchor, selection.head)
    };

    h.ctx.set_os(OperatingSystem::Mac);
    key(&mut h, &mut c, Key::ArrowLeft, Modifiers::ALT);
    assert_eq!(
        caret(&h),
        ("café  ".len(), "café  ".len()),
        "Option-Left reaches the previous word start"
    );
    key(&mut h, &mut c, Key::ArrowLeft, Modifiers::ALT);
    assert_eq!(caret(&h), (0, 0));
    key(
        &mut h,
        &mut c,
        Key::ArrowRight,
        Modifiers::ALT | Modifiers::SHIFT,
    );
    assert_eq!(caret(&h), (0, "café".len()));

    h.ctx.set_os(OperatingSystem::Windows);
    key(
        &mut h,
        &mut c,
        Key::ArrowRight,
        Modifiers::CTRL | Modifiers::COMMAND | Modifiers::SHIFT,
    );
    assert_eq!(caret(&h), (0, text.len()));
    assert_eq!(h.state().tabs[0].doc.revision, revision);
}

#[test]
fn undo_after_inserting_at_a_word_boundary_keeps_a_valid_utf8_caret() {
    let (mut h, mut c) = edit_text();
    let text = "café  λambda";
    h.ctx.set_os(egui::os::OperatingSystem::Mac);
    key(&mut h, &mut c, Key::A, Modifiers::COMMAND);
    h.event(Event::Text(text.into()));
    h.run_steps(2);
    key(&mut h, &mut c, Key::ArrowLeft, Modifiers::ALT);
    h.event(Event::Text("x".into()));
    h.run_steps(2);
    assert_eq!(characters(&h), "café  xλambda");
    key(&mut h, &mut c, Key::Z, Modifiers::COMMAND);
    assert_eq!(characters(&h), text);
    let selection = h.state().tabs[0]
        .text_select
        .expect("text mode stays active");
    assert_eq!(
        (selection.anchor, selection.head),
        ("café  ".len(), "café  ".len())
    );
}

#[test]
fn double_click_in_text_mode_selects_the_clicked_word() {
    let (mut h, mut c) = edit_text();
    let text = "café  λambda";
    key(&mut h, &mut c, Key::A, Modifiers::COMMAND);
    h.event(Event::Text(text.into()));
    h.run_steps(24);

    let tab = &h.state().tabs[0];
    let (_, transform, data) = tab.text_layout().unwrap();
    let start = "café  ".len();
    let (left, top, bottom) = crate::text_select::caret(&data, start).unwrap();
    let (right, _, _) = crate::text_select::caret(&data, start + 'λ'.len_utf8()).unwrap();
    let page =
        transform * figstudio_render::kurbo::Point::new((left + right) / 2.0, (top + bottom) / 2.0);
    let at = tab.view.to_screen(
        tab.canvas_rect.unwrap().min,
        Pos2::new(page.x as f32, page.y as f32),
    );
    double_click(&mut h, &mut c, at);
    assert_eq!(
        h.state().tabs[0].selected_text().as_deref(),
        Some("λambda"),
        "double-click selects the clicked word"
    );
    h.event(Event::Text("x".into()));
    h.run_steps(2);
    assert_eq!(characters(&h), "café  x");
    key(&mut h, &mut c, Key::Z, Modifiers::COMMAND);
    assert_eq!(characters(&h), text);
}

#[test]
fn editing_fill_colour_with_text_selected_only_colours_that_range() {
    let (mut h, _) = edit_text();
    let tab = &mut h.state_mut().tabs[0];
    crate::editor::apply_tab_ops(
        tab,
        &[figstudio_fig::edit::EditOp::SetSolidFill {
            target: TEXT,
            hex: Some("#000000".into()),
        }],
        None,
        None,
    )
    .unwrap();
    let before = tab
        .doc
        .node(TEXT)
        .unwrap()
        .data
        .get("fillPaints")
        .unwrap()
        .clone();
    let undo_depth = tab.history.undo_len();
    tab.text_select = Some(crate::text_select::Selection {
        node: TEXT,
        anchor: 1,
        head: 3,
    });
    h.run_steps(2);
    type_into(&mut h, "Fill colour hex", "#FF0000");
    let tab = &mut h.state_mut().tabs[0];
    let data = &tab.doc.node(TEXT).unwrap().data;
    assert_eq!(
        data.get("fillPaints"),
        Some(&before),
        "range fill must leave the layer's base fill intact"
    );
    let runs = data
        .path(&["textData", "characterStyleIDs"])
        .unwrap()
        .items();
    assert_eq!(runs[0].as_u32(), Some(0));
    let run = runs[1].as_u32().filter(|&id| id != 0).unwrap();
    assert_eq!(runs[2].as_u32(), Some(run));
    let style = data
        .path(&["textData", "styleOverrideTable"])
        .unwrap()
        .items()
        .iter()
        .find(|style| style.get("styleID").and_then(figstudio_fig::Val::as_u32) == Some(run))
        .unwrap();
    let colour = style.get("fillPaints").unwrap().items()[0]
        .get("color")
        .unwrap();
    assert_eq!(
        (colour.num("r"), colour.num("g"), colour.num("b")),
        (Some(1.0), Some(0.0), Some(0.0))
    );
    assert_eq!(tab.history.undo_len(), undo_depth + 1);
    tab.text_select.as_mut().unwrap().anchor = 0;
    h.run_steps(2);
    assert!(
        h.query_by_label("Mixed").is_some(),
        "the range has the layer fill and the run fill"
    );
    let tab = &mut h.state_mut().tabs[0];
    crate::editor::undo_tab(tab).unwrap();
    assert!(
        tab.doc
            .node(TEXT)
            .unwrap()
            .data
            .path(&["textData", "styleOverrideTable"])
            .is_none()
    );
}

#[test]
fn typography_fields_show_the_selected_runs_and_report_mixed_values() {
    use egui_kittest::kittest::NodeT;
    use figstudio_fig::edit::{EditOp, text_runs::TextStyleRunPatch};

    let (mut h, _) = edit_text();
    let tab = &mut h.state_mut().tabs[0];
    let base = tab.doc.node(TEXT).unwrap().data.num("fontSize").unwrap();
    assert_ne!(base, 40.0);
    crate::editor::apply_tab_ops(
        tab,
        &[EditOp::StyleTextRange {
            target: TEXT,
            utf16_start: 1,
            utf16_end: 3,
            style: TextStyleRunPatch {
                font_family: Some("Inter".into()),
                font_style: Some("Bold".into()),
                font_size: Some(40.0),
                line_height_px: Some(50.0),
                letter_spacing_px: Some(f64::from(base) * 0.1),
                ..Default::default()
            },
        }],
        None,
        None,
    )
    .unwrap();
    tab.text_select = Some(crate::text_select::Selection {
        node: TEXT,
        anchor: 1,
        head: 3,
    });
    h.run_steps(3);
    reveal(&mut h, "Font size");
    assert_eq!(
        h.get_by_label("Font size").value().as_deref(),
        Some("40"),
        "the panel reads the selected run's font size"
    );
    assert_eq!(h.get_by_label("Line height").value().as_deref(), Some("50"));
    assert_eq!(
        h.get_by_label("Letter spacing").value().as_deref(),
        Some("10")
    );
    for (id, expected) in [("design.font", "Inter"), ("design.font-style", "Bold")] {
        let field = h
            .root()
            .children_recursive()
            .find(|n| n.accesskit_node().data().author_id() == Some(id))
            .expect("range font field");
        assert_eq!(field.value().as_deref(), Some(expected));
    }
    h.state_mut().tabs[0].text_select.as_mut().unwrap().anchor = 0;
    h.run_steps(3);
    assert_eq!(
        h.get_by_label("Font size").value().as_deref(),
        Some(""),
        "mixed runs do not display a single font size"
    );
    h.state_mut().tabs[0].text_select = None;
    h.run_steps(3);
    assert_eq!(
        h.get_by_label("Font size")
            .value()
            .unwrap()
            .parse::<f32>()
            .unwrap(),
        base
    );
}

#[test]
fn truncate_switch_and_max_lines_store_the_text_truncation() {
    let (mut h, _) = edit_text();
    reveal(&mut h, "Truncate text");
    h.get_by_label("Truncate text").click();
    h.run_steps(3);
    let data = &h.state().tabs[0].doc.node(TEXT).unwrap().data;
    assert_eq!(data.text("textTruncation"), Some("ENDING"));
    type_into(&mut h, "Max lines", "2");
    let data = &h.state().tabs[0].doc.node(TEXT).unwrap().data;
    assert_eq!(data.text("textTruncation"), Some("ENDING"));
    assert_eq!(data.num("maxLines"), Some(2.0));
    type_into(&mut h, "Max lines", "0");
    let data = &h.state().tabs[0].doc.node(TEXT).unwrap().data;
    assert_eq!(data.num("maxLines"), Some(1.0), "below one clamps to one");
}

#[test]
fn the_panel_styles_only_the_selected_range() {
    let (mut h, _) = edit_text();
    h.state_mut().tabs[0].text_select = Some(crate::text_select::Selection {
        node: TEXT,
        anchor: 1,
        head: 3,
    });
    h.run_steps(2);
    let size = |h: &Harness<'_, App>| {
        h.state().tabs[0]
            .doc
            .node(TEXT)
            .unwrap()
            .data
            .num("fontSize")
    };
    let before = size(&h);
    type_into(&mut h, "Font size", "40");
    let data = h.state().tabs[0].doc.node(TEXT).unwrap().data.clone();
    assert_eq!(size(&h), before, "the layer's size stays");
    // "B" and "C" use a style run with the new size; "A" does not.
    let ids: Vec<u32> = data
        .path(&["textData", "characterStyleIDs"])
        .expect("a style run")
        .items()
        .iter()
        .map(|v| v.as_u32().unwrap_or(0))
        .collect();
    assert_eq!(ids.first().copied().unwrap_or(0), 0, "{ids:?}");
    let run = ids[1];
    assert_ne!(run, 0);
    assert_eq!(ids.get(2), Some(&run));
    let table = data
        .path(&["textData", "styleOverrideTable"])
        .unwrap()
        .items();
    let entry = table
        .iter()
        .find(|e| e.get("styleID").and_then(figstudio_fig::Val::as_u32) == Some(run))
        .unwrap();
    assert_eq!(entry.num("fontSize"), Some(40.0));
}

#[test]
fn a_details_switch_stores_its_feature_on_the_layer() {
    use figstudio_fig::Val;

    let (mut h, _) = edit_text();
    // No text range: the switch styles the whole layer, not one run.
    h.state_mut().tabs[0].text_select = None;
    h.run_steps(2);
    reveal(&mut h, "Details");
    h.get_by_label("Details").click();
    h.run_steps(3);
    h.get_by_label("Tabular figures").click();
    h.run_steps(3);
    let data = &h.state().tabs[0].doc.node(TEXT).unwrap().data;
    assert_eq!(
        data.get("fontVariantNumericSpacing").and_then(Val::as_str),
        Some("TABULAR"),
        "tabular figures is stored on the layer"
    );
}

#[test]
fn menu_bar_paste_while_editing_text_goes_to_the_text_not_the_layers() {
    // On macOS the menu bar owns Cmd+V. While a text layer is edited on the canvas (no egui
    // field has focus) its paste must reach the text editor; the layer paste would replace the
    // whole text, or make a new text layer when the selection is an instance.
    let (mut h, mut c) = edit_text();
    let nodes = h.state().tabs[0].doc.nodes.len();
    let ctx = h.ctx.clone();
    h.state_mut()
        .apply_native(vec![crate::menu::Action::PasteFromFigma], &ctx);
    step(&mut h, &mut c);
    assert!(
        h.state().toasts.is_empty(),
        "the layer paste ran: {:?}",
        h.state().toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
    );
    assert_eq!(h.state().tabs[0].doc.nodes.len(), nodes);
    assert_eq!(characters(&h), "ABC");
    assert!(h.state().tabs[0].text_select.is_some(), "still editing");
}

#[test]
fn canvas_ime_candidate_area_is_the_caret_not_the_whole_canvas() {
    // egui-winit gives the OS only `ime.rect` as the input area (the candidate window opens
    // beside it), so it must be the caret, not the canvas: a whole-canvas rect puts the
    // Japanese candidate window at the canvas edge, out of sight.
    let (mut h, mut c) = edit_text();
    key(&mut h, &mut c, Key::End, Modifiers::NONE);
    let ime = h.output().platform_output.ime.expect("canvas IME output");
    let canvas = h.state().tabs[0].canvas_rect.unwrap();
    assert!(
        ime.rect.area() < canvas.area() / 1000.0,
        "input area {:?} should be the caret, not the canvas {canvas:?}",
        ime.rect
    );
    assert!(ime.rect.contains(ime.cursor_rect.center()));
}

#[test]
fn canvas_composition_is_tracked_while_typing_and_cleared_on_commit_and_escape() {
    let (mut h, mut c) = edit_text();
    key(&mut h, &mut c, Key::End, Modifiers::NONE);
    let ctx = h.ctx.clone();
    h.event(Event::Ime(egui::ImeEvent::Preedit {
        text: "にほん".into(),
        active_range_chars: Some(0..3),
    }));
    h.run_steps(2);
    assert_eq!(crate::text_edit::preedit(&ctx), "にほん");
    let after = h.output().platform_output.ime.expect("ime").cursor_rect;
    h.event(Event::Ime(egui::ImeEvent::Commit("日本".into())));
    h.run_steps(2);
    assert_eq!(crate::text_edit::preedit(&ctx), "");
    let caret = h.output().platform_output.ime.expect("ime").cursor_rect;
    assert!(
        after.min.x > caret.min.x - 1.0,
        "candidates sit after the composed text"
    );
    h.event(Event::Ime(egui::ImeEvent::Preedit {
        text: "に".into(),
        active_range_chars: Some(0..1),
    }));
    h.run_steps(2);
    key(&mut h, &mut c, Key::Escape, Modifiers::NONE);
    assert_eq!(crate::text_edit::preedit(&ctx), "");
}
