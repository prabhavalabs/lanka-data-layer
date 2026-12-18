//! `lanka archive snapshot --to-dir` and `restore-snapshot --from-dir` (T7b)
//! at the command line, without a database: the options parse without a
//! GitHub repository, a non-empty `--to-dir` is refused before any
//! connection, and without either a repository or a directory the command
//! says what is missing. No password is ever echoed.

use std::process::Command;

fn lanka(args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_lanka"));
    cmd.args(args)
        .env("DATABASE_URL", "postgres://u:SECRETLIVE@127.0.0.1:1/lanka")
        .env_remove("LANKA_ARCHIVE_PRIVATE_REPO")
        .env_remove("LANKA_ARCHIVE_SNAPSHOT_DATABASE_URL")
        .env_remove("PGHOSTADDR")
        .env_remove("PGSERVICE");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run lanka");
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

fn scratch(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("lanka-snapdir-cli-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("scratch");
    d
}

#[test]
fn to_dir_refuses_a_non_empty_directory_before_connecting() {
    let d = scratch("busy");
    std::fs::write(d.join("keep.txt"), b"mine").expect("keep");
    let (ok, out) = lanka(
        &["archive", "snapshot", "--to-dir", d.to_str().expect("utf8")],
        &[],
    );
    assert!(!ok, "{out}");
    assert!(out.contains("is not empty"), "{out}");
    assert!(!out.contains("SECRETLIVE"), "{out}");
    assert_eq!(std::fs::read(d.join("keep.txt")).expect("keep"), b"mine");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn from_dir_needs_no_repository_and_keeps_the_target_guards() {
    let d = scratch("from");
    // parsed without --github-repo; the PGHOSTADDR guard still comes first
    let (ok, out) = lanka(
        &[
            "archive",
            "restore-snapshot",
            "--from-dir",
            d.to_str().expect("utf8"),
            "--db-url",
            "postgres://u:SECRETPW@not-live.invalid:5432/lanka_restore",
        ],
        &[("PGHOSTADDR", "127.0.0.1")],
    );
    assert!(!ok, "{out}");
    assert!(
        out.contains("refusing to restore while PGHOSTADDR is set"),
        "{out}"
    );
    assert!(
        !out.contains("SECRETPW") && !out.contains("SECRETLIVE"),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn without_a_repository_or_a_directory_the_command_says_which() {
    let (ok, out) = lanka(
        &[
            "archive",
            "restore-snapshot",
            "--db-url",
            "postgres://u:SECRETPW@not-live.invalid:5432/lanka_restore",
        ],
        &[],
    );
    assert!(!ok, "{out}");
    assert!(out.contains("or pass --from-dir"), "{out}");
    let (ok, out) = lanka(&["archive", "snapshot"], &[]);
    assert!(!ok, "{out}");
    assert!(out.contains("or pass --to-dir"), "{out}");
    assert!(
        !out.contains("SECRETPW") && !out.contains("SECRETLIVE"),
        "{out}"
    );
}
