//! The Assets index (components, styles, variables by mode) and placing a component.

use std::sync::Arc;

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
    )
}

#[test]
fn the_index_lists_components_styles_and_variables_by_mode() {
    let mut tab = tab();
    let made = apply_tab_ops(
        &mut tab,
        &[
            EditOp::CreateFillStyle {
                name: "Brand".into(),
                hex: "#FF0000".into(),
            },
            EditOp::CreateVariableCollection {
                name: "Theme".into(),
                modes: vec!["Light".into(), "Dark".into()],
            },
        ],
        None,
        None,
    )
    .unwrap();
    let (collection, dark) = (made[1], made[3]);
    let var = apply_tab_ops(
        &mut tab,
        &[EditOp::CreateVariable {
            collection,
            name: "gap".into(),
            kind: VarType::Number,
            value: VarValue::Number(4.0),
        }],
        None,
        None,
    )
    .unwrap()[0];
    apply_tab_ops(
        &mut tab,
        &[EditOp::SetVariableValue {
            variable: var,
            mode: dark,
            value: VarValue::Number(8.0),
        }],
        None,
        None,
    )
    .unwrap();
    let i = build(&tab, tab.doc.instance, tab.doc.revision);
    assert!(
        i.components.iter().any(|(_, l)| l == "Component 1"),
        "{:?}",
        i.components
    );
    let brand = i
        .styles
        .iter()
        .find(|s| s.name == "Brand")
        .expect("the style");
    assert_eq!(brand.slot, "fill");
    assert_eq!(brand.swatch, Some(Color32::from_rgb(255, 0, 0)));
    let theme = i.collections.iter().find(|c| c.name == "Theme").unwrap();
    let modes: Vec<&str> = theme.modes.iter().map(|(_, n)| n.as_str()).collect();
    assert_eq!(modes, ["Light", "Dark"]);
    let gap = &theme.variables[0];
    let nums: Vec<Option<f32>> = gap
        .values
        .iter()
        .map(|v| {
            v.as_ref()
                .and_then(|v| v.get("floatValue"))
                .and_then(Val::as_f32)
        })
        .collect();
    assert_eq!(nums, [Some(4.0), Some(8.0)]);
}

#[test]
fn binding_offers_only_variables_whose_scopes_allow_the_field() {
    let mut tab = tab();
    let made = apply_tab_ops(
        &mut tab,
        &[EditOp::CreateVariableCollection {
            name: "Tokens".into(),
            modes: vec![],
        }],
        None,
        None,
    )
    .unwrap();
    let collection = made[0];
    let radius = apply_tab_ops(
        &mut tab,
        &[EditOp::CreateVariable {
            collection,
            name: "radius".into(),
            kind: VarType::Number,
            value: VarValue::Number(4.0),
        }],
        None,
        None,
    )
    .unwrap()[0];
    let gap = apply_tab_ops(
        &mut tab,
        &[EditOp::CreateVariable {
            collection,
            name: "gap".into(),
            kind: VarType::Number,
            value: VarValue::Number(8.0),
        }],
        None,
        None,
    )
    .unwrap()[0];
    apply_tab_ops(
        &mut tab,
        &[EditOp::SetVariableScopes {
            variable: radius,
            scopes: vec![VarScope::CornerRadius],
        }],
        None,
        None,
    )
    .unwrap();

    let i = build(&tab, tab.doc.instance, tab.doc.revision);
    let ids = |field| -> Vec<Option<Guid>> {
        i.binding_options(&tab.doc, VarType::Number, field)
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    };
    // Variables are listed by name: gap, then radius.
    assert_eq!(
        ids(BindField::CornerRadius),
        [None, Some(gap), Some(radius)]
    );
    assert_eq!(ids(BindField::Opacity), [None, Some(gap)]);
}

#[test]
fn a_colour_fill_bound_to_a_variable_follows_the_mode_switch() {
    let mut tab = tab();
    let page = tab.doc.pages[0];
    let made = apply_tab_ops(
        &mut tab,
        &[
            EditOp::CreateVariableCollection {
                name: "Theme".into(),
                modes: vec!["Light".into(), "Dark".into()],
            },
            EditOp::CreateShape {
                id: None,
                kind: "FRAME".into(),
                parent: page,
                name: None,
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 50.0,
                corner_radius: 0.0,
                fill_hex: Some("#FFFFFF".into()),
                count: None,
                star_inner_scale: None,
            },
        ],
        None,
        None,
    )
    .unwrap();
    let (collection, dark, frame) = (made[0], made[2], made[3]);
    let brand = apply_tab_ops(
        &mut tab,
        &[EditOp::CreateVariable {
            collection,
            name: "brand".into(),
            kind: VarType::Color,
            value: VarValue::Color("#FF0000".into()),
        }],
        None,
        None,
    )
    .unwrap()[0];
    apply_tab_ops(
        &mut tab,
        &[
            EditOp::SetVariableValue {
                variable: brand,
                mode: dark,
                value: VarValue::Color("#0000FF".into()),
            },
            EditOp::BindPaintVariable {
                target: frame,
                field: "fillPaints".into(),
                paint_index: 0,
                variable: Some(brand),
            },
        ],
        None,
        None,
    )
    .unwrap();
    // The stored colour of the bound fill, as (red, blue).
    let stored = |tab: &Tab| {
        let c = tab
            .doc
            .node(frame)
            .unwrap()
            .data
            .get("fillPaints")
            .unwrap()
            .items()[0]
            .get("color")
            .unwrap()
            .clone();
        (c.num("r").unwrap(), c.num("b").unwrap())
    };
    assert_eq!(stored(&tab), (1.0, 0.0), "the Light mode is the default");
    apply_tab_ops(
        &mut tab,
        &[EditOp::SetVariableMode {
            container: frame,
            collection,
            mode: Some(dark),
        }],
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        stored(&tab),
        (0.0, 1.0),
        "switching to Dark changes the fill"
    );
}

#[test]
fn a_placed_component_is_centred_on_the_point_and_selected() {
    let mut tab = tab();
    let symbol = Guid(1, 37);
    let page = tab.page;
    place(&mut tab, symbol, page, (500.0, 300.0));
    let id = tab.selection.expect("selected");
    let n = tab.doc.node(id).unwrap();
    assert_eq!(n.kind, "INSTANCE");
    assert_eq!(n.parent, Some(tab.page));
    let b = figstudio_render::node_bounds(&tab.doc, id).unwrap();
    assert!(
        (b.center().x - 500.0).abs() <= 0.5 && (b.center().y - 300.0).abs() <= 0.5,
        "{b:?}"
    );
}
