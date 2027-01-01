//! Components and assets on the real app: the Assets tab places components, applies styles
//! and edits variables; the Design panel sets instance properties and variants, defines a
//! component's properties and binds a layer to one.
use figstudio_fig::Val;
use figstudio_fig::edit::component_props::component_props;
use figstudio_fig::edit::instances::ComponentPropVal;
use figstudio_fig::edit::{ComponentPropKind, EditOp, Txn};

use super::design::type_into;
use super::multi_select::layout;
use super::*;

fn ops(h: &mut Harness<'_, App>, ops: &[EditOp]) -> Vec<Guid> {
    let ids = crate::editor::apply_tab_ops(&mut h.state_mut().tabs[0], ops, None, None).unwrap();
    h.run_steps(2);
    ids
}

fn click(h: &mut Harness<'_, App>, label: &str) {
    reveal(h, label);
    h.get_by_label(label).click();
    h.run_steps(3);
}

fn show_assets(h: &mut Harness<'_, App>) {
    h.get_by_label("Assets tab").click();
    h.run_steps(3);
}

#[test]
fn a_design_field_binds_and_unbinds_a_variable_in_one_undo_step() {
    use figstudio_fig::edit::variables::{VarType, VarValue};

    let mut h = harness();
    let (target, _, _) = layout(&mut h);
    let collection = ops(
        &mut h,
        &[EditOp::CreateVariableCollection {
            name: "Theme".into(),
            modes: vec![],
        }],
    )[0];
    let variable = ops(
        &mut h,
        &[EditOp::CreateVariable {
            collection,
            name: "Opacity token".into(),
            kind: VarType::Number,
            value: VarValue::Number(40.0),
        }],
    )[0];
    h.state_mut().tabs[0].select(Some(target));
    h.run_steps(3);
    // Variable binding starts folded.
    click(&mut h, "Variable binding");
    click(&mut h, "Variable for Opacity");
    h.get_by_label("Theme / Opacity token").click();
    h.run_steps(3);
    let tab = &mut h.state_mut().tabs[0];
    let reopened = figstudio_fig::Document::from_bytes(&tab.doc.to_bytes().unwrap()).unwrap();
    let entries = reopened
        .node(target)
        .unwrap()
        .data
        .path(&["variableConsumptionMap", "entries"])
        .unwrap();
    assert_eq!(
        entries.items()[0]
            .path(&["variableData", "value", "alias", "guid"])
            .and_then(figstudio_fig::Val::as_guid),
        Some(variable)
    );
    assert!(
        (tab.doc
            .node(target)
            .unwrap()
            .data
            .num("opacity")
            .unwrap_or_default() as f64
            - 0.4)
            .abs()
            < 1e-5
    );
    click(&mut h, "Variable for Opacity");
    h.get_by_label("Unbound").click();
    h.run_steps(3);
    let tab = &mut h.state_mut().tabs[0];
    let data = &tab.doc.node(target).unwrap().data;
    assert!(
        data.path(&["variableConsumptionMap", "entries"])
            .unwrap()
            .items()
            .is_empty()
    );
    assert_eq!(data.num("opacity"), Some(0.4));
    crate::editor::undo_tab(tab).unwrap();
    assert_eq!(
        tab.doc
            .node(target)
            .unwrap()
            .data
            .path(&["variableConsumptionMap", "entries"]),
        Some(entries)
    );
    crate::editor::undo_tab(tab).unwrap();
    assert!(
        tab.doc
            .node(target)
            .unwrap()
            .data
            .get("variableConsumptionMap")
            .is_none()
    );
}

#[test]
fn a_corner_radius_offers_only_the_variables_its_scopes_allow_and_binds_one() {
    use figstudio_fig::edit::BindField;
    use figstudio_fig::edit::variables::{VarScope, VarType, VarValue};

    let mut h = harness();
    let (target, _, _) = layout(&mut h);
    let collection = ops(
        &mut h,
        &[EditOp::CreateVariableCollection {
            name: "Theme".into(),
            modes: vec![],
        }],
    )[0];
    let radius = ops(
        &mut h,
        &[EditOp::CreateVariable {
            collection,
            name: "Radius token".into(),
            kind: VarType::Number,
            value: VarValue::Number(12.0),
        }],
    )[0];
    let gap = ops(
        &mut h,
        &[EditOp::CreateVariable {
            collection,
            name: "Gap token".into(),
            kind: VarType::Number,
            value: VarValue::Number(8.0),
        }],
    )[0];
    ops(
        &mut h,
        &[
            EditOp::SetVariableScopes {
                variable: radius,
                scopes: vec![VarScope::CornerRadius],
            },
            EditOp::SetVariableScopes {
                variable: gap,
                scopes: vec![VarScope::Gap],
            },
        ],
    );
    h.state_mut().tabs[0].select(Some(target));
    h.run_steps(3);
    click(&mut h, "Bind variable to Corner radius");
    assert!(h.query_by_label("Theme / Gap token").is_none());
    assert!(h.query_by_label("Theme / Radius token").is_some());
    h.get_by_label("Theme / Radius token").click();
    h.run_steps(3);
    let data = &h.state().tabs[0].doc.node(target).unwrap().data;
    assert_eq!(BindField::CornerRadius.bound_variable(data), Some(radius));
    assert_eq!(data.num("cornerRadius"), Some(12.0));
    click(&mut h, "Unbind Corner radius");
    let data = &h.state().tabs[0].doc.node(target).unwrap().data;
    assert_eq!(BindField::CornerRadius.bound_variable(data), None);
    assert_eq!(data.num("cornerRadius"), Some(12.0));
}

#[test]
fn a_fill_colour_offers_only_the_colour_variables_its_scopes_allow() {
    use figstudio_fig::edit::variables::{VarScope, VarType, VarValue};
    use figstudio_fig::edit::{PaintSlot, PaintSpec};

    let mut h = harness();
    let (target, _, _) = layout(&mut h);
    let collection = ops(
        &mut h,
        &[EditOp::CreateVariableCollection {
            name: "Theme".into(),
            modes: vec![],
        }],
    )[0];
    let fill = ops(
        &mut h,
        &[EditOp::CreateVariable {
            collection,
            name: "Fill token".into(),
            kind: VarType::Color,
            value: VarValue::Color("#FF0000".into()),
        }],
    )[0];
    let stroke = ops(
        &mut h,
        &[EditOp::CreateVariable {
            collection,
            name: "Stroke token".into(),
            kind: VarType::Color,
            value: VarValue::Color("#00FF00".into()),
        }],
    )[0];
    ops(
        &mut h,
        &[
            EditOp::SetVariableScopes {
                variable: fill,
                scopes: vec![VarScope::AllFills],
            },
            EditOp::SetVariableScopes {
                variable: stroke,
                scopes: vec![VarScope::Stroke],
            },
        ],
    );
    h.state_mut().tabs[0].select(Some(target));
    h.run_steps(3);
    click(&mut h, "Bind variable to Fill");
    assert!(h.query_by_label("Theme / Fill token").is_some());
    assert!(
        h.query_by_label("Theme / Stroke token").is_none(),
        "a stroke-only variable does not drive a fill"
    );
    ops(
        &mut h,
        &[EditOp::AddPaint {
            target,
            slot: PaintSlot::Stroke,
            paint: PaintSpec::Solid {
                hex: "#000000".into(),
                opacity: None,
                visible: None,
                blend_mode: None,
            },
            index: None,
        }],
    );
    click(&mut h, "Bind variable to Stroke");
    assert!(h.query_by_label("Theme / Stroke token").is_some());
    assert!(
        h.query_by_label("Theme / Fill token").is_none(),
        "a fill-only variable does not drive a stroke"
    );
}

#[test]
fn a_fill_colour_binds_a_variable_and_unbind_keeps_the_colour() {
    use figstudio_fig::edit::variables::{VarScope, VarType, VarValue};

    let mut h = harness();
    let (target, _, _) = layout(&mut h);
    let collection = ops(
        &mut h,
        &[EditOp::CreateVariableCollection {
            name: "Theme".into(),
            modes: vec![],
        }],
    )[0];
    let fill = ops(
        &mut h,
        &[EditOp::CreateVariable {
            collection,
            name: "Fill token".into(),
            kind: VarType::Color,
            value: VarValue::Color("#FF0000".into()),
        }],
    )[0];
    ops(
        &mut h,
        &[EditOp::SetVariableScopes {
            variable: fill,
            scopes: vec![VarScope::AllFills],
        }],
    );
    h.state_mut().tabs[0].select(Some(target));
    h.run_steps(3);
    click(&mut h, "Bind variable to Fill");
    h.get_by_label("Theme / Fill token").click();
    h.run_steps(3);
    // The paint stores the variable and takes its colour.
    let paint = |h: &Harness<'_, App>| {
        h.state().tabs[0]
            .doc
            .node(target)
            .unwrap()
            .data
            .get("fillPaints")
            .unwrap()
            .items()[0]
            .clone()
            .into_owned()
    };
    let bound = paint(&h);
    assert_eq!(
        bound
            .path(&["colorVar", "value", "alias", "guid"])
            .and_then(figstudio_fig::Val::as_guid),
        Some(fill)
    );
    let rgb = |p: &figstudio_fig::Val| {
        let c = p.get("color").unwrap();
        (
            c.num("r").unwrap(),
            c.num("g").unwrap(),
            c.num("b").unwrap(),
        )
    };
    assert_eq!(rgb(&bound), (1.0, 0.0, 0.0));
    click(&mut h, "Unbind Fill");
    let unbound = paint(&h);
    assert!(unbound.path(&["colorVar"]).is_none());
    assert_eq!(
        rgb(&unbound),
        (1.0, 0.0, 0.0),
        "unbinding keeps the last colour"
    );
}

#[test]
fn the_variables_button_opens_the_assets_variables_section() {
    let mut h = harness();
    layout(&mut h);
    h.state_mut().show_left = false;
    h.run_steps(3);
    assert!(h.query_by_label("+ Collection").is_none());
    h.get_by_label("Variables").click();
    h.run_steps(3);
    assert!(
        h.query_by_label("+ Collection").is_some(),
        "the Variables section is open and the sidebar shows the Assets tab"
    );
}

#[test]
fn a_fill_style_can_be_created_from_the_selected_layer() {
    let mut h = harness();
    let (target, other, _) = layout(&mut h);
    show_assets(&mut h);
    assert!(
        h.query_by_label("Create fill style from selection")
            .is_none()
    );
    h.state_mut().tabs[0].select_all_of(&[target, other]);
    h.run_steps(3);
    assert!(
        h.query_by_label("Create fill style from selection")
            .is_none()
    );
    h.state_mut().tabs[0].select(Some(target));
    h.run_steps(3);
    let node = h.state().tabs[0].doc.node(target).unwrap();
    let original = node.data.get("fillPaints").cloned();
    assert!(
        original
            .as_ref()
            .is_some_and(|paints| !paints.items().is_empty())
    );
    let name = format!("{} Fill", node.name);
    click(&mut h, "Create fill style from selection");
    assert!(h.query_by_label(&format!("Apply {name}")).is_some());
    let tab = &mut h.state_mut().tabs[0];
    let styles: Vec<_> = tab
        .doc
        .nodes
        .iter()
        .filter(|n| n.data.text("styleType") == Some("FILL"))
        .collect();
    assert_eq!(styles.len(), 1);
    assert_eq!(styles[0].data.get("fillPaints"), original.as_ref());
    let id = styles[0].id;
    let reopened = figstudio_fig::Document::from_bytes(&tab.doc.to_bytes().unwrap()).unwrap();
    assert!(reopened.node(id).is_some());
    crate::editor::undo_tab(tab).unwrap();
    assert!(tab.doc.node(id).is_none());
}

#[test]
fn style_previews_show_stored_text_effect_and_grid_settings() {
    use figstudio_fig::edit::{EffectSpec, GridSpec, StyleKind};

    let mut h = harness();
    let (_, _, frame) = layout(&mut h);
    let page = h.state().tabs[0].page;
    let text = ops(
        &mut h,
        &[EditOp::CreateText {
            id: None,
            parent: page,
            x: 0.0,
            y: 0.0,
            characters: "Sample".into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 24.0,
            fill_hex: "#000000".into(),
        }],
    )[0];
    ops(
        &mut h,
        &[
            EditOp::CreateStyle {
                kind: StyleKind::Text,
                name: "Heading".into(),
                from_node: Some(text),
                paints: None,
                effects: None,
            },
            EditOp::CreateStyle {
                kind: StyleKind::Effect,
                name: "Soft focus".into(),
                from_node: None,
                paints: None,
                effects: Some(vec![EffectSpec::LayerBlur {
                    radius: 6.0,
                    visible: None,
                }]),
            },
            EditOp::SetLayoutGrids {
                target: frame,
                grids: vec![GridSpec::Grid {
                    size: 8.0,
                    hex: None,
                    visible: None,
                }],
            },
            EditOp::CreateStyle {
                kind: StyleKind::Grid,
                name: "Spacing grid".into(),
                from_node: Some(frame),
                paints: None,
                effects: None,
            },
        ],
    );
    show_assets(&mut h);
    assert!(
        h.query_by_label("Inter Regular · 24").is_some(),
        "text style preview shows its type and size"
    );
    assert!(h.query_by_label("Layer blur · 6 px").is_some());
    assert!(h.query_by_label("Square grid · 8 px").is_some());
}

#[test]
fn the_assets_tab_places_a_component_and_applies_a_style() {
    let mut h = harness();
    let style = ops(
        &mut h,
        &[EditOp::CreateFillStyle {
            name: "Brand".into(),
            hex: "#FF0000".into(),
        }],
    )[0];
    show_assets(&mut h);
    click(&mut h, "Place Component 1");
    let placed = h.state().tabs[0]
        .selection
        .expect("the new instance is selected");
    assert_eq!(h.state().tabs[0].doc.node(placed).unwrap().kind, "INSTANCE");
    // A fill style applies to the selection.
    click(&mut h, "Apply Brand");
    let bound = h.state().tabs[0]
        .doc
        .node(placed)
        .unwrap()
        .data
        .get("styleIdForFill")
        .map(|v| v.clone().into_owned());
    assert!(bound.is_some(), "the fill style is bound");
    let _ = style;
}

#[test]
fn dropping_an_asset_into_a_rotated_nested_frame_places_it_at_the_pointer() {
    use figstudio_render::{absolute_transform, kurbo::Point};

    let mut h = harness();
    let page = ops(
        &mut h,
        &[EditOp::CreatePage {
            id: None,
            name: "Asset drop".into(),
        }],
    )[0];
    let frame = |parent, x, y, width, height| EditOp::CreateShape {
        id: None,
        kind: "FRAME".into(),
        parent,
        name: None,
        x,
        y,
        width,
        height,
        corner_radius: 0.0,
        fill_hex: None,
        count: None,
        star_inner_scale: None,
    };
    let outer = ops(&mut h, &[frame(page, 0.0, 0.0, 500.0, 350.0)])[0];
    let inner = ops(&mut h, &[frame(outer, 130.0, 80.0, 180.0, 140.0)])[0];
    ops(
        &mut h,
        &[EditOp::Rotate {
            target: inner,
            degrees: 30.0,
            pivot: Default::default(),
        }],
    );
    h.state_mut().tabs[0].set_page(page);
    h.state_mut().tabs[0].fit_pending = true;
    h.run_steps(6);
    show_assets(&mut h);
    reveal(&mut h, "Place Component 1");
    let from = h.get_by_label("Place Component 1").rect().center();
    let tab = &h.state().tabs[0];
    let at = absolute_transform(&tab.doc, inner) * Point::new(70.0, 60.0);
    let to = tab.view.to_screen(
        tab.canvas_rect.unwrap().min,
        Pos2::new(at.x as f32, at.y as f32),
    );
    let before = tab.history.undo_len();

    h.event(egui::Event::PointerMoved(from));
    h.step();
    press(&h, from, egui::PointerButton::Primary, true);
    h.step();
    for i in 1..=6 {
        h.event(egui::Event::PointerMoved(
            from + (to - from) * (i as f32 / 6.0),
        ));
        h.step();
    }
    press(&h, to, egui::PointerButton::Primary, false);
    h.run_steps(3);

    let tab = &mut h.state_mut().tabs[0];
    let placed = tab.selection.expect("the dropped instance is selected");
    let node = tab.doc.node(placed).unwrap();
    assert_eq!(node.kind, "INSTANCE");
    assert_eq!(node.parent, Some(inner));
    assert!(
        (figstudio_render::node_bounds(&tab.doc, placed)
            .unwrap()
            .center()
            - at)
            .hypot()
            < 1.0
    );
    assert_eq!(tab.history.undo_len(), before + 1);
    crate::editor::undo_tab(tab).unwrap();
    assert!(tab.doc.node(placed).is_none());
}

#[test]
fn the_variables_table_adds_a_collection_a_variable_and_edits_a_value() {
    let mut h = harness();
    show_assets(&mut h);
    click(&mut h, "+ Collection");
    click(&mut h, "Add Number variable to Collection 1");
    type_into(&mut h, "number 1 in Mode 1", "12");
    let doc = &h.state().tabs[0].doc;
    let var = doc
        .nodes
        .iter()
        .find(|n| n.kind == "VARIABLE" && n.name == "number 1")
        .unwrap();
    let v = var
        .data
        .path(&["variableDataValues", "entries"])
        .unwrap()
        .items()[0]
        .path(&["variableData", "value", "floatValue"])
        .and_then(figstudio_fig::Val::as_f32);
    assert_eq!(v, Some(12.0));
}

#[test]
fn a_variable_mode_can_use_an_alias_and_return_to_a_literal() {
    use figstudio_fig::edit::variables::{VarType, VarValue};

    let mut h = harness();
    // Tall enough that the table's rows clear the sidebar's footer.
    h.set_size(egui::vec2(1200.0, 1000.0));
    h.run_steps(3);
    let ids = ops(
        &mut h,
        &[EditOp::CreateVariableCollection {
            name: "Theme".into(),
            modes: vec!["Light".into(), "Dark".into()],
        }],
    );
    let [collection, _, dark] = ids[..] else {
        panic!("the collection has two modes");
    };
    let number = |name: &str, value| EditOp::CreateVariable {
        collection,
        name: name.into(),
        kind: VarType::Number,
        value: VarValue::Number(value),
    };
    let ids = ops(
        &mut h,
        &[number("Base spacing", 8.0), number("Card spacing", 4.0)],
    );
    let (base, card) = (ids[0], ids[1]);
    ops(
        &mut h,
        &[EditOp::SetVariableValue {
            variable: base,
            mode: dark,
            value: VarValue::Number(16.0),
        }],
    );
    show_assets(&mut h);
    // The two-mode table scrolls horizontally in the default-width sidebar.
    let edge = h.get_by_label("Resize sidebar").rect().center();
    drag(&mut h, &mut Vec::new(), edge, edge + egui::vec2(250.0, 0.0));
    h.run_steps(3);
    let alias_button = h.get_by_label("Alias for Card spacing in Light").rect();
    let sidebar_edge = h.get_by_label("Resize sidebar").rect().center().x;
    assert!(
        alias_button.center().x < sidebar_edge,
        "alias button {alias_button:?} is clipped at sidebar edge {sidebar_edge}"
    );
    click(&mut h, "Alias for Card spacing in Light");
    h.get_by_label("Theme / Base spacing").click();
    h.run_steps(3);

    let values = |doc: &figstudio_fig::Document| {
        doc.node(card)
            .unwrap()
            .data
            .path(&["variableDataValues", "entries"])
            .unwrap()
            .items()
            .to_vec()
    };
    let reopened =
        figstudio_fig::Document::from_bytes(&h.state().tabs[0].doc.to_bytes().unwrap()).unwrap();
    let entries = values(&reopened);
    assert_eq!(
        entries[0]
            .path(&["variableData", "value", "alias", "guid"])
            .and_then(figstudio_fig::Val::as_guid),
        Some(base)
    );
    assert_eq!(
        entries[1]
            .path(&["variableData", "value"])
            .unwrap()
            .num("floatValue"),
        Some(4.0)
    );

    click(&mut h, "Alias for Base spacing in Light");
    h.get_by_label("Theme / Card spacing").click();
    h.run_steps(3);
    assert_eq!(
        h.state().tabs[0]
            .doc
            .node(base)
            .unwrap()
            .data
            .path(&["variableDataValues", "entries"])
            .unwrap()
            .items()[0]
            .path(&["variableData", "value"])
            .unwrap()
            .num("floatValue"),
        Some(8.0),
        "a circular alias leaves the literal unchanged",
    );

    click(&mut h, "Alias for Card spacing in Light");
    h.get_by_label("Use literal value").click();
    h.run_steps(3);
    let tab = &mut h.state_mut().tabs[0];
    assert_eq!(
        values(&tab.doc)[0]
            .path(&["variableData", "value"])
            .unwrap()
            .num("floatValue"),
        Some(8.0)
    );
    crate::editor::undo_tab(tab).unwrap();
    assert_eq!(values(&tab.doc), entries);
}

/// A variant set Size=Small/Large with a boolean `Icon`, and an instance of Small, selected.
fn button_set(h: &mut Harness<'_, App>) -> (Guid, Guid, Guid) {
    let page = h.state().tabs[0].page;
    let frame = |name: &str, x: f64| EditOp::CreateShape {
        id: None,
        kind: "FRAME".into(),
        parent: page,
        name: Some(name.into()),
        x,
        y: 0.0,
        width: 80.0,
        height: 30.0,
        corner_radius: 0.0,
        fill_hex: Some("#3366FF".into()),
        count: None,
        star_inner_scale: None,
    };
    let f = ops(h, &[frame("Size=Small", 0.0), frame("Size=Large", 120.0)]);
    ops(
        h,
        &[
            EditOp::CreateComponent { frame: f[0] },
            EditOp::CreateComponent { frame: f[1] },
        ],
    );
    let set = ops(
        h,
        &[EditOp::CombineAsVariants {
            components: f.clone(),
            name: Some("Button".into()),
        }],
    )[0];
    ops(
        h,
        &[EditOp::AddComponentProp {
            component: set,
            name: "Icon".into(),
            kind: ComponentPropKind::Bool,
            default: Some(ComponentPropVal::Bool(true)),
        }],
    );
    let inst = ops(
        h,
        &[EditOp::InstantiateComponent {
            symbol: f[0],
            parent: page,
            x: 0.0,
            y: 100.0,
        }],
    )[0];
    h.state_mut().tabs[0].select(Some(inst));
    h.run_steps(3);
    (f[0], f[1], inst)
}

#[test]
fn the_component_section_stores_a_preferred_value_for_a_swap_property() {
    let mut h = harness_fixture("shaders.fig", 0.25);
    let (small, large, _) = button_set(&mut h);
    // Only a component with a library key can be preferred, so give `large` one.
    let mut txn = Txn::new("test key");
    txn.set_field(large, "key", Val::Str("2".repeat(40)));
    std::sync::Arc::make_mut(&mut h.state_mut().tabs[0].doc)
        .apply_txn(&txn)
        .unwrap();
    let swap = ops(
        &mut h,
        &[EditOp::AddComponentProp {
            component: small,
            name: "Swap".into(),
            kind: ComponentPropKind::InstanceSwap,
            default: Some(ComponentPropVal::InstanceSwap(large)),
        }],
    )[0];
    h.state_mut().tabs[0].select(Some(small));
    h.run_steps(3);
    click(&mut h, "Swap preferred add");
    click(&mut h, "Button / Size=Large");
    let preferred = component_props(&h.state().tabs[0].doc, small)
        .into_iter()
        .find(|p| p.id == Some(swap))
        .unwrap()
        .preferred;
    assert_eq!(preferred, vec![large]);
}

#[test]
fn the_instance_section_switches_variants_and_sets_properties() {
    let mut h = harness_fixture("shaders.fig", 0.25);
    let (_, large, inst) = button_set(&mut h);
    click(&mut h, "Size value");
    click(&mut h, "Large");
    let symbol = |h: &Harness<'_, App>| {
        figstudio_fig::resolve::symbol_id(&h.state().tabs[0].doc.node(inst).unwrap().data)
    };
    assert_eq!(symbol(&h), Some(large));
    click(&mut h, "Icon value");
    let props = figstudio_fig::edit::component_props::instance_props(&h.state().tabs[0].doc, inst);
    let icon = props.iter().find(|p| p.name == "Icon").unwrap();
    assert_eq!(
        icon.value,
        figstudio_fig::edit::component_props::PropViewValue::Bool(false)
    );
}

#[test]
fn the_instance_section_fills_a_slot_with_a_component_in_one_undo_step() {
    let mut h = harness_fixture("motion.fig", 0.25);
    let page = h.state().tabs[0].page;
    let shape =
        |kind: &str, parent: Guid, name: &str, width: f64, height: f64| EditOp::CreateShape {
            id: None,
            kind: kind.into(),
            parent,
            name: Some(name.into()),
            x: 0.0,
            y: 0.0,
            width,
            height,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        };
    let card = ops(&mut h, &[shape("FRAME", page, "Slot Card", 40.0, 30.0)])[0];
    ops(&mut h, &[EditOp::CreateComponent { frame: card }]);
    let prop = ops(
        &mut h,
        &[EditOp::AddComponentProp {
            component: card,
            name: "Content".into(),
            kind: ComponentPropKind::Slot,
            default: None,
        }],
    )[0];
    // The placeholder inside the component is the slot: bind it to the `Content` property.
    let placeholder = ops(&mut h, &[shape("FRAME", card, "Content", 30.0, 20.0)])[0];
    let entry = figstudio_fig::Val::Obj(figstudio_fig::Obj::from([
        (
            "variableField",
            figstudio_fig::Val::Enum(figstudio_fig::intern("SLOT_CONTENT_ID")),
        ),
        (
            "variableData",
            figstudio_fig::Val::Obj(figstudio_fig::Obj::from([
                (
                    "dataType",
                    figstudio_fig::Val::Enum(figstudio_fig::intern("PROP_REF")),
                ),
                (
                    "value",
                    figstudio_fig::Val::Obj(figstudio_fig::Obj::from([(
                        "propRefValue",
                        figstudio_fig::Val::Obj(figstudio_fig::Obj::from([(
                            "defId",
                            prop.to_val(),
                        )])),
                    )])),
                ),
            ])),
        ),
    ]));
    let mut bind = Txn::new("bind slot placeholder");
    bind.set_field(
        placeholder,
        "parameterConsumptionMap",
        figstudio_fig::Val::Obj(figstudio_fig::Obj::from([(
            "entries",
            figstudio_fig::Val::Arr(vec![entry]),
        )])),
    );
    std::sync::Arc::make_mut(&mut h.state_mut().tabs[0].doc)
        .apply_txn(&bind)
        .unwrap();
    let internal = h.state().tabs[0].doc.internal_pages[0];
    let picked = ops(
        &mut h,
        &[shape("FRAME", internal, "Slot Pick Option", 20.0, 20.0)],
    )[0];
    ops(&mut h, &[EditOp::CreateComponent { frame: picked }]);
    let inst = ops(
        &mut h,
        &[EditOp::InstantiateComponent {
            symbol: card,
            parent: page,
            x: 100.0,
            y: 0.0,
        }],
    )[0];
    h.state_mut().tabs[0].select(Some(inst));
    h.run_steps(3);

    let depth = h.state().tabs[0].history.undo_len();
    click(&mut h, "Content value");
    click(&mut h, "Slot Pick Option");
    let assignment = h.state().tabs[0]
        .doc
        .node(inst)
        .unwrap()
        .data
        .get("componentPropAssignments")
        .unwrap()
        .items()
        .last()
        .unwrap();
    let content = assignment
        .path(&["varValue", "value", "slotContentIdValue", "guid"])
        .and_then(figstudio_fig::Val::as_guid)
        .expect("the slot is filled");
    let doc = &h.state().tabs[0].doc;
    assert_eq!(
        doc.node(content).unwrap().data.flag("isSlotContent"),
        Some(true)
    );
    assert_eq!(doc.children(content).len(), 1);
    assert_eq!(h.state().tabs[0].history.undo_len(), depth + 1);

    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    assert!(
        h.state().tabs[0]
            .doc
            .node(inst)
            .unwrap()
            .data
            .get("componentPropAssignments")
            .is_none()
    );
}

#[test]
fn a_component_defines_a_property_and_a_layer_inside_binds_to_it() {
    let mut h = harness();
    let page = h.state().tabs[0].page;
    let frame = ops(
        &mut h,
        &[EditOp::CreateShape {
            id: None,
            kind: "FRAME".into(),
            parent: page,
            name: Some("Card".into()),
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 60.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        }],
    )[0];
    let dot = ops(
        &mut h,
        &[EditOp::CreateShape {
            id: None,
            kind: "ELLIPSE".into(),
            parent: frame,
            name: Some("Dot".into()),
            x: 10.0,
            y: 10.0,
            width: 10.0,
            height: 10.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        }],
    )[0];
    ops(&mut h, &[EditOp::CreateComponent { frame }]);
    h.state_mut().tabs[0].select(Some(frame));
    h.run_steps(3);
    click(&mut h, "Add Boolean property");
    type_into(&mut h, "Boolean 1 name", "Show dot");
    let props =
        figstudio_fig::edit::component_props::component_props(&h.state().tabs[0].doc, frame);
    assert_eq!(props.len(), 1);
    assert_eq!(props[0].name, "Show dot");
    // The dot's visibility follows the property.
    h.state_mut().tabs[0].select(Some(dot));
    h.run_steps(3);
    click(&mut h, "Visible property");
    click(&mut h, "Show dot");
    let refs = h.state().tabs[0]
        .doc
        .node(dot)
        .unwrap()
        .data
        .get("componentPropRefs")
        .map(|v| v.items().len());
    assert_eq!(refs, Some(1));
}

#[test]
fn a_number_property_is_added_and_overridden_on_an_instance_in_one_undo_step() {
    use figstudio_fig::edit::component_props::{PropViewValue, instance_props};

    let mut h = harness_fixture("shaders.fig", 0.25);
    let (small, _, inst) = button_set(&mut h);
    h.state_mut().tabs[0].select(Some(small));
    h.run_steps(3);
    click(&mut h, "Add Number property");
    let number_value = |h: &Harness<'_, App>, component: Guid| {
        component_props(&h.state().tabs[0].doc, component)
            .into_iter()
            .find(|p| p.name == "Number 3")
            .unwrap()
            .value
    };
    assert_eq!(number_value(&h, small), PropViewValue::Number(0.0));

    h.state_mut().tabs[0].select(Some(inst));
    h.run_steps(3);
    let depth = h.state().tabs[0].history.undo_len();
    type_into(&mut h, "Number 3 value", "12");
    assert_eq!(h.state().tabs[0].history.undo_len(), depth + 1);
    let overridden = instance_props(&h.state().tabs[0].doc, inst)
        .into_iter()
        .find(|p| p.name == "Number 3")
        .unwrap()
        .value;
    assert_eq!(overridden, PropViewValue::Number(12.0));
    // The component's default is untouched.
    assert_eq!(number_value(&h, small), PropViewValue::Number(0.0));

    crate::editor::undo_tab(&mut h.state_mut().tabs[0]).unwrap();
    let undone = instance_props(&h.state().tabs[0].doc, inst)
        .into_iter()
        .find(|p| p.name == "Number 3")
        .unwrap()
        .value;
    assert_eq!(undone, PropViewValue::Number(0.0));
}

#[test]
fn a_gradient_stop_binds_a_colour_variable_from_the_design_panel() {
    use figstudio_fig::edit::variables::{VarScope, VarType, VarValue};
    use figstudio_fig::edit::{GradientKind, PaintSlot, PaintSpec, StopSpec};

    // corners.fig's schema defines a stop's variable (`stopsVar`); structure.fig's does not.
    let mut h = crate::ui_tests::harness_fixture("corners.fig", 1.0 / 60.0);
    let (target, _, _) = layout(&mut h);
    ops(
        &mut h,
        &[
            EditOp::RemovePaint {
                target,
                slot: PaintSlot::Fill,
                index: 0,
            },
            EditOp::AddPaint {
                target,
                slot: PaintSlot::Fill,
                paint: PaintSpec::Gradient {
                    kind: GradientKind::Linear,
                    stops: vec![
                        StopSpec {
                            position: 0.0,
                            hex: "#FF0000FF".into(),
                            from: None,
                        },
                        StopSpec {
                            position: 1.0,
                            hex: "#0000FFFF".into(),
                            from: None,
                        },
                    ],
                    from: None,
                    to: None,
                    opacity: None,
                    visible: None,
                    blend_mode: None,
                },
                index: Some(0),
            },
        ],
    );
    let collection = ops(
        &mut h,
        &[EditOp::CreateVariableCollection {
            name: "Theme".into(),
            modes: vec![],
        }],
    )[0];
    let token = ops(
        &mut h,
        &[EditOp::CreateVariable {
            collection,
            name: "Stop token".into(),
            kind: VarType::Color,
            value: VarValue::Color("#00FF00".into()),
        }],
    )[0];
    ops(
        &mut h,
        &[EditOp::SetVariableScopes {
            variable: token,
            scopes: vec![VarScope::AllFills],
        }],
    );
    h.state_mut().tabs[0].select(Some(target));
    h.run_steps(3);
    click(&mut h, "Bind variable to Fill stop 2");
    h.get_by_label("Theme / Stop token").click();
    h.run_steps(3);

    let bound = h.state().tabs[0]
        .doc
        .node(target)
        .unwrap()
        .data
        .get("fillPaints")
        .unwrap()
        .items()[0]
        .get("stopsVar")
        .unwrap()
        .items()[1]
        .path(&["colorVar", "value", "alias", "guid"])
        .and_then(Val::as_guid);
    assert_eq!(bound, Some(token), "stop 2 binds the variable");
}

#[test]
fn adding_and_removing_a_gradient_stop_in_the_panel_keeps_each_binding_on_its_stop() {
    use figstudio_fig::edit::variables::{VarScope, VarType, VarValue};
    use figstudio_fig::edit::{GradientKind, PaintSlot, PaintSpec, StopSpec};

    fn bound_stop(h: &Harness<'_, App>, target: Guid, k: usize) -> Option<Guid> {
        h.state().tabs[0]
            .doc
            .node(target)
            .unwrap()
            .data
            .get("fillPaints")
            .unwrap()
            .items()[0]
            .get("stopsVar")
            .and_then(|v| v.items().get(k))
            .and_then(|entry| entry.path(&["colorVar", "value", "alias", "guid"]))
            .and_then(Val::as_guid)
    }

    let mut h = crate::ui_tests::harness_fixture("corners.fig", 1.0 / 60.0);
    let (target, _, _) = layout(&mut h);
    ops(
        &mut h,
        &[
            EditOp::RemovePaint {
                target,
                slot: PaintSlot::Fill,
                index: 0,
            },
            EditOp::AddPaint {
                target,
                slot: PaintSlot::Fill,
                paint: PaintSpec::Gradient {
                    kind: GradientKind::Linear,
                    stops: vec![
                        StopSpec {
                            position: 0.0,
                            hex: "#FF0000FF".into(),
                            from: None,
                        },
                        StopSpec {
                            position: 1.0,
                            hex: "#0000FFFF".into(),
                            from: None,
                        },
                    ],
                    from: None,
                    to: None,
                    opacity: None,
                    visible: None,
                    blend_mode: None,
                },
                index: Some(0),
            },
        ],
    );
    let collection = ops(
        &mut h,
        &[EditOp::CreateVariableCollection {
            name: "Theme".into(),
            modes: vec![],
        }],
    )[0];
    let token = ops(
        &mut h,
        &[EditOp::CreateVariable {
            collection,
            name: "Stop token".into(),
            kind: VarType::Color,
            value: VarValue::Color("#00FF00".into()),
        }],
    )[0];
    ops(
        &mut h,
        &[
            EditOp::SetVariableScopes {
                variable: token,
                scopes: vec![VarScope::AllFills],
            },
            EditOp::BindStopVariable {
                target,
                field: "fillPaints".into(),
                paint_index: 0,
                stop_index: 1,
                variable: Some(token),
            },
        ],
    );
    h.state_mut().tabs[0].select(Some(target));
    h.run_steps(3);

    // A new stop at 50% sorts between the two: the blue stop moves from index 1 to index 2.
    // The stop rows settle over a few frames; the add button moves until they do.
    h.run_steps(20);
    click_label(&mut h, &mut Vec::new(), "Add Fill stop");
    assert_eq!(
        bound_stop(&h, target, 2),
        Some(token),
        "the binding follows the blue stop"
    );
    assert_eq!(
        bound_stop(&h, target, 0),
        None,
        "the red stop stays unbound"
    );
    assert_eq!(bound_stop(&h, target, 1), None, "the new stop is unbound");

    // Removing the red stop (index 0) moves the blue stop back to index 1.
    click(&mut h, "Remove Fill stop 1");
    assert_eq!(
        bound_stop(&h, target, 1),
        Some(token),
        "the binding is on the blue stop again"
    );
    assert_eq!(
        bound_stop(&h, target, 0),
        None,
        "the new green stop stays unbound"
    );
}
