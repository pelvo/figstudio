//! The Pen tool's network and finished layer, and the vector edit keys.

use std::sync::Arc;
use std::time::Duration;

use egui::{Event, Modifiers};
use figstudio_fig::Document;

use super::*;

fn tab() -> Tab {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig");
    Tab::new(
        1,
        "t.fig".into(),
        Arc::new(Document::open(path).unwrap()),
        None,
        Duration::ZERO,
    )
}

fn network_of(tab: &Tab, id: Guid) -> VectorNetwork {
    figstudio_fig::edit::outline::network(&tab.doc, &tab.doc.node(id).unwrap().data)
        .unwrap()
        .0
}

/// A triangle drawn with the pen (the first point dragged into a curve), closed.
fn triangle(tab: &mut Tab) -> Guid {
    tab.pen = Some(PenPath {
        points: vec![
            (pos2(100.0, 100.0), vec2(10.0, 0.0)),
            (pos2(200.0, 100.0), Vec2::ZERO),
            (pos2(150.0, 180.0), Vec2::ZERO),
        ],
        dragging: false,
    });
    finish_pen(tab, true);
    tab.selection.expect("the new vector is selected")
}

#[test]
fn the_pen_makes_a_stroked_vector_with_mirrored_handles() {
    let net = pen_network(
        &[
            (pos2(10.0, 10.0), vec2(5.0, 0.0)),
            (pos2(30.0, 10.0), vec2(2.0, 5.0)),
        ],
        false,
        pos2(10.0, 10.0),
    );
    assert_eq!(net.vertices.len(), 2);
    assert_eq!((net.vertices[1].x, net.vertices[1].y), (20.0, 0.0));
    let s = net.segments[0];
    assert_eq!(s.tangent_start, (5.0, 0.0));
    assert_eq!(
        s.tangent_end,
        (-2.0, -5.0),
        "the incoming handle mirrors the outgoing one"
    );
    assert!(net.regions.is_empty(), "an open path has no region");

    let mut tab = tab();
    let id = triangle(&mut tab);
    let n = tab.doc.node(id).unwrap();
    assert_eq!(n.kind, "VECTOR");
    assert!(
        n.data
            .get("fillPaints")
            .is_none_or(|p| p.items().is_empty())
    );
    assert_eq!(n.data.get("strokePaints").map(|p| p.items().len()), Some(1));
    let net = network_of(&tab, id);
    assert_eq!(
        (net.vertices.len(), net.segments.len(), net.regions.len()),
        (3, 3, 1)
    );
    let b = figstudio_render::node_bounds(&tab.doc, id).unwrap();
    // The closing segment has x(t) = 150 - 180t² + 130t³, with its minimum at 12/13.
    let t = 12.0_f64 / 13.0;
    let min_x = 150.0 - 180.0 * t.powi(2) + 130.0 * t.powi(3);
    assert!((b.x0 - min_x).abs() < 1e-3 && (b.y0 - 100.0).abs() < 1e-3);
    assert!(tab.reset_tool_to_select, "the toolbar goes back to Select");
    // One undo removes the whole path.
    crate::editor::undo_tab(&mut tab).unwrap();
    assert!(tab.doc.node(id).is_none());
}

#[test]
fn pen_layer_bounds_include_curve_extrema_between_vertices() {
    let mut tab = tab();
    tab.pen = Some(PenPath {
        points: vec![
            (pos2(100.0, 100.0), vec2(0.0, -80.0)),
            (pos2(200.0, 100.0), Vec2::ZERO),
        ],
        ..Default::default()
    });
    let undo_depth = tab.history.undo_len();
    finish_pen(&mut tab, false);
    let id = tab.selection.expect("drawn vector");
    let data = &tab.doc.node(id).unwrap().data;
    let tf = figstudio_render::absolute_transform(&tab.doc, id);
    let origin = tf * Point::ZERO;
    let height = 80.0 * 4.0 / 9.0;
    assert!(
        (origin.y - (100.0 - height)).abs() < 1e-3,
        "Pen layer starts at the curve's top"
    );
    let (w, h) = figstudio_fig::edit::space::size(data);
    assert!((w - 100.0).abs() < 1e-3 && (h - height).abs() < 1e-3);
    let (net, scale) = figstudio_fig::edit::outline::network(&tab.doc, data).unwrap();
    let tf = tf * scale;
    for (vertex, expected) in net
        .vertices
        .iter()
        .zip([Point::new(100.0, 100.0), Point::new(200.0, 100.0)])
    {
        let page = tf * Point::new(f64::from(vertex.x), f64::from(vertex.y));
        assert!(page.distance(expected) < 1e-3);
    }
    assert_eq!(tab.history.undo_len(), undo_depth + 1);
    crate::editor::undo_tab(&mut tab).unwrap();
    assert!(tab.doc.node(id).is_none());
}

#[test]
fn rejecting_an_invalid_pen_curve_leaves_no_empty_layer() {
    let mut tab = tab();
    let nodes = tab.doc.nodes.len();
    let depth = tab.history.undo_len();
    tab.pen = Some(PenPath {
        points: vec![
            (pos2(0.0, 0.0), vec2(f32::NAN, 0.0)),
            (pos2(100.0, 100.0), Vec2::ZERO),
        ],
        ..Default::default()
    });
    finish_pen(&mut tab, false);
    assert_eq!(
        tab.doc.nodes.len(),
        nodes,
        "a rejected Pen curve leaves no empty layer"
    );
    assert_eq!(tab.history.undo_len(), depth);
    assert!(tab.pending_edit_error.is_some());
}

#[test]
fn straight_endpoints_get_one_handle_and_junctions_do_not_bend() {
    let mut net = pen_network(
        &[
            (pos2(0.0, 0.0), Vec2::ZERO),
            (pos2(30.0, 0.0), Vec2::ZERO),
            (pos2(60.0, 20.0), Vec2::ZERO),
            (pos2(90.0, 40.0), Vec2::ZERO),
        ],
        false,
        Pos2::ZERO,
    );
    assert!(matches!(
        start_bend(&net, 0, Pos2::ZERO),
        Some(Drag::Bend { .. })
    ));
    assert!(bend_edits(&net, 0, (0.0, 0.0)).is_empty());
    let edits = bend_edits(&net, 0, (12.0, -5.0));
    assert_eq!(edits.len(), 1);
    figstudio_fig::edit::vector_ops::apply_edits(&mut net, &edits).unwrap();
    assert_eq!(net.segments[0].tangent_start, (12.0, -5.0));
    assert_eq!(net.segments[0].tangent_end, (0.0, 0.0));
    assert!(start_bend(&net, 0, Pos2::ZERO).is_none());

    let branch = VectorSegment {
        end: 3,
        ..net.segments[1]
    };
    net.segments.push(branch);
    assert!(start_bend(&net, 1, Pos2::ZERO).is_none());
}

fn press(tab: &mut Tab, key: Key, modifiers: Modifiers) {
    let ctx = egui::Context::default();
    ctx.begin_pass(egui::RawInput {
        events: vec![
            Event::ModifiersChanged(modifiers),
            Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            },
        ],
        ..Default::default()
    });
    keys(&ctx, tab, false);
    let _ = ctx.end_pass();
}

#[test]
fn enter_edits_points_arrows_nudge_delete_removes_escape_leaves() {
    let mut tab = tab();
    let id = triangle(&mut tab);
    press(&mut tab, Key::Enter, Modifiers::NONE);
    assert!(tab.vector_edit.as_ref().is_some_and(|v| v.node == id));
    tab.vector_edit.as_mut().unwrap().selected = Some(1);
    press(&mut tab, Key::ArrowRight, Modifiers::SHIFT);
    // Relative to the first point: the box refits to the curves, which can move every point.
    let net = network_of(&tab, id);
    let (a, v) = (net.vertices[0], net.vertices[1]);
    assert!(
        (v.x - a.x - 110.0).abs() < 1e-3 && (v.y - a.y).abs() < 1e-3,
        "{a:?} {v:?}"
    );
    press(&mut tab, Key::Delete, Modifiers::NONE);
    assert_eq!(network_of(&tab, id).vertices.len(), 2);
    press(&mut tab, Key::Escape, Modifiers::NONE);
    assert!(tab.vector_edit.is_none());
    assert_eq!(tab.selection, Some(id), "the vector stays selected");
}
