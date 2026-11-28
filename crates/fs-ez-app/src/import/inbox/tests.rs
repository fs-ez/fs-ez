use std::cell::RefCell;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fs_ez_fingerprint::{Blake3Fingerprinter, FingerprintError, Fingerprinter};
use fs_ez_fs::{Root, SystemFs};
use fs_ez_sqlite::{SqliteStore, db};
use fs_ez_store::Store;
use tempfile::TempDir;

use super::*;

fn test_app(temp: &TempDir) -> App {
    test_app_with(temp, Arc::new(Blake3Fingerprinter::default()))
}

fn test_app_with(temp: &TempDir, fingerprints: Arc<dyn Fingerprinter>) -> App {
    let store = Arc::new(SqliteStore::from_connection(
        db::open_in_memory().expect("base mémoire"),
    ));
    App::new(
        store as Arc<dyn Store>,
        Arc::new(SystemFs),
        fingerprints,
        Root::discover(Some(temp.path())).expect("racine"),
    )
}

fn inbox_root(app: &App, inbox: &Path) -> InboxRoot {
    InboxRoot::discover(app.fs.as_ref(), inbox).expect("racine inbox")
}

/// Plan d'élagage capturé par un walk sec, comme en fin de scan.
fn collect_plan(app: &App, inbox: &Path) -> (InboxPrune, Vec<(PathBuf, u64, u64)>) {
    let prune = RefCell::new(InboxPrune::default());
    let dirs = RefCell::new(Vec::new());
    app.walk_files(
        inbox,
        |_, _| Ok(()),
        |path, dev, ino| {
            dirs.borrow_mut().push((path.to_path_buf(), dev, ino));
            Ok(())
        },
        |_, _| {},
        |path, entry| prune.borrow_mut().record(path, entry),
    )
    .expect("walk");
    (prune.into_inner(), dirs.into_inner())
}

struct FailingFingerprinter;

impl Fingerprinter for FailingFingerprinter {
    fn fingerprint(&self, _: &Path, _: FileKind) -> Result<Fingerprint, FingerprintError> {
        Err(FingerprintError::Unsupported("test".to_string()))
    }

    fn fingerprint_complete(&self, _: &Path) -> Result<Fingerprint, FingerprintError> {
        Err(FingerprintError::Unsupported("test".to_string()))
    }
}

#[test]
fn scan_inbox_prunes_ignored_remnants_and_keeps_root() {
    let temp = TempDir::new().expect("racine");
    let inbox = temp.path().join("inbox");
    std::fs::create_dir_all(inbox.join("7zO1.tmp/sous")).expect("dossier ignoré");
    std::fs::write(inbox.join(".DS_Store"), b"cache").expect("caché");
    std::fs::write(inbox.join("~DF1.TMP"), b"tmp").expect("temporaire");
    std::fs::write(inbox.join("7zO1.tmp/sous/data.bin"), b"1234").expect("sous-arbre");
    let app = test_app(&temp);

    let counts = app.scan_inbox().expect("scan");

    assert_eq!(counts, ImportCounts::default(), "aucun fichier importable");
    assert!(inbox.is_dir(), "racine inbox conservée");
    assert_eq!(
        std::fs::read_dir(&inbox).expect("liste").count(),
        0,
        "inbox vidée des restes ignorés"
    );
}

#[test]
fn scan_inbox_skipped_file_cancels_prune() {
    let temp = TempDir::new().expect("racine");
    let inbox = temp.path().join("inbox");
    std::fs::create_dir_all(&inbox).expect("inbox");
    std::fs::write(inbox.join(".keep"), b"cache").expect("caché");
    std::fs::write(inbox.join("boom.txt"), b"contenu").expect("source");
    let app = test_app_with(&temp, Arc::new(FailingFingerprinter));

    let counts = app.scan_inbox().expect("scan");

    assert_eq!(counts.skipped, 1, "empreinte en échec comptée");
    assert!(
        inbox.join(".keep").exists(),
        "élagage annulé sur scan partiel"
    );
    assert!(
        inbox.join("boom.txt").exists(),
        "source non importée conservée"
    );
}

#[test]
fn scan_inbox_unlinks_symlink_without_target() {
    let temp = TempDir::new().expect("racine");
    let inbox = temp.path().join("inbox");
    let outside = temp.path().join("hors");
    std::fs::create_dir_all(&inbox).expect("inbox");
    std::fs::create_dir_all(&outside).expect("hors");
    let canary = outside.join("canary.txt");
    std::fs::write(&canary, b"canary").expect("canari");
    symlink(&outside, inbox.join(".lien")).expect("lien caché");
    symlink(&outside, inbox.join("lien")).expect("lien visible");
    let app = test_app(&temp);

    app.scan_inbox().expect("scan");

    assert!(
        !inbox.join(".lien").exists(),
        "lien ignoré supprimé comme lien"
    );
    assert!(inbox.join("lien").exists(), "lien non répertorié conservé");
    assert_eq!(
        std::fs::read(&canary).expect("canari"),
        b"canary",
        "cible intacte"
    );
}

#[test]
fn prune_keeps_replaced_ignored_dir_and_outside_target() {
    let temp = TempDir::new().expect("racine");
    let inbox = temp.path().join("inbox");
    let outside = temp.path().join("hors");
    let canary = outside.join("canary.txt");
    std::fs::create_dir_all(inbox.join("aa.tmp")).expect("dossier ignoré");
    std::fs::create_dir_all(&outside).expect("hors");
    std::fs::write(inbox.join("aa.tmp/data.bin"), b"data").expect("contenu");
    std::fs::write(&canary, b"canary").expect("canari");
    let app = test_app(&temp);
    let (prune, walked) = collect_plan(&app, &inbox);
    let moved = temp.path().join("deplace");
    std::fs::rename(inbox.join("aa.tmp"), &moved).expect("rename attaquant");
    symlink(&outside, inbox.join("aa.tmp")).expect("lien attaquant");
    let root = inbox_root(&app, &inbox);
    let counts = app.prune_inbox(&inbox, &root, prune, walked);

    assert_eq!(
        std::fs::read(&canary).expect("canari"),
        b"canary",
        "cible hors inbox intacte"
    );
    assert!(
        moved.join("data.bin").exists(),
        "dossier déplacé jamais supprimé"
    );
    assert!(inbox.join("aa.tmp").is_symlink(), "lien attaquant conservé");
    assert!(counts.partial, "remplacement signalé");
}

#[test]
fn prune_keeps_file_dropped_after_walk() {
    let temp = TempDir::new().expect("racine");
    let inbox = temp.path().join("inbox");
    std::fs::create_dir_all(inbox.join("sub")).expect("sous-dossier");
    std::fs::write(inbox.join("sub/.old"), b"reste").expect("caché");
    let app = test_app(&temp);
    let (prune, walked) = collect_plan(&app, &inbox);
    std::fs::write(inbox.join("sub/late.txt"), b"tardif").expect("fichier tardif");
    let root = inbox_root(&app, &inbox);

    let counts = app.prune_inbox(&inbox, &root, prune, walked);

    assert!(!inbox.join("sub/.old").exists(), "reste ignoré retiré");
    assert!(
        inbox.join("sub/late.txt").exists(),
        "fichier postérieur au walk conservé"
    );
    assert!(inbox.join("sub").is_dir(), "dossier non vidé conservé");
    assert_eq!(counts.files, 1);
    assert_eq!(counts.dirs, 0);
}

#[test]
fn prune_removes_ignored_tree_without_following_links() {
    let temp = TempDir::new().expect("racine");
    let inbox = temp.path().join("inbox");
    let outside = temp.path().join("hors");
    let canary = outside.join("canary.txt");
    std::fs::create_dir_all(inbox.join("7zO9.tmp/nested")).expect("sous-arbre ignoré");
    std::fs::create_dir_all(&outside).expect("hors");
    std::fs::write(inbox.join("7zO9.tmp/nested/data.bin"), b"1234").expect("donnée");
    std::fs::write(inbox.join("7zO9.tmp/.cache"), b"abcde").expect("caché");
    std::fs::write(&canary, b"canary").expect("canari");
    symlink(&outside, inbox.join("7zO9.tmp/lien")).expect("lien sortant");
    let app = test_app(&temp);
    let (prune, walked) = collect_plan(&app, &inbox);
    let root = inbox_root(&app, &inbox);

    let counts = app.prune_inbox(&inbox, &root, prune, walked);

    assert!(
        !inbox.join("7zO9.tmp").exists(),
        "sous-arbre ignoré supprimé"
    );
    assert_eq!(
        std::fs::read(&canary).expect("canari"),
        b"canary",
        "cible du lien intacte"
    );
    assert_eq!(counts.files, 3, "donnée, caché et lien");
    assert_eq!(counts.dirs, 2, "sous-arbre et sous-dossier");
    assert_eq!(counts.bytes, 9, "octets des fichiers réguliers seuls");
    assert!(!counts.partial);
}

#[test]
fn remove_inbox_source_refuses_symlinked_parent() {
    let temp = TempDir::new().expect("racine");
    let inbox = temp.path().join("inbox");
    let target = temp.path().join("cible");
    std::fs::create_dir_all(&inbox).expect("inbox");
    std::fs::create_dir_all(&target).expect("cible");
    let canary = target.join("canary.txt");
    std::fs::write(&canary, b"canary").expect("canary");
    symlink(&target, inbox.join("lien")).expect("symlink");
    let app = test_app(&temp);
    let root = inbox_root(&app, &inbox);

    app.remove_inbox_source(&root, &inbox.join("lien/canary.txt"));

    assert!(canary.exists(), "cible d'un lien jamais supprimée");
    assert_eq!(std::fs::read(&canary).expect("canary"), b"canary");
}

#[test]
fn remove_inbox_source_removes_real_inbox_file() {
    let temp = TempDir::new().expect("racine");
    let inbox = temp.path().join("inbox");
    let nested = inbox.join("sous");
    std::fs::create_dir_all(&nested).expect("sous-dossier");
    let source = nested.join("reel.txt");
    std::fs::write(&source, b"reel").expect("fichier");
    let app = test_app(&temp);
    let root = inbox_root(&app, &inbox);

    app.remove_inbox_source(&root, &source);

    assert!(!source.exists(), "source réelle retirée");
    assert!(nested.exists(), "dossier réel conservé");
}

#[test]
fn pinned_parent_unlinks_its_directory_after_swap() {
    let temp = TempDir::new().expect("racine");
    let inbox = temp.path().join("inbox");
    let nested = inbox.join("zzz-sub");
    let target = temp.path().join("cible");
    std::fs::create_dir_all(&nested).expect("sous-dossier");
    std::fs::create_dir_all(&target).expect("cible");
    let source = nested.join("victime.txt");
    std::fs::write(&source, b"interne").expect("source");
    std::fs::write(target.join("victime.txt"), b"canary").expect("canari");
    let app = test_app(&temp);
    let root = inbox_root(&app, &inbox);

    // Vérification du parent puis échange du dossier contre un lien avant l'opération.
    let (parent, name) = root.pin_parent(&source).expect("parent épinglé");
    let moved = inbox.join("zzz-sub-deplace");
    std::fs::rename(&nested, &moved).expect("rename attaquant");
    symlink(&target, &nested).expect("symlink attaquant");

    parent.remove_file(&name).expect("unlink épinglé");
    assert!(
        !moved.join("victime.txt").exists(),
        "entrée réelle retirée dans le dossier épinglé"
    );
    assert_eq!(
        std::fs::read(target.join("victime.txt")).expect("canari"),
        b"canary",
        "cible hors inbox jamais supprimée"
    );
}

#[test]
fn pinned_dir_lists_its_inode_after_swap() {
    let temp = TempDir::new().expect("racine");
    let inbox = temp.path().join("inbox");
    let nested = inbox.join("zzz-sub");
    let inner = nested.join("sous");
    let target = temp.path().join("cible");
    std::fs::create_dir_all(&inner).expect("sous-dossier");
    std::fs::create_dir_all(target.join("sous")).expect("cible");
    std::fs::write(inner.join("reel.txt"), b"interne").expect("réel");
    std::fs::write(target.join("sous/canari.txt"), b"canary").expect("canari");
    let app = test_app(&temp);
    let root = inbox_root(&app, &inbox);

    let (parent, _) = root
        .pin_parent(&inner.join("reel.txt"))
        .expect("parent épinglé");
    let moved = inbox.join("zzz-sub-deplace");
    std::fs::rename(&nested, &moved).expect("rename attaquant");
    symlink(&target, &nested).expect("symlink attaquant");

    let names: Vec<String> = parent
        .read_dir()
        .expect("liste épinglée")
        .into_iter()
        .map(|entry| entry.name.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        vec!["reel.txt".to_string()],
        "liste de l'inode épinglé"
    );
}

#[test]
fn pinned_parent_removes_only_its_directory_after_swap() {
    let temp = TempDir::new().expect("racine");
    let inbox = temp.path().join("inbox");
    let nested = inbox.join("aaa");
    let target = temp.path().join("cible");
    std::fs::create_dir_all(nested.join("bbb")).expect("sous-dossier");
    std::fs::create_dir_all(target.join("bbb")).expect("cible");
    let app = test_app(&temp);
    let root = inbox_root(&app, &inbox);

    let (parent, name) = root
        .pin_parent(&nested.join("bbb"))
        .expect("parent épinglé");
    let moved = inbox.join("aaa-deplace");
    std::fs::rename(&nested, &moved).expect("rename attaquant");
    symlink(&target, &nested).expect("symlink attaquant");

    parent.remove_dir(&name).expect("rmdir épinglé");
    assert!(!moved.join("bbb").exists(), "dossier réel vidé retiré");
    assert!(target.join("bbb").exists(), "dossier hors inbox conservé");
}
