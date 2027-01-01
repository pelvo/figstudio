//! Integration tests for edit-op validation, GUID allocation, numeric/surrogate bounds,
//! `PatchRaw` enum coercion, text-range styling, dry-run dirty-page reporting, and MCP edit help.

mod common;

use std::collections::HashSet;

use common::{
    assert_atomic_err, create_named_shape, node_val, open_doc, run_ops, shape_op, size_of, text_op,
};
use figstudio_fig::edit::text_runs::{TextStyleRunPatch, apply_text_range_style, commit_text_data};
use figstudio_fig::edit::{
    EDIT_SESSION_BASE, EditOp, GuidAlloc, Txn, describe_edit_ops_markdown, execute_edit_ops,
};
use figstudio_fig::tokens::{Tokens, Value};
use figstudio_fig::{Document, Guid, Obj, Val, intern};

fn shape(kind: &str, parent: Guid, x: f64, y: f64) -> EditOp {
    shape_op(kind, parent, None, [x, y, 40.0, 30.0], None)
}

fn create_box(
    doc: &mut Document,
    history: &mut figstudio_fig::edit::History,
    parent: Guid,
    rect: [f64; 4],
) -> Guid {
    create_named_shape(doc, history, "RECTANGLE", parent, Some("Box"), rect)
}

fn bold_range(start: usize, end: usize, target: Guid) -> EditOp {
    EditOp::StyleTextRange {
        target,
        utf16_start: start,
        utf16_end: end,
        style: TextStyleRunPatch {
            font_style: Some("Bold".into()),
            ..Default::default()
        },
    }
}

fn style_ids(td: &Val) -> Vec<u32> {
    td.get("characterStyleIDs")
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .filter_map(Val::as_u32)
        .collect()
}

#[test]
fn range_text_edits_preserve_extra_text_data_fields() {
    let (mut doc, _page, mut history) = open_doc("structure.fig");
    let text_id = doc
        .nodes
        .iter()
        .find(|n| n.kind == "TEXT")
        .expect("TEXT in fixture")
        .id;

    let mut td = doc
        .node(text_id)
        .unwrap()
        .data
        .get("textData")
        .cloned()
        .unwrap()
        .into_owned();
    td.set("truncationStartIndex", Val::Int(3));
    let mut txn = Txn::new("seed");
    txn.set_field(text_id, "textData", td);
    doc.apply_txn(&txn).unwrap();

    run_ops(
        &mut doc,
        &mut history,
        &[serde_json::from_value(serde_json::json!({
            "op": "style_text_range",
            "target": text_id.to_string(),
            "utf16_start": 0,
            "utf16_end": 1,
            "style": { "fontSize": 20.0 }
        }))
        .unwrap()],
    );
    assert_eq!(
        doc.node(text_id)
            .unwrap()
            .data
            .path(&["textData", "truncationStartIndex"])
            .and_then(Val::as_u32),
        Some(3),
        "range style edit dropped extra textData fields"
    );

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SpliceText {
            target: text_id,
            utf16_start: 0,
            utf16_delete_len: 1,
            insert: "Z".into(),
        }],
    );
    assert_eq!(
        doc.node(text_id)
            .unwrap()
            .data
            .path(&["textData", "truncationStartIndex"])
            .and_then(Val::as_u32),
        Some(3),
        "splice_text dropped extra textData fields"
    );
}

#[test]
fn duplicate_then_create_in_one_batch_gets_distinct_guids() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let rect = run_ops(
        &mut doc,
        &mut history,
        &[shape("RECTANGLE", page, 0.0, 0.0)],
    )[0];
    let created = run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::DuplicateNode {
                target: rect,
                dx: 10.0,
                dy: 0.0,
            },
            shape("RECTANGLE", page, 50.0, 0.0),
            EditOp::DuplicateNode {
                target: rect,
                dx: 20.0,
                dy: 0.0,
            },
        ],
    );
    assert_eq!(created.len(), 3);
    let unique: HashSet<Guid> = created.iter().copied().collect();
    assert_eq!(unique.len(), 3, "created GUIDs must be distinct");
    assert!(created.iter().all(|id| doc.node(*id).is_some()));
}

#[test]
fn explicit_guid_in_create_ops_advances_allocator_past_collision() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    let first_auto = GuidAlloc::for_document(&doc).next_guid();
    let explicit_shape = first_auto;
    let explicit_text = Guid(first_auto.0, first_auto.1 + 5);
    let explicit_page = Guid(first_auto.0, first_auto.1 + 10);

    let rect_with_id = |id: Option<Guid>, x: f64| EditOp::CreateShape {
        id,
        kind: "RECTANGLE".into(),
        parent: page,
        name: None,
        x,
        y: 0.0,
        width: 20.0,
        height: 20.0,
        corner_radius: 0.0,
        fill_hex: None,
        count: None,
        star_inner_scale: None,
    };

    let created = run_ops(
        &mut doc,
        &mut history,
        &[
            rect_with_id(Some(explicit_shape), 0.0),
            rect_with_id(None, 30.0),
            EditOp::CreateText {
                id: Some(explicit_text),
                parent: page,
                x: 0.0,
                y: 30.0,
                characters: "Explicit".into(),
                font_family: "Inter".into(),
                font_style: "Regular".into(),
                font_size: 14.0,
                fill_hex: "#000000".into(),
            },
            text_op(page, 0.0, 60.0, "Auto"),
            EditOp::CreatePage {
                id: Some(explicit_page),
                name: "Explicit Page".into(),
            },
            EditOp::CreatePage {
                id: None,
                name: "Auto Page".into(),
            },
        ],
    );

    assert_eq!(created.len(), 6);
    assert_eq!(created[0], explicit_shape);
    assert_eq!(created[2], explicit_text);
    assert_eq!(created[4], explicit_page);

    let unique: HashSet<Guid> = created.iter().copied().collect();
    assert_eq!(unique.len(), 6, "all created GUIDs must be distinct");
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    for id in &created {
        assert!(doc.node(*id).is_some(), "missing created node {id}");
        assert!(reopened.node(*id).is_some(), "missing reopened node {id}");
    }
}

#[test]
fn created_node_ids_use_a_session_figma_accepts() {
    // Figma's importer refuses a file whose new node GUIDs have a session above i32::MAX
    // ("Server temporarily unavailable"); the same edits imported once the session was lowered.
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let id = create_box(&mut doc, &mut history, page, [0.0, 0.0, 40.0, 20.0]);
    assert!(
        i32::try_from(id.0).is_ok(),
        "created node {id} has a session above i32::MAX"
    );
    assert!(
        i32::try_from(GuidAlloc::for_document(&doc).next_guid().0).is_ok(),
        "next allocation has a session above i32::MAX"
    );
}

#[test]
fn guid_allocator_never_collides_at_u32_max_session_boundary() {
    for (seeded, expected_next) in [
        (
            vec![Guid(u32::MAX, 1), Guid(u32::MAX, u32::MAX - 1)],
            Some(Guid(EDIT_SESSION_BASE, 1)),
        ),
        (
            vec![Guid(u32::MAX, 1), Guid(u32::MAX, u32::MAX)],
            Some(Guid(EDIT_SESSION_BASE, 1)),
        ),
        // Seeds the first slot in the rolled-over session *before* EDIT_SESSION_BASE at u32::MAX,
        // so `reserve()` records `(EDIT_SESSION_BASE + 1, 1)` in `occupied`, rolls over to it on
        // `(EDIT_SESSION_BASE, u32::MAX)`, and `next_guid()` genuinely skips the occupied slot.
        (
            vec![
                Guid(EDIT_SESSION_BASE + 1, 1),
                Guid(EDIT_SESSION_BASE, u32::MAX),
                Guid(u32::MAX, u32::MAX),
            ],
            Some(Guid(EDIT_SESSION_BASE + 1, 2)),
        ),
    ] {
        let (mut doc, page, mut history) = open_doc("structure.fig");
        for (i, gid) in seeded.iter().copied().enumerate() {
            let mut t = Txn::new("seed high guid");
            t.create_node(
                gid,
                node_val(
                    gid,
                    "ROUNDED_RECTANGLE",
                    &format!("High {i}"),
                    Some((page, &format!("~{i}"))),
                    &[],
                ),
            );
            doc.apply_txn(&t).unwrap();
        }
        let next = GuidAlloc::for_document(&doc).next_guid();
        assert!(
            doc.node(next).is_none(),
            "GuidAlloc returned already-occupied guid {next} for seeded {seeded:?}"
        );
        if let Some(want) = expected_next {
            assert_eq!(next, want, "unexpected next_guid for seeded {seeded:?}");
        }
        let created = create_box(&mut doc, &mut history, page, [0.0, 0.0, 40.0, 20.0]);
        assert_eq!(created, next);
        assert!(doc.node(created).is_some());
    }
}

#[test]
fn non_finite_f32_edits_fail_atomically_while_preexisting_nan_survives_delete_undo() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let rect = create_box(&mut doc, &mut history, page, [10.0, 20.0, 40.0, 20.0]);

    let patch_inf_bits: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": rect.to_string(),
        "set": { "opacity": { "$float_bits": "7ff0000000000000" } }
    }))
    .unwrap();
    let patch_overflow: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": rect.to_string(),
        "set": { "opacity": 1e100 }
    }))
    .unwrap();

    for bad in [
        EditOp::Move {
            target: rect,
            x: 1e100,
            y: 0.0,
            relative: false,
        },
        EditOp::Move {
            target: rect,
            x: f64::NAN,
            y: 0.0,
            relative: false,
        },
        EditOp::Resize {
            target: rect,
            width: 1e100,
            height: 10.0,
        },
        EditOp::Resize {
            target: rect,
            width: f64::NAN,
            height: 10.0,
        },
        EditOp::SetLayerProps {
            proportions_locked: None,
            target: rect,
            visible: None,
            locked: None,
            opacity: Some(f64::INFINITY),
            blend_mode: None,
            clip_content: None,
        },
        EditOp::Rotate {
            pivot: Default::default(),
            target: rect,
            degrees: f64::NAN,
        },
        patch_inf_bits,
        patch_overflow,
    ] {
        assert_atomic_err(&mut doc, &mut history, &[bad]);
    }

    // Seed a pre-existing Figma-authored NaN on the node directly (simulating an opened file).
    let node = doc.nodes.iter_mut().find(|n| n.id == rect).unwrap();
    node.data.set("cornerRadius", Val::Float(f64::NAN));
    let before_delete = doc.to_bytes().unwrap();

    // Deleting and undoing a node with a pre-existing NaN must succeed and round-trip.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode { target: rect }],
    );
    assert!(doc.node(rect).is_none());
    history.undo(&mut doc).unwrap().expect("undo delete");
    assert!(
        doc.node(rect)
            .unwrap()
            .data
            .num("cornerRadius")
            .unwrap()
            .is_nan()
    );
    assert_eq!(doc.to_bytes().unwrap(), before_delete);

    // Overwriting a pre-existing NaN field with a finite value and undoing must also succeed.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetCornerRadii {
            target: rect,
            radii: [4.0; 4],
            smoothing: None,
        }],
    );
    history.undo(&mut doc).unwrap().expect("undo modify");
    assert!(
        doc.node(rect)
            .unwrap()
            .data
            .num("cornerRadius")
            .unwrap()
            .is_nan()
    );
    history.redo(&mut doc).unwrap().expect("redo modify");
    assert_eq!(doc.node(rect).unwrap().data.num("cornerRadius"), Some(4.0));
}

#[test]
fn patch_raw_coerces_top_level_and_nested_kiwi_enums_and_rejects_invalid_variants() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let target = run_ops(
        &mut doc,
        &mut history,
        &[shape_op(
            "RECTANGLE",
            page,
            None,
            [0.0, 0.0, 50.0, 50.0],
            None,
        )],
    )[0];
    let blob_idx = doc
        .node(target)
        .unwrap()
        .data
        .get("fillGeometry")
        .unwrap()
        .items()[0]
        .get("commandsBlob")
        .and_then(Val::as_u32)
        .unwrap();

    // Deserialize PatchRaw from JSON exactly as MCP `apply_edits` does, covering top-level enums,
    // nested message/struct enums, and byte-array fields (`image.hash`).
    let sample_hash: Vec<u8> = (0u8..20u8).collect();
    let op: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": target.to_string(),
        "set": {
            "blendMode": "MULTIPLY",
            "strokeCap": "ROUND",
            "fillPaints": [
                {
                    "type": "SOLID",
                    "visible": true,
                    "opacity": 1.0,
                    "blendMode": "NORMAL",
                    "color": { "r": 0.0, "g": 1.0, "b": 0.0, "a": 1.0 }
                },
                {
                    "type": "IMAGE",
                    "visible": true,
                    "opacity": 1.0,
                    "blendMode": "NORMAL",
                    "imageScaleMode": "FILL",
                    "image": {
                        "hash": sample_hash,
                        "name": "000102030405060708090a0b0c0d0e0f10111213"
                    }
                }
            ],
            "fillGeometry": [{
                "windingRule": "ODD",
                "commandsBlob": blob_idx,
                "styleID": 0
            }]
        }
    }))
    .unwrap();
    run_ops(&mut doc, &mut history, &[op]);

    let d = &doc.node(target).unwrap().data;
    assert!(matches!(d.get("blendMode"), Some(Val::Enum("MULTIPLY"))));
    assert!(matches!(d.get("strokeCap"), Some(Val::Enum("ROUND"))));
    assert!(matches!(
        d.get("fillPaints").unwrap().items()[0].get("type"),
        Some(Val::Enum("SOLID"))
    ));
    assert_eq!(
        d.get("fillPaints").unwrap().items()[1]
            .path(&["image", "hash"])
            .and_then(Val::as_bytes),
        Some(sample_hash.as_slice()),
        "byte[] field must coerce into Val::Bytes"
    );
    assert!(matches!(
        d.get("fillGeometry").unwrap().items()[0].get("windingRule"),
        Some(Val::Enum("ODD"))
    ));

    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    assert_eq!(
        reopened.node(target).unwrap().data.text("blendMode"),
        Some("MULTIPLY")
    );

    let bad_op: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": target.to_string(),
        "set": { "blendMode": "NOT_A_REAL_BLEND_MODE" }
    }))
    .unwrap();
    assert_atomic_err(&mut doc, &mut history, &[bad_op]);
}

#[test]
fn set_variable_color_preserves_hex_alpha_across_save_and_reopen() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let mode_alpha = Guid(42, 1);
    let mode_opaque = Guid(42, 2);
    let var_id = Guid(42, 3);

    let mut seed = Txn::new("seed color variable");
    seed.create_node(
        var_id,
        node_val(
            var_id,
            "VARIABLE",
            "Accent",
            Some((page, "~z")),
            &[("variableResolvedType", Val::Enum(intern("COLOR")))],
        ),
    );
    doc.apply_txn(&seed).unwrap();

    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetVariableColor {
                variable: var_id,
                mode: mode_alpha,
                hex: "#33669980".into(),
            },
            EditOp::SetVariableColor {
                variable: var_id,
                mode: mode_opaque,
                hex: "#336699".into(),
            },
        ],
    );

    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let tokens = Tokens::new(&reopened);
    let alias_ref = Val::Obj(Obj::from([(
        "value",
        Val::Obj(Obj::from([("alias", var_id.to_val())])),
    )]));

    let Some(Value::Color(c_alpha)) = tokens.resolve(&alias_ref, Some(mode_alpha)) else {
        panic!("expected resolved color for translucent mode");
    };
    assert!((c_alpha.num("r").unwrap() - 0x33 as f32 / 255.0).abs() < 1e-4);
    assert!((c_alpha.num("g").unwrap() - 0x66 as f32 / 255.0).abs() < 1e-4);
    assert!((c_alpha.num("b").unwrap() - 0x99 as f32 / 255.0).abs() < 1e-4);
    let a = c_alpha.num("a").unwrap();
    assert!(
        (a - 128.0 / 255.0).abs() < 1e-4,
        "expected alpha 128/255, got {a}"
    );

    let Some(Value::Color(c_opaque)) = tokens.resolve(&alias_ref, Some(mode_opaque)) else {
        panic!("expected resolved color for opaque mode");
    };
    assert!((c_opaque.num("a").unwrap() - 1.0).abs() < 1e-5);
}

#[test]
fn text_edits_preserve_style_runs_and_utf16_surrogate_boundaries() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    // 1. Plain SetText keeps runs outside the changed span without leaking into the edited tail.
    let prefix = run_ops(
        &mut doc,
        &mut history,
        &[text_op(page, 0.0, 0.0, "Hello world")],
    )[0];
    run_ops(
        &mut doc,
        &mut history,
        &[
            bold_range(0, 5, prefix),
            EditOp::SetText {
                target: prefix,
                characters: "Hello there".into(),
            },
        ],
    );
    let prefix_td = doc.node(prefix).unwrap().data.get("textData").unwrap();
    assert_eq!(prefix_td.text("characters"), Some("Hello there"));
    let prefix_ids = style_ids(prefix_td);
    assert!(
        prefix_ids.len() >= 5 && prefix_ids[..5].iter().all(|&i| i != 0),
        "bold run on \"Hello\" was dropped: {prefix_ids:?}"
    );
    assert!(
        prefix_ids.iter().skip(5).all(|&i| i == 0),
        "edited tail inherited the bold run: {prefix_ids:?}"
    );

    // 2. Equal-length SetText preserves positional style IDs across single- and multi-style spans.
    let plain = run_ops(&mut doc, &mut history, &[text_op(page, 0.0, 80.0, "Hi a")])[0];
    run_ops(
        &mut doc,
        &mut history,
        &[
            bold_range(0, 2, plain),
            bold_range(3, 4, plain),
            EditOp::SetText {
                target: plain,
                characters: "Hi b".into(),
            },
        ],
    );
    assert_eq!(
        style_ids(doc.node(plain).unwrap().data.get("textData").unwrap()),
        vec![1, 1, 0, 1],
        "SetText dropped bold on equal-length replacement"
    );

    let multi = run_ops(&mut doc, &mut history, &[text_op(page, 0.0, 120.0, "a b")])[0];
    run_ops(
        &mut doc,
        &mut history,
        &[
            bold_range(0, 1, multi),
            EditOp::StyleTextRange {
                target: multi,
                utf16_start: 2,
                utf16_end: 3,
                style: TextStyleRunPatch {
                    font_size: Some(20.0),
                    ..Default::default()
                },
            },
        ],
    );
    assert_eq!(
        style_ids(doc.node(multi).unwrap().data.get("textData").unwrap()),
        vec![1, 0, 2]
    );
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetText {
            target: multi,
            characters: "x y".into(),
        }],
    );
    assert_eq!(
        style_ids(doc.node(multi).unwrap().data.get("textData").unwrap()),
        vec![1, 0, 2],
        "equal-length multi-style replacement lost positional style IDs"
    );

    // 3. UTF-16 surrogate pair boundaries: replacing 2 differently-styled BMP chars with one
    //    2-unit emoji keeps one style across both surrogate units and compacts the unused style;
    //    splicing across two surrogate pairs fails atomically.
    let emoji = run_ops(&mut doc, &mut history, &[text_op(page, 0.0, 160.0, "AxyB")])[0];
    run_ops(
        &mut doc,
        &mut history,
        &[
            bold_range(1, 2, emoji),
            EditOp::StyleTextRange {
                target: emoji,
                utf16_start: 2,
                utf16_end: 3,
                style: TextStyleRunPatch {
                    font_size: Some(22.0),
                    ..Default::default()
                },
            },
            EditOp::SetText {
                target: emoji,
                characters: "A🦀B".into(),
            },
        ],
    );
    let emoji_td = doc.node(emoji).unwrap().data.get("textData").unwrap();
    assert_eq!(emoji_td.text("characters"), Some("A🦀B"));
    assert_eq!(
        style_ids(emoji_td),
        vec![0, 1, 1],
        "2-unit surrogate pair must share a single consistent style ID"
    );
    assert_eq!(
        emoji_td.get("styleOverrideTable").unwrap().items().len(),
        1,
        "unused style 2 must be compacted once surrogate pair uses style 1"
    );

    let pair = run_ops(&mut doc, &mut history, &[text_op(page, 0.0, 200.0, "🦀🚀")])[0];
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::SpliceText {
            target: pair,
            utf16_start: 1,
            utf16_delete_len: 2,
            insert: String::new(),
        }],
    );
}

#[test]
fn style_text_range_rejects_surrogate_pair_splits_and_accepts_full_scalar_span() {
    let patch = TextStyleRunPatch {
        font_size: Some(20.0),
        ..Default::default()
    };
    let td = Val::Obj(Obj::from([("characters", Val::Str("🦀".into()))]));

    for (start, end) in [(1, 2), (0, 1), (1, 1)] {
        assert!(
            apply_text_range_style(&td, start, end, &patch).is_err(),
            "expected range [{start}, {end}) on surrogate pair to fail"
        );
    }
    let ok = apply_text_range_style(&td, 0, 2, &patch).expect("full surrogate pair range");
    assert_eq!(style_ids(&ok), vec![1, 1]);

    // Also verify via public execute_edit_ops boundary.
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let txt = run_ops(&mut doc, &mut history, &[text_op(page, 0.0, 0.0, "🦀")])[0];
    for (start, end) in [(1, 2), (0, 1), (1, 1)] {
        assert_atomic_err(
            &mut doc,
            &mut history,
            &[EditOp::StyleTextRange {
                target: txt,
                utf16_start: start,
                utf16_end: end,
                style: patch.clone(),
            }],
        );
    }
}

#[test]
fn style_text_range_rejects_invalid_fill_hex_atomically() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let txt = run_ops(&mut doc, &mut history, &[text_op(page, 0.0, 0.0, "Hello")])[0];
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::StyleTextRange {
            target: txt,
            utf16_start: 0,
            utf16_end: 3,
            style: TextStyleRunPatch {
                fill_hex: Some("not-a-colour".into()),
                ..Default::default()
            },
        }],
    );
}

#[test]
fn height_auto_resize_text_preserves_fixed_width_across_text_edits() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let text_id = run_ops(&mut doc, &mut history, &[text_op(page, 10.0, 10.0, "ab")])[0];

    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetTypography {
                extra: Default::default(),
                target: text_id,
                font_family: None,
                font_style: None,
                font_size: None,
                align_horizontal: None,
                auto_resize: Some("HEIGHT".into()),
            },
            EditOp::Resize {
                target: text_id,
                width: 12.0,
                height: 20.0,
            },
        ],
    );

    // Increasing fontSize above the fixed width keeps size.x == 12.0 while growing height.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetTypography {
            extra: Default::default(),
            target: text_id,
            font_family: None,
            font_style: None,
            font_size: Some(48.0),
            align_horizontal: None,
            auto_resize: None,
        }],
    );
    let size_after_typo = size_of(&doc, text_id);
    assert_eq!(size_after_typo.0, 12.0);
    assert!(size_after_typo.1 > 20.0);

    // Replacing text with a longer string preserves width 12.0 and grows height further.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetText {
            target: text_id,
            characters: "abcdef".into(),
        }],
    );
    let size_after_set = size_of(&doc, text_id);
    assert_eq!(size_after_set.0, 12.0);
    assert!(size_after_set.1 > size_after_typo.1);

    // Splicing text preserves width 12.0 and grows height further.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SpliceText {
            target: text_id,
            utf16_start: 6,
            utf16_delete_len: 0,
            insert: "ghij".into(),
        }],
    );
    let size_after_splice = size_of(&doc, text_id);
    assert_eq!(size_after_splice.0, 12.0);
    assert!(size_after_splice.1 > size_after_set.1);
}

#[test]
fn text_edit_ops_and_commit_text_data_reject_non_text_targets_atomically() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let rect = create_box(&mut doc, &mut history, page, [0.0, 0.0, 40.0, 20.0]);
    let frame = create_named_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("Frame"),
        [0.0, 0.0, 100.0, 80.0],
    );

    for target in [rect, frame] {
        for bad in [
            EditOp::SetText {
                target,
                characters: "oops".into(),
            },
            EditOp::SpliceText {
                target,
                utf16_start: 0,
                utf16_delete_len: 0,
                insert: "oops".into(),
            },
            EditOp::StyleTextRange {
                target,
                utf16_start: 0,
                utf16_end: 0,
                style: TextStyleRunPatch {
                    font_size: Some(18.0),
                    ..Default::default()
                },
            },
            EditOp::SetTypography {
                extra: Default::default(),
                target,
                font_family: None,
                font_style: None,
                font_size: Some(24.0),
                align_horizontal: None,
                auto_resize: None,
            },
        ] {
            assert_atomic_err(&mut doc, &mut history, &[bad]);
        }

        let mut txn = Txn::new("direct commit");
        let td = Val::Obj(Obj::from([("characters", Val::Str("oops".into()))]));
        assert!(
            commit_text_data(&doc, &mut txn, target, td).is_err(),
            "commit_text_data must reject non-TEXT target {target}"
        );
        assert!(txn.is_empty());
    }
}

#[test]
fn dry_run_reports_same_dirty_pages_as_commit_for_cross_page_moves() {
    let (mut doc, page1, mut history) = open_doc("structure.fig");
    let page2 = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreatePage {
            id: None,
            name: "Page 2".into(),
        }],
    )[0];
    let rect = create_box(&mut doc, &mut history, page1, [0.0, 0.0, 40.0, 20.0]);

    let mut expected_both = vec![page1, page2];
    expected_both.sort();

    // 1. Cross-page reparent must mark both source and destination pages dirty in dry_run.
    let move_ops = [EditOp::Reparent {
        keep_position: false,
        target: rect,
        new_parent: page2,
        index: None,
    }];
    let rev_before = doc.revision;
    let (dry, dry_dirty) =
        execute_edit_ops(&mut doc, &mut history, &move_ops, None, None, true).unwrap();
    assert!(!dry.applied);
    assert_eq!(doc.revision, rev_before);
    assert!(dry_dirty.pages.is_empty());
    assert_eq!(dry.dirty_pages, expected_both);

    let (committed, _) =
        execute_edit_ops(&mut doc, &mut history, &move_ops, None, None, false).unwrap();
    assert_eq!(committed.dirty_pages, expected_both);

    // 2. Delete on page2 + create on page1 in one batch must also match dry_run vs commit.
    let mixed_ops = [
        EditOp::DeleteNode { target: rect },
        shape_op("RECTANGLE", page1, None, [0.0, 0.0, 10.0, 10.0], None),
    ];
    let (dry_mixed, _) =
        execute_edit_ops(&mut doc, &mut history, &mixed_ops, None, None, true).unwrap();
    let (committed_mixed, _) =
        execute_edit_ops(&mut doc, &mut history, &mixed_ops, None, None, false).unwrap();
    assert_eq!(dry_mixed.dirty_pages, expected_both);
    assert_eq!(dry_mixed.dirty_pages, committed_mixed.dirty_pages);
}

#[test]
fn edit_help_documents_boolean_operation_field_and_text_restrictions() {
    let valid: EditOp = serde_json::from_value(serde_json::json!({
        "op": "boolean_combine",
        "operation": "Union",
        "a": "1:1",
        "b": "1:2"
    }))
    .expect("boolean_combine uses `operation` field");
    assert!(matches!(valid, EditOp::BooleanCombine { .. }));

    let invalid = serde_json::from_value::<EditOp>(serde_json::json!({
        "op": "boolean_combine",
        "a": "1:1",
        "b": "1:2"
    }));
    assert!(
        invalid.is_err(),
        "boolean_combine without `operation` must fail deserialization"
    );

    // Exhaustive compile-time list of every EditOp wire tag so newly added ops cannot go undocumented.
    macro_rules! edit_op_tags {
        ($($variant:ident => $tag:literal),* $(,)?) => {
            const ALL_EDIT_OP_TAGS: &[&str] = &[$($tag),*];
            fn wire_tag(op: &EditOp) -> &'static str {
                match op {
                    $(EditOp::$variant { .. } => $tag,)*
                }
            }
        };
    }
    edit_op_tags! {
        CreateShape => "create_shape",
        CreateText => "create_text",
        CreatePage => "create_page",
        DeleteNode => "delete_node",
        DuplicateNode => "duplicate_node",
        Rename => "rename",
        SetLayerProps => "set_layer_props",
        Move => "move",
        Resize => "resize",
        Rotate => "rotate",
        Reparent => "reparent",
        SetCornerRadii => "set_corner_radii",
        SetConstraints => "set_constraints",
        SetAutoLayout => "set_auto_layout",
        SetAutoLayoutChild => "set_auto_layout_child",
        SetAutoLayoutGridChild => "set_auto_layout_grid_child",
        SetAutoLayoutGridTrack => "set_auto_layout_grid_track",
        SetSolidFill => "set_solid_fill",
        SetImageFill => "set_image_fill",
        SetStroke => "set_stroke",
        SetEffects => "set_effects",
        SetText => "set_text",
        SpliceText => "splice_text",
        StyleTextRange => "style_text_range",
        SetTypography => "set_typography",
        SetInstanceOverride => "set_instance_override",
        ResetInstanceOverride => "reset_instance_override",
        SetComponentProp => "set_component_prop",
        CreateSlotContent => "create_slot_content",
        SwitchVariant => "switch_variant",
        SwapInstance => "swap_instance",
        DetachInstance => "detach_instance",
        CreateComponent => "create_component",
        InstantiateComponent => "instantiate_component",
        BindStyle => "bind_style",
        CreateFillStyle => "create_fill_style",
        BindPaintVariable => "bind_paint_variable",
        BindStopVariable => "bind_stop_variable",
        SetVariableMode => "set_variable_mode",
        SetVariableColor => "set_variable_color",
        SetVectorNetwork => "set_vector_network",
        BooleanCombine => "boolean_combine",
        AddAnnotation => "add_annotation",
        EditAnnotation => "edit_annotation",
        RemoveAnnotation => "remove_annotation",
        AddAnnotationCategory => "add_annotation_category",
        EditAnnotationCategory => "edit_annotation_category",
        RemoveAnnotationCategory => "remove_annotation_category",
        AddMeasurement => "add_measurement",
        RemoveMeasurement => "remove_measurement",
        SetKeyframe => "set_keyframe",
        SetKeyframeVector => "set_keyframe_vector",
        InsertKeyframeVector => "insert_keyframe_vector",
        DeleteKeyframe => "delete_keyframe",
        MoveKeyframe => "move_keyframe",
        CreateMotionTrack => "create_motion_track",
        PatchRaw => "patch_raw",
        Group => "group",
        FrameSelection => "frame_selection",
        Ungroup => "ungroup",
        Align => "align",
        Distribute => "distribute",
        Flip => "flip",
        Reorder => "reorder",
        AddEffect => "add_effect",
        UpdateEffect => "update_effect",
        RemoveEffect => "remove_effect",
        MoveEffect => "move_effect",
        SetPaints => "set_paints",
        AddPaint => "add_paint",
        UpdatePaint => "update_paint",
        SetShaderFillColor => "set_shader_fill_color",
        SetShaderFillNumber => "set_shader_fill_number",
        SetShaderFillSelect => "set_shader_fill_select",
        SetShaderFillCirclePoint => "set_shader_fill_circle_point",
        SetShaderBoolDefault => "set_shader_bool_default",
        RemovePaint => "remove_paint",
        MovePaint => "move_paint",
        SetStrokeBrush => "set_stroke_brush",
        SetBrushType => "set_brush_type",
        SetScatterStrokeSettings => "set_scatter_stroke_settings",
        SetStrokeStyle => "set_stroke_style",
        AddComponentProp => "add_component_prop",
        EditComponentProp => "edit_component_prop",
        RemoveComponentProp => "remove_component_prop",
        SetPreferredValues => "set_preferred_values",
        BindComponentProp => "bind_component_prop",
        UnbindComponentProp => "unbind_component_prop",
        CombineAsVariants => "combine_as_variants",
        AddVariant => "add_variant",
        ConvertToVector => "convert_to_vector",
        Flatten => "flatten",
        ShapeBuilder => "shape_builder",
        OutlineStroke => "outline_stroke",
        EditVectorNetwork => "edit_vector_network",
        SetVectorRegionFill => "set_vector_region_fill",
        CreateStyle => "create_style",
        UpdateStyle => "update_style",
        DeleteStyle => "delete_style",
        CreateVariableCollection => "create_variable_collection",
        AddVariableMode => "add_variable_mode",
        RenameVariableMode => "rename_variable_mode",
        RemoveVariableMode => "remove_variable_mode",
        CreateVariable => "create_variable",
        SetVariableValue => "set_variable_value",
        RenameVariable => "rename_variable",
        DeleteVariable => "delete_variable",
        SetVariableScopes => "set_variable_scopes",
        SetVariableCodeSyntax => "set_variable_code_syntax",
        BindVariable => "bind_variable",
        SetMask => "set_mask",
        SetLayoutGrids => "set_layout_grids",
        SetExportSettings => "set_export_settings",
        EditExportSetting => "edit_export_setting",
        SetReactions => "set_reactions",
        SetFlowStart => "set_flow_start",
        SetScrollBehavior => "set_scroll_behavior",
        SetOverlaySettings => "set_overlay_settings",
    }
    assert_eq!(
        serde_json::to_value(&valid).unwrap()["op"].as_str(),
        Some(wire_tag(&valid))
    );

    let md = describe_edit_ops_markdown();
    for tag in ALL_EDIT_OP_TAGS {
        assert!(
            md.contains(&format!("`{tag}`")),
            "describe_edit_ops_markdown() is missing documentation for EditOp tag `{tag}`"
        );
    }

    let find_line = |tag: &str| {
        md.lines()
            .find(|l| l.contains(&format!("`{tag}`")))
            .unwrap_or_else(|| panic!("missing line for `{tag}`"))
    };

    let bool_line = find_line("boolean_combine");
    assert!(
        bool_line.contains("operation") && !bool_line.contains("`boolean_combine`: `{ op:"),
        "boolean_combine help must document `operation` and not `op:`: {bool_line}"
    );

    let rotate_line = find_line("rotate");
    assert!(
        rotate_line.contains("degrees") && rotate_line.contains("clockwise"),
        "rotate help must document clockwise-positive `degrees`: {rotate_line}"
    );

    let typo_line = find_line("set_typography");
    assert!(
        typo_line.contains("BOOLEAN_OPERATION") && typo_line.contains("fillGeometry"),
        "text/typography help must document BOOLEAN_OPERATION and fillGeometry restriction: {typo_line}"
    );
}

#[test]
fn edit_help_documents_pattern_paints_and_rendering_limits() {
    let help = describe_edit_ops_markdown();
    let paint = help.lines().find(|line| line.contains("type: pattern"));
    let paint = paint.expect("pattern paint help");
    for term in [
        "source",
        "scale",
        "spacing?: [x,y]",
        "tile_type",
        "alignment",
        "fraction of the tile",
        "not drawn",
        "center",
        "end",
        "hexagonal",
    ] {
        assert!(paint.contains(term), "pattern paint help missing {term:?}");
    }
    let patch = help
        .lines()
        .find(|line| line.contains("pattern `update_paint`"));
    let patch = patch.expect("pattern patch help");
    for term in [
        "source",
        "tile_scale",
        "spacing_x",
        "spacing_y",
        "tile_type",
        "horizontal_alignment",
        "vertical_alignment",
    ] {
        assert!(patch.contains(term), "pattern patch help missing {term:?}");
    }
}
