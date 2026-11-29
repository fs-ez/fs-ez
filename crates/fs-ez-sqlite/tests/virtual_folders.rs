//! Déplacement groupé de dossiers virtuels : atomicité et validation des cycles.

mod common;

use common::{insert, store};
use fs_ez_core::{FileId, Sort, SortDir, SortField, VirtualFolderId, VirtualFolderScope};
use fs_ez_store::{FileListQuery, FileStore, StoreError, VirtualFolderStore};
use time::OffsetDateTime;

#[test]
fn move_virtual_selection_moves_folders_and_files_together() {
    let store = store();
    let root = store
        .create_virtual_folder(None, "Racine")
        .expect("dossier");
    let target = store.create_virtual_folder(None, "Cible").expect("cible");
    let file = insert(&store, "/tmp/a.txt", None, 1, OffsetDateTime::now_utc());

    let moved = store
        .move_virtual_selection(&[file], &[root.id], Some(target.id))
        .expect("déplacement groupé");
    assert_eq!(moved, 2);
    assert_eq!(
        store
            .get_virtual_folder(root.id)
            .expect("dossier")
            .unwrap()
            .parent,
        Some(target.id)
    );
    assert_eq!(
        store.folder_of_file(file).expect("dossier"),
        Some(target.id)
    );
}

#[test]
fn move_virtual_selection_rolls_back_on_invalid_file() {
    let store = store();
    let moving = store.create_virtual_folder(None, "Mobile").expect("mobile");
    let target = store.create_virtual_folder(None, "Cible").expect("cible");

    let error = store
        .move_virtual_selection(&[FileId(999_999)], &[moving.id], Some(target.id))
        .expect_err("fichier inconnu");
    assert!(
        matches!(
            error,
            StoreError::Invalid(_) | StoreError::Db(_) | StoreError::Conflict(_)
        ),
        "{error:?}"
    );
    assert_eq!(
        store
            .get_virtual_folder(moving.id)
            .expect("dossier")
            .unwrap()
            .parent,
        None,
        "le dossier ne bouge pas quand l'écriture fichier échoue"
    );
}

#[test]
fn move_virtual_selection_refuses_a_cycle() {
    let store = store();
    let parent = store.create_virtual_folder(None, "Parent").expect("parent");
    let child = store
        .create_virtual_folder(Some(parent.id), "Enfant")
        .expect("enfant");

    let error = store
        .move_virtual_selection(&[], &[parent.id], Some(child.id))
        .expect_err("cycle refusé");
    assert!(matches!(error, StoreError::Invalid(_)), "{error:?}");
    assert_eq!(
        store
            .get_virtual_folder(parent.id)
            .expect("parent")
            .unwrap()
            .parent,
        None
    );
}

/// Le filtre de portée doit rendre uniquement les membres du dossier, listing et comptage.
#[test]
fn file_queries_are_scoped_to_the_virtual_folder() {
    let store = store();
    let folder = store
        .create_virtual_folder(None, "Dossier")
        .expect("dossier");
    let other = store.create_virtual_folder(None, "Autre").expect("autre");
    let at = OffsetDateTime::now_utc();
    let beta = insert(&store, "/b.txt", None, 1, at);
    let alpha = insert(&store, "/a.txt", None, 1, at);
    let elsewhere = insert(&store, "/c.txt", None, 1, at);
    store
        .attach_files_to_folder(&[beta, alpha], Some(folder.id))
        .expect("rattachement");
    store
        .attach_files_to_folder(&[elsewhere], Some(other.id))
        .expect("rattachement");

    let sort = Sort {
        field: SortField::Name,
        dir: SortDir::Asc,
    };
    let query = FileListQuery {
        virtual_folder: Some(VirtualFolderScope::Folder(folder.id)),
        ..FileListQuery::new(sort, 50)
    };
    let page = store.list_files(&query).expect("page");
    let ids: Vec<_> = page.items.iter().map(|item| item.file.id).collect();
    assert_eq!(ids, vec![alpha, beta]);
    assert_eq!(page.next_offset, None);
    assert_eq!(store.count_files_query(&query).expect("compte"), 2);
}

/// La racine exclut tout fichier rattaché à un dossier, listing et comptage.
#[test]
fn root_scope_lists_and_counts_only_unassigned_files() {
    let store = store();
    let folder = store
        .create_virtual_folder(None, "Dossier")
        .expect("dossier");
    let at = OffsetDateTime::now_utc();
    let assigned = insert(&store, "/assigned", None, 1, at);
    let free = insert(&store, "/free", None, 1, at);
    store
        .attach_files_to_folder(&[assigned], Some(folder.id))
        .expect("rattachement");

    let sort = Sort {
        field: SortField::Id,
        dir: SortDir::Asc,
    };
    let query = FileListQuery {
        virtual_folder: Some(VirtualFolderScope::Root),
        ..FileListQuery::new(sort, 50)
    };
    let page = store.list_files(&query).expect("page");
    let ids: Vec<_> = page.items.iter().map(|item| item.file.id).collect();
    assert_eq!(ids, vec![free]);
    assert_eq!(store.count_files_query(&query).expect("compte"), 1);
}

#[test]
fn detaching_a_file_returns_it_to_the_root() {
    let store = store();
    let folder = store
        .create_virtual_folder(None, "Dossier")
        .expect("dossier");
    let file = insert(&store, "/f", None, 1, OffsetDateTime::now_utc());
    store
        .attach_files_to_folder(&[file], Some(folder.id))
        .expect("rattachement");
    assert!(
        store
            .files_in_virtual_folder(None)
            .expect("racine")
            .is_empty()
    );

    store
        .attach_files_to_folder(&[file], None)
        .expect("détachement");
    assert_eq!(
        store.files_in_virtual_folder(None).expect("racine"),
        vec![file]
    );
    assert_eq!(store.folder_of_file(file).expect("dossier"), None);
}

#[test]
fn deleting_a_folder_with_files_returns_them_to_the_root() {
    let store = store();
    let folder = store
        .create_virtual_folder(None, "Dossier")
        .expect("dossier");
    let file = insert(&store, "/f", None, 1, OffsetDateTime::now_utc());
    store
        .attach_files_to_folder(&[file], Some(folder.id))
        .expect("rattachement");

    store.delete_virtual_folder(folder.id).expect("suppression");
    assert_eq!(store.folder_of_file(file).expect("dossier"), None);
    assert_eq!(
        store.files_in_virtual_folder(None).expect("racine"),
        vec![file]
    );
}

#[test]
fn rebuild_root_memberships_inserts_only_the_missing_ones() {
    let dir = tempfile::tempdir().expect("repertoire");
    let path = dir.path().join("fs-ez.db");
    let store = fs_ez_sqlite::SqliteStore::open(&path).expect("base");
    let folder = store
        .create_virtual_folder(None, "Dossier")
        .expect("dossier");
    let at = OffsetDateTime::now_utc();
    let root = insert(&store, "/root", None, 1, at);
    let nested = insert(&store, "/nested", None, 1, at);
    store
        .attach_files_to_folder(&[nested], Some(folder.id))
        .expect("rattachement");

    let conn = rusqlite::Connection::open(&path).expect("connexion directe");
    conn.execute(
        "DELETE FROM virtual_folder_file WHERE file_id = ?1",
        [root.0],
    )
    .expect("membership retire");
    drop(conn);

    assert_eq!(store.rebuild_root_memberships().expect("reconstruction"), 1);
    assert_eq!(
        store.files_in_virtual_folder(None).expect("racine"),
        vec![root]
    );
    assert_eq!(
        store.folder_of_file(nested).expect("dossier"),
        Some(folder.id),
        "un membership existant n'est jamais supprimé"
    );
    assert_eq!(store.rebuild_root_memberships().expect("idempotent"), 0);
}

#[test]
fn inserted_file_is_a_root_member_and_the_sentinel_stays_hidden() {
    let store = store();
    let folder = store
        .create_virtual_folder(None, "Dossier")
        .expect("dossier");
    let file = insert(&store, "/f", None, 1, OffsetDateTime::now_utc());

    assert_eq!(store.folder_of_file(file).expect("dossier"), None);
    assert_eq!(
        store.files_in_virtual_folder(None).expect("racine"),
        vec![file]
    );
    assert_eq!(
        store
            .get_virtual_folder(VirtualFolderId(0))
            .expect("sentinelle"),
        None
    );
    assert_eq!(
        store
            .list_virtual_folders()
            .expect("dossiers")
            .into_iter()
            .map(|listed| listed.id)
            .collect::<Vec<_>>(),
        vec![folder.id]
    );
}

#[test]
fn root_target_is_an_empty_parent() {
    let store = store();
    let folder = store
        .create_virtual_folder(None, "Dossier")
        .expect("dossier");
    store
        .move_virtual_selection(&[], &[folder.id], Some(folder.id))
        .expect_err("dossier dans lui-même");

    let child = store
        .create_virtual_folder(Some(folder.id), "Enfant")
        .expect("enfant");
    store
        .move_virtual_selection(&[], &[child.id], None)
        .expect("retour racine");
    assert_eq!(
        store
            .get_virtual_folder(child.id)
            .expect("enfant")
            .unwrap()
            .parent,
        None
    );
}

#[test]
fn virtual_folder_children_returns_only_direct_children() {
    let store = store();
    let root = store.create_virtual_folder(None, "Racine").expect("racine");
    let sibling = store.create_virtual_folder(None, "Voisin").expect("voisin");
    let child = store
        .create_virtual_folder(Some(root.id), "Enfant")
        .expect("enfant");
    let grandchild = store
        .create_virtual_folder(Some(child.id), "Petit")
        .expect("petit-enfant");

    let ids = |parent: Option<VirtualFolderId>| {
        store
            .virtual_folder_children(parent)
            .expect("enfants")
            .into_iter()
            .map(|folder| folder.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(None), vec![root.id, sibling.id]);
    assert_eq!(ids(Some(root.id)), vec![child.id]);
    assert_eq!(ids(Some(child.id)), vec![grandchild.id]);
    assert!(ids(Some(grandchild.id)).is_empty());
}

#[test]
fn virtual_folder_children_keeps_position_order_and_hides_the_sentinel() {
    let store = store();
    let first = store.create_virtual_folder(None, "Zebre").expect("zebre");
    let second = store.create_virtual_folder(None, "Alpha").expect("alpha");
    let at = OffsetDateTime::now_utc();
    let file = insert(&store, "/root.txt", None, 1, at);

    assert_eq!(store.folder_of_file(file).expect("dossier"), None);
    assert_eq!(
        store
            .virtual_folder_children(None)
            .expect("racine")
            .into_iter()
            .map(|folder| folder.id)
            .collect::<Vec<_>>(),
        vec![first.id, second.id],
        "ordre de position, sentinelle 0 exclue"
    );
}

#[test]
fn folder_listing_paginates_in_membership_order() {
    let store = store();
    let folder = store
        .create_virtual_folder(None, "Dossier")
        .expect("dossier");
    let at = OffsetDateTime::now_utc();
    let ids: Vec<_> = (0..5)
        .map(|index| insert(&store, &format!("/f{index}"), None, 1, at))
        .collect();
    let mut reversed = ids.clone();
    reversed.reverse();
    store
        .attach_files_to_folder(&reversed, Some(folder.id))
        .expect("rattachement");

    let sort = Sort {
        field: SortField::Id,
        dir: SortDir::Asc,
    };
    let page = |offset: usize, limit: usize| {
        let query = FileListQuery {
            virtual_folder: Some(VirtualFolderScope::Folder(folder.id)),
            offset,
            ..FileListQuery::new(sort, limit)
        };
        let page = store.list_files(&query).expect("page");
        (
            page.items
                .iter()
                .map(|item| item.file.id)
                .collect::<Vec<_>>(),
            page.next_offset,
        )
    };

    assert_eq!(page(0, 2), (ids[0..2].to_vec(), Some(2)));
    assert_eq!(page(2, 2), (ids[2..4].to_vec(), Some(4)));
    assert_eq!(page(4, 2), (ids[4..5].to_vec(), None));
}
