//! Annotations, annotation categories and measurements: the engine ops, undo, save and reopen.

mod common;

use common::{assert_atomic_err_contains, create_shape, open_doc, run_ops};
use figstudio_fig::edit::{AnnotationColor, AnnotationSide, EditOp};
use figstudio_fig::{Document, Guid, Val};

const CATEGORY: Guid = Guid(7, 1);

/// A file whose schema defines `AnnotationMeasurement` and `annotationCategories`. `structure.fig`
/// has no such schema, so its patches are refused by the schema check.
const FILE: &str = "shaders.fig";

fn annotations_of(doc: &Document, id: Guid) -> Vec<Val> {
    doc.node(id)
        .and_then(|n| n.data.get("annotations"))
        .map(|v| v.items().to_vec())
        .unwrap_or_default()
}

fn measurements_of(doc: &Document, id: Guid) -> Vec<Val> {
    doc.node(id)
        .and_then(|n| n.data.get("measurements"))
        .map(|v| v.items().to_vec())
        .unwrap_or_default()
}

#[test]
fn annotations_categories_and_measurements_survive_save_and_reopen() {
    let (mut doc, page, mut h) = open_doc(FILE);
    let frame = create_shape(&mut doc, &mut h, "FRAME", page, [0.0, 0.0, 200.0, 100.0]);
    let rect = create_shape(
        &mut doc,
        &mut h,
        "RECTANGLE",
        page,
        [300.0, 0.0, 50.0, 50.0],
    );

    run_ops(
        &mut doc,
        &mut h,
        &[EditOp::AddAnnotationCategory {
            id: Some(CATEGORY),
            label: "QA".into(),
            color: AnnotationColor::Red,
        }],
    );
    run_ops(
        &mut doc,
        &mut h,
        &[
            EditOp::AddAnnotation {
                target: frame,
                label: "Check padding".into(),
                category: Some(CATEGORY),
            },
            EditOp::AddMeasurement {
                from: frame,
                to: rect,
                side: AnnotationSide::Right,
                same_side: false,
                free_text: Some("gap".into()),
            },
        ],
    );

    let ann = annotations_of(&doc, frame);
    assert_eq!(ann.len(), 1);
    assert_eq!(ann[0].text("label"), Some("Check padding"));
    assert_eq!(
        ann[0].get("categoryId").and_then(Val::as_guid),
        Some(CATEGORY)
    );
    let meas = measurements_of(&doc, frame);
    assert_eq!(meas.len(), 1);
    assert_eq!(meas[0].get("toNode").and_then(Val::as_guid), Some(rect));
    assert_eq!(meas[0].text("freeText"), Some("gap"));

    let bytes = doc.to_bytes().unwrap();
    let back = Document::from_bytes(&bytes).unwrap();
    let ann = annotations_of(&back, frame);
    assert_eq!(ann.len(), 1);
    assert_eq!(ann[0].text("label"), Some("Check padding"));
    assert_eq!(
        ann[0].get("categoryId").and_then(Val::as_guid),
        Some(CATEGORY)
    );
    let meas = measurements_of(&back, frame);
    assert_eq!(meas.len(), 1);
    assert_eq!(meas[0].get("toNode").and_then(Val::as_guid), Some(rect));
    let root = back.root.unwrap();
    let items = back
        .node(root)
        .and_then(|n| n.data.get("annotationCategories"))
        .and_then(|c| c.get("items"))
        .map(|v| v.items().len());
    // shaders.fig's four presets plus the custom category.
    assert_eq!(items, Some(5));

    // Undo takes the whole batch back.
    h.undo(&mut doc).unwrap();
    assert!(annotations_of(&doc, frame).is_empty());
    assert!(measurements_of(&doc, frame).is_empty());
}

#[test]
fn editing_an_annotation_keeps_its_pinned_properties_and_category() {
    // shaders.fig: the first annotation on node 1:1214 has pinned properties and a category.
    let (mut doc, _page, mut h) = open_doc("shaders.fig");
    let holder = Guid(1, 1214);
    let before = annotations_of(&doc, holder);
    let pinned = before[0].get("properties").map(|v| v.items().len());
    assert_eq!(pinned, Some(5));

    run_ops(
        &mut doc,
        &mut h,
        &[EditOp::EditAnnotation {
            target: holder,
            index: 0,
            label: Some("Changed label".into()),
            category: None,
        }],
    );

    let after = annotations_of(&doc, holder);
    assert_eq!(after[0].text("label"), Some("Changed label"));
    assert_eq!(after[0].get("properties").map(|v| v.items().len()), Some(5));
    assert_eq!(
        after[0].get("categoryId").and_then(Val::as_guid),
        before[0].get("categoryId").and_then(Val::as_guid)
    );
}

#[test]
fn invalid_annotation_references_leave_the_document_unchanged() {
    let (mut doc, page, mut h) = open_doc(FILE);
    let frame = create_shape(&mut doc, &mut h, "FRAME", page, [0.0, 0.0, 200.0, 100.0]);
    let rect = create_shape(
        &mut doc,
        &mut h,
        "RECTANGLE",
        page,
        [300.0, 0.0, 50.0, 50.0],
    );
    let other_page = run_ops(
        &mut doc,
        &mut h,
        &[EditOp::CreatePage {
            id: None,
            name: "Other".into(),
        }],
    )[0];
    let far = create_shape(
        &mut doc,
        &mut h,
        "RECTANGLE",
        other_page,
        [0.0, 0.0, 10.0, 10.0],
    );
    let missing = Guid(1, 999_999);

    assert_atomic_err_contains(
        &mut doc,
        &mut h,
        &[EditOp::AddAnnotation {
            target: missing,
            label: "x".into(),
            category: None,
        }],
        "does not exist",
    );
    assert_atomic_err_contains(
        &mut doc,
        &mut h,
        &[EditOp::AddAnnotation {
            target: frame,
            label: "x".into(),
            category: Some(CATEGORY),
        }],
        "annotation category",
    );
    assert_atomic_err_contains(
        &mut doc,
        &mut h,
        &[EditOp::RemoveAnnotation {
            target: frame,
            index: 0,
        }],
        "no annotation",
    );
    assert_atomic_err_contains(
        &mut doc,
        &mut h,
        &[EditOp::AddMeasurement {
            from: frame,
            to: missing,
            side: AnnotationSide::Left,
            same_side: false,
            free_text: None,
        }],
        "does not exist",
    );
    assert_atomic_err_contains(
        &mut doc,
        &mut h,
        &[EditOp::AddMeasurement {
            from: frame,
            to: far,
            side: AnnotationSide::Left,
            same_side: false,
            free_text: None,
        }],
        "different pages",
    );
    assert_atomic_err_contains(
        &mut doc,
        &mut h,
        &[EditOp::AddMeasurement {
            from: rect,
            to: rect,
            side: AnnotationSide::Left,
            same_side: false,
            free_text: None,
        }],
        "two different layers",
    );
    assert_atomic_err_contains(
        &mut doc,
        &mut h,
        &[EditOp::AddAnnotation {
            target: frame,
            label: "  ".into(),
            category: None,
        }],
        "must not be empty",
    );
}

#[test]
fn categories_in_use_or_preset_cannot_be_removed_or_renamed() {
    let (mut doc, page, mut h) = open_doc(FILE);
    let frame = create_shape(&mut doc, &mut h, "FRAME", page, [0.0, 0.0, 200.0, 100.0]);
    run_ops(
        &mut doc,
        &mut h,
        &[
            EditOp::AddAnnotationCategory {
                id: Some(CATEGORY),
                label: "QA".into(),
                color: AnnotationColor::Blue,
            },
            EditOp::AddAnnotation {
                target: frame,
                label: "Uses QA".into(),
                category: Some(CATEGORY),
            },
        ],
    );

    assert_atomic_err_contains(
        &mut doc,
        &mut h,
        &[EditOp::RemoveAnnotationCategory { id: CATEGORY }],
        "in use",
    );
    assert_atomic_err_contains(
        &mut doc,
        &mut h,
        &[EditOp::EditAnnotationCategory {
            id: Guid(0, 0),
            label: Some("Renamed".into()),
            color: None,
        }],
        "does not exist",
    );
    run_ops(
        &mut doc,
        &mut h,
        &[EditOp::EditAnnotationCategory {
            id: CATEGORY,
            label: Some("Renamed".into()),
            color: Some(AnnotationColor::Green),
        }],
    );
    let back = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let root = back.root.unwrap();
    let item = back
        .node(root)
        .and_then(|n| n.data.get("annotationCategories"))
        .and_then(|c| c.get("items"))
        .and_then(|i| {
            i.items()
                .iter()
                .find(|c| c.get("id").and_then(Val::as_guid) == Some(CATEGORY))
        })
        .and_then(|c| c.get("custom"))
        .and_then(|c| c.text("label"));
    assert_eq!(item, Some("Renamed"));
}

#[test]
fn deleting_a_measured_layer_removes_the_measurements_that_point_at_it() {
    let (mut doc, page, mut h) = open_doc(FILE);
    let frame = create_shape(&mut doc, &mut h, "FRAME", page, [0.0, 0.0, 200.0, 100.0]);
    let rect = create_shape(
        &mut doc,
        &mut h,
        "RECTANGLE",
        page,
        [300.0, 0.0, 50.0, 50.0],
    );
    let inner = create_shape(
        &mut doc,
        &mut h,
        "RECTANGLE",
        frame,
        [10.0, 10.0, 20.0, 20.0],
    );
    run_ops(
        &mut doc,
        &mut h,
        &[
            EditOp::AddMeasurement {
                from: frame,
                to: rect,
                side: AnnotationSide::Right,
                same_side: false,
                free_text: None,
            },
            EditOp::AddMeasurement {
                from: frame,
                to: inner,
                side: AnnotationSide::Top,
                same_side: true,
                free_text: None,
            },
        ],
    );
    assert_eq!(measurements_of(&doc, frame).len(), 2);

    run_ops(&mut doc, &mut h, &[EditOp::DeleteNode { target: rect }]);
    // The measurement to `rect` goes; the one to `inner` stays.
    let left = measurements_of(&doc, frame);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].get("toNode").and_then(Val::as_guid), Some(inner));
    let back = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    assert_eq!(measurements_of(&back, frame).len(), 1);
    assert!(back.node(rect).is_none());

    // Deleting the measured layer's whole subtree (frame holds `inner`) leaves nothing behind.
    run_ops(&mut doc, &mut h, &[EditOp::DeleteNode { target: frame }]);
    assert!(doc.node(frame).is_none());
    assert!(Document::from_bytes(&doc.to_bytes().unwrap()).is_ok());
}

#[test]
fn removing_a_measurement_keeps_the_other_one() {
    let (mut doc, page, mut h) = open_doc(FILE);
    let frame = create_shape(&mut doc, &mut h, "FRAME", page, [0.0, 0.0, 200.0, 100.0]);
    let a = create_shape(
        &mut doc,
        &mut h,
        "RECTANGLE",
        page,
        [300.0, 0.0, 50.0, 50.0],
    );
    let b = create_shape(
        &mut doc,
        &mut h,
        "RECTANGLE",
        page,
        [0.0, 300.0, 50.0, 50.0],
    );
    run_ops(
        &mut doc,
        &mut h,
        &[
            EditOp::AddMeasurement {
                from: frame,
                to: a,
                side: AnnotationSide::Right,
                same_side: false,
                free_text: None,
            },
            EditOp::AddMeasurement {
                from: frame,
                to: b,
                side: AnnotationSide::Bottom,
                same_side: false,
                free_text: None,
            },
        ],
    );
    run_ops(
        &mut doc,
        &mut h,
        &[EditOp::RemoveMeasurement {
            target: frame,
            index: 0,
        }],
    );
    let left = measurements_of(&doc, frame);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].get("toNode").and_then(Val::as_guid), Some(b));
}
