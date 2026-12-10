//! Integration tests for `census`, `EditCore` (`Txn` / `History` / schema validation /
//! coalescing), and full cross-subsystem `EditOp` batch + undo round-tripping.

mod common;

use std::collections::HashSet;

use common::{fixture, open_doc, pos_of, run_ops, shape_op, size_of, text_op};
use figstudio_fig::census::CensusReport;
use figstudio_fig::edit::text_runs::TextStyleRunPatch;
use figstudio_fig::edit::vector_net::BooleanOp;
use figstudio_fig::edit::{
    EditOp, GuidAlloc, History, Txn, execute_edit_ops, execute_import_image, fractional,
};
use figstudio_fig::{Document, Obj, Val, intern};

#[test]
fn commit_then_undo_is_byte_for_byte_identical_across_modify_create_and_delete() {
    let mut doc = Document::open(fixture("structure.fig")).expect("open structure.fig");
    let baseline_msg = doc.encode_message().expect("baseline encode_message");
    let baseline_img_inst = doc.image_instance;

    let page = doc.pages[0];
    let first_frame = doc.children(page)[0];
    let mut alloc = GuidAlloc::for_document(&doc);
    let new_rect_id = alloc.next_guid();

    let mut rect_obj = Obj::new();
    rect_obj.insert("guid", new_rect_id.to_val());
    rect_obj.insert("type", Val::Enum(intern("RECTANGLE")));
    rect_obj.insert("name", Val::Str("Temp Rect".into()));
    rect_obj.insert("visible", Val::Bool(true));
    rect_obj.insert(
        "size",
        Val::Obj(Obj::from([
            ("x", Val::Float(120.0)),
            ("y", Val::Float(48.0)),
        ])),
    );
    rect_obj.insert(
        "parentIndex",
        Val::Obj(Obj::from([
            ("guid", page.to_val()),
            ("position", Val::Str(fractional::between(Some("~"), None))),
        ])),
    );

    let mut history = History::new(50);

    // Step 1: modify existing node + create new node + append a blob.
    let mut txn1 = Txn::new("Edit name and add rect");
    txn1.set_field(first_frame, "name", Val::Str("Renamed Frame".into()));
    txn1.set_field(first_frame, "opacity", Val::Float(0.75));
    txn1.create_node(new_rect_id, Val::Obj(rect_obj));
    txn1.add_blobs.push(vec![1, 2, 3, 4]);
    let dirty = history.execute(&mut doc, txn1).expect("apply txn1");
    assert!(dirty.pages.contains(&page));
    assert_eq!(
        doc.image_instance, baseline_img_inst,
        "node edits keep image_instance"
    );
    assert_eq!(doc.node(first_frame).unwrap().name, "Renamed Frame");
    assert!(doc.node(new_rect_id).is_some());

    // Step 2: delete an existing leaf node & undo both steps.
    let leaf = doc
        .nodes
        .iter()
        .find(|n| {
            n.kind != "DOCUMENT"
                && n.kind != "CANVAS"
                && doc.children(n.id).is_empty()
                && n.id != new_rect_id
        })
        .unwrap()
        .id;
    let mut txn2 = Txn::new("Delete leaf");
    txn2.delete_node(leaf);
    history.execute(&mut doc, txn2).expect("apply txn2");
    assert!(doc.node(leaf).is_none());

    // Undo Step 2 and Step 1 -> encoded message MUST match baseline byte-for-byte.
    history.undo(&mut doc).expect("undo 2").expect("had entry");
    assert!(doc.node(leaf).is_some());
    history.undo(&mut doc).expect("undo 1").expect("had entry");
    assert!(doc.node(new_rect_id).is_none());

    let restored_msg = doc.encode_message().expect("restored encode_message");
    assert_eq!(
        restored_msg, baseline_msg,
        "encode_message after undo must be byte-for-byte identical to the original"
    );

    // Redo brings both edits back cleanly.
    history.redo(&mut doc).expect("redo 1").expect("had redo");
    assert_eq!(doc.node(first_frame).unwrap().name, "Renamed Frame");
    history.redo(&mut doc).expect("redo 2").expect("had redo");
    assert!(doc.node(leaf).is_none());

    // Step 3: a single Modify patch that both unsets and sets a previously-absent field must
    // still undo back to absent (touched_keys deduplication).
    assert!(doc.node(new_rect_id).unwrap().data.get("locked").is_none());
    let mut txn3 = Txn::new("unset and set");
    txn3.modify(
        new_rect_id,
        Obj::from([("locked", Val::Bool(true))]),
        vec!["locked".into()],
    );
    history.execute(&mut doc, txn3).unwrap();
    assert_eq!(
        doc.node(new_rect_id).unwrap().data.flag("locked"),
        Some(true)
    );
    history.undo(&mut doc).unwrap().expect("undo 3");
    assert!(
        doc.node(new_rect_id).unwrap().data.get("locked").is_none(),
        "undo left a field set when one patch both unset and set it"
    );
}

#[test]
fn schema_validation_rejects_bad_field_or_type_atomically() {
    let mut doc = Document::open(fixture("structure.fig")).expect("open");
    let before = doc.encode_message().unwrap();
    let target = doc.children(doc.pages[0])[0];

    // Unknown top-level field name
    let mut bad1 = Txn::new("Bad field");
    bad1.set_field(target, "nonExistentFigmaFieldXYZ", Val::Bool(true));
    assert!(doc.apply_txn(&bad1).is_err());

    // Wrong field type (`opacity` expects float, given string)
    let mut bad2 = Txn::new("Bad type");
    bad2.set_field(target, "opacity", Val::Str("not-a-float".into()));
    assert!(doc.apply_txn(&bad2).is_err());

    // Invalid enum variant
    let mut bad3 = Txn::new("Bad enum");
    bad3.set_field(target, "stackMode", Val::Enum(intern("DIAGONAL_SPIRAL")));
    assert!(doc.apply_txn(&bad3).is_err());

    // Unknown field inside a Kiwi Struct (`size` has only `x` and `y`)
    let mut bad4 = Txn::new("Bad struct field");
    bad4.set_field(
        target,
        "size",
        Val::Obj(Obj::from([
            ("x", Val::Float(1.0)),
            ("y", Val::Float(1.0)),
            ("bogus", Val::Float(1.0)),
        ])),
    );
    assert!(doc.apply_txn(&bad4).is_err());

    // Document must remain completely unchanged.
    assert_eq!(doc.encode_message().unwrap(), before);
}

#[test]
fn coalesced_drag_gestures_collapse_into_single_undo_step() {
    let mut doc = Document::open(fixture("structure.fig")).expect("open");
    let baseline = doc.encode_message().unwrap();
    let target = doc.children(doc.pages[0])[0];
    let mut history = History::new(50);

    for step in 1..=5 {
        let mut t = Txn::new("Move").with_coalesce("drag:move:1");
        t.set_field(
            target,
            "transform",
            Val::Obj(Obj::from([
                ("m00", Val::Float(1.0)),
                ("m01", Val::Float(0.0)),
                ("m02", Val::Float(f64::from(step * 10))),
                ("m10", Val::Float(0.0)),
                ("m11", Val::Float(1.0)),
                ("m12", Val::Float(f64::from(step * 5))),
            ])),
        );
        history.execute(&mut doc, t).unwrap();
    }
    assert_eq!(
        history.undo_len(),
        1,
        "5 drag frames coalesce into 1 undo step"
    );
    history.undo(&mut doc).unwrap();
    assert_eq!(doc.encode_message().unwrap(), baseline);
}

/// `Txn::prepend_earlier_inverse` must let `earlier_inv` supersede `later_inv` on image
/// hashes so coalesced image edits undo back to the exact pre-coalesce state and redo cleanly.
#[test]
fn coalesced_txn_image_undo_restores_original_state() {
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

#[test]
fn census_scans_fixtures_without_leaking_layer_names() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");

    // Seed unique sentinel layer name, text content, and image hash so any privacy leak in
    // `CensusReport` markdown or JSON output is caught immediately.
    let sentinel_layer = "SENTINEL_PRIVATE_LAYER_9f2a7c";
    let sentinel_text = "SENTINEL_PRIVATE_TEXT_BODY_8b3e1d";
    let sentinel_hash = "deadbeef0123456789abcdef0123456789abcdef";

    let target = doc.children(page)[0];
    run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::Rename {
                target,
                name: sentinel_layer.into(),
            },
            text_op(page, 0.0, 0.0, sentinel_text),
        ],
    );
    doc.images
        .insert(sentinel_hash.to_owned(), b"fake-image".to_vec());

    let mut census = CensusReport::default();
    census.add_document(&doc).expect("census");
    assert!(census.total_nodes > 0);
    assert!(!census.stack_modes.is_empty());
    assert!(census.total_images >= 1);

    let md = census.to_markdown();
    let json = census.to_json().expect("census JSON");
    assert!(md.contains("Auto-Layout Stack Modes"));

    for (label, output) in [("markdown", &md), ("json", &json)] {
        for secret in [sentinel_layer, sentinel_text, sentinel_hash] {
            assert!(
                !output.contains(secret),
                "census {label} leaked private sentinel {secret:?}"
            );
        }
    }

    // Non-trivial fixture layer names (excluding schema identifiers and generic heading words)
    // must also never appear in census outputs.
    let schema = doc.decoded_schema().expect("schema");
    let mut schema_tokens: HashSet<&str> = HashSet::new();
    for def in &schema.defs {
        schema_tokens.insert(def.name.as_str());
        for f in &def.fields {
            schema_tokens.insert(f.name.as_str());
        }
    }
    let mut checked_fixture_names = 0usize;
    for node in &doc.nodes {
        let name = node.name.as_str();
        if node.kind == "DOCUMENT"
            || node.kind == "CANVAS"
            || name == sentinel_layer
            || name.len() < 4
            || schema_tokens.contains(name)
        {
            continue;
        }
        checked_fixture_names += 1;
        assert!(
            !md.contains(name) && !json.contains(name),
            "census leaked fixture layer name {name:?}"
        );
    }
    assert!(
        checked_fixture_names > 0,
        "expected at least one non-trivial fixture layer name to verify"
    );
}

#[test]
fn end_to_end_batch_creates_autolayout_card_with_rich_text_component_and_undo() {
    let (mut doc, page, mut history) = open_doc("stacks_wrap.fig");
    let baseline = doc.encode_message().unwrap();

    // 1. Dry-run first: must leave document untouched while reporting created IDs.
    let create_ops = vec![EditOp::CreateShape {
        id: None,
        kind: "FRAME".into(),
        parent: page,
        name: Some("Card".into()),
        x: 50.0,
        y: 80.0,
        width: 320.0,
        height: 40.0,
        corner_radius: 12.0,
        fill_hex: Some("#FFFFFF".into()),
        count: None,
        star_inner_scale: None,
    }];
    let (dry, _) =
        execute_edit_ops(&mut doc, &mut history, &create_ops, Some("Dry"), None, true).unwrap();
    assert!(!dry.applied);
    assert_eq!(dry.created_ids.len(), 1);
    assert_eq!(doc.encode_message().unwrap(), baseline);

    // 2. Commit frame + configure Auto-Layout + add child badge & rich text.
    let card_id = run_ops(&mut doc, &mut history, &create_ops)[0];
    let created = run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetAutoLayout {
                target: card_id,
                mode: "HORIZONTAL".into(),
                spacing: Some(16.0),
                counter_spacing: None,
                padding: Some([12.0, 16.0, 12.0, 16.0]),
                primary_sizing: Some("FIXED".into()),
                counter_sizing: Some("HUG".into()),
                primary_align: Some("MIN".into()),
                counter_align: Some("CENTER".into()),
                wrap: Some(false),
            },
            EditOp::CreateShape {
                id: None,
                kind: "ROUNDED_RECTANGLE".into(),
                parent: card_id,
                name: Some("Badge".into()),
                x: 0.0,
                y: 0.0,
                width: 32.0,
                height: 32.0,
                corner_radius: 8.0,
                fill_hex: Some("#2563EB".into()),
                count: None,
                star_inner_scale: None,
            },
            EditOp::CreateText {
                id: None,
                parent: card_id,
                x: 0.0,
                y: 0.0,
                characters: "Hello Figma".into(),
                font_family: "Inter".into(),
                font_style: "Regular".into(),
                font_size: 16.0,
                fill_hex: "#111827".into(),
            },
        ],
    );
    let (badge_id, text_id) = (created[0], created[1]);

    // Auto-Layout derive pass placed Badge at x=16 and Text at x=16+32+16=64,
    // and hugged Card height to 12 + 32 + 12 = 56.
    let card_h = size_of(&doc, card_id).1;
    assert!(
        (card_h - 56.0).abs() < 1e-2,
        "expected card HUG height 56, got {card_h}"
    );
    let text_x = pos_of(&doc, text_id).0;
    assert!(
        (text_x - 64.0).abs() < 1e-2,
        "expected text x=64, got {text_x}"
    );

    // 3. Apply rich text style run + fill style + convert card to component + instantiate, override & detach.
    let style_id = run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::StyleTextRange {
                target: text_id,
                utf16_start: 6,
                utf16_end: 11,
                style: TextStyleRunPatch {
                    font_style: Some("Bold".into()),
                    fill_hex: Some("#DC2626".into()),
                    ..Default::default()
                },
            },
            EditOp::CreateFillStyle {
                name: "Brand/Primary".into(),
                hex: "#10B981".into(),
            },
        ],
    )[0];

    let inst_id = run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::BindStyle {
                target: badge_id,
                slot: "fill".into(),
                style: Some(style_id),
            },
            EditOp::CreateComponent { frame: card_id },
            EditOp::InstantiateComponent {
                symbol: card_id,
                parent: page,
                x: 50.0,
                y: 180.0,
            },
        ],
    )[0];
    assert_eq!(doc.node(card_id).unwrap().kind, "SYMBOL");
    assert_eq!(doc.node(inst_id).unwrap().kind, "INSTANCE");

    let text_ov_key = doc.node(text_id).unwrap().override_key();
    let detached_id = run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetInstanceOverride {
                fields: None,
                instance: inst_id,
                override_path: vec![text_ov_key],
                characters: Some("Overridden Copy".into()),
                visible: None,
                fill_hex: None,
                opacity: None,
            },
            EditOp::DetachInstance { instance: inst_id },
        ],
    )[0];
    assert!(doc.node(inst_id).is_none());
    assert_eq!(doc.node(detached_id).unwrap().kind, "FRAME");
    assert_eq!(doc.children(detached_id).len(), 2);

    // 4. Image import + Boolean combine + round-trip archive serialization verification.
    let (img_hash, _) =
        execute_import_image(&mut doc, &mut history, b"\x89PNG\r\n\x1a\nfake".to_vec()).unwrap();
    let circles = run_ops(
        &mut doc,
        &mut history,
        &[
            shape_op(
                "ELLIPSE",
                page,
                Some("Circle A"),
                [400.0, 80.0, 80.0, 80.0],
                Some("#F59E0B"),
            ),
            shape_op(
                "ELLIPSE",
                page,
                Some("Circle B"),
                [440.0, 80.0, 80.0, 80.0],
                Some("#EF4444"),
            ),
        ],
    );
    let (ca, cb) = (circles[0], circles[1]);
    let bool_id = run_ops(
        &mut doc,
        &mut history,
        &[
            EditOp::SetImageFill {
                target: ca,
                sha1_hex: img_hash,
                scale_mode: "FILL".into(),
                opacity: 1.0,
            },
            EditOp::BooleanCombine {
                operation: BooleanOp::Union,
                targets: vec![ca, cb],
                ordered: true,
                name: Some("Merged Circles".into()),
            },
        ],
    )[0];
    assert_eq!(doc.node(bool_id).unwrap().kind, "BOOLEAN_OPERATION");

    let saved_bytes = doc.to_bytes().expect("to_bytes after complex edits");
    let reopened = Document::from_bytes(&saved_bytes).expect("reopen edited .fig");
    assert!(reopened.node(detached_id).is_some());

    // Undo every single step -> byte-for-byte identical to the original document.
    while history.undo(&mut doc).unwrap().is_some() {}
    assert_eq!(doc.encode_message().unwrap(), baseline);
}
