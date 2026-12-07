//! Integration tests for clipboard HTML/Kiwi exchange, image transport, lazy export
//! verification, container-GUID isolation, and repeated-paste component property preservation.

mod common;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use common::{
    SynthDoc, apply_field, assert_pair_near, auto_layout_op, create_component, create_named_shape,
    create_shape, create_text, create_text_component, fixture, instantiate, node_val, open_doc,
    override_paths, paste_kiwi, resolved_texts, run_ops, set_chars, size_of, swap_prop_def,
    swap_prop_ref, symbol_data, symbol_of, text_data, text_override, text_prop_assignment,
    text_prop_def, text_prop_ref,
};
use figstudio_fig::archive;
use figstudio_fig::clipboard::{
    FigMeta, decode_clipboard_html, encode_clipboard_html, encode_clipboard_html_with_reader,
    encode_subset_kiwi, has_clipboard_envelope,
};
use figstudio_fig::edit::{EditOp, Txn, execute_paste_html};
use figstudio_fig::{Document, Guid, Node, Obj, Val};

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
fn paste_into_autolayout_frame_reflows_and_undoes_in_single_step() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let child_to_copy = doc.children(page)[0];
    let child_size = size_of(&doc, child_to_copy);
    let html = encode_clipboard_html(&doc, &[child_to_copy], 1, None, None).unwrap();

    let al_frame = create_named_shape(
        &mut doc,
        &mut history,
        "FRAME",
        page,
        Some("Paste AL Target"),
        [0.0, 0.0, 20.0, 20.0],
    );
    run_ops(
        &mut doc,
        &mut history,
        &[auto_layout_op(al_frame, "VERTICAL", 8.0, 12.0, true)],
    );

    let size_before = size_of(&doc, al_frame);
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

    let size_after = size_of(&doc, al_frame);
    let expected_size = (child_size.0 + 24.0, child_size.1 + 24.0);
    assert!(
        size_after.0 > size_before.0 && size_after.1 > size_before.1,
        "HUG auto-layout frame must grow on paste: before={size_before:?}, after={size_after:?}"
    );
    assert_pair_near(size_after, expected_size, "pasted HUG frame size");

    history.undo(&mut doc).unwrap();
    assert_eq!(doc.nodes.len(), count_before_paste);
    assert_pair_near(
        size_of(&doc, al_frame),
        size_before,
        "single undo must restore pre-paste HUG frame size",
    );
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

        let (mut dst, page, mut history) = open_doc("corners.fig");
        assert!(!dst.images.contains_key(&hash));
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
    let start = html.find("(figstudio-images)").unwrap() + "(figstudio-images)".len();
    let end = html.find("(/figstudio-images)").unwrap();
    let forged = serde_json::json!({ hash: B64.encode(b"not the image") });
    let forged = B64.encode(serde_json::to_vec(&forged).unwrap());
    let html = format!("{}{forged}{}", &html[..start], &html[end..]);

    let (mut dst, page, mut history) = open_doc("corners.fig");
    assert!(execute_paste_html(&mut dst, &mut history, &html, page, (0.0, 0.0)).is_err());
}

#[test]
fn lazy_clipboard_export_rejects_missing_source_and_preserves_undeclared_policy() {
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
    let decoded = decode_clipboard_html(&html_with_reader).unwrap();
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
    let html = encode_clipboard_html(&broken, &[Guid(1, 3)], 1, None, None)
        .expect("undeclared/missing image hash should still export Figma clipboard markup");
    let payload = decode_clipboard_html(&html).unwrap();
    assert!(
        payload.images.is_empty(),
        "undeclared/missing hash must not fabricate image bytes"
    );
}

#[test]
fn lazy_clipboard_export_verifies_source_identity_and_image_entries() {
    use std::io::{Cursor, Write};

    let base = Document::open(fixture("structure.fig")).unwrap();
    let (img_node, _orig_hash) = image_node(&base);

    let build_archive = |img_bytes: &[u8]| -> (Vec<u8>, String) {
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
        apply_field(&mut doc, img_node, "fillPaints", Val::Arr(fills));
        let canvas = doc.encode_canvas().unwrap();

        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        z.start_file(format!("images/{hash}"), stored).unwrap();
        z.write_all(img_bytes).unwrap();
        z.start_file("canvas.fig", stored).unwrap();
        z.write_all(&canvas).unwrap();
        (z.finish().unwrap().into_inner(), hash)
    };
    let img_a = vec![0x11u8; 4096];
    let img_b = vec![0x22u8; 4096];
    let (bytes_a, hash_a) = build_archive(&img_a);
    let (bytes_b, _hash_b) = build_archive(&img_b);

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
    let mut corrupt_a = bytes_a;
    let hdr_start = usize::try_from(entry_a.header_offset).unwrap();
    let hdr: [u8; 30] = corrupt_a[hdr_start..hdr_start + 30].try_into().unwrap();
    let data_start = usize::try_from(entry_a.data_start(&hdr).unwrap()).unwrap();
    corrupt_a[data_start + 17] ^= 0xFF;
    std::fs::write(&src_path, &corrupt_a).unwrap();
    assert!(
        encode_clipboard_html(&lazy_a, &[img_node], 1, None, Some(&src_path)).is_err(),
        "corrupted stored image payload must fail CRC verification on clipboard export"
    );

    // 3. Custom LazyImageReader returning wrong-CRC or wrong-length bytes must fail.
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

/// Pasting an instance twice into a target document so the second paste reuses the keyed master
/// imported by the first paste must carry the property-definition mapping so non-default component
/// property assignments survive on both copies.
#[test]
fn repeated_paste_reusing_imported_master_preserves_non_default_component_properties() {
    let (mut src, src_page, mut src_hist) = open_doc("structure.fig");
    let (master, label) = create_text_component(
        &mut src,
        &mut src_hist,
        src_page,
        [0.0, 0.0, 140.0, 44.0],
        "DefaultLabel",
    );

    let prop_id = Guid(970, 1);
    let mut setup = Txn::new("seed keyed master prop");
    setup.set_field(master, "key", Val::Str("shared-card-key".into()));
    setup.set_field(
        master,
        "componentPropDefs",
        Val::Arr(vec![text_prop_def(prop_id, "Label", "DefaultLabel")]),
    );
    setup.set_field(label, "componentPropRefs", text_prop_ref(prop_id));
    src.apply_txn(&setup).unwrap();

    let src_inst = instantiate(&mut src, &mut src_hist, master, src_page, [180.0, 0.0]);
    apply_field(
        &mut src,
        src_inst,
        "componentPropAssignments",
        Val::Arr(vec![text_prop_assignment(prop_id, "CustomLabel")]),
    );
    assert_eq!(resolved_texts(&src, src_inst), vec!["CustomLabel"]);

    let kiwi = encode_subset_kiwi(&src, &[src_inst], 1, "src-file").unwrap();
    let (mut dst, dst_page, _) = open_doc("stacks_wrap.fig");
    let paste1 = paste_kiwi(&mut dst, &kiwi, dst_page)[0];
    let paste2 = paste_kiwi(&mut dst, &kiwi, dst_page)[0];

    assert_eq!(
        symbol_of(&dst, paste2),
        symbol_of(&dst, paste1),
        "second paste should reuse the unambiguous imported master"
    );
    assert_eq!(resolved_texts(&dst, paste1), vec!["CustomLabel"]);
    assert_eq!(
        resolved_texts(&dst, paste2),
        vec!["CustomLabel"],
        "second paste reusing imported master must preserve non-default property assignment"
    );
}

/// When a reused candidate master has ambiguous `componentPropDefs` (same type and name, no
/// distinguishing ID or binding), paste must import a fresh master instead of guessing.
#[test]
fn repeated_paste_with_ambiguous_prop_defs_imports_fresh_master() {
    let (mut src, src_page, mut src_hist) = open_doc("structure.fig");
    let (master, _) = create_text_component(
        &mut src,
        &mut src_hist,
        src_page,
        [0.0, 0.0, 140.0, 44.0],
        "Static",
    );

    let (prop_a, prop_b) = (Guid(971, 1), Guid(971, 2));
    let mut setup = Txn::new("seed ambiguous unbound props");
    setup.set_field(master, "key", Val::Str("ambig-card-key".into()));
    setup.set_field(
        master,
        "componentPropDefs",
        Val::Arr(vec![
            text_prop_def(prop_a, "Note", "A"),
            text_prop_def(prop_b, "Note", "B"),
        ]),
    );
    src.apply_txn(&setup).unwrap();

    let src_inst = instantiate(&mut src, &mut src_hist, master, src_page, [180.0, 0.0]);
    apply_field(
        &mut src,
        src_inst,
        "componentPropAssignments",
        Val::Arr(vec![text_prop_assignment(prop_b, "OverrideB")]),
    );

    let kiwi = encode_subset_kiwi(&src, &[src_inst], 1, "src-file").unwrap();
    let (mut dst, dst_page, _) = open_doc("stacks_wrap.fig");
    let paste1 = paste_kiwi(&mut dst, &kiwi, dst_page)[0];
    let paste2 = paste_kiwi(&mut dst, &kiwi, dst_page)[0];
    let master1 = symbol_of(&dst, paste1);
    let master2 = symbol_of(&dst, paste2);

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

/// Clipboard dependency collection must include modern `varValue.value.symbolIdValue.guid`
/// component swap targets even when they are the sole reference to the master.
#[test]
fn clipboard_export_collects_modern_symbol_id_value_swap_target() {
    let (mut src_doc, src_page, mut src_hist) = open_doc("structure.fig");
    let (fallback_sym, _) = create_text_component(
        &mut src_doc,
        &mut src_hist,
        src_page,
        [0.0, 0.0, 40.0, 40.0],
        "Fallback",
    );
    let (target_sym, _) = create_text_component(
        &mut src_doc,
        &mut src_hist,
        src_page,
        [60.0, 0.0, 40.0, 40.0],
        "ModernSwapTarget",
    );
    let outer_sym = create_component(
        &mut src_doc,
        &mut src_hist,
        src_page,
        None,
        [120.0, 0.0, 80.0, 60.0],
    );
    let slot_inst = instantiate(
        &mut src_doc,
        &mut src_hist,
        fallback_sym,
        outer_sym,
        [0.0, 0.0],
    );

    let swap_def = Guid(981, 1);
    let mut wire = Txn::new("wire modern symbolIdValue swap");
    wire.set_field(
        outer_sym,
        "componentPropDefs",
        Val::Arr(vec![swap_prop_def(swap_def, "Icon", fallback_sym)]),
    );
    wire.set_field(slot_inst, "componentPropRefs", swap_prop_ref(swap_def));
    src_doc.apply_txn(&wire).unwrap();

    let outer_inst = instantiate(
        &mut src_doc,
        &mut src_hist,
        outer_sym,
        src_page,
        [220.0, 0.0],
    );
    // Store the swap ONLY via modern `varValue.value.symbolIdValue.guid`.
    apply_field(
        &mut src_doc,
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

/// Spoofed `(figstudio-images)`, `(figmeta)`, and `(figma)` markers inside escaped layer names
/// or display text must not interfere with attribute-based clipboard HTML decoding.
#[test]
fn clipboard_html_ignores_spoofed_markers_in_layer_names_and_display_text() {
    let (mut doc, page, mut history) = open_doc("structure.fig");
    let rect = create_shape(
        &mut doc,
        &mut history,
        "RECTANGLE",
        page,
        [0.0, 0.0, 40.0, 40.0],
    );

    // (a) Image-free export whose layer name contains `(figstudio-images)` marker pair.
    run_ops(
        &mut doc,
        &mut history,
        &[EditOp::Rename {
            target: rect,
            name: "Note <!--(figstudio-images)not-base64(/figstudio-images)--> end".into(),
        }],
    );
    let img_marker_html = encode_clipboard_html(&doc, &[rect], 1, None, None).unwrap();
    assert!(!img_marker_html.contains("data-figstudio-images="));
    let payload = decode_clipboard_html(&img_marker_html)
        .expect("image marker inside escaped display label must not break clipboard decode");
    assert!(payload.images.is_empty());

    // (b) Layer name containing `(figmeta)` / `(figma)` markers + display-text spoof without
    // `data-metadata` must prefer real attributes and yield `FigMeta::default()` when absent.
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
    let no_meta_html = format!(
        "<span style=\"white-space:pre-wrap;\">&lt;!--(figmeta)not-base64(/figmeta)--&gt;&lt;!--(figma)not-base64(/figma)--&gt;</span><span data-buffer=\"&lt;!--(figma){valid_b64}(&#47;figma)--&gt;\"></span>"
    );
    let decoded_no_meta = decode_clipboard_html(&no_meta_html).expect(
        "decode_clipboard_html must prefer data-buffer and ignore bare figmeta in display text",
    );
    assert_eq!(decoded_no_meta.meta, FigMeta::default());
    assert_eq!(decoded_no_meta.kiwi_bytes, payload.kiwi_bytes);
}

/// Repeated paste must not reuse an outer master whose nested component reference disagrees with
/// the final dependency mapping (e.g. when the nested master changed structurally), and a second
/// paste must reuse the freshly imported compatible pair.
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
    create_text(&mut src_doc, &mut src_hist, src_inner, "Glyph");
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
    let src_slot = instantiate(
        &mut src_doc,
        &mut src_hist,
        src_inner,
        src_outer,
        [0.0, 0.0],
    );
    let mut keys = Txn::new("assign keys on src masters");
    keys.set_field(src_inner, "key", Val::Str("shared-icon-key".into()));
    keys.set_field(src_outer, "key", Val::Str("shared-card-key".into()));
    keys.set_field(src_slot, "name", Val::Str("Slot".into()));
    src_doc.apply_txn(&keys).unwrap();

    let src_inst = instantiate(
        &mut src_doc,
        &mut src_hist,
        src_outer,
        src_page,
        [160.0, 0.0],
    );
    set_chars(
        &mut src_doc,
        &mut src_hist,
        src_inst,
        &[src_slot, src_badge],
        "UpdatedBadge",
    );

    // Target doc already contains an older `dst_outer` (`key = shared-card-key`) referencing an
    // incompatible 1-child `dst_inner` (`key = shared-icon-key`).
    let (mut dst_doc, dst_page, mut dst_hist) = open_doc("structure.fig");
    let (dst_inner, _) = create_text_component(
        &mut dst_doc,
        &mut dst_hist,
        dst_page,
        [0.0, 0.0, 40.0, 40.0],
        "OldIcon",
    );
    let dst_outer = create_component(
        &mut dst_doc,
        &mut dst_hist,
        dst_page,
        None,
        [60.0, 0.0, 80.0, 60.0],
    );
    let dst_slot = instantiate(
        &mut dst_doc,
        &mut dst_hist,
        dst_inner,
        dst_outer,
        [0.0, 0.0],
    );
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

    // A second paste of the same payload must reuse the freshly imported compatible pair.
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

#[test]
fn copying_a_frame_and_its_child_together_pastes_one_intact_frame() {
    let (mut src, page, mut history) = open_doc("structure.fig");
    let outer = create_shape(
        &mut src,
        &mut history,
        "FRAME",
        page,
        [0.0, 0.0, 100.0, 100.0],
    );
    let inner = create_shape(
        &mut src,
        &mut history,
        "FRAME",
        outer,
        [0.0, 0.0, 20.0, 20.0],
    );
    let html = encode_clipboard_html(&src, &[outer, inner], 1, None, None).unwrap();

    let (mut dst, dst_page, mut h) = open_doc("corners.fig");
    let (pasted, _) = execute_paste_html(&mut dst, &mut h, &html, dst_page, (0.0, 0.0)).unwrap();
    assert_eq!(pasted.len(), 1, "the child was pasted as a second root");
    assert_eq!(dst.children(pasted[0]).len(), 1, "the child left its frame");
}

#[test]
fn pasting_a_payload_without_a_visible_page_does_not_paste_its_masters_twice() {
    let (mut src, page, mut history) = open_doc("structure.fig");
    let master = create_component(&mut src, &mut history, page, None, [0.0, 0.0, 50.0, 50.0]);
    let instance = instantiate(&mut src, &mut history, master, page, [100.0, 0.0]);
    let kiwi = encode_subset_kiwi(&src, &[instance], 1, "k").unwrap();

    let mut payload = Document::from_bytes(&kiwi).unwrap();
    let visible = payload.pages[0];
    let nodes: Vec<_> = payload
        .nodes
        .iter()
        .filter(|n| n.id != visible)
        .cloned()
        .collect();
    payload.set_nodes(nodes).unwrap();
    assert!(payload.pages.is_empty(), "the payload still has a page");
    let orphan_kiwi = payload.encode_canvas().unwrap();

    let (mut dst, dst_page, _) = open_doc("corners.fig");
    let symbols_before = dst.nodes.iter().filter(|n| n.kind == "SYMBOL").count();
    let roots = paste_kiwi(&mut dst, &orphan_kiwi, dst_page);
    let symbols_after = dst.nodes.iter().filter(|n| n.kind == "SYMBOL").count();

    assert_eq!(
        symbols_after,
        symbols_before + 1,
        "the master was copied more than once"
    );
    assert!(
        roots
            .iter()
            .all(|&g| dst.node(g).unwrap().kind == "INSTANCE"),
        "a master was pasted onto the page as a root"
    );
}

#[test]
fn copying_nodes_occupying_reserved_container_guids_preserves_tree_and_internal_canvas() {
    // (a) Source DOCUMENT (10:0) and CANVAS (10:1) do not occupy 0:0..2, while copied scene and
    // dependency nodes legitimately occupy 0:0, 0:1, and 0:2.
    {
        let (doc_id, page_id) = (Guid(10, 0), Guid(10, 1));
        let (sym_id, child_id, inst_id) = (Guid(0, 2), Guid(0, 0), Guid(0, 1));

        let mut src = Document::open(fixture("structure.fig")).unwrap();
        let nodes: Vec<Node> = [
            node_val(doc_id, "DOCUMENT", "Document", None, &[]),
            node_val(page_id, "CANVAS", "Page 1", Some((doc_id, "!")), &[]),
            node_val(sym_id, "SYMBOL", "Master", Some((page_id, "!")), &[]),
            node_val(
                child_id,
                "TEXT",
                "Label",
                Some((sym_id, "!")),
                &[("textData", text_data("Base"))],
            ),
            node_val(
                inst_id,
                "INSTANCE",
                "Use",
                Some((page_id, "\"")),
                &[(
                    "symbolData",
                    symbol_data(sym_id, vec![text_override(&[child_id], "Changed")]),
                )],
            ),
        ]
        .into_iter()
        .map(|v| Node::from_data(v).unwrap())
        .collect();
        src.set_nodes(nodes).unwrap();

        let html = encode_clipboard_html(&src, &[inst_id], 1, None, None).unwrap();
        let (mut dst, dst_page, mut history) = open_doc("corners.fig");
        let (pasted, _) =
            execute_paste_html(&mut dst, &mut history, &html, dst_page, (0.0, 0.0)).unwrap();

        assert_eq!(pasted.len(), 1);
        let pasted_inst = pasted[0];
        assert_eq!(dst.node(pasted_inst).unwrap().kind, "INSTANCE");
        let pasted_master = symbol_of(&dst, pasted_inst);
        assert_eq!(dst.node(pasted_master).unwrap().kind, "SYMBOL");
        assert!(
            dst.internal_pages
                .contains(&dst.node(pasted_master).unwrap().parent.unwrap()),
            "master was not placed on the internal canvas"
        );
        let target_guid =
            override_paths(&dst, pasted_inst, &["symbolData", "symbolOverrides"])[0][0];
        let target_node = dst.node(target_guid).unwrap();
        assert_eq!(target_node.parent, Some(pasted_master));
        assert_eq!(target_node.name, "Label");
        assert_eq!(resolved_texts(&dst, pasted_inst), vec!["Changed"]);
    }

    // (b) Standard DOCUMENT 0:0 and CANVAS 0:1 with a copied scene FRAME occupying 0:2 containing
    // an INSTANCE of SYMBOL 1:1 must avoid colliding the internal canvas with 0:2.
    {
        let (frame_id, sym_id, inst_id) = (Guid(0, 2), Guid(1, 1), Guid(1, 2));
        let mut s = SynthDoc::new("structure.fig");
        let page = s.page();
        s.symbol(sym_id, "Master", None, &[])
            .node(frame_id, "FRAME", "Card", page, &[])
            .instance(inst_id, frame_id, "Use", sym_id, &[]);
        let src = s.build();

        let html = encode_clipboard_html(&src, &[frame_id], 1, None, None).unwrap();
        let (mut dst, dst_page, mut history) = open_doc("corners.fig");
        let (pasted, _) =
            execute_paste_html(&mut dst, &mut history, &html, dst_page, (0.0, 0.0)).unwrap();

        assert_eq!(pasted.len(), 1);
        let frame_kids = dst.children(pasted[0]);
        assert_eq!(
            frame_kids.len(),
            1,
            "symbol master leaked into the copied frame"
        );
        let pasted_inst = frame_kids[0];
        assert_eq!(dst.node(pasted_inst).unwrap().kind, "INSTANCE");
        let pasted_master = symbol_of(&dst, pasted_inst);
        assert!(
            dst.internal_pages
                .contains(&dst.node(pasted_master).unwrap().parent.unwrap()),
            "master was not placed on the internal canvas"
        );
    }
}
