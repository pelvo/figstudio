//! Integration tests for clipboard master reuse identity, parent-scoped subtree matching,
//! conservative handling of ambiguous siblings and override keys, domain-separated node-reference
//! vs override-path remapping, and nested swap override path matching.

mod common;

use common::{
    SynthDoc, apply_field, create_named_shape, create_shape, guid_path, instantiate, open_doc,
    override_entry, override_paths, paste_kiwi, prop_assign_override, resolved_text_at,
    resolved_texts, run_ops as run, set_chars, shape_op, swap_override, swap_prop_assignment,
    swap_prop_def, swap_prop_ref, symbol_of, text_op, text_override,
};
use figstudio_fig::clipboard::{encode_clipboard_html, encode_subset_kiwi};
use figstudio_fig::edit::{EditOp, History, Txn, execute_paste_html};
use figstudio_fig::resolve::resolve_instance;
use figstudio_fig::{Document, Guid, Obj, Val, intern};

fn shape(kind: &str, parent: Guid, name: &str, x: f64, y: f64, w: f64, h: f64) -> EditOp {
    shape_op(kind, parent, Some(name), [x, y, w, h], None)
}

fn swap_child_order(doc: &mut Document, parent: Guid, a: Guid, b: Guid) {
    let pa = doc.node(a).unwrap().position.clone();
    let pb = doc.node(b).unwrap().position.clone();
    let pindex = |pos: String| {
        Val::Obj(Obj::from([
            ("guid", parent.to_val()),
            ("position", Val::Str(pos)),
        ]))
    };
    let mut swap = Txn::new("swap sibling order");
    swap.set_field(a, "parentIndex", pindex(pb));
    swap.set_field(b, "parentIndex", pindex(pa));
    doc.apply_txn(&swap).unwrap();
}

fn shift_guids(doc: &mut Document, history: &mut History, page: Guid) {
    let ops: Vec<EditOp> = (0..6)
        .map(|i| {
            shape(
                "RECTANGLE",
                page,
                "Shift",
                f64::from(i) * 10.0,
                0.0,
                8.0,
                8.0,
            )
        })
        .collect();
    run(doc, history, &ops);
}

/// Keyed component with two unkeyed text layers ("One" above "Two") and an instance overriding
/// "Two" -> "Override". Returns the clipboard HTML for the instance.
fn keyed_master_html() -> String {
    let (mut src, page, mut history) = open_doc("structure.fig");
    let master = create_shape(
        &mut src,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 120.0, 80.0],
    );
    run(&mut src, &mut history, &[text_op(master, 4.0, 4.0, "One")]);
    let two = run(&mut src, &mut history, &[text_op(master, 4.0, 40.0, "Two")])[0];
    run(
        &mut src,
        &mut history,
        &[EditOp::CreateComponent { frame: master }],
    );
    apply_field(
        &mut src,
        master,
        "key",
        Val::Str("components-test-key".into()),
    );
    let instance = instantiate(&mut src, &mut history, master, page, [300.0, 0.0]);
    let path = [src.node(two).unwrap().override_key()];
    set_chars(&mut src, &mut history, instance, &path, "Override");
    encode_clipboard_html(&src, &[instance], 1, None, None).unwrap()
}

/// The name of the layer reached by an instance's first override entry, asserting it lives under
/// that instance's master.
fn override_target_name(doc: &Document, instance: Guid) -> Option<String> {
    let guid = override_paths(doc, instance, &["symbolData", "symbolOverrides"])
        .first()?
        .first()
        .copied()?;
    let node = doc.node(guid)?;
    assert_eq!(
        node.parent,
        Some(symbol_of(doc, instance)),
        "the override reaches a layer outside the instance's master"
    );
    Some(node.name.clone())
}

fn dst_after_first_paste(html: &str) -> (Document, History, Guid, Guid) {
    let (mut dst, page, mut history) = open_doc("corners.fig");
    let (first, _) = execute_paste_html(&mut dst, &mut history, html, page, (0.0, 0.0)).unwrap();
    (dst, history, page, first[0])
}

fn resolved_slot_texts(doc: &Document, instance: Guid) -> Vec<(String, String)> {
    let walk = resolve_instance(doc, instance).unwrap();
    assert_eq!(
        walk.skipped_instances, 0,
        "instance {instance} must resolve without skipped nested instances"
    );
    let mut out = Vec::new();
    let mut cur_slot = String::new();
    for r in &walk.nodes {
        if r.data.text("type") == Some("INSTANCE") {
            cur_slot = r.data.text("name").unwrap_or("").to_string();
        } else if r.data.text("type") == Some("TEXT")
            && let Some(chars) = r
                .data
                .path(&["textData", "characters"])
                .and_then(Val::as_str)
        {
            out.push((cur_slot.clone(), chars.to_string()));
        }
    }
    out
}

fn prop_swap_ov(path: &[Guid], def_id: Guid, target: Guid) -> Val {
    prop_assign_override(path, vec![swap_prop_assignment(def_id, target)])
}

// ---- Same-document duplicate & paste identity across Kiwi serialization -----------------

#[test]
fn duplicate_node_reuses_keyed_master_with_rotated_fractional_and_reordered_fields() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let master = create_named_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("Card"),
        [0.0, 0.0, 160.0, 90.0],
    );
    let rotated = create_named_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        master,
        Some("Diamond"),
        [20.0, 20.0, 40.0, 40.0],
    );
    let label = run(
        &mut doc,
        &mut history,
        &[text_op(master, 4.0, 60.0, "Title")],
    )[0];

    // Rotate 45 degrees (f64 cos/sin in memory vs f32 after Kiwi round-trip) and set a
    // non-dyadic fractional size with reversed Obj field insertion order.
    run(
        &mut doc,
        &mut history,
        &[
            EditOp::Rotate {
                pivot: Default::default(),
                target: rotated,
                degrees: 45.0,
            },
            EditOp::CreateComponent { frame: master },
        ],
    );
    let mut setup = Txn::new("key and fractional size");
    setup.set_field(master, "key", Val::Str("rotated-dup-key".into()));
    setup.set_field(
        label,
        "size",
        Val::Obj(Obj::from([
            ("y", Val::Float(50.0 / 7.0)),
            ("x", Val::Float(100.0 / 3.0)),
        ])),
    );
    doc.apply_txn(&setup).unwrap();

    let inst = instantiate(&mut doc, &mut history, master, page, [200.0, 0.0]);
    let label_key = doc.node(label).unwrap().override_key();
    set_chars(&mut doc, &mut history, inst, &[label_key], "Custom");

    let dup = run(
        &mut doc,
        &mut history,
        &[EditOp::DuplicateNode {
            target: inst,
            dx: 20.0,
            dy: 0.0,
        }],
    )[0];
    assert_eq!(
        symbol_of(&doc, dup),
        master,
        "DuplicateNode imported a second master instead of reusing its own"
    );

    // Same-document clipboard HTML copy + paste must also reuse the master.
    let html = encode_clipboard_html(&doc, &[inst], 1, None, None).unwrap();
    let (pasted, _) = execute_paste_html(&mut doc, &mut history, &html, page, (40.0, 0.0)).unwrap();
    assert_eq!(
        symbol_of(&doc, pasted[0]),
        master,
        "same-document paste imported a second master instead of reusing its own"
    );

    let keyed_count = doc
        .nodes
        .iter()
        .filter(|n| n.kind == "SYMBOL" && n.data.text("key") == Some("rotated-dup-key"))
        .count();
    assert_eq!(keyed_count, 1, "expected a single shared master SYMBOL");

    for copy_id in [dup, pasted[0]] {
        assert_eq!(
            resolved_text_at(&doc, &[copy_id, label_key]).as_deref(),
            Some("Custom")
        );
    }
}

#[test]
fn same_doc_paste_and_duplicate_prefer_own_master_among_compatible_keyed_masters() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let m1 = create_named_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("Card"),
        [0.0, 0.0, 120.0, 60.0],
    );
    run(&mut doc, &mut history, &[text_op(m1, 4.0, 4.0, "Label")]);
    let m2 = create_named_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("Card"),
        [0.0, 80.0, 120.0, 60.0],
    );
    run(&mut doc, &mut history, &[text_op(m2, 4.0, 4.0, "Label")]);
    run(
        &mut doc,
        &mut history,
        &[
            EditOp::CreateComponent { frame: m1 },
            EditOp::CreateComponent { frame: m2 },
        ],
    );
    let mut keys = Txn::new("shared key");
    keys.set_field(m1, "key", Val::Str("shared-compat-key".into()));
    keys.set_field(m2, "key", Val::Str("shared-compat-key".into()));
    doc.apply_txn(&keys).unwrap();

    let inst2 = instantiate(&mut doc, &mut history, m2, page, [200.0, 0.0]);
    let dup2 = run(
        &mut doc,
        &mut history,
        &[EditOp::DuplicateNode {
            target: inst2,
            dx: 20.0,
            dy: 0.0,
        }],
    )[0];
    assert_eq!(
        symbol_of(&doc, dup2),
        m2,
        "duplicating an instance of the second compatible master jumped to the first master"
    );

    // Same-document clipboard paste must also prefer `inst2`'s own master `m2` over the earlier
    // compatible same-key master `m1`.
    let html = encode_clipboard_html(&doc, &[inst2], 1, None, None).unwrap();
    let (pasted, _) = execute_paste_html(&mut doc, &mut history, &html, page, (40.0, 0.0)).unwrap();
    assert_eq!(
        symbol_of(&doc, pasted[0]),
        m2,
        "same-document paste of an instance of the second compatible master jumped to the first master"
    );
}

// ---- Ambiguous siblings, reordered layers, and explicit overrideKey guards --------------

#[test]
fn ambiguous_unkeyed_siblings_refuse_reuse_after_reorder_or_position_swap() {
    for distinct_positions in [false, true] {
        let (mut src, src_page, mut src_h) = open_doc("structure.fig");
        let (y2, first_chars, second_chars, override_chars, master_key) = if distinct_positions {
            (
                40.0,
                "Top",
                "Bottom",
                "OverriddenTop",
                "swapped-float-siblings-key",
            )
        } else {
            (4.0, "Alpha", "Beta", "Overridden", "ambiguous-siblings-key")
        };

        let master = create_named_shape(
            &mut src,
            &mut src_h,
            "FRAME",
            src_page,
            Some("List"),
            [0.0, 0.0, 120.0, 80.0],
        );
        let first = run(
            &mut src,
            &mut src_h,
            &[text_op(master, 4.0, 4.0, first_chars)],
        )[0];
        let second = run(
            &mut src,
            &mut src_h,
            &[text_op(master, 4.0, y2, second_chars)],
        )[0];
        run(
            &mut src,
            &mut src_h,
            &[
                EditOp::Rename {
                    target: first,
                    name: "Item".into(),
                },
                EditOp::Rename {
                    target: second,
                    name: "Item".into(),
                },
                EditOp::Resize {
                    target: first,
                    width: 40.0,
                    height: 20.0,
                },
                EditOp::Resize {
                    target: second,
                    width: 40.0,
                    height: 20.0,
                },
                EditOp::CreateComponent { frame: master },
            ],
        );
        apply_field(&mut src, master, "key", Val::Str(master_key.into()));

        let inst = instantiate(&mut src, &mut src_h, master, src_page, [200.0, 0.0]);
        set_chars(&mut src, &mut src_h, inst, &[first], override_chars);
        let html = encode_clipboard_html(&src, &[inst], 1, None, None).unwrap();

        let (mut dst, dst_page, mut dst_h) = open_doc("corners.fig");
        shift_guids(&mut dst, &mut dst_h, dst_page);

        let (p1, _) =
            execute_paste_html(&mut dst, &mut dst_h, &html, dst_page, (0.0, 0.0)).unwrap();
        let dst_master = symbol_of(&dst, p1[0]);
        let kids = dst.children(dst_master).to_vec();
        assert_eq!(kids.len(), 2);

        if distinct_positions {
            run(
                &mut dst,
                &mut dst_h,
                &[
                    EditOp::Move {
                        target: kids[0],
                        x: 4.0,
                        y: 40.0,
                        relative: false,
                    },
                    EditOp::Move {
                        target: kids[1],
                        x: 4.0,
                        y: 4.0,
                        relative: false,
                    },
                ],
            );
        } else {
            swap_child_order(&mut dst, dst_master, kids[0], kids[1]);
        }

        let (p2, _) =
            execute_paste_html(&mut dst, &mut dst_h, &html, dst_page, (150.0, 0.0)).unwrap();
        let mut texts = resolved_texts(&dst, p2[0]);
        texts.sort();
        assert_eq!(
            texts,
            vec![second_chars.to_string(), override_chars.to_string()],
            "distinct_positions={distinct_positions}: override misrouted onto sibling"
        );
        assert_ne!(
            symbol_of(&dst, p2[0]),
            dst_master,
            "distinct_positions={distinct_positions}: ambiguous unkeyed siblings must not be paired by guessing"
        );
    }
}

#[test]
fn a_reused_master_with_reordered_same_kind_layers_keeps_overrides_on_their_layer() {
    let html = keyed_master_html();
    let (mut dst, mut history, page, first) = dst_after_first_paste(&html);
    assert_eq!(override_target_name(&dst, first).as_deref(), Some("Two"));

    // Swap the z-order of the pasted master's two flat unkeyed text layers.
    let master = symbol_of(&dst, first);
    let kids = dst.children(master).to_vec();
    assert_eq!(kids.len(), 2);
    swap_child_order(&mut dst, master, kids[0], kids[1]);
    assert_ne!(dst.children(master).to_vec(), kids);

    let (second, _) = execute_paste_html(&mut dst, &mut history, &html, page, (0.0, 0.0)).unwrap();
    assert_eq!(symbol_of(&dst, second[0]), master, "the master is reused");
    assert_eq!(
        override_target_name(&dst, second[0]).as_deref(),
        Some("Two"),
        "the override moved to another layer"
    );
}

#[test]
fn pasting_with_multiple_incompatible_masters_sharing_a_key_reuses_each_matching_master() {
    let html = keyed_master_html();
    let (mut dst, mut history, page, first) = dst_after_first_paste(&html);

    // Edit the first imported master so it becomes incompatible with the clipboard payload.
    let edited_master = symbol_of(&dst, first);
    let one = dst
        .children(edited_master)
        .iter()
        .copied()
        .find(|&g| dst.node(g).unwrap().name == "One")
        .unwrap();
    let mut del = Txn::new("delete layer");
    del.delete_node(one);
    dst.apply_txn(&del).unwrap();

    // Pasting the 2-layer payload imports a second master with the same key and valid overrides.
    let (second, _) = execute_paste_html(&mut dst, &mut history, &html, page, (0.0, 0.0)).unwrap();
    let reimported_master = symbol_of(&dst, second[0]);
    assert_ne!(
        reimported_master, edited_master,
        "an incompatible master was reused"
    );
    assert_eq!(dst.children(reimported_master).len(), 2);
    assert_eq!(
        override_target_name(&dst, second[0]).as_deref(),
        Some("Two"),
        "the override does not reach a layer of the reimported master"
    );
    assert_eq!(
        symbol_of(&dst, first),
        edited_master,
        "first instance aliased"
    );

    // Duplicating `first` must reuse `edited_master` (earlier in `dst.nodes`), not import a 3rd.
    let dup_first = run(
        &mut dst,
        &mut history,
        &[EditOp::DuplicateNode {
            target: first,
            dx: 20.0,
            dy: 0.0,
        }],
    )[0];
    assert_eq!(
        symbol_of(&dst, dup_first),
        edited_master,
        "duplicating the first instance imported a redundant master instead of reusing its own"
    );

    // Pasting the 2-layer payload again must reuse `reimported_master`.
    let (third, _) = execute_paste_html(&mut dst, &mut history, &html, page, (0.0, 0.0)).unwrap();
    assert_eq!(symbol_of(&dst, third[0]), reimported_master);

    let keyed_symbols = dst
        .nodes
        .iter()
        .filter(|n| n.kind == "SYMBOL" && n.data.text("key") == Some("components-test-key"))
        .count();
    assert_eq!(keyed_symbols, 2);
}

#[test]
fn a_master_with_ambiguous_duplicate_override_keys_is_not_reused_by_guessing() {
    let (mut src, page, mut history) = open_doc("structure.fig");
    let master = create_shape(
        &mut src,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 120.0, 80.0],
    );
    let first_label = run(&mut src, &mut history, &[text_op(master, 4.0, 4.0, "Item")])[0];
    let second_label = run(&mut src, &mut history, &[text_op(master, 4.0, 4.0, "Item")])[0];
    run(
        &mut src,
        &mut history,
        &[EditOp::CreateComponent { frame: master }],
    );
    let dup_key = Guid(9, 1);
    let mut setup = Txn::new("key and duplicate overrideKey");
    setup.set_field(master, "key", Val::Str("dup-override-key-test".into()));
    setup.set_field(first_label, "overrideKey", dup_key.to_val());
    setup.set_field(second_label, "overrideKey", dup_key.to_val());
    src.apply_txn(&setup).unwrap();

    let instance = instantiate(&mut src, &mut history, master, page, [300.0, 0.0]);
    set_chars(&mut src, &mut history, instance, &[first_label], "Updated");
    let html = encode_clipboard_html(&src, &[instance], 1, None, None).unwrap();

    let (mut dst, mut dst_history, dst_page, first_pasted) = dst_after_first_paste(&html);
    let first_master = symbol_of(&dst, first_pasted);
    let first_target = override_paths(&dst, first_pasted, &["symbolData", "symbolOverrides"])[0][0];
    assert_eq!(first_target, dst.children(first_master)[0]);

    let (second_pasted, _) =
        execute_paste_html(&mut dst, &mut dst_history, &html, dst_page, (0.0, 0.0)).unwrap();
    let second_master = symbol_of(&dst, second_pasted[0]);
    let second_target =
        override_paths(&dst, second_pasted[0], &["symbolData", "symbolOverrides"])[0][0];
    assert_ne!(
        second_master, first_master,
        "ambiguous duplicate overrideKey reused the master"
    );
    assert_eq!(
        second_target,
        dst.children(second_master)[0],
        "override swapped onto the second sibling"
    );
}

#[test]
fn a_master_whose_layer_override_key_changed_is_not_reused_by_signature() {
    let (mut src, page, mut history) = open_doc("structure.fig");
    let master = create_shape(
        &mut src,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 120.0, 40.0],
    );
    let label = run(
        &mut src,
        &mut history,
        &[text_op(master, 4.0, 4.0, "Label")],
    )[0];
    run(
        &mut src,
        &mut history,
        &[EditOp::CreateComponent { frame: master }],
    );
    let orig_key = Guid(9, 42);
    let mut setup = Txn::new("key and overrideKey");
    setup.set_field(master, "key", Val::Str("changed-override-key-test".into()));
    setup.set_field(label, "overrideKey", orig_key.to_val());
    src.apply_txn(&setup).unwrap();

    let instance = instantiate(&mut src, &mut history, master, page, [300.0, 0.0]);
    set_chars(&mut src, &mut history, instance, &[orig_key], "Override");
    let html = encode_clipboard_html(&src, &[instance], 1, None, None).unwrap();

    let (mut dst, mut dst_history, dst_page, first_pasted) = dst_after_first_paste(&html);
    let first_master = symbol_of(&dst, first_pasted);
    let dst_label = dst.children(first_master)[0];

    // Change only the target layer's explicit overrideKey (same kind, name, transform, size).
    apply_field(&mut dst, dst_label, "overrideKey", Guid(9, 99).to_val());

    let (second_pasted, _) =
        execute_paste_html(&mut dst, &mut dst_history, &html, dst_page, (0.0, 0.0)).unwrap();
    let second_master = symbol_of(&dst, second_pasted[0]);
    assert_ne!(
        second_master, first_master,
        "master with mismatched overrideKey was reused via signature fallback"
    );
    assert_eq!(
        resolved_text_at(&dst, &[second_pasted[0], orig_key]).as_deref(),
        Some("Override")
    );
}

// ---- Parent-scoped subtree matching & STATE_GROUP variant scoping -----------------------

#[test]
fn reordered_sibling_containers_reuse_master_and_match_children_within_parents() {
    let (mut src, src_page, mut src_h) = open_doc("structure.fig");
    let master = create_named_shape(
        &mut src,
        &mut src_h,
        "FRAME",
        src_page,
        Some("Table"),
        [0.0, 0.0, 160.0, 100.0],
    );
    let row1 = create_named_shape(
        &mut src,
        &mut src_h,
        "FRAME",
        master,
        Some("Row 1"),
        [0.0, 0.0, 160.0, 40.0],
    );
    let row2 = create_named_shape(
        &mut src,
        &mut src_h,
        "FRAME",
        master,
        Some("Row 2"),
        [0.0, 50.0, 160.0, 40.0],
    );
    let r1_label = run(&mut src, &mut src_h, &[text_op(row1, 4.0, 4.0, "Row1Base")])[0];
    let r2_label = run(&mut src, &mut src_h, &[text_op(row2, 4.0, 4.0, "Row2Base")])[0];
    run(
        &mut src,
        &mut src_h,
        &[
            EditOp::Rename {
                target: r1_label,
                name: "Label".into(),
            },
            EditOp::Rename {
                target: r2_label,
                name: "Label".into(),
            },
            EditOp::Resize {
                target: r1_label,
                width: 40.0,
                height: 16.0,
            },
            EditOp::Resize {
                target: r2_label,
                width: 40.0,
                height: 16.0,
            },
            EditOp::CreateComponent { frame: master },
        ],
    );
    apply_field(
        &mut src,
        master,
        "key",
        Val::Str("reordered-rows-key".into()),
    );

    let inst = instantiate(&mut src, &mut src_h, master, src_page, [200.0, 0.0]);
    set_chars(&mut src, &mut src_h, inst, &[r1_label], "UpdatedRow1");
    let html = encode_clipboard_html(&src, &[inst], 1, None, None).unwrap();

    let (mut dst, dst_page, mut dst_h) = open_doc("corners.fig");
    shift_guids(&mut dst, &mut dst_h, dst_page);

    let (p1, _) = execute_paste_html(&mut dst, &mut dst_h, &html, dst_page, (0.0, 0.0)).unwrap();
    let dst_master = symbol_of(&dst, p1[0]);
    let rows = dst.children(dst_master).to_vec();
    assert_eq!(rows.len(), 2);

    swap_child_order(&mut dst, dst_master, rows[0], rows[1]);

    let (p2, _) = execute_paste_html(&mut dst, &mut dst_h, &html, dst_page, (200.0, 0.0)).unwrap();
    assert_eq!(
        symbol_of(&dst, p2[0]),
        dst_master,
        "reordered sibling containers with identical child signatures failed to reuse master"
    );

    let find_row = |name: &str| {
        dst.children(dst_master)
            .iter()
            .copied()
            .find(|&id| dst.node(id).unwrap().name == name)
            .unwrap()
    };
    let dst_r1_label = dst.children(find_row("Row 1"))[0];
    let dst_r2_label = dst.children(find_row("Row 2"))[0];

    assert_eq!(
        resolved_text_at(&dst, &[p2[0], dst_r1_label]).as_deref(),
        Some("UpdatedRow1"),
        "Row 1/Label lost its override"
    );
    assert_eq!(
        resolved_text_at(&dst, &[p2[0], dst_r2_label]).as_deref(),
        Some("Row2Base"),
        "Row 2/Label received Row 1's override"
    );
}

#[test]
fn reordered_state_group_variants_reuse_component_set_even_with_shared_variant_override_keys() {
    let (sg_id, v_default, v_hover, inst_id) = (Guid(1, 1), Guid(1, 2), Guid(1, 3), Guid(1, 6));
    let shared_label_key = Guid(9, 10);

    let mut s = SynthDoc::new("structure.fig");
    let page = s.page();
    s.node(
        sg_id,
        "FRAME",
        "Button",
        page,
        &[
            ("isStateGroup", Val::Bool(true)),
            ("key", Val::Str("sg-variants-key".into())),
        ],
    )
    .node(v_default, "SYMBOL", "State=Default", sg_id, &[])
    .node(v_hover, "SYMBOL", "State=Hover", sg_id, &[])
    .text(
        Guid(1, 4),
        v_default,
        "Label",
        "Default",
        &[("overrideKey", shared_label_key.to_val())],
    )
    .text(
        Guid(1, 5),
        v_hover,
        "Label",
        "Hover",
        &[("overrideKey", shared_label_key.to_val())],
    )
    .instance_overrides(
        inst_id,
        page,
        "Use",
        v_default,
        vec![text_override(&[shared_label_key], "Pressed")],
        &[],
    );

    let html = encode_clipboard_html(&s.build(), &[inst_id], 1, None, None).unwrap();

    let (mut dst, dst_page, mut dst_h) = open_doc("corners.fig");
    shift_guids(&mut dst, &mut dst_h, dst_page);

    let (p1, _) = execute_paste_html(&mut dst, &mut dst_h, &html, dst_page, (0.0, 0.0)).unwrap();
    let dst_v_default = symbol_of(&dst, p1[0]);
    let dst_sg = dst.node(dst_v_default).unwrap().parent.unwrap();
    let variants = dst.children(dst_sg).to_vec();
    assert_eq!(variants.len(), 2);

    swap_child_order(&mut dst, dst_sg, variants[0], variants[1]);

    let (p2, _) = execute_paste_html(&mut dst, &mut dst_h, &html, dst_page, (150.0, 0.0)).unwrap();
    assert_eq!(
        symbol_of(&dst, p2[0]),
        dst_v_default,
        "reordered STATE_GROUP variants sharing a per-variant overrideKey failed to reuse"
    );
    assert_eq!(
        resolved_text_at(&dst, &[p2[0], shared_label_key]).as_deref(),
        Some("Pressed")
    );
}

// ---- Node-reference vs override-path domain separation ----------------------------------

#[test]
fn self_keyed_override_key_preserved_on_reused_master_while_node_references_remap() {
    let (src_master, src_label, src_inner_inst) = (Guid(1, 1), Guid(1, 10), Guid(1, 11));
    let (src_icon_a, src_icon_b, src_icon_b_leaf) = (Guid(1, 20), Guid(1, 21), Guid(1, 22));
    let (src_style, src_inst) = (Guid(1, 30), Guid(1, 40));

    let derived = Val::Arr(vec![override_entry(
        &[src_label],
        &[(
            "size",
            Val::Obj(Obj::from([
                ("x", Val::Float(88.0)),
                ("y", Val::Float(20.0)),
            ])),
        )],
    )]);

    let mut s = SynthDoc::new("structure.fig");
    let page = s.page();
    s.node(
        src_style,
        "RECTANGLE",
        "Accent",
        page,
        &[
            ("styleType", Val::Enum(intern("FILL"))),
            ("key", Val::Str("domain-style-key".into())),
        ],
    )
    .symbol(src_icon_a, "IconA", Some("domain-icon-a"), &[])
    .symbol(src_icon_b, "IconB", Some("domain-icon-b"), &[])
    .text(
        src_icon_b_leaf,
        src_icon_b,
        "Glyph",
        "B",
        &[("overrideKey", src_icon_b_leaf.to_val())],
    )
    .symbol(src_master, "Card", Some("domain-card-key"), &[])
    .text(
        src_label,
        src_master,
        "Label",
        "Base",
        &[("overrideKey", src_label.to_val())],
    )
    .instance(
        src_inner_inst,
        src_master,
        "IconSlot",
        src_icon_a,
        &[("overrideKey", src_inner_inst.to_val())],
    )
    .instance_overrides(
        src_inst,
        page,
        "CardUse",
        src_master,
        vec![
            override_entry(
                &[src_label],
                &[
                    (
                        "textData",
                        Val::Obj(Obj::from([(
                            "characters",
                            Val::Str("OverriddenLabel".into()),
                        )])),
                    ),
                    (
                        "styleIdForFill",
                        Val::Obj(Obj::from([("guid", src_style.to_val())])),
                    ),
                    ("inheritFillStyleID", src_style.to_val()),
                ],
            ),
            swap_override(&[src_inner_inst], src_icon_b),
            text_override(&[src_inner_inst, src_icon_b_leaf], "NestedLeafOverride"),
        ],
        &[
            ("derivedSymbolData", derived),
            (
                "connectorStart",
                Val::Obj(Obj::from([("endpointNodeID", src_label.to_val())])),
            ),
        ],
    );
    let kiwi = encode_subset_kiwi(&s.build(), &[src_inst], 1, "domain-test").unwrap();

    // Destination has existing masters with distinct node IDs (5:*) keeping overrideKeys 1:10/1:11/1:22.
    let (dst_master, dst_label, dst_inner_inst) = (Guid(5, 1), Guid(5, 20), Guid(5, 21));
    let (dst_icon_a, dst_icon_b, dst_icon_b_leaf) = (Guid(5, 30), Guid(5, 31), Guid(5, 32));
    let dst_style = Guid(5, 40);

    let mut d = SynthDoc::new("structure.fig");
    d.node(
        dst_style,
        "RECTANGLE",
        "Accent",
        page,
        &[
            ("styleType", Val::Enum(intern("FILL"))),
            ("key", Val::Str("domain-style-key".into())),
        ],
    )
    .symbol(dst_icon_a, "IconA", Some("domain-icon-a"), &[])
    .symbol(dst_icon_b, "IconB", Some("domain-icon-b"), &[])
    .text(
        dst_icon_b_leaf,
        dst_icon_b,
        "Glyph",
        "B",
        &[("overrideKey", src_icon_b_leaf.to_val())],
    )
    .symbol(dst_master, "Card", Some("domain-card-key"), &[])
    .text(
        dst_label,
        dst_master,
        "Label",
        "Base",
        &[("overrideKey", src_label.to_val())],
    )
    .instance(
        dst_inner_inst,
        dst_master,
        "IconSlot",
        dst_icon_a,
        &[("overrideKey", src_inner_inst.to_val())],
    );
    let mut dst = d.build();

    let pasted_inst = paste_kiwi(&mut dst, &kiwi, page)[0];

    // Node-reference domain: symbolID remapped to dst_master (5:1) and arbitrary GUID ref
    // `connectorStart.endpointNodeID` for 1:10 remapped to dst_label (5:20).
    assert_eq!(symbol_of(&dst, pasted_inst), dst_master);
    assert_eq!(
        dst.node(pasted_inst)
            .unwrap()
            .data
            .path(&["connectorStart", "endpointNodeID"])
            .and_then(Val::as_guid),
        Some(dst_label),
        "arbitrary node GUID reference to 1:10 should still remap to dst_label (5:20)"
    );

    // Override-path domain: guidPath.guids stayed [1:10], [1:11], and [1:11, 1:22], NOT 5:*.
    assert_eq!(
        override_paths(&dst, pasted_inst, &["symbolData", "symbolOverrides"]),
        vec![
            vec![src_label],
            vec![src_inner_inst],
            vec![src_inner_inst, src_icon_b_leaf],
        ],
        "symbolOverrides guidPath was rewritten with destination node IDs instead of overrideKeys"
    );
    assert_eq!(
        override_paths(&dst, pasted_inst, &["derivedSymbolData"]),
        vec![vec![src_label]],
        "derivedSymbolData guidPath was rewritten with destination node ID instead of overrideKey"
    );

    // Node references inside the SAME override entries still remapped to dst node IDs.
    let overrides = dst
        .node(pasted_inst)
        .unwrap()
        .data
        .path(&["symbolData", "symbolOverrides"])
        .unwrap()
        .items();
    assert_eq!(
        overrides[0]
            .path(&["styleIdForFill", "guid"])
            .and_then(Val::as_guid),
        Some(dst_style),
        "styleIdForFill node reference inside override entry was not remapped"
    );
    assert_eq!(
        overrides[0]
            .get("inheritFillStyleID")
            .and_then(Val::as_guid),
        Some(dst_style),
        "inheritFillStyleID node reference inside override entry was not remapped"
    );
    assert_eq!(
        overrides[1]
            .get("overriddenSymbolID")
            .and_then(Val::as_guid),
        Some(dst_icon_b),
        "overriddenSymbolID node reference inside override entry was not remapped"
    );

    let walk = resolve_instance(&dst, pasted_inst).unwrap();
    let chars_for = |node_id: Guid| {
        walk.nodes
            .iter()
            .find(|r| r.node == node_id)
            .and_then(|r| r.data.path(&["textData", "characters"]))
            .and_then(Val::as_str)
    };
    assert_eq!(chars_for(dst_label), Some("OverriddenLabel"));
    assert_eq!(chars_for(dst_icon_b_leaf), Some("NestedLeafOverride"));
}

#[test]
fn reused_master_remaps_source_node_id_override_path_to_destination_override_key() {
    let (src_master, src_label, explicit_key, src_inst) =
        (Guid(1, 1), Guid(1, 10), Guid(9, 42), Guid(1, 20));
    let mut s = SynthDoc::new("structure.fig");
    let page = s.page();
    s.symbol(src_master, "Master", Some("explicit-id-target-key"), &[])
        .text(
            src_label,
            src_master,
            "Label",
            "Base",
            &[("overrideKey", explicit_key.to_val())],
        )
        .instance_overrides(
            src_inst,
            page,
            "Use",
            src_master,
            vec![text_override(&[src_label], "BySrcId")],
            &[],
        );
    let kiwi = encode_subset_kiwi(&s.build(), &[src_inst], 1, "id-target").unwrap();

    let (dst_master, dst_label) = (Guid(5, 1), Guid(5, 20));
    let mut d = SynthDoc::new("structure.fig");
    d.symbol(dst_master, "Master", Some("explicit-id-target-key"), &[])
        .text(
            dst_label,
            dst_master,
            "Label",
            "Base",
            &[("overrideKey", explicit_key.to_val())],
        );
    let mut dst = d.build();

    let pasted_inst = paste_kiwi(&mut dst, &kiwi, page)[0];
    assert_eq!(symbol_of(&dst, pasted_inst), dst_master);
    assert_eq!(
        override_paths(&dst, pasted_inst, &["symbolData", "symbolOverrides"]),
        vec![vec![explicit_key]],
        "guidPath should remap to destination override_key(), not destination node id"
    );
    assert_eq!(resolved_texts(&dst, pasted_inst), vec!["BySrcId"]);
}

#[test]
fn fresh_paste_of_self_keyed_master_preserves_override_key_for_subsequent_reuse_after_rename() {
    let (src_master, src_label, src_inst) = (Guid(1, 1), Guid(1, 10), Guid(1, 20));
    let mut s = SynthDoc::new("structure.fig");
    let page = s.page();
    s.symbol(src_master, "Master", Some("fresh-self-keyed"), &[])
        .text(
            src_label,
            src_master,
            "Label",
            "Base",
            &[("overrideKey", src_label.to_val())],
        )
        .instance_overrides(
            src_inst,
            page,
            "Use",
            src_master,
            vec![text_override(&[src_label], "FirstPasteOverride")],
            &[],
        );
    let html = encode_clipboard_html(&s.build(), &[src_inst], 1, None, None).unwrap();

    let (mut dst, dst_page, mut dst_h) = open_doc("corners.fig");
    shift_guids(&mut dst, &mut dst_h, dst_page);

    // First paste imports the master fresh with new node IDs, keeping overrideKey = 1:10.
    let (p1, _) = execute_paste_html(&mut dst, &mut dst_h, &html, dst_page, (0.0, 0.0)).unwrap();
    let dst_master = symbol_of(&dst, p1[0]);
    let dst_label = dst.children(dst_master)[0];
    assert_ne!(dst_label, src_label);
    assert_eq!(dst.node(dst_label).unwrap().override_key(), src_label);
    assert_eq!(resolved_texts(&dst, p1[0]), vec!["FirstPasteOverride"]);

    // Rename the layer in dst; second paste must still reuse the master via overrideKey 1:10.
    run(
        &mut dst,
        &mut dst_h,
        &[EditOp::Rename {
            target: dst_label,
            name: "RenamedLabel".into(),
        }],
    );

    let (p2, _) = execute_paste_html(&mut dst, &mut dst_h, &html, dst_page, (150.0, 0.0)).unwrap();
    assert_eq!(
        symbol_of(&dst, p2[0]),
        dst_master,
        "second paste should reuse master by preserved explicit overrideKey even after rename"
    );
    assert_eq!(resolved_texts(&dst, p2[0]), vec!["FirstPasteOverride"]);
}

#[test]
fn explicit_override_key_is_not_shadowed_by_a_copied_scene_node_with_the_same_guid() {
    let (src_master, src_label, shared_guid) = (Guid(1, 1), Guid(1, 10), Guid(1, 40));
    let mut s = SynthDoc::new("structure.fig");
    let page = s.page();
    s.symbol(src_master, "Master", Some("shadow-key"), &[])
        .text(
            src_label,
            src_master,
            "Label",
            "Base",
            &[("overrideKey", shared_guid.to_val())],
        )
        .instance_overrides(
            shared_guid,
            page,
            "Use",
            src_master,
            vec![text_override(&[shared_guid], "Kept")],
            &[],
        );
    let kiwi = encode_subset_kiwi(&s.build(), &[shared_guid], 1, "shadow").unwrap();

    let (dst_master, dst_label) = (Guid(5, 1), Guid(5, 20));
    let mut d = SynthDoc::new("structure.fig");
    d.symbol(dst_master, "Master", Some("shadow-key"), &[])
        .text(
            dst_label,
            dst_master,
            "Label",
            "Base",
            &[("overrideKey", shared_guid.to_val())],
        );
    let mut dst = d.build();

    let pasted_inst = paste_kiwi(&mut dst, &kiwi, page)[0];
    assert_ne!(pasted_inst, shared_guid);
    assert_eq!(symbol_of(&dst, pasted_inst), dst_master);
    assert_eq!(
        override_paths(&dst, pasted_inst, &["symbolData", "symbolOverrides"]),
        vec![vec![shared_guid]],
        "copied scene node GUID shadowed the reused master's explicit overrideKey"
    );
    assert_eq!(resolved_texts(&dst, pasted_inst), vec!["Kept"]);
}

// ---- Nested clipboard swap path matching -----------------------------------------------

#[test]
fn nested_swap_reuse_rejects_swapped_layer_paths_and_selects_matching_candidate() {
    let add_base = |doc: &mut SynthDoc, s: u32| {
        doc.text_symbol(
            Guid(s, 1),
            Guid(s, 2),
            "IconDefault",
            Some("path-icon-def"),
            "Default",
        )
        .text_symbol(
            Guid(s, 3),
            Guid(s, 4),
            "IconA",
            Some("path-icon-a"),
            "Alpha",
        )
        .text_symbol(Guid(s, 5), Guid(s, 6), "IconB", Some("path-icon-b"), "Beta")
        .symbol(Guid(s, 10), "Mid", Some("path-mid"), &[])
        .instance(Guid(s, 11), Guid(s, 10), "SlotLeft", Guid(s, 1), &[])
        .instance(Guid(s, 12), Guid(s, 10), "SlotRight", Guid(s, 1), &[]);
    };

    let mut s = SynthDoc::new("structure.fig");
    let page = s.page();
    add_base(&mut s, 1);
    s.symbol(Guid(1, 20), "Outer", Some("path-outer"), &[])
        .instance_overrides(
            Guid(1, 21),
            Guid(1, 20),
            "MidInst",
            Guid(1, 10),
            vec![
                swap_override(&[Guid(1, 11)], Guid(1, 3)),
                swap_override(&[Guid(1, 12)], Guid(1, 5)),
            ],
            &[],
        )
        .instance(Guid(1, 30), page, "OuterUse", Guid(1, 20), &[]);
    let src = s.build();
    let expected = vec![
        ("SlotLeft".into(), "Alpha".into()),
        ("SlotRight".into(), "Beta".into()),
    ];
    assert_eq!(resolved_slot_texts(&src, Guid(1, 30)), expected);
    let kiwi = encode_subset_kiwi(&src, &[Guid(1, 30)], 1, "nested-paths").unwrap();

    let build_dst = |include_right: bool| {
        let mut d = SynthDoc::new("structure.fig");
        add_base(&mut d, 5);
        d.symbol(Guid(5, 20), "Outer", Some("path-outer"), &[])
            .instance_overrides(
                Guid(5, 21),
                Guid(5, 20),
                "MidInst",
                Guid(5, 10),
                vec![
                    swap_override(&[Guid(5, 11)], Guid(5, 5)),
                    swap_override(&[Guid(5, 12)], Guid(5, 3)),
                ],
                &[],
            );
        if include_right {
            // Matching candidate listed in opposite array order.
            d.symbol(Guid(5, 30), "Outer", Some("path-outer"), &[])
                .instance_overrides(
                    Guid(5, 31),
                    Guid(5, 30),
                    "MidInst",
                    Guid(5, 10),
                    vec![
                        swap_override(&[Guid(5, 12)], Guid(5, 5)),
                        swap_override(&[Guid(5, 11)], Guid(5, 3)),
                    ],
                    &[],
                );
        }
        d.build()
    };

    // Case 1: destination has only the wrong candidate -> imports fresh Outer.
    let mut dst1 = build_dst(false);
    let pasted1 = paste_kiwi(&mut dst1, &kiwi, page);
    assert_ne!(
        symbol_of(&dst1, pasted1[0]),
        Guid(5, 20),
        "must not reuse destination master that swaps nested targets onto the wrong layers"
    );
    assert_eq!(resolved_slot_texts(&dst1, pasted1[0]), expected);

    // Case 2: destination has wrong + matching candidate -> reuses matching candidate without import.
    let mut dst2 = build_dst(true);
    let outer_before = dst2
        .nodes
        .iter()
        .filter(|n| n.kind == "SYMBOL" && n.data.text("key") == Some("path-outer"))
        .count();
    let pasted2 = paste_kiwi(&mut dst2, &kiwi, page);
    assert_eq!(
        symbol_of(&dst2, pasted2[0]),
        Guid(5, 30),
        "paste should reject the swapped candidate and reuse the matching second candidate"
    );
    let outer_after = dst2
        .nodes
        .iter()
        .filter(|n| n.kind == "SYMBOL" && n.data.text("key") == Some("path-outer"))
        .count();
    assert_eq!(outer_after, outer_before);
    assert_eq!(resolved_slot_texts(&dst2, pasted2[0]), expected);
}

#[test]
fn nested_swap_reuse_checks_derived_symbol_data_and_prop_assignment_paths() {
    let add_base = |doc: &mut SynthDoc, s: u32, prop: Guid| {
        doc.text_symbol(
            Guid(s, 1),
            Guid(s, 2),
            "IconDefault",
            Some("dp-def"),
            "Default",
        )
        .text_symbol(Guid(s, 3), Guid(s, 4), "IconA", Some("dp-a"), "Alpha")
        .text_symbol(Guid(s, 5), Guid(s, 6), "IconB", Some("dp-b"), "Beta")
        .symbol(
            Guid(s, 7),
            "Card",
            Some("dp-card"),
            &[(
                "componentPropDefs",
                Val::Arr(vec![swap_prop_def(prop, "Icon", Guid(s, 1))]),
            )],
        )
        .instance(
            Guid(s, 8),
            Guid(s, 7),
            "CardSlot",
            Guid(s, 1),
            &[("componentPropRefs", swap_prop_ref(prop))],
        )
        .symbol(Guid(s, 10), "Mid", Some("dp-mid"), &[])
        .instance(Guid(s, 11), Guid(s, 10), "SlotLeft", Guid(s, 7), &[])
        .instance(Guid(s, 12), Guid(s, 10), "SlotRight", Guid(s, 7), &[]);
    };

    let (s_prop, d_prop) = (Guid(9, 1), Guid(9, 2));
    let mut s = SynthDoc::new("structure.fig");
    let page = s.page();
    add_base(&mut s, 1, s_prop);
    s.symbol(Guid(1, 20), "OuterProp", Some("dp-outer-prop"), &[])
        .instance_overrides(
            Guid(1, 21),
            Guid(1, 20),
            "MidInst",
            Guid(1, 10),
            vec![
                prop_swap_ov(&[Guid(1, 11)], s_prop, Guid(1, 3)),
                prop_swap_ov(&[Guid(1, 12)], s_prop, Guid(1, 5)),
            ],
            &[],
        )
        .instance(Guid(1, 30), page, "UseProp", Guid(1, 20), &[])
        .symbol(Guid(1, 22), "OuterDer", Some("dp-outer-der"), &[])
        .instance(
            Guid(1, 23),
            Guid(1, 22),
            "MidInst",
            Guid(1, 10),
            &[(
                "derivedSymbolData",
                Val::Arr(vec![
                    swap_override(&[Guid(1, 11)], Guid(1, 3)),
                    swap_override(&[Guid(1, 12)], Guid(1, 5)),
                ]),
            )],
        )
        .instance(Guid(1, 31), page, "UseDer", Guid(1, 22), &[]);
    let src = s.build();
    let kiwi_prop = encode_subset_kiwi(&src, &[Guid(1, 30)], 1, "dp-prop").unwrap();
    let kiwi_der = encode_subset_kiwi(&src, &[Guid(1, 31)], 2, "dp-der").unwrap();

    let mut d = SynthDoc::new("structure.fig");
    add_base(&mut d, 5, d_prop);
    d.symbol(Guid(5, 20), "OuterProp", Some("dp-outer-prop"), &[])
        .instance_overrides(
            Guid(5, 21),
            Guid(5, 20),
            "MidInst",
            Guid(5, 10),
            vec![
                prop_swap_ov(&[Guid(5, 11)], d_prop, Guid(5, 5)),
                prop_swap_ov(&[Guid(5, 12)], d_prop, Guid(5, 3)),
            ],
            &[],
        )
        .symbol(Guid(5, 22), "OuterDer", Some("dp-outer-der"), &[])
        .instance(
            Guid(5, 23),
            Guid(5, 22),
            "MidInst",
            Guid(5, 10),
            &[(
                "derivedSymbolData",
                Val::Arr(vec![
                    swap_override(&[Guid(5, 11)], Guid(5, 5)),
                    swap_override(&[Guid(5, 12)], Guid(5, 3)),
                ]),
            )],
        );
    let mut dst = d.build();

    let p_prop = paste_kiwi(&mut dst, &kiwi_prop, page);
    let imported_outer_prop = symbol_of(&dst, p_prop[0]);
    assert_ne!(
        imported_outer_prop,
        Guid(5, 20),
        "must not reuse master whose componentPropAssignments swap targets are on opposite layers"
    );
    let imported_mid_inst_prop = dst.children(imported_outer_prop)[0];
    assert_eq!(
        resolved_text_at(
            &dst,
            &[
                p_prop[0],
                imported_mid_inst_prop,
                Guid(5, 11),
                Guid(5, 8),
                Guid(5, 4)
            ]
        )
        .as_deref(),
        Some("Alpha")
    );
    assert_eq!(
        resolved_text_at(
            &dst,
            &[
                p_prop[0],
                imported_mid_inst_prop,
                Guid(5, 12),
                Guid(5, 8),
                Guid(5, 6)
            ]
        )
        .as_deref(),
        Some("Beta")
    );
    let p_prop2 = paste_kiwi(&mut dst, &kiwi_prop, page);
    assert_eq!(symbol_of(&dst, p_prop2[0]), imported_outer_prop);

    let p_der = paste_kiwi(&mut dst, &kiwi_der, page);
    let imported_outer_der = symbol_of(&dst, p_der[0]);
    assert_ne!(
        imported_outer_der,
        Guid(5, 22),
        "must not reuse master whose derivedSymbolData swaps are on opposite layers"
    );
    assert_eq!(
        resolved_slot_texts(&dst, p_der[0]),
        vec![
            ("SlotLeft".into(), "Alpha".into()),
            ("SlotRight".into(), "Beta".into()),
        ]
    );
    let p_der2 = paste_kiwi(&mut dst, &kiwi_der, page);
    assert_eq!(symbol_of(&dst, p_der2[0]), imported_outer_der);
}

#[test]
fn nested_swap_reuse_resolves_multi_segment_outer_swap_and_colliding_master_keys() {
    // 1. Multi-segment path `[Mid2Slot, AltLeft/Right]` resolved against outer swap `[Mid2Slot] ->
    //    InnerAlt` placed AFTER the 2-segment entries.
    // 2. Colliding keys in distinct master scopes: `ScopeA` has explicit `overrideKey = 2:10/2:11`
    //    while `ScopeB` has unkeyed `id = 2:10/2:11` (remapped to `6:10/6:11` in dst).
    let (collide_left, collide_right) = (Guid(2, 10), Guid(2, 11));
    let add_base = |doc: &mut SynthDoc, s: u32, sb: u32| {
        doc.text_symbol(
            Guid(s, 1),
            Guid(s, 2),
            "IconDefault",
            Some("ms-def"),
            "Default",
        )
        .text_symbol(Guid(s, 3), Guid(s, 4), "IconA", Some("ms-a"), "Alpha")
        .text_symbol(Guid(s, 5), Guid(s, 6), "IconB", Some("ms-b"), "Beta")
        .text_symbol(
            Guid(s, 10),
            Guid(s, 11),
            "InnerDefault",
            Some("ms-inner-def"),
            "Unused",
        )
        .symbol(Guid(s, 12), "InnerAlt", Some("ms-inner-alt"), &[])
        .instance(Guid(s, 13), Guid(s, 12), "AltLeft", Guid(s, 1), &[])
        .instance(Guid(s, 14), Guid(s, 12), "AltRight", Guid(s, 1), &[])
        .symbol(Guid(s, 15), "Mid1", Some("ms-mid1"), &[])
        .instance(Guid(s, 16), Guid(s, 15), "Mid2Slot", Guid(s, 10), &[])
        .symbol(Guid(s, 30), "ScopeA", Some("ms-scope-a"), &[])
        .instance(
            Guid(s, 31),
            Guid(s, 30),
            "SALeft",
            Guid(s, 1),
            &[("overrideKey", collide_left.to_val())],
        )
        .instance(
            Guid(s, 32),
            Guid(s, 30),
            "SARight",
            Guid(s, 1),
            &[("overrideKey", collide_right.to_val())],
        )
        .symbol(Guid(sb, 1), "ScopeB", Some("ms-scope-b"), &[])
        .instance(Guid(sb, 10), Guid(sb, 1), "SBLeft", Guid(s, 1), &[])
        .instance(Guid(sb, 11), Guid(sb, 1), "SBRight", Guid(s, 1), &[]);
    };

    let mut s = SynthDoc::new("structure.fig");
    let page = s.page();
    add_base(&mut s, 1, 2);
    s.symbol(Guid(1, 40), "Outer", Some("ms-outer"), &[])
        .instance_overrides(
            Guid(1, 41),
            Guid(1, 40),
            "Mid1Inst",
            Guid(1, 15),
            vec![
                swap_override(&[Guid(1, 16), Guid(1, 13)], Guid(1, 3)),
                swap_override(&[Guid(1, 16), Guid(1, 14)], Guid(1, 5)),
                // Outer segment swap placed AFTER the 2-segment entries.
                swap_override(&[Guid(1, 16)], Guid(1, 12)),
            ],
            &[],
        )
        .instance_overrides(
            Guid(1, 42),
            Guid(1, 40),
            "ScopeAInst",
            Guid(1, 30),
            vec![
                swap_override(&[collide_left], Guid(1, 3)),
                swap_override(&[collide_right], Guid(1, 5)),
            ],
            &[],
        )
        .instance_overrides(
            Guid(1, 43),
            Guid(1, 40),
            "ScopeBInst",
            Guid(2, 1),
            vec![
                swap_override(&[collide_left], Guid(1, 3)),
                swap_override(&[collide_right], Guid(1, 5)),
            ],
            &[],
        )
        .instance(Guid(1, 50), page, "Use", Guid(1, 40), &[]);
    let kiwi = encode_subset_kiwi(&s.build(), &[Guid(1, 50)], 1, "ms-test").unwrap();

    let mut d = SynthDoc::new("structure.fig");
    add_base(&mut d, 5, 6);
    for (outer_local, swap_leaves) in [(40, true), (50, false)] {
        let outer = Guid(5, outer_local);
        let (left_target, right_target) = if swap_leaves {
            (Guid(5, 5), Guid(5, 3))
        } else {
            (Guid(5, 3), Guid(5, 5))
        };
        d.symbol(outer, "Outer", Some("ms-outer"), &[])
            .instance_overrides(
                Guid(5, outer_local + 1),
                outer,
                "Mid1Inst",
                Guid(5, 15),
                vec![
                    swap_override(&[Guid(5, 16)], Guid(5, 12)),
                    swap_override(&[Guid(5, 16), Guid(5, 13)], left_target),
                    swap_override(&[Guid(5, 16), Guid(5, 14)], right_target),
                ],
                &[],
            )
            .instance_overrides(
                Guid(5, outer_local + 2),
                outer,
                "ScopeAInst",
                Guid(5, 30),
                vec![
                    swap_override(&[collide_left], Guid(5, 3)),
                    swap_override(&[collide_right], Guid(5, 5)),
                ],
                &[],
            )
            .instance_overrides(
                Guid(5, outer_local + 3),
                outer,
                "ScopeBInst",
                Guid(6, 1),
                vec![
                    swap_override(&[Guid(6, 10)], Guid(5, 3)),
                    swap_override(&[Guid(6, 11)], Guid(5, 5)),
                ],
                &[],
            );
    }
    let mut dst = d.build();

    let pasted = paste_kiwi(&mut dst, &kiwi, page);
    assert_eq!(
        symbol_of(&dst, pasted[0]),
        Guid(5, 50),
        "paste must reject the swapped 2-segment candidate and reuse the per-scope matching candidate"
    );
    assert_eq!(
        resolved_slot_texts(&dst, pasted[0]),
        vec![
            ("AltLeft".into(), "Alpha".into()),
            ("AltRight".into(), "Beta".into()),
            ("SALeft".into(), "Alpha".into()),
            ("SARight".into(), "Beta".into()),
            ("SBLeft".into(), "Alpha".into()),
            ("SBRight".into(), "Beta".into()),
        ]
    );
}

#[test]
fn nested_swap_reuse_handles_duplicate_paths_raw_id_external_and_malformed_paths() {
    let page = Guid(0, 1);

    // (a) Duplicate entries on the same guidPath preserve winning order.
    {
        let add_dup_base = |doc: &mut SynthDoc, s: u32| {
            doc.text_symbol(Guid(s, 1), Guid(s, 2), "Def", Some("dup-def"), "Def")
                .text_symbol(Guid(s, 3), Guid(s, 4), "A", Some("dup-a"), "Alpha")
                .text_symbol(Guid(s, 5), Guid(s, 6), "B", Some("dup-b"), "Beta")
                .symbol(Guid(s, 10), "Mid", Some("dup-mid"), &[])
                .instance(Guid(s, 11), Guid(s, 10), "Slot", Guid(s, 1), &[]);
        };
        let mut s = SynthDoc::new("structure.fig");
        add_dup_base(&mut s, 1);
        s.symbol(Guid(1, 20), "Outer", Some("dup-outer"), &[])
            .instance_overrides(
                Guid(1, 21),
                Guid(1, 20),
                "MidInst",
                Guid(1, 10),
                vec![
                    swap_override(&[Guid(1, 11)], Guid(1, 3)),
                    swap_override(&[Guid(1, 11)], Guid(1, 5)), // later wins -> Beta
                ],
                &[],
            )
            .instance(Guid(1, 30), page, "Use", Guid(1, 20), &[]);
        let kiwi = encode_subset_kiwi(&s.build(), &[Guid(1, 30)], 1, "dup-path").unwrap();

        let mut d = SynthDoc::new("structure.fig");
        add_dup_base(&mut d, 5);
        d.symbol(Guid(5, 20), "Outer", Some("dup-outer"), &[])
            .instance_overrides(
                Guid(5, 21),
                Guid(5, 20),
                "MidInst",
                Guid(5, 10),
                vec![
                    swap_override(&[Guid(5, 11)], Guid(5, 5)),
                    swap_override(&[Guid(5, 11)], Guid(5, 3)), // reversed -> Alpha wins
                ],
                &[],
            );
        let mut dst = d.build();

        let pasted = paste_kiwi(&mut dst, &kiwi, page);
        let imported_outer = symbol_of(&dst, pasted[0]);
        assert_ne!(
            imported_outer,
            Guid(5, 20),
            "must not reuse master with reversed duplicate-path override order"
        );
        assert_eq!(
            resolved_slot_texts(&dst, pasted[0]),
            vec![("Slot".into(), "Beta".into())]
        );
        let pasted2 = paste_kiwi(&mut dst, &kiwi, page);
        assert_eq!(
            symbol_of(&dst, pasted2[0]),
            imported_outer,
            "matching duplicate-path override order should reuse the master"
        );
    }

    // (b) Raw-id fallback vs canonical overrideKey.
    {
        let explicit_key = Guid(9, 42);
        let build_raw_doc = |s: u32, ov_seg: Guid, with_inst: bool| {
            let mut d = SynthDoc::new("structure.fig");
            d.symbol(Guid(s, 1), "Def", Some("raw-def"), &[])
                .symbol(Guid(s, 2), "A", Some("raw-a"), &[])
                .symbol(Guid(s, 10), "Mid", Some("raw-mid"), &[])
                .instance(
                    Guid(s, 11),
                    Guid(s, 10),
                    "Slot",
                    Guid(s, 1),
                    &[("overrideKey", explicit_key.to_val())],
                )
                .symbol(Guid(s, 20), "Outer", Some("raw-outer"), &[])
                .instance_overrides(
                    Guid(s, 21),
                    Guid(s, 20),
                    "MidInst",
                    Guid(s, 10),
                    vec![swap_override(&[ov_seg], Guid(s, 2))],
                    &[],
                );
            if with_inst {
                d.instance(Guid(s, 30), page, "Use", Guid(s, 20), &[]);
            }
            d.build()
        };
        let kiwi_canonical = encode_subset_kiwi(
            &build_raw_doc(1, explicit_key, true),
            &[Guid(1, 30)],
            1,
            "raw",
        )
        .unwrap();
        let kiwi_raw = encode_subset_kiwi(
            &build_raw_doc(1, Guid(1, 11), true),
            &[Guid(1, 30)],
            1,
            "raw",
        )
        .unwrap();

        let mut dst_raw = build_raw_doc(5, Guid(5, 11), false);
        let p = paste_kiwi(&mut dst_raw, &kiwi_canonical, page);
        assert_ne!(
            symbol_of(&dst_raw, p[0]),
            Guid(5, 20),
            "canonical overrideKey must not match non-canonical raw destination node ID"
        );

        let mut dst_canon = build_raw_doc(5, explicit_key, false);
        let p = paste_kiwi(&mut dst_canon, &kiwi_raw, page);
        assert_eq!(
            symbol_of(&dst_canon, p[0]),
            Guid(5, 20),
            "raw-id source path should remap to destination override_key()"
        );
    }

    // (c) External master & missing/empty/non-GUID guidPath handled conservatively without panic.
    {
        let (ext_mid, ext_left, ext_right) = (Guid(80, 1), Guid(80, 10), Guid(80, 11));
        let build_ext_doc = |s: u32, ovs: Vec<Val>, with_inst: bool| {
            let mut d = SynthDoc::new("structure.fig");
            d.symbol(Guid(s, 3), "A", Some("ext-a"), &[])
                .symbol(Guid(s, 5), "B", Some("ext-b"), &[])
                .symbol(Guid(s, 20), "Outer", Some("ext-outer"), &[])
                .instance_overrides(Guid(s, 21), Guid(s, 20), "MidInst", ext_mid, ovs, &[]);
            if with_inst {
                d.instance(Guid(s, 30), page, "Use", Guid(s, 20), &[]);
            }
            d.build()
        };

        let kiwi_ext = encode_subset_kiwi(
            &build_ext_doc(
                1,
                vec![
                    swap_override(&[ext_left], Guid(1, 3)),
                    swap_override(&[ext_right], Guid(1, 5)),
                ],
                true,
            ),
            &[Guid(1, 30)],
            1,
            "ext-test",
        )
        .unwrap();
        let kiwi_malformed = encode_subset_kiwi(
            &build_ext_doc(
                1,
                vec![
                    Val::Obj(Obj::from([("overriddenSymbolID", Guid(1, 3).to_val())])),
                    Val::Obj(Obj::from([
                        ("guidPath", guid_path(&[])),
                        ("overriddenSymbolID", Guid(1, 5).to_val()),
                    ])),
                ],
                true,
            ),
            &[Guid(1, 30)],
            1,
            "ext-malformed",
        )
        .unwrap();

        let mut dst_wrong = build_ext_doc(
            5,
            vec![
                swap_override(&[ext_left], Guid(5, 5)),
                swap_override(&[ext_right], Guid(5, 3)),
            ],
            false,
        );
        let p = paste_kiwi(&mut dst_wrong, &kiwi_ext, page);
        assert_ne!(
            symbol_of(&dst_wrong, p[0]),
            Guid(5, 20),
            "external master with swapped override paths must not be reused"
        );

        let mut dst_right = build_ext_doc(
            5,
            vec![
                swap_override(&[ext_left], Guid(5, 3)),
                swap_override(&[ext_right], Guid(5, 5)),
            ],
            false,
        );
        let p = paste_kiwi(&mut dst_right, &kiwi_ext, page);
        assert_eq!(
            symbol_of(&dst_right, p[0]),
            Guid(5, 20),
            "external master with matching override paths should be reused"
        );

        let mut dst_for_malformed = build_ext_doc(
            5,
            vec![
                swap_override(&[ext_left], Guid(5, 3)),
                swap_override(&[ext_right], Guid(5, 5)),
            ],
            false,
        );
        let p = paste_kiwi(&mut dst_for_malformed, &kiwi_malformed, page);
        assert_ne!(
            symbol_of(&dst_for_malformed, p[0]),
            Guid(5, 20),
            "missing/empty guidPath must conservatively refuse reuse"
        );

        let mut dst_bad_item = build_ext_doc(
            5,
            vec![
                Val::Obj(Obj::from([
                    (
                        "guidPath",
                        Val::Obj(Obj::from([(
                            "guids",
                            Val::Arr(vec![Val::Str("bad".into())]),
                        )])),
                    ),
                    ("overriddenSymbolID", Guid(5, 3).to_val()),
                ])),
                swap_override(&[ext_right], Guid(5, 5)),
            ],
            false,
        );
        let p = paste_kiwi(&mut dst_bad_item, &kiwi_ext, page);
        assert_ne!(
            symbol_of(&dst_bad_item, p[0]),
            Guid(5, 20),
            "malformed non-GUID element in destination guidPath must conservatively refuse reuse"
        );
    }

    // (d) Recursive nested `symbolData.symbolOverrides` inside an override entry.
    {
        let nested_entry = |outer_seg: Guid, inner_ovs: Vec<Val>| {
            override_entry(
                &[outer_seg],
                &[(
                    "symbolData",
                    Val::Obj(Obj::from([("symbolOverrides", Val::Arr(inner_ovs))])),
                )],
            )
        };
        let build_nl_doc = |s: u32, swapped: bool, with_inst: bool| {
            let (left_t, right_t) = if swapped {
                (Guid(s, 5), Guid(s, 3))
            } else {
                (Guid(s, 3), Guid(s, 5))
            };
            let mut d = SynthDoc::new("structure.fig");
            d.text_symbol(Guid(s, 1), Guid(s, 2), "Def", Some("nl-def"), "Def")
                .text_symbol(Guid(s, 3), Guid(s, 4), "A", Some("nl-a"), "Alpha")
                .text_symbol(Guid(s, 5), Guid(s, 6), "B", Some("nl-b"), "Beta")
                .symbol(Guid(s, 10), "Mid2", Some("nl-mid2"), &[])
                .instance(Guid(s, 11), Guid(s, 10), "SlotLeft", Guid(s, 1), &[])
                .instance(Guid(s, 12), Guid(s, 10), "SlotRight", Guid(s, 1), &[])
                .symbol(Guid(s, 15), "Mid1", Some("nl-mid1"), &[])
                .instance(Guid(s, 16), Guid(s, 15), "Mid2Slot", Guid(s, 10), &[])
                .symbol(Guid(s, 20), "Outer", Some("nl-outer"), &[])
                .instance_overrides(
                    Guid(s, 21),
                    Guid(s, 20),
                    "Mid1Inst",
                    Guid(s, 15),
                    vec![nested_entry(
                        Guid(s, 16),
                        vec![
                            swap_override(&[Guid(s, 11)], left_t),
                            swap_override(&[Guid(s, 12)], right_t),
                        ],
                    )],
                    &[],
                );
            if with_inst {
                d.instance(Guid(s, 30), page, "Use", Guid(s, 20), &[]);
            }
            d.build()
        };

        let kiwi = encode_subset_kiwi(
            &build_nl_doc(1, false, true),
            &[Guid(1, 30)],
            1,
            "nested-list",
        )
        .unwrap();
        let mut dst = build_nl_doc(5, true, false);

        let p = paste_kiwi(&mut dst, &kiwi, page);
        let imported_outer = symbol_of(&dst, p[0]);
        assert_ne!(
            imported_outer,
            Guid(5, 20),
            "nested symbolOverrides list inside an override entry must reject swapped targets"
        );
        assert_eq!(
            resolved_slot_texts(&dst, p[0]),
            vec![
                ("SlotLeft".into(), "Alpha".into()),
                ("SlotRight".into(), "Beta".into()),
            ]
        );
        let p2 = paste_kiwi(&mut dst, &kiwi, page);
        assert_eq!(
            symbol_of(&dst, p2[0]),
            imported_outer,
            "matching nested symbolOverrides list inside an override entry should reuse the master"
        );
    }
}
