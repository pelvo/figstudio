//! The Annotations card: an annotation added from the card stores the text typed into it.

use egui_kittest::Harness;
use figstudio_fig::Guid;
use figstudio_fig::edit::EditOp;

use super::design::type_into;
use super::{click_label, harness_fixture};
use crate::App;

fn label_of(h: &Harness<'_, App>, id: Guid) -> Option<String> {
    h.state().tabs[0]
        .doc
        .node(id)?
        .data
        .get("annotations")?
        .items()
        .first()?
        .text("label")
        .map(str::to_string)
}

#[test]
fn an_annotation_added_from_the_card_stores_the_text_typed_into_it() {
    // shaders.fig's schema defines annotations; structure.fig's does not.
    let mut h = harness_fixture("shaders.fig", 1.0 / 60.0);
    h.state_mut().reduce_motion = true;
    let frame = {
        let tab = &mut h.state_mut().tabs[0];
        let page = tab.doc.pages[0];
        tab.set_page(page);
        let op = EditOp::CreateShape {
            id: None,
            kind: "FRAME".into(),
            parent: page,
            name: None,
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 100.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        };
        crate::editor::apply_tab_ops(tab, &[op], Some("test"), None).unwrap()[0]
    };
    h.state_mut().tabs[0].select(Some(frame));
    h.run_steps(3);

    click_label(&mut h, &mut Vec::new(), "Add annotation");
    assert_eq!(label_of(&h, frame).as_deref(), Some("Annotation"));

    type_into(&mut h, "Annotation 1 text", "Check padding");
    assert_eq!(label_of(&h, frame).as_deref(), Some("Check padding"));
}
