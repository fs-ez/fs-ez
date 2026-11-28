//! Verrou exclusif inter-processus des ecrivains de la base.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};

use crate::error::FsError;
use crate::pinned::PinnedDir;

/// Nom fixe sous le dossier d'etat, partage par `serve` et tous les CLI d'ecriture.
pub const LOCK_FILE: &str = "fs-ez.lock";

#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error(
        "serveur actif ou autre ecrivain fs-ez ({0}), utilisez l'interface web/API ou arretez le conteneur"
    )]
    Busy(String),
    #[error("state dir: {0}")]
    State(String),
    #[error("io: {0}")]
    Io(#[from] io::Error),
}

/// Verrou exclusif tenu jusqu'au Drop, le noyau le libere aussi apres un arret brutal.
#[derive(Debug)]
pub struct WriterLock {
    _flock: Flock<File>,
}

impl WriterLock {
    /// Prend `LOCK_EX|LOCK_NB` avant toute ouverture SQLite, sans jamais bloquer ni creer la base.
    pub fn acquire(state_dir: &Path) -> Result<Self, LockError> {
        let dir = PinnedDir::open_or_create_absolute(state_dir, 0o700)
            .map_err(|error: FsError| LockError::State(error.to_string()))?;
        dir.set_mode(0o700)
            .map_err(|error: FsError| LockError::State(error.to_string()))?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(dir.child(std::ffi::OsStr::new(LOCK_FILE)))?;
        let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            Ok(flock) => Ok(Self { _flock: flock }),
            Err((_, errno)) if errno == Errno::EWOULDBLOCK || errno == Errno::EAGAIN => {
                Err(LockError::Busy(LOCK_FILE.to_string()))
            }
            Err((_, errno)) => Err(LockError::Io(io::Error::from_raw_os_error(errno as i32))),
        }
    }
}

#[cfg(test)]
mod tests;
