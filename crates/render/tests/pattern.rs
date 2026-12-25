//! Figma patterns use a live source layer, including the component properties of its instances.
mod common;

use common::{document, id, instance, node, obj, paint, pixel, size};
use figstudio_fig::edit::{ComponentPropKind, EditOp, History, Txn, execute_edit_ops};
use figstudio_fig::{Document, Guid, Val, intern, resolve};
use figstudio_render::{Frame, Renderer, Viewport, kurbo::Affine};

fn pattern(source: u32, scale: f64, spacing: f64) -> Val {
    Val::Arr(vec![obj(&[
        ("type", Val::Str("PATTERN".into())),
        ("sourceNodeId", id(source).to_val()),
        ("scale", Val::Float(scale)),
        ("patternSpacing", size(spacing, spacing)),
        ("patternTileType", Val::Str("RECTANGULAR".into())),
        ("horizontalAlignment", Val::Str("START".into())),
        ("verticalAlignment", Val::Str("START".into())),
    ])])
}

fn render(doc: &Document, root: u32) -> Frame {
    Renderer::new().render(
        doc,
        id(root),
        &Viewport {
            width: 80,
            height: 80,
            transform: Affine::IDENTITY,
            background: None,
        },
    )
}

fn component_source() -> Document {
    let mut target = node(2, 1, "RECTANGLE");
    target.data.set("size", size(80., 80.));
    target.data.set("fillPaints", pattern(3, 1., 0.25));
    let mut source = node(3, 1, "SYMBOL");
    source.data.set("size", size(20., 20.));
    source
        .data
        .set("transform", obj(&[("m02", Val::Float(200.))]));
    let mut inst = instance(4, 3, 5, vec![]);
    inst.data.set("size", size(20., 20.));
    inst.data.set(
        "componentPropAssignments",
        Val::Arr(vec![obj(&[
            ("defID", id(20).to_val()),
            ("value", obj(&[])),
            (
                "varValue",
                obj(&[
                    (
                        "value",
                        obj(&[("slotContentIdValue", obj(&[("guid", id(7).to_val())]))]),
                    ),
                    ("dataType", Val::Str("SLOT_CONTENT_ID".into())),
                ]),
            ),
        ])]),
    );
    let mut master = node(5, 9, "SYMBOL");
    master.data.set("size", size(20., 20.));
    master.data.set(
        "componentPropDefs",
        Val::Arr(vec![obj(&[
            ("id", id(20).to_val()),
            ("type", Val::Str("SLOT".into())),
        ])]),
    );
    let mut slot = node(6, 5, "FRAME");
    slot.data.set("size", size(12., 12.));
    slot.data.set(
        "transform",
        obj(&[("m02", Val::Float(4.)), ("m12", Val::Float(4.))]),
    );
    slot.data.set(
        "parameterConsumptionMap",
        obj(&[(
            "entries",
            Val::Arr(vec![obj(&[
                ("variableField", Val::Str("SLOT_CONTENT_ID".into())),
                (
                    "variableData",
                    obj(&[
                        ("dataType", Val::Str("PROP_REF".into())),
                        (
                            "value",
                            obj(&[("propRefValue", obj(&[("defId", id(20).to_val())]))]),
                        ),
                    ]),
                ),
            ])]),
        )]),
    );
    let mut default = node(10, 6, "RECTANGLE");
    default.data.set("size", size(12., 12.));
    default.data.set("fillPaints", paint(0., 0., 1.));
    let mut helper = node(7, 9, "FRAME");
    helper.data.set("size", size(12., 12.));
    helper.data.set("isSlotContent", Val::Bool(true));
    helper.data.set(
        "transform",
        obj(&[("m02", Val::Float(4.)), ("m12", Val::Float(4.))]),
    );
    let mut leaf = node(8, 7, "RECTANGLE");
    leaf.data.set("overrideKey", id(8).to_val());
    leaf.data.set("size", size(6., 6.));
    leaf.data.set(
        "transform",
        obj(&[("m02", Val::Float(2.)), ("m12", Val::Float(2.))]),
    );
    leaf.data.set("fillPaints", paint(1., 0., 0.));
    let mut default_instance = instance(11, 1, 5, vec![]);
    default_instance.data.set("size", size(20., 20.));
    default_instance
        .data
        .set("transform", obj(&[("m02", Val::Float(40.))]));
    let mut page = node(1, 0, "CANVAS");
    page.data.set("size", size(80., 80.));
    document(vec![
        page,
        target,
        source,
        inst,
        master,
        slot,
        default,
        helper,
        leaf,
        node(9, 0, "CANVAS"),
        default_instance,
    ])
}

#[test]
fn a_pattern_draws_the_assigned_slot_inside_its_component_at_each_repeat() {
    let doc = component_source();
    let frame = render(&doc, 2);
    let px = frame.pixmap.data_as_u8_slice();
    for (x, y) in [(8, 8), (33, 8), (8, 33), (58, 58)] {
        assert_eq!(pixel(px, x, y), &[255, 0, 0, 255], "at {x}, {y}");
    }
    let mut renderer = Renderer::new();
    let svg = renderer
        .render_export_svg_complete(&doc, id(2), 1., None, usize::MAX, |_| None)
        .unwrap();
    assert!(svg.markup.contains("<pattern "));
    assert!(
        svg.stats.approximated_paints > 0,
        "SVG embeds a raster tile"
    );
    let encoded = svg
        .markup
        .split("data:image/png;base64,")
        .nth(1)
        .and_then(|tail| tail.split('"').next())
        .expect("pattern SVG embeds a PNG tile");
    use base64::Engine as _;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap();
    let tile = image::load_from_memory(&decoded).unwrap().to_rgba8();
    let pixels: Vec<_> = tile.pixels().collect();
    assert!(
        pixels
            .iter()
            .any(|p| p[0] == 255 && p[1] == 0 && p[2] == 0 && p[3] == 255),
        "the embedded raster includes the assigned slot"
    );
    assert!(
        pixels.iter().any(|p| p[3] == 0),
        "the raster keeps the tile gap"
    );
    for x in [1, 14, 22] {
        assert_eq!(pixel(px, x, 8)[3], 0, "at {x}");
    }
    assert_eq!(frame.stats.unsupported_paints, 0);
}

#[test]
fn assigned_slot_children_replace_defaults_in_the_instance_and_inspector() {
    let doc = component_source();
    let walk = resolve::resolve_instance(&doc, id(4)).unwrap();
    assert_eq!(
        walk.nodes.iter().map(|n| n.node).collect::<Vec<_>>(),
        [id(6), id(8)]
    );
    let path = &walk.nodes[1].path;
    assert_eq!(resolve::resolve_path(&doc, path).unwrap().node, id(8));
    let mut renderer = Renderer::new();
    let slot = &walk.nodes[0].path;
    let layouts = renderer.child_layouts(&doc, id(4), Some(slot), 10);
    assert_eq!(layouts.len(), 1);
    assert_eq!(layouts[0].node, id(8));
    let default = resolve::resolve_instance(&doc, id(11)).unwrap();
    assert_eq!(
        default.nodes.iter().map(|n| n.node).collect::<Vec<_>>(),
        [id(6), id(10)]
    );
    assert!(layouts[0].hits(
        &doc,
        figstudio_render::kurbo::Point::new(208., 8.),
        Default::default(),
        &[]
    ));
    assert!(!layouts[0].hits(
        &doc,
        figstudio_render::kurbo::Point::new(214., 14.),
        Default::default(),
        &[]
    ));
    let viewport = Viewport {
        width: 80,
        height: 80,
        transform: Affine::translate((-200., 0.)),
        background: None,
    };
    let frame = renderer.render(&doc, id(4), &viewport);
    let single = renderer.render_path(&doc, path, &viewport);
    for image in [&frame, &single] {
        assert_eq!(
            pixel(image.pixmap.data_as_u8_slice(), 8, 8),
            &[255, 0, 0, 255]
        );
        assert_eq!(pixel(image.pixmap.data_as_u8_slice(), 14, 14)[3], 0);
    }
}

#[test]
fn measured_pattern_gaps_scale_with_the_tile_in_fills_and_strokes() {
    for (kind, scale, spacing, width, period) in [
        ("fillPaints", 1., 0.5, 10, 15),
        ("fillPaints", 1., 1., 10, 20),
        ("fillPaints", 2., 0.5, 20, 30),
        ("strokePaints", 1., 0.5, 10, 15),
    ] {
        let mut target = node(2, 1, "RECTANGLE");
        target.data.set("size", size(80., 40.));
        target.data.set(kind, pattern(3, scale, spacing));
        if kind == "strokePaints" {
            target.data.set("strokeWeight", Val::Float(8.));
            target.data.set("strokeAlign", Val::Str("INSIDE".into()));
        }
        let mut tile = node(3, 1, "RECTANGLE");
        tile.data.set("size", size(10., 10.));
        tile.data.set("fillPaints", paint(1., 0., 0.));
        let doc = document(vec![node(1, 0, "CANVAS"), target, tile]);
        let frame = render(&doc, 2);
        let px = frame.pixmap.data_as_u8_slice();
        for x in [2, width - 2, period + 2, period + width - 2] {
            assert_eq!(pixel(px, x, 3), &[255, 0, 0, 255], "{kind} {x}");
        }
        for x in [width + 2, period + width + 2] {
            assert_eq!(pixel(px, x, 3)[3], 0, "{kind} gap at {x}");
        }
    }
}

#[test]
fn helper_frames_do_not_draw_or_intercept_hits_on_the_page() {
    let mut doc = component_source();
    // The helper is on the library page alongside the master. Move the master away.
    doc.nodes
        .iter_mut()
        .find(|n| n.id == id(5))
        .unwrap()
        .data
        .set("transform", obj(&[("m02", Val::Float(200.))]));
    let frame = render(&doc, 9);
    assert_eq!(pixel(frame.pixmap.data_as_u8_slice(), 8, 8)[3], 0);
    assert_eq!(
        figstudio_render::hit_test(&doc, id(9), figstudio_render::kurbo::Point::new(8., 8.)),
        None
    );
    let before = figstudio_render::content_bounds(&doc, id(9)).unwrap();
    doc.nodes
        .iter_mut()
        .find(|n| n.id == id(7))
        .unwrap()
        .data
        .set("transform", obj(&[("m02", Val::Float(-1000.))]));
    assert_eq!(
        figstudio_render::content_bounds(&doc, id(9)).unwrap(),
        before
    );
}

#[test]
fn slot_descendants_with_empty_override_keys_have_distinct_paths() {
    let mut doc = component_source();
    let empty = Guid(u32::MAX, u32::MAX).to_val();
    let mut sibling = node(16, 7, "RECTANGLE");
    sibling.data.set("overrideKey", empty.clone());
    let mut nodes = std::mem::take(&mut doc.nodes);
    let first = nodes.iter_mut().find(|n| n.id == id(8)).unwrap();
    first.data.set("overrideKey", empty);
    nodes.push(sibling);
    doc.set_nodes(nodes).unwrap();
    let walk = resolve::resolve_instance(&doc, id(4)).unwrap();
    assert_eq!(walk.nodes.len(), 3);
    for child in &walk.nodes[1..] {
        assert_eq!(
            resolve::resolve_path(&doc, &child.path).unwrap().node,
            child.node
        );
    }
}

#[test]
fn inaccessible_slot_assignments_keep_the_default_content() {
    for invalid in [id(99), id(3), id(6)] {
        let mut doc = component_source();
        let assignment = obj(&[
            ("defID", id(20).to_val()),
            (
                "varValue",
                obj(&[(
                    "value",
                    obj(&[("slotContentIdValue", obj(&[("guid", invalid.to_val())]))]),
                )]),
            ),
        ]);
        doc.nodes
            .iter_mut()
            .find(|n| n.id == id(4))
            .unwrap()
            .data
            .set("componentPropAssignments", Val::Arr(vec![assignment]));
        let walk = resolve::resolve_instance(&doc, id(4)).unwrap();
        assert_eq!(
            walk.nodes.iter().map(|n| n.node).collect::<Vec<_>>(),
            [id(6), id(10)]
        );
    }
}

#[test]
fn linked_slot_property_uses_the_parent_assignment() {
    let mut doc = component_source();
    let master = doc.nodes.iter_mut().find(|n| n.id == id(5)).unwrap();
    master.data.set(
        "componentPropDefs",
        Val::Arr(vec![
            obj(&[("id", id(20).to_val()), ("type", Val::Str("SLOT".into()))]),
            obj(&[
                ("id", id(21).to_val()),
                ("type", Val::Str("SLOT".into())),
                ("parentPropDefId", id(20).to_val()),
            ]),
        ]),
    );
    let slot = doc.nodes.iter_mut().find(|n| n.id == id(6)).unwrap();
    slot.data
        .path(&["parameterConsumptionMap", "entries"])
        .unwrap();
    slot.data.set(
        "parameterConsumptionMap",
        obj(&[(
            "entries",
            Val::Arr(vec![obj(&[
                ("variableField", Val::Str("SLOT_CONTENT_ID".into())),
                (
                    "variableData",
                    obj(&[
                        ("dataType", Val::Str("PROP_REF".into())),
                        (
                            "value",
                            obj(&[("propRefValue", obj(&[("defId", id(21).to_val())]))]),
                        ),
                    ]),
                ),
            ])]),
        )]),
    );
    let walk = resolve::resolve_instance(&doc, id(4)).unwrap();
    assert_eq!(
        walk.nodes.iter().map(|n| n.node).collect::<Vec<_>>(),
        [id(6), id(8)]
    );
    assert_eq!(
        pixel(render(&doc, 2).pixmap.data_as_u8_slice(), 8, 8),
        &[255, 0, 0, 255]
    );
}

#[test]
fn a_nested_component_can_forward_its_parent_slot_assignment() {
    let mut doc = component_source();
    let retained: Vec<_> = doc
        .nodes
        .iter()
        .filter(|n| n.id != id(6) && n.id != id(10))
        .cloned()
        .collect();
    doc.set_nodes(retained).unwrap();
    let root = doc.nodes.iter_mut().find(|n| n.id == id(5)).unwrap();
    let defs = root.data.get("componentPropDefs").unwrap().items().to_vec();
    let nested_def = obj(&[
        ("id", id(21).to_val()),
        ("type", Val::Str("SLOT".into())),
        ("parentPropDefId", id(20).to_val()),
        (
            "varValue",
            obj(&[(
                "value",
                obj(&[(
                    "slotContentIdValue",
                    obj(&[("guid", Val::Guid(Guid(u32::MAX, u32::MAX)))]),
                )]),
            )]),
        ),
    ]);
    root.data.set(
        "componentPropDefs",
        Val::Arr(defs.into_iter().chain([nested_def.clone()]).collect()),
    );
    let mut nested_symbol = node(13, 9, "SYMBOL");
    nested_symbol
        .data
        .set("componentPropDefs", Val::Arr(vec![nested_def.clone()]));
    let mut nested_instance = instance(12, 5, 13, vec![]);
    nested_instance.data.set("size", size(20., 20.));
    let mut nested_slot = node(14, 13, "FRAME");
    nested_slot.data.set("size", size(12., 12.));
    nested_slot.data.set(
        "parameterConsumptionMap",
        obj(&[(
            "entries",
            Val::Arr(vec![obj(&[
                ("variableField", Val::Str("SLOT_CONTENT_ID".into())),
                (
                    "variableData",
                    obj(&[
                        ("dataType", Val::Str("PROP_REF".into())),
                        (
                            "value",
                            obj(&[("propRefValue", obj(&[("defId", id(21).to_val())]))]),
                        ),
                    ]),
                ),
            ])]),
        )]),
    );
    let mut content = node(15, 7, "RECTANGLE");
    content.data.set("overrideKey", id(15).to_val());
    content.data.set("fillPaints", paint(0., 1., 0.));
    doc.nodes
        .extend([nested_instance, nested_symbol, nested_slot, content]);
    doc.set_nodes(doc.nodes.clone()).unwrap();
    let walk = resolve::resolve_instance(&doc, id(4)).unwrap();
    assert!(
        walk.nodes.iter().any(|n| n.node == id(15)),
        "the outer assignment reaches the forwarded slot"
    );
    assert!(
        !walk.nodes.iter().any(|n| n.node == id(10)),
        "the default slot frame was removed"
    );
}

#[test]
fn invalid_slot_content_does_not_replace_the_default_in_a_pattern() {
    let mut doc = component_source();
    doc.nodes
        .iter_mut()
        .find(|n| n.id == id(7))
        .unwrap()
        .data
        .set("isSlotContent", Val::Bool(false));
    let frame = render(&doc, 2);
    assert!(
        frame.stats.approximated_paints > 1,
        "invalid slot and raster pattern are counted"
    );
    assert_eq!(
        pixel(frame.pixmap.data_as_u8_slice(), 8, 8),
        &[0, 0, 255, 255]
    );
}

#[test]
fn slot_content_cannot_recursively_replace_itself() {
    let mut doc = component_source();
    let binding = doc
        .node(id(6))
        .unwrap()
        .data
        .get("parameterConsumptionMap")
        .unwrap()
        .clone();
    doc.nodes
        .iter_mut()
        .find(|n| n.id == id(8))
        .unwrap()
        .data
        .set("parameterConsumptionMap", binding);
    let leaf = doc.nodes.iter_mut().find(|n| n.id == id(8)).unwrap();
    leaf.kind = "FRAME".into();
    let walk = resolve::resolve_instance(&doc, id(4)).unwrap();
    assert!(!walk.truncated);
    assert_eq!(walk.nodes.len(), 2);
    let frame = render(&doc, 2);
    assert!(frame.stats.approximated_paints > 1);
    assert!(frame.stats.attempted_work < 100);
}

#[test]
fn unsupported_pattern_sources_are_counted_without_recursive_expansion() {
    for source in [2, 99] {
        let mut target = node(2, 1, "RECTANGLE");
        target.data.set("size", size(8., 8.));
        target.data.set("fillPaints", pattern(source, 1., 0.));
        let doc = document(vec![node(1, 0, "CANVAS"), target]);
        let frame = render(&doc, 2);
        assert_eq!(frame.stats.unsupported_paints, 1);
        assert!(frame.stats.attempted_work < 10);
    }
}

/// An 80 x 40 rectangle filled or stroked with a 10 x 10 tile, with one pattern field changed.
fn placed(kind: &str, key: &str, value: Val) -> Document {
    let mut list = pattern(3, 1., 0.5);
    let Val::Arr(paints) = &mut list else {
        unreachable!()
    };
    paints[0].set(key, value);
    let mut target = node(2, 1, "RECTANGLE");
    target.data.set("size", size(80., 40.));
    target.data.set(kind, list);
    target.data.set("strokeWeight", Val::Float(8.));
    target.data.set("strokeAlign", Val::Str("INSIDE".into()));
    let mut tile = node(3, 1, "RECTANGLE");
    tile.data.set("size", size(10., 10.));
    tile.data.set("fillPaints", paint(1., 0., 0.));
    document(vec![node(1, 0, "CANVAS"), target, tile])
}

// Center, end and hexagonal placement is not confirmed against a Figma export.
#[test]
fn unconfirmed_placements_and_negative_spacing_draw_nothing_and_are_counted() {
    let text = |v: &str| Val::Str(v.into());
    for kind in ["fillPaints", "strokePaints"] {
        for (key, value) in [
            ("horizontalAlignment", text("CENTER")),
            ("horizontalAlignment", text("END")),
            ("verticalAlignment", text("CENTER")),
            ("verticalAlignment", text("END")),
            ("patternTileType", text("HORIZONTAL_HEXAGONAL")),
            ("patternTileType", text("VERTICAL_HEXAGONAL")),
            ("patternSpacing", size(-0.25, 0.)),
            ("patternSpacing", size(0., -0.25)),
        ] {
            let frame = render(&placed(kind, key, value.clone()), 2);
            let px = frame.pixmap.data_as_u8_slice();
            assert!(px.iter().all(|&b| b == 0), "{kind} {key} {value:?}");
            assert_eq!(frame.stats.unsupported_paints, 1, "{kind} {key} {value:?}");
        }
    }
}

#[test]
fn a_pattern_of_an_ancestor_stops_at_the_cycle() {
    let mut frame = node(2, 1, "FRAME");
    frame.data.set("fillPaints", paint(0., 1., 0.));
    let mut inner = node(3, 2, "RECTANGLE");
    inner.data.set("size", size(20., 20.));
    inner.data.set("fillPaints", pattern(2, 0.5, 0.));
    let doc = document(vec![node(1, 0, "CANVAS"), frame, inner]);
    let frame = render(&doc, 2);
    assert_eq!(
        pixel(frame.pixmap.data_as_u8_slice(), 30, 30),
        &[0, 255, 0, 255]
    );
    // The outer pattern draws; the same pattern met again inside its tile is skipped.
    assert_eq!(frame.stats.approximated_paints, 1);
    assert_eq!(frame.stats.unsupported_paints, 1);
}

fn run_ops(doc: &mut Document, history: &mut History, ops: &[EditOp]) -> Vec<Guid> {
    execute_edit_ops(doc, history, ops, Some("test"), None, false)
        .unwrap()
        .0
        .created_ids
}

fn shape(
    kind: &str,
    parent: Guid,
    name: &str,
    [x, y, width, height]: [f64; 4],
    fill: Option<&str>,
) -> EditOp {
    EditOp::CreateShape {
        id: None,
        kind: kind.into(),
        parent,
        name: Some(name.into()),
        x,
        y,
        width,
        height,
        corner_radius: 0.0,
        fill_hex: fill.map(str::to_owned),
        count: None,
        star_inner_scale: None,
    }
}

#[test]
fn a_slot_content_created_by_the_edit_op_is_drawn_in_the_instance() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/motion.fig"
    );
    let mut doc = Document::open(path).unwrap();
    let mut history = History::new(16);
    let page = doc.pages[0];
    let symbol = run_ops(
        &mut doc,
        &mut history,
        &[shape("FRAME", page, "Slot Card", [0., 0., 40., 30.], None)],
    )[0];
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateComponent { frame: symbol }],
    );
    let prop = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::AddComponentProp {
            component: symbol,
            name: "Content".into(),
            kind: ComponentPropKind::Slot,
            default: None,
        }],
    )[0];
    let placeholder = run_ops(
        &mut doc,
        &mut history,
        &[shape("FRAME", symbol, "Content", [4., 4., 30., 20.], None)],
    )[0];
    let binding = obj(&[(
        "entries",
        Val::Arr(vec![obj(&[
            ("variableField", Val::Enum(intern("SLOT_CONTENT_ID"))),
            (
                "variableData",
                obj(&[
                    ("dataType", Val::Enum(intern("PROP_REF"))),
                    (
                        "value",
                        obj(&[("propRefValue", obj(&[("defId", prop.to_val())]))]),
                    ),
                ]),
            ),
        ])]),
    )]);
    let mut bind = Txn::new("bind slot placeholder");
    bind.set_field(placeholder, "parameterConsumptionMap", binding);
    doc.apply_txn(&bind).unwrap();
    let instance = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol,
            parent: page,
            x: 0.0,
            y: 0.0,
        }],
    )[0];
    let picked = run_ops(
        &mut doc,
        &mut history,
        &[shape("FRAME", page, "Picked", [0., 100., 20., 20.], None)],
    )[0];
    run_ops(
        &mut doc,
        &mut history,
        &[shape(
            "RECTANGLE",
            picked,
            "Dot",
            [0., 0., 12., 12.],
            Some("#ff0000"),
        )],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateComponent { frame: picked }],
    );

    let viewport = Viewport {
        width: 80,
        height: 80,
        transform: Affine::IDENTITY,
        background: None,
    };
    let before = Renderer::new().render(&doc, page, &viewport);
    assert_ne!(
        pixel(before.pixmap.data_as_u8_slice(), 8, 8),
        &[255, 0, 0, 255]
    );

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateSlotContent {
            instance,
            prop: prop.to_string(),
            component: Some(picked),
        }],
    );
    let after = Renderer::new().render(&doc, page, &viewport);
    assert_eq!(
        pixel(after.pixmap.data_as_u8_slice(), 8, 8),
        &[255, 0, 0, 255]
    );
}
