//! Brush binding edits validate, round-trip, and undo as one atomic operation.

mod common;

use common::{assert_atomic_err, create_shape, open_doc, run_ops};
use figstudio_fig::edit::EditOp;
use figstudio_fig::{Guid, Val};

#[test]
fn brush_binding_roundtrips_and_undoes() {
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let target = create_shape(&mut doc, &mut history, "LINE", page, [0.0, 0.0, 100.0, 0.0]);
    let brush = doc.nodes.iter().find(|n| n.kind == "BRUSH").unwrap().id;

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetStrokeBrush {
            target,
            brush_guid: Some(brush),
        }],
    );
    assert_eq!(
        doc.node(target)
            .unwrap()
            .data
            .get("strokeBrushGuid")
            .and_then(|v| v.as_guid()),
        Some(brush)
    );
    let reopened = figstudio_fig::Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    assert_eq!(
        reopened
            .node(target)
            .unwrap()
            .data
            .get("strokeBrushGuid")
            .and_then(|v| v.as_guid()),
        Some(brush)
    );

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetStrokeBrush {
            target,
            brush_guid: None,
        }],
    );
    assert!(
        doc.node(target)
            .unwrap()
            .data
            .get("strokeBrushGuid")
            .is_none()
    );
    history.undo(&mut doc).unwrap();
    assert_eq!(
        doc.node(target)
            .unwrap()
            .data
            .get("strokeBrushGuid")
            .and_then(|v| v.as_guid()),
        Some(brush)
    );
    history.undo(&mut doc).unwrap();
    assert!(
        doc.node(target)
            .unwrap()
            .data
            .get("strokeBrushGuid")
            .is_none()
    );
}

#[test]
fn brush_binding_rejects_missing_id_atomically() {
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let target = create_shape(&mut doc, &mut history, "LINE", page, [0.0, 0.0, 100.0, 0.0]);
    let before = doc.to_bytes().unwrap();
    let err = assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::SetStrokeBrush {
            target,
            brush_guid: Some(Guid(0xfeed, 0xbeef)),
        }],
    );
    assert!(err.to_string().contains("BRUSH"));
    assert_eq!(doc.to_bytes().unwrap(), before);
}

#[test]
fn brush_type_and_scatter_settings_validate_and_roundtrip() {
    let (mut doc, _page, mut history) = open_doc("shaders.fig");
    let brush = doc.nodes.iter().find(|n| n.kind == "BRUSH").unwrap().id;
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetBrushType {
                target: brush,
                brush_type: "SCATTER".to_string(),
            },
            EditOp::SetScatterStrokeSettings {
                target: brush,
                gap: 0.5,
                wiggle: 0.1,
                angular_jitter: 2.0,
                rotation: 45.0,
                size_jitter: 0.2,
            },
        ],
    );
    assert_eq!(
        doc.node(brush).unwrap().data.text("brushType"),
        Some("SCATTER")
    );
    assert_eq!(
        doc.node(brush)
            .unwrap()
            .data
            .path(&["scatterStrokeSettings", "gap"])
            .and_then(|v| v.as_f32()),
        Some(0.5)
    );
    let before = doc.to_bytes().unwrap();
    let err = assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::SetBrushType {
            target: brush,
            brush_type: "UNKNOWN".to_string(),
        }],
    );
    assert!(err.to_string().contains("STRETCH or SCATTER"));
    assert_eq!(doc.to_bytes().unwrap(), before);
    let err = assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::SetScatterStrokeSettings {
            target: brush,
            gap: f64::NAN,
            wiggle: 0.0,
            angular_jitter: 0.0,
            rotation: 0.0,
            size_jitter: 0.0,
        }],
    );
    assert!(err.to_string().contains("finite"));
    assert_eq!(doc.to_bytes().unwrap(), before);
}

#[test]
fn brush_settings_change_drops_outlines_of_bound_strokes() {
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let bound = create_shape(&mut doc, &mut history, "LINE", page, [0.0, 0.0, 100.0, 0.0]);
    let free = create_shape(
        &mut doc,
        &mut history,
        "LINE",
        page,
        [0.0, 50.0, 100.0, 50.0],
    );
    let brush = doc.nodes.iter().find(|n| n.kind == "BRUSH").unwrap().id;
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetStrokeBrush {
            target: bound,
            brush_guid: Some(brush),
        }],
    );
    let mut nodes = doc.nodes.clone();
    for node in nodes.iter_mut().filter(|n| n.id == bound || n.id == free) {
        node.data.set("strokeGeometry", Val::Arr(Vec::new()));
    }
    doc.set_nodes(nodes).unwrap();

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetBrushType {
            target: brush,
            brush_type: "SCATTER".to_string(),
        }],
    );

    assert!(
        doc.node(bound)
            .unwrap()
            .data
            .get("strokeGeometry")
            .is_none()
    );
    assert!(doc.node(free).unwrap().data.get("strokeGeometry").is_some());
}
