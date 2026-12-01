//! Regression tests for PR #90 round-4 Batch C edit-ops fixes
//! (`IN-3`, `IN-4`, `IN-6`, `IN-7`, `IN-8`, `NB-2`).

use std::path::PathBuf;

use figstudio_fig::edit::text_runs::{TextStyleRunPatch, commit_text_data};
use figstudio_fig::edit::vector_net::BooleanOp;
use figstudio_fig::edit::{EditOp, History, Txn, describe_edit_ops_markdown, execute_edit_ops};
use figstudio_fig::{Document, Guid, Obj, Val};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn create_rect(
    doc: &mut Document,
    history: &mut History,
    parent: Guid,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Guid {
    execute_edit_ops(
        doc,
        history,
        &[EditOp::CreateShape {
            id: None,
            kind: "RECTANGLE".into(),
            parent,
            name: Some("Box".into()),
            x,
            y,
            width,
            height,
            corner_radius: 0.0,
            fill_hex: Some("#336699".into()),
            count: None,
            star_inner_scale: None,
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0]
}

fn create_frame(doc: &mut Document, history: &mut History, parent: Guid) -> Guid {
    execute_edit_ops(
        doc,
        history,
        &[EditOp::CreateShape {
            id: None,
            kind: "FRAME".into(),
            parent,
            name: Some("Frame".into()),
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 80.0,
            corner_radius: 0.0,
            fill_hex: Some("#FFFFFF".into()),
            count: None,
            star_inner_scale: None,
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0]
}

fn node_size(doc: &Document, id: Guid) -> (f32, f32) {
    let data = &doc.node(id).unwrap().data;
    (
        data.path(&["size", "x"]).and_then(Val::as_f32).unwrap(),
        data.path(&["size", "y"]).and_then(Val::as_f32).unwrap(),
    )
}

fn assert_atomic_err(doc: &mut Document, history: &mut History, ops: &[EditOp]) {
    let rev_before = doc.revision;
    let undo_before = history.undo_len();
    let pages_before = doc.pages.clone();
    let blobs_before = doc.blobs.len();
    let bytes_before = doc.to_bytes().unwrap();
    assert!(
        execute_edit_ops(doc, history, ops, None, None, false).is_err(),
        "expected edit batch to fail atomically: {ops:?}"
    );
    assert_eq!(doc.revision, rev_before);
    assert_eq!(history.undo_len(), undo_before);
    assert_eq!(doc.pages, pages_before);
    assert_eq!(doc.blobs.len(), blobs_before);
    assert_eq!(doc.to_bytes().unwrap(), bytes_before);
}

#[test]
fn height_auto_resize_text_preserves_fixed_width_across_text_edits() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(20);

    let text_id = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateText {
            id: None,
            parent: page,
            x: 10.0,
            y: 10.0,
            characters: "ab".into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 12.0,
            fill_hex: "#111111".into(),
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];

    execute_edit_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetTypography {
                target: text_id,
                font_family: None,
                font_style: None,
                font_size: None,
                align_horizontal: None,
                auto_resize: Some("HEIGHT".into()),
                extra: Default::default(),
            },
            EditOp::Resize {
                target: text_id,
                width: 12.0,
                height: 20.0,
            },
        ],
        None,
        None,
        false,
    )
    .unwrap();

    // Increasing fontSize above the fixed width must keep size.x == 12.0 while growing height.
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetTypography {
            target: text_id,
            font_family: None,
            font_style: None,
            font_size: Some(48.0),
            align_horizontal: None,
            auto_resize: None,
            extra: Default::default(),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let size_after_typo = node_size(&doc, text_id);
    assert_eq!(
        size_after_typo.0, 12.0,
        "HEIGHT text width must stay fixed at 12.0 after SetTypography, got {size_after_typo:?}"
    );
    assert!(
        size_after_typo.1 > 20.0,
        "HEIGHT text height should grow with fontSize, got {size_after_typo:?}"
    );

    // Replacing text with a longer string must also preserve width 12.0 and grow height.
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetText {
            target: text_id,
            characters: "abcdef".into(),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let size_after_set = node_size(&doc, text_id);
    assert_eq!(
        size_after_set.0, 12.0,
        "HEIGHT text width must stay fixed at 12.0 after SetText, got {size_after_set:?}"
    );
    assert!(
        size_after_set.1 > size_after_typo.1,
        "HEIGHT text height should grow with more wrapped characters: {size_after_typo:?} -> {size_after_set:?}"
    );

    // Splicing text must also preserve width 12.0 and grow height.
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SpliceText {
            target: text_id,
            utf16_start: 6,
            utf16_delete_len: 0,
            insert: "ghij".into(),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let size_after_splice = node_size(&doc, text_id);
    assert_eq!(
        size_after_splice.0, 12.0,
        "HEIGHT text width must stay fixed at 12.0 after SpliceText, got {size_after_splice:?}"
    );
    assert!(
        size_after_splice.1 > size_after_set.1,
        "HEIGHT text height should grow after splice: {size_after_set:?} -> {size_after_splice:?}"
    );
}

#[test]
fn boolean_combine_and_recompute_reject_unrepresentable_derived_coordinates_atomically() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(20);

    // 1. BooleanCombine with one visible overflowing operand + one hidden operand.
    let big_a = create_rect(&mut doc, &mut history, page, 0.0, 0.0, 1e20, 10.0);
    let hidden_b = create_rect(&mut doc, &mut history, page, 0.0, 0.0, 20.0, 10.0);
    let scale_a: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": big_a.to_string(),
        "set": {
            "transform": {
                "m00": 1e20, "m01": 0.0, "m02": 0.0,
                "m10": 0.0,  "m11": 1.0, "m12": 0.0
            }
        }
    }))
    .unwrap();
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[
            scale_a,
            EditOp::SetLayerProps {
                target: hidden_b,
                visible: Some(false),
                locked: None,
                opacity: None,
                blend_mode: None,
                clip_content: None,
                proportions_locked: None,
            },
        ],
        None,
        None,
        false,
    )
    .unwrap();

    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::BooleanCombine {
            operation: BooleanOp::Union,
            targets: vec![big_a, hidden_b],
            name: None,
            ordered: true,
        }],
    );

    // 2. BooleanCombine with two visible operands when one overflows f32 under transform.
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetLayerProps {
            target: hidden_b,
            visible: Some(true),
            locked: None,
            opacity: None,
            blend_mode: None,
            clip_content: None,
            proportions_locked: None,
        }],
        None,
        None,
        false,
    )
    .unwrap();
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::BooleanCombine {
            operation: BooleanOp::Union,
            targets: vec![big_a, hidden_b],
            name: None,
            ordered: true,
        }],
    );

    // 3. Recomputing an existing BOOLEAN_OPERATION when an operand edit overflows f32.
    let norm_a = create_rect(&mut doc, &mut history, page, 0.0, 0.0, 40.0, 20.0);
    let norm_b = create_rect(&mut doc, &mut history, page, 10.0, 5.0, 40.0, 20.0);
    let _bool_id = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::BooleanCombine {
            operation: BooleanOp::Union,
            targets: vec![norm_a, norm_b],
            name: Some("Combined".into()),
            ordered: true,
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];

    let overflow_operand: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": norm_a.to_string(),
        "set": {
            "transform": {
                "m00": 1e20, "m01": 0.0, "m02": 0.0,
                "m10": 0.0,  "m11": 1.0, "m12": 0.0
            }
        }
    }))
    .unwrap();
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[
            overflow_operand,
            EditOp::Resize {
                target: norm_a,
                width: 1e20,
                height: 20.0,
            },
        ],
    );

    // 4. Two individually finite f32 rects whose combined width (4e38) overflows f32 on rebase.
    let left_far = create_rect(&mut doc, &mut history, page, -2e38, 0.0, 10.0, 10.0);
    let right_far = create_rect(&mut doc, &mut history, page, 2e38, 0.0, 10.0, 10.0);
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::BooleanCombine {
            operation: BooleanOp::Union,
            targets: vec![left_far, right_far],
            name: None,
            ordered: true,
        }],
    );
}

#[test]
fn page_hierarchy_rejects_invalid_document_and_canvas_parenting_atomically() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let root = doc.root.expect("DOCUMENT root");
    let page1 = doc.pages[0];
    let mut history = History::new(20);

    let page2 = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreatePage {
            id: None,
            name: "Page 2".into(),
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
    let rect = create_rect(&mut doc, &mut history, page1, 0.0, 0.0, 40.0, 20.0);

    let patch_canvas_under_canvas: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": page2.to_string(),
        "set": {
            "parentIndex": { "guid": { "sessionID": page1.0, "localID": page1.1 }, "position": "!" }
        }
    }))
    .unwrap();
    let patch_orphan_canvas: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": page2.to_string(),
        "unset": ["parentIndex"]
    }))
    .unwrap();
    let patch_rect_under_root: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": rect.to_string(),
        "set": {
            "parentIndex": { "guid": { "sessionID": root.0, "localID": root.1 }, "position": "~" }
        }
    }))
    .unwrap();
    let patch_root_type: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": root.to_string(),
        "set": { "type": "FRAME" }
    }))
    .unwrap();
    let patch_page_type: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": page2.to_string(),
        "set": { "type": "FRAME" }
    }))
    .unwrap();

    for bad in [
        EditOp::Reparent {
            target: page2,
            new_parent: page1,
            index: None,
            keep_position: false,
        },
        EditOp::Reparent {
            target: page2,
            new_parent: rect,
            index: None,
            keep_position: false,
        },
        EditOp::Reparent {
            target: root,
            new_parent: page1,
            index: None,
            keep_position: false,
        },
        EditOp::Reparent {
            target: rect,
            new_parent: root,
            index: None,
            keep_position: false,
        },
        EditOp::CreateShape {
            id: None,
            kind: "RECTANGLE".into(),
            parent: root,
            name: None,
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        },
        EditOp::CreateShape {
            id: None,
            kind: "CANVAS".into(),
            parent: root,
            name: None,
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        },
        EditOp::CreateText {
            id: None,
            parent: root,
            x: 0.0,
            y: 0.0,
            characters: "nope".into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 12.0,
            fill_hex: "#000000".into(),
        },
        patch_canvas_under_canvas,
        patch_orphan_canvas,
        patch_rect_under_root,
        patch_root_type,
        patch_page_type,
    ] {
        assert_atomic_err(&mut doc, &mut history, &[bad]);
    }

    // Reordering a CANVAS directly under DOCUMENT must still succeed and undo cleanly.
    let pages_before = doc.pages.clone();
    assert_eq!(pages_before, vec![page1, page2]);
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::Reparent {
            target: page1,
            new_parent: root,
            index: None,
            keep_position: false,
        }],
        None,
        None,
        false,
    )
    .unwrap();
    assert_eq!(doc.pages, vec![page2, page1]);
    history.undo(&mut doc).unwrap().expect("undo page reorder");
    assert_eq!(doc.pages, pages_before);
}

#[test]
fn text_edit_ops_and_commit_text_data_reject_non_text_targets_atomically() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(20);
    let rect = create_rect(&mut doc, &mut history, page, 0.0, 0.0, 40.0, 20.0);
    let frame = create_frame(&mut doc, &mut history, page);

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
                target,
                font_family: None,
                font_style: None,
                font_size: Some(24.0),
                align_horizontal: None,
                auto_resize: None,
                extra: Default::default(),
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
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page1 = doc.pages[0];
    let mut history = History::new(20);
    let page2 = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreatePage {
            id: None,
            name: "Page 2".into(),
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
    let rect = create_rect(&mut doc, &mut history, page1, 0.0, 0.0, 40.0, 20.0);

    let mut expected_both = vec![page1, page2];
    expected_both.sort();

    // 1. Cross-page reparent must mark both source and destination pages dirty in dry_run.
    let move_ops = [EditOp::Reparent {
        target: rect,
        new_parent: page2,
        index: None,
        keep_position: false,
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
    assert_eq!(dry.dirty_pages, committed.dirty_pages);

    // 2. Delete on page2 + create on page1 in one batch must also match dry_run vs commit.
    let mixed_ops = [
        EditOp::DeleteNode { target: rect },
        EditOp::CreateShape {
            id: None,
            kind: "RECTANGLE".into(),
            parent: page1,
            name: None,
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        },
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

    let md = describe_edit_ops_markdown();
    assert!(
        md.contains(
            "`boolean_combine`: `{ operation: Union|Subtract|Intersect|Exclude, a, b, name? }`"
        ),
        "edit help must document `operation:` on boolean_combine"
    );
    assert!(
        !md.contains("`boolean_combine`: `{ op:"),
        "edit help must not document wrong `op:` field on boolean_combine"
    );
    assert!(
        md.contains("BOOLEAN_OPERATION") && md.contains("fillGeometry"),
        "edit help must document the TEXT operand restriction inside BOOLEAN_OPERATION"
    );
    assert!(
        md.contains("`rotate`: `{ target, degrees }`") && md.contains("clockwise"),
        "edit help must document clockwise-positive degrees on rotate"
    );
}
