//! Styles on the Design cards: a card's style button creates, binds, updates, renames and
//! deletes styles of its kind, and a bound card shows its style's name with Detach.
use figstudio_fig::Val;
use figstudio_fig::edit::{EditOp, EffectSpec, GridSpec, StyleKind};

use super::design::type_into;
use super::multi_select::layout;
use super::*;

fn ops(h: &mut Harness<'_, App>, ops: &[EditOp]) -> Vec<Guid> {
    let ids = crate::editor::apply_tab_ops(&mut h.state_mut().tabs[0], ops, None, None).unwrap();
    h.run_steps(2);
    ids
}

fn data(h: &Harness<'_, App>, id: Guid) -> Val {
    h.state().tabs[0]
        .doc
        .node(id)
        .unwrap()
        .data
        .clone()
        .into_owned()
}

/// The style a layer's `field` (`styleIdForFill` and the like) refers to.
fn bound(h: &Harness<'_, App>, id: Guid, field: &str) -> Option<Guid> {
    let value = data(h, id);
    value.get(field)?.get("guid").and_then(Val::as_guid)
}

/// The local style named `name`.
fn style_named(h: &Harness<'_, App>, name: &str) -> Option<Guid> {
    h.state().tabs[0]
        .doc
        .nodes
        .iter()
        .find(|n| n.data.text("styleType").is_some() && n.name == name)
        .map(|n| n.id)
}

/// Clicks `label` as a pointer does: egui only reports a click on a widget it has already
/// found under the pointer, so the pointer rests on it for a frame first. A popover then
/// needs a sizing frame before its content is visible, so the frames after the click run on.
fn press(h: &mut Harness<'_, App>, label: &str) {
    reveal(h, label);
    h.get_by_label(label).hover();
    h.run_steps(2);
    h.get_by_label(label).click();
    h.run_steps(4);
}

/// Opens the style popover of a card (its button is labelled "Fill styles" and the like),
/// unless it is already open.
fn open_styles(h: &mut Harness<'_, App>, button: &str) {
    reveal(h, button);
    if h.query_by_label("Create style").is_none() {
        press(h, button);
    }
}

fn select(h: &mut Harness<'_, App>, id: Guid) {
    h.state_mut().tabs[0].select(Some(id));
    h.run_steps(3);
}

/// Layers a and b, with a fill style "Brand" made from a and bound to b, through the engine.
fn bound_pair(h: &mut Harness<'_, App>) -> (Guid, Guid, Guid) {
    let (a, b, _) = layout(h);
    let style = ops(
        h,
        &[EditOp::CreateStyle {
            kind: StyleKind::Paint,
            name: "Brand".into(),
            from_node: Some(a),
            paints: None,
            effects: None,
        }],
    )[0];
    ops(
        h,
        &[EditOp::BindStyle {
            target: b,
            slot: "fill".into(),
            style: Some(style),
        }],
    );
    (a, b, style)
}

#[test]
fn a_paint_style_is_created_bound_updated_renamed_and_detached_from_the_fill_card() {
    let mut h = harness();
    let (a, b, _) = layout(&mut h);
    let original = data(&h, a)
        .get("fillPaints")
        .map(|v| v.clone().into_owned());

    select(&mut h, a);
    open_styles(&mut h, "Fill styles");
    type_into(&mut h, "New style name", "Brand");
    press(&mut h, "Create style");
    let style = style_named(&h, "Brand").expect("the popover created the style");
    assert_eq!(
        bound(&h, a, "styleIdForFill"),
        None,
        "create leaves the layer as it was"
    );

    select(&mut h, b);
    open_styles(&mut h, "Fill styles");
    press(&mut h, "Brand");
    assert_eq!(bound(&h, b, "styleIdForFill"), Some(style));
    assert!(h.query_by_label("Detach style").is_some());

    // Change the colour on a, then update the style from it: the bound layer b follows.
    select(&mut h, a);
    type_into(&mut h, "Fill colour hex", "#FF0000");
    open_styles(&mut h, "Fill styles");
    press(&mut h, "Update Brand from selection");
    let red = data(&h, a)
        .get("fillPaints")
        .map(|v| v.clone().into_owned());
    assert_ne!(red, original, "the colour changed");
    assert_eq!(
        data(&h, b)
            .get("fillPaints")
            .map(|v| v.clone().into_owned()),
        red
    );

    // Rename it from the popover.
    open_styles(&mut h, "Fill styles");
    type_into(&mut h, "Rename Brand", "Brand 2");
    assert_eq!(h.state().tabs[0].doc.node(style).unwrap().name, "Brand 2");

    // Detach: b keeps the colour it had and no longer refers to the style.
    select(&mut h, b);
    press(&mut h, "Detach style");
    assert_eq!(bound(&h, b, "styleIdForFill"), None);
    assert_eq!(
        data(&h, b)
            .get("fillPaints")
            .map(|v| v.clone().into_owned()),
        red
    );
}

#[test]
fn deleting_a_bound_paint_style_detaches_its_layers_and_keeps_their_colour() {
    let mut h = harness();
    let (_, b, style) = bound_pair(&mut h);
    let before = data(&h, b)
        .get("fillPaints")
        .map(|v| v.clone().into_owned());

    select(&mut h, b);
    open_styles(&mut h, "Fill styles");
    press(&mut h, "Delete Brand");
    assert!(
        h.state().tabs[0].doc.node(style).is_none(),
        "the style is gone"
    );
    assert_eq!(bound(&h, b, "styleIdForFill"), None);
    assert_eq!(
        data(&h, b)
            .get("fillPaints")
            .map(|v| v.clone().into_owned()),
        before
    );
}

#[test]
fn a_mixed_selection_shows_mixed_as_its_style_and_no_detach() {
    let mut h = harness();
    let (a, b, _) = bound_pair(&mut h);
    h.state_mut().tabs[0].select_all_of(&[a, b]);
    h.run_steps(3);
    // a is unbound and b is bound: the style row reads Mixed and offers no Detach.
    assert!(h.query_by_label("Style name Mixed").is_some());
    assert!(h.query_by_label("Brand").is_none());
    assert!(h.query_by_label("Detach style").is_none());
}

#[test]
fn a_mixed_text_selection_shows_mixed_for_its_text_style() {
    let mut h = harness();
    let (_, _, _) = layout(&mut h);
    let page = h.state().tabs[0].page;
    // Two identical texts on one spot, so only their text styles differ.
    let text = || EditOp::CreateText {
        id: None,
        parent: page,
        x: 0.0,
        y: 0.0,
        characters: "Sample".into(),
        font_family: "Inter".into(),
        font_style: "Regular".into(),
        font_size: 24.0,
        fill_hex: "#000000".into(),
    };
    let texts = ops(&mut h, &[text(), text()]);
    let style = |name: &str, from: Guid| EditOp::CreateStyle {
        kind: StyleKind::Text,
        name: name.into(),
        from_node: Some(from),
        paints: None,
        effects: None,
    };
    let styles = ops(
        &mut h,
        &[style("Heading", texts[0]), style("Caption", texts[1])],
    );
    ops(
        &mut h,
        &[
            EditOp::BindStyle {
                target: texts[0],
                slot: "text".into(),
                style: Some(styles[0]),
            },
            EditOp::BindStyle {
                target: texts[1],
                slot: "text".into(),
                style: Some(styles[1]),
            },
        ],
    );

    select(&mut h, texts[0]);
    assert!(
        h.query_by_label("Style name Mixed").is_none(),
        "one style is not mixed"
    );
    assert!(h.query_by_label("Detach style").is_some());

    h.state_mut().tabs[0].select_all_of(&texts);
    h.run_steps(3);
    assert!(
        h.query_by_label("Style name Mixed").is_some(),
        "two styles read Mixed"
    );
    assert!(h.query_by_label("Detach style").is_none());
}

#[test]
fn a_text_style_is_created_from_a_text_layer_and_bound_to_another() {
    let mut h = harness();
    let (_, _, _) = layout(&mut h);
    let page = h.state().tabs[0].page;
    let text = |x: f64| EditOp::CreateText {
        id: None,
        parent: page,
        x,
        y: 0.0,
        characters: "Sample".into(),
        font_family: "Inter".into(),
        font_style: "Regular".into(),
        font_size: 24.0,
        fill_hex: "#000000".into(),
    };
    let texts = ops(&mut h, &[text(0.0), text(200.0)]);
    let (t1, t2) = (texts[0], texts[1]);

    select(&mut h, t1);
    open_styles(&mut h, "Text styles");
    type_into(&mut h, "New style name", "Heading");
    press(&mut h, "Create style");
    let style = style_named(&h, "Heading").expect("the text style exists");
    assert_eq!(
        h.state().tabs[0]
            .doc
            .node(style)
            .unwrap()
            .data
            .text("styleType"),
        Some("TEXT")
    );

    select(&mut h, t2);
    open_styles(&mut h, "Text styles");
    press(&mut h, "Heading");
    assert_eq!(bound(&h, t2, "styleIdForText"), Some(style));
}

#[test]
fn an_effect_style_is_created_from_a_layer_and_bound_to_another() {
    let mut h = harness();
    let (a, b, _) = layout(&mut h);
    ops(
        &mut h,
        &[EditOp::AddEffect {
            target: a,
            effect: EffectSpec::LayerBlur {
                radius: 6.0,
                visible: None,
            },
            index: None,
        }],
    );

    select(&mut h, a);
    open_styles(&mut h, "Effects styles");
    type_into(&mut h, "New style name", "Soft focus");
    press(&mut h, "Create style");
    let style = style_named(&h, "Soft focus").expect("the effect style exists");

    select(&mut h, b);
    open_styles(&mut h, "Effects styles");
    press(&mut h, "Soft focus");
    assert_eq!(bound(&h, b, "styleIdForEffect"), Some(style));
    assert_eq!(
        data(&h, b).get("effects").map(|v| v.clone().into_owned()),
        h.state().tabs[0]
            .doc
            .node(style)
            .unwrap()
            .data
            .get("effects")
            .map(|v| v.clone().into_owned())
    );
}

#[test]
fn a_grid_style_is_created_from_a_frame_and_bound_to_another() {
    let mut h = harness();
    let (_, _, frame) = layout(&mut h);
    let page = h.state().tabs[0].page;
    let other = ops(
        &mut h,
        &[EditOp::CreateShape {
            id: None,
            kind: "FRAME".into(),
            parent: page,
            name: None,
            x: 300.0,
            y: 0.0,
            width: 60.0,
            height: 40.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        }],
    )[0];
    ops(
        &mut h,
        &[EditOp::SetLayoutGrids {
            target: frame,
            grids: vec![GridSpec::Grid {
                size: 8.0,
                hex: None,
                visible: None,
            }],
        }],
    );

    select(&mut h, frame);
    open_styles(&mut h, "Layout grid styles");
    type_into(&mut h, "New style name", "Spacing");
    press(&mut h, "Create style");
    let style = style_named(&h, "Spacing").expect("the grid style exists");

    select(&mut h, other);
    open_styles(&mut h, "Layout grid styles");
    press(&mut h, "Spacing");
    assert_eq!(bound(&h, other, "styleIdForGrid"), Some(style));
}
