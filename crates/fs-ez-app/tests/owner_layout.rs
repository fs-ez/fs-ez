//! Pré-contrôle du propriétaire : walk sauté, correction ciblée et forçage explicite.

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt, lchown};
use std::path::{Path, PathBuf};

use common::Harness;

const FOREIGN_UID: u32 = 12_345;

fn process_owner() -> (u32, u32) {
    let meta = fs::metadata("/proc/self").expect("processus");
    (meta.uid(), meta.gid())
}

fn is_root() -> bool {
    process_owner().0 == 0
}

fn write_owner_config(root: &Path, uid: u32, gid: u32) {
    fs::write(
        root.join("fs-ez.toml"),
        format!("uid = {uid}\ngid = {gid}\n"),
    )
    .expect("fs-ez.toml");
}

/// Layout complet avec le propriétaire courant : racines, base et entrées d'état.
fn prepared() -> Harness {
    let harness = Harness::new();
    let (uid, gid) = process_owner();
    write_owner_config(harness.temp.path(), uid, gid);
    let db = harness.temp.path().join("config/fs-ez.db");
    harness.app.init(&db).expect("init");
    for name in ["fs-ez.db", "fs-ez.db-wal", "fs-ez.db-shm", "fs-ez.lock"] {
        fs::write(harness.temp.path().join("config").join(name), b"x").expect("état");
    }
    fs::create_dir_all(harness.temp.path().join("config/backup")).expect("backup");
    fs::create_dir_all(harness.temp.path().join("config/tmp")).expect("tmp");
    fs::write(harness.temp.path().join("files/f.txt"), b"f").expect("fichier files");
    fs::write(harness.temp.path().join("inbox/a.txt"), b"a").expect("fichier inbox");
    harness
}

fn ctimes(root: &Path) -> Vec<(PathBuf, i64, i64)> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let meta = fs::symlink_metadata(&dir).expect("meta");
        found.push((dir.clone(), meta.ctime(), meta.ctime_nsec()));
        if meta.is_dir() {
            for entry in fs::read_dir(&dir).expect("read_dir") {
                stack.push(entry.expect("entrée").path());
            }
        }
    }
    found.sort();
    found
}

#[test]
fn clean_roots_skip_recursive_chown_and_leave_ctimes() {
    let harness = prepared();
    let before = ctimes(harness.temp.path());

    let report = harness.app.ensure_owner_layout().expect("pré-contrôle");

    assert!(report.skipped_scan, "racines propres → walk sauté");
    assert_eq!(report.applied, 0);
    assert_eq!(report.skipped, 0);
    assert_eq!(report.failed, 0);
    assert_eq!(ctimes(harness.temp.path()), before, "aucun ctime modifié");
}

#[test]
fn explicit_apply_runs_the_walk_even_when_roots_are_clean() {
    let harness = prepared();

    let report = harness.app.apply_owner_layout().expect("walk forcé");

    assert!(!report.skipped_scan, "init force le walk");
    assert!(report.skipped > 0, "le walk parcourt et compte les entrées");
    assert_eq!(report.failed, 0);
}

#[test]
fn wrong_state_entry_is_fixed_even_when_roots_are_clean() {
    if !is_root() {
        return;
    }
    let harness = prepared();
    let wal = harness.temp.path().join("config/fs-ez.db-wal");
    lchown(&wal, Some(FOREIGN_UID), Some(FOREIGN_UID)).expect("wal étranger");

    let report = harness.app.ensure_owner_layout().expect("correction état");

    assert!(!report.skipped_scan, "wal étranger → walk lancé");
    assert!(report.applied > 0);
    assert_eq!(report.failed, 0);
    let (uid, gid) = process_owner();
    let meta = fs::symlink_metadata(&wal).expect("wal");
    assert_eq!((meta.uid(), meta.gid()), (uid, gid), "wal corrigé");
}

#[test]
fn wrong_root_is_corrected_by_the_walk() {
    if !is_root() {
        return;
    }
    let harness = prepared();
    write_owner_config(harness.temp.path(), FOREIGN_UID, FOREIGN_UID);

    let report = harness
        .app
        .ensure_owner_layout()
        .expect("correction racine");

    assert!(!report.skipped_scan);
    assert!(report.applied > 0);
    assert_eq!(report.failed, 0);
    for relative in ["files/f.txt", "inbox/a.txt", "config/fs-ez.db"] {
        let meta = fs::symlink_metadata(harness.temp.path().join(relative)).expect("meta");
        assert_eq!(
            (meta.uid(), meta.gid()),
            (FOREIGN_UID, FOREIGN_UID),
            "{relative} corrigé"
        );
    }
}
