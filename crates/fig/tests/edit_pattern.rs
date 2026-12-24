//! Authoring pattern paints in the stored form the public fixture uses.
mod common;

use common::{assert_atomic_err, open_doc, run_ops, shape_op};
use figstudio_fig::edit::{EditOp, History, PaintPatch, PaintSlot, PaintSpec};
use figstudio_fig::{Document, Guid, Val};

#[test]
fn pattern_fill_and_stroke_survive_save_and_reopen() {
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let source = run_ops(
        &mut doc,
        &mut history,
        &[shape_op(
            "RECTANGLE",
            page,
            None,
            [0., 0., 10., 10.],
            Some("#FF0000"),
        )],
    )[0];
    let target = run_ops(
        &mut doc,
        &mut history,
        &[shape_op("RECTANGLE", page, None, [20., 0., 30., 30.], None)],
    )[0];
    let spec: PaintSpec = serde_json::from_value(
        serde_json::json!({"type":"pattern", "source": source.to_string(), "scale": 0.5}),
    )
    .unwrap();
    for slot in [PaintSlot::Fill, PaintSlot::Stroke] {
        run_ops(
            &mut doc,
            &mut history,
            &[EditOp::SetPaints {
                target,
                slot,
                paints: vec![spec.clone()],
            }],
        );
    }
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    for field in ["fillPaints", "strokePaints"] {
        let p = &reopened
            .node(target)
            .unwrap()
            .data
            .get(field)
            .unwrap()
            .items()[0];
        assert_eq!(p.text("type"), Some("PATTERN"));
        assert_eq!(
            p.get("sourceNodeId").and_then(|v| v.as_guid()),
            Some(source)
        );
        assert_eq!(p.num("scale"), Some(0.5));
        assert_eq!(p.text("patternTileType"), Some("RECTANGULAR"));
        assert_eq!(p.text("horizontalAlignment"), Some("START"));
        assert_eq!(p.text("verticalAlignment"), Some("START"));
        assert_eq!(p.get("patternSpacing").unwrap().num("x"), Some(0.));
        assert_eq!(p.get("patternSpacing").unwrap().num("y"), Some(0.));
    }
}

fn rect(doc: &mut Document, history: &mut History, parent: Guid, x: f64) -> Guid {
    run_ops(
        doc,
        history,
        &[shape_op("RECTANGLE", parent, None, [x, 0., 10., 10.], None)],
    )[0]
}

fn pattern(source: Guid) -> PaintSpec {
    serde_json::from_value(serde_json::json!({
        "type": "pattern", "source": source.to_string(), "scale": 0.5,
    }))
    .unwrap()
}

fn patch(json: serde_json::Value) -> PaintPatch {
    serde_json::from_value(json).unwrap()
}

fn fill(doc: &Document, id: Guid) -> Val {
    doc.node(id)
        .unwrap()
        .data
        .get("fillPaints")
        .unwrap()
        .items()[0]
        .clone()
}

fn set(target: Guid, paint: PaintSpec) -> EditOp {
    EditOp::SetPaints {
        target,
        slot: PaintSlot::Fill,
        paints: vec![paint],
    }
}

fn update(target: Guid, patch: PaintPatch) -> EditOp {
    EditOp::UpdatePaint {
        target,
        slot: PaintSlot::Fill,
        index: 0,
        patch,
    }
}

fn placement(paint: &Val) -> (f32, f32, String, String, String) {
    let spacing = paint.get("patternSpacing").unwrap();
    let text = |key| paint.text(key).unwrap().to_owned();
    (
        spacing.num("x").unwrap(),
        spacing.num("y").unwrap(),
        text("patternTileType"),
        text("horizontalAlignment"),
        text("verticalAlignment"),
    )
}

#[test]
fn placement_settings_are_stored_and_survive_reopen_undo_and_redo() {
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let source = rect(&mut doc, &mut history, page, 0.);
    let target = rect(&mut doc, &mut history, page, 20.);
    let before = doc.node(target).unwrap().data.get("fillPaints").cloned();
    let paint = serde_json::from_value(serde_json::json!({
        "type": "pattern", "source": source.to_string(), "scale": 0.5,
        "spacing": [0.25, 0.5], "tile_type": "horizontal_hexagonal",
        "alignment": ["center", "end"],
    }))
    .unwrap();
    run_ops(&mut doc, &mut history, &[set(target, paint)]);
    let want = (
        0.25,
        0.5,
        "HORIZONTAL_HEXAGONAL".to_owned(),
        "CENTER".to_owned(),
        "END".to_owned(),
    );
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    assert_eq!(placement(&fill(&reopened, target)), want);
    history.undo(&mut doc).unwrap();
    assert_eq!(
        doc.node(target).unwrap().data.get("fillPaints"),
        before.as_ref()
    );
    history.redo(&mut doc).unwrap();
    assert_eq!(placement(&fill(&doc, target)), want);
}

#[test]
fn updating_a_pattern_changes_only_the_named_fields() {
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let source = rect(&mut doc, &mut history, page, 0.);
    let other = rect(&mut doc, &mut history, page, 20.);
    let target = rect(&mut doc, &mut history, page, 40.);
    let paint = serde_json::from_value(serde_json::json!({
        "type": "pattern", "source": source.to_string(), "scale": 0.5,
        "spacing": [0.25, 0.5], "opacity": 0.5, "visible": false, "blend_mode": "MULTIPLY",
    }))
    .unwrap();
    run_ops(&mut doc, &mut history, &[set(target, paint)]);
    let original = fill(&doc, target);
    let change = patch(serde_json::json!({
        "source": other.to_string(), "tile_scale": 2.0, "spacing_y": 1.0,
        "tile_type": "vertical_hexagonal", "horizontal_alignment": "end",
    }));
    run_ops(&mut doc, &mut history, &[update(target, change)]);
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let p = fill(&reopened, target);
    assert_eq!(p.text("type"), Some("PATTERN"));
    assert_eq!(p.get("sourceNodeId").and_then(Val::as_guid), Some(other));
    assert_eq!(p.num("scale"), Some(2.));
    assert_eq!(
        placement(&p),
        (
            0.25,
            1.,
            "VERTICAL_HEXAGONAL".to_owned(),
            "END".to_owned(),
            "START".to_owned()
        )
    );
    assert_eq!(p.num("opacity"), Some(0.5));
    assert_eq!(p.flag("visible"), Some(false));
    assert_eq!(p.text("blendMode"), Some("MULTIPLY"));
    history.undo(&mut doc).unwrap();
    assert_eq!(fill(&doc, target), original);
}

#[test]
fn a_layer_cannot_be_its_own_pattern_source() {
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let source = rect(&mut doc, &mut history, page, 0.);
    let target = rect(&mut doc, &mut history, page, 20.);
    run_ops(&mut doc, &mut history, &[set(target, pattern(source))]);
    let add = EditOp::AddPaint {
        target,
        slot: PaintSlot::Stroke,
        paint: pattern(target),
        index: None,
    };
    let own = patch(serde_json::json!({ "source": target.to_string() }));
    let missing = patch(serde_json::json!({ "source": Guid(u32::MAX, u32::MAX).to_string() }));
    let a_page = patch(serde_json::json!({ "source": page.to_string() }));
    for op in [
        set(target, pattern(target)),
        add,
        update(target, own),
        update(target, missing),
        update(target, a_page),
    ] {
        assert_atomic_err(&mut doc, &mut history, &[op]);
    }
}

#[test]
fn an_ancestor_can_be_a_pattern_source() {
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let frame = run_ops(
        &mut doc,
        &mut history,
        &[shape_op("FRAME", page, None, [0., 0., 40., 40.], None)],
    )[0];
    let target = rect(&mut doc, &mut history, frame, 0.);
    run_ops(&mut doc, &mut history, &[set(target, pattern(frame))]);
    assert_eq!(
        fill(&doc, target)
            .get("sourceNodeId")
            .and_then(Val::as_guid),
        Some(frame)
    );
}

#[test]
fn negative_or_unrepresentable_spacing_is_rejected_atomically() {
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let source = rect(&mut doc, &mut history, page, 0.);
    let target = rect(&mut doc, &mut history, page, 20.);
    run_ops(&mut doc, &mut history, &[set(target, pattern(source))]);
    for bad in [-0.25, 1e100, f64::NAN] {
        for spacing in [[bad, 0.], [0., bad]] {
            let paint = PaintSpec::Pattern {
                source,
                scale: 1.,
                spacing: Some(spacing),
                tile_type: None,
                alignment: None,
                opacity: None,
                visible: None,
                blend_mode: None,
            };
            assert_atomic_err(&mut doc, &mut history, &[set(target, paint)]);
        }
        for change in [
            PaintPatch {
                spacing_x: Some(bad),
                ..Default::default()
            },
            PaintPatch {
                spacing_y: Some(bad),
                ..Default::default()
            },
        ] {
            assert_atomic_err(&mut doc, &mut history, &[update(target, change)]);
        }
    }
}

#[test]
fn pattern_settings_do_not_apply_to_other_paints() {
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let source = rect(&mut doc, &mut history, page, 0.);
    let target = rect(&mut doc, &mut history, page, 20.);
    for json in [
        serde_json::json!({ "source": source.to_string() }),
        serde_json::json!({ "spacing_x": 0.5 }),
        serde_json::json!({ "tile_type": "rectangular" }),
        serde_json::json!({ "vertical_alignment": "start" }),
    ] {
        assert_atomic_err(&mut doc, &mut history, &[update(target, patch(json))]);
    }
}

#[test]
fn older_schema_rejects_pattern_atomically() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let source = rect(&mut doc, &mut history, page, 0.);
    let target = rect(&mut doc, &mut history, page, 20.);
    assert_atomic_err(&mut doc, &mut history, &[set(target, pattern(source))]);
}

#[test]
fn pattern_rejects_missing_sources_and_invalid_scales_atomically() {
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let good = rect(&mut doc, &mut history, page, 0.);
    let target = rect(&mut doc, &mut history, page, 20.);
    for (source, scale) in [
        (Guid(u32::MAX, u32::MAX), 1.),
        (page, 1.),
        (good, 0.),
        (good, f64::NAN),
        (good, 1e-100),
        (good, 1e100),
    ] {
        let paint = PaintSpec::Pattern {
            source,
            scale,
            spacing: None,
            tile_type: None,
            alignment: None,
            opacity: None,
            visible: None,
            blend_mode: None,
        };
        assert_atomic_err(
            &mut doc,
            &mut history,
            &[EditOp::AddPaint {
                target,
                slot: PaintSlot::Stroke,
                paint,
                index: None,
            }],
        );
    }
}

#[test]
fn pattern_styles_cannot_apply_a_layer_to_itself() {
    use figstudio_fig::edit::StyleKind;
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let source = rect(&mut doc, &mut history, page, 0.);
    let target = rect(&mut doc, &mut history, page, 20.);
    let create = |paint| EditOp::CreateStyle {
        kind: StyleKind::Paint,
        name: "Pattern".into(),
        from_node: None,
        paints: Some(vec![paint]),
        effects: None,
    };
    let style = run_ops(&mut doc, &mut history, &[create(pattern(target))])[0];
    let bind = |target| EditOp::BindStyle {
        target,
        slot: "fill".into(),
        style: Some(style),
    };
    assert_atomic_err(&mut doc, &mut history, &[bind(target)]);
    run_ops(&mut doc, &mut history, &[bind(source)]);
    let update = EditOp::UpdateStyle {
        style,
        name: None,
        from_node: None,
        paints: Some(vec![pattern(source)]),
        effects: None,
    };
    assert_atomic_err(&mut doc, &mut history, &[update]);
}
