//! Saved zstd chunks record their decoded size in the frame header. Figma's importer rejects a
//! `.fig` whose zstd frames omit it, so every zstd chunk the writer produces must carry it.

use std::path::PathBuf;

use figstudio_fig::Document;

/// The `canvas.fig` entry of a saved `.fig` zip.
fn canvas(zip_bytes: &[u8]) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).unwrap();
    let mut entry = archive.by_name("canvas.fig").unwrap();
    let mut out = Vec::new();
    std::io::Read::read_to_end(&mut entry, &mut out).unwrap();
    out
}

/// The chunk bodies of a `fig-kiwi` file (after the 8-byte magic and 4-byte version).
fn chunks(bytes: &[u8]) -> Vec<&[u8]> {
    assert_eq!(&bytes[..8], b"fig-kiwi", "not a fig-kiwi file");
    let mut out = Vec::new();
    let mut at = 12;
    while at + 4 <= bytes.len() {
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        out.push(&bytes[at + 4..at + 4 + len]);
        at += 4 + len;
    }
    out
}

#[test]
fn every_saved_zstd_chunk_records_its_decoded_size() {
    let mut checked = 0;
    for name in ["motion.fig", "shaders.fig", "vector.fig"] {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures")
            .join(name);
        let doc = Document::open(&path).unwrap();
        let saved = canvas(&doc.to_bytes().unwrap());
        for chunk in chunks(&saved) {
            if chunk.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
                let decoded = zstd::decode_all(chunk).unwrap();
                let recorded = zstd::zstd_safe::get_frame_content_size(chunk).unwrap();
                assert_eq!(
                    recorded,
                    Some(decoded.len() as u64),
                    "{name}: a zstd chunk omits its decoded size"
                );
                checked += 1;
            }
        }
    }
    assert!(
        checked > 0,
        "no zstd chunk was written, so nothing was checked"
    );
}
