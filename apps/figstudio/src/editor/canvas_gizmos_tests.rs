//! Drag math under a rotated parent: the layer follows the pointer in page space.

use figstudio_fig::edit::{EditOp, History, execute_edit_ops};
use figstudio_render::kurbo::Point;

use super::*;

fn shape(kind: &str, parent: Guid, x: f64, y: f64, w: f64, h: f64) -> EditOp {
    EditOp::CreateShape {
        id: None,
        kind: kind.into(),
        parent,
        name: None,
        x,
        y,
        width: w,
        height: h,
        corner_radius: 0.0,
        fill_hex: None,
        count: None,
        star_inner_scale: None,
    }
}

/// A rectangle inside a frame rotated 90°.
fn rotated_parent() -> (Document, History, Guid) {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig");
    let mut doc = Document::open(path).unwrap();
    let mut history = History::new(20);
    let page = doc.pages[0];
    let run = |doc: &mut Document, history: &mut History, op: EditOp| {
        execute_edit_ops(doc, history, &[op], None, None, false)
            .unwrap()
            .0
            .created_ids
    };
    let frame = run(
        &mut doc,
        &mut history,
        shape("FRAME", page, 400.0, 400.0, 200.0, 200.0),
    )[0];
    run(
        &mut doc,
        &mut history,
        EditOp::Rotate {
            target: frame,
            degrees: 90.0,
        },
    );
    let rect = run(
        &mut doc,
        &mut history,
        shape("RECTANGLE", frame, 10.0, 10.0, 40.0, 20.0),
    )[0];
    (doc, history, rect)
}

fn page_point(doc: &Document, id: Guid, local: Point) -> Point {
    absolute_transform(doc, id) * local
}

fn apply(doc: &mut Document, history: &mut History, ops: &[EditOp]) {
    execute_edit_ops(doc, history, ops, None, None, false).unwrap();
}

fn assert_near(a: Point, b: Point) {
    assert!((a - b).hypot() < 1e-3, "{a:?} != {b:?}");
}

#[test]
fn move_under_a_rotated_parent_follows_the_pointer_in_page_space() {
    let (mut doc, mut history, rect) = rotated_parent();
    let before = page_point(&doc, rect, Point::ZERO);
    let (ox, oy, ..) = crate::editor::local_xywh(&doc.node(rect).unwrap().data);
    let (x, y) = moved_to(&doc, rect, ox, oy, 20.0, 0.0);
    apply(
        &mut doc,
        &mut history,
        &[EditOp::Move {
            target: rect,
            x,
            y,
            relative: false,
        }],
    );
    assert_near(
        page_point(&doc, rect, Point::ZERO),
        before + figstudio_render::kurbo::Vec2::new(20.0, 0.0),
    );
}

#[test]
fn resize_under_a_rotated_parent_uses_the_layer_axes_and_keeps_the_opposite_edge() {
    for (handle, keep) in [(Handle::E, Point::ZERO), (Handle::W, Point::new(40.0, 0.0))] {
        let (mut doc, mut history, rect) = rotated_parent();
        let orig = crate::editor::local_xywh(&doc.node(rect).unwrap().data);
        let kept = page_point(&doc, rect, keep);
        // The layer's own x axis in page space: dragging along it by 10 changes the width by 10.
        let axis =
            page_point(&doc, rect, Point::new(1.0, 0.0)) - page_point(&doc, rect, Point::ZERO);
        let sign = if handle == Handle::E { 10.0 } else { -10.0 };
        let (x, y, w, h) = resized_to(&doc, rect, handle, orig, axis.x * sign, axis.y * sign);
        assert!(
            (w - 50.0).abs() < 1e-6 && (h - 20.0).abs() < 1e-6,
            "{handle:?}: {w}x{h}"
        );
        apply(
            &mut doc,
            &mut history,
            &[
                EditOp::Move {
                    target: rect,
                    x,
                    y,
                    relative: false,
                },
                EditOp::Resize {
                    target: rect,
                    width: w,
                    height: h,
                },
            ],
        );
        let kept_after = if handle == Handle::E {
            Point::ZERO
        } else {
            Point::new(50.0, 0.0)
        };
        assert_near(page_point(&doc, rect, kept_after), kept);
    }
}

#[test]
fn rotated_handle_cursors_follow_screen_orientation() {
    let rot90 = Affine::rotate(std::f64::consts::FRAC_PI_2);
    assert_eq!(Handle::E.cursor_for(rot90), CursorIcon::ResizeVertical);
    assert_eq!(Handle::W.cursor_for(rot90), CursorIcon::ResizeVertical);
    assert_eq!(Handle::N.cursor_for(rot90), CursorIcon::ResizeHorizontal);
    assert_eq!(Handle::S.cursor_for(rot90), CursorIcon::ResizeHorizontal);
    assert_eq!(Handle::NW.cursor_for(rot90), CursorIcon::ResizeNeSw);
    assert_eq!(Handle::NE.cursor_for(rot90), CursorIcon::ResizeNwSe);

    let rot45 = Affine::rotate(std::f64::consts::FRAC_PI_4);
    assert_eq!(Handle::E.cursor_for(rot45), CursorIcon::ResizeNwSe);
    assert_eq!(Handle::S.cursor_for(rot45), CursorIcon::ResizeNeSw);
    assert_eq!(Handle::SE.cursor_for(rot45), CursorIcon::ResizeVertical);
    assert_eq!(Handle::NE.cursor_for(rot45), CursorIcon::ResizeHorizontal);
}

fn set_matrix(doc: &mut Document, id: Guid, m: [f64; 6]) {
    let mut nodes = doc.nodes.clone();
    let n = nodes.iter_mut().find(|n| n.id == id).expect("node exists");
    let tf = n.data.get_mut("transform").expect("transform field");
    for (k, v) in [
        ("m00", m[0]),
        ("m01", m[1]),
        ("m02", m[2]),
        ("m10", m[3]),
        ("m11", m[4]),
        ("m12", m[5]),
    ] {
        tf.set(k, figstudio_fig::Val::Float(v));
    }
    doc.set_nodes(nodes).unwrap();
}

#[test]
fn resize_preserves_opposite_edge_under_45deg_skew_and_nonuniform_transformed_parent() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig");

    type Mat = [f64; 6];
    let cases: [(&str, Option<Mat>, Mat); 3] = [
        // 45° rotated node
        (
            "45deg",
            None,
            [
                std::f64::consts::FRAC_1_SQRT_2,
                -std::f64::consts::FRAC_1_SQRT_2,
                100.0,
                std::f64::consts::FRAC_1_SQRT_2,
                std::f64::consts::FRAC_1_SQRT_2,
                120.0,
            ],
        ),
        // Skewed node (m01 != 0)
        ("skewed", None, [1.0, 0.5, 80.0, -0.25, 1.2, 60.0]),
        // Node inside non-uniformly scaled & skewed parent
        (
            "nonuniform-skewed-parent",
            Some([2.0, 0.6, 200.0, -0.3, 0.5, 150.0]),
            [0.8, -0.4, 15.0, 0.3, 1.1, 25.0],
        ),
    ];

    for (label, parent_mat, node_mat) in cases {
        for handle in [Handle::W, Handle::N, Handle::NW] {
            for snap_size in [false, true] {
                let mut doc = Document::open(&path).unwrap();
                let mut history = History::new(20);
                let page = doc.pages[0];
                let parent = if let Some(pm) = parent_mat {
                    let p = execute_edit_ops(
                        &mut doc,
                        &mut history,
                        &[shape("FRAME", page, 0.0, 0.0, 300.0, 300.0)],
                        None,
                        None,
                        false,
                    )
                    .unwrap()
                    .0
                    .created_ids[0];
                    set_matrix(&mut doc, p, pm);
                    p
                } else {
                    page
                };
                let rect = execute_edit_ops(
                    &mut doc,
                    &mut history,
                    &[shape("RECTANGLE", parent, 0.0, 0.0, 80.0, 50.0)],
                    None,
                    None,
                    false,
                )
                .unwrap()
                .0
                .created_ids[0];
                set_matrix(&mut doc, rect, node_mat);

                let orig = crate::editor::local_xywh(&doc.node(rect).unwrap().data);
                let opp_before = page_point(&doc, rect, Point::new(orig.2, orig.3));
                let (x, y, w, h) = resized_with(&doc, rect, handle, orig, -13.7, -9.3, snap_size);
                apply(
                    &mut doc,
                    &mut history,
                    &[
                        EditOp::Move {
                            target: rect,
                            x,
                            y,
                            relative: false,
                        },
                        EditOp::Resize {
                            target: rect,
                            width: w,
                            height: h,
                        },
                    ],
                );
                let opp_after = page_point(&doc, rect, Point::new(w, h));
                assert!(
                    (opp_after - opp_before).hypot() < 1e-3,
                    "{label} {handle:?} snap={snap_size}: SE corner drifted from {opp_before:?} to {opp_after:?}"
                );
            }
        }
    }

    // Singular parent (zero-scale X): resized_with must still read the node's own local matrix
    // instead of falling back to singular `P * L` and zeroing out the shift.
    let mut doc = Document::open(&path).unwrap();
    let mut history = History::new(20);
    let page = doc.pages[0];
    let parent = execute_edit_ops(
        &mut doc,
        &mut history,
        &[shape("FRAME", page, 0.0, 0.0, 200.0, 200.0)],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
    set_matrix(&mut doc, parent, [0.0, 0.0, 100.0, 0.0, 1.0, 100.0]);
    let rect = execute_edit_ops(
        &mut doc,
        &mut history,
        &[shape("RECTANGLE", parent, 20.0, 30.0, 80.0, 40.0)],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
    let orig = crate::editor::local_xywh(&doc.node(rect).unwrap().data);
    let (x, _y, w, _h) = resized_with(&doc, rect, Handle::W, orig, -10.0, 0.0, false);
    assert!(
        (w - 90.0).abs() < 1e-6 && (x - 10.0).abs() < 1e-6,
        "singular parent must still use node's local matrix for W shift: got x={x}, w={w}"
    );
}

#[test]
fn non_drag_tab_edits_end_drag_and_cancel_checks_history_ownership() {
    use std::sync::Arc;
    use std::time::Duration;

    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig");
    let doc = Arc::new(Document::open(&path).unwrap());
    let mut tab = Tab::new(1, path, doc, None, Duration::ZERO);
    let node_a = Guid(1, 34);
    let node_b = Guid(1, 25);
    tab.select(Some(node_a));

    // 1. Direct history-ownership guard: if another mutation advances history without clearing
    // edit_drag, cancel_edit_drag must not undo that unrelated transaction.
    let mut drag = CanvasDrag::start_move(&tab.doc, node_a, pos2(0.0, 0.0)).unwrap();
    let mut cursor = None;
    assert!(step_edit_drag(
        &mut tab,
        &mut drag,
        pos2(20.0, 0.0),
        6.0,
        &mut cursor
    ));
    tab.edit_drag = Some(drag);
    crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::Rename {
            target: node_b,
            name: "external-edit".into(),
        }],
        Some("Rename"),
        None,
    )
    .unwrap();
    assert!(cancel_edit_drag(&mut tab));
    assert!(tab.edit_drag.is_none());
    assert_eq!(tab.doc.node(node_b).unwrap().name, "external-edit");

    // 2. Non-drag UI helpers (duplicate, delete, paste, undo, redo) end an active drag on commit.
    let arm_move_drag = |tab: &mut Tab, target: Guid| {
        let mut d = CanvasDrag::start_move(&tab.doc, target, pos2(0.0, 0.0)).unwrap();
        let mut c = None;
        assert!(step_edit_drag(tab, &mut d, pos2(12.0, 0.0), 6.0, &mut c));
        tab.edit_drag = Some(d);
    };

    arm_move_drag(&mut tab, node_a);
    crate::editor::duplicate_selection(&mut tab).unwrap();
    assert!(
        tab.edit_drag.is_none(),
        "duplicate_selection ends active drag"
    );

    let dup_id = tab.selection.unwrap();
    arm_move_drag(&mut tab, dup_id);
    crate::editor::delete_selection(&mut tab).unwrap();
    assert!(tab.edit_drag.is_none(), "delete_selection ends active drag");

    tab.select(Some(node_a));
    arm_move_drag(&mut tab, node_a);
    let html = figstudio_fig::clipboard::encode_clipboard_html(&tab.doc, &[node_b], 1, None, None)
        .unwrap();
    crate::editor::paste_from_clipboard_or_text(&mut tab, Some(&html)).unwrap();
    assert!(
        tab.edit_drag.is_none(),
        "paste_from_clipboard_or_text ends active drag"
    );

    tab.select(Some(node_a));
    arm_move_drag(&mut tab, node_a);
    assert!(crate::editor::undo_tab(&mut tab).unwrap().is_some());
    assert!(tab.edit_drag.is_none(), "undo_tab ends active drag");

    arm_move_drag(&mut tab, node_a);
    // Re-seed redo stack by undoing once before testing redo_tab ends an active drag.
    assert!(crate::editor::undo_tab(&mut tab).unwrap().is_some());
    tab.edit_drag = CanvasDrag::start_move(&tab.doc, node_a, pos2(0.0, 0.0));
    assert!(crate::editor::redo_tab(&mut tab).unwrap().is_some());
    assert!(tab.edit_drag.is_none(), "redo_tab ends active drag");
}

#[test]
fn multi_tick_boolean_operand_step_drag_under_45deg_rotated_parent_tracks_page_space() {
    use figstudio_fig::edit::vector_net::BooleanOp;
    use std::sync::Arc;
    use std::time::Duration;

    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig");
    let mut doc = Document::open(&path).unwrap();
    let mut history = History::new(20);
    let page = doc.pages[0];
    let frame = execute_edit_ops(
        &mut doc,
        &mut history,
        &[shape("FRAME", page, 300.0, 300.0, 240.0, 240.0)],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
    apply(
        &mut doc,
        &mut history,
        &[EditOp::Rotate {
            target: frame,
            degrees: 45.0,
        }],
    );
    let rect_a = execute_edit_ops(
        &mut doc,
        &mut history,
        &[shape("RECTANGLE", frame, 20.0, 20.0, 40.0, 40.0)],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
    let rect_b = execute_edit_ops(
        &mut doc,
        &mut history,
        &[shape("RECTANGLE", frame, 40.0, 20.0, 40.0, 40.0)],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
    apply(
        &mut doc,
        &mut history,
        &[EditOp::BooleanCombine {
            operation: BooleanOp::Union,
            a: rect_a,
            b: rect_b,
            name: None,
        }],
    );

    let mut tab = Tab::new(1, path, Arc::new(doc), None, Duration::ZERO);
    let start_origin = page_point(&tab.doc, rect_a, Point::ZERO);
    let mut move_drag = CanvasDrag::start_move(&tab.doc, rect_a, pos2(0.0, 0.0)).unwrap();
    let mut cursor = None;
    assert!(step_edit_drag(
        &mut tab,
        &mut move_drag,
        pos2(-10.0, 0.0),
        6.0,
        &mut cursor
    ));
    assert_near(
        page_point(&tab.doc, rect_a, Point::ZERO),
        start_origin + figstudio_render::kurbo::Vec2::new(-10.0, 0.0),
    );
    assert!(step_edit_drag(
        &mut tab,
        &mut move_drag,
        pos2(-20.0, 0.0),
        6.0,
        &mut cursor
    ));
    assert_near(
        page_point(&tab.doc, rect_a, Point::ZERO),
        start_origin + figstudio_render::kurbo::Vec2::new(-20.0, 0.0),
    );
    let rev_after_move = tab.doc.revision;
    assert!(step_edit_drag(
        &mut tab,
        &mut move_drag,
        pos2(-20.04, 0.03),
        6.0,
        &mut cursor
    ));
    assert_eq!(tab.doc.revision, rev_after_move);
    tab.edit_drag = Some(move_drag);
    end_edit_drag(&mut tab);

    // West resize along rect_a's rotated -X axis in page space across two ticks + stationary tick.
    let west_axis = page_point(&tab.doc, rect_a, Point::ZERO)
        - page_point(&tab.doc, rect_a, Point::new(1.0, 0.0));
    let west_before = page_point(&tab.doc, rect_a, Point::new(0.0, 20.0));
    let east_before = page_point(&tab.doc, rect_a, Point::new(40.0, 20.0));
    let mut resize_drag =
        CanvasDrag::start_resize(&tab.doc, rect_a, Handle::W, pos2(0.0, 0.0), false).unwrap();
    assert!(step_edit_drag(
        &mut tab,
        &mut resize_drag,
        pos2((west_axis.x * 10.0) as f32, (west_axis.y * 10.0) as f32),
        6.0,
        &mut cursor
    ));
    assert!(step_edit_drag(
        &mut tab,
        &mut resize_drag,
        pos2((west_axis.x * 20.0) as f32, (west_axis.y * 20.0) as f32),
        6.0,
        &mut cursor
    ));
    let (w2, _) = geom::size(&tab.doc.node(rect_a).unwrap().data);
    assert!((w2 - 60.0).abs() < 1e-6, "expected width 60, got {w2}");
    assert_near(
        page_point(&tab.doc, rect_a, Point::new(0.0, 20.0)),
        west_before + west_axis * 20.0,
    );
    assert_near(
        page_point(&tab.doc, rect_a, Point::new(w2, 20.0)),
        east_before,
    );
    let rev_after_resize = tab.doc.revision;
    assert!(step_edit_drag(
        &mut tab,
        &mut resize_drag,
        pos2((west_axis.x * 20.0) as f32, (west_axis.y * 20.0) as f32),
        6.0,
        &mut cursor
    ));
    assert_eq!(tab.doc.revision, rev_after_resize);
}

#[test]
fn mcp_delete_active_page_reconciles_tab_page_across_apply_undo_redo() {
    use std::sync::Arc;
    use std::time::Duration;

    let path = crate::ui_tests::fixture("structure.fig");
    let doc = Arc::new(Document::open(&path).unwrap());
    let first_page = doc.pages[0];
    let mut tabs = vec![Tab::new(1, path, doc, None, Duration::ZERO)];

    // Create a second page via MCP and make it active.
    crate::editor::handle_wasm_mutation(
        &mut tabs,
        1,
        "apply_edits",
        &serde_json::json!({
            "ops": [{ "op": "create_page", "name": "Temp Page" }],
        }),
    )
    .unwrap();
    let second_page = *tabs[0].doc.pages.last().unwrap();
    assert_ne!(second_page, first_page);
    tabs[0].set_page(second_page);
    tabs[0].fit_pending = false;

    // 1. Undo creating `second_page` must fall back to `first_page`.
    crate::editor::handle_wasm_mutation(&mut tabs, 1, "undo", &serde_json::json!({})).unwrap();
    assert_eq!(
        tabs[0].page, first_page,
        "undo removing active page must reselect fallback page"
    );
    assert!(tabs[0].fit_pending);

    // 2. Redo creating `second_page`, switch to it, and delete it via MCP apply_edits.
    crate::editor::handle_wasm_mutation(&mut tabs, 1, "redo", &serde_json::json!({})).unwrap();
    tabs[0].set_page(second_page);
    tabs[0].fit_pending = false;
    crate::editor::handle_wasm_mutation(
        &mut tabs,
        1,
        "apply_edits",
        &serde_json::json!({
            "ops": [{ "op": "delete_node", "target": second_page.to_string() }],
        }),
    )
    .unwrap();
    assert_eq!(
        tabs[0].page, first_page,
        "apply_edits deleting active page must reselect fallback page"
    );
    assert!(tabs[0].fit_pending);

    // 3. Undo deleting `second_page`, switch back to it, and redo deleting it.
    crate::editor::handle_wasm_mutation(&mut tabs, 1, "undo", &serde_json::json!({})).unwrap();
    tabs[0].set_page(second_page);
    tabs[0].fit_pending = false;
    crate::editor::handle_wasm_mutation(&mut tabs, 1, "redo", &serde_json::json!({})).unwrap();
    assert_eq!(
        tabs[0].page, first_page,
        "redo deleting active page must reselect fallback page"
    );
    assert!(tabs[0].fit_pending);
}

#[test]
fn paste_plain_text_containing_figma_marker_creates_text_layer() {
    use std::sync::Arc;
    use std::time::Duration;

    let path = crate::ui_tests::fixture("structure.fig");
    let doc = Arc::new(Document::open(&path).unwrap());
    let mut tab = Tab::new(1, path, doc, None, Duration::ZERO);

    let msg =
        crate::editor::paste_from_clipboard_or_text(&mut tab, Some("Review notes (figma) v2"))
            .expect("plain text containing (figma) must paste as a text layer");
    assert!(msg.contains("text"));
    let created = tab.selection.expect("new text layer selected");
    let node = tab.doc.node(created).unwrap();
    assert_eq!(node.kind, "TEXT");
    assert_eq!(
        node.data
            .path(&["textData", "characters"])
            .and_then(figstudio_fig::Val::as_str),
        Some("Review notes (figma) v2")
    );
}

#[test]
fn deleting_text_node_clears_text_select_hover_and_fit_node() {
    use std::sync::Arc;
    use std::time::Duration;

    let path = crate::ui_tests::fixture("structure.fig");
    let doc = Arc::new(Document::open(&path).unwrap());
    let page = doc.pages[0];
    let mut tab = Tab::new(1, path, doc, None, Duration::ZERO);

    let sibling = crate::editor::apply_tab_ops(
        &mut tab,
        &[shape("RECTANGLE", page, 40.0, 40.0, 80.0, 40.0)],
        Some("Create sibling"),
        None,
    )
    .unwrap()[0];
    let text_id = crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::CreateText {
            id: None,
            parent: page,
            x: 160.0,
            y: 40.0,
            characters: "Hello world".into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 16.0,
            fill_hex: "#000000".into(),
        }],
        Some("Create text"),
        None,
    )
    .unwrap()[0];

    // 1. Deleting the selected TEXT node on the same page must clear text_select, hover, and
    // fit_node so canvas gizmos and marquee selection are not locked out.
    tab.select(Some(text_id));
    tab.text_select = Some(crate::text_select::Selection {
        node: text_id,
        anchor: 0,
        head: 5,
    });
    tab.hover = Some(text_id);
    tab.fit_node = Some(text_id);
    crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::DeleteNode { target: text_id }],
        Some("Delete text"),
        None,
    )
    .unwrap();
    assert!(tab.selection.is_none());
    assert!(tab.inner.is_none());
    assert!(
        tab.text_select.is_none(),
        "deleting a selected TEXT node must clear text_select"
    );
    assert!(
        tab.hover.is_none(),
        "deleting a hovered node must clear hover"
    );
    assert!(
        tab.fit_node.is_none(),
        "deleting a fit_node target must clear fit_node"
    );

    // 2. Undoing creation of a TEXT node while text_select/hover/fit_node target it must clear
    // all three as well.
    assert!(crate::editor::undo_tab(&mut tab).unwrap().is_some());
    assert!(tab.doc.node(text_id).is_some());
    tab.select(Some(text_id));
    tab.text_select = Some(crate::text_select::Selection {
        node: text_id,
        anchor: 1,
        head: 4,
    });
    tab.hover = Some(text_id);
    tab.fit_node = Some(text_id);
    assert!(crate::editor::undo_tab(&mut tab).unwrap().is_some());
    assert!(tab.doc.node(text_id).is_none());
    assert!(tab.selection.is_none());
    assert!(tab.text_select.is_none());
    assert!(tab.hover.is_none());
    assert!(tab.fit_node.is_none());

    // 3. Deleting a non-selected hovered/fit_node sibling preserves the valid selection while
    // clearing dangling hover and fit_node targets.
    assert!(crate::editor::redo_tab(&mut tab).unwrap().is_some());
    tab.select(Some(sibling));
    tab.hover = Some(text_id);
    tab.fit_node = Some(text_id);
    crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::DeleteNode { target: text_id }],
        Some("Delete non-selected text"),
        None,
    )
    .unwrap();
    assert_eq!(tab.selection, Some(sibling));
    assert!(tab.hover.is_none());
    assert!(tab.fit_node.is_none());
}

#[test]
fn deleting_preview_screen_or_canvas_page_reconciles_preview_cleanly() {
    use figstudio_render::prototype::{self, Step};
    use std::sync::Arc;
    use std::time::Duration;

    let path = crate::ui_tests::fixture("structure.fig");
    let doc = Arc::new(Document::open(&path).unwrap());
    let first_page = doc.pages[0];
    let screen_a = prototype::start(&doc, first_page, None).expect("fixture has a frame");
    let mut tabs = vec![Tab::new(1, path, doc, None, Duration::ZERO)];

    // Add a second page with its own previewable frame.
    crate::editor::handle_wasm_mutation(
        &mut tabs,
        1,
        "apply_edits",
        &serde_json::json!({
            "ops": [{ "op": "create_page", "name": "Preview Page" }],
        }),
    )
    .unwrap();
    let second_page = *tabs[0].doc.pages.last().unwrap();
    assert_ne!(second_page, first_page);
    let screen_b = crate::editor::apply_tab_ops(
        &mut tabs[0],
        &[shape("FRAME", second_page, 100.0, 100.0, 320.0, 240.0)],
        Some("Create preview screen"),
        None,
    )
    .unwrap()[0];

    // 1. Deleting the active preview screen while its page survives stops preview and restores
    // the saved pre-preview page and view.
    tabs[0].set_page(second_page);
    let saved_view = crate::tab::View {
        zoom: 1.75,
        pan: egui::vec2(42.0, -18.0),
    };
    tabs[0].view = saved_view;
    assert!(tabs[0].start_preview(false));
    assert_eq!(tabs[0].preview.as_ref().unwrap().player.screen(), screen_b);
    crate::editor::handle_wasm_mutation(
        &mut tabs,
        1,
        "apply_edits",
        &serde_json::json!({
            "ops": [{ "op": "delete_node", "target": screen_b.to_string() }],
        }),
    )
    .unwrap();
    assert!(
        tabs[0].preview.is_none(),
        "deleting the active preview screen must stop preview"
    );
    assert_eq!(tabs[0].page, second_page);
    assert_eq!(tabs[0].view, saved_view);
    assert!(tabs[0].fit_node.is_none());

    // Restore screen_b for the remaining cases.
    crate::editor::handle_wasm_mutation(&mut tabs, 1, "undo", &serde_json::json!({})).unwrap();
    assert!(tabs[0].doc.node(screen_b).is_some());

    // 2. Deleting preview.canvas.0 while preview navigated to a surviving screen on another page
    // stops preview and leaves tab.page on a valid fallback page, never the deleted page.
    tabs[0].set_page(second_page);
    assert!(tabs[0].start_preview(false));
    assert!(tabs[0].preview_go(Some(Step::Navigate(screen_a))));
    assert_eq!(tabs[0].preview.as_ref().unwrap().player.screen(), screen_a);
    assert_eq!(tabs[0].preview.as_ref().unwrap().canvas.0, second_page);
    crate::editor::handle_wasm_mutation(
        &mut tabs,
        1,
        "apply_edits",
        &serde_json::json!({
            "ops": [{ "op": "delete_node", "target": second_page.to_string() }],
        }),
    )
    .unwrap();
    assert!(
        tabs[0].preview.is_none(),
        "deleting preview.canvas.0 must stop preview"
    );
    assert_eq!(tabs[0].page, first_page);
    assert!(tabs[0].fit_pending);
    tabs[0].stop_preview();
    assert_eq!(tabs[0].page, first_page);

    // 3. Deleting second_page when both preview.canvas.0 and preview.player.screen() live on it.
    crate::editor::handle_wasm_mutation(&mut tabs, 1, "undo", &serde_json::json!({})).unwrap();
    tabs[0].set_page(second_page);
    assert!(tabs[0].start_preview(false));
    crate::editor::handle_wasm_mutation(
        &mut tabs,
        1,
        "apply_edits",
        &serde_json::json!({
            "ops": [{ "op": "delete_node", "target": second_page.to_string() }],
        }),
    )
    .unwrap();
    assert!(tabs[0].preview.is_none());
    assert_eq!(tabs[0].page, first_page);
    assert!(tabs[0].fit_pending);
    assert!(tabs[0].fit_node.is_none());

    // 4. Direct stop_preview() fallback: even if preview.canvas.0 disappeared before stop_preview,
    // exiting preview never restores the deleted page.
    crate::editor::handle_wasm_mutation(&mut tabs, 1, "undo", &serde_json::json!({})).unwrap();
    tabs[0].set_page(second_page);
    assert!(tabs[0].start_preview(false));
    {
        let tab = &mut tabs[0];
        let doc_mut = Arc::make_mut(&mut tab.doc);
        execute_edit_ops(
            doc_mut,
            &mut tab.history,
            &[EditOp::DeleteNode {
                target: second_page,
            }],
            Some("Delete page directly"),
            None,
            false,
        )
        .unwrap();
    }
    tabs[0].stop_preview();
    assert!(tabs[0].preview.is_none());
    assert_eq!(
        tabs[0].page, first_page,
        "stop_preview must never restore a deleted preview.canvas.0 page"
    );
    assert!(tabs[0].fit_pending);
}
