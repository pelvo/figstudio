//! The Design panel edits the selection: fields, Mixed values, paint and effect lists.
use egui::{Key, Modifiers};

use super::multi_select::layout;
use super::*;

/// Types `text` into the field labelled `label` and presses Enter.
pub(super) fn type_into(h: &mut Harness<'_, App>, label: &str, text: &str) {
    reveal(h, label);
    h.get_by_label(label).click();
    // Fixed steps: the render workers keep the frame repainting.
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.get_by_label(label).type_text(text);
    h.key_press(Key::Enter);
    h.run_steps(3);
}

fn data(h: &Harness<'_, App>, id: Guid) -> figstudio_fig::Val {
    h.state().tabs[0]
        .doc
        .node(id)
        .unwrap()
        .data
        .clone()
        .into_owned()
}

fn num(h: &Harness<'_, App>, id: Guid, path: &[&str]) -> f32 {
    data(h, id)
        .path(path)
        .and_then(figstudio_fig::Val::as_f32)
        .unwrap_or(f32::NAN)
}

#[test]
fn a_field_shows_mixed_and_sets_every_selected_layer_in_one_step() {
    let mut h = harness();
    let (a, b, _) = layout(&mut h);
    h.state_mut().tabs[0].select_all_of(&[a, b]);
    h.run_steps(3);
    // The rectangles sit at x 0 and 100: X is Mixed; both are 40 high, so H is shared.
    assert_eq!(h.get_by_label("X position").value().as_deref(), Some(""));
    assert_eq!(h.get_by_label("Height").value().as_deref(), Some("40"));
    let depth = h.state().tabs[0].history.undo_len();
    type_into(&mut h, "X position", "25");
    assert_eq!(
        (
            num(&h, a, &["transform", "m02"]),
            num(&h, b, &["transform", "m02"])
        ),
        (25.0, 25.0)
    );
    assert_eq!(h.state().tabs[0].history.undo_len(), depth + 1);
    // An expression applies to the shared value.
    type_into(&mut h, "Height", "*2");
    assert_eq!(
        (num(&h, a, &["size", "y"]), num(&h, b, &["size", "y"])),
        (80.0, 80.0)
    );
}

#[test]
fn opacity_aspect_lock_and_corners_edit_the_layer() {
    let mut h = harness();
    let (a, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(3);
    type_into(&mut h, "Opacity", "50");
    assert!((num(&h, a, &["opacity"]) - 0.5).abs() < 1e-6);

    h.get_by_label("Lock aspect ratio").click();
    h.run_steps(3);
    assert_eq!(data(&h, a).flag("proportionsConstrained"), Some(true));
    // 60 × 40 with the lock: width 120 doubles the height too.
    type_into(&mut h, "Width", "120");
    assert_eq!(
        (num(&h, a, &["size", "x"]), num(&h, a, &["size", "y"])),
        (120.0, 80.0)
    );

    type_into(&mut h, "Corner radius", "8");
    assert_eq!(num(&h, a, &["cornerRadius"]), 8.0);
}

#[test]
fn fills_strokes_and_effects_are_added_edited_and_removed() {
    let mut h = harness();
    let (a, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(3);
    let fills = |h: &Harness<'_, App>| data(h, a).get("fillPaints").map_or(0, |p| p.items().len());
    assert_eq!(fills(&h), 1);
    click_label(&mut h, &mut Vec::new(), "Add fill");
    assert_eq!(fills(&h), 2, "a second fill is added on top");
    // Listed top paint first, as in Figma (the file stores it last).
    let y = |h: &Harness<'_, App>, l: &str| h.get_by_label(l).rect().top();
    assert!(y(&h, "Fill colour hex") < y(&h, "Fill 2 colour hex"));
    // The top fill is listed first, labelled "Fill"; the one below it is "Fill 2".
    type_into(&mut h, "Fill colour hex", "#00FF00");
    let d = data(&h, a);
    let top = &d.get("fillPaints").unwrap().items()[1];
    assert_eq!(
        top.path(&["color", "g"])
            .and_then(figstudio_fig::Val::as_f32),
        Some(1.0)
    );
    click_label(&mut h, &mut Vec::new(), "Remove fill 2");
    assert_eq!(fills(&h), 1);

    click_label(&mut h, &mut Vec::new(), "Add stroke");
    assert_eq!(data(&h, a).get("strokePaints").unwrap().items().len(), 1);
    type_into(&mut h, "Stroke weight", "3");
    assert_eq!(num(&h, a, &["strokeWeight"]), 3.0);

    click_label(&mut h, &mut Vec::new(), "Add effect");
    click_label(&mut h, &mut Vec::new(), "Drop shadow");
    assert_eq!(data(&h, a).get("effects").unwrap().items().len(), 1);
    type_into(&mut h, "Drop shadow 1 blur", "12");
    assert_eq!(
        data(&h, a).get("effects").unwrap().items()[0].num("radius"),
        Some(12.0)
    );
    click_label(&mut h, &mut Vec::new(), "Remove drop shadow 1");
    assert!(data(&h, a).get("effects").unwrap().items().is_empty());
}

#[test]
fn paint_order_follows_the_inspector_and_undo_restores_both_selections() {
    use egui_kittest::kittest::NodeT;
    let mut h = harness();
    let (a, b, _) = layout(&mut h);
    h.state_mut().tabs[0].select_all_of(&[a, b]);
    h.run_steps(3);
    fold(&mut h, &["Position", "Layout", "Appearance"]);
    click_label(&mut h, &mut Vec::new(), "Add fill");
    click_label(&mut h, &mut Vec::new(), "Add fill");
    type_into(&mut h, "Fill colour hex", "#00FF00");
    let before = data(&h, a).get("fillPaints").unwrap().clone().into_owned();
    assert!(
        h.get_by_label("Move fill up")
            .accesskit_node()
            .is_disabled()
    );
    assert!(
        h.get_by_label("Move fill 3 down")
            .accesskit_node()
            .is_disabled()
    );
    let depth = h.state().tabs[0].history.undo_len();
    click_label(&mut h, &mut Vec::new(), "Move fill 2 up");
    let [bottom, middle, top] = before.items() else {
        panic!("expected three fills")
    };
    let expected = [bottom.clone(), top.clone(), middle.clone()];
    for target in [a, b] {
        assert_eq!(
            data(&h, target).get("fillPaints").unwrap().items(),
            expected
        );
    }
    assert_eq!(h.state().tabs[0].history.undo_len(), depth + 1);
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    for target in [a, b] {
        assert_eq!(data(&h, target).get("fillPaints"), Some(&before));
    }
}

#[test]
fn stroke_blend_moves_with_its_paint_and_survives_reopening() {
    let mut h = harness();
    let (a, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(3);
    fold(&mut h, &["Position", "Layout", "Appearance", "Fill"]);
    for _ in 0..2 {
        click_label(&mut h, &mut Vec::new(), "Add stroke");
    }
    click_label(&mut h, &mut Vec::new(), "Stroke blend mode");
    click_label(&mut h, &mut Vec::new(), "Multiply");
    let before = data(&h, a)
        .get("strokePaints")
        .unwrap()
        .clone()
        .into_owned();
    assert_eq!(before.items()[1].text("blendMode"), Some("MULTIPLY"));
    click_label(&mut h, &mut Vec::new(), "Move stroke down");
    let reopened =
        figstudio_fig::Document::from_bytes(&h.state().tabs[0].doc.to_bytes().unwrap()).unwrap();
    let stroke = reopened
        .node(a)
        .unwrap()
        .data
        .get("strokePaints")
        .unwrap()
        .items();
    assert_eq!(stroke[0].text("blendMode"), Some("MULTIPLY"));
    assert_eq!(stroke[1].text("blendMode"), Some("NORMAL"));
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(data(&h, a).get("strokePaints"), Some(&before));
}

#[test]
fn grid_auto_layout_edits_column_and_row_gaps_separately() {
    // GRID needs a schema that has it; structure.fig predates it.
    let mut h = harness_fixture("stacks_wrap.fig", 1.0 / 60.0);
    let (_, _, frame) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(frame));
    h.run_steps(3);
    click_label(&mut h, &mut Vec::new(), "Add auto layout");
    click_label(&mut h, &mut Vec::new(), "Grid layout");
    assert_eq!(data(&h, frame).text("stackMode"), Some("GRID"));
    assert!(
        h.query_by_label("Gap").is_none(),
        "a grid has column and row gaps"
    );
    type_into(&mut h, "Column gap", "24");
    assert_eq!(num(&h, frame, &["gridColumnGap"]), 24.0);
    type_into(&mut h, "Row gap", "16");
    assert_eq!(num(&h, frame, &["gridRowGap"]), 16.0);
    assert_eq!(num(&h, frame, &["gridColumnGap"]), 24.0);
    assert!(
        data(&h, frame)
            .num("stackSpacing")
            .is_none_or(|v| v != 24.0 && v != 16.0)
    );
    let tab = &mut h.state_mut().tabs[0];
    crate::editor::undo_tab(tab).unwrap();
    assert_eq!(
        tab.doc
            .node(frame)
            .unwrap()
            .data
            .num("gridRowGap")
            .map(f64::from)
            .unwrap_or(0.0),
        0.0
    );
}

#[test]
fn explicit_grid_cell_fields_move_a_child_and_undo_one_axis() {
    use figstudio_fig::{Obj, Val, edit::Txn};
    let mut h = harness_fixture("stacks_wrap.fig", 1.0 / 60.0);
    let (_, _, frame) = layout(&mut h);
    let tab = &mut h.state_mut().tabs[0];
    let child = tab.doc.children(frame)[0];
    let mut seed = Txn::new("Grid cell");
    seed.set_field(frame, "stackMode", Val::Enum("GRID"));
    for (field, anchor, session) in [
        ("gridColumns", "gridColumnAnchor", 990),
        ("gridRows", "gridRowAnchor", 991),
    ] {
        let entries = [(1, "!"), (2, "#")].map(|(i, p)| {
            Val::Obj(Obj::from([
                ("id", Guid(session, i).to_val()),
                ("position", Val::Str(p.into())),
            ]))
        });
        seed.set_field(
            frame,
            field,
            Val::Obj(Obj::from([("entries", Val::Arr(entries.into()))])),
        );
        seed.set_field(child, anchor, Guid(session, 1).to_val());
    }
    std::sync::Arc::make_mut(&mut tab.doc)
        .apply_txn(&seed)
        .unwrap();
    tab.select(Some(child));
    h.run_steps(3);
    type_into(&mut h, "Grid column", "2");
    type_into(&mut h, "Grid row", "2");
    let anchor = |h: &Harness<'_, App>, key| data(h, child).get(key).and_then(Val::as_guid);
    assert_eq!(anchor(&h, "gridRowAnchor"), Some(Guid(991, 2)));
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(anchor(&h, "gridColumnAnchor"), Some(Guid(990, 2)));
    assert_eq!(anchor(&h, "gridRowAnchor"), Some(Guid(991, 1)));
}

#[test]
fn grid_child_alignment_changes_each_axis_independently() {
    let mut h = harness_fixture("stacks_wrap.fig", 1.0 / 60.0);
    let (_, _, frame) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(frame));
    h.run_steps(3);
    click_label(&mut h, &mut Vec::new(), "Add auto layout");
    click_label(&mut h, &mut Vec::new(), "Grid layout");
    let child = h.state().tabs[0].doc.children(frame)[0];
    h.state_mut().tabs[0].select(Some(child));
    h.run_steps(3);
    click_label(&mut h, &mut Vec::new(), "Horizontal cell alignment");
    click_label(&mut h, &mut Vec::new(), "Right");
    click_label(&mut h, &mut Vec::new(), "Vertical cell alignment");
    click_label(&mut h, &mut Vec::new(), "Bottom");
    assert_eq!(
        data(&h, child).text("gridChildHorizontalAlign"),
        Some("MAX")
    );
    assert_eq!(data(&h, child).text("gridChildVerticalAlign"), Some("MAX"));
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(
        data(&h, child).text("gridChildHorizontalAlign"),
        Some("MAX")
    );
    assert_ne!(data(&h, child).text("gridChildVerticalAlign"), Some("MAX"));
}

#[test]
fn rename_auto_layout_and_child_options_edit_the_layers() {
    let mut h = harness();
    let (_, _, frame) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(frame));
    h.run_steps(3);
    type_into(&mut h, "Layer name", "Card");
    assert_eq!(h.state().tabs[0].doc.node(frame).unwrap().name, "Card");

    click_label(&mut h, &mut Vec::new(), "Add auto layout");
    assert_eq!(data(&h, frame).text("stackMode"), Some("VERTICAL"));
    click_label(&mut h, &mut Vec::new(), "Horizontal layout");
    assert_eq!(data(&h, frame).text("stackMode"), Some("HORIZONTAL"));
    type_into(&mut h, "Gap", "16");
    assert_eq!(num(&h, frame, &["stackSpacing"]), 16.0);
    type_into(&mut h, "Left padding", "24");
    assert_eq!(num(&h, frame, &["stackHorizontalPadding"]), 24.0);
    // The other sides keep their padding.
    assert_eq!(num(&h, frame, &["stackPaddingRight"]), 10.0);

    // The frame's child now sits in auto layout: Fill container sets its grow.
    let child = h.state().tabs[0].doc.children(frame)[0];
    h.state_mut().tabs[0].select(Some(child));
    h.run_steps(3);
    click_label(&mut h, &mut Vec::new(), "Fill container");
    assert_eq!(num(&h, child, &["stackChildPrimaryGrow"]), 1.0);

    // Back on the frame, removing auto layout makes the child's section Constraints.
    h.state_mut().tabs[0].select(Some(frame));
    h.run_steps(3);
    click_label(&mut h, &mut Vec::new(), "Remove auto layout");
    assert_eq!(data(&h, frame).text("stackMode"), Some("NONE"));
    h.state_mut().tabs[0].select(Some(child));
    h.run_steps(3);
    assert!(h.query_by_label("Horizontal constraint").is_some());
    assert!(h.query_by_label("Fill container").is_none());
}

#[test]
fn hanging_toggles_edit_the_text_layer() {
    let mut h = harness();
    let _ = layout(&mut h);
    let page = h.state().tabs[0].page;
    let text = crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[figstudio_fig::edit::EditOp::CreateText {
            id: None,
            parent: page,
            x: 0.0,
            y: 100.0,
            characters: "\u{201c}Hello\u{201d}\n1. Item".into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 12.0,
            fill_hex: "#000000".into(),
        }],
        None,
        None,
    )
    .unwrap()[0];
    h.state_mut().tabs[0].select(Some(text));
    h.run_steps(3);
    click_label(&mut h, &mut Vec::new(), "Hanging punctuation");
    assert_eq!(data(&h, text).flag("hangingPunctuation"), Some(true));
    click_label(&mut h, &mut Vec::new(), "Hanging list");
    assert_eq!(data(&h, text).flag("hangingList"), Some(true));
    click_label(&mut h, &mut Vec::new(), "Hanging punctuation");
    assert_eq!(data(&h, text).flag("hangingPunctuation"), Some(false));
    assert_eq!(data(&h, text).flag("hangingList"), Some(true));
}

#[test]
fn text_settings_and_export_edit_the_layer() {
    let mut h = harness();
    let (a, _, _) = layout(&mut h);
    let page = h.state().tabs[0].page;
    let text = crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[figstudio_fig::edit::EditOp::CreateText {
            id: None,
            parent: page,
            x: 0.0,
            y: 100.0,
            characters: "Hello".into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 12.0,
            fill_hex: "#000000".into(),
        }],
        None,
        None,
    )
    .unwrap()[0];
    h.state_mut().tabs[0].select(Some(text));
    h.run_steps(3);
    type_into(&mut h, "Font size", "24");
    assert_eq!(num(&h, text, &["fontSize"]), 24.0);
    type_into(&mut h, "Paragraph indent", "8");
    type_into(&mut h, "Paragraph spacing", "12");
    assert_eq!(num(&h, text, &["paragraphIndent"]), 8.);
    assert_eq!(num(&h, text, &["paragraphSpacing"]), 12.);
    click_label(&mut h, &mut Vec::new(), "List style");
    click_label(&mut h, &mut Vec::new(), "Numbered");
    type_into(&mut h, "Link URL", "https://example.org/");
    let node = data(&h, text);
    let td = node.get("textData").unwrap();
    assert_eq!(
        td.get("lines").unwrap().items()[0].text("lineType"),
        Some("ORDERED_LIST")
    );
    assert_eq!(
        td.get("styleOverrideTable").unwrap().items()[0]
            .get("hyperlink")
            .unwrap()
            .text("url"),
        Some("https://example.org/")
    );
    type_into(&mut h, "Line height", "30");
    assert_eq!(num(&h, text, &["lineHeight", "value"]), 30.0);
    click_label(&mut h, &mut Vec::new(), "Align text center");
    assert_eq!(data(&h, text).text("textAlignHorizontal"), Some("CENTER"));
    // The style is a dropdown now.
    click_label(&mut h, &mut Vec::new(), "Font style");
    click_label(&mut h, &mut Vec::new(), "Bold");
    assert_eq!(
        data(&h, text)
            .path(&["fontName", "style"])
            .and_then(figstudio_fig::Val::as_str),
        Some("Bold")
    );

    // Export: a setting is added at 1x PNG; the button asks the app to export at that scale.
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(3);
    click_label(&mut h, &mut Vec::new(), "Add export setting");
    let settings = data(&h, a).get("exportSettings").unwrap().items().len();
    assert_eq!(settings, 1);
    let name = h.state().tabs[0].doc.node(a).unwrap().name.clone();
    // UI tests export into the temporary folder (`App::save_export`).
    let file = std::env::temp_dir().join(format!(
        "figstudio-ui-export-{}-{name}.png",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&file);
    reveal(&mut h, "Export layer");
    h.get_by_label("Export layer").click();
    let mut written = false;
    for _ in 0..200 {
        h.step();
        if file.exists() {
            written = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let _ = std::fs::remove_file(&file);
    assert!(written, "the export button exported the layer");
}

#[test]
fn a_second_export_can_set_a_suffix_and_width_and_write_a_jpeg() {
    let mut h = harness();
    let (a, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(3);
    let mut copied = Vec::new();
    click_label(&mut h, &mut copied, "Add export setting");
    click_label(&mut h, &mut copied, "Add export setting");
    type_into(&mut h, "Export 2 suffix", "-wide");
    click_label(&mut h, &mut copied, "Export 2 sizing");
    click_label(&mut h, &mut copied, "Width");
    type_into(&mut h, "Export 2 size", "160");
    click_label(&mut h, &mut copied, "Export 2 format");
    click_label(&mut h, &mut copied, "JPG");
    click_label(&mut h, &mut copied, "Remove export 1");
    let node = data(&h, a);
    let row = &node.get("exportSettings").unwrap().items()[0];
    assert_eq!(row.text("suffix"), Some("-wide"));
    assert_eq!(
        row.get("constraint").unwrap().text("type"),
        Some("CONTENT_WIDTH")
    );
    let name = &h.state().tabs[0].doc.node(a).unwrap().name;
    let file = std::env::temp_dir().join(format!(
        "figstudio-ui-export-{}-{name}-wide.jpg",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&file);
    click_label(&mut h, &mut copied, "Export layer");
    for _ in 0..200 {
        h.step();
        if image::image_dimensions(&file).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let (width, _) = image::image_dimensions(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    assert_eq!(width, 160);
}

#[test]
fn motion_export_rows_keep_rate_and_format_after_reopening() {
    let mut h = harness_fixture("motion.fig", 1.0 / 60.0);
    let (id, index, rate) = h.state().tabs[0]
        .doc
        .nodes
        .iter()
        .find_map(|n| {
            let rows = n.data.get("exportSettings")?.items();
            let index = rows
                .iter()
                .position(|r| r.text("imageType") == Some("MP4"))?;
            Some((n.id, index, rows[index].num("frameRate")?))
        })
        .unwrap();
    h.state_mut().tabs[0].select(Some(id));
    h.run_steps(3);
    let label = format!("Export {}", index + 1);
    type_into(&mut h, &format!("{label} suffix"), "-clip");
    let mut copied = Vec::new();
    for format in ["GIF", "MP4"] {
        click_label(&mut h, &mut copied, &format!("{label} format"));
        click_label(&mut h, &mut copied, format);
        let saved = h.state().tabs[0].doc.to_bytes().unwrap();
        let reopened = figstudio_fig::Document::from_bytes(&saved).unwrap();
        let row = &reopened
            .node(id)
            .unwrap()
            .data
            .get("exportSettings")
            .unwrap()
            .items()[index];
        assert_eq!(row.text("imageType"), Some(format));
        assert_eq!(row.text("suffix"), Some("-clip"));
        assert_eq!(row.num("frameRate"), Some(rate));
    }
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(
        data(&h, id).get("exportSettings").unwrap().items()[index].text("imageType"),
        Some("GIF")
    );
}

#[test]
fn export_row_uses_figmas_text_bounding_box_setting() {
    let mut h = harness_fixture("motion.fig", 1.0 / 60.0);
    let (id, index) = h.state().tabs[0]
        .doc
        .nodes
        .iter()
        .find_map(|n| {
            let rows = n.data.get("exportSettings")?.items();
            let index = rows
                .iter()
                .position(|r| r.text("imageType") == Some("MP4"))?;
            Some((n.id, index))
        })
        .unwrap();
    let before = data(&h, id).get("exportSettings").unwrap().items()[index].clone();
    let before_background = before.text("backgroundType").map(str::to_owned);
    let node = std::sync::Arc::make_mut(&mut h.state_mut().tabs[0].doc)
        .nodes
        .iter_mut()
        .find(|n| n.id == id)
        .unwrap();
    node.kind = "TEXT".into();
    node.data.set(
        "type",
        figstudio_fig::Val::Enum(figstudio_fig::intern("TEXT")),
    );
    h.state_mut().tabs[0].select(Some(id));
    h.run_steps(3);
    let label = format!("Export {}", index + 1);
    let mut copied = Vec::new();
    click_label(&mut h, &mut copied, &format!("{label} format"));
    click_label(&mut h, &mut copied, "PNG");
    click_label(
        &mut h,
        &mut copied,
        &format!("{label} ignore overlapping layers"),
    );
    click_label(
        &mut h,
        &mut copied,
        &format!("{label} include bounding box"),
    );
    let saved = h.state().tabs[0].doc.to_bytes().unwrap();
    let reopened = figstudio_fig::Document::from_bytes(&saved).unwrap();
    let row = &reopened
        .node(id)
        .unwrap()
        .data
        .get("exportSettings")
        .unwrap()
        .items()[index];
    assert_eq!(row.flag("contentsOnly"), Some(false));
    assert_eq!(row.flag("useAbsoluteBounds"), Some(true));
    assert_eq!(row.text("backgroundType"), before_background.as_deref());
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    let row = data(&h, id).get("exportSettings").unwrap().items()[index].clone();
    assert_eq!(row.flag("contentsOnly"), Some(false));
    assert_eq!(row.flag("useAbsoluteBounds"), Some(false));
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    let row = data(&h, id).get("exportSettings").unwrap().items()[index].clone();
    assert_eq!(row.flag("contentsOnly"), before.flag("contentsOnly"));
    assert_eq!(row.text("backgroundType"), before_background.as_deref());
}

#[test]
fn batch_export_keeps_duplicate_names_distinct_and_confines_the_suffix() {
    let mut h = harness();
    let (a, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(3);
    let mut copied = Vec::new();
    for i in 1..=2 {
        click_label(&mut h, &mut copied, "Add export setting");
        type_into(&mut h, &format!("Export {i} suffix"), "/same");
    }
    let file = std::env::temp_dir().join(format!(
        "figstudio-ui-export-{}-exports.zip",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&file);
    click_label(&mut h, &mut copied, "Export 2 files as ZIP");
    for _ in 0..200 {
        h.step();
        if file.exists()
            && std::fs::read(&file)
                .is_ok_and(|b| zip::ZipArchive::new(std::io::Cursor::new(b)).is_ok())
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let bytes = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    let archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let names: Vec<_> = archive.file_names().collect::<Result<_, _>>().unwrap();
    assert_eq!(names.len(), 2);
    assert_ne!(names[0], names[1]);
    assert!(
        names
            .iter()
            .all(|s| !s.contains('/') && s.ends_with(".png"))
    );
}

#[test]
fn focusing_a_text_field_does_not_widen_the_panel() {
    // Every field of the panel, one at a time: a focused field repaints every frame, so a
    // field that asks for even a point more than it is given makes the panel grow to its
    // widest.
    let mut h = harness();
    let (a, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(6);
    let handle = |h: &Harness<'_, App>| h.get_by_label("Resize properties").rect().center().x;
    let before = handle(&h);
    for label in [
        "Layer name",
        "X position",
        "Y position",
        "Layer rotation",
        "Width",
        "Height",
        "Opacity",
    ] {
        reveal(&mut h, label);
        h.get_by_label(label).click();
        h.run_steps(30);
        assert!(
            (handle(&h) - before).abs() < 0.5,
            "focusing {label} moved the panel edge from {before} to {}",
            handle(&h)
        );
    }
    fold(&mut h, &["Position", "Layout", "Appearance"]);
    for label in ["Fill colour hex", "Fill opacity"] {
        reveal(&mut h, label);
        h.get_by_label(label).click();
        h.run_steps(30);
        assert!(
            (handle(&h) - before).abs() < 0.5,
            "focusing {label} moved the panel edge from {before} to {}",
            handle(&h)
        );
    }
}

#[test]
fn the_history_list_jumps_back_and_forward_through_changes() {
    use figstudio_fig::edit::EditOp;
    let mut h = harness();
    let (a, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(3);
    for (label, name) in [("First", "n1"), ("Second", "n2"), ("Third", "n3")] {
        crate::editor::apply_tab_ops(
            &mut h.state_mut().tabs[0],
            &[EditOp::Rename {
                target: a,
                name: name.into(),
            }],
            Some(label),
            None,
        )
        .unwrap();
    }
    h.run_steps(3);
    let name = |h: &Harness<'_, App>| h.state().tabs[0].doc.node(a).unwrap().name.clone();
    assert_eq!(name(&h), "n3");

    // The History button opens the list: newest first, then the document as opened.
    click_label(&mut h, &mut Vec::new(), "History");
    click_label(&mut h, &mut Vec::new(), "First");
    assert_eq!(name(&h), "n1", "back to the first change");
    // Each pick closes the popover.
    click_label(&mut h, &mut Vec::new(), "History");
    assert!(
        h.state().tabs[0].history.can_redo(),
        "the later ones wait for Redo"
    );
    click_label(&mut h, &mut Vec::new(), "Third");
    assert_eq!(name(&h), "n3", "forward again");
    click_label(&mut h, &mut Vec::new(), "History");
    click_label(&mut h, &mut Vec::new(), "Opened document");
    // The test layout was itself built by edits, so all the way back it is gone.
    assert!(h.state().tabs[0].doc.node(a).is_none(), "all the way back");
}

#[test]
fn a_fill_switches_to_a_gradient_changes_kind_edits_stops_and_adds_one() {
    let mut h = harness();
    let (a, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(3);
    fold(&mut h, &["Position", "Layout", "Appearance"]);
    let paint = |h: &Harness<'_, App>| {
        data(h, a).get("fillPaints").unwrap().items()[0]
            .clone()
            .into_owned()
    };
    let stops = |h: &Harness<'_, App>| paint(h).get("stops").map_or(0, |s| s.items().len());
    assert_eq!(paint(&h).text("type"), Some("SOLID"));

    click_label(&mut h, &mut Vec::new(), "Fill type");
    click_label(&mut h, &mut Vec::new(), "Linear gradient");
    assert_eq!(paint(&h).text("type"), Some("GRADIENT_LINEAR"));
    assert_eq!(stops(&h), 2, "a new gradient runs between two stops");

    click_label(&mut h, &mut Vec::new(), "Fill type");
    click_label(&mut h, &mut Vec::new(), "Radial gradient");
    assert_eq!(paint(&h).text("type"), Some("GRADIENT_RADIAL"));
    assert_eq!(stops(&h), 2, "changing the kind keeps the stops");

    type_into(&mut h, "Fill stop 1 position", "25");
    let first = paint(&h).get("stops").unwrap().items()[0].num("position");
    assert!((first.unwrap_or_default() - 0.25).abs() < 1e-4, "{first:?}");

    click_label(&mut h, &mut Vec::new(), "Add Fill stop");
    assert_eq!(stops(&h), 3, "an added stop");
}

#[test]
fn shader_fill_colour_changes_the_assigned_parameter_and_undo_restores_it() {
    use figstudio_fig::Val;
    let mut h = harness_fixture("shaders.fig", 1.0 / 60.0);
    let (target, assignment) = h.state().tabs[0]
        .doc
        .nodes
        .iter()
        .find_map(|n| {
            let paints = n.data.get("fillPaints")?.items();
            if paints.len() != 1 {
                return None;
            }
            let index = paints[0]
                .get("componentPropAssignments")?
                .items()
                .iter()
                .position(|a| a.path(&["varValue", "value", "colorValue"]).is_some())?;
            Some((n.id, index))
        })
        .unwrap();
    h.state_mut().tabs[0].select(Some(target));
    h.run_steps(3);
    fold(&mut h, &["Position", "Layout", "Appearance"]);
    let parameter = |h: &Harness<'_, App>| {
        data(h, target).get("fillPaints").unwrap().items()[0]
            .get("componentPropAssignments")
            .unwrap()
            .items()[assignment]
            .path(&["varValue", "value", "colorValue"])
            .unwrap()
            .clone()
            .into_owned()
    };
    let original = parameter(&h);
    type_into(&mut h, "Fill shader color 1 colour hex", "#00FF00");
    let rgb = parameter(&h);
    assert_eq!(rgb.num("r"), Some(0.));
    assert_eq!(rgb.num("g"), Some(1.));
    assert_eq!(rgb.num("b"), Some(0.));
    assert_eq!(rgb.get("a"), original.get("a"));
    type_into(&mut h, "Fill shader color 1 opacity", "50");
    assert_eq!(parameter(&h).get("a"), Some(&Val::Float(0.5)));
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(parameter(&h), rgb);
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(parameter(&h), original);
}

#[test]
fn shader_fill_number_edits_the_slider_assignment_and_stops_at_its_range() {
    use figstudio_fig::Val;
    let mut h = harness_fixture("shaders.fig", 1.0 / 60.0);
    let is = |v: &Val, key: &str, id: Guid| v.get(key).and_then(Val::as_guid) == Some(id);
    // "Shader number 1" is the first slider definition that the layer's only fill assigns.
    let (target, prop, min, max) = {
        let doc = &h.state().tabs[0].doc;
        (doc.nodes.iter())
            .find_map(|n| {
                let [paint] = n.data.get("fillPaints")?.items() else {
                    return None;
                };
                let key = paint.path(&["customEffectId", "assetRef", "key"])?.as_str();
                let owner = (doc.nodes.iter())
                    .find(|o| o.kind == "CODE_COMPONENT" && o.data.text("key") == key)?;
                let assigned = paint.get("componentPropAssignments")?.items();
                let defs = owner.data.get("componentPropDefs")?.items();
                defs.iter().find_map(|def| {
                    let slider = def.path(&["parameterConfig", "sliderConfig"])?;
                    let bound = |k| slider.path(&[k, "value", "floatValue"])?.as_f32();
                    let prop = def.get("id")?.as_guid()?;
                    assigned.iter().find(|a| is(a, "defID", prop))?;
                    Some((n.id, prop, bound("min")?, bound("max")?))
                })
            })
            .unwrap()
    };
    h.state_mut().tabs[0].select(Some(target));
    h.run_steps(3);
    fold(&mut h, &["Position", "Layout", "Appearance"]);
    let assignments = |doc: &figstudio_fig::Document| {
        doc.node(target)
            .unwrap()
            .data
            .get("fillPaints")
            .unwrap()
            .items()[0]
            .get("componentPropAssignments")
            .unwrap()
            .items()
            .to_vec()
    };
    let value = |doc: &figstudio_fig::Document| {
        let all = assignments(doc);
        let number = all.iter().find(|a| is(a, "defID", prop)).unwrap();
        number
            .path(&["varValue", "value", "floatValue"])
            .and_then(Val::as_f32)
            .unwrap()
    };
    let original = assignments(&h.state().tabs[0].doc);
    let old = value(&h.state().tabs[0].doc);
    let new = if old == min { (min + max) / 2.0 } else { min };

    type_into(&mut h, "Fill shader number 1", &new.to_string());
    let edited = assignments(&h.state().tabs[0].doc);
    assert_eq!(value(&h.state().tabs[0].doc), new);
    assert_eq!(edited.len(), original.len());
    for (after, before) in edited.iter().zip(&original) {
        assert_eq!(after == before, !is(before, "defID", prop), "{before:?}");
    }
    let reopened =
        figstudio_fig::Document::from_bytes(&h.state().tabs[0].doc.to_bytes().unwrap()).unwrap();
    assert_eq!(assignments(&reopened), edited, "the edit is saved");
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(assignments(&h.state().tabs[0].doc), original);

    // Typing past the end stops at the end, as the slider it stands for does.
    let (typed, end) = if old == max {
        (min - 1000.0, min)
    } else {
        (max + 1000.0, max)
    };
    h.run_steps(2);
    type_into(&mut h, "Fill shader number 1", &typed.to_string());
    assert_eq!(value(&h.state().tabs[0].doc), end);
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(assignments(&h.state().tabs[0].doc), original);
}

#[test]
fn shader_fill_boolean_default_is_exposed_as_an_undoable_checkbox() {
    let mut h = harness_fixture("shaders.fig", 1.0 / 60.0);
    let (target, component, prop, before) = h.state().tabs[0]
        .doc
        .nodes
        .iter()
        .find_map(|n| {
            let paint = n
                .data
                .get("fillPaints")?
                .items()
                .iter()
                .find(|p| p.text("type") == Some("CUSTOM"))?;
            let key = paint
                .path(&["customEffectId", "assetRef", "key"])
                .and_then(figstudio_fig::Val::as_str)?;
            let owner = h.state().tabs[0]
                .doc
                .nodes
                .iter()
                .find(|c| c.kind == "CODE_COMPONENT" && c.data.text("key") == Some(key))?;
            owner
                .data
                .get("componentPropDefs")?
                .items()
                .iter()
                .find_map(|d| {
                    if d.text("type") != Some("BOOL") {
                        return None;
                    }
                    let value = d
                        .path(&["varValue", "value", "boolValue"])
                        .and_then(figstudio_fig::Val::as_bool)?;
                    Some((
                        n.id,
                        owner.id,
                        d.get("id").and_then(figstudio_fig::Val::as_guid)?,
                        value,
                    ))
                })
        })
        .expect("custom fill references a boolean shader default");
    h.state_mut().tabs[0].select(Some(target));
    h.run_steps(3);
    fold(&mut h, &["Position", "Layout", "Appearance"]);
    // The inspector shows the humanised definition name; read it from the same resolver.
    let label = {
        let doc = &h.state().tabs[0].doc;
        let paints = doc.node(target).unwrap().data.get("fillPaints").unwrap();
        (paints.items().iter())
            .flat_map(|p| {
                figstudio_fig::edit::component_props::shader_fill_boolean_defaults(doc, p)
            })
            .find(|v| v.prop == prop)
            .expect("the inspector resolves the boolean default")
            .label
    };
    let control = format!("Fill shader boolean default 1 {label}");
    let mut copied = Vec::new();
    click_label(&mut h, &mut copied, &control);
    let value = |h: &Harness<'_, App>| {
        h.state().tabs[0]
            .doc
            .node(component)
            .unwrap()
            .data
            .get("componentPropDefs")
            .unwrap()
            .items()
            .iter()
            .find(|d| d.get("id").and_then(figstudio_fig::Val::as_guid) == Some(prop))
            .unwrap()
            .path(&["varValue", "value", "boolValue"])
            .and_then(figstudio_fig::Val::as_bool)
            .unwrap()
    };
    assert_eq!(value(&h), !before);
    let reopened =
        figstudio_fig::Document::from_bytes(&h.state().tabs[0].doc.to_bytes().unwrap()).unwrap();
    assert_eq!(
        reopened
            .node(component)
            .unwrap()
            .data
            .get("componentPropDefs")
            .unwrap()
            .items()
            .iter()
            .find(|d| d.get("id").and_then(figstudio_fig::Val::as_guid) == Some(prop))
            .unwrap()
            .path(&["varValue", "value", "boolValue"])
            .and_then(figstudio_fig::Val::as_bool),
        Some(!before)
    );
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(value(&h), before);
}

#[test]
fn shader_fill_select_picks_an_option_in_one_undo_and_keeps_the_other_parameters() {
    use egui_kittest::kittest::{NodeT, Queryable};
    use figstudio_fig::Val;
    let mut h = harness_fixture("shaders.fig", 1.0 / 60.0);
    let is = |v: &Val, key: &str, id: Guid| v.get(key).and_then(Val::as_guid) == Some(id);
    // The fill that assigns the one numeric select definition of the public fixture.
    let (target, index, count, prop, current, options) = {
        let doc = &h.state().tabs[0].doc;
        (doc.nodes.iter())
            .find_map(|n| {
                let paints = n.data.get("fillPaints")?.items();
                paints.iter().enumerate().find_map(|(index, paint)| {
                    let key = paint.path(&["customEffectId", "assetRef", "key"])?.as_str();
                    let owner = (doc.nodes.iter())
                        .find(|o| o.kind == "CODE_COMPONENT" && o.data.text("key") == key)?;
                    owner
                        .data
                        .get("componentPropDefs")?
                        .items()
                        .iter()
                        .find_map(|def| {
                            let config = def.get("parameterConfig")?;
                            (config.text("control") == Some("SELECT")
                                && def.text("type") == Some("NUMBER"))
                            .then_some(())?;
                            let prop = def.get("id")?.as_guid()?;
                            let assigned = paint
                                .get("componentPropAssignments")?
                                .items()
                                .iter()
                                .find(|a| is(a, "defID", prop))?;
                            let current = assigned
                                .path(&["varValue", "value", "floatValue"])?
                                .as_f32()?;
                            let options: Vec<(String, f32)> = config
                                .path(&["selectConfig", "options"])?
                                .items()
                                .iter()
                                .map(|o| {
                                    let v = o.path(&["value", "value", "floatValue"])?.as_f32()?;
                                    Some((o.text("label")?.to_owned(), v))
                                })
                                .collect::<Option<_>>()?;
                            Some((n.id, index, paints.len(), prop, current, options))
                        })
                })
            })
            .unwrap()
    };
    let label = if index + 1 == count {
        "Fill".to_string()
    } else {
        format!("Fill {}", count - index)
    };
    let name = format!("{label} shader select 1");
    h.state_mut().tabs[0].select(Some(target));
    h.run_steps(3);
    fold(&mut h, &["Position", "Layout", "Appearance"]);
    let assignments = |doc: &figstudio_fig::Document| {
        doc.node(target)
            .unwrap()
            .data
            .get("fillPaints")
            .unwrap()
            .items()[index]
            .get("componentPropAssignments")
            .unwrap()
            .items()
            .to_vec()
    };
    let value = |doc: &figstudio_fig::Document| {
        let all = assignments(doc);
        let chosen = all.iter().find(|a| is(a, "defID", prop)).unwrap();
        chosen
            .path(&["varValue", "value", "floatValue"])
            .and_then(Val::as_f32)
            .unwrap()
    };
    let original = assignments(&h.state().tabs[0].doc);
    let shown = |h: &Harness<'_, App>| {
        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, &name)
            .accesskit_node()
            .value()
    };
    let (current_label, _) = options.iter().find(|(_, v)| *v == current).unwrap();
    assert_eq!(shown(&h).as_deref(), Some(current_label.as_str()));

    let (new_label, new_value) = options.iter().find(|(_, v)| *v != current).unwrap();
    click_label(&mut h, &mut Vec::new(), &name);
    click_label(&mut h, &mut Vec::new(), new_label);
    let edited = assignments(&h.state().tabs[0].doc);
    assert_eq!(value(&h.state().tabs[0].doc), *new_value);
    assert_eq!(shown(&h).as_deref(), Some(new_label.as_str()));
    assert_eq!(edited.len(), original.len());
    for (after, before) in edited.iter().zip(&original) {
        assert_eq!(after == before, !is(before, "defID", prop), "{before:?}");
    }
    let reopened =
        figstudio_fig::Document::from_bytes(&h.state().tabs[0].doc.to_bytes().unwrap()).unwrap();
    assert_eq!(assignments(&reopened), edited, "the edit is saved");
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(assignments(&h.state().tabs[0].doc), original, "one undo");
}

#[test]
fn an_image_fill_changes_its_scale_mode_and_rotation() {
    use figstudio_fig::edit::{EditOp, PaintSlot, PaintSpec};
    let mut h = harness();
    let (a, _, _) = layout(&mut h);
    let hash = "0".repeat(40);
    crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[EditOp::SetPaints {
            target: a,
            slot: PaintSlot::Fill,
            paints: vec![PaintSpec::Image {
                hash,
                scale: Default::default(),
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
    h.run_steps(3);
    fold(&mut h, &["Position", "Layout", "Appearance"]);
    let paint = |h: &Harness<'_, App>| {
        data(h, a).get("fillPaints").unwrap().items()[0]
            .clone()
            .into_owned()
    };
    assert_eq!(paint(&h).text("type"), Some("IMAGE"));
    assert!(h.query_by_label("Replace image…").is_some());
    type_into(&mut h, "Fill rotation", "90");
    assert_eq!(paint(&h).num("rotation"), Some(90.0));

    click_label(&mut h, &mut Vec::new(), "Fill image scale");
    click_label(&mut h, &mut Vec::new(), "Crop");
    assert_eq!(paint(&h).text("imageScaleMode"), Some("STRETCH"));
    click_label(&mut h, &mut Vec::new(), "Edit fill crop on canvas");
    assert_eq!(h.state().tabs[0].image_crop, Some((a, PaintSlot::Fill, 0)));

    click_label(&mut h, &mut Vec::new(), "Image adjustments");
    let exposure = h.get_by_label("Fill Exposure").rect();
    h.event(egui::Event::PointerMoved(exposure.center()));
    h.step();
    h.event(egui::Event::PointerButton {
        pos: exposure.center(),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    h.step();
    h.event(egui::Event::PointerMoved(
        exposure.right_center() - egui::vec2(5.0, 0.0),
    ));
    h.step();
    h.event(egui::Event::PointerButton {
        pos: exposure.right_center() - egui::vec2(5.0, 0.0),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(3);
    assert!(
        data(&h, a).get("fillPaints").unwrap().items()[0]
            .get("paintFilter")
            .is_some(),
        "changing a filter writes paintFilter"
    );

    click_label(&mut h, &mut Vec::new(), "Fill image scale");
    click_label(&mut h, &mut Vec::new(), "Tile");
    type_into(&mut h, "Fill tile size", "150");
    assert_eq!(paint(&h).text("imageScaleMode"), Some("TILE"));
    assert_eq!(paint(&h).num("scale"), Some(1.5));
    click_label(&mut h, &mut Vec::new(), "Fill type");
    click_label(&mut h, &mut Vec::new(), "Solid");
    assert_eq!(paint(&h).text("type"), Some("SOLID"));
    click_label(&mut h, &mut Vec::new(), "Fill type");
    assert!(h.query_by_label("Image…").is_some());
}

#[test]
fn effects_can_be_reordered_and_undone() {
    use egui_kittest::kittest::NodeT;
    let mut h = harness();
    let (a, b, _) = layout(&mut h);
    h.state_mut().tabs[0].select_all_of(&[a, b]);
    h.run_steps(3);
    fold(
        &mut h,
        &["Position", "Layout", "Appearance", "Fill", "Stroke"],
    );
    for kind in ["Inner shadow", "Layer blur"] {
        click_label(&mut h, &mut Vec::new(), "Add effect");
        click_label(&mut h, &mut Vec::new(), kind);
    }
    let before = data(&h, a).get("effects").unwrap().clone().into_owned();
    let original =
        figstudio_fig::Document::from_bytes(&h.state().tabs[0].doc.to_bytes().unwrap()).unwrap();
    let original_effects = original.node(a).unwrap().data.get("effects").unwrap();
    assert!(
        h.get_by_label("Move inner shadow 1 up")
            .accesskit_node()
            .is_disabled()
    );
    assert!(
        h.get_by_label("Move layer blur 2 down")
            .accesskit_node()
            .is_disabled()
    );
    let depth = h.state().tabs[0].history.undo_len();
    click_label(&mut h, &mut Vec::new(), "Move layer blur 2 up");
    let after = data(&h, a).get("effects").unwrap().clone().into_owned();
    assert_eq!(after.items()[0], before.items()[1]);
    assert_eq!(after.items()[1], before.items()[0]);
    assert_eq!(data(&h, b).get("effects"), Some(&after));
    assert_eq!(h.state().tabs[0].history.undo_len(), depth + 1);
    let reopened =
        figstudio_fig::Document::from_bytes(&h.state().tabs[0].doc.to_bytes().unwrap()).unwrap();
    for id in [a, b] {
        let effects = reopened
            .node(id)
            .unwrap()
            .data
            .get("effects")
            .unwrap()
            .items();
        assert_eq!(effects[0], original_effects.items()[1]);
        assert_eq!(effects[1], original_effects.items()[0]);
    }
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    for id in [a, b] {
        assert_eq!(data(&h, id).get("effects"), Some(&before));
    }
}

#[test]
fn the_effects_menu_adds_each_effect_kind_and_inner_shadows_keep_their_offset() {
    let mut h = harness();
    let (a, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(3);
    fold(
        &mut h,
        &["Position", "Layout", "Appearance", "Fill", "Stroke"],
    );
    let effects = |h: &Harness<'_, App>| {
        data(h, a)
            .get("effects")
            .map(|e| {
                e.items()
                    .iter()
                    .map(|x| x.text("type").unwrap_or("").to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    click_label(&mut h, &mut Vec::new(), "Add effect");
    click_label(&mut h, &mut Vec::new(), "Inner shadow");
    click_label(&mut h, &mut Vec::new(), "Add effect");
    click_label(&mut h, &mut Vec::new(), "Layer blur");
    click_label(&mut h, &mut Vec::new(), "Add effect");
    click_label(&mut h, &mut Vec::new(), "Background blur");
    let kinds = effects(&h);
    assert!(h.query_by_label("Layer blur 2 blend mode").is_none());
    let before = data(&h, a).get("effects").unwrap().clone().into_owned();
    click_label(&mut h, &mut Vec::new(), "Inner shadow 1 blend mode");
    assert!(h.query_by_label("Pass through").is_none());
    click_label(&mut h, &mut Vec::new(), "Multiply");
    let reopened =
        figstudio_fig::Document::from_bytes(&h.state().tabs[0].doc.to_bytes().unwrap()).unwrap();
    let saved = reopened
        .node(a)
        .unwrap()
        .data
        .get("effects")
        .unwrap()
        .items();
    assert_eq!(saved[0].text("blendMode"), Some("MULTIPLY"));
    assert_eq!(saved[1].text("type"), Some("FOREGROUND_BLUR"));
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(data(&h, a).get("effects"), Some(&before));
    assert!(kinds.contains(&"INNER_SHADOW".to_string()), "{kinds:?}");
    assert!(kinds.contains(&"FOREGROUND_BLUR".to_string()), "{kinds:?}");
    assert!(kinds.contains(&"BACKGROUND_BLUR".to_string()), "{kinds:?}");
}

#[test]
fn the_effects_menu_adds_noise_and_texture_with_editable_parameters() {
    // The noise kinds need a schema that has them; structure.fig predates them.
    let mut h = harness_fixture("noise_and_grain.fig", 1.0 / 60.0);
    let (a, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(3);
    fold(
        &mut h,
        &["Position", "Layout", "Appearance", "Fill", "Stroke"],
    );
    click_label(&mut h, &mut Vec::new(), "Add effect");
    click_label(&mut h, &mut Vec::new(), "Noise");
    let effect =
        |h: &Harness<'_, App>, i: usize| data(h, a).get("effects").unwrap().items()[i].clone();
    assert_eq!(effect(&h, 0).text("type"), Some("NOISE"));
    type_into(&mut h, "Noise 1 density", "0.25");
    assert_eq!(effect(&h, 0).num("density"), Some(0.25));
    click_label(&mut h, &mut Vec::new(), "Add effect");
    click_label(&mut h, &mut Vec::new(), "Texture");
    assert_eq!(effect(&h, 1).text("type"), Some("GRAIN"));
    click_label(&mut h, &mut Vec::new(), "Texture 2 blend mode");
    click_label(&mut h, &mut Vec::new(), "Screen");
    assert_eq!(effect(&h, 1).text("blendMode"), Some("SCREEN"));
    assert_eq!(effect(&h, 0).num("density"), Some(0.25));
}

#[test]
fn a_frame_gets_a_layout_grid_that_can_change_kind_and_count() {
    let mut h = harness();
    let (_, _, frame) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(frame));
    h.run_steps(3);
    fold(
        &mut h,
        &["Position", "Layout", "Appearance", "Fill", "Stroke"],
    );
    let grids = |h: &Harness<'_, App>| {
        data(h, frame)
            .get("layoutGrids")
            .map(|g| {
                g.items()
                    .iter()
                    .map(|x| x.text("pattern").unwrap_or("").to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    click_label(&mut h, &mut Vec::new(), "Add layout grid");
    assert_eq!(grids(&h), ["GRID"], "a square grid is added");
    click_label(&mut h, &mut Vec::new(), "Grid 1 type");
    click_label(&mut h, &mut Vec::new(), "Columns");
    assert_eq!(grids(&h), ["STRIPES"], "it becomes columns");
    type_into(&mut h, "Grid 1 count", "6");
    let grid = |h: &Harness<'_, App>| {
        data(h, frame).get("layoutGrids").unwrap().items()[0]
            .clone()
            .into_owned()
    };
    assert_eq!(grid(&h).num("numSections"), Some(6.0));
    type_into(&mut h, "Grid 1 margin", "12");
    assert_eq!(grid(&h).num("offset"), Some(12.0));
    click_label(&mut h, &mut Vec::new(), "Grid 1 align");
    click_label(&mut h, &mut Vec::new(), "Center");
    assert_eq!(
        grid(&h).text("type"),
        Some("CENTER"),
        "the alignment is stored"
    );
    type_into(&mut h, "Grid 1 colour hex", "00FF00");
    let colour = grid(&h).get("color").cloned().unwrap();
    assert!(
        colour.num("g").unwrap() > 0.99 && colour.num("r").unwrap() < 0.01,
        "the hex colour is stored"
    );
    type_into(&mut h, "Grid 1 opacity", "50");
    let colour = grid(&h).get("color").cloned().unwrap();
    assert!(
        (colour.num("a").unwrap() - 0.5).abs() < 0.01,
        "the opacity is stored"
    );
}

#[test]
fn a_stroke_takes_dashes_caps_joins_and_its_own_weight_per_side() {
    let mut h = harness();
    let (a, _, _) = layout(&mut h);
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(3);
    fold(
        &mut h,
        &["Position", "Layout", "Appearance", "Fill", "Effects"],
    );
    click_label(&mut h, &mut Vec::new(), "Add stroke");
    type_into(&mut h, "Stroke weight", "2");
    type_into(&mut h, "Dash pattern", "4, 2");
    let dashes = |h: &Harness<'_, App>| {
        data(h, a)
            .get("dashPattern")
            .map(|v| {
                v.items()
                    .iter()
                    .filter_map(|x| x.as_f32())
                    .collect::<Vec<f32>>()
            })
            .unwrap_or_default()
    };
    assert_eq!(dashes(&h), vec![4.0, 2.0]);

    click_label(&mut h, &mut Vec::new(), "Stroke caps");
    click_label(&mut h, &mut Vec::new(), "Round");
    assert_eq!(data(&h, a).text("strokeCap"), Some("ROUND"));
    click_label(&mut h, &mut Vec::new(), "Stroke joins");
    click_label(&mut h, &mut Vec::new(), "Bevel");
    assert_eq!(data(&h, a).text("strokeJoin"), Some("BEVEL"));

    click_label(&mut h, &mut Vec::new(), "Independent sides");
    type_into(&mut h, "Stroke top weight", "5");
    assert_eq!(
        data(&h, a).flag("borderStrokeWeightsIndependent"),
        Some(true)
    );
    assert_eq!(num(&h, a, &["borderTopWeight"]), 5.0);

    // Clear the field: select all, delete, and commit with Enter.
    reveal(&mut h, "Dash pattern");
    h.get_by_label("Dash pattern").click();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.key_press(Key::Backspace);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(dashes(&h).is_empty(), "an empty pattern is a solid line");
}

#[test]
fn a_brush_picker_starts_unbound_and_keeps_the_brush_when_reopened() {
    use figstudio_fig::edit::EditOp;
    let mut h = harness_fixture("shaders.fig", 1.0 / 60.0);
    let tab = &mut h.state_mut().tabs[0];
    let brush = tab.doc.nodes.iter().find(|n| n.kind == "BRUSH").unwrap().id;
    let page = tab.page;
    let line = crate::editor::apply_tab_ops(
        tab,
        &[EditOp::CreateShape {
            id: None,
            kind: "LINE".into(),
            parent: page,
            name: None,
            x: 0.,
            y: 0.,
            width: 60.,
            height: 0.,
            corner_radius: 0.,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        }],
        None,
        None,
    )
    .unwrap()[0];
    crate::editor::apply_tab_ops(
        tab,
        &[EditOp::Rename {
            target: brush,
            name: "Test brush".into(),
        }],
        None,
        None,
    )
    .unwrap();
    tab.select(Some(line));
    h.run_steps(3);
    fold(
        &mut h,
        &["Position", "Layout", "Appearance", "Fill", "Effects"],
    );
    click_label(&mut h, &mut Vec::new(), "Add stroke");
    click_label(&mut h, &mut Vec::new(), "Stroke brush");
    click_label(&mut h, &mut Vec::new(), "Test brush");
    let doc =
        figstudio_fig::Document::from_bytes(&h.state().tabs[0].doc.to_bytes().unwrap()).unwrap();
    assert_eq!(
        doc.node(line)
            .unwrap()
            .data
            .get("strokeBrushGuid")
            .and_then(figstudio_fig::Val::as_guid),
        Some(brush)
    );
}

#[test]
fn choosing_an_arrow_cap_on_a_line_stores_it_on_the_line() {
    use figstudio_fig::edit::EditOp;
    let mut h = harness();
    let (_, _, frame) = layout(&mut h);
    let line = crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[EditOp::CreateShape {
            id: None,
            kind: "LINE".into(),
            parent: frame,
            name: None,
            x: 0.0,
            y: 0.0,
            width: 60.0,
            height: 0.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        }],
        None,
        None,
    )
    .unwrap()[0];
    h.state_mut().tabs[0].select(Some(line));
    h.run_steps(3);
    fold(
        &mut h,
        &["Position", "Layout", "Appearance", "Fill", "Effects"],
    );
    click_label(&mut h, &mut Vec::new(), "Add stroke");

    click_label(&mut h, &mut Vec::new(), "Stroke caps");
    click_label(&mut h, &mut Vec::new(), "Arrow lines");
    assert_eq!(data(&h, line).text("strokeCap"), Some("ARROW_LINES"));
}

#[test]
fn the_star_and_polygon_tools_draw_their_shapes_on_the_canvas() {
    let mut h = harness();
    let ctx = h.ctx.clone();
    for (tool, kind) in [
        (crate::canvas::Tool::Star, "STAR"),
        (crate::canvas::Tool::Polygon, "REGULAR_POLYGON"),
    ] {
        h.state_mut()
            .apply(crate::menu::Action::SelectTool(tool), &ctx);
        h.run_steps(3);
        // The bottom right corner of the canvas: empty in the fixture.
        let corner = h.state().tabs[0]
            .canvas_rect
            .expect("laid out")
            .right_bottom();
        drag(
            &mut h,
            &mut Vec::new(),
            corner - egui::vec2(160.0, 160.0),
            corner - egui::vec2(80.0, 80.0),
        );
        h.run_steps(4);
        assert!(
            h.state().tabs[0].doc.nodes.iter().any(|n| n.kind == kind),
            "{kind} is drawn"
        );
        h.state_mut().apply(
            crate::menu::Action::SelectTool(crate::canvas::Tool::Select),
            &ctx,
        );
        h.run_steps(2);
    }
}

#[test]
fn the_slice_tool_draws_a_slice_with_no_fill_and_selects_it() {
    let mut h = harness();
    h.key_press(Key::X);
    h.run_steps(3);
    let corner = h.state().tabs[0].canvas_rect.unwrap().right_bottom();
    drag(
        &mut h,
        &mut Vec::new(),
        corner - egui::vec2(160.0, 160.0),
        corner - egui::vec2(80.0, 80.0),
    );
    h.run_steps(4);
    let tab = &h.state().tabs[0];
    let slice = tab
        .doc
        .nodes
        .iter()
        .find(|n| n.kind == "SLICE")
        .expect("the slice tool draws a SLICE");
    assert!(
        slice.data.get("fillPaints").is_none(),
        "a slice has no fill"
    );
    assert_eq!(tab.selection, Some(slice.id), "the new slice is selected");
}

#[test]
fn star_and_polygon_shortcuts_and_panel_set_the_points_and_inner_radius() {
    // The visible caption and its number field share the same text.
    let enter = |h: &mut Harness<'_, App>, name: &str, value: &str| {
        let role = egui::accesskit::Role::TextInput;
        h.get_by_role_and_label(role, name).click();
        h.run_steps(2);
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        h.get_by_role_and_label(role, name).type_text(value);
        h.key_press(Key::Enter);
        h.run_steps(3);
    };
    let mut h = harness();

    for (key, kind) in [(Key::S, "STAR"), (Key::Y, "REGULAR_POLYGON")] {
        h.key_press(key);
        h.run_steps(3);
        let corner = h.state().tabs[0].canvas_rect.unwrap().right_bottom();
        drag(
            &mut h,
            &mut Vec::new(),
            corner - egui::vec2(160.0, 160.0),
            corner - egui::vec2(80.0, 80.0),
        );
        h.run_steps(4);
        let id = h.state().tabs[0].selection.expect("created layer selected");
        assert_eq!(h.state().tabs[0].doc.node(id).unwrap().kind, kind);
        if kind == "STAR" {
            fold(&mut h, &["Position", "Layout", "Appearance"]);
            enter(&mut h, "Points", "8");
            assert_eq!(
                data(&h, id)
                    .get("count")
                    .and_then(figstudio_fig::Val::as_u32),
                Some(8)
            );
            enter(&mut h, "Inner radius", "60");
            assert!((num(&h, id, &["starInnerScale"]) - 0.6).abs() < 1e-4);
        } else {
            enter(&mut h, "Sides", "6");
            assert_eq!(
                data(&h, id)
                    .get("count")
                    .and_then(figstudio_fig::Val::as_u32),
                Some(6)
            );
        }
    }
}

/// One ellipse on the page of the multi-select fixture's rectangles, with no `arcData`.
fn ellipse_on_page(h: &mut Harness<'_, App>, rect: Guid) -> Guid {
    use figstudio_fig::edit::EditOp;
    let page = h.state().tabs[0].doc.node(rect).unwrap().parent.unwrap();
    let ids = crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[EditOp::CreateShape {
            id: None,
            kind: "ELLIPSE".into(),
            parent: page,
            name: None,
            x: 300.0,
            y: 0.0,
            width: 60.0,
            height: 60.0,
            corner_radius: 0.0,
            fill_hex: Some("#3366FF".into()),
            count: None,
            star_inner_scale: None,
        }],
        None,
        None,
    )
    .unwrap();
    ids[0]
}

#[test]
fn an_ellipse_arc_card_sets_start_sweep_and_ratio_and_undoes() {
    let mut h = harness();
    let (rect, _, _) = layout(&mut h);
    let ellipse = ellipse_on_page(&mut h, rect);
    h.state_mut().tabs[0].select_all_of(&[ellipse]);
    h.run_steps(3);
    // Absent `arcData` reads as a full, solid ellipse.
    let arc = |h: &Harness<'_, App>| {
        let or = |k: &str, default: f32| {
            let v = num(h, ellipse, &["arcData", k]);
            if v.is_nan() { default } else { v }
        };
        (
            or("startingAngle", 0.0),
            or("endingAngle", std::f32::consts::TAU),
            or("innerRadius", 0.0),
        )
    };
    let before = arc(&h);
    let depth = h.state().tabs[0].history.undo_len();

    // Start wraps: 370 degrees is 10. Start keeps the sweep, so the end moves with it.
    type_into(&mut h, "Arc start", "370");
    let start = 10f32.to_radians();
    assert!(
        (arc(&h).0 - start).abs() < 1e-4,
        "start wraps to 10 degrees"
    );
    type_into(&mut h, "Arc sweep", "50");
    assert!(
        (arc(&h).1 - (start + std::f32::consts::PI)).abs() < 1e-4,
        "a 50 percent sweep is half a turn from the start"
    );
    type_into(&mut h, "Arc ratio", "40");
    assert!(
        (arc(&h).2 - 0.4).abs() < 1e-4,
        "ratio 40 is an inner radius of 0.4"
    );
    assert_eq!(
        h.state().tabs[0].history.undo_len(),
        depth + 3,
        "one undo step per edit"
    );

    for _ in 0..3 {
        crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
        h.run_steps(2);
    }
    assert_eq!(arc(&h), before, "undo restores the arc");
}

#[test]
fn the_arc_card_shows_only_for_ellipses() {
    let mut h = harness();
    let (rect, _, _) = layout(&mut h);
    let ellipse = ellipse_on_page(&mut h, rect);
    let has_arc = |h: &Harness<'_, App>| h.query_by_label("Arc sweep").is_some();

    h.state_mut().tabs[0].select_all_of(&[ellipse]);
    h.run_steps(3);
    assert!(has_arc(&h), "an ellipse shows the Arc card");

    h.state_mut().tabs[0].select_all_of(&[rect]);
    h.run_steps(3);
    assert!(!has_arc(&h), "a rectangle shows no Arc card");

    h.state_mut().tabs[0].select_all_of(&[ellipse, rect]);
    h.run_steps(3);
    assert!(!has_arc(&h), "a mixed selection shows no Arc card");
}

#[test]
fn shader_fill_circle_point_edits_the_var_value_and_stops_at_its_radius_bounds() {
    use figstudio_fig::Val;
    let mut h = harness_fixture("shaders.fig", 1.0 / 60.0);
    // The Fill section names a paint "Fill" when it is the top one, else "Fill N" from the top.
    let (target, index, count) = {
        let doc = &h.state().tabs[0].doc;
        (doc.nodes.iter())
            .find_map(|n| {
                let paints = n.data.get("fillPaints")?.items();
                let index = paints.iter().position(|p| {
                    p.get("componentPropAssignments").is_some_and(|a| {
                        a.items()
                            .iter()
                            .any(|a| a.path(&["varValue", "value", "circlePointValue"]).is_some())
                    })
                })?;
                Some((n.id, index, paints.len()))
            })
            .expect("shaders.fig assigns a circle point")
    };
    let label = if index + 1 == count {
        "Fill".to_owned()
    } else {
        format!("Fill {}", count - index)
    };
    h.state_mut().tabs[0].select(Some(target));
    h.run_steps(3);
    fold(&mut h, &["Position", "Layout", "Appearance"]);
    let assignment = |doc: &figstudio_fig::Document| {
        doc.node(target)
            .unwrap()
            .data
            .get("fillPaints")
            .unwrap()
            .items()[index]
            .get("componentPropAssignments")
            .unwrap()
            .items()
            .iter()
            .find(|a| a.path(&["varValue", "value", "circlePointValue"]).is_some())
            .unwrap()
            .clone()
            .into_owned()
    };
    let num = |v: &Val, path: &[&str]| v.path(path).and_then(Val::as_f32).unwrap();
    let original = assignment(&h.state().tabs[0].doc);
    let point = ["varValue", "value", "circlePointValue"];
    type_into(&mut h, &format!("{label} shader point 1 x"), "7.5");
    let edited = assignment(&h.state().tabs[0].doc);
    let p = edited.path(&point).unwrap();
    assert_eq!(num(p, &["center", "x"]), 7.5);
    let before = original.path(&point).unwrap();
    assert_eq!(num(p, &["center", "y"]), num(before, &["center", "y"]));
    assert_eq!(num(p, &["radius"]), num(before, &["radius"]));
    assert_eq!(num(p, &["angle"]), num(before, &["angle"]));
    assert_eq!(
        edited.get("value"),
        original.get("value"),
        "legacy copy untouched"
    );
    let reopened =
        figstudio_fig::Document::from_bytes(&h.state().tabs[0].doc.to_bytes().unwrap()).unwrap();
    assert_eq!(assignment(&reopened), edited, "the edit is saved");
    h.run_steps(2);
    type_into(&mut h, &format!("{label} shader point 1 radius"), "100000");
    let radius = num(
        assignment(&h.state().tabs[0].doc).path(&point).unwrap(),
        &["radius"],
    );
    assert_eq!(radius, 250.0, "typing past the maximum stops at it");
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert_eq!(assignment(&h.state().tabs[0].doc), original);
}

#[test]
fn a_pattern_fill_is_chosen_and_edited_in_the_design_panel() {
    // The fixture's schema has the pattern fields; structure.fig's is too old.
    let mut h = harness_fixture("shaders.fig", 1.0 / 60.0);
    let (a, b, _) = layout(&mut h);
    crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[figstudio_fig::edit::EditOp::Rename {
            target: b,
            name: "Tile source".into(),
        }],
        None,
        None,
    )
    .unwrap();
    let internal = crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[figstudio_fig::edit::EditOp::CreateStyle {
            kind: figstudio_fig::edit::StyleKind::Paint,
            name: "Internal pattern candidate".into(),
            from_node: Some(b),
            paints: None,
            effects: None,
        }],
        None,
        None,
    )
    .unwrap()[0];
    h.state_mut().tabs[0].select(Some(a));
    h.run_steps(3);
    let fill = |h: &Harness<'_, App>| data(h, a).get("fillPaints").unwrap().items()[0].clone();
    let pick = |h: &mut Harness<'_, App>, select: &str, option: &str| {
        click_label(h, &mut Vec::new(), select);
        click_label(h, &mut Vec::new(), option);
    };

    pick(&mut h, "Fill type", "Pattern…");
    assert_eq!(fill(&h).text("type"), Some("SOLID"), "no source yet");
    click_label(&mut h, &mut Vec::new(), "Fill pattern source");
    h.get_by_label("Fill pattern source search")
        .type_text("Internal pattern candidate");
    h.run_steps(3);
    assert!(
        h.query_by_label("Internal pattern candidate").is_none(),
        "internal style must not be offered as a pattern source"
    );
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.get_by_label("Fill pattern source search")
        .type_text("Tile source");
    h.run_steps(3);
    assert_eq!(
        h.get_by_label("Fill pattern source search")
            .value()
            .as_deref(),
        Some("Tile source")
    );
    {
        use egui_kittest::kittest::{NodeT, Queryable};
        let nodes: Vec<_> = h.query_all_by_label("Tile source").collect();
        nodes
            .iter()
            .rfind(|node| node.accesskit_node().role() == egui::accesskit::Role::Button)
            .unwrap()
            .click();
    }
    h.run_steps(4);
    let source = |h: &Harness<'_, App>| {
        fill(h)
            .get("sourceNodeId")
            .and_then(figstudio_fig::Val::as_guid)
    };
    assert_eq!(
        fill(&h).text("type"),
        Some("PATTERN"),
        "error={:?}",
        h.state().tabs[0].pending_edit_error
    );
    assert_eq!(source(&h), Some(b));

    type_into(&mut h, "Fill opacity", "40");
    type_into(&mut h, "Fill pattern scale", "50");
    type_into(&mut h, "Fill pattern spacing x", "25");
    type_into(&mut h, "Fill pattern spacing y", "50");
    pick(
        &mut h,
        "Fill pattern tile type",
        "Horizontal hexagonal (not drawn yet)",
    );
    pick(
        &mut h,
        "Fill pattern horizontal alignment",
        "Center (not drawn yet)",
    );
    pick(
        &mut h,
        "Fill pattern vertical alignment",
        "End (not drawn yet)",
    );
    let p = fill(&h);
    assert_eq!(source(&h), Some(b));
    assert_eq!(p.num("opacity"), Some(0.4));
    assert_eq!(p.num("scale"), Some(0.5));
    let spacing = p.get("patternSpacing").unwrap();
    assert_eq!(
        (spacing.num("x"), spacing.num("y")),
        (Some(0.25), Some(0.5))
    );
    assert_eq!(p.text("patternTileType"), Some("HORIZONTAL_HEXAGONAL"));
    assert_eq!(p.text("horizontalAlignment"), Some("CENTER"));
    assert_eq!(p.text("verticalAlignment"), Some("END"));

    let tab = &mut h.state_mut().tabs[0];
    tab.history
        .undo(std::sync::Arc::make_mut(&mut tab.doc))
        .unwrap();
    h.run_steps(3);
    assert_eq!(fill(&h).text("verticalAlignment"), Some("START"));
    assert_eq!(fill(&h).text("horizontalAlignment"), Some("CENTER"));

    // Existing patterns can refer to an internal source; keep its name visible.
    crate::editor::apply_tab_ops(
        &mut h.state_mut().tabs[0],
        &[figstudio_fig::edit::EditOp::UpdatePaint {
            target: a,
            slot: figstudio_fig::edit::PaintSlot::Fill,
            index: 0,
            patch: figstudio_fig::edit::PaintPatch {
                source: Some(internal),
                ..Default::default()
            },
        }],
        None,
        None,
    )
    .unwrap();
    h.run_steps(3);
    assert_eq!(
        h.get_by_label("Fill pattern source").value().as_deref(),
        Some("Internal pattern candidate")
    );
}
