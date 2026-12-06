//! Reading archives piece by piece (`archive`, `open_lazy`) against reading them whole.

use std::io::{Cursor, Read, Write};
use std::path::PathBuf;

use figstudio_fig::{Document, archive};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(format!("{name}.fig"))
}

const FIXTURES: [&str; 10] = [
    "broken_images",
    "corners",
    "motion",
    "motion-probe",
    "noise_and_grain",
    "sections",
    "shaders",
    "stacks_wrap",
    "structure",
    "vector",
];

/// Every entry, as the zip crate reads it: (name, method, compressed size, size, contents).
fn zip_crate_entries(bytes: &[u8]) -> Vec<(String, u16, u64, u64, Vec<u8>)> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..z.len())
        .map(|i| {
            let mut e = z.by_index(i).unwrap();
            let method = match e.compression() {
                zip::CompressionMethod::Stored => 0,
                zip::CompressionMethod::Deflated => 8,
                m => panic!("unexpected method {m:?}"),
            };
            let (name, cs, size) = (
                e.name().unwrap().into_owned(),
                e.compressed_size(),
                e.size(),
            );
            let mut data = Vec::new();
            e.read_to_end(&mut data).unwrap();
            (name, method, cs, size, data)
        })
        .collect()
}

fn ours(bytes: &[u8]) -> Vec<(String, u16, u64, u64, Vec<u8>)> {
    let mut r = Cursor::new(bytes);
    archive::read_entries(&mut r, bytes.len() as u64)
        .unwrap()
        .iter()
        .map(|e| {
            let data = archive::read_entry(&mut r, e).unwrap();
            (e.name.clone(), e.method, e.compressed_size, e.size, data)
        })
        .collect()
}

#[test]
fn entries_match_the_zip_crate_for_every_fixture() {
    for name in FIXTURES {
        let bytes = std::fs::read(fixture(name)).unwrap();
        assert_eq!(ours(&bytes), zip_crate_entries(&bytes), "{name}");
    }
}

#[test]
fn reads_deflated_zip64_and_commented_archives() {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let big = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(true);
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    z.start_file("images/aa", big).unwrap();
    z.write_all(&[7u8; 5000]).unwrap();
    z.start_file("meta.json", stored).unwrap();
    z.write_all(br#"{"file_name":"x"}"#).unwrap();
    z.set_comment("a comment at the end of the archive")
        .unwrap();
    let bytes = z.finish().unwrap().into_inner();
    let got = ours(&bytes);
    assert_eq!(got, zip_crate_entries(&bytes));
    assert_eq!(got[0].1, 8, "first entry is deflated");
    assert_eq!(got[0].4, vec![7u8; 5000]);
    // Read raw (browser main thread), inflate later (worker): same bytes, and the raw read
    // did not inflate.
    let mut r = Cursor::new(&bytes);
    let entries = archive::read_entries(&mut r, bytes.len() as u64).unwrap();
    let raw: std::collections::HashMap<_, _> = entries
        .iter()
        .map(|e| (e.name.clone(), archive::read_raw(&mut r, e).unwrap()))
        .collect();
    assert!(raw["images/aa"].len() < 5000, "raw read inflated");
    let decoded = archive::decode_raw(&entries, raw).unwrap();
    for e in &entries {
        assert_eq!(decoded[&e.name], archive::read_entry(&mut r, e).unwrap());
    }
}

#[test]
fn rejects_truncated_archives() {
    let bytes = std::fs::read(fixture("structure")).unwrap();
    let cut = &bytes[..bytes.len() - 10];
    assert!(archive::read_entries(&mut Cursor::new(cut), cut.len() as u64).is_err());
    assert!(archive::central_directory(b"not a zip", 9).is_err());
}

#[test]
fn open_lazy_matches_open_but_reads_no_images() {
    for name in FIXTURES {
        let path = fixture(name);
        let whole = Document::open(&path).unwrap();
        let lazy = Document::open_lazy(&path).unwrap();
        assert_eq!(whole.nodes.len(), lazy.nodes.len(), "{name}");
        for (a, b) in whole.nodes.iter().zip(&lazy.nodes) {
            assert_eq!(a.data, b.data, "{name}: node {}", a.id);
        }
        assert_eq!(whole.pages, lazy.pages, "{name}");
        assert_eq!(whole.blobs, lazy.blobs, "{name}");
        assert_eq!(whole.file_name, lazy.file_name, "{name}");
        assert_eq!(whole.thumbnail, lazy.thumbnail, "{name}");
        assert!(lazy.images.is_empty(), "{name}: images were read");
        let mut want: Vec<_> = whole.images.keys().cloned().collect();
        let mut got: Vec<_> = lazy.lazy_images.keys().cloned().collect();
        want.sort();
        got.sort();
        assert_eq!(got, want, "{name}");
        // Each listed entry reads back as the image `open` loaded.
        let mut file = std::fs::File::open(&path).unwrap();
        for (hash, entry) in &lazy.lazy_images {
            assert_eq!(
                archive::read_entry(&mut file, entry).unwrap(),
                whole.images[hash],
                "{name}: {hash}"
            );
        }
        assert!(
            lazy.to_bytes().is_err(),
            "{name}: a lazy document was written"
        );
    }
}

#[test]
fn hostile_offsets_and_sizes_are_refused() {
    let entry = archive::Entry {
        name: "x".into(),
        method: 0,
        crc32: 0,
        compressed_size: 1,
        size: 1,
        header_offset: u64::MAX - 10,
    };
    let mut header = vec![0u8; archive::LOCAL_HEADER_LEN as usize];
    header[..4].copy_from_slice(&0x0403_4b50u32.to_le_bytes());
    header[26] = 200;
    assert!(entry.data_start(&header).is_err(), "offset wrapped");
    let max = figstudio_fig::MAX_CHUNK_BYTES;
    assert_eq!(archive::checked_range(5, 7, max).unwrap(), (5, 12));
    assert!(archive::checked_range(0, max as u64 + 1, max).is_err());
    assert!(archive::checked_range(u64::MAX - 3, 4, max).is_err());
}

fn deflate_raw_with_crc(plain: &[u8]) -> (Vec<u8>, u32) {
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(plain).unwrap();
    let compressed = enc.finish().unwrap();
    let mut crc = flate2::Crc::new();
    crc.update(plain);
    (compressed, crc.sum())
}

/// Builds a synthetic `.fig` archive where `target_name` (either `canvas.fig` or `images/<hash>`)
/// stores `raw_deflate_payload` with method=8, `compressed_size = raw_deflate_payload.len()`,
/// `size = plain.len()`, and `crc32 = crc(plain)` in both local header and central directory.
fn archive_with_patched_deflate_entry(
    target_is_canvas: bool,
    plain: &[u8],
    raw_deflate_payload: &[u8],
) -> (Vec<u8>, String) {
    let base = Document::open(fixture("structure")).unwrap();
    let canvas = base.encode_canvas().unwrap();
    let (target_name, target_plain) = if target_is_canvas {
        ("canvas.fig".to_owned(), canvas.as_slice())
    } else {
        (
            format!("images/{}", figstudio_fig::sha1::sha1_hex(plain)),
            plain,
        )
    };
    let mut crc = flate2::Crc::new();
    crc.update(target_plain);
    let expected_crc = crc.sum();

    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    if target_is_canvas {
        z.start_file("canvas.fig", stored).unwrap();
        z.write_all(raw_deflate_payload).unwrap();
    } else {
        z.start_file("canvas.fig", stored).unwrap();
        z.write_all(&canvas).unwrap();
        z.add_directory("images/", stored).unwrap();
        z.start_file(&target_name, stored).unwrap();
        z.write_all(raw_deflate_payload).unwrap();
    }
    let mut bytes = z.finish().unwrap().into_inner();

    let file_len = bytes.len() as u64;
    let tail_len = archive::TAIL_LEN.min(file_len) as usize;
    let (cd_offset, cd_size) =
        archive::central_directory(&bytes[bytes.len() - tail_len..], file_len).unwrap();
    let cd_start = usize::try_from(cd_offset).unwrap();
    let cd_end = cd_start + usize::try_from(cd_size).unwrap();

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
            let declared_uncomp = u32::try_from(target_plain.len()).unwrap();

            bytes[at + 10..at + 12].copy_from_slice(&8u16.to_le_bytes());
            bytes[at + 16..at + 20].copy_from_slice(&expected_crc.to_le_bytes());
            bytes[at + 24..at + 28].copy_from_slice(&declared_uncomp.to_le_bytes());

            bytes[local_off + 8..local_off + 10].copy_from_slice(&8u16.to_le_bytes());
            bytes[local_off + 14..local_off + 18].copy_from_slice(&expected_crc.to_le_bytes());
            bytes[local_off + 22..local_off + 26].copy_from_slice(&declared_uncomp.to_le_bytes());
            patched = true;
            break;
        }
        at += 46 + name_len + extra_len + comment_len;
    }
    assert!(patched, "target entry must be patched");
    (bytes, target_name)
}

#[test]
fn entry_decode_and_open_lazy_reject_deflate_trailing_bytes_and_missing_eob() {
    // 1. Direct Entry::decode: valid small + large (>32 KiB) + empty deflate pass, while trailing
    //    bytes after deflate end-of-stream and missing BFINAL=1 EOB are rejected.
    let small_plain = b"strict deflate check payload";
    let (small_def, small_crc) = deflate_raw_with_crc(small_plain);
    let large_plain: Vec<u8> = b"LARGE-DEFLATE-ENTRY-DECODE-0123456789"
        .iter()
        .copied()
        .cycle()
        .take(96 * 1024)
        .collect();
    let (large_def, large_crc) = deflate_raw_with_crc(&large_plain);

    for (label, plain, def, crc) in [
        ("small", small_plain.as_slice(), &small_def, small_crc),
        ("large", large_plain.as_slice(), &large_def, large_crc),
    ] {
        let valid_entry = archive::Entry {
            name: format!("images/{label}"),
            method: 8,
            crc32: crc,
            compressed_size: def.len() as u64,
            size: plain.len() as u64,
            header_offset: 0,
        };
        assert_eq!(valid_entry.decode(def.clone()).unwrap(), plain);

        for trailing in [&[0x00u8][..], &[0xFFu8][..], b"\xDE\xAD\xBE\xEF"] {
            let mut padded = def.clone();
            padded.extend_from_slice(trailing);
            let padded_entry = archive::Entry {
                name: format!("images/{label}_trail"),
                method: 8,
                crc32: crc,
                compressed_size: padded.len() as u64,
                size: plain.len() as u64,
                header_offset: 0,
            };
            let err = padded_entry.decode(padded).expect_err(&format!(
                "{label}: Entry::decode must reject {} trailing bytes after deflate EOB",
                trailing.len()
            ));
            assert!(
                err.to_string().contains("trailing") || err.to_string().contains("deflate"),
                "{label}: unexpected error: {err}"
            );
        }
    }

    // Empty deflated entry: [0x03, 0x00] passes; 0 compressed bytes or +trailing byte fails.
    let (empty_def, empty_crc) = deflate_raw_with_crc(b"");
    assert_eq!(empty_crc, 0);
    let empty_entry = archive::Entry {
        name: "images/empty_def".into(),
        method: 8,
        crc32: 0,
        compressed_size: empty_def.len() as u64,
        size: 0,
        header_offset: 0,
    };
    assert!(empty_entry.decode(empty_def.clone()).unwrap().is_empty());

    let zero_comp_deflated = archive::Entry {
        name: "images/zero_comp_def".into(),
        method: 8,
        crc32: 0,
        compressed_size: 0,
        size: 0,
        header_offset: 0,
    };
    assert!(
        zero_comp_deflated.decode(Vec::new()).is_err(),
        "0-compressed-byte deflated entry must fail as incomplete deflate stream"
    );

    let mut empty_padded = empty_def;
    empty_padded.push(0x00);
    let empty_padded_entry = archive::Entry {
        name: "images/empty_padded".into(),
        method: 8,
        crc32: 0,
        compressed_size: empty_padded.len() as u64,
        size: 0,
        header_offset: 0,
    };
    assert!(
        empty_padded_entry.decode(empty_padded).is_err(),
        "empty deflate with trailing byte must fail Entry::decode"
    );

    // Truncated deflate stream: non-final stored block decoding to "hello" (exact size + CRC)
    // but missing BFINAL=1 EOB block.
    let mut hello_crc = flate2::Crc::new();
    hello_crc.update(b"hello");
    let hello_crc = hello_crc.sum();
    let mut non_final = vec![0x00, 0x05, 0x00, 0xfa, 0xff];
    non_final.extend_from_slice(b"hello");
    let truncated_entry = archive::Entry {
        name: "images/truncated_no_eob".into(),
        method: 8,
        crc32: hello_crc,
        compressed_size: non_final.len() as u64,
        size: 5,
        header_offset: 0,
    };
    assert!(
        truncated_entry.decode(non_final.clone()).is_err(),
        "Entry::decode must reject non-final deflate stream missing BFINAL=1 EOB"
    );

    let mut completed = non_final.clone();
    completed.extend_from_slice(&[0x03, 0x00]);
    let completed_entry = archive::Entry {
        name: "images/completed".into(),
        method: 8,
        crc32: hello_crc,
        compressed_size: completed.len() as u64,
        size: 5,
        header_offset: 0,
    };
    assert_eq!(completed_entry.decode(completed.clone()).unwrap(), b"hello");

    completed.push(0x42);
    let over_completed_entry = archive::Entry {
        name: "images/over_completed".into(),
        method: 8,
        crc32: hello_crc,
        compressed_size: completed.len() as u64,
        size: 5,
        header_offset: 0,
    };
    assert!(
        over_completed_entry.decode(completed).is_err(),
        "Entry::decode must reject trailing byte after completed multi-block deflate"
    );

    // Inflating past declared uncompressed size or exceeding MAX_CHUNK_BYTES must fail cleanly.
    let under_declared = archive::Entry {
        name: "images/over_declared".into(),
        method: 8,
        crc32: small_crc,
        compressed_size: small_def.len() as u64,
        size: (small_plain.len() - 1) as u64,
        header_offset: 0,
    };
    assert!(
        under_declared.decode(small_def.clone()).is_err(),
        "Entry::decode must reject deflate stream inflating past declared size"
    );
    let over_chunk_limit = archive::Entry {
        name: "images/over_limit".into(),
        method: 8,
        crc32: small_crc,
        compressed_size: small_def.len() as u64,
        size: figstudio_fig::MAX_CHUNK_BYTES as u64 + 1,
        header_offset: 0,
    };
    let limit_err = over_chunk_limit
        .decode(small_def.clone())
        .expect_err("Entry::decode must reject declared size past MAX_CHUNK_BYTES");
    assert!(
        limit_err.is_limit(),
        "expected limit error, got {limit_err}"
    );

    // 2. End-to-end read_entry / decode_raw / open_lazy on patched archives.
    let (img_bad_zip, img_name) = {
        let mut padded = small_def.clone();
        padded.extend_from_slice(b"\xDE\xAD\xBE\xEF");
        archive_with_patched_deflate_entry(false, small_plain, &padded)
    };
    let mut img_cursor = Cursor::new(&img_bad_zip);
    let img_entries = archive::read_entries(&mut img_cursor, img_bad_zip.len() as u64).unwrap();
    let img_entry = img_entries.iter().find(|e| e.name == img_name).unwrap();
    assert!(
        archive::read_entry(&mut img_cursor, img_entry).is_err(),
        "archive::read_entry must reject deflated image entry with trailing bytes"
    );
    let raw_img = archive::read_raw(&mut img_cursor, img_entry).unwrap();
    let raw_map = std::collections::HashMap::from([(img_name.clone(), raw_img)]);
    assert!(
        archive::decode_raw(&img_entries, raw_map).is_err(),
        "archive::decode_raw must reject deflated image entry with trailing bytes"
    );

    // Missing BFINAL=1 EOB on an image entry via archive::read_entry.
    let (no_eob_zip, no_eob_name) = archive_with_patched_deflate_entry(false, b"hello", &non_final);
    let mut no_eob_cursor = Cursor::new(&no_eob_zip);
    let no_eob_entries =
        archive::read_entries(&mut no_eob_cursor, no_eob_zip.len() as u64).unwrap();
    let no_eob_entry = no_eob_entries
        .iter()
        .find(|e| e.name == no_eob_name)
        .unwrap();
    assert!(
        archive::read_entry(&mut no_eob_cursor, no_eob_entry).is_err(),
        "archive::read_entry must reject deflated image missing BFINAL=1 EOB"
    );

    // Deflated canvas.fig with trailing bytes (and clean positive control) via Document::open_lazy.
    let base_canvas = Document::open(fixture("structure"))
        .unwrap()
        .encode_canvas()
        .unwrap();
    let (clean_canvas_def, _) = deflate_raw_with_crc(&base_canvas);
    let (clean_canvas_zip, _) =
        archive_with_patched_deflate_entry(true, &base_canvas, &clean_canvas_def);
    let mut bad_canvas_def = clean_canvas_def;
    bad_canvas_def.push(0x00);
    let (bad_canvas_zip, _) =
        archive_with_patched_deflate_entry(true, &base_canvas, &bad_canvas_def);

    let dir = tempfile::tempdir().unwrap();
    let clean_path = dir.path().join("clean_canvas.fig");
    let bad_path = dir.path().join("bad_canvas.fig");
    std::fs::write(&clean_path, &clean_canvas_zip).unwrap();
    std::fs::write(&bad_path, &bad_canvas_zip).unwrap();
    assert!(
        Document::open_lazy(&clean_path).is_ok(),
        "clean deflated canvas.fig must open_lazy cleanly"
    );
    assert!(
        Document::open_lazy(&bad_path).is_err(),
        "Document::open_lazy must reject deflated canvas.fig with trailing bytes"
    );

    // 3. All 10 public fixtures pass strict Entry::decode, EntryVerifier, roundtrip, and save_copy_checked.
    for name in FIXTURES {
        let path = fixture(name);
        let bytes = std::fs::read(&path).unwrap();
        let mut cursor = Cursor::new(&bytes);
        let entries = archive::read_entries(&mut cursor, bytes.len() as u64)
            .unwrap_or_else(|e| panic!("{name}: read_entries failed: {e}"));
        for entry in &entries {
            let raw = archive::read_raw(&mut cursor, entry).unwrap();
            let decoded = entry
                .decode(raw.clone())
                .unwrap_or_else(|e| panic!("{name}/{}: Entry::decode failed: {e}", entry.name));
            let mut verifier = figstudio_fig::lazy_save::EntryVerifier::from_entry(entry).unwrap();
            verifier.update(&raw).unwrap();
            verifier
                .finish()
                .unwrap_or_else(|e| panic!("{name}/{}: EntryVerifier failed: {e}", entry.name));
            assert_eq!(decoded.len() as u64, entry.size, "{name}/{}", entry.name);
        }
        let doc =
            Document::open_lazy(&path).unwrap_or_else(|e| panic!("{name}: open_lazy failed: {e}"));
        let dst = dir.path().join(format!("{name}_copy.fig"));
        doc.save_copy_checked(Some(&path), &dst, false, false)
            .unwrap_or_else(|e| panic!("{name}: lazy save_copy_checked failed: {e}"));
        assert!(
            Document::open(&dst).is_ok(),
            "{name}: reopened saved copy must decode"
        );
    }
}

/// Rewrites a comment-free ZIP archive's trailing EOCD into a ZIP64 EOCD + ZIP64 Locator +
/// sentinel EOCD declaring `declared_entries` while keeping the central directory unchanged.
fn with_zip64_eocd(base: &[u8], declared_entries: u64) -> Vec<u8> {
    let eocd_at = base.len() - 22;
    assert_eq!(&base[eocd_at..eocd_at + 4], &0x0605_4b50u32.to_le_bytes());
    let cd_size = u64::from(u32::from_le_bytes(
        base[eocd_at + 12..eocd_at + 16].try_into().unwrap(),
    ));
    let cd_offset = u64::from(u32::from_le_bytes(
        base[eocd_at + 16..eocd_at + 20].try_into().unwrap(),
    ));

    let mut out = base[..eocd_at].to_vec();
    let z64_off = out.len() as u64;
    // 56-byte ZIP64 EOCD record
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
    // 20-byte ZIP64 EOCD Locator
    out.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&z64_off.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    // 22-byte EOCD with ZIP64 sentinels
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&u16::MAX.to_le_bytes());
    out.extend_from_slice(&u16::MAX.to_le_bytes());
    out.extend_from_slice(&u32::MAX.to_le_bytes());
    out.extend_from_slice(&u32::MAX.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[test]
fn read_entries_and_open_lazy_reject_eocd_entry_count_mismatch() {
    let base = Document::open(fixture("structure")).unwrap();
    let canvas = base.encode_canvas().unwrap();
    let img = vec![0x44u8; 256];
    let img_hash = figstudio_fig::sha1::sha1_hex(&img);

    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    z.start_file("canvas.fig", opts).unwrap();
    z.write_all(&canvas).unwrap();
    z.start_file(format!("images/{img_hash}"), opts).unwrap();
    z.write_all(&img).unwrap();
    let clean = z.finish().unwrap().into_inner();

    // 1. Standard EOCD: positive control passes; total_entries decremented by 1 fails.
    assert_eq!(
        archive::read_entries(&mut Cursor::new(&clean), clean.len() as u64)
            .unwrap()
            .len(),
        2
    );
    let mut std_patched = clean.clone();
    let eocd_at = std_patched.len() - 22;
    assert_eq!(
        &std_patched[eocd_at..eocd_at + 4],
        &0x0605_4b50u32.to_le_bytes()
    );
    std_patched[eocd_at + 8..eocd_at + 10].copy_from_slice(&1u16.to_le_bytes());
    std_patched[eocd_at + 10..eocd_at + 12].copy_from_slice(&1u16.to_le_bytes());

    // 2. Genuine ZIP64 EOCD + Locator: matching count passes; decremented count fails.
    let z64_clean = with_zip64_eocd(&clean, 2);
    assert_eq!(
        archive::read_entries(&mut Cursor::new(&z64_clean), z64_clean.len() as u64)
            .unwrap()
            .len(),
        2
    );
    let z64_patched = with_zip64_eocd(&clean, 1);

    let dir = tempfile::tempdir().unwrap();
    for (label, patched) in [("standard", &std_patched), ("zip64", &z64_patched)] {
        assert_eq!(
            zip::ZipArchive::new(Cursor::new(patched)).unwrap().len(),
            1,
            "{label}: zip crate must see only 1 entry"
        );
        assert!(
            archive::read_entries(&mut Cursor::new(patched), patched.len() as u64).is_err(),
            "{label}: archive::read_entries must reject EOCD total_entries < CD entry count"
        );
        let path = dir.path().join(format!("{label}_mismatch.fig"));
        std::fs::write(&path, patched).unwrap();
        assert!(
            Document::open_lazy(&path).is_err(),
            "{label}: Document::open_lazy must reject EOCD total_entries < CD entry count"
        );
    }
}

/// Builds a malformed ZIP tail of `total_len` bytes (`>= 42`) with a ZIP64 EOCD Locator right
/// before the EOCD whose relative ZIP64 EOCD offset is `rec_offset`.
fn crafted_zip64_locator_bytes(total_len: usize, rec_offset: u64, sentinel_eocd: bool) -> Vec<u8> {
    assert!(total_len >= 42);
    let mut bytes = vec![0u8; total_len];
    bytes[0..2].copy_from_slice(b"PK");
    let eocd_at = total_len - 22;
    let loc_at = eocd_at - 20;
    // ZIP64 EOCD Locator
    bytes[loc_at..loc_at + 4].copy_from_slice(&0x0706_4b50u32.to_le_bytes());
    bytes[loc_at + 8..loc_at + 16].copy_from_slice(&rec_offset.to_le_bytes());
    bytes[loc_at + 16..loc_at + 20].copy_from_slice(&1u32.to_le_bytes());
    // EOCD (comment length = 0)
    bytes[eocd_at..eocd_at + 4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
    if sentinel_eocd {
        bytes[eocd_at + 8..eocd_at + 10].copy_from_slice(&u16::MAX.to_le_bytes());
        bytes[eocd_at + 10..eocd_at + 12].copy_from_slice(&u16::MAX.to_le_bytes());
        bytes[eocd_at + 12..eocd_at + 16].copy_from_slice(&u32::MAX.to_le_bytes());
        bytes[eocd_at + 16..eocd_at + 20].copy_from_slice(&u32::MAX.to_le_bytes());
    } else {
        // Non-sentinel EOCD with out-of-bounds CD offset so `central_directory` still errors
        // cleanly after rejecting the overflowing ZIP64 locator offset.
        bytes[eocd_at + 16..eocd_at + 20].copy_from_slice(&10_000u32.to_le_bytes());
    }
    bytes
}

#[test]
fn zip64_locator_with_overflowing_offset_returns_error_without_panicking() {
    let dir = tempfile::tempdir().unwrap();
    for total_len in [64usize, 100] {
        for rec_offset in [u64::MAX, u64::MAX - 55, u64::MAX - 1] {
            for sentinel_eocd in [true, false] {
                let bytes = crafted_zip64_locator_bytes(total_len, rec_offset, sentinel_eocd);
                assert!(
                    archive::central_directory(&bytes, bytes.len() as u64).is_err(),
                    "len={total_len} rec={rec_offset} sentinel={sentinel_eocd}: central_directory must return Err"
                );
                assert!(
                    archive::read_entries(&mut Cursor::new(&bytes), bytes.len() as u64).is_err(),
                    "len={total_len} rec={rec_offset} sentinel={sentinel_eocd}: read_entries must return Err"
                );
                let path = dir.path().join(format!(
                    "z64_overflow_{total_len}_{rec_offset}_{sentinel_eocd}.fig"
                ));
                std::fs::write(&path, &bytes).unwrap();
                assert!(
                    Document::open_lazy(&path).is_err(),
                    "len={total_len} rec={rec_offset} sentinel={sentinel_eocd}: open_lazy must return Err"
                );
            }
        }
    }
}
