//! Render regressions for edited component instances: visual inheritance through resize,
//! corner radii, Auto-Layout stretch, top-level swap, and detach.

#[path = "common/edit.rs"]
mod edit_common;

use edit_common::{
    create_shape, empty_page_doc, pixel_at as pixel, render_page_rgba as render, run_ops as run,
};
use figstudio_fig::edit::geometry::{encode_path_commands, make_path_entry, rounded_rect_commands};
use figstudio_fig::edit::{EditOp, History, Txn};
use figstudio_fig::{Document, Guid, Val};

fn create_master_card(
    doc: &mut Document,
    history: &mut History,
    page: Guid,
    rect: [f64; 4],
    corner_radius: f32,
    fill_hex: &str,
    stroke: Option<(&str, f64, &str)>,
) -> Guid {
    let master = if corner_radius == 0.0 {
        create_shape(doc, history, "FRAME", page, rect, Some(fill_hex))
    } else {
        let [x, y, width, height] = rect;
        run(
            doc,
            history,
            &[EditOp::CreateShape {
                id: None,
                kind: "FRAME".into(),
                parent: page,
                name: None,
                x,
                y,
                width,
                height,
                corner_radius,
                fill_hex: Some(fill_hex.into()),
                count: None,
                star_inner_scale: None,
            }],
        )[0]
    };
    let mut ops = Vec::with_capacity(2);
    if let Some((hex, weight, align)) = stroke {
        ops.push(EditOp::SetStroke {
            target: master,
            hex: Some(hex.into()),
            weight: Some(weight),
            align: Some(align.into()),
        });
    }
    ops.push(EditOp::CreateComponent { frame: master });
    run(doc, history, &ops);
    master
}

fn instantiate(
    doc: &mut Document,
    history: &mut History,
    symbol: Guid,
    parent: Guid,
    [x, y]: [f64; 2],
) -> Guid {
    run(
        doc,
        history,
        &[EditOp::InstantiateComponent {
            symbol,
            parent,
            x,
            y,
        }],
    )[0]
}

fn resize(doc: &mut Document, history: &mut History, target: Guid, width: f64, height: f64) {
    run(
        doc,
        history,
        &[EditOp::Resize {
            target,
            width,
            height,
        }],
    );
}

fn seed_baked_fill_geom(doc: &mut Document, inst: Guid, w: f32, h: f32) {
    let mut t = Txn::new("seed imported sharp fillGeometry");
    let blob_idx = doc.blobs.len();
    t.add_blobs
        .push(encode_path_commands(&rounded_rect_commands(
            w, h, [0.0; 4], 0.0,
        )));
    t.set_field(
        inst,
        "fillGeometry",
        Val::Arr(vec![make_path_entry(blob_idx, false)]),
    );
    doc.apply_txn(&t).unwrap();
}

#[test]
fn resized_and_rounded_instance_renders_updated_footprint_and_inside_stroke() {
    for seed_baked in [false, true] {
        let (mut doc, page, mut history) = empty_page_doc("Components");
        // Place the master off-viewport so only the instances render at x=0.
        let master = create_master_card(
            &mut doc,
            &mut history,
            page,
            [400.0, 0.0, 100.0, 40.0],
            0.0,
            "#FF0000",
            Some(("#0000FF", 4.0, "INSIDE")),
        );

        // 1. Grow 100 -> 200, then round corners to r=16.
        let inst_grow = instantiate(&mut doc, &mut history, master, page, [0.0, 0.0]);
        if seed_baked {
            seed_baked_fill_geom(&mut doc, inst_grow, 100.0, 40.0);
        }
        resize(&mut doc, &mut history, inst_grow, 200.0, 40.0);
        let px_resized = render(&doc, page, 220, 60);
        assert_eq!(
            pixel(&px_resized, 220, 180, 20),
            [255, 0, 0, 255],
            "seed_baked={seed_baked}: resized instance fill did not extend to x=180"
        );
        assert_eq!(
            pixel(&px_resized, 220, 198, 20),
            [0, 0, 255, 255],
            "seed_baked={seed_baked}: INSIDE stroke was clipped to stale 100px box"
        );

        // Re-seed stale sharp fillGeometry to verify SetCornerRadii independently refreshes it.
        if seed_baked {
            seed_baked_fill_geom(&mut doc, inst_grow, 200.0, 40.0);
        }
        run(
            &mut doc,
            &mut history,
            &[EditOp::SetCornerRadii {
                target: inst_grow,
                radii: [16.0; 4],
                smoothing: None,
            }],
        );
        let px_rounded = render(&doc, page, 220, 60);
        assert_eq!(
            pixel(&px_rounded, 220, 180, 20),
            [255, 0, 0, 255],
            "seed_baked={seed_baked}: rounded instance lost resized fill at x=180"
        );
        assert_eq!(
            pixel(&px_rounded, 220, 198, 20),
            [0, 0, 255, 255],
            "seed_baked={seed_baked}: rounded instance lost INSIDE stroke at x=198"
        );
        assert_eq!(
            pixel(&px_rounded, 220, 1, 1)[3],
            0,
            "seed_baked={seed_baked}: rounded corner at (1, 1) drew stale sharp fillGeometry"
        );

        // 2. Shrink 100 -> 60 must not leave stale fill pixels at x=80.
        let inst_shrink = instantiate(&mut doc, &mut history, master, page, [0.0, 60.0]);
        if seed_baked {
            seed_baked_fill_geom(&mut doc, inst_shrink, 100.0, 40.0);
        }
        resize(&mut doc, &mut history, inst_shrink, 60.0, 40.0);
        let px_shrunk = render(&doc, page, 220, 120);
        assert_eq!(
            pixel(&px_shrunk, 220, 80, 80)[3],
            0,
            "seed_baked={seed_baked}: shrunk instance still painted stale fillGeometry at x=80"
        );
    }
}

#[test]
fn auto_layout_stretched_instance_renders_at_stretched_width() {
    let (mut doc, page, mut history) = empty_page_doc("Components");
    let master = create_master_card(
        &mut doc,
        &mut history,
        page,
        [400.0, 0.0, 60.0, 40.0],
        0.0,
        "#00AA00",
        None,
    );

    // Row 1 (y=0): newly instantiated; Row 2 (y=60): imported-style pre-baked 60x40 fillGeometry.
    for (y, seed_baked) in [(0.0, false), (60.0, true)] {
        let row = create_shape(
            &mut doc,
            &mut history,
            "FRAME",
            page,
            [0.0, y, 200.0, 40.0],
            Some("#FFFFFF00"),
        );
        run(
            &mut doc,
            &mut history,
            &[EditOp::SetAutoLayout {
                target: row,
                mode: "HORIZONTAL".into(),
                spacing: Some(0.0),
                counter_spacing: None,
                padding: Some([0.0; 4]),
                primary_sizing: Some("FIXED".into()),
                counter_sizing: Some("FIXED".into()),
                primary_align: None,
                counter_align: None,
                wrap: None,
            }],
        );
        let inst = instantiate(&mut doc, &mut history, master, row, [0.0, 0.0]);
        if seed_baked {
            seed_baked_fill_geom(&mut doc, inst, 60.0, 40.0);
        }
        run(
            &mut doc,
            &mut history,
            &[EditOp::SetAutoLayoutChild {
                target: inst,
                primary_fill: Some(true),
                counter_stretch: None,
                positioning: None,
                min_size: None,
                max_size: None,
            }],
        );
    }

    let px = render(&doc, page, 220, 120);
    assert_eq!(
        pixel(&px, 220, 180, 20),
        [0, 170, 0, 255],
        "newly instantiated Auto Layout FILL instance stopped at old 60px width"
    );
    assert_eq!(
        pixel(&px, 220, 180, 80),
        [0, 170, 0, 255],
        "imported-style Auto Layout FILL instance kept stale 60px fillGeometry"
    );
}

#[test]
fn swapped_top_level_instance_renders_new_master_fill_and_corners_before_and_after_detach() {
    let (mut doc, page, mut history) = empty_page_doc("Components");
    let master_a = create_master_card(
        &mut doc,
        &mut history,
        page,
        [300.0, 0.0, 100.0, 40.0],
        0.0,
        "#00FF00",
        None,
    );
    let master_b = create_master_card(
        &mut doc,
        &mut history,
        page,
        [300.0, 80.0, 100.0, 40.0],
        16.0,
        "#0000FF",
        None,
    );

    let inst = instantiate(&mut doc, &mut history, master_a, page, [0.0, 0.0]);
    run(
        &mut doc,
        &mut history,
        &[EditOp::SwapInstance {
            instance: inst,
            symbol: master_b,
        }],
    );

    let px_swapped = render(&doc, page, 120, 60);
    assert_eq!(
        pixel(&px_swapped, 120, 50, 20),
        [0, 0, 255, 255],
        "swapped top-level instance still rendered master A's green fill"
    );
    assert_eq!(
        pixel(&px_swapped, 120, 1, 1)[3],
        0,
        "swapped top-level instance still rendered master A's sharp corner"
    );

    run(
        &mut doc,
        &mut history,
        &[EditOp::DetachInstance { instance: inst }],
    );
    let px_detached = render(&doc, page, 120, 60);
    assert_eq!(
        pixel(&px_detached, 120, 50, 20),
        [0, 0, 255, 255],
        "detached swapped instance did not render master B's blue fill"
    );
    assert_eq!(
        pixel(&px_detached, 120, 1, 1)[3],
        0,
        "detached swapped instance did not render master B's rounded corner"
    );
}
