//! Integration tests for edit-op validation, numeric/hex/surrogate bounds, transaction
//! undo/atomicity, text-range styling, boolean coordinate validation, and dry-run reporting.

mod common;

use common::{
    assert_atomic_err, component_with_instance, create_named_shape, create_shape, fixture, run_ops,
    shape_op, size_of,
};
use figstudio_fig::edit::geometry::{
    ellipse_commands, encode_path_commands, make_path_entry, polygon_or_star_commands,
    rounded_rect_commands,
};
use figstudio_fig::edit::styles_vars::{hex_paint, image_paint};
use figstudio_fig::edit::text_runs::{TextStyleRunPatch, apply_text_range_style, commit_text_data};
use figstudio_fig::edit::vector_net::{BooleanOp, decode_vector_network};
use figstudio_fig::edit::{
    EditOp, GuidAlloc, History, Txn, describe_edit_ops_markdown, execute_edit_ops,
};
use figstudio_fig::tokens::{Tokens, Value};
use figstudio_fig::{Document, Guid, Obj, Val, intern};

fn shape(kind: &str, parent: Guid, x: f64, y: f64) -> EditOp {
    shape_op(kind, parent, None, [x, y, 40.0, 30.0], None)
}

fn create_box(doc: &mut Document, history: &mut History, parent: Guid, rect: [f64; 4]) -> Guid {
    create_named_shape(doc, history, "RECTANGLE", parent, Some("Box"), rect)
}

fn override_text(doc: &Document, instance: Guid) -> Val {
    doc.node(instance)
        .unwrap()
        .data
        .path(&["symbolData", "symbolOverrides"])
        .unwrap()
        .items()
        .iter()
        .find_map(|e| e.get("textData"))
        .unwrap()
        .clone()
        .into_owned()
}

#[test]
fn t5_vector_net_huge_region_count_in_12_byte_blob_returns_none_without_abort() {
    let mut blob = Vec::new();
    blob.extend_from_slice(&0u32.to_le_bytes());
    blob.extend_from_slice(&0u32.to_le_bytes());
    blob.extend_from_slice(&u32::MAX.to_le_bytes());
    assert!(decode_vector_network(&blob).is_none());
}

#[test]
fn t6_and_t7_multibyte_hex_inputs_return_err_instead_of_char_boundary_panic() {
    assert!(hex_paint("aé123").is_err());
    assert!(hex_paint("#aé12345").is_err());

    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(10);
    let res = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateShape {
            id: None,
            kind: "ROUNDED_RECTANGLE".into(),
            parent: page,
            name: None,
            x: 0.0,
            y: 0.0,
            width: 50.0,
            height: 50.0,
            corner_radius: 0.0,
            fill_hex: Some("aé123".into()),
            count: None,
            star_inner_scale: None,
        }],
        None,
        None,
        false,
    );
    assert!(res.is_err(), "bad fill_hex must return validation error");

    let bad_40_bytes = format!("é{}", "a".repeat(38));
    assert_eq!(bad_40_bytes.len(), 40);
    assert!(image_paint(&bad_40_bytes, "FILL", 1.0).is_err());
}

#[test]
fn t8_non_finite_arc_sweep_and_huge_polygon_count_stay_bounded() {
    // Do NOT pass u32::MAX in RED run if it loops 4B times; pass 2_000_000 which already allocates >2M cmds vs <=1025 cap!
    let cmds2 = ellipse_commands(100.0, 100.0, 0.0, 1.0e5, 0.0);
    assert!(cmds2.len() <= 200, "arc cmds len was {}", cmds2.len());
    // Capped at 512 points: a star has two vertices per point, plus the closing command.
    let star = polygon_or_star_commands(100.0, 100.0, 50_000, Some(0.5));
    assert_eq!(star.len(), 512 * 2 + 1);
    let polygon = polygon_or_star_commands(100.0, 100.0, 50_000, None);
    assert_eq!(polygon.len(), 512 + 1);
}

#[test]
fn t9_range_text_edits_preserve_extra_text_data_fields() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let text_id = doc
        .nodes
        .iter()
        .find(|n| n.kind == "TEXT")
        .expect("TEXT in fixture")
        .id;

    let mut history = History::new(20);
    {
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
    }

    execute_edit_ops(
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
        None,
        None,
        false,
    )
    .unwrap();

    let after_td = doc.node(text_id).unwrap().data.get("textData").unwrap();
    assert_eq!(
        after_td.get("truncationStartIndex").and_then(Val::as_u32),
        Some(3),
        "range style edit dropped extra textData fields"
    );

    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SpliceText {
            target: text_id,
            utf16_start: 0,
            utf16_delete_len: 1,
            insert: "Z".into(),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let after_td2 = doc.node(text_id).unwrap().data.get("textData").unwrap();
    assert_eq!(
        after_td2.get("truncationStartIndex").and_then(Val::as_u32),
        Some(3),
        "splice_text dropped extra textData fields"
    );
}

#[test]
fn duplicate_then_create_in_one_batch_gets_distinct_guids() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(20);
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
    assert!(created.iter().all(|id| doc.node(*id).is_some()));
}

#[test]
fn instance_text_override_keeps_its_other_text_data_fields() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let mut history = History::new(20);
    let (_, text, instance) = component_with_instance(&mut doc, &mut history);
    let path = vec![doc.node(text).unwrap().override_key()];
    let set_chars = |doc: &mut Document, history: &mut History, chars: &str| {
        run_ops(
            doc,
            history,
            &[EditOp::SetInstanceOverride {
                instance,
                override_path: path.clone(),
                characters: Some(chars.into()),
                visible: None,
                fill_hex: None,
                opacity: None,
            }],
        );
    };
    set_chars(&mut doc, &mut history, "First");
    // Seed another textData field on the override entry.
    let mut sym = doc
        .node(instance)
        .unwrap()
        .data
        .get("symbolData")
        .unwrap()
        .clone()
        .into_owned();
    let mut list = sym.get("symbolOverrides").unwrap().items().to_vec();
    let mut td = list[0].get("textData").unwrap().clone().into_owned();
    td.set("truncationStartIndex", Val::Int(3));
    list[0].set("textData", td);
    sym.set("symbolOverrides", Val::Arr(list));
    let mut seed = Txn::new("seed");
    seed.set_field(instance, "symbolData", sym);
    doc.apply_txn(&seed).unwrap();

    set_chars(&mut doc, &mut history, "Second");
    let td = override_text(&doc, instance);
    assert_eq!(td.text("characters"), Some("Second"));
    assert_eq!(
        td.get("truncationStartIndex").and_then(Val::as_u32),
        Some(3),
        "the override's other textData fields were dropped"
    );
}

#[test]
fn undo_restores_a_field_that_one_patch_unset_and_set() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(20);
    let rect = run_ops(
        &mut doc,
        &mut history,
        &[shape("RECTANGLE", page, 0.0, 0.0)],
    )[0];
    assert!(doc.node(rect).unwrap().data.get("locked").is_none());
    let mut txn = Txn::new("unset and set");
    txn.modify(
        rect,
        Obj::from([("locked", Val::Bool(true))]),
        vec!["locked".into()],
    );
    history.execute(&mut doc, txn).unwrap();
    assert_eq!(doc.node(rect).unwrap().data.flag("locked"), Some(true));
    history.undo(&mut doc).unwrap();
    assert!(
        doc.node(rect).unwrap().data.get("locked").is_none(),
        "undo left the field set"
    );
}

#[test]
fn struct_writes_with_unknown_fields_are_refused() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(5);
    let rect = run_ops(
        &mut doc,
        &mut history,
        &[shape("RECTANGLE", page, 0.0, 0.0)],
    )[0];
    let mut txn = Txn::new("bogus");
    txn.set_field(
        rect,
        "size",
        Val::Obj(Obj::from([
            ("x", Val::Float(1.0)),
            ("y", Val::Float(1.0)),
            ("bogus", Val::Float(1.0)),
        ])),
    );
    assert!(doc.apply_txn(&txn).is_err());
}

#[test]
fn a_style_id_at_the_top_of_u32_is_an_error_not_a_wrap() {
    let td = Val::Obj(Obj::from([
        ("characters", Val::Str("ab".into())),
        (
            "characterStyleIDs",
            Val::Arr(vec![Val::Int(i64::from(u32::MAX)), Val::Int(0)]),
        ),
        (
            "styleOverrideTable",
            Val::Arr(vec![Val::Obj(Obj::from([(
                "styleID",
                Val::Int(i64::from(u32::MAX)),
            )]))]),
        ),
    ]));
    let patch = TextStyleRunPatch {
        font_size: Some(20.0),
        ..Default::default()
    };
    assert!(apply_text_range_style(&td, 0, 2, &patch).is_err());
}

#[test]
fn non_finite_f32_edits_fail_atomically_while_preexisting_nan_survives_delete_undo() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(20);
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
            target: rect,
            visible: None,
            locked: None,
            opacity: Some(f64::INFINITY),
            blend_mode: None,
            clip_content: None,
        },
        EditOp::Rotate {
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
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::DeleteNode { target: rect }],
        None,
        None,
        false,
    )
    .unwrap();
    assert!(doc.node(rect).is_none());
    history.undo(&mut doc).unwrap().expect("undo delete");
    assert!(doc.node(rect).is_some());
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
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetCornerRadii {
            target: rect,
            radii: [4.0; 4],
            smoothing: None,
        }],
        None,
        None,
        false,
    )
    .unwrap();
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
fn set_variable_color_preserves_hex_alpha_across_save_and_reopen() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(20);

    let mode_alpha = Guid(42, 1);
    let mode_opaque = Guid(42, 2);
    let var_id = Guid(42, 3);
    let mut seed = Txn::new("seed color variable");
    seed.create_node(
        var_id,
        Val::Obj(Obj::from([
            ("guid", var_id.to_val()),
            ("phase", Val::Enum(intern("CREATED"))),
            ("type", Val::Enum(intern("VARIABLE"))),
            ("name", Val::Str("Accent".into())),
            ("visible", Val::Bool(true)),
            ("variableResolvedType", Val::Enum(intern("COLOR"))),
            (
                "parentIndex",
                Val::Obj(Obj::from([
                    ("guid", page.to_val()),
                    ("position", Val::Str("~z".into())),
                ])),
            ),
        ])),
    );
    doc.apply_txn(&seed).unwrap();

    execute_edit_ops(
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
        None,
        None,
        false,
    )
    .unwrap();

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
fn rotate_preserves_scale_reflection_and_shear_and_rejects_degenerate_x_basis() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(20);
    let rect = create_box(&mut doc, &mut history, page, [10.0, 20.0, 40.0, 20.0]);

    let set_matrix = |doc: &mut Document, id: Guid, m: [f64; 6]| {
        let mut t = Txn::new("set transform");
        t.set_field(
            id,
            "transform",
            Val::Obj(Obj::from([
                ("m00", Val::Float(m[0])),
                ("m01", Val::Float(m[1])),
                ("m02", Val::Float(m[2])),
                ("m10", Val::Float(m[3])),
                ("m11", Val::Float(m[4])),
                ("m12", Val::Float(m[5])),
            ])),
        );
        doc.apply_txn(&t).unwrap();
    };
    let read_matrix = |doc: &Document, id: Guid| -> [f64; 6] {
        let tf = doc.node(id).unwrap().data.get("transform").unwrap();
        [
            f64::from(tf.num("m00").unwrap()),
            f64::from(tf.num("m01").unwrap()),
            f64::from(tf.num("m02").unwrap()),
            f64::from(tf.num("m10").unwrap()),
            f64::from(tf.num("m11").unwrap()),
            f64::from(tf.num("m12").unwrap()),
        ]
    };

    // Case A: scale + Y reflection diag(2, -3) with translation (10, 20).
    for (initial, target_deg) in [
        ([2.0, 0.0, 10.0, 0.0, -3.0, 20.0], 0.0),
        ([2.0, 0.0, 10.0, 0.0, -3.0, 20.0], 90.0),
        ([1.0, 0.5, 10.0, 0.0, 1.5, 20.0], 0.0),
        ([1.0, 0.5, 10.0, 0.0, 1.5, 20.0], 90.0),
    ] {
        set_matrix(&mut doc, rect, initial);
        let det0 = initial[0] * initial[4] - initial[1] * initial[3];
        let col0_len = initial[0].hypot(initial[3]);
        let col1_len = initial[1].hypot(initial[4]);
        let dot0 = initial[0] * initial[1] + initial[3] * initial[4];

        execute_edit_ops(
            &mut doc,
            &mut history,
            &[EditOp::Rotate {
                target: rect,
                degrees: target_deg,
            }],
            None,
            None,
            false,
        )
        .unwrap();

        let got = read_matrix(&doc, rect);
        let det1 = got[0] * got[4] - got[1] * got[3];
        let angle = got[3].atan2(got[0]).to_degrees();
        assert!((got[2] - initial[2]).abs() < 1e-4 && (got[5] - initial[5]).abs() < 1e-4);
        assert!(
            (det1 - det0).abs() < 1e-4,
            "det changed: {det0} -> {det1} for initial={initial:?} deg={target_deg}"
        );
        assert!((got[0].hypot(got[3]) - col0_len).abs() < 1e-4);
        assert!((got[1].hypot(got[4]) - col1_len).abs() < 1e-4);
        assert!(((got[0] * got[1] + got[3] * got[4]) - dot0).abs() < 1e-4);
        assert!(
            (angle - target_deg).abs() < 1e-3,
            "expected angle {target_deg}, got {angle}"
        );
    }

    // Case B: degenerate zero X-basis must fail atomically.
    set_matrix(&mut doc, rect, [0.0, 0.0, 10.0, 0.0, 1.0, 20.0]);
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::Rotate {
            target: rect,
            degrees: 45.0,
        }],
    );
}

#[test]
fn boolean_combine_matches_recompute_on_hidden_operands_and_rejects_nonempty_frame() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(30);

    // 1. Union(visible_a, hidden_b) matches recompute after moving visible_a.
    let vis_a = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [0.0, 0.0, 20.0, 20.0],
    );
    let hid_b = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [100.0, 0.0, 20.0, 20.0],
    );
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetLayerProps {
            target: hid_b,
            visible: Some(false),
            locked: None,
            opacity: None,
            blend_mode: None,
            clip_content: None,
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let bool_u = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::BooleanCombine {
            operation: BooleanOp::Union,
            a: vis_a,
            b: hid_b,
            name: None,
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
    let initial_u = size_of(&doc, bool_u);
    assert!(
        (initial_u.0 - 20.0).abs() < 1e-3,
        "Union with hidden operand included hidden bounds: {initial_u:?}"
    );
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::Move {
            target: vis_a,
            x: 1.0,
            y: 0.0,
            relative: true,
        }],
        None,
        None,
        false,
    )
    .unwrap();
    assert!((size_of(&doc, bool_u).0 - 20.0).abs() < 1e-3);

    // 2. Subtract(hidden_a, visible_b) matches recompute after moving visible_b.
    let hid_a = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [0.0, 50.0, 20.0, 20.0],
    );
    let vis_b = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [50.0, 50.0, 20.0, 20.0],
    );
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetLayerProps {
            target: hid_a,
            visible: Some(false),
            locked: None,
            opacity: None,
            blend_mode: None,
            clip_content: None,
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let bool_s = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::BooleanCombine {
            operation: BooleanOp::Subtract,
            a: hid_a,
            b: vis_b,
            name: None,
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
    let before_s = size_of(&doc, bool_s);
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::Move {
            target: vis_b,
            x: 1.0,
            y: 0.0,
            relative: true,
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let after_s = size_of(&doc, bool_s);
    assert!(
        (before_s.0 - after_s.0).abs() < 1e-3 && (before_s.0 - 20.0).abs() < 1e-3,
        "Subtract(hidden, visible) diverged between creation {before_s:?} and recompute {after_s:?}"
    );

    // 3. Non-empty FRAME is rejected atomically at BooleanCombine without reparenting.
    let frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 100.0, 40.0, 40.0],
    );
    let _child = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        frame,
        [5.0, 5.0, 10.0, 10.0],
    );
    let sibling = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [20.0, 100.0, 40.0, 40.0],
    );
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::BooleanCombine {
            operation: BooleanOp::Union,
            a: frame,
            b: sibling,
            name: None,
        }],
    );
    assert_eq!(doc.node(frame).unwrap().parent, Some(page));
    assert_eq!(doc.node(sibling).unwrap().parent, Some(page));
}

#[test]
fn text_edits_inside_visible_boolean_fail_closed_and_outside_drop_stale_fill_geometry() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(30);

    let seed_text_fill = |doc: &mut Document, id: Guid, w: f32, h: f32| {
        let mut t = Txn::new("seed baked text fillGeometry");
        let blob = doc.blobs.len();
        t.add_blobs
            .push(encode_path_commands(&rounded_rect_commands(
                w, h, [0.0; 4], 0.0,
            )));
        t.set_field(
            id,
            "fillGeometry",
            Val::Arr(vec![make_path_entry(blob, false)]),
        );
        doc.apply_txn(&t).unwrap();
    };

    // Standalone TEXT outside boolean drops stale fillGeometry when text changes.
    let standalone = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateText {
            id: None,
            parent: page,
            x: 0.0,
            y: 0.0,
            characters: "Hi".into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 16.0,
            fill_hex: "#000000".into(),
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
    seed_text_fill(&mut doc, standalone, 20.0, 20.0);
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetText {
            target: standalone,
            characters: "Changed".into(),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    assert!(
        doc.node(standalone)
            .unwrap()
            .data
            .get("fillGeometry")
            .is_none(),
        "stale TEXT fillGeometry survived SetText outside boolean"
    );

    // Visible TEXT inside BOOLEAN_OPERATION (both NONE and WIDTH_AND_HEIGHT): outline edits fail atomically.
    for auto_resize in ["NONE", "WIDTH_AND_HEIGHT"] {
        let txt = execute_edit_ops(
            &mut doc,
            &mut history,
            &[EditOp::CreateText {
                id: None,
                parent: page,
                x: 0.0,
                y: 0.0,
                characters: "I".into(),
                font_family: "Inter".into(),
                font_style: "Regular".into(),
                font_size: 16.0,
                fill_hex: "#000000".into(),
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
            &[EditOp::SetTypography {
                target: txt,
                font_family: None,
                font_style: None,
                font_size: None,
                align_horizontal: None,
                auto_resize: Some(auto_resize.into()),
            }],
            None,
            None,
            false,
        )
        .unwrap();
        seed_text_fill(&mut doc, txt, 10.0, 20.0);
        let rect = create_shape(
            &mut doc,
            &mut history,
            "RECTANGLE",
            page,
            [30.0, 0.0, 20.0, 20.0],
        );
        let _bool_id = execute_edit_ops(
            &mut doc,
            &mut history,
            &[EditOp::BooleanCombine {
                operation: BooleanOp::Union,
                a: txt,
                b: rect,
                name: None,
            }],
            None,
            None,
            false,
        )
        .unwrap()
        .0
        .created_ids[0];

        let raw_text_data: EditOp = serde_json::from_value(serde_json::json!({
            "op": "patch_raw",
            "target": txt.to_string(),
            "set": { "textData": { "characters": "RAW" } }
        }))
        .unwrap();

        for bad in [
            EditOp::SetText {
                target: txt,
                characters: "OOOOOO".into(),
            },
            EditOp::SpliceText {
                target: txt,
                utf16_start: 0,
                utf16_delete_len: 1,
                insert: "WWWW".into(),
            },
            EditOp::StyleTextRange {
                target: txt,
                utf16_start: 0,
                utf16_end: 1,
                style: TextStyleRunPatch {
                    font_size: Some(48.0),
                    ..Default::default()
                },
            },
            EditOp::SetTypography {
                target: txt,
                font_family: None,
                font_style: None,
                font_size: Some(48.0),
                align_horizontal: None,
                auto_resize: Some("WIDTH_AND_HEIGHT".into()),
            },
            raw_text_data,
        ] {
            assert_atomic_err(&mut doc, &mut history, &[bad]);
        }

        // Metadata / fill-paint edits on the visible TEXT operand still succeed.
        execute_edit_ops(
            &mut doc,
            &mut history,
            &[
                EditOp::Rename {
                    target: txt,
                    name: "Label".into(),
                },
                EditOp::SetSolidFill {
                    target: txt,
                    hex: Some("#FF0000".into()),
                },
            ],
            None,
            None,
            false,
        )
        .unwrap();

        // Hiding the TEXT operand allows subsequent text edits.
        execute_edit_ops(
            &mut doc,
            &mut history,
            &[
                EditOp::SetLayerProps {
                    target: txt,
                    visible: Some(false),
                    locked: None,
                    opacity: None,
                    blend_mode: None,
                    clip_content: None,
                },
                EditOp::SetText {
                    target: txt,
                    characters: "HiddenEdit".into(),
                },
            ],
            None,
            None,
            false,
        )
        .unwrap();
    }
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
    let ids: Vec<u32> = ok
        .get("characterStyleIDs")
        .unwrap()
        .items()
        .iter()
        .map(|v| v.as_u32().unwrap())
        .collect();
    assert_eq!(ids, vec![1, 1]);

    // Also verify via public execute_edit_ops boundary.
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(10);
    let txt = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateText {
            id: None,
            parent: page,
            x: 0.0,
            y: 0.0,
            characters: "🦀".into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 16.0,
            fill_hex: "#000000".into(),
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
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
fn guid_allocator_never_collides_at_u32_max_session_boundary() {
    for high_locals in [
        [Guid(u32::MAX, 1), Guid(u32::MAX, u32::MAX - 1)],
        [Guid(u32::MAX, 1), Guid(u32::MAX, u32::MAX)],
    ] {
        let mut doc = Document::open(fixture("structure.fig")).unwrap();
        let page = doc.pages[0];
        let mut history = History::new(10);
        for (i, gid) in high_locals.into_iter().enumerate() {
            let mut t = Txn::new("seed high guid");
            t.create_node(
                gid,
                Val::Obj(Obj::from([
                    ("guid", gid.to_val()),
                    ("phase", Val::Enum(intern("CREATED"))),
                    ("type", Val::Enum(intern("ROUNDED_RECTANGLE"))),
                    ("name", Val::Str(format!("High {i}"))),
                    ("visible", Val::Bool(true)),
                    (
                        "parentIndex",
                        Val::Obj(Obj::from([
                            ("guid", page.to_val()),
                            ("position", Val::Str(format!("~{i}"))),
                        ])),
                    ),
                ])),
            );
            doc.apply_txn(&t).unwrap();
        }
        let next = GuidAlloc::for_document(&doc).next_guid();
        assert!(
            doc.node(next).is_none(),
            "GuidAlloc returned already-occupied guid {next} for seeded {high_locals:?}"
        );
        // Real CreateShape op succeeds without GUID collision.
        let created = create_box(&mut doc, &mut history, page, [0.0, 0.0, 40.0, 20.0]);
        assert!(doc.node(created).is_some());
    }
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
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let size_after_typo = size_of(&doc, text_id);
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
    let size_after_set = size_of(&doc, text_id);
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
    let size_after_splice = size_of(&doc, text_id);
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
    let big_a = create_box(&mut doc, &mut history, page, [0.0, 0.0, 1e20, 10.0]);
    let hidden_b = create_box(&mut doc, &mut history, page, [0.0, 0.0, 20.0, 10.0]);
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
            a: big_a,
            b: hidden_b,
            name: None,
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
            a: big_a,
            b: hidden_b,
            name: None,
        }],
    );

    // 3. Recomputing an existing BOOLEAN_OPERATION when an operand edit overflows f32.
    let norm_a = create_box(&mut doc, &mut history, page, [0.0, 0.0, 40.0, 20.0]);
    let norm_b = create_box(&mut doc, &mut history, page, [10.0, 5.0, 40.0, 20.0]);
    let _bool_id = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::BooleanCombine {
            operation: BooleanOp::Union,
            a: norm_a,
            b: norm_b,
            name: Some("Combined".into()),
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
    let left_far = create_box(&mut doc, &mut history, page, [-2e38, 0.0, 10.0, 10.0]);
    let right_far = create_box(&mut doc, &mut history, page, [2e38, 0.0, 10.0, 10.0]);
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::BooleanCombine {
            operation: BooleanOp::Union,
            a: left_far,
            b: right_far,
            name: None,
        }],
    );
}

#[test]
fn text_edit_ops_and_commit_text_data_reject_non_text_targets_atomically() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let mut history = History::new(20);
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
    let rect = create_box(&mut doc, &mut history, page1, [0.0, 0.0, 40.0, 20.0]);

    let mut expected_both = vec![page1, page2];
    expected_both.sort();

    // 1. Cross-page reparent must mark both source and destination pages dirty in dry_run.
    let move_ops = [EditOp::Reparent {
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
