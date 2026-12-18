//! Unattended tile builds on Postgres: the retention of old builds
//! (`lanka tiles prune`) and the enqueue of a manual `tiles` job while
//! another is queued or running. No tippecanoe needed: the builds are rows
//! and files written here.
//!
//! Gated like `pg_integration.rs`:
//!   LANKA_TEST_DATABASE_URL=postgres://lanka:…@127.0.0.1:55432/postgres cargo test -p lanka-ingest --test pg_tiles_ops

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use lanka_export::tile_retention::{self, FileOutcome, Retention};
use lanka_ingest::jobs::{self, NewJob};
use sqlx::PgPool;

async fn ingest_pool(url: &str) -> PgPool {
    let pool = lanka_core::db::connect(url, lanka_core::db::PoolRole::Ingest)
        .await
        .expect("pool");
    lanka_core::db::migrate(&pool).await.expect("migrate");
    pool
}

fn sha(c: char) -> String {
    std::iter::repeat_n(c, 16).collect()
}

/// Inserts a build `hours` old with the given path (relative to the store).
async fn build_row(pool: &PgPool, id: &str, sha16: &str, path: &str, hours: i64) {
    sqlx::query(
        "INSERT INTO geo.tilesets (id, sha16, path, bytes, minzoom, maxzoom, layers, input_hash, tool, built_at)
         VALUES ($1, $2, $3, 100, 0, 12, '[]', '\\x00', 'test', now() - make_interval(hours => $4::int))",
    )
    .bind(id)
    .bind(sha16)
    .bind(path)
    .bind(i32::try_from(hours).expect("hours"))
    .execute(pool)
    .await
    .expect("insert build");
}

fn write(root: &Path, rel: &str, bytes: usize) -> PathBuf {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(&p, vec![7u8; bytes]).expect("write");
    p
}

async fn rows(pool: &PgPool) -> Vec<(String, String)> {
    sqlx::query_as("SELECT id, sha16 FROM geo.tilesets ORDER BY id, sha16")
        .fetch_all(pool)
        .await
        .expect("rows")
}

async fn current(pool: &PgPool) -> Vec<(String, String)> {
    sqlx::query_as("SELECT id, sha16 FROM geo.current_tilesets ORDER BY id")
        .fetch_all(pool)
        .await
        .expect("current")
}

#[tokio::test]
async fn prune_keeps_current_previous_and_grace_and_never_leaves_the_tiles_dir() {
    common::with_database("tiles_prune", |url| async move {
        run_prune(&url).await;
    })
    .await;
}

#[allow(clippy::too_many_lines)]
async fn run_prune(url: &str) {
    let pool = ingest_pool(url).await;
    let root = std::env::temp_dir().join(format!("lanka-prune-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let fs = lanka_store::FsStore::new(&root);
    let path = |id: &str, s: &str| format!("tiles/{id}/{s}.pmtiles");
    let day = 24;

    // Tileset `a`, newest first: a5 current (1 h), a4 previous (2 days),
    // a3 superseded 2 days ago (grace), a2/a1/a0 superseded 20+ days ago.
    let (a0, a1, a2, a3, a4, a5) = (sha('0'), sha('1'), sha('2'), sha('3'), sha('4'), sha('5'));
    for (s, h) in [
        (&a0, 50 * day),
        (&a1, 40 * day),
        (&a2, 30 * day),
        (&a3, 20 * day),
        (&a4, 2 * day),
        (&a5, 1),
    ] {
        build_row(&pool, "a", s, &path("a", s), h).await;
    }
    let a0_file = write(&root, &path("a", &a0), 1000);
    // a1's file is already gone; a2's is still named by `b`'s current build
    let a2_file = write(&root, &path("a", &a2), 2000);
    for s in [&a3, &a4, &a5] {
        write(&root, &path("a", s), 10);
    }
    let b = sha('b');
    build_row(&pool, "b", &b, &path("a", &a2), 3).await;

    // Tileset `c`: c3 current, c2 previous, and two old builds whose paths
    // lead out of the tiles directory: by `..`, and through a symlink.
    let (c0, c1, c2, c3) = (sha('6'), sha('7'), sha('8'), sha('9'));
    let outside = write(&root, "outside/secret.pmtiles", 500);
    let dotdot = "tiles/c/../../outside/secret.pmtiles";
    build_row(&pool, "c", &c0, &path("c", &c0), 30 * day).await;
    build_row(&pool, "c", &c1, dotdot, 20 * day).await;
    build_row(&pool, "c", &c2, &path("c", &c2), 10 * day).await;
    build_row(&pool, "c", &c3, &path("c", &c3), day).await;
    std::fs::create_dir_all(root.join("tiles/c")).expect("c dir");
    std::os::unix::fs::symlink(&outside, root.join(path("c", &c0))).expect("symlink");
    write(&root, &path("c", &c2), 10);
    write(&root, &path("c", &c3), 10);

    // Tileset `d`: a single build is current, however old.
    let d = sha('d');
    build_row(&pool, "d", &d, &path("d", &d), 400 * day).await;
    let d_file = write(&root, &path("d", &d), 10);

    let before_rows = rows(&pool).await;
    let before_current = current(&pool).await;
    let r = Retention::default();

    // ── a dry run reports and writes nothing ──
    let dry = tile_retention::prune(&pool, &fs, &r, true)
        .await
        .expect("dry run");
    assert!(dry.dry_run);
    assert_eq!(dry.builds, before_rows.len());
    let mut going: Vec<(String, String, FileOutcome)> = dry
        .pruned
        .iter()
        .map(|p| (p.id.clone(), p.sha16.clone(), p.file))
        .collect();
    going.sort();
    assert_eq!(
        going,
        vec![
            ("a".to_owned(), a0.clone(), FileOutcome::Deleted),
            ("a".to_owned(), a1.clone(), FileOutcome::Missing),
            ("a".to_owned(), a2.clone(), FileOutcome::Referenced),
        ]
    );
    assert_eq!(dry.bytes_freed, 1000);
    let mut refused: Vec<String> = dry.refused.iter().map(|x| x.sha16.clone()).collect();
    refused.sort();
    assert_eq!(refused, vec![c0.clone(), c1.clone()], "{:?}", dry.refused);
    assert!(
        dry.refused
            .iter()
            .all(|x| x.reason.contains("outside the tiles directory")),
        "{:?}",
        dry.refused
    );
    // kept: a3 a4 a5 b c2 c3 d + the two refused
    assert_eq!(dry.kept, 9);
    assert_eq!(rows(&pool).await, before_rows, "a dry run deletes no row");
    assert!(
        a0_file.is_file() && a2_file.is_file(),
        "a dry run deletes no file"
    );

    // ── the prune waits for the release lock ──
    let mut other = pool.acquire().await.expect("conn").detach();
    sqlx::query("SELECT pg_advisory_lock(hashtext('lanka-release'))")
        .execute(&mut other)
        .await
        .expect("hold the release lock");
    let waited = tokio::time::timeout(
        Duration::from_millis(500),
        tile_retention::prune(&pool, &fs, &r, false),
    )
    .await;
    assert!(
        waited.is_err(),
        "the prune ran while the release lock was held"
    );
    assert_eq!(rows(&pool).await, before_rows);
    sqlx::Connection::close(other)
        .await
        .expect("release the lock");

    // ── the real run ──
    let done = tile_retention::prune(&pool, &fs, &r, false)
        .await
        .expect("prune");
    assert!(!done.dry_run);
    assert_eq!(done.pruned.len(), 3);
    assert_eq!(done.bytes_freed, 1000);
    assert!(
        !a0_file.exists(),
        "an unreferenced old file inside tiles/ is deleted"
    );
    assert!(a2_file.is_file(), "a file another row names is kept");
    assert!(outside.is_file(), "a file outside tiles/ is never deleted");
    assert!(
        root.join(path("c", &c0)).symlink_metadata().is_ok(),
        "the symlink stays"
    );
    assert!(d_file.is_file(), "a lone current build stays");
    for s in [&a3, &a4, &a5] {
        assert!(root.join(path("a", s)).is_file(), "{s} kept");
    }
    assert_eq!(
        current(&pool).await,
        before_current,
        "no current build changes"
    );
    let left = rows(&pool).await;
    for s in [&a0, &a1, &a2] {
        assert!(
            !left.contains(&("a".to_owned(), s.clone())),
            "{s} row removed"
        );
    }
    assert_eq!(left.len(), before_rows.len() - 3);

    // ── again: nothing more goes ──
    let again = tile_retention::prune(&pool, &fs, &r, false)
        .await
        .expect("prune again");
    assert!(again.pruned.is_empty(), "{:?}", again.pruned);
    assert_eq!(again.bytes_freed, 0);
    assert_eq!(again.refused.len(), 2);

    // ── keep no previous: what the grace does not cover goes ──
    let tight = Retention::new(0, Duration::ZERO);
    let t = tile_retention::prune(&pool, &fs, &tight, true)
        .await
        .expect("tight dry run");
    let mut ids: Vec<String> = t.pruned.iter().map(|p| p.sha16.clone()).collect();
    ids.sort();
    // a4 (superseded 1 h ago) and c2 (1 day ago) are inside the minimum
    // grace; a3 (superseded 2 days ago) is not
    assert_eq!(ids, vec![a3.clone()]);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn a_manual_tiles_job_is_refused_while_another_does_not_cover_it() {
    common::with_database("tiles_enqueue", |url| async move {
        run_enqueue(&url).await;
    })
    .await;
}

async fn run_enqueue(url: &str) {
    let pool = ingest_pool(url).await;
    let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<String>>();

    // the train's job: every stale tileset
    let (id, created) = jobs::enqueue_tiles(&pool, &NewJob::tiles("train", &[], false))
        .await
        .expect("train job");
    assert!(created);
    // one stale tileset is already in it: the queued job is reported
    let (same, created) =
        jobs::enqueue_tiles(&pool, &NewJob::tiles("manual", &s(&["admin"]), false))
            .await
            .expect("covered");
    assert_eq!((same, created), (id, false));
    // a forced rebuild is not: refused, naming the queued job
    let e = jobs::enqueue_tiles(&pool, &NewJob::tiles("manual", &s(&["admin"]), true))
        .await
        .expect_err("refused while queued");
    let msg = format!("{e:#}");
    assert!(
        msg.starts_with(&format!("not queued: tile job {id} (train, queued)")),
        "{msg}"
    );
    assert!(
        msg.contains("builds every stale tileset, not admin, forced"),
        "{msg}"
    );
    assert!(msg.contains(&format!("lanka jobs cancel {id}")), "{msg}");
    let payload: serde_json::Value =
        sqlx::query_scalar("SELECT payload FROM ops.jobs WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .expect("payload");
    assert_eq!(
        payload,
        serde_json::json!({ "only": [], "force": false }),
        "untouched"
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM ops.jobs WHERE kind = 'tiles'")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(n, 1);

    // running: refused, without the cancel hint
    sqlx::query("UPDATE ops.jobs SET state = 'running', locked_by = 'test', started_at = now() WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .expect("run it");
    let msg = format!(
        "{:#}",
        jobs::enqueue_tiles(&pool, &NewJob::tiles("manual", &[], true))
            .await
            .expect_err("refused while running")
    );
    assert!(
        msg.contains("(train, running)") && !msg.contains("cancel"),
        "{msg}"
    );

    // finished: the forced job is queued with its options
    sqlx::query("UPDATE ops.jobs SET state = 'succeeded', finished_at = now() WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .expect("finish it");
    let (next, created) =
        jobs::enqueue_tiles(&pool, &NewJob::tiles("manual", &s(&["admin"]), true))
            .await
            .expect("queued after");
    assert!(created && next != id);
    let payload: serde_json::Value =
        sqlx::query_scalar("SELECT payload FROM ops.jobs WHERE id = $1")
            .bind(next)
            .fetch_one(&pool)
            .await
            .expect("payload");
    assert_eq!(
        payload,
        serde_json::json!({ "only": ["admin"], "force": true })
    );
    // and a train's job is covered by nothing narrower: refused too (the
    // worker's own enqueue after a train keeps the plain dedupe)
    assert!(
        jobs::enqueue_tiles(&pool, &NewJob::tiles("train", &[], false))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn prune_never_deletes_a_kept_file_named_another_way() {
    common::with_database("tiles_prune_alias", |url| async move {
        run_prune_alias(&url).await;
    })
    .await;
}

/// A going row that names a kept build's file by another spelling (`..`
/// inside `tiles/`) or through a symlink inside `tiles/` leaves that file.
async fn run_prune_alias(url: &str) {
    let pool = ingest_pool(url).await;
    let root = std::env::temp_dir().join(format!("lanka-prune-alias-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let fs = lanka_store::FsStore::new(&root);
    let day = 24;
    // each tileset: current (1 h), previous (2 days), one in grace (built
    // 20 days ago, superseded 2 days ago) and one superseded 20 days ago
    // that names the current file another way
    let (p0, p1, p2, p3) = (sha('0'), sha('1'), sha('2'), sha('3'));
    let current_p = write(&root, &format!("tiles/p/{p3}.pmtiles"), 10);
    build_row(&pool, "p", &p3, &format!("tiles/p/{p3}.pmtiles"), 1).await;
    for (s, h) in [(&p2, 2 * day), (&p1, 20 * day)] {
        build_row(&pool, "p", s, &format!("tiles/p/{s}.pmtiles"), h).await;
        write(&root, &format!("tiles/p/{s}.pmtiles"), 10);
    }
    std::fs::create_dir_all(root.join("tiles/q")).expect("q dir");
    build_row(
        &pool,
        "p",
        &p0,
        &format!("tiles/q/../p/{p3}.pmtiles"),
        40 * day,
    )
    .await;

    let (s0, s1, s2, s3) = (sha('4'), sha('5'), sha('6'), sha('7'));
    let current_s = write(&root, &format!("tiles/s/{s3}.pmtiles"), 10);
    build_row(&pool, "s", &s3, &format!("tiles/s/{s3}.pmtiles"), 1).await;
    for (s, h) in [(&s2, 2 * day), (&s1, 20 * day)] {
        build_row(&pool, "s", s, &format!("tiles/s/{s}.pmtiles"), h).await;
        write(&root, &format!("tiles/s/{s}.pmtiles"), 10);
    }
    std::os::unix::fs::symlink(&current_s, root.join(format!("tiles/s/{s0}.pmtiles")))
        .expect("symlink");
    build_row(&pool, "s", &s0, &format!("tiles/s/{s0}.pmtiles"), 40 * day).await;

    let done = tile_retention::prune(&pool, &fs, &Retention::default(), false)
        .await
        .expect("prune");
    let mut going: Vec<(String, FileOutcome)> = done
        .pruned
        .iter()
        .map(|p| (p.sha16.clone(), p.file))
        .collect();
    going.sort();
    assert_eq!(
        going,
        vec![
            (p0.clone(), FileOutcome::Referenced),
            (s0.clone(), FileOutcome::Referenced),
        ]
    );
    assert_eq!(done.bytes_freed, 0);
    assert!(current_p.is_file(), "p's current file stays");
    assert!(current_s.is_file(), "s's current file stays");
    let _ = std::fs::remove_dir_all(&root);
}
