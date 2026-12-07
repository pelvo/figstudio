//! Integration tests for `Document::save_copy_checked`: source-directory confinement,
//! hard-link/alias protection, symlinked-source relative resolution, and Unix file permissions.

mod common;

use std::path::PathBuf;

use common::{fixture, run_ops, shape_op};
use figstudio_fig::Document;
use figstudio_fig::edit::History;

fn tmp_with_source() -> (tempfile::TempDir, PathBuf, Document) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src.fig");
    std::fs::copy(fixture("structure.fig"), &src).unwrap();
    let doc = Document::open(&src).unwrap();
    (dir, src, doc)
}

#[test]
fn save_copy_checked_refuses_to_confine_without_a_source_on_disk() {
    let (dir, src, doc) = tmp_with_source();
    let out = dir.path().join("out.fig");
    assert!(doc.save_copy_checked(None, &out, false, true).is_err());
    let gone = dir.path().join("deleted.fig");
    assert!(
        doc.save_copy_checked(Some(&gone), &out, false, true)
            .is_err()
    );
    assert!(!out.exists());
    // Unconfined (the desktop menu's dialog) it saves; confined next to the source, too.
    doc.save_copy_checked(None, &out, false, false).unwrap();
    let inside = dir.path().join("inside.fig");
    doc.save_copy_checked(Some(&src), &inside, false, true)
        .unwrap();
    assert!(Document::open(&inside).is_ok());
}

#[test]
fn save_copy_checked_refuses_another_name_for_the_source_file() {
    let (dir, src, doc) = tmp_with_source();
    // A hard link is the same file under another name, as `SRC.fig` is on a case-insensitive disk.
    let alias = dir.path().join("alias.fig");
    std::fs::hard_link(&src, &alias).unwrap();
    let before = std::fs::read(&src).unwrap();
    let mut edited = doc.clone();
    let mut history = History::new(5);
    let page = edited.pages[0];
    run_ops(
        &mut edited,
        &mut history,
        &[shape_op(
            "RECTANGLE",
            page,
            None,
            [0.0, 0.0, 40.0, 30.0],
            None,
        )],
    );
    assert!(
        edited
            .save_copy_checked(Some(&src), &alias, true, true)
            .is_err()
    );
    assert_eq!(std::fs::read(&src).unwrap(), before);
}

/// `save_copy_checked` (both eager and lazy) must stage new files with owner-only
/// Unix permissions (`0600`) and preserve existing destination permissions on overwrite.
#[cfg(unix)]
#[test]
fn save_copy_checked_stages_owner_only_on_unix_and_preserves_existing_permissions() {
    use std::os::unix::fs::PermissionsExt as _;

    let (dir, src, eager_doc) = tmp_with_source();

    // Eager save_copy_checked fresh destination must be 0600.
    let eager_out = dir.path().join("eager_fresh.fig");
    eager_doc
        .save_copy_checked(Some(&src), &eager_out, false, true)
        .unwrap();
    let eager_mode = std::fs::metadata(&eager_out).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        eager_mode, 0o600,
        "eager save_copy_checked must create owner-only 0600 file, got {:04o}",
        eager_mode
    );

    // Lazy save_copy_checked fresh destination must also be 0600.
    let lazy_doc = Document::open_lazy(&src).unwrap();
    let lazy_out = dir.path().join("lazy_fresh.fig");
    lazy_doc
        .save_copy_checked(Some(&src), &lazy_out, false, true)
        .unwrap();
    let lazy_mode = std::fs::metadata(&lazy_out).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        lazy_mode, 0o600,
        "lazy save_copy_checked must create owner-only 0600 file, got {:04o}",
        lazy_mode
    );

    // Overwriting an existing 0640 destination preserves 0640.
    std::fs::set_permissions(&eager_out, std::fs::Permissions::from_mode(0o640)).unwrap();
    eager_doc
        .save_copy_checked(Some(&src), &eager_out, true, true)
        .unwrap();
    let kept_mode = std::fs::metadata(&eager_out).unwrap().permissions().mode() & 0o777;
    assert_eq!(kept_mode, 0o640);
    assert!(Document::open(&eager_out).is_ok());

    // No-overwrite refusal still holds atomically.
    assert!(
        eager_doc
            .save_copy_checked(Some(&src), &eager_out, false, true)
            .is_err()
    );
}

#[cfg(unix)]
fn archive_with_deflated_and_stored_images() -> (Vec<u8>, String, Vec<u8>, String, Vec<u8>) {
    use std::io::{Cursor, Write as _};

    let base = Document::open(fixture("structure.fig")).expect("open structure.fig");
    let canvas = base.encode_canvas().expect("encode canvas");
    let deflated_data: Vec<u8> = b"DEFLATED-IMAGE-PAYLOAD-0123456789abcdef"
        .iter()
        .copied()
        .cycle()
        .take(32 * 1024)
        .collect();
    let deflated_hash = figstudio_fig::sha1::sha1_hex(&deflated_data);
    let stored_data = vec![0x5Au8; 16 * 1024];
    let stored_hash = figstudio_fig::sha1::sha1_hex(&stored_data);

    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    z.start_file("canvas.fig", stored).unwrap();
    z.write_all(&canvas).unwrap();
    z.add_directory("images/", stored).unwrap();
    z.start_file(format!("images/{deflated_hash}"), deflated)
        .unwrap();
    z.write_all(&deflated_data).unwrap();
    z.start_file(format!("images/{stored_hash}"), stored)
        .unwrap();
    z.write_all(&stored_data).unwrap();
    let bytes = z.finish().unwrap().into_inner();
    (
        bytes,
        deflated_hash,
        deflated_data,
        stored_hash,
        stored_data,
    )
}

#[cfg(unix)]
#[test]
fn save_copy_checked_resolves_relative_out_path_for_symlinked_source() {
    use std::path::Path;

    use figstudio_fig::Val;
    use figstudio_fig::edit::Txn;

    let root = tempfile::tempdir().unwrap();
    let dir_a = root.path().join("dir_a");
    let dir_b = root.path().join("dir_b");
    let dir_c = root.path().join("dir_c");
    let sub_b = dir_b.join("sub");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&sub_b).unwrap();
    std::fs::create_dir_all(&dir_c).unwrap();

    let (bytes, deflated_hash, deflated_data, stored_hash, stored_data) =
        archive_with_deflated_and_stored_images();
    let real_src = dir_b.join("real.fig");
    std::fs::write(&real_src, &bytes).unwrap();
    let link_src = dir_a.join("link.fig");
    std::os::unix::fs::symlink(&real_src, &link_src).unwrap();

    let canon_dir_b = std::fs::canonicalize(&dir_b).unwrap();
    let canon_sub_b = std::fs::canonicalize(&sub_b).unwrap();

    // Destination traps inside dir_b: dangling symlink, live symlink, escaping subdir, hard link.
    let dangling_dest = dir_b.join("dangling_dest.fig");
    std::os::unix::fs::symlink(dir_b.join("never.fig"), &dangling_dest).unwrap();
    let existing_sibling = dir_b.join("existing_sibling.fig");
    std::fs::write(&existing_sibling, b"keep-existing-sibling").unwrap();
    let live_dest_link = dir_b.join("live_dest_link.fig");
    std::os::unix::fs::symlink(&existing_sibling, &live_dest_link).unwrap();
    let escape_dir = dir_b.join("escape_dir");
    std::os::unix::fs::symlink(&dir_c, &escape_dir).unwrap();
    let hardlink_src = dir_b.join("hardlink_src.fig");
    std::fs::hard_link(&real_src, &hardlink_src).unwrap();
    let outside_abs = dir_a.join("outside.fig");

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

        // 3. Path traversal, non-.fig extension, symlink destinations, escaping subdirs,
        //    out-of-confinement absolute paths, source/hardlink overwrites, and no-clobber fail.
        let rejected_cases: &[(&Path, bool, &str)] = &[
            (Path::new("../escape.fig"), false, "'..' traversal"),
            (Path::new("bad.txt"), false, "non-.fig extension"),
            (
                Path::new("dangling_dest.fig"),
                true,
                "dangling symlink destination",
            ),
            (
                Path::new("live_dest_link.fig"),
                true,
                "live symlink destination",
            ),
            (
                Path::new("escape_dir/out.fig"),
                false,
                "symlinked subdir escaping confinement",
            ),
            (
                outside_abs.as_path(),
                false,
                "absolute path outside canonical dir_b",
            ),
            (Path::new("real.fig"), false, "source overwrite=false"),
            (Path::new("real.fig"), true, "source overwrite=true"),
            (
                Path::new("hardlink_src.fig"),
                false,
                "hardlink overwrite=false",
            ),
            (
                Path::new("hardlink_src.fig"),
                true,
                "hardlink overwrite=true",
            ),
            (
                Path::new("existing_sibling.fig"),
                false,
                "existing sibling overwrite=false",
            ),
        ];
        for &(out_path, overwrite, label) in rejected_cases {
            assert!(
                doc.save_copy_checked(Some(&link_src), out_path, overwrite, true)
                    .is_err(),
                "lazy={lazy}: {label} must be rejected"
            );
        }
        assert!(!dir_b.join("never.fig").exists());
        assert_eq!(
            std::fs::read(&existing_sibling).unwrap(),
            b"keep-existing-sibling"
        );
        assert!(!dir_c.join("out.fig").exists());
        assert!(!outside_abs.exists());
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
