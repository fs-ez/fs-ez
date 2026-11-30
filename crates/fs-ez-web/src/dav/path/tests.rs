use std::ffi::OsStr;
use std::sync::Arc;

use fs_ez_app::{App, EnsureOptions, FileListMode, token};
use fs_ez_core::{
    FileId, FileKind, FileWithTags, NewFile, Sort, SortDir, SortField, Tag,
    datetime::format_rfc3339_utc, virtual_file_name,
};
use fs_ez_fingerprint::Blake3Fingerprinter;
use fs_ez_fs::{Root, SystemFs};
use fs_ez_sqlite::{SqliteStore, db};
use fs_ez_store::CursorKey;
use fs_ez_store::{FileStore, Store};
use tempfile::TempDir;
use time::OffsetDateTime;

use super::*;

fn fixture() -> (TempDir, App, Tag, String) {
    let temp = TempDir::new().expect("tempdir");
    let path = temp.path().join("note.txt");
    std::fs::write(&path, b"hello").expect("fichier");
    let store = Arc::new(SqliteStore::from_connection(
        db::open_in_memory().expect("base"),
    ));
    let app = App::new(
        store as Arc<dyn Store>,
        Arc::new(SystemFs),
        Arc::new(Blake3Fingerprinter::default()),
        Root::discover(Some(temp.path())).expect("racine"),
    );
    let file = app
        .ensure_file(&path, EnsureOptions { force: false })
        .expect("fichier");
    app.tag_path(&path, &["Txt Test".to_string()], false)
        .expect("tag");
    let tag = app
        .list_tags()
        .expect("tags")
        .into_iter()
        .find(|counted| counted.tag.name == "Txt Test")
        .expect("tag")
        .tag;
    (temp, app, tag, virtual_file_name(&file))
}

/// Lignes de bibliothèque sans fichier disque, suffisantes pour le listing et le comptage.
fn seed_records(app: &App, count: usize, tag: Option<&Tag>) -> Vec<FileId> {
    let now = OffsetDateTime::now_utc();
    let files: Vec<NewFile> = (0..count)
        .map(|index| NewFile {
            path: std::path::PathBuf::from(format!("/seed/batch-{index:05}.txt")),
            path_display: format!("/seed/batch-{index:05}.txt"),
            name: format!("batch-{index:05}.txt"),
            dir: "/seed".to_string(),
            size: 1,
            mtime: now,
            kind: FileKind::File,
            fingerprint: None,
        })
        .collect();
    let ids = app.store.insert_files_batch(&files).expect("insertion");
    if let Some(tag) = tag {
        app.store
            .add_tags_batch(&ids, &[tag.id], true, now)
            .expect("tags");
    }
    ids
}

fn components(alias: &str) -> Vec<String> {
    vec![
        "tags".to_string(),
        "Txt Test".to_string(),
        FILES_DIR.to_string(),
        alias.to_string(),
    ]
}

fn file_id(node: &Node) -> fs_ez_core::FileId {
    match node {
        Node::File { record, .. } => record.id,
        other => panic!("attendu un fichier, obtenu {other:?}"),
    }
}

#[test]
fn resolve_with_cache_matches_resolve_without_cache() {
    let (_temp, app, _tag, alias) = fixture();
    let components = components(&alias);
    let plain = resolve_with(&app, &components, None).expect("sans cache");
    let cache = SelectionCache::default();
    let first = resolve_with(&app, &components, Some(&cache)).expect("premier");
    let second = resolve_with(&app, &components, Some(&cache)).expect("second");

    assert_eq!(file_id(&plain), file_id(&first));
    assert_eq!(file_id(&first), file_id(&second));
}

#[test]
fn selection_cache_is_bounded_and_cleared_on_invalidation() {
    let (_temp, app, tag, _alias) = fixture();
    let cache = SelectionCache::default();
    assert!(
        cache
            .complete(&app, std::slice::from_ref(&tag))
            .expect("complete")
    );
    assert!(
        cache
            .exists(&app, std::slice::from_ref(&tag))
            .expect("exists")
    );

    let file = app
        .store
        .all_files()
        .expect("fichiers")
        .into_iter()
        .next()
        .expect("fichier");
    app.delete_files(&[file.id]).expect("suppression");

    // TTL court : la lecture immédiate reste servie par le cache.
    assert!(
        cache
            .exists(&app, std::slice::from_ref(&tag))
            .expect("stale")
    );

    cache.clear();
    assert!(
        !cache
            .exists(&app, std::slice::from_ref(&tag))
            .expect("frais")
    );
    assert!(
        cache
            .complete(&app, std::slice::from_ref(&tag))
            .expect("vide")
    );
}

#[test]
fn tag_children_cache_is_cleared_with_the_selection_cache() {
    let (_temp, app, _tag, _alias) = fixture();
    let cache = SelectionCache::default();
    assert!(cache.tag_children(&app).expect("tags").len() == 1);
    let file = app
        .store
        .all_files()
        .expect("fichiers")
        .into_iter()
        .next()
        .expect("fichier");
    app.delete_files(&[file.id]).expect("suppression");

    assert!(cache.tag_children(&app).expect("stale").len() == 1);
    cache.clear();
    assert!(cache.tag_children(&app).expect("frais").is_empty());
}

#[test]
fn destination_resolution_skips_alias_scan_and_finds_member() {
    let (_temp, app, _tag, alias) = fixture();
    let cache = SelectionCache::default();
    let node = resolve_with(&app, &components(&alias), Some(&cache)).expect("source");
    assert!(matches!(node, Node::File { .. }));
    assert!(structure_is_file(&components(&alias)));
    let node = resolve_with(&app, &components("absent.txt"), Some(&cache)).expect("destination");
    assert!(matches!(node, Node::Unknown { .. }));
}

#[test]
fn homonym_outside_the_selection_does_not_mask_the_member() {
    let temp = TempDir::new().expect("tempdir");
    let first = temp.path().join("a");
    let second = temp.path().join("b");
    std::fs::create_dir_all(&first).expect("a");
    std::fs::create_dir_all(&second).expect("b");
    let outside = first.join("note.txt");
    let member = second.join("note.txt");
    std::fs::write(&outside, b"outside").expect("hors selection");
    std::fs::write(&member, b"member").expect("membre");

    let store = Arc::new(SqliteStore::from_connection(
        db::open_in_memory().expect("base"),
    ));
    let app = App::new(
        store as Arc<dyn Store>,
        Arc::new(SystemFs),
        Arc::new(Blake3Fingerprinter::default()),
        Root::discover(Some(temp.path())).expect("racine"),
    );
    let outside = app
        .ensure_file(&outside, EnsureOptions { force: false })
        .expect("hors selection");
    let member_record = app
        .tag_path(&member, &["Txt Test".to_string()], false)
        .expect("membre");
    assert!(outside.id.0 < member_record.file.id.0);

    let node = resolve_with(&app, &components("note.txt"), None).expect("membre");
    assert!(matches!(node, Node::File { record, .. } if record.id == member_record.file.id));
}

#[test]
fn rename_keeps_selection_cache_coherent() {
    let (_temp, app, tag, alias) = fixture();
    let cache = SelectionCache::default();
    let node = resolve_with(&app, &components(&alias), Some(&cache)).expect("avant");
    let Node::File { record, .. } = node else {
        panic!("attendu un fichier");
    };
    assert!(
        cache
            .exists(&app, std::slice::from_ref(&tag))
            .expect("exists")
    );
    assert!(
        cache
            .complete(&app, std::slice::from_ref(&tag))
            .expect("complete")
    );

    app.rename_resolved_file(record, "renamed.txt")
        .expect("renommage");
    assert!(matches!(
        resolve_with(&app, &components(&alias), Some(&cache)).expect("ancien"),
        Node::Unknown { .. }
    ));
    assert!(matches!(
        resolve_with(&app, &components("renamed.txt"), Some(&cache)).expect("nouveau"),
        Node::File { .. }
    ));
    // Un renommage ne change aucun tag : le cache de sélection reste valide.
    assert!(
        cache
            .exists(&app, std::slice::from_ref(&tag))
            .expect("exists")
    );
    assert!(
        cache
            .complete(&app, std::slice::from_ref(&tag))
            .expect("complete")
    );
}

#[test]
fn upload_folder_strips_tags_markers_and_entry_name() {
    let (_temp, app, tag, _alias) = fixture();
    let date = fs_ez_core::datetime::now_local().date().to_string();
    let inbox = Collection {
        kind: CollectionKind::Inbox,
        components: vec![
            "inbox".to_string(),
            "Projet".to_string(),
            "2024".to_string(),
            "fichier.txt".to_string(),
        ],
    };
    assert_eq!(
        inbox.upload_folder(&app),
        ["inbox", &date, "Projet", "2024"]
    );
    assert_eq!(
        inbox.collection_folder(&app),
        ["inbox", &date, "Projet", "2024", "fichier.txt"]
    );
    assert_eq!(inbox.upload_base_len(), 1);

    let inbox_root = Collection {
        kind: CollectionKind::Inbox,
        components: vec!["inbox".to_string()],
    };
    assert_eq!(inbox_root.upload_folder(&app), ["inbox", &date]);
    assert_eq!(inbox_root.collection_folder(&app), ["inbox", &date]);
    assert_eq!(inbox_root.upload_base_len(), 1);

    let tags = Collection {
        kind: CollectionKind::TagFiles {
            tags: vec![tag.clone(), tag.clone()],
        },
        components: vec![
            "tags".to_string(),
            EMPTY_DIR.to_string(),
            "Premier".to_string(),
            "Second".to_string(),
            FILES_DIR.to_string(),
            "Projet".to_string(),
            "Sous".to_string(),
            "fichier.txt".to_string(),
        ],
    };
    assert_eq!(tags.upload_folder(&app), ["inbox", &date, "Projet", "Sous"]);
    assert_eq!(
        tags.collection_folder(&app),
        ["inbox", &date, "Projet", "Sous", "fichier.txt"]
    );
    assert_eq!(tags.upload_base_len(), 5);

    let direct = Collection {
        kind: CollectionKind::TagFiles { tags: vec![tag] },
        components: vec![
            "tags".to_string(),
            "Premier".to_string(),
            FILES_DIR.to_string(),
        ],
    };
    assert_eq!(direct.upload_folder(&app), ["inbox", &date]);
    assert_eq!(direct.collection_folder(&app), ["inbox", &date]);
    assert_eq!(direct.upload_base_len(), 3);
}

#[test]
fn temp_path_stays_under_dav_hash_components() {
    let (_temp, app, tag, _alias) = fixture();
    let collection = Collection {
        components: vec!["tags".to_string(), "Txt Test".to_string()],
        kind: CollectionKind::TagFiles { tags: vec![tag] },
    };
    let expected = app
        .upload_tmp_dir()
        .join("dav")
        .join(token::hash_token(&collection.key()))
        .join(token::hash_token("note.txt"));
    assert_eq!(temp_path(&app, &collection, "note.txt"), expected);
}

#[test]
fn put_staging_path_uses_dav_label_and_part_suffix() {
    let (_temp, app, _tag, _alias) = fixture();
    let path = put_staging_path(&app, "42").expect("staging");
    assert_eq!(path.parent(), Some(app.upload_tmp_dir().as_path()));
    let name = path.file_name().and_then(OsStr::to_str).expect("nom");
    assert!(name.starts_with("dav-42-"), "{name}");
    assert!(name.ends_with(".part"), "{name}");
}

#[test]
fn homonym_outside_the_selection_is_unknown_without_collection_scan() {
    let temp = TempDir::new().expect("tempdir");
    let first = temp.path().join("a");
    let second = temp.path().join("b");
    std::fs::create_dir_all(&first).expect("a");
    std::fs::create_dir_all(&second).expect("b");
    let outside = first.join("unique.txt");
    let member = second.join("other.txt");
    std::fs::write(&outside, b"outside").expect("hors selection");
    std::fs::write(&member, b"member").expect("membre");

    let store = Arc::new(SqliteStore::from_connection(
        db::open_in_memory().expect("base"),
    ));
    let app = App::new(
        store as Arc<dyn Store>,
        Arc::new(SystemFs),
        Arc::new(Blake3Fingerprinter::default()),
        Root::discover(Some(temp.path())).expect("racine"),
    );
    app.tag_path(&outside, &["Autre".to_string()], false)
        .expect("hors selection");
    app.tag_path(&member, &["Txt Test".to_string()], false)
        .expect("membre");

    let node = resolve_with(&app, &components("unique.txt"), None).expect("inconnu");
    assert!(matches!(node, Node::Unknown { .. }));
}

#[test]
fn cursor_after_aligns_key_with_sort_field() {
    let (_temp, app, _tag, _alias) = fixture();
    let record = app
        .store
        .all_files()
        .expect("fichiers")
        .into_iter()
        .next()
        .expect("fichier");
    let item = FileWithTags {
        file: record.clone(),
        tags: Vec::new(),
    };
    let sort = |field| Sort {
        field,
        dir: SortDir::Asc,
    };

    let by_id = cursor_after(&item, sort(SortField::Id));
    assert_eq!(by_id.key, CursorKey::Integer(record.id.0));
    assert_eq!(by_id.id, record.id.0);

    let by_name = cursor_after(&item, sort(SortField::Name));
    assert_eq!(by_name.key, CursorKey::Text(record.name.clone()));

    let by_size = cursor_after(&item, sort(SortField::Size));
    assert_eq!(
        by_size.key,
        CursorKey::Integer(i64::try_from(record.size).expect("taille"))
    );

    let by_mtime = cursor_after(&item, sort(SortField::Mtime));
    assert_eq!(
        by_mtime.key,
        CursorKey::Text(format_rfc3339_utc(record.mtime))
    );
}

#[test]
fn cursor_modes_skip_recently_tagged_and_force_recent_files_order() {
    assert!(!PageQuery::Mode(FileListMode::Recent).supports_cursor());
    assert!(PageQuery::Mode(FileListMode::RecentFiles).supports_cursor());
    assert!(PageQuery::Mode(FileListMode::All).supports_cursor());
    assert!(PageQuery::Tags(vec!["Txt Test".to_string()]).supports_cursor());

    let asked = Sort {
        field: SortField::Name,
        dir: SortDir::Asc,
    };
    assert_eq!(
        PageQuery::Mode(FileListMode::RecentFiles).cursor_sort(asked),
        Sort {
            field: SortField::Mtime,
            dir: SortDir::Desc,
        }
    );
    assert_eq!(PageQuery::Mode(FileListMode::All).cursor_sort(asked), asked);
}

#[test]
fn page_query_cursor_walks_tag_listing_without_loss() {
    let (temp, app, _tag, _alias) = fixture();
    for name in ["b.txt", "c.txt"] {
        let path = temp.path().join(name);
        std::fs::write(&path, name.as_bytes()).expect("fichier");
        app.tag_path(&path, &["Txt Test".to_string()], false)
            .expect("tag");
    }

    let query = PageQuery::Tags(vec!["Txt Test".to_string()]);
    let mut ids = Vec::new();
    let mut cursor = None;
    loop {
        let page = query.page(&app, cursor, 0, 1).expect("page");
        ids.extend(page.items.iter().map(|item| item.file.id));
        match (page.next_offset, page.items.last()) {
            (Some(_), Some(last)) => {
                cursor = Some(cursor_after(last, query.cursor_sort(page.sort)));
            }
            _ => break,
        }
    }
    assert_eq!(ids.len(), 3, "{ids:?}");
    let unique: std::collections::HashSet<_> = ids.iter().collect();
    assert_eq!(unique.len(), 3, "{ids:?}");
}

#[test]
fn batch_names_are_padded_to_at_least_four_digits() {
    assert_eq!(batch_name(1, 2), "batch 0001");
    assert_eq!(batch_name(2, 2), "batch 0002");
    assert_eq!(batch_name(9_999, 9_999), "batch 9999");
    assert_eq!(batch_name(10_000, 10_000), "batch 10000");
}

#[test]
fn parse_only_accepts_the_canonical_name_of_the_current_partition() {
    assert_eq!(super::batch::parse_batch_name("batch 0001", 2), Some(1));
    assert_eq!(super::batch::parse_batch_name("batch 0003", 2), None);
    assert_eq!(super::batch::parse_batch_name("batch 1", 2), None);
    assert_eq!(super::batch::parse_batch_name("batch 0000", 2), None);
    assert_eq!(super::batch::parse_batch_name("batch 0001", 10_000), None);
    assert_eq!(super::batch::parse_batch_name("batch", 2), None);
}

#[test]
fn only_file_collections_are_batchable() {
    let (_temp, app, tag, _alias) = fixture();
    assert!(
        CollectionKind::TagFiles { tags: vec![tag] }
            .batch_source()
            .is_some()
    );
    assert!(
        CollectionKind::SmartView {
            view: SmartView::Untagged
        }
        .batch_source()
        .is_some()
    );
    for kind in [
        CollectionKind::Root,
        CollectionKind::Tags,
        CollectionKind::Views,
        CollectionKind::Inbox,
        CollectionKind::VirtualFolders,
        CollectionKind::VirtualFolderPath,
        CollectionKind::EmptyTags { tags: Vec::new() },
        CollectionKind::TagSelection { tags: Vec::new() },
    ] {
        assert!(kind.batch_source().is_none(), "{kind:?}");
    }
    let folder = app.create_virtual_folder(None, "Dossier").expect("dossier");
    assert!(
        CollectionKind::VirtualFolder { folder }
            .batch_source()
            .is_none()
    );
}

#[test]
fn batch_anchors_partition_the_ordered_collection_without_loss() {
    let (_temp, app, tag, _alias) = fixture();
    let total = BatchPolicy::THRESHOLD + 5;
    seed_records(&app, total - 1, Some(&tag));
    let query = PageQuery::Tags(vec!["Txt Test".to_string()]);
    let cache = SelectionCache::default();
    assert_eq!(
        cache.count(&app, "tags", &query).expect("total"),
        total as u64
    );

    let anchor = cache
        .anchor(&app, "tags", &query, 2)
        .expect("ancre")
        .expect("deuxième lot");
    let mut first = Vec::new();
    let mut offset = 0;
    loop {
        let page = query.page(&app, None, offset, 500).expect("page");
        first.extend(page.items.iter().map(|item| item.file.id));
        match page.next_offset {
            Some(next) if first.len() < BatchPolicy::THRESHOLD => offset = next,
            _ => break,
        }
    }
    assert_eq!(first.len(), BatchPolicy::THRESHOLD);
    assert_eq!(anchor.id, first.last().expect("dernier").0);

    let rest = query.page(&app, Some(anchor), 0, 500).expect("reste");
    assert_eq!(rest.items.len(), 5);
    let seen: std::collections::HashSet<_> = first.iter().copied().collect();
    assert!(rest.items.iter().all(|item| !seen.contains(&item.file.id)));
}

#[test]
fn count_cache_follows_data_version_of_another_connection() {
    let temp = TempDir::new().expect("tempdir");
    std::fs::create_dir_all(temp.path().join("config")).expect("config");
    let db_path = temp.path().join("config/fs-ez.db");
    let store = Arc::new(SqliteStore::open(&db_path).expect("base")) as Arc<dyn Store>;
    let app = App::new(
        store,
        Arc::new(SystemFs),
        Arc::new(Blake3Fingerprinter::default()),
        Root::discover(Some(temp.path())).expect("racine"),
    );
    let cache = SelectionCache::default();
    let query = PageQuery::Mode(FileListMode::Untagged);
    assert_eq!(cache.count(&app, "untagged", &query).expect("vide"), 0);

    let external = SqliteStore::open(&db_path).expect("seconde connexion");
    seed_store(&external, 2);
    assert_eq!(
        cache.count(&app, "untagged", &query).expect("externe"),
        2,
        "data_version invalide le comptage"
    );
}

#[test]
fn count_cache_is_cleared_after_a_local_mutation() {
    let (_temp, app, _tag, _alias) = fixture();
    let cache = SelectionCache::default();
    let query = PageQuery::Mode(FileListMode::All);
    assert_eq!(cache.count(&app, "all", &query).expect("initial"), 1);
    seed_records(&app, 1, None);

    // Même connexion : `data_version` ne bouge pas, l'invalidation doit venir de `clear`.
    assert_eq!(cache.count(&app, "all", &query).expect("périmé"), 1);
    cache.clear();
    assert_eq!(cache.count(&app, "all", &query).expect("frais"), 2);
}

fn seed_store(store: &SqliteStore, count: usize) {
    let now = OffsetDateTime::now_utc();
    let files: Vec<NewFile> = (0..count)
        .map(|index| NewFile {
            path: std::path::PathBuf::from(format!("/external/{index}.txt")),
            path_display: format!("/external/{index}.txt"),
            name: format!("external-{index}.txt"),
            dir: "/external".to_string(),
            size: 1,
            mtime: now,
            kind: FileKind::File,
            fingerprint: None,
        })
        .collect();
    store.insert_files_batch(&files).expect("insertion externe");
}
