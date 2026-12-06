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

#[test]
fn surviving_preview_refreshes_tile_doc_on_edits_paste_and_navigation() {
    use figstudio_render::prototype::{self, Layer, Step};
    use std::sync::Arc;
    use std::time::Duration;

    let path = crate::ui_tests::fixture("structure.fig");
    let doc = Arc::new(Document::open(&path).unwrap());
    let first_page = doc.pages[0];
    let screen_a = prototype::start(&doc, first_page, None).expect("fixture has a frame");
    let mut tabs = vec![Tab::new(1, path, doc, None, Duration::ZERO)];
    let screen_b = crate::editor::apply_tab_ops(
        &mut tabs[0],
        &[shape("FRAME", first_page, 800.0, 100.0, 320.0, 240.0)],
        Some("Create second screen"),
        None,
    )
    .unwrap()[0];
    let copy_source = crate::editor::apply_tab_ops(
        &mut tabs[0],
        &[shape("RECTANGLE", first_page, 20.0, 20.0, 40.0, 40.0)],
        Some("Create paste source"),
        None,
    )
    .unwrap()[0];
    let paste_html = figstudio_fig::clipboard::encode_clipboard_html(
        &tabs[0].doc,
        &[copy_source],
        1,
        None,
        None,
    )
    .unwrap();

    tabs[0].select(Some(screen_a));
    assert!(tabs[0].start_preview(false));
    let before_doc = tabs[0].tile_doc();
    assert_eq!(before_doc, tabs[0].doc.instance);

    // 1. A surviving edit on the previewed screen must advance preview.drawn.0 / tile_doc().
    crate::editor::handle_wasm_mutation(
        &mut tabs,
        1,
        "apply_edits",
        &serde_json::json!({
            "ops": [{ "op": "rename", "target": screen_a.to_string(), "name": "Edited Screen" }],
        }),
    )
    .unwrap();
    assert!(tabs[0].preview.is_some());
    assert_ne!(tabs[0].doc.instance, before_doc);
    assert_eq!(
        tabs[0].tile_doc(),
        tabs[0].doc.instance,
        "surviving apply_edits must refresh preview.drawn.0 to invalidate stale cached tiles"
    );

    // 2. Undo while preview survives must also advance tile_doc().
    let after_edit_doc = tabs[0].tile_doc();
    crate::editor::handle_wasm_mutation(&mut tabs, 1, "undo", &serde_json::json!({})).unwrap();
    assert!(tabs[0].preview.is_some());
    assert_ne!(tabs[0].doc.instance, after_edit_doc);
    assert_eq!(tabs[0].tile_doc(), tabs[0].doc.instance);

    // 3. MCP paste_from_figma while preview is active must reconcile preview.drawn.0 without
    // setting selection in preview mode.
    let before_paste_doc = tabs[0].tile_doc();
    crate::editor::handle_wasm_mutation(
        &mut tabs,
        1,
        "paste_from_figma",
        &serde_json::json!({
            "html": paste_html,
            "parentId": screen_a.to_string(),
        }),
    )
    .unwrap();
    assert!(tabs[0].preview.is_some());
    assert!(
        tabs[0].selection.is_none(),
        "paste_from_figma while Prototype Preview is active must not select the pasted layer"
    );
    assert_ne!(tabs[0].doc.instance, before_paste_doc);
    assert_eq!(
        tabs[0].tile_doc(),
        tabs[0].doc.instance,
        "paste_from_figma while Prototype Preview is active must refresh preview.drawn.0"
    );

    // 4. Surviving edit with non-empty prototype State (a variant swap) must still re-hash
    // preview.drawn.0 against the new doc.instance.
    assert!(tabs[0].preview_go(Some(Step::Swap {
        target: Layer::Node(screen_a),
        to: screen_b,
    })));
    let swapped_tile_doc = tabs[0].tile_doc();
    crate::editor::handle_wasm_mutation(
        &mut tabs,
        1,
        "apply_edits",
        &serde_json::json!({
            "ops": [{ "op": "rename", "target": screen_a.to_string(), "name": "Swapped Edit" }],
        }),
    )
    .unwrap();
    assert!(tabs[0].preview.is_some());
    assert_ne!(
        tabs[0].tile_doc(),
        swapped_tile_doc,
        "surviving edit with active prototype swaps must invalidate the hashed tile doc id"
    );

    // 5. Navigating via preview_go when doc.instance advanced without a State change must still
    // refresh preview.drawn.0.
    assert!(tabs[0].preview_go(None));
    assert_eq!(tabs[0].tile_doc(), tabs[0].doc.instance);
    {
        let tab = &mut tabs[0];
        let doc_mut = Arc::make_mut(&mut tab.doc);
        execute_edit_ops(
            doc_mut,
            &mut tab.history,
            &[EditOp::Rename {
                target: screen_b,
                name: "Direct Bump".into(),
            }],
            Some("Direct rename"),
            None,
            false,
        )
        .unwrap();
    }
    let bumped_instance = tabs[0].doc.instance;
    assert_ne!(tabs[0].tile_doc(), bumped_instance);
    assert!(tabs[0].preview_go(Some(Step::Navigate(screen_b))));
    assert_eq!(
        tabs[0].tile_doc(),
        bumped_instance,
        "preview_go must refresh preview.drawn.0 when doc.instance changed with equal State"
    );

    // 6. Outside preview, paste_from_figma still selects the first pasted root.
    tabs[0].stop_preview();
    let res = crate::editor::handle_wasm_mutation(
        &mut tabs,
        1,
        "paste_from_figma",
        &serde_json::json!({
            "html": paste_html,
            "parentId": first_page.to_string(),
        }),
    )
    .unwrap();
    let pasted = res.structured.unwrap()["pastedRootIds"][0]
        .as_str()
        .unwrap()
        .parse::<Guid>()
        .unwrap();
    assert_eq!(tabs[0].selection, Some(pasted));
}

#[test]
fn swapping_instance_clears_dangling_inner_text_select() {
    use figstudio_fig::resolve::{InstancePath, resolve_path};
    use std::sync::Arc;
    use std::time::Duration;

    let path = crate::ui_tests::fixture("structure.fig");
    let doc = Arc::new(Document::open(&path).unwrap());
    let page = doc.pages[0];
    let mut tab = Tab::new(1, path, doc, None, Duration::ZERO);

    let make_frame = |tab: &mut Tab, x: f64| {
        crate::editor::apply_tab_ops(
            tab,
            &[shape("FRAME", page, x, 500.0, 160.0, 80.0)],
            None,
            None,
        )
        .unwrap()[0]
    };
    let make_text = |tab: &mut Tab, parent: Guid, chars: &str| {
        crate::editor::apply_tab_ops(
            tab,
            &[EditOp::CreateText {
                id: None,
                parent,
                x: 8.0,
                y: 8.0,
                characters: chars.into(),
                font_family: "Inter".into(),
                font_style: "Regular".into(),
                font_size: 16.0,
                fill_hex: "#000000".into(),
            }],
            None,
            None,
        )
        .unwrap()[0]
    };

    // Component 1: TEXT child `text_1` defines `shared_key`.
    let frame_1 = make_frame(&mut tab, 0.0);
    let text_1 = make_text(&mut tab, frame_1, "First label");
    crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::CreateComponent { frame: frame_1 }],
        None,
        None,
    )
    .unwrap();
    let sym_1 = frame_1;
    let shared_key = tab.doc.node(text_1).unwrap().override_key();

    // Component 2: TEXT child `text_2` shares `shared_key`.
    let frame_2 = make_frame(&mut tab, 220.0);
    let text_2 = make_text(&mut tab, frame_2, "Second label");
    crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::CreateComponent { frame: frame_2 }],
        None,
        None,
    )
    .unwrap();
    let sym_2 = frame_2;

    // Component 3: RECTANGLE child `rect_3` shares `shared_key`.
    let frame_3 = make_frame(&mut tab, 440.0);
    let rect_3 = crate::editor::apply_tab_ops(
        &mut tab,
        &[shape("RECTANGLE", frame_3, 8.0, 8.0, 40.0, 20.0)],
        None,
        None,
    )
    .unwrap()[0];
    crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::CreateComponent { frame: frame_3 }],
        None,
        None,
    )
    .unwrap();
    let sym_3 = frame_3;

    // Give text_2 and rect_3 the same overrideKey as text_1 so `[inst, shared_key]` stays
    // resolvable across swaps (modeling Figma variant layers that reuse an override key).
    {
        let doc_mut = Arc::make_mut(&mut tab.doc);
        let mut nodes = doc_mut.nodes.clone();
        for n in &mut nodes {
            if n.id == text_2 || n.id == rect_3 {
                n.data.set("overrideKey", shared_key.to_val());
            }
        }
        doc_mut.set_nodes(nodes).unwrap();
    }

    let inst = crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::InstantiateComponent {
            symbol: sym_1,
            parent: page,
            x: 0.0,
            y: 700.0,
        }],
        None,
        None,
    )
    .unwrap()[0];
    let inner_path = InstancePath::new(vec![inst, shared_key]).unwrap();
    assert_eq!(resolve_path(&tab.doc, &inner_path).unwrap().node, text_1);

    // 1. Swapping sym_1 -> sym_2 keeps inner_path resolvable (to text_2 != text_1), so the
    // stale text_select targeting text_1 must be cleared.
    tab.select(Some(inst));
    tab.set_inner(Some(inner_path.clone()));
    tab.text_select = Some(crate::text_select::Selection {
        node: text_1,
        anchor: 0,
        head: 5,
    });
    crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::SwapInstance {
            instance: inst,
            symbol: sym_2,
        }],
        Some("Swap to text variant"),
        None,
    )
    .unwrap();
    assert_eq!(resolve_path(&tab.doc, &inner_path).unwrap().node, text_2);
    assert_eq!(tab.inner.as_ref(), Some(&inner_path));
    assert!(
        tab.text_select.is_none(),
        "text_select targeting old variant's text_1 must clear when inner resolves to text_2"
    );

    // 2. Swapping sym_2 -> sym_3 keeps inner_path resolvable (to RECTANGLE rect_3), so
    // text_select targeting text_2 must be cleared.
    tab.text_select = Some(crate::text_select::Selection {
        node: text_2,
        anchor: 0,
        head: 4,
    });
    crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::SwapInstance {
            instance: inst,
            symbol: sym_3,
        }],
        Some("Swap to rectangle variant"),
        None,
    )
    .unwrap();
    assert_eq!(resolve_path(&tab.doc, &inner_path).unwrap().node, rect_3);
    assert_eq!(tab.inner.as_ref(), Some(&inner_path));
    assert!(
        tab.text_select.is_none(),
        "text_select must clear when inner resolves to non-TEXT node rect_3"
    );

    // 3. Negative control: an unrelated edit while inner still resolves to text_1 keeps
    // text_select intact.
    crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::SwapInstance {
            instance: inst,
            symbol: sym_1,
        }],
        None,
        None,
    )
    .unwrap();
    let active_ts = crate::text_select::Selection {
        node: text_1,
        anchor: 1,
        head: 5,
    };
    tab.set_inner(Some(inner_path.clone()));
    tab.text_select = Some(active_ts);
    crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::Rename {
            target: sym_3,
            name: "Unrelated Rename".into(),
        }],
        None,
        None,
    )
    .unwrap();
    assert_eq!(tab.inner.as_ref(), Some(&inner_path));
    assert_eq!(tab.text_select, Some(active_ts));

    // 4. Mismatched outer selection (selection != inner.instance()) clears inner and text_select.
    tab.selection = Some(sym_3);
    tab.reconcile_page();
    assert!(tab.inner.is_none());
    assert!(tab.text_select.is_none());
}

#[test]
fn reparenting_nodes_to_another_page_clears_selection_hover_and_fit_node() {
    use std::sync::Arc;
    use std::time::Duration;

    let path = crate::ui_tests::fixture("structure.fig");
    let doc = Arc::new(Document::open(&path).unwrap());
    let page_1 = doc.pages[0];
    let mut tab = Tab::new(1, path, doc, None, Duration::ZERO);

    let page_2 = crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::CreatePage {
            id: None,
            name: "Second Page".into(),
        }],
        Some("Create second page"),
        None,
    )
    .unwrap()[0];
    let container = crate::editor::apply_tab_ops(
        &mut tab,
        &[shape("FRAME", page_1, 20.0, 20.0, 200.0, 200.0)],
        None,
        None,
    )
    .unwrap()[0];
    let rect = crate::editor::apply_tab_ops(
        &mut tab,
        &[shape("RECTANGLE", page_1, 40.0, 40.0, 60.0, 40.0)],
        None,
        None,
    )
    .unwrap()[0];
    let sibling = crate::editor::apply_tab_ops(
        &mut tab,
        &[shape("RECTANGLE", page_1, 140.0, 40.0, 60.0, 40.0)],
        None,
        None,
    )
    .unwrap()[0];

    // 1. Reparenting `rect` onto `page_2` while `tab.page == page_1` must clear selection,
    // fit_node, and reveal while keeping same-page `hover` on `sibling`.
    tab.select(Some(rect));
    tab.hover = Some(sibling);
    tab.fit_node = Some(rect);
    crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::Reparent {
            target: rect,
            new_parent: page_2,
            index: None,
        }],
        Some("Move rect to page 2"),
        None,
    )
    .unwrap();
    assert_eq!(tab.page, page_1);
    assert!(
        tab.selection.is_none(),
        "reparenting selection to another page must clear selection"
    );
    assert!(
        tab.fit_node.is_none(),
        "reparenting non-preview fit_node to another page must clear fit_node"
    );
    assert!(
        tab.reveal.is_none(),
        "reparenting reveal target to another page must clear reveal"
    );
    assert_eq!(tab.hover, Some(sibling));

    // 2. Reparenting the hovered node onto `page_2` clears `hover`.
    crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::Reparent {
            target: sibling,
            new_parent: page_2,
            index: None,
        }],
        Some("Move sibling to page 2"),
        None,
    )
    .unwrap();
    assert!(
        tab.hover.is_none(),
        "reparenting hovered node to another page must clear hover"
    );

    // 3. Negative control: reparenting within the SAME page keeps selection, hover, and fit_node.
    let child = crate::editor::apply_tab_ops(
        &mut tab,
        &[shape("RECTANGLE", page_1, 250.0, 40.0, 50.0, 50.0)],
        None,
        None,
    )
    .unwrap()[0];
    tab.select(Some(child));
    tab.hover = Some(child);
    tab.fit_node = Some(child);
    crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::Reparent {
            target: child,
            new_parent: container,
            index: None,
        }],
        Some("Reparent within page 1"),
        None,
    )
    .unwrap();
    assert_eq!(tab.selection, Some(child));
    assert_eq!(tab.hover, Some(child));
    assert_eq!(tab.fit_node, Some(child));
}

#[test]
fn deleting_earlier_preview_history_screen_prunes_history_for_back_and_restart() {
    use figstudio_render::prototype::Step;
    use std::sync::Arc;
    use std::time::Duration;

    let path = crate::ui_tests::fixture("structure.fig");
    let doc = Arc::new(Document::open(&path).unwrap());
    let first_page = doc.pages[0];
    let mut tab = Tab::new(1, path, doc, None, Duration::ZERO);

    let screen_a = crate::editor::apply_tab_ops(
        &mut tab,
        &[shape("FRAME", first_page, 100.0, 600.0, 320.0, 240.0)],
        None,
        None,
    )
    .unwrap()[0];
    let screen_b = crate::editor::apply_tab_ops(
        &mut tab,
        &[shape("FRAME", first_page, 500.0, 600.0, 320.0, 240.0)],
        None,
        None,
    )
    .unwrap()[0];
    let screen_c = crate::editor::apply_tab_ops(
        &mut tab,
        &[shape("FRAME", first_page, 900.0, 600.0, 320.0, 240.0)],
        None,
        None,
    )
    .unwrap()[0];

    // Start on screen_a, navigate to screen_b (`history = [screen_a, screen_b]`).
    tab.select(Some(screen_a));
    assert!(tab.start_preview(false));
    assert!(tab.preview_go(Some(Step::Navigate(screen_b))));
    assert!(tab.preview.as_ref().unwrap().player.can_go_back());

    // 1. Delete earlier screen_a while screen_b survives: history must prune screen_a so Back
    // and Restart cannot jump onto the deleted screen.
    crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::DeleteNode { target: screen_a }],
        Some("Delete earlier screen"),
        None,
    )
    .unwrap();
    assert!(tab.preview.is_some());
    assert_eq!(tab.preview.as_ref().unwrap().player.screen(), screen_b);
    assert!(
        !tab.preview.as_ref().unwrap().player.can_go_back(),
        "deleting the only earlier screen must remove it from preview history"
    );
    assert!(!tab.preview_go(Some(Step::Back)));
    assert_eq!(tab.preview.as_ref().unwrap().player.screen(), screen_b);
    assert!(!tab.preview_go(None));
    assert_eq!(
        tab.preview.as_ref().unwrap().player.screen(),
        screen_b,
        "Restart must not jump to a deleted earlier screen"
    );

    // 2. Navigate screen_b -> screen_c, then delete active screen_c while screen_b survives:
    // preview falls back to surviving screen_b and refreshes fit_node and tile_doc.
    assert!(tab.preview_go(Some(Step::Navigate(screen_c))));
    assert_eq!(tab.preview.as_ref().unwrap().player.screen(), screen_c);
    crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::DeleteNode { target: screen_c }],
        Some("Delete active screen with surviving history"),
        None,
    )
    .unwrap();
    assert!(tab.preview.is_some());
    assert_eq!(tab.preview.as_ref().unwrap().player.screen(), screen_b);
    assert_eq!(tab.fit_node, Some(screen_b));
    assert_eq!(tab.tile_doc(), tab.doc.instance);

    // 3. Deleting the last surviving screen stops preview cleanly.
    crate::editor::apply_tab_ops(
        &mut tab,
        &[EditOp::DeleteNode { target: screen_b }],
        Some("Delete last remaining screen"),
        None,
    )
    .unwrap();
    assert!(tab.preview.is_none());
}
