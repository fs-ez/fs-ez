use super::*;

#[test]
fn second_writer_is_refused_while_lock_is_held() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let state = dir.path().join("config");
    let first = WriterLock::acquire(&state)?;
    let error = WriterLock::acquire(&state).expect_err("second verrou accepte");
    assert!(matches!(error, LockError::Busy(_)), "{error}");
    drop(first);
    WriterLock::acquire(&state)?;
    Ok(())
}

#[test]
fn lock_file_persists_after_release() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let state = dir.path().join("config");
    let first = WriterLock::acquire(&state)?;
    assert!(state.join(LOCK_FILE).is_file());
    drop(first);
    assert!(state.join(LOCK_FILE).is_file(), "verrou supprime au Drop");
    WriterLock::acquire(&state)?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn lock_creates_private_state_dir() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir()?;
    let state = dir.path().join("config");
    let _lock = WriterLock::acquire(&state)?;
    let mode = std::fs::metadata(&state)?.permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    Ok(())
}

#[cfg(unix)]
#[test]
fn symlink_state_dir_is_refused_without_creating_lock() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir()?;
    let target = dir.path().join("target");
    std::fs::create_dir(&target)?;
    let link = dir.path().join("config");
    symlink(&target, &link)?;
    let error = WriterLock::acquire(&link).expect_err("lien accepte");
    assert!(matches!(error, LockError::State(_)), "{error}");
    assert!(!target.join(LOCK_FILE).exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn lock_file_is_private() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir()?;
    let state = dir.path().join("config");
    let _lock = WriterLock::acquire(&state)?;
    let mode = std::fs::metadata(state.join(LOCK_FILE))?
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    Ok(())
}
