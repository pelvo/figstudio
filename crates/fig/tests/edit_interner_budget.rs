//! Isolated integration test verifying that rejected enum strings and `PatchRaw` keys
//! never consume the process-wide 32 MiB schema identifier interning budget.

mod common;

use common::{fixture, open_doc, run_ops, shape_op, text_op};
use figstudio_fig::Document;
use figstudio_fig::edit::text_runs::TextStyleRunPatch;
use figstudio_fig::edit::{EditOp, execute_edit_ops};

#[test]
fn rejected_enum_and_patch_raw_edits_do_not_exhaust_schema_interner_budget() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let created = run_ops(
        &mut doc,
        &mut history,
        &[
            shape_op("FRAME", page, Some("Box"), [0.0, 0.0, 40.0, 40.0], None),
            text_op(page, 0.0, 50.0, "Hello"),
        ],
    );
    let (frame, text) = (created[0], created[1]);

    // Single payload > 32 MiB (`MAX_INTERNED_SCHEMA_BYTES`): any single-op interner leak
    // immediately exhausts the process-wide schema budget and fails `Document::open("vector.fig")`.
    let big = "X".repeat(33 * 1024 * 1024);
    let rev_before = doc.revision;

    let mut assert_rejected = |label: &str, op: EditOp| {
        assert!(
            execute_edit_ops(&mut doc, &mut history, &[op], None, None, false).is_err(),
            "{label}: invalid enum or raw key must fail"
        );
        assert_eq!(doc.revision, rev_before, "{label}: revision changed");
    };

    // Every enum-accepting field is tested individually so multi-field ops never short-circuit
    // and shadow later fields.
    assert_rejected(
        "SetLayerProps.blend_mode",
        EditOp::SetLayerProps {
            proportions_locked: None,
            target: frame,
            visible: None,
            locked: None,
            opacity: None,
            blend_mode: Some(big.clone()),
            clip_content: None,
        },
    );
    assert_rejected(
        "SetConstraints.horizontal",
        EditOp::SetConstraints {
            target: frame,
            horizontal: Some(big.clone()),
            vertical: None,
        },
    );
    assert_rejected(
        "SetConstraints.vertical",
        EditOp::SetConstraints {
            target: frame,
            horizontal: None,
            vertical: Some(big.clone()),
        },
    );
    assert_rejected(
        "SetAutoLayout.mode",
        EditOp::SetAutoLayout {
            target: frame,
            mode: big.clone(),
            spacing: None,
            counter_spacing: None,
            padding: None,
            primary_sizing: None,
            counter_sizing: None,
            primary_align: None,
            counter_align: None,
            wrap: None,
        },
    );
    for (label, field_idx) in [
        ("SetAutoLayout.primary_sizing", 0u8),
        ("SetAutoLayout.counter_sizing", 1),
        ("SetAutoLayout.primary_align", 2),
        ("SetAutoLayout.counter_align", 3),
    ] {
        assert_rejected(
            label,
            EditOp::SetAutoLayout {
                target: frame,
                mode: "HORIZONTAL".into(),
                spacing: None,
                counter_spacing: None,
                padding: None,
                primary_sizing: (field_idx == 0).then(|| big.clone()),
                counter_sizing: (field_idx == 1).then(|| big.clone()),
                primary_align: (field_idx == 2).then(|| big.clone()),
                counter_align: (field_idx == 3).then(|| big.clone()),
                wrap: None,
            },
        );
    }
    assert_rejected(
        "SetAutoLayoutChild.positioning",
        EditOp::SetAutoLayoutChild {
            target: frame,
            primary_fill: None,
            counter_stretch: None,
            positioning: Some(big.clone()),
            min_size: None,
            max_size: None,
        },
    );
    assert_rejected(
        "SetStroke.align",
        EditOp::SetStroke {
            target: frame,
            hex: Some("#000000".into()),
            weight: Some(1.0),
            align: Some(big.clone()),
        },
    );
    assert_rejected(
        "SetTypography.align_horizontal",
        EditOp::SetTypography {
            extra: Default::default(),
            target: text,
            font_family: None,
            font_style: None,
            font_size: None,
            align_horizontal: Some(big.clone()),
            auto_resize: None,
        },
    );
    assert_rejected(
        "SetTypography.auto_resize",
        EditOp::SetTypography {
            extra: Default::default(),
            target: text,
            font_family: None,
            font_style: None,
            font_size: None,
            align_horizontal: None,
            auto_resize: Some(big.clone()),
        },
    );
    assert_rejected(
        "CreateShape.kind",
        shape_op(&big, page, None, [0.0, 0.0, 10.0, 10.0], None),
    );
    assert_rejected(
        "SetImageFill.scale_mode",
        EditOp::SetImageFill {
            target: frame,
            sha1_hex: "a".repeat(40),
            scale_mode: big.clone(),
            opacity: 1.0,
        },
    );
    assert_rejected(
        "StyleTextRange.text_decoration",
        EditOp::StyleTextRange {
            target: text,
            utf16_start: 0,
            utf16_end: 5,
            style: TextStyleRunPatch {
                text_decoration: Some(big.clone()),
                ..Default::default()
            },
        },
    );
    assert_rejected(
        "StyleTextRange.text_case",
        EditOp::StyleTextRange {
            target: text,
            utf16_start: 0,
            utf16_end: 5,
            style: TextStyleRunPatch {
                text_case: Some(big.clone()),
                ..Default::default()
            },
        },
    );

    // PatchRaw: unknown top-level key, unknown nested struct key, and invalid enum value.
    let mut top_set = serde_json::Map::new();
    top_set.insert(big.clone(), serde_json::Value::Bool(true));
    assert_rejected(
        "PatchRaw.top_key",
        EditOp::PatchRaw {
            target: frame,
            set: top_set,
            unset: Vec::new(),
        },
    );

    let mut nested_inner = serde_json::Map::new();
    nested_inner.insert(big.clone(), serde_json::json!(1.0));
    let mut nested_set = serde_json::Map::new();
    nested_set.insert("size".into(), serde_json::Value::Object(nested_inner));
    assert_rejected(
        "PatchRaw.nested_key",
        EditOp::PatchRaw {
            target: frame,
            set: nested_set,
            unset: Vec::new(),
        },
    );

    let mut enum_set = serde_json::Map::new();
    enum_set.insert("blendMode".into(), serde_json::Value::String(big));
    assert_rejected(
        "PatchRaw.enum_value",
        EditOp::PatchRaw {
            target: frame,
            set: enum_set,
            unset: Vec::new(),
        },
    );

    // Opening another fixture must still succeed (schema identifier budget untouched).
    Document::open(fixture("vector.fig")).expect("schema interner budget must not be exhausted");
}
