//! Styles of every kind and variables (collections, modes, four types, binding).

use std::path::PathBuf;

use figstudio_fig::edit::{
    BindField, EditOp, EffectSpec, History, PaintSpec, StyleKind, Txn, TypographyExtra, VarType,
    VarValue, execute_edit_ops,
};
use figstudio_fig::{Document, Guid, Obj, Val};

struct Fx {
    doc: Document,
    h: History,
    page: Guid,
}

impl Fx {
    fn new() -> Fx {
        Fx::from_fixture("structure.fig")
    }

    fn from_fixture(name: &str) -> Fx {
        let doc = Document::open(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures")
                .join(name),
        )
        .unwrap();
        let page = doc.pages[0];
        Fx {
            doc,
            h: History::new(50),
            page,
        }
    }

    fn run(&mut self, ops: Vec<EditOp>) -> Result<Vec<Guid>, String> {
        execute_edit_ops(&mut self.doc, &mut self.h, &ops, None, None, false)
            .map(|r| r.0.created_ids)
            .map_err(|e| e.to_string())
    }

    fn json(&mut self, op: serde_json::Value) -> Result<Vec<Guid>, String> {
        let op: EditOp = serde_json::from_value(op).map_err(|e| e.to_string())?;
        self.run(vec![op])
    }

    fn rect(&mut self) -> Guid {
        let page = self.page;
        self.run(vec![EditOp::CreateShape {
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
        }])
        .unwrap()[0]
    }

    fn data(&self, id: Guid) -> &Val {
        &self.doc.node(id).unwrap().data
    }
}

fn solid(hex: &str) -> PaintSpec {
    PaintSpec::Solid {
        hex: hex.into(),
        opacity: None,
        visible: None,
        blend_mode: None,
    }
}

fn red(v: &Val, field: &str) -> f32 {
    v.get(field).unwrap().items()[0]
        .path(&["color", "r"])
        .and_then(Val::as_f32)
        .unwrap()
}

#[test]
fn a_paint_style_update_reaches_every_layer_and_delete_detaches() {
    let mut f = Fx::new();
    let (a, b) = (f.rect(), f.rect());
    let style = f
        .run(vec![EditOp::CreateStyle {
            kind: StyleKind::Paint,
            name: "Brand".into(),
            from_node: None,
            paints: Some(vec![solid("#00FF00")]),
            effects: None,
        }])
        .unwrap()[0];
    let st = style.to_string();
    f.json(serde_json::json!({ "op": "bind_style", "target": a.to_string(), "slot": "fill", "style": st }))
        .unwrap();
    f.json(serde_json::json!({ "op": "bind_style", "target": b.to_string(), "slot": "stroke", "style": st }))
        .unwrap();
    f.run(vec![EditOp::UpdateStyle {
        style,
        name: Some("Brand/Red".into()),
        from_node: None,
        paints: Some(vec![solid("#FF0000")]),
        effects: None,
    }])
    .unwrap();
    assert_eq!(red(f.data(a), "fillPaints"), 1.0);
    assert_eq!(red(f.data(b), "strokePaints"), 1.0);
    assert_eq!(f.doc.node(style).unwrap().name, "Brand/Red");

    f.run(vec![EditOp::DeleteStyle { style }]).unwrap();
    assert!(f.doc.node(style).is_none());
    assert!(f.data(a).get("styleIdForFill").is_none());
    assert_eq!(
        red(f.data(a), "fillPaints"),
        1.0,
        "the look stays after delete"
    );
    let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
    assert!(reopened.node(a).is_some());
}

#[test]
fn effect_and_text_styles_apply_their_settings() {
    let mut f = Fx::new();
    let a = f.rect();
    let fx = f
        .run(vec![EditOp::CreateStyle {
            kind: StyleKind::Effect,
            name: "Shadow".into(),
            from_node: None,
            paints: None,
            effects: Some(vec![EffectSpec::LayerBlur {
                radius: 3.0,
                visible: None,
            }]),
        }])
        .unwrap()[0];
    f.json(serde_json::json!({ "op": "bind_style", "target": a.to_string(), "slot": "effect", "style": fx.to_string() }))
        .unwrap();
    assert_eq!(f.data(a).get("effects").unwrap().items().len(), 1);

    let page = f.page;
    let text = |y: f64| EditOp::CreateText {
        id: None,
        parent: page,
        x: 0.0,
        y,
        characters: "Text".into(),
        font_family: "Inter".into(),
        font_style: "Regular".into(),
        font_size: 12.0,
        fill_hex: "#000000".into(),
    };
    let texts = f.run(vec![text(100.0), text(200.0)]).unwrap();
    f.json(serde_json::json!({ "op": "set_typography", "target": texts[0].to_string(), "font_size": 31.0 }))
        .unwrap();
    let ts = f
        .run(vec![EditOp::CreateStyle {
            kind: StyleKind::Text,
            name: "Heading".into(),
            from_node: Some(texts[0]),
            paints: None,
            effects: None,
        }])
        .unwrap()[0];
    f.json(serde_json::json!({ "op": "bind_style", "target": texts[1].to_string(), "slot": "text", "style": ts.to_string() }))
        .unwrap();
    assert_eq!(f.data(texts[1]).num("fontSize"), Some(31.0));
    // A text style needs a text layer; an empty name is refused.
    assert!(
        f.run(vec![EditOp::CreateStyle {
            kind: StyleKind::Text,
            name: "X".into(),
            from_node: Some(a),
            paints: None,
            effects: None,
        }])
        .is_err()
    );
    assert!(
        f.run(vec![EditOp::CreateStyle {
            kind: StyleKind::Paint,
            name: " ".into(),
            from_node: Some(a),
            paints: None,
            effects: None,
        }])
        .is_err()
    );
}

#[test]
fn colour_bound_paints_store_the_resolved_colour_for_figma() {
    // Figma shows a bound paint's stored colour until the variable is next edited, so the
    // stored colour must follow the variable's value and the layer's mode.
    let mut f = Fx::new();
    let a = f.rect();
    let ids = f
        .run(vec![EditOp::CreateVariableCollection {
            name: "Theme".into(),
            modes: vec!["Light".into(), "Dark".into()],
        }])
        .unwrap();
    let (set, dark) = (ids[0], ids[2]);
    let brand = f
        .run(vec![EditOp::CreateVariable {
            collection: set,
            name: "brand".into(),
            kind: VarType::Color,
            value: VarValue::Color("#FF0000".into()),
        }])
        .unwrap()[0];
    f.run(vec![EditOp::SetVariableValue {
        variable: brand,
        mode: dark,
        value: VarValue::Color("#0000FF".into()),
    }])
    .unwrap();
    let stored = |f: &Fx| {
        let c = f.data(a).path(&["fillPaints"]).unwrap().items()[0]
            .get("color")
            .unwrap()
            .clone();
        (c.num("r").unwrap(), c.num("b").unwrap())
    };
    assert_eq!(stored(&f), (1.0, 1.0), "white until bound");
    f.run(vec![EditOp::BindPaintVariable {
        target: a,
        field: "fillPaints".into(),
        paint_index: 0,
        variable: Some(brand),
    }])
    .unwrap();
    assert_eq!(stored(&f), (1.0, 0.0), "bind writes the Light colour");
    f.run(vec![EditOp::SetVariableMode {
        container: a,
        collection: set,
        mode: Some(dark),
    }])
    .unwrap();
    assert_eq!(
        stored(&f),
        (0.0, 1.0),
        "the Dark mode writes the Dark colour"
    );
    f.run(vec![EditOp::SetVariableColor {
        variable: brand,
        mode: dark,
        hex: "#00FF00".into(),
    }])
    .unwrap();
    assert_eq!(stored(&f), (0.0, 0.0), "a value edit rewrites the paint");
}

#[test]
fn variables_bind_to_fields_follow_modes_and_survive_deletion() {
    let mut f = Fx::new();
    let a = f.rect();
    let ids = f
        .run(vec![EditOp::CreateVariableCollection {
            name: "Tokens".into(),
            modes: vec!["Light".into(), "Dark".into()],
        }])
        .unwrap();
    let (set, light, dark) = (ids[0], ids[1], ids[2]);
    let mk = |name: &str, kind: VarType, value: VarValue| EditOp::CreateVariable {
        collection: set,
        name: name.into(),
        kind,
        value,
    };
    let v = f
        .run(vec![
            mk("radius", VarType::Number, VarValue::Number(4.0)),
            mk("visible", VarType::Bool, VarValue::Bool(true)),
            mk("label", VarType::String, VarValue::String("Hi".into())),
            mk("brand", VarType::Color, VarValue::Color("#336699".into())),
        ])
        .unwrap();
    let (radius, visible) = (v[0], v[1]);
    let alias = f
        .run(vec![mk(
            "radius-alias",
            VarType::Number,
            VarValue::Alias(radius),
        )])
        .unwrap()[0];
    f.run(vec![
        EditOp::BindVariable {
            target: a,
            field: BindField::CornerRadius,
            variable: Some(alias),
        },
        EditOp::BindVariable {
            target: a,
            field: BindField::Visible,
            variable: Some(visible),
        },
    ])
    .unwrap();
    assert_eq!(f.data(a).num("cornerRadius"), Some(4.0));

    // A value change rewrites bound layers; a mode switch picks the mode's value.
    f.run(vec![
        EditOp::SetVariableValue {
            variable: radius,
            mode: light,
            value: VarValue::Number(8.0),
        },
        EditOp::SetVariableValue {
            variable: radius,
            mode: dark,
            value: VarValue::Number(20.0),
        },
    ])
    .unwrap();
    assert_eq!(f.data(a).num("cornerRadius"), Some(8.0));
    f.json(
        serde_json::json!({ "op": "set_variable_mode", "container": a.to_string(),
                               "collection": set.to_string(), "mode": dark.to_string() }),
    )
    .unwrap();
    assert_eq!(f.data(a).num("cornerRadius"), Some(20.0));

    // Type checks: a bool variable on a number field, a string value in a number variable.
    assert!(
        f.run(vec![EditOp::BindVariable {
            target: a,
            field: BindField::Opacity,
            variable: Some(visible),
        }])
        .is_err()
    );
    assert!(
        f.run(vec![EditOp::SetVariableValue {
            variable: radius,
            mode: light,
            value: VarValue::String("x".into()),
        }])
        .is_err()
    );

    // Modes: add copies the first mode's values; the last mode cannot be removed.
    let m3 = f
        .run(vec![EditOp::AddVariableMode {
            collection: set,
            name: "Contrast".into(),
        }])
        .unwrap()[0];
    let entries = |f: &Fx, id: Guid| {
        f.data(id)
            .path(&["variableDataValues", "entries"])
            .unwrap()
            .items()
            .len()
    };
    assert_eq!(entries(&f, radius), 3);
    f.run(vec![
        EditOp::RemoveVariableMode {
            collection: set,
            mode: m3,
        },
        EditOp::RemoveVariableMode {
            collection: set,
            mode: dark,
        },
    ])
    .unwrap();
    assert!(
        f.run(vec![EditOp::RemoveVariableMode {
            collection: set,
            mode: light,
        }])
        .is_err()
    );

    // Deleting the aliased variable keeps the alias's value and the layer's radius.
    f.run(vec![EditOp::DeleteVariable { variable: radius }])
        .unwrap();
    let alias_value = f
        .data(alias)
        .path(&["variableDataValues", "entries"])
        .unwrap()
        .items()[0]
        .path(&["variableData", "value", "floatValue"])
        .and_then(Val::as_f32);
    assert_eq!(alias_value, Some(8.0));
    assert_eq!(f.data(a).num("cornerRadius"), Some(8.0));
    let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
    assert!(reopened.node(alias).is_some());
}

/// The text-style properties the schema of `shaders.fig` stores on a `TEXT` layer (`structure.fig`
/// lacks four of them). A text style carries each one to the layers bound to it.
const TEXT_STYLE_PROPERTIES: [&str; 24] = [
    "fontName",
    "fontSize",
    "lineHeight",
    "letterSpacing",
    "paragraphSpacing",
    "paragraphIndent",
    "listSpacing",
    "hangingPunctuation",
    "hangingList",
    "textCase",
    "textDecoration",
    "textDecorationStyle",
    "textDecorationSkipInk",
    "textDecorationThickness",
    "textUnderlineOffset",
    "fontVariations",
    "toggledOnOTFeatures",
    "toggledOffOTFeatures",
    "fontVariantCommonLigatures",
    "fontVariantContextualLigatures",
    "fontVariantSlashedZero",
    "fontVariantNumericSpacing",
    "fontVariantNumericFraction",
    "fontVariantCaps",
];

fn pick<T>(new: bool, old: T, next: T) -> T {
    if new { next } else { old }
}

fn text_layer(f: &mut Fx, y: f64) -> Guid {
    let page = f.page;
    f.run(vec![EditOp::CreateText {
        id: None,
        parent: page,
        x: 0.0,
        y,
        characters: "Body".into(),
        font_family: "Inter".into(),
        font_style: "Regular".into(),
        font_size: 14.0,
        fill_hex: "#000000".into(),
    }])
    .unwrap()[0]
}

/// Sets every property of [`TEXT_STYLE_PROPERTIES`] on text layer `id`: the first values
/// when `new` is false, the second when it is true.
fn set_text_style_values(f: &mut Fx, id: Guid, new: bool) {
    let weight = pick(new, 700.0, 300.0);
    let axes = [("wght", weight)]
        .into_iter()
        .map(|(t, v)| (t.to_owned(), v))
        .collect();
    let features = [
        ("ss01", true),
        ("liga", new),
        ("tnum", !new),
        ("zero", !new),
        ("frac", true),
        ("smcp", true),
    ]
    .into_iter()
    .map(|(t, on)| (t.to_owned(), on))
    .collect();
    f.run(vec![EditOp::SetTypography {
        target: id,
        font_family: None,
        font_style: None,
        font_size: None,
        align_horizontal: None,
        auto_resize: None,
        extra: TypographyExtra {
            font_variations: Some(axes),
            opentype_features: Some(features),
            ..Default::default()
        },
    }])
    .unwrap();
    let length = |value: f64| {
        Val::Obj(Obj::from([
            ("value", Val::Float(value)),
            ("units", Val::Enum("PIXELS")),
        ]))
    };
    let mut txn = Txn::new("set text style values");
    for (field, value) in [
        ("fontSize", Val::Float(pick(new, 31.0, 20.0))),
        ("lineHeight", length(pick(new, 40.0, 48.0))),
        ("letterSpacing", length(pick(new, 1.0, 2.0))),
        ("paragraphSpacing", Val::Float(pick(new, 9.0, 12.0))),
        ("paragraphIndent", Val::Float(pick(new, 7.0, 8.0))),
        ("listSpacing", Val::Float(pick(new, 3.0, 5.0))),
        ("hangingPunctuation", Val::Bool(pick(new, true, false))),
        ("hangingList", Val::Bool(pick(new, true, false))),
        ("textCase", Val::Enum(pick(new, "UPPER", "TITLE"))),
        (
            "textDecoration",
            Val::Enum(pick(new, "UNDERLINE", "STRIKETHROUGH")),
        ),
        ("textDecorationStyle", Val::Enum(pick(new, "WAVY", "SOLID"))),
        ("textDecorationSkipInk", Val::Bool(pick(new, false, true))),
        ("textDecorationThickness", length(pick(new, 2.0, 3.0))),
        ("textUnderlineOffset", length(pick(new, 1.0, 2.0))),
        (
            "fontVariantContextualLigatures",
            Val::Bool(pick(new, false, true)),
        ),
        (
            "toggledOffOTFeatures",
            Val::Arr(vec![Val::Enum(pick(new, "SS02", "SS03"))]),
        ),
    ] {
        txn.set_field(id, field, value);
    }
    f.doc.apply_txn(&txn).unwrap();
}

/// The value of each [`TEXT_STYLE_PROPERTIES`] entry on node `id`, `None` when absent.
fn text_style_values(doc: &Document, id: Guid) -> Vec<Option<Val>> {
    let data = &doc.node(id).unwrap().data;
    TEXT_STYLE_PROPERTIES
        .iter()
        .map(|field| data.get(field).map(|v| v.clone().into_owned()))
        .collect()
}

#[test]
fn every_text_style_property_is_a_field_of_the_file_schema() {
    let f = Fx::from_fixture("shaders.fig");
    let schema = f.doc.decoded_schema().unwrap();
    let node = schema.def("NodeChange").unwrap();
    let missing: Vec<&str> = TEXT_STYLE_PROPERTIES
        .into_iter()
        .filter(|field| node.field(field).is_none())
        .collect();
    assert!(missing.is_empty(), "not NodeChange fields: {missing:?}");
}

#[test]
fn a_text_style_update_reaches_every_bound_text_property_after_reopen() {
    let mut f = Fx::from_fixture("shaders.fig");
    let source = text_layer(&mut f, 100.0);
    set_text_style_values(&mut f, source, false);
    let before = text_style_values(&f.doc, source);
    assert!(
        before.iter().all(|v| v.is_some()),
        "the source sets every property"
    );
    let target = text_layer(&mut f, 200.0);
    let style = f
        .run(vec![EditOp::CreateStyle {
            kind: StyleKind::Text,
            name: "Body".into(),
            from_node: Some(source),
            paints: None,
            effects: None,
        }])
        .unwrap()[0];
    assert_eq!(
        text_style_values(&f.doc, style),
        before,
        "the style copies every property"
    );
    f.json(serde_json::json!({ "op": "bind_style", "target": target.to_string(), "slot": "text", "style": style.to_string() }))
        .unwrap();
    assert_eq!(
        text_style_values(&f.doc, target),
        before,
        "binding applies every property"
    );

    set_text_style_values(&mut f, source, true);
    let mut cache = Txn::new("cached derived text of the bound layer");
    cache.set_field(target, "derivedTextData", Val::Obj(Obj::new()));
    f.doc.apply_txn(&cache).unwrap();
    f.run(vec![EditOp::UpdateStyle {
        style,
        name: None,
        from_node: Some(source),
        paints: None,
        effects: None,
    }])
    .unwrap();
    assert!(
        f.data(target).get("derivedTextData").is_none(),
        "the bound layer's cached text layout is dropped"
    );
    let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
    assert_eq!(
        text_style_values(&reopened, target),
        text_style_values(&reopened, source),
        "the bound layer follows the style after save and reopen"
    );
}

#[test]
fn a_style_update_from_a_layer_without_a_property_removes_it_from_bound_layers() {
    let mut f = Fx::from_fixture("shaders.fig");
    let source = text_layer(&mut f, 100.0);
    set_text_style_values(&mut f, source, false);
    let target = text_layer(&mut f, 200.0);
    let style = f
        .run(vec![EditOp::CreateStyle {
            kind: StyleKind::Text,
            name: "Body".into(),
            from_node: Some(source),
            paints: None,
            effects: None,
        }])
        .unwrap()[0];
    f.json(serde_json::json!({ "op": "bind_style", "target": target.to_string(), "slot": "text", "style": style.to_string() }))
        .unwrap();

    let bare = text_layer(&mut f, 300.0);
    let absent: Vec<&str> = TEXT_STYLE_PROPERTIES
        .into_iter()
        .filter(|field| f.data(bare).get(field).is_none())
        .collect();
    assert!(!absent.is_empty(), "a plain layer lacks some properties");
    assert!(absent.contains(&"hangingPunctuation"));
    f.json(serde_json::json!({
        "op": "set_typography", "target": target.to_string(),
        "hanging_punctuation": !f.data(target).flag("hangingPunctuation").unwrap(),
    }))
    .unwrap();
    let local = f.data(target).flag("hangingPunctuation").unwrap();
    f.run(vec![EditOp::UpdateStyle {
        style,
        name: None,
        from_node: Some(bare),
        paints: None,
        effects: None,
    }])
    .unwrap();
    let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
    let target_data = &reopened.node(target).unwrap().data;
    assert_eq!(target_data.flag("hangingPunctuation"), Some(local));
    for field in absent.into_iter().filter(|f| *f != "hangingPunctuation") {
        assert!(
            target_data.get(field).is_none(),
            "{field} is gone from the bound layer"
        );
    }
}

#[test]
fn detaching_a_text_style_keeps_every_property_on_the_layer() {
    let mut f = Fx::from_fixture("shaders.fig");
    let source = text_layer(&mut f, 100.0);
    set_text_style_values(&mut f, source, false);
    let target = text_layer(&mut f, 200.0);
    let style = f
        .run(vec![EditOp::CreateStyle {
            kind: StyleKind::Text,
            name: "Body".into(),
            from_node: Some(source),
            paints: None,
            effects: None,
        }])
        .unwrap()[0];
    f.json(serde_json::json!({ "op": "bind_style", "target": target.to_string(), "slot": "text", "style": style.to_string() }))
        .unwrap();
    let bound = text_style_values(&f.doc, target);
    f.json(serde_json::json!({ "op": "bind_style", "target": target.to_string(), "slot": "text", "style": null }))
        .unwrap();
    let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
    assert!(
        reopened
            .node(target)
            .unwrap()
            .data
            .get("styleIdForText")
            .is_none()
    );
    assert_eq!(text_style_values(&reopened, target), bound);
}

#[test]
fn binding_a_text_style_removes_the_properties_it_lacks() {
    let mut f = Fx::from_fixture("shaders.fig");
    let source = text_layer(&mut f, 100.0);
    set_text_style_values(&mut f, source, false);
    let bare = text_layer(&mut f, 300.0);
    let bare_style = f
        .run(vec![EditOp::CreateStyle {
            kind: StyleKind::Text,
            name: "Plain".into(),
            from_node: Some(bare),
            paints: None,
            effects: None,
        }])
        .unwrap()[0];
    let target = text_layer(&mut f, 200.0);
    set_text_style_values(&mut f, target, true);
    f.json(serde_json::json!({ "op": "bind_style", "target": target.to_string(), "slot": "text", "style": bare_style.to_string() }))
        .unwrap();
    let reopened = Document::from_bytes(&f.doc.to_bytes().unwrap()).unwrap();
    for field in TEXT_STYLE_PROPERTIES {
        assert_eq!(
            reopened.node(target).unwrap().data.get(field).is_some(),
            f.data(bare).get(field).is_some(),
            "{field} follows the style after save and reopen"
        );
    }
}
