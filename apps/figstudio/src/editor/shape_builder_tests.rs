use std::sync::Arc;

use egui::{Event, Key, Modifiers};
use figstudio_fig::Document;
use figstudio_render::kurbo::Point;

use super::*;

fn tab_with_overlap() -> (Tab, Vec<Guid>) {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig");
    let doc = Document::open(path).unwrap();
    let mut tab = Tab::new(1, "t.fig".into(), Arc::new(doc), None);
    let page = tab.page;
    let ids = super::super::apply_tab_ops(
        &mut tab,
        &[
            EditOp::CreateShape {
                id: None,
                kind: "RECTANGLE".into(),
                parent: page,
                name: None,
                x: 20.0,
                y: 20.0,
                width: 30.0,
                height: 30.0,
                corner_radius: 0.0,
                fill_hex: None,
                count: None,
                star_inner_scale: None,
            },
            EditOp::CreateShape {
                id: None,
                kind: "RECTANGLE".into(),
                parent: page,
                name: None,
                x: 40.0,
                y: 20.0,
                width: 30.0,
                height: 30.0,
                corner_radius: 0.0,
                fill_hex: None,
                count: None,
                star_inner_scale: None,
            },
        ],
        None,
        None,
    )
    .unwrap();
    (tab, ids)
}

fn enter(tab: &mut Tab) {
    let ctx = egui::Context::default();
    ctx.begin_pass(egui::RawInput {
        events: vec![Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        ..Default::default()
    });
    keys(&ctx, tab);
    let _ = ctx.end_pass();
}

#[test]
fn shape_builder_click_commits_selects_and_undoes_one_edit() {
    let (mut tab, ids) = tab_with_overlap();
    tab.select(Some(ids[0]));
    tab.also = vec![ids[1]];
    begin(&mut tab, &ids).unwrap();
    pointer(&mut tab, Point::new(25.0, 25.0), false);
    assert_eq!(tab.shape_builder.as_ref().unwrap().selected.len(), 1);
    let undo_before = tab.history.undo_len();
    enter(&mut tab);
    let created = tab.selection.expect("created vector becomes selected");
    assert_eq!(tab.doc.node(created).unwrap().kind, "VECTOR");
    assert!(
        tab.vector_edit.is_none(),
        "Enter commits Shape Builder without entering point editing"
    );
    assert!(ids.iter().all(|id| tab.doc.node(*id).is_none()));
    assert_eq!(tab.history.undo_len(), undo_before + 1);
    crate::editor::undo_tab(&mut tab).unwrap();
    assert!(tab.doc.node(created).is_none());
    assert!(ids.iter().all(|id| tab.doc.node(*id).is_some()));
}

#[test]
fn shape_builder_cancels_when_selection_changes() {
    let (mut tab, ids) = tab_with_overlap();
    tab.select(Some(ids[0]));
    tab.also = vec![ids[1]];
    begin(&mut tab, &ids).unwrap();
    tab.select(None);
    assert!(keys(&egui::Context::default(), &mut tab));
    assert!(tab.shape_builder.is_none());
}
