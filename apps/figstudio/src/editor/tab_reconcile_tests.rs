//! Reconciliation tests for `Tab::reconcile_page`, `Tab::stop_preview`, `Tab::preview_go`,
//! MCP mutations (`handle_wasm_mutation`), and plain-text clipboard paste fallback.

use std::sync::Arc;
use std::time::Duration;

use figstudio_fig::edit::{EditOp, execute_edit_ops};
use figstudio_fig::resolve::{InstancePath, resolve_path};
use figstudio_fig::{Document, Guid, Val};
use figstudio_render::prototype::{self, Layer, Step};
use serde_json::{Value, json};

use crate::editor::{
    apply_tab_ops, handle_wasm_mutation, paste_from_clipboard_or_text, redo_tab, undo_tab,
};
use crate::tab::Tab;
use crate::text_select::Selection;

fn open_tab() -> Tab {
    let path = crate::ui_tests::fixture("structure.fig");
    let doc = Arc::new(Document::open(&path).unwrap());
    Tab::new(1, path, doc, None, Duration::ZERO)
}

fn shape_op(kind: &str, parent: Guid, x: f64, y: f64, w: f64, h: f64) -> EditOp {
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

fn apply(tab: &mut Tab, ops: &[EditOp]) -> Vec<Guid> {
    apply_tab_ops(tab, ops, None, None).unwrap()
}

fn make_shape(tab: &mut Tab, kind: &str, parent: Guid, x: f64, y: f64, w: f64, h: f64) -> Guid {
    apply(tab, &[shape_op(kind, parent, x, y, w, h)])[0]
}

fn make_text(tab: &mut Tab, parent: Guid, x: f64, y: f64, chars: &str) -> Guid {
    apply(
        tab,
        &[EditOp::CreateText {
            id: None,
            parent,
            x,
            y,
            characters: chars.into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 16.0,
            fill_hex: "#000000".into(),
        }],
    )[0]
}

fn mcp(tabs: &mut [Tab], tool: &str, args: Value) -> figstudio_mcp_core::output::Output {
    handle_wasm_mutation(tabs, 1, tool, &args).unwrap()
}

fn mcp_delete(tabs: &mut [Tab], target: Guid) {
    mcp(
        tabs,
        "apply_edits",
        json!({ "ops": [{ "op": "delete_node", "target": target.to_string() }] }),
    );
}

#[test]
fn mcp_delete_active_page_reconciles_tab_page_across_apply_undo_redo() {
    let mut tabs = vec![open_tab()];
    let first_page = tabs[0].page;

    mcp(
        &mut tabs,
        "apply_edits",
        json!({ "ops": [{ "op": "create_page", "name": "Temp Page" }] }),
    );
    let second_page = *tabs[0].doc.pages.last().unwrap();
    assert_ne!(second_page, first_page);
    tabs[0].set_page(second_page);
    tabs[0].fit_pending = false;

    // 1. Undo creating `second_page` falls back to `first_page`.
    mcp(&mut tabs, "undo", json!({}));
    assert_eq!(
        tabs[0].page, first_page,
        "undo removing active page must reselect fallback page"
    );
    assert!(tabs[0].fit_pending);

    // 2. Redo creating `second_page`, switch to it, and delete it via MCP apply_edits.
    mcp(&mut tabs, "redo", json!({}));
    tabs[0].set_page(second_page);
    tabs[0].fit_pending = false;
    mcp_delete(&mut tabs, second_page);
    assert_eq!(
        tabs[0].page, first_page,
        "apply_edits deleting active page must reselect fallback page"
    );
    assert!(tabs[0].fit_pending);

    // 3. Undo deleting `second_page`, switch back to it, and redo deleting it.
    mcp(&mut tabs, "undo", json!({}));
    tabs[0].set_page(second_page);
    tabs[0].fit_pending = false;
    mcp(&mut tabs, "redo", json!({}));
    assert_eq!(
        tabs[0].page, first_page,
        "redo deleting active page must reselect fallback page"
    );
    assert!(tabs[0].fit_pending);
}

#[test]
fn paste_plain_text_containing_figma_marker_creates_text_layer() {
    let mut tab = open_tab();
    let msg = paste_from_clipboard_or_text(&mut tab, Some("Review notes (figma) v2"))
        .expect("plain text containing (figma) must paste as a text layer");
    assert!(msg.contains("text"));
    let created = tab.selection.expect("new text layer selected");
    let node = tab.doc.node(created).unwrap();
    assert_eq!(node.kind, "TEXT");
    assert_eq!(
        node.data
            .path(&["textData", "characters"])
            .and_then(Val::as_str),
        Some("Review notes (figma) v2")
    );
}

#[test]
fn deleting_text_node_clears_text_select_hover_and_fit_node() {
    let mut tab = open_tab();
    let page = tab.page;
    let sibling = make_shape(&mut tab, "RECTANGLE", page, 40.0, 40.0, 80.0, 40.0);
    let text_id = make_text(&mut tab, page, 160.0, 40.0, "Hello world");

    let arm = |tab: &mut Tab, anchor: usize, head: usize| {
        tab.select(Some(text_id));
        tab.text_select = Some(Selection {
            node: text_id,
            anchor,
            head,
        });
        tab.hover = Some(text_id);
        tab.fit_node = Some(text_id);
    };

    // 1. Deleting the selected TEXT node clears selection, inner, text_select, hover, fit_node.
    arm(&mut tab, 0, 5);
    apply(&mut tab, &[EditOp::DeleteNode { target: text_id }]);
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

    // 2. Undoing creation of a TEXT node clears text_select, hover, and fit_node as well.
    assert!(undo_tab(&mut tab).unwrap().is_some());
    assert!(tab.doc.node(text_id).is_some());
    arm(&mut tab, 1, 4);
    assert!(undo_tab(&mut tab).unwrap().is_some());
    assert!(tab.doc.node(text_id).is_none());
    assert!(tab.selection.is_none());
    assert!(tab.text_select.is_none());
    assert!(tab.hover.is_none());
    assert!(tab.fit_node.is_none());

    // 3. Deleting a non-selected hovered/fit_node sibling preserves the valid selection.
    assert!(redo_tab(&mut tab).unwrap().is_some());
    tab.select(Some(sibling));
    tab.hover = Some(text_id);
    tab.fit_node = Some(text_id);
    apply(&mut tab, &[EditOp::DeleteNode { target: text_id }]);
    assert_eq!(tab.selection, Some(sibling));
    assert!(tab.hover.is_none());
    assert!(tab.fit_node.is_none());
}

#[test]
fn deleting_preview_screen_or_canvas_page_reconciles_preview_cleanly() {
    let mut tabs = vec![open_tab()];
    let first_page = tabs[0].page;
    let screen_a = prototype::start(&tabs[0].doc, first_page, None).expect("fixture has a frame");

    mcp(
        &mut tabs,
        "apply_edits",
        json!({ "ops": [{ "op": "create_page", "name": "Preview Page" }] }),
    );
    let second_page = *tabs[0].doc.pages.last().unwrap();
    assert_ne!(second_page, first_page);
    let screen_b = make_shape(
        &mut tabs[0],
        "FRAME",
        second_page,
        100.0,
        100.0,
        320.0,
        240.0,
    );

    // 1. Deleting the sole preview screen while its page survives stops preview and restores
    // saved page and view.
    tabs[0].set_page(second_page);
    let saved_view = crate::tab::View {
        zoom: 1.75,
        pan: egui::vec2(42.0, -18.0),
    };
    tabs[0].view = saved_view;
    assert!(tabs[0].start_preview(false));
    assert_eq!(tabs[0].preview.as_ref().unwrap().player.screen(), screen_b);
    mcp_delete(&mut tabs, screen_b);
    assert!(
        tabs[0].preview.is_none(),
        "deleting the active preview screen must stop preview"
    );
    assert_eq!(tabs[0].page, second_page);
    assert_eq!(tabs[0].view, saved_view);
    assert!(tabs[0].fit_node.is_none());

    mcp(&mut tabs, "undo", json!({}));
    assert!(tabs[0].doc.node(screen_b).is_some());

    // 2. Deleting preview.canvas.0 while viewing a surviving screen on another page stops preview
    // and falls back to first_page.
    tabs[0].set_page(second_page);
    assert!(tabs[0].start_preview(false));
    assert!(tabs[0].preview_go(Some(Step::Navigate(screen_a))));
    assert_eq!(tabs[0].preview.as_ref().unwrap().player.screen(), screen_a);
    assert_eq!(tabs[0].preview.as_ref().unwrap().canvas.0, second_page);
    mcp_delete(&mut tabs, second_page);
    assert!(
        tabs[0].preview.is_none(),
        "deleting preview.canvas.0 must stop preview"
    );
    assert_eq!(tabs[0].page, first_page);
    assert!(tabs[0].fit_pending);
    tabs[0].stop_preview();
    assert_eq!(tabs[0].page, first_page);

    // 3. Deleting second_page when both preview.canvas.0 and active screen live on it.
    mcp(&mut tabs, "undo", json!({}));
    tabs[0].set_page(second_page);
    assert!(tabs[0].start_preview(false));
    mcp_delete(&mut tabs, second_page);
    assert!(tabs[0].preview.is_none());
    assert_eq!(tabs[0].page, first_page);
    assert!(tabs[0].fit_pending);
    assert!(tabs[0].fit_node.is_none());

    // 4. Direct stop_preview() never restores a deleted preview.canvas.0 page.
    mcp(&mut tabs, "undo", json!({}));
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

    // 5. History pruning: deleting an earlier screen prunes Back/Restart history, and deleting an
    // active screen with surviving history falls back to the surviving screen.
    let hist_a = make_shape(
        &mut tabs[0],
        "FRAME",
        first_page,
        100.0,
        600.0,
        320.0,
        240.0,
    );
    let hist_b = make_shape(
        &mut tabs[0],
        "FRAME",
        first_page,
        500.0,
        600.0,
        320.0,
        240.0,
    );
    let hist_c = make_shape(
        &mut tabs[0],
        "FRAME",
        first_page,
        900.0,
        600.0,
        320.0,
        240.0,
    );
    tabs[0].select(Some(hist_a));
    assert!(tabs[0].start_preview(false));
    assert!(tabs[0].preview_go(Some(Step::Navigate(hist_b))));
    assert!(tabs[0].preview.as_ref().unwrap().player.can_go_back());

    apply(&mut tabs[0], &[EditOp::DeleteNode { target: hist_a }]);
    assert!(tabs[0].preview.is_some());
    assert_eq!(tabs[0].preview.as_ref().unwrap().player.screen(), hist_b);
    assert!(
        !tabs[0].preview.as_ref().unwrap().player.can_go_back(),
        "deleting the only earlier screen must remove it from preview history"
    );
    assert!(!tabs[0].preview_go(Some(Step::Back)));
    assert_eq!(tabs[0].preview.as_ref().unwrap().player.screen(), hist_b);
    assert!(!tabs[0].preview_go(None));
    assert_eq!(
        tabs[0].preview.as_ref().unwrap().player.screen(),
        hist_b,
        "Restart must not jump to a deleted earlier screen"
    );

    assert!(tabs[0].preview_go(Some(Step::Navigate(hist_c))));
    assert_eq!(tabs[0].preview.as_ref().unwrap().player.screen(), hist_c);
    apply(&mut tabs[0], &[EditOp::DeleteNode { target: hist_c }]);
    assert!(tabs[0].preview.is_some());
    assert_eq!(tabs[0].preview.as_ref().unwrap().player.screen(), hist_b);
    assert_eq!(tabs[0].fit_node, Some(hist_b));
    assert_eq!(tabs[0].tile_doc(), tabs[0].doc.instance);
}

#[test]
fn surviving_preview_refreshes_tile_doc_on_edits_paste_and_navigation() {
    let mut tabs = vec![open_tab()];
    let first_page = tabs[0].page;
    let screen_a = prototype::start(&tabs[0].doc, first_page, None).expect("fixture has a frame");
    let screen_b = make_shape(
        &mut tabs[0],
        "FRAME",
        first_page,
        800.0,
        100.0,
        320.0,
        240.0,
    );
    let copy_source = make_shape(
        &mut tabs[0],
        "RECTANGLE",
        first_page,
        20.0,
        20.0,
        40.0,
        40.0,
    );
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

    // 1. Surviving apply_edits advances tile_doc().
    mcp(
        &mut tabs,
        "apply_edits",
        json!({ "ops": [{ "op": "rename", "target": screen_a.to_string(), "name": "Edited Screen" }] }),
    );
    assert!(tabs[0].preview.is_some());
    assert_ne!(tabs[0].doc.instance, before_doc);
    assert_eq!(
        tabs[0].tile_doc(),
        tabs[0].doc.instance,
        "surviving apply_edits must refresh preview.drawn.0 to invalidate stale cached tiles"
    );

    // 2. Undo while preview survives advances tile_doc().
    let after_edit_doc = tabs[0].tile_doc();
    mcp(&mut tabs, "undo", json!({}));
    assert!(tabs[0].preview.is_some());
    assert_ne!(tabs[0].doc.instance, after_edit_doc);
    assert_eq!(tabs[0].tile_doc(), tabs[0].doc.instance);

    // 3. MCP paste_from_figma in preview refreshes tile_doc() without selecting pasted root.
    let before_paste_doc = tabs[0].tile_doc();
    mcp(
        &mut tabs,
        "paste_from_figma",
        json!({ "html": paste_html, "parentId": screen_a.to_string() }),
    );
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

    // 4. Surviving edit with active Step::Swap re-hashes preview.drawn.0 against new doc.instance.
    assert!(tabs[0].preview_go(Some(Step::Swap {
        target: Layer::Node(screen_a),
        to: screen_b,
    })));
    let swapped_tile_doc = tabs[0].tile_doc();
    mcp(
        &mut tabs,
        "apply_edits",
        json!({ "ops": [{ "op": "rename", "target": screen_a.to_string(), "name": "Swapped Edit" }] }),
    );
    assert!(tabs[0].preview.is_some());
    assert_ne!(
        tabs[0].tile_doc(),
        swapped_tile_doc,
        "surviving edit with active prototype swaps must invalidate the hashed tile doc id"
    );

    // 5. Navigating via preview_go refreshes preview.drawn.0 when doc.instance advanced with equal State.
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

    // 6. Outside preview, paste_from_figma selects the first pasted root.
    tabs[0].stop_preview();
    let res = mcp(
        &mut tabs,
        "paste_from_figma",
        json!({ "html": paste_html, "parentId": first_page.to_string() }),
    );
    let pasted = res.structured.unwrap()["pastedRootIds"][0]
        .as_str()
        .unwrap()
        .parse::<Guid>()
        .unwrap();
    assert_eq!(tabs[0].selection, Some(pasted));
}

#[test]
fn swapping_instance_clears_dangling_inner_text_select() {
    let mut tab = open_tab();
    let page = tab.page;

    let make_component = |tab: &mut Tab, x: f64, text: Option<&str>| {
        let frame = make_shape(tab, "FRAME", page, x, 500.0, 160.0, 80.0);
        let child = match text {
            Some(chars) => make_text(tab, frame, 8.0, 8.0, chars),
            None => make_shape(tab, "RECTANGLE", frame, 8.0, 8.0, 40.0, 20.0),
        };
        apply(tab, &[EditOp::CreateComponent { frame }]);
        (frame, child)
    };

    let (sym_1, text_1) = make_component(&mut tab, 0.0, Some("First label"));
    let shared_key = tab.doc.node(text_1).unwrap().override_key();
    let (sym_2, text_2) = make_component(&mut tab, 220.0, Some("Second label"));
    let (sym_3, rect_3) = make_component(&mut tab, 440.0, None);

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

    let inst = apply(
        &mut tab,
        &[EditOp::InstantiateComponent {
            symbol: sym_1,
            parent: page,
            x: 0.0,
            y: 700.0,
        }],
    )[0];
    let inner_path = InstancePath::new(vec![inst, shared_key]).unwrap();
    assert_eq!(resolve_path(&tab.doc, &inner_path).unwrap().node, text_1);

    // 1. Swapping sym_1 -> sym_2 resolves inner_path to text_2 != text_1 -> clears text_select.
    tab.select(Some(inst));
    tab.set_inner(Some(inner_path.clone()));
    tab.text_select = Some(Selection {
        node: text_1,
        anchor: 0,
        head: 5,
    });
    apply(
        &mut tab,
        &[EditOp::SwapInstance {
            instance: inst,
            symbol: sym_2,
        }],
    );
    assert_eq!(resolve_path(&tab.doc, &inner_path).unwrap().node, text_2);
    assert_eq!(tab.inner.as_ref(), Some(&inner_path));
    assert!(
        tab.text_select.is_none(),
        "text_select targeting old variant's text_1 must clear when inner resolves to text_2"
    );

    // 2. Swapping sym_2 -> sym_3 resolves inner_path to non-TEXT rect_3 -> clears text_select.
    tab.text_select = Some(Selection {
        node: text_2,
        anchor: 0,
        head: 4,
    });
    apply(
        &mut tab,
        &[EditOp::SwapInstance {
            instance: inst,
            symbol: sym_3,
        }],
    );
    assert_eq!(resolve_path(&tab.doc, &inner_path).unwrap().node, rect_3);
    assert_eq!(tab.inner.as_ref(), Some(&inner_path));
    assert!(
        tab.text_select.is_none(),
        "text_select must clear when inner resolves to non-TEXT node rect_3"
    );

    // 3. Negative control: unrelated rename while inner still resolves to text_1 keeps text_select.
    apply(
        &mut tab,
        &[EditOp::SwapInstance {
            instance: inst,
            symbol: sym_1,
        }],
    );
    let active_ts = Selection {
        node: text_1,
        anchor: 1,
        head: 5,
    };
    tab.set_inner(Some(inner_path.clone()));
    tab.text_select = Some(active_ts);
    apply(
        &mut tab,
        &[EditOp::Rename {
            target: sym_3,
            name: "Unrelated Rename".into(),
        }],
    );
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
    let mut tab = open_tab();
    let page_1 = tab.page;
    let page_2 = apply(
        &mut tab,
        &[EditOp::CreatePage {
            id: None,
            name: "Second Page".into(),
        }],
    )[0];
    let container = make_shape(&mut tab, "FRAME", page_1, 20.0, 20.0, 200.0, 200.0);
    let rect = make_shape(&mut tab, "RECTANGLE", page_1, 40.0, 40.0, 60.0, 40.0);
    let sibling = make_shape(&mut tab, "RECTANGLE", page_1, 140.0, 40.0, 60.0, 40.0);

    // 1. Reparenting `rect` to `page_2` clears selection, fit_node, reveal; keeps same-page hover.
    tab.select(Some(rect));
    tab.hover = Some(sibling);
    tab.fit_node = Some(rect);
    apply(
        &mut tab,
        &[EditOp::Reparent {
            keep_position: false,
            target: rect,
            new_parent: page_2,
            index: None,
        }],
    );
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
    apply(
        &mut tab,
        &[EditOp::Reparent {
            keep_position: false,
            target: sibling,
            new_parent: page_2,
            index: None,
        }],
    );
    assert!(
        tab.hover.is_none(),
        "reparenting hovered node to another page must clear hover"
    );

    // 3. Negative control: reparenting within the SAME page preserves selection, hover, fit_node.
    let child = make_shape(&mut tab, "RECTANGLE", page_1, 250.0, 40.0, 50.0, 50.0);
    tab.select(Some(child));
    tab.hover = Some(child);
    tab.fit_node = Some(child);
    apply(
        &mut tab,
        &[EditOp::Reparent {
            keep_position: false,
            target: child,
            new_parent: container,
            index: None,
        }],
    );
    assert_eq!(tab.selection, Some(child));
    assert_eq!(tab.hover, Some(child));
    assert_eq!(tab.fit_node, Some(child));
}
