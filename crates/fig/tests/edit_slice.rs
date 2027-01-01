//! Slices are export-only layers: they can be created, moved, resized, renamed and deleted,
//! but they hold no fills, strokes or effects.

use std::path::PathBuf;

use figstudio_fig::edit::{EditOp, History, PaintSlot, execute_edit_ops};
use figstudio_fig::{Document, Guid};

fn doc() -> Document {
    Document::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig"),
    )
    .unwrap()
}

fn slice_op(parent: Guid, x: f64, y: f64, width: f64, height: f64) -> EditOp {
    EditOp::CreateShape {
        id: None,
        kind: "SLICE".into(),
        parent,
        name: Some("Export".into()),
        x,
        y,
        width,
        height,
        corner_radius: 0.0,
        fill_hex: None,
        count: None,
        star_inner_scale: None,
    }
}

fn run(doc: &mut Document, h: &mut History, ops: &[EditOp]) -> Vec<Guid> {
    execute_edit_ops(doc, h, ops, None, None, false)
        .unwrap()
        .0
        .created_ids
}

fn size(doc: &Document, id: Guid) -> (f32, f32) {
    let data = &doc.node(id).unwrap().data;
    let size = data.get("size").unwrap();
    (size.num("x").unwrap(), size.num("y").unwrap())
}

#[test]
fn slice_is_created_without_paint_and_round_trips_through_bytes() {
    let mut d = doc();
    let page = d.pages[0];
    let mut h = History::new(20);
    let slice = run(&mut d, &mut h, &[slice_op(page, 10.0, 20.0, 100.0, 50.0)])[0];

    let node = d.node(slice).unwrap();
    assert_eq!(node.kind, "SLICE");
    assert_eq!(node.name, "Export");
    assert_eq!(size(&d, slice), (100.0, 50.0));
    assert!(node.data.get("fillPaints").is_none());
    assert!(node.data.get("effects").is_none());

    let bytes = d.to_bytes().unwrap();
    let saved = Document::from_bytes(&bytes).unwrap();
    let node = saved.node(slice).expect("slice survives a save");
    assert_eq!(node.kind, "SLICE");
    assert_eq!(size(&saved, slice), (100.0, 50.0));
}

#[test]
fn slice_create_undo_and_redo_restore_the_layer() {
    let mut d = doc();
    let page = d.pages[0];
    let mut h = History::new(20);
    let slice = run(&mut d, &mut h, &[slice_op(page, 0.0, 0.0, 40.0, 40.0)])[0];

    h.undo(&mut d).unwrap().expect("had create");
    assert!(d.node(slice).is_none());
    h.redo(&mut d).unwrap().expect("had create");
    assert_eq!(d.node(slice).unwrap().kind, "SLICE");

    run(&mut d, &mut h, &[EditOp::DeleteNode { target: slice }]);
    assert!(d.node(slice).is_none());
    h.undo(&mut d).unwrap().expect("had delete");
    assert_eq!(d.node(slice).unwrap().kind, "SLICE");
}

#[test]
fn slice_moves_resizes_and_renames_like_a_layer() {
    let mut d = doc();
    let page = d.pages[0];
    let mut h = History::new(20);
    let slice = run(&mut d, &mut h, &[slice_op(page, 0.0, 0.0, 40.0, 40.0)])[0];

    run(
        &mut d,
        &mut h,
        &[
            EditOp::Move {
                target: slice,
                x: 300.0,
                y: 120.0,
                relative: false,
            },
            EditOp::Resize {
                target: slice,
                width: 64.0,
                height: 32.0,
            },
            EditOp::Rename {
                target: slice,
                name: "Hero".into(),
            },
        ],
    );

    let node = d.node(slice).unwrap();
    assert_eq!(node.name, "Hero");
    assert_eq!(size(&d, slice), (64.0, 32.0));
    let t = node.data.get("transform").unwrap();
    assert_eq!(t.num("m02"), Some(300.0));
    assert_eq!(t.num("m12"), Some(120.0));
}

#[test]
fn slice_refuses_fill_stroke_and_effect_ops() {
    let mut d = doc();
    let page = d.pages[0];
    let mut h = History::new(20);
    let slice = run(&mut d, &mut h, &[slice_op(page, 0.0, 0.0, 40.0, 40.0)])[0];
    let before = d.to_bytes().unwrap();

    let refused = [
        EditOp::SetSolidFill {
            target: slice,
            hex: Some("#FF0000".into()),
        },
        EditOp::SetStroke {
            target: slice,
            hex: Some("#FF0000".into()),
            weight: None,
            align: None,
        },
        EditOp::SetEffects {
            target: slice,
            drop_shadow: None,
            blur_radius: Some(4.0),
            background_blur: false,
            effects: None,
        },
        EditOp::SetPaints {
            target: slice,
            slot: PaintSlot::Fill,
            paints: Vec::new(),
        },
    ];
    for op in refused {
        let err = execute_edit_ops(&mut d, &mut h, &[op], None, None, false)
            .expect_err("a slice takes no paint or effects");
        assert!(err.to_string().contains("slice"), "unexpected error: {err}");
    }
    assert_eq!(
        d.to_bytes().unwrap(),
        before,
        "a refused op changes nothing"
    );

    let filled = EditOp::CreateShape {
        id: None,
        kind: "SLICE".into(),
        parent: page,
        name: None,
        x: 0.0,
        y: 0.0,
        width: 8.0,
        height: 8.0,
        corner_radius: 0.0,
        fill_hex: Some("#FF0000".into()),
        count: None,
        star_inner_scale: None,
    };
    assert!(execute_edit_ops(&mut d, &mut h, &[filled], None, None, false).is_err());
}
