//! Regression tests for PR #90 Round 11 component, instance, resolver, transaction, and geometry
//! fixes:
//! 1. `set_component_prop_assignment` clears stale `derivedSymbolData`.
//! 2. `detach_instance` drops/rebuilds stale `derivedTextData`, `derivedTextData.decorations`,
//!    `fillGeometry`, and `strokeGeometry` on overridden or uniformly scaled descendants.
//! 3. `apply_txn_with_policy` & `find_deleted_symbol_reference` block `PatchRaw` bypasses of
//!    `SYMBOL` and `componentPropDefs` deletion/demotion guards.
//! 4. `switch_instance_variant` validates `INSTANCE` and `isStateGroup`, migrates multi-segment
//!    `guidPath` overrides, stops at nested `INSTANCE`/`SYMBOL` boundaries, and skips ambiguous
//!    duplicate `(kind, name)` collisions.
//! 5. `Txn::prepend_earlier_inverse` restores exact pre-coalesce image state across overwrites,
//!    inserts, and removals of the same image hash.
//! 6. `resolve::walk::find_key` (`resolve_path` / `tree_path`) prefers exact `override_key()` over
//!    raw `id` fallback, matching `walk_instance` and `find_override_child`.
//! 7. `set_component_prop_assignment` validates GUID prop existence and `ComponentPropVal` type
//!    against the master / parent `STATE_GROUP`'s `componentPropDefs`.
//! 8. `TEXT_LAYOUT_INPUTS` invalidates `derivedTextData` on `textDecorationThickness`,
//!    `textUnderlineOffset`, `textDecorationStyle`, and `textDecorationSkipInk` patches.

use std::path::PathBuf;

use figstudio_fig::edit::geometry::{
    PathCmd, decode_path_commands, encode_path_commands, make_path_entry, rounded_rect_commands,
};
use figstudio_fig::edit::instances::ComponentPropVal;
use figstudio_fig::edit::vector_net::{
    VectorNetwork, VectorRegion, VectorSegment, VectorVertex, try_encode_vector_network,
};
use figstudio_fig::edit::{EditOp, History, Txn, execute_edit_ops};
use figstudio_fig::resolve::{InstancePath, resolve_instance, resolve_path, tree_path};
use figstudio_fig::{Document, Guid, Obj, Val, intern};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../tests/fixtures/{name}"))
}

fn open_doc(name: &str) -> (Document, Guid, History) {
    let mut doc = Document::open(fixture(name)).unwrap();
    let mut history = History::new(64);
    let page = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreatePage {
            id: None,
            name: "Round11".into(),
        }],
        None,
        None,
        false,
    )
    .unwrap()
    .0
    .created_ids[0];
    (doc, page, history)
}

fn run_ops(doc: &mut Document, history: &mut History, ops: &[EditOp]) -> Vec<Guid> {
    execute_edit_ops(doc, history, ops, None, None, false)
        .unwrap()
        .0
        .created_ids
}

fn create_shape(
    doc: &mut Document,
    history: &mut History,
    kind: &str,
    parent: Guid,
    name: Option<&str>,
    rect: [f64; 4],
) -> Guid {
    run_ops(
        doc,
        history,
        &[EditOp::CreateShape {
            id: None,
            kind: kind.into(),
            parent,
            name: name.map(str::to_owned),
            x: rect[0],
            y: rect[1],
            width: rect[2],
            height: rect[3],
            fill_hex: Some("#cccccc".into()),
            corner_radius: 0.0,
            count: None,
            star_inner_scale: None,
        }],
    )[0]
}

fn create_text(
    doc: &mut Document,
    history: &mut History,
    parent: Guid,
    name: &str,
    chars: &str,
) -> Guid {
    let id = run_ops(
        doc,
        history,
        &[EditOp::CreateText {
            id: None,
            parent,
            x: 0.0,
            y: 0.0,
            characters: chars.into(),
            font_family: "Inter".into(),
            font_style: "Regular".into(),
            font_size: 14.0,
            fill_hex: "#111827".into(),
        }],
    )[0];
    run_ops(
        doc,
        history,
        &[EditOp::Rename {
            target: id,
            name: name.into(),
        }],
    );
    id
}

fn assert_atomic_err(doc: &mut Document, history: &mut History, ops: &[EditOp], needle: &str) {
    let before_rev = doc.revision;
    let before_nodes = doc.nodes.len();
    let before_undo = history.undo_len();
    let err = execute_edit_ops(doc, history, ops, Some("bad"), None, false)
        .expect_err("expected operation to fail atomically");
    let msg = err.to_string();
    assert!(
        msg.contains(needle),
        "expected error containing {needle:?}, got {msg:?}"
    );
    assert_eq!(doc.revision, before_rev);
    assert_eq!(doc.nodes.len(), before_nodes);
    assert_eq!(history.undo_len(), before_undo);
}

fn prop_def(def_id: Guid, name: &str, kind: &str, initial_val: Obj) -> Val {
    Val::Obj(Obj::from([
        ("id", def_id.to_val()),
        ("name", Val::Str(name.into())),
        ("type", Val::Enum(intern(kind))),
        ("initialValue", Val::Obj(initial_val)),
    ]))
}

fn prop_ref(def_id: Guid, field: &str) -> Val {
    Val::Arr(vec![Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        ("componentPropNodeField", Val::Enum(intern(field))),
    ]))])
}

fn guid_path(guids: &[Guid]) -> Val {
    Val::Obj(Obj::from([(
        "guids",
        Val::Arr(guids.iter().map(|g| g.to_val()).collect()),
    )]))
}

fn sample_derived_text_data(blob_idx: usize, with_decorations: bool) -> Val {
    let mut obj = Obj::from([(
        "glyphs",
        Val::Arr(vec![Val::Obj(Obj::from([
            ("commandsBlob", Val::Int(blob_idx as i64)),
            ("fontSize", Val::Float(14.0)),
            (
                "position",
                Val::Obj(Obj::from([("x", Val::Float(0.0)), ("y", Val::Float(14.0))])),
            ),
        ]))]),
    )]);
    if with_decorations {
        obj.insert(
            "decorations",
            Val::Arr(vec![Val::Obj(Obj::from([(
                "rects",
                Val::Arr(vec![Val::Obj(Obj::from([
                    ("x", Val::Float(0.0)),
                    ("y", Val::Float(16.0)),
                    ("w", Val::Float(40.0)),
                    ("h", Val::Float(2.0)),
                ]))]),
            )]))]),
        );
    }
    Val::Obj(obj)
}

fn push_dummy_rect_blob(doc: &mut Document, w: f32, h: f32) -> usize {
    let idx = doc.blobs.len();
    let mut t = Txn::new("add path blob");
    t.add_blobs
        .push(encode_path_commands(&rounded_rect_commands(
            w, h, [0.0; 4], 0.0,
        )));
    doc.apply_txn(&t).unwrap();
    idx
}

fn max_coord(cmds: &[PathCmd]) -> (f32, f32) {
    let mut mx = 0.0f32;
    let mut my = 0.0f32;
    for &c in cmds {
        match c {
            PathCmd::Close => {}
            PathCmd::MoveTo(x, y) | PathCmd::LineTo(x, y) => {
                mx = mx.max(x);
                my = my.max(y);
            }
            PathCmd::QuadTo(cx, cy, x, y) => {
                mx = mx.max(cx).max(x);
                my = my.max(cy).max(y);
            }
            PathCmd::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                mx = mx.max(c1x).max(c2x).max(x);
                my = my.max(c1y).max(c2y).max(y);
            }
        }
    }
    (mx, my)
}

fn resolved_texts(doc: &Document, inst: Guid) -> Vec<String> {
    resolve_instance(doc, inst)
        .unwrap()
        .nodes
        .iter()
        .filter(|r| r.data.text("type") == Some("TEXT"))
        .filter_map(|r| {
            r.data
                .path(&["textData", "characters"])
                .and_then(Val::as_str)
                .map(str::to_owned)
        })
        .collect()
}

/// Item 1: `set_component_prop_assignment` must unset stale `derivedSymbolData` so updated
/// `TEXT`, `BOOL`, and `INSTANCE_SWAP` properties are not shadowed on resolve/render.
#[test]
fn item1_set_component_prop_clears_stale_derived_symbol_data() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    let icon_a = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("IconA"),
        [0.0, 0.0, 24.0, 24.0],
    );
    let _ = create_text(&mut doc, &mut history, icon_a, "Glyph", "IconA");
    let icon_b = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("IconB"),
        [30.0, 0.0, 24.0, 24.0],
    );
    let _ = create_text(&mut doc, &mut history, icon_b, "Glyph", "IconB");
    let card = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("Card"),
        [70.0, 0.0, 120.0, 48.0],
    );
    let label = create_text(&mut doc, &mut history, card, "Label", "Default");
    let badge = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        card,
        Some("Badge"),
        [90.0, 4.0, 12.0, 12.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::CreateComponent { frame: icon_a },
            EditOp::CreateComponent { frame: icon_b },
            EditOp::CreateComponent { frame: card },
        ],
    );
    let slot = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: icon_a,
            parent: card,
            x: 4.0,
            y: 4.0,
        }],
    )[0];

    let def_text = Guid(910, 1);
    let def_bool = Guid(910, 2);
    let def_swap = Guid(910, 3);
    let mut wire = Txn::new("wire component props");
    wire.set_field(
        card,
        "componentPropDefs",
        Val::Arr(vec![
            prop_def(
                def_text,
                "Title",
                "TEXT",
                Obj::from([(
                    "textValue",
                    Val::Obj(Obj::from([("characters", Val::Str("Default".into()))])),
                )]),
            ),
            prop_def(
                def_bool,
                "ShowBadge",
                "BOOL",
                Obj::from([("boolValue", Val::Bool(true))]),
            ),
            prop_def(
                def_swap,
                "Icon",
                "INSTANCE_SWAP",
                Obj::from([("guidValue", icon_a.to_val())]),
            ),
        ]),
    );
    wire.set_field(label, "componentPropRefs", prop_ref(def_text, "TEXT_DATA"));
    wire.set_field(badge, "componentPropRefs", prop_ref(def_bool, "VISIBLE"));
    wire.set_field(
        slot,
        "componentPropRefs",
        prop_ref(def_swap, "OVERRIDDEN_SYMBOL_ID"),
    );
    doc.apply_txn(&wire).unwrap();

    let inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: card,
            parent: page,
            x: 220.0,
            y: 0.0,
        }],
    )[0];

    let label_key = doc.node(label).unwrap().override_key();
    let badge_key = doc.node(badge).unwrap().override_key();
    let slot_key = doc.node(slot).unwrap().override_key();
    let stale_blob = push_dummy_rect_blob(&mut doc, 20.0, 14.0);
    let seed_derived = |doc: &mut Document| {
        let mut t = Txn::new("seed stale derivedSymbolData");
        t.set_field(
            inst,
            "derivedSymbolData",
            Val::Arr(vec![
                Val::Obj(Obj::from([
                    ("guidPath", guid_path(&[label_key])),
                    (
                        "textData",
                        Val::Obj(Obj::from([("characters", Val::Str("StaleCached".into()))])),
                    ),
                    (
                        "derivedTextData",
                        sample_derived_text_data(stale_blob, false),
                    ),
                ])),
                Val::Obj(Obj::from([
                    ("guidPath", guid_path(&[badge_key])),
                    ("visible", Val::Bool(true)),
                ])),
                Val::Obj(Obj::from([
                    ("guidPath", guid_path(&[slot_key])),
                    ("overriddenSymbolID", icon_a.to_val()),
                ])),
            ]),
        );
        doc.apply_txn(&t).unwrap();
    };

    // 1a. TEXT assignment clears derivedSymbolData and resolves new characters.
    seed_derived(&mut doc);
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: "Title".into(),
            val: ComponentPropVal::Text("UpdatedTitle".into()),
        }],
    );
    assert!(
        doc.node(inst)
            .unwrap()
            .data
            .get("derivedSymbolData")
            .is_none(),
        "SetComponentProp(Text) left stale derivedSymbolData"
    );
    let label_resolved =
        resolve_path(&doc, &InstancePath::new(vec![inst, label_key]).unwrap()).unwrap();
    assert_eq!(
        label_resolved
            .data
            .path(&["textData", "characters"])
            .and_then(Val::as_str),
        Some("UpdatedTitle")
    );
    // Undo restores previous derivedSymbolData cleanly.
    history.undo(&mut doc).unwrap();
    assert!(
        doc.node(inst)
            .unwrap()
            .data
            .get("derivedSymbolData")
            .is_some(),
        "Undo did not restore prior derivedSymbolData"
    );

    // 1b. BOOL assignment clears derivedSymbolData and hides badge.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: "ShowBadge".into(),
            val: ComponentPropVal::Bool(false),
        }],
    );
    assert!(
        doc.node(inst)
            .unwrap()
            .data
            .get("derivedSymbolData")
            .is_none(),
        "SetComponentProp(Bool) left stale derivedSymbolData"
    );
    let badge_resolved =
        resolve_path(&doc, &InstancePath::new(vec![inst, badge_key]).unwrap()).unwrap();
    assert_eq!(badge_resolved.data.flag("visible"), Some(false));

    // 1c. INSTANCE_SWAP assignment clears derivedSymbolData and resolves swapped icon.
    seed_derived(&mut doc);
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: "Icon".into(),
            val: ComponentPropVal::InstanceSwap(icon_b),
        }],
    );
    assert!(
        doc.node(inst)
            .unwrap()
            .data
            .get("derivedSymbolData")
            .is_none(),
        "SetComponentProp(InstanceSwap) left stale derivedSymbolData"
    );
    assert!(
        resolved_texts(&doc, inst).contains(&"IconB".to_string()),
        "stale derivedSymbolData shadowed INSTANCE_SWAP property"
    );
}

/// Item 2: `detach_instance` must invalidate/rebuild stale `derivedTextData`,
/// `derivedTextData.decorations`, `fillGeometry`, and `strokeGeometry` while keeping fresh ones.
#[test]
fn item2_detach_instance_drops_or_rebuilds_stale_derived_caches() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    // Master with TEXT (derivedTextData + glyphs + decorations + fill/stroke geometry),
    // ROUNDED_RECTANGLE (pre-baked 100x40 fillGeometry + strokeGeometry), and rescalable VECTOR.
    let master = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("Master"),
        [0.0, 0.0, 200.0, 120.0],
    );
    let text_id = create_text(&mut doc, &mut history, master, "Heading", "Master");
    let box_id = create_shape(
        &mut doc,
        &mut history,
        "ROUNDED_RECTANGLE",
        master,
        Some("Box"),
        [0.0, 30.0, 100.0, 40.0],
    );
    let vec_id = create_shape(
        &mut doc,
        &mut history,
        "VECTOR",
        master,
        Some("IconVec"),
        [110.0, 30.0, 20.0, 20.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetStroke {
                target: box_id,
                hex: Some("#000000".into()),
                weight: Some(2.0),
                align: Some("INSIDE".into()),
            },
            EditOp::CreateComponent { frame: master },
        ],
    );

    let blob_glyph = push_dummy_rect_blob(&mut doc, 10.0, 14.0);
    let blob_box = push_dummy_rect_blob(&mut doc, 100.0, 40.0);
    let blob_vec_fill = push_dummy_rect_blob(&mut doc, 20.0, 20.0);
    let net_bytes = try_encode_vector_network(&VectorNetwork {
        vertices: vec![
            VectorVertex {
                style: 0,
                x: 0.0,
                y: 0.0,
            },
            VectorVertex {
                style: 0,
                x: 20.0,
                y: 0.0,
            },
            VectorVertex {
                style: 0,
                x: 20.0,
                y: 20.0,
            },
        ],
        segments: vec![
            VectorSegment {
                style: 0,
                start: 0,
                tangent_start: (0.0, 0.0),
                end: 1,
                tangent_end: (0.0, 0.0),
            },
            VectorSegment {
                style: 0,
                start: 1,
                tangent_start: (0.0, 0.0),
                end: 2,
                tangent_end: (0.0, 0.0),
            },
            VectorSegment {
                style: 0,
                start: 2,
                tangent_start: (0.0, 0.0),
                end: 0,
                tangent_end: (0.0, 0.0),
            },
        ],
        regions: vec![VectorRegion {
            winding_nonzero: true,
            style_id: 0,
            loops: vec![vec![0, 1, 2]],
        }],
    })
    .unwrap();
    let net_blob = doc.blobs.len();
    let def_label = Guid(912, 1);
    let mut seed = Txn::new("seed derived caches on master children");
    seed.add_blobs.push(net_bytes);
    seed.set_field(
        master,
        "componentPropDefs",
        Val::Arr(vec![prop_def(
            def_label,
            "Heading",
            "TEXT",
            Obj::from([(
                "textValue",
                Val::Obj(Obj::from([("characters", Val::Str("Master".into()))])),
            )]),
        )]),
    );
    seed.set_field(
        text_id,
        "componentPropRefs",
        prop_ref(def_label, "TEXT_DATA"),
    );
    seed.set_field(text_id, "textDecoration", Val::Enum(intern("UNDERLINE")));
    seed.set_field(
        text_id,
        "derivedTextData",
        sample_derived_text_data(blob_glyph, true),
    );
    seed.set_field(
        text_id,
        "fillGeometry",
        Val::Arr(vec![make_path_entry(blob_glyph, false)]),
    );
    seed.set_field(
        text_id,
        "strokeGeometry",
        Val::Arr(vec![make_path_entry(blob_glyph, true)]),
    );
    seed.set_field(
        box_id,
        "fillGeometry",
        Val::Arr(vec![make_path_entry(blob_box, false)]),
    );
    seed.set_field(
        box_id,
        "strokeGeometry",
        Val::Arr(vec![make_path_entry(blob_box, true)]),
    );
    seed.set_field(
        vec_id,
        "vectorData",
        Val::Obj(Obj::from([
            ("vectorNetworkBlob", Val::Int(net_blob as i64)),
            (
                "normalizedSize",
                Val::Obj(Obj::from([
                    ("x", Val::Float(20.0)),
                    ("y", Val::Float(20.0)),
                ])),
            ),
        ])),
    );
    seed.set_field(
        vec_id,
        "fillGeometry",
        Val::Arr(vec![make_path_entry(blob_vec_fill, false)]),
    );
    doc.apply_txn(&seed).unwrap();

    let text_key = doc.node(text_id).unwrap().override_key();
    let box_key = doc.node(box_id).unwrap().override_key();

    // 2a. Text override without fresh derivedTextData -> drops derivedTextData, fillGeometry, strokeGeometry.
    let inst_text = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: master,
            parent: page,
            x: 0.0,
            y: 150.0,
        }],
    )[0];
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst_text,
            prop: "Heading".into(),
            val: ComponentPropVal::Text("DetachedText".into()),
        }],
    );
    let detached_text_root = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DetachInstance {
            instance: inst_text,
        }],
    )[0];
    let detached_text = doc
        .children(detached_text_root)
        .iter()
        .filter_map(|&id| doc.node(id))
        .find(|n| n.kind == "TEXT")
        .unwrap();
    assert_eq!(
        detached_text
            .data
            .path(&["textData", "characters"])
            .and_then(Val::as_str),
        Some("DetachedText")
    );
    assert!(
        detached_text.data.get("derivedTextData").is_none(),
        "detached overridden TEXT kept stale master derivedTextData"
    );
    assert!(
        detached_text.data.get("fillGeometry").is_none(),
        "detached overridden TEXT kept stale master fillGeometry"
    );
    assert!(
        detached_text.data.get("strokeGeometry").is_none(),
        "detached overridden TEXT kept stale master strokeGeometry"
    );

    // 2b. Decoration-only override without fresh derivedTextData -> drops ONLY decorations, keeps glyphs.
    let inst_dec = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: master,
            parent: page,
            x: 250.0,
            y: 150.0,
        }],
    )[0];
    let mut ov_dec = Txn::new("override textDecoration only");
    ov_dec.set_field(
        inst_dec,
        "symbolData",
        Val::Obj(Obj::from([
            ("symbolID", master.to_val()),
            ("uniformScaleFactor", Val::Float(1.0)),
            (
                "symbolOverrides",
                Val::Arr(vec![Val::Obj(Obj::from([
                    ("guidPath", guid_path(&[text_key])),
                    ("textDecoration", Val::Enum(intern("STRIKETHROUGH"))),
                ]))]),
            ),
        ])),
    );
    doc.apply_txn(&ov_dec).unwrap();
    let detached_dec_root = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DetachInstance { instance: inst_dec }],
    )[0];
    let detached_dec_text = doc
        .children(detached_dec_root)
        .iter()
        .filter_map(|&id| doc.node(id))
        .find(|n| n.kind == "TEXT")
        .unwrap();
    let dtd = detached_dec_text
        .data
        .get("derivedTextData")
        .expect("decoration-only override should preserve derivedTextData.glyphs");
    assert!(
        dtd.get("glyphs").is_some(),
        "decoration-only override dropped exact stored glyphs"
    );
    assert!(
        dtd.get("decorations").is_none(),
        "decoration-only override kept stale derivedTextData.decorations"
    );

    // 2b2. Typography override (`fontSize`) without fresh derivedTextData drops whole derivedTextData.
    let inst_font = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: master,
            parent: page,
            x: 380.0,
            y: 150.0,
        }],
    )[0];
    let mut ov_font = Txn::new("override fontSize only");
    ov_font.set_field(
        inst_font,
        "symbolData",
        Val::Obj(Obj::from([
            ("symbolID", master.to_val()),
            ("uniformScaleFactor", Val::Float(1.0)),
            (
                "symbolOverrides",
                Val::Arr(vec![Val::Obj(Obj::from([
                    ("guidPath", guid_path(&[text_key])),
                    ("fontSize", Val::Float(24.0)),
                ]))]),
            ),
        ])),
    );
    doc.apply_txn(&ov_font).unwrap();
    let detached_font_root = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DetachInstance {
            instance: inst_font,
        }],
    )[0];
    let detached_font_text = doc
        .children(detached_font_root)
        .iter()
        .filter_map(|&id| doc.node(id))
        .find(|n| n.kind == "TEXT")
        .unwrap();
    assert!(
        detached_font_text.data.get("derivedTextData").is_none(),
        "fontSize-overridden detached TEXT kept stale derivedTextData"
    );

    // 2c. Text override WITH fresh derivedSymbolData.derivedTextData -> preserves fresh derivedTextData.
    let fresh_glyph_blob = push_dummy_rect_blob(&mut doc, 30.0, 14.0);
    let inst_fresh = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: master,
            parent: page,
            x: 500.0,
            y: 150.0,
        }],
    )[0];
    let mut ov_fresh = Txn::new("override text + fresh derivedTextData");
    ov_fresh.set_field(
        inst_fresh,
        "symbolData",
        Val::Obj(Obj::from([
            ("symbolID", master.to_val()),
            ("uniformScaleFactor", Val::Float(1.0)),
            (
                "symbolOverrides",
                Val::Arr(vec![Val::Obj(Obj::from([
                    ("guidPath", guid_path(&[text_key])),
                    (
                        "textData",
                        Val::Obj(Obj::from([("characters", Val::Str("Fresh".into()))])),
                    ),
                ]))]),
            ),
        ])),
    );
    ov_fresh.set_field(
        inst_fresh,
        "derivedSymbolData",
        Val::Arr(vec![Val::Obj(Obj::from([
            ("guidPath", guid_path(&[text_key])),
            (
                "derivedTextData",
                sample_derived_text_data(fresh_glyph_blob, false),
            ),
        ]))]),
    );
    doc.apply_txn(&ov_fresh).unwrap();
    let detached_fresh_root = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DetachInstance {
            instance: inst_fresh,
        }],
    )[0];
    let detached_fresh_text = doc
        .children(detached_fresh_root)
        .iter()
        .filter_map(|&id| doc.node(id))
        .find(|n| n.kind == "TEXT")
        .unwrap();
    assert_eq!(
        detached_fresh_text
            .data
            .path(&["derivedTextData", "glyphs"])
            .and_then(|v| v.items().first())
            .and_then(|g| g.get("commandsBlob"))
            .and_then(Val::as_u32),
        Some(fresh_glyph_blob as u32),
        "detach dropped fresh derivedTextData supplied by derivedSymbolData"
    );

    // 2d. Uniform scale 2x without fresh derived geometry -> rebuilds parametric fillGeometry to
    // 200x80, drops stale strokeGeometry on box, and drops stale fillGeometry on rescalable VECTOR.
    let inst_scaled = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: master,
            parent: page,
            x: 0.0,
            y: 320.0,
        }],
    )[0];
    let mut scale_t = Txn::new("set uniformScaleFactor = 2.0");
    scale_t.set_field(
        inst_scaled,
        "symbolData",
        Val::Obj(Obj::from([
            ("symbolID", master.to_val()),
            ("symbolOverrides", Val::Arr(Vec::new())),
            ("uniformScaleFactor", Val::Float(2.0)),
        ])),
    );
    doc.apply_txn(&scale_t).unwrap();
    let detached_scaled_root = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DetachInstance {
            instance: inst_scaled,
        }],
    )[0];
    let detached_box = doc
        .children(detached_scaled_root)
        .iter()
        .filter_map(|&id| doc.node(id))
        .find(|n| n.name == "Box")
        .unwrap();
    assert_eq!(
        detached_box.data.path(&["size", "x"]).and_then(Val::as_f32),
        Some(200.0)
    );
    assert_eq!(
        detached_box.data.path(&["size", "y"]).and_then(Val::as_f32),
        Some(80.0)
    );
    assert!(
        detached_box.data.get("strokeGeometry").is_none(),
        "scaled detached box kept stale unscaled strokeGeometry"
    );
    let fg_blob = detached_box
        .data
        .get("fillGeometry")
        .and_then(|v| v.items().first())
        .and_then(|e| e.get("commandsBlob"))
        .and_then(Val::as_u32)
        .expect("parametric box should have rebuilt fillGeometry");
    let cmds = decode_path_commands(&doc.blobs[fg_blob as usize]).unwrap();
    let (mx, my) = max_coord(&cmds);
    assert!(
        (mx - 200.0).abs() < 1e-2 && (my - 80.0).abs() < 1e-2,
        "scaled detached box fillGeometry stayed unscaled: max=({mx}, {my})"
    );
    let detached_vec = doc
        .children(detached_scaled_root)
        .iter()
        .filter_map(|&id| doc.node(id))
        .find(|n| n.kind == "VECTOR")
        .unwrap();
    assert!(
        detached_vec.data.get("fillGeometry").is_none(),
        "scaled detached rescalable VECTOR kept stale unscaled fillGeometry"
    );

    // 2e. Stroke-only override on box drops stale strokeGeometry while keeping valid fillGeometry.
    let inst_stroke = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: master,
            parent: page,
            x: 300.0,
            y: 320.0,
        }],
    )[0];
    let mut ov_stroke = Txn::new("override strokeWeight on box");
    ov_stroke.set_field(
        inst_stroke,
        "symbolData",
        Val::Obj(Obj::from([
            ("symbolID", master.to_val()),
            ("uniformScaleFactor", Val::Float(1.0)),
            (
                "symbolOverrides",
                Val::Arr(vec![Val::Obj(Obj::from([
                    ("guidPath", guid_path(&[box_key])),
                    ("strokeWeight", Val::Float(8.0)),
                ]))]),
            ),
        ])),
    );
    doc.apply_txn(&ov_stroke).unwrap();
    let detached_stroke_root = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DetachInstance {
            instance: inst_stroke,
        }],
    )[0];
    let detached_stroke_box = doc
        .children(detached_stroke_root)
        .iter()
        .filter_map(|&id| doc.node(id))
        .find(|n| n.name == "Box")
        .unwrap();
    assert!(
        detached_stroke_box.data.get("strokeGeometry").is_none(),
        "stroke-overridden detached box kept stale strokeGeometry"
    );
    assert_eq!(
        detached_stroke_box
            .data
            .get("fillGeometry")
            .and_then(|v| v.items().first())
            .and_then(|e| e.get("commandsBlob"))
            .and_then(Val::as_u32),
        Some(blob_box as u32),
        "stroke-only override unnecessarily invalidated valid fillGeometry"
    );

    // 2f. Uniformly scaled instance WITH fresh outer derivedSymbolData.fillGeometry preserves it.
    let fresh_scaled_blob = push_dummy_rect_blob(&mut doc, 200.0, 80.0);
    let inst_scaled_fresh = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: master,
            parent: page,
            x: 520.0,
            y: 320.0,
        }],
    )[0];
    let mut scale_fresh_t = Txn::new("scaled instance with fresh derivedSymbolData.fillGeometry");
    scale_fresh_t.set_field(
        inst_scaled_fresh,
        "symbolData",
        Val::Obj(Obj::from([
            ("symbolID", master.to_val()),
            ("symbolOverrides", Val::Arr(Vec::new())),
            ("uniformScaleFactor", Val::Float(2.0)),
        ])),
    );
    scale_fresh_t.set_field(
        inst_scaled_fresh,
        "derivedSymbolData",
        Val::Arr(vec![Val::Obj(Obj::from([
            ("guidPath", guid_path(&[box_key])),
            (
                "size",
                Val::Obj(Obj::from([
                    ("x", Val::Float(200.0)),
                    ("y", Val::Float(80.0)),
                ])),
            ),
            (
                "fillGeometry",
                Val::Arr(vec![make_path_entry(fresh_scaled_blob, false)]),
            ),
        ]))]),
    );
    doc.apply_txn(&scale_fresh_t).unwrap();
    let detached_sf_root = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::DetachInstance {
            instance: inst_scaled_fresh,
        }],
    )[0];
    let detached_sf_box = doc
        .children(detached_sf_root)
        .iter()
        .filter_map(|&id| doc.node(id))
        .find(|n| n.name == "Box")
        .unwrap();
    assert_eq!(
        detached_sf_box
            .data
            .get("fillGeometry")
            .and_then(|v| v.items().first())
            .and_then(|e| e.get("commandsBlob"))
            .and_then(Val::as_u32),
        Some(fresh_scaled_blob as u32),
        "detach discarded fresh outer derivedSymbolData.fillGeometry"
    );
}

/// Item 3: `PatchRaw` cannot bypass `SYMBOL` or `componentPropDefs` deletion/demotion guards,
/// whether standalone or combined with `DeleteNode` in one atomic batch/transaction.
#[test]
fn item3_patch_raw_cannot_bypass_symbol_or_prop_def_deletion_guards() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    let target_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("TargetIcon"),
        [0.0, 0.0, 24.0, 24.0],
    );
    let target_txt = create_text(&mut doc, &mut history, target_sym, "T", "Target");
    let fallback_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("FallbackIcon"),
        [30.0, 0.0, 24.0, 24.0],
    );
    let owner_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("Owner"),
        [60.0, 0.0, 60.0, 40.0],
    );
    let child_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("Child"),
        [130.0, 0.0, 60.0, 40.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::CreateComponent { frame: target_sym },
            EditOp::CreateComponent {
                frame: fallback_sym,
            },
            EditOp::CreateComponent { frame: owner_sym },
            EditOp::CreateComponent { frame: child_sym },
        ],
    );
    let slot = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: fallback_sym,
            parent: child_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];

    let parent_def = Guid(913, 1);
    let child_def = Guid(913, 2);
    let mut wire = Txn::new("wire parentPropDefId + swap target");
    wire.set_field(
        owner_sym,
        "componentPropDefs",
        Val::Arr(vec![prop_def(
            parent_def,
            "Icon",
            "INSTANCE_SWAP",
            Obj::from([("guidValue", target_sym.to_val())]),
        )]),
    );
    wire.set_field(
        child_sym,
        "componentPropDefs",
        Val::Arr(vec![Val::Obj(Obj::from([
            ("id", child_def.to_val()),
            ("name", Val::Str("Icon".into())),
            ("type", Val::Enum(intern("INSTANCE_SWAP"))),
            ("parentPropDefId", parent_def.to_val()),
        ]))]),
    );
    wire.set_field(
        slot,
        "componentPropRefs",
        prop_ref(child_def, "OVERRIDDEN_SYMBOL_ID"),
    );
    doc.apply_txn(&wire).unwrap();

    let inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: child_sym,
            parent: page,
            x: 220.0,
            y: 0.0,
        }],
    )[0];
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: "Icon".into(),
            val: ComponentPropVal::InstanceSwap(target_sym),
        }],
    );

    // 3a. Atomic raw Txn: Modify(target_sym.type = FRAME) + Delete(target_sym subtree) must reject!
    let mut raw_demote_delete = Txn::new("bypass symbol delete guard");
    raw_demote_delete.set_field(target_sym, "type", Val::Enum(intern("FRAME")));
    raw_demote_delete.delete_node(target_txt);
    raw_demote_delete.delete_node(target_sym);
    let err = doc
        .apply_txn(&raw_demote_delete)
        .expect_err("Modify(type=FRAME) + Delete must not bypass deleted_symbols guard");
    assert!(err.to_string().contains("component master"), "got: {err}");
    assert!(doc.node(target_sym).is_some());

    // 3a (batch): EditOp::PatchRaw(type=FRAME) + DeleteNode must also reject atomically!
    let demote_target_op: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": target_sym.to_string(),
        "set": { "type": "FRAME" }
    }))
    .unwrap();
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[
            demote_target_op.clone(),
            EditOp::DeleteNode { target: target_sym },
        ],
        "component master",
    );

    // 3c (demote without delete): standalone PatchRaw(target_sym.type = FRAME) must reject while referenced!
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[demote_target_op],
        "component master",
    );

    // 3b. Standalone PatchRaw(owner_sym, unset: ["componentPropDefs"]) must reject while child_sym inherits!
    let unset_defs_op: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": owner_sym.to_string(),
        "set": {},
        "unset": ["componentPropDefs"]
    }))
    .unwrap();
    assert_atomic_err(
        &mut doc,
        &mut history,
        std::slice::from_ref(&unset_defs_op),
        "property definition",
    );

    // 3b (batch): [PatchRaw(unset componentPropDefs), DeleteNode(owner_sym)] must reject!
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[unset_defs_op, EditOp::DeleteNode { target: owner_sym }],
        "property definition",
    );

    // 3b (raw Txn): Modify(unset componentPropDefs) + Delete(owner_sym) in one Txn must reject!
    let mut raw_unset_del = Txn::new("bypass prop def guard");
    raw_unset_del.unset_field(owner_sym, "componentPropDefs");
    raw_unset_del.delete_node(owner_sym);
    let err = doc
        .apply_txn(&raw_unset_del)
        .expect_err("Modify(unset componentPropDefs) + Delete must reject");
    assert!(
        err.to_string().contains("property definition"),
        "got: {err}"
    );

    // 3b (overwrite with empty array): PatchRaw(componentPropDefs: []) must also reject!
    let clear_defs_op: EditOp = serde_json::from_value(serde_json::json!({
        "op": "patch_raw",
        "target": owner_sym.to_string(),
        "set": { "componentPropDefs": [] }
    }))
    .unwrap();
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[clear_defs_op],
        "property definition",
    );
}

/// Item 4: `switch_instance_variant` validates `INSTANCE` and `isStateGroup`, migrates
/// multi-segment `guidPath` overrides, stops at nested `INSTANCE`/`SYMBOL` boundaries, and skips
/// ambiguous duplicate `(kind, name)` collisions.
#[test]
fn item4_switch_variant_validation_nested_paths_and_signatures() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    // 4a. Non-INSTANCE target rejects atomically.
    let plain_frame = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("NotAnInstance"),
        [0.0, 0.0, 60.0, 40.0],
    );
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::SwitchVariant {
            instance: plain_frame,
            variants: vec![("State".into(), "Hover".into())],
        }],
        "INSTANCE",
    );

    // 4b. Parent FRAME without `isStateGroup: true` rejects atomically.
    let plain_group = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("PlainGroup"),
        [0.0, 60.0, 200.0, 60.0],
    );
    let v1_bad = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        plain_group,
        Some("State=Default"),
        [0.0, 0.0, 80.0, 40.0],
    );
    let v2_bad = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        plain_group,
        Some("State=Hover"),
        [100.0, 0.0, 80.0, 40.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::CreateComponent { frame: v1_bad },
            EditOp::CreateComponent { frame: v2_bad },
        ],
    );
    let bad_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: v1_bad,
            parent: page,
            x: 0.0,
            y: 140.0,
        }],
    )[0];
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::SwitchVariant {
            instance: bad_inst,
            variants: vec![("State".into(), "Hover".into())],
        }],
        "state group",
    );

    // 4c. Real state group (`isStateGroup: true`) with:
    // - nested INSTANCE ("Icon") whose master has a TEXT child ("Title") colliding with the
    //   variant's own direct TEXT child ("Title") -> boundary stop prevents false collision!
    // - multi-segment override `[old_icon_key, inner_leaf_key]` -> migrates `guids[0]`!
    // - duplicate `(TEXT, "Dup")` layers in variant -> ambiguous, skipped (not remapped)!
    let icon_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("IconMaster"),
        [300.0, 0.0, 24.0, 24.0],
    );
    let icon_leaf = create_text(&mut doc, &mut history, icon_sym, "Title", "Star");
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateComponent { frame: icon_sym }],
    );

    let state_group = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("ButtonSet"),
        [300.0, 50.0, 260.0, 80.0],
    );
    let mut sg_flag = Txn::new("mark state group");
    sg_flag.set_field(state_group, "isStateGroup", Val::Bool(true));
    doc.apply_txn(&sg_flag).unwrap();

    let build_variant = |doc: &mut Document, history: &mut History, name: &str, x: f64| {
        let sym = create_shape(
            doc,
            history,
            "FRAME",
            state_group,
            Some(name),
            [x, 0.0, 120.0, 48.0],
        );
        let title = create_text(doc, history, sym, "Title", "DefaultTitle");
        let dup_a = create_text(doc, history, sym, "Dup", "DupA");
        let dup_b = create_text(doc, history, sym, "Dup", "DupB");
        run_ops(doc, history, &[EditOp::CreateComponent { frame: sym }]);
        let icon_inst = run_ops(
            doc,
            history,
            &[EditOp::InstantiateComponent {
                symbol: icon_sym,
                parent: sym,
                x: 4.0,
                y: 4.0,
            }],
        )[0];
        run_ops(
            doc,
            history,
            &[EditOp::Rename {
                target: icon_inst,
                name: "Icon".into(),
            }],
        );
        (sym, title, dup_a, dup_b, icon_inst)
    };

    let (var_def, def_title, def_dup_a, _def_dup_b, def_icon) =
        build_variant(&mut doc, &mut history, "State=Default", 0.0);
    let (var_hov, hov_title, _hov_dup_a, _hov_dup_b, hov_icon) =
        build_variant(&mut doc, &mut history, "State=Hover", 130.0);

    let inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: var_def,
            parent: page,
            x: 300.0,
            y: 160.0,
        }],
    )[0];

    let def_icon_key = doc.node(def_icon).unwrap().override_key();
    let hov_icon_key = doc.node(hov_icon).unwrap().override_key();
    let leaf_key = doc.node(icon_leaf).unwrap().override_key();
    let def_title_key = doc.node(def_title).unwrap().override_key();
    let hov_title_key = doc.node(hov_title).unwrap().override_key();
    let def_dup_key = doc.node(def_dup_a).unwrap().override_key();

    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetInstanceOverride {
                instance: inst,
                override_path: vec![def_icon_key, leaf_key],
                characters: Some("CustomStar".into()),
                visible: None,
                fill_hex: None,
                opacity: None,
            },
            EditOp::SetInstanceOverride {
                instance: inst,
                override_path: vec![def_title_key],
                characters: Some("CustomTitle".into()),
                visible: None,
                fill_hex: None,
                opacity: None,
            },
            EditOp::SetInstanceOverride {
                instance: inst,
                override_path: vec![def_dup_key],
                characters: Some("AmbiguousEdit".into()),
                visible: None,
                fill_hex: None,
                opacity: None,
            },
        ],
    );

    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SwitchVariant {
            instance: inst,
            variants: vec![("State".into(), "Hover".into())],
        }],
    );

    assert_eq!(
        doc.node(inst)
            .unwrap()
            .data
            .get("overriddenSymbolID")
            .and_then(Val::as_guid),
        Some(var_hov)
    );

    // Multi-segment nested override migrated to `[hov_icon_key, leaf_key]`.
    let nested_resolved = resolve_path(
        &doc,
        &InstancePath::new(vec![inst, hov_icon_key, leaf_key]).unwrap(),
    )
    .unwrap();
    assert_eq!(
        nested_resolved
            .data
            .path(&["textData", "characters"])
            .and_then(Val::as_str),
        Some("CustomStar"),
        "multi-segment nested override did not survive SwitchVariant"
    );

    // Direct unique "Title" migrated to `[hov_title_key]`.
    let title_resolved =
        resolve_path(&doc, &InstancePath::new(vec![inst, hov_title_key]).unwrap()).unwrap();
    assert_eq!(
        title_resolved
            .data
            .path(&["textData", "characters"])
            .and_then(Val::as_str),
        Some("CustomTitle"),
        "unique Title override did not migrate"
    );

    // Ambiguous duplicate "Dup" override stayed at its original key (not arbitrarily remapped).
    let ov_paths: Vec<Vec<Guid>> = doc
        .node(inst)
        .unwrap()
        .data
        .path(&["symbolData", "symbolOverrides"])
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .map(|e| {
            e.path(&["guidPath", "guids"])
                .map(Val::items)
                .unwrap_or_default()
                .iter()
                .filter_map(Val::as_guid)
                .collect()
        })
        .collect();
    assert!(
        ov_paths.contains(&vec![def_dup_key]),
        "ambiguous duplicate (kind, name) override was arbitrarily remapped: {ov_paths:?}"
    );
}

/// Item 5: `Txn::prepend_earlier_inverse` must let `earlier_inv` supersede `later_inv` on image
/// hashes so coalesced image edits undo back to the exact pre-coalesce state and redo cleanly.
#[test]
fn item5_coalesced_txn_image_undo_restores_original_state() {
    let (mut doc, _page, mut history) = open_doc("structure.fig");
    let h_over = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string();
    let h_new = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string();
    let h_del = "cccccccccccccccccccccccccccccccccccccccc".to_string();
    let h_readd = "dddddddddddddddddddddddddddddddddddddddd".to_string();
    let h_replace = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee".to_string();

    // Seed initial image state: h_over = B0, h_readd = R0, h_replace = E0, h_new = None, h_del = None.
    let mut init = Txn::new("seed images");
    init.add_images.push((h_over.clone(), b"B0".to_vec()));
    init.add_images.push((h_readd.clone(), b"R0".to_vec()));
    init.add_images.push((h_replace.clone(), b"E0".to_vec()));
    doc.apply_txn(&init).unwrap();

    // Coalesced pair: overwrite, insert+overwrite, insert+remove, remove+insert, remove+add in one txn.
    let undo_before = history.undo_len();
    let mut t1 = Txn::new("img tick 1").with_coalesce("img:coalesce");
    t1.add_images.push((h_over.clone(), b"B1".to_vec()));
    t1.add_images.push((h_new.clone(), b"N1".to_vec()));
    t1.add_images.push((h_del.clone(), b"D1".to_vec()));
    t1.remove_images.push(h_readd.clone());
    t1.remove_images.push(h_replace.clone());
    t1.add_images.push((h_replace.clone(), b"E1".to_vec()));
    history.execute(&mut doc, t1).unwrap();

    let mut t2 = Txn::new("img tick 2").with_coalesce("img:coalesce");
    t2.add_images.push((h_over.clone(), b"B2".to_vec()));
    t2.add_images.push((h_new.clone(), b"N2".to_vec()));
    t2.remove_images.push(h_del.clone());
    t2.add_images.push((h_readd.clone(), b"R2".to_vec()));
    t2.add_images.push((h_replace.clone(), b"E2".to_vec()));
    history.execute(&mut doc, t2).unwrap();

    assert_eq!(
        history.undo_len(),
        undo_before + 1,
        "expected coalesced undo entry"
    );
    assert_eq!(doc.images.get(&h_over).map(Vec::as_slice), Some(&b"B2"[..]));
    assert_eq!(doc.images.get(&h_new).map(Vec::as_slice), Some(&b"N2"[..]));
    assert_eq!(doc.images.get(&h_del), None);
    assert_eq!(
        doc.images.get(&h_readd).map(Vec::as_slice),
        Some(&b"R2"[..])
    );
    assert_eq!(
        doc.images.get(&h_replace).map(Vec::as_slice),
        Some(&b"E2"[..])
    );

    // Undo MUST restore exact pre-coalesce state: B0, None, None, R0, E0.
    history.undo(&mut doc).unwrap();
    assert_eq!(
        doc.images.get(&h_over).map(Vec::as_slice),
        Some(&b"B0"[..]),
        "coalesced overwrite undo restored B1 instead of B0"
    );
    assert_eq!(
        doc.images.get(&h_new),
        None,
        "coalesced insert+overwrite undo leaked intermediate N1 instead of removing"
    );
    assert_eq!(
        doc.images.get(&h_del),
        None,
        "coalesced insert+remove undo leaked intermediate D1 instead of removing"
    );
    assert_eq!(
        doc.images.get(&h_readd).map(Vec::as_slice),
        Some(&b"R0"[..]),
        "coalesced remove+insert undo did not restore R0"
    );
    assert_eq!(
        doc.images.get(&h_replace).map(Vec::as_slice),
        Some(&b"E0"[..]),
        "coalesced remove+add-in-same-txn undo did not restore E0"
    );

    // Redo MUST restore post-coalesce state: B2, N2, None, R2, E2.
    history.redo(&mut doc).unwrap();
    assert_eq!(doc.images.get(&h_over).map(Vec::as_slice), Some(&b"B2"[..]));
    assert_eq!(doc.images.get(&h_new).map(Vec::as_slice), Some(&b"N2"[..]));
    assert_eq!(doc.images.get(&h_del), None);
    assert_eq!(
        doc.images.get(&h_readd).map(Vec::as_slice),
        Some(&b"R2"[..])
    );
    assert_eq!(
        doc.images.get(&h_replace).map(Vec::as_slice),
        Some(&b"E2"[..])
    );
}

/// Item 6: `resolve::walk::find_key` (`resolve_path` / `tree_path`) must prefer exact
/// `override_key()` over a raw `id` fallback, matching `walk_instance` in BOTH child orders.
#[test]
fn item6_resolve_path_prefers_exact_override_key_over_raw_id_fallback() {
    for raw_id_first_in_children in [false, true] {
        let (mut doc, page, mut history) = open_doc("structure.fig");

        let sym = create_shape(
            &mut doc,
            &mut history,
            "FRAME",
            page,
            Some("KeyedMaster"),
            [0.0, 0.0, 120.0, 40.0],
        );
        run_ops(
            &mut doc,
            &mut history,
            &[EditOp::CreateComponent { frame: sym }],
        );

        let (raw_node, exact_node) = if raw_id_first_in_children {
            let a = create_text(&mut doc, &mut history, sym, "RawIdNode", "WrongRawId");
            let b = create_text(&mut doc, &mut history, sym, "ExactKeyNode", "ExactKey");
            (a, b)
        } else {
            let b = create_text(&mut doc, &mut history, sym, "ExactKeyNode", "ExactKey");
            let a = create_text(&mut doc, &mut history, sym, "RawIdNode", "WrongRawId");
            (a, b)
        };

        // Give `raw_node` a different `overrideKey` (G2), and give `exact_node` `overrideKey == raw_node`.
        let other_key = Guid(916, 99);
        let mut keys_txn = Txn::new("wire colliding overrideKey");
        keys_txn.set_field(raw_node, "overrideKey", other_key.to_val());
        keys_txn.set_field(exact_node, "overrideKey", raw_node.to_val());
        doc.apply_txn(&keys_txn).unwrap();

        let inst = run_ops(
            &mut doc,
            &mut history,
            &[EditOp::InstantiateComponent {
                symbol: sym,
                parent: page,
                x: 150.0,
                y: 0.0,
            }],
        )[0];

        let query_path = InstancePath::new(vec![inst, raw_node]).unwrap();
        let walk = resolve_instance(&doc, inst).unwrap();
        let walked = walk.nodes.iter().find(|r| r.path == query_path).unwrap();
        let resolved = resolve_path(&doc, &query_path).unwrap();
        let chain = tree_path(&doc, &query_path).unwrap();

        assert_eq!(walked.node, exact_node);
        assert_eq!(
            resolved.node, exact_node,
            "resolve_path picked raw-id fallback over exact overrideKey (order={raw_id_first_in_children})"
        );
        assert_eq!(
            resolved
                .data
                .path(&["textData", "characters"])
                .and_then(Val::as_str),
            Some("ExactKey")
        );
        assert_eq!(
            chain,
            vec![inst, exact_node],
            "tree_path picked raw-id fallback over exact overrideKey"
        );
    }
}

/// Item 7: `set_component_prop_assignment` must validate GUID prop queries against the master /
/// parent `STATE_GROUP`'s `componentPropDefs` and check `ComponentPropVal` variant against `type`.
#[test]
fn item7_set_component_prop_validates_guid_existence_and_type_match() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    let icon_a = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("IconA"),
        [0.0, 0.0, 24.0, 24.0],
    );
    let icon_b = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("IconB"),
        [30.0, 0.0, 24.0, 24.0],
    );
    let state_group = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("Set"),
        [70.0, 0.0, 140.0, 60.0],
    );
    let variant = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        state_group,
        Some("Size=M"),
        [0.0, 0.0, 100.0, 40.0],
    );
    let label = create_text(&mut doc, &mut history, variant, "Label", "Hi");
    let badge = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        variant,
        Some("Badge"),
        [80.0, 4.0, 12.0, 12.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::CreateComponent { frame: icon_a },
            EditOp::CreateComponent { frame: icon_b },
            EditOp::CreateComponent { frame: variant },
        ],
    );
    let slot = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: icon_a,
            parent: variant,
            x: 4.0,
            y: 4.0,
        }],
    )[0];

    let def_text = Guid(917, 1);
    let def_bool = Guid(917, 2);
    let def_swap = Guid(917, 3);
    let mut wire = Txn::new("wire state group and variant prop defs");
    wire.set_field(state_group, "isStateGroup", Val::Bool(true));
    wire.set_field(
        state_group,
        "componentPropDefs",
        Val::Arr(vec![prop_def(
            def_bool,
            "ShowBadge",
            "BOOL",
            Obj::from([("boolValue", Val::Bool(true))]),
        )]),
    );
    wire.set_field(
        variant,
        "componentPropDefs",
        Val::Arr(vec![
            prop_def(
                def_text,
                "Title",
                "TEXT",
                Obj::from([(
                    "textValue",
                    Val::Obj(Obj::from([("characters", Val::Str("Hi".into()))])),
                )]),
            ),
            prop_def(
                def_swap,
                "Icon",
                "INSTANCE_SWAP",
                Obj::from([("guidValue", icon_a.to_val())]),
            ),
        ]),
    );
    wire.set_field(label, "componentPropRefs", prop_ref(def_text, "TEXT_DATA"));
    wire.set_field(badge, "componentPropRefs", prop_ref(def_bool, "VISIBLE"));
    wire.set_field(
        slot,
        "componentPropRefs",
        prop_ref(def_swap, "OVERRIDDEN_SYMBOL_ID"),
    );
    doc.apply_txn(&wire).unwrap();

    let inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: variant,
            parent: page,
            x: 240.0,
            y: 0.0,
        }],
    )[0];

    // Unknown GUID must reject atomically.
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: "999:999".into(),
            val: ComponentPropVal::Bool(false),
        }],
        "not found",
    );

    // Mismatched types (both by GUID and by name) must reject atomically.
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: def_text.to_string(),
            val: ComponentPropVal::Bool(true),
        }],
        "TEXT",
    );
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: def_bool.to_string(),
            val: ComponentPropVal::Text("wrong".into()),
        }],
        "BOOL",
    );
    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::SetComponentProp {
            instance: inst,
            prop: "Icon".into(),
            val: ComponentPropVal::Bool(false),
        }],
        "INSTANCE_SWAP",
    );

    // Matching GUID queries on both master SYMBOL and parent STATE_GROUP succeed.
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetComponentProp {
                instance: inst,
                prop: def_text.to_string(),
                val: ComponentPropVal::Text("ValidGuidText".into()),
            },
            EditOp::SetComponentProp {
                instance: inst,
                prop: def_bool.to_string(),
                val: ComponentPropVal::Bool(false),
            },
            EditOp::SetComponentProp {
                instance: inst,
                prop: def_swap.to_string(),
                val: ComponentPropVal::InstanceSwap(icon_b),
            },
        ],
    );
    let label_key = doc.node(label).unwrap().override_key();
    let badge_key = doc.node(badge).unwrap().override_key();
    assert_eq!(
        resolve_path(&doc, &InstancePath::new(vec![inst, label_key]).unwrap())
            .unwrap()
            .data
            .path(&["textData", "characters"])
            .and_then(Val::as_str),
        Some("ValidGuidText")
    );
    assert_eq!(
        resolve_path(&doc, &InstancePath::new(vec![inst, badge_key]).unwrap())
            .unwrap()
            .data
            .flag("visible"),
        Some(false)
    );
}

/// Item 8: `TEXT_LAYOUT_INPUTS` must include `textDecorationThickness`, `textUnderlineOffset`,
/// `textDecorationStyle`, and `textDecorationSkipInk` so `PatchRaw` invalidates stale
/// `derivedTextData` cleanly.
#[test]
fn item8_patch_raw_decoration_fields_invalidate_derived_text_data() {
    let (mut doc, page, mut history) = open_doc("shaders.fig");
    let text_id = create_text(&mut doc, &mut history, page, "Decorated", "Underline");
    let blob_idx = push_dummy_rect_blob(&mut doc, 40.0, 14.0);

    let cases: [(&str, serde_json::Value); 4] = [
        (
            "textDecorationThickness",
            serde_json::json!({ "value": 3.0, "units": "PIXELS" }),
        ),
        (
            "textUnderlineOffset",
            serde_json::json!({ "value": 4.0, "units": "PIXELS" }),
        ),
        ("textDecorationStyle", serde_json::json!("WAVY")),
        ("textDecorationSkipInk", serde_json::json!(false)),
    ];

    for (field, value) in cases {
        let mut seed = Txn::new("seed derivedTextData");
        seed.set_field(
            text_id,
            "derivedTextData",
            sample_derived_text_data(blob_idx, true),
        );
        doc.apply_txn(&seed).unwrap();
        assert!(
            doc.node(text_id)
                .unwrap()
                .data
                .get("derivedTextData")
                .is_some()
        );

        let mut set_map = serde_json::Map::new();
        set_map.insert(field.to_string(), value);
        let op: EditOp = serde_json::from_value(serde_json::json!({
            "op": "patch_raw",
            "target": text_id.to_string(),
            "set": set_map,
        }))
        .unwrap();
        run_ops(&mut doc, &mut history, &[op]);
        assert!(
            doc.node(text_id)
                .unwrap()
                .data
                .get("derivedTextData")
                .is_none(),
            "PatchRaw setting {field} left stale derivedTextData"
        );
    }
}
