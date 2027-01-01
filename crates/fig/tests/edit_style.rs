//! Paint lists, stroke style and effect lists.

use std::path::PathBuf;

use figstudio_fig::edit::{
    EditOp, EffectPatch, EffectSpec, GradientHandle, GradientKind, HandleMove, History, ImageScale,
    PaintPatch, PaintSlot, PaintSpec, StopSpec, Txn, execute_edit_ops,
};
use figstudio_fig::{Document, Guid, Val};

fn open(name: &str) -> Document {
    Document::open(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures")
            .join(format!("{name}.fig")),
    )
    .unwrap()
}

fn run(doc: &mut Document, h: &mut History, ops: Vec<EditOp>) -> Result<Vec<Guid>, String> {
    execute_edit_ops(doc, h, &ops, None, None, false)
        .map(|r| r.0.created_ids)
        .map_err(|e| e.to_string())
}

/// `structure.fig` and a new rectangle on its first page.
fn rect() -> (Document, History, Guid) {
    rect_in("structure")
}

/// A new rectangle on the first page of the named fixture (its schema decides the effect kinds).
fn rect_in(fixture: &str) -> (Document, History, Guid) {
    let mut doc = open(fixture);
    let mut h = History::new(50);
    let page = doc.pages[0];
    let id = run(
        &mut doc,
        &mut h,
        vec![EditOp::CreateShape {
            id: None,
            kind: "RECTANGLE".into(),
            parent: page,
            name: None,
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 50.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        }],
    )
    .unwrap()[0];
    (doc, h, id)
}

fn list<'a>(doc: &'a Document, id: Guid, field: &str) -> &'a [Val] {
    doc.node(id)
        .unwrap()
        .data
        .get(field)
        .map(Val::items)
        .unwrap_or_default()
}

fn solid(hex: &str) -> PaintSpec {
    PaintSpec::Solid {
        hex: hex.into(),
        opacity: None,
        visible: None,
        blend_mode: None,
    }
}

fn first_image_hash(doc: &Document) -> String {
    doc.nodes
        .iter()
        .find_map(|n| {
            n.data
                .get("fillPaints")?
                .items()
                .iter()
                .find_map(|p| Some(hex(p.path(&["image", "hash"])?.as_bytes()?)))
        })
        .unwrap()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn choosing_an_image_is_atomic_and_replacing_it_keeps_the_paint_settings() {
    use figstudio_fig::edit::ops::set_paint_image;
    let (mut doc, mut history, id) = rect();
    let slot = PaintSlot::Fill;
    run(
        &mut doc,
        &mut history,
        vec![EditOp::SetPaints {
            target: id,
            slot,
            paints: vec![solid("#123456"), solid("#ABCD0080")],
        }],
    )
    .unwrap();
    let original = list(&doc, id, slot.field()).to_vec();
    let depth = history.undo_len();
    let images = doc.images.len();
    let source = doc.images.values().next().unwrap().clone();
    assert!(
        set_paint_image(
            &mut doc,
            &mut history,
            &[id, Guid(999, 0)],
            slot,
            1,
            source.clone()
        )
        .is_err()
    );
    assert_eq!(history.undo_len(), depth);
    assert_eq!(list(&doc, id, slot.field()), original);
    set_paint_image(&mut doc, &mut history, &[id], slot, 1, source).unwrap();
    let first = list(&doc, id, slot.field());
    assert_eq!(first[0], original[0]);
    assert_eq!(first[1].num("opacity"), original[1].num("opacity"));
    let mut old = first[1].clone().into_owned();
    old.set("imageThumbnail", old.get("image").unwrap().clone());
    old.set("rotation", Val::Float(90.0));
    let mut txn = Txn::new("Rotated image with thumbnail");
    txn.set_field(
        id,
        slot.field(),
        Val::Arr(vec![original[0].clone(), old.clone()]),
    );
    history.execute(&mut doc, txn).unwrap();
    let bytes = include_bytes!("../../../apps/figstudio/assets/icon.png").to_vec();
    set_paint_image(&mut doc, &mut history, &[id], slot, 1, bytes.clone()).unwrap();
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let changed = &list(&reopened, id, slot.field())[1];
    assert_eq!(changed.num("rotation"), Some(90.));
    assert!(changed.get("imageThumbnail").is_none());
    let hash = hex(changed
        .path(&["image", "hash"])
        .unwrap()
        .as_bytes()
        .unwrap());
    assert_eq!(reopened.images.get(&hash), Some(&bytes));
    history.undo(&mut doc).unwrap();
    assert_eq!(doc.images.len(), images);
    assert_eq!(list(&doc, id, slot.field())[1], old);
    history.redo(&mut doc).unwrap();
    assert_eq!(doc.images.get(&hash), Some(&bytes));
}

#[test]
fn set_paints_writes_solid_gradient_and_image_paints_that_survive_a_save() {
    let (mut doc, mut h, id) = rect();
    let hash = first_image_hash(&doc);
    run(
        &mut doc,
        &mut h,
        vec![EditOp::SetPaints {
            target: id,
            slot: PaintSlot::Fill,
            paints: vec![
                solid("#FF000080"),
                PaintSpec::Gradient {
                    kind: GradientKind::Radial,
                    stops: vec![
                        StopSpec {
                            position: 0.0,
                            hex: "#FFFFFF".into(),
                            from: None,
                        },
                        StopSpec {
                            position: 1.0,
                            hex: "#00000000".into(),
                            from: None,
                        },
                    ],
                    from: None,
                    to: None,
                    opacity: Some(0.5),
                    visible: None,
                    blend_mode: Some("MULTIPLY".into()),
                },
                PaintSpec::Image {
                    hash: hash.clone(),
                    scale: ImageScale::Crop,
                    rotation: Some(90.0),
                    tile_scale: None,
                    filters: Some([("saturation".to_string(), -0.5)].into()),
                    opacity: None,
                    visible: Some(false),
                    blend_mode: None,
                },
            ],
        }],
    )
    .unwrap();
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let paints = list(&reopened, id, "fillPaints");
    assert_eq!(paints.len(), 3);
    assert_eq!(paints[0].text("type"), Some("SOLID"));
    assert!((paints[0].num("opacity").unwrap() - 128.0 / 255.0).abs() < 1e-3);
    assert_eq!(paints[1].text("type"), Some("GRADIENT_RADIAL"));
    assert_eq!(paints[1].text("blendMode"), Some("MULTIPLY"));
    assert_eq!(paints[1].get("stops").unwrap().items().len(), 2);
    assert_eq!(paints[2].text("imageScaleMode"), Some("STRETCH"));
    assert_eq!(paints[2].flag("visible"), Some(false));
    assert!(paints[2].path(&["paintFilter", "vibrance"]).is_some());
    assert_eq!(
        hex(paints[2]
            .path(&["image", "hash"])
            .unwrap()
            .as_bytes()
            .unwrap()),
        hash
    );
    h.undo(&mut doc).unwrap();
    assert_eq!(list(&doc, id, "fillPaints").len(), 1);
}

#[test]
fn image_crop_transform_round_trips_and_rejects_singular_values() {
    let (mut doc, mut history, id) = rect();
    let hash = first_image_hash(&doc);
    run(
        &mut doc,
        &mut history,
        vec![EditOp::SetPaints {
            target: id,
            slot: PaintSlot::Fill,
            paints: vec![PaintSpec::Image {
                hash,
                scale: ImageScale::Crop,
                rotation: None,
                tile_scale: None,
                filters: None,
                opacity: None,
                visible: None,
                blend_mode: None,
            }],
        }],
    )
    .unwrap();
    let edit = |matrix| EditOp::UpdatePaint {
        target: id,
        slot: PaintSlot::Fill,
        index: 0,
        patch: PaintPatch {
            image_transform: Some(matrix),
            ..Default::default()
        },
    };
    let before = doc.to_bytes().unwrap();
    assert!(
        run(
            &mut doc,
            &mut history,
            vec![edit([[1.0, 0.0, 0.0], [0.0, 0.0, 0.0]])]
        )
        .is_err()
    );
    assert_eq!(
        doc.to_bytes().unwrap(),
        before,
        "invalid crop must not change the file"
    );
    run(
        &mut doc,
        &mut history,
        vec![edit([[0.5, 0.0, 0.2], [0.0, 1.0, -0.1]])],
    )
    .unwrap();
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let paint = &list(&reopened, id, "fillPaints")[0];
    assert!((paint.path(&["transform", "m02"]).unwrap().as_f32().unwrap() - 0.2).abs() < 1e-6);
    assert_eq!(paint.text("imageScaleMode"), Some("STRETCH"));
    history.undo(&mut doc).unwrap();
    let paint = &list(&doc, id, "fillPaints")[0];
    assert_eq!(
        paint.path(&["transform", "m02"]).unwrap().as_f32(),
        Some(0.0)
    );
}

/// A literal slider assignment in `shaders.fig`: layer, fill index, definition, value, min, max.
fn literal_slider(doc: &Document) -> (Guid, usize, Guid, f32, f32, f32) {
    doc.nodes
        .iter()
        .find_map(|node| {
            node.data
                .get("fillPaints")?
                .items()
                .iter()
                .enumerate()
                .find_map(|(index, paint)| {
                    let reference = paint
                        .path(&["customEffectId", "assetRef", "key"])?
                        .as_str()?;
                    let owner = doc.nodes.iter().find(|n| {
                        n.kind == "CODE_COMPONENT" && n.data.text("key") == Some(reference)
                    })?;
                    paint
                        .get("componentPropAssignments")?
                        .items()
                        .iter()
                        .find_map(|a| {
                            let prop = a.get("defID")?.as_guid()?;
                            let value = a.path(&["varValue", "value", "floatValue"])?.as_f32()?;
                            let def = owner
                                .data
                                .get("componentPropDefs")?
                                .items()
                                .iter()
                                .find(|d| d.get("id").and_then(Val::as_guid) == Some(prop))?;
                            let config = def.get("parameterConfig")?;
                            if def.text("type") != Some("NUMBER")
                                || config.text("control") != Some("SLIDER")
                            {
                                return None;
                            }
                            let min = config
                                .path(&["sliderConfig", "min", "value", "floatValue"])?
                                .as_f32()?;
                            let max = config
                                .path(&["sliderConfig", "max", "value", "floatValue"])?
                                .as_f32()?;
                            (min < max).then_some((node.id, index, prop, value, min, max))
                        })
                })
        })
        .expect("literal slider assignment")
}

#[test]
fn shader_number_edit_preserves_assignments_and_rejects_out_of_range() {
    let mut doc = open("shaders");
    let mut history = History::new(8);
    let (target, index, prop, original, min, max) = literal_slider(&doc);
    let new_value = if original != min { min } else { max };
    let op = |value| {
        serde_json::from_value::<EditOp>(serde_json::json!({"op":"set_shader_fill_number","target":target.to_string(),"index":index,"prop":prop.to_string(),"value":value})).unwrap()
    };
    let before = doc.to_bytes().unwrap();
    let paint_before = list(&doc, target, "fillPaints")[index].clone().into_owned();
    run(&mut doc, &mut history, vec![op(new_value)]).unwrap();
    let saved = doc.to_bytes().unwrap();
    let reopened = Document::from_bytes(&saved).unwrap();
    let paint = &list(&reopened, target, "fillPaints")[index];
    let assignment = paint
        .get("componentPropAssignments")
        .unwrap()
        .items()
        .iter()
        .find(|a| a.get("defID").and_then(Val::as_guid) == Some(prop))
        .unwrap();
    assert_eq!(
        assignment
            .path(&["varValue", "value", "floatValue"])
            .and_then(Val::as_f32),
        Some(new_value)
    );
    assert_ne!(*paint, paint_before);
    assert!(
        run(
            &mut doc,
            &mut history,
            vec![op(max + (max - min).abs().max(1.))]
        )
        .is_err()
    );
    assert_eq!(doc.to_bytes().unwrap(), saved);
    history.undo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), before);
    history.redo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), saved);
}

#[test]
fn shader_number_edit_rejects_indirect_ambiguous_and_unbounded_sliders() {
    let doc = open("shaders");
    let (target, index, prop, original, min, max) = literal_slider(&doc);
    let valid = f64::from(if original != min { min } else { max });
    let op = |value| EditOp::SetShaderFillNumber {
        target,
        index,
        prop,
        value,
    };
    let rejected = |case: &str, mut doc: Document, value: f64| {
        let before = doc.to_bytes().unwrap();
        let result = run(&mut doc, &mut History::new(2), vec![op(value)]);
        assert!(result.is_err(), "{case}");
        assert_eq!(doc.to_bytes().unwrap(), before, "{case}");
    };
    let seeded = |node: Guid, field: &str, value: Val| {
        let mut seeded = doc.clone();
        let mut txn = Txn::new("Seed");
        txn.set_field(node, field, value);
        seeded.apply_txn(&txn).unwrap();
        seeded
    };
    let alias = || {
        let guid = Val::Obj(figstudio_fig::Obj::from([("guid", prop.to_val())]));
        Val::Obj(figstudio_fig::Obj::from([("alias", guid)]))
    };
    let is_prop = |v: &Val, key: &str| v.get(key).and_then(Val::as_guid) == Some(prop);

    // The same edit is accepted until one thing is wrong.
    run(&mut doc.clone(), &mut History::new(2), vec![op(valid)]).unwrap();
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e39] {
        rejected("a value that is not a finite f32", doc.clone(), value);
    }
    rejected("below the minimum", doc.clone(), f64::from(min) - 1.0);
    rejected(
        "just above the maximum",
        doc.clone(),
        f64::from(max) + f64::from(max.abs().max(1.0)) * 1e-10,
    );

    let with_assignments = |edit: &dyn Fn(&mut Vec<Val>, usize)| {
        let mut paints = list(&doc, target, "fillPaints").to_vec();
        let mut entries = paints[index]
            .get("componentPropAssignments")
            .unwrap()
            .items()
            .to_vec();
        let at = entries.iter().position(|a| is_prop(a, "defID")).unwrap();
        edit(&mut entries, at);
        paints[index].set("componentPropAssignments", Val::Arr(entries));
        seeded(target, "fillPaints", Val::Arr(paints))
    };
    let indirect = with_assignments(&|entries, at| {
        entries[at]
            .get_mut("varValue")
            .unwrap()
            .set("value", alias());
    });
    rejected("an alias assignment", indirect, valid);
    let ambiguous = with_assignments(&|entries, at| entries.push(entries[at].clone()));
    rejected("a duplicate assignment", ambiguous, valid);

    let owner = doc
        .nodes
        .iter()
        .find(|n| {
            let defs = n.data.get("componentPropDefs").map_or(&[][..], Val::items);
            n.kind == "CODE_COMPONENT" && defs.iter().any(|d| is_prop(d, "id"))
        })
        .unwrap();
    let slider_defs = |edit: &dyn Fn(&mut Val)| {
        let mut defs = owner
            .data
            .get("componentPropDefs")
            .unwrap()
            .items()
            .to_vec();
        let def = defs.iter_mut().find(|d| is_prop(d, "id")).unwrap();
        let config = def.get_mut("parameterConfig").unwrap();
        edit(config.get_mut("sliderConfig").unwrap());
        Val::Arr(defs)
    };
    let with_slider =
        |edit: &dyn Fn(&mut Val)| seeded(owner.id, "componentPropDefs", slider_defs(edit));
    let bound = |slider: &Val, key: &str| slider.get(key).unwrap().clone();
    let no_max = with_slider(&|slider| {
        let min = bound(slider, "min");
        *slider = Val::Obj(figstudio_fig::Obj::from([("min", min)]));
    });
    rejected("a slider without a maximum", no_max, valid);
    let reversed = with_slider(&|slider| {
        let (min, max) = (bound(slider, "min"), bound(slider, "max"));
        slider.set("min", max);
        slider.set("max", min);
    });
    // The inspector clamps to the range it is given, so a reversed one must not reach it.
    let resolved = |doc: &Document| {
        let paint = &list(doc, target, "fillPaints")[index];
        figstudio_fig::edit::component_props::shader_fill_numbers(doc, paint)
            .into_iter()
            .find(|n| n.prop == prop)
    };
    let number = resolved(&doc).unwrap();
    assert_eq!((number.value, number.min, number.max), (original, min, max));
    assert_eq!(resolved(&reversed), None);
    rejected("a slider with its range reversed", reversed, valid);
    let alias_max = with_slider(&|slider| slider.get_mut("max").unwrap().set("value", alias()));
    rejected("a slider with an alias maximum", alias_max, valid);

    // Neither a transaction nor the writer takes a float that is not finite, so this bound
    // is put on the node in memory and the fill is compared without saving.
    let mut endless = doc.clone();
    let definitions = endless.nodes.iter_mut().find(|n| n.id == owner.id).unwrap();
    definitions.data.set(
        "componentPropDefs",
        slider_defs(&|slider| {
            let value = slider.get_mut("max").unwrap().get_mut("value").unwrap();
            value.set("floatValue", Val::Float(f64::INFINITY));
        }),
    );
    let paints = list(&endless, target, "fillPaints").to_vec();
    assert!(run(&mut endless, &mut History::new(2), vec![op(valid)]).is_err());
    assert_eq!(list(&endless, target, "fillPaints"), paints);
}

/// The numeric SELECT assignment in `shaders.fig`: layer, fill index, definition, current value
/// and the options as (label, value).
fn literal_select(doc: &Document) -> (Guid, usize, Guid, f32, Vec<(String, f32)>) {
    doc.nodes
        .iter()
        .find_map(|node| {
            node.data
                .get("fillPaints")?
                .items()
                .iter()
                .enumerate()
                .find_map(|(index, paint)| {
                    let reference = paint
                        .path(&["customEffectId", "assetRef", "key"])?
                        .as_str()?;
                    let owner = doc.nodes.iter().find(|n| {
                        n.kind == "CODE_COMPONENT" && n.data.text("key") == Some(reference)
                    })?;
                    paint
                        .get("componentPropAssignments")?
                        .items()
                        .iter()
                        .find_map(|a| {
                            let prop = a.get("defID")?.as_guid()?;
                            let value = a.path(&["varValue", "value", "floatValue"])?.as_f32()?;
                            let def = owner
                                .data
                                .get("componentPropDefs")?
                                .items()
                                .iter()
                                .find(|d| d.get("id").and_then(Val::as_guid) == Some(prop))?;
                            let config = def.get("parameterConfig")?;
                            if def.text("type") != Some("NUMBER")
                                || config.text("control") != Some("SELECT")
                            {
                                return None;
                            }
                            let options = config
                                .path(&["selectConfig", "options"])?
                                .items()
                                .iter()
                                .map(|o| {
                                    let v = o.path(&["value", "value", "floatValue"])?.as_f32()?;
                                    Some((o.text("label")?.to_owned(), v))
                                })
                                .collect::<Option<Vec<_>>>()?;
                            Some((node.id, index, prop, value, options))
                        })
                })
        })
        .expect("numeric select assignment")
}

fn select_op(target: Guid, index: usize, prop: Guid, value: f64) -> EditOp {
    // JSON has no NaN or infinity, so those can only be built directly.
    if !value.is_finite() {
        return EditOp::SetShaderFillSelect {
            target,
            index,
            prop,
            value,
        };
    }
    serde_json::from_value(serde_json::json!({
        "op": "set_shader_fill_select",
        "target": target.to_string(),
        "index": index,
        "prop": prop.to_string(),
        "value": value,
    }))
    .unwrap()
}

fn assignment_of(paint: &Val, prop: Guid) -> Val {
    paint
        .get("componentPropAssignments")
        .unwrap()
        .items()
        .iter()
        .find(|a| a.get("defID").and_then(Val::as_guid) == Some(prop))
        .unwrap()
        .clone()
}

#[test]
fn shader_select_edit_changes_only_the_choice_and_round_trips() {
    let mut doc = open("shaders");
    let mut history = History::new(8);
    let (target, index, prop, current, options) = literal_select(&doc);
    assert!(
        options.len() >= 3,
        "the public fixture has a 3 option select"
    );
    let (_, new_value) = options.iter().find(|(_, v)| *v != current).unwrap().clone();
    let before = doc.to_bytes().unwrap();
    let fills_before = list(&doc, target, "fillPaints").to_vec();
    run(
        &mut doc,
        &mut history,
        vec![select_op(target, index, prop, f64::from(new_value))],
    )
    .unwrap();
    let saved = doc.to_bytes().unwrap();
    let reopened = Document::from_bytes(&saved).unwrap();
    let fills = list(&reopened, target, "fillPaints");
    let chosen = assignment_of(&fills[index], prop);
    assert_eq!(
        chosen
            .path(&["varValue", "value", "floatValue"])
            .and_then(Val::as_f32),
        Some(new_value)
    );
    // The wrappers around the number stay as they were.
    let wrappers = |a: &Val| {
        let mut a = a.clone();
        a.get_mut("varValue")
            .unwrap()
            .set("value", Val::Bool(false));
        a
    };
    assert_eq!(
        wrappers(&chosen),
        wrappers(&assignment_of(&fills_before[index], prop))
    );
    // Every other assignment (the slider, the color's alpha, the point) and every other fill is untouched.
    let others = |paint: &Val| {
        paint
            .get("componentPropAssignments")
            .unwrap()
            .items()
            .iter()
            .filter(|a| a.get("defID").and_then(Val::as_guid) != Some(prop))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert!(!others(&fills[index]).is_empty());
    assert_eq!(others(&fills[index]), others(&fills_before[index]));
    let without_assignments = |paint: &Val| {
        let mut paint = paint.clone();
        paint.set("componentPropAssignments", Val::Arr(Vec::new()));
        paint
    };
    assert_eq!(fills.len(), fills_before.len());
    for (i, (after, before)) in fills.iter().zip(&fills_before).enumerate() {
        assert_eq!(
            without_assignments(after),
            without_assignments(before),
            "fill {i}"
        );
        if i != index {
            assert_eq!(after, before, "fill {i}");
        }
    }
    history.undo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), before);
    history.redo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), saved);
}

#[test]
fn shader_select_edit_rejects_values_that_are_not_choices_and_unsafe_data() {
    let doc = open("shaders");
    let (target, index, prop, current, options) = literal_select(&doc);
    let valid = f64::from(options.iter().find(|(_, v)| *v != current).unwrap().1);
    let rejected = |case: &str, mut doc: Document, value: f64| {
        let before = doc.to_bytes().unwrap();
        let result = run(
            &mut doc,
            &mut History::new(2),
            vec![select_op(target, index, prop, value)],
        );
        assert!(result.is_err(), "{case}");
        assert_eq!(doc.to_bytes().unwrap(), before, "{case}");
    };
    let seeded = |node: Guid, field: &str, value: Val| {
        let mut seeded = doc.clone();
        let mut txn = Txn::new("Seed");
        txn.set_field(node, field, value);
        seeded.apply_txn(&txn).unwrap();
        seeded
    };
    let is_prop = |v: &Val, key: &str| v.get(key).and_then(Val::as_guid) == Some(prop);

    // The same edit is accepted until one thing is wrong.
    run(
        &mut doc.clone(),
        &mut History::new(2),
        vec![select_op(target, index, prop, valid)],
    )
    .unwrap();
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e39] {
        rejected("a value that is not a finite f32", doc.clone(), value);
    }
    let largest = options.iter().map(|o| o.1).fold(f32::MIN, f32::max);
    rejected(
        "a number between choices",
        doc.clone(),
        f64::from(current) + 0.5,
    );
    rejected(
        "a number past the last choice",
        doc.clone(),
        f64::from(largest) + 1.0,
    );
    rejected(
        "a choice off by a rounding error",
        doc.clone(),
        valid + 1e-9,
    );

    let with_assignments = |edit: &dyn Fn(&mut Vec<Val>, usize)| {
        let mut paints = list(&doc, target, "fillPaints").to_vec();
        let mut entries = paints[index]
            .get("componentPropAssignments")
            .unwrap()
            .items()
            .to_vec();
        let at = entries.iter().position(|a| is_prop(a, "defID")).unwrap();
        edit(&mut entries, at);
        paints[index].set("componentPropAssignments", Val::Arr(entries));
        seeded(target, "fillPaints", Val::Arr(paints))
    };
    let alias = || {
        let guid = Val::Obj(figstudio_fig::Obj::from([("guid", prop.to_val())]));
        Val::Obj(figstudio_fig::Obj::from([("alias", guid)]))
    };
    rejected(
        "an alias assignment",
        with_assignments(&|e, at| e[at].get_mut("varValue").unwrap().set("value", alias())),
        valid,
    );
    rejected(
        "a duplicate assignment",
        with_assignments(&|e, at| e.push(e[at].clone())),
        valid,
    );
    rejected(
        "a legacy value beside the variable value",
        with_assignments(&|e, at| {
            let float = Val::Obj(figstudio_fig::Obj::from([("floatValue", Val::Float(1.0))]));
            e[at].set("value", float);
        }),
        valid,
    );
    rejected(
        "a current value that is not an option",
        with_assignments(&|e, at| {
            let value = e[at].get_mut("varValue").unwrap().get_mut("value").unwrap();
            value.set("floatValue", Val::Float(f64::from(largest) + 5.0));
        }),
        valid,
    );
    rejected(
        "a string data type",
        with_assignments(&|e, at| {
            let var = e[at].get_mut("varValue").unwrap();
            var.set("resolvedDataType", Val::Enum("STRING"));
        }),
        valid,
    );

    let owner = doc
        .nodes
        .iter()
        .find(|n| {
            let defs = n.data.get("componentPropDefs").map_or(&[][..], Val::items);
            n.kind == "CODE_COMPONENT" && defs.iter().any(|d| is_prop(d, "id"))
        })
        .unwrap();
    let defs_with = |edit: &dyn Fn(&mut Val)| {
        let mut defs = owner
            .data
            .get("componentPropDefs")
            .unwrap()
            .items()
            .to_vec();
        edit(defs.iter_mut().find(|d| is_prop(d, "id")).unwrap());
        Val::Arr(defs)
    };
    let with_options = |edit: &dyn Fn(&mut Vec<Val>)| {
        seeded(
            owner.id,
            "componentPropDefs",
            defs_with(&|def| {
                let select = def
                    .get_mut("parameterConfig")
                    .unwrap()
                    .get_mut("selectConfig")
                    .unwrap();
                let mut items = select.get("options").unwrap().items().to_vec();
                edit(&mut items);
                select.set("options", Val::Arr(items));
            }),
        )
    };
    let relabel = |o: &mut Val, label: &str| o.set("label", Val::Str(label.into()));
    rejected("no options", with_options(&|o| o.clear()), valid);
    rejected(
        "an empty label",
        with_options(&|o| relabel(&mut o[0], "")),
        valid,
    );
    rejected(
        "a blank label",
        with_options(&|o| relabel(&mut o[0], "  ")),
        valid,
    );
    rejected(
        "a missing label",
        with_options(&|o| {
            o[0] = Val::Obj(figstudio_fig::Obj::from([(
                "value",
                o[0].get("value").unwrap().clone(),
            )]));
        }),
        valid,
    );
    let duplicate_label = |o: &mut Vec<Val>| {
        let first = o[0].text("label").unwrap().to_owned();
        relabel(&mut o[1], &first);
    };
    rejected(
        "a duplicate label",
        with_options(&|o| duplicate_label(o)),
        valid,
    );
    rejected(
        "a duplicate value",
        with_options(&|o| {
            let first = o[0].get("value").unwrap().clone();
            o[1].set("value", first);
        }),
        valid,
    );
    rejected(
        "an alias option value",
        with_options(&|o| o[0].get_mut("value").unwrap().set("value", alias())),
        valid,
    );
    rejected(
        "an option that is not a float",
        with_options(&|o| {
            o[0].get_mut("value")
                .unwrap()
                .set("resolvedDataType", Val::Enum("STRING"));
        }),
        valid,
    );
    rejected(
        "an option whose value is not a number",
        with_options(&|o| {
            let text = Val::Obj(figstudio_fig::Obj::from([(
                "textValue",
                Val::Str("a".into()),
            )]));
            o[0].get_mut("value").unwrap().set("value", text);
        }),
        valid,
    );
    rejected(
        "a duplicate definition",
        seeded(owner.id, "componentPropDefs", {
            let mut defs = owner
                .data
                .get("componentPropDefs")
                .unwrap()
                .items()
                .to_vec();
            let at = defs.iter().position(|d| is_prop(d, "id")).unwrap();
            defs.push(defs[at].clone());
            Val::Arr(defs)
        }),
        valid,
    );
    rejected(
        "a definition that is not a select",
        seeded(
            owner.id,
            "componentPropDefs",
            defs_with(&|def| {
                let config = def.get_mut("parameterConfig").unwrap();
                config.set("control", Val::Enum("SLIDER"));
            }),
        ),
        valid,
    );

    // Neither a transaction nor the writer takes a float that is not finite, so this option
    // is put on the node in memory and the fill is compared without saving.
    let mut endless = doc.clone();
    let definitions = endless.nodes.iter_mut().find(|n| n.id == owner.id).unwrap();
    definitions.data.set(
        "componentPropDefs",
        defs_with(&|def| {
            let option = def
                .get_mut("parameterConfig")
                .unwrap()
                .get_mut("selectConfig")
                .unwrap()
                .get_mut("options")
                .unwrap();
            let Val::Arr(items) = option else { panic!() };
            let value = items[0].get_mut("value").unwrap().get_mut("value").unwrap();
            value.set("floatValue", Val::Float(f64::INFINITY));
        }),
    );
    let paints = list(&endless, target, "fillPaints").to_vec();
    assert!(
        run(
            &mut endless,
            &mut History::new(2),
            vec![select_op(target, index, prop, valid)]
        )
        .is_err()
    );
    assert_eq!(list(&endless, target, "fillPaints"), paints);
}

#[test]
fn shader_select_edit_is_for_selects_only_and_a_failed_batch_changes_nothing() {
    let doc = open("shaders");
    let (target, index, prop, current, options) = literal_select(&doc);
    let valid = f64::from(options.iter().find(|(_, v)| *v != current).unwrap().1);
    // Another assignment of the same fill: the slider whose value the select must not reach.
    let paint = &list(&doc, target, "fillPaints")[index];
    let slider = paint
        .get("componentPropAssignments")
        .unwrap()
        .items()
        .iter()
        .filter_map(|a| a.get("defID")?.as_guid())
        .find(|id| {
            *id != prop
                && figstudio_fig::edit::component_props::shader_fill_numbers(&doc, paint)
                    .iter()
                    .any(|n| n.prop == *id)
        })
        .expect("a slider beside the select");
    let before = doc.to_bytes().unwrap();
    let mut copy = doc.clone();
    let result = run(
        &mut copy,
        &mut History::new(2),
        vec![select_op(target, index, slider, 0.0)],
    );
    assert!(result.is_err(), "a slider is not a select");
    assert_eq!(copy.to_bytes().unwrap(), before);
    // The select itself is not a slider and not a color.
    for op in [
        serde_json::json!({"op":"set_shader_fill_number","target":target.to_string(),"index":index,"prop":prop.to_string(),"value":valid}),
        serde_json::json!({"op":"set_shader_fill_color","target":target.to_string(),"index":index,"prop":prop.to_string(),"opacity":0.5}),
    ] {
        let mut copy = doc.clone();
        let op: EditOp = serde_json::from_value(op).unwrap();
        assert!(run(&mut copy, &mut History::new(2), vec![op]).is_err());
        assert_eq!(copy.to_bytes().unwrap(), before);
    }
    // A good choice followed by a bad one is one batch: nothing is kept.
    let mut copy = doc.clone();
    let result = run(
        &mut copy,
        &mut History::new(2),
        vec![
            select_op(target, index, prop, valid),
            select_op(target, index, prop, f64::from(current) + 0.5),
        ],
    );
    assert!(result.is_err());
    assert_eq!(copy.to_bytes().unwrap(), before);
}

#[test]
fn shader_fill_boolean_default_edits_without_creating_an_assignment() {
    let mut doc = open("shaders");
    let mut history = History::new(8);
    let (component, prop, before) = doc
        .nodes
        .iter()
        .find_map(|n| {
            if n.kind != "CODE_COMPONENT" {
                return None;
            }
            n.data
                .get("componentPropDefs")?
                .items()
                .iter()
                .find_map(|d| {
                    if d.text("type") != Some("BOOL") {
                        return None;
                    }
                    let prop = d.get("id")?.as_guid()?;
                    let var = d.get("varValue")?;
                    let value = var.path(&["value", "boolValue"])?.as_bool()?;
                    Some((n.id, prop, value))
                })
        })
        .expect("public shader boolean default");
    let op = |value| {
        serde_json::from_value::<EditOp>(serde_json::json!({
        "op":"set_shader_bool_default","component":component.to_string(),"prop":prop.to_string(),"value":value
    })).unwrap()
    };
    let bytes = doc.to_bytes().unwrap();
    run(&mut doc, &mut history, vec![op(!before)]).unwrap();
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let def = reopened
        .node(component)
        .unwrap()
        .data
        .get("componentPropDefs")
        .unwrap()
        .items()
        .iter()
        .find(|d| d.get("id").and_then(Val::as_guid) == Some(prop))
        .unwrap();
    assert_eq!(
        def.path(&["varValue", "value", "boolValue"])
            .and_then(Val::as_bool),
        Some(!before)
    );
    assert!(def.get("componentPropAssignments").is_none());
    history.undo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), bytes);
}

#[test]
fn shader_color_edit_preserves_the_other_assignments_and_round_trips() {
    let mut doc = open("shaders");
    let mut history = History::new(8);
    let (id, index, assignment, prop) = doc
        .nodes
        .iter()
        .find_map(|n| {
            n.data
                .get("fillPaints")?
                .items()
                .iter()
                .enumerate()
                .find_map(|(i, p)| {
                    p.get("componentPropAssignments")?
                        .items()
                        .iter()
                        .enumerate()
                        .find_map(|(j, a)| {
                            a.path(&["varValue", "value", "colorValue"])?;
                            Some((n.id, i, j, a.get("defID")?.as_guid()?))
                        })
                })
        })
        .expect("public shader color assignment");
    let op = |hex: &str| {
        serde_json::from_value::<EditOp>(serde_json::json!({
            "op":"set_shader_fill_color","target":id.to_string(),"index":index,
            "prop":prop.to_string(),"hex":hex
        }))
        .unwrap()
    };
    let before = doc.to_bytes().unwrap();
    let mut expected = list(&doc, id, "fillPaints")[index].clone().into_owned();
    let mut values = expected
        .get("componentPropAssignments")
        .unwrap()
        .items()
        .to_vec();
    let old_alpha = values[assignment]
        .path(&["varValue", "value", "colorValue", "a"])
        .unwrap()
        .clone();
    let mut color = figstudio_fig::edit::specs::color_val("#FF00FF").unwrap();
    color.set("a", old_alpha);
    values[assignment]
        .get_mut("varValue")
        .unwrap()
        .get_mut("value")
        .unwrap()
        .set("colorValue", color);
    expected.set("componentPropAssignments", Val::Arr(values));
    assert_ne!(list(&doc, id, "fillPaints")[index], expected);
    run(&mut doc, &mut history, vec![op("#FF00FF")]).unwrap();
    let saved = doc.to_bytes().unwrap();
    let reopened = Document::from_bytes(&saved).unwrap();
    assert_eq!(list(&reopened, id, "fillPaints")[index], expected);
    history.undo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), before);
    history.redo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), saved);
    assert!(run(&mut doc, &mut history, vec![op("invalid")]).is_err());
    assert_eq!(doc.to_bytes().unwrap(), saved);

    let mut indirect = list(&doc, id, "fillPaints").to_vec();
    let mut assignments = indirect[index]
        .get("componentPropAssignments")
        .unwrap()
        .items()
        .to_vec();
    let var = assignments[assignment].get_mut("varValue").unwrap();
    let alias = Val::Obj(figstudio_fig::Obj::from([("guid", prop.to_val())]));
    var.set(
        "value",
        Val::Obj(figstudio_fig::Obj::from([("alias", alias)])),
    );
    indirect[index].set("componentPropAssignments", Val::Arr(assignments));
    let mut indirect_doc = doc.clone();
    let mut seed = Txn::new("Indirect color");
    seed.set_field(id, "fillPaints", Val::Arr(indirect));
    indirect_doc.apply_txn(&seed).unwrap();
    let original = indirect_doc.to_bytes().unwrap();
    assert!(run(&mut indirect_doc, &mut History::new(2), vec![op("#00FF00")]).is_err());
    assert_eq!(indirect_doc.to_bytes().unwrap(), original);

    // Duplicate IDs must never silently select the first assignment.
    let mut paints = list(&doc, id, "fillPaints").to_vec();
    let mut entries = paints[index]
        .get("componentPropAssignments")
        .unwrap()
        .items()
        .to_vec();
    entries.push(entries[assignment].clone());
    paints[index].set("componentPropAssignments", Val::Arr(entries));
    let mut txn = Txn::new("Ambiguous assignment");
    txn.set_field(id, "fillPaints", Val::Arr(paints));
    doc.apply_txn(&txn).unwrap();
    let ambiguous = doc.to_bytes().unwrap();
    assert!(run(&mut doc, &mut history, vec![op("#00FF00")]).is_err());
    assert_eq!(doc.to_bytes().unwrap(), ambiguous);
}

#[test]
fn image_filter_updates_preserve_other_fields_and_reject_unknown_removals() {
    let mut paint = PaintSpec::Image {
        hash: "0".repeat(40),
        scale: ImageScale::Fill,
        rotation: None,
        tile_scale: None,
        filters: Some([("contrast".to_string(), 0.4)].into()),
        opacity: None,
        visible: None,
        blend_mode: None,
    }
    .to_val()
    .unwrap();
    let patch = PaintPatch {
        filter_updates: Some([("exposure".to_string(), Some(0.25))].into()),
        ..Default::default()
    };
    patch.apply(&mut paint).unwrap();
    assert!(
        (paint
            .path(&["paintFilter", "contrast"])
            .unwrap()
            .as_f32()
            .unwrap()
            - 0.4)
            .abs()
            < 1e-5
    );
    assert_eq!(
        paint.path(&["paintFilter", "exposure"]).unwrap().as_f32(),
        Some(0.25)
    );
    let unknown = PaintPatch {
        filter_updates: Some([("unknown".to_string(), None)].into()),
        ..Default::default()
    };
    assert!(unknown.apply(&mut paint).is_err());
}

#[test]
fn paint_list_edits_keep_other_fields_and_check_indices() {
    let (mut doc, mut h, id) = rect();
    // An extra field on the existing paint must survive an update.
    let mut paints: Vec<Val> = list(&doc, id, "fillPaints").to_vec();
    paints[0].set("imageShouldColorManage", Val::Bool(true));
    let mut seed = Txn::new("seed");
    seed.set_field(id, "fillPaints", Val::Arr(paints));
    doc.apply_txn(&seed).unwrap();

    run(
        &mut doc,
        &mut h,
        vec![
            EditOp::AddPaint {
                target: id,
                slot: PaintSlot::Fill,
                paint: solid("#00FF00"),
                index: Some(0),
            },
            EditOp::UpdatePaint {
                target: id,
                slot: PaintSlot::Fill,
                index: 1,
                patch: PaintPatch {
                    opacity: Some(0.25),
                    hex: Some("#123456".into()),
                    ..Default::default()
                },
            },
            EditOp::MovePaint {
                target: id,
                slot: PaintSlot::Fill,
                from: 1,
                to: 0,
            },
        ],
    )
    .unwrap();
    let paints = list(&doc, id, "fillPaints");
    assert_eq!(paints.len(), 2);
    assert_eq!(paints[0].flag("imageShouldColorManage"), Some(true));
    assert!((paints[0].num("opacity").unwrap() - 0.25).abs() < 1e-6);
    assert!(
        (paints[0].path(&["color", "b"]).unwrap().as_f32().unwrap() - 0x56 as f32 / 255.0).abs()
            < 1e-3
    );

    let bad = |op| run(&mut doc.clone(), &mut History::new(5), vec![op]).is_err();
    assert!(bad(EditOp::RemovePaint {
        target: id,
        slot: PaintSlot::Fill,
        index: 2
    }));
    assert!(bad(EditOp::MovePaint {
        target: id,
        slot: PaintSlot::Stroke,
        from: 0,
        to: 0
    }));
    assert!(bad(EditOp::UpdatePaint {
        target: id,
        slot: PaintSlot::Fill,
        index: 0,
        patch: PaintPatch {
            stops: Some(vec![]),
            ..Default::default()
        }
    }));
    assert!(bad(EditOp::AddPaint {
        target: id,
        slot: PaintSlot::Fill,
        paint: solid("not a colour"),
        index: None
    }));
    assert!(bad(EditOp::UpdatePaint {
        target: id,
        slot: PaintSlot::Fill,
        index: 0,
        patch: PaintPatch {
            blend_mode: Some("NOT_A_MODE".into()),
            ..Default::default()
        }
    }));
}

#[test]
fn editing_a_styled_list_detaches_its_style() {
    let mut doc = open("motion");
    let mut h = History::new(5);
    let fill = doc
        .nodes
        .iter()
        .find(|n| n.data.get("styleIdForFill").is_some())
        .unwrap()
        .id;
    let effect = doc
        .nodes
        .iter()
        .find(|n| n.data.get("styleIdForEffect").is_some() && n.data.get("effects").is_some())
        .unwrap()
        .id;
    run(
        &mut doc,
        &mut h,
        vec![
            EditOp::AddPaint {
                target: fill,
                slot: PaintSlot::Fill,
                paint: solid("#FFFFFF"),
                index: None,
            },
            EditOp::UpdateEffect {
                target: effect,
                index: 0,
                patch: EffectPatch {
                    visible: Some(false),
                    ..Default::default()
                },
            },
        ],
    )
    .unwrap();
    assert!(doc.node(fill).unwrap().data.get("styleIdForFill").is_none());
    assert!(
        doc.node(effect)
            .unwrap()
            .data
            .get("styleIdForEffect")
            .is_none()
    );
}

#[test]
fn stroke_style_sets_caps_dashes_and_sides_and_drops_stale_geometry() {
    let mut doc = open("vector");
    let mut h = History::new(5);
    let v: Guid = "0:5".parse().unwrap();
    assert!(doc.node(v).unwrap().data.get("strokeGeometry").is_some());
    run(
        &mut doc,
        &mut h,
        vec![EditOp::SetStrokeStyle {
            target: v,
            weight: Some(3.0),
            align: Some("center".into()),
            cap: Some("round".into()),
            join: Some("bevel".into()),
            miter_limit: Some(4.0),
            dashes: Some(vec![4.0, 2.0]),
            sides: None,
        }],
    )
    .unwrap();
    let d = &doc.node(v).unwrap().data;
    assert!(d.get("strokeGeometry").is_none());
    assert_eq!(d.text("strokeCap"), Some("ROUND"));
    assert_eq!(d.text("strokeJoin"), Some("BEVEL"));
    assert_eq!(d.get("dashPattern").unwrap().items().len(), 2);

    let (mut doc, mut h, id) = rect();
    run(
        &mut doc,
        &mut h,
        vec![EditOp::SetStrokeStyle {
            target: id,
            weight: None,
            align: None,
            cap: None,
            join: None,
            miter_limit: None,
            dashes: Some(vec![]),
            sides: Some([1.0, 2.0, 3.0, 4.0]),
        }],
    )
    .unwrap();
    let d = &doc.node(id).unwrap().data;
    assert_eq!(d.flag("borderStrokeWeightsIndependent"), Some(true));
    assert_eq!(d.num("borderLeftWeight"), Some(4.0));
    assert!(d.get("dashPattern").is_none());
    assert!(
        run(
            &mut doc,
            &mut h,
            vec![EditOp::SetStrokeStyle {
                target: id,
                weight: Some(-1.0),
                align: None,
                cap: None,
                join: None,
                miter_limit: None,
                dashes: None,
                sides: None,
            }]
        )
        .is_err()
    );
}

#[test]
fn effect_lists_can_be_set_added_updated_moved_and_removed() {
    let (mut doc, mut h, id) = rect();
    run(
        &mut doc,
        &mut h,
        vec![EditOp::SetEffects {
            target: id,
            drop_shadow: None,
            blur_radius: None,
            background_blur: false,
            effects: Some(vec![
                EffectSpec::DropShadow {
                    hex: Some("#FF000080".into()),
                    offset: Some([2.0, 3.0]),
                    radius: Some(6.0),
                    spread: None,
                    show_behind: None,
                    visible: None,
                    blend_mode: None,
                },
                EffectSpec::LayerBlur {
                    radius: 2.0,
                    visible: None,
                },
            ]),
        }],
    )
    .unwrap();
    run(
        &mut doc,
        &mut h,
        vec![
            EditOp::AddEffect {
                target: id,
                effect: EffectSpec::InnerShadow {
                    hex: None,
                    offset: None,
                    radius: None,
                    spread: Some(1.0),
                    visible: None,
                    blend_mode: None,
                },
                index: Some(1),
            },
            EditOp::UpdateEffect {
                target: id,
                index: 0,
                patch: EffectPatch {
                    radius: Some(10.0),
                    ..Default::default()
                },
            },
            EditOp::MoveEffect {
                target: id,
                from: 2,
                to: 0,
            },
            EditOp::RemoveEffect {
                target: id,
                index: 2,
            },
        ],
    )
    .unwrap();
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let fx = list(&reopened, id, "effects");
    let kinds: Vec<_> = fx.iter().map(|e| e.text("type").unwrap()).collect();
    assert_eq!(kinds, ["FOREGROUND_BLUR", "DROP_SHADOW"]);
    assert_eq!(fx[1].num("radius"), Some(10.0));
    assert_eq!(
        fx[1].path(&["offset", "y"]).and_then(Val::as_f32),
        Some(3.0)
    );
    // The patch refuses fields a blur does not have; the shorthand form still works.
    assert!(
        run(
            &mut doc,
            &mut h,
            vec![EditOp::UpdateEffect {
                target: id,
                index: 0,
                patch: EffectPatch {
                    hex: Some("#000000".into()),
                    ..Default::default()
                },
            }]
        )
        .is_err()
    );
    let op: EditOp = serde_json::from_value(serde_json::json!({
        "op": "set_effects", "target": id.to_string(), "blur_radius": 4.0
    }))
    .unwrap();
    run(&mut doc, &mut h, vec![op]).unwrap();
    assert_eq!(list(&doc, id, "effects").len(), 1);
}

#[test]
fn noise_texture_and_glass_effects_round_trip_with_their_fields() {
    let (mut doc, mut h, id) = rect_in("noise_and_grain");
    run(
        &mut doc,
        &mut h,
        vec![
            EditOp::AddEffect {
                target: id,
                effect: EffectSpec::Noise {
                    hex: Some("#000000".into()),
                    secondary_hex: Some("#FFFFFF".into()),
                    noise_type: Some("DUOTONE".into()),
                    size: Some([2.0, 2.0]),
                    density: Some(0.5),
                    seed: Some(9),
                    visible: None,
                    blend_mode: None,
                },
                index: None,
            },
            EditOp::AddEffect {
                target: id,
                effect: EffectSpec::Texture {
                    hex: None,
                    size: Some([4.0, 4.0]),
                    radius: Some(6.0),
                    seed: Some(3),
                    visible: None,
                    blend_mode: None,
                },
                index: None,
            },
            EditOp::AddEffect {
                target: id,
                effect: EffectSpec::Glass {
                    refraction_radius: Some(12.0),
                    refraction_intensity: None,
                    chromatic_aberration: None,
                    bevel_size: None,
                    specular_intensity: None,
                    specular_angle: None,
                    reflection_distance: None,
                    visible: None,
                },
                index: None,
            },
            EditOp::UpdateEffect {
                target: id,
                index: 0,
                patch: EffectPatch {
                    density: Some(0.25),
                    size: Some([3.0, 3.0]),
                    secondary_hex: Some("#FF0000".into()),
                    noise_type: Some("MULTITONE".into()),
                    ..Default::default()
                },
            },
        ],
    )
    .unwrap();
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let fx = list(&reopened, id, "effects");
    let kinds: Vec<_> = fx.iter().map(|e| e.text("type").unwrap()).collect();
    assert_eq!(kinds, ["NOISE", "GRAIN", "GLASS"]);
    assert_eq!(fx[0].num("density"), Some(0.25));
    assert_eq!(fx[0].text("noiseType"), Some("MULTITONE"));
    assert_eq!(
        fx[0].path(&["noiseSize", "x"]).and_then(Val::as_f32),
        Some(3.0)
    );
    assert_eq!(
        fx[0].path(&["secondaryColor", "r"]).and_then(Val::as_f32),
        Some(1.0)
    );
    assert_eq!(
        fx[0].path(&["secondaryColor", "g"]).and_then(Val::as_f32),
        Some(0.0)
    );
    assert_eq!(fx[0].num("seed"), Some(9.0));
    assert_eq!(fx[1].num("radius"), Some(6.0));
    assert_eq!(fx[2].num("refractionRadius"), Some(12.0));
}

#[test]
fn updating_a_stored_noise_keeps_the_fields_the_patch_does_not_name() {
    // The text node of noise_and_grain.fig that carries a NOISE effect; that effect is at index 1.
    let mut doc = open("noise_and_grain");
    let mut h = History::new(50);
    let id = Guid(1, 5);
    run(
        &mut doc,
        &mut h,
        vec![EditOp::UpdateEffect {
            target: id,
            index: 1,
            patch: EffectPatch {
                radius: Some(3.0),
                ..Default::default()
            },
        }],
    )
    .unwrap();
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let fx = list(&reopened, id, "effects");
    assert_eq!(fx[1].text("type"), Some("NOISE"));
    assert_eq!(fx[1].num("radius"), Some(3.0));
    assert_eq!(fx[1].flag("clipToShape"), Some(false));
    assert_eq!(fx[1].num("seed"), Some(3426.0));
    assert_eq!(fx[1].text("noiseType"), Some("MONOTONE"));
}

#[test]
fn paint_and_effect_specs_have_a_readable_json_form() {
    let op: EditOp = serde_json::from_value(serde_json::json!({
        "op": "add_paint", "target": "1:2", "slot": "fill",
        "paint": { "type": "gradient", "kind": "linear",
                   "stops": [{ "position": 0, "hex": "#000" }, { "position": 1, "hex": "#FFFFFF" }],
                   "from": [0, 0], "to": [1, 1] }
    }))
    .unwrap();
    assert!(matches!(op, EditOp::AddPaint { .. }));
    let op: EditOp = serde_json::from_value(serde_json::json!({
        "op": "add_effect", "target": "1:2",
        "effect": { "type": "drop_shadow", "hex": "#00000040", "offset": [0, 4], "radius": 8 }
    }))
    .unwrap();
    assert!(matches!(op, EditOp::AddEffect { .. }));
}

#[test]
fn whole_node_typography_replaces_the_same_setting_on_character_runs() {
    let mut doc = open("structure");
    let mut h = History::new(10);
    let text = doc.nodes.iter().find(|n| n.kind == "TEXT").unwrap().id;
    // Style the first character so the text has a run override.
    run(
        &mut doc,
        &mut h,
        vec![EditOp::StyleTextRange {
            target: text,
            utf16_start: 0,
            utf16_end: 1,
            style: figstudio_fig::edit::text_runs::TextStyleRunPatch {
                letter_spacing_px: Some(3.0),
                font_size: Some(30.0),
                ..Default::default()
            },
        }],
    )
    .unwrap();
    let op: EditOp = serde_json::from_value(serde_json::json!({
        "op": "set_typography", "target": text.to_string(),
        "line_height": "auto", "letter_spacing": { "percent": 2.0 },
        "paragraph_spacing": 8, "paragraph_indent": 7,
        "align_vertical": "center", "decoration": "underline",
        "case": "upper", "truncate": true, "max_lines": 2
    }))
    .unwrap();
    run(&mut doc, &mut h, vec![op]).unwrap();
    let d = &doc.node(text).unwrap().data;
    assert_eq!(
        d.path(&["lineHeight", "units"]).and_then(Val::as_str),
        Some("PERCENT")
    );
    assert_eq!(
        d.path(&["letterSpacing", "value"]).and_then(Val::as_f32),
        Some(2.0)
    );
    assert_eq!(d.text("textAlignVertical"), Some("CENTER"));
    assert_eq!(d.text("textDecoration"), Some("UNDERLINE"));
    assert_eq!(d.text("textCase"), Some("UPPER"));
    assert_eq!(d.text("textTruncation"), Some("ENDING"));
    assert_eq!(d.num("paragraphSpacing"), Some(8.0));
    assert_eq!(d.num("paragraphIndent"), Some(7.0));
    let runs = d
        .path(&["textData", "styleOverrideTable"])
        .map(Val::items)
        .unwrap_or_default();
    assert!(!runs.is_empty());
    assert!(
        runs.iter().all(|r| r.get("letterSpacing").is_none()),
        "a run kept its letter spacing"
    );
    assert!(
        runs.iter().any(|r| r.get("fontSize").is_some()),
        "an unrelated run setting was dropped"
    );
    assert!(d.get("derivedTextData").is_none());

    // Text settings on a shape are refused.
    let (mut doc, mut h, rect) = rect();
    let op: EditOp = serde_json::from_value(serde_json::json!({
        "op": "set_typography", "target": rect.to_string(), "case": "upper"
    }))
    .unwrap();
    assert!(run(&mut doc, &mut h, vec![op]).is_err());
}

/// A literal circle-point assignment in `shaders.fig`: layer, fill index, definition.
fn literal_circle_point(doc: &Document) -> (Guid, usize, Guid) {
    doc.nodes
        .iter()
        .find_map(|node| {
            node.data
                .get("fillPaints")?
                .items()
                .iter()
                .enumerate()
                .find_map(|(index, paint)| {
                    paint.get("customEffectId")?;
                    paint
                        .get("componentPropAssignments")?
                        .items()
                        .iter()
                        .find_map(|a| {
                            a.path(&["varValue", "value", "circlePointValue"])?;
                            Some((node.id, index, a.get("defID")?.as_guid()?))
                        })
                })
        })
        .expect("shaders.fig assigns a circle point")
}

#[test]
fn shader_circle_point_edit_writes_only_the_var_value_and_round_trips() {
    let mut doc = open("shaders");
    let mut history = History::new(8);
    let (target, index, prop) = literal_circle_point(&doc);
    let op = |radius: f64| EditOp::SetShaderFillCirclePoint {
        target,
        index,
        prop,
        center_x: 12.5,
        center_y: -3.0,
        radius,
        angle: 45.0,
    };
    let assignment = |doc: &Document| {
        list(doc, target, "fillPaints")[index]
            .get("componentPropAssignments")
            .unwrap()
            .items()
            .iter()
            .find(|a| a.get("defID").and_then(Val::as_guid) == Some(prop))
            .unwrap()
            .clone()
            .into_owned()
    };
    let before = doc.to_bytes().unwrap();
    let original = assignment(&doc);
    assert!(
        original.get("value").is_some(),
        "the public file keeps a legacy value beside varValue"
    );
    run(&mut doc, &mut history, vec![op(30.0)]).unwrap();
    let saved = doc.to_bytes().unwrap();
    let edited = assignment(&Document::from_bytes(&saved).unwrap());
    let point = edited
        .path(&["varValue", "value", "circlePointValue"])
        .unwrap();
    assert_eq!(
        point.path(&["center", "x"]).and_then(Val::as_f32),
        Some(12.5)
    );
    assert_eq!(
        point.path(&["center", "y"]).and_then(Val::as_f32),
        Some(-3.0)
    );
    assert_eq!(point.get("radius").and_then(Val::as_f32), Some(30.0));
    assert_eq!(point.get("angle").and_then(Val::as_f32), Some(45.0));
    // The legacy copy, the type tags and every other field are exactly as they were.
    assert_eq!(edited.get("value"), original.get("value"));
    assert_eq!(edited.get("defID"), original.get("defID"));
    assert_eq!(
        edited.path(&["varValue", "dataType"]),
        original.path(&["varValue", "dataType"])
    );
    // Out of range or not finite: refused, and nothing changes.
    for radius in [-1.0, 251.0, f64::NAN, f64::INFINITY, 1e39] {
        assert!(
            run(&mut doc, &mut history, vec![op(radius)]).is_err(),
            "{radius}"
        );
        assert_eq!(doc.to_bytes().unwrap(), saved, "{radius}");
    }
    history.undo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), before);
    history.redo(&mut doc).unwrap();
    assert_eq!(doc.to_bytes().unwrap(), saved);
}

/// A radial or angular gradient's frame in the layer's unit square: its centre and the rim
/// points one radius out along its x and y axes (the stored matrix maps the unit square into
/// gradient space, where the gradient is a circle of radius .5 centred at (.5, .5)).
#[derive(Clone, Copy, Debug)]
struct Frame {
    centre: [f64; 2],
    rim_x: [f64; 2],
    rim_y: [f64; 2],
}

fn frame(paint: &Val) -> Frame {
    let inverse = figstudio_fig::edit::space::Xform::of(paint)
        .inverse()
        .unwrap();
    Frame {
        centre: inverse.apply((0.5, 0.5)).into(),
        rim_x: inverse.apply((1.0, 0.5)).into(),
        rim_y: inverse.apply((0.5, 1.0)).into(),
    }
}

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn assert_near(actual: [f64; 2], expected: [f64; 2]) {
    assert!(
        (actual[0] - expected[0]).abs() < 1e-5 && (actual[1] - expected[1]).abs() < 1e-5,
        "{actual:?} != {expected:?}"
    );
}

/// The first fill paint of `kind` in the fixture: its layer and the paint's index.
fn first_fill(doc: &Document, kind: &str) -> (Guid, usize) {
    doc.nodes
        .iter()
        .find_map(|n| {
            let index = n
                .data
                .get("fillPaints")?
                .items()
                .iter()
                .position(|p| p.text("type") == Some(kind))?;
            Some((n.id, index))
        })
        .unwrap()
}

#[test]
fn radial_centre_and_rim_handles_move_only_their_part_of_the_gradient() {
    // The fixture's radial has a non-circular, rotated stored transform.
    let mut doc = open("noise_and_grain");
    let mut h = History::new(20);
    let (id, index) = first_fill(&doc, "GRADIENT_RADIAL");
    let edit = |handle, to| EditOp::UpdatePaint {
        target: id,
        slot: PaintSlot::Fill,
        index,
        patch: PaintPatch {
            handle: Some(HandleMove { handle, to }),
            ..Default::default()
        },
    };
    let current = |doc: &Document| frame(&list(doc, id, "fillPaints")[index]);
    let original = doc.to_bytes().unwrap();
    let before = current(&doc);

    // The centre moves: both rim points move with it, so both radii and their directions hold.
    let to = [before.centre[0] + 0.05, before.centre[1] - 0.03];
    run(&mut doc, &mut h, vec![edit(GradientHandle::Centre, to)]).unwrap();
    let after = current(&doc);
    assert_near(after.centre, to);
    assert_near(
        sub(after.rim_x, after.centre),
        sub(before.rim_x, before.centre),
    );
    assert_near(
        sub(after.rim_y, after.centre),
        sub(before.rim_y, before.centre),
    );

    // The x rim moves: the centre and the y axis hold.
    let before = after;
    let to = [before.rim_x[0] + 0.07, before.rim_x[1] - 0.02];
    run(&mut doc, &mut h, vec![edit(GradientHandle::RimX, to)]).unwrap();
    let after = current(&doc);
    assert_near(after.rim_x, to);
    assert_near(after.centre, before.centre);
    assert_near(after.rim_y, before.rim_y);

    // The y rim moves: the centre and the x axis hold.
    let before = after;
    let to = [before.rim_y[0] - 0.04, before.rim_y[1] + 0.06];
    run(&mut doc, &mut h, vec![edit(GradientHandle::RimY, to)]).unwrap();
    let reopened = Document::from_bytes(&doc.to_bytes().unwrap()).unwrap();
    let after = current(&reopened);
    assert_near(after.rim_y, to);
    assert_near(after.centre, before.centre);
    assert_near(after.rim_x, before.rim_x);
    for _ in 0..3 {
        h.undo(&mut doc).unwrap();
    }
    assert_eq!(doc.to_bytes().unwrap(), original);
}

#[test]
fn handle_edits_reject_the_wrong_kind_and_a_collapsed_frame_without_changing_the_file() {
    let (mut doc, mut h, id) = rect();
    let slot = PaintSlot::Fill;
    let set = |kind| EditOp::SetPaints {
        target: id,
        slot,
        paints: vec![PaintSpec::Gradient {
            kind,
            stops: vec![
                StopSpec {
                    position: 0.0,
                    hex: "#FF0000".into(),
                    from: None,
                },
                StopSpec {
                    position: 1.0,
                    hex: "#0000FF".into(),
                    from: None,
                },
            ],
            from: Some([0.0, 0.5]),
            to: Some([1.0, 0.5]),
            opacity: None,
            visible: None,
            blend_mode: None,
        }],
    };
    let edit = |patch| EditOp::UpdatePaint {
        target: id,
        slot,
        index: 0,
        patch,
    };
    let rejected = |doc: &mut Document, h: &mut History, op| {
        let before = doc.to_bytes().unwrap();
        assert!(run(doc, h, vec![op]).is_err());
        assert_eq!(
            doc.to_bytes().unwrap(),
            before,
            "a rejected edit changed the file"
        );
    };

    run(&mut doc, &mut h, vec![set(GradientKind::Linear)]).unwrap();
    rejected(
        &mut doc,
        &mut h,
        edit(PaintPatch {
            handle: Some(HandleMove {
                handle: GradientHandle::Centre,
                to: [0.5, 0.5],
            }),
            ..Default::default()
        }),
    );

    run(&mut doc, &mut h, vec![set(GradientKind::Radial)]).unwrap();
    rejected(
        &mut doc,
        &mut h,
        edit(PaintPatch {
            handles: Some([[0.0, 0.0], [1.0, 1.0]]),
            handle: Some(HandleMove {
                handle: GradientHandle::Centre,
                to: [0.25, 0.25],
            }),
            ..Default::default()
        }),
    );
    // The x rim on the centre leaves the x axis with no length: nothing to draw.
    let centre = frame(&list(&doc, id, "fillPaints")[0]).centre;
    rejected(
        &mut doc,
        &mut h,
        edit(PaintPatch {
            handle: Some(HandleMove {
                handle: GradientHandle::RimX,
                to: centre,
            }),
            ..Default::default()
        }),
    );
}
