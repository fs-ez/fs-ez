//! Codes de sortie du binaire `fs-ez`.

use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

fn shell(root: &TempDir, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fs-ez"))
        .env_remove("FS_EZ_CONFIG")
        .arg("--root")
        .arg(root.path())
        .args(args)
        .output()
        .expect("exécution")
}

#[test]
fn version_and_init_succeed() {
    let root = TempDir::new().expect("tempdir");
    let init = shell(&root, &["--json", "init"]);
    assert!(init.status.success());
    let value: serde_json::Value = serde_json::from_slice(&init.stdout).expect("JSON valide");
    assert_eq!(value["schema"], serde_json::Value::from(1));

    let version = shell(&root, &["version"]);
    assert!(version.status.success());
    assert!(String::from_utf8_lossy(&version.stdout).contains("fs-ez"));
}

#[test]
fn version_without_database_succeeds_without_creating_files() {
    let root = TempDir::new().expect("tempdir");
    let version = shell(&root, &["version"]);
    assert!(version.status.success());
    let stdout = String::from_utf8_lossy(&version.stdout);
    assert!(stdout.contains("fs-ez"), "{stdout}");
    assert!(stdout.contains("schema none"), "{stdout}");
    assert!(!root.path().join("config").exists());

    let json = shell(&root, &["--json", "version"]);
    assert!(json.status.success());
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).expect("JSON valide");
    assert_eq!(value["schema_version"], serde_json::Value::Null);
    assert!(!root.path().join("config").exists());

    let help = shell(&root, &["--help"]);
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("usage:"));
    assert!(!root.path().join("config").exists());
}

#[test]
fn version_reports_schema_once_database_exists() {
    let root = TempDir::new().expect("tempdir");
    assert!(shell(&root, &["init"]).status.success());
    let version = shell(&root, &["--json", "version"]);
    assert!(version.status.success());
    let value: serde_json::Value = serde_json::from_slice(&version.stdout).expect("JSON valide");
    assert_eq!(value["schema_version"], serde_json::Value::from(2));
}

const READ_COMMANDS: &[&[&str]] = &[
    &["status"],
    &["version"],
    &["files"],
    &["tags"],
    &["config", "list"],
    &["config", "get", "ui.recent_days"],
    &["token", "list"],
    &["group", "list"],
    &["view", "list"],
    &["view", "run", "Rust"],
    &["view-group", "list"],
];

#[test]
fn every_read_command_keeps_wal_inodes_and_writer_usable() {
    let root = TempDir::new().expect("tempdir");
    assert!(shell(&root, &["init"]).status.success());
    assert!(
        shell(&root, &["view", "add", "Rust", "--query", "rust"])
            .status
            .success()
    );

    let dir = root.path().join("config");
    let db = dir.join("fs-ez.db");
    let writer = fs_ez_sqlite::db::open(&db).expect("écrivain");
    let lock = fs_ez_fs::WriterLock::acquire(&dir).expect("verrou écrivain");

    writer
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .expect("checkpoint");
    exercise_readers(&root, &dir, &writer, "wal vide");

    writer
        .execute(
            "INSERT INTO setting(key, value) VALUES ('test.flag', '1')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [],
        )
        .expect("écriture WAL");
    exercise_readers(&root, &dir, &writer, "wal non vide");

    let mode: String = writer
        .pragma_update_and_check(None, "journal_mode", "DELETE", |row| row.get(0))
        .expect("mode DELETE");
    assert_eq!(mode.to_ascii_lowercase(), "delete");
    exercise_readers(&root, &dir, &writer, "journal DELETE");

    drop(lock);
    drop(writer);
}

fn exercise_readers(root: &TempDir, dir: &Path, writer: &rusqlite::Connection, label: &str) {
    for args in READ_COMMANDS {
        let before = wal_identity(dir);
        let output = shell(root, args);
        assert!(
            output.status.success(),
            "{label} {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let after = wal_identity(dir);
        assert_eq!(before, after, "{label} {args:?}: inode -wal/-shm remplacé");
        if label == "journal DELETE" {
            assert!(
                !dir.join("fs-ez.db-wal").exists() && !dir.join("fs-ez.db-shm").exists(),
                "{label} {args:?}: fichier WAL recréé"
            );
        }
    }
    writer
        .execute(
            "INSERT INTO setting(key, value) VALUES ('test.after', '1')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [],
        )
        .expect("écrivain toujours utilisable");
    let count: i64 = writer
        .query_row(
            "SELECT COUNT(*) FROM setting WHERE key = 'test.after'",
            [],
            |row| row.get(0),
        )
        .expect("lecture écrivain");
    assert_eq!(count, 1);
}

#[test]
fn read_status_does_not_restore_missing_settings() {
    let root = TempDir::new().expect("tempdir");
    assert!(shell(&root, &["init"]).status.success());
    let dir = root.path().join("config");
    let db = dir.join("fs-ez.db");
    let writer = fs_ez_sqlite::db::open(&db).expect("écrivain");
    writer
        .execute("DELETE FROM setting", [])
        .expect("suppression");
    let status = shell(&root, &["status"]);
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let count: i64 = writer
        .query_row("SELECT COUNT(*) FROM setting", [], |row| row.get(0))
        .expect("comptage");
    assert_eq!(count, 0, "une lecture a réinséré les réglages par défaut");
}

#[test]
fn read_commands_do_not_create_writer_lock() {
    let root = TempDir::new().expect("tempdir");
    assert!(shell(&root, &["init"]).status.success());
    assert!(
        shell(&root, &["view", "add", "Rust", "--query", "rust"])
            .status
            .success()
    );
    let lock = root.path().join("config").join("fs-ez.lock");
    std::fs::remove_file(&lock).expect("suppression verrou");
    for args in READ_COMMANDS {
        assert!(
            shell(&root, args).status.success(),
            "{args:?} en lecture échoue"
        );
        assert!(!lock.exists(), "{args:?} a créé fs-ez.lock");
    }
}

#[test]
fn read_commands_never_create_state_dir_without_database() {
    let root = TempDir::new().expect("tempdir");
    for args in READ_COMMANDS {
        if args.len() == 1 && args[0] == "version" {
            continue;
        }
        let output = shell(&root, args);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{args:?} a accepté une base absente"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("database not found"), "{args:?}: {stderr}");
        assert!(
            !root.path().join("config").exists(),
            "{args:?} a créé le dossier d'état"
        );
    }
}

#[test]
fn read_only_cli_keeps_wal_inodes_while_writer_open() {
    let root = TempDir::new().expect("tempdir");
    let init = shell(&root, &["init"]);
    assert!(init.status.success());

    let dir = root.path().join("config");
    let db = dir.join("fs-ez.db");
    let writer = fs_ez_sqlite::db::open(&db).expect("écrivain");
    writer
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .expect("checkpoint");
    let before = wal_identity(&dir);
    let status = shell(&root, &["status"]);
    assert!(status.status.success());
    let after = wal_identity(&dir);
    assert_eq!(before, after, "lecture CLI a remplacé les inodes WAL");
    writer
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .expect("écrivain toujours utilisable");
}

fn wal_identity(dir: &Path) -> Option<(u64, u64, u64, u64)> {
    let wal = std::fs::metadata(dir.join("fs-ez.db-wal")).ok()?;
    let shm = std::fs::metadata(dir.join("fs-ez.db-shm")).ok()?;
    Some((wal.ino(), wal.len(), shm.ino(), shm.len()))
}

#[test]
fn write_commands_refuse_while_server_lock_is_held() {
    let root = TempDir::new().expect("tempdir");
    let init = shell(&root, &["init"]);
    assert!(init.status.success());
    let lock = fs_ez_fs::WriterLock::acquire(&root.path().join("config")).expect("verrou");

    let read = shell(&root, &["status"]);
    assert!(read.status.success(), "lecture bloquee par le verrou");

    let write = shell(&root, &["init"]);
    assert_eq!(write.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&write.stderr);
    assert!(stderr.contains("fs-ez.lock"), "{stderr}");

    drop(lock);
    let again = shell(&root, &["init"]);
    assert!(again.status.success());
}

#[test]
fn server_lock_readers_and_integrity() {
    let root = TempDir::new().expect("tempdir");
    assert!(shell(&root, &["init"]).status.success());
    assert!(
        shell(&root, &["view", "add", "Rust", "--query", "rust"])
            .status
            .success()
    );

    let port = free_port();
    let mut server = Command::new(env!("CARGO_BIN_EXE_fs-ez"))
        .env_remove("FS_EZ_CONFIG")
        .env("HOST", "127.0.0.1")
        .env("PORT", port.to_string())
        .env("PUID", "0")
        .env("PGID", "0")
        .arg("--root")
        .arg(root.path())
        .arg("serve")
        .stdout(Stdio::null())
        .spawn()
        .expect("serve");
    wait_listening(port, &mut server);
    assert_eq!(http_status(port, "/health"), "200");

    let dir = root.path().join("config");
    let db = dir.join("fs-ez.db");
    let writer = fs_ez_sqlite::db::open(&db).expect("écrivain de charge");
    for step in 0..10 {
        writer
            .execute(
                "INSERT INTO setting(key, value) VALUES ('test.load', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [step.to_string()],
            )
            .expect("écriture de charge");
        let before = wal_identity(&dir);
        for args in READ_COMMANDS {
            let output = shell(&root, args);
            assert!(
                output.status.success(),
                "serve actif {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        assert_eq!(before, wal_identity(&dir), "inode WAL remplacé sous charge");
    }

    let blocked = shell(&root, &["init"]);
    assert_eq!(blocked.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&blocked.stderr).contains("fs-ez.lock"),
        "écriture acceptée malgré le verrou serveur"
    );

    server.kill().expect("arrêt brutal");
    server.wait().expect("attente serveur");
    assert!(
        shell(&root, &["init"]).status.success(),
        "verrou non libéré après arrêt brutal"
    );
    let integrity: String = writer
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity_check");
    assert_eq!(integrity, "ok");
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("port libre");
    listener.local_addr().expect("adresse").port()
}

fn http_status(port: u16, path: &str) -> String {
    use std::io::{Read, Write};

    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connexion HTTP");
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
    )
    .expect("requête HTTP");
    let mut response = String::new();
    stream.read_to_string(&mut response).expect("réponse HTTP");
    response
        .split_whitespace()
        .nth(1)
        .unwrap_or("aucun statut")
        .to_string()
}

fn wait_listening(port: u16, server: &mut std::process::Child) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Ok(Some(status)) = server.try_wait() {
            panic!("serve arrêté prématurément: {status}");
        }
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("serve n'écoute pas sur le port {port}");
}

#[test]
fn invalid_usage_and_unknown_tag_exit_one() {
    let root = TempDir::new().expect("tempdir");
    let usage = shell(&root, &["tag", "sans-tags"]);
    assert_eq!(usage.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&usage.stderr).contains("usage"));

    let unknown = shell(&root, &["rename", "inconnu", "autre"]);
    assert_eq!(unknown.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("not found"));
}

#[test]
fn no_argument_and_unknown_command_show_usage() {
    let root = TempDir::new().expect("tempdir");
    let empty = Command::new(env!("CARGO_BIN_EXE_fs-ez"))
        .output()
        .expect("exécution");
    assert_eq!(empty.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&empty.stderr).contains("usage:"));

    let unknown = shell(&root, &["commande-inconnue"]);
    assert_eq!(unknown.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&unknown.stderr);
    assert!(stderr.contains("unknown command 'commande-inconnue'"));
    assert!(stderr.contains("usage:"));
}

#[test]
fn stderr_neutralizes_terminal_escape_sequences() {
    let root = TempDir::new().expect("tempdir");
    let unknown = shell(&root, &["commande-\u{1b}[2J"]);
    assert_eq!(unknown.status.code(), Some(1));
    assert!(
        !unknown.stderr.contains(&0x1b),
        "ESC brut dans stderr : {:?}",
        String::from_utf8_lossy(&unknown.stderr)
    );
    assert!(
        String::from_utf8_lossy(&unknown.stderr).contains("commande-?[2J"),
        "{:?}",
        String::from_utf8_lossy(&unknown.stderr)
    );

    let sort = shell(&root, &["files", "--sort=id\u{1b}[2J"]);
    assert_eq!(sort.status.code(), Some(1));
    assert!(!sort.stderr.contains(&0x1b));
    assert!(String::from_utf8_lossy(&sort.stderr).contains("id?[2J"));

    let normal = shell(&root, &["commande-inconnue"]);
    assert!(
        String::from_utf8_lossy(&normal.stderr).contains("unknown command 'commande-inconnue'")
    );
}
