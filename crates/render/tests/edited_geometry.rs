//! Render and hit-test regressions for edited boolean bounds, transforms, vector networks,
//! and `strokeGeometry` invalidation.

#[path = "common/edit.rs"]
mod edit_common;

use std::path::PathBuf;

use edit_common::{
    create_shape, empty_page_doc, pixel_at as pixel, render_page, render_page_rgba, run_ops,
};
use figstudio_fig::edit::geometry::{
    PathCmd, encode_path_commands, make_path_entry, rounded_rect_commands,
};
use figstudio_fig::edit::styles_vars::hex_paint;
use figstudio_fig::edit::vector_net::{
    BooleanOp, VectorNetwork, VectorRegion, VectorSegment, VectorVertex,
};
use figstudio_fig::edit::{EditOp, History, Txn};
use figstudio_fig::{Document, Guid, Obj, Val, intern};
use figstudio_render::kurbo::{Affine, Point};
use figstudio_render::{Renderer, Viewport, hit_test, node_bounds};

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

fn combine(
    doc: &mut Document,
    history: &mut History,
    operation: BooleanOp,
    a: Guid,
    b: Guid,
) -> Guid {
    run_ops(
        doc,
        history,
        &[EditOp::BooleanCombine {
            operation,
            targets: vec![a, b],
            ordered: true,
            name: None,
        }],
    )[0]
}

fn render_vp_rgba(
    doc: &Document,
    page: Guid,
    width: u16,
    height: u16,
    tx: f64,
    ty: f64,
) -> Vec<u8> {
    Renderer::new()
        .render(
            doc,
            page,
            &Viewport {
                width,
                height,
                transform: Affine::translate((tx, ty)),
                background: None,
            },
        )
        .pixmap
        .data_as_u8_slice()
        .to_vec()
}

fn seed_solid_rect_stroke_geom(doc: &mut Document, target: Guid, w: f32, h: f32, half_t: f32) {
    let shift = |cmds: &mut [PathCmd], delta: f32| {
        for c in cmds {
            if let PathCmd::MoveTo(x, y) | PathCmd::LineTo(x, y) = c {
                *x += delta;
                *y += delta;
            }
        }
    };
    let mut band = rounded_rect_commands(w + half_t * 2.0, h + half_t * 2.0, [0.0; 4], 0.0);
    shift(&mut band, -half_t);
    let mut hole = rounded_rect_commands(
        (w - half_t * 2.0).max(1.0),
        (h - half_t * 2.0).max(1.0),
        [0.0; 4],
        0.0,
    );
    shift(&mut hole, half_t);
    band.extend(hole);
    let mut t = Txn::new("seed strokeGeometry");
    let blob_idx = doc.blobs.len();
    t.add_blobs.push(encode_path_commands(&band));
    t.set_field(
        target,
        "strokeGeometry",
        Val::Arr(vec![make_path_entry(blob_idx, true)]),
    );
    doc.apply_txn(&t).unwrap();
}

#[test]
fn boolean_combine_off_origin_rotated_operands_renders_and_hits_at_actual_bounds() {
    let (mut doc, page, mut history) = empty_page_doc("Geom");

    // Operand A: 80x20 red rect at (400, 80), rotated 90 deg -> [380..400, 80..160].
    let a = create_shape(
        &mut doc,
        &mut history,
        "ROUNDED_RECTANGLE",
        page,
        [400.0, 80.0, 80.0, 20.0],
        Some("#FF0000"),
    );
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Rotate {
            pivot: Default::default(),
            target: a,
            degrees: 90.0,
        }],
    );

    // Operand B inside transparent container at (300, 100), local (70, 20) -> [370..430, 120..140].
    let frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [300.0, 100.0, 150.0, 80.0],
        None,
    );
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetSolidFill {
            target: frame,
            hex: None,
        }],
    );
    let b = create_shape(
        &mut doc,
        &mut history,
        "ROUNDED_RECTANGLE",
        frame,
        [70.0, 20.0, 60.0, 20.0],
        Some("#0000FF"),
    );
    let bool_id = combine(&mut doc, &mut history, BooleanOp::Union, a, b);

    let bounds = node_bounds(&doc, bool_id).expect("boolean bounds");
    assert!(
        (bounds.x0 - 370.0).abs() < 1.0
            && (bounds.y0 - 80.0).abs() < 1.0
            && (bounds.x1 - 430.0).abs() < 1.0
            && (bounds.y1 - 160.0).abs() < 1.0,
        "unexpected boolean bounds: {bounds:?}"
    );
    assert!(hit_test(&doc, page, Point::new(390.0, 95.0)).is_some());
    assert!(hit_test(&doc, page, Point::new(420.0, 130.0)).is_some());

    // Tight off-origin viewport [360..440, 70..170] strictly excludes (0, 0).
    let px = render_vp_rgba(&doc, page, 80, 100, -360.0, -70.0);
    assert_eq!(pixel(&px, 80, 30, 25), [255, 0, 0, 255]);
    assert_eq!(pixel(&px, 80, 60, 60), [255, 0, 0, 255]);
    assert_eq!(pixel(&px, 80, 60, 20)[3], 0);
}

#[test]
fn edited_stroke_geometry_invalidation_renders_updated_strokes() {
    let (mut doc, page, mut history) = empty_page_doc("Geom");
    let red_style = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateFillStyle {
            name: "Red Stroke Style".into(),
            hex: "#FF0000".into(),
        }],
    )[0];
    let rect_id = create_shape(
        &mut doc,
        &mut history,
        "ROUNDED_RECTANGLE",
        page,
        [20.0, 20.0, 40.0, 40.0],
        None,
    );
    let mut t = Txn::new("seed pre-baked stroked rect");
    t.modify(
        rect_id,
        Obj::from([
            ("fillPaints", Val::Arr(Vec::new())),
            (
                "strokePaints",
                Val::Arr(vec![hex_paint("#FF0000").unwrap()]),
            ),
            ("strokeWeight", Val::Float(2.0)),
            ("strokeAlign", Val::Enum(intern("INSIDE"))),
            ("borderStrokeWeightsIndependent", Val::Bool(true)),
            ("borderTopWeight", Val::Float(2.0)),
            (
                "styleIdForStrokeFill",
                Val::Obj(Obj::from([("guid", red_style.to_val())])),
            ),
        ]),
        Vec::new(),
    );
    doc.apply_txn(&t).unwrap();
    seed_solid_rect_stroke_geom(&mut doc, rect_id, 40.0, 40.0, 2.0);

    // 1. Resize to 80x40 clears stale stroke at old right edge x=59; top edge remains red.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Resize {
            target: rect_id,
            width: 80.0,
            height: 40.0,
        }],
    );
    let px1 = render_page_rgba(&doc, page, 140, 100);
    assert_eq!(pixel(&px1, 140, 59, 40)[3], 0);
    assert_eq!(pixel(&px1, 140, 40, 20), [255, 0, 0, 255]);

    // 2. SetStroke green 6px OUTSIDE overrides independent borders and red bound style.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetStroke {
            target: rect_id,
            hex: Some("#00FF00".into()),
            weight: Some(6.0),
            align: Some("OUTSIDE".into()),
        }],
    );
    let px2 = render_page_rgba(&doc, page, 140, 100);
    assert_eq!(pixel(&px2, 140, 16, 40), [0, 255, 0, 255]);
    assert_eq!(pixel(&px2, 140, 102, 40), [0, 255, 0, 255]);
    assert_eq!(pixel(&px2, 140, 22, 40)[3], 0);

    // 3. Re-seeded sharp stroke cleared by SetCornerRadii([20; 4]) at corner (20, 20).
    let mut t2 = Txn::new("reset inside stroke");
    t2.set_field(rect_id, "strokeAlign", Val::Enum(intern("INSIDE")));
    t2.set_field(rect_id, "strokeWeight", Val::Float(2.0));
    doc.apply_txn(&t2).unwrap();
    seed_solid_rect_stroke_geom(&mut doc, rect_id, 80.0, 40.0, 2.0);
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetCornerRadii {
            target: rect_id,
            radii: [20.0; 4],
            smoothing: None,
        }],
    );
    let px3 = render_page_rgba(&doc, page, 140, 100);
    assert_eq!(pixel(&px3, 140, 20, 20)[3], 0);
    assert_eq!(pixel(&px3, 140, 60, 20), [0, 255, 0, 255]);

    // 4. Stroked TEXT with stale strokeGeometry clears on SetText("").
    let (mut doc2, page2, mut hist2) = empty_page_doc("TextAndPatch");
    let text_id = run_ops(
        &mut doc2,
        &mut hist2,
        &[EditOp::CreateText {
            id: None,
            parent: page2,
            x: 10.0,
            y: 10.0,
            characters: "Old".into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 20.0,
            fill_hex: "#000000".into(),
        }],
    )[0];
    let mut tt = Txn::new("stroke text with stale strokeGeometry");
    tt.set_field(
        text_id,
        "strokePaints",
        Val::Arr(vec![hex_paint("#FF0000").unwrap()]),
    );
    let tb = doc2.blobs.len();
    tt.add_blobs
        .push(encode_path_commands(&rounded_rect_commands(
            40.0, 20.0, [0.0; 4], 0.0,
        )));
    tt.set_field(
        text_id,
        "strokeGeometry",
        Val::Arr(vec![make_path_entry(tb, false)]),
    );
    doc2.apply_txn(&tt).unwrap();
    run_ops(
        &mut doc2,
        &mut hist2,
        &[EditOp::SetText {
            target: text_id,
            characters: String::new(),
        }],
    );
    assert_eq!(
        pixel(&render_page_rgba(&doc2, page2, 80, 50), 80, 25, 20)[3],
        0
    );

    // 5. PatchRaw unsetting independent borders invalidates solid strokeGeometry to reveal dashes.
    let dash_rect = create_shape(
        &mut doc2,
        &mut hist2,
        "ROUNDED_RECTANGLE",
        page2,
        [20.0, 20.0, 80.0, 40.0],
        None,
    );
    let mut dt = Txn::new("setup dashed rect with independent borders");
    dt.modify(
        dash_rect,
        Obj::from([
            ("fillPaints", Val::Arr(Vec::new())),
            (
                "strokePaints",
                Val::Arr(vec![hex_paint("#FF0000").unwrap()]),
            ),
            ("strokeWeight", Val::Float(2.0)),
            ("strokeAlign", Val::Enum(intern("CENTER"))),
            (
                "dashPattern",
                Val::Arr(vec![Val::Float(6.0), Val::Float(6.0)]),
            ),
            ("borderStrokeWeightsIndependent", Val::Bool(true)),
            ("borderTopWeight", Val::Float(1.0)),
        ]),
        Vec::new(),
    );
    doc2.apply_txn(&dt).unwrap();
    seed_solid_rect_stroke_geom(&mut doc2, dash_rect, 80.0, 40.0, 1.0);
    run_ops(
        &mut doc2,
        &mut hist2,
        &[EditOp::PatchRaw {
            target: dash_rect,
            set: Default::default(),
            unset: vec![
                "borderStrokeWeightsIndependent".into(),
                "borderTopWeight".into(),
            ],
        }],
    );
    let px_dash = render_page_rgba(&doc2, page2, 120, 80);
    let lit = (26..94)
        .filter(|&x| pixel(&px_dash, 120, x, 20) == [255, 0, 0, 255])
        .count();
    assert!(
        lit > 15 && lit < 55,
        "expected dashed top edge, got lit={lit}/68"
    );

    // 6. SetStroke over hidden paint and BindStyle(stroke) render live 6px OUTSIDE strokes.
    let mut hidden = hex_paint("#FF0000").unwrap().into_owned();
    hidden.set("visible", Val::Bool(false));
    let mut ht = Txn::new("hidden 6px OUTSIDE stroke");
    ht.modify(
        dash_rect,
        Obj::from([
            ("strokePaints", Val::Arr(vec![hidden])),
            ("strokeWeight", Val::Float(6.0)),
            ("strokeAlign", Val::Enum(intern("OUTSIDE"))),
        ]),
        vec!["dashPattern".into()],
    );
    doc2.apply_txn(&ht).unwrap();
    seed_solid_rect_stroke_geom(&mut doc2, dash_rect, 80.0, 40.0, 1.0);
    run_ops(
        &mut doc2,
        &mut hist2,
        &[EditOp::SetStroke {
            target: dash_rect,
            hex: Some("#00FF00".into()),
            weight: None,
            align: None,
        }],
    );
    assert_eq!(
        pixel(&render_page_rgba(&doc2, page2, 120, 80), 120, 16, 40),
        [0, 255, 0, 255]
    );

    let blue_style = run_ops(
        &mut doc2,
        &mut hist2,
        &[EditOp::CreateFillStyle {
            name: "Blue Stroke".into(),
            hex: "#0000FF".into(),
        }],
    )[0];
    let mut clr = Txn::new("clear strokePaints");
    clr.set_field(dash_rect, "strokePaints", Val::Arr(Vec::new()));
    doc2.apply_txn(&clr).unwrap();
    seed_solid_rect_stroke_geom(&mut doc2, dash_rect, 80.0, 40.0, 1.0);
    run_ops(
        &mut doc2,
        &mut hist2,
        &[EditOp::BindStyle {
            target: dash_rect,
            slot: "stroke".into(),
            style: Some(blue_style),
        }],
    );
    assert_eq!(
        pixel(&render_page_rgba(&doc2, page2, 120, 80), 120, 16, 40),
        [0, 0, 255, 255]
    );
}

#[test]
fn boolean_combine_holes_curves_rotated_parent_and_odd_vector_render_accurately() {
    // 1. Chained Subtract -> Union -> Subtract preserves transparent hole & corner notch.
    let (mut doc, page, mut hist) = empty_page_doc("Chained");
    let outer = create_shape(
        &mut doc,
        &mut hist,
        "ROUNDED_RECTANGLE",
        page,
        [0.0, 0.0, 100.0, 100.0],
        Some("#FF0000"),
    );
    let inner = create_shape(
        &mut doc,
        &mut hist,
        "ROUNDED_RECTANGLE",
        page,
        [30.0, 30.0, 40.0, 40.0],
        Some("#00FF00"),
    );
    let tab = create_shape(
        &mut doc,
        &mut hist,
        "ROUNDED_RECTANGLE",
        page,
        [90.0, 35.0, 30.0, 30.0],
        Some("#0000FF"),
    );
    let notch = create_shape(
        &mut doc,
        &mut hist,
        "ROUNDED_RECTANGLE",
        page,
        [0.0, 0.0, 20.0, 20.0],
        Some("#FFFF00"),
    );
    let hollow = combine(&mut doc, &mut hist, BooleanOp::Subtract, outer, inner);
    let with_tab = combine(&mut doc, &mut hist, BooleanOp::Union, hollow, tab);
    combine(&mut doc, &mut hist, BooleanOp::Subtract, with_tab, notch);
    let px1 = render_page_rgba(&doc, page, 140, 120);
    assert_eq!(pixel(&px1, 140, 50, 50)[3], 0);
    assert_eq!(pixel(&px1, 140, 10, 10)[3], 0);
    assert_eq!(pixel(&px1, 140, 15, 50), [255, 0, 0, 255]);
    assert_eq!(pixel(&px1, 140, 110, 50), [255, 0, 0, 255]);

    // 2. Donut ELLIPSE (innerRadius=0.5) unioned with a side rect keeps center transparent.
    let (mut doc_d, page_d, mut hist_d) = empty_page_doc("Donut");
    let donut = create_shape(
        &mut doc_d,
        &mut hist_d,
        "ELLIPSE",
        page_d,
        [10.0, 10.0, 100.0, 100.0],
        Some("#0000FF"),
    );
    let dtab = create_shape(
        &mut doc_d,
        &mut hist_d,
        "ROUNDED_RECTANGLE",
        page_d,
        [100.0, 45.0, 30.0, 30.0],
        Some("#FF0000"),
    );
    let mut dt = Txn::new("donut arcData");
    dt.modify(
        donut,
        Obj::from([(
            "arcData",
            Val::Obj(Obj::from([
                ("startingAngle", Val::Float(0.0)),
                ("endingAngle", Val::Float(std::f64::consts::TAU)),
                ("innerRadius", Val::Float(0.5)),
            ])),
        )]),
        vec!["fillGeometry".into()],
    );
    doc_d.apply_txn(&dt).unwrap();
    combine(&mut doc_d, &mut hist_d, BooleanOp::Union, donut, dtab);
    let pxd = render_page_rgba(&doc_d, page_d, 140, 120);
    assert_eq!(pixel(&pxd, 140, 60, 60)[3], 0);
    assert_eq!(pixel(&pxd, 140, 22, 60), [0, 0, 255, 255]);
    assert_eq!(pixel(&pxd, 140, 120, 60), [0, 0, 255, 255]);

    // 3. Curved ELLIPSE + 35-deg rotated STAR inside 30-deg rotated FRAME hits and renders accurately.
    let (mut doc_c, page_c, mut hist_c) = empty_page_doc("Curved");
    let frame = create_shape(
        &mut doc_c,
        &mut hist_c,
        "FRAME",
        page_c,
        [80.0, 40.0, 180.0, 180.0],
        None,
    );
    run_ops(
        &mut doc_c,
        &mut hist_c,
        &[
            EditOp::SetSolidFill {
                target: frame,
                hex: None,
            },
            EditOp::Rotate {
                pivot: Default::default(),
                target: frame,
                degrees: 30.0,
            },
        ],
    );
    let ell = create_shape(
        &mut doc_c,
        &mut hist_c,
        "ELLIPSE",
        frame,
        [20.0, 20.0, 80.0, 80.0],
        Some("#00AA00"),
    );
    let star = run_ops(
        &mut doc_c,
        &mut hist_c,
        &[EditOp::CreateShape {
            id: None,
            kind: "STAR".into(),
            parent: frame,
            name: None,
            x: 70.0,
            y: 20.0,
            width: 80.0,
            height: 80.0,
            corner_radius: 0.0,
            fill_hex: Some("#FF0000".into()),
            count: Some(5),
            star_inner_scale: Some(0.45),
        }],
    )[0];
    run_ops(
        &mut doc_c,
        &mut hist_c,
        &[EditOp::Rotate {
            pivot: Default::default(),
            target: star,
            degrees: 35.0,
        }],
    );
    let bool_curved = combine(&mut doc_c, &mut hist_c, BooleanOp::Union, ell, star);
    let cb = node_bounds(&doc_c, bool_curved).expect("curved boolean bounds");
    assert!(cb.width() > 90.0 && cb.height() > 70.0);
    let ell_center = Affine::translate((80.0, 40.0))
        * Affine::rotate(30.0_f64.to_radians())
        * Point::new(60.0, 60.0);
    assert!(hit_test(&doc_c, page_c, ell_center).is_some());
    let pxc = render_page_rgba(&doc_c, page_c, 300, 260);
    assert_eq!(
        pixel(
            &pxc,
            300,
            ell_center.x.round() as usize,
            ell_center.y.round() as usize,
        ),
        [0, 170, 0, 255]
    );

    // 4. ODD-wound normalizedSize-scaled VECTOR (no fillGeometry) union renders hole, hits, and bounds.
    let vpath = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/vector.fig");
    let mut vdoc = Document::open(vpath).unwrap();
    let vec_id = vdoc.nodes.iter().find(|n| n.kind == "VECTOR").unwrap().id;
    let mut vhist = History::new(20);
    let odd_net = VectorNetwork {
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
            network: odd_net,
        }],
    );
    let fresh_page = run_ops(
        &mut vdoc,
        &mut vhist,
        &[EditOp::CreatePage {
            id: None,
            name: "VecBool".into(),
        }],
    )[0];
    let mut vt = Txn::new("move vector to fresh page with normalizedSize fallback");
    vt.modify(
        vec_id,
        Obj::from([
            (
                "parentIndex",
                Val::Obj(Obj::from([
                    ("guid", fresh_page.to_val()),
                    ("position", Val::Str("a".into())),
                ])),
            ),
            (
                "transform",
                Val::Obj(Obj::from([
                    ("m00", Val::Float(1.0)),
                    ("m01", Val::Float(0.0)),
                    ("m02", Val::Float(10.0)),
                    ("m10", Val::Float(0.0)),
                    ("m11", Val::Float(1.0)),
                    ("m12", Val::Float(10.0)),
                ])),
            ),
            (
                "size",
                Val::Obj(Obj::from([
                    ("x", Val::Float(100.0)),
                    ("y", Val::Float(100.0)),
                ])),
            ),
            ("fillPaints", Val::Arr(vec![hex_paint("#00AA00").unwrap()])),
            ("strokePaints", Val::Arr(Vec::new())),
        ]),
        vec!["fillGeometry".into()],
    );
    vdoc.apply_txn(&vt).unwrap();
    let vtab = create_shape(
        &mut vdoc,
        &mut vhist,
        "ROUNDED_RECTANGLE",
        fresh_page,
        [100.0, 45.0, 30.0, 30.0],
        Some("#FF0000"),
    );
    let vbool = combine(&mut vdoc, &mut vhist, BooleanOp::Union, vec_id, vtab);
    let vb = node_bounds(&vdoc, vbool).expect("vector boolean bounds");
    assert!(
        (vb.x0 - 10.0).abs() < 1.0
            && (vb.y0 - 10.0).abs() < 1.0
            && (vb.x1 - 130.0).abs() < 1.0
            && (vb.y1 - 110.0).abs() < 1.0
    );
    assert!(hit_test(&vdoc, fresh_page, Point::new(120.0, 60.0)).is_some());
    let pxv = render_page_rgba(&vdoc, fresh_page, 150, 130);
    assert_eq!(pixel(&pxv, 150, 60, 60)[3], 0);
    assert_eq!(pixel(&pxv, 150, 20, 60), [0, 170, 0, 255]);
    assert_eq!(pixel(&pxv, 150, 120, 60), [0, 170, 0, 255]);
}

#[test]
fn boolean_combine_collinear_seams_and_pinch_xor_render_accurately() {
    // 1. All four ops on shapes sharing collinear top (y=10) and bottom (y=60) edges.
    for (op, left_px, overlap_px, right_px, seam_px) in [
        (BooleanOp::Union, true, true, true, true),
        (BooleanOp::Subtract, true, false, false, false),
        (BooleanOp::Intersect, false, true, false, false),
        (BooleanOp::Exclude, true, false, true, false),
    ] {
        let (mut doc, page, mut hist) = empty_page_doc("Seam");
        let a = create_shape(
            &mut doc,
            &mut hist,
            "ROUNDED_RECTANGLE",
            page,
            [10.0, 10.0, 50.0, 50.0],
            Some("#FF0000"),
        );
        let b = create_shape(
            &mut doc,
            &mut hist,
            "ROUNDED_RECTANGLE",
            page,
            [35.0, 10.0, 50.0, 50.0],
            Some("#0000FF"),
        );
        combine(&mut doc, &mut hist, op, a, b);
        let pxs = render_page_rgba(&doc, page, 100, 80);
        let filled = |x, y| pixel(&pxs, 100, x, y) == [255, 0, 0, 255];
        assert_eq!(filled(20, 35), left_px, "{op:?}: left-only pixel mismatch");
        assert_eq!(filled(47, 35), overlap_px, "{op:?}: overlap pixel mismatch");
        assert_eq!(
            filled(72, 35),
            right_px,
            "{op:?}: right-only pixel mismatch"
        );
        assert_eq!(
            pixel(&pxs, 100, 47, 12)[3] > 0,
            seam_px || overlap_px,
            "{op:?}: inside collinear top edge mismatch"
        );
        assert_eq!(pixel(&pxs, 100, 47, 5)[3], 0, "{op:?}: outside edge leaked");
    }

    // 2. Diagonal Exclude (XOR) with pinch vertices: overlap [40..70, 40..70] stays transparent.
    let (mut doc, page, mut hist) = empty_page_doc("PinchXor");
    let a = create_shape(
        &mut doc,
        &mut hist,
        "ROUNDED_RECTANGLE",
        page,
        [10.0, 10.0, 60.0, 60.0],
        Some("#FF0000"),
    );
    let b = create_shape(
        &mut doc,
        &mut hist,
        "ROUNDED_RECTANGLE",
        page,
        [40.0, 40.0, 60.0, 60.0],
        Some("#0000FF"),
    );
    combine(&mut doc, &mut hist, BooleanOp::Exclude, a, b);
    let pxx = render_page_rgba(&doc, page, 120, 120);
    assert_eq!(pixel(&pxx, 120, 25, 25), [255, 0, 0, 255]);
    assert_eq!(pixel(&pxx, 120, 85, 85), [255, 0, 0, 255]);
    assert_eq!(pixel(&pxx, 120, 55, 55)[3], 0);
}

#[test]
fn set_vector_network_updates_cull_bounds_and_renders_region_style_overrides() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/vector.fig");
    let mut doc = Document::open(path).unwrap();
    let vec_id = doc.nodes.iter().find(|n| n.kind == "VECTOR").unwrap().id;
    let page = doc.page_of(vec_id).expect("page of vector");
    let mut history = History::new(20);

    let mut t = Txn::new("setup 20x20 multi-style vector");
    t.modify(
        vec_id,
        Obj::from([
            (
                "parentIndex",
                Val::Obj(Obj::from([
                    ("guid", page.to_val()),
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
                    ("x", Val::Float(20.0)),
                    ("y", Val::Float(20.0)),
                ])),
            ),
            ("fillPaints", Val::Arr(vec![hex_paint("#FF0000").unwrap()])),
            ("strokePaints", Val::Arr(Vec::new())),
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
                            ("styleID", Val::Int(1)),
                            ("fillPaints", Val::Arr(vec![hex_paint("#0000FF").unwrap()])),
                        ]))]),
                    ),
                ])),
            ),
        ]),
        Vec::new(),
    );
    doc.apply_txn(&t).unwrap();

    // Expand to [0..200, 0..100]: upper-right uses style_id 1 (blue), lower-left uses 0 (red).
    let net = VectorNetwork {
        vertices: vec![v(0.0, 0.0), v(200.0, 0.0), v(200.0, 100.0), v(0.0, 100.0)],
        segments: vec![seg(0, 1), seg(1, 2), seg(2, 3), seg(3, 0), seg(0, 2)],
        regions: vec![
            VectorRegion {
                winding_nonzero: true,
                style_id: 1,
                loops: vec![vec![0, 1, 4]],
            },
            VectorRegion {
                winding_nonzero: true,
                style_id: 0,
                loops: vec![vec![4, 2, 3]],
            },
        ],
    };
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetVectorNetwork {
            target: vec_id,
            network: net,
        }],
    );

    // Viewport [60..220, 0..120] strictly excludes the old 20x20 box.
    let px = render_vp_rgba(&doc, page, 160, 120, -60.0, 0.0);
    assert_eq!(pixel(&px, 160, 120, 20), [0, 0, 255, 255]);
    assert_eq!(pixel(&px, 160, 20, 80), [255, 0, 0, 255]);
}

#[test]
fn boolean_operand_edits_update_rendered_pixels_bounds_and_nested_ancestry() {
    let (mut doc, page, mut hist) = empty_page_doc("Geom");

    // 1. SUBTRACT: red 100x100 minus 40x40 cutout at (30, 30); move cutout to (80, 30).
    let a = create_shape(
        &mut doc,
        &mut hist,
        "ROUNDED_RECTANGLE",
        page,
        [0.0, 0.0, 100.0, 100.0],
        Some("#FF0000"),
    );
    let b = create_shape(
        &mut doc,
        &mut hist,
        "ROUNDED_RECTANGLE",
        page,
        [30.0, 30.0, 40.0, 40.0],
        Some("#00FF00"),
    );
    let sub = combine(&mut doc, &mut hist, BooleanOp::Subtract, a, b);

    let f0 = render_page(&doc, page, 240, 140);
    assert_eq!(f0.stats.approximated_booleans, 0);
    assert_eq!(
        pixel(f0.pixmap.data_as_u8_slice(), 240, 50, 50),
        [0, 0, 0, 0]
    );
    assert_eq!(
        pixel(f0.pixmap.data_as_u8_slice(), 240, 90, 50),
        [255, 0, 0, 255]
    );

    run_ops(
        &mut doc,
        &mut hist,
        &[EditOp::Move {
            target: b,
            x: 80.0,
            y: 30.0,
            relative: false,
        }],
    );
    let f1 = render_page(&doc, page, 240, 140);
    assert_eq!(f1.stats.approximated_booleans, 0);
    assert_eq!(
        pixel(f1.pixmap.data_as_u8_slice(), 240, 50, 50),
        [255, 0, 0, 255]
    );
    assert_eq!(
        pixel(f1.pixmap.data_as_u8_slice(), 240, 90, 50),
        [0, 0, 0, 0]
    );

    // 2. Save/reopen round-trip and undo restore exact rendered pixels.
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    assert_eq!(
        render_page_rgba(&reopened, page, 240, 140),
        f1.pixmap.data_as_u8_slice()
    );
    hist.undo(&mut doc).unwrap();
    assert_eq!(
        render_page_rgba(&doc, page, 240, 140),
        f0.pixmap.data_as_u8_slice()
    );

    // 3. Nested boolean + resized operand updates rendered pixels and node_bounds.
    let sib = create_shape(
        &mut doc,
        &mut hist,
        "ROUNDED_RECTANGLE",
        page,
        [0.0, 110.0, 40.0, 20.0],
        Some("#0000FF"),
    );
    let outer = combine(&mut doc, &mut hist, BooleanOp::Union, sub, sib);
    run_ops(
        &mut doc,
        &mut hist,
        &[EditOp::Resize {
            target: a,
            width: 180.0,
            height: 100.0,
        }],
    );
    let f2 = render_page(&doc, page, 240, 140);
    assert_eq!(f2.stats.approximated_booleans, 0);
    assert_eq!(
        pixel(f2.pixmap.data_as_u8_slice(), 240, 150, 50),
        [255, 0, 0, 255]
    );
    assert!((node_bounds(&doc, outer).unwrap().width() - 180.0).abs() < 1.0);
}
