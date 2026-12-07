//! Integration tests for clipboard dependency export, reuse verification, master-scoped
//! override remapping, non-symbol style/variable dependencies, and materialized component
//! property definitions.

mod common;

use std::collections::HashSet;

use common::{
    SynthDoc, bool_prop_assignment, bool_prop_def, color_var_paints, create_component,
    create_shape, create_text, create_text_component, inherited_prop_def, instantiate, open_doc,
    override_entry, override_paths, paste_kiwi, prop_assign_override, prop_ref_entry,
    resolved_text_at, resolved_texts, run_ops, set_chars, swap_prop_assignment, swap_prop_def,
    swap_prop_ref, symbol_data, symbol_of, text_override, text_prop_assignment, text_prop_def,
    text_prop_ref,
};
use figstudio_fig::clipboard::{encode_clipboard_html, encode_subset_kiwi};
use figstudio_fig::edit::instances::ComponentPropVal;
use figstudio_fig::edit::{EditOp, Txn, execute_paste_html};
use figstudio_fig::resolve::{InstancePath, resolve_path};
use figstudio_fig::tokens::{Tokens, Value};
use figstudio_fig::{Document, Guid, Obj, Val, intern};

fn resolve_color_rgb(doc: &Document, color_var: &Val, mode_id: Guid) -> (Option<f32>, Option<f32>) {
    let Value::Color(c) = Tokens::new(doc).resolve(color_var, Some(mode_id)).unwrap() else {
        panic!("expected resolved COLOR token");
    };
    (c.num("r"), c.num("b"))
}

fn vec_override_table(var_id: Guid, style_id: Option<Guid>) -> Val {
    let mut entry = Obj::from([
        ("styleID", Val::Int(1)),
        ("fillPaints", color_var_paints(var_id)),
    ]);
    if let Some(sid) = style_id {
        entry.insert(
            "styleIdForFill",
            Val::Obj(Obj::from([("guid", sid.to_val())])),
        );
    }
    Val::Obj(Obj::from([(
        "styleOverrideTable",
        Val::Arr(vec![Val::Obj(entry)]),
    )]))
}

fn corner_radius_vcm(var_id: Guid) -> Val {
    Val::Obj(Obj::from([(
        "entries",
        Val::Arr(vec![Val::Obj(Obj::from([
            ("variableField", Val::Enum(intern("CORNER_RADIUS"))),
            (
                "variableData",
                Val::Obj(Obj::from([
                    ("dataType", Val::Enum(intern("ALIAS"))),
                    ("resolvedDataType", Val::Enum(intern("FLOAT"))),
                    (
                        "value",
                        Val::Obj(Obj::from([(
                            "alias",
                            Val::Obj(Obj::from([("guid", var_id.to_val())])),
                        )])),
                    ),
                ])),
            ),
        ]))]),
    )]))
}

// ---------------------------------------------------------------------------
// Visible scene roots & master-scoped override remapping
// ---------------------------------------------------------------------------

#[test]
fn copy_visible_inner_symbol_and_outer_instance_demotes_outer_master() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let (inner_sym, inner_label) = create_text_component(
        &mut doc,
        &mut history,
        page,
        [0.0, 0.0, 60.0, 40.0],
        "BaseLabel",
    );
    let outer_sym = create_component(&mut doc, &mut history, page, None, [80.0, 0.0, 100.0, 60.0]);
    let slot = instantiate(&mut doc, &mut history, inner_sym, outer_sym, [0.0, 0.0]);

    let mut keys = Txn::new("assign keys");
    keys.set_field(inner_sym, "key", Val::Str("dep-inner-key".into()));
    keys.set_field(outer_sym, "key", Val::Str("dep-outer-key".into()));
    keys.set_field(slot, "name", Val::Str("Slot".into()));
    doc.apply_txn(&keys).unwrap();

    let outer_inst = instantiate(&mut doc, &mut history, outer_sym, page, [200.0, 0.0]);
    set_chars(
        &mut doc,
        &mut history,
        outer_inst,
        &[slot, inner_label],
        "CustomLabel",
    );
    assert_eq!(resolved_texts(&doc, outer_inst), vec!["CustomLabel"]);

    // Copy `[inner_sym, outer_inst]`: `inner_sym` is on the visible canvas, `outer_sym` is on
    // the internal canvas. Pasting back into the same doc must demote `outer_sym` so it points
    // to the freshly copied `inner_sym` rather than the original one.
    let html = encode_clipboard_html(&doc, &[inner_sym, outer_inst], 1, None, None).unwrap();
    let (pasted, _) =
        execute_paste_html(&mut doc, &mut history, &html, page, (0.0, 120.0)).unwrap();
    assert_eq!(pasted.len(), 2);
    let (pasted_inner, pasted_outer_inst) = (pasted[0], pasted[1]);

    assert_ne!(pasted_inner, inner_sym);
    let pasted_outer_master = symbol_of(&doc, pasted_outer_inst);
    assert_ne!(
        pasted_outer_master, outer_sym,
        "outer master must be demoted when its referenced inner master is freshly copied as a visible scene node"
    );
    let pasted_slot = doc.children(pasted_outer_master)[0];
    assert_eq!(
        symbol_of(&doc, pasted_slot),
        pasted_inner,
        "freshly imported outer master must point to the newly copied visible inner master"
    );
    assert_eq!(
        resolved_texts(&doc, pasted_outer_inst),
        vec!["CustomLabel"],
        "nested override [slot, inner_label] must survive when copying [inner_sym, outer_inst]"
    );
}

#[test]
fn master_scoped_guid_path_remapping_isolates_colliding_keys_across_masters() {
    let shared_k = Guid(1, 10);

    // (a) Reused unkeyed child `1:10` collides with a copied master's explicit `overrideKey = 1:10`.
    {
        let (s_m1, s_c1, s_i1) = (Guid(1, 1), shared_k, Guid(1, 20));
        let (s_m2, s_c2, s_i2) = (Guid(1, 2), Guid(1, 30), Guid(1, 40));
        let mut s = SynthDoc::new("structure.fig");
        let page = s.page();
        s.text_symbol(s_m1, s_c1, "ReusedMaster", Some("collide-m1"), "Base1")
            .symbol(s_m2, "CopiedMaster", None, &[])
            .text(
                s_c2,
                s_m2,
                "Label",
                "Base2",
                &[("overrideKey", shared_k.to_val())],
            )
            .instance_overrides(
                s_i1,
                page,
                "Use1",
                s_m1,
                vec![text_override(&[shared_k], "FromReused")],
                &[],
            )
            .instance_overrides(
                s_i2,
                page,
                "Use2",
                s_m2,
                vec![text_override(&[shared_k], "FromCopied")],
                &[],
            );
        let kiwi = encode_subset_kiwi(&s.build(), &[s_i1, s_i2], 1, "collide-a").unwrap();

        let (d_m1, d_c1) = (Guid(5, 1), Guid(5, 20));
        let mut d = SynthDoc::new("structure.fig");
        d.text_symbol(d_m1, d_c1, "ReusedMaster", Some("collide-m1"), "Base1");
        let mut dst = d.build();

        let pasted = paste_kiwi(&mut dst, &kiwi, page);
        assert_eq!(symbol_of(&dst, pasted[0]), d_m1);
        assert_eq!(
            override_paths(&dst, pasted[0], &["symbolData", "symbolOverrides"]),
            vec![vec![d_c1]],
            "reused master's unkeyed child must remap to d_c1 despite colliding explicit overrideKey on copied master"
        );
        assert_eq!(
            override_paths(&dst, pasted[1], &["symbolData", "symbolOverrides"]),
            vec![vec![shared_k]],
            "copied master's explicit overrideKey must stay intact"
        );
        assert_eq!(resolved_texts(&dst, pasted[0]), vec!["FromReused"]);
        assert_eq!(resolved_texts(&dst, pasted[1]), vec!["FromCopied"]);
    }

    // (b) Two reused masters sharing `1:10`: first pairs self-keyed `1:10 -> unkeyed 5:20`,
    // second keeps explicit `1:10 -> explicit 1:10`.
    {
        let (s_m1, s_c1, s_i1) = (Guid(1, 1), shared_k, Guid(1, 20));
        let (s_m2, s_c2, s_i2) = (Guid(1, 2), Guid(1, 30), Guid(1, 40));
        let mut s = SynthDoc::new("structure.fig");
        let page = s.page();
        s.symbol(s_m1, "ReusedOne", Some("two-reused-1"), &[])
            .text(
                s_c1,
                s_m1,
                "Label",
                "One",
                &[("overrideKey", shared_k.to_val())],
            )
            .symbol(s_m2, "ReusedTwo", Some("two-reused-2"), &[])
            .text(
                s_c2,
                s_m2,
                "Label",
                "Two",
                &[("overrideKey", shared_k.to_val())],
            )
            .instance_overrides(
                s_i1,
                page,
                "Use1",
                s_m1,
                vec![text_override(&[shared_k], "OverrideOne")],
                &[],
            )
            .instance_overrides(
                s_i2,
                page,
                "Use2",
                s_m2,
                vec![text_override(&[shared_k], "OverrideTwo")],
                &[],
            );
        let kiwi = encode_subset_kiwi(&s.build(), &[s_i1, s_i2], 1, "collide-b").unwrap();

        let (d_m1, d_c1, d_m2, d_c2) = (Guid(5, 1), Guid(5, 20), Guid(5, 2), Guid(5, 40));
        let mut d = SynthDoc::new("structure.fig");
        d.text_symbol(d_m1, d_c1, "ReusedOne", Some("two-reused-1"), "One")
            .symbol(d_m2, "ReusedTwo", Some("two-reused-2"), &[])
            .text(
                d_c2,
                d_m2,
                "Label",
                "Two",
                &[("overrideKey", shared_k.to_val())],
            );
        let mut dst = d.build();

        let pasted = paste_kiwi(&mut dst, &kiwi, page);
        assert_eq!(symbol_of(&dst, pasted[0]), d_m1);
        assert_eq!(symbol_of(&dst, pasted[1]), d_m2);
        assert_eq!(
            override_paths(&dst, pasted[0], &["symbolData", "symbolOverrides"]),
            vec![vec![d_c1]],
            "first reused master must remap shared_k to d_c1"
        );
        assert_eq!(
            override_paths(&dst, pasted[1], &["symbolData", "symbolOverrides"]),
            vec![vec![shared_k]],
            "second reused master must keep shared_k"
        );
        assert_eq!(resolved_texts(&dst, pasted[0]), vec!["OverrideOne"]);
        assert_eq!(resolved_texts(&dst, pasted[1]), vec!["OverrideTwo"]);
    }
}

#[test]
fn distinct_dep_roots_sharing_key_do_not_collapse_onto_one_destination() {
    let (s_m1, s_t1, s_i1) = (Guid(1, 1), Guid(1, 2), Guid(1, 3));
    let (s_m2, s_t2, s_i2) = (Guid(1, 10), Guid(1, 11), Guid(1, 12));

    let mut s = SynthDoc::new("structure.fig");
    let page = s.page();
    s.text_symbol(s_m1, s_t1, "Card", Some("same-key-no-props"), "Alpha")
        .text_symbol(s_m2, s_t2, "Card", Some("same-key-no-props"), "Beta")
        .instance(s_i1, page, "UseA", s_m1, &[])
        .instance(s_i2, page, "UseB", s_m2, &[]);
    let kiwi = encode_subset_kiwi(&s.build(), &[s_i1, s_i2], 1, "injective").unwrap();

    let mut d = SynthDoc::new("structure.fig");
    d.text_symbol(
        Guid(5, 1),
        Guid(5, 2),
        "Card",
        Some("same-key-no-props"),
        "Alpha",
    );
    let mut dst = d.build();

    let pasted = paste_kiwi(&mut dst, &kiwi, page);
    assert_eq!(pasted.len(), 2);
    assert_ne!(
        symbol_of(&dst, pasted[0]),
        symbol_of(&dst, pasted[1]),
        "two distinct source dep_roots must never collapse onto the same destination master"
    );
    assert_eq!(resolved_texts(&dst, pasted[0]), vec!["Alpha"]);
    assert_eq!(resolved_texts(&dst, pasted[1]), vec!["Beta"]);
}

// ---------------------------------------------------------------------------
// Cross-dep parentPropDefId + non-symbol style/variable dependencies
// ---------------------------------------------------------------------------

#[test]
fn cross_dep_parent_prop_def_export_demotion_and_remapped_reuse() {
    let (s_fb, s_fb_t, s_new, s_new_t) = (Guid(1, 1), Guid(1, 2), Guid(1, 3), Guid(1, 4));
    let (s_owner, s_r1, s_r2) = (Guid(1, 10), Guid(1, 11), Guid(1, 12));
    let (s_child, s_slot, s_inst) = (Guid(1, 20), Guid(1, 21), Guid(1, 30));
    let (s_pdef, s_cdef) = (Guid(10, 1), Guid(10, 2));

    let mut s = SynthDoc::new("structure.fig");
    let page = s.page();
    s.text_symbol(s_fb, s_fb_t, "Fallback", Some("pdef-fb"), "Fallback")
        .text_symbol(s_new, s_new_t, "IconNew", Some("pdef-icon-new"), "NewIcon")
        .symbol(
            s_owner,
            "Owner",
            Some("pdef-owner"),
            &[(
                "componentPropDefs",
                Val::Arr(vec![swap_prop_def(s_pdef, "Icon", s_new)]),
            )],
        )
        .node(s_r1, "RECTANGLE", "R1", s_owner, &[])
        .node(s_r2, "RECTANGLE", "R2", s_owner, &[])
        .symbol(
            s_child,
            "Child",
            Some("pdef-child"),
            &[(
                "componentPropDefs",
                Val::Arr(vec![inherited_prop_def(
                    s_cdef,
                    Some("Icon"),
                    Some("INSTANCE_SWAP"),
                    s_pdef,
                )]),
            )],
        )
        .instance(
            s_slot,
            s_child,
            "Slot",
            s_fb,
            &[("componentPropRefs", swap_prop_ref(s_cdef))],
        )
        .instance(s_inst, page, "Use", s_child, &[]);
    let kiwi = encode_subset_kiwi(&s.build(), &[s_inst], 1, "pdef-reuse").unwrap();

    // (a) Incompatible `d_owner` (1 child instead of 2) reusing the same prop def ID `s_pdef`
    // pointing to `d_old` must demote `d_child` so the imported copy resolves `"NewIcon"`.
    {
        let (d_fb, d_old, d_owner, d_child) = (Guid(5, 1), Guid(5, 3), Guid(5, 10), Guid(5, 20));
        let mut d = SynthDoc::new("structure.fig");
        d.text_symbol(d_fb, Guid(5, 2), "Fallback", Some("pdef-fb"), "Fallback")
            .text_symbol(
                d_old,
                Guid(5, 4),
                "IconOld",
                Some("pdef-icon-old"),
                "OldIcon",
            )
            .symbol(
                d_owner,
                "Owner",
                Some("pdef-owner"),
                &[(
                    "componentPropDefs",
                    Val::Arr(vec![swap_prop_def(s_pdef, "Icon", d_old)]),
                )],
            )
            .node(Guid(5, 11), "RECTANGLE", "R1", d_owner, &[])
            .symbol(
                d_child,
                "Child",
                Some("pdef-child"),
                &[(
                    "componentPropDefs",
                    Val::Arr(vec![inherited_prop_def(
                        s_cdef,
                        Some("Icon"),
                        Some("INSTANCE_SWAP"),
                        s_pdef,
                    )]),
                )],
            )
            .instance(
                Guid(5, 21),
                d_child,
                "Slot",
                d_fb,
                &[("componentPropRefs", swap_prop_ref(s_cdef))],
            );
        let mut dst = d.build();
        let pasted = paste_kiwi(&mut dst, &kiwi, page);
        assert_ne!(
            symbol_of(&dst, pasted[0]),
            d_child,
            "child master must not be reused when its parentPropDefId owner is demoted"
        );
        assert_eq!(resolved_texts(&dst, pasted[0]), vec!["NewIcon"]);
    }

    // (b) Compatible `d_owner` + `d_child` using different prop def IDs (`50:1`, `50:2`) must
    // reuse BOTH masters via remapped `parentPropDefId`.
    {
        let (d_fb, d_new, d_owner, d_child) = (Guid(5, 1), Guid(5, 3), Guid(5, 10), Guid(5, 20));
        let (d_pdef, d_cdef) = (Guid(50, 1), Guid(50, 2));
        let mut d = SynthDoc::new("structure.fig");
        d.text_symbol(d_fb, Guid(5, 2), "Fallback", Some("pdef-fb"), "Fallback")
            .text_symbol(
                d_new,
                Guid(5, 4),
                "IconNew",
                Some("pdef-icon-new"),
                "NewIcon",
            )
            .symbol(
                d_owner,
                "Owner",
                Some("pdef-owner"),
                &[(
                    "componentPropDefs",
                    Val::Arr(vec![swap_prop_def(d_pdef, "Icon", d_new)]),
                )],
            )
            .node(Guid(5, 11), "RECTANGLE", "R1", d_owner, &[])
            .node(Guid(5, 12), "RECTANGLE", "R2", d_owner, &[])
            .symbol(
                d_child,
                "Child",
                Some("pdef-child"),
                &[(
                    "componentPropDefs",
                    Val::Arr(vec![inherited_prop_def(
                        d_cdef,
                        Some("Icon"),
                        Some("INSTANCE_SWAP"),
                        d_pdef,
                    )]),
                )],
            )
            .instance(
                Guid(5, 21),
                d_child,
                "Slot",
                d_fb,
                &[("componentPropRefs", swap_prop_ref(d_cdef))],
            );
        let mut dst = d.build();
        let pasted = paste_kiwi(&mut dst, &kiwi, page);
        assert_eq!(
            symbol_of(&dst, pasted[0]),
            d_child,
            "compatible cross-dep owner + child with remapped parentPropDefId should be reused"
        );
        assert_eq!(resolved_texts(&dst, pasted[0]), vec!["NewIcon"]);
    }
}

#[test]
fn unreused_fill_style_dependency_demotes_master_reuse() {
    let style_refs = |style_id: Guid| {
        [
            (
                "styleIdForFill",
                Val::Obj(Obj::from([("guid", style_id.to_val())])),
            ),
            ("inheritFillStyleID", style_id.to_val()),
        ]
    };

    let (s_style, s_sym, s_inst) = (Guid(1, 1), Guid(1, 10), Guid(1, 20));
    let mut s = SynthDoc::new("structure.fig");
    let page = s.page();
    s.node(
        s_style,
        "RECTANGLE",
        "RedStyle",
        page,
        &[("styleType", Val::Enum(intern("FILL")))], // unkeyed -> always imported fresh
    )
    .symbol(s_sym, "Box", Some("styled-box"), &[])
    .node(Guid(1, 11), "RECTANGLE", "Bg", s_sym, &style_refs(s_style))
    .instance(s_inst, page, "Use", s_sym, &[]);
    let kiwi = encode_subset_kiwi(&s.build(), &[s_inst], 1, "style-dep").unwrap();

    let (d_style, d_sym) = (Guid(5, 1), Guid(5, 10));
    let mut d = SynthDoc::new("structure.fig");
    d.node(
        d_style,
        "RECTANGLE",
        "BlueStyle",
        page,
        &[("styleType", Val::Enum(intern("FILL")))],
    )
    .symbol(d_sym, "Box", Some("styled-box"), &[])
    .node(Guid(5, 11), "RECTANGLE", "Bg", d_sym, &style_refs(d_style));
    let mut dst = d.build();

    let pasted = paste_kiwi(&mut dst, &kiwi, page);
    let pasted_sym = symbol_of(&dst, pasted[0]);
    assert_ne!(
        pasted_sym, d_sym,
        "master referencing an unreused style must not reuse a destination master wired to a different style"
    );
    let pasted_rect = dst.children(pasted_sym)[0];
    let bound_style = dst
        .node(pasted_rect)
        .unwrap()
        .data
        .path(&["styleIdForFill", "guid"])
        .and_then(Val::as_guid)
        .unwrap();
    assert_ne!(bound_style, d_style);
    assert_eq!(dst.node(bound_style).unwrap().name, "RedStyle");
}

#[test]
fn variable_alias_and_consumption_map_deps_control_master_reuse() {
    // (a) Variable alias chain (`s_alias -> unkeyed s_base`) + `fillPaints.colorVar` +
    // `variableSetID` cascades demotion to the enclosing master.
    {
        let mode_id = Guid(90, 1);
        let (s_col, s_base, s_alias, s_sym, s_inst) =
            (Guid(1, 1), Guid(1, 2), Guid(1, 3), Guid(1, 10), Guid(1, 20));
        let mut s = SynthDoc::new("stacks_wrap.fig");
        let page = s.page();
        s.var_collection(s_col, "Tokens", mode_id, Some("var-col-key"))
            .color_var(s_base, s_col, mode_id, "RedBase", None, (1.0, 0.0, 0.0))
            .alias_var(
                s_alias,
                s_col,
                mode_id,
                "Brand",
                Some("brand-var-key"),
                s_base,
            )
            .symbol(s_sym, "Swatch", Some("var-swatch"), &[])
            .node(
                Guid(1, 11),
                "RECTANGLE",
                "Chip",
                s_sym,
                &[("fillPaints", color_var_paints(s_alias))],
            )
            .instance(s_inst, page, "Use", s_sym, &[]);
        let kiwi = encode_subset_kiwi(&s.build(), &[s_inst], 1, "var-dep").unwrap();

        let (d_col, d_base, d_alias, d_sym) = (Guid(5, 1), Guid(5, 2), Guid(5, 3), Guid(5, 10));
        let mut d = SynthDoc::new("stacks_wrap.fig");
        d.var_collection(d_col, "Tokens", mode_id, Some("var-col-key"))
            .color_var(d_base, d_col, mode_id, "BlueBase", None, (0.0, 0.0, 1.0))
            .alias_var(
                d_alias,
                d_col,
                mode_id,
                "Brand",
                Some("brand-var-key"),
                d_base,
            )
            .symbol(d_sym, "Swatch", Some("var-swatch"), &[])
            .node(
                Guid(5, 11),
                "RECTANGLE",
                "Chip",
                d_sym,
                &[("fillPaints", color_var_paints(d_alias))],
            );
        let mut dst = d.build();

        let pasted = paste_kiwi(&mut dst, &kiwi, page);
        let pasted_sym = symbol_of(&dst, pasted[0]);
        assert_ne!(
            pasted_sym, d_sym,
            "master bound to a variable whose alias target wasn't reused must not reuse stale destination master"
        );
        let pasted_rect = dst.children(pasted_sym)[0];
        let color_var = dst
            .node(pasted_rect)
            .unwrap()
            .data
            .get("fillPaints")
            .unwrap()
            .items()[0]
            .get("colorVar")
            .unwrap();
        assert_eq!(
            resolve_color_rgb(&dst, color_var, mode_id),
            (Some(1.0), Some(0.0))
        );
    }

    // (b) `variableConsumptionMap` mismatch rejects earlier candidate while matching keyed var reuses.
    {
        let mode_id = Guid(91, 1);
        let (s_col, s_v1, s_v2, s_sym, s_inst) =
            (Guid(1, 1), Guid(1, 2), Guid(1, 3), Guid(1, 10), Guid(1, 20));
        let mut s = SynthDoc::new("stacks_wrap.fig");
        let page = s.page();
        s.var_collection(s_col, "Metrics", mode_id, Some("vcm-col-key"))
            .float_var(s_v1, s_col, mode_id, "RadiusSm", Some("vcm-radius-sm"), 4.0)
            .float_var(
                s_v2,
                s_col,
                mode_id,
                "RadiusLg",
                Some("vcm-radius-lg"),
                16.0,
            )
            .symbol(s_sym, "Pill", Some("vcm-pill"), &[])
            .node(
                Guid(1, 11),
                "RECTANGLE",
                "Bg",
                s_sym,
                &[("variableConsumptionMap", corner_radius_vcm(s_v1))],
            )
            .instance(s_inst, page, "Use", s_sym, &[]);
        let kiwi = encode_subset_kiwi(&s.build(), &[s_inst], 1, "vcm-dep").unwrap();

        let (d_col, d_v1, d_v2, d_sym_wrong, d_sym_right) =
            (Guid(5, 1), Guid(5, 2), Guid(5, 3), Guid(5, 10), Guid(5, 20));
        let mut d = SynthDoc::new("stacks_wrap.fig");
        d.var_collection(d_col, "Metrics", mode_id, Some("vcm-col-key"))
            .float_var(d_v1, d_col, mode_id, "RadiusSm", Some("vcm-radius-sm"), 4.0)
            .float_var(
                d_v2,
                d_col,
                mode_id,
                "RadiusLg",
                Some("vcm-radius-lg"),
                16.0,
            )
            .symbol(d_sym_wrong, "Pill", Some("vcm-pill"), &[])
            .node(
                Guid(5, 11),
                "RECTANGLE",
                "Bg",
                d_sym_wrong,
                &[("variableConsumptionMap", corner_radius_vcm(d_v2))],
            )
            .symbol(d_sym_right, "Pill", Some("vcm-pill"), &[])
            .node(
                Guid(5, 21),
                "RECTANGLE",
                "Bg",
                d_sym_right,
                &[("variableConsumptionMap", corner_radius_vcm(d_v1))],
            );
        let mut dst = d.build();

        let pasted = paste_kiwi(&mut dst, &kiwi, page);
        assert_eq!(
            symbol_of(&dst, pasted[0]),
            d_sym_right,
            "variableConsumptionMap check must reject wrong-variable master and select matching candidate"
        );
    }
}

// ---------------------------------------------------------------------------
// Subset export: materialized defaults, STATE_GROUP promotion, nested internal roots
// ---------------------------------------------------------------------------

#[test]
fn encode_subset_materializes_non_component_parent_prop_def_and_swap_target() {
    let (mut src_doc, src_page, mut src_hist) = open_doc("structure.fig");
    let (target_sym, _) = create_text_component(
        &mut src_doc,
        &mut src_hist,
        src_page,
        [0.0, 0.0, 40.0, 40.0],
        "FrameOwnerTarget",
    );
    let (fallback_sym, _) = create_text_component(
        &mut src_doc,
        &mut src_hist,
        src_page,
        [50.0, 0.0, 40.0, 40.0],
        "Fallback",
    );
    let plain_container = create_shape(
        &mut src_doc,
        &mut src_hist,
        "FRAME",
        src_page,
        [100.0, 0.0, 60.0, 60.0],
    );
    let child_sym = create_component(
        &mut src_doc,
        &mut src_hist,
        src_page,
        None,
        [180.0, 0.0, 60.0, 60.0],
    );
    let slot = instantiate(
        &mut src_doc,
        &mut src_hist,
        fallback_sym,
        child_sym,
        [0.0, 0.0],
    );

    let (parent_def, child_def) = (Guid(991, 1), Guid(991, 2));
    let mut wire = Txn::new("wire non-component parentPropDefId");
    wire.set_field(
        plain_container,
        "componentPropDefs",
        Val::Arr(vec![swap_prop_def(parent_def, "Icon", target_sym)]),
    );
    wire.set_field(
        child_sym,
        "componentPropDefs",
        Val::Arr(vec![inherited_prop_def(
            child_def,
            Some("Icon"),
            Some("INSTANCE_SWAP"),
            parent_def,
        )]),
    );
    wire.set_field(slot, "componentPropRefs", swap_prop_ref(child_def));
    src_doc.apply_txn(&wire).unwrap();

    let inst = instantiate(
        &mut src_doc,
        &mut src_hist,
        child_sym,
        src_page,
        [260.0, 0.0],
    );
    assert_eq!(resolved_texts(&src_doc, inst), vec!["FrameOwnerTarget"]);

    let html = encode_clipboard_html(&src_doc, &[inst], 1, None, None).unwrap();
    let (mut dst_doc, dst_page, mut dst_hist) = open_doc("structure.fig");
    let (pasted, _) =
        execute_paste_html(&mut dst_doc, &mut dst_hist, &html, dst_page, (0.0, 0.0)).unwrap();
    assert_eq!(
        resolved_texts(&dst_doc, pasted[0]),
        vec!["FrameOwnerTarget"],
        "non-component parentPropDefId owner default must be preserved and its swap target exported"
    );
}

#[test]
fn encode_subset_does_not_promote_state_group_enclosing_selected_variant() {
    let (sg, v1, v2, inst_v2) = (Guid(1, 1), Guid(1, 10), Guid(1, 20), Guid(1, 30));
    let mut s = SynthDoc::new("structure.fig");
    let page = s.page();
    s.node(
        sg,
        "FRAME",
        "ButtonSet",
        page,
        &[("isStateGroup", Val::Bool(true))],
    )
    .node(v1, "SYMBOL", "State=A", sg, &[])
    .text(Guid(1, 11), v1, "Label", "VariantA", &[])
    .node(v2, "SYMBOL", "State=B", sg, &[])
    .text(Guid(1, 21), v2, "Label", "VariantB", &[])
    .instance(inst_v2, page, "UseB", v2, &[]);

    let kiwi = encode_subset_kiwi(&s.build(), &[v1, inst_v2], 1, "sg-select").unwrap();
    let exported = Document::from_bytes(&kiwi).unwrap();

    let unique_ids: HashSet<Guid> = exported.nodes.iter().map(|n| n.id).collect();
    assert_eq!(
        unique_ids.len(),
        exported.nodes.len(),
        "exported kiwi must not contain duplicate GUIDs when a STATE_GROUP encloses a selected root"
    );
    assert!(
        exported.node(sg).is_none(),
        "STATE_GROUP enclosing selected root v1 must not be promoted into internal_roots"
    );
    assert_eq!(exported.children(exported.pages[0]), &[v1, inst_v2]);
    assert_eq!(exported.children(exported.internal_pages[0]), &[v2]);

    let (mut dst, dst_page, _) = open_doc("structure.fig");
    let pasted = paste_kiwi(&mut dst, &kiwi, dst_page);
    assert_eq!(pasted.len(), 2);
    assert_eq!(dst.node(pasted[0]).unwrap().kind, "SYMBOL");
    assert_eq!(resolved_texts(&dst, pasted[1]), vec!["VariantB"]);
}

#[test]
fn encode_subset_deduplicates_nested_internal_roots_keeping_inner_parent() {
    let (outer_sym, holder, inner_sym, inst_inner, inst_outer) =
        (Guid(1, 1), Guid(1, 2), Guid(1, 3), Guid(1, 10), Guid(1, 11));
    let mut s = SynthDoc::new("structure.fig");
    let page = s.page();
    s.symbol(outer_sym, "Outer", None, &[])
        .node(holder, "FRAME", "Holder", outer_sym, &[])
        .node(inner_sym, "SYMBOL", "Inner", holder, &[])
        .text(Guid(1, 4), inner_sym, "Text", "NestedInner", &[])
        // Put `inst_inner` before `inst_outer` so BFS discovers `inner_sym` first.
        .instance(inst_inner, page, "UseInner", inner_sym, &[])
        .instance(inst_outer, page, "UseOuter", outer_sym, &[]);

    let kiwi = encode_subset_kiwi(&s.build(), &[inst_inner, inst_outer], 1, "nested-dep").unwrap();
    let exported = Document::from_bytes(&kiwi).unwrap();

    assert_eq!(
        exported.children(exported.internal_pages[0]),
        &[outer_sym],
        "nested internal_roots entry must be deduplicated by outermost_roots"
    );
    assert_eq!(
        exported.node(inner_sym).unwrap().parent,
        Some(holder),
        "inner_sym must remain parented under holder inside outer_sym instead of being stripped to internal canvas"
    );
    assert_eq!(exported.children(holder), &[inner_sym]);

    let (mut dst, dst_page, _) = open_doc("structure.fig");
    let pasted = paste_kiwi(&mut dst, &kiwi, dst_page);
    assert_eq!(resolved_texts(&dst, pasted[0]), vec!["NestedInner"]);
    assert_eq!(resolved_texts(&dst, pasted[1]), vec!["NestedInner"]);
}

// ---------------------------------------------------------------------------
// Pasting into an existing SYMBOL & duplicating default-swapped nested instances
// ---------------------------------------------------------------------------

#[test]
fn paste_into_existing_symbol_strips_override_keys_except_nested_symbol_children() {
    let (collision_key, nested_child_key) = (Guid(77, 1), Guid(77, 2));
    let (src_label, nested_sym, nested_text, nested_inst) =
        (Guid(1, 1), Guid(1, 10), Guid(1, 11), Guid(1, 20));

    let mut s = SynthDoc::new("structure.fig");
    let page = s.page();
    s.text(
        src_label,
        page,
        "PastedLabel",
        "Pasted",
        &[("overrideKey", collision_key.to_val())],
    )
    .symbol(
        nested_sym,
        "NestedSym",
        None,
        &[("overrideKey", collision_key.to_val())],
    )
    .text(
        nested_text,
        nested_sym,
        "NestedText",
        "NestedBase",
        &[("overrideKey", nested_child_key.to_val())],
    )
    .instance_overrides(
        nested_inst,
        page,
        "NestedUse",
        nested_sym,
        vec![text_override(&[nested_child_key], "NestedCustom")],
        &[("overrideKey", collision_key.to_val())],
    );
    let kiwi = encode_subset_kiwi(
        &s.build(),
        &[src_label, nested_sym, nested_inst],
        1,
        "strip-ok",
    )
    .unwrap();

    let (target_sym, existing_label, inner_box, outer_inst) =
        (Guid(5, 1), Guid(5, 2), Guid(5, 3), Guid(5, 4));
    let mut d = SynthDoc::new("structure.fig");
    d.symbol(target_sym, "Target", None, &[])
        .text(
            existing_label,
            target_sym,
            "Existing",
            "Original",
            &[("overrideKey", collision_key.to_val())],
        )
        .node(inner_box, "FRAME", "Box", target_sym, &[])
        .instance_overrides(
            outer_inst,
            page,
            "TargetUse",
            target_sym,
            vec![text_override(&[collision_key], "OnlyExisting")],
            &[],
        );
    let mut dst = d.build();

    // Paste into `inner_box` (descendant of existing `target_sym`).
    let pasted = paste_kiwi(&mut dst, &kiwi, inner_box);
    let (pasted_label, pasted_nested_sym, pasted_nested_inst) = (pasted[0], pasted[1], pasted[2]);

    for stripped in [pasted_label, pasted_nested_sym, pasted_nested_inst] {
        assert!(
            dst.node(stripped)
                .unwrap()
                .data
                .get("overrideKey")
                .is_none(),
            "pasted node {stripped} inside an existing SYMBOL must have explicit overrideKey stripped"
        );
    }
    let pasted_nested_child = dst.children(pasted_nested_sym)[0];
    assert_eq!(
        dst.node(pasted_nested_child)
            .unwrap()
            .data
            .get("overrideKey")
            .and_then(Val::as_guid),
        Some(nested_child_key),
        "descendant of a pasted nested SYMBOL must keep its explicit overrideKey"
    );
    assert_eq!(
        resolved_texts(&dst, pasted_nested_inst),
        vec!["NestedCustom"],
        "nested pasted instance override must still resolve via preserved nested child overrideKey"
    );

    // The existing override on `collision_key` in `outer_inst` must hit ONLY `existing_label`.
    let resolved_existing = resolve_path(
        &dst,
        &InstancePath::new(vec![outer_inst, collision_key]).unwrap(),
    )
    .unwrap();
    assert_eq!(resolved_existing.node, existing_label);
    assert_eq!(
        resolved_existing
            .data
            .path(&["textData", "characters"])
            .and_then(Val::as_str),
        Some("OnlyExisting")
    );
    assert_eq!(
        resolved_text_at(&dst, &[outer_inst, pasted_label]).as_deref(),
        Some("Pasted")
    );
}

#[test]
fn duplicate_copied_symbol_remaps_nested_instance_overrides_by_default_chain_provenance() {
    // Runs both (a) enclosing SYMBOL directly owns `swap_def` (copied chain -> remap override)
    // and (b) enclosing SYMBOL inherits `parentPropDefId` from uncopied owner (keep `swap_label`).
    for inherited_from_uncopied_owner in [false, true] {
        let (mut doc, page, mut history) = open_doc("structure.fig");
        let uncopied_owner = inherited_from_uncopied_owner
            .then(|| create_component(&mut doc, &mut history, page, None, [0.0, 0.0, 40.0, 40.0]));
        let group = create_shape(
            &mut doc,
            &mut history,
            "FRAME",
            page,
            [60.0, 0.0, 300.0, 120.0],
        );
        let (fallback_sym, _) = create_text_component(
            &mut doc,
            &mut history,
            group,
            [0.0, 0.0, 40.0, 40.0],
            "Fallback",
        );
        let (swap_sym, swap_label) = create_text_component(
            &mut doc,
            &mut history,
            group,
            [60.0, 0.0, 60.0, 40.0],
            "DefaultSwap",
        );
        let outer_sym = create_component(
            &mut doc,
            &mut history,
            group,
            None,
            [140.0, 0.0, 80.0, 60.0],
        );
        let slot = instantiate(&mut doc, &mut history, fallback_sym, outer_sym, [0.0, 0.0]);

        let (owner_def, child_def) = (Guid(995, 1), Guid(995, 2));
        let override_text = if inherited_from_uncopied_owner {
            "ViaUncopiedOwner"
        } else {
            "OverriddenInMaster"
        };
        let mut wire = Txn::new("wire default swap + override on slot");
        let bound_def = if let Some(owner) = uncopied_owner {
            wire.set_field(
                owner,
                "componentPropDefs",
                Val::Arr(vec![swap_prop_def(owner_def, "Icon", swap_sym)]),
            );
            wire.set_field(
                outer_sym,
                "componentPropDefs",
                Val::Arr(vec![inherited_prop_def(
                    child_def,
                    Some("Icon"),
                    Some("INSTANCE_SWAP"),
                    owner_def,
                )]),
            );
            child_def
        } else {
            wire.set_field(
                outer_sym,
                "componentPropDefs",
                Val::Arr(vec![swap_prop_def(owner_def, "Icon", swap_sym)]),
            );
            owner_def
        };
        wire.set_field(slot, "componentPropRefs", swap_prop_ref(bound_def));
        wire.set_field(
            slot,
            "symbolData",
            symbol_data(
                fallback_sym,
                vec![text_override(&[swap_label], override_text)],
            ),
        );
        doc.apply_txn(&wire).unwrap();

        let orig_inst = instantiate(&mut doc, &mut history, outer_sym, page, [0.0, 160.0]);
        assert_eq!(resolved_texts(&doc, orig_inst), vec![override_text]);

        let dup_group = run_ops(
            &mut doc,
            &mut history,
            &[EditOp::DuplicateNode {
                target: group,
                dx: 0.0,
                dy: 260.0,
            }],
        )[0];
        let dup_children = doc.children(dup_group).to_vec();
        let dup_swap_label = doc.children(dup_children[1])[0];
        let dup_outer_sym = dup_children[2];
        let dup_slot = doc.children(dup_outer_sym)[0];

        let expected_target = if inherited_from_uncopied_owner {
            swap_label
        } else {
            dup_swap_label
        };
        assert_eq!(
            override_paths(&doc, dup_slot, &["symbolData", "symbolOverrides"]),
            vec![vec![expected_target]],
            "inherited_from_uncopied_owner={inherited_from_uncopied_owner}: unexpected nested override remap"
        );

        let dup_inst = instantiate(&mut doc, &mut history, dup_outer_sym, page, [100.0, 160.0]);
        assert_eq!(resolved_texts(&doc, dup_inst), vec![override_text]);
    }
}

// ---------------------------------------------------------------------------
// Text decoration paints, vector styleOverrideTable, non-swap props, materialized prop defs
// ---------------------------------------------------------------------------

#[test]
fn text_decoration_and_vector_override_table_deps_control_master_reuse() {
    let mode_id = Guid(92, 1);

    // (a) Direct master TEXT child with `textDecorationFillPaints[0].colorVar`.
    {
        let (s_col, s_red, s_sym, s_inst) = (Guid(1, 1), Guid(1, 2), Guid(1, 10), Guid(1, 20));
        let mut s = SynthDoc::new("stacks_wrap.fig");
        let page = s.page();
        s.var_collection(s_col, "Palette", mode_id, Some("td-col"))
            .color_var(
                s_red,
                s_col,
                mode_id,
                "AccentRed",
                Some("td-red"),
                (1.0, 0.0, 0.0),
            )
            .symbol(s_sym, "Link", Some("td-sym"), &[])
            .text(
                Guid(1, 11),
                s_sym,
                "Label",
                "Read more",
                &[("textDecorationFillPaints", color_var_paints(s_red))],
            )
            .instance(s_inst, page, "UseLink", s_sym, &[]);
        let kiwi = encode_subset_kiwi(&s.build(), &[s_inst], 1, "td").unwrap();

        let (d_col, d_red, d_blue) = (Guid(5, 1), Guid(5, 2), Guid(5, 3));
        let (d_sym_wrong, d_sym_unbound, d_sym_right) = (Guid(5, 10), Guid(5, 20), Guid(5, 30));
        let build_dst = |include_right: bool| {
            let mut d = SynthDoc::new("stacks_wrap.fig");
            d.var_collection(d_col, "Palette", mode_id, Some("td-col"))
                .color_var(
                    d_red,
                    d_col,
                    mode_id,
                    "AccentRed",
                    Some("td-red"),
                    (1.0, 0.0, 0.0),
                )
                .color_var(
                    d_blue,
                    d_col,
                    mode_id,
                    "AccentBlue",
                    Some("td-blue"),
                    (0.0, 0.0, 1.0),
                )
                .symbol(d_sym_wrong, "Link", Some("td-sym"), &[])
                .text(
                    Guid(5, 11),
                    d_sym_wrong,
                    "Label",
                    "Read more",
                    &[("textDecorationFillPaints", color_var_paints(d_blue))],
                )
                .symbol(d_sym_unbound, "Link", Some("td-sym"), &[])
                .text(Guid(5, 21), d_sym_unbound, "Label", "Read more", &[]);
            if include_right {
                d.symbol(d_sym_right, "Link", Some("td-sym"), &[]).text(
                    Guid(5, 31),
                    d_sym_right,
                    "Label",
                    "Read more",
                    &[("textDecorationFillPaints", color_var_paints(d_red))],
                );
            }
            d.build()
        };

        let mut dst_bad = build_dst(false);
        let pasted = paste_kiwi(&mut dst_bad, &kiwi, page);
        let pasted_sym = symbol_of(&dst_bad, pasted[0]);
        assert_ne!(
            pasted_sym, d_sym_wrong,
            "mismatched colorVar must not reuse"
        );
        assert_ne!(pasted_sym, d_sym_unbound, "missing colorVar must not reuse");
        let pasted_txt = dst_bad.children(pasted_sym)[0];
        let color_var = dst_bad
            .node(pasted_txt)
            .unwrap()
            .data
            .get("textDecorationFillPaints")
            .unwrap()
            .items()[0]
            .get("colorVar")
            .unwrap();
        assert_eq!(
            resolve_color_rgb(&dst_bad, color_var, mode_id),
            (Some(1.0), Some(0.0))
        );

        let mut dst_right = build_dst(true);
        let pasted = paste_kiwi(&mut dst_right, &kiwi, page);
        assert_eq!(
            symbol_of(&dst_right, pasted[0]),
            d_sym_right,
            "matching textDecorationFillPaints candidate must be reused"
        );
    }

    // (b) Direct master VECTOR child with `vectorData.styleOverrideTable`.
    {
        let (s_col, s_red, s_style_red, s_sym, s_inst) =
            (Guid(1, 1), Guid(1, 2), Guid(1, 3), Guid(1, 10), Guid(1, 20));
        let mut s = SynthDoc::new("stacks_wrap.fig");
        let page = s.page();
        s.var_collection(s_col, "Palette", mode_id, Some("vd-col"))
            .color_var(
                s_red,
                s_col,
                mode_id,
                "VecRed",
                Some("vd-red"),
                (1.0, 0.0, 0.0),
            )
            .node(
                s_style_red,
                "RECTANGLE",
                "StyleRed",
                page,
                &[
                    ("key", Val::Str("vd-style-red".into())),
                    ("styleType", Val::Enum(intern("FILL"))),
                ],
            )
            .symbol(s_sym, "Badge", Some("vd-sym"), &[])
            .node(
                Guid(1, 11),
                "VECTOR",
                "Glyph",
                s_sym,
                &[("vectorData", vec_override_table(s_red, Some(s_style_red)))],
            )
            .instance(s_inst, page, "UseBadge", s_sym, &[]);
        let kiwi = encode_subset_kiwi(&s.build(), &[s_inst], 1, "vd").unwrap();

        let (d_col, d_red, d_blue, d_style_red, d_style_blue) =
            (Guid(5, 1), Guid(5, 2), Guid(5, 3), Guid(5, 4), Guid(5, 5));
        let (d_sym_bad_var, d_sym_bad_style, d_sym_right) = (Guid(5, 10), Guid(5, 20), Guid(5, 30));
        let build_dst = |include_right: bool| {
            let mut d = SynthDoc::new("stacks_wrap.fig");
            d.var_collection(d_col, "Palette", mode_id, Some("vd-col"))
                .color_var(
                    d_red,
                    d_col,
                    mode_id,
                    "VecRed",
                    Some("vd-red"),
                    (1.0, 0.0, 0.0),
                )
                .color_var(
                    d_blue,
                    d_col,
                    mode_id,
                    "VecBlue",
                    Some("vd-blue"),
                    (0.0, 0.0, 1.0),
                )
                .node(
                    d_style_red,
                    "RECTANGLE",
                    "StyleRed",
                    page,
                    &[
                        ("key", Val::Str("vd-style-red".into())),
                        ("styleType", Val::Enum(intern("FILL"))),
                    ],
                )
                .node(
                    d_style_blue,
                    "RECTANGLE",
                    "StyleBlue",
                    page,
                    &[
                        ("key", Val::Str("vd-style-blue".into())),
                        ("styleType", Val::Enum(intern("FILL"))),
                    ],
                )
                .symbol(d_sym_bad_var, "Badge", Some("vd-sym"), &[])
                .node(
                    Guid(5, 11),
                    "VECTOR",
                    "Glyph",
                    d_sym_bad_var,
                    &[("vectorData", vec_override_table(d_blue, Some(d_style_red)))],
                )
                .symbol(d_sym_bad_style, "Badge", Some("vd-sym"), &[])
                .node(
                    Guid(5, 21),
                    "VECTOR",
                    "Glyph",
                    d_sym_bad_style,
                    &[("vectorData", vec_override_table(d_red, Some(d_style_blue)))],
                );
            if include_right {
                d.symbol(d_sym_right, "Badge", Some("vd-sym"), &[]).node(
                    Guid(5, 31),
                    "VECTOR",
                    "Glyph",
                    d_sym_right,
                    &[("vectorData", vec_override_table(d_red, Some(d_style_red)))],
                );
            }
            d.build()
        };

        let mut dst_bad = build_dst(false);
        let pasted = paste_kiwi(&mut dst_bad, &kiwi, page);
        let pasted_sym = symbol_of(&dst_bad, pasted[0]);
        assert_ne!(
            pasted_sym, d_sym_bad_var,
            "colorVar mismatch must reject reuse"
        );
        assert_ne!(
            pasted_sym, d_sym_bad_style,
            "styleIdForFill mismatch must reject reuse"
        );

        let mut dst_right = build_dst(true);
        let pasted = paste_kiwi(&mut dst_right, &kiwi, page);
        assert_eq!(
            symbol_of(&dst_right, pasted[0]),
            d_sym_right,
            "matching vectorData.styleOverrideTable candidate must be reused"
        );
    }

    // (c) Nested `symbolOverrides` binding unreused local variable via `textDecorationFillPaints`
    // or `vectorData.styleOverrideTable`.
    for use_vector_table in [false, true] {
        let (s_col, s_local_red, s_mid, s_outer, s_inst) = (
            Guid(1, 1),
            Guid(1, 2),
            Guid(1, 10),
            Guid(1, 20),
            Guid(1, 30),
        );
        let leaf_key = Guid(77, 10);
        let leaf_kind = if use_vector_table { "VECTOR" } else { "TEXT" };
        let ov_entry = if use_vector_table {
            override_entry(
                &[leaf_key],
                &[("vectorData", vec_override_table(s_local_red, None))],
            )
        } else {
            override_entry(
                &[leaf_key],
                &[("textDecorationFillPaints", color_var_paints(s_local_red))],
            )
        };

        let mut s = SynthDoc::new("stacks_wrap.fig");
        let page = s.page();
        s.var_collection(s_col, "Palette", mode_id, Some("ov-col"))
            .color_var(
                s_local_red,
                s_col,
                mode_id,
                "LocalRed",
                None,
                (1.0, 0.0, 0.0),
            )
            .symbol(s_mid, "Mid", Some("ov-mid"), &[])
            .node(
                Guid(1, 11),
                leaf_kind,
                "Leaf",
                s_mid,
                &[("overrideKey", leaf_key.to_val())],
            )
            .symbol(s_outer, "Outer", Some("ov-outer"), &[])
            .instance_overrides(Guid(1, 21), s_outer, "MidSlot", s_mid, vec![ov_entry], &[])
            .instance(s_inst, page, "UseOuter", s_outer, &[]);
        let kiwi = encode_subset_kiwi(&s.build(), &[s_inst], 1, "ov").unwrap();

        let (d_col, d_mid, d_outer) = (Guid(5, 1), Guid(5, 10), Guid(5, 20));
        let mut d = SynthDoc::new("stacks_wrap.fig");
        d.var_collection(d_col, "Palette", mode_id, Some("ov-col"))
            .symbol(d_mid, "Mid", Some("ov-mid"), &[])
            .node(
                Guid(5, 11),
                leaf_kind,
                "Leaf",
                d_mid,
                &[("overrideKey", leaf_key.to_val())],
            )
            .symbol(d_outer, "Outer", Some("ov-outer"), &[])
            .instance(Guid(5, 21), d_outer, "MidSlot", d_mid, &[]);
        let mut dst = d.build();

        let pasted = paste_kiwi(&mut dst, &kiwi, page);
        let pasted_outer = symbol_of(&dst, pasted[0]);
        assert_ne!(
            pasted_outer, d_outer,
            "use_vector_table={use_vector_table}: nested symbolOverrides with unreused colorVar must demote outer master"
        );
        let pasted_mid_inst = dst.children(pasted_outer)[0];
        let ovs = dst
            .node(pasted_mid_inst)
            .unwrap()
            .data
            .path(&["symbolData", "symbolOverrides"])
            .unwrap()
            .items();
        assert_eq!(ovs.len(), 1);
        let color_var = if use_vector_table {
            ovs[0]
                .path(&["vectorData", "styleOverrideTable"])
                .unwrap()
                .items()[0]
                .get("fillPaints")
                .unwrap()
                .items()[0]
                .get("colorVar")
                .unwrap()
        } else {
            ovs[0].get("textDecorationFillPaints").unwrap().items()[0]
                .get("colorVar")
                .unwrap()
        };
        assert_eq!(
            resolve_color_rgb(&dst, color_var, mode_id),
            (Some(1.0), Some(0.0))
        );
    }
}

#[test]
fn non_swap_component_prop_assignments_control_master_reuse() {
    // (a) Direct nested INSTANCE with TEXT/BOOL `componentPropAssignments`.
    {
        let (s_inner, s_outer, s_inst) = (Guid(1, 1), Guid(1, 10), Guid(1, 20));
        let (p1_s, p2_s, p3_s) = (Guid(10, 1), Guid(10, 2), Guid(10, 3));
        let add_inner =
            |doc: &mut SynthDoc, sym: Guid, t1: Guid, t2: Guid, p1: Guid, p2: Guid, p3: Guid| {
                doc.symbol(
                    sym,
                    "Inner",
                    Some("ns-inner"),
                    &[(
                        "componentPropDefs",
                        Val::Arr(vec![
                            text_prop_def(p1, "Title", "BaseTitle"),
                            text_prop_def(p2, "Sub", "BaseSub"),
                            bool_prop_def(p3, "ShowSub", true),
                        ]),
                    )],
                )
                .text(
                    t1,
                    sym,
                    "TitleLayer",
                    "BaseTitle",
                    &[("componentPropRefs", text_prop_ref(p1))],
                )
                .text(
                    t2,
                    sym,
                    "SubLayer",
                    "BaseSub",
                    &[(
                        "componentPropRefs",
                        Val::Arr(vec![
                            prop_ref_entry(p2, "TEXT_DATA"),
                            prop_ref_entry(p3, "VISIBLE"),
                        ]),
                    )],
                );
            };

        let mut s = SynthDoc::new("structure.fig");
        let page = s.page();
        add_inner(&mut s, s_inner, Guid(1, 2), Guid(1, 3), p1_s, p2_s, p3_s);
        s.symbol(s_outer, "Outer", Some("ns-outer"), &[])
            .instance(
                Guid(1, 11),
                s_outer,
                "Slot",
                s_inner,
                &[(
                    "componentPropAssignments",
                    Val::Arr(vec![
                        text_prop_assignment(p1_s, "CustomTitle"),
                        bool_prop_assignment(p3_s, false),
                    ]),
                )],
            )
            .instance(s_inst, page, "UseOuter", s_outer, &[]);
        let kiwi = encode_subset_kiwi(&s.build(), &[s_inst], 1, "ns-direct").unwrap();

        let (d_inner, d_extra) = (Guid(5, 1), Guid(5, 4));
        let (p1_d, p2_d, p3_d) = (Guid(50, 1), Guid(50, 2), Guid(50, 3));
        let (d_wrong_id, d_empty, d_swap_kind, d_right) =
            (Guid(5, 10), Guid(5, 20), Guid(5, 30), Guid(5, 40));

        let build_dst = |include_right: bool| {
            let mut d = SynthDoc::new("structure.fig");
            add_inner(&mut d, d_inner, Guid(5, 2), Guid(5, 3), p1_d, p2_d, p3_d);
            d.symbol(d_extra, "Extra", None, &[])
                // Wrong prop defID (`p2_d` instead of `p1_d`).
                .symbol(d_wrong_id, "Outer", Some("ns-outer"), &[])
                .instance(
                    Guid(5, 11),
                    d_wrong_id,
                    "Slot",
                    d_inner,
                    &[(
                        "componentPropAssignments",
                        Val::Arr(vec![
                            text_prop_assignment(p2_d, "CustomTitle"),
                            bool_prop_assignment(p3_d, false),
                        ]),
                    )],
                )
                // Missing assignments altogether.
                .symbol(d_empty, "Outer", Some("ns-outer"), &[])
                .instance(Guid(5, 21), d_empty, "Slot", d_inner, &[])
                // Swap value vs non-swap value on `p1_d`.
                .symbol(d_swap_kind, "Outer", Some("ns-outer"), &[])
                .instance(
                    Guid(5, 31),
                    d_swap_kind,
                    "Slot",
                    d_inner,
                    &[(
                        "componentPropAssignments",
                        Val::Arr(vec![
                            swap_prop_assignment(p1_d, d_extra),
                            bool_prop_assignment(p3_d, false),
                        ]),
                    )],
                );
            if include_right {
                d.symbol(d_right, "Outer", Some("ns-outer"), &[]).instance(
                    Guid(5, 41),
                    d_right,
                    "Slot",
                    d_inner,
                    &[(
                        "componentPropAssignments",
                        Val::Arr(vec![
                            text_prop_assignment(p1_d, "CustomTitle"),
                            bool_prop_assignment(p3_d, false),
                        ]),
                    )],
                );
            }
            d.build()
        };

        let mut dst_bad = build_dst(false);
        let pasted = paste_kiwi(&mut dst_bad, &kiwi, page);
        let pasted_outer = symbol_of(&dst_bad, pasted[0]);
        assert_ne!(
            pasted_outer, d_wrong_id,
            "wrong non-swap defID must not reuse"
        );
        assert_ne!(
            pasted_outer, d_empty,
            "missing non-swap assignments must not reuse"
        );
        assert_ne!(
            pasted_outer, d_swap_kind,
            "swap-vs-non-swap mismatch must not reuse"
        );
        assert_eq!(
            resolved_texts(&dst_bad, pasted[0]),
            vec!["CustomTitle", "BaseSub"]
        );

        let mut dst_right = build_dst(true);
        let pasted = paste_kiwi(&mut dst_right, &kiwi, page);
        assert_eq!(
            symbol_of(&dst_right, pasted[0]),
            d_right,
            "master with matching mapped non-swap defIDs must be reused"
        );
    }

    // (b) Nested `symbolOverrides` carrying non-swap TEXT `componentPropAssignments`.
    {
        let (s_leaf, s_mid, s_outer, s_inst) = (Guid(1, 1), Guid(1, 10), Guid(1, 20), Guid(1, 30));
        let leaf_slot_key = Guid(88, 1);
        let (p1_s, p2_s) = (Guid(11, 1), Guid(11, 2));
        let add_leaf_and_mid = |doc: &mut SynthDoc,
                                leaf: Guid,
                                t1: Guid,
                                t2: Guid,
                                mid: Guid,
                                slot: Guid,
                                p1: Guid,
                                p2: Guid| {
            doc.symbol(
                leaf,
                "Leaf",
                Some("ns-ov-leaf"),
                &[(
                    "componentPropDefs",
                    Val::Arr(vec![
                        text_prop_def(p1, "Badge", "DefaultBadge"),
                        text_prop_def(p2, "Hint", "DefaultHint"),
                    ]),
                )],
            )
            .text(
                t1,
                leaf,
                "BadgeText",
                "DefaultBadge",
                &[("componentPropRefs", text_prop_ref(p1))],
            )
            .text(
                t2,
                leaf,
                "HintText",
                "DefaultHint",
                &[("componentPropRefs", text_prop_ref(p2))],
            )
            .symbol(mid, "Mid", Some("ns-ov-mid"), &[])
            .instance(
                slot,
                mid,
                "LeafSlot",
                leaf,
                &[("overrideKey", leaf_slot_key.to_val())],
            );
        };

        let mut s = SynthDoc::new("structure.fig");
        let page = s.page();
        add_leaf_and_mid(
            &mut s,
            s_leaf,
            Guid(1, 2),
            Guid(1, 3),
            s_mid,
            Guid(1, 11),
            p1_s,
            p2_s,
        );
        s.symbol(s_outer, "Outer", Some("ns-ov-outer"), &[])
            .instance_overrides(
                Guid(1, 21),
                s_outer,
                "MidSlot",
                s_mid,
                vec![prop_assign_override(
                    &[leaf_slot_key],
                    vec![text_prop_assignment(p1_s, "Urgent")],
                )],
                &[],
            )
            .instance(s_inst, page, "UseOuter", s_outer, &[]);
        let kiwi = encode_subset_kiwi(&s.build(), &[s_inst], 1, "ns-ov").unwrap();

        let (d_leaf, d_mid) = (Guid(5, 1), Guid(5, 10));
        let (p1_d, p2_d) = (Guid(51, 1), Guid(51, 2));
        let (d_empty, d_wrong, d_right) = (Guid(5, 20), Guid(5, 30), Guid(5, 40));

        let build_dst = |include_right: bool| {
            let mut d = SynthDoc::new("structure.fig");
            add_leaf_and_mid(
                &mut d,
                d_leaf,
                Guid(5, 2),
                Guid(5, 3),
                d_mid,
                Guid(5, 11),
                p1_d,
                p2_d,
            );
            d.symbol(d_empty, "Outer", Some("ns-ov-outer"), &[])
                .instance(Guid(5, 21), d_empty, "MidSlot", d_mid, &[])
                .symbol(d_wrong, "Outer", Some("ns-ov-outer"), &[])
                .instance_overrides(
                    Guid(5, 31),
                    d_wrong,
                    "MidSlot",
                    d_mid,
                    vec![prop_assign_override(
                        &[leaf_slot_key],
                        vec![text_prop_assignment(p2_d, "Urgent")],
                    )],
                    &[],
                );
            if include_right {
                d.symbol(d_right, "Outer", Some("ns-ov-outer"), &[])
                    .instance_overrides(
                        Guid(5, 41),
                        d_right,
                        "MidSlot",
                        d_mid,
                        vec![prop_assign_override(
                            &[leaf_slot_key],
                            vec![text_prop_assignment(p1_d, "Urgent")],
                        )],
                        &[],
                    );
            }
            d.build()
        };

        let mut dst_bad = build_dst(false);
        let pasted = paste_kiwi(&mut dst_bad, &kiwi, page);
        let pasted_outer = symbol_of(&dst_bad, pasted[0]);
        assert_ne!(
            pasted_outer, d_empty,
            "missing nested override must not reuse"
        );
        assert_ne!(pasted_outer, d_wrong, "wrong nested defID must not reuse");
        assert_eq!(
            resolved_texts(&dst_bad, pasted[0]),
            vec!["Urgent", "DefaultHint"]
        );

        let mut dst_right = build_dst(true);
        let pasted = paste_kiwi(&mut dst_right, &kiwi, page);
        assert_eq!(
            symbol_of(&dst_right, pasted[0]),
            d_right,
            "matching nested symbolOverrides TEXT assignment must be reused"
        );
    }
}

#[test]
fn materialized_prop_defs_backfill_type_name_and_strip_dangling_parent() {
    let (mut src_doc, src_page, mut src_hist) = open_doc("structure.fig");
    let state_group = create_shape(
        &mut src_doc,
        &mut src_hist,
        "FRAME",
        src_page,
        [0.0, 0.0, 120.0, 80.0],
    );
    let variant = create_shape(
        &mut src_doc,
        &mut src_hist,
        "FRAME",
        state_group,
        [0.0, 0.0, 100.0, 60.0],
    );
    let title_layer = create_text(&mut src_doc, &mut src_hist, variant, "FallbackTitle");
    let subtitle_layer = create_text(&mut src_doc, &mut src_hist, variant, "FallbackSub");
    run_ops(
        &mut src_doc,
        &mut src_hist,
        &[EditOp::CreateComponent { frame: variant }],
    );

    let (parent_title, child_title) = (Guid(994, 1), Guid(994, 2));
    let (parent_sub, child_sub) = (Guid(994, 3), Guid(994, 4));
    let mut wire = Txn::new("wire state group prop defs inherited without type/name");
    wire.set_field(state_group, "isStateGroup", Val::Bool(true));
    wire.set_field(
        state_group,
        "componentPropDefs",
        Val::Arr(vec![
            text_prop_def(parent_title, "Title#994:1", "DefaultTitle"),
            // Valueless ancestor def: no initialValue and no varValue.
            Val::Obj(Obj::from([
                ("id", parent_sub.to_val()),
                ("name", Val::Str("Subtitle#994:3".into())),
                ("type", Val::Enum(intern("TEXT"))),
            ])),
        ]),
    );
    wire.set_field(
        variant,
        "componentPropDefs",
        Val::Arr(vec![
            inherited_prop_def(child_title, None, None, parent_title),
            inherited_prop_def(child_sub, None, None, parent_sub),
        ]),
    );
    wire.set_field(title_layer, "componentPropRefs", text_prop_ref(child_title));
    wire.set_field(
        subtitle_layer,
        "componentPropRefs",
        text_prop_ref(child_sub),
    );
    src_doc.apply_txn(&wire).unwrap();

    // Copy ONLY the variant `SYMBOL` so `encode_subset` cannot export enclosing `state_group`
    // and must materialize both inherited prop defs.
    let html = encode_clipboard_html(&src_doc, &[variant], 1, None, None).unwrap();
    let (mut dst_doc, dst_page, mut dst_hist) = open_doc("structure.fig");
    let (pasted, _) =
        execute_paste_html(&mut dst_doc, &mut dst_hist, &html, dst_page, (0.0, 0.0)).unwrap();
    let pasted_variant = pasted[0];

    let defs = dst_doc
        .node(pasted_variant)
        .unwrap()
        .data
        .get("componentPropDefs")
        .unwrap()
        .items();
    assert_eq!(defs.len(), 2);
    for def in defs {
        assert!(
            def.get("parentPropDefId").is_none(),
            "dangling parentPropDefId must be stripped when owner cannot be exported: {def:?}"
        );
        assert_eq!(
            def.text("type"),
            Some("TEXT"),
            "inherited type must be backfilled on materialized prop def: {def:?}"
        );
    }
    let pasted_title_id = defs[0].get("id").and_then(Val::as_guid).unwrap();
    let pasted_sub_id = defs[1].get("id").and_then(Val::as_guid).unwrap();
    assert_eq!(defs[0].text("name"), Some("Title#994:1"));
    assert_eq!(defs[1].text("name"), Some("Subtitle#994:3"));

    let inst = instantiate(
        &mut dst_doc,
        &mut dst_hist,
        pasted_variant,
        dst_page,
        [150.0, 0.0],
    );
    assert_eq!(
        resolved_texts(&dst_doc, inst),
        vec!["DefaultTitle", "FallbackSub"]
    );

    run_ops(
        &mut dst_doc,
        &mut dst_hist,
        &[
            EditOp::SetComponentProp {
                instance: inst,
                prop: pasted_title_id.to_string(),
                val: ComponentPropVal::Text("UpdatedByGuid".into()),
            },
            EditOp::SetComponentProp {
                instance: inst,
                prop: pasted_sub_id.to_string(),
                val: ComponentPropVal::Text("SubByGuid".into()),
            },
        ],
    );
    assert_eq!(
        resolved_texts(&dst_doc, inst),
        vec!["UpdatedByGuid", "SubByGuid"]
    );

    run_ops(
        &mut dst_doc,
        &mut dst_hist,
        &[
            EditOp::SetComponentProp {
                instance: inst,
                prop: "Title".into(),
                val: ComponentPropVal::Text("UpdatedByName".into()),
            },
            EditOp::SetComponentProp {
                instance: inst,
                prop: "Subtitle".into(),
                val: ComponentPropVal::Text("SubByName".into()),
            },
        ],
    );
    assert_eq!(
        resolved_texts(&dst_doc, inst),
        vec!["UpdatedByName", "SubByName"]
    );
}
