//! Live booleans on any number of layers, convert to vector, flatten, outline stroke, and
//! vertex edits. Areas are measured on the stored geometry.

use std::f64::consts::PI;
use std::path::PathBuf;

use figstudio_fig::edit::geometry::decode_path_commands;
use figstudio_fig::edit::outline::{network, to_bez};
use figstudio_fig::edit::space::layer_bounds;
use figstudio_fig::edit::vector_net::BooleanOp;
use figstudio_fig::edit::{EditOp, History, VectorEdit, execute_edit_ops};
use figstudio_fig::{Document, Guid, Val};
use kurbo::Shape;

struct Fx {
    doc: Document,
    h: History,
    page: Guid,
}

impl Fx {
    fn new() -> Fx {
        let mut doc = Document::open(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig"),
        )
        .unwrap();
        let mut h = History::new(50);
        let page = execute_edit_ops(
            &mut doc,
            &mut h,
            &[EditOp::CreatePage {
                id: None,
                name: "V".into(),
            }],
            None,
            None,
            false,
        )
        .unwrap()
        .0
        .created_ids[0];
        Fx { doc, h, page }
    }

    fn run(&mut self, ops: Vec<EditOp>) -> Result<Vec<Guid>, String> {
        execute_edit_ops(&mut self.doc, &mut self.h, &ops, None, None, false)
            .map(|r| r.0.created_ids)
            .map_err(|e| e.to_string())
    }

    fn shape(&mut self, kind: &str, x: f64, y: f64, w: f64, h: f64) -> Guid {
        let page = self.page;
        self.run(vec![EditOp::CreateShape {
            id: None,
            kind: kind.into(),
            parent: page,
            name: None,
            x,
            y,
            width: w,
            height: h,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        }])
        .unwrap()[0]
    }

    /// Filled area of the layer's stored `fillGeometry`.
    fn area(&self, id: Guid) -> f64 {
        let data = &self.doc.node(id).unwrap().data;
        data.get("fillGeometry")
            .map(Val::items)
            .unwrap_or_default()
            .iter()
            .map(|e| {
                let i = e.get("commandsBlob").and_then(Val::as_u32).unwrap() as usize;
                to_bez(&decode_path_commands(&self.doc.blobs[i]).unwrap()).area()
            })
            .sum::<f64>()
            .abs()
    }

    fn boolean(&mut self, op: BooleanOp, targets: Vec<Guid>) -> Guid {
        self.run(vec![EditOp::BooleanCombine {
            operation: op,
            targets,
            name: None,
            ordered: false,
        }])
        .unwrap()[0]
    }
}

fn near(a: f64, b: f64, rel: f64) -> bool {
    (a - b).abs() <= rel * b.abs().max(1.0)
}

#[test]
fn every_boolean_operation_computes_the_exact_area() {
    for (op, want) in [
        (BooleanOp::Union, 17_500.0),
        (BooleanOp::Subtract, 7_500.0),
        (BooleanOp::Intersect, 2_500.0),
        (BooleanOp::Exclude, 15_000.0),
    ] {
        let mut f = Fx::new();
        let a = f.shape("RECTANGLE", 0.0, 0.0, 100.0, 100.0);
        let b = f.shape("RECTANGLE", 50.0, 50.0, 100.0, 100.0);
        let bool_id = f.boolean(op, vec![b, a]);
        assert!(
            near(f.area(bool_id), want, 1e-4),
            "{op:?}: {}",
            f.area(bool_id)
        );
        assert_eq!(
            f.doc.children(bool_id),
            &[a, b],
            "operands keep their z order"
        );
        assert_eq!(
            f.doc.node(bool_id).unwrap().data.text("booleanOperation"),
            Some(op.figma_name())
        );
    }
}

#[test]
fn booleans_keep_curves_exact_and_take_any_number_of_layers() {
    let mut f = Fx::new();
    let circles: Vec<Guid> = (0..3)
        .map(|i| f.shape("ELLIPSE", f64::from(i) * 200.0, 0.0, 100.0, 100.0))
        .collect();
    let u = f.boolean(BooleanOp::Union, circles);
    // Three disjoint circles of radius 50; Figma's own ellipse curves are cubic approximations.
    assert!(near(f.area(u), 3.0 * PI * 2500.0, 2e-3), "{}", f.area(u));
    let b = layer_bounds(&f.doc, u, f.page).unwrap();
    assert!(near(b.width(), 500.0, 1e-6) && near(b.height(), 100.0, 1e-6));
}

#[test]
fn a_boolean_follows_its_operands_and_undoes_in_one_step() {
    let mut f = Fx::new();
    let a = f.shape("RECTANGLE", 0.0, 0.0, 100.0, 100.0);
    let b = f.shape("RECTANGLE", 150.0, 0.0, 100.0, 100.0);
    let u = f.boolean(BooleanOp::Union, vec![a, b]);
    assert!(near(f.area(u), 20_000.0, 1e-4));
    let depth = f.h.undo_len();
    f.run(vec![EditOp::Move {
        target: b,
        x: -100.0,
        y: 0.0,
        relative: true,
    }])
    .unwrap();
    assert_eq!(f.h.undo_len(), depth + 1);
    assert!(near(f.area(u), 15_000.0, 1e-4), "{}", f.area(u));
    let w = layer_bounds(&f.doc, u, f.page).unwrap().width();
    assert!(near(w, 150.0, 1e-6), "the box refits: {w}");
    f.h.undo(&mut f.doc).unwrap();
    assert!(near(f.area(u), 20_000.0, 1e-4));
}

#[test]
fn a_boolean_with_text_falls_back_to_drawing_its_operands() {
    let mut f = Fx::new();
    let a = f.shape("RECTANGLE", 0.0, 0.0, 100.0, 100.0);
    let page = f.page;
    let t = f
        .run(vec![EditOp::CreateText {
            id: None,
            parent: page,
            x: 0.0,
            y: 0.0,
            characters: "Hi".into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 20.0,
            fill_hex: "#000000".into(),
        }])
        .unwrap()[0];
    let u = f.boolean(BooleanOp::Union, vec![a, t]);
    assert!(f.doc.node(u).unwrap().data.get("fillGeometry").is_none());
    // Fewer than two layers, repeats and mixed parents are refused.
    assert!(
        f.run(vec![EditOp::BooleanCombine {
            operation: BooleanOp::Union,
            targets: vec![a],
            name: None,
            ordered: false,
        }])
        .is_err()
    );
}

#[test]
fn convert_flatten_and_vertex_edits_produce_editable_vectors() {
    let mut f = Fx::new();
    let e = f.shape("ELLIPSE", 0.0, 0.0, 200.0, 100.0);
    f.run(vec![EditOp::ConvertToVector { target: e }]).unwrap();
    let n = f.doc.node(e).unwrap();
    assert_eq!(n.kind, "VECTOR");
    assert!(n.data.path(&["vectorData", "vectorNetworkBlob"]).is_some());
    assert!(near(f.area(e), PI * 100.0 * 50.0, 2e-3), "{}", f.area(e));

    let r = f.shape("RECTANGLE", 300.0, 0.0, 100.0, 100.0);
    f.run(vec![EditOp::ConvertToVector { target: r }]).unwrap();
    // A square's network: 4 vertices; pull vertex 2 (bottom right) out to make a pentagon-ish.
    f.run(vec![EditOp::EditVectorNetwork {
        target: r,
        edits: vec![VectorEdit::MoveVertex {
            index: 2,
            x: 150.0,
            y: 100.0,
        }],
    }])
    .unwrap();
    assert!(near(f.area(r), 12_500.0, 1e-4), "{}", f.area(r));
    // Removing a vertex breaks the loop: the region goes, the layer fills nothing.
    f.run(vec![EditOp::EditVectorNetwork {
        target: r,
        edits: vec![VectorEdit::RemoveVertex { index: 0 }],
    }])
    .unwrap();
    assert_eq!(f.area(r), 0.0);
    for bad in [
        VectorEdit::MoveVertex {
            index: 99,
            x: 0.0,
            y: 0.0,
        },
        VectorEdit::AddSegment { start: 0, end: 99 },
        VectorEdit::AddRegion {
            loops: vec![vec![0]],
            even_odd: false,
        },
    ] {
        assert!(
            f.run(vec![EditOp::EditVectorNetwork {
                target: r,
                edits: vec![bad.clone()]
            }])
            .is_err(),
            "{bad:?}"
        );
    }

    let a = f.shape("RECTANGLE", 0.0, 300.0, 100.0, 100.0);
    let b = f.shape("RECTANGLE", 50.0, 300.0, 100.0, 100.0);
    let v = f
        .run(vec![EditOp::Flatten {
            targets: vec![a, b],
            name: None,
        }])
        .unwrap()[0];
    assert!(f.doc.node(a).is_none() && f.doc.node(b).is_none());
    assert_eq!(f.doc.node(v).unwrap().kind, "VECTOR");
    assert!(near(f.area(v), 15_000.0, 1e-4), "{}", f.area(v));
    let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
    assert_eq!(reopened.node(v).unwrap().kind, "VECTOR");
}

#[test]
fn setting_one_vector_region_fill_leaves_the_other_styles_and_paths_intact() {
    let mut doc = Document::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/vector.fig"),
    )
    .unwrap();
    let vector = doc.nodes.iter().find(|node| node.kind == "VECTOR").unwrap();
    let target = vector.id;
    let before = vector.data.clone();
    let before_blobs = doc.blobs.len();
    let (mut net, _) = network(&doc, &before).unwrap();
    let region = 0;
    let style_id = net.regions[region as usize].style_id;
    let path = ["vectorData", "styleOverrideTable"];
    let mut expected_table = before.path(&path).unwrap().items().to_vec();
    let entry = expected_table
        .iter_mut()
        .find(|entry| entry.get("styleID").and_then(Val::as_u32) == Some(style_id))
        .unwrap();
    let paint = figstudio_fig::edit::styles_vars::hex_paint("#00FFFF").unwrap();
    entry.set("fillPaints", Val::Arr(vec![paint]));
    let mut expected = before.clone();
    expected
        .get_mut("vectorData")
        .unwrap()
        .set("styleOverrideTable", Val::Arr(expected_table));
    assert_ne!(before.path(&path), expected.path(&path));

    let op = |region: u32, hex: &str| {
        serde_json::from_value::<EditOp>(serde_json::json!({
            "op": "set_vector_region_fill", "target": target.to_string(), "region": region, "hex": hex
        }))
        .unwrap()
    };
    let run = |doc: &mut Document, history: &mut History, op| {
        execute_edit_ops(doc, history, &[op], None, None, false)
    };
    let mut history = History::new(10);
    let revision = doc.revision;
    let inherited = net.regions.iter().position(|r| r.style_id == 0).unwrap() as u32;
    for invalid in [
        op(net.regions.len() as u32, "#00FFFF"),
        op(inherited, "#00FFFF"),
        op(region, "bad colour"),
    ] {
        assert!(run(&mut doc, &mut history, invalid).is_err());
    }
    assert_eq!(doc.revision, revision);
    assert_eq!(history.undo_len(), 0);
    run(&mut doc, &mut history, op(region, "#00FFFF")).unwrap();
    assert_eq!(doc.blobs.len(), before_blobs);
    assert_eq!(doc.node(target).unwrap().data, expected);

    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("regions.fig");
    doc.save(&file).unwrap();
    let reopened = Document::open(&file).unwrap();
    assert_eq!(reopened.node(target).unwrap().data, expected);

    history.undo(&mut doc).unwrap().unwrap();
    assert_eq!(doc.node(target).unwrap().data, before);
    history.redo(&mut doc).unwrap().unwrap();
    assert_eq!(doc.node(target).unwrap().data, expected);

    net.regions[1].style_id = style_id;
    run(
        &mut doc,
        &mut history,
        EditOp::SetVectorNetwork {
            target,
            network: net,
        },
    )
    .unwrap();
    let revision = doc.revision;
    assert!(run(&mut doc, &mut history, op(region, "#FF00FF")).is_err());
    assert_eq!(doc.revision, revision);
}

#[test]
fn outline_stroke_makes_the_stroke_band_a_vector_above_the_layer() {
    let mut f = Fx::new();
    let r = f.shape("RECTANGLE", 0.0, 0.0, 100.0, 50.0);
    let set = |align: &str| {
        serde_json::from_value::<EditOp>(serde_json::json!({
            "op": "set_stroke_style", "target": r.to_string(), "weight": 4, "align": align
        }))
        .unwrap()
    };
    f.run(vec![
        serde_json::from_value(serde_json::json!({
            "op": "add_paint", "target": r.to_string(), "slot": "stroke",
            "paint": { "type": "solid", "hex": "#FF0000" }
        }))
        .unwrap(),
        set("INSIDE"),
    ])
    .unwrap();
    let v = f.run(vec![EditOp::OutlineStroke { target: r }]).unwrap()[0];
    // Inside stroke of weight 4 on 100 × 50: 5000 − 92 × 42.
    assert!(near(f.area(v), 1_136.0, 1e-3), "{}", f.area(v));
    let siblings = f.doc.children(f.page);
    let at = siblings.iter().position(|s| *s == r).unwrap();
    assert_eq!(siblings[at + 1], v, "the outline sits just above the layer");
    assert!(
        f.doc
            .node(r)
            .unwrap()
            .data
            .get("strokePaints")
            .unwrap()
            .items()
            .is_empty()
    );
    let fill = f
        .doc
        .node(v)
        .unwrap()
        .data
        .get("fillPaints")
        .unwrap()
        .items()[0]
        .path(&["color", "r"])
        .and_then(Val::as_f32);
    assert_eq!(fill, Some(1.0));
    assert!(
        f.run(vec![EditOp::OutlineStroke { target: r }]).is_err(),
        "no stroke left"
    );
}

#[test]
fn moving_a_point_past_the_box_refits_it_without_moving_the_shape() {
    let mut f = Fx::new();
    let r = f.shape("RECTANGLE", 300.0, 0.0, 100.0, 100.0);
    f.run(vec![EditOp::ConvertToVector { target: r }]).unwrap();
    let area = f.area(r);
    // Drag the top-left corner up and left, out of the box.
    f.run(vec![EditOp::EditVectorNetwork {
        target: r,
        edits: vec![VectorEdit::MoveVertex {
            index: 0,
            x: -50.0,
            y: -20.0,
        }],
    }])
    .unwrap();
    let b = layer_bounds(&f.doc, r, f.page).unwrap();
    // The box now starts at the moved corner, on the page where it was dragged to.
    assert!(near(b.x0, 250.0, 1e-6) && near(b.y0, -20.0, 1e-6), "{b:?}");
    assert!(near(b.x1, 400.0, 1e-6) && near(b.y1, 100.0, 1e-6), "{b:?}");
    let n = f.doc.node(r).unwrap();
    let size = n.data.get("size").unwrap();
    assert_eq!((size.num("x"), size.num("y")), (Some(150.0), Some(120.0)));
    // The shape grew by the triangle the corner pulled out: 50 × 100 / 2 + 20 × 100 / 2 + …
    assert!(f.area(r) > area);
}

#[test]
fn boolean_combine_wire_takes_targets_or_the_legacy_pair() {
    let parse = |v: serde_json::Value| serde_json::from_value::<EditOp>(v);
    let pair = parse(serde_json::json!({
        "op": "boolean_combine", "operation": "Subtract", "a": "1:1", "b": "1:2"
    }))
    .unwrap();
    let EditOp::BooleanCombine {
        targets, ordered, ..
    } = &pair
    else {
        panic!("{pair:?}")
    };
    assert_eq!(targets, &[Guid(1, 1), Guid(1, 2)]);
    assert!(*ordered, "a is the bottom operand whatever the z order");
    let round = parse(serde_json::to_value(&pair).unwrap()).unwrap();
    assert!(matches!(
        round,
        EditOp::BooleanCombine { ordered: true, .. }
    ));
    let plain = parse(serde_json::json!({
        "op": "boolean_combine", "operation": "Union", "targets": ["1:1", "1:2"]
    }))
    .unwrap();
    assert!(matches!(
        plain,
        EditOp::BooleanCombine { ordered: false, .. }
    ));
    assert!(!serde_json::to_string(&plain).unwrap().contains("ordered"));
    for bad in [
        serde_json::json!({ "op": "boolean_combine", "operation": "Union", "a": "1:1" }),
        serde_json::json!({ "op": "boolean_combine", "operation": "Union",
            "targets": ["1:1", "1:2"], "a": "1:3", "b": "1:4" }),
        serde_json::json!({ "op": "boolean_combine", "targets": ["1:1", "1:2"] }),
    ] {
        assert!(parse(bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn splitting_a_curve_keeps_shape_and_both_loop_directions() {
    use figstudio_fig::edit::vector_net::{
        VectorNetwork, VectorRegion, VectorSegment, VectorVertex,
    };
    use figstudio_fig::edit::vector_ops::apply_edits;
    use kurbo::ParamCurve;

    let straight = |start, end| VectorSegment {
        style: 0,
        start,
        end,
        tangent_start: (0.0, 0.0),
        tangent_end: (0.0, 0.0),
    };
    let mut net = VectorNetwork {
        vertices: [(10.0, 15.0), (130.0, 15.0), (15.0, 90.0)]
            .map(|(x, y)| VectorVertex { style: 0, x, y })
            .into(),
        segments: vec![
            VectorSegment {
                style: 3,
                tangent_start: (20.0, 50.0),
                tangent_end: (-30.0, 10.0),
                ..straight(0, 1)
            },
            straight(1, 2),
            straight(2, 0),
        ],
        regions: vec![VectorRegion {
            winding_nonzero: false,
            style_id: 2,
            loops: vec![vec![0, 1, 2], vec![2, 1, 0]],
        }],
    };
    let before = net.clone();
    let path = before.segment_path(0).unwrap();
    let split = 0.37;
    apply_edits(
        &mut net,
        &[VectorEdit::SplitSegment {
            segment: 0,
            t: split,
        }],
    )
    .unwrap();
    assert_eq!(net.vertices.len(), 4);
    assert_eq!(net.segments.len(), 4);
    assert_eq!(net.vertices[..3], before.vertices);
    assert_eq!(net.segments[1..3], before.segments[1..]);
    assert_eq!(net.segments[0].style, 3);
    assert_eq!(net.segments[3].style, 3);
    assert_eq!(net.regions[0].loops, [vec![0, 3, 1, 2], vec![2, 1, 3, 0]]);
    let left = net.segment_path(0).unwrap();
    let right = net.segment_path(3).unwrap();
    for i in 0..=16 {
        let t = f64::from(i) / 16.0;
        assert!(left.eval(t).distance(path.eval(t * split)) < 1e-4);
        assert!(right.eval(t).distance(path.eval(split + t * (1.0 - split))) < 1e-4);
    }
}

#[test]
fn a_legacy_pair_subtracts_b_from_a_even_when_a_is_on_top() {
    let mut f = Fx::new();
    let b = f.shape("RECTANGLE", 50.0, 50.0, 50.0, 50.0);
    let a = f.shape("RECTANGLE", 0.0, 0.0, 100.0, 100.0);
    let op: EditOp = serde_json::from_value(serde_json::json!({
        "op": "boolean_combine", "operation": "Subtract",
        "a": a.to_string(), "b": b.to_string()
    }))
    .unwrap();
    let id = f.run(vec![op]).unwrap()[0];
    assert_eq!(f.doc.children(id), &[a, b], "a is the bottom operand");
    assert!(near(f.area(id), 7_500.0, 1e-4), "{}", f.area(id));
}
