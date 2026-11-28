//! Construction du contexte CLI : root, base SQLite et `App`.

use std::path::PathBuf;
use std::sync::Arc;

use fs_ez_app::{App, FileConfig, first_some, load_file_config};
use fs_ez_cli::context::CliContext;
use fs_ez_cli::{Access, CliError, GlobalOptions};
use fs_ez_fingerprint::Blake3Fingerprinter;
use fs_ez_fs::{LockError, Root, SystemFs, WriterLock};
use fs_ez_sqlite::SqliteStore;
use fs_ez_store::Store;

pub fn build(globals: &GlobalOptions, access: Access) -> Result<CliContext, CliError> {
    let root =
        Root::discover(globals.root.as_deref()).map_err(|error| CliError::Io(error.to_string()))?;
    let config = load_file_config(&root)?;
    let db_path = resolve_db(globals, &config, &root);
    let writer_lock = match access {
        Access::ReadOnly => None,
        Access::Write => {
            // Verrou pris avant SQLite : deux ecrivains ne peuvent pas ouvrir la base en meme temps.
            let lock = WriterLock::acquire(&root.state_dir()).map_err(lock_error)?;
            Some(Arc::new(lock))
        }
    };
    let store = match access {
        Access::ReadOnly => SqliteStore::open_read_only(&db_path),
        Access::Write => SqliteStore::open(&db_path),
    }
    .map_err(|error| CliError::Io(error.to_string()))?;
    let app = App::new(
        Arc::new(store) as Arc<dyn Store>,
        Arc::new(SystemFs),
        Arc::new(Blake3Fingerprinter::default()),
        root,
    )
    .with_db_path(db_path.clone());
    Ok(CliContext {
        app,
        globals: globals.clone(),
        db_path,
        writer_lock,
    })
}

fn lock_error(error: LockError) -> CliError {
    match error {
        LockError::Busy(message) => CliError::Locked(message),
        other => CliError::Io(other.to_string()),
    }
}

/// Version du binaire et schema eventuel : aucune base requise, aucun fichier cree, aucun verrou.
pub fn version(globals: &GlobalOptions) -> Result<(String, Option<i64>), CliError> {
    let root =
        Root::discover(globals.root.as_deref()).map_err(|error| CliError::Io(error.to_string()))?;
    let config = load_file_config(&root)?;
    let db_path = resolve_db(globals, &config, &root);
    let schema = SqliteStore::read_schema_version(&db_path)
        .map_err(|error| CliError::Io(error.to_string()))?;
    Ok((env!("CARGO_PKG_VERSION").to_string(), schema))
}

/// Priorité flags CLI > `fs-ez.toml` > défaut du root.
fn resolve_db(globals: &GlobalOptions, config: &FileConfig, root: &Root) -> PathBuf {
    first_some([globals.db.clone(), config.db.clone()], || {
        root.default_db()
    })
}
