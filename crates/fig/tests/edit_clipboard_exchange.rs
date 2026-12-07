//! Integration tests for clipboard HTML/Kiwi exchange, image transport, lazy export
//! verification, and repeated-paste component property preservation.

mod common;

use common::{
    component_with_instance, create_shape, create_text, fixture, open_doc, resolved_texts, run_ops,
    shape_op, swap_prop_def, swap_prop_ref, text_prop_assignment, text_prop_def, text_prop_ref,
};
use figstudio_fig::clipboard::{
    decode_clipboard_html, encode_clipboard_html, encode_subset_kiwi, paste_kiwi_into,
};
use figstudio_fig::edit::{EditOp, History, Txn, execute_edit_ops, execute_paste_html};
use figstudio_fig::resolve::symbol_id;
use figstudio_fig::{Document, Guid, Obj, Val};

fn shape(kind: &str, parent: Guid, x: f64, y: f64) -> EditOp {
    shape_op(kind, parent, None, [x, y, 40.0, 30.0], None)
}

/// The first node in `doc` with an image fill, and its image hash.
fn image_node(doc: &Document) -> (Guid, String) {
    doc.nodes
        .iter()
        .find_map(|n| {
            n.data.get("fillPaints")?.items().iter().find_map(|p| {
                let h = p.path(&["image", "hash"])?.as_bytes()?;
                Some((n.id, h.iter().map(|b| format!("{b:02x}")).collect()))
            })
        })
        .expect("an image fill in the fixture")
}

#[test]
fn t10_paste_into_autolayout_frame_undoes_in_a_single_step() {
    let mut doc = Document::open(fixture("structure.fig")).unwrap();
    let page = doc.pages[0];
    let child_to_copy = doc.children(page)[0];
    let html = encode_clipboard_html(&doc, &[child_to_copy], 1, None, None).unwrap();

    let mut history = History::new(20);
    let (rep, _) = execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::CreateShape {
            id: None,
            kind: "FRAME".into(),
            parent: page,
            name: Some("Paste AL Target".into()),
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
            corner_radius: 0.0,
            fill_hex: None,
            count: None,
            star_inner_scale: None,
        }],
        None,
        None,
        false,
    )
    .unwrap();
    let al_frame = rep.created_ids[0];
    execute_edit_ops(
        &mut doc,
        &mut history,
        &[EditOp::SetAutoLayout {
            target: al_frame,
            mode: "VERTICAL".into(),
            spacing: Some(8.0),
            counter_spacing: None,
            padding: Some([12.0, 12.0, 12.0, 12.0]),
            primary_sizing: Some("HUG".into()),
            counter_sizing: Some("HUG".into()),
            primary_align: None,
            counter_align: None,
            wrap: None,
        }],
        None,
        None,
        false,
    )
    .unwrap();

    let count_before_paste = doc.nodes.len();
    let undo_before_paste = history.undo_len();
    let (roots, _) =
        execute_paste_html(&mut doc, &mut history, &html, al_frame, (0.0, 0.0)).unwrap();
    assert_eq!(roots.len(), 1);
    assert_eq!(
        history.undo_len(),
        undo_before_paste + 1,
        "paste + auto-layout must record a single undo entry"
    );
    history.undo(&mut doc).unwrap();
    assert_eq!(doc.nodes.len(), count_before_paste);
}

#[test]
fn t20_clipboard_html_entity_decoding_does_not_double_decode_amp_lt() {
    let doc = Document::open(fixture("structure.fig")).unwrap();
    let child = doc.children(doc.pages[0])[0];
    let html = encode_clipboard_html(&doc, &[child], 1, Some("a&lt;b"), None).unwrap();
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD;
    let raw_kiwi = decode_clipboard_html(&html).unwrap().kiwi_bytes;
    let meta_json = r#"{"fileKey":"keep&lt;literal","pasteID":1,"dataType":"scene"}"#;
    let meta_b64 = b64.encode(meta_json.as_bytes());
    let kiwi_b64 = b64.encode(&raw_kiwi);
    let spoofed = format!(
        "<span data-metadata=\"&amp;lt;!--(figmeta)GARBAGE(/figmeta)--&amp;gt;\"></span><span data-metadata=\"&lt;!--(figmeta){meta_b64}(/figmeta)--&gt;\"></span><span data-buffer=\"&lt;!--(figma){kiwi_b64}(/figma)--&gt;\"></span>"
    );
    let decoded =
        decode_clipboard_html(&spoofed).expect("must ignore &amp;lt;!-- and decode real &lt;!--");
    assert_eq!(decoded.meta.file_key, "keep&lt;literal");
}

#[test]
fn copy_to_another_document_carries_the_image_bytes() {
    for lazy in [false, true] {
        let src_path = fixture("structure.fig");
        let src = if lazy {
            Document::open_lazy(&src_path).unwrap()
        } else {
            Document::open(&src_path).unwrap()
        };
        let (node, hash) = image_node(&src);
        let html = encode_clipboard_html(&src, &[node], 1, None, Some(&src_path)).unwrap();

        let mut dst = Document::open(fixture("corners.fig")).unwrap();
        assert!(!dst.images.contains_key(&hash));
        let page = dst.pages[0];
        let mut history = History::new(5);
        execute_paste_html(&mut dst, &mut history, &html, page, (0.0, 0.0)).unwrap();
        assert!(
            dst.images.contains_key(&hash),
            "lazy={lazy}: image bytes lost"
        );
        let reopened = Document::from_bytes(&dst.to_bytes().unwrap()).unwrap();
        assert!(
            reopened.images.contains_key(&hash),
            "lazy={lazy}: not saved"
        );
    }
}

#[test]
fn pasted_image_bytes_must_match_their_hash() {
    let src = Document::open(fixture("structure.fig")).unwrap();
    let (node, hash) = image_node(&src);
    let html = encode_clipboard_html(&src, &[node], 1, None, None).unwrap();
    // Swap the carried bytes for others under the same hash.
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD;
    let start = html.find("(figstudio-images)").unwrap() + "(figstudio-images)".len();
    let end = html.find("(/figstudio-images)").unwrap();
    let forged = serde_json::json!({ hash: b64.encode(b"not the image") });
    let forged = b64.encode(serde_json::to_vec(&forged).unwrap());
    let html = format!("{}{forged}{}", &html[..start], &html[end..]);
    let mut dst = Document::open(fixture("corners.fig")).unwrap();
    let page = dst.pages[0];
    let mut history = History::new(5);
    assert!(execute_paste_html(&mut dst, &mut history, &html, page, (0.0, 0.0)).is_err());
}

#[test]
fn a_second_paste_reusing_a_master_maps_overrides_to_its_nodes() {
    let mut src = Document::open(fixture("structure.fig")).unwrap();
    let mut history = History::new(20);
    let (master, text, instance) = component_with_instance(&mut src, &mut history);
    let mut key = Txn::new("key");
    key.set_field(master, "key", Val::Str("round2-test-key".into()));
    src.apply_txn(&key).unwrap();
    let text_key = src.node(text).unwrap().override_key();
    run_ops(
        &mut src,
        &mut history,
        &[EditOp::SetInstanceOverride {
            instance,
            override_path: vec![text_key],
            characters: Some("Override".into()),
            visible: None,
            fill_hex: None,
            opacity: None,
        }],
    );
    let html = encode_clipboard_html(&src, &[instance], 1, None, None).unwrap();

    let mut dst = Document::open(fixture("corners.fig")).unwrap();
    let page = dst.pages[0];
    let mut h = History::new(20);
    // Shift the target's guid numbering away from the source's.
    let shifts: Vec<EditOp> = (0..5)
        .map(|i| shape("RECTANGLE", page, f64::from(i) * 50.0, 0.0))
        .collect();
    run_ops(&mut dst, &mut h, &shifts);
    let (first, _) = execute_paste_html(&mut dst, &mut h, &html, page, (0.0, 0.0)).unwrap();
    let (second, _) = execute_paste_html(&mut dst, &mut h, &html, page, (0.0, 0.0)).unwrap();
    let symbol = |id: Guid| {
        dst.node(id)
            .unwrap()
            .data
            .path(&["symbolData", "symbolID"])
            .and_then(Val::as_guid)
    };
    let paths = |id: Guid| -> Vec<Vec<Guid>> {
        dst.node(id)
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
            .collect()
    };
    assert_eq!(symbol(first[0]), symbol(second[0]), "the master is reused");
    assert_eq!(
        paths(first[0]),
        paths(second[0]),
        "overrides miss the reused master"
    );
}

#[test]
fn lazy_clipboard_export_rejects_missing_source_and_preserves_undeclared_policy() {
    use figstudio_fig::archive;
    use figstudio_fig::clipboard::encode_clipboard_html_with_reader;
    use std::io::Cursor;

    let src_path = fixture("structure.fig");
    let lazy = Document::open_lazy(&src_path).unwrap();
    let (img_node, hash) = image_node(&lazy);
    let eager = Document::open(&src_path).unwrap();
    let raw_archive = std::fs::read(&src_path).unwrap();

    assert!(
        encode_clipboard_html(&lazy, &[img_node], 1, None, None).is_err(),
        "copying a known lazy asset without a lazy source must fail rather than drop it"
    );
    let missing_path = std::env::temp_dir().join("figstudio-nonexistent-lazy-source.fig");
    assert!(
        encode_clipboard_html(&lazy, &[img_node], 1, None, Some(&missing_path)).is_err(),
        "copying a known lazy asset with an unreadable source path must fail"
    );
    assert!(
        encode_clipboard_html_with_reader(&lazy, &[img_node], 1, None, None).is_err(),
        "copying a known lazy asset with None reader must fail"
    );
    let fail_reader = |_entry: &archive::Entry| None;
    assert!(
        encode_clipboard_html_with_reader(&lazy, &[img_node], 1, None, Some(&fail_reader)).is_err(),
        "copying a known lazy asset when reader returns None must fail"
    );
    let ok_reader = |entry: &archive::Entry| {
        archive::read_entry(&mut Cursor::new(raw_archive.as_slice()), entry).ok()
    };
    let html_with_reader =
        encode_clipboard_html_with_reader(&lazy, &[img_node], 1, None, Some(&ok_reader)).unwrap();
    let decoded = figstudio_fig::clipboard::decode_clipboard_html(&html_with_reader).unwrap();
    assert_eq!(
        decoded
            .images
            .iter()
            .find(|(h, _)| h == &hash)
            .map(|(_, b)| b.as_slice()),
        Some(eager.images[&hash].as_slice())
    );

    // Undeclared/missing hash policy: a node whose fill hash is in neither `images` nor
    // `lazy_images` (like broken_images.fig 1:3) exports cleanly with no fabricated bytes.
    let broken = Document::open(fixture("broken_images.fig")).unwrap();
    let missing_node = Guid(1, 3);
    let html = encode_clipboard_html(&broken, &[missing_node], 1, None, None)
        .expect("undeclared/missing image hash should still export Figma clipboard markup");
    let payload = figstudio_fig::clipboard::decode_clipboard_html(&html).unwrap();
    assert!(
        payload.images.is_empty(),
        "undeclared/missing hash must not fabricate image bytes"
    );
}

#[test]
fn lazy_clipboard_export_verifies_source_identity_and_image_entries() {
    use figstudio_fig::archive;
    use figstudio_fig::clipboard::encode_clipboard_html_with_reader;
    use std::io::{Cursor, Write};

    let base = Document::open(fixture("structure.fig")).unwrap();
    let (img_node, _orig_hash) = image_node(&base);

    let build_archive = |img_bytes: &[u8], method: zip::CompressionMethod| -> (Vec<u8>, String) {
        let hash = figstudio_fig::sha1::sha1_hex(img_bytes);
        let hash_bytes = hex::decode(&hash).unwrap();
        let mut doc = base.clone();
        let mut fills = doc
            .node(img_node)
            .unwrap()
            .data
            .get("fillPaints")
            .unwrap()
            .items()
            .to_vec();
        for fill in &mut fills {
            if let Some(mut img_obj) = fill.get("image").cloned()
                && img_obj.get("hash").and_then(Val::as_bytes).is_some()
            {
                img_obj.set("hash", Val::Bytes(hash_bytes.clone()));
                fill.set("image", img_obj);
            }
        }
        let mut txn = Txn::new("set image hash");
        txn.set_field(img_node, "fillPaints", Val::Arr(fills));
        doc.apply_txn(&txn).unwrap();
        let canvas = doc.encode_canvas().unwrap();

        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let img_opts = zip::write::SimpleFileOptions::default().compression_method(method);
        z.start_file(format!("images/{hash}"), img_opts).unwrap();
        z.write_all(img_bytes).unwrap();
        z.start_file("canvas.fig", stored).unwrap();
        z.write_all(&canvas).unwrap();
        (z.finish().unwrap().into_inner(), hash)
    };
    let img_a = vec![0x11u8; 4096];
    let img_b = vec![0x22u8; 4096];
    let (bytes_a, hash_a) = build_archive(&img_a, zip::CompressionMethod::Stored);
    let (bytes_b, _hash_b) = build_archive(&img_b, zip::CompressionMethod::Stored);

    let dir = tempfile::tempdir().unwrap();
    let src_path = dir.path().join("source.fig");
    std::fs::write(&src_path, &bytes_a).unwrap();

    let lazy_a = Document::open_lazy(&src_path).unwrap();
    let entry_a = lazy_a.lazy_images.get(&hash_a).unwrap().clone();

    // 1. Swapping the source file on disk with another same-length/same-offset archive must fail.
    std::fs::write(&src_path, &bytes_b).unwrap();
    assert!(
        encode_clipboard_html(&lazy_a, &[img_node], 1, None, Some(&src_path)).is_err(),
        "swapped source archive on disk must be rejected before exporting clipboard bytes"
    );

    // 2. Flipping one byte inside the stored image entry of the original archive must fail CRC.
    let mut corrupt_a = bytes_a.clone();
    let hdr_start = usize::try_from(entry_a.header_offset).unwrap();
    let hdr: [u8; 30] = corrupt_a[hdr_start..hdr_start + 30].try_into().unwrap();
    let data_start = usize::try_from(entry_a.data_start(&hdr).unwrap()).unwrap();
    corrupt_a[data_start + 17] ^= 0xFF;
    std::fs::write(&src_path, &corrupt_a).unwrap();
    assert!(
        encode_clipboard_html(&lazy_a, &[img_node], 1, None, Some(&src_path)).is_err(),
        "corrupted stored image payload must fail CRC verification on clipboard export"
    );
    assert!(
        archive::read_entry(&mut Cursor::new(&corrupt_a), &entry_a).is_err(),
        "archive::read_entry must reject corrupted stored entry"
    );

    // 3. Deflated entry corruption must also be caught by Entry::decode / read_entry.
    let deflated_pattern: Vec<u8> = b"DEFLATED-IMG-TEST"
        .iter()
        .copied()
        .cycle()
        .take(4096)
        .collect();
    let (bytes_def, hash_def) = build_archive(&deflated_pattern, zip::CompressionMethod::Deflated);
    let mut corrupt_def = bytes_def.clone();
    let entries_def =
        archive::read_entries(&mut Cursor::new(&bytes_def), bytes_def.len() as u64).unwrap();
    let entry_def = entries_def
        .iter()
        .find(|e| e.name == format!("images/{hash_def}"))
        .unwrap();
    let def_hdr: [u8; 30] = corrupt_def
        [entry_def.header_offset as usize..entry_def.header_offset as usize + 30]
        .try_into()
        .unwrap();
    let def_start = entry_def.data_start(&def_hdr).unwrap() as usize;
    corrupt_def[def_start + 8] ^= 0xFF;
    assert!(
        archive::read_entry(&mut Cursor::new(&corrupt_def), entry_def).is_err(),
        "archive::read_entry must reject corrupted deflated entry"
    );

    // 4. Custom LazyImageReader returning wrong-CRC or wrong-length bytes must fail.
    let wrong_crc_reader = |_entry: &archive::Entry| Some(img_b.clone());
    assert!(
        encode_clipboard_html_with_reader(&lazy_a, &[img_node], 1, None, Some(&wrong_crc_reader))
            .is_err(),
        "custom lazy reader returning mismatched bytes must be rejected"
    );
    let wrong_len_reader = |_entry: &archive::Entry| Some(img_a[..100].to_vec());
    assert!(
        encode_clipboard_html_with_reader(&lazy_a, &[img_node], 1, None, Some(&wrong_len_reader))
            .is_err(),
        "custom lazy reader returning truncated bytes must be rejected"
    );
}

/// Claim (A): pasting the same instance twice into a target document so the second paste reuses
/// the keyed master imported by the first paste must carry the property-definition mapping so
/// non-default component property assignments survive on both copies.
#[test]
fn repeated_paste_reusing_imported_master_preserves_non_default_component_properties() {
    let (mut src, src_page, mut src_hist) = open_doc("structure.fig");

    let master = create_shape(
        &mut src,
        &mut src_hist,
        "FRAME",
        src_page,
        [0.0, 0.0, 140.0, 44.0],
    );
    let label = create_text(&mut src, &mut src_hist, master, "DefaultLabel");
    run_ops(
        &mut src,
        &mut src_hist,
        &[EditOp::CreateComponent { frame: master }],
    );

    let prop_id = Guid(970, 1);
    let mut setup = Txn::new("seed keyed master prop");
    setup.set_field(master, "key", Val::Str("shared-card-key-r9".into()));
    setup.set_field(
        master,
        "componentPropDefs",
        Val::Arr(vec![text_prop_def(prop_id, "Label", "DefaultLabel")]),
    );
    setup.set_field(label, "componentPropRefs", text_prop_ref(prop_id));
    src.apply_txn(&setup).unwrap();

    let src_inst = run_ops(
        &mut src,
        &mut src_hist,
        &[EditOp::InstantiateComponent {
            symbol: master,
            parent: src_page,
            x: 180.0,
            y: 0.0,
        }],
    )[0];
    let mut assign = Txn::new("assign non-default label");
    assign.set_field(
        src_inst,
        "componentPropAssignments",
        Val::Arr(vec![text_prop_assignment(prop_id, "CustomLabel")]),
    );
    src.apply_txn(&assign).unwrap();
    assert_eq!(resolved_texts(&src, src_inst), vec!["CustomLabel"]);

    let kiwi = encode_subset_kiwi(&src, &[src_inst], 1, "src-file").unwrap();

    let (mut dst, dst_page, mut dst_hist) = open_doc("stacks_wrap.fig");
    let (txn1, roots1) = paste_kiwi_into(&dst, &kiwi, dst_page, (0.0, 0.0)).unwrap();
    dst_hist.execute(&mut dst, txn1).unwrap();
    let paste1 = roots1[0];
    let master_after_1 = symbol_id(&dst.node(paste1).unwrap().data).unwrap();

    let (txn2, roots2) = paste_kiwi_into(&dst, &kiwi, dst_page, (0.0, 80.0)).unwrap();
    dst_hist.execute(&mut dst, txn2).unwrap();
    let paste2 = roots2[0];
    let master_after_2 = symbol_id(&dst.node(paste2).unwrap().data).unwrap();

    assert_eq!(
        master_after_2, master_after_1,
        "second paste should reuse the unambiguous imported master"
    );
    assert_eq!(resolved_texts(&dst, paste1), vec!["CustomLabel"]);
    assert_eq!(
        resolved_texts(&dst, paste2),
        vec!["CustomLabel"],
        "second paste reusing imported master must preserve non-default property assignment"
    );
}

/// Claim (A, ambiguity): when a reused candidate master has ambiguous `componentPropDefs`
/// (same type and name, no distinguishing ID or binding), paste must import a fresh master
/// instead of reusing and dropping/misbinding assignments.
#[test]
fn repeated_paste_with_ambiguous_prop_defs_imports_fresh_master() {
    let (mut src, src_page, mut src_hist) = open_doc("structure.fig");

    let master = create_shape(
        &mut src,
        &mut src_hist,
        "FRAME",
        src_page,
        [0.0, 0.0, 140.0, 44.0],
    );
    let _label = create_text(&mut src, &mut src_hist, master, "Static");
    run_ops(
        &mut src,
        &mut src_hist,
        &[EditOp::CreateComponent { frame: master }],
    );

    let prop_a = Guid(971, 1);
    let prop_b = Guid(971, 2);
    let mut setup = Txn::new("seed ambiguous unbound props");
    setup.set_field(master, "key", Val::Str("ambig-card-key-r9".into()));
    setup.set_field(
        master,
        "componentPropDefs",
        Val::Arr(vec![
            text_prop_def(prop_a, "Note", "A"),
            text_prop_def(prop_b, "Note", "B"),
        ]),
    );
    src.apply_txn(&setup).unwrap();

    let src_inst = run_ops(
        &mut src,
        &mut src_hist,
        &[EditOp::InstantiateComponent {
            symbol: master,
            parent: src_page,
            x: 180.0,
            y: 0.0,
        }],
    )[0];
    let mut assign = Txn::new("assign ambiguous props");
    assign.set_field(
        src_inst,
        "componentPropAssignments",
        Val::Arr(vec![text_prop_assignment(prop_b, "OverrideB")]),
    );
    src.apply_txn(&assign).unwrap();

    let kiwi = encode_subset_kiwi(&src, &[src_inst], 1, "src-file").unwrap();

    let (mut dst, dst_page, mut dst_hist) = open_doc("stacks_wrap.fig");
    let (txn1, roots1) = paste_kiwi_into(&dst, &kiwi, dst_page, (0.0, 0.0)).unwrap();
    dst_hist.execute(&mut dst, txn1).unwrap();
    let paste1 = roots1[0];
    let master1 = symbol_id(&dst.node(paste1).unwrap().data).unwrap();

    let (txn2, roots2) = paste_kiwi_into(&dst, &kiwi, dst_page, (0.0, 80.0)).unwrap();
    dst_hist.execute(&mut dst, txn2).unwrap();
    let paste2 = roots2[0];
    let master2 = symbol_id(&dst.node(paste2).unwrap().data).unwrap();

    assert_ne!(
        master2, master1,
        "ambiguous componentPropDefs mapping must import a fresh master instead of guessing"
    );
    let master2_def_ids: Vec<Guid> = dst
        .node(master2)
        .unwrap()
        .data
        .get("componentPropDefs")
        .unwrap()
        .items()
        .iter()
        .filter_map(|d| d.get("id").and_then(Val::as_guid))
        .collect();
    let paste2_assigned_id = dst
        .node(paste2)
        .unwrap()
        .data
        .get("componentPropAssignments")
        .unwrap()
        .items()[0]
        .get("defID")
        .and_then(Val::as_guid)
        .unwrap();
    assert!(
        master2_def_ids.contains(&paste2_assigned_id),
        "pasted assignment defID must match a definition on the freshly imported master"
    );
}

/// B3: clipboard dependency collection must include modern `varValue.value.symbolIdValue.guid`
/// component swap targets even when they are the sole reference to the master.
#[test]
fn clipboard_export_collects_modern_symbol_id_value_swap_target() {
    let (mut src_doc, src_page, mut src_hist) = open_doc("structure.fig");

    let fallback_sym = create_shape(
        &mut src_doc,
        &mut src_hist,
        "FRAME",
        src_page,
        [0.0, 0.0, 40.0, 40.0],
    );
    let _fallback_txt = create_text(&mut src_doc, &mut src_hist, fallback_sym, "Fallback");
    let target_sym = create_shape(
        &mut src_doc,
        &mut src_hist,
        "FRAME",
        src_page,
        [60.0, 0.0, 40.0, 40.0],
    );
    let _target_txt = create_text(&mut src_doc, &mut src_hist, target_sym, "ModernSwapTarget");
    let outer_sym = create_shape(
        &mut src_doc,
        &mut src_hist,
        "FRAME",
        src_page,
        [120.0, 0.0, 80.0, 60.0],
    );
    run_ops(
        &mut src_doc,
        &mut src_hist,
        &[
            EditOp::CreateComponent {
                frame: fallback_sym,
            },
            EditOp::CreateComponent { frame: target_sym },
            EditOp::CreateComponent { frame: outer_sym },
        ],
    );

    let slot_inst = run_ops(
        &mut src_doc,
        &mut src_hist,
        &[EditOp::InstantiateComponent {
            symbol: fallback_sym,
            parent: outer_sym,
            x: 0.0,
            y: 0.0,
        }],
    )[0];

    let swap_def = Guid(981, 1);
    let mut wire = Txn::new("wire modern symbolIdValue swap");
    wire.set_field(
        outer_sym,
        "componentPropDefs",
        Val::Arr(vec![swap_prop_def(swap_def, "Icon", fallback_sym)]),
    );
    wire.set_field(slot_inst, "componentPropRefs", swap_prop_ref(swap_def));
    src_doc.apply_txn(&wire).unwrap();

    let outer_inst = run_ops(
        &mut src_doc,
        &mut src_hist,
        &[EditOp::InstantiateComponent {
            symbol: outer_sym,
            parent: src_page,
            x: 220.0,
            y: 0.0,
        }],
    )[0];

    // Store the swap ONLY via modern `varValue.value.symbolIdValue.guid`.
    let mut assign = Txn::new("set modern varValue.value.symbolIdValue.guid assignment");
    assign.set_field(
        outer_inst,
        "componentPropAssignments",
        Val::Arr(vec![Val::Obj(Obj::from([
            ("defID", swap_def.to_val()),
            (
                "varValue",
                Val::Obj(Obj::from([(
                    "value",
                    Val::Obj(Obj::from([(
                        "symbolIdValue",
                        Val::Obj(Obj::from([("guid", target_sym.to_val())])),
                    )])),
                )])),
            ),
        ]))]),
    );
    src_doc.apply_txn(&assign).unwrap();
    assert_eq!(
        resolved_texts(&src_doc, outer_inst),
        vec!["ModernSwapTarget"]
    );

    let html = encode_clipboard_html(&src_doc, &[outer_inst], 1, None, None).unwrap();
    let (mut dst_doc, dst_page, mut dst_hist) = open_doc("structure.fig");
    let (pasted, _) =
        execute_paste_html(&mut dst_doc, &mut dst_hist, &html, dst_page, (0.0, 0.0)).unwrap();
    assert_eq!(pasted.len(), 1);
    assert_eq!(
        resolved_texts(&dst_doc, pasted[0]),
        vec!["ModernSwapTarget"],
        "cross-document paste must include the modern symbolIdValue.guid swap master"
    );
}

/// F7: an image-free clipboard export whose layer name contains the `(figstudio-images)` marker
/// pair must decode cleanly because images are read only from `data-figstudio-images`.
#[test]
fn clipboard_decode_ignores_images_marker_in_layer_name() {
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
            name: "Note <!--(figstudio-images)not-base64(/figstudio-images)--> end".into(),
        }],
    );

    let html = encode_clipboard_html(&doc, &[rect], 1, None, None).unwrap();
    assert!(!html.contains("data-figstudio-images="));
    let payload = decode_clipboard_html(&html)
        .expect("image marker inside escaped display label must not break clipboard decode");
    assert!(payload.images.is_empty());
}

/// F14: repeated paste must not reuse an outer master whose nested component reference disagrees
/// with the final dependency mapping (e.g. when the nested master changed structurally and must be
/// imported fresh).
#[test]
fn repeated_paste_checks_nested_dependencies_before_reusing_master() {
    let (mut src_doc, src_page, mut src_hist) = open_doc("structure.fig");
    let src_inner = create_shape(
        &mut src_doc,
        &mut src_hist,
        "FRAME",
        src_page,
        [0.0, 0.0, 40.0, 40.0],
    );
    let src_badge = create_text(&mut src_doc, &mut src_hist, src_inner, "DefaultBadge");
    let _src_glyph = create_text(&mut src_doc, &mut src_hist, src_inner, "Glyph");
    let src_outer = create_shape(
        &mut src_doc,
        &mut src_hist,
        "FRAME",
        src_page,
        [60.0, 0.0, 80.0, 60.0],
    );
    run_ops(
        &mut src_doc,
        &mut src_hist,
        &[
            EditOp::CreateComponent { frame: src_inner },
            EditOp::CreateComponent { frame: src_outer },
        ],
    );
    let src_slot = run_ops(
        &mut src_doc,
        &mut src_hist,
        &[EditOp::InstantiateComponent {
            symbol: src_inner,
            parent: src_outer,
            x: 0.0,
            y: 0.0,
        }],
    )[0];
    let mut keys = Txn::new("assign keys on src masters");
    keys.set_field(src_inner, "key", Val::Str("shared-icon-key".into()));
    keys.set_field(src_outer, "key", Val::Str("shared-card-key".into()));
    keys.set_field(src_slot, "name", Val::Str("Slot".into()));
    src_doc.apply_txn(&keys).unwrap();

    let src_inst = run_ops(
        &mut src_doc,
        &mut src_hist,
        &[EditOp::InstantiateComponent {
            symbol: src_outer,
            parent: src_page,
            x: 160.0,
            y: 0.0,
        }],
    )[0];
    run_ops(
        &mut src_doc,
        &mut src_hist,
        &[EditOp::SetInstanceOverride {
            instance: src_inst,
            override_path: vec![src_slot, src_badge],
            characters: Some("UpdatedBadge".into()),
            visible: None,
            fill_hex: None,
            opacity: None,
        }],
    );

    // Target doc already contains an older `dst_outer` (`key = shared-card-key`) referencing an
    // incompatible 1-child `dst_inner` (`key = shared-icon-key`).
    let (mut dst_doc, dst_page, mut dst_hist) = open_doc("structure.fig");
    let dst_inner = create_shape(
        &mut dst_doc,
        &mut dst_hist,
        "FRAME",
        dst_page,
        [0.0, 0.0, 40.0, 40.0],
    );
    let _dst_old_txt = create_text(&mut dst_doc, &mut dst_hist, dst_inner, "OldIcon");
    let dst_outer = create_shape(
        &mut dst_doc,
        &mut dst_hist,
        "FRAME",
        dst_page,
        [60.0, 0.0, 80.0, 60.0],
    );
    run_ops(
        &mut dst_doc,
        &mut dst_hist,
        &[
            EditOp::CreateComponent { frame: dst_inner },
            EditOp::CreateComponent { frame: dst_outer },
        ],
    );
    let dst_slot = run_ops(
        &mut dst_doc,
        &mut dst_hist,
        &[EditOp::InstantiateComponent {
            symbol: dst_inner,
            parent: dst_outer,
            x: 0.0,
            y: 0.0,
        }],
    )[0];
    let mut dst_keys = Txn::new("assign keys on dst masters");
    dst_keys.set_field(dst_inner, "key", Val::Str("shared-icon-key".into()));
    dst_keys.set_field(dst_outer, "key", Val::Str("shared-card-key".into()));
    dst_keys.set_field(dst_slot, "name", Val::Str("Slot".into()));
    dst_doc.apply_txn(&dst_keys).unwrap();

    let html = encode_clipboard_html(&src_doc, &[src_inst], 1, None, None).unwrap();
    let (pasted1, _) =
        execute_paste_html(&mut dst_doc, &mut dst_hist, &html, dst_page, (0.0, 100.0)).unwrap();
    assert_eq!(
        resolved_texts(&dst_doc, pasted1[0]),
        vec!["UpdatedBadge", "Glyph"],
        "outer master must not reuse an existing master wired to an incompatible nested master"
    );

    // A second paste of the same payload MUST reuse the freshly imported compatible pair instead
    // of duplicating masters again.
    let symbols_after_first = dst_doc.nodes.iter().filter(|n| n.kind == "SYMBOL").count();
    let (pasted2, _) =
        execute_paste_html(&mut dst_doc, &mut dst_hist, &html, dst_page, (100.0, 100.0)).unwrap();
    let symbols_after_second = dst_doc.nodes.iter().filter(|n| n.kind == "SYMBOL").count();
    assert_eq!(
        symbols_after_second, symbols_after_first,
        "second paste must reuse the compatible nested master pair"
    );
    assert_eq!(
        resolved_texts(&dst_doc, pasted2[0]),
        vec!["UpdatedBadge", "Glyph"]
    );
}
