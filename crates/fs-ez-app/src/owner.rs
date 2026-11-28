//! Application de PUID/PGID aux chemins réels sous la racine puis bascule du processus.

use std::fs;
use std::os::unix::fs::{MetadataExt, lchown};
use std::path::{Path, PathBuf};

use fs_ez_core::FileKind;
use fs_ez_fs::PinnedDir;
use nix::unistd::{Gid, Uid, getgid, getuid, setgid, setgroups, setuid};

use crate::app::App;
use crate::config::{FileOwner, file_owner};
use crate::error::{AppError, io_error};

/// Profondeur maximale du walk : borne les descripteurs ouverts par niveau, jamais de cycle.
const MAX_WALK_DEPTH: usize = 512;
/// Entrées traitées entre deux lignes de progression du chown récursif.
const CHOWN_PROGRESS_STEP: u64 = 100_000;
/// Entrées d'état dont le propriétaire conditionne SQLite, le backup et le verrou.
const STATE_ENTRIES: [&str; 6] = [
    "fs-ez.db",
    "fs-ez.db-wal",
    "fs-ez.db-shm",
    "fs-ez.lock",
    "backup",
    "tmp",
];

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct OwnerReport {
    pub applied: u64,
    pub skipped: u64,
    pub failed: u64,
    /// Racines et entrées d'état déjà correctes : le walk récursif n'a pas tourné.
    pub skipped_scan: bool,
}

impl App {
    /// Chown PUID:PGID récursif sous la racine et dans le dossier d'état, walk toujours forcé.
    pub fn apply_owner_layout(&self) -> Result<OwnerReport, AppError> {
        self.owner_layout(false)
    }

    /// `serve` : walk sauté quand racines et entrées d'état sont déjà au bon propriétaire.
    /// Limite assumée : un fichier déposé par SMB/NFS avec un autre uid sous une racine correcte n'est chowné qu'au prochain walk forcé (`init`).
    pub fn ensure_owner_layout(&self) -> Result<OwnerReport, AppError> {
        self.owner_layout(true)
    }

    fn owner_layout(&self, skip_when_clean: bool) -> Result<OwnerReport, AppError> {
        let owner = file_owner(&self.root)?;
        let mut report = OwnerReport::default();
        if !can_apply(owner) {
            tracing::debug!(uid = owner.uid, gid = owner.gid, "chown ignoré: privilèges");
            return Ok(report);
        }
        let root_path = self.root.path().to_path_buf();
        // Inodes épinglés avant tout chown : un swap de chemin ne redirige plus le walk.
        let root = PinnedDir::open(&root_path)?;
        let state = self.root.pinned_state_dir()?;
        if skip_when_clean && self.owner_layout_clean(owner)? {
            report.skipped_scan = true;
            tracing::info!(
                uid = owner.uid,
                gid = owner.gid,
                "owner layout: roots already owned by PUID:PGID, recursive chown skipped"
            );
            return Ok(report);
        }
        tracing::info!(
            uid = owner.uid,
            gid = owner.gid,
            "owner layout: recursive chown starting, this may take a long time"
        );
        chown_tree(&root, owner, &mut report);
        for extra in self.owner_layout_extra_roots()? {
            match PinnedDir::open(&extra) {
                Ok(dir) => chown_tree(&dir, owner, &mut report),
                Err(error) => tracing::warn!(
                    path = %extra.display(),
                    %error,
                    "owner layout: extra root open failed"
                ),
            }
        }
        if state_owner_target(&root_path, &state)? {
            chown_tree(&state, owner, &mut report);
        }
        Ok(report)
    }

    /// Pré-contrôle borné : racines, dossier d'état et entrées d'état immédiates, aucun walk.
    fn owner_layout_clean(&self, owner: FileOwner) -> Result<bool, AppError> {
        Ok(self
            .owner_layout_targets()?
            .iter()
            .all(|path| owner_matches(path, owner)))
    }

    /// Cibles du pré-contrôle, dans l'ordre racine, files, inbox, état.
    fn owner_layout_targets(&self) -> Result<Vec<PathBuf>, AppError> {
        let state = self.root.state_dir();
        let mut targets = vec![
            self.root.path().to_path_buf(),
            self.files_path()?,
            self.inbox_path()?,
            state.clone(),
        ];
        targets.extend(STATE_ENTRIES.iter().map(|name| state.join(name)));
        Ok(targets)
    }

    /// Racines `files`/`inbox` hors du root, que le walk du root ne couvre pas.
    fn owner_layout_extra_roots(&self) -> Result<Vec<PathBuf>, AppError> {
        let mut extras: Vec<PathBuf> = Vec::new();
        for path in [self.files_path()?, self.inbox_path()?] {
            if self.root.contains(&path) || !path.is_dir() || extras.contains(&path) {
                continue;
            }
            extras.push(path);
        }
        Ok(extras)
    }

    /// Bascule irréversible vers PUID:PGID, root uniquement.
    pub fn drop_privileges(&self) -> Result<Option<FileOwner>, AppError> {
        let owner = file_owner(&self.root)?;
        let uid = getuid();
        let gid = getgid();
        if uid != Uid::from_raw(0) {
            if uid.as_raw() != owner.uid || gid.as_raw() != owner.gid {
                tracing::warn!(
                    uid = uid.as_raw(),
                    gid = gid.as_raw(),
                    puid = owner.uid,
                    pgid = owner.gid,
                    "PUID/PGID ignorés: processus non-root"
                );
            }
            return Ok(None);
        }
        if owner.uid == 0 && owner.gid == 0 {
            return Ok(None);
        }
        // Groupes supplémentaires vidés comme s6-setuidgid, puis gid avant uid.
        let target_gid = Gid::from_raw(owner.gid);
        setgroups(&[target_gid]).map_err(|error| privilege_error("setgroups", error))?;
        setgid(target_gid).map_err(|error| privilege_error("setgid", error))?;
        setuid(Uid::from_raw(owner.uid)).map_err(|error| privilege_error("setuid", error))?;
        let dropped_uid = getuid();
        let dropped_gid = getgid();
        if dropped_uid.as_raw() != owner.uid || dropped_gid.as_raw() != owner.gid {
            return Err(AppError::Invalid(format!(
                "PUID/PGID non appliqués: {}:{}",
                dropped_uid.as_raw(),
                dropped_gid.as_raw()
            )));
        }
        Ok(Some(owner))
    }

    /// Chown du fichier créé par fs-ez, par exemple un upload déplacé dans le dossier files.
    pub fn apply_owner_path(&self, path: &Path) -> Result<(), AppError> {
        let owner = file_owner(&self.root)?;
        if !can_apply(owner) {
            return Ok(());
        }
        // Déjà au bon propriétaire : éviter un lchown par fichier sur les gros scans.
        let meta = fs::symlink_metadata(path).map_err(|error| io_error(path, error))?;
        if meta.uid() == owner.uid && meta.gid() == owner.gid {
            return Ok(());
        }
        lchown(path, Some(owner.uid), Some(owner.gid)).map_err(|error| io_error(path, error))
    }
}

/// Non-root : seulement si PUID/PGID correspondent déjà à l'identité du processus.
fn can_apply(owner: FileOwner) -> bool {
    let Ok(meta) = fs::metadata("/proc/self") else {
        return false;
    };
    meta.uid() == 0 || (meta.uid() == owner.uid && meta.gid() == owner.gid)
}

/// Chemin absent = rien à chowner, toute autre erreur force le walk complet.
fn owner_matches(path: &Path, owner: FileOwner) -> bool {
    match fs::symlink_metadata(path) {
        Ok(meta) => meta.uid() == owner.uid && meta.gid() == owner.gid,
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// État hors root, décidé sur l'inode épinglé, jamais sur un chemin re-résolu.
fn state_owner_target(root: &Path, state: &PinnedDir) -> Result<bool, AppError> {
    let state = state.real_path()?;
    Ok(!state.starts_with(root))
}

fn chown_tree(root: &PinnedDir, owner: FileOwner, report: &mut OwnerReport) {
    match root.owner() {
        Ok(current) if current == (owner.uid, owner.gid) => {
            report.skipped = report.skipped.saturating_add(1);
            note_progress(report);
        }
        _ => apply_dir(root, owner, report),
    }
    walk(root, owner, report, 0);
}

/// Avancement tous les `CHOWN_PROGRESS_STEP` : un walk de millions d'entrées ne reste plus muet.
fn note_progress(report: &OwnerReport) {
    let scanned = report
        .applied
        .saturating_add(report.skipped)
        .saturating_add(report.failed);
    if scanned > 0 && scanned.is_multiple_of(CHOWN_PROGRESS_STEP) {
        tracing::info!(
            scanned,
            applied = report.applied,
            skipped = report.skipped,
            failed = report.failed,
            "owner layout: recursive chown progress"
        );
    }
}

/// Walk fd-relatif : chaque descente ouvre un enfant du descripteur et vérifie `(dev, ino)`.
fn walk(dir: &PinnedDir, owner: FileOwner, report: &mut OwnerReport, depth: usize) {
    if depth > MAX_WALK_DEPTH {
        report.failed = report.failed.saturating_add(1);
        tracing::warn!(depth, "chown walk depth limit reached");
        return;
    }
    let entries = match dir.read_dir() {
        Ok(entries) => entries,
        Err(error) => {
            report.failed = report.failed.saturating_add(1);
            tracing::warn!(dir = %dir.path().display(), %error, "chown read_dir failed");
            return;
        }
    };
    for entry in entries {
        if matches!(entry.kind, FileKind::Directory) {
            match dir.open_child_dir_checked(&entry.name, entry.dev, entry.ino) {
                Ok(child) => {
                    if (entry.uid, entry.gid) == (owner.uid, owner.gid) {
                        report.skipped = report.skipped.saturating_add(1);
                        note_progress(report);
                    } else {
                        apply_dir(&child, owner, report);
                    }
                    walk(&child, owner, report, depth + 1);
                }
                Err(error) => {
                    report.failed = report.failed.saturating_add(1);
                    tracing::warn!(%error, "chown descend refused");
                }
            }
            continue;
        }
        // Déjà au bon propriétaire : lchown évité, seule une écriture de métadonnées en moins.
        if (entry.uid, entry.gid) == (owner.uid, owner.gid) {
            report.skipped = report.skipped.saturating_add(1);
            note_progress(report);
            continue;
        }
        // Lien ou fichier : lchown relatif au descripteur, jamais la cible du lien.
        match dir.chown_child(&entry.name, owner.uid, owner.gid) {
            Ok(()) => {
                report.applied = report.applied.saturating_add(1);
                note_progress(report);
            }
            Err(error) => {
                report.failed = report.failed.saturating_add(1);
                note_progress(report);
                tracing::warn!(%error, "chown failed");
            }
        }
    }
}

fn apply_dir(dir: &PinnedDir, owner: FileOwner, report: &mut OwnerReport) {
    match dir.chown(owner.uid, owner.gid) {
        Ok(()) => {
            report.applied = report.applied.saturating_add(1);
            note_progress(report);
        }
        Err(error) => {
            report.failed = report.failed.saturating_add(1);
            note_progress(report);
            tracing::warn!(dir = %dir.path().display(), %error, "chown failed");
        }
    }
}

fn privilege_error(step: &str, error: nix::errno::Errno) -> AppError {
    AppError::Invalid(format!("{step}: {error}"))
}

#[cfg(test)]
mod tests;
