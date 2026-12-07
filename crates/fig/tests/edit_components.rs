//! Integration tests for components and instances: text-override style runs,
//! instantiation/detach appearance and layout inheritance, detach size limits,
//! selective override resets, HUG Auto Layout preservation, and top-level swaps.

mod common;

use common::{
    apply_field, assert_atomic_err, auto_layout_op, build_fanout_chain, instantiate, open_fixture,
    override_entry, run_ops as run, set_chars, shape_op, size_of as node_size, text_op as text,
};
use figstudio_fig::edit::text_runs::TextStyleRunPatch;
use figstudio_fig::edit::{EditOp, History, Txn};
use figstudio_fig::resolve::resolve_instance;
use figstudio_fig::{Document, Guid, Obj, Val, intern};

fn open() -> (Document, History) {
    open_fixture("structure.fig")
}

fn frame(parent: Guid, w: f64, h: f64) -> EditOp {
    shape_op("FRAME", parent, None, [0.0, 0.0, w, h], None)
}

fn detach(doc: &mut Document, history: &mut History, instance: Guid) -> Guid {
    run(doc, history, &[EditOp::DetachInstance { instance }])[0]
}

fn resize(doc: &mut Document, history: &mut History, target: Guid, width: f64, height: f64) {
    run(
        doc,
        history,
        &[EditOp::Resize {
            target,
            width,
            height,
        }],
    );
}

fn swap_inst(doc: &mut Document, history: &mut History, instance: Guid, symbol: Guid) {
    run(doc, history, &[EditOp::SwapInstance { instance, symbol }]);
}

fn bold(start: usize, end: usize, target: Guid) -> EditOp {
    EditOp::StyleTextRange {
        target,
        utf16_start: start,
        utf16_end: end,
        style: TextStyleRunPatch {
            font_style: Some("Bold".into()),
            ..Default::default()
        },
    }
}

fn style_ids(td: &Val) -> Vec<u32> {
    td.get("characterStyleIDs")
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .map(|v| v.as_u32().unwrap_or(0))
        .collect()
}

fn first_override_text_data(doc: &Document, instance: Guid) -> Val {
    doc.node(instance)
        .unwrap()
        .data
        .path(&["symbolData", "symbolOverrides"])
        .map(Val::items)
        .unwrap_or_default()[0]
        .get("textData")
        .unwrap()
        .clone()
        .into_owned()
}

/// A component whose text layer "Label" has its first two characters bold, and one instance.
fn styled_component(doc: &mut Document, history: &mut History) -> (Guid, Guid, Guid) {
    let page = doc.pages[0];
    let master = run(doc, history, &[frame(page, 120.0, 40.0)])[0];
    let label = run(doc, history, &[text(master, 4.0, 4.0, "Label")])[0];
    run(
        doc,
        history,
        &[bold(0, 2, label), EditOp::CreateComponent { frame: master }],
    );
    let instance = instantiate(doc, history, master, page, [300.0, 0.0]);
    (master, label, instance)
}

fn styled_card(doc: &mut Document, history: &mut History) -> Guid {
    let page = doc.pages[0];
    let card = run(
        doc,
        history,
        &[EditOp::CreateShape {
            id: None,
            kind: "FRAME".into(),
            parent: page,
            name: Some("Card".into()),
            x: 0.0,
            y: 0.0,
            width: 160.0,
            height: 90.0,
            corner_radius: 12.0,
            fill_hex: Some("#336699".into()),
            count: None,
            star_inner_scale: None,
        }],
    )[0];
    run(
        doc,
        history,
        &[
            EditOp::SetStroke {
                target: card,
                hex: Some("#112233".into()),
                weight: Some(3.0),
                align: Some("INSIDE".into()),
            },
            EditOp::SetAutoLayout {
                target: card,
                mode: "VERTICAL".into(),
                spacing: Some(8.0),
                counter_spacing: None,
                padding: Some([4.0, 6.0, 8.0, 10.0]),
                primary_sizing: None,
                counter_sizing: None,
                primary_align: None,
                counter_align: None,
                wrap: None,
            },
            EditOp::CreateComponent { frame: card },
        ],
    );
    card
}

fn derived_markers(doc: &Document, instance: Guid) -> Vec<f32> {
    doc.node(instance)
        .unwrap()
        .data
        .get("derivedSymbolData")
        .map(Val::items)
        .unwrap_or_default()
        .iter()
        .filter_map(|e| e.path(&["size", "x"]).and_then(Val::as_f32))
        .collect()
}

fn solid_rgb(data: &Val) -> Option<(f32, f32, f32)> {
    let c = data.get("fillPaints")?.items().first()?.get("color")?;
    Some((c.num("r")?, c.num("g")?, c.num("b")?))
}

/// What an instance draws around the component's children.
const APPEARANCE_FIELDS: [&str; 5] = [
    "fillPaints",
    "strokePaints",
    "strokeWeight",
    "strokeAlign",
    "cornerRadius",
];

/// Auto-Layout container fields a detached frame needs.
const LAYOUT_FIELDS: [&str; 3] = ["stackMode", "stackSpacing", "stackVerticalPadding"];

// ---- instance text overrides -----------------------------------------------------------

#[test]
fn instance_text_override_preserves_style_runs() {
    let (mut doc, mut history) = open();
    let page = doc.pages[0];

    // 1. First and repeated length-changing overrides keep master's bold run and extra textData fields.
    let (_, label, instance) = styled_component(&mut doc, &mut history);
    let path = vec![doc.node(label).unwrap().override_key()];

    set_chars(&mut doc, &mut history, instance, &path, "Label!");
    let td = first_override_text_data(&doc, instance);
    assert_eq!(td.text("characters"), Some("Label!"));
    let ids = style_ids(&td);
    assert!(
        ids.len() >= 2 && ids[0] != 0 && ids[0] == ids[1],
        "the master's bold run was dropped from the override: {ids:?}"
    );
    assert_eq!(td.get("styleOverrideTable").unwrap().items().len(), 1);

    // Seed another textData field on the override entry and verify repeated overrides keep both.
    let mut sym = doc
        .node(instance)
        .unwrap()
        .data
        .get("symbolData")
        .unwrap()
        .clone()
        .into_owned();
    let mut list = sym.get("symbolOverrides").unwrap().items().to_vec();
    let mut seeded_td = list[0].get("textData").unwrap().clone().into_owned();
    seeded_td.set("truncationStartIndex", Val::Int(3));
    list[0].set("textData", seeded_td);
    sym.set("symbolOverrides", Val::Arr(list));
    apply_field(&mut doc, instance, "symbolData", sym);

    set_chars(&mut doc, &mut history, instance, &path, "Label!!");
    let td2 = first_override_text_data(&doc, instance);
    assert_eq!(td2.text("characters"), Some("Label!!"));
    let ids2 = style_ids(&td2);
    assert!(
        ids2.len() >= 2 && ids2[0] != 0 && ids2[0] == ids2[1],
        "the bold run was dropped by the second override: {ids2:?}"
    );
    assert_eq!(
        td2.get("truncationStartIndex").and_then(Val::as_u32),
        Some(3),
        "the override's other textData fields were dropped"
    );

    // 2. Equal-length replacement "Hi a" -> "Hi b" keeps [1, 1, 0, 1], pure insertion "Hi  b"
    // inherits preceding unstyled slot 0 -> [1, 1, 0, 0, 1], and undo restores "Hi b".
    let eq_master = run(&mut doc, &mut history, &[frame(page, 160.0, 40.0)])[0];
    let eq_label = run(&mut doc, &mut history, &[text(eq_master, 4.0, 4.0, "Hi a")])[0];
    run(
        &mut doc,
        &mut history,
        &[
            bold(0, 2, eq_label),
            bold(3, 4, eq_label),
            EditOp::CreateComponent { frame: eq_master },
        ],
    );
    let eq_inst = instantiate(&mut doc, &mut history, eq_master, page, [300.0, 80.0]);
    let eq_path = vec![doc.node(eq_label).unwrap().override_key()];

    set_chars(&mut doc, &mut history, eq_inst, &eq_path, "Hi b");
    let td_eq = first_override_text_data(&doc, eq_inst);
    assert_eq!(td_eq.text("characters"), Some("Hi b"));
    assert_eq!(
        style_ids(&td_eq),
        vec![1, 1, 0, 1],
        "equal-length instance override dropped bold style after unstyled space"
    );

    set_chars(&mut doc, &mut history, eq_inst, &eq_path, "Hi  b");
    let td_ins = first_override_text_data(&doc, eq_inst);
    assert_eq!(td_ins.text("characters"), Some("Hi  b"));
    assert_eq!(
        style_ids(&td_ins),
        vec![1, 1, 0, 0, 1],
        "pure insertion changed preceding-slot inheritance"
    );

    history.undo(&mut doc).unwrap();
    let td_undone = first_override_text_data(&doc, eq_inst);
    assert_eq!(td_undone.text("characters"), Some("Hi b"));
    assert_eq!(style_ids(&td_undone), vec![1, 1, 0, 1]);
}

// ---- instantiate, detach, and reset ----------------------------------------------------

#[test]
fn instantiate_and_detach_preserve_master_appearance_and_layout() {
    let (mut doc, mut history) = open();
    let card = styled_card(&mut doc, &mut history);
    let page = doc.pages[0];
    let instance = instantiate(&mut doc, &mut history, card, page, [200.0, 0.0]);

    // Live INSTANCE copies the master's container appearance.
    let master = doc.node(card).unwrap();
    let inst = doc.node(instance).unwrap();
    for field in APPEARANCE_FIELDS {
        assert!(master.data.get(field).is_some(), "fixture lacks {field}");
        assert_eq!(
            inst.data.get(field),
            master.data.get(field),
            "the instance lost the master's {field}"
        );
    }

    // Detached FRAME keeps both container appearance and Auto-Layout container fields.
    let detached = detach(&mut doc, &mut history, instance);
    let master = doc.node(card).unwrap();
    let frame = doc.node(detached).unwrap();
    assert_eq!(frame.kind, "FRAME");
    for field in APPEARANCE_FIELDS.into_iter().chain(LAYOUT_FIELDS) {
        assert!(master.data.get(field).is_some(), "fixture lacks {field}");
        assert_eq!(
            frame.data.get(field),
            master.data.get(field),
            "the detached frame lost the master's {field}"
        );
    }
}

#[test]
fn detach_refuses_an_instance_too_big_to_materialize() {
    let (mut doc, mut history) = open();
    let page = doc.pages[0];
    let root = build_fanout_chain(&mut doc, &mut history, page, 17);
    let instance = instantiate(&mut doc, &mut history, root, page, [0.0, 0.0]);
    assert!(
        resolve_instance(&doc, instance).unwrap().truncated,
        "fan-out fixture must exceed MAX_RESOLVED_NODES"
    );

    assert_atomic_err(
        &mut doc,
        &mut history,
        &[EditOp::DetachInstance { instance }],
    );
    assert!(doc.node(instance).is_some(), "the instance was deleted");
}

#[test]
fn resetting_one_override_path_drops_its_stale_derived_data_only() {
    let derived_marker = |path: &[Guid], marker: f64| {
        // `size.x` marks the entry: derived entries are schema-checked `NodeChange`s.
        override_entry(
            path,
            &[(
                "size",
                Val::Obj(Obj::from([
                    ("x", Val::Float(marker)),
                    ("y", Val::Float(1.0)),
                ])),
            )],
        )
    };

    for field in [None, Some("textData".to_string())] {
        let (mut doc, mut history) = open();
        let (master, label, instance) = styled_component(&mut doc, &mut history);
        let other = run(&mut doc, &mut history, &[text(master, 4.0, 30.0, "Other")])[0];
        let path = vec![doc.node(label).unwrap().override_key()];
        let other_path = vec![doc.node(other).unwrap().override_key()];
        set_chars(&mut doc, &mut history, instance, &path, "Changed");

        apply_field(
            &mut doc,
            instance,
            "derivedSymbolData",
            Val::Arr(vec![
                derived_marker(&path, 1.0),
                derived_marker(&other_path, 2.0),
            ]),
        );

        run(
            &mut doc,
            &mut history,
            &[EditOp::ResetInstanceOverride {
                instance,
                override_path: Some(path.clone()),
                field: field.clone(),
            }],
        );
        assert_eq!(
            derived_markers(&doc, instance),
            vec![2.0_f32],
            "field {field:?}: derived data of the reset path survived"
        );
    }
}

// ---- HUG Auto Layout on instances, detach semantics, top-level swap --------------------

#[test]
fn touching_a_hug_auto_layout_instance_does_not_collapse_its_size() {
    let (mut doc, mut history) = open();
    let page = doc.pages[0];
    let master = run(&mut doc, &mut history, &[frame(page, 120.0, 48.0)])[0];
    let label = run(&mut doc, &mut history, &[text(master, 8.0, 8.0, "Button")])[0];
    run(
        &mut doc,
        &mut history,
        &[
            auto_layout_op(master, "VERTICAL", 4.0, 8.0, true),
            EditOp::CreateComponent { frame: master },
        ],
    );

    let inst_standalone = instantiate(&mut doc, &mut history, master, page, [200.0, 0.0]);
    let outer = run(&mut doc, &mut history, &[frame(page, 300.0, 80.0)])[0];
    run(
        &mut doc,
        &mut history,
        &[auto_layout_op(outer, "HORIZONTAL", 8.0, 4.0, true)],
    );
    let inst_nested_in_stack = instantiate(&mut doc, &mut history, master, outer, [0.0, 0.0]);
    let sibling = run(&mut doc, &mut history, &[frame(outer, 40.0, 40.0)])[0];

    // Seed Figma-style HUG Auto Layout fields on both instances.
    let mut seed = Txn::new("seed imported HUG instance fields");
    for inst in [inst_standalone, inst_nested_in_stack] {
        seed.modify(
            inst,
            Obj::from([
                ("stackMode", Val::Enum(intern("VERTICAL"))),
                ("stackPrimarySizing", Val::Enum(intern("RESIZE_TO_FIT"))),
                ("stackCounterSizing", Val::Enum(intern("RESIZE_TO_FIT"))),
                ("stackHorizontalPadding", Val::Float(8.0)),
                ("stackVerticalPadding", Val::Float(8.0)),
                (
                    "size",
                    Val::Obj(Obj::from([
                        ("x", Val::Float(120.0)),
                        ("y", Val::Float(48.0)),
                    ])),
                ),
            ]),
            Vec::new(),
        );
    }
    doc.apply_txn(&seed).unwrap();

    // 1. Touching the standalone instance via SetInstanceOverride must not collapse it.
    let label_key = doc.node(label).unwrap().override_key();
    set_chars(
        &mut doc,
        &mut history,
        inst_standalone,
        &[label_key],
        "Save",
    );
    assert_eq!(
        node_size(&doc, inst_standalone),
        (120.0, 48.0),
        "standalone HUG instance collapsed when touched by SetInstanceOverride"
    );

    // 2. Resizing a sibling in an Auto Layout parent must not collapse the child HUG instance.
    resize(&mut doc, &mut history, sibling, 60.0, 40.0);
    assert_eq!(
        node_size(&doc, inst_nested_in_stack),
        (120.0, 48.0),
        "HUG instance inside Auto Layout frame collapsed when ancestor re-solved"
    );
}

#[test]
fn detaching_a_hug_instance_preserves_border_inclusive_hug_and_resized_dimensions() {
    let (mut doc, mut history) = open();
    let page = doc.pages[0];
    let master = run(&mut doc, &mut history, &[frame(page, 100.0, 40.0)])[0];
    run(
        &mut doc,
        &mut history,
        &[
            shape_op(
                "RECTANGLE",
                master,
                Some("Content"),
                [0.0, 0.0, 100.0, 24.0],
                Some("#222222"),
            ),
            EditOp::SetStroke {
                target: master,
                hex: Some("#000000".into()),
                weight: Some(4.0),
                align: Some("INSIDE".into()),
            },
            EditOp::SetAutoLayout {
                target: master,
                mode: "HORIZONTAL".into(),
                spacing: Some(0.0),
                counter_spacing: None,
                padding: Some([10.0; 4]),
                primary_sizing: None,
                counter_sizing: None,
                primary_align: None,
                counter_align: None,
                wrap: None,
            },
        ],
    );
    // Use bordersTakeSpace + stackWidth/stackHeight HUG (fields autolayout.rs reads).
    let mut al_extra = Txn::new("seed bordersTakeSpace and stackWidth/stackHeight");
    al_extra.modify(
        master,
        Obj::from([
            ("bordersTakeSpace", Val::Bool(true)),
            ("stackWidth", Val::Enum(intern("RESIZE_TO_FIT"))),
            ("stackHeight", Val::Enum(intern("RESIZE_TO_FIT"))),
        ]),
        Vec::new(),
    );
    doc.apply_txn(&al_extra).unwrap();
    // Solve master size via auto layout: 100 + 2*10 + 2*4 = 128, 24 + 2*10 + 2*4 = 52.
    figstudio_fig::edit::autolayout::apply_auto_layout_to_doc(&mut doc, Some(master)).unwrap();
    assert_eq!(node_size(&doc, master), (128.0, 52.0));
    run(
        &mut doc,
        &mut history,
        &[EditOp::CreateComponent { frame: master }],
    );

    // 1. Unresized instance keeps border-inclusive HUG dimensions on detach.
    let unresized = instantiate(&mut doc, &mut history, master, page, [200.0, 0.0]);
    let detached_unresized = detach(&mut doc, &mut history, unresized);
    assert_eq!(
        doc.node(detached_unresized)
            .unwrap()
            .data
            .flag("bordersTakeSpace"),
        Some(true),
        "detached frame lost bordersTakeSpace"
    );
    assert_eq!(
        node_size(&doc, detached_unresized),
        (128.0, 52.0),
        "detached unresized HUG frame lost border-inclusive dimensions"
    );

    // 2. Explicitly resized instance (both axes) keeps 240x100 on detach.
    let resized_both = instantiate(&mut doc, &mut history, master, page, [400.0, 0.0]);
    resize(&mut doc, &mut history, resized_both, 240.0, 100.0);
    let detached_resized = detach(&mut doc, &mut history, resized_both);
    assert_eq!(
        node_size(&doc, detached_resized),
        (240.0, 100.0),
        "detached resized instance snapped back to HUG"
    );

    // 3. Width-only resize fixes width while preserving vertical HUG.
    let resized_w = instantiate(&mut doc, &mut history, master, page, [700.0, 0.0]);
    resize(&mut doc, &mut history, resized_w, 240.0, 52.0);
    let detached_w = detach(&mut doc, &mut history, resized_w);
    assert_eq!(node_size(&doc, detached_w), (240.0, 52.0));
    let detached_kid = doc.children(detached_w)[0];
    resize(&mut doc, &mut history, detached_kid, 100.0, 40.0);
    // Width stays fixed at 240; height hugs 40 + 2*10 + 2*4 = 68.
    assert_eq!(
        node_size(&doc, detached_w),
        (240.0, 68.0),
        "width-resized detached frame should fix width and keep vertical HUG"
    );
}

#[test]
fn detaching_an_outer_instance_preserves_nested_auto_layout_instance_layout() {
    let (mut doc, mut history) = open();
    let page = doc.pages[0];

    // Inner Auto Layout HUG master with spacing and bordersTakeSpace.
    let inner_master = run(&mut doc, &mut history, &[frame(page, 60.0, 20.0)])[0];
    run(
        &mut doc,
        &mut history,
        &[
            frame(inner_master, 30.0, 20.0),
            frame(inner_master, 30.0, 20.0),
            EditOp::SetStroke {
                target: inner_master,
                hex: Some("#000000".into()),
                weight: Some(2.0),
                align: Some("INSIDE".into()),
            },
            auto_layout_op(inner_master, "HORIZONTAL", 12.0, 8.0, true),
        ],
    );
    apply_field(&mut doc, inner_master, "bordersTakeSpace", Val::Bool(true));
    figstudio_fig::edit::autolayout::apply_auto_layout_to_doc(&mut doc, Some(inner_master))
        .unwrap();
    // 30 + 12 + 30 + 2*8 + 2*2 = 92, 20 + 2*8 + 2*2 = 40.
    assert_eq!(node_size(&doc, inner_master), (92.0, 40.0));
    run(
        &mut doc,
        &mut history,
        &[EditOp::CreateComponent {
            frame: inner_master,
        }],
    );

    // Outer master contains one unresized and one resized instance of inner_master.
    let outer_master = run(&mut doc, &mut history, &[frame(page, 200.0, 150.0)])[0];
    let _nested_unresized = instantiate(
        &mut doc,
        &mut history,
        inner_master,
        outer_master,
        [0.0, 0.0],
    );
    let nested_resized = instantiate(
        &mut doc,
        &mut history,
        inner_master,
        outer_master,
        [0.0, 50.0],
    );
    run(
        &mut doc,
        &mut history,
        &[
            EditOp::Resize {
                target: nested_resized,
                width: 160.0,
                height: 60.0,
            },
            auto_layout_op(outer_master, "VERTICAL", 10.0, 10.0, true),
            EditOp::CreateComponent {
                frame: outer_master,
            },
        ],
    );

    let outer_inst = instantiate(&mut doc, &mut history, outer_master, page, [400.0, 0.0]);
    let detached_outer = detach(&mut doc, &mut history, outer_inst);
    let detached_kids = doc.children(detached_outer).to_vec();
    assert_eq!(detached_kids.len(), 2);

    let first_nested = doc.node(detached_kids[0]).unwrap();
    assert_eq!(first_nested.kind, "FRAME");
    assert_eq!(
        first_nested.data.text("stackMode"),
        Some("HORIZONTAL"),
        "nested detached frame lost its master's stackMode"
    );
    assert_eq!(
        first_nested.data.flag("bordersTakeSpace"),
        Some(true),
        "nested detached frame lost its master's bordersTakeSpace"
    );
    assert_eq!(node_size(&doc, detached_kids[0]), (92.0, 40.0));

    let second_nested = doc.node(detached_kids[1]).unwrap();
    assert_eq!(second_nested.kind, "FRAME");
    assert_eq!(
        second_nested.data.text("stackMode"),
        Some("HORIZONTAL"),
        "resized nested detached frame lost its master's stackMode"
    );
    assert_eq!(
        node_size(&doc, detached_kids[1]),
        (160.0, 60.0),
        "resized nested detached frame snapped back to HUG"
    );
}

#[test]
fn swapping_a_top_level_instance_updates_inherited_appearance_and_detaches_cleanly() {
    let (mut doc, mut history) = open();
    let page = doc.pages[0];

    let make_master = |doc: &mut Document,
                       history: &mut History,
                       parent: Guid,
                       name: &str,
                       x: f64,
                       hex: &str,
                       radius: f32|
     -> Guid {
        let f = run(
            doc,
            history,
            &[EditOp::CreateShape {
                id: None,
                kind: "FRAME".into(),
                parent,
                name: Some(name.into()),
                x,
                y: 0.0,
                width: 100.0,
                height: 40.0,
                corner_radius: radius,
                fill_hex: Some(hex.into()),
                count: None,
                star_inner_scale: None,
            }],
        )[0];
        run(doc, history, &[EditOp::CreateComponent { frame: f }]);
        f
    };

    let master_a = make_master(&mut doc, &mut history, page, "A", 0.0, "#00FF00", 0.0);
    let master_b = make_master(&mut doc, &mut history, page, "B", 0.0, "#0000FF", 16.0);
    let master_c = make_master(&mut doc, &mut history, page, "C", 0.0, "#FF0000", 0.0);

    // 1. Swap A -> B, verify B's appearance, detach a swapped instance, then chain B -> C.
    let inst = instantiate(&mut doc, &mut history, master_a, page, [200.0, 0.0]);
    swap_inst(&mut doc, &mut history, inst, master_b);
    let after_b = &doc.node(inst).unwrap().data;
    assert_eq!(
        solid_rgb(after_b),
        Some((0.0, 0.0, 1.0)),
        "swapped instance kept old master A's green fill instead of master B's blue"
    );
    assert_eq!(after_b.num("cornerRadius"), Some(16.0));

    let inst_detach = instantiate(&mut doc, &mut history, master_a, page, [350.0, 0.0]);
    swap_inst(&mut doc, &mut history, inst_detach, master_b);
    let detached = detach(&mut doc, &mut history, inst_detach);
    let detached_data = &doc.node(detached).unwrap().data;
    assert_eq!(
        solid_rgb(detached_data),
        Some((0.0, 0.0, 1.0)),
        "detached swapped instance kept master A's green fill"
    );
    assert_eq!(detached_data.num("cornerRadius"), Some(16.0));

    swap_inst(&mut doc, &mut history, inst, master_c);
    let after_c = &doc.node(inst).unwrap().data;
    assert_eq!(
        solid_rgb(after_c),
        Some((1.0, 0.0, 0.0)),
        "chained swap B -> C did not take master C's red fill"
    );
    assert_eq!(
        after_c.num("cornerRadius").unwrap_or(0.0),
        0.0,
        "chained swap B -> C kept master B's corner radius"
    );

    // 2. Explicit user fill override survives a swap while un-overridden radius updates.
    let inst_override = instantiate(&mut doc, &mut history, master_a, page, [500.0, 0.0]);
    run(
        &mut doc,
        &mut history,
        &[
            EditOp::SetSolidFill {
                target: inst_override,
                hex: Some("#FFFF00".into()),
            },
            EditOp::SwapInstance {
                instance: inst_override,
                symbol: master_b,
            },
        ],
    );
    let after_override_swap = &doc.node(inst_override).unwrap().data;
    assert_eq!(
        solid_rgb(after_override_swap),
        Some((1.0, 1.0, 0.0)),
        "swap clobbered explicit fill override"
    );
    assert_eq!(
        after_override_swap.num("cornerRadius"),
        Some(16.0),
        "swap failed to update non-overridden cornerRadius"
    );

    // 3. ResetInstanceOverride(None, None) after swap reverts inherited look back to master A.
    run(
        &mut doc,
        &mut history,
        &[EditOp::ResetInstanceOverride {
            instance: inst,
            override_path: None,
            field: None,
        }],
    );
    let after_reset = &doc.node(inst).unwrap().data;
    assert_eq!(
        solid_rgb(after_reset),
        Some((0.0, 1.0, 0.0)),
        "ResetInstanceOverride(None, None) did not restore original master A's green fill"
    );

    // 4. SwitchVariant also updates inherited appearance from the old variant to the new variant.
    let group = run(&mut doc, &mut history, &[frame(page, 250.0, 60.0)])[0];
    apply_field(&mut doc, group, "isStateGroup", Val::Bool(true));
    let var_default = make_master(
        &mut doc,
        &mut history,
        group,
        "State=Default",
        0.0,
        "#00FF00",
        0.0,
    );
    let _var_hover = make_master(
        &mut doc,
        &mut history,
        group,
        "State=Hover",
        120.0,
        "#0000FF",
        14.0,
    );
    let var_inst = instantiate(&mut doc, &mut history, var_default, page, [650.0, 0.0]);
    run(
        &mut doc,
        &mut history,
        &[EditOp::SwitchVariant {
            instance: var_inst,
            variants: vec![("State".into(), "Hover".into())],
        }],
    );
    let after_var = &doc.node(var_inst).unwrap().data;
    assert_eq!(
        solid_rgb(after_var),
        Some((0.0, 0.0, 1.0)),
        "SwitchVariant kept old variant's green fill"
    );
    assert_eq!(after_var.num("cornerRadius"), Some(14.0));
}
