//! Regression tests for lazy `.fig` archive saving (desktop streaming and browser zero-copy
//! planning): preserving untouched entries without decompressing or materializing all images.

use std::io::{Cursor, Read, Write};
use std::path::PathBuf;

use figstudio_fig::edit::{Txn, execute_import_image};
use figstudio_fig::{Document, Val};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

/// Builds a synthetic `.fig` archive larger than `archive::TAIL_LEN` with:
/// - `canvas.fig`, `meta.json`, `thumbnail.png` from `structure.fig`
/// - a deflated image entry (`images/<deflated_hash>`)
/// - a stored image entry (`images/<stored_hash>`)
/// - an empty 0-byte image entry (`images/<empty_hash>`)
/// - a custom non-image entry (`custom/extra.txt`)
fn synthetic_archive_bytes() -> (Vec<u8>, String, Vec<u8>, String, Vec<u8>, String) {
    let base = Document::open(fixture("structure.fig")).expect("open structure.fig");
    let canvas = base.encode_canvas().expect("encode canvas");
    let thumb = base.thumbnail.clone().expect("structure.fig has thumbnail");

    let deflated_data: Vec<u8> = b"DEFLATED-IMAGE-PAYLOAD-0123456789abcdef"
        .iter()
        .copied()
        .cycle()
        .take(96 * 1024)
        .collect();
    let deflated_hash = figstudio_fig::sha1::sha1_hex(&deflated_data);

    let stored_data = vec![0x5Au8; 80 * 1024];
    let stored_hash = figstudio_fig::sha1::sha1_hex(&stored_data);

    let empty_hash = "00".repeat(20);

    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    z.start_file("canvas.fig", stored).unwrap();
    z.write_all(&canvas).unwrap();
    z.start_file("meta.json", stored).unwrap();
    z.write_all(br#"{"file_name":"Synthetic Lazy"}"#).unwrap();
    z.start_file("thumbnail.png", stored).unwrap();
    z.write_all(&thumb).unwrap();
    z.start_file("custom/extra.txt", deflated).unwrap();
    z.write_all(b"preserve custom archive metadata verbatim")
        .unwrap();
    z.add_directory("images/", stored).unwrap();
    z.start_file(format!("images/{deflated_hash}"), deflated)
        .unwrap();
    z.write_all(&deflated_data).unwrap();
    z.start_file(format!("images/{stored_hash}"), stored)
        .unwrap();
    z.write_all(&stored_data).unwrap();
    z.start_file(format!("images/{empty_hash}"), stored)
        .unwrap();

    let bytes = z.finish().unwrap().into_inner();
    assert!(
        bytes.len() as u64 > figstudio_fig::archive::TAIL_LEN,
        "archive must exceed TAIL_LEN so tail does not cover early entry payloads"
    );
    (
        bytes,
        deflated_hash,
        deflated_data,
        stored_hash,
        stored_data,
        empty_hash,
    )
}

#[test]
fn desktop_lazy_save_preserves_deflated_entries_custom_files_empty_images_and_overrides() {
    let (bytes, deflated_hash, deflated_data, stored_hash, _stored_data, empty_hash) =
        synthetic_archive_bytes();
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("source.fig");
    std::fs::write(&src, &bytes).unwrap();

    let mut doc = Document::open_lazy(&src).expect("open_lazy");
    assert!(doc.is_lazy());
    assert!(doc.images.is_empty());

    // Edit a node, override an existing image hash, and import a brand-new image.
    let page = doc.pages[0];
    let target = doc.children(page)[0];
    let mut txn = Txn::new("rename");
    txn.set_field(target, "name", Val::Str("Lazy Saved Layer".into()));
    doc.apply_txn(&txn).unwrap();

    let replacement_bytes = b"replaced-stored-image".to_vec();
    doc.images
        .insert(stored_hash.clone(), replacement_bytes.clone());

    let mut history = figstudio_fig::edit::History::new(4);
    let new_img_bytes = b"brand-new-imported-image".to_vec();
    let (new_hash, _) =
        execute_import_image(&mut doc, &mut history, new_img_bytes.clone()).unwrap();

    let dst = dir.path().join("copy.fig");
    doc.save_copy_checked(Some(&src), &dst, false, true)
        .expect("save_copy_checked on lazy doc");

    // Verify ZIP-level invariants: untouched deflated entry stayed Deflated (not inflated and
    // re-stored uncompressed), custom entry and empty image survived, no duplicates.
    let saved_file = std::fs::File::open(&dst).unwrap();
    let mut zip = zip::ZipArchive::new(saved_file).unwrap();
    assert!(
        !zip.has_duplicate_names(),
        "saved archive must not contain duplicate entry names"
    );
    {
        let mut entry = zip
            .by_name(&format!("images/{deflated_hash}"))
            .expect("deflated image preserved");
        assert_eq!(
            entry.compression(),
            zip::CompressionMethod::Deflated,
            "untouched deflated image must stay compressed rather than being materialized uncompressed"
        );
        let mut out = Vec::new();
        entry.read_to_end(&mut out).unwrap();
        assert_eq!(out, deflated_data);
    }
    {
        let mut entry = zip
            .by_name("custom/extra.txt")
            .expect("custom non-image entry preserved");
        let mut out = Vec::new();
        entry.read_to_end(&mut out).unwrap();
        assert_eq!(out, b"preserve custom archive metadata verbatim");
    }

    let reopened = Document::open(&dst).expect("reopen saved copy");
    assert_eq!(reopened.node(target).unwrap().name, "Lazy Saved Layer");
    assert_eq!(reopened.file_name.as_deref(), Some("Synthetic Lazy"));
    assert_eq!(reopened.images.get(&deflated_hash), Some(&deflated_data));
    assert_eq!(reopened.images.get(&stored_hash), Some(&replacement_bytes));
    assert_eq!(
        reopened.images.get(&empty_hash).map(Vec::len),
        Some(0),
        "0-byte image entry must survive lazy save"
    );
    assert_eq!(reopened.images.get(&new_hash), Some(&new_img_bytes));
}

/// Assembles `ArchivePart`s by copying `Bytes` and slicing `SourceRange` out of `source`
/// (the exact operation browser `Blob` / `FileSystemWritableFileStream` performs).
fn assemble_parts(source: &[u8], parts: &[figstudio_fig::lazy_save::ArchivePart]) -> Vec<u8> {
    use figstudio_fig::lazy_save::ArchivePart;
    let mut out = Vec::new();
    for part in parts {
        match part {
            ArchivePart::Bytes(b) => out.extend_from_slice(b),
            ArchivePart::SourceRange { offset, len, .. } => {
                let start = usize::try_from(*offset).unwrap();
                let end = start + usize::try_from(*len).unwrap();
                out.extend_from_slice(&source[start..end]);
            }
        }
    }
    out
}

/// Opens `bytes` through the exact browser lazy path (`archive::central_directory` +
/// `archive::entries` + `EAGER_ENTRIES` + `Document::from_lazy`).
fn open_browser_lazy(bytes: &[u8]) -> Document {
    use figstudio_fig::archive;
    let file_len = bytes.len() as u64;
    let tail_len = archive::TAIL_LEN.min(file_len) as usize;
    let tail = &bytes[bytes.len() - tail_len..];
    let (cd_offset, cd_size) = archive::central_directory(tail, file_len).unwrap();
    let cd = &bytes[cd_offset as usize..(cd_offset + cd_size) as usize];
    let entries = archive::entries(cd).unwrap();
    let mut cursor = Cursor::new(bytes);
    let mut raw = std::collections::HashMap::new();
    for e in entries
        .iter()
        .filter(|e| archive::EAGER_ENTRIES.contains(&e.name.as_str()))
    {
        raw.insert(e.name.clone(), archive::read_raw(&mut cursor, e).unwrap());
    }
    let eager = archive::decode_raw(&entries, raw).unwrap();
    Document::from_lazy(entries, eager).expect("from_lazy")
}

/// Runs the metadata-only browser lazy plan without ever passing untouched entry payloads.
fn plan_browser_lazy(
    source: &[u8],
    doc: &Document,
) -> Result<Vec<figstudio_fig::lazy_save::ArchivePart>, figstudio_fig::FigError> {
    use figstudio_fig::archive;
    use figstudio_fig::lazy_save::LazyArchiveMeta;

    let file_len = source.len() as u64;
    let tail_len = archive::TAIL_LEN.min(file_len) as usize;
    let tail = source[source.len() - tail_len..].to_vec();
    let (cd_offset, cd_size) = archive::central_directory(&tail, file_len)?;
    let cd = source[cd_offset as usize..(cd_offset + cd_size) as usize].to_vec();

    let meta = LazyArchiveMeta::from_directory(file_len, tail, cd_offset, cd)?;
    let offsets = meta.needed_local_headers(doc)?;
    let mut headers = Vec::with_capacity(offsets.len());
    for off in offsets {
        let start = usize::try_from(off).unwrap();
        let hdr: [u8; 30] = source[start..start + 30].try_into().unwrap();
        headers.push((off, hdr));
    }
    meta.plan(doc, &headers)
}

#[test]
fn browser_lazy_plan_rebuilds_archive_without_reading_or_decompressing_payloads() {
    use figstudio_fig::lazy_save::ArchivePart;

    let (source, deflated_hash, deflated_data, stored_hash, stored_data, empty_hash) =
        synthetic_archive_bytes();
    let mut doc = open_browser_lazy(&source);
    assert!(doc.is_lazy());
    assert!(doc.images.is_empty());

    // Edit a node, keep both untouched images (one deflated, one stored) plus the 0-byte image
    // and custom file, and import one brand-new image.
    let page = doc.pages[0];
    let target = doc.children(page)[0];
    let mut txn = Txn::new("browser edit");
    txn.set_field(target, "name", Val::Str("Browser Lazy Edited".into()));
    doc.apply_txn(&txn).unwrap();

    let mut history = figstudio_fig::edit::History::new(4);
    let new_img_bytes = b"browser-imported-image-bytes".to_vec();
    let (new_hash, _) =
        execute_import_image(&mut doc, &mut history, new_img_bytes.clone()).unwrap();

    // Even `to_bytes()` remains rejected for lazy documents; the browser path uses `LazyArchiveMeta`.
    assert!(doc.to_bytes().is_err());

    let parts = plan_browser_lazy(&source, &doc).expect("plan lazy archive");
    let source_ranges: Vec<(u64, u64)> = parts
        .iter()
        .filter_map(|p| match p {
            ArchivePart::SourceRange { offset, len, .. } => Some((*offset, *len)),
            ArchivePart::Bytes(_) => None,
        })
        .collect();
    assert!(
        source_ranges.len() >= 3,
        "expected SourceRange parts for meta.json, custom file, deflated image, and stored image; got {source_ranges:?}"
    );
    let materialized_bytes: usize = parts
        .iter()
        .filter_map(|p| match p {
            ArchivePart::Bytes(b) => Some(b.len()),
            ArchivePart::SourceRange { .. } => None,
        })
        .sum();
    assert!(
        materialized_bytes < stored_data.len(),
        "untouched 80 KiB image must stay a SourceRange, not materialized in Bytes ({materialized_bytes} B)"
    );

    let rebuilt = assemble_parts(&source, &parts);
    let mut zip = zip::ZipArchive::new(Cursor::new(&rebuilt)).expect("valid rebuilt zip");
    assert!(!zip.has_duplicate_names());
    {
        let mut entry = zip
            .by_name(&format!("images/{deflated_hash}"))
            .expect("deflated image");
        assert_eq!(entry.compression(), zip::CompressionMethod::Deflated);
        let mut got = Vec::new();
        entry.read_to_end(&mut got).unwrap();
        assert_eq!(got, deflated_data);
    }
    {
        let mut entry = zip.by_name("custom/extra.txt").expect("custom entry");
        let mut got = Vec::new();
        entry.read_to_end(&mut got).unwrap();
        assert_eq!(got, b"preserve custom archive metadata verbatim");
    }

    let reopened = Document::from_bytes(&rebuilt).expect("reopen rebuilt archive");
    assert_eq!(reopened.node(target).unwrap().name, "Browser Lazy Edited");
    assert_eq!(reopened.file_name.as_deref(), Some("Synthetic Lazy"));
    assert_eq!(reopened.images.get(&deflated_hash), Some(&deflated_data));
    assert_eq!(reopened.images.get(&stored_hash), Some(&stored_data));
    assert_eq!(reopened.images.get(&empty_hash).map(Vec::len), Some(0));
    assert_eq!(reopened.images.get(&new_hash), Some(&new_img_bytes));
}

#[test]
fn browser_lazy_plan_handles_small_fixtures_and_zip64_commented_archives() {
    // 1. Small fixture where `tail` covers the entire archive: armed payload ranges must still
    //    produce `SourceRange` entries and round-trip cleanly.
    let small_src = std::fs::read(fixture("structure.fig")).unwrap();
    let mut small_doc = open_browser_lazy(&small_src);
    let expected_images = Document::from_bytes(&small_src).unwrap().images;
    let parts = plan_browser_lazy(&small_src, &small_doc).expect("plan small fixture");
    let rebuilt = assemble_parts(&small_src, &parts);
    let reopened = Document::from_bytes(&rebuilt).expect("reopen small fixture");
    assert_eq!(reopened.images, expected_images);
    assert_eq!(reopened.thumbnail, small_doc.thumbnail);

    // 2. ZIP64 (`large_file(true)`) archive with an archive comment and an image override.
    let canvas = small_doc.encode_canvas().unwrap();
    let img_a = vec![0xABu8; 4096];
    let hash_a = figstudio_fig::sha1::sha1_hex(&img_a);
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let z64_deflated = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(true);
    let z64_stored = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .large_file(true);
    z.start_file("canvas.fig", z64_stored).unwrap();
    z.write_all(&canvas).unwrap();
    z.start_file(format!("images/{hash_a}"), z64_deflated)
        .unwrap();
    z.write_all(&img_a).unwrap();
    z.set_comment("commented zip64 fixture").unwrap();
    let z64_bytes = z.finish().unwrap().into_inner();

    let mut z64_doc = open_browser_lazy(&z64_bytes);
    let z64_parts = plan_browser_lazy(&z64_bytes, &z64_doc).expect("plan zip64");
    let z64_rebuilt = assemble_parts(&z64_bytes, &z64_parts);
    let z64_reopened = Document::from_bytes(&z64_rebuilt).expect("reopen zip64");
    assert_eq!(z64_reopened.images.get(&hash_a), Some(&img_a));

    // Overriding `hash_a` in `z64_doc.images` replaces the old entry without duplicates.
    let override_bytes = b"overridden-z64-image".to_vec();
    z64_doc
        .images
        .insert(hash_a.clone(), override_bytes.clone());
    let parts2 = plan_browser_lazy(&z64_bytes, &z64_doc).expect("plan zip64 override");
    let rebuilt2 = assemble_parts(&z64_bytes, &parts2);
    let zip2 = zip::ZipArchive::new(Cursor::new(&rebuilt2)).unwrap();
    assert!(!zip2.has_duplicate_names());
    let reopened2 = Document::from_bytes(&rebuilt2).unwrap();
    assert_eq!(reopened2.images.get(&hash_a), Some(&override_bytes));
    small_doc.images.clear();
}

#[test]
fn browser_lazy_plan_rejects_bad_local_headers_and_truncated_source() {
    use figstudio_fig::archive;
    use figstudio_fig::lazy_save::LazyArchiveMeta;

    let (source, ..) = synthetic_archive_bytes();
    let doc = open_browser_lazy(&source);
    let file_len = source.len() as u64;
    let tail_len = archive::TAIL_LEN.min(file_len) as usize;
    let tail = source[source.len() - tail_len..].to_vec();
    let (cd_offset, cd_size) = archive::central_directory(&tail, file_len).unwrap();
    let cd = source[cd_offset as usize..(cd_offset + cd_size) as usize].to_vec();

    let meta = LazyArchiveMeta::from_directory(file_len, tail.clone(), cd_offset, cd.clone())
        .expect("valid directory");
    let offsets = meta.needed_local_headers(&doc).unwrap();
    assert!(!offsets.is_empty());

    // Missing local headers must fail cleanly, not panic or emit empty slices.
    assert!(meta.plan(&doc, &[]).is_err());

    // Corrupted local header magic must fail cleanly.
    let bad_headers: Vec<(u64, [u8; 30])> = offsets.iter().map(|&o| (o, [0u8; 30])).collect();
    assert!(meta.plan(&doc, &bad_headers).is_err());

    // A local header claiming extra_field_length that pushes payload past `file_len` fails.
    let mut overflow_headers: Vec<(u64, [u8; 30])> = offsets
        .iter()
        .map(|&o| {
            let s = o as usize;
            (o, source[s..s + 30].try_into().unwrap())
        })
        .collect();
    if let Some((_, hdr)) = overflow_headers.last_mut() {
        hdr[28..30].copy_from_slice(&u16::MAX.to_le_bytes());
    }
    assert!(
        meta.plan(&doc, &overflow_headers).is_err(),
        "payload pushed past file_len must be rejected"
    );

    // Tail longer than file_len must fail in from_directory.
    assert!(LazyArchiveMeta::from_directory(10, tail, 0, cd).is_err());
}

fn named_synthetic_archive(
    meta_name: &str,
    img_byte: u8,
    extra_name: &str,
    extra_body: &[u8],
) -> Vec<u8> {
    let base = Document::open(fixture("structure.fig")).expect("open structure.fig");
    let canvas = base.encode_canvas().expect("encode canvas");
    let thumb = base.thumbnail.clone().expect("structure.fig has thumbnail");
    let img_data = vec![img_byte; 96 * 1024];
    let img_hash = figstudio_fig::sha1::sha1_hex(&img_data);

    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    z.start_file("canvas.fig", stored).unwrap();
    z.write_all(&canvas).unwrap();
    z.start_file("meta.json", stored).unwrap();
    z.write_all(format!(r#"{{"file_name":"{meta_name}"}}"#).as_bytes())
        .unwrap();
    z.start_file("thumbnail.png", stored).unwrap();
    z.write_all(&thumb).unwrap();
    z.start_file(extra_name, stored).unwrap();
    z.write_all(extra_body).unwrap();
    z.add_directory("images/", stored).unwrap();
    z.start_file(format!("images/{img_hash}"), stored).unwrap();
    z.write_all(&img_data).unwrap();
    z.finish().unwrap().into_inner()
}

#[test]
fn native_lazy_save_rejects_replaced_or_same_len_changed_source_and_protects_target() {
    let bytes_a = named_synthetic_archive("DocA", 0x11, "custom/a.txt", b"only-in-a");
    let bytes_b = named_synthetic_archive("DocB", 0x22, "custom/b.txt", b"only-in-b-longer");
    // Same length and identical entry layout as A, but different meta.json / custom bytes (different CRCs).
    let bytes_a_mutated = named_synthetic_archive("DocX", 0x11, "custom/a.txt", b"changed-a");
    assert_eq!(bytes_a.len(), bytes_a_mutated.len());

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("source.fig");
    std::fs::write(&src, &bytes_a).unwrap();

    let mut doc = Document::open_lazy(&src).expect("open_lazy A");
    let target = doc.children(doc.pages[0])[0];
    let mut txn = Txn::new("rename A");
    txn.set_field(target, "name", Val::Str("EditedFromA".into()));
    doc.apply_txn(&txn).unwrap();

    let new_dst = dir.path().join("new_copy.fig");
    let existing_dst = dir.path().join("existing_copy.fig");
    std::fs::write(&existing_dst, b"untouched-destination").unwrap();

    // 1. Replace source path with B before saving.
    std::fs::write(&src, &bytes_b).unwrap();
    assert!(
        doc.save_copy_checked(Some(&src), &new_dst, false, true)
            .is_err(),
        "save_copy_checked must reject replaced source archive"
    );
    assert!(!new_dst.exists(), "failed lazy save must not create target");

    assert!(
        doc.save_copy_checked(Some(&src), &existing_dst, true, true)
            .is_err(),
        "overwrite save_copy_checked must reject replaced source archive"
    );
    assert_eq!(
        std::fs::read(&existing_dst).unwrap(),
        b"untouched-destination",
        "existing destination must stay untouched on failure"
    );

    assert!(
        doc.save_with_lazy_source(Some(&src), &existing_dst)
            .is_err(),
        "save_with_lazy_source must reject replaced source archive"
    );
    assert_eq!(
        std::fs::read(&existing_dst).unwrap(),
        b"untouched-destination"
    );

    // 2. Replace source in-place with same-length archive whose central-directory CRCs differ.
    std::fs::write(&src, &bytes_a_mutated).unwrap();
    assert!(
        doc.save_copy_checked(Some(&src), &new_dst, false, true)
            .is_err(),
        "same-length modified archive must be rejected"
    );
    assert!(!new_dst.exists());

    // Ensure no `.saving` temp files were left behind on failures.
    let mut names: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["existing_copy.fig", "source.fig"]);
}

#[test]
fn native_lazy_save_rejects_in_place_modification_during_streaming() {
    use std::io::{Seek, SeekFrom};

    struct MutateMidStream {
        buf: Vec<u8>,
        replacement: Vec<u8>,
        pos: usize,
        mutated: bool,
        payload_start: usize,
        payload_end: usize,
    }

    impl Read for MutateMidStream {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let avail = self.buf.len().saturating_sub(self.pos);
            let n = out.len().min(avail);
            out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
            let read_at = self.pos;
            self.pos += n;
            // Mutate only once `raw_copy_file` is actively streaming the image payload
            // (after pre-stream metadata checks and `ZipArchive::new` already passed).
            if !self.mutated && read_at >= self.payload_start && read_at < self.payload_end {
                self.mutated = true;
                self.buf = self.replacement.clone();
            }
            Ok(n)
        }
    }

    impl Seek for MutateMidStream {
        fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
            let next = match from {
                SeekFrom::Start(x) => x as i128,
                SeekFrom::End(d) => self.buf.len() as i128 + i128::from(d),
                SeekFrom::Current(d) => self.pos as i128 + i128::from(d),
            };
            if next < 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "negative seek",
                ));
            }
            self.pos = usize::try_from(next).unwrap_or(usize::MAX);
            Ok(self.pos as u64)
        }
    }

    let bytes_a = named_synthetic_archive("DocA", 0x11, "custom/a.txt", b"only-in-a");
    let bytes_b = named_synthetic_archive("DocB", 0x22, "custom/b.txt", b"only-in-b");

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("source.fig");
    std::fs::write(&src, &bytes_a).unwrap();

    let mut doc = Document::open_lazy(&src).expect("open_lazy A");
    let img_entry = doc.lazy_images.values().next().unwrap().clone();
    let payload_start = usize::try_from(img_entry.header_offset + 30).unwrap();
    let payload_end = payload_start + 8192;
    assert!(
        (payload_end as u64) < bytes_a.len() as u64 - figstudio_fig::archive::TAIL_LEN,
        "trigger range must sit strictly before archive tail"
    );
    let target = doc.children(doc.pages[0])[0];
    let mut txn = Txn::new("rename A");
    txn.set_field(target, "name", Val::Str("MidStreamEdited".into()));
    doc.apply_txn(&txn).unwrap();

    let reader = MutateMidStream {
        buf: bytes_a,
        replacement: bytes_b,
        pos: 0,
        mutated: false,
        payload_start,
        payload_end,
    };
    let res = doc.write_lazy_archive(reader, Cursor::new(Vec::new()));
    assert!(
        res.is_err(),
        "in-place archive mutation during streaming must fail rather than returning mixed archive"
    );

    // Mid-stream payload-only mutation (leaving central directory and tail untouched) must also fail.
    let mut payload_flipped = named_synthetic_archive("DocA", 0x11, "custom/a.txt", b"only-in-a");
    let tail_start =
        payload_flipped.len() - usize::try_from(figstudio_fig::archive::TAIL_LEN).unwrap();
    let flip_at = payload_end + 4096;
    assert!(flip_at < tail_start);
    payload_flipped[flip_at] ^= 0xFF;
    let payload_only_reader = MutateMidStream {
        buf: named_synthetic_archive("DocA", 0x11, "custom/a.txt", b"only-in-a"),
        replacement: payload_flipped,
        pos: 0,
        mutated: false,
        payload_start,
        payload_end,
    };
    assert!(
        doc.write_lazy_archive(payload_only_reader, Cursor::new(Vec::new()))
            .is_err(),
        "mid-stream payload-only mutation with unchanged directory must fail"
    );
}

#[test]
fn browser_lazy_plan_rejects_mismatched_archive_metadata() {
    use figstudio_fig::archive;
    use figstudio_fig::lazy_save::LazyArchiveMeta;

    let bytes_a = named_synthetic_archive("DocA", 0x11, "custom/a.txt", b"only-in-a");
    let bytes_b = named_synthetic_archive("DocB", 0x22, "custom/b.txt", b"only-in-b");
    let doc_a = open_browser_lazy(&bytes_a);

    let file_len_b = bytes_b.len() as u64;
    let tail_len_b = archive::TAIL_LEN.min(file_len_b) as usize;
    let tail_b = bytes_b[bytes_b.len() - tail_len_b..].to_vec();
    let (cd_off_b, cd_size_b) = archive::central_directory(&tail_b, file_len_b).unwrap();
    let cd_b = bytes_b[cd_off_b as usize..(cd_off_b + cd_size_b) as usize].to_vec();
    let meta_b = LazyArchiveMeta::from_directory(file_len_b, tail_b, cd_off_b, cd_b).unwrap();

    assert!(meta_b.needed_local_headers(&doc_a).is_err());
    assert!(meta_b.plan(&doc_a, &[]).is_err());
}

fn entry_data_offset(bytes: &[u8], entry_name: &str) -> usize {
    let mut cursor = Cursor::new(bytes);
    let entries = figstudio_fig::archive::read_entries(&mut cursor, bytes.len() as u64).unwrap();
    let entry = entries.iter().find(|e| e.name == entry_name).unwrap();
    let h_start = usize::try_from(entry.header_offset).unwrap();
    let hdr: [u8; 30] = bytes[h_start..h_start + 30].try_into().unwrap();
    usize::try_from(entry.data_start(&hdr).unwrap()).unwrap()
}

#[test]
fn native_lazy_save_rejects_corrupt_payload_outside_tail_and_protects_destination() {
    let (bytes, deflated_hash, _deflated_data, stored_hash, _stored_data, _empty_hash) =
        synthetic_archive_bytes();
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("source.fig");
    let sentinel = dir.path().join("sentinel.fig");
    std::fs::write(&src, &bytes).unwrap();
    std::fs::write(&sentinel, b"sentinel-bytes").unwrap();

    let mut doc = Document::open_lazy(&src).expect("open_lazy");
    let target = doc.children(doc.pages[0])[0];
    let mut txn = Txn::new("rename");
    txn.set_field(target, "name", Val::Str("EditedWithCorruptSrc".into()));
    doc.apply_txn(&txn).unwrap();

    let tail_start = bytes.len() - usize::try_from(figstudio_fig::archive::TAIL_LEN).unwrap();

    // Flip one byte in the stored image payload strictly before the tail (CD & tail unchanged).
    let stored_flip = entry_data_offset(&bytes, &format!("images/{stored_hash}")) + 64;
    assert!(stored_flip < tail_start);

    let mut corrupt_stored = bytes.clone();
    corrupt_stored[stored_flip] ^= 0xFF;
    std::fs::write(&src, &corrupt_stored).unwrap();

    assert!(
        doc.save_copy_checked(Some(&src), &sentinel, true, true)
            .is_err(),
        "save_copy_checked must reject stored image payload corruption outside tail"
    );
    assert_eq!(std::fs::read(&sentinel).unwrap(), b"sentinel-bytes");
    assert!(
        doc.save_with_lazy_source(Some(&src), &sentinel).is_err(),
        "save_with_lazy_source must reject stored image payload corruption outside tail"
    );
    assert_eq!(std::fs::read(&sentinel).unwrap(), b"sentinel-bytes");
    assert!(
        doc.write_lazy_archive(Cursor::new(&corrupt_stored), Cursor::new(Vec::new()))
            .is_err(),
        "write_lazy_archive must reject stored image payload corruption"
    );

    // Flip one byte in the deflated image payload strictly before the tail (CD & tail unchanged).
    let deflated_flip = entry_data_offset(&bytes, &format!("images/{deflated_hash}")) + 16;
    assert!(deflated_flip < tail_start);

    let mut corrupt_deflated = bytes.clone();
    corrupt_deflated[deflated_flip] ^= 0xFF;
    std::fs::write(&src, &corrupt_deflated).unwrap();

    assert!(
        doc.save_copy_checked(Some(&src), &sentinel, true, true)
            .is_err(),
        "save_copy_checked must reject deflated image payload corruption outside tail"
    );
    assert_eq!(std::fs::read(&sentinel).unwrap(), b"sentinel-bytes");
    assert!(
        doc.write_lazy_archive(Cursor::new(&corrupt_deflated), Cursor::new(Vec::new()))
            .is_err(),
        "write_lazy_archive must reject deflated image payload corruption"
    );

    let mut names: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["sentinel.fig", "source.fig"]);
}

#[test]
fn browser_from_lazy_rejects_same_layout_crc_changes() {
    use figstudio_fig::archive;
    use figstudio_fig::lazy_save::LazyArchiveMeta;

    let bytes_a = named_synthetic_archive("DocA", 0x11, "custom/a.txt", b"only-in-a");
    // Identical length, entry names, methods, compressed sizes, sizes, offsets, and meta.json,
    // differing only in `custom/a.txt` payload and its central-directory CRC32.
    let bytes_y = named_synthetic_archive("DocA", 0x11, "custom/a.txt", b"changed-a");
    assert_eq!(bytes_a.len(), bytes_y.len());

    let doc_a = open_browser_lazy(&bytes_a);
    assert!(
        plan_browser_lazy(&bytes_y, &doc_a).is_err(),
        "LazyArchiveMeta::plan must reject same-layout archive with different entry CRC"
    );
    assert!(
        doc_a
            .write_lazy_archive(Cursor::new(&bytes_y), Cursor::new(Vec::new()))
            .is_err(),
        "write_lazy_archive must reject same-layout archive with different entry CRC"
    );

    // When opened through `from_lazy_with_meta` (as the browser `open_lazy` path does), even a
    // tail/comment mutation with identical entry CRCs and layout is rejected.
    let file_len = bytes_a.len() as u64;
    let tail_len = archive::TAIL_LEN.min(file_len) as usize;
    let tail_a = bytes_a[bytes_a.len() - tail_len..].to_vec();
    let (cd_off_a, cd_size_a) = archive::central_directory(&tail_a, file_len).unwrap();
    let cd_a = bytes_a[cd_off_a as usize..(cd_off_a + cd_size_a) as usize].to_vec();
    let entries_a = archive::entries(&cd_a).unwrap();
    let mut cursor = Cursor::new(&bytes_a);
    let mut raw = std::collections::HashMap::new();
    for e in entries_a
        .iter()
        .filter(|e| archive::EAGER_ENTRIES.contains(&e.name.as_str()))
    {
        raw.insert(e.name.clone(), archive::read_raw(&mut cursor, e).unwrap());
    }
    let eager_a = archive::decode_raw(&entries_a, raw).unwrap();
    let meta_a = LazyArchiveMeta::from_directory(file_len, tail_a, cd_off_a, cd_a).unwrap();
    let doc_with_meta =
        Document::from_lazy_with_meta(entries_a, eager_a, &meta_a).expect("from_lazy_with_meta");

    // Same entries and layout, differing only in trailing archive comment bytes.
    let mut bytes_commented = bytes_a.clone();
    let comment = b"extra";
    let eocd_comment_len_at = bytes_commented.len() - 2;
    assert_eq!(&bytes_commented[eocd_comment_len_at..], &[0, 0]);
    bytes_commented[eocd_comment_len_at..].copy_from_slice(&(comment.len() as u16).to_le_bytes());
    bytes_commented.extend_from_slice(comment);

    assert!(
        plan_browser_lazy(&bytes_commented, &doc_with_meta).is_err(),
        "from_lazy_with_meta must reject container tail/comment changes"
    );
    let parts = plan_browser_lazy(&bytes_a, &doc_with_meta).expect("unchanged archive plans");
    let rebuilt = assemble_parts(&bytes_a, &parts);
    assert!(Document::from_bytes(&rebuilt).is_ok());
}

#[test]
fn browser_lazy_save_verifies_source_ranges_in_bounded_chunks() {
    use figstudio_fig::lazy_save::{ArchivePart, EntryVerifier};

    let (bytes, deflated_hash, deflated_data, stored_hash, stored_data, _empty_hash) =
        synthetic_archive_bytes();
    let mut doc = open_browser_lazy(&bytes);
    let target = doc.children(doc.pages[0])[0];
    let mut txn = Txn::new("rename");
    txn.set_field(target, "name", Val::Str("BrowserVerified".into()));
    doc.apply_txn(&txn).unwrap();

    let verify_parts =
        |source: &[u8], parts: &[ArchivePart]| -> Result<(), figstudio_fig::FigError> {
            for part in parts {
                if let ArchivePart::SourceRange { offset, len, entry } = part {
                    let mut verifier = EntryVerifier::from_entry(entry)?;
                    let start = usize::try_from(*offset).unwrap();
                    let end = start + usize::try_from(*len).unwrap();
                    for chunk in source[start..end].chunks(16 * 1024) {
                        verifier.update(chunk)?;
                    }
                    verifier.finish()?;
                }
            }
            Ok(())
        };

    // 1. Unmodified source streams cleanly through EntryVerifier in 16 KiB chunks and reopens.
    let ok_parts = plan_browser_lazy(&bytes, &doc).expect("plan ok archive");
    verify_parts(&bytes, &ok_parts).expect("unmodified source ranges pass EntryVerifier");
    let rebuilt = assemble_parts(&bytes, &ok_parts);
    let reopened = Document::from_bytes(&rebuilt).expect("reopen verified archive");
    assert_eq!(reopened.images.get(&deflated_hash), Some(&deflated_data));
    assert_eq!(reopened.images.get(&stored_hash), Some(&stored_data));

    let tail_start = bytes.len() - usize::try_from(figstudio_fig::archive::TAIL_LEN).unwrap();

    // 2. Stored image corruption outside TAIL_LEN must fail EntryVerifier before publication.
    let stored_flip = entry_data_offset(&bytes, &format!("images/{stored_hash}")) + 64;
    assert!(stored_flip < tail_start);
    let mut corrupt_stored = bytes.clone();
    corrupt_stored[stored_flip] ^= 0xFF;
    let stored_parts = plan_browser_lazy(&corrupt_stored, &doc).expect("metadata-only plan");
    assert!(
        verify_parts(&corrupt_stored, &stored_parts).is_err(),
        "corrupt stored source range outside TAIL_LEN must fail EntryVerifier"
    );

    // 3. Deflated image corruption outside TAIL_LEN must fail EntryVerifier before publication.
    let deflated_flip = entry_data_offset(&bytes, &format!("images/{deflated_hash}")) + 16;
    assert!(deflated_flip < tail_start);
    let mut corrupt_deflated = bytes.clone();
    corrupt_deflated[deflated_flip] ^= 0xFF;
    let deflated_parts = plan_browser_lazy(&corrupt_deflated, &doc).expect("metadata-only plan");
    assert!(
        verify_parts(&corrupt_deflated, &deflated_parts).is_err(),
        "corrupt deflated source range outside TAIL_LEN must fail EntryVerifier"
    );

    // 4. Truncated and over-long SourceRange feeds must fail EntryVerifier cleanly.
    let first_range = ok_parts
        .iter()
        .find_map(|p| match p {
            ArchivePart::SourceRange { offset, len, entry } if *len > 32 => {
                Some((*offset as usize, *len as usize, entry))
            }
            _ => None,
        })
        .expect("non-trivial SourceRange");
    let (off, len, entry) = first_range;
    let mut short = EntryVerifier::from_entry(entry).unwrap();
    short.update(&bytes[off..off + len - 1]).unwrap();
    assert!(short.finish().is_err(), "truncated range must fail finish");

    let mut over = EntryVerifier::from_entry(entry).unwrap();
    over.update(&bytes[off..off + len]).unwrap();
    assert!(over.update(&[0u8]).is_err(), "extra byte must fail update");
}

fn deflate_raw_with_crc(plain: &[u8]) -> (Vec<u8>, u32) {
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(plain).unwrap();
    let compressed = enc.finish().unwrap();
    let mut crc = flate2::Crc::new();
    crc.update(plain);
    (compressed, crc.sum())
}

fn synthetic_entry(
    name: &str,
    method: u16,
    crc32: u32,
    compressed_size: u64,
    size: u64,
) -> figstudio_fig::archive::Entry {
    figstudio_fig::archive::Entry {
        name: name.to_owned(),
        method,
        crc32,
        compressed_size,
        size,
        header_offset: 0,
    }
}

/// Feeds `chunks` into `EntryVerifier` and returns the first error from `update` or `finish`.
fn verify_chunks(
    entry: &figstudio_fig::archive::Entry,
    chunks: &[&[u8]],
) -> Result<(), figstudio_fig::FigError> {
    let mut verifier = figstudio_fig::lazy_save::EntryVerifier::from_entry(entry)?;
    for chunk in chunks {
        verifier.update(chunk)?;
    }
    verifier.finish()
}

#[test]
fn entry_verifier_requires_deflate_stream_to_consume_full_compressed_range() {
    use figstudio_fig::lazy_save::EntryVerifier;

    let small_plain = b"small deflated payload for range verification";
    let (small_deflated, small_crc) = deflate_raw_with_crc(small_plain);

    // >32 KiB uncompressed payload so output spans multiple internal 32 KiB scratch drains.
    let large_plain: Vec<u8> = b"LARGE-DEFLATED-PAYLOAD-0123456789abcdef"
        .iter()
        .copied()
        .cycle()
        .take(96 * 1024)
        .collect();
    let (large_deflated, large_crc) = deflate_raw_with_crc(&large_plain);

    for (label, plain, deflated, crc) in [
        ("small", small_plain.as_slice(), &small_deflated, small_crc),
        ("large", large_plain.as_slice(), &large_deflated, large_crc),
    ] {
        // 1. Valid stream: single chunk + empty update, and byte-by-byte feeding.
        let valid_entry = synthetic_entry(
            &format!("images/{label}"),
            8,
            crc,
            deflated.len() as u64,
            plain.len() as u64,
        );
        verify_chunks(&valid_entry, &[deflated.as_slice(), &[]])
            .unwrap_or_else(|e| panic!("{label} valid single-chunk failed: {e}"));

        let mut byte_verifier = EntryVerifier::from_entry(&valid_entry).unwrap();
        for b in deflated.chunks(1) {
            byte_verifier
                .update(b)
                .unwrap_or_else(|e| panic!("{label} valid 1-byte chunk failed: {e}"));
        }
        byte_verifier
            .finish()
            .unwrap_or_else(|e| panic!("{label} valid 1-byte finish failed: {e}"));

        // 2. Trailing 1 byte and trailing multi-byte garbage in the SAME chunk.
        for trailing in [&[0x00u8][..], &[0xFFu8][..], b"TRAILING-GARBAGE"] {
            let mut padded = deflated.clone();
            padded.extend_from_slice(trailing);
            let padded_entry = synthetic_entry(
                &format!("images/{label}_same"),
                8,
                crc,
                padded.len() as u64,
                plain.len() as u64,
            );
            let err = verify_chunks(&padded_entry, &[&padded]).expect_err(&format!(
                "{label}: trailing {} bytes in same chunk must be rejected",
                trailing.len()
            ));
            assert!(
                err.to_string().contains("trailing") || err.to_string().contains("deflate"),
                "{label}: unexpected error for same-chunk trailing bytes: {err}"
            );

            // Even if a caller ignores the update() error and calls finish(), finish() must fail.
            let mut ignored = EntryVerifier::from_entry(&padded_entry).unwrap();
            let _ = ignored.update(&padded);
            assert!(
                ignored.finish().is_err(),
                "{label}: finish() must also reject trailing bytes if update error was ignored"
            );

            // 3. Trailing bytes delivered in a SEPARATE chunk after the valid stream finished.
            let mut sep = EntryVerifier::from_entry(&padded_entry).unwrap();
            sep.update(deflated)
                .unwrap_or_else(|e| panic!("{label}: valid prefix chunk failed: {e}"));
            let sep_err = sep.update(trailing).expect_err(&format!(
                "{label}: trailing {} bytes in separate chunk must fail update()",
                trailing.len()
            ));
            assert!(
                sep_err.to_string().contains("trailing") || sep_err.to_string().contains("deflate"),
                "{label}: unexpected error for separate-chunk trailing bytes: {sep_err}"
            );
            assert!(
                sep.finish().is_err(),
                "{label}: finish() must also fail after separate-chunk trailing bytes"
            );

            // 4. Byte-by-byte feeding of a stream with trailing bytes must fail.
            let mut by_byte = EntryVerifier::from_entry(&padded_entry).unwrap();
            let mut saw_err = false;
            for b in padded.chunks(1) {
                if by_byte.update(b).is_err() {
                    saw_err = true;
                    break;
                }
            }
            if !saw_err {
                saw_err = by_byte.finish().is_err();
            }
            assert!(
                saw_err,
                "{label}: 1-byte feeding with {} trailing bytes must fail",
                trailing.len()
            );
        }
    }

    // 5. Valid empty deflate payload (0 uncompressed bytes -> 2-byte [0x03, 0x00] stream).
    let (empty_deflated, empty_crc) = deflate_raw_with_crc(b"");
    assert_eq!(empty_crc, 0);
    let empty_entry = synthetic_entry("images/empty_def", 8, 0, empty_deflated.len() as u64, 0);
    verify_chunks(&empty_entry, &[&empty_deflated]).expect("valid empty deflate single chunk");
    let byte_slices: Vec<&[u8]> = empty_deflated.chunks(1).collect();
    verify_chunks(&empty_entry, &byte_slices).expect("valid empty deflate byte-by-byte");

    // Empty deflate with trailing byte (same chunk and next chunk) must fail.
    let mut empty_padded = empty_deflated.clone();
    empty_padded.push(0x00);
    let empty_padded_entry =
        synthetic_entry("images/empty_def_trail", 8, 0, empty_padded.len() as u64, 0);
    assert!(
        verify_chunks(&empty_padded_entry, &[&empty_padded]).is_err(),
        "empty deflate with trailing byte in same chunk must fail"
    );
    assert!(
        verify_chunks(&empty_padded_entry, &[&empty_deflated, &[0x00]]).is_err(),
        "empty deflate with trailing byte in next chunk must fail"
    );

    // 0 compressed bytes is valid for Stored(0) but incomplete for Deflated(8).
    let zero_stored = synthetic_entry("images/zero_stored", 0, 0, 0, 0);
    verify_chunks(&zero_stored, &[]).expect("0-byte stored entry passes");
    let zero_deflated = synthetic_entry("images/zero_deflated", 8, 0, 0, 0);
    assert!(
        verify_chunks(&zero_deflated, &[]).is_err(),
        "0-compressed-byte deflated entry must fail as incomplete stream"
    );

    // 6. Truncated deflate stream: non-final stored block decoding to "hello" (exact size + CRC)
    //    but missing its BFINAL=1 terminator block.
    let mut hello_crc = flate2::Crc::new();
    hello_crc.update(b"hello");
    let hello_crc = hello_crc.sum();
    let mut non_final_block = vec![0x00, 0x05, 0x00, 0xfa, 0xff];
    non_final_block.extend_from_slice(b"hello");
    let truncated_entry = synthetic_entry(
        "images/truncated_no_eob",
        8,
        hello_crc,
        non_final_block.len() as u64,
        5,
    );
    assert!(
        verify_chunks(&truncated_entry, &[&non_final_block]).is_err(),
        "truncated deflate stream missing final block must fail even when size and CRC match"
    );
    // Appending the final empty fixed-Huffman block [0x03, 0x00] completes the stream cleanly.
    let mut completed = non_final_block.clone();
    completed.extend_from_slice(&[0x03, 0x00]);
    let completed_entry = synthetic_entry(
        "images/completed_eob",
        8,
        hello_crc,
        completed.len() as u64,
        5,
    );
    verify_chunks(&completed_entry, &[&completed]).expect("completed two-block deflate passes");
    // Adding 1 trailing byte after that final block must fail.
    let mut over_completed = completed;
    over_completed.push(0x42);
    let over_completed_entry = synthetic_entry(
        "images/over_completed",
        8,
        hello_crc,
        over_completed.len() as u64,
        5,
    );
    assert!(
        verify_chunks(&over_completed_entry, &[&over_completed]).is_err(),
        "trailing byte after completed multi-block deflate must fail"
    );

    // Missing compressed bytes (fewer supplied than declared) still fails cleanly.
    let short_entry = synthetic_entry(
        "images/short_feed",
        8,
        small_crc,
        small_deflated.len() as u64,
        small_plain.len() as u64,
    );
    assert!(
        verify_chunks(&short_entry, &[&small_deflated[..small_deflated.len() - 1]]).is_err(),
        "missing compressed bytes must fail finish"
    );

    // 7. Every entry of a real public fixture verifies cleanly through EntryVerifier.
    let fixture_bytes = std::fs::read(fixture("structure.fig")).unwrap();
    let mut fixture_cursor = Cursor::new(&fixture_bytes);
    let fixture_entries =
        figstudio_fig::archive::read_entries(&mut fixture_cursor, fixture_bytes.len() as u64)
            .unwrap();
    assert!(!fixture_entries.is_empty());
    for entry in &fixture_entries {
        let raw = figstudio_fig::archive::read_raw(&mut fixture_cursor, entry).unwrap();
        verify_chunks(entry, &[&raw])
            .unwrap_or_else(|e| panic!("fixture entry {} failed EntryVerifier: {e}", entry.name));
    }
}

/// Builds a synthetic `.fig` ZIP archive whose deflated image entry stores `valid_deflate || trailing`
/// with both local header and central directory declaring `compressed_size = valid_deflate.len() + trailing.len()`,
/// while `size` and `crc32` match the uncompressed payload.
fn archive_with_deflate_trailing_bytes(
    deflated_data: Vec<u8>,
    trailing: &[u8],
) -> (Vec<u8>, String, Vec<u8>) {
    let base = Document::open(fixture("structure.fig")).expect("open structure.fig");
    let canvas = base.encode_canvas().expect("encode canvas");
    let thumb = base.thumbnail.clone().expect("structure.fig has thumbnail");

    let deflated_hash = figstudio_fig::sha1::sha1_hex(&deflated_data);
    let (valid_deflate, expected_crc) = deflate_raw_with_crc(&deflated_data);

    let mut raw_payload = valid_deflate;
    raw_payload.extend_from_slice(trailing);

    // Put a 96 KiB stored image after the deflated entry so the deflated payload sits strictly
    // before `TAIL_LEN`.
    let stored_data = vec![0x33u8; 96 * 1024];
    let stored_hash = figstudio_fig::sha1::sha1_hex(&stored_data);
    let target_name = format!("images/{deflated_hash}");

    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated_opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    z.start_file("canvas.fig", stored).unwrap();
    z.write_all(&canvas).unwrap();
    z.start_file("meta.json", stored).unwrap();
    z.write_all(br#"{"file_name":"Trailing Range Check"}"#)
        .unwrap();
    z.start_file("thumbnail.png", stored).unwrap();
    z.write_all(&thumb).unwrap();
    // Real ZipWriter 0-byte deflated entry (writes a 2-byte `[0x03, 0x00]` deflate stream).
    z.start_file("custom/empty_deflated.txt", deflated_opts)
        .unwrap();
    z.add_directory("images/", stored).unwrap();
    // Write the raw `[valid_deflate || trailing]` bytes as Stored first so every archive offset
    // and `compressed_size` is exact, then patch method, crc32, and uncompressed size in both
    // the local header and the central directory record.
    z.start_file(&target_name, stored).unwrap();
    z.write_all(&raw_payload).unwrap();
    z.start_file(format!("images/{stored_hash}"), stored)
        .unwrap();
    z.write_all(&stored_data).unwrap();
    let mut bytes = z.finish().unwrap().into_inner();

    let file_len = bytes.len() as u64;
    let tail_len = figstudio_fig::archive::TAIL_LEN.min(file_len) as usize;
    let (cd_offset, cd_size) =
        figstudio_fig::archive::central_directory(&bytes[bytes.len() - tail_len..], file_len)
            .unwrap();
    let cd_start = usize::try_from(cd_offset).unwrap();
    let cd_end = cd_start + usize::try_from(cd_size).unwrap();

    // Locate target entry in central directory and patch both CD and local header.
    let mut at = cd_start;
    let mut patched = false;
    while at + 46 <= cd_end {
        assert_eq!(&bytes[at..at + 4], &[0x50, 0x4b, 0x01, 0x02]);
        let name_len = usize::from(u16::from_le_bytes(
            bytes[at + 28..at + 30].try_into().unwrap(),
        ));
        let extra_len = usize::from(u16::from_le_bytes(
            bytes[at + 30..at + 32].try_into().unwrap(),
        ));
        let comment_len = usize::from(u16::from_le_bytes(
            bytes[at + 32..at + 34].try_into().unwrap(),
        ));
        let name = &bytes[at + 46..at + 46 + name_len];
        if name == target_name.as_bytes() {
            let local_off = usize::try_from(u32::from_le_bytes(
                bytes[at + 42..at + 46].try_into().unwrap(),
            ))
            .unwrap();
            assert_eq!(&bytes[local_off..local_off + 4], &[0x50, 0x4b, 0x03, 0x04]);
            let declared_comp = u32::try_from(raw_payload.len()).unwrap();
            let declared_uncomp = u32::try_from(deflated_data.len()).unwrap();

            // Central directory: method=8, crc32, uncompressed_size (compressed_size already matches).
            assert_eq!(
                u32::from_le_bytes(bytes[at + 20..at + 24].try_into().unwrap()),
                declared_comp
            );
            bytes[at + 10..at + 12].copy_from_slice(&8u16.to_le_bytes());
            bytes[at + 16..at + 20].copy_from_slice(&expected_crc.to_le_bytes());
            bytes[at + 24..at + 28].copy_from_slice(&declared_uncomp.to_le_bytes());

            // Local file header: method=8, crc32, uncompressed_size (compressed_size already matches).
            assert_eq!(
                u32::from_le_bytes(bytes[local_off + 18..local_off + 22].try_into().unwrap()),
                declared_comp
            );
            bytes[local_off + 8..local_off + 10].copy_from_slice(&8u16.to_le_bytes());
            bytes[local_off + 14..local_off + 18].copy_from_slice(&expected_crc.to_le_bytes());
            bytes[local_off + 22..local_off + 26].copy_from_slice(&declared_uncomp.to_le_bytes());

            patched = true;
            break;
        }
        at += 46 + name_len + extra_len + comment_len;
    }
    assert!(patched, "target deflated entry must be patched");
    (bytes, deflated_hash, deflated_data)
}

#[test]
fn lazy_save_rejects_deflated_entry_with_trailing_bytes_and_protects_destination() {
    use figstudio_fig::lazy_save::{ArchivePart, EntryVerifier};

    let repetitive_data: Vec<u8> = b"TRAILING-RANGE-DEFLATED-IMAGE-0123456789"
        .iter()
        .copied()
        .cycle()
        .take(48 * 1024)
        .collect();

    // Positive control: 0 trailing bytes (plus real 0-byte deflated entry) saves and reopens cleanly.
    let (clean_bytes, clean_hash, clean_data) =
        archive_with_deflate_trailing_bytes(repetitive_data.clone(), &[]);
    let dir = tempfile::tempdir().unwrap();
    let clean_src = dir.path().join("clean.fig");
    let clean_dst = dir.path().join("clean_copy.fig");
    std::fs::write(&clean_src, &clean_bytes).unwrap();
    let mut clean_doc = Document::open_lazy(&clean_src).expect("open_lazy clean");
    let clean_target = clean_doc.children(clean_doc.pages[0])[0];
    let mut txn = Txn::new("rename clean");
    txn.set_field(clean_target, "name", Val::Str("CleanDeflateOk".into()));
    clean_doc.apply_txn(&txn).unwrap();
    clean_doc
        .save_copy_checked(Some(&clean_src), &clean_dst, false, true)
        .expect("0-trailing-byte patched deflated archive must save cleanly");
    let reopened = Document::open(&clean_dst).expect("reopen clean copy");
    assert_eq!(reopened.node(clean_target).unwrap().name, "CleanDeflateOk");
    assert_eq!(reopened.images.get(&clean_hash), Some(&clean_data));

    // Negative case 1: valid deflate stream + trailing bytes inside the declared compressed range,
    // with matching uncompressed size and CRC32.
    let (bad_bytes, bad_hash, bad_data) =
        archive_with_deflate_trailing_bytes(repetitive_data, b"\xDE\xAD\xBE\xEF");
    // Sanity check: the entry inflates to `bad_data` with matching CRC32 in standard zip::ZipArchive,
    // proving the only defect is the trailing bytes inside the declared deflate range.
    {
        let mut z = zip::ZipArchive::new(Cursor::new(&bad_bytes)).expect("parsable zip");
        let mut entry = z.by_name(&format!("images/{bad_hash}")).unwrap();
        assert_eq!(entry.compression(), zip::CompressionMethod::Deflated);
        let mut inflated = Vec::new();
        entry.read_to_end(&mut inflated).unwrap();
        assert_eq!(inflated, bad_data);
    }

    let bad_dir = tempfile::tempdir().unwrap();
    let bad_src = bad_dir.path().join("trailing.fig");
    let new_dst = bad_dir.path().join("new_copy.fig");
    let sentinel = bad_dir.path().join("sentinel.fig");
    std::fs::write(&bad_src, &bad_bytes).unwrap();
    std::fs::write(&sentinel, b"untouched-destination").unwrap();

    let mut bad_doc = Document::open_lazy(&bad_src).expect("open_lazy trailing");
    let bad_target = bad_doc.children(bad_doc.pages[0])[0];
    let mut bad_txn = Txn::new("rename bad");
    bad_txn.set_field(bad_target, "name", Val::Str("ShouldNotPublish".into()));
    bad_doc.apply_txn(&bad_txn).unwrap();

    assert!(
        bad_doc
            .write_lazy_archive(Cursor::new(&bad_bytes), Cursor::new(Vec::new()))
            .is_err(),
        "write_lazy_archive must reject deflated entry with trailing bytes in declared range"
    );
    assert!(
        bad_doc
            .save_copy_checked(Some(&bad_src), &new_dst, false, true)
            .is_err(),
        "save_copy_checked must reject deflated entry with trailing bytes"
    );
    assert!(
        !new_dst.exists(),
        "failed lazy save must not publish new destination"
    );
    assert!(
        bad_doc
            .save_copy_checked(Some(&bad_src), &sentinel, true, true)
            .is_err(),
        "overwrite save_copy_checked must reject deflated entry with trailing bytes"
    );
    assert_eq!(
        std::fs::read(&sentinel).unwrap(),
        b"untouched-destination",
        "existing destination must remain untouched on failure"
    );
    assert!(
        bad_doc
            .save_with_lazy_source(Some(&bad_src), &sentinel)
            .is_err(),
        "save_with_lazy_source must reject deflated entry with trailing bytes"
    );
    assert_eq!(
        std::fs::read(&sentinel).unwrap(),
        b"untouched-destination",
        "existing destination must remain untouched after save_with_lazy_source failure"
    );

    // Ensure no `.saving` temp files were left behind.
    let mut names: Vec<String> = std::fs::read_dir(bad_dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["sentinel.fig", "trailing.fig"]);

    // Browser zero-copy verification path must also reject the trailing-byte SourceRange.
    let browser_doc = open_browser_lazy(&bad_bytes);
    let parts = plan_browser_lazy(&bad_bytes, &browser_doc).expect("metadata-only plan");
    let mut verify_result = Ok(());
    for part in &parts {
        if let ArchivePart::SourceRange { offset, len, entry } = part {
            let start = usize::try_from(*offset).unwrap();
            let end = start + usize::try_from(*len).unwrap();
            let mut verifier = EntryVerifier::from_entry(entry).unwrap();
            for chunk in bad_bytes[start..end].chunks(4096) {
                if let Err(e) = verifier.update(chunk) {
                    verify_result = Err(e);
                    break;
                }
            }
            if verify_result.is_ok()
                && let Err(e) = verifier.finish()
            {
                verify_result = Err(e);
            }
            if verify_result.is_err() {
                break;
            }
        }
    }
    assert!(
        verify_result.is_err(),
        "browser SourceRange verification must reject deflated entry with trailing bytes"
    );

    // Negative case 2: incompressible >16 KiB deflated payload spanning multiple `io::copy`
    // streaming chunks (8 KiB each) with a single trailing byte at the end of the range.
    let mut state = 0x1234_5678_9ABC_DEF0u64;
    let incompressible: Vec<u8> = (0..16 * 1024)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state & 0xFF) as u8
        })
        .collect();
    let (multi_clean, _, _) = archive_with_deflate_trailing_bytes(incompressible.clone(), &[]);
    let multi_clean_doc = open_browser_lazy(&multi_clean);
    multi_clean_doc
        .write_lazy_archive(Cursor::new(&multi_clean), Cursor::new(Vec::new()))
        .expect("multi-chunk deflated payload without trailing bytes succeeds");

    let (multi_bad, _, _) = archive_with_deflate_trailing_bytes(incompressible, &[0x00]);
    let multi_bad_doc = open_browser_lazy(&multi_bad);
    assert!(
        multi_bad_doc
            .write_lazy_archive(Cursor::new(&multi_bad), Cursor::new(Vec::new()))
            .is_err(),
        "multi-chunk deflated payload with 1 trailing byte must fail write_lazy_archive"
    );
}

/// Decrements EOCD's (and, if present, ZIP64 EOCD's) `disk_entries` and `total_entries` by 1
/// while keeping the central directory byte slice intact so `zip::ZipArchive` stops one entry
/// short of the central directory's actual records.
fn patch_eocd_total_entries_minus_one(bytes: &mut [u8]) {
    let eocd_sig = 0x0605_4b50u32.to_le_bytes();
    let eocd_at = (0..=bytes.len().saturating_sub(22))
        .rev()
        .find(|&i| {
            bytes[i..i + 4] == eocd_sig
                && i + 22
                    + usize::from(u16::from_le_bytes(
                        bytes[i + 20..i + 22].try_into().unwrap(),
                    ))
                    == bytes.len()
        })
        .expect("EOCD present");
    let disk_entries = u16::from_le_bytes(bytes[eocd_at + 8..eocd_at + 10].try_into().unwrap());
    let total_entries = u16::from_le_bytes(bytes[eocd_at + 10..eocd_at + 12].try_into().unwrap());
    assert!(total_entries >= 2, "need at least 2 entries to decrement");
    if disk_entries != u16::MAX {
        bytes[eocd_at + 8..eocd_at + 10].copy_from_slice(&(disk_entries - 1).to_le_bytes());
    }
    if total_entries != u16::MAX {
        bytes[eocd_at + 10..eocd_at + 12].copy_from_slice(&(total_entries - 1).to_le_bytes());
    }
    if eocd_at >= 20 && bytes[eocd_at - 20..eocd_at - 16] == 0x0706_4b50u32.to_le_bytes() {
        let z64_off = usize::try_from(u64::from_le_bytes(
            bytes[eocd_at - 12..eocd_at - 4].try_into().unwrap(),
        ))
        .unwrap();
        assert_eq!(
            &bytes[z64_off..z64_off + 4],
            &0x0606_4b50u32.to_le_bytes(),
            "ZIP64 EOCD signature"
        );
        let z64_disk = u64::from_le_bytes(bytes[z64_off + 24..z64_off + 32].try_into().unwrap());
        let z64_total = u64::from_le_bytes(bytes[z64_off + 32..z64_off + 40].try_into().unwrap());
        bytes[z64_off + 24..z64_off + 32].copy_from_slice(&(z64_disk - 1).to_le_bytes());
        bytes[z64_off + 32..z64_off + 40].copy_from_slice(&(z64_total - 1).to_le_bytes());
    }
}

#[test]
fn browser_lazy_save_rejects_eocd_entry_count_below_central_directory() {
    use figstudio_fig::archive;
    use figstudio_fig::lazy_save::LazyArchiveMeta;

    // 1. Standard (non-ZIP64) archive whose last entry is an image entry.
    let (clean_bytes, ..) = synthetic_archive_bytes();
    let mut truncated_eocd = clean_bytes.clone();
    patch_eocd_total_entries_minus_one(&mut truncated_eocd);

    let file_len = truncated_eocd.len() as u64;
    let tail_len = archive::TAIL_LEN.min(file_len) as usize;
    let tail = truncated_eocd[truncated_eocd.len() - tail_len..].to_vec();
    let (cd_offset, cd_size) = archive::central_directory(&tail, file_len).unwrap();
    let cd = truncated_eocd[cd_offset as usize..(cd_offset + cd_size) as usize].to_vec();
    let cd_entries = archive::entries(&cd).unwrap();
    let zip_count = zip::ZipArchive::new(Cursor::new(&truncated_eocd))
        .unwrap()
        .len();
    assert_eq!(
        zip_count + 1,
        cd_entries.len(),
        "EOCD must declare one fewer entry than the central directory records"
    );

    // Browser lazy save must reject mismatched EOCD entry counts up front rather than planning a
    // copy that silently drops the final image entry.
    assert!(
        LazyArchiveMeta::from_directory(file_len, tail, cd_offset, cd).is_err(),
        "LazyArchiveMeta::from_directory must reject EOCD total_entries < CD entry count"
    );
    let doc = open_browser_lazy(&truncated_eocd);
    assert!(
        plan_browser_lazy(&truncated_eocd, &doc).is_err(),
        "browser lazy plan must reject EOCD total_entries < CD entry count"
    );
    assert!(
        doc.write_lazy_archive(Cursor::new(&truncated_eocd), Cursor::new(Vec::new()))
            .is_err(),
        "desktop write_lazy_archive must also reject EOCD total_entries < CD entry count"
    );

    // 2. Genuine ZIP64 EOCD + Locator archive: matching entry count plans cleanly, while
    //    decrementing ZIP64 EOCD total_entries by 1 is rejected by LazyArchiveMeta::from_directory.
    let base = Document::open(fixture("structure.fig")).unwrap();
    let canvas = base.encode_canvas().unwrap();
    let img_data = vec![0xCDu8; 4096];
    let img_hash = figstudio_fig::sha1::sha1_hex(&img_data);
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    z.start_file("canvas.fig", stored).unwrap();
    z.write_all(&canvas).unwrap();
    z.start_file(format!("images/{img_hash}"), stored).unwrap();
    z.write_all(&img_data).unwrap();
    let raw_zip = z.finish().unwrap().into_inner();

    let build_z64 = |declared_entries: u64| -> Vec<u8> {
        let eocd_at = raw_zip.len() - 22;
        let cd_size = u64::from(u32::from_le_bytes(
            raw_zip[eocd_at + 12..eocd_at + 16].try_into().unwrap(),
        ));
        let cd_offset = u64::from(u32::from_le_bytes(
            raw_zip[eocd_at + 16..eocd_at + 20].try_into().unwrap(),
        ));
        let mut out = raw_zip[..eocd_at].to_vec();
        let z64_off = out.len() as u64;
        out.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
        out.extend_from_slice(&44u64.to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&declared_entries.to_le_bytes());
        out.extend_from_slice(&declared_entries.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&z64_off.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&u16::MAX.to_le_bytes());
        out.extend_from_slice(&u16::MAX.to_le_bytes());
        out.extend_from_slice(&u32::MAX.to_le_bytes());
        out.extend_from_slice(&u32::MAX.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    };

    let z64_clean = build_z64(2);
    let z64_clean_doc = open_browser_lazy(&z64_clean);
    let z64_parts = plan_browser_lazy(&z64_clean, &z64_clean_doc).expect("clean ZIP64 plans ok");
    let z64_rebuilt = assemble_parts(&z64_clean, &z64_parts);
    assert_eq!(
        Document::from_bytes(&z64_rebuilt)
            .unwrap()
            .images
            .get(&img_hash),
        Some(&img_data)
    );

    let z64_truncated = build_z64(1);
    let z64_len = z64_truncated.len() as u64;
    let z64_tail_len = archive::TAIL_LEN.min(z64_len) as usize;
    let z64_tail = z64_truncated[z64_truncated.len() - z64_tail_len..].to_vec();
    let (z64_cd_off, z64_cd_size) = archive::central_directory(&z64_tail, z64_len).unwrap();
    let z64_cd = z64_truncated[z64_cd_off as usize..(z64_cd_off + z64_cd_size) as usize].to_vec();
    assert!(
        LazyArchiveMeta::from_directory(z64_len, z64_tail, z64_cd_off, z64_cd).is_err(),
        "LazyArchiveMeta::from_directory must reject ZIP64 EOCD total_entries < CD entry count"
    );
}

#[cfg(unix)]
#[test]
fn save_copy_checked_resolves_relative_out_path_for_symlinked_source() {
    use std::path::Path;

    let root = tempfile::tempdir().unwrap();
    let dir_a = root.path().join("dir_a");
    let dir_b = root.path().join("dir_b");
    let dir_c = root.path().join("dir_c");
    let sub_b = dir_b.join("sub");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&sub_b).unwrap();
    std::fs::create_dir_all(&dir_c).unwrap();

    let (bytes, deflated_hash, deflated_data, stored_hash, stored_data, _empty_hash) =
        synthetic_archive_bytes();
    let real_src = dir_b.join("real.fig");
    std::fs::write(&real_src, &bytes).unwrap();
    let link_src = dir_a.join("link.fig");
    std::os::unix::fs::symlink(&real_src, &link_src).unwrap();

    let canon_dir_b = std::fs::canonicalize(&dir_b).unwrap();
    let canon_sub_b = std::fs::canonicalize(&sub_b).unwrap();

    // Prepare destination traps inside dir_b:
    // - dangling symlink destination
    let dangling_dest = dir_b.join("dangling_dest.fig");
    std::os::unix::fs::symlink(dir_b.join("never.fig"), &dangling_dest).unwrap();
    // - symlink destination pointing to an existing file
    let existing_sibling = dir_b.join("existing_sibling.fig");
    std::fs::write(&existing_sibling, b"keep-existing-sibling").unwrap();
    let live_dest_link = dir_b.join("live_dest_link.fig");
    std::os::unix::fs::symlink(&existing_sibling, &live_dest_link).unwrap();
    // - symlinked directory inside dir_b escaping to dir_c
    let escape_dir = dir_b.join("escape_dir");
    std::os::unix::fs::symlink(&dir_c, &escape_dir).unwrap();
    // - hard link to real_src inside dir_b
    let hardlink_src = dir_b.join("hardlink_src.fig");
    std::fs::hard_link(&real_src, &hardlink_src).unwrap();

    for (lazy, copy_name, nested_name) in [
        (false, "eager_copy.fig", "sub/eager_nested.fig"),
        (true, "lazy_copy.fig", "sub/lazy_nested.fig"),
    ] {
        let mut doc = if lazy {
            Document::open_lazy(&link_src).expect("open_lazy via symlink")
        } else {
            Document::open(&link_src).expect("open via symlink")
        };
        let target = doc.children(doc.pages[0])[0];
        let mut txn = Txn::new("rename via symlink");
        txn.set_field(target, "name", Val::Str(format!("SymlinkCopy-{lazy}")));
        doc.apply_txn(&txn).unwrap();

        // 1. Valid sibling relative copy resolves into canonical dir_b, not dir_a.
        let saved = doc
            .save_copy_checked(Some(&link_src), Path::new(copy_name), false, true)
            .unwrap_or_else(|e| panic!("lazy={lazy}: relative sibling copy must succeed: {e}"));
        assert_eq!(saved, canon_dir_b.join(copy_name));
        assert!(
            !dir_a.join(copy_name).exists(),
            "lazy={lazy}: copy must land in canonical target dir_b, not symlink dir_a"
        );
        let reopened = Document::open(&saved).expect("reopen saved copy");
        assert_eq!(
            reopened.node(target).unwrap().name,
            format!("SymlinkCopy-{lazy}")
        );
        assert_eq!(reopened.images.get(&deflated_hash), Some(&deflated_data));
        assert_eq!(reopened.images.get(&stored_hash), Some(&stored_data));

        // 2. Valid nested relative copy inside dir_b/sub succeeds.
        let nested = doc
            .save_copy_checked(Some(&link_src), Path::new(nested_name), false, true)
            .unwrap_or_else(|e| panic!("lazy={lazy}: nested relative copy must succeed: {e}"));
        assert_eq!(
            nested,
            canon_sub_b.join(Path::new(nested_name).file_name().unwrap())
        );
        assert!(Document::open(&nested).is_ok());

        // 3. Path traversal is still refused.
        assert!(
            doc.save_copy_checked(Some(&link_src), Path::new("../escape.fig"), false, true)
                .is_err(),
            "lazy={lazy}: '..' traversal must be rejected"
        );
        // 4. Non-.fig extension is still refused.
        assert!(
            doc.save_copy_checked(Some(&link_src), Path::new("bad.txt"), false, true)
                .is_err(),
            "lazy={lazy}: non-.fig extension must be rejected"
        );
        // 5. Symlink destinations inside dir_b (dangling or live) are still refused.
        assert!(
            doc.save_copy_checked(Some(&link_src), Path::new("dangling_dest.fig"), true, true)
                .is_err(),
            "lazy={lazy}: dangling symlink destination must be rejected"
        );
        assert!(!dir_b.join("never.fig").exists());
        assert!(
            doc.save_copy_checked(Some(&link_src), Path::new("live_dest_link.fig"), true, true)
                .is_err(),
            "lazy={lazy}: live symlink destination must be rejected"
        );
        assert_eq!(
            std::fs::read(&existing_sibling).unwrap(),
            b"keep-existing-sibling"
        );
        // 6. Symlinked subdirectory escaping dir_b is still refused.
        assert!(
            doc.save_copy_checked(
                Some(&link_src),
                Path::new("escape_dir/out.fig"),
                false,
                true
            )
            .is_err(),
            "lazy={lazy}: symlinked subdir escaping confinement must be rejected"
        );
        assert!(!dir_c.join("out.fig").exists());
        // 7. Absolute path in dir_a (outside canonical dir_b) is still refused when confined.
        let outside_abs = dir_a.join("outside.fig");
        assert!(
            doc.save_copy_checked(Some(&link_src), &outside_abs, false, true)
                .is_err(),
            "lazy={lazy}: absolute path in dir_a outside dir_b confinement must be rejected"
        );
        assert!(!outside_abs.exists());
        // 8. Overwriting real.fig via relative name or hard link is still refused even with overwrite=true.
        for overwrite in [false, true] {
            assert!(
                doc.save_copy_checked(Some(&link_src), Path::new("real.fig"), overwrite, true)
                    .is_err(),
                "lazy={lazy} overwrite={overwrite}: must refuse to overwrite real source"
            );
            assert!(
                doc.save_copy_checked(
                    Some(&link_src),
                    Path::new("hardlink_src.fig"),
                    overwrite,
                    true,
                )
                .is_err(),
                "lazy={lazy} overwrite={overwrite}: must refuse to overwrite hard link to real source"
            );
        }
        // 9. Refusing to clobber existing sibling when overwrite=false.
        assert!(
            doc.save_copy_checked(
                Some(&link_src),
                Path::new("existing_sibling.fig"),
                false,
                true,
            )
            .is_err(),
            "lazy={lazy}: overwrite=false must refuse existing sibling"
        );
    }

    assert_eq!(
        std::fs::read(&real_src).unwrap(),
        bytes,
        "original source file must remain untouched"
    );
    for dir in [&dir_a, &dir_b, &sub_b, &dir_c] {
        for entry in std::fs::read_dir(dir).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            assert!(
                !name.ends_with(".saving"),
                "temp file left behind in {}: {name}",
                dir.display()
            );
        }
    }
}
