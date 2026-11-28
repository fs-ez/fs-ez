//! Contexte d'exécution CLI, sans dépendance d'infrastructure.

use std::path::PathBuf;
use std::sync::Arc;

use fs_ez_app::App;
use fs_ez_fs::WriterLock;

use crate::globals::GlobalOptions;

#[derive(Clone)]
pub struct CliContext {
    pub app: App,
    pub globals: GlobalOptions,
    pub db_path: PathBuf,
    /// Verrou inter-processus d'ecriture, tenu tant que le contexte vit.
    pub writer_lock: Option<Arc<WriterLock>>,
}
