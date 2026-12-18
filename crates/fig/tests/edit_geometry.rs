//! Integration tests for geometry, vector networks, boolean operations, derived cache
//! invalidation, transform rotation, and instance derived geometry.

mod common;

use common::{
    apply_field, assert_atomic_err, assert_atomic_err_contains, component_with_instance,
    create_shape, fixture, open_doc, open_doc_with_new_page, pos_of, run_ops, size_of, text_op,
};
use figstudio_fig::edit::autolayout::apply_auto_layout_to_doc;
use figstudio_fig::edit::geometry::{
    PathCmd, decode_path_commands, encode_path_commands, make_path_entry, rounded_rect_commands,
};
use figstudio_fig::edit::styles_vars::{bind_style, hex_paint};
use figstudio_fig::edit::text_runs::{TextStyleRunPatch, commit_text_data, set_text_plain};
use figstudio_fig::edit::vector_net::{
    BooleanOp, VectorNetwork, VectorRegion, VectorSegment, VectorVertex, decode_vector_network,
};
use figstudio_fig::edit::{EditOp, History, Txn, execute_edit_ops};
use figstudio_fig::{Document, Guid, Obj, Val, intern};

fn v(x: f32, y: f32) -> VectorVertex {
    VectorVertex { style: 0, x, y }
}

fn seg(start: u32, end: u32) -> VectorSegment {
    VectorSegment {
        style: 0,
        start,
        tangent_start: (0.0, 0.0),
        end,
        tangent_end: (0.0, 0.0),
    }
}

fn cseg(start: u32, tangent_start: (f32, f32), end: u32, tangent_end: (f32, f32)) -> VectorSegment {
    VectorSegment {
        style: 0,
        start,
        tangent_start,
        end,
        tangent_end,
    }
}

fn rect_op(parent: Guid, x: f64, y: f64, w: f64, h: f64) -> EditOp {
    common::shape_op(
        "ROUNDED_RECTANGLE",
        parent,
        None,
        [x, y, w, h],
        Some("#FF0000"),
    )
}

fn shape_op(kind: &str, parent: Guid, x: f64, y: f64, w: f64, h: f64) -> EditOp {
    common::shape_op(kind, parent, None, [x, y, w, h], Some("#FF0000"))
}

fn mv(target: Guid, x: f64, y: f64) -> EditOp {
    EditOp::Move {
        target,
        x,
        y,
        relative: false,
    }
}

fn rsz(target: Guid, width: f64, height: f64) -> EditOp {
    EditOp::Resize {
        target,
        width,
        height,
    }
}

fn comb(operation: BooleanOp, a: Guid, b: Guid) -> EditOp {
    EditOp::BooleanCombine {
        operation,
        targets: vec![a, b],
        ordered: true,
        name: None,
    }
}

fn raw_op(target: Guid, set: serde_json::Value) -> EditOp {
    serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": target.to_string(),
        "set": set,
    }))
    .unwrap()
}

fn set_vis(target: Guid, visible: bool) -> EditOp {
    EditOp::SetLayerProps {
        proportions_locked: None,
        target,
        visible: Some(visible),
        locked: None,
        opacity: None,
        blend_mode: None,
        clip_content: None,
    }
}

fn al_hug(target: Guid, pad: f64, spacing: Option<f64>) -> EditOp {
    EditOp::SetAutoLayout {
        target,
        mode: "HORIZONTAL".into(),
        spacing,
        counter_spacing: None,
        padding: Some([pad; 4]),
        primary_sizing: Some("HUG".into()),
        counter_sizing: Some("HUG".into()),
        primary_align: None,
        counter_align: None,
        wrap: None,
    }
}

fn valid_triangle_network() -> VectorNetwork {
    VectorNetwork {
        vertices: vec![v(0.0, 0.0), v(60.0, 0.0), v(30.0, 50.0)],
        segments: vec![cseg(0, (10.0, 0.0), 1, (-10.0, 0.0)), seg(1, 2), seg(2, 0)],
        regions: vec![VectorRegion {
            winding_nonzero: true,
            style_id: 0,
            loops: vec![vec![0, 1, 2]],
        }],
    }
}

fn cmds_bbox(cmds: &[PathCmd]) -> (f32, f32, f32, f32) {
    let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
    let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut visit = |x: f32, y: f32| {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    };
    for &c in cmds {
        match c {
            PathCmd::MoveTo(x, y) | PathCmd::LineTo(x, y) => visit(x, y),
            PathCmd::QuadTo(cx, cy, x, y) => {
                visit(cx, cy);
                visit(x, y);
            }
            PathCmd::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                visit(c1x, c1y);
                visit(c2x, c2y);
                visit(x, y);
            }
            PathCmd::Close => {}
        }
    }
    (min_x, min_y, max_x, max_y)
}

/// Signed area of every contour (outer loops positive, holes negative), curves included: the
/// exact boolean engine keeps arcs as cubics, so end points alone would under-measure them.
fn contour_signed_areas(cmds: &[PathCmd]) -> Vec<f64> {
    use figstudio_fig::edit::outline::to_bez;
    use kurbo::Shape;

    let mut contours: Vec<Vec<PathCmd>> = Vec::new();
    for &c in cmds {
        if matches!(c, PathCmd::MoveTo(..)) || contours.is_empty() {
            contours.push(Vec::new());
        }
        contours.last_mut().unwrap().push(c);
    }
    contours
        .iter()
        .filter(|contour| contour.len() >= 3)
        .map(|contour| to_bez(contour).area())
        .collect()
}

fn first_fill_blob(doc: &Document, id: Guid) -> usize {
    doc.node(id)
        .unwrap()
        .data
        .get("fillGeometry")
        .unwrap()
        .items()[0]
        .get("commandsBlob")
        .and_then(Val::as_u32)
        .unwrap() as usize
}

fn seed_path_field(
    doc: &mut Document,
    target: Guid,
    field: &str,
    w: f32,
    h: f32,
    odd: bool,
) -> usize {
    let mut t = Txn::new("seed path geometry");
    let blob = doc.blobs.len();
    t.add_blobs
        .push(encode_path_commands(&rounded_rect_commands(
            w, h, [0.0; 4], 0.0,
        )));
    t.set_field(target, field, Val::Arr(vec![make_path_entry(blob, odd)]));
    doc.apply_txn(&t).unwrap();
    blob
}

fn seed_stroke_geom(doc: &mut Document, target: Guid, w: f32, h: f32) {
    seed_path_field(doc, target, "strokeGeometry", w, h, true);
}

struct BoolCtx {
    d: Document,
    h: History,
    p: Guid,
}

impl BoolCtx {
    fn new() -> Self {
        let (d, p, h) = open_doc_with_new_page("structure.fig", "BoolV2");
        Self { d, h, p }
    }
    fn run(&mut self, ops: &[EditOp]) -> Vec<Guid> {
        run_ops(&mut self.d, &mut self.h, ops)
    }
    fn atomic_err(&mut self, ops: &[EditOp], needle: &str) {
        assert_atomic_err_contains(&mut self.d, &mut self.h, ops, needle);
    }
    fn sz(&self, id: Guid) -> (f32, f32) {
        let v = &self.d.node(id).unwrap().data;
        (
            v.path(&["size", "x"]).and_then(Val::as_f32).unwrap_or(-1.0),
            v.path(&["size", "y"]).and_then(Val::as_f32).unwrap_or(-1.0),
        )
    }
    fn pos(&self, id: Guid) -> (f32, f32) {
        let v = &self.d.node(id).unwrap().data;
        (
            v.path(&["transform", "m02"])
                .and_then(Val::as_f32)
                .unwrap_or(0.0),
            v.path(&["transform", "m12"])
                .and_then(Val::as_f32)
                .unwrap_or(0.0),
        )
    }
    fn blob(&self, id: Guid) -> usize {
        first_fill_blob(&self.d, id)
    }
    fn union_pair(&mut self, parent: Guid) -> (Guid, Guid, Guid) {
        let ids = self.run(&[
            rect_op(parent, 0.0, 0.0, 50.0, 50.0),
            rect_op(parent, 20.0, 0.0, 50.0, 50.0),
        ]);
        let bid = self.run(&[comb(BooleanOp::Union, ids[0], ids[1])])[0];
        (bid, ids[0], ids[1])
    }
    fn seed(&mut self, id: Guid, field: &str, w: f32, h: f32) {
        seed_path_field(&mut self.d, id, field, w, h, false);
    }
}

#[test]
fn set_vector_network_validation_styles_and_bounds() {
    let (mut doc, page, mut history) = open_doc("vector.fig");
    let root = doc.root.expect("DOCUMENT root");
    let vec_id = doc
        .nodes
        .iter()
        .find(|n| n.kind == "VECTOR")
        .expect("VECTOR in vector.fig")
        .id;

    // 1. Non-VECTOR targets must be rejected atomically.
    let created = run_ops(
        &mut doc,
        &mut history,
        &[
            shape_op("FRAME", page, 0.0, 0.0, 40.0, 40.0),
            rect_op(page, 50.0, 0.0, 40.0, 40.0),
            text_op(page, 100.0, 0.0, "Not a vector"),
        ],
    );
    for target in [root, page, created[0], created[1], created[2]] {
        assert_atomic_err(
            &mut doc,
            &mut history,
            &[EditOp::SetVectorNetwork {
                target,
                network: valid_triangle_network(),
            }],
        );
    }

    // 2. All 10 malformed VectorNetwork shapes fail atomically without staging blobs.
    type MutNet = fn(&mut VectorNetwork);
    let bad_nets: [(&str, MutNet); 10] = [
        ("seg start OOB", |n| n.segments[0].start = 99),
        ("seg end OOB", |n| n.segments[1].end = 3),
        ("loop seg OOB", |n| n.regions[0].loops[0][1] = 7),
        ("NaN vertex", |n| n.vertices[1].x = f32::NAN),
        ("inf vertex", |n| n.vertices[2].y = f32::INFINITY),
        ("inf tangent", |n| {
            n.segments[0].tangent_start = (f32::NEG_INFINITY, 0.0);
        }),
        ("open loop", |n| n.regions[0].loops[0] = vec![0, 1]),
        ("empty edge list", |n| n.regions[0].loops = vec![vec![]]),
        ("empty region loops", |n| n.regions[0].loops = Vec::new()),
        ("style_id bit 31", |n| n.regions[0].style_id = 1 << 31),
    ];
    for (_label, mutate) in bad_nets {
        let mut net = valid_triangle_network();
        mutate(&mut net);
        assert_atomic_err(
            &mut doc,
            &mut history,
            &[EditOp::SetVectorNetwork {
                target: vec_id,
                network: net,
            }],
        );
    }

    // 3. Valid closed triangle and open polyline roundtrip through vectorNetworkBlob & reopen.
    let valid = valid_triangle_network();
    let open_polyline = VectorNetwork {
        vertices: valid.vertices[..2].to_vec(),
        segments: valid.segments[..1].to_vec(),
        regions: Vec::new(),
    };
    for net in [&valid, &open_polyline] {
        run_ops(
            &mut doc,
            &mut history,
            &[EditOp::SetVectorNetwork {
                target: vec_id,
                network: net.clone(),
            }],
        );
        let blob_idx = doc
            .node(vec_id)
            .unwrap()
            .data
            .path(&["vectorData", "vectorNetworkBlob"])
            .and_then(Val::as_u32)
            .unwrap() as usize;
        assert_eq!(
            decode_vector_network(&doc.blobs[blob_idx]).as_ref(),
            Some(net)
        );
    }
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    assert!(reopened.node(vec_id).is_some());

    // 4. Multi-style network preserves styleOverrideTable, writes region styleID on fillGeometry,
    //    and updates node.size + vectorData.normalizedSize.
    let mut seed = Txn::new("seed 20x20 vectorData with styleOverrideTable");
    seed.modify(
        vec_id,
        Obj::from([
            (
                "size",
                Val::Obj(Obj::from([
                    ("x", Val::Float(20.0)),
                    ("y", Val::Float(20.0)),
                ])),
            ),
            (
                "vectorData",
                Val::Obj(Obj::from([
                    (
                        "normalizedSize",
                        Val::Obj(Obj::from([
                            ("x", Val::Float(20.0)),
                            ("y", Val::Float(20.0)),
                        ])),
                    ),
                    (
                        "styleOverrideTable",
                        Val::Arr(vec![Val::Obj(Obj::from([
                            ("styleID", Val::Int(2)),
                            ("fillPaints", Val::Arr(vec![hex_paint("#0000FF").unwrap()])),
                        ]))]),
                    ),
                ])),
            ),
        ]),
        Vec::new(),
    );
    doc.apply_txn(&seed).unwrap();

    let styled_net = VectorNetwork {
        vertices: vec![v(0.0, 0.0), v(200.0, 0.0), v(200.0, 100.0), v(0.0, 100.0)],
        segments: vec![seg(0, 1), seg(1, 2), seg(2, 3), seg(3, 0), seg(0, 2)],
        regions: vec![
            VectorRegion {
                winding_nonzero: true,
                style_id: 0,
                loops: vec![vec![0, 1, 4]],
            },
            VectorRegion {
                winding_nonzero: true,
                style_id: 2,
                loops: vec![vec![4, 2, 3]],
            },
        ],
    };
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetVectorNetwork {
            target: vec_id,
            network: styled_net,
        }],
    );
    let vd = &doc.node(vec_id).unwrap().data;
    assert_eq!(size_of(&doc, vec_id), (200.0, 100.0));
    let nw = vd
        .path(&["vectorData", "normalizedSize", "x"])
        .and_then(Val::as_f32)
        .unwrap();
    let nh = vd
        .path(&["vectorData", "normalizedSize", "y"])
        .and_then(Val::as_f32)
        .unwrap();
    assert!((nw - 200.0).abs() < 1e-2 && (nh - 100.0).abs() < 1e-2);
    assert_eq!(
        vd.path(&["vectorData", "styleOverrideTable"])
            .map(|x| x.items().len()),
        Some(1)
    );
    let fg_styles: Vec<u32> = vd
        .get("fillGeometry")
        .unwrap()
        .items()
        .iter()
        .map(|p| p.get("styleID").and_then(Val::as_u32).unwrap_or(999))
        .collect();
    assert_eq!(fg_styles, vec![0, 2]);

    // 5. Curved open polyline (no regions): size reflects cubic Bezier extremum (100x60).
    let curved_open = VectorNetwork {
        vertices: vec![v(0.0, 0.0), v(100.0, 0.0)],
        segments: vec![cseg(0, (0.0, 80.0), 1, (0.0, 80.0))],
        regions: Vec::new(),
    };
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetVectorNetwork {
            target: vec_id,
            network: curved_open,
        }],
    );
    let (cw, ch) = size_of(&doc, vec_id);
    assert!((cw - 100.0).abs() < 1e-2 && (ch - 60.0).abs() < 1e-2);
}

#[test]
fn boolean_combine_honours_rotation_scale_cross_parent_and_local_bounds() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let baseline = doc.encode_message().unwrap();

    // Operand A: 100x20 at (400, 80), rotated +90 deg -> [380..400, 80..180] in page space.
    let a_id = run_ops(
        &mut doc,
        &mut history,
        &[rect_op(page, 400.0, 80.0, 100.0, 20.0)],
    )[0];
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Rotate {
            pivot: Default::default(),
            target: a_id,
            degrees: 90.0,
        }],
    );

    // Operand B inside a separate Auto-Layout HUG holder at (300, 100), placed at local (70, 20)
    // and scaled 2x via PatchRaw (tracked by History) -> [370..420, 120..150] in page space.
    let holder = run_ops(
        &mut doc,
        &mut history,
        &[common::shape_op(
            "FRAME",
            page,
            Some("B Holder"),
            [300.0, 100.0, 200.0, 200.0],
            None,
        )],
    )[0];
    let kids = run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetAutoLayout {
                target: holder,
                mode: "HORIZONTAL".into(),
                spacing: Some(10.0),
                counter_spacing: None,
                padding: Some([20.0, 10.0, 20.0, 70.0]),
                primary_sizing: Some("HUG".into()),
                counter_sizing: Some("HUG".into()),
                primary_align: None,
                counter_align: None,
                wrap: None,
            },
            rect_op(holder, 0.0, 0.0, 25.0, 15.0),
            rect_op(holder, 0.0, 0.0, 40.0, 15.0),
        ],
    );
    let b_id = kids[0];
    run_ops(
        &mut doc,
        &mut history,
        &[raw_op(
            b_id,
            serde_json::json!({
                "transform": {
                    "m00": 2.0, "m01": 0.0, "m02": 70.0,
                    "m10": 0.0, "m11": 2.0, "m12": 20.0,
                }
            }),
        )],
    );
    let holder_w_before = size_of(&doc, holder).0;

    // Union covers [370..420, 80..180] -> origin (370, 80), size (50, 100), local bbox [0..50, 0..100].
    let bool_id = run_ops(
        &mut doc,
        &mut history,
        &[comb(BooleanOp::Union, a_id, b_id)],
    )[0];
    let (bx, by) = pos_of(&doc, bool_id);
    let (bw, bh) = size_of(&doc, bool_id);
    assert!((bx - 370.0).abs() < 1.0 && (by - 80.0).abs() < 1.0);
    assert!((bw - 50.0).abs() < 1.0 && (bh - 100.0).abs() < 1.0);

    let (min_x, min_y, max_x, max_y) =
        cmds_bbox(&decode_path_commands(&doc.blobs[first_fill_blob(&doc, bool_id)]).unwrap());
    assert!(
        min_x.abs() < 1.0
            && min_y.abs() < 1.0
            && (max_x - 50.0).abs() < 1.0
            && (max_y - 100.0).abs() < 1.0
    );

    // Rebased child transforms preserve page-space origins and B's 2x scale; holder shrinks.
    let (ax, ay) = pos_of(&doc, a_id);
    assert!(((bx + ax) - 400.0).abs() < 1e-2 && ((by + ay) - 80.0).abs() < 1e-2);
    let (b_child_x, b_child_y) = pos_of(&doc, b_id);
    let b_m00 = doc
        .node(b_id)
        .unwrap()
        .data
        .path(&["transform", "m00"])
        .and_then(Val::as_f32)
        .unwrap();
    assert!(
        ((bx + b_child_x) - 370.0).abs() < 1e-2
            && ((by + b_child_y) - 120.0).abs() < 1e-2
            && (b_m00 - 2.0).abs() < 1e-2
    );
    assert!(size_of(&doc, holder).0 < holder_w_before - 20.0);

    // Disjoint intersection produces an authoritative empty fillGeometry.
    let disjoint = run_ops(
        &mut doc,
        &mut history,
        &[
            rect_op(page, 10.0, 10.0, 20.0, 20.0),
            rect_op(page, 200.0, 200.0, 20.0, 20.0),
        ],
    );
    let empty_id = run_ops(
        &mut doc,
        &mut history,
        &[comb(BooleanOp::Intersect, disjoint[0], disjoint[1])],
    )[0];
    assert_eq!(
        doc.node(empty_id)
            .unwrap()
            .data
            .get("fillGeometry")
            .map(|v| v.items().len()),
        Some(0)
    );

    // Self-combine and bidirectional ancestor/descendant (frame + boolean) all fail atomically.
    let outer_frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 120.0, 120.0],
    );
    let child_rect = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        outer_frame,
        [10.0, 10.0, 30.0, 30.0],
    );
    for (a, b) in [
        (bool_id, bool_id),
        (bool_id, a_id),
        (a_id, bool_id),
        (outer_frame, child_rect),
        (child_rect, outer_frame),
    ] {
        assert_atomic_err(&mut doc, &mut history, &[comb(BooleanOp::Union, a, b)]);
    }

    // Reopen roundtrip succeeds, and full undo restores baseline message bytes identically.
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    assert!(reopened.node(bool_id).is_some());
    while history.undo(&mut doc).unwrap().is_some() {}
    assert_eq!(doc.encode_message().unwrap(), baseline);
}

#[test]
fn geometry_and_stroke_edits_invalidate_stale_stroke_geometry_and_style_refs() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let style_id = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateFillStyle {
            name: "Shared Style".into(),
            hex: "#123456".into(),
        }],
    )[0];

    let make_stroked_rect = |doc: &mut Document, history: &mut History, parent: Guid| -> Guid {
        let id = run_ops(doc, history, &[rect_op(parent, 20.0, 20.0, 60.0, 40.0)])[0];
        seed_stroke_geom(doc, id, 60.0, 40.0);
        let style_ref = Val::Obj(Obj::from([("guid", style_id.to_val())]));
        let mut t = Txn::new("seed stroke fields and style refs");
        t.modify(
            id,
            Obj::from([
                (
                    "strokePaints",
                    Val::Arr(vec![hex_paint("#FF0000").unwrap()]),
                ),
                ("borderStrokeWeightsIndependent", Val::Bool(true)),
                ("borderTopWeight", Val::Float(5.0)),
                ("styleIdForFill", style_ref.clone()),
                ("styleIdForStrokeFill", style_ref.clone()),
                ("styleIdForEffect", style_ref),
            ]),
            Vec::new(),
        );
        doc.apply_txn(&t).unwrap();
        id
    };

    // 1. Resize invalidates strokeGeometry.
    let r_resize = make_stroked_rect(&mut doc, &mut history, page);
    run_ops(&mut doc, &mut history, &[rsz(r_resize, 120.0, 40.0)]);
    assert!(
        doc.node(r_resize)
            .unwrap()
            .data
            .get("strokeGeometry")
            .is_none()
    );

    // 2. SetCornerRadii invalidates strokeGeometry.
    let r_radii = make_stroked_rect(&mut doc, &mut history, page);
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetCornerRadii {
            target: r_radii,
            radii: [12.0; 4],
            smoothing: None,
        }],
    );
    assert!(
        doc.node(r_radii)
            .unwrap()
            .data
            .get("strokeGeometry")
            .is_none()
    );

    // 3. Auto-Layout FILL resize invalidates strokeGeometry.
    let al_frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 240.0, 100.0],
    );
    let r_al = make_stroked_rect(&mut doc, &mut history, al_frame);
    run_ops(
        &mut doc,
        &mut history,
        &[
            common::auto_layout_op(al_frame, "HORIZONTAL", 0.0, 0.0, false),
            EditOp::SetAutoLayoutChild {
                target: r_al,
                primary_fill: Some(true),
                counter_stretch: None,
                positioning: None,
                min_size: None,
                max_size: None,
            },
        ],
    );
    assert!(doc.node(r_al).unwrap().data.get("strokeGeometry").is_none());

    // 4. SetStroke clears strokeGeometry, independent border weights, and styleIdForStrokeFill.
    let r_stroke = make_stroked_rect(&mut doc, &mut history, page);
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetStroke {
            target: r_stroke,
            hex: Some("#00FF00".into()),
            weight: Some(4.0),
            align: Some("OUTSIDE".into()),
        }],
    );
    let sd = &doc.node(r_stroke).unwrap().data;
    assert!(sd.get("strokeGeometry").is_none());
    assert_ne!(sd.flag("borderStrokeWeightsIndependent"), Some(true));
    assert!(sd.get("borderTopWeight").is_none());
    assert!(sd.get("styleIdForStrokeFill").is_none());

    // 5. SetImageFill clears styleIdForFill and SetEffects clears styleIdForEffect.
    let r_styles = make_stroked_rect(&mut doc, &mut history, page);
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetImageFill {
                target: r_styles,
                sha1_hex: "0123456789abcdef0123456789abcdef01234567".into(),
                scale_mode: "FILL".into(),
                opacity: 1.0,
            },
            EditOp::SetEffects {
                effects: None,
                target: r_styles,
                drop_shadow: None,
                blur_radius: Some(4.0),
                background_blur: false,
            },
        ],
    );
    let st = &doc.node(r_styles).unwrap().data;
    assert!(st.get("styleIdForFill").is_none());
    assert!(st.get("styleIdForEffect").is_none());

    // 6. Color-only SetStroke on already-stroked VECTOR preserves strokeGeometry; SetVectorNetwork clears it.
    let (mut vdoc, _, mut vhist) = open_doc("vector.fig");
    let vec_id = vdoc.nodes.iter().find(|n| n.kind == "VECTOR").unwrap().id;
    apply_field(
        &mut vdoc,
        vec_id,
        "strokePaints",
        Val::Arr(vec![hex_paint("#FF0000").unwrap()]),
    );
    seed_stroke_geom(&mut vdoc, vec_id, 20.0, 20.0);
    run_ops(
        &mut vdoc,
        &mut vhist,
        &[EditOp::SetStroke {
            target: vec_id,
            hex: Some("#0000FF".into()),
            weight: None,
            align: None,
        }],
    );
    assert!(
        vdoc.node(vec_id)
            .unwrap()
            .data
            .get("strokeGeometry")
            .is_some()
    );
    run_ops(
        &mut vdoc,
        &mut vhist,
        &[EditOp::SetVectorNetwork {
            target: vec_id,
            network: valid_triangle_network(),
        }],
    );
    assert!(
        vdoc.node(vec_id)
            .unwrap()
            .data
            .get("strokeGeometry")
            .is_none()
    );
}

#[test]
fn derived_cache_invalidation_covers_text_patch_raw_hidden_stroke_and_bind_style() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    // 1. Text ops and direct helpers invalidate both derivedTextData and strokeGeometry.
    let text_id = run_ops(
        &mut doc,
        &mut history,
        &[text_op(page, 10.0, 10.0, "Hello world")],
    )[0];
    let seed_text_caches = |doc: &mut Document| {
        seed_stroke_geom(doc, text_id, 80.0, 24.0);
        apply_field(
            doc,
            text_id,
            "derivedTextData",
            Val::Obj(Obj::from([("glyphs", Val::Arr(Vec::new()))])),
        );
    };
    for op in [
        EditOp::SetText {
            target: text_id,
            characters: "Updated text".into(),
        },
        EditOp::SpliceText {
            target: text_id,
            utf16_start: 0,
            utf16_delete_len: 7,
            insert: "Spliced".into(),
        },
        EditOp::StyleTextRange {
            target: text_id,
            utf16_start: 0,
            utf16_end: 5,
            style: TextStyleRunPatch {
                font_size: Some(24.0),
                ..Default::default()
            },
        },
        EditOp::SetTypography {
            extra: Default::default(),
            target: text_id,
            font_family: None,
            font_style: Some("Bold".into()),
            font_size: Some(28.0),
            align_horizontal: None,
            auto_resize: None,
        },
    ] {
        seed_text_caches(&mut doc);
        run_ops(&mut doc, &mut history, &[op]);
        let d = &doc.node(text_id).unwrap().data;
        assert!(d.get("derivedTextData").is_none());
        assert!(d.get("strokeGeometry").is_none());
    }
    seed_text_caches(&mut doc);
    let mut direct_txn = Txn::new("direct set_text_plain");
    set_text_plain(&doc, &mut direct_txn, text_id, "Direct").unwrap();
    doc.apply_txn(&direct_txn).unwrap();
    assert!(
        doc.node(text_id)
            .unwrap()
            .data
            .get("strokeGeometry")
            .is_none()
    );

    seed_text_caches(&mut doc);
    let mut direct_commit = Txn::new("direct commit_text_data");
    commit_text_data(
        &doc,
        &mut direct_commit,
        text_id,
        Val::Obj(Obj::from([("characters", Val::Str("Committed".into()))])),
    )
    .unwrap();
    doc.apply_txn(&direct_commit).unwrap();
    assert!(
        doc.node(text_id)
            .unwrap()
            .data
            .get("strokeGeometry")
            .is_none()
    );

    // 1b. TEXT_LAYOUT_INPUTS decoration fields on PatchRaw invalidate derivedTextData.
    let (mut sdoc, spage, mut shist) = open_doc_with_new_page("shaders.fig", "Deco");
    let deco_text = run_ops(
        &mut sdoc,
        &mut shist,
        &[text_op(spage, 0.0, 0.0, "Underline")],
    )[0];
    let deco_blob = {
        let idx = sdoc.blobs.len();
        let mut t = Txn::new("add path blob");
        t.add_blobs
            .push(encode_path_commands(&rounded_rect_commands(
                40.0, 14.0, [0.0; 4], 0.0,
            )));
        sdoc.apply_txn(&t).unwrap();
        idx
    };
    let derived_with_deco = Val::Obj(Obj::from([
        (
            "glyphs",
            Val::Arr(vec![Val::Obj(Obj::from([
                ("commandsBlob", Val::Int(deco_blob as i64)),
                ("fontSize", Val::Float(14.0)),
                (
                    "position",
                    Val::Obj(Obj::from([("x", Val::Float(0.0)), ("y", Val::Float(14.0))])),
                ),
            ]))]),
        ),
        (
            "decorations",
            Val::Arr(vec![Val::Obj(Obj::from([(
                "rects",
                Val::Arr(vec![Val::Obj(Obj::from([
                    ("x", Val::Float(0.0)),
                    ("y", Val::Float(16.0)),
                    ("w", Val::Float(40.0)),
                    ("h", Val::Float(2.0)),
                ]))]),
            )]))]),
        ),
    ]));
    for (field, value) in [
        (
            "textDecorationThickness",
            serde_json::json!({ "value": 3.0, "units": "PIXELS" }),
        ),
        (
            "textUnderlineOffset",
            serde_json::json!({ "value": 4.0, "units": "PIXELS" }),
        ),
        ("textDecorationStyle", serde_json::json!("WAVY")),
        ("textDecorationSkipInk", serde_json::json!(false)),
    ] {
        apply_field(
            &mut sdoc,
            deco_text,
            "derivedTextData",
            derived_with_deco.clone(),
        );
        run_ops(
            &mut sdoc,
            &mut shist,
            &[raw_op(deco_text, serde_json::json!({ field: value }))],
        );
        assert!(
            sdoc.node(deco_text)
                .unwrap()
                .data
                .get("derivedTextData")
                .is_none(),
            "PatchRaw setting {field} left stale derivedTextData"
        );
    }

    // 2. PatchRaw across stroke/shape fields clears strokeGeometry and refreshes fillGeometry,
    //    while explicit strokeGeometry in PatchRaw is preserved.
    let rect_id = run_ops(
        &mut doc,
        &mut history,
        &[rect_op(page, 10.0, 80.0, 60.0, 40.0)],
    )[0];
    for patch_json in [
        serde_json::json!({ "dashPattern": [6.0, 4.0] }),
        serde_json::json!({ "strokeCap": "ROUND" }),
        serde_json::json!({ "strokeJoin": "BEVEL" }),
        serde_json::json!({ "strokeWeight": 6.0 }),
        serde_json::json!({ "strokeAlign": "OUTSIDE" }),
        serde_json::json!({ "borderStrokeWeightsIndependent": true, "borderTopWeight": 5.0 }),
        serde_json::json!({ "cornerRadius": 10.0 }),
        serde_json::json!({ "size": { "x": 110.0, "y": 50.0 } }),
    ] {
        seed_stroke_geom(&mut doc, rect_id, 60.0, 40.0);
        run_ops(&mut doc, &mut history, &[raw_op(rect_id, patch_json)]);
        assert!(
            doc.node(rect_id)
                .unwrap()
                .data
                .get("strokeGeometry")
                .is_none()
        );
    }
    let (_, _, max_x, max_y) =
        cmds_bbox(&decode_path_commands(&doc.blobs[first_fill_blob(&doc, rect_id)]).unwrap());
    assert!((max_x - 110.0).abs() < 1e-2 && (max_y - 50.0).abs() < 1e-2);

    let explicit_blob = doc.blobs.len() - 1;
    run_ops(
        &mut doc,
        &mut history,
        &[raw_op(
            rect_id,
            serde_json::json!({
                "strokeWeight": 3.0,
                "strokeGeometry": [{ "windingRule": "ODD", "commandsBlob": explicit_blob, "styleID": 0 }]
            }),
        )],
    );
    assert!(
        doc.node(rect_id)
            .unwrap()
            .data
            .get("strokeGeometry")
            .is_some()
    );

    let shapes = run_ops(
        &mut doc,
        &mut history,
        &[
            shape_op("ELLIPSE", page, 0.0, 0.0, 80.0, 80.0),
            EditOp::CreateShape {
                id: None,
                kind: "STAR".into(),
                parent: page,
                name: None,
                x: 100.0,
                y: 0.0,
                width: 80.0,
                height: 80.0,
                corner_radius: 0.0,
                fill_hex: Some("#00AA00".into()),
                count: Some(5),
                star_inner_scale: Some(0.5),
            },
        ],
    );
    let (ellipse_id, star_id) = (shapes[0], shapes[1]);
    seed_stroke_geom(&mut doc, ellipse_id, 80.0, 80.0);
    seed_stroke_geom(&mut doc, star_id, 80.0, 80.0);
    run_ops(
        &mut doc,
        &mut history,
        &[
            raw_op(
                ellipse_id,
                serde_json::json!({
                    "arcData": { "startingAngle": 0.0, "endingAngle": std::f64::consts::TAU, "innerRadius": 0.5 }
                }),
            ),
            raw_op(
                star_id,
                serde_json::json!({ "count": 7, "starInnerScale": 0.3 }),
            ),
        ],
    );
    assert!(
        doc.node(ellipse_id)
            .unwrap()
            .data
            .get("strokeGeometry")
            .is_none()
    );
    assert!(
        doc.node(star_id)
            .unwrap()
            .data
            .get("strokeGeometry")
            .is_none()
    );
    let e_closes = decode_path_commands(&doc.blobs[first_fill_blob(&doc, ellipse_id)])
        .unwrap()
        .iter()
        .filter(|c| matches!(c, PathCmd::Close))
        .count();
    assert_eq!(e_closes, 2);

    // 3. Color-only SetStroke over hidden or zero-opacity stroke paint clears strokeGeometry.
    for (field, val) in [("visible", Val::Bool(false)), ("opacity", Val::Float(0.0))] {
        let mut p = hex_paint("#FF0000").unwrap().into_owned();
        p.set(field, val);
        apply_field(&mut doc, rect_id, "strokePaints", Val::Arr(vec![p]));
        seed_stroke_geom(&mut doc, rect_id, 20.0, 20.0);
        run_ops(
            &mut doc,
            &mut history,
            &[EditOp::SetStroke {
                target: rect_id,
                hex: Some("#00FF00".into()),
                weight: None,
                align: None,
            }],
        );
        assert!(
            doc.node(rect_id)
                .unwrap()
                .data
                .get("strokeGeometry")
                .is_none()
        );
    }

    // 4. BindStyle(stroke) on unstroked bordersTakeSpace=true frame clears strokeGeometry AND
    //    re-solves Auto-Layout (50 -> 62); direct bind_style also clears; stroked VECTOR preserves.
    let style_id = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateFillStyle {
            name: "Border Style".into(),
            hex: "#224488".into(),
        }],
    )[0];
    let frame_id = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 200.0, 100.0, 60.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            al_hug(frame_id, 0.0, Some(0.0)),
            rect_op(frame_id, 0.0, 0.0, 50.0, 30.0),
        ],
    );
    let mut t = Txn::new("enable bordersTakeSpace");
    t.modify(
        frame_id,
        Obj::from([
            ("bordersTakeSpace", Val::Bool(true)),
            ("strokeWeight", Val::Float(6.0)),
            ("strokeAlign", Val::Enum(intern("INSIDE"))),
            ("strokePaints", Val::Arr(Vec::new())),
        ]),
        Vec::new(),
    );
    doc.apply_txn(&t).unwrap();
    seed_stroke_geom(&mut doc, frame_id, 10.0, 10.0);
    assert!((size_of(&doc, frame_id).0 - 50.0).abs() < 1e-2);

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::BindStyle {
            target: frame_id,
            slot: "stroke".into(),
            style: Some(style_id),
        }],
    );
    assert!(
        doc.node(frame_id)
            .unwrap()
            .data
            .get("strokeGeometry")
            .is_none()
    );
    assert!((size_of(&doc, frame_id).0 - 62.0).abs() < 1e-2);

    apply_field(&mut doc, rect_id, "strokePaints", Val::Arr(Vec::new()));
    seed_stroke_geom(&mut doc, rect_id, 20.0, 20.0);
    let mut bind_txn = Txn::new("direct bind_style");
    bind_style(&doc, &mut bind_txn, rect_id, "stroke", Some(style_id)).unwrap();
    doc.apply_txn(&bind_txn).unwrap();
    assert!(
        doc.node(rect_id)
            .unwrap()
            .data
            .get("strokeGeometry")
            .is_none()
    );

    let (mut vdoc, _, mut vhist) = open_doc("vector.fig");
    let vec_id = vdoc.nodes.iter().find(|n| n.kind == "VECTOR").unwrap().id;
    let vstyle = run_ops(
        &mut vdoc,
        &mut vhist,
        &[EditOp::CreateFillStyle {
            name: "Vector Stroke".into(),
            hex: "#00AA44".into(),
        }],
    )[0];
    apply_field(
        &mut vdoc,
        vec_id,
        "strokePaints",
        Val::Arr(vec![hex_paint("#FF0000").unwrap()]),
    );
    seed_stroke_geom(&mut vdoc, vec_id, 20.0, 20.0);
    run_ops(
        &mut vdoc,
        &mut vhist,
        &[EditOp::BindStyle {
            target: vec_id,
            slot: "stroke".into(),
            style: Some(vstyle),
        }],
    );
    assert!(
        vdoc.node(vec_id)
            .unwrap()
            .data
            .get("strokeGeometry")
            .is_some()
    );
}

#[test]
fn boolean_combine_preserves_holes_in_chained_booleans_donuts_and_odd_vectors() {
    let mut c = BoolCtx::new();

    // 1. Chained Union(Subtract(100x100, 40x40), side tab) keeps negative-area hole contour.
    let ids = c.run(&[
        rect_op(c.p, 0.0, 0.0, 100.0, 100.0),
        rect_op(c.p, 30.0, 30.0, 40.0, 40.0),
        rect_op(c.p, 90.0, 35.0, 40.0, 30.0),
    ]);
    let hollow = c.run(&[comb(BooleanOp::Subtract, ids[0], ids[1])])[0];
    let chained = c.run(&[comb(BooleanOp::Union, hollow, ids[2])])[0];
    let areas = contour_signed_areas(&decode_path_commands(&c.d.blobs[c.blob(chained)]).unwrap());
    assert!(areas.iter().any(|&a| a > 5000.0) && areas.iter().any(|&a| a < -1000.0));

    // 2. Donut ELLIPSE (innerRadius=0.5) unioned with overlapping tab keeps inner hole.
    let d_ids = c.run(&[
        shape_op("ELLIPSE", c.p, 200.0, 0.0, 100.0, 100.0),
        rect_op(c.p, 290.0, 35.0, 40.0, 30.0),
    ]);
    c.run(&[raw_op(
        d_ids[0],
        serde_json::json!({
            "arcData": { "startingAngle": 0.0, "endingAngle": std::f64::consts::TAU, "innerRadius": 0.5 }
        }),
    )]);
    let donut_union = c.run(&[comb(BooleanOp::Union, d_ids[0], d_ids[1])])[0];
    let d_areas =
        contour_signed_areas(&decode_path_commands(&c.d.blobs[c.blob(donut_union)]).unwrap());
    assert!(d_areas.iter().any(|&a| a > 5000.0) && d_areas.iter().any(|&a| a < -1500.0));

    // 3. ODD-wound holed VECTOR with normalizedSize=(10,10) vs size=(100,100) and no fillGeometry.
    let (mut vdoc, _, mut vhist) = open_doc("vector.fig");
    let vec_id = vdoc.nodes.iter().find(|n| n.kind == "VECTOR").unwrap().id;
    let vpage = vdoc.page_of(vec_id).expect("page");
    let odd_donut_net = VectorNetwork {
        vertices: vec![
            v(0.0, 0.0),
            v(10.0, 0.0),
            v(10.0, 10.0),
            v(0.0, 10.0),
            v(3.0, 3.0),
            v(7.0, 3.0),
            v(7.0, 7.0),
            v(3.0, 7.0),
        ],
        segments: vec![
            seg(0, 1),
            seg(1, 2),
            seg(2, 3),
            seg(3, 0),
            seg(4, 5),
            seg(5, 6),
            seg(6, 7),
            seg(7, 4),
        ],
        regions: vec![VectorRegion {
            winding_nonzero: false,
            style_id: 0,
            loops: vec![vec![0, 1, 2, 3], vec![4, 5, 6, 7]],
        }],
    };
    run_ops(
        &mut vdoc,
        &mut vhist,
        &[EditOp::SetVectorNetwork {
            target: vec_id,
            network: odd_donut_net,
        }],
    );
    let mut vt = Txn::new("setup normalizedSize fallback vector");
    vt.modify(
        vec_id,
        Obj::from([
            (
                "parentIndex",
                Val::Obj(Obj::from([
                    ("guid", vpage.to_val()),
                    ("position", Val::Str("~".into())),
                ])),
            ),
            (
                "transform",
                Val::Obj(Obj::from([
                    ("m00", Val::Float(1.0)),
                    ("m01", Val::Float(0.0)),
                    ("m02", Val::Float(0.0)),
                    ("m10", Val::Float(0.0)),
                    ("m11", Val::Float(1.0)),
                    ("m12", Val::Float(0.0)),
                ])),
            ),
            (
                "size",
                Val::Obj(Obj::from([
                    ("x", Val::Float(100.0)),
                    ("y", Val::Float(100.0)),
                ])),
            ),
        ]),
        vec!["fillGeometry".into()],
    );
    vdoc.apply_txn(&vt).unwrap();
    let vtab = run_ops(
        &mut vdoc,
        &mut vhist,
        &[rect_op(vpage, 90.0, 35.0, 30.0, 30.0)],
    )[0];
    let vbool = run_ops(
        &mut vdoc,
        &mut vhist,
        &[comb(BooleanOp::Union, vec_id, vtab)],
    )[0];
    let (vw, vh) = size_of(&vdoc, vbool);
    assert!((vw - 120.0).abs() < 1.0 && (vh - 100.0).abs() < 1.0);
    let v_areas = contour_signed_areas(
        &decode_path_commands(&vdoc.blobs[first_fill_blob(&vdoc, vbool)]).unwrap(),
    );
    assert!(v_areas.iter().any(|&a| a > 5000.0) && v_areas.iter().any(|&a| a < -1500.0));
}

#[test]
fn boolean_operand_edits_recompute_geometry_bounds_rebasing_nested_and_undo() {
    let mut c = BoolCtx::new();
    let (bid, a, b) = c.union_pair(c.p);
    c.seed(bid, "strokeGeometry", 70.0, 50.0);
    let (bytes0, blob0) = (c.d.to_bytes().unwrap(), c.blob(bid));

    // 1. Move operand -> fresh blob, updated size, cleared stale strokeGeometry, exact undo/redo.
    c.run(&[mv(b, 400.0, 400.0)]);
    assert_ne!(blob0, c.blob(bid), "fillGeometry commandsBlob stayed stale");
    assert!((c.sz(bid).0 - 450.0).abs() < 1.0 && (c.sz(bid).1 - 450.0).abs() < 1.0);
    assert!(c.d.node(bid).unwrap().data.get("strokeGeometry").is_none());
    let bytes1 = c.d.to_bytes().unwrap();
    c.h.undo(&mut c.d).unwrap();
    assert_eq!(c.d.to_bytes().unwrap(), bytes0);
    c.h.redo(&mut c.d).unwrap();
    assert_eq!(c.d.to_bytes().unwrap(), bytes1);

    // 2. Rotated rebase into negative local coords keeps untouched & hidden siblings fixed.
    let hid = c.run(&[rect_op(bid, 10.0, 15.0, 20.0, 20.0)])[0];
    c.run(&[
        set_vis(hid, false),
        mv(b, 20.0, 0.0),
        EditOp::Rotate {
            pivot: Default::default(),
            target: bid,
            degrees: 90.0,
        },
    ]);
    let world = |d: &Document, id: Guid| -> (f64, f64) {
        let m = |n: &Val| -> [f64; 6] {
            let t = n.get("transform").unwrap();
            ["m00", "m01", "m02", "m10", "m11", "m12"].map(|k| f64::from(t.num(k).unwrap_or(0.0)))
        };
        let (pb, pc) = (m(&d.node(bid).unwrap().data), m(&d.node(id).unwrap().data));
        (
            pb[0] * pc[2] + pb[1] * pc[5] + pb[2],
            pb[3] * pc[2] + pb[4] * pc[5] + pb[5],
        )
    };
    let (aw0, hw0) = (world(&c.d, a), world(&c.d, hid));
    c.run(&[mv(b, -30.0, -10.0)]);
    let (aw1, hw1) = (world(&c.d, a), world(&c.d, hid));
    assert!((aw0.0 - aw1.0).abs() < 1e-3 && (aw0.1 - aw1.1).abs() < 1e-3);
    assert!((hw0.0 - hw1.0).abs() < 1e-3 && (hw0.1 - hw1.1).abs() < 1e-3);

    // 3. Nested ancestry, Resize, PatchRaw(booleanOperation), empty INTERSECT, GROUP, Delete, paste.
    let mut c2 = BoolCtx::new();
    let (inner, ia, ib) = c2.union_pair(c2.p);
    let sib = c2.run(&[rect_op(c2.p, 0.0, 80.0, 40.0, 40.0)])[0];
    let outer = c2.run(&[comb(BooleanOp::Union, inner, sib)])[0];
    c2.run(&[rsz(ib, 120.0, 50.0)]);
    assert!((c2.sz(inner).0 - 140.0).abs() < 1.0 && (c2.sz(outer).0 - 140.0).abs() < 1.0);

    let to_inter = raw_op(
        inner,
        serde_json::json!({ "booleanOperation": "INTERSECT" }),
    );
    c2.run(&[to_inter, mv(ib, 300.0, 0.0)]);
    assert_eq!(c2.sz(inner), (0.0, 0.0));
    assert!(
        c2.d.node(inner)
            .unwrap()
            .data
            .get("fillGeometry")
            .unwrap()
            .items()
            .is_empty()
    );

    let grp = c2.run(&[shape_op("GROUP", inner, 0.0, 0.0, 10.0, 10.0)])[0];
    let gc = c2.run(&[rect_op(grp, 0.0, 0.0, 60.0, 30.0)])[0];
    let to_u = raw_op(inner, serde_json::json!({ "booleanOperation": "UNION" }));
    c2.run(&[
        to_u,
        EditOp::DeleteNode { target: ia },
        EditOp::DeleteNode { target: ib },
    ]);
    assert!((c2.sz(inner).0 - 60.0).abs() < 1.0);
    c2.run(&[rsz(gc, 90.0, 30.0)]);
    assert!((c2.sz(inner).0 - 90.0).abs() < 1.0);

    let src = c2.run(&[rect_op(c2.p, 0.0, 0.0, 20.0, 20.0)])[0];
    let html =
        figstudio_fig::clipboard::encode_clipboard_html(&c2.d, &[src], 0, Some("p"), None).unwrap();
    figstudio_fig::edit::execute_paste_html(&mut c2.d, &mut c2.h, &html, inner, (200.0, 0.0))
        .unwrap();
    assert!((c2.sz(inner).0 - 220.0).abs() < 1.0);
}

#[test]
fn boolean_sequential_batch_ops_observe_recomputed_state() {
    // 1. [Move(b, 400, 400), DuplicateNode(bool_id)] clones fresh fillGeometry and size.
    let mut c = BoolCtx::new();
    let (bid, _, b) = c.union_pair(c.p);
    let copy = c.run(&[
        mv(b, 400.0, 400.0),
        EditOp::DuplicateNode {
            target: bid,
            dx: 20.0,
            dy: 20.0,
        },
    ])[0];
    assert!((c.sz(copy).0 - 450.0).abs() < 1.0 && (c.sz(copy).1 - 450.0).abs() < 1.0);
    let (_, _, mx, my) = cmds_bbox(&decode_path_commands(&c.d.blobs[c.blob(copy)]).unwrap());
    assert!((mx - 450.0).abs() < 1.0 && (my - 450.0).abs() < 1.0);

    // 2. [Move(b, -50, 0), Rotate(bool_id, 90)] matches separate calls (origin at (-50, 0)).
    let (mut c1, mut c2) = (BoolCtx::new(), BoolCtx::new());
    let ((b1, _, x1), (b2, _, x2)) = (c1.union_pair(c1.p), c2.union_pair(c2.p));
    c1.run(&[
        mv(x1, -50.0, 0.0),
        EditOp::Rotate {
            pivot: Default::default(),
            target: b1,
            degrees: 90.0,
        },
    ]);
    c2.run(&[mv(x2, -50.0, 0.0)]);
    c2.run(&[EditOp::Rotate {
        pivot: Default::default(),
        target: b2,
        degrees: 90.0,
    }]);
    let (p1, p2) = (c1.pos(b1), c2.pos(b2));
    assert!((p1.0 - p2.0).abs() < 1e-3 && (p1.1 - p2.1).abs() < 1e-3);
    assert!((p1.0 + 50.0).abs() < 1e-3 && p1.1.abs() < 1e-3);

    // 3. [Move(b, -50, 0), Move(bool_id, 100, 0)] & [Move(b, -50, 0), BooleanCombine].
    let mut c3 = BoolCtx::new();
    let (b3, _, x3) = c3.union_pair(c3.p);
    c3.run(&[mv(x3, -50.0, 0.0), mv(b3, 100.0, 0.0)]);
    assert!((c3.pos(b3).0 - 100.0).abs() < 1e-3);

    let mut c4 = BoolCtx::new();
    let (b4, _, x4) = c4.union_pair(c4.p);
    let sib = c4.run(&[rect_op(c4.p, 60.0, 0.0, 40.0, 50.0)])[0];
    let outer = c4.run(&[mv(x4, -50.0, 0.0), comb(BooleanOp::Union, b4, sib)])[0];
    assert!((c4.sz(outer).0 - 150.0).abs() < 1.0);
}

#[test]
fn boolean_autolayout_vector_resize_and_creation_compatibility() {
    // 1. Enclosing HUG Auto-Layout + inner Auto-Layout operand feedback loop.
    let mut c = BoolCtx::new();
    let outer = c.run(&[shape_op("FRAME", c.p, 0.0, 0.0, 100.0, 100.0)])[0];
    c.run(&[al_hug(outer, 10.0, Some(10.0))]);
    let inner_f = c.run(&[shape_op("FRAME", outer, 0.0, 0.0, 20.0, 20.0)])[0];
    let sib_r = c.run(&[rect_op(outer, 0.0, 0.0, 20.0, 20.0)])[0];
    let bid = c.run(&[comb(BooleanOp::Union, inner_f, sib_r)])[0];
    let after = c.run(&[rect_op(outer, 0.0, 0.0, 30.0, 20.0)])[0];
    c.run(&[al_hug(inner_f, 30.0, None)]);
    assert!((c.sz(bid).0 - 60.0).abs() < 1.0 && (c.sz(outer).0 - 120.0).abs() < 1.0);
    assert!((c.pos(bid).0 - 10.0).abs() < 1.0 && (c.pos(after).0 - 80.0).abs() < 1.0);

    // 2. Explicit SetAutoLayoutChild(primary_fill=true) on boolean rejects atomically.
    c.atomic_err(
        &[EditOp::SetAutoLayoutChild {
            target: bid,
            primary_fill: Some(true),
            counter_stretch: None,
            positioning: None,
            min_size: None,
            max_size: None,
        }],
        "BOOLEAN_OPERATION",
    );

    // 3. VECTOR resize: rescalable updates scaled boolean; prebaked-only rejects atomically.
    let mut vc = BoolCtx {
        d: Document::open(fixture("vector.fig")).unwrap(),
        h: History::new(20),
        p: Guid(0, 0),
    };
    vc.p = vc.d.pages[0];
    let vid = vc.d.nodes.iter().find(|n| n.kind == "VECTOR").unwrap().id;
    vc.run(&[
        EditOp::Reparent {
            keep_position: false,
            target: vid,
            new_parent: vc.p,
            index: None,
        },
        mv(vid, 0.0, 0.0),
        EditOp::SetVectorNetwork {
            target: vid,
            network: valid_triangle_network(),
        },
    ]);
    let vr = vc.run(&[rect_op(vc.p, 0.0, 0.0, 20.0, 20.0)])[0];
    let vbool = vc.run(&[comb(BooleanOp::Union, vid, vr)])[0];
    assert!((vc.sz(vbool).0 - 60.0).abs() < 1.0);
    vc.run(&[rsz(vid, 180.0, 50.0)]);
    assert!((vc.sz(vbool).0 - 180.0).abs() < 1.0);
    let mut vt = Txn::new("prebaked-only");
    vt.unset_field(vid, "vectorData");
    vc.d.apply_txn(&vt).unwrap();
    vc.seed(vid, "fillGeometry", 180.0, 50.0);
    vc.atomic_err(&[rsz(vid, 300.0, 50.0)], "VECTOR");

    // 4. BooleanCombine operand compatibility: non-empty FRAME rejects without reparenting;
    //    INSTANCE w/ fillGeometry, empty SECTION, LINE, and empty SYMBOL succeed + Move.
    let mut cc = BoolCtx::new();
    let master = cc.run(&[shape_op("FRAME", cc.p, 0.0, 0.0, 40.0, 40.0)])[0];
    cc.run(&[EditOp::CreateComponent { frame: master }]);
    let inst = cc.run(&[EditOp::InstantiateComponent {
        symbol: master,
        parent: cc.p,
        x: 0.0,
        y: 0.0,
    }])[0];
    cc.seed(inst, "fillGeometry", 40.0, 40.0);
    let nef = cc.run(&[shape_op("FRAME", cc.p, 0.0, 0.0, 40.0, 40.0)])[0];
    cc.run(&[rect_op(nef, 5.0, 5.0, 10.0, 10.0)]);
    let nef_peer = cc.run(&[rect_op(cc.p, 10.0, 0.0, 40.0, 40.0)])[0];
    cc.atomic_err(&[comb(BooleanOp::Union, nef, nef_peer)], "children");
    assert_eq!(cc.d.node(nef).unwrap().parent, Some(cc.p));
    assert_eq!(cc.d.node(nef_peer).unwrap().parent, Some(cc.p));
    let sec = cc.run(&[shape_op("SECTION", cc.p, 0.0, 0.0, 40.0, 40.0)])[0];
    let line = cc.run(&[shape_op("LINE", cc.p, 0.0, 0.0, 40.0, 0.0)])[0];
    let sym = cc.run(&[shape_op("FRAME", cc.p, 0.0, 0.0, 40.0, 40.0)])[0];
    cc.run(&[EditOp::CreateComponent { frame: sym }]);
    for op_node in [inst, sec, line, sym] {
        let p = cc.run(&[rect_op(cc.p, 10.0, 0.0, 40.0, 40.0)])[0];
        cc.run(&[comb(BooleanOp::Union, op_node, p)]);
        cc.run(&[mv(p, 15.0, 0.0)]);
    }

    // 5. Hidden operand parity between creation and post-Move recompute (Union & Subtract).
    let vis_a = cc.run(&[rect_op(cc.p, 0.0, 100.0, 20.0, 20.0)])[0];
    let hid_b = cc.run(&[rect_op(cc.p, 100.0, 100.0, 20.0, 20.0)])[0];
    cc.run(&[set_vis(hid_b, false)]);
    let bool_u = cc.run(&[comb(BooleanOp::Union, vis_a, hid_b)])[0];
    assert!((cc.sz(bool_u).0 - 20.0).abs() < 1e-3);
    cc.run(&[EditOp::Move {
        target: vis_a,
        x: 1.0,
        y: 0.0,
        relative: true,
    }]);
    assert!((cc.sz(bool_u).0 - 20.0).abs() < 1e-3);

    let hid_a = cc.run(&[rect_op(cc.p, 0.0, 150.0, 20.0, 20.0)])[0];
    let vis_b = cc.run(&[rect_op(cc.p, 50.0, 150.0, 20.0, 20.0)])[0];
    cc.run(&[set_vis(hid_a, false)]);
    let bool_s = cc.run(&[comb(BooleanOp::Subtract, hid_a, vis_b)])[0];
    let before_s = cc.sz(bool_s);
    assert!(
        (cc.pos(bool_s).0 - 50.0).abs() < 1e-3,
        "Subtract(hidden, visible) must sit at visible operand x=50, got {:?}",
        cc.pos(bool_s)
    );
    cc.run(&[EditOp::Move {
        target: vis_b,
        x: 1.0,
        y: 0.0,
        relative: true,
    }]);
    let after_s = cc.sz(bool_s);
    assert!((before_s.0 - after_s.0).abs() < 1e-3 && (before_s.0 - 20.0).abs() < 1e-3);
    assert!(
        (cc.pos(bool_s).0 - 51.0).abs() < 1e-3,
        "Subtract(hidden, visible) must track moved visible operand x=51, got {:?}",
        cc.pos(bool_s)
    );
}

#[test]
fn boolean_unsupported_edits_fail_closed_atomically_and_preserve_noops() {
    let mut c = BoolCtx::new();
    let (bid, a, b) = c.union_pair(c.p);

    // 1. Direct Resize & PatchRaw(type=BOOLEAN_OPERATION, size) fail closed atomically.
    c.atomic_err(&[rsz(bid, 200.0, 200.0)], "resize BOOLEAN_OPERATION");
    let raw_sz = raw_op(
        a,
        serde_json::json!({ "type": "BOOLEAN_OPERATION", "size": { "x": 99.0, "y": 99.0 } }),
    );
    c.atomic_err(&[raw_sz], "resize BOOLEAN_OPERATION");

    // 2. Residual corner radius with independent=false succeeds; real non-zero radius fails closed.
    let mut t = Txn::new("residual corner radius");
    t.modify(
        bid,
        Obj::from([
            ("cornerRadius", Val::Float(0.0)),
            ("rectangleCornerRadiiIndependent", Val::Bool(false)),
            ("rectangleTopLeftCornerRadius", Val::Float(8.0)),
        ]),
        Vec::new(),
    );
    c.d.apply_txn(&t).unwrap();
    c.run(&[mv(b, 30.0, 0.0)]);
    c.atomic_err(
        &[EditOp::SetCornerRadii {
            target: bid,
            radii: [8.0, 0.0, 0.0, 0.0],
            smoothing: None,
        }],
        "corner radius",
    );

    // 3. Stroked boolean: visible operand edit (even into empty INTERSECT) fails closed;
    //    metadata/paint, hidden operand, and DeleteNode(bool) succeed without allocating blobs.
    let mut sc = BoolCtx::new();
    let (sbool, sa, sb) = sc.union_pair(sc.p);
    let shid = sc.run(&[rect_op(sbool, 0.0, 0.0, 10.0, 10.0)])[0];
    sc.run(&[set_vis(shid, false)]);
    let mut st = Txn::new("stroke boolean");
    st.modify(
        sbool,
        Obj::from([
            (
                "strokePaints",
                Val::Arr(vec![hex_paint("#0000FF").unwrap()]),
            ),
            ("booleanOperation", Val::Enum(intern("INTERSECT"))),
        ]),
        Vec::new(),
    );
    sc.d.apply_txn(&st).unwrap();
    sc.atomic_err(&[mv(sb, 500.0, 0.0)], "stroked BOOLEAN_OPERATION");
    let blobs0 = sc.d.blobs.len();
    sc.run(&[
        EditOp::Rename {
            target: sa,
            name: "R".into(),
        },
        EditOp::SetSolidFill {
            target: sa,
            hex: Some("#00FF00".into()),
        },
        mv(shid, 200.0, 200.0),
    ]);
    assert_eq!(sc.d.blobs.len(), blobs0);
    sc.run(&[EditOp::DeleteNode { target: sbool }]);
    assert!(sc.d.node(sbool).is_none());

    // 4. Unsupported TEXT operand fails closed; empty ops & dry_run preserve exact state.
    let txt = c.run(&[text_op(c.p, 0.0, 0.0, "Hi")])[0];
    c.atomic_err(
        &[EditOp::Reparent {
            keep_position: false,
            target: txt,
            new_parent: bid,
            index: None,
        }],
        "TEXT",
    );

    let (snap, rev) = (c.d.to_bytes().unwrap(), c.d.revision);
    let empty_rep = execute_edit_ops(&mut c.d, &mut c.h, &[], None, None, false)
        .unwrap()
        .0;
    assert_eq!(empty_rep.revision, rev);
    let dry = execute_edit_ops(&mut c.d, &mut c.h, &[mv(b, 120.0, 0.0)], None, None, true)
        .unwrap()
        .0;
    assert!(!dry.applied && dry.touched_nodes.contains(&bid));
    assert_eq!(c.d.to_bytes().unwrap(), snap);
}

#[test]
fn instance_derived_geometry_contract_across_edits_autolayout_and_explicit_patches() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let (master, _, inst) = component_with_instance(&mut doc, &mut history);

    let seed_geom = |doc: &mut Document, id: Guid| -> usize {
        let blob = seed_path_field(doc, id, "fillGeometry", 80.0, 40.0, false);
        apply_field(
            doc,
            id,
            "strokeGeometry",
            Val::Arr(vec![make_path_entry(blob, true)]),
        );
        blob
    };

    // Non-shape fill edit preserves pre-baked INSTANCE fillGeometry.
    seed_geom(&mut doc, inst);
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetSolidFill {
            target: inst,
            hex: Some("#00FF00".into()),
        }],
    );
    assert!(doc.node(inst).unwrap().data.get("fillGeometry").is_some());

    // Manual Resize & SetCornerRadii drop stale fillGeometry and strokeGeometry.
    run_ops(&mut doc, &mut history, &[rsz(inst, 140.0, 40.0)]);
    assert!(doc.node(inst).unwrap().data.get("fillGeometry").is_none());
    assert!(doc.node(inst).unwrap().data.get("strokeGeometry").is_none());

    seed_geom(&mut doc, inst);
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetCornerRadii {
            target: inst,
            radii: [12.0, 8.0, 12.0, 8.0],
            smoothing: None,
        }],
    );
    assert!(doc.node(inst).unwrap().data.get("fillGeometry").is_none());
    assert!(doc.node(inst).unwrap().data.get("strokeGeometry").is_none());

    // PatchRaw changing size/cornerRadius drops stale fillGeometry unless explicitly provided.
    seed_geom(&mut doc, inst);
    run_ops(
        &mut doc,
        &mut history,
        &[raw_op(
            inst,
            serde_json::json!({ "size": { "x": 160.0, "y": 50.0 }, "cornerRadius": 6.0 }),
        )],
    );
    assert!(doc.node(inst).unwrap().data.get("fillGeometry").is_none());

    let seeded_blob = seed_geom(&mut doc, inst);
    run_ops(
        &mut doc,
        &mut history,
        &[raw_op(
            inst,
            serde_json::json!({
                "size": { "x": 200.0, "y": 60.0 },
                "cornerRadius": 20.0,
                "fillGeometry": [{ "windingRule": "NONZERO", "commandsBlob": seeded_blob, "styleID": 0 }],
                "strokeGeometry": [{ "windingRule": "ODD", "commandsBlob": seeded_blob, "styleID": 0 }],
            }),
        )],
    );
    let data = &doc.node(inst).unwrap().data;
    assert_eq!(
        data.get("fillGeometry").unwrap().items()[0]
            .get("commandsBlob")
            .and_then(Val::as_u32),
        Some(seeded_blob as u32)
    );
    assert_eq!(
        data.get("strokeGeometry").unwrap().items()[0]
            .get("commandsBlob")
            .and_then(Val::as_u32),
        Some(seeded_blob as u32)
    );

    // Direct apply_auto_layout_to_doc stretch also drops stale INSTANCE fillGeometry.
    let stack = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 100.0, 220.0, 60.0],
    );
    let al_inst = common::instantiate(&mut doc, &mut history, master, stack, [0.0, 0.0]);
    seed_geom(&mut doc, al_inst);
    let mut prep = Txn::new("direct autolayout setup");
    prep.set_field(stack, "stackMode", Val::Enum(intern("HORIZONTAL")));
    prep.set_field(al_inst, "stackChildPrimaryGrow", Val::Float(1.0));
    doc.apply_txn(&prep).unwrap();
    apply_auto_layout_to_doc(&mut doc, Some(stack)).unwrap();
    assert_eq!(size_of(&doc, al_inst).0, 220.0);
    assert!(
        doc.node(al_inst)
            .unwrap()
            .data
            .get("fillGeometry")
            .is_none()
    );
}

#[test]
fn rotate_preserves_scale_reflection_and_shear_and_rejects_degenerate_x_basis() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let rect = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [10.0, 20.0, 40.0, 20.0],
    );

    let set_matrix = |doc: &mut Document, id: Guid, m: [f64; 6]| {
        apply_field(
            doc,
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
    };
    let read_matrix = |doc: &Document, id: Guid| -> [f64; 6] {
        let tf = doc.node(id).unwrap().data.get("transform").unwrap();
        ["m00", "m01", "m02", "m10", "m11", "m12"].map(|k| f64::from(tf.num(k).unwrap()))
    };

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

        run_ops(
            &mut doc,
            &mut history,
            &[EditOp::Rotate {
                pivot: Default::default(),
                target: rect,
                degrees: target_deg,
            }],
        );
        let got = read_matrix(&doc, rect);
        let det1 = got[0] * got[4] - got[1] * got[3];
        let angle = got[3].atan2(got[0]).to_degrees();
        assert!((got[2] - initial[2]).abs() < 1e-4 && (got[5] - initial[5]).abs() < 1e-4);
        assert!((det1 - det0).abs() < 1e-4);
        assert!((got[0].hypot(got[3]) - col0_len).abs() < 1e-4);
        assert!((got[1].hypot(got[4]) - col1_len).abs() < 1e-4);
        assert!(((got[0] * got[1] + got[3] * got[4]) - dot0).abs() < 1e-4);
        assert!((angle - target_deg).abs() < 1e-3);
    }

    // Degenerate zero X-basis fails atomically.
    set_matrix(&mut doc, rect, [0.0, 0.0, 10.0, 0.0, 1.0, 20.0]);
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::Rotate {
            pivot: Default::default(),
            target: rect,
            degrees: 45.0,
        }],
    );
}

#[test]
fn text_edits_inside_visible_boolean_fail_closed_and_outside_drop_stale_fill_geometry() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    // Standalone TEXT outside boolean drops stale fillGeometry when text changes.
    let standalone = run_ops(&mut doc, &mut history, &[text_op(page, 0.0, 0.0, "Hi")])[0];
    seed_path_field(&mut doc, standalone, "fillGeometry", 20.0, 20.0, false);
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetText {
            target: standalone,
            characters: "Changed".into(),
        }],
    );
    assert!(
        doc.node(standalone)
            .unwrap()
            .data
            .get("fillGeometry")
            .is_none()
    );

    // Visible TEXT inside BOOLEAN_OPERATION (NONE & WIDTH_AND_HEIGHT): outline edits fail closed.
    for auto_resize in ["NONE", "WIDTH_AND_HEIGHT"] {
        let txt = run_ops(&mut doc, &mut history, &[text_op(page, 0.0, 0.0, "I")])[0];
        run_ops(
            &mut doc,
            &mut history,
            &[EditOp::SetTypography {
                extra: Default::default(),
                target: txt,
                font_family: None,
                font_style: None,
                font_size: None,
                align_horizontal: None,
                auto_resize: Some(auto_resize.into()),
            }],
        );
        seed_path_field(&mut doc, txt, "fillGeometry", 10.0, 20.0, false);
        let rect = create_shape(
            &mut doc,
            &mut history,
            "RECTANGLE",
            page,
            [30.0, 0.0, 20.0, 20.0],
        );
        run_ops(&mut doc, &mut history, &[comb(BooleanOp::Union, txt, rect)]);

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
                extra: Default::default(),
                target: txt,
                font_family: None,
                font_style: None,
                font_size: Some(48.0),
                align_horizontal: None,
                auto_resize: Some("WIDTH_AND_HEIGHT".into()),
            },
            raw_op(
                txt,
                serde_json::json!({ "textData": { "characters": "RAW" } }),
            ),
        ] {
            assert_atomic_err(&mut doc, &mut history, &[bad]);
        }

        // Metadata/fill-paint edits succeed, and hiding allows subsequent text edits.
        run_ops(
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
                set_vis(txt, false),
                EditOp::SetText {
                    target: txt,
                    characters: "HiddenEdit".into(),
                },
            ],
        );
    }
}

#[test]
fn boolean_combine_and_recompute_reject_unrepresentable_derived_coordinates_atomically() {
    let mut c = BoolCtx::new();
    let scale_x_1e20 = |target: Guid| {
        raw_op(
            target,
            serde_json::json!({
                "transform": {
                    "m00": 1e20, "m01": 0.0, "m02": 0.0,
                    "m10": 0.0,  "m11": 1.0, "m12": 0.0,
                }
            }),
        )
    };

    // 1 & 2. BooleanCombine with overflowing visible operand (with hidden or visible peer).
    let big_a = c.run(&[rect_op(c.p, 0.0, 0.0, 1e20, 10.0)])[0];
    let peer_b = c.run(&[rect_op(c.p, 0.0, 0.0, 20.0, 10.0)])[0];
    c.run(&[scale_x_1e20(big_a), set_vis(peer_b, false)]);
    assert_atomic_err(&mut c.d, &mut c.h, &[comb(BooleanOp::Union, big_a, peer_b)]);
    c.run(&[set_vis(peer_b, true)]);
    assert_atomic_err(&mut c.d, &mut c.h, &[comb(BooleanOp::Union, big_a, peer_b)]);

    // 3. Recomputing an existing BOOLEAN_OPERATION when an operand edit overflows f32.
    let norm_a = c.run(&[rect_op(c.p, 0.0, 0.0, 40.0, 20.0)])[0];
    let norm_b = c.run(&[rect_op(c.p, 10.0, 5.0, 40.0, 20.0)])[0];
    c.run(&[comb(BooleanOp::Union, norm_a, norm_b)]);
    assert_atomic_err(
        &mut c.d,
        &mut c.h,
        &[scale_x_1e20(norm_a), rsz(norm_a, 1e20, 20.0)],
    );

    // 4. Two individually finite f32 rects whose combined width (4e38) overflows f32 on rebase.
    let left_far = c.run(&[rect_op(c.p, -2e38, 0.0, 10.0, 10.0)])[0];
    let right_far = c.run(&[rect_op(c.p, 2e38, 0.0, 10.0, 10.0)])[0];
    assert_atomic_err(
        &mut c.d,
        &mut c.h,
        &[comb(BooleanOp::Union, left_far, right_far)],
    );
}
