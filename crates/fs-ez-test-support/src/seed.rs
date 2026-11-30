//! Lignes de bibliothèque synthétiques, partagées par les tests unitaires et d'intégration.

use std::path::PathBuf;

use fs_ez_core::{FileId, FileKind, NewFile, TagId};
use fs_ez_store::Store;
use time::OffsetDateTime;

/// Insère `count` fichiers plats, nommés `{prefix}-{index:0width$}.txt`, tagués si demandé.
pub fn files(
    store: &dyn Store,
    dir: &str,
    prefix: &str,
    width: usize,
    count: usize,
    tag: Option<TagId>,
) -> Vec<FileId> {
    let now = OffsetDateTime::now_utc();
    let files: Vec<NewFile> = (0..count)
        .map(|index| {
            let name = format!("{prefix}-{index:0width$}.txt");
            let path = format!("{dir}/{name}");
            NewFile {
                path: PathBuf::from(&path),
                path_display: path,
                name,
                dir: dir.to_string(),
                size: 1,
                mtime: now,
                kind: FileKind::File,
                fingerprint: None,
            }
        })
        .collect();
    let ids = store.insert_files_batch(&files).expect("seed files");
    if let Some(tag) = tag {
        store
            .add_tags_batch(&ids, &[tag], true, now)
            .expect("seed tags");
    }
    ids
}
