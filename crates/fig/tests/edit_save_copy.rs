//! Integration tests for `Document::save_copy_checked`: source-directory confinement,
//! hard-link/alias protection, and Unix file permission staging/preservation.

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

#[cfg(unix)]
#[test]
fn save_copy_checked_overwrite_keeps_the_replaced_file_permissions() {
    use std::os::unix::fs::PermissionsExt as _;
    let (dir, src, doc) = tmp_with_source();
    let out = dir.path().join("out.fig");
    doc.save_copy_checked(Some(&src), &out, false, true)
        .unwrap();
    std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o600)).unwrap();
    doc.save_copy_checked(Some(&src), &out, true, true).unwrap();
    let mode = std::fs::metadata(&out).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

/// Claim (D): `save_copy_checked` (both eager and lazy) must stage new files with owner-only
/// Unix permissions (`0600`) and preserve existing destination permissions on overwrite.
#[cfg(unix)]
#[test]
fn save_copy_checked_stages_owner_only_on_unix_and_preserves_existing_permissions() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src.fig");
    std::fs::copy(fixture("structure.fig"), &src).unwrap();

    // Eager save_copy_checked fresh destination must be 0600.
    let eager_doc = Document::open(&src).unwrap();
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
