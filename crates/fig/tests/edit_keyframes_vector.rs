//! `SetKeyframeVector` on an existing `VECTOR` track of `motion.fig` (a point such as
//! `MOTION_TRANSLATION_XY`): value update, kept fields, validation, save and undo.

use std::path::PathBuf;

use figstudio_fig::edit::{EditOp, History, execute_edit_ops, keyframes};
use figstudio_fig::{Document, Guid, Node, Val};

fn open() -> (Document, History) {
    let doc = Document::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/motion.fig"),
    )
    .unwrap();
    (doc, History::new(16))
}

fn track_of(doc: &Document, value_type: &str) -> Guid {
    doc.nodes
        .iter()
        .find_map(|n| {
            keyframes::tracks_of_type(&n.data, value_type)
                .first()
                .map(|t| t.1)
        })
        .unwrap()
}

fn set_vector(track: Guid, time_us: i64, x: f64, y: f64) -> EditOp {
    EditOp::SetKeyframeVector {
        track,
        time_us,
        x,
        y,
    }
}

fn run(doc: &mut Document, h: &mut History, op: EditOp) -> Result<(), String> {
    execute_edit_ops(doc, h, &[op], None, None, false)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn point(key: &Node) -> (f32, f32) {
    let v = key
        .data
        .path(&["keyframeValue", "value", "vectorValue"])
        .unwrap();
    (v.num("x").unwrap(), v.num("y").unwrap())
}

#[test]
fn set_vector_updates_only_the_point_of_an_existing_key() {
    let (mut doc, mut h) = open();
    let track = track_of(&doc, "VECTOR");
    let (time, before) = keyframes::keyframes_by_time(&doc, track).unwrap()[0];
    let before = before.clone();
    let original = doc.to_bytes().unwrap();

    run(&mut doc, &mut h, set_vector(track, time, 12.5, -7.0)).unwrap();

    for d in [
        doc.clone(),
        Document::from_bytes(&doc.to_bytes().unwrap()).unwrap(),
    ] {
        let (_, after) = keyframes::keyframes_by_time(&d, track).unwrap()[0];
        assert_eq!(after.id, before.id);
        assert_eq!(point(after), (12.5, -7.0));
        assert_eq!(after.data.get("easingData"), before.data.get("easingData"));
        assert_eq!(
            after
                .data
                .path(&["keyframeValue", "valueType"])
                .and_then(Val::as_str),
            Some("VECTOR")
        );
    }
    h.undo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), original);
}

#[test]
fn set_vector_refuses_what_it_cannot_edit_and_leaves_the_document_alone() {
    let (doc, _) = open();
    let vector = track_of(&doc, "VECTOR");
    let float = track_of(&doc, "FLOAT");
    let time = keyframes::keyframes_by_time(&doc, vector).unwrap()[0].0;
    let float_time = keyframes::keyframes_by_time(&doc, float).unwrap()[0].0;
    let cases = [
        (
            "a time with no keyframe",
            set_vector(vector, time + 1, 1.0, 1.0),
        ),
        ("a FLOAT track", set_vector(float, float_time, 1.0, 1.0)),
        ("a non-finite x", set_vector(vector, time, f64::NAN, 1.0)),
        ("an out-of-range y", set_vector(vector, time, 1.0, f64::MAX)),
    ];
    for (name, op) in cases {
        let (mut doc, mut h) = open();
        let before = doc.to_bytes().unwrap();
        assert!(run(&mut doc, &mut h, op).is_err(), "{name} was accepted");
        assert_eq!(
            doc.to_bytes().unwrap(),
            before,
            "{name} changed the document"
        );
    }
}

fn move_key(track: Guid, time_us: i64, new_time_us: i64) -> EditOp {
    EditOp::MoveKeyframe {
        track,
        time_us,
        new_time_us,
    }
}

fn delete_key(track: Guid, time_us: i64) -> EditOp {
    EditOp::DeleteKeyframe { track, time_us }
}

#[test]
fn vector_keys_move_and_delete_preserving_data_through_reopen_and_undo() {
    let (mut doc, mut h) = open();
    let track = track_of(&doc, "VECTOR");
    let keys = keyframes::keyframes_by_time(&doc, track).unwrap();
    let (time, key) = keys[0];
    let key_id = key.id;
    let key_data = key.data.clone().into_owned();
    let destination = keys.last().unwrap().0 + 100_000;
    let original = doc.to_bytes().unwrap();

    run(&mut doc, &mut h, move_key(track, time, destination)).unwrap();
    let moved = keyframes::keyframes_by_time(&doc, track).unwrap();
    let moved_key = doc.node(key_id).unwrap();
    assert_eq!(
        moved
            .iter()
            .find(|(_, frame)| frame.id == key_id)
            .unwrap()
            .0,
        destination
    );
    assert_eq!(
        moved_key.data.get("keyframeValue"),
        key_data.get("keyframeValue")
    );
    assert_eq!(moved_key.data.get("easingData"), key_data.get("easingData"));
    assert_eq!(moved.last().unwrap().1.id, key_id);
    let moved_data = moved_key.data.clone().into_owned();
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    assert_eq!(
        keyframes::keyframes_by_time(&reopened, track)
            .unwrap()
            .last()
            .unwrap()
            .1
            .id,
        key_id
    );

    run(&mut doc, &mut h, delete_key(track, destination)).unwrap();
    assert!(doc.node(key_id).is_none());
    h.undo(&mut doc).unwrap();
    assert_eq!(doc.node(key_id).unwrap().data, moved_data);
    h.undo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), original);
}

#[test]
fn vector_move_rejects_wrong_tracks_mixed_values_and_collisions() {
    let (doc, _) = open();
    let vector = track_of(&doc, "VECTOR");
    let float = track_of(&doc, "FLOAT");
    let keys = keyframes::keyframes_by_time(&doc, vector).unwrap();
    let time = keys[0].0;
    let collision = keys[1].0;
    let cases = [("collision", vector, time, collision)];
    for (name, track, at, new_at) in cases {
        let (mut doc, mut h) = open();
        let before = doc.to_bytes().unwrap();
        assert!(
            run(&mut doc, &mut h, move_key(track, at, new_at)).is_err(),
            "{name} accepted"
        );
        assert_eq!(doc.to_bytes().unwrap(), before);
    }

    let (mut float_doc, mut float_history) = open();
    let float_time = keyframes::keyframes_by_time(&float_doc, float).unwrap()[0].0;
    run(
        &mut float_doc,
        &mut float_history,
        move_key(float, float_time, float_time + 250_000),
    )
    .unwrap();
    assert_eq!(
        keyframes::keyframes_by_time(&float_doc, float).unwrap()[0].0,
        float_time + 250_000
    );

    let (mut wrong_binding, mut wrong_history) = open();
    let float_key_id = keyframes::keyframes_by_time(&wrong_binding, float).unwrap()[0]
        .1
        .id;
    let vector_type = keyframes::keyframes_by_time(&wrong_binding, vector).unwrap()[0]
        .1
        .data
        .path(&["keyframeValue", "valueType"])
        .unwrap()
        .clone()
        .into_owned();
    wrong_binding
        .nodes
        .iter_mut()
        .find(|n| n.id == float_key_id)
        .unwrap()
        .data
        .get_mut("keyframeValue")
        .unwrap()
        .get_mut("valueType")
        .unwrap()
        .clone_from(&vector_type);
    assert!(
        run(
            &mut wrong_binding,
            &mut wrong_history,
            move_key(float, float_time, float_time + 50_000)
        )
        .is_err()
    );

    let (mut mixed, mut h) = open();
    let key_id = keyframes::keyframes_by_time(&mixed, vector).unwrap()[0]
        .1
        .id;
    let float_key = keyframes::keyframes_by_time(&mixed, float).unwrap()[0].1;
    let float_type = float_key
        .data
        .path(&["keyframeValue", "valueType"])
        .unwrap()
        .clone()
        .into_owned();
    mixed
        .nodes
        .iter_mut()
        .find(|n| n.id == key_id)
        .unwrap()
        .data
        .get_mut("keyframeValue")
        .unwrap()
        .get_mut("valueType")
        .unwrap()
        .clone_from(&float_type);
    assert!(run(&mut mixed, &mut h, move_key(vector, time, time + 50_000)).is_err());
}

fn insert_vector(track: Guid, time_us: i64, x: f64, y: f64) -> EditOp {
    EditOp::InsertKeyframeVector {
        track,
        time_us,
        x,
        y,
    }
}

#[test]
fn insert_vector_key_copies_its_neighbour_and_survives_save_reopen_and_undo() {
    let (mut doc, mut h) = open();
    let track = track_of(&doc, "VECTOR");
    let keys = keyframes::keyframes_by_time(&doc, track).unwrap();
    let time = keys[0].0.midpoint(keys[1].0);
    let neighbour = keys[0].1.clone();
    let (before_pos, after_pos) = (keys[0].1.position.clone(), keys[1].1.position.clone());
    let order_before: Vec<Guid> = keys.iter().map(|(_, k)| k.id).collect();
    let original = doc.to_bytes().unwrap();

    let (report, _) = execute_edit_ops(
        &mut doc,
        &mut h,
        &[insert_vector(track, time, 3.5, -4.25)],
        None,
        None,
        false,
    )
    .unwrap();
    let new_id = report.created_ids[0];
    let mut expected_order = order_before.clone();
    expected_order.insert(1, new_id);

    for d in [
        doc.clone(),
        Document::from_bytes(&doc.to_bytes().unwrap()).unwrap(),
    ] {
        let frames = keyframes::keyframes_by_time(&d, track).unwrap();
        let order: Vec<Guid> = frames.iter().map(|(_, k)| k.id).collect();
        assert_eq!(order, expected_order);
        let (at, key) = frames.iter().find(|(_, k)| k.id == new_id).unwrap();
        assert_eq!(*at, time);
        assert_eq!(point(key), (3.5, -4.25));
        assert_eq!(key.data.get("easingData"), neighbour.data.get("easingData"));
        assert_eq!(key.data.get("overrideKey"), None);
        assert_eq!(
            key.data
                .path(&["keyframeValue", "valueType"])
                .and_then(Val::as_str),
            Some("VECTOR")
        );
        assert_eq!(
            key.data
                .path(&["parentIndex", "guid"])
                .and_then(Val::as_guid),
            Some(track)
        );
        assert!(before_pos < key.position && key.position < after_pos);
    }
    h.undo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), original);
}

#[test]
fn insert_vector_refuses_what_it_cannot_add_and_leaves_the_document_alone() {
    let (doc, _) = open();
    let vector = track_of(&doc, "VECTOR");
    let float = track_of(&doc, "FLOAT");
    let keys = keyframes::keyframes_by_time(&doc, vector).unwrap();
    let free_time = keys[0].0 + 1;
    let float_time = keyframes::keyframes_by_time(&doc, float).unwrap()[0].0 + 1;
    let cases = [
        (
            "a time that already has a keyframe",
            insert_vector(vector, keys[0].0, 1.0, 1.0),
        ),
        ("a FLOAT track", insert_vector(float, float_time, 1.0, 1.0)),
        ("a negative time", insert_vector(vector, -1, 1.0, 1.0)),
        (
            "a non-finite x",
            insert_vector(vector, free_time, f64::NAN, 1.0),
        ),
    ];
    for (name, op) in cases {
        let (mut doc, mut h) = open();
        let before = doc.to_bytes().unwrap();
        assert!(run(&mut doc, &mut h, op).is_err(), "{name} was accepted");
        assert_eq!(
            doc.to_bytes().unwrap(),
            before,
            "{name} changed the document"
        );
    }

    // A VECTOR track that no layer drives is refused: drop the layer's parameter bindings.
    let (mut unbound, mut h) = open();
    let layer = unbound
        .nodes
        .iter()
        .find(|n| {
            keyframes::tracks_of_type(&n.data, "VECTOR")
                .iter()
                .any(|(_, t)| *t == vector)
        })
        .unwrap()
        .id;
    let node = unbound.nodes.iter_mut().find(|n| n.id == layer).unwrap();
    let mut data = node.data.clone().into_owned();
    if let Val::Obj(obj) = &mut data {
        obj.remove("parameterConsumptionMap");
    }
    node.data = data;
    let before = unbound.to_bytes().unwrap();
    let err = run(
        &mut unbound,
        &mut h,
        insert_vector(vector, free_time, 1.0, 1.0),
    )
    .unwrap_err();
    assert!(err.contains("not bound to a VECTOR"), "{err}");
    assert_eq!(unbound.to_bytes().unwrap(), before);
}
