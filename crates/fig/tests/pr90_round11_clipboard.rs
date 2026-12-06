//! Round-11 PR #90 clipboard regressions covering all 8 root causes:
//! 1. `select_reused_dependencies` / `map_dep_guid` tracks visible scene nodes in `src_doc`.
//! 2. Master-scoped `guidPath` remapping on paste (no flat `override_keys` collisions) and
//!    injective `used_d_nodes` in `select_reused_dependencies::pick_next`.
//! 3. Global cross-dependency `parentPropDefId` / child `bindings()` verification and
//!    non-symbol (style/variable/collection) dependency checks before reuse.
//! 4. `encode_subset` exports `parentPropDefId` owner nodes (or materializes non-component
//!    owner defaults) and their transitive `initialValue` swap targets.
//! 5. `encode_subset` deduplicates nested `internal_roots` with `outermost_roots` and does
//!    not promote `dep_root` to an ancestor enclosing a selected root.
//! 6. `paste_kiwi_into` strips explicit `overrideKey` when pasting into an existing `SYMBOL`
//!    (outside nested copied `SYMBOL` descendants).
//! 7. `duplicate_subtree_in_doc` resolves enclosing `SYMBOL` `OVERRIDDEN_SYMBOL_ID` defaults
//!    (with chain provenance) when remapping a nested `INSTANCE`'s `symbolOverrides`.
//! 8. `decode_clipboard_html` prefers `data-buffer`/`data-metadata` attributes over display
//!    text, and `has_clipboard_envelope` decodes `&#47;` entities while rejecting plain text
//!    quoting markers without a valid Figma buffer payload.

use std::collections::HashSet;
use std::path::PathBuf;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use figstudio_fig::clipboard::{
    FigMeta, decode_clipboard_html, encode_clipboard_html, encode_subset_kiwi,
    has_clipboard_envelope, paste_kiwi_into,
};
use figstudio_fig::edit::instances::ComponentPropVal;
use figstudio_fig::edit::{EditOp, History, Txn, execute_edit_ops, execute_paste_html};
use figstudio_fig::resolve::{InstancePath, resolve_instance, resolve_path};
use figstudio_fig::tokens::{Tokens, Value};
use figstudio_fig::{Document, Guid, Node, Obj, Val, intern};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn open_doc(name: &str) -> (Document, Guid, History) {
    let doc = Document::open(fixture(name)).unwrap();
    let page = doc.pages[0];
    (doc, page, History::new(64))
}

fn run_ops(doc: &mut Document, history: &mut History, ops: &[EditOp]) -> Vec<Guid> {
    let (report, _) = execute_edit_ops(doc, history, ops, Some("test"), None, false).unwrap();
    assert!(report.applied);
    report.created_ids
}

fn create_shape(
    doc: &mut Document,
    history: &mut History,
    kind: &str,
    parent: Guid,
    rect: [f64; 4],
) -> Guid {
    run_ops(
        doc,
        history,
        &[EditOp::CreateShape {
            id: None,
            kind: kind.into(),
            parent,
            name: None,
            x: rect[0],
            y: rect[1],
            width: rect[2],
            height: rect[3],
            fill_hex: Some("#ffffff".into()),
            corner_radius: 0.0,
            count: None,
            star_inner_scale: None,
        }],
    )[0]
}

fn create_text(doc: &mut Document, history: &mut History, parent: Guid, chars: &str) -> Guid {
    run_ops(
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
    )[0]
}

fn node_val(
    id: Guid,
    kind: &str,
    name: &str,
    parent: Option<(Guid, &str)>,
    extra: &[(&str, Val)],
) -> Val {
    let mut obj = Obj::new();
    obj.insert("guid", id.to_val());
    obj.insert("type", Val::Enum(intern(kind)));
    obj.insert("name", Val::Str(name.into()));
    obj.insert("phase", Val::Enum(intern("CREATED")));
    obj.insert("visible", Val::Bool(true));
    if let Some((p, pos)) = parent {
        obj.insert(
            "parentIndex",
            Val::Obj(Obj::from([
                ("guid", p.to_val()),
                ("position", Val::Str(pos.into())),
            ])),
        );
    }
    for (k, v) in extra {
        obj.insert(k, v.clone());
    }
    Val::Obj(obj)
}

fn text_data(s: &str) -> Val {
    Val::Obj(Obj::from([("characters", Val::Str(s.into()))]))
}

fn guid_path(guids: &[Guid]) -> Val {
    Val::Obj(Obj::from([(
        "guids",
        Val::Arr(guids.iter().map(|g| g.to_val()).collect()),
    )]))
}

fn swap_prop_def(def_id: Guid, name: &str, default_sym: Guid) -> Val {
    Val::Obj(Obj::from([
        ("id", def_id.to_val()),
        ("name", Val::Str(name.into())),
        ("type", Val::Enum(intern("INSTANCE_SWAP"))),
        (
            "initialValue",
            Val::Obj(Obj::from([("guidValue", default_sym.to_val())])),
        ),
    ]))
}

fn inherited_prop_def(def_id: Guid, name: &str, parent_def_id: Guid) -> Val {
    Val::Obj(Obj::from([
        ("id", def_id.to_val()),
        ("name", Val::Str(name.into())),
        ("type", Val::Enum(intern("INSTANCE_SWAP"))),
        ("parentPropDefId", parent_def_id.to_val()),
    ]))
}

fn swap_prop_ref(def_id: Guid) -> Val {
    Val::Arr(vec![Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        (
            "componentPropNodeField",
            Val::Enum(intern("OVERRIDDEN_SYMBOL_ID")),
        ),
    ]))])
}

fn symbol_of(doc: &Document, instance: Guid) -> Guid {
    doc.node(instance)
        .unwrap()
        .data
        .path(&["symbolData", "symbolID"])
        .and_then(Val::as_guid)
        .unwrap()
}

fn resolved_texts(doc: &Document, instance: Guid) -> Vec<String> {
    let walk = resolve_instance(doc, instance).unwrap();
    walk.nodes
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

fn override_paths(doc: &Document, instance: Guid, field: &[&str]) -> Vec<Vec<Guid>> {
    doc.node(instance)
        .unwrap()
        .data
        .path(field)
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
        .collect()
}

fn solid_color_val(r: f64, g: f64, b: f64) -> Val {
    Val::Obj(Obj::from([
        ("r", Val::Float(r)),
        ("g", Val::Float(g)),
        ("b", Val::Float(b)),
        ("a", Val::Float(1.0)),
    ]))
}

// ---------------------------------------------------------------------------
// Item 1: visible scene nodes in `src_doc` must participate in dep reuse check
// ---------------------------------------------------------------------------

#[test]
fn item1_copy_visible_inner_sym_and_outer_inst_demotes_outer_master_and_preserves_override() {
    let (mut doc, page, mut history) = open_doc("structure.fig");

    let inner_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 60.0, 40.0],
    );
    let inner_label = create_text(&mut doc, &mut history, inner_sym, "BaseLabel");
    let outer_sym = create_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        [80.0, 0.0, 100.0, 60.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::CreateComponent { frame: inner_sym },
            EditOp::CreateComponent { frame: outer_sym },
        ],
    );
    let slot = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: inner_sym,
            parent: outer_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];

    let mut keys = Txn::new("assign keys");
    keys.set_field(inner_sym, "key", Val::Str("item1-inner-key".into()));
    keys.set_field(outer_sym, "key", Val::Str("item1-outer-key".into()));
    keys.set_field(slot, "name", Val::Str("Slot".into()));
    doc.apply_txn(&keys).unwrap();

    let outer_inst = run_ops(
        &mut doc,
        &mut history,
        &[EditOp::InstantiateComponent {
            symbol: outer_sym,
            parent: page,
            x: 200.0,
            y: 0.0,
        }],
    )[0];
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetInstanceOverride {
            instance: outer_inst,
            override_path: vec![slot, inner_label],
            characters: Some("CustomLabel".into()),
            visible: None,
            fill_hex: None,
            opacity: None,
        }],
    );
    assert_eq!(resolved_texts(&doc, outer_inst), vec!["CustomLabel"]);

    // Copy `[inner_sym, outer_inst]`: `inner_sym` is on the visible canvas, `outer_sym` is on
    // the internal canvas. Pasting back into the SAME doc must NOT reuse `outer_sym` pointing at
    // the original `inner_sym` while `inner_sym` is freshly copied.
    let html = encode_clipboard_html(&doc, &[inner_sym, outer_inst], 1, None, None).unwrap();
    let (pasted, _) =
        execute_paste_html(&mut doc, &mut history, &html, page, (0.0, 120.0)).unwrap();
    assert_eq!(pasted.len(), 2);
    let pasted_inner = pasted[0];
    let pasted_outer_inst = pasted[1];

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

// ---------------------------------------------------------------------------
// Item 2: master-scoped guidPath remapping + injective `used_d_nodes`
// ---------------------------------------------------------------------------

#[test]
fn item2_master_scoped_guid_path_remapping_avoids_cross_master_override_key_collisions() {
    let doc_id = Guid(0, 0);
    let page_id = Guid(0, 1);

    // ---- (a) Reused unkeyed child `1:10` collides with copied master's explicit overrideKey `1:10` ----
    let (s_m1, s_c1, s_i1) = (Guid(1, 1), Guid(1, 10), Guid(1, 20));
    let (s_m2, s_c2, s_i2) = (Guid(1, 2), Guid(1, 30), Guid(1, 40));

    let mut src = Document::open(fixture("structure.fig")).unwrap();
    let src_nodes: Vec<Node> = [
        node_val(doc_id, "DOCUMENT", "Document", None, &[]),
        node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
        node_val(
            s_m1,
            "SYMBOL",
            "ReusedMaster",
            Some((page_id, "!")),
            &[("key", Val::Str("collide-m1".into()))],
        ),
        node_val(
            s_c1,
            "TEXT",
            "Label",
            Some((s_m1, "!")),
            &[("textData", text_data("Base1"))],
        ),
        node_val(s_m2, "SYMBOL", "CopiedMaster", Some((page_id, "\"")), &[]),
        node_val(
            s_c2,
            "TEXT",
            "Label",
            Some((s_m2, "!")),
            &[
                ("overrideKey", s_c1.to_val()), // collides with s_c1's node ID!
                ("textData", text_data("Base2")),
            ],
        ),
        node_val(
            s_i1,
            "INSTANCE",
            "Use1",
            Some((page_id, "#")),
            &[(
                "symbolData",
                Val::Obj(Obj::from([
                    ("symbolID", s_m1.to_val()),
                    (
                        "symbolOverrides",
                        Val::Arr(vec![Val::Obj(Obj::from([
                            ("guidPath", guid_path(&[s_c1])),
                            ("textData", text_data("FromReused")),
                        ]))]),
                    ),
                ])),
            )],
        ),
        node_val(
            s_i2,
            "INSTANCE",
            "Use2",
            Some((page_id, "$")),
            &[(
                "symbolData",
                Val::Obj(Obj::from([
                    ("symbolID", s_m2.to_val()),
                    (
                        "symbolOverrides",
                        Val::Arr(vec![Val::Obj(Obj::from([
                            ("guidPath", guid_path(&[s_c1])),
                            ("textData", text_data("FromCopied")),
                        ]))]),
                    ),
                ])),
            )],
        ),
    ]
    .into_iter()
    .map(|v| Node::from_data(v).unwrap())
    .collect();
    src.set_nodes(src_nodes).unwrap();

    let kiwi = encode_subset_kiwi(&src, &[s_i1, s_i2], 1, "collide-a").unwrap();

    let (d_m1, d_c1) = (Guid(5, 1), Guid(5, 20));
    let mut dst = Document::open(fixture("structure.fig")).unwrap();
    let dst_nodes: Vec<Node> = [
        node_val(doc_id, "DOCUMENT", "Document", None, &[]),
        node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
        node_val(
            d_m1,
            "SYMBOL",
            "ReusedMaster",
            Some((page_id, "!")),
            &[("key", Val::Str("collide-m1".into()))],
        ),
        node_val(
            d_c1,
            "TEXT",
            "Label",
            Some((d_m1, "!")),
            &[("textData", text_data("Base1"))],
        ),
    ]
    .into_iter()
    .map(|v| Node::from_data(v).unwrap())
    .collect();
    dst.set_nodes(dst_nodes).unwrap();

    let (txn, pasted) = paste_kiwi_into(&dst, &kiwi, page_id, (0.0, 0.0)).unwrap();
    History::new(4).execute(&mut dst, txn).unwrap();
    assert_eq!(symbol_of(&dst, pasted[0]), d_m1);
    assert_eq!(
        override_paths(&dst, pasted[0], &["symbolData", "symbolOverrides"]),
        vec![vec![d_c1]],
        "reused master's unkeyed child must remap to d_c1 despite colliding explicit overrideKey on another copied master"
    );
    assert_eq!(
        override_paths(&dst, pasted[1], &["symbolData", "symbolOverrides"]),
        vec![vec![s_c1]],
        "copied master's explicit overrideKey must stay intact"
    );
    assert_eq!(resolved_texts(&dst, pasted[0]), vec!["FromReused"]);
    assert_eq!(resolved_texts(&dst, pasted[1]), vec!["FromCopied"]);
}

#[test]
fn item2_master_scoped_guid_path_remapping_handles_two_reused_masters_with_colliding_keys() {
    let doc_id = Guid(0, 0);
    let page_id = Guid(0, 1);

    // Two reused masters where one pairs self-keyed `1:10` -> unkeyed `5:20` and another keeps `1:10` -> `1:10`.
    let shared_k = Guid(1, 10);
    let (s_m1, s_c1, s_i1) = (Guid(1, 1), shared_k, Guid(1, 20));
    let (s_m2, s_c2, s_i2) = (Guid(1, 2), Guid(1, 30), Guid(1, 40));

    let mut src = Document::open(fixture("structure.fig")).unwrap();
    let src_nodes: Vec<Node> = [
        node_val(doc_id, "DOCUMENT", "Document", None, &[]),
        node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
        node_val(
            s_m1,
            "SYMBOL",
            "ReusedOne",
            Some((page_id, "!")),
            &[("key", Val::Str("two-reused-1".into()))],
        ),
        node_val(
            s_c1,
            "TEXT",
            "Label",
            Some((s_m1, "!")),
            &[
                ("overrideKey", shared_k.to_val()),
                ("textData", text_data("One")),
            ],
        ),
        node_val(
            s_m2,
            "SYMBOL",
            "ReusedTwo",
            Some((page_id, "\"")),
            &[("key", Val::Str("two-reused-2".into()))],
        ),
        node_val(
            s_c2,
            "TEXT",
            "Label",
            Some((s_m2, "!")),
            &[
                ("overrideKey", shared_k.to_val()),
                ("textData", text_data("Two")),
            ],
        ),
        node_val(
            s_i1,
            "INSTANCE",
            "Use1",
            Some((page_id, "#")),
            &[(
                "symbolData",
                Val::Obj(Obj::from([
                    ("symbolID", s_m1.to_val()),
                    (
                        "symbolOverrides",
                        Val::Arr(vec![Val::Obj(Obj::from([
                            ("guidPath", guid_path(&[shared_k])),
                            ("textData", text_data("OverrideOne")),
                        ]))]),
                    ),
                ])),
            )],
        ),
        node_val(
            s_i2,
            "INSTANCE",
            "Use2",
            Some((page_id, "$")),
            &[(
                "symbolData",
                Val::Obj(Obj::from([
                    ("symbolID", s_m2.to_val()),
                    (
                        "symbolOverrides",
                        Val::Arr(vec![Val::Obj(Obj::from([
                            ("guidPath", guid_path(&[shared_k])),
                            ("textData", text_data("OverrideTwo")),
                        ]))]),
                    ),
                ])),
            )],
        ),
    ]
    .into_iter()
    .map(|v| Node::from_data(v).unwrap())
    .collect();
    src.set_nodes(src_nodes).unwrap();

    let kiwi = encode_subset_kiwi(&src, &[s_i1, s_i2], 1, "collide-b").unwrap();

    let (d_m1, d_c1) = (Guid(5, 1), Guid(5, 20));
    let (d_m2, d_c2) = (Guid(5, 2), Guid(5, 40));
    let mut dst = Document::open(fixture("structure.fig")).unwrap();
    let dst_nodes: Vec<Node> = [
        node_val(doc_id, "DOCUMENT", "Document", None, &[]),
        node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
        node_val(
            d_m1,
            "SYMBOL",
            "ReusedOne",
            Some((page_id, "!")),
            &[("key", Val::Str("two-reused-1".into()))],
        ),
        // Unkeyed destination child paired by `(kind, name)` with self-keyed `s_c1`.
        node_val(
            d_c1,
            "TEXT",
            "Label",
            Some((d_m1, "!")),
            &[("textData", text_data("One"))],
        ),
        node_val(
            d_m2,
            "SYMBOL",
            "ReusedTwo",
            Some((page_id, "\"")),
            &[("key", Val::Str("two-reused-2".into()))],
        ),
        // Keyed destination child keeping `shared_k`.
        node_val(
            d_c2,
            "TEXT",
            "Label",
            Some((d_m2, "!")),
            &[
                ("overrideKey", shared_k.to_val()),
                ("textData", text_data("Two")),
            ],
        ),
    ]
    .into_iter()
    .map(|v| Node::from_data(v).unwrap())
    .collect();
    dst.set_nodes(dst_nodes).unwrap();

    let (txn, pasted) = paste_kiwi_into(&dst, &kiwi, page_id, (0.0, 0.0)).unwrap();
    History::new(4).execute(&mut dst, txn).unwrap();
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

#[test]
fn item2_distinct_dep_roots_sharing_key_without_prop_defs_do_not_collapse_onto_one_destination() {
    let doc_id = Guid(0, 0);
    let page_id = Guid(0, 1);

    let (s_m1, s_t1, s_i1) = (Guid(1, 1), Guid(1, 2), Guid(1, 3));
    let (s_m2, s_t2, s_i2) = (Guid(1, 10), Guid(1, 11), Guid(1, 12));

    let mut src = Document::open(fixture("structure.fig")).unwrap();
    let src_nodes: Vec<Node> = [
        node_val(doc_id, "DOCUMENT", "Document", None, &[]),
        node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
        node_val(
            s_m1,
            "SYMBOL",
            "Card",
            Some((page_id, "!")),
            &[("key", Val::Str("same-key-no-props".into()))],
        ),
        node_val(
            s_t1,
            "TEXT",
            "Label",
            Some((s_m1, "!")),
            &[("textData", text_data("Alpha"))],
        ),
        node_val(
            s_m2,
            "SYMBOL",
            "Card",
            Some((page_id, "\"")),
            &[("key", Val::Str("same-key-no-props".into()))],
        ),
        node_val(
            s_t2,
            "TEXT",
            "Label",
            Some((s_m2, "!")),
            &[("textData", text_data("Beta"))],
        ),
        node_val(
            s_i1,
            "INSTANCE",
            "UseA",
            Some((page_id, "#")),
            &[(
                "symbolData",
                Val::Obj(Obj::from([("symbolID", s_m1.to_val())])),
            )],
        ),
        node_val(
            s_i2,
            "INSTANCE",
            "UseB",
            Some((page_id, "$")),
            &[(
                "symbolData",
                Val::Obj(Obj::from([("symbolID", s_m2.to_val())])),
            )],
        ),
    ]
    .into_iter()
    .map(|v| Node::from_data(v).unwrap())
    .collect();
    src.set_nodes(src_nodes).unwrap();

    let kiwi = encode_subset_kiwi(&src, &[s_i1, s_i2], 1, "injective").unwrap();

    let (d_m, d_t) = (Guid(5, 1), Guid(5, 2));
    let mut dst = Document::open(fixture("structure.fig")).unwrap();
    let dst_nodes: Vec<Node> = [
        node_val(doc_id, "DOCUMENT", "Document", None, &[]),
        node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
        node_val(
            d_m,
            "SYMBOL",
            "Card",
            Some((page_id, "!")),
            &[("key", Val::Str("same-key-no-props".into()))],
        ),
        node_val(
            d_t,
            "TEXT",
            "Label",
            Some((d_m, "!")),
            &[("textData", text_data("Alpha"))],
        ),
    ]
    .into_iter()
    .map(|v| Node::from_data(v).unwrap())
    .collect();
    dst.set_nodes(dst_nodes).unwrap();

    let (txn, pasted) = paste_kiwi_into(&dst, &kiwi, page_id, (0.0, 0.0)).unwrap();
    History::new(4).execute(&mut dst, txn).unwrap();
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
// Item 3: cross-dep parentPropDefId / bindings + non-symbol style/var/collection deps
// ---------------------------------------------------------------------------

#[test]
fn item3_cross_dep_parent_prop_def_demotes_when_owner_demoted_and_reuses_across_different_ids() {
    let doc_id = Guid(0, 0);
    let page_id = Guid(0, 1);

    let (s_fb, s_fb_t) = (Guid(1, 1), Guid(1, 2));
    let (s_new, s_new_t) = (Guid(1, 3), Guid(1, 4));
    let (s_owner, s_owner_extra1, s_owner_extra2) = (Guid(1, 10), Guid(1, 11), Guid(1, 12));
    let (s_child, s_slot, s_inst) = (Guid(1, 20), Guid(1, 21), Guid(1, 30));
    let (s_pdef, s_cdef) = (Guid(10, 1), Guid(10, 2));

    let mut src = Document::open(fixture("structure.fig")).unwrap();
    let src_nodes: Vec<Node> = [
        node_val(doc_id, "DOCUMENT", "Document", None, &[]),
        node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
        node_val(
            s_fb,
            "SYMBOL",
            "Fallback",
            Some((page_id, "!")),
            &[("key", Val::Str("pdef-fb".into()))],
        ),
        node_val(
            s_fb_t,
            "TEXT",
            "T",
            Some((s_fb, "!")),
            &[("textData", text_data("Fallback"))],
        ),
        node_val(
            s_new,
            "SYMBOL",
            "IconNew",
            Some((page_id, "\"")),
            &[("key", Val::Str("pdef-icon-new".into()))],
        ),
        node_val(
            s_new_t,
            "TEXT",
            "T",
            Some((s_new, "!")),
            &[("textData", text_data("NewIcon"))],
        ),
        node_val(
            s_owner,
            "SYMBOL",
            "Owner",
            Some((page_id, "#")),
            &[
                ("key", Val::Str("pdef-owner".into())),
                (
                    "componentPropDefs",
                    Val::Arr(vec![swap_prop_def(s_pdef, "Icon", s_new)]),
                ),
            ],
        ),
        node_val(s_owner_extra1, "RECTANGLE", "R1", Some((s_owner, "!")), &[]),
        node_val(
            s_owner_extra2,
            "RECTANGLE",
            "R2",
            Some((s_owner, "\"")),
            &[],
        ),
        node_val(
            s_child,
            "SYMBOL",
            "Child",
            Some((page_id, "$")),
            &[
                ("key", Val::Str("pdef-child".into())),
                (
                    "componentPropDefs",
                    Val::Arr(vec![inherited_prop_def(s_cdef, "Icon", s_pdef)]),
                ),
            ],
        ),
        node_val(
            s_slot,
            "INSTANCE",
            "Slot",
            Some((s_child, "!")),
            &[
                (
                    "symbolData",
                    Val::Obj(Obj::from([("symbolID", s_fb.to_val())])),
                ),
                ("componentPropRefs", swap_prop_ref(s_cdef)),
            ],
        ),
        node_val(
            s_inst,
            "INSTANCE",
            "Use",
            Some((page_id, "%")),
            &[(
                "symbolData",
                Val::Obj(Obj::from([("symbolID", s_child.to_val())])),
            )],
        ),
    ]
    .into_iter()
    .map(|v| Node::from_data(v).unwrap())
    .collect();
    src.set_nodes(src_nodes).unwrap();

    // Note: this also exercises Item 4 (exporting `s_owner` via `parentPropDefId`).
    let kiwi = encode_subset_kiwi(&src, &[s_inst], 1, "pdef-reuse").unwrap();

    // (a) Destination has an INCOMPATIBLE `d_owner` (1 child instead of 2) that happens to use the
    // SAME prop def ID `s_pdef` (pointing to `d_old`), and a structurally matching `d_child` with
    // `parentPropDefId = s_pdef`. `d_child` MUST be demoted rather than reused with stale parentPropDefId!
    {
        let (d_fb, d_fb_t) = (Guid(5, 1), Guid(5, 2));
        let (d_old, d_old_t) = (Guid(5, 3), Guid(5, 4));
        let (d_owner, d_owner_only) = (Guid(5, 10), Guid(5, 11));
        let (d_child, d_slot) = (Guid(5, 20), Guid(5, 21));

        let mut dst = Document::open(fixture("structure.fig")).unwrap();
        let dst_nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            node_val(
                d_fb,
                "SYMBOL",
                "Fallback",
                Some((page_id, "!")),
                &[("key", Val::Str("pdef-fb".into()))],
            ),
            node_val(
                d_fb_t,
                "TEXT",
                "T",
                Some((d_fb, "!")),
                &[("textData", text_data("Fallback"))],
            ),
            node_val(
                d_old,
                "SYMBOL",
                "IconOld",
                Some((page_id, "\"")),
                &[("key", Val::Str("pdef-icon-old".into()))],
            ),
            node_val(
                d_old_t,
                "TEXT",
                "T",
                Some((d_old, "!")),
                &[("textData", text_data("OldIcon"))],
            ),
            node_val(
                d_owner,
                "SYMBOL",
                "Owner",
                Some((page_id, "#")),
                &[
                    ("key", Val::Str("pdef-owner".into())),
                    (
                        "componentPropDefs",
                        Val::Arr(vec![swap_prop_def(s_pdef, "Icon", d_old)]),
                    ),
                ],
            ),
            node_val(d_owner_only, "RECTANGLE", "R1", Some((d_owner, "!")), &[]),
            node_val(
                d_child,
                "SYMBOL",
                "Child",
                Some((page_id, "$")),
                &[
                    ("key", Val::Str("pdef-child".into())),
                    (
                        "componentPropDefs",
                        Val::Arr(vec![inherited_prop_def(s_cdef, "Icon", s_pdef)]),
                    ),
                ],
            ),
            node_val(
                d_slot,
                "INSTANCE",
                "Slot",
                Some((d_child, "!")),
                &[
                    (
                        "symbolData",
                        Val::Obj(Obj::from([("symbolID", d_fb.to_val())])),
                    ),
                    ("componentPropRefs", swap_prop_ref(s_cdef)),
                ],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        dst.set_nodes(dst_nodes).unwrap();

        let (txn, pasted) = paste_kiwi_into(&dst, &kiwi, page_id, (0.0, 0.0)).unwrap();
        History::new(4).execute(&mut dst, txn).unwrap();
        assert_ne!(
            symbol_of(&dst, pasted[0]),
            d_child,
            "child master must not be reused when its parentPropDefId owner is demoted"
        );
        assert_eq!(resolved_texts(&dst, pasted[0]), vec!["NewIcon"]);
    }

    // (b) Destination has COMPATIBLE `d_owner` and `d_child` using DIFFERENT prop def IDs (`50:1`,
    // `50:2`): global verification should reuse BOTH `d_owner` and `d_child`!
    {
        let (d_fb, d_fb_t) = (Guid(5, 1), Guid(5, 2));
        let (d_new, d_new_t) = (Guid(5, 3), Guid(5, 4));
        let (d_owner, d_r1, d_r2) = (Guid(5, 10), Guid(5, 11), Guid(5, 12));
        let (d_child, d_slot) = (Guid(5, 20), Guid(5, 21));
        let (d_pdef, d_cdef) = (Guid(50, 1), Guid(50, 2));

        let mut dst = Document::open(fixture("structure.fig")).unwrap();
        let dst_nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            node_val(
                d_fb,
                "SYMBOL",
                "Fallback",
                Some((page_id, "!")),
                &[("key", Val::Str("pdef-fb".into()))],
            ),
            node_val(
                d_fb_t,
                "TEXT",
                "T",
                Some((d_fb, "!")),
                &[("textData", text_data("Fallback"))],
            ),
            node_val(
                d_new,
                "SYMBOL",
                "IconNew",
                Some((page_id, "\"")),
                &[("key", Val::Str("pdef-icon-new".into()))],
            ),
            node_val(
                d_new_t,
                "TEXT",
                "T",
                Some((d_new, "!")),
                &[("textData", text_data("NewIcon"))],
            ),
            node_val(
                d_owner,
                "SYMBOL",
                "Owner",
                Some((page_id, "#")),
                &[
                    ("key", Val::Str("pdef-owner".into())),
                    (
                        "componentPropDefs",
                        Val::Arr(vec![swap_prop_def(d_pdef, "Icon", d_new)]),
                    ),
                ],
            ),
            node_val(d_r1, "RECTANGLE", "R1", Some((d_owner, "!")), &[]),
            node_val(d_r2, "RECTANGLE", "R2", Some((d_owner, "\"")), &[]),
            node_val(
                d_child,
                "SYMBOL",
                "Child",
                Some((page_id, "$")),
                &[
                    ("key", Val::Str("pdef-child".into())),
                    (
                        "componentPropDefs",
                        Val::Arr(vec![inherited_prop_def(d_cdef, "Icon", d_pdef)]),
                    ),
                ],
            ),
            node_val(
                d_slot,
                "INSTANCE",
                "Slot",
                Some((d_child, "!")),
                &[
                    (
                        "symbolData",
                        Val::Obj(Obj::from([("symbolID", d_fb.to_val())])),
                    ),
                    ("componentPropRefs", swap_prop_ref(d_cdef)),
                ],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        dst.set_nodes(dst_nodes).unwrap();

        let (txn, pasted) = paste_kiwi_into(&dst, &kiwi, page_id, (0.0, 0.0)).unwrap();
        History::new(4).execute(&mut dst, txn).unwrap();
        assert_eq!(
            symbol_of(&dst, pasted[0]),
            d_child,
            "compatible cross-dep owner + child with remapped parentPropDefId should be reused"
        );
        assert_eq!(resolved_texts(&dst, pasted[0]), vec!["NewIcon"]);
    }
}

#[test]
fn item3_non_symbol_style_and_variable_dependencies_prevent_stale_master_reuse() {
    let doc_id = Guid(0, 0);
    let page_id = Guid(0, 1);

    // ---- (a) Style reference to an unreused (unkeyed) local style demotes enclosing master ----
    {
        let (s_style, s_sym, s_rect, s_inst) = (Guid(1, 1), Guid(1, 10), Guid(1, 11), Guid(1, 20));
        let mut src = Document::open(fixture("structure.fig")).unwrap();
        let src_nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            node_val(
                s_style,
                "RECTANGLE",
                "RedStyle",
                Some((page_id, "!")),
                &[("styleType", Val::Enum(intern("FILL")))], // unkeyed -> always imported fresh
            ),
            node_val(
                s_sym,
                "SYMBOL",
                "Box",
                Some((page_id, "\"")),
                &[("key", Val::Str("styled-box".into()))],
            ),
            node_val(
                s_rect,
                "RECTANGLE",
                "Bg",
                Some((s_sym, "!")),
                &[
                    (
                        "styleIdForFill",
                        Val::Obj(Obj::from([("guid", s_style.to_val())])),
                    ),
                    ("inheritFillStyleID", s_style.to_val()),
                ],
            ),
            node_val(
                s_inst,
                "INSTANCE",
                "Use",
                Some((page_id, "#")),
                &[(
                    "symbolData",
                    Val::Obj(Obj::from([("symbolID", s_sym.to_val())])),
                )],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        src.set_nodes(src_nodes).unwrap();

        let kiwi = encode_subset_kiwi(&src, &[s_inst], 1, "style-dep").unwrap();

        let (d_style, d_sym, d_rect) = (Guid(5, 1), Guid(5, 10), Guid(5, 11));
        let mut dst = Document::open(fixture("structure.fig")).unwrap();
        let dst_nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            node_val(
                d_style,
                "RECTANGLE",
                "BlueStyle",
                Some((page_id, "!")),
                &[("styleType", Val::Enum(intern("FILL")))],
            ),
            node_val(
                d_sym,
                "SYMBOL",
                "Box",
                Some((page_id, "\"")),
                &[("key", Val::Str("styled-box".into()))],
            ),
            node_val(
                d_rect,
                "RECTANGLE",
                "Bg",
                Some((d_sym, "!")),
                &[
                    (
                        "styleIdForFill",
                        Val::Obj(Obj::from([("guid", d_style.to_val())])),
                    ),
                    ("inheritFillStyleID", d_style.to_val()),
                ],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        dst.set_nodes(dst_nodes).unwrap();

        let (txn, pasted) = paste_kiwi_into(&dst, &kiwi, page_id, (0.0, 0.0)).unwrap();
        History::new(4).execute(&mut dst, txn).unwrap();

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
}

#[test]
fn item3_variable_alias_and_color_var_dependencies_prevent_stale_master_reuse() {
    let doc_id = Guid(0, 0);
    let page_id = Guid(0, 1);

    // Variable alias chain + colorVar + variableSetID.
    {
        let mode_id = Guid(90, 1);
        let (s_col, s_base, s_alias, s_sym, s_rect, s_inst) = (
            Guid(1, 1),
            Guid(1, 2),
            Guid(1, 3),
            Guid(1, 10),
            Guid(1, 11),
            Guid(1, 20),
        );
        let make_col = |id: Guid| {
            node_val(
                id,
                "VARIABLE_SET",
                "Tokens",
                Some((page_id, "!")),
                &[
                    ("key", Val::Str("var-col-key".into())),
                    (
                        "variableSetModes",
                        Val::Arr(vec![Val::Obj(Obj::from([
                            ("id", mode_id.to_val()),
                            ("name", Val::Str("Default".into())),
                            ("sortPosition", Val::Str("!".into())),
                        ]))]),
                    ),
                ],
            )
        };
        let make_color_var = |id: Guid, col: Guid, name: &str, r: f64, b: f64| {
            node_val(
                id,
                "VARIABLE",
                name,
                Some((page_id, "\"")),
                &[
                    (
                        "variableSetID",
                        Val::Obj(Obj::from([("guid", col.to_val())])),
                    ),
                    ("variableResolvedType", Val::Enum(intern("COLOR"))),
                    (
                        "variableDataValues",
                        Val::Obj(Obj::from([(
                            "entries",
                            Val::Arr(vec![Val::Obj(Obj::from([
                                ("modeID", mode_id.to_val()),
                                (
                                    "variableData",
                                    Val::Obj(Obj::from([
                                        ("dataType", Val::Enum(intern("COLOR"))),
                                        ("resolvedDataType", Val::Enum(intern("COLOR"))),
                                        (
                                            "value",
                                            Val::Obj(Obj::from([(
                                                "colorValue",
                                                solid_color_val(r, 0.0, b),
                                            )])),
                                        ),
                                    ])),
                                ),
                            ]))]),
                        )])),
                    ),
                ],
            )
        };
        let make_alias_var = |id: Guid, col: Guid, target: Guid| {
            node_val(
                id,
                "VARIABLE",
                "Brand",
                Some((page_id, "#")),
                &[
                    ("key", Val::Str("brand-var-key".into())),
                    (
                        "variableSetID",
                        Val::Obj(Obj::from([("guid", col.to_val())])),
                    ),
                    ("variableResolvedType", Val::Enum(intern("COLOR"))),
                    (
                        "variableDataValues",
                        Val::Obj(Obj::from([(
                            "entries",
                            Val::Arr(vec![Val::Obj(Obj::from([
                                ("modeID", mode_id.to_val()),
                                (
                                    "variableData",
                                    Val::Obj(Obj::from([
                                        ("dataType", Val::Enum(intern("ALIAS"))),
                                        ("resolvedDataType", Val::Enum(intern("COLOR"))),
                                        (
                                            "value",
                                            Val::Obj(Obj::from([(
                                                "alias",
                                                Val::Obj(Obj::from([("guid", target.to_val())])),
                                            )])),
                                        ),
                                    ])),
                                ),
                            ]))]),
                        )])),
                    ),
                ],
            )
        };
        let make_color_var_paint = |var_id: Guid| {
            Val::Arr(vec![Val::Obj(Obj::from([
                ("type", Val::Enum(intern("SOLID"))),
                ("visible", Val::Bool(true)),
                ("color", solid_color_val(0.5, 0.5, 0.5)),
                (
                    "colorVar",
                    Val::Obj(Obj::from([
                        ("dataType", Val::Enum(intern("ALIAS"))),
                        ("resolvedDataType", Val::Enum(intern("COLOR"))),
                        (
                            "value",
                            Val::Obj(Obj::from([(
                                "alias",
                                Val::Obj(Obj::from([("guid", var_id.to_val())])),
                            )])),
                        ),
                    ])),
                ),
            ]))])
        };

        let mut src = Document::open(fixture("stacks_wrap.fig")).unwrap();
        let src_nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            make_col(s_col),
            make_color_var(s_base, s_col, "RedBase", 1.0, 0.0), // unkeyed -> freshly imported
            make_alias_var(s_alias, s_col, s_base),
            node_val(
                s_sym,
                "SYMBOL",
                "Swatch",
                Some((page_id, "$")),
                &[("key", Val::Str("var-swatch".into()))],
            ),
            node_val(
                s_rect,
                "RECTANGLE",
                "Chip",
                Some((s_sym, "!")),
                &[("fillPaints", make_color_var_paint(s_alias))],
            ),
            node_val(
                s_inst,
                "INSTANCE",
                "Use",
                Some((page_id, "%")),
                &[(
                    "symbolData",
                    Val::Obj(Obj::from([("symbolID", s_sym.to_val())])),
                )],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        src.set_nodes(src_nodes).unwrap();

        let kiwi = encode_subset_kiwi(&src, &[s_inst], 1, "var-dep").unwrap();

        let (d_col, d_base, d_alias, d_sym, d_rect) =
            (Guid(5, 1), Guid(5, 2), Guid(5, 3), Guid(5, 10), Guid(5, 11));
        let mut dst = Document::open(fixture("stacks_wrap.fig")).unwrap();
        let dst_nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            make_col(d_col),
            make_color_var(d_base, d_col, "BlueBase", 0.0, 1.0),
            make_alias_var(d_alias, d_col, d_base),
            node_val(
                d_sym,
                "SYMBOL",
                "Swatch",
                Some((page_id, "$")),
                &[("key", Val::Str("var-swatch".into()))],
            ),
            node_val(
                d_rect,
                "RECTANGLE",
                "Chip",
                Some((d_sym, "!")),
                &[("fillPaints", make_color_var_paint(d_alias))],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        dst.set_nodes(dst_nodes).unwrap();

        let (txn, pasted) = paste_kiwi_into(&dst, &kiwi, page_id, (0.0, 0.0)).unwrap();
        History::new(4).execute(&mut dst, txn).unwrap();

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
        let tokens = Tokens::new(&dst);
        let resolved = tokens.resolve(color_var, Some(mode_id)).unwrap();
        let Value::Color(c) = resolved else {
            panic!("expected resolved COLOR value, got {resolved:?}");
        };
        assert_eq!(c.num("r"), Some(1.0));
        assert_eq!(c.num("b"), Some(0.0));
    }

    // ---- (b) `variableConsumptionMap` mismatch rejects reuse, while matching keyed var reuses ----
    {
        let mode_id = Guid(91, 1);
        let (s_col, s_v1, s_v2, s_sym, s_rect, s_inst) = (
            Guid(1, 1),
            Guid(1, 2),
            Guid(1, 3),
            Guid(1, 10),
            Guid(1, 11),
            Guid(1, 20),
        );
        let make_col = |id: Guid| {
            node_val(
                id,
                "VARIABLE_SET",
                "Metrics",
                Some((page_id, "!")),
                &[
                    ("key", Val::Str("vcm-col-key".into())),
                    (
                        "variableSetModes",
                        Val::Arr(vec![Val::Obj(Obj::from([
                            ("id", mode_id.to_val()),
                            ("name", Val::Str("Default".into())),
                            ("sortPosition", Val::Str("!".into())),
                        ]))]),
                    ),
                ],
            )
        };
        let make_float_var = |id: Guid, col: Guid, key: &str, name: &str, v: f64| {
            node_val(
                id,
                "VARIABLE",
                name,
                Some((page_id, "\"")),
                &[
                    ("key", Val::Str(key.into())),
                    (
                        "variableSetID",
                        Val::Obj(Obj::from([("guid", col.to_val())])),
                    ),
                    ("variableResolvedType", Val::Enum(intern("FLOAT"))),
                    (
                        "variableDataValues",
                        Val::Obj(Obj::from([(
                            "entries",
                            Val::Arr(vec![Val::Obj(Obj::from([
                                ("modeID", mode_id.to_val()),
                                (
                                    "variableData",
                                    Val::Obj(Obj::from([
                                        ("dataType", Val::Enum(intern("FLOAT"))),
                                        ("resolvedDataType", Val::Enum(intern("FLOAT"))),
                                        (
                                            "value",
                                            Val::Obj(Obj::from([("floatValue", Val::Float(v))])),
                                        ),
                                    ])),
                                ),
                            ]))]),
                        )])),
                    ),
                ],
            )
        };
        let make_vcm = |var_id: Guid| {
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
        };

        let mut src = Document::open(fixture("stacks_wrap.fig")).unwrap();
        let src_nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            make_col(s_col),
            make_float_var(s_v1, s_col, "vcm-radius-sm", "RadiusSm", 4.0),
            make_float_var(s_v2, s_col, "vcm-radius-lg", "RadiusLg", 16.0),
            node_val(
                s_sym,
                "SYMBOL",
                "Pill",
                Some((page_id, "$")),
                &[("key", Val::Str("vcm-pill".into()))],
            ),
            node_val(
                s_rect,
                "RECTANGLE",
                "Bg",
                Some((s_sym, "!")),
                &[("variableConsumptionMap", make_vcm(s_v1))],
            ),
            node_val(
                s_inst,
                "INSTANCE",
                "Use",
                Some((page_id, "%")),
                &[(
                    "symbolData",
                    Val::Obj(Obj::from([("symbolID", s_sym.to_val())])),
                )],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        src.set_nodes(src_nodes).unwrap();

        let kiwi = encode_subset_kiwi(&src, &[s_inst], 1, "vcm-dep").unwrap();

        let (d_col, d_v1, d_v2, d_sym_wrong, d_rect_wrong, d_sym_right, d_rect_right) = (
            Guid(5, 1),
            Guid(5, 2),
            Guid(5, 3),
            Guid(5, 10),
            Guid(5, 11),
            Guid(5, 20),
            Guid(5, 21),
        );
        let mut dst = Document::open(fixture("stacks_wrap.fig")).unwrap();
        let dst_nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            make_col(d_col),
            make_float_var(d_v1, d_col, "vcm-radius-sm", "RadiusSm", 4.0),
            make_float_var(d_v2, d_col, "vcm-radius-lg", "RadiusLg", 16.0),
            // First candidate binds `d_v2` (wrong variable!) -> must be rejected.
            node_val(
                d_sym_wrong,
                "SYMBOL",
                "Pill",
                Some((page_id, "$")),
                &[("key", Val::Str("vcm-pill".into()))],
            ),
            node_val(
                d_rect_wrong,
                "RECTANGLE",
                "Bg",
                Some((d_sym_wrong, "!")),
                &[("variableConsumptionMap", make_vcm(d_v2))],
            ),
            // Second candidate binds `d_v1` (matching keyed variable!) -> should be reused.
            node_val(
                d_sym_right,
                "SYMBOL",
                "Pill",
                Some((page_id, "%")),
                &[("key", Val::Str("vcm-pill".into()))],
            ),
            node_val(
                d_rect_right,
                "RECTANGLE",
                "Bg",
                Some((d_sym_right, "!")),
                &[("variableConsumptionMap", make_vcm(d_v1))],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        dst.set_nodes(dst_nodes).unwrap();

        let (txn, pasted) = paste_kiwi_into(&dst, &kiwi, page_id, (0.0, 0.0)).unwrap();
        History::new(4).execute(&mut dst, txn).unwrap();
        assert_eq!(
            symbol_of(&dst, pasted[0]),
            d_sym_right,
            "variableConsumptionMap check must reject wrong-variable master and select matching candidate"
        );
    }
}

// ---------------------------------------------------------------------------
// Item 4: `encode_subset` exports `parentPropDefId` owner + transitive targets
// ---------------------------------------------------------------------------

#[test]
fn item4_encode_subset_exports_parent_prop_def_owner_and_non_component_frame_default() {
    // ---- (a) Owner is a SYMBOL holding `initialValue = target_sym` ----
    {
        let (mut src_doc, src_page, mut src_hist) = open_doc("structure.fig");
        let target_sym = create_shape(
            &mut src_doc,
            &mut src_hist,
            "FRAME",
            src_page,
            [0.0, 0.0, 40.0, 40.0],
        );
        let _target_txt = create_text(&mut src_doc, &mut src_hist, target_sym, "InheritedTarget");
        let fallback_sym = create_shape(
            &mut src_doc,
            &mut src_hist,
            "FRAME",
            src_page,
            [50.0, 0.0, 40.0, 40.0],
        );
        let _fallback_txt = create_text(&mut src_doc, &mut src_hist, fallback_sym, "Fallback");
        let owner_sym = create_shape(
            &mut src_doc,
            &mut src_hist,
            "FRAME",
            src_page,
            [100.0, 0.0, 60.0, 60.0],
        );
        let child_sym = create_shape(
            &mut src_doc,
            &mut src_hist,
            "FRAME",
            src_page,
            [180.0, 0.0, 60.0, 60.0],
        );
        run_ops(
            &mut src_doc,
            &mut src_hist,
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
            &mut src_doc,
            &mut src_hist,
            &[EditOp::InstantiateComponent {
                symbol: fallback_sym,
                parent: child_sym,
                x: 0.0,
                y: 0.0,
            }],
        )[0];

        let parent_def = Guid(990, 1);
        let child_def = Guid(990, 2);
        let mut wire = Txn::new("wire parentPropDefId");
        wire.set_field(
            owner_sym,
            "componentPropDefs",
            Val::Arr(vec![swap_prop_def(parent_def, "Icon", target_sym)]),
        );
        wire.set_field(
            child_sym,
            "componentPropDefs",
            Val::Arr(vec![inherited_prop_def(child_def, "Icon", parent_def)]),
        );
        wire.set_field(slot, "componentPropRefs", swap_prop_ref(child_def));
        src_doc.apply_txn(&wire).unwrap();

        let inst = run_ops(
            &mut src_doc,
            &mut src_hist,
            &[EditOp::InstantiateComponent {
                symbol: child_sym,
                parent: src_page,
                x: 260.0,
                y: 0.0,
            }],
        )[0];
        assert_eq!(resolved_texts(&src_doc, inst), vec!["InheritedTarget"]);

        let html = encode_clipboard_html(&src_doc, &[inst], 1, None, None).unwrap();
        let (mut dst_doc, dst_page, mut dst_hist) = open_doc("structure.fig");
        let (pasted, _) =
            execute_paste_html(&mut dst_doc, &mut dst_hist, &html, dst_page, (0.0, 0.0)).unwrap();
        assert_eq!(
            resolved_texts(&dst_doc, pasted[0]),
            vec!["InheritedTarget"],
            "cross-document paste must export parentPropDefId owner and its initialValue swap target"
        );
    }
}

#[test]
fn item4_encode_subset_materializes_non_component_frame_parent_prop_def_default() {
    // Owner is a non-component container FRAME.
    {
        let (mut src_doc, src_page, mut src_hist) = open_doc("structure.fig");
        let target_sym = create_shape(
            &mut src_doc,
            &mut src_hist,
            "FRAME",
            src_page,
            [0.0, 0.0, 40.0, 40.0],
        );
        let _target_txt = create_text(&mut src_doc, &mut src_hist, target_sym, "FrameOwnerTarget");
        let fallback_sym = create_shape(
            &mut src_doc,
            &mut src_hist,
            "FRAME",
            src_page,
            [50.0, 0.0, 40.0, 40.0],
        );
        let _fallback_txt = create_text(&mut src_doc, &mut src_hist, fallback_sym, "Fallback");
        let plain_container = create_shape(
            &mut src_doc,
            &mut src_hist,
            "FRAME",
            src_page,
            [100.0, 0.0, 60.0, 60.0],
        );
        let child_sym = create_shape(
            &mut src_doc,
            &mut src_hist,
            "FRAME",
            src_page,
            [180.0, 0.0, 60.0, 60.0],
        );
        run_ops(
            &mut src_doc,
            &mut src_hist,
            &[
                EditOp::CreateComponent { frame: target_sym },
                EditOp::CreateComponent {
                    frame: fallback_sym,
                },
                EditOp::CreateComponent { frame: child_sym },
            ],
        );
        let slot = run_ops(
            &mut src_doc,
            &mut src_hist,
            &[EditOp::InstantiateComponent {
                symbol: fallback_sym,
                parent: child_sym,
                x: 0.0,
                y: 0.0,
            }],
        )[0];

        let parent_def = Guid(991, 1);
        let child_def = Guid(991, 2);
        let mut wire = Txn::new("wire non-component parentPropDefId");
        wire.set_field(
            plain_container,
            "componentPropDefs",
            Val::Arr(vec![swap_prop_def(parent_def, "Icon", target_sym)]),
        );
        wire.set_field(
            child_sym,
            "componentPropDefs",
            Val::Arr(vec![inherited_prop_def(child_def, "Icon", parent_def)]),
        );
        wire.set_field(slot, "componentPropRefs", swap_prop_ref(child_def));
        src_doc.apply_txn(&wire).unwrap();

        let inst = run_ops(
            &mut src_doc,
            &mut src_hist,
            &[EditOp::InstantiateComponent {
                symbol: child_sym,
                parent: src_page,
                x: 260.0,
                y: 0.0,
            }],
        )[0];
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
}

// ---------------------------------------------------------------------------
// Item 5: `encode_subset` STATE_GROUP / nested internal_roots integrity
// ---------------------------------------------------------------------------

#[test]
fn item5_encode_subset_does_not_duplicate_selected_variant_or_strip_nested_internal_roots() {
    let doc_id = Guid(0, 0);
    let page_id = Guid(0, 1);

    // ---- (a) Selecting variant `v1` inside STATE_GROUP `sg` alongside `inst -> v2` ----
    {
        let (sg, v1, v1_t, v2, v2_t, inst_v2) = (
            Guid(1, 1),
            Guid(1, 10),
            Guid(1, 11),
            Guid(1, 20),
            Guid(1, 21),
            Guid(1, 30),
        );
        let mut src = Document::open(fixture("structure.fig")).unwrap();
        let src_nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            node_val(
                sg,
                "FRAME",
                "ButtonSet",
                Some((page_id, "!")),
                &[("isStateGroup", Val::Bool(true))],
            ),
            node_val(v1, "SYMBOL", "State=A", Some((sg, "!")), &[]),
            node_val(
                v1_t,
                "TEXT",
                "Label",
                Some((v1, "!")),
                &[("textData", text_data("VariantA"))],
            ),
            node_val(v2, "SYMBOL", "State=B", Some((sg, "\"")), &[]),
            node_val(
                v2_t,
                "TEXT",
                "Label",
                Some((v2, "!")),
                &[("textData", text_data("VariantB"))],
            ),
            node_val(
                inst_v2,
                "INSTANCE",
                "UseB",
                Some((page_id, "\"")),
                &[(
                    "symbolData",
                    Val::Obj(Obj::from([("symbolID", v2.to_val())])),
                )],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        src.set_nodes(src_nodes).unwrap();

        let kiwi = encode_subset_kiwi(&src, &[v1, inst_v2], 1, "sg-select").unwrap();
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

        let (mut dst, dst_page, mut dst_hist) = open_doc("structure.fig");
        let (txn, pasted) = paste_kiwi_into(&dst, &kiwi, dst_page, (0.0, 0.0)).unwrap();
        dst_hist.execute(&mut dst, txn).unwrap();
        assert_eq!(pasted.len(), 2);
        assert_eq!(dst.node(pasted[0]).unwrap().kind, "SYMBOL");
        assert_eq!(resolved_texts(&dst, pasted[1]), vec!["VariantB"]);
    }
}

#[test]
fn item5_encode_subset_deduplicates_nested_internal_roots_without_stripping_inner_symbol() {
    let doc_id = Guid(0, 0);
    let page_id = Guid(0, 1);

    // Earlier `internal_roots` entry enclosed by a later `internal_roots` entry.
    {
        let (outer_sym, holder, inner_sym, inner_t, inst_inner, inst_outer) = (
            Guid(1, 1),
            Guid(1, 2),
            Guid(1, 3),
            Guid(1, 4),
            Guid(1, 10),
            Guid(1, 11),
        );
        let mut src = Document::open(fixture("structure.fig")).unwrap();
        let src_nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            node_val(outer_sym, "SYMBOL", "Outer", Some((page_id, "!")), &[]),
            node_val(holder, "FRAME", "Holder", Some((outer_sym, "!")), &[]),
            node_val(inner_sym, "SYMBOL", "Inner", Some((holder, "!")), &[]),
            node_val(
                inner_t,
                "TEXT",
                "Text",
                Some((inner_sym, "!")),
                &[("textData", text_data("NestedInner"))],
            ),
            // Put `inst_inner` BEFORE `inst_outer` so BFS discovers `inner_sym` before `outer_sym`.
            node_val(
                inst_inner,
                "INSTANCE",
                "UseInner",
                Some((page_id, "\"")),
                &[(
                    "symbolData",
                    Val::Obj(Obj::from([("symbolID", inner_sym.to_val())])),
                )],
            ),
            node_val(
                inst_outer,
                "INSTANCE",
                "UseOuter",
                Some((page_id, "#")),
                &[(
                    "symbolData",
                    Val::Obj(Obj::from([("symbolID", outer_sym.to_val())])),
                )],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        src.set_nodes(src_nodes).unwrap();

        let kiwi = encode_subset_kiwi(&src, &[inst_inner, inst_outer], 1, "nested-dep").unwrap();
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

        let (mut dst, dst_page, mut dst_hist) = open_doc("structure.fig");
        let (txn, pasted) = paste_kiwi_into(&dst, &kiwi, dst_page, (0.0, 0.0)).unwrap();
        dst_hist.execute(&mut dst, txn).unwrap();
        assert_eq!(resolved_texts(&dst, pasted[0]), vec!["NestedInner"]);
        assert_eq!(resolved_texts(&dst, pasted[1]), vec!["NestedInner"]);
    }
}

// ---------------------------------------------------------------------------
// Item 6: pasting into an existing SYMBOL strips explicit `overrideKey`
// ---------------------------------------------------------------------------

#[test]
fn item6_paste_into_existing_symbol_strips_explicit_override_key_except_nested_symbol_descendants()
{
    let doc_id = Guid(0, 0);
    let page_id = Guid(0, 1);
    let collision_key = Guid(77, 1);
    let nested_child_key = Guid(77, 2);

    // Source has:
    // - `src_label` (TEXT with explicit `overrideKey = collision_key`)
    // - `nested_sym` (SYMBOL with explicit `overrideKey = collision_key`, child `nested_text` with `overrideKey = nested_child_key`)
    // - `nested_inst` (INSTANCE -> `nested_sym` with explicit `overrideKey = collision_key`, overriding `[nested_child_key] -> "NestedCustom"`)
    let (src_label, nested_sym, nested_text, nested_inst) =
        (Guid(1, 1), Guid(1, 10), Guid(1, 11), Guid(1, 20));
    let mut src = Document::open(fixture("structure.fig")).unwrap();
    let src_nodes: Vec<Node> = [
        node_val(doc_id, "DOCUMENT", "Document", None, &[]),
        node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
        node_val(
            src_label,
            "TEXT",
            "PastedLabel",
            Some((page_id, "!")),
            &[
                ("overrideKey", collision_key.to_val()),
                ("textData", text_data("Pasted")),
            ],
        ),
        node_val(
            nested_sym,
            "SYMBOL",
            "NestedSym",
            Some((page_id, "\"")),
            &[("overrideKey", collision_key.to_val())],
        ),
        node_val(
            nested_text,
            "TEXT",
            "NestedText",
            Some((nested_sym, "!")),
            &[
                ("overrideKey", nested_child_key.to_val()),
                ("textData", text_data("NestedBase")),
            ],
        ),
        node_val(
            nested_inst,
            "INSTANCE",
            "NestedUse",
            Some((page_id, "#")),
            &[
                ("overrideKey", collision_key.to_val()),
                (
                    "symbolData",
                    Val::Obj(Obj::from([
                        ("symbolID", nested_sym.to_val()),
                        (
                            "symbolOverrides",
                            Val::Arr(vec![Val::Obj(Obj::from([
                                ("guidPath", guid_path(&[nested_child_key])),
                                ("textData", text_data("NestedCustom")),
                            ]))]),
                        ),
                    ])),
                ),
            ],
        ),
    ]
    .into_iter()
    .map(|v| Node::from_data(v).unwrap())
    .collect();
    src.set_nodes(src_nodes).unwrap();

    let kiwi =
        encode_subset_kiwi(&src, &[src_label, nested_sym, nested_inst], 1, "strip-ok").unwrap();

    // Destination has an existing `target_sym` containing `existing_label` with `overrideKey = collision_key`
    // and an inner `FRAME` `inner_box`.
    let (target_sym, existing_label, inner_box, outer_inst) =
        (Guid(5, 1), Guid(5, 2), Guid(5, 3), Guid(5, 4));
    let mut dst = Document::open(fixture("structure.fig")).unwrap();
    let dst_nodes: Vec<Node> = [
        node_val(doc_id, "DOCUMENT", "Document", None, &[]),
        node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
        node_val(target_sym, "SYMBOL", "Target", Some((page_id, "!")), &[]),
        node_val(
            existing_label,
            "TEXT",
            "Existing",
            Some((target_sym, "!")),
            &[
                ("overrideKey", collision_key.to_val()),
                ("textData", text_data("Original")),
            ],
        ),
        node_val(inner_box, "FRAME", "Box", Some((target_sym, "\"")), &[]),
        node_val(
            outer_inst,
            "INSTANCE",
            "TargetUse",
            Some((page_id, "\"")),
            &[(
                "symbolData",
                Val::Obj(Obj::from([
                    ("symbolID", target_sym.to_val()),
                    (
                        "symbolOverrides",
                        Val::Arr(vec![Val::Obj(Obj::from([
                            ("guidPath", guid_path(&[collision_key])),
                            ("textData", text_data("OnlyExisting")),
                        ]))]),
                    ),
                ])),
            )],
        ),
    ]
    .into_iter()
    .map(|v| Node::from_data(v).unwrap())
    .collect();
    dst.set_nodes(dst_nodes).unwrap();

    // Paste into `inner_box` (descendant of existing `target_sym`).
    let (txn, pasted) = paste_kiwi_into(&dst, &kiwi, inner_box, (0.0, 0.0)).unwrap();
    History::new(4).execute(&mut dst, txn).unwrap();
    let (pasted_label, pasted_nested_sym, pasted_nested_inst) = (pasted[0], pasted[1], pasted[2]);

    for &stripped in &[pasted_label, pasted_nested_sym, pasted_nested_inst] {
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
    let pasted_label_resolved = resolve_path(
        &dst,
        &InstancePath::new(vec![outer_inst, pasted_label]).unwrap(),
    )
    .unwrap();
    assert_eq!(
        pasted_label_resolved
            .data
            .path(&["textData", "characters"])
            .and_then(Val::as_str),
        Some("Pasted")
    );
}

// ---------------------------------------------------------------------------
// Item 7: `duplicate_subtree_in_doc` remaps nested INSTANCE overrides swapped via enclosing SYMBOL default
// ---------------------------------------------------------------------------

#[test]
fn item7_duplicate_copied_symbol_remaps_nested_instance_overrides_swapped_via_prop_default() {
    // ---- (a) Enclosing SYMBOL owns `swap_def` directly -> copied chain remaps override ----
    {
        let (mut doc, page, mut history) = open_doc("structure.fig");
        let group = create_shape(
            &mut doc,
            &mut history,
            "FRAME",
            page,
            [0.0, 0.0, 300.0, 120.0],
        );
        let fallback_sym = create_shape(
            &mut doc,
            &mut history,
            "FRAME",
            group,
            [0.0, 0.0, 40.0, 40.0],
        );
        let _fb_txt = create_text(&mut doc, &mut history, fallback_sym, "Fallback");
        let swap_sym = create_shape(
            &mut doc,
            &mut history,
            "FRAME",
            group,
            [60.0, 0.0, 60.0, 40.0],
        );
        let swap_label = create_text(&mut doc, &mut history, swap_sym, "DefaultSwap");
        let outer_sym = create_shape(
            &mut doc,
            &mut history,
            "FRAME",
            group,
            [140.0, 0.0, 80.0, 60.0],
        );
        run_ops(
            &mut doc,
            &mut history,
            &[
                EditOp::CreateComponent {
                    frame: fallback_sym,
                },
                EditOp::CreateComponent { frame: swap_sym },
                EditOp::CreateComponent { frame: outer_sym },
            ],
        );
        let slot = run_ops(
            &mut doc,
            &mut history,
            &[EditOp::InstantiateComponent {
                symbol: fallback_sym,
                parent: outer_sym,
                x: 0.0,
                y: 0.0,
            }],
        )[0];

        let swap_def = Guid(995, 1);
        let mut wire = Txn::new("wire default swap + override on slot");
        wire.set_field(
            outer_sym,
            "componentPropDefs",
            Val::Arr(vec![swap_prop_def(swap_def, "Icon", swap_sym)]),
        );
        wire.set_field(slot, "componentPropRefs", swap_prop_ref(swap_def));
        wire.set_field(
            slot,
            "symbolData",
            Val::Obj(Obj::from([
                ("symbolID", fallback_sym.to_val()),
                (
                    "symbolOverrides",
                    Val::Arr(vec![Val::Obj(Obj::from([
                        ("guidPath", guid_path(&[swap_label])),
                        ("textData", text_data("OverriddenInMaster")),
                    ]))]),
                ),
            ])),
        );
        doc.apply_txn(&wire).unwrap();

        let orig_inst = run_ops(
            &mut doc,
            &mut history,
            &[EditOp::InstantiateComponent {
                symbol: outer_sym,
                parent: page,
                x: 0.0,
                y: 160.0,
            }],
        )[0];
        assert_eq!(resolved_texts(&doc, orig_inst), vec!["OverriddenInMaster"]);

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
        let dup_swap_sym = dup_children[1];
        let dup_swap_label = doc.children(dup_swap_sym)[0];
        let dup_outer_sym = dup_children[2];
        let dup_slot = doc.children(dup_outer_sym)[0];

        assert_eq!(
            override_paths(&doc, dup_slot, &["symbolData", "symbolOverrides"]),
            vec![vec![dup_swap_label]],
            "nested instance override path must remap to duplicated swap_sym's child under copied default swap"
        );

        let dup_inst = run_ops(
            &mut doc,
            &mut history,
            &[EditOp::InstantiateComponent {
                symbol: dup_outer_sym,
                parent: page,
                x: 100.0,
                y: 160.0,
            }],
        )[0];
        assert_eq!(
            resolved_texts(&doc, dup_inst),
            vec!["OverriddenInMaster"],
            "instance of duplicated outer_sym must preserve override on default-swapped child"
        );
    }

    // ---- (b) Enclosing SYMBOL inherits `parentPropDefId` from UNCOPIED owner -> must NOT remap override ----
    {
        let (mut doc, page, mut history) = open_doc("structure.fig");
        let uncopied_owner = create_shape(
            &mut doc,
            &mut history,
            "FRAME",
            page,
            [0.0, 0.0, 40.0, 40.0],
        );
        let group = create_shape(
            &mut doc,
            &mut history,
            "FRAME",
            page,
            [60.0, 0.0, 300.0, 120.0],
        );
        let fallback_sym = create_shape(
            &mut doc,
            &mut history,
            "FRAME",
            group,
            [0.0, 0.0, 40.0, 40.0],
        );
        let _fb_txt = create_text(&mut doc, &mut history, fallback_sym, "Fallback");
        let swap_sym = create_shape(
            &mut doc,
            &mut history,
            "FRAME",
            group,
            [60.0, 0.0, 60.0, 40.0],
        );
        let swap_label = create_text(&mut doc, &mut history, swap_sym, "OriginalSwap");
        let outer_sym = create_shape(
            &mut doc,
            &mut history,
            "FRAME",
            group,
            [140.0, 0.0, 80.0, 60.0],
        );
        run_ops(
            &mut doc,
            &mut history,
            &[
                EditOp::CreateComponent {
                    frame: uncopied_owner,
                },
                EditOp::CreateComponent {
                    frame: fallback_sym,
                },
                EditOp::CreateComponent { frame: swap_sym },
                EditOp::CreateComponent { frame: outer_sym },
            ],
        );
        let slot = run_ops(
            &mut doc,
            &mut history,
            &[EditOp::InstantiateComponent {
                symbol: fallback_sym,
                parent: outer_sym,
                x: 0.0,
                y: 0.0,
            }],
        )[0];

        let owner_def = Guid(996, 1);
        let child_def = Guid(996, 2);
        let mut wire = Txn::new("wire inherited default swap from uncopied owner");
        wire.set_field(
            uncopied_owner,
            "componentPropDefs",
            Val::Arr(vec![swap_prop_def(owner_def, "Icon", swap_sym)]),
        );
        wire.set_field(
            outer_sym,
            "componentPropDefs",
            Val::Arr(vec![inherited_prop_def(child_def, "Icon", owner_def)]),
        );
        wire.set_field(slot, "componentPropRefs", swap_prop_ref(child_def));
        wire.set_field(
            slot,
            "symbolData",
            Val::Obj(Obj::from([
                ("symbolID", fallback_sym.to_val()),
                (
                    "symbolOverrides",
                    Val::Arr(vec![Val::Obj(Obj::from([
                        ("guidPath", guid_path(&[swap_label])),
                        ("textData", text_data("ViaUncopiedOwner")),
                    ]))]),
                ),
            ])),
        );
        doc.apply_txn(&wire).unwrap();

        let dup_group = run_ops(
            &mut doc,
            &mut history,
            &[EditOp::DuplicateNode {
                target: group,
                dx: 0.0,
                dy: 260.0,
            }],
        )[0];
        let dup_outer_sym = doc.children(dup_group)[2];
        let dup_slot = doc.children(dup_outer_sym)[0];
        assert_eq!(
            override_paths(&doc, dup_slot, &["symbolData", "symbolOverrides"]),
            vec![vec![swap_label]],
            "uncopied parentPropDefId owner still resolves to original swap_sym, so override must keep swap_label"
        );
        let dup_inst = run_ops(
            &mut doc,
            &mut history,
            &[EditOp::InstantiateComponent {
                symbol: dup_outer_sym,
                parent: page,
                x: 200.0,
                y: 160.0,
            }],
        )[0];
        assert_eq!(resolved_texts(&doc, dup_inst), vec!["ViaUncopiedOwner"]);
    }
}

// ---------------------------------------------------------------------------
// Item 8: `decode_clipboard_html` attribute precedence & `has_clipboard_envelope`
// ---------------------------------------------------------------------------

#[test]
fn item8_decode_clipboard_html_prefers_attributes_and_has_clipboard_envelope_handles_entities_and_plain_text()
 {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let rect = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [0.0, 0.0, 40.0, 40.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Rename {
            target: rect,
            name: "Label <!--(figmeta)not-base64(/figmeta)--> and <!--(figma)not-base64(/figma)-->"
                .into(),
        }],
    );

    let html = encode_clipboard_html(&doc, &[rect], 7, Some("real-key"), None).unwrap();
    assert!(has_clipboard_envelope(&html));
    let payload = decode_clipboard_html(&html)
        .expect("layer name with figmeta/figma markers must not break decode");
    assert_eq!(payload.meta.file_key, "real-key");
    let valid_b64 = B64.encode(&payload.kiwi_bytes);

    // HTML carrying `data-buffer` without `data-metadata` plus a display label containing spoofed
    // `(figmeta)` must ignore the display label and yield default `FigMeta`.
    let no_meta_html = format!(
        "<span style=\"white-space:pre-wrap;\">&lt;!--(figmeta)not-base64(/figmeta)--&gt;&lt;!--(figma)not-base64(/figma)--&gt;</span><span data-buffer=\"&lt;!--(figma){valid_b64}(&#47;figma)--&gt;\"></span>"
    );
    let decoded_no_meta = decode_clipboard_html(&no_meta_html).expect(
        "decode_clipboard_html must prefer data-buffer and ignore bare figmeta in display text",
    );
    assert_eq!(decoded_no_meta.meta, FigMeta::default());
    assert_eq!(decoded_no_meta.kiwi_bytes, payload.kiwi_bytes);
}

#[test]
fn item8_has_clipboard_envelope_decodes_slash_entity_and_rejects_plain_text_markers() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let rect = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [0.0, 0.0, 40.0, 40.0],
    );
    let kiwi = encode_subset_kiwi(&doc, &[rect], 1, "env").unwrap();
    let valid_b64 = B64.encode(&kiwi);

    // Pure entity-escaped `/` (`&#47;`) with NO literal `(/figma)` anywhere in the string.
    let attr_escaped_slash =
        format!("<span data-buffer=\"&lt;!--(figma){valid_b64}(&#47;figma)--&gt;\"></span>");
    assert!(
        has_clipboard_envelope(&attr_escaped_slash),
        "entity-escaped slash &#47; in (/figma) inside data-buffer must be recognized"
    );

    // Entity-escaped `/` in bare valid envelope is also recognized.
    let bare_escaped_slash = format!("&lt;!--(figma){valid_b64}(&#47;figma)--&gt;");
    assert!(
        has_clipboard_envelope(&bare_escaped_slash),
        "bare valid envelope with entity-escaped &#47; must be recognized"
    );

    // Literal plain text quoting markers without a valid Figma buffer / data-buffer must return
    // false so the UI keeps it on the plain-text paste path instead of erroring.
    for plain in [
        "Use <!--(figma)...(/figma)--> markers",
        "Copy <!--(figma)abc(/figma)--> here",
        "Review notes (figma) v2",
        "<span data-buffer=\"<!--(figma)...(/figma)-->\"></span>",
        &format!("Example docs: <!--(figma){valid_b64}(/figma)-->"),
    ] {
        assert!(
            !has_clipboard_envelope(plain),
            "plain text quoting markers must stay on plain-text path: {plain:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Final re-review polish regressions (Findings 2, 3, 4)
// ---------------------------------------------------------------------------

fn color_var_paint_list(var_id: Guid) -> Val {
    Val::Arr(vec![Val::Obj(Obj::from([
        ("type", Val::Enum(intern("SOLID"))),
        ("visible", Val::Bool(true)),
        ("color", solid_color_val(0.5, 0.5, 0.5)),
        (
            "colorVar",
            Val::Obj(Obj::from([
                ("dataType", Val::Enum(intern("ALIAS"))),
                ("resolvedDataType", Val::Enum(intern("COLOR"))),
                (
                    "value",
                    Val::Obj(Obj::from([(
                        "alias",
                        Val::Obj(Obj::from([("guid", var_id.to_val())])),
                    )])),
                ),
            ])),
        ),
    ]))])
}

fn make_color_var_collection(page_id: Guid, col_id: Guid, mode_id: Guid, key: &str) -> Val {
    node_val(
        col_id,
        "VARIABLE_SET",
        "Palette",
        Some((page_id, "!")),
        &[
            ("key", Val::Str(key.into())),
            (
                "variableSetModes",
                Val::Arr(vec![Val::Obj(Obj::from([
                    ("id", mode_id.to_val()),
                    ("name", Val::Str("Default".into())),
                    ("sortPosition", Val::Str("!".into())),
                ]))]),
            ),
        ],
    )
}

fn make_color_var_node(
    parent: (Guid, &str),
    var_id: Guid,
    col_id: Guid,
    mode_id: Guid,
    key: Option<&str>,
    name: &str,
    rgb: (f64, f64, f64),
) -> Val {
    let mut fields: Vec<(&str, Val)> = vec![
        (
            "variableSetID",
            Val::Obj(Obj::from([("guid", col_id.to_val())])),
        ),
        ("variableResolvedType", Val::Enum(intern("COLOR"))),
        (
            "variableDataValues",
            Val::Obj(Obj::from([(
                "entries",
                Val::Arr(vec![Val::Obj(Obj::from([
                    ("modeID", mode_id.to_val()),
                    (
                        "variableData",
                        Val::Obj(Obj::from([
                            ("dataType", Val::Enum(intern("COLOR"))),
                            ("resolvedDataType", Val::Enum(intern("COLOR"))),
                            (
                                "value",
                                Val::Obj(Obj::from([(
                                    "colorValue",
                                    solid_color_val(rgb.0, rgb.1, rgb.2),
                                )])),
                            ),
                        ])),
                    ),
                ]))]),
            )])),
        ),
    ];
    if let Some(k) = key {
        fields.push(("key", Val::Str(k.into())));
    }
    node_val(var_id, "VARIABLE", name, Some(parent), &fields)
}

fn text_prop_def(def_id: Guid, name: &str, default_text: &str) -> Val {
    Val::Obj(Obj::from([
        ("id", def_id.to_val()),
        ("name", Val::Str(name.into())),
        ("type", Val::Enum(intern("TEXT"))),
        (
            "initialValue",
            Val::Obj(Obj::from([("textValue", text_data(default_text))])),
        ),
    ]))
}

fn bool_prop_def(def_id: Guid, name: &str, default_visible: bool) -> Val {
    Val::Obj(Obj::from([
        ("id", def_id.to_val()),
        ("name", Val::Str(name.into())),
        ("type", Val::Enum(intern("BOOL"))),
        (
            "initialValue",
            Val::Obj(Obj::from([("boolValue", Val::Bool(default_visible))])),
        ),
    ]))
}

fn prop_ref_entry(def_id: Guid, field: &str) -> Val {
    Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        ("componentPropNodeField", Val::Enum(intern(field))),
    ]))
}

fn text_prop_assign(def_id: Guid, chars: &str) -> Val {
    Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        (
            "value",
            Val::Obj(Obj::from([("textValue", text_data(chars))])),
        ),
    ]))
}

fn bool_prop_assign(def_id: Guid, b: bool) -> Val {
    Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        ("value", Val::Obj(Obj::from([("boolValue", Val::Bool(b))]))),
    ]))
}

fn swap_prop_assign(def_id: Guid, sym: Guid) -> Val {
    Val::Obj(Obj::from([
        ("defID", def_id.to_val()),
        ("value", Val::Obj(Obj::from([("guidValue", sym.to_val())]))),
    ]))
}

#[test]
fn rereview_finding2_text_decoration_and_vector_style_override_tables_prevent_wrong_reuse() {
    let doc_id = Guid(0, 0);
    let page_id = Guid(0, 1);
    let mode_id = Guid(92, 1);

    // ---- (a) Direct master TEXT child with `textDecorationFillPaints[0].colorVar` ----
    {
        let (s_col, s_red, s_sym, s_txt, s_inst) = (
            Guid(1, 1),
            Guid(1, 2),
            Guid(1, 10),
            Guid(1, 11),
            Guid(1, 20),
        );
        let mut src = Document::open(fixture("stacks_wrap.fig")).unwrap();
        let src_nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            make_color_var_collection(page_id, s_col, mode_id, "f2-td-col"),
            make_color_var_node(
                (page_id, "\""),
                s_red,
                s_col,
                mode_id,
                Some("f2-td-red"),
                "AccentRed",
                (1.0, 0.0, 0.0),
            ),
            node_val(
                s_sym,
                "SYMBOL",
                "Link",
                Some((page_id, "#")),
                &[("key", Val::Str("f2-td-sym".into()))],
            ),
            node_val(
                s_txt,
                "TEXT",
                "Label",
                Some((s_sym, "!")),
                &[
                    ("textData", text_data("Read more")),
                    ("textDecorationFillPaints", color_var_paint_list(s_red)),
                ],
            ),
            node_val(
                s_inst,
                "INSTANCE",
                "UseLink",
                Some((page_id, "$")),
                &[(
                    "symbolData",
                    Val::Obj(Obj::from([("symbolID", s_sym.to_val())])),
                )],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        src.set_nodes(src_nodes).unwrap();

        let kiwi = encode_subset_kiwi(&src, &[s_inst], 1, "f2-td").unwrap();

        // Destination has only incompatible masters (wrong colorVar & unbound): must import fresh.
        let (d_col, d_red, d_blue) = (Guid(5, 1), Guid(5, 2), Guid(5, 3));
        let (d_sym_wrong, d_txt_wrong) = (Guid(5, 10), Guid(5, 11));
        let (d_sym_unbound, d_txt_unbound) = (Guid(5, 20), Guid(5, 21));
        let (d_sym_right, d_txt_right) = (Guid(5, 30), Guid(5, 31));

        let build_dst = |include_right: bool| {
            let mut nodes = vec![
                node_val(doc_id, "DOCUMENT", "Document", None, &[]),
                node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
                make_color_var_collection(page_id, d_col, mode_id, "f2-td-col"),
                make_color_var_node(
                    (page_id, "\""),
                    d_red,
                    d_col,
                    mode_id,
                    Some("f2-td-red"),
                    "AccentRed",
                    (1.0, 0.0, 0.0),
                ),
                make_color_var_node(
                    (page_id, "#"),
                    d_blue,
                    d_col,
                    mode_id,
                    Some("f2-td-blue"),
                    "AccentBlue",
                    (0.0, 0.0, 1.0),
                ),
                node_val(
                    d_sym_wrong,
                    "SYMBOL",
                    "Link",
                    Some((page_id, "$")),
                    &[("key", Val::Str("f2-td-sym".into()))],
                ),
                node_val(
                    d_txt_wrong,
                    "TEXT",
                    "Label",
                    Some((d_sym_wrong, "!")),
                    &[
                        ("textData", text_data("Read more")),
                        ("textDecorationFillPaints", color_var_paint_list(d_blue)),
                    ],
                ),
                node_val(
                    d_sym_unbound,
                    "SYMBOL",
                    "Link",
                    Some((page_id, "%")),
                    &[("key", Val::Str("f2-td-sym".into()))],
                ),
                node_val(
                    d_txt_unbound,
                    "TEXT",
                    "Label",
                    Some((d_sym_unbound, "!")),
                    &[("textData", text_data("Read more"))],
                ),
            ];
            if include_right {
                nodes.push(node_val(
                    d_sym_right,
                    "SYMBOL",
                    "Link",
                    Some((page_id, "&")),
                    &[("key", Val::Str("f2-td-sym".into()))],
                ));
                nodes.push(node_val(
                    d_txt_right,
                    "TEXT",
                    "Label",
                    Some((d_sym_right, "!")),
                    &[
                        ("textData", text_data("Read more")),
                        ("textDecorationFillPaints", color_var_paint_list(d_red)),
                    ],
                ));
            }
            let mut dst = Document::open(fixture("stacks_wrap.fig")).unwrap();
            dst.set_nodes(
                nodes
                    .into_iter()
                    .map(|v| Node::from_data(v).unwrap())
                    .collect(),
            )
            .unwrap();
            dst
        };

        let mut dst_bad_only = build_dst(false);
        let (txn, pasted) = paste_kiwi_into(&dst_bad_only, &kiwi, page_id, (0.0, 0.0)).unwrap();
        History::new(4).execute(&mut dst_bad_only, txn).unwrap();
        let pasted_sym = symbol_of(&dst_bad_only, pasted[0]);
        assert_ne!(
            pasted_sym, d_sym_wrong,
            "master with mismatched textDecorationFillPaints colorVar must not be reused"
        );
        assert_ne!(
            pasted_sym, d_sym_unbound,
            "master missing textDecorationFillPaints colorVar must not be reused"
        );
        let pasted_txt = dst_bad_only.children(pasted_sym)[0];
        let color_var = dst_bad_only
            .node(pasted_txt)
            .unwrap()
            .data
            .get("textDecorationFillPaints")
            .unwrap()
            .items()[0]
            .get("colorVar")
            .unwrap();
        let Value::Color(c) = Tokens::new(&dst_bad_only)
            .resolve(color_var, Some(mode_id))
            .unwrap()
        else {
            panic!("expected COLOR token");
        };
        assert_eq!(c.num("r"), Some(1.0));
        assert_eq!(c.num("b"), Some(0.0));

        // Positive control: matching candidate is selected over earlier wrong candidates.
        let mut dst_with_right = build_dst(true);
        let (txn, pasted) = paste_kiwi_into(&dst_with_right, &kiwi, page_id, (0.0, 0.0)).unwrap();
        History::new(4).execute(&mut dst_with_right, txn).unwrap();
        assert_eq!(
            symbol_of(&dst_with_right, pasted[0]),
            d_sym_right,
            "matching textDecorationFillPaints candidate must be reused"
        );
    }

    // ---- (b) Direct master VECTOR child with `vectorData.styleOverrideTable` ----
    {
        let (s_col, s_red, s_style_red, s_sym, s_vec, s_inst) = (
            Guid(1, 1),
            Guid(1, 2),
            Guid(1, 3),
            Guid(1, 10),
            Guid(1, 11),
            Guid(1, 20),
        );
        let make_vec_data = |var_id: Guid, style_id: Guid| {
            Val::Obj(Obj::from([(
                "styleOverrideTable",
                Val::Arr(vec![Val::Obj(Obj::from([
                    ("styleID", Val::Int(1)),
                    ("fillPaints", color_var_paint_list(var_id)),
                    (
                        "styleIdForFill",
                        Val::Obj(Obj::from([("guid", style_id.to_val())])),
                    ),
                ]))]),
            )]))
        };
        let mut src = Document::open(fixture("stacks_wrap.fig")).unwrap();
        let src_nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            make_color_var_collection(page_id, s_col, mode_id, "f2-vd-col"),
            make_color_var_node(
                (page_id, "\""),
                s_red,
                s_col,
                mode_id,
                Some("f2-vd-red"),
                "VecRed",
                (1.0, 0.0, 0.0),
            ),
            node_val(
                s_style_red,
                "RECTANGLE",
                "StyleRed",
                Some((page_id, "#")),
                &[
                    ("key", Val::Str("f2-vd-style-red".into())),
                    ("styleType", Val::Enum(intern("FILL"))),
                ],
            ),
            node_val(
                s_sym,
                "SYMBOL",
                "Badge",
                Some((page_id, "$")),
                &[("key", Val::Str("f2-vd-sym".into()))],
            ),
            node_val(
                s_vec,
                "VECTOR",
                "Glyph",
                Some((s_sym, "!")),
                &[("vectorData", make_vec_data(s_red, s_style_red))],
            ),
            node_val(
                s_inst,
                "INSTANCE",
                "UseBadge",
                Some((page_id, "%")),
                &[(
                    "symbolData",
                    Val::Obj(Obj::from([("symbolID", s_sym.to_val())])),
                )],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        src.set_nodes(src_nodes).unwrap();

        let kiwi = encode_subset_kiwi(&src, &[s_inst], 1, "f2-vd").unwrap();

        let (d_col, d_red, d_blue, d_style_red, d_style_blue) =
            (Guid(5, 1), Guid(5, 2), Guid(5, 3), Guid(5, 4), Guid(5, 5));
        let (d_sym_bad_var, d_vec_bad_var) = (Guid(5, 10), Guid(5, 11));
        let (d_sym_bad_style, d_vec_bad_style) = (Guid(5, 20), Guid(5, 21));
        let (d_sym_right, d_vec_right) = (Guid(5, 30), Guid(5, 31));

        let build_dst = |include_right: bool| {
            let mut nodes = vec![
                node_val(doc_id, "DOCUMENT", "Document", None, &[]),
                node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
                make_color_var_collection(page_id, d_col, mode_id, "f2-vd-col"),
                make_color_var_node(
                    (page_id, "\""),
                    d_red,
                    d_col,
                    mode_id,
                    Some("f2-vd-red"),
                    "VecRed",
                    (1.0, 0.0, 0.0),
                ),
                make_color_var_node(
                    (page_id, "#"),
                    d_blue,
                    d_col,
                    mode_id,
                    Some("f2-vd-blue"),
                    "VecBlue",
                    (0.0, 0.0, 1.0),
                ),
                node_val(
                    d_style_red,
                    "RECTANGLE",
                    "StyleRed",
                    Some((page_id, "$")),
                    &[
                        ("key", Val::Str("f2-vd-style-red".into())),
                        ("styleType", Val::Enum(intern("FILL"))),
                    ],
                ),
                node_val(
                    d_style_blue,
                    "RECTANGLE",
                    "StyleBlue",
                    Some((page_id, "%")),
                    &[
                        ("key", Val::Str("f2-vd-style-blue".into())),
                        ("styleType", Val::Enum(intern("FILL"))),
                    ],
                ),
                node_val(
                    d_sym_bad_var,
                    "SYMBOL",
                    "Badge",
                    Some((page_id, "&")),
                    &[("key", Val::Str("f2-vd-sym".into()))],
                ),
                node_val(
                    d_vec_bad_var,
                    "VECTOR",
                    "Glyph",
                    Some((d_sym_bad_var, "!")),
                    &[("vectorData", make_vec_data(d_blue, d_style_red))],
                ),
                node_val(
                    d_sym_bad_style,
                    "SYMBOL",
                    "Badge",
                    Some((page_id, "'")),
                    &[("key", Val::Str("f2-vd-sym".into()))],
                ),
                node_val(
                    d_vec_bad_style,
                    "VECTOR",
                    "Glyph",
                    Some((d_sym_bad_style, "!")),
                    &[("vectorData", make_vec_data(d_red, d_style_blue))],
                ),
            ];
            if include_right {
                nodes.push(node_val(
                    d_sym_right,
                    "SYMBOL",
                    "Badge",
                    Some((page_id, "(")),
                    &[("key", Val::Str("f2-vd-sym".into()))],
                ));
                nodes.push(node_val(
                    d_vec_right,
                    "VECTOR",
                    "Glyph",
                    Some((d_sym_right, "!")),
                    &[("vectorData", make_vec_data(d_red, d_style_red))],
                ));
            }
            let mut dst = Document::open(fixture("stacks_wrap.fig")).unwrap();
            dst.set_nodes(
                nodes
                    .into_iter()
                    .map(|v| Node::from_data(v).unwrap())
                    .collect(),
            )
            .unwrap();
            dst
        };

        let mut dst_bad = build_dst(false);
        let (txn, pasted) = paste_kiwi_into(&dst_bad, &kiwi, page_id, (0.0, 0.0)).unwrap();
        History::new(4).execute(&mut dst_bad, txn).unwrap();
        let pasted_sym = symbol_of(&dst_bad, pasted[0]);
        assert_ne!(
            pasted_sym, d_sym_bad_var,
            "vectorData.styleOverrideTable colorVar mismatch must reject reuse"
        );
        assert_ne!(
            pasted_sym, d_sym_bad_style,
            "vectorData.styleOverrideTable styleIdForFill mismatch must reject reuse"
        );

        let mut dst_right = build_dst(true);
        let (txn, pasted) = paste_kiwi_into(&dst_right, &kiwi, page_id, (0.0, 0.0)).unwrap();
        History::new(4).execute(&mut dst_right, txn).unwrap();
        assert_eq!(
            symbol_of(&dst_right, pasted[0]),
            d_sym_right,
            "matching vectorData.styleOverrideTable candidate must be reused"
        );
    }

    // ---- (c) Nested `symbolOverrides` binding unreused local variable via `textDecorationFillPaints` or `vectorData.styleOverrideTable` ----
    for use_vector_table in [false, true] {
        let (s_col, s_local_red, s_mid, s_leaf, s_outer, s_mid_inst, s_inst) = (
            Guid(1, 1),
            Guid(1, 2),
            Guid(1, 10),
            Guid(1, 11),
            Guid(1, 20),
            Guid(1, 21),
            Guid(1, 30),
        );
        let leaf_key = Guid(77, 10);
        let leaf_kind = if use_vector_table { "VECTOR" } else { "TEXT" };
        let ov_entry = if use_vector_table {
            Val::Obj(Obj::from([
                ("guidPath", guid_path(&[leaf_key])),
                (
                    "vectorData",
                    Val::Obj(Obj::from([(
                        "styleOverrideTable",
                        Val::Arr(vec![Val::Obj(Obj::from([
                            ("styleID", Val::Int(1)),
                            ("fillPaints", color_var_paint_list(s_local_red)),
                        ]))]),
                    )])),
                ),
            ]))
        } else {
            Val::Obj(Obj::from([
                ("guidPath", guid_path(&[leaf_key])),
                (
                    "textDecorationFillPaints",
                    color_var_paint_list(s_local_red),
                ),
            ]))
        };
        let mut src = Document::open(fixture("stacks_wrap.fig")).unwrap();
        let src_nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            make_color_var_collection(page_id, s_col, mode_id, "f2-ov-col"),
            make_color_var_node(
                (page_id, "\""),
                s_local_red,
                s_col,
                mode_id,
                None, // unkeyed -> always imported fresh!
                "LocalRed",
                (1.0, 0.0, 0.0),
            ),
            node_val(
                s_mid,
                "SYMBOL",
                "Mid",
                Some((page_id, "#")),
                &[("key", Val::Str("f2-ov-mid".into()))],
            ),
            node_val(
                s_leaf,
                leaf_kind,
                "Leaf",
                Some((s_mid, "!")),
                &[("overrideKey", leaf_key.to_val())],
            ),
            node_val(
                s_outer,
                "SYMBOL",
                "Outer",
                Some((page_id, "$")),
                &[("key", Val::Str("f2-ov-outer".into()))],
            ),
            node_val(
                s_mid_inst,
                "INSTANCE",
                "MidSlot",
                Some((s_outer, "!")),
                &[(
                    "symbolData",
                    Val::Obj(Obj::from([
                        ("symbolID", s_mid.to_val()),
                        ("symbolOverrides", Val::Arr(vec![ov_entry])),
                    ])),
                )],
            ),
            node_val(
                s_inst,
                "INSTANCE",
                "UseOuter",
                Some((page_id, "%")),
                &[(
                    "symbolData",
                    Val::Obj(Obj::from([("symbolID", s_outer.to_val())])),
                )],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        src.set_nodes(src_nodes).unwrap();

        let kiwi = encode_subset_kiwi(&src, &[s_inst], 1, "f2-ov").unwrap();

        let (d_col, d_mid, d_leaf, d_outer, d_mid_inst) = (
            Guid(5, 1),
            Guid(5, 10),
            Guid(5, 11),
            Guid(5, 20),
            Guid(5, 21),
        );
        let mut dst = Document::open(fixture("stacks_wrap.fig")).unwrap();
        let dst_nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            make_color_var_collection(page_id, d_col, mode_id, "f2-ov-col"),
            node_val(
                d_mid,
                "SYMBOL",
                "Mid",
                Some((page_id, "\"")),
                &[("key", Val::Str("f2-ov-mid".into()))],
            ),
            node_val(
                d_leaf,
                leaf_kind,
                "Leaf",
                Some((d_mid, "!")),
                &[("overrideKey", leaf_key.to_val())],
            ),
            node_val(
                d_outer,
                "SYMBOL",
                "Outer",
                Some((page_id, "#")),
                &[("key", Val::Str("f2-ov-outer".into()))],
            ),
            node_val(
                d_mid_inst,
                "INSTANCE",
                "MidSlot",
                Some((d_outer, "!")),
                &[(
                    "symbolData",
                    Val::Obj(Obj::from([("symbolID", d_mid.to_val())])),
                )],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        dst.set_nodes(dst_nodes).unwrap();

        let (txn, pasted) = paste_kiwi_into(&dst, &kiwi, page_id, (0.0, 0.0)).unwrap();
        History::new(4).execute(&mut dst, txn).unwrap();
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
        let Value::Color(c) = Tokens::new(&dst).resolve(color_var, Some(mode_id)).unwrap() else {
            panic!("expected resolved COLOR value");
        };
        assert_eq!(c.num("r"), Some(1.0));
        assert_eq!(c.num("b"), Some(0.0));
    }
}

#[test]
fn rereview_finding3_non_swap_component_prop_assignments_checked_for_reuse() {
    let doc_id = Guid(0, 0);
    let page_id = Guid(0, 1);

    // ---- (a) Direct nested INSTANCE with TEXT/BOOL assignments ----
    {
        let (s_inner, s_t1, s_t2, s_outer, s_inner_inst, s_inst) = (
            Guid(1, 1),
            Guid(1, 2),
            Guid(1, 3),
            Guid(1, 10),
            Guid(1, 11),
            Guid(1, 20),
        );
        let (p1_s, p2_s, p3_s) = (Guid(10, 1), Guid(10, 2), Guid(10, 3));

        let mut src = Document::open(fixture("structure.fig")).unwrap();
        let src_nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            node_val(
                s_inner,
                "SYMBOL",
                "Inner",
                Some((page_id, "!")),
                &[
                    ("key", Val::Str("f3-inner".into())),
                    (
                        "componentPropDefs",
                        Val::Arr(vec![
                            text_prop_def(p1_s, "Title", "BaseTitle"),
                            text_prop_def(p2_s, "Sub", "BaseSub"),
                            bool_prop_def(p3_s, "ShowSub", true),
                        ]),
                    ),
                ],
            ),
            node_val(
                s_t1,
                "TEXT",
                "TitleLayer",
                Some((s_inner, "!")),
                &[
                    ("textData", text_data("BaseTitle")),
                    (
                        "componentPropRefs",
                        Val::Arr(vec![prop_ref_entry(p1_s, "TEXT_DATA")]),
                    ),
                ],
            ),
            node_val(
                s_t2,
                "TEXT",
                "SubLayer",
                Some((s_inner, "\"")),
                &[
                    ("textData", text_data("BaseSub")),
                    (
                        "componentPropRefs",
                        Val::Arr(vec![
                            prop_ref_entry(p2_s, "TEXT_DATA"),
                            prop_ref_entry(p3_s, "VISIBLE"),
                        ]),
                    ),
                ],
            ),
            node_val(
                s_outer,
                "SYMBOL",
                "Outer",
                Some((page_id, "\"")),
                &[("key", Val::Str("f3-outer".into()))],
            ),
            node_val(
                s_inner_inst,
                "INSTANCE",
                "Slot",
                Some((s_outer, "!")),
                &[
                    (
                        "symbolData",
                        Val::Obj(Obj::from([("symbolID", s_inner.to_val())])),
                    ),
                    (
                        "componentPropAssignments",
                        Val::Arr(vec![
                            text_prop_assign(p1_s, "CustomTitle"),
                            bool_prop_assign(p3_s, false),
                        ]),
                    ),
                ],
            ),
            node_val(
                s_inst,
                "INSTANCE",
                "UseOuter",
                Some((page_id, "#")),
                &[(
                    "symbolData",
                    Val::Obj(Obj::from([("symbolID", s_outer.to_val())])),
                )],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        src.set_nodes(src_nodes).unwrap();

        let kiwi = encode_subset_kiwi(&src, &[s_inst], 1, "f3-direct").unwrap();

        let (d_inner, d_t1, d_t2, d_extra_sym) = (Guid(5, 1), Guid(5, 2), Guid(5, 3), Guid(5, 4));
        let (p1_d, p2_d, p3_d) = (Guid(50, 1), Guid(50, 2), Guid(50, 3));
        let (d_outer_wrong_id, d_slot_wrong_id) = (Guid(5, 10), Guid(5, 11));
        let (d_outer_empty, d_slot_empty) = (Guid(5, 20), Guid(5, 21));
        let (d_outer_swap_kind, d_slot_swap_kind) = (Guid(5, 30), Guid(5, 31));
        let (d_outer_right, d_slot_right) = (Guid(5, 40), Guid(5, 41));

        let build_dst = |include_right: bool| {
            let mut nodes = vec![
                node_val(doc_id, "DOCUMENT", "Document", None, &[]),
                node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
                node_val(
                    d_inner,
                    "SYMBOL",
                    "Inner",
                    Some((page_id, "!")),
                    &[
                        ("key", Val::Str("f3-inner".into())),
                        (
                            "componentPropDefs",
                            Val::Arr(vec![
                                text_prop_def(p1_d, "Title", "BaseTitle"),
                                text_prop_def(p2_d, "Sub", "BaseSub"),
                                bool_prop_def(p3_d, "ShowSub", true),
                            ]),
                        ),
                    ],
                ),
                node_val(
                    d_t1,
                    "TEXT",
                    "TitleLayer",
                    Some((d_inner, "!")),
                    &[
                        ("textData", text_data("BaseTitle")),
                        (
                            "componentPropRefs",
                            Val::Arr(vec![prop_ref_entry(p1_d, "TEXT_DATA")]),
                        ),
                    ],
                ),
                node_val(
                    d_t2,
                    "TEXT",
                    "SubLayer",
                    Some((d_inner, "\"")),
                    &[
                        ("textData", text_data("BaseSub")),
                        (
                            "componentPropRefs",
                            Val::Arr(vec![
                                prop_ref_entry(p2_d, "TEXT_DATA"),
                                prop_ref_entry(p3_d, "VISIBLE"),
                            ]),
                        ),
                    ],
                ),
                node_val(d_extra_sym, "SYMBOL", "Extra", Some((page_id, "\"")), &[]),
                // Candidate 1: wrong prop defID (`p2_d` instead of `p1_d`).
                node_val(
                    d_outer_wrong_id,
                    "SYMBOL",
                    "Outer",
                    Some((page_id, "#")),
                    &[("key", Val::Str("f3-outer".into()))],
                ),
                node_val(
                    d_slot_wrong_id,
                    "INSTANCE",
                    "Slot",
                    Some((d_outer_wrong_id, "!")),
                    &[
                        (
                            "symbolData",
                            Val::Obj(Obj::from([("symbolID", d_inner.to_val())])),
                        ),
                        (
                            "componentPropAssignments",
                            Val::Arr(vec![
                                text_prop_assign(p2_d, "CustomTitle"),
                                bool_prop_assign(p3_d, false),
                            ]),
                        ),
                    ],
                ),
                // Candidate 2: no componentPropAssignments at all.
                node_val(
                    d_outer_empty,
                    "SYMBOL",
                    "Outer",
                    Some((page_id, "$")),
                    &[("key", Val::Str("f3-outer".into()))],
                ),
                node_val(
                    d_slot_empty,
                    "INSTANCE",
                    "Slot",
                    Some((d_outer_empty, "!")),
                    &[(
                        "symbolData",
                        Val::Obj(Obj::from([("symbolID", d_inner.to_val())])),
                    )],
                ),
                // Candidate 3: swap value vs non-swap value on `p1_d`.
                node_val(
                    d_outer_swap_kind,
                    "SYMBOL",
                    "Outer",
                    Some((page_id, "%")),
                    &[("key", Val::Str("f3-outer".into()))],
                ),
                node_val(
                    d_slot_swap_kind,
                    "INSTANCE",
                    "Slot",
                    Some((d_outer_swap_kind, "!")),
                    &[
                        (
                            "symbolData",
                            Val::Obj(Obj::from([("symbolID", d_inner.to_val())])),
                        ),
                        (
                            "componentPropAssignments",
                            Val::Arr(vec![
                                swap_prop_assign(p1_d, d_extra_sym),
                                bool_prop_assign(p3_d, false),
                            ]),
                        ),
                    ],
                ),
            ];
            if include_right {
                nodes.push(node_val(
                    d_outer_right,
                    "SYMBOL",
                    "Outer",
                    Some((page_id, "&")),
                    &[("key", Val::Str("f3-outer".into()))],
                ));
                nodes.push(node_val(
                    d_slot_right,
                    "INSTANCE",
                    "Slot",
                    Some((d_outer_right, "!")),
                    &[
                        (
                            "symbolData",
                            Val::Obj(Obj::from([("symbolID", d_inner.to_val())])),
                        ),
                        (
                            "componentPropAssignments",
                            Val::Arr(vec![
                                text_prop_assign(p1_d, "CustomTitle"),
                                bool_prop_assign(p3_d, false),
                            ]),
                        ),
                    ],
                ));
            }
            let mut dst = Document::open(fixture("structure.fig")).unwrap();
            dst.set_nodes(
                nodes
                    .into_iter()
                    .map(|v| Node::from_data(v).unwrap())
                    .collect(),
            )
            .unwrap();
            dst
        };

        let mut dst_bad = build_dst(false);
        let (txn, pasted) = paste_kiwi_into(&dst_bad, &kiwi, page_id, (0.0, 0.0)).unwrap();
        History::new(4).execute(&mut dst_bad, txn).unwrap();
        let pasted_outer = symbol_of(&dst_bad, pasted[0]);
        assert_ne!(
            pasted_outer, d_outer_wrong_id,
            "master assigning wrong non-swap defID must not be reused"
        );
        assert_ne!(
            pasted_outer, d_outer_empty,
            "master missing non-swap assignments must not be reused"
        );
        assert_ne!(
            pasted_outer, d_outer_swap_kind,
            "master with swap-vs-non-swap assignment mismatch must not be reused"
        );
        assert_eq!(
            resolved_texts(&dst_bad, pasted[0]),
            vec!["CustomTitle", "BaseSub"]
        );

        let mut dst_right = build_dst(true);
        let (txn, pasted) = paste_kiwi_into(&dst_right, &kiwi, page_id, (0.0, 0.0)).unwrap();
        History::new(4).execute(&mut dst_right, txn).unwrap();
        assert_eq!(
            symbol_of(&dst_right, pasted[0]),
            d_outer_right,
            "master with matching mapped non-swap defIDs must be reused"
        );
    }

    // ---- (b) Nested `symbolOverrides` carrying non-swap TEXT `componentPropAssignments` ----
    {
        let (s_leaf, s_leaf_t1, s_leaf_t2, s_mid, s_leaf_slot, s_outer, s_mid_slot, s_inst) = (
            Guid(1, 1),
            Guid(1, 2),
            Guid(1, 3),
            Guid(1, 10),
            Guid(1, 11),
            Guid(1, 20),
            Guid(1, 21),
            Guid(1, 30),
        );
        let leaf_slot_key = Guid(88, 1);
        let (p1_s, p2_s) = (Guid(11, 1), Guid(11, 2));

        let mut src = Document::open(fixture("structure.fig")).unwrap();
        let src_nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            node_val(
                s_leaf,
                "SYMBOL",
                "Leaf",
                Some((page_id, "!")),
                &[
                    ("key", Val::Str("f3-ov-leaf".into())),
                    (
                        "componentPropDefs",
                        Val::Arr(vec![
                            text_prop_def(p1_s, "Badge", "DefaultBadge"),
                            text_prop_def(p2_s, "Hint", "DefaultHint"),
                        ]),
                    ),
                ],
            ),
            node_val(
                s_leaf_t1,
                "TEXT",
                "BadgeText",
                Some((s_leaf, "!")),
                &[
                    ("textData", text_data("DefaultBadge")),
                    (
                        "componentPropRefs",
                        Val::Arr(vec![prop_ref_entry(p1_s, "TEXT_DATA")]),
                    ),
                ],
            ),
            node_val(
                s_leaf_t2,
                "TEXT",
                "HintText",
                Some((s_leaf, "\"")),
                &[
                    ("textData", text_data("DefaultHint")),
                    (
                        "componentPropRefs",
                        Val::Arr(vec![prop_ref_entry(p2_s, "TEXT_DATA")]),
                    ),
                ],
            ),
            node_val(
                s_mid,
                "SYMBOL",
                "Mid",
                Some((page_id, "\"")),
                &[("key", Val::Str("f3-ov-mid".into()))],
            ),
            node_val(
                s_leaf_slot,
                "INSTANCE",
                "LeafSlot",
                Some((s_mid, "!")),
                &[
                    ("overrideKey", leaf_slot_key.to_val()),
                    (
                        "symbolData",
                        Val::Obj(Obj::from([("symbolID", s_leaf.to_val())])),
                    ),
                ],
            ),
            node_val(
                s_outer,
                "SYMBOL",
                "Outer",
                Some((page_id, "#")),
                &[("key", Val::Str("f3-ov-outer".into()))],
            ),
            node_val(
                s_mid_slot,
                "INSTANCE",
                "MidSlot",
                Some((s_outer, "!")),
                &[(
                    "symbolData",
                    Val::Obj(Obj::from([
                        ("symbolID", s_mid.to_val()),
                        (
                            "symbolOverrides",
                            Val::Arr(vec![Val::Obj(Obj::from([
                                ("guidPath", guid_path(&[leaf_slot_key])),
                                (
                                    "componentPropAssignments",
                                    Val::Arr(vec![text_prop_assign(p1_s, "Urgent")]),
                                ),
                            ]))]),
                        ),
                    ])),
                )],
            ),
            node_val(
                s_inst,
                "INSTANCE",
                "UseOuter",
                Some((page_id, "$")),
                &[(
                    "symbolData",
                    Val::Obj(Obj::from([("symbolID", s_outer.to_val())])),
                )],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        src.set_nodes(src_nodes).unwrap();

        let kiwi = encode_subset_kiwi(&src, &[s_inst], 1, "f3-ov").unwrap();

        let (d_leaf, d_leaf_t1, d_leaf_t2, d_mid, d_leaf_slot) =
            (Guid(5, 1), Guid(5, 2), Guid(5, 3), Guid(5, 10), Guid(5, 11));
        let (p1_d, p2_d) = (Guid(51, 1), Guid(51, 2));
        let (d_outer_empty, d_mid_slot_empty) = (Guid(5, 20), Guid(5, 21));
        let (d_outer_wrong, d_mid_slot_wrong) = (Guid(5, 30), Guid(5, 31));
        let (d_outer_right, d_mid_slot_right) = (Guid(5, 40), Guid(5, 41));

        let build_dst = |include_right: bool| {
            let mut nodes = vec![
                node_val(doc_id, "DOCUMENT", "Document", None, &[]),
                node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
                node_val(
                    d_leaf,
                    "SYMBOL",
                    "Leaf",
                    Some((page_id, "!")),
                    &[
                        ("key", Val::Str("f3-ov-leaf".into())),
                        (
                            "componentPropDefs",
                            Val::Arr(vec![
                                text_prop_def(p1_d, "Badge", "DefaultBadge"),
                                text_prop_def(p2_d, "Hint", "DefaultHint"),
                            ]),
                        ),
                    ],
                ),
                node_val(
                    d_leaf_t1,
                    "TEXT",
                    "BadgeText",
                    Some((d_leaf, "!")),
                    &[
                        ("textData", text_data("DefaultBadge")),
                        (
                            "componentPropRefs",
                            Val::Arr(vec![prop_ref_entry(p1_d, "TEXT_DATA")]),
                        ),
                    ],
                ),
                node_val(
                    d_leaf_t2,
                    "TEXT",
                    "HintText",
                    Some((d_leaf, "\"")),
                    &[
                        ("textData", text_data("DefaultHint")),
                        (
                            "componentPropRefs",
                            Val::Arr(vec![prop_ref_entry(p2_d, "TEXT_DATA")]),
                        ),
                    ],
                ),
                node_val(
                    d_mid,
                    "SYMBOL",
                    "Mid",
                    Some((page_id, "\"")),
                    &[("key", Val::Str("f3-ov-mid".into()))],
                ),
                node_val(
                    d_leaf_slot,
                    "INSTANCE",
                    "LeafSlot",
                    Some((d_mid, "!")),
                    &[
                        ("overrideKey", leaf_slot_key.to_val()),
                        (
                            "symbolData",
                            Val::Obj(Obj::from([("symbolID", d_leaf.to_val())])),
                        ),
                    ],
                ),
                // Candidate 1: missing symbolOverrides assignment.
                node_val(
                    d_outer_empty,
                    "SYMBOL",
                    "Outer",
                    Some((page_id, "#")),
                    &[("key", Val::Str("f3-ov-outer".into()))],
                ),
                node_val(
                    d_mid_slot_empty,
                    "INSTANCE",
                    "MidSlot",
                    Some((d_outer_empty, "!")),
                    &[(
                        "symbolData",
                        Val::Obj(Obj::from([("symbolID", d_mid.to_val())])),
                    )],
                ),
                // Candidate 2: symbolOverrides assigns wrong defID (`p2_d`).
                node_val(
                    d_outer_wrong,
                    "SYMBOL",
                    "Outer",
                    Some((page_id, "$")),
                    &[("key", Val::Str("f3-ov-outer".into()))],
                ),
                node_val(
                    d_mid_slot_wrong,
                    "INSTANCE",
                    "MidSlot",
                    Some((d_outer_wrong, "!")),
                    &[(
                        "symbolData",
                        Val::Obj(Obj::from([
                            ("symbolID", d_mid.to_val()),
                            (
                                "symbolOverrides",
                                Val::Arr(vec![Val::Obj(Obj::from([
                                    ("guidPath", guid_path(&[leaf_slot_key])),
                                    (
                                        "componentPropAssignments",
                                        Val::Arr(vec![text_prop_assign(p2_d, "Urgent")]),
                                    ),
                                ]))]),
                            ),
                        ])),
                    )],
                ),
            ];
            if include_right {
                nodes.push(node_val(
                    d_outer_right,
                    "SYMBOL",
                    "Outer",
                    Some((page_id, "%")),
                    &[("key", Val::Str("f3-ov-outer".into()))],
                ));
                nodes.push(node_val(
                    d_mid_slot_right,
                    "INSTANCE",
                    "MidSlot",
                    Some((d_outer_right, "!")),
                    &[(
                        "symbolData",
                        Val::Obj(Obj::from([
                            ("symbolID", d_mid.to_val()),
                            (
                                "symbolOverrides",
                                Val::Arr(vec![Val::Obj(Obj::from([
                                    ("guidPath", guid_path(&[leaf_slot_key])),
                                    (
                                        "componentPropAssignments",
                                        Val::Arr(vec![text_prop_assign(p1_d, "Urgent")]),
                                    ),
                                ]))]),
                            ),
                        ])),
                    )],
                ));
            }
            let mut dst = Document::open(fixture("structure.fig")).unwrap();
            dst.set_nodes(
                nodes
                    .into_iter()
                    .map(|v| Node::from_data(v).unwrap())
                    .collect(),
            )
            .unwrap();
            dst
        };

        let mut dst_bad = build_dst(false);
        let (txn, pasted) = paste_kiwi_into(&dst_bad, &kiwi, page_id, (0.0, 0.0)).unwrap();
        History::new(4).execute(&mut dst_bad, txn).unwrap();
        let pasted_outer = symbol_of(&dst_bad, pasted[0]);
        assert_ne!(
            pasted_outer, d_outer_empty,
            "nested symbolOverrides TEXT assignment must not reuse master without that override"
        );
        assert_ne!(
            pasted_outer, d_outer_wrong,
            "nested symbolOverrides TEXT assignment must not reuse master assigning wrong defID"
        );
        assert_eq!(
            resolved_texts(&dst_bad, pasted[0]),
            vec!["Urgent", "DefaultHint"]
        );

        let mut dst_right = build_dst(true);
        let (txn, pasted) = paste_kiwi_into(&dst_right, &kiwi, page_id, (0.0, 0.0)).unwrap();
        History::new(4).execute(&mut dst_right, txn).unwrap();
        assert_eq!(
            symbol_of(&dst_right, pasted[0]),
            d_outer_right,
            "matching nested symbolOverrides TEXT assignment must be reused"
        );
    }
}

#[test]
fn rereview_finding4_materialized_prop_defs_backfill_type_name_and_strip_dangling_parent() {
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

    let parent_title = Guid(994, 1);
    let child_title = Guid(994, 2);
    let parent_sub = Guid(994, 3);
    let child_sub = Guid(994, 4);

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
            // Child defs omit `type` and `name`, inheriting them from `state_group`.
            Val::Obj(Obj::from([
                ("id", child_title.to_val()),
                ("parentPropDefId", parent_title.to_val()),
            ])),
            Val::Obj(Obj::from([
                ("id", child_sub.to_val()),
                ("parentPropDefId", parent_sub.to_val()),
            ])),
        ]),
    );
    wire.set_field(
        title_layer,
        "componentPropRefs",
        Val::Arr(vec![prop_ref_entry(child_title, "TEXT_DATA")]),
    );
    wire.set_field(
        subtitle_layer,
        "componentPropRefs",
        Val::Arr(vec![prop_ref_entry(child_sub, "TEXT_DATA")]),
    );
    src_doc.apply_txn(&wire).unwrap();

    // Copy ONLY the variant `SYMBOL` (its parent `STATE_GROUP` encloses the selected root, so
    // `encode_subset` cannot export `state_group` and must materialize both prop defs).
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

    // Instantiate pasted variant and verify SetComponentProp works by GUID AND by human name!
    let inst = run_ops(
        &mut dst_doc,
        &mut dst_hist,
        &[EditOp::InstantiateComponent {
            symbol: pasted_variant,
            parent: dst_page,
            x: 150.0,
            y: 0.0,
        }],
    )[0];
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
