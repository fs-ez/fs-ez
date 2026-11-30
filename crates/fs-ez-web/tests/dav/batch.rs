//! Tests WebDAV du plafonnement des collections de fichiers en lots `batch NNNN`.

use fs_ez_core::{FileId, FileKind, NewFile, TagId};

use super::support::*;
use crate::common::*;

const THRESHOLD: usize = fs_ez_web::dav::BatchPolicy::THRESHOLD;

fn seed_untagged(fixture: &Fixture, count: usize, prefix: &str, tag: Option<TagId>) -> Vec<FileId> {
    let now = time::OffsetDateTime::now_utc();
    let files: Vec<NewFile> = (0..count)
        .map(|index| NewFile {
            path: std::path::PathBuf::from(format!("/seed/{prefix}-{index:05}.txt")),
            path_display: format!("/seed/{prefix}-{index:05}.txt"),
            name: format!("{prefix}-{index:05}.txt"),
            dir: "/seed".to_string(),
            size: 1,
            mtime: now,
            kind: FileKind::File,
            fingerprint: None,
        })
        .collect();
    let ids = fixture
        .app
        .store
        .insert_files_batch(&files)
        .expect("insertion");
    if let Some(tag) = tag {
        fixture
            .app
            .store
            .add_tags_batch(&ids, &[tag], true, now)
            .expect("tags");
    }
    ids
}

fn href_count(body: &str) -> usize {
    body.matches("<D:href>").count()
}

#[tokio::test]
async fn small_collections_keep_their_flat_listing() {
    let dav = setup().await;
    let router = dav.fixture.router();
    seed_untagged(&dav.fixture, 3, "small", None);

    let body = propfind_body(&router, "/dav/untagged/", &dav.token, "1").await;
    assert!(body.contains("small-00000.txt"), "{body}");
    assert!(body.contains("small-00001.txt"), "{body}");
    assert!(body.contains("small-00002.txt"), "{body}");
    assert!(!body.contains("batch%20"), "{body}");

    let body = propfind_body(
        &router,
        &format!("/dav/tags/{TAG}/{}", FILES),
        &dav.token,
        "1",
    )
    .await;
    assert!(body.contains(&dav.alias), "{body}");
    assert!(!body.contains("batch%20"), "{body}");
}

#[tokio::test]
async fn large_collections_expose_only_numbered_batches() {
    let dav = setup().await;
    let router = dav.fixture.router();
    seed_untagged(&dav.fixture, THRESHOLD + 1, "item", None);

    let body = propfind_body(&router, "/dav/untagged/", &dav.token, "1").await;
    assert!(body.contains("/dav/untagged/batch%200001/"), "{body}");
    assert!(body.contains("/dav/untagged/batch%200002/"), "{body}");
    assert_eq!(body.matches("batch%20").count(), 2, "{body}");
    assert!(!body.contains("item-00000.txt"), "{body}");
}

#[tokio::test]
async fn opening_batches_partitions_without_loss_or_overlap() {
    let dav = setup().await;
    let router = dav.fixture.router();
    let total = THRESHOLD + 5;
    seed_untagged(&dav.fixture, total, "item", None);

    let first = propfind_body(&router, "/dav/untagged/batch%200001/", &dav.token, "1").await;
    assert_eq!(href_count(&first), THRESHOLD + 1, "collection incluse");
    assert!(first.contains("item-00000.txt"), "{first}");
    assert!(first.contains("item-01999.txt"), "{first}");
    assert!(!first.contains("item-02000.txt"), "{first}");

    let second = propfind_body(&router, "/dav/untagged/batch%200002/", &dav.token, "1").await;
    assert_eq!(href_count(&second), 5 + 1, "collection incluse");
    assert!(second.contains("item-02000.txt"), "{second}");
    assert!(second.contains("item-02004.txt"), "{second}");
    assert!(!second.contains("item-01999.txt"), "{second}");
}

#[tokio::test]
async fn tag_files_and_views_are_batched_too() {
    let dav = setup().await;
    let router = dav.fixture.router();
    let tag = dav.fixture.tag_id(TAG);
    seed_untagged(&dav.fixture, THRESHOLD, "tagged", Some(tag));

    let files = propfind_body(
        &router,
        &format!("/dav/tags/{TAG}/{}", FILES),
        &dav.token,
        "1",
    )
    .await;
    assert!(files.contains("/batch%200001/"), "{files}");
    assert!(files.contains("/batch%200002/"), "{files}");
    assert_eq!(files.matches("batch%20").count(), 2, "{files}");

    let view = propfind_body(
        &router,
        &format!("/dav/views/{VIEW_GROUP}/{VIEW}/"),
        &dav.token,
        "1",
    )
    .await;
    assert!(view.contains("/batch%200001/"), "{view}");
    assert_eq!(view.matches("batch%20").count(), 2, "{view}");

    let body = propfind_body(
        &router,
        &format!("/dav/tags/{TAG}/{FILES}/batch%200002/"),
        &dav.token,
        "1",
    )
    .await;
    assert!(body.contains("tagged-01999.txt"), "{body}");
    assert!(!body.contains("tagged-00000.txt"), "{body}");
}

#[tokio::test]
async fn implicit_tag_selection_files_are_batched_and_resolved() {
    let dav = setup().await;
    let router = dav.fixture.router();
    let tag = dav.fixture.tag_id(TAG);
    seed_untagged(&dav.fixture, THRESHOLD, "implicit", Some(tag));

    let root = propfind_body(&router, &format!("/dav/tags/{TAG}/"), &dav.token, "1").await;
    assert!(root.contains("/dav/tags/work/batch%200001/"), "{root}");
    assert_eq!(root.matches("batch%20").count(), 2, "{root}");

    let body = propfind_body(
        &router,
        &format!("/dav/tags/{TAG}/batch%200001/"),
        &dav.token,
        "1",
    )
    .await;
    assert_eq!(href_count(&body), THRESHOLD + 1, "collection incluse");
    assert!(body.contains("implicit-00000.txt"), "{body}");
    assert!(!body.contains("implicit-01999.txt"), "{body}");

    let body = propfind_body(
        &router,
        &format!("/dav/tags/{TAG}/batch%200002/"),
        &dav.token,
        "1",
    )
    .await;
    assert!(body.contains("implicit-01999.txt"), "{body}");
}

#[tokio::test]
async fn real_batch_named_file_stays_reachable_inside_its_batch() {
    let dav = setup().await;
    let router = dav.fixture.router();
    seed_untagged(&dav.fixture, THRESHOLD, "item", None);
    let path = dav.fixture.root().join("batch 0001");
    std::fs::write(&path, b"real").expect("écriture");
    dav.fixture
        .app
        .ensure_file(&path, fs_ez_app::EnsureOptions { force: false })
        .expect("fichier réel");

    let root = propfind_body(&router, "/dav/untagged/", &dav.token, "1").await;
    assert!(root.contains("/dav/untagged/batch%200001/"), "{root}");
    assert!(root.contains("/dav/untagged/batch%200002/"), "{root}");
    assert!(
        !root.contains("/dav/untagged/batch%200001</D:href>"),
        "le dossier de lot masque le fichier homonyme"
    );

    let response = dav_get(
        &router,
        "/dav/untagged/batch%200002/batch%200001",
        &dav.token,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response).await, b"real");

    // L'alias reste résolu par son vrai nom, le segment de lot ne filtre pas l'accès direct.
    let response = dav_get(
        &router,
        "/dav/untagged/batch%200001/batch%200001",
        &dav.token,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    let response = send(
        &router,
        dav_request(
            Method::PUT,
            "/dav/untagged/batch%200002/batch%200001",
            &dav.token,
            Body::from("edited"),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(std::fs::read(&path).expect("contenu"), b"edited");
}

#[tokio::test]
async fn real_batch_named_file_is_plain_when_collection_is_not_capped() {
    let dav = setup().await;
    let router = dav.fixture.router();
    let path = dav.fixture.root().join("batch 0001");
    std::fs::write(&path, b"small").expect("écriture");
    dav.fixture
        .app
        .ensure_file(&path, fs_ez_app::EnsureOptions { force: false })
        .expect("fichier réel");

    let body = propfind_body(&router, "/dav/untagged/", &dav.token, "1").await;
    assert!(
        body.contains("/dav/untagged/batch%200001</D:href>"),
        "{body}"
    );
    assert!(!body.contains("batch%200002"), "{body}");

    let response = dav_get(&router, "/dav/untagged/batch%200001", &dav.token).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_bytes(response).await, b"small");
}

#[tokio::test]
async fn batch_root_rejects_put_mkcol_and_delete() {
    let dav = setup().await;
    let router = dav.fixture.router();
    seed_untagged(&dav.fixture, THRESHOLD + 1, "item", None);

    let response = send(
        &router,
        dav_request(
            Method::PUT,
            "/dav/untagged/batch%200001",
            &dav.token,
            Body::from("nope"),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = send(
        &router,
        dav_request(
            mkcol(),
            "/dav/untagged/batch%200001",
            &dav.token,
            Body::empty(),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    // Nom réservé hors découpage : jamais de fichier caché à la racine.
    for uri in ["/dav/untagged/batch%200003", "/dav/untagged/batch%201"] {
        let response = send(
            &router,
            dav_request(Method::PUT, uri, &dav.token, Body::from("nope")),
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{uri}");
        let response = send(
            &router,
            dav_request(mkcol(), uri, &dav.token, Body::empty()),
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{uri}");
    }

    let response = send(
        &router,
        dav_request(
            Method::DELETE,
            "/dav/untagged/batch%200001",
            &dav.token,
            Body::empty(),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn data_changed_event_invalidates_the_cached_count() {
    let dav = setup().await;
    let router = dav.fixture.router();
    let body = propfind_body(&router, "/dav/untagged/", &dav.token, "1").await;
    assert!(!body.contains("batch%20"), "{body}");

    // Même connexion SQLite : `data_version` ne bouge pas, l'événement interne invalide.
    seed_untagged(&dav.fixture, THRESHOLD + 1, "late", None);
    dav.fixture
        .state
        .events
        .send(fs_ez_web::state::Event::DataChanged)
        .expect("diffusion");
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    let body = propfind_body(&router, "/dav/untagged/", &dav.token, "1").await;
    assert!(body.contains("/dav/untagged/batch%200001/"), "{body}");
    assert_eq!(body.matches("batch%20").count(), 2, "{body}");
}

#[tokio::test]
async fn recently_tagged_batches_fall_back_to_offset() {
    let dav = setup().await;
    let router = dav.fixture.router();
    let tag = dav.fixture.tag_id(TAG);
    seed_untagged(&dav.fixture, THRESHOLD, "recent", Some(tag));

    let root = propfind_body(&router, "/dav/recently%20tagged/", &dav.token, "1").await;
    assert!(
        root.contains("/dav/recently%20tagged/batch%200001/"),
        "{root}"
    );
    assert_eq!(root.matches("batch%20").count(), 2, "{root}");

    let body = propfind_body(
        &router,
        "/dav/recently%20tagged/batch%200001/",
        &dav.token,
        "1",
    )
    .await;
    assert_eq!(href_count(&body), THRESHOLD + 1, "collection incluse");
    assert!(body.contains("recent-01999.txt"), "{body}");

    // Tri calculé sans curseur : le second lot reste servi par l'offset.
    let body = propfind_body(
        &router,
        "/dav/recently%20tagged/batch%200002/",
        &dav.token,
        "1",
    )
    .await;
    assert_eq!(href_count(&body), 2, "collection et note incluse");
    assert!(body.contains(&dav.alias), "{body}");
}

#[tokio::test]
async fn virtual_folders_are_never_capped() {
    let dav = setup().await;
    let router = dav.fixture.router();
    let ids = seed_untagged(&dav.fixture, THRESHOLD + 1, "folder", None);
    let folder = dav
        .fixture
        .app
        .create_virtual_folder(None, "big")
        .expect("dossier virtuel");
    dav.fixture
        .app
        .store
        .attach_files_to_folder(&ids, Some(folder.id))
        .expect("rattachement");

    let body = propfind_body(&router, "/dav/virtual%20folders/big/", &dav.token, "1").await;
    assert!(!body.contains("batch%20"), "{body}");
    assert!(body.contains("folder-00000.txt"), "{body}");
    assert!(body.contains("folder-02000.txt"), "{body}");
}
