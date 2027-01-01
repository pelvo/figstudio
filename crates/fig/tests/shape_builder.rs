use figstudio_fig::Document;
use figstudio_fig::edit::shape_builder::induced_regions;
use figstudio_fig::edit::{EditOp, History, Pivot, execute_edit_ops};
use kurbo::{BezPath, Point, Shape};

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> BezPath {
    let mut path = BezPath::new();
    path.move_to((x0, y0));
    path.line_to((x1, y0));
    path.line_to((x1, y1));
    path.line_to((x0, y1));
    path.close_path();
    path
}

#[test]
fn shape_builder_keeps_a_single_curved_outline() {
    let circle = kurbo::Circle::new(Point::new(10.0, 10.0), 6.0).to_path(0.1);
    let regions = induced_regions(&[circle]).unwrap();
    assert_eq!(regions.len(), 1);
    assert!(regions[0].outline.contains(Point::new(10.0, 10.0)));
    assert!(!regions[0].outline.contains(Point::new(14.0, 15.0)));
}

#[test]
fn shape_builder_splits_disconnected_regions_with_the_same_membership() {
    let islands = {
        let mut path = rect(0.0, 0.0, 10.0, 10.0);
        path.extend(rect(20.0, 0.0, 30.0, 10.0).elements().iter().copied());
        path
    };
    let regions = induced_regions(&[islands, rect(-5.0, -5.0, 35.0, 15.0)]).unwrap();
    let same_membership: Vec<_> = regions.iter().filter(|region| region.mask == 3).collect();
    assert_eq!(same_membership.len(), 2);
    assert!(
        same_membership
            .iter()
            .any(|region| region.outline.contains(Point::new(5.0, 5.0)))
    );
    assert!(
        same_membership
            .iter()
            .any(|region| region.outline.contains(Point::new(25.0, 5.0)))
    );
}

#[test]
fn shape_builder_splits_disconnected_regions_with_the_same_membership_and_keeps_holes() {
    let mut ring_and_island = rect(0.0, 0.0, 20.0, 20.0);
    let mut hole = BezPath::new();
    hole.move_to((5.0, 5.0));
    hole.line_to((5.0, 15.0));
    hole.line_to((15.0, 15.0));
    hole.line_to((15.0, 5.0));
    hole.close_path();
    ring_and_island.extend(hole.elements().iter().copied());
    ring_and_island.extend(rect(30.0, 0.0, 40.0, 10.0).elements().iter().copied());

    let regions = induced_regions(&[ring_and_island, rect(-5.0, -5.0, 45.0, 25.0)]).unwrap();
    let same_membership: Vec<_> = regions
        .iter()
        .enumerate()
        .filter(|(_, region)| region.mask == 3)
        .collect();
    assert_eq!(same_membership.len(), 2);
    let (ring_index, ring) = same_membership
        .into_iter()
        .find(|(_, region)| region.outline.contains(Point::new(2.0, 2.0)))
        .unwrap();
    assert!(ring.outline.contains(Point::new(2.0, 2.0)));
    assert!(!ring.outline.contains(Point::new(10.0, 10.0)));
    let merged =
        figstudio_fig::edit::shape_builder::merge_regions(&regions, &[ring_index]).unwrap();
    assert!(merged.contains(Point::new(2.0, 2.0)));
    assert!(!merged.contains(Point::new(10.0, 10.0)));
    assert!(!merged.contains(Point::new(35.0, 5.0)));
}

#[test]
fn shape_builder_splits_intersecting_rectangles() {
    let regions =
        induced_regions(&[rect(0.0, 0.0, 20.0, 20.0), rect(10.0, 0.0, 30.0, 20.0)]).unwrap();
    assert_eq!(regions.len(), 3);
}

#[test]
fn shape_builder_hit_selects_the_actual_region_and_merges_it() {
    let regions =
        induced_regions(&[rect(0.0, 0.0, 20.0, 20.0), rect(10.0, 0.0, 30.0, 20.0)]).unwrap();
    let selected =
        figstudio_fig::edit::shape_builder::region_at(&regions, Point::new(15.0, 10.0)).unwrap();
    assert!(regions[selected].outline.contains(Point::new(15.0, 10.0)));
    let merged = figstudio_fig::edit::shape_builder::merge_regions(&regions, &[selected]).unwrap();
    assert!(merged.contains(Point::new(15.0, 10.0)));
    assert!(!merged.contains(Point::new(5.0, 10.0)));
}

#[test]
fn shape_builder_rejects_no_selection_and_too_many_outlines() {
    assert!(figstudio_fig::edit::shape_builder::merge_regions(&[], &[]).is_err());
    assert!(induced_regions(&vec![rect(0.0, 0.0, 1.0, 1.0); 9]).is_err());
}

fn fixture() -> Document {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig");
    Document::open(path).unwrap()
}

fn rectangles(doc: &mut Document, history: &mut History) -> Vec<figstudio_fig::Guid> {
    let page = doc.pages[0];
    execute_edit_ops(
        doc,
        history,
        &[
            EditOp::CreateShape {
                id: None,
                kind: "RECTANGLE".into(),
                parent: page,
                name: None,
                x: 20.0,
                y: 20.0,
                width: 30.0,
                height: 30.0,
                corner_radius: 0.0,
                fill_hex: None,
                count: None,
                star_inner_scale: None,
            },
            EditOp::CreateShape {
                id: None,
                kind: "RECTANGLE".into(),
                parent: page,
                name: None,
                x: 40.0,
                y: 20.0,
                width: 30.0,
                height: 30.0,
                corner_radius: 0.0,
                fill_hex: None,
                count: None,
                star_inner_scale: None,
            },
        ],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids
}

#[test]
fn shape_builder_edit_ops_validation_preserves_transforms_and_reopens() {
    let mut doc = fixture();
    let mut history = History::new(10);
    let created = rectangles(&mut doc, &mut history);
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::Rotate {
            target: created[0],
            degrees: 30.0,
            pivot: Pivot::default(),
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let transformed_bounds = figstudio_fig::edit::vector_ops::shape_builder_regions(&doc, &created)
        .unwrap()[0]
        .outline
        .control_box();
    let result = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::ShapeBuilder {
            targets: created.clone(),
            regions: vec![0],
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0;
    assert_eq!(result.created_ids.len(), 1);
    assert!(created.iter().all(|id| doc.node(*id).is_none()));
    let vector = result.created_ids[0];
    assert_eq!(doc.node(vector).unwrap().kind, "VECTOR");
    let actual_bounds = figstudio_fig::edit::vector_ops::shape_builder_regions(&doc, &[vector])
        .unwrap()[0]
        .outline
        .control_box();
    assert!((actual_bounds.x0 - transformed_bounds.x0).abs() < 1e-4);
    assert!((actual_bounds.y0 - transformed_bounds.y0).abs() < 1e-4);
    assert!((actual_bounds.x1 - transformed_bounds.x1).abs() < 1e-4);
    assert!((actual_bounds.y1 - transformed_bounds.y1).abs() < 1e-4);
    let reopened = Document::from_bytes(&doc.encode_canvas().unwrap()).unwrap();
    assert_eq!(reopened.node(vector).unwrap().kind, "VECTOR");
    assert_eq!(
        reopened
            .children(doc.pages[0])
            .iter()
            .filter(|id| **id == vector)
            .count(),
        1
    );
}

#[test]
fn shape_builder_edit_ops_validation_rejects_invalid_region_indices_without_applying() {
    let mut doc = fixture();
    let mut history = History::new(10);
    let created = rectangles(&mut doc, &mut history);
    let before = doc.encode_message().unwrap();
    assert!(
        execute_edit_ops(
            &mut doc,
            &mut history,
            &[EditOp::ShapeBuilder {
                targets: created,
                regions: vec![usize::MAX]
            }],
            None,
            None,
            false
        )
        .is_err()
    );
    assert_eq!(doc.encode_message().unwrap(), before);
}
