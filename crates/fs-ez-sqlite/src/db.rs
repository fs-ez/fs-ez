//! Ouverture durcie de la base, pragmas et migrations versionnees.

use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

use fs_ez_fs::{FsError, PinnedDir};
use rusqlite::{Connection, OpenFlags};

use crate::SqliteError;

const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("migrations/001_schema.sql")),
    (
        2,
        include_str!("migrations/002_api_token_credential_generation.sql"),
    ),
    (3, include_str!("migrations/003_root_file.sql")),
    (4, include_str!("migrations/004_root_sentinel.sql")),
    (5, include_str!("migrations/005_tag_listing_index.sql")),
];

/// Base ouverte avec son parent epingle : le parent fige le dossier, pas les inodes `-wal`/`-shm` qu'un `unlink` par nom peut remplacer.
pub struct Opened {
    pub conn: Connection,
    pub parent: Option<PinnedDir>,
}

/// Ouvre ou cree la base, puis applique les migrations manquantes.
pub fn open(path: &Path) -> Result<Connection, SqliteError> {
    Ok(open_pinned(path)?.conn)
}

/// Ouvre la base depuis un parent epingle, chaque composant refuse un lien.
pub fn open_pinned(path: &Path) -> Result<Opened, SqliteError> {
    let (target, parent) = match path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        Some(parent_path) => {
            // Parent 0700 epingle : aucun ancetre symlink ne peut rediriger la creation.
            let parent =
                PinnedDir::open_or_create_absolute(parent_path, 0o700).map_err(fs_error)?;
            parent.set_mode(0o700).map_err(fs_error)?;
            let name = path.file_name().ok_or_else(|| {
                SqliteError::Io(io::Error::other("database path has no file name"))
            })?;
            (parent.child(name), Some(parent))
        }
        None => (path.to_path_buf(), None),
    };
    precreate(&target)?;
    let conn = Connection::open(&target)?;
    finish(&conn)?;
    Ok(Opened { conn, parent })
}

/// Ouvre en lecture seule une base existante et deja migree, aucune creation ni migration.
pub fn open_read_only(path: &Path) -> Result<Connection, SqliteError> {
    Ok(open_pinned_read_only(path)?.conn)
}

/// Lit `user_version` sans contrôle de compatibilité : `version` reste un diagnostic non bloquant.
pub fn read_schema_version(path: &Path) -> Result<Option<i64>, SqliteError> {
    match open_pinned_read_only_conn(path) {
        Ok(opened) => Ok(Some(schema_version(&opened.conn)?)),
        Err(SqliteError::DatabaseMissing(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Variante epinglee de `open_read_only`, jamais d'ecriture sur le fichier ni sur le dossier.
pub fn open_pinned_read_only(path: &Path) -> Result<Opened, SqliteError> {
    let opened = open_pinned_read_only_conn(path)?;
    check_schema_read_only(&opened.conn)?;
    Ok(opened)
}

/// Ouvre en lecture seule sans valider le schema, appelant responsable du controle.
fn open_pinned_read_only_conn(path: &Path) -> Result<Opened, SqliteError> {
    let (target, parent) = match path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        Some(parent_path) => {
            let parent = PinnedDir::open_absolute(parent_path).map_err(|error| match error {
                FsError::NotFound(_) => SqliteError::DatabaseMissing(path.display().to_string()),
                other => SqliteError::Io(io::Error::other(other.to_string())),
            })?;
            let name = path.file_name().ok_or_else(|| {
                SqliteError::Io(io::Error::other("database path has no file name"))
            })?;
            (parent.child(name), Some(parent))
        }
        None => (path.to_path_buf(), None),
    };
    require_regular_file(path, &target)?;
    let conn = Connection::open_with_flags(
        &target,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    configure_read_only(&conn)?;
    Ok(Opened { conn, parent })
}

fn fs_error(error: FsError) -> SqliteError {
    SqliteError::Io(io::Error::other(error.to_string()))
}

/// Base memoire pour les tests, memes pragmas et memes migrations.
pub fn open_in_memory() -> Result<Connection, SqliteError> {
    let conn = Connection::open_in_memory()?;
    finish(&conn)?;
    Ok(conn)
}

// Pragmas puis migrations, dans cet ordre pour toutes les ouvertures.
fn finish(conn: &Connection) -> Result<(), SqliteError> {
    configure(conn)?;
    migrate(conn)
}

/// Compare `user_version` au dernier schema connu, sans jamais migrer.
pub fn check_schema_read_only(conn: &Connection) -> Result<(), SqliteError> {
    let latest = latest_version();
    let current = schema_version(conn)?;
    if current == 0 {
        return Err(SqliteError::DatabaseNotInitialized);
    }
    if current < latest {
        return Err(SqliteError::MigrationRequired(current, latest));
    }
    if current > latest {
        return Err(SqliteError::SchemaVersion(current, latest));
    }
    Ok(())
}

fn latest_version() -> i64 {
    MIGRATIONS.last().map_or(0, |(version, _)| *version)
}

/// Lit `PRAGMA user_version`, c'est-a-dire la version du schema applique.
pub fn schema_version(conn: &Connection) -> Result<i64, SqliteError> {
    Ok(conn.query_row("PRAGMA user_version", [], |row| row.get(0))?)
}

// Pre-creation en 0600 avec O_NOFOLLOW, un symlink a cet emplacement echoue au lieu d'ecrire a travers.
fn precreate(path: &Path) -> Result<(), SqliteError> {
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW);
    match options.open(path) {
        Ok(_) => Ok(()),
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
            Err(SqliteError::Io(io::Error::other(format!(
                "refusing symlink database path: {}",
                path.display()
            ))))
        }
        Err(error) => Err(SqliteError::Io(error)),
    }
}

// Lecture seule : un fichier absent n'est jamais cree, un lien ou un dossier est refuse.
fn require_regular_file(display: &Path, target: &Path) -> Result<(), SqliteError> {
    match fs::symlink_metadata(target) {
        Ok(meta) if meta.file_type().is_file() => Ok(()),
        Ok(_) => Err(SqliteError::Io(io::Error::other(format!(
            "not a regular database file: {}",
            display.display()
        )))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(SqliteError::DatabaseMissing(display.display().to_string()))
        }
        Err(error) => Err(SqliteError::Io(error)),
    }
}

fn configure(conn: &Connection) -> Result<(), SqliteError> {
    // En memoire WAL n'a pas de sens, SQLite conserve alors le mode `memory`.
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    // Cache et mmap bornes : la base tient en page cache sans dependre du disque.
    conn.pragma_update(None, "cache_size", -131_072)?;
    conn.pragma_update(None, "mmap_size", 536_870_912i64)?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.busy_timeout(Duration::from_secs(5))?;
    Ok(())
}

fn configure_read_only(conn: &Connection) -> Result<(), SqliteError> {
    conn.pragma_update(None, "foreign_keys", true)?;
    conn.pragma_update(None, "cache_size", -131_072)?;
    conn.pragma_update(None, "mmap_size", 536_870_912i64)?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.busy_timeout(Duration::from_secs(5))?;
    Ok(())
}

fn migrate(conn: &Connection) -> Result<(), SqliteError> {
    let latest = latest_version();
    let current = schema_version(conn)?;
    if current > latest {
        return Err(SqliteError::SchemaVersion(current, latest));
    }
    if current == latest {
        return Ok(());
    }
    conn.execute_batch("BEGIN IMMEDIATE")?;
    match apply_migrations(conn, latest) {
        Ok(()) => {
            conn.execute_batch("COMMIT")?;
            Ok(())
        }
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(error)
        }
    }
}

// BEGIN IMMEDIATE peut attendre un autre processus, relire user_version sous verrou evite de rejouer une migration.
fn apply_migrations(conn: &Connection, latest: i64) -> Result<(), SqliteError> {
    let current = schema_version(conn)?;
    if current > latest {
        return Err(SqliteError::SchemaVersion(current, latest));
    }
    for (version, sql) in MIGRATIONS.iter().filter(|(version, _)| *version > current) {
        conn.execute_batch(sql)
            .map_err(|error| SqliteError::Migration(*version, error.to_string()))?;
        conn.pragma_update(None, "user_version", *version)
            .map_err(|error| SqliteError::Migration(*version, error.to_string()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
