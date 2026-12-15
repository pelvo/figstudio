//! Integration tests for OpenType feature switches and variable-font axis values on a `TEXT`
//! layer (`set_typography`) and on a character range (`style_text_range`).

mod common;

use std::collections::BTreeMap;

use common::{assert_atomic_err, create_text, open_doc, run_ops};
use figstudio_fig::edit::text_runs::TextStyleRunPatch;
use figstudio_fig::edit::{EditOp, TypographyExtra};
use figstudio_fig::{Document, Val};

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
