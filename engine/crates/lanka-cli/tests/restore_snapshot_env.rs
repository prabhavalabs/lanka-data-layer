//! `lanka archive restore-snapshot` refuses to run while `PGHOSTADDR` or
//! `PGSERVICE` is set: either can point libpq (pg_restore) at another server
//! than the target URL names. Refused before any connection, and the URL
//! (with its password) is never echoed.

use std::process::Command;

fn restore_with_env(k: &str) -> (bool, String) {
    let work = std::env::temp_dir().join(format!("lanka-restore-env-{}", std::process::id()));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_lanka"));
    cmd.args([
        "archive",
        "restore-snapshot",
        "--db-url",
        "postgres://u:SECRETPW@not-live.invalid:5432/lanka_restore",
        "--github-repo",
        "test-org/archive-private",
        "--work-dir",
    ])
    .arg(&work)
    .env("DATABASE_URL", "postgres://u:SECRETLIVE@127.0.0.1:1/lanka")
    .env_remove("PGHOSTADDR")
    .env_remove("PGSERVICE")
    .env(k, "127.0.0.1");
    let out = cmd.output().expect("run lanka");
    let _ = std::fs::remove_dir_all(&work);
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

#[test]
fn pghostaddr_or_pgservice_in_the_environment_refuses_the_restore() {
    for k in ["PGHOSTADDR", "PGSERVICE"] {
        let (ok, out) = restore_with_env(k);
        assert!(!ok, "{k}: {out}");
        assert!(
            out.contains(&format!("refusing to restore while {k} is set")),
            "{k}: {out}"
        );
        assert!(
            !out.contains("SECRETPW") && !out.contains("SECRETLIVE"),
            "{k}: {out}"
        );
    }
}
