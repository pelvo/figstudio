//! Effect styles through the public edit API: create from a layer, apply, edit, detach,
//! save and reopen, and refuse bad bindings without changing the document.

use std::path::PathBuf;

use figstudio_fig::edit::{EditOp, EffectSpec, History, StyleKind, execute_edit_ops};
use figstudio_fig::{Document, Guid, Val};

struct Fx {
    doc: Document,
    h: History,
    page: Guid,
}

impl Fx {
    fn new() -> Fx {
        let doc = Document::open(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig"),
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

    fn frame(&mut self) -> Guid {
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

    fn effects(&self, id: Guid) -> Vec<Val> {
        self.data(id)
            .get("effects")
            .map(|v| v.items().iter().map(|e| e.clone().into_owned()).collect())
            .unwrap_or_default()
    }

    fn set_effects(&mut self, id: Guid, effects: serde_json::Value) {
        self.json(serde_json::json!({ "op": "set_effects", "target": id.to_string(), "effects": effects }))
            .unwrap();
    }

    fn bind_effect(&mut self, target: Guid, style: Option<Guid>) -> Result<Vec<Guid>, String> {
        self.json(serde_json::json!({
            "op": "bind_style", "target": target.to_string(), "slot": "effect",
            "style": style.map(|s| s.to_string()),
        }))
    }

    fn bytes(&self) -> Vec<u8> {
        self.doc.to_bytes().unwrap()
    }
}

fn effect_style(f: &mut Fx, from: Guid) -> Guid {
    f.run(vec![EditOp::CreateStyle {
        kind: StyleKind::Effect,
        name: "Elevation".into(),
        from_node: Some(from),
        paints: None,
        effects: None,
    }])
    .unwrap()[0]
}

fn style_ref(data: &Val) -> Option<Guid> {
    data.get("styleIdForEffect")
        .and_then(|v| v.get("guid").and_then(Val::as_guid))
}

fn effect_count(doc: &Document, id: Guid) -> Option<usize> {
    doc.node(id)
        .unwrap()
        .data
        .get("effects")
        .map(|v| v.items().len())
}

#[test]
fn an_effect_style_is_created_applied_edited_detached_and_survives_a_save() {
    let mut f = Fx::new();
    let (source, styled) = (f.frame(), f.frame());
    f.set_effects(
        source,
        serde_json::json!([{ "type": "drop_shadow", "radius": 6.0 }, { "type": "layer_blur", "radius": 2.0 }]),
    );

    // Created from a layer's effects.
    let style = effect_style(&mut f, source);
    assert_eq!(f.effects(style), f.effects(source));

    // Applied to another layer: it takes the effects and references the style.
    f.bind_effect(styled, Some(style)).unwrap();
    assert_eq!(f.effects(styled), f.effects(source));
    assert_eq!(style_ref(f.data(styled)), Some(style));

    // Edited: the styled layer follows, the unstyled source does not.
    f.run(vec![EditOp::UpdateStyle {
        style,
        name: None,
        from_node: None,
        paints: None,
        effects: Some(vec![EffectSpec::BackgroundBlur {
            radius: 9.0,
            visible: None,
        }]),
    }])
    .unwrap();
    assert_eq!(f.effects(styled).len(), 1);
    assert_eq!(f.effects(styled), f.effects(style));
    assert_eq!(f.effects(source).len(), 2);

    // Reopened: same effects, same reference.
    let reopened = Document::from_bytes(&f.bytes()).unwrap();
    assert_eq!(effect_count(&reopened, styled), Some(1));
    assert_eq!(effect_count(&reopened, source), Some(2));
    assert_eq!(style_ref(&reopened.node(styled).unwrap().data), Some(style));

    // Detached: the layer keeps its current effects as local values.
    let before = f.effects(styled);
    f.bind_effect(styled, None).unwrap();
    assert_eq!(style_ref(f.data(styled)), None);
    assert!(f.data(styled).get("inheritEffectStyleID").is_none());
    assert_eq!(f.effects(styled), before);
    // The style no longer reaches it.
    f.run(vec![EditOp::UpdateStyle {
        style,
        name: None,
        from_node: Some(source),
        paints: None,
        effects: None,
    }])
    .unwrap();
    assert_eq!(f.effects(styled), before);
    let reopened = Document::from_bytes(&f.bytes()).unwrap();
    assert_eq!(effect_count(&reopened, styled), Some(1));
    assert_eq!(style_ref(&reopened.node(styled).unwrap().data), None);
}

#[test]
fn applying_an_effect_style_to_a_layer_that_cannot_carry_effects_is_refused() {
    let mut f = Fx::new();
    let source = f.frame();
    f.set_effects(
        source,
        serde_json::json!([{ "type": "layer_blur", "radius": 4.0 }]),
    );
    let style = effect_style(&mut f, source);

    let before = f.bytes();
    let page = f.page;
    assert!(
        f.bind_effect(page, Some(style)).is_err(),
        "a page has no effects"
    );
    // A style node is not a layer to style either.
    assert!(f.bind_effect(style, Some(style)).is_err());
    assert_eq!(
        f.bytes(),
        before,
        "a refused bind leaves the document unchanged"
    );
}

#[test]
fn applying_an_unknown_or_wrong_kind_style_is_refused() {
    let mut f = Fx::new();
    let (source, target) = (f.frame(), f.frame());
    f.set_effects(
        source,
        serde_json::json!([{ "type": "layer_blur", "radius": 4.0 }]),
    );
    let paint_style = f
        .run(vec![EditOp::CreateStyle {
            kind: StyleKind::Paint,
            name: "Brand".into(),
            from_node: Some(source),
            paints: None,
            effects: None,
        }])
        .unwrap()[0];

    let before = f.bytes();
    assert!(f.bind_effect(target, Some(Guid(900, 900))).is_err());
    assert!(
        f.bind_effect(target, Some(paint_style)).is_err(),
        "a paint style cannot fill the effect slot"
    );
    assert!(f.bind_effect(Guid(900, 901), None).is_err());
    assert_eq!(
        f.bytes(),
        before,
        "refused binds leave the document unchanged"
    );
}
