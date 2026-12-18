//! Integration tests for OpenType feature switches and variable-font axis values on a `TEXT`
//! layer (`set_typography`) and on a character range (`style_text_range`).

mod common;

use std::collections::BTreeMap;

use common::{assert_atomic_err, create_text, open_doc, run_ops};
use figstudio_fig::edit::text_runs::TextStyleRunPatch;
use figstudio_fig::edit::{EditOp, TypographyExtra};
use figstudio_fig::{Document, Val};

#[test]
fn clearing_part_of_an_inherited_link_preserves_its_neighbors() {
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let id = create_text(&mut doc, &mut history, page, "A😀B");
    let link = Val::Obj(figstudio_fig::Obj::from([(
        "url",
        Val::Str("https://example.org/".into()),
    )]));
    common::apply_field(&mut doc, id, "hyperlink", link.clone());
    let before = doc.to_bytes().unwrap();
    let clear = |end| EditOp::StyleTextRange {
        target: id,
        utf16_start: 1,
        utf16_end: end,
        style: TextStyleRunPatch {
            link_url: Some(String::new()),
            ..Default::default()
        },
    };
    assert_atomic_err(&mut doc, &mut history, &[clear(2)]);
    run_ops(&mut doc, &mut history, &[clear(3)]);
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let node = &reopened.node(id).unwrap().data;
    assert!(node.get("hyperlink").is_none());
    let data = node.get("textData").unwrap();
    let ids = data.get("characterStyleIDs").unwrap().items();
    let table = data.get("styleOverrideTable").unwrap().items();
    for (i, expected) in [Some(&link), None, None, Some(&link)]
        .into_iter()
        .enumerate()
    {
        let entry = table
            .iter()
            .find(|e| e.get("styleID").and_then(Val::as_u32) == ids[i].as_u32());
        assert_eq!(entry.and_then(|e| e.get("hyperlink")), expected);
    }
    history.undo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), before);
}

#[test]
fn list_and_link_apply_only_to_the_selected_paragraph_and_run() {
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let id = create_text(&mut doc, &mut history, page, "One\nTwo\nThree");
    let op = |start, end, url: &str, kind: &str| -> EditOp {
        serde_json::from_value(
            serde_json::json!({"op":"style_text_range","target":id.to_string(),
            "utf16_start":start,"utf16_end":end,"style":{"list_type":kind,"link_url":url}}),
        )
        .unwrap()
    };
    let before = doc.to_bytes().unwrap();
    run_ops(
        &mut doc,
        &mut history,
        &[op(4, 7, "https://example.org/", "ORDERED_LIST")],
    );
    let saved = doc.to_bytes().unwrap();
    let reopened = Document::from_bytes(&saved).unwrap();
    let data = reopened.node(id).unwrap().data.get("textData").unwrap();
    let lines = data.get("lines").expect("list metadata").items();
    assert_eq!(
        lines.iter().map(|l| l.text("lineType")).collect::<Vec<_>>(),
        vec![Some("PLAIN"), Some("ORDERED_LIST"), Some("PLAIN")]
    );
    let ids = data.get("characterStyleIDs").unwrap().items();
    assert_eq!(ids[0].as_u32(), Some(0));
    assert_ne!(ids[4].as_u32(), Some(0));
    assert_eq!(
        data.get("styleOverrideTable").unwrap().items()[0]
            .get("hyperlink")
            .unwrap()
            .text("url"),
        Some("https://example.org/")
    );
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[op(4, 7, "file:///invalid", "PLAIN")],
    );
    assert_eq!(doc.to_bytes().unwrap(), saved);
    run_ops(&mut doc, &mut history, &[op(4, 7, "", "PLAIN")]);
    let td = doc.node(id).unwrap().data.get("textData").unwrap();
    assert_eq!(
        td.get("lines").unwrap().items()[1].text("lineType"),
        Some("PLAIN")
    );
    assert!(
        td.get("styleOverrideTable")
            .is_none_or(|t| t.items().iter().all(|e| e.get("hyperlink").is_none()))
    );
    history.undo(&mut doc).unwrap();
    history.undo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), before);
}

fn settings(axes: &[(&str, f64)], features: &[(&str, bool)]) -> TypographyExtra {
    TypographyExtra {
        font_variations: Some(axes.iter().map(|(t, v)| ((*t).to_owned(), *v)).collect()),
        opentype_features: Some(
            features
                .iter()
                .map(|(t, on)| ((*t).to_owned(), *on))
                .collect(),
        ),
        ..Default::default()
    }
}

fn set_typography(target: figstudio_fig::Guid, extra: TypographyExtra) -> EditOp {
    EditOp::SetTypography {
        target,
        font_family: None,
        font_style: None,
        font_size: None,
        align_horizontal: None,
        auto_resize: None,
        extra,
    }
}

#[test]
fn auto_width_counts_letter_spacing_between_characters_and_respects_utf16_runs() {
    use figstudio_fig::edit::TextLength;
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let target = create_text(&mut doc, &mut history, page, "😀AB\nC");
    let original = common::size_of(&doc, target);
    let spacing = |length| {
        set_typography(
            target,
            TypographyExtra {
                letter_spacing: Some(length),
                ..Default::default()
            },
        )
    };
    run_ops(&mut doc, &mut history, &[spacing(TextLength::Px(4.))]);
    assert_eq!(common::size_of(&doc, target), (original.0 + 8., original.1));
    let range = EditOp::StyleTextRange {
        target,
        utf16_start: 2,
        utf16_end: 3,
        style: TextStyleRunPatch {
            letter_spacing_px: Some(9.),
            ..Default::default()
        },
    };
    run_ops(&mut doc, &mut history, &[range]);
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    assert_eq!(
        common::size_of(&reopened, target),
        (original.0 + 13., original.1)
    );
    run_ops(&mut doc, &mut history, &[spacing(TextLength::Percent(50.))]);
    assert_eq!(
        common::size_of(&doc, target),
        (original.0 + 14., original.1)
    );
    history.undo(&mut doc).unwrap();
    assert_eq!(
        common::size_of(&doc, target),
        common::size_of(&reopened, target)
    );
}

#[test]
fn hanging_punctuation_and_list_are_node_flags_that_survive_save_and_undo() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let text = create_text(
        &mut doc,
        &mut history,
        page,
        "\u{201c}Figures\u{201d}\n1. Item",
    );
    let before = doc.to_bytes().unwrap();
    let schema = doc.decoded_schema().unwrap();
    let node_change = schema.def("NodeChange").unwrap();
    for name in ["hangingPunctuation", "hangingList"] {
        assert!(node_change.fields.iter().any(|f| f.name == name), "{name}");
    }
    let hanging = |punctuation: Option<bool>, list: Option<bool>| {
        set_typography(
            text,
            TypographyExtra {
                hanging_punctuation: punctuation,
                hanging_list: list,
                ..Default::default()
            },
        )
    };
    run_ops(&mut doc, &mut history, &[hanging(Some(true), Some(true))]);
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let node = &reopened.node(text).unwrap().data;
    assert_eq!(node.flag("hangingPunctuation"), Some(true));
    assert_eq!(node.flag("hangingList"), Some(true));
    run_ops(&mut doc, &mut history, &[hanging(None, Some(false))]);
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let node = &reopened.node(text).unwrap().data;
    assert_eq!(node.flag("hangingPunctuation"), Some(true), "untouched");
    assert_eq!(node.flag("hangingList"), Some(false));
    history.undo(&mut doc).unwrap();
    assert_eq!(doc.node(text).unwrap().data.flag("hangingList"), Some(true));
    history.undo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), before);
}

fn enum_names(v: Option<&Val>) -> Vec<&str> {
    v.map_or_else(Vec::new, |v| {
        v.items().iter().filter_map(Val::as_str).collect()
    })
}

#[test]
fn set_typography_stores_axes_and_features_on_the_node_and_survives_save() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let text = create_text(&mut doc, &mut history, page, "Figures 0123");
    run_ops(
        &mut doc,
        &mut history,
        &[set_typography(
            text,
            settings(
                &[("wght", 700.0)],
                &[
                    ("ss01", true),
                    ("liga", false),
                    ("tnum", true),
                    ("frac", true),
                    ("smcp", true),
                    ("zero", true),
                ],
            ),
        )],
    );
    let check = |doc: &Document| {
        let data = &doc.node(text).unwrap().data;
        let axes = data.get("fontVariations").unwrap().items();
        assert_eq!(axes.len(), 1);
        assert_eq!(
            axes[0].get("axisTag").and_then(Val::as_u32),
            Some(u32::from_be_bytes(*b"wght"))
        );
        assert_eq!(axes[0].num("value"), Some(700.0));
        assert_eq!(enum_names(data.get("toggledOnOTFeatures")), vec!["SS01"]);
        assert_eq!(
            data.get("fontVariantCommonLigatures")
                .and_then(Val::as_bool),
            Some(false)
        );
        assert_eq!(
            data.get("fontVariantNumericSpacing").and_then(Val::as_str),
            Some("TABULAR")
        );
        assert_eq!(
            data.get("fontVariantNumericFraction").and_then(Val::as_str),
            Some("DIAGONAL")
        );
        assert_eq!(
            data.get("fontVariantCaps").and_then(Val::as_str),
            Some("SMALL")
        );
        assert_eq!(
            data.get("fontVariantSlashedZero").and_then(Val::as_bool),
            Some(true)
        );
    };
    check(&doc);
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    check(&reopened);
}

#[test]
fn a_later_axis_or_feature_keeps_the_settings_already_on_the_node() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let text = create_text(&mut doc, &mut history, page, "Figures 0123");
    run_ops(
        &mut doc,
        &mut history,
        &[
            set_typography(text, settings(&[("wdth", 100.0)], &[("ss01", true)])),
            set_typography(
                text,
                settings(&[("wght", 700.0), ("wdth", 75.0)], &[("ss02", false)]),
            ),
        ],
    );
    let data = &doc.node(text).unwrap().data;
    let axes = data.get("fontVariations").unwrap().items();
    let value = |tag: &[u8; 4]| {
        axes.iter()
            .find(|a| a.get("axisTag").and_then(Val::as_u32) == Some(u32::from_be_bytes(*tag)))
            .and_then(|a| a.num("value"))
    };
    assert_eq!(axes.len(), 2);
    assert_eq!(value(b"wdth"), Some(75.0));
    assert_eq!(value(b"wght"), Some(700.0));
    assert_eq!(enum_names(data.get("toggledOnOTFeatures")), vec!["SS01"]);
    assert_eq!(enum_names(data.get("toggledOffOTFeatures")), vec!["SS02"]);
}

#[test]
fn style_text_range_stores_axes_and_features_on_the_run() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let text = create_text(&mut doc, &mut history, page, "Figures 0123");
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::StyleTextRange {
            target: text,
            utf16_start: 0,
            utf16_end: 7,
            style: TextStyleRunPatch {
                font_variations: Some(BTreeMap::from([("wdth".to_owned(), 75.0)])),
                opentype_features: Some(BTreeMap::from([("calt".to_owned(), false)])),
                ..Default::default()
            },
        }],
    );
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let table = reopened
        .node(text)
        .unwrap()
        .data
        .path(&["textData", "styleOverrideTable"])
        .unwrap()
        .items();
    let run = table
        .iter()
        .find(|e| e.get("fontVariations").is_some())
        .expect("a run with axis values");
    assert_eq!(
        run.get("fontVariations").unwrap().items()[0]
            .get("axisTag")
            .and_then(Val::as_u32),
        Some(u32::from_be_bytes(*b"wdth"))
    );
    assert_eq!(
        run.get("fontVariantContextualLigatures")
            .and_then(Val::as_bool),
        Some(false)
    );
}

#[test]
fn a_whole_node_feature_clears_the_same_feature_on_a_run() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let text = create_text(&mut doc, &mut history, page, "Figures 0123");
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::StyleTextRange {
            target: text,
            utf16_start: 0,
            utf16_end: 7,
            style: TextStyleRunPatch {
                opentype_features: Some(BTreeMap::from([("ss01".to_owned(), true)])),
                ..Default::default()
            },
        }],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[set_typography(text, settings(&[], &[("ss01", false)]))],
    );
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let table = reopened
        .node(text)
        .unwrap()
        .data
        .path(&["textData", "styleOverrideTable"])
        .unwrap()
        .items();
    assert!(!table.is_empty(), "the run keeps its style entry");
    for run in table {
        assert!(
            !enum_names(run.get("toggledOnOTFeatures")).contains(&"SS01"),
            "the whole-node ss01 replaces the run's ss01"
        );
    }
}

#[test]
fn a_malformed_tag_or_axis_value_is_refused_and_changes_nothing() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let text = create_text(&mut doc, &mut history, page, "Figures 0123");
    let refused = [
        settings(&[], &[("liga1", true)]),
        settings(&[("wg", 400.0)], &[]),
        settings(&[("wght", f64::NAN)], &[]),
        settings(&[("wght", f64::INFINITY)], &[]),
        settings(&[], &[("zzzz", true)]),
    ];
    for extra in refused {
        assert_atomic_err(&mut doc, &mut history, &[set_typography(text, extra)]);
    }
}
