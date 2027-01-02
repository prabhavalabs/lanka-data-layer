//! Database state snapshot in the private archive (batch 2, T6).
//!
//! Gated like the other `pg_*` tests: they run when `LANKA_TEST_DATABASE_URL`
//! points at a server where the user may CREATE DATABASE, and they need a
//! `pg_dump`/`pg_restore` of the server's major version (`LANKA_PG_DUMP_BIN`,
//! `LANKA_PG_RESTORE_BIN`; skipped with a message otherwise).
//!
//! The GitHub side is [`DiskGh`], a double that keeps assets as files (hard
//! links of the uploaded parts), so a multi-gigabyte round trip does not sit
//! in memory.
//!
//! `snapshot_round_trip_of_a_real_database` runs only when
//! `LANKA_SNAPSHOT_SOURCE_URL` (a copy of a real database, never the original)
//! and `LANKA_SNAPSHOT_RESTORE_URL` (an empty throwaway database) are set.
//! With `LANKA_SNAPSHOT_POOL_URL` the dump runs as the source URL's role (e.g.
//! `lanka_snapshot`) while the run's own rows go through that pool, as in the
//! worker.

mod common;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use common::with_database;
use lanka_core::db::{self, PoolRole};
use lanka_ingest::docs::archive::{
    ArchiveConfig, DEFAULT_COLLECTION, record_files_backup, snapshot_step_with,
};
use lanka_ingest::docs::gh::{Asset, Gh, GhError, Release};
use lanka_ingest::srcarchive::snapshot::{
    self, MANIFEST, RestoreOptions, SnapshotOptions, SnapshotSettings,
};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

const REPO: &str = "test-org/archive-private";

// ── a file-backed GitHub ───────────────────────────────────────────────────

#[derive(Default)]
struct DiskState {
    next_id: u64,
    is_private: bool,
    /// tag -> (release id, assets)
    releases: BTreeMap<String, (u64, Vec<Asset>)>,
    files: BTreeMap<u64, PathBuf>,
    /// every upload of these names is reported with a wrong digest
    corrupt_always: HashSet<String>,
    /// once `state.json` is up, these names are listed back with a wrong
    /// digest (GitHub's copy changed after the upload)
    tamper_listed: HashSet<String>,
    repo_is_private_calls: u64,
    created_releases: Vec<String>,
    deleted_releases: Vec<String>,
    uploads: Vec<String>,
    downloads: u64,
    /// the most dump parts seen beside each other in the scratch directory
    most_parts_on_disk: usize,
}

struct DiskGh {
    dir: PathBuf,
    st: Mutex<DiskState>,
}

impl DiskGh {
    fn new(dir: &Path, is_private: bool) -> Self {
        std::fs::create_dir_all(dir).expect("gh dir");
        Self {
            dir: dir.to_path_buf(),
            st: Mutex::new(DiskState {
                is_private,
                ..DiskState::default()
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, DiskState> {
        self.st.lock().expect("state")
    }

    /// A complete earlier snapshot (its manifest is a stub: retention only
    /// looks at whether it exists).
    fn preseed(&self, tag: &str, complete: bool) {
        let mut st = self.state();
        st.next_id += 1;
        let rid = st.next_id + 100_000;
        let mut assets = vec![];
        let mut add = |st_files: &mut BTreeMap<u64, PathBuf>, id: u64, name: &str| {
            let p = self.dir.join(format!("seed-{id}"));
            std::fs::write(&p, name.as_bytes()).expect("seed");
            st_files.insert(id, p);
            assets.push(Asset {
                id,
                name: name.to_owned(),
                size: name.len() as u64,
                digest: Some(format!(
                    "sha256:{}",
                    hex::encode(Sha256::digest(name.as_bytes()))
                )),
                state: "uploaded".to_owned(),
            });
        };
        st.next_id += 1;
        let id = st.next_id;
        add(&mut st.files, id, "lanka-state.dump.000");
        if complete {
            st.next_id += 1;
            let id = st.next_id;
            add(&mut st.files, id, MANIFEST);
        }
        st.releases.insert(tag.to_owned(), (rid, assets));
    }

    fn tags(&self) -> Vec<String> {
        self.state().releases.keys().cloned().collect()
    }

    /// The `state.json` of a release, parsed.
    fn manifest(&self, tag: &str) -> serde_json::Value {
        let st = self.state();
        let a = st.releases[tag]
            .1
            .iter()
            .find(|a| a.name == MANIFEST)
            .expect("manifest asset")
            .clone();
        serde_json::from_slice(&std::fs::read(&st.files[&a.id]).expect("read manifest"))
            .expect("manifest json")
    }

    /// Replaces the `state.json` of a release (GitHub's digest and size follow,
    /// as they would for a re-uploaded file).
    fn rewrite_manifest(&self, tag: &str, f: impl FnOnce(&mut serde_json::Value)) {
        let mut m = self.manifest(tag);
        f(&mut m);
        let bytes = serde_json::to_vec_pretty(&m).expect("json");
        let mut st = self.state();
        let rel = st.releases.get_mut(tag).expect("release");
        let a = rel
            .1
            .iter_mut()
            .find(|a| a.name == MANIFEST)
            .expect("manifest asset");
        a.size = bytes.len() as u64;
        a.digest = Some(format!("sha256:{}", hex::encode(Sha256::digest(&bytes))));
        let id = a.id;
        // a fresh file: the old one may be a hard link of the run's scratch copy
        let p = self.dir.join(format!("rewritten-{id}"));
        std::fs::write(&p, &bytes).expect("write manifest");
        st.files.insert(id, p);
    }
}

fn hash_file(p: &Path) -> (String, u64) {
    use std::io::Read;
    let mut f = std::fs::File::open(p).expect("open");
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut n = 0u64;
    loop {
        let k = f.read(&mut buf).expect("read");
        if k == 0 {
            break;
        }
        h.update(&buf[..k]);
        n += k as u64;
    }
    (hex::encode(h.finalize()), n)
}

#[async_trait]
impl Gh for DiskGh {
    async fn release_by_tag(&self, tag: &str) -> Result<Option<Release>, GhError> {
        Ok(self.state().releases.get(tag).map(|r| Release {
            id: r.0,
            tag_name: tag.to_owned(),
        }))
    }

    async fn create_release(&self, tag: &str, _t: &str, _n: &str) -> Result<Release, GhError> {
        let mut st = self.state();
        st.next_id += 1;
        let id = st.next_id + 100_000;
        st.releases.insert(tag.to_owned(), (id, Vec::new()));
        st.created_releases.push(tag.to_owned());
        Ok(Release {
            id,
            tag_name: tag.to_owned(),
        })
    }

    async fn list_assets(&self, release_id: u64) -> Result<Vec<Asset>, GhError> {
        let st = self.state();
        let tamper = st.uploads.iter().any(|u| u == MANIFEST);
        Ok(st
            .releases
            .values()
            .find(|r| r.0 == release_id)
            .map(|r| {
                r.1.iter()
                    .cloned()
                    .map(|mut a| {
                        if tamper && st.tamper_listed.contains(&a.name) {
                            a.digest = Some(format!("sha256:{}", "f".repeat(64)));
                        }
                        a
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn rename_asset(&self, _asset_id: u64, _name: &str) -> Result<Asset, GhError> {
        // the snapshot never renames an asset
        Err(GhError::NotFound)
    }

    async fn get_asset(&self, asset_id: u64) -> Result<Asset, GhError> {
        self.state()
            .releases
            .values()
            .flat_map(|r| &r.1)
            .find(|a| a.id == asset_id)
            .cloned()
            .ok_or(GhError::NotFound)
    }

    async fn upload_asset(
        &self,
        release_id: u64,
        name: &str,
        path: &Path,
    ) -> Result<Asset, GhError> {
        let id = {
            let mut st = self.state();
            st.next_id += 1;
            st.next_id
        };
        let dest = self.dir.join(format!("asset-{id}"));
        if std::fs::hard_link(path, &dest).is_err() {
            std::fs::copy(path, &dest).map_err(|e| GhError::Other(e.into()))?;
        }
        let (sha, len) = hash_file(&dest);
        let staged = std::fs::read_dir(path.parent().expect("scratch"))
            .expect("scratch")
            .filter(|e| {
                let n = e.as_ref().expect("entry").file_name();
                n.to_string_lossy().starts_with("lanka-state.dump.")
            })
            .count();
        let mut st = self.state();
        st.most_parts_on_disk = st.most_parts_on_disk.max(staged);
        let corrupt = st.corrupt_always.contains(name);
        let rel = st
            .releases
            .values_mut()
            .find(|r| r.0 == release_id)
            .ok_or(GhError::NotFound)?;
        if rel.1.iter().any(|a| a.name == name) {
            return Err(GhError::AlreadyExists);
        }
        let asset = Asset {
            id,
            name: name.to_owned(),
            size: len,
            digest: Some(format!(
                "sha256:{}",
                if corrupt { "0".repeat(64) } else { sha }
            )),
            state: "uploaded".to_owned(),
        };
        rel.1.push(asset.clone());
        st.files.insert(id, dest);
        st.uploads.push(name.to_owned());
        Ok(asset)
    }

    async fn delete_asset(&self, asset_id: u64) -> Result<(), GhError> {
        let mut st = self.state();
        for r in st.releases.values_mut() {
            r.1.retain(|a| a.id != asset_id);
        }
        if let Some(p) = st.files.remove(&asset_id) {
            let _ = std::fs::remove_file(p);
        }
        Ok(())
    }

    async fn delete_release(&self, release_id: u64, tag: &str) -> Result<(), GhError> {
        let mut st = self.state();
        st.releases.retain(|_, r| r.0 != release_id);
        st.deleted_releases.push(tag.to_owned());
        Ok(())
    }

    async fn repo_is_private(&self) -> Result<bool, GhError> {
        let mut st = self.state();
        st.repo_is_private_calls += 1;
        Ok(st.is_private)
    }

    async fn download_asset(&self, asset_id: u64, dest: &Path) -> Result<(), GhError> {
        let src = {
            let mut st = self.state();
            st.downloads += 1;
            st.files.get(&asset_id).cloned().ok_or(GhError::NotFound)?
        };
        std::fs::copy(src, dest).map_err(|e| GhError::Other(e.into()))?;
        Ok(())
    }

    async fn list_releases(&self) -> Result<Vec<Release>, GhError> {
        Ok(self
            .state()
            .releases
            .iter()
            .map(|(t, r)| Release {
                id: r.0,
                tag_name: t.clone(),
            })
            .collect())
    }
}

// ── helpers ────────────────────────────────────────────────────────────────

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lanka-snap-it-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("scratch");
    d
}

fn snapshot_dirs(scratch_root: &Path) -> Vec<String> {
    match std::fs::read_dir(scratch_root) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("snapshot-"))
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn major(line: &str) -> u32 {
    line.split(')')
        .nth(1)
        .unwrap_or(line)
        .split(|c: char| !c.is_ascii_digit())
        .find(|p| !p.is_empty())
        .and_then(|p| p.parse().ok())
        .unwrap_or(0)
}

/// Whether the configured PostgreSQL client tools can dump this server.
async fn client_tools_ok(pool: &PgPool) -> bool {
    let server: String = sqlx::query_scalar("SELECT current_setting('server_version')")
        .fetch_one(pool)
        .await
        .expect("server version");
    let server_major = major(&format!("x) {server}"));
    for (env, def) in [
        (snapshot::ENV_PG_DUMP, "pg_dump"),
        (snapshot::ENV_PG_RESTORE, "pg_restore"),
    ] {
        let bin = std::env::var(env).unwrap_or_else(|_| def.to_owned());
        let Ok(o) = std::process::Command::new(&bin).arg("--version").output() else {
            eprintln!("skipping: {bin} not found (set {env})");
            return false;
        };
        let v = String::from_utf8_lossy(&o.stdout).to_string();
        if major(&v) < server_major {
            eprintln!(
                "skipping: {} is older than server {server} (set {env})",
                v.trim()
            );
            return false;
        }
    }
    true
}

async fn sibling_db(url: &str, suffix: &str) -> String {
    let (base, name) = url.rsplit_once('/').expect("db url");
    let admin = PgPool::connect(&format!("{base}/postgres"))
        .await
        .expect("admin");
    let db = format!("{name}_{suffix}");
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE IF EXISTS {db} WITH (FORCE)"
    )))
    .execute(&admin)
    .await
    .expect("drop");
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE DATABASE {db}")))
        .execute(&admin)
        .await
        .expect("create");
    admin.close().await;
    format!("{base}/{db}")
}

async fn drop_db(url: &str) {
    let (base, name) = url.rsplit_once('/').expect("db url");
    let admin = PgPool::connect(&format!("{base}/postgres"))
        .await
        .expect("admin");
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE IF EXISTS {name} WITH (FORCE)"
    )))
    .execute(&admin)
    .await
    .expect("drop");
    admin.close().await;
}

/// Row counts of every user table (`schema.table` -> rows).
async fn counts(pool: &PgPool) -> BTreeMap<String, i64> {
    let tables: Vec<(String, String)> = sqlx::query_as(
        "SELECT n.nspname::text, c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
          WHERE c.relkind IN ('r', 'p') AND NOT c.relispartition
            AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg_toast%'
            AND NOT EXISTS (SELECT 1 FROM pg_depend d
                             WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.deptype = 'e')
          ORDER BY 1, 2",
    )
    .fetch_all(pool)
    .await
    .expect("tables");
    let mut out = BTreeMap::new();
    for (s, t) in tables {
        let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT count(*) FROM \"{s}\".\"{t}\""
        )))
        .fetch_one(pool)
        .await
        .expect("count");
        out.insert(format!("{s}.{t}"), n);
    }
    out
}

async fn seed(pool: &PgPool) {
    for i in 0..5 {
        sqlx::query("SELECT ops.emit('info', 'job', 'seed', $1)")
            .bind(format!("event {i}"))
            .execute(pool)
            .await
            .expect("emit");
    }
    sqlx::query(
        "INSERT INTO catalog.licences (id, status, redistribution, non_commercial)
         VALUES ('test-licence', 'open'::catalog.licence_status, 'bulk', false)",
    )
    .execute(pool)
    .await
    .expect("licence");
}

fn options(url: &str, scratch_root: &Path) -> SnapshotOptions {
    let mut o = SnapshotOptions::new(url, REPO, scratch_root);
    // several parts even for a small database
    o.part_bytes = 64 * 1024;
    o.now = Some(Utc.with_ymd_and_hms(2026, 12, 8, 1, 30, 0).unwrap());
    o
}

// ── tests ──────────────────────────────────────────────────────────────────

/// Acceptance 1 (seeded database), 3 (no scratch left after success), 7
/// (restore into a database with tables refuses without --replace) and the
/// ops.backups row; retention keeps the newest 4.
#[tokio::test]
async fn snapshot_restores_and_keeps_the_newest_four() {
    with_database("snap_rt", |url| async move {
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        if !client_tools_ok(&pool).await {
            return;
        }
        seed(&pool).await;
        let root = scratch("rt");
        let store_root = root.join("store");
        let gh = DiskGh::new(&root.join("gh"), true);
        for t in [
            "state-20261101",
            "state-20261108",
            "state-20261115",
            "state-20261122",
            "state-20261129",
        ] {
            gh.preseed(t, true);
        }
        gh.preseed("state-20261130", false); // a failed run: incomplete
        gh.preseed("state-20261231", true); // newer than the new one: never touched
        gh.preseed("inputs", true); // not a state release

        let before = counts(&pool).await;
        assert!(before["ops.run_events"] >= 5);

        let rep = snapshot::snapshot_with(&pool, &gh, &options(&url, &store_root))
            .await
            .expect("snapshot");
        assert_eq!(rep.status, "done", "{rep:?}");
        assert_eq!(rep.release.as_deref(), Some("state-20261208"));
        assert!(rep.parts.len() > 1, "small parts: {:?}", rep.parts);
        assert!(snapshot_dirs(&store_root).is_empty(), "scratch left behind");
        assert_eq!(
            gh.state().most_parts_on_disk,
            1,
            "each part is uploaded and deleted before the next one is read"
        );
        assert_eq!(
            rep.pruned,
            vec![
                "state-20261101".to_owned(),
                "state-20261108".to_owned(),
                "state-20261130".to_owned()
            ]
        );
        assert_eq!(
            gh.tags(),
            vec![
                "inputs",
                "state-20261115",
                "state-20261122",
                "state-20261129",
                "state-20261208",
                "state-20261231"
            ]
        );
        let (ok, detail): (bool, serde_json::Value) = sqlx::query_as(
            "SELECT ok, detail FROM ops.backups WHERE kind = 'pg' ORDER BY id DESC LIMIT 1",
        )
        .fetch_one(&pool)
        .await
        .expect("backup row");
        assert!(ok);
        assert_eq!(detail["target"], "archive-private");
        assert_eq!(detail["release"], "state-20261208");
        assert_eq!(detail["bytes"], rep.bytes);
        record_files_backup(&pool).await.expect("files row");
        let files: bool = sqlx::query_scalar("SELECT ok FROM ops.backups WHERE kind = 'store'")
            .fetch_one(&pool)
            .await
            .expect("files row");
        assert!(files);

        // restore into an empty database
        let target = sibling_db(&url, "restore").await;
        let mut ropts = RestoreOptions::new(&target, REPO, &root.join("work"));
        // the newest complete one is the preseeded stub of 2026-12-31
        ropts.release = Some("state-20261208".to_owned());
        let rr = snapshot::restore_with(&gh, &ropts).await.expect("restore");
        assert_eq!(rr.release, "state-20261208");
        assert_eq!(rr.bytes, rep.bytes);
        let tpool = PgPool::connect(&target).await.expect("target");
        let after = counts(&tpool).await;
        for (t, n) in &before {
            let want = if t == "ops.run_events" { 0 } else { *n };
            assert_eq!(after.get(t), Some(&want), "{t}");
        }
        assert_eq!(after.len(), before.len());

        // a database with tables is refused without --replace, and nothing changes
        let downloads = gh.state().downloads;
        sqlx::query("INSERT INTO catalog.licences (id, status, redistribution, non_commercial) VALUES ('marker', 'open'::catalog.licence_status, 'bulk', false)")
            .execute(&tpool)
            .await
            .expect("marker");
        let err = snapshot::restore_with(&gh, &ropts)
            .await
            .expect_err("non-empty target must be refused");
        assert!(format!("{err:#}").contains("--replace"), "{err:#}");
        assert_eq!(gh.state().downloads, downloads, "nothing was downloaded");
        let marker: i64 =
            sqlx::query_scalar("SELECT count(*) FROM catalog.licences WHERE id = 'marker'")
                .fetch_one(&tpool)
                .await
                .expect("marker count");
        assert_eq!(marker, 1);

        // with --replace it restores over it
        tpool.close().await;
        let mut replace = ropts.clone();
        replace.replace = true;
        let rr = snapshot::restore_with(&gh, &replace)
            .await
            .expect("restore --replace");
        assert!(rr.replaced);
        let tpool = PgPool::connect(&target).await.expect("target");
        assert_eq!(counts(&tpool).await, after);
        let marker: i64 =
            sqlx::query_scalar("SELECT count(*) FROM catalog.licences WHERE id = 'marker'")
                .fetch_one(&tpool)
                .await
                .expect("marker count");
        assert_eq!(marker, 0);
        tpool.close().await;
        drop_db(&target).await;
        assert!(
            std::fs::read_dir(root.join("work")).expect("work").next().is_none(),
            "restore scratch left behind"
        );

        // a second run the same day goes to state-20261208-2
        let rep2 = snapshot::snapshot_with(&pool, &gh, &options(&url, &store_root))
            .await
            .expect("second snapshot");
        assert_eq!(rep2.release.as_deref(), Some("state-20261208-2"));
        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    })
    .await;
}

/// Acceptance 2 and 3 on failure: a part whose GitHub digest is wrong fails
/// the run, nothing is pruned, the older releases stay, and the scratch
/// directory is removed; `ops.backups` records the failure.
#[tokio::test]
async fn a_wrong_digest_fails_the_run_and_prunes_nothing() {
    with_database("snap_bad", |url| async move {
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        if !client_tools_ok(&pool).await {
            return;
        }
        let root = scratch("bad");
        let store_root = root.join("store");
        let gh = DiskGh::new(&root.join("gh"), true);
        for t in [
            "state-20261101",
            "state-20261108",
            "state-20261115",
            "state-20261122",
            "state-20261129",
        ] {
            gh.preseed(t, true);
        }
        gh.state().corrupt_always.insert(snapshot::part_name(1));
        let before = gh.tags();
        let err = snapshot::snapshot_with(&pool, &gh, &options(&url, &store_root))
            .await
            .expect_err("a wrong digest must fail the run");
        assert!(
            format!("{err:#}").contains("lanka-state.dump.001"),
            "{err:#}"
        );
        assert!(gh.state().deleted_releases.is_empty(), "nothing pruned");
        let after = gh.tags();
        for t in &before {
            assert!(after.contains(t), "{t} must stay");
        }
        // the new release has no manifest, so it never counts as a snapshot
        assert!(
            !gh.state().uploads.iter().any(|u| u == MANIFEST),
            "no manifest after a failed part"
        );
        assert!(snapshot_dirs(&store_root).is_empty(), "scratch left behind");
        let ok: bool = sqlx::query_scalar(
            "SELECT ok FROM ops.backups WHERE kind = 'pg' ORDER BY id DESC LIMIT 1",
        )
        .fetch_one(&pool)
        .await
        .expect("backup row");
        assert!(!ok);
        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    })
    .await;
}

/// A dump of more parts than a GitHub release holds stops with the reason and
/// leaves no manifest, so the release never counts as a snapshot.
#[tokio::test]
async fn more_parts_than_a_release_holds_is_an_error() {
    with_database("snap_many", |url| async move {
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        if !client_tools_ok(&pool).await {
            return;
        }
        let root = scratch("many");
        let gh = DiskGh::new(&root.join("gh"), true);
        let mut o = options(&url, &root.join("store"));
        o.part_bytes = 32;
        let err = snapshot::snapshot_with(&pool, &gh, &o)
            .await
            .expect_err("too many parts");
        assert!(
            format!("{err:#}").contains("more than 999 parts"),
            "{err:#}"
        );
        assert!(!gh.state().uploads.iter().any(|u| u == MANIFEST));
        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    })
    .await;
}

/// Acceptance 4: too little free disk is a skip, not an error (the job goes
/// on); no dump, no GitHub write. Also: not due while the newest snapshot is
/// younger than the interval.
#[tokio::test]
async fn too_little_disk_or_not_due_is_a_skip() {
    with_database("snap_skip", |url| async move {
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        let root = scratch("skip");
        let store_root = root.join("store");
        let gh = DiskGh::new(&root.join("gh"), true);
        let mut o = options(&url, &store_root);
        o.free_bytes = Some(1024);
        let rep = snapshot::snapshot_with(&pool, &gh, &o)
            .await
            .expect("a skip is not an error");
        assert_eq!(rep.status, "skipped");
        assert_eq!(rep.skipped.as_deref(), Some("insufficient_disk"));
        assert!(rep.need_bytes > 1024 && rep.message.contains("insufficient_disk"));
        assert!(gh.state().created_releases.is_empty() && gh.state().uploads.is_empty());
        assert!(!store_root.exists());
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM ops.backups")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(rows, 0);

        gh.preseed("state-20261203", true);
        let mut o = options(&url, &store_root);
        o.every = Some(chrono::Duration::days(7));
        let rep = snapshot::snapshot_with(&pool, &gh, &o)
            .await
            .expect("not due");
        assert_eq!(rep.skipped.as_deref(), Some("not_due"));
        assert!(gh.state().created_releases.is_empty());
        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    })
    .await;
}

fn job_config(store_root: &Path, snapshot: SnapshotSettings) -> ArchiveConfig {
    ArchiveConfig {
        token: Some("tok".to_owned()),
        repo: "test-org/archive-gazettes".to_owned(),
        dir: store_root.join("../archive-gazettes"),
        collection: DEFAULT_COLLECTION.to_owned(),
        extra: Vec::new(),
        autoprune: false,
        cache_age: std::time::Duration::from_secs(2 * 86_400),
        cache_max_bytes: 2 * 1024 * 1024 * 1024,
        sources_repo: "test-org/archive-sources".to_owned(),
        sources_dir: store_root.join("../archive-sources"),
        private_repo: Some(REPO.to_owned()),
        private_dir: store_root.join("../archive-private"),
        snapshot,
    }
}

/// Acceptance 5 and 6: with the setting empty (the default) the job's step
/// does nothing at all; a public repository is refused before any write.
#[tokio::test]
async fn off_by_default_and_a_public_repository_is_refused() {
    with_database("snap_off", |url| async move {
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        let root = scratch("off");
        let store_root = root.join("store");

        // 5. empty setting: nothing runs, GitHub is not even asked
        let off = SnapshotSettings::from_values(Some(""), None, Some(&url));
        assert!(!off.enabled());
        let gh = DiskGh::new(&root.join("gh-off"), true);
        let v = snapshot_step_with(&pool, &job_config(&store_root, off), "tok", Some(&gh))
            .await
            .expect("off");
        assert_eq!(v, serde_json::json!({ "skipped": "off" }));
        assert_eq!(gh.state().repo_is_private_calls, 0);
        assert!(!store_root.exists());

        // a bad setting is an error of the step (the job reports it), never a guess
        let bad = SnapshotSettings::from_values(Some("weekly"), None, Some(&url));
        let err = snapshot_step_with(&pool, &job_config(&store_root, bad), "tok", Some(&gh))
            .await
            .expect_err("bad setting");
        assert!(format!("{err:#}").contains("ISO 8601"), "{err:#}");

        // 6. a public repository: refused before any write, through the job and the CLI path
        let on = SnapshotSettings::from_values(Some("P7D"), None, Some(&url));
        let public = DiskGh::new(&root.join("gh-pub"), false);
        let err = snapshot_step_with(&pool, &job_config(&store_root, on), "tok", Some(&public))
            .await
            .expect_err("public repository must be refused");
        assert!(format!("{err:#}").contains("public"), "{err:#}");
        let err = snapshot::snapshot_with(&pool, &public, &options(&url, &store_root))
            .await
            .expect_err("public repository must be refused");
        assert!(format!("{err:#}").contains("public"), "{err:#}");
        {
            let st = public.state();
            assert!(st.created_releases.is_empty() && st.uploads.is_empty());
        }
        assert!(!store_root.exists(), "no dump was started");
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM ops.backups")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(rows, 0);
        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    })
    .await;
}

/// The dump role must read every table: `lanka_ingest` cannot (no USAGE on
/// `app`, no SELECT on `_sqlx_migrations` and `analysis.*`), so the run is
/// refused before any dump or GitHub write, with the list.
#[tokio::test]
async fn a_role_that_cannot_read_everything_is_refused_before_any_write() {
    with_database("snap_role", |url| async move {
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        let ingest: i64 =
            sqlx::query_scalar("SELECT count(*) FROM pg_roles WHERE rolname = 'lanka_ingest'")
                .fetch_one(&pool)
                .await
                .expect("roles");
        if ingest == 0 {
            eprintln!("skipping: no lanka_ingest role on this server");
            return;
        }
        let as_ingest = format!("{url}?options=-c%20role%3Dlanka_ingest");
        let err = snapshot::check_dump_privileges(&as_ingest)
            .await
            .expect_err("lanka_ingest cannot dump everything");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("lanka_ingest") && msg.contains("app.map_snapshots"),
            "{msg}"
        );
        snapshot::check_dump_privileges(&url)
            .await
            .expect("the owner can");

        let root = scratch("role");
        let store_root = root.join("store");
        let gh = DiskGh::new(&root.join("gh"), true);
        let mut o = options(&as_ingest, &store_root);
        o.dry_run = false;
        let err = snapshot::snapshot_with(&pool, &gh, &o)
            .await
            .expect_err("refused");
        assert!(format!("{err:#}").contains(snapshot::ENV_DATABASE_URL));
        assert!(gh.state().created_releases.is_empty());
        assert!(!store_root.exists());
        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    })
    .await;
}

/// Acceptance 1 on a real database: `LANKA_SNAPSHOT_SOURCE_URL` is a copy
/// (`createdb -T`) migrated to this branch, `LANKA_SNAPSHOT_RESTORE_URL` an
/// empty throwaway database. Prints the snapshot size.
#[tokio::test]
async fn snapshot_round_trip_of_a_real_database() {
    let (Ok(src), Ok(dst)) = (
        std::env::var("LANKA_SNAPSHOT_SOURCE_URL"),
        std::env::var("LANKA_SNAPSHOT_RESTORE_URL"),
    ) else {
        eprintln!("skipping: LANKA_SNAPSHOT_SOURCE_URL / LANKA_SNAPSHOT_RESTORE_URL not set");
        return;
    };
    let pool_url = std::env::var("LANKA_SNAPSHOT_POOL_URL").unwrap_or_else(|_| src.clone());
    let pool = db::connect(&pool_url, PoolRole::Ingest)
        .await
        .expect("source");
    assert!(client_tools_ok(&pool).await, "client tools");
    snapshot::check_dump_privileges(&src)
        .await
        .expect("the source URL's role can read everything");
    let root =
        std::env::var("LANKA_SNAPSHOT_WORK_DIR").map_or_else(|_| scratch("real"), PathBuf::from);
    let store_root = root.join("store");
    let gh = DiskGh::new(&root.join("gh"), true);
    let before = counts(&pool).await;
    let mut o = SnapshotOptions::new(&src, REPO, &store_root);
    o.keep = 4;
    let rep = snapshot::snapshot_with(&pool, &gh, &o)
        .await
        .expect("snapshot");
    eprintln!(
        "SNAPSHOT {}: {} bytes in {} part(s) from a database of {} bytes, {:.0}s",
        rep.release.as_deref().unwrap_or("?"),
        rep.bytes,
        rep.parts.len(),
        rep.database_bytes,
        rep.seconds
    );
    assert!(snapshot_dirs(&store_root).is_empty());

    let rr = snapshot::restore_with(&gh, &RestoreOptions::new(&dst, REPO, &root.join("work")))
        .await
        .expect("restore");
    eprintln!("RESTORE {}: {:.0}s", rr.release, rr.seconds);
    let tpool = PgPool::connect(&dst).await.expect("target");
    let after = counts(&tpool).await;
    let named = [
        "docs.files",
        "docs.search",
        "docs.documents",
        "docs.text_archives",
        "ops.reviews",
        "ops.extracts",
        "ops.artifacts",
        "ops.ingestion_runs",
        "ops.jobs",
        "data.dataset_versions",
        "data.releases",
        "data.release_datasets",
        "app.map_snapshots",
        "catalog.sources",
        "catalog.datasets",
        "catalog.licences",
        "civic.persons",
        "geo.units",
        "civic.tenures",
        "_sqlx_migrations",
    ];
    let mut checked = 0;
    for t in named {
        let key = if t.contains('.') {
            t.to_owned()
        } else {
            format!("public.{t}")
        };
        match before.get(&key) {
            Some(n) => {
                assert_eq!(after.get(&key), Some(n), "{key}");
                eprintln!("  {key:<28} {n}");
                checked += 1;
            }
            None => eprintln!("  {key:<28} (no such table here)"),
        }
    }
    for (t, n) in &before {
        if t == "ops.run_events" || t == "ops.backups" {
            continue;
        }
        assert_eq!(after.get(t), Some(n), "{t}");
    }
    assert_eq!(after.get("ops.run_events"), Some(&0));
    eprintln!(
        "  {} named tables and all {} tables equal; ops.run_events empty",
        checked,
        before.len()
    );
    tpool.close().await;
    pool.close().await;
    let _ = std::fs::remove_dir_all(&root);
}

/// The read-only role of migration 0030: `lanka_snapshot` passes the
/// privilege check and dumps the whole database (also objects created after
/// the migrations, by the migrating role and by `lanka_owner`), and cannot
/// write, create or truncate anywhere, even in a read-write transaction.
#[tokio::test]
async fn the_snapshot_role_reads_everything_and_writes_nothing() {
    with_database("snap_ro", |url| async move {
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        let role: Option<(bool, bool)> = sqlx::query_as(
            "SELECT rolcanlogin, pg_has_role('lanka_snapshot', 'pg_read_all_data', 'MEMBER')
               FROM pg_roles WHERE rolname = 'lanka_snapshot'",
        )
        .fetch_optional(&pool)
        .await
        .expect("role");
        assert_eq!(role, Some((true, true)), "lanka_snapshot after 0030");
        seed(&pool).await;

        // (c) a later migration and a run-time table, without re-running any grant function
        sqlx::raw_sql(
            "CREATE SCHEMA later_plane;
             CREATE TABLE later_plane.things (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, v text);
             INSERT INTO later_plane.things (v) VALUES ('one');
             SET ROLE lanka_owner;
             CREATE TABLE data.later_owned (k text PRIMARY KEY);
             INSERT INTO data.later_owned VALUES ('two');
             RESET ROLE;",
        )
        .execute(&pool)
        .await
        .expect("later objects");

        let as_snap = format!("{url}?options=-c%20role%3Dlanka_snapshot");
        snapshot::check_dump_privileges(&as_snap)
            .await
            .expect("lanka_snapshot can read everything the dump needs");

        let snap = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(&as_snap)
            .await
            .expect("connect as lanka_snapshot");
        let who: String = sqlx::query_scalar("SELECT current_user::text")
            .fetch_one(&snap)
            .await
            .expect("who");
        assert_eq!(who, "lanka_snapshot");
        // applied at login (a SET ROLE session like this one does not get it)
        let read_only: bool = sqlx::query_scalar(
            "SELECT 'default_transaction_read_only=on' = ANY (rolconfig) FROM pg_roles WHERE rolname = 'lanka_snapshot'",
        )
        .fetch_one(&snap)
        .await
        .expect("rolconfig");
        assert!(read_only, "lanka_snapshot defaults to read-only transactions");
        for q in [
            "SELECT v FROM later_plane.things",
            "SELECT k FROM data.later_owned",
        ] {
            let v: String = sqlx::query_scalar(q).fetch_one(&snap).await.expect(q);
            assert!(!v.is_empty(), "{q}");
        }

        // (b) no write privilege of any kind, on anything
        let writable: Vec<String> = sqlx::query_scalar(
            "SELECT n.nspname || '.' || c.relname || ' ' || p.priv
               FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
              CROSS JOIN unnest(ARRAY['INSERT', 'UPDATE', 'DELETE', 'TRUNCATE', 'REFERENCES', 'TRIGGER']) AS p(priv)
              WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f')
                AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg_toast%'
                AND has_table_privilege(c.oid, p.priv)
             UNION ALL
             SELECT n.nspname || '.' || c.relname || ' ' || p.priv
               FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
              CROSS JOIN unnest(ARRAY['USAGE', 'UPDATE']) AS p(priv)
              WHERE c.relkind = 'S' AND n.nspname NOT IN ('pg_catalog', 'information_schema')
                AND has_sequence_privilege(c.oid, p.priv)
             UNION ALL
             SELECT 'schema ' || nspname || ' CREATE' FROM pg_namespace
              WHERE nspname NOT IN ('pg_catalog', 'information_schema') AND nspname NOT LIKE 'pg_toast%'
                AND nspname NOT LIKE 'pg_temp%' AND has_schema_privilege(oid, 'CREATE')
             UNION ALL
             SELECT 'database CREATE' WHERE has_database_privilege(current_database(), 'CREATE')
             UNION ALL
             SELECT 'SECURITY DEFINER ' || p.oid::regprocedure::text
               FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
              WHERE p.prosecdef AND n.nspname NOT IN ('pg_catalog', 'information_schema')
                AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_proc'::regclass
                                  AND d.objid = p.oid AND d.deptype = 'e')
                AND has_function_privilege(p.oid, 'EXECUTE')
             ORDER BY 1",
        )
        .fetch_all(&snap)
        .await
        .expect("privileges");
        assert!(writable.is_empty(), "lanka_snapshot may write: {writable:?}");

        // and the server agrees: every attempt is refused for want of privilege
        let mut conn = snap.acquire().await.expect("conn");
        for stmt in [
            "INSERT INTO catalog.licences (id, status, redistribution, non_commercial) VALUES ('x', 'open', 'bulk', false)",
            "UPDATE catalog.licences SET non_commercial = true",
            "DELETE FROM catalog.licences",
            "TRUNCATE ops.run_events",
            "INSERT INTO later_plane.things (v) VALUES ('x')",
            "DELETE FROM data.later_owned",
            "SELECT nextval(pg_get_serial_sequence('later_plane.things', 'id'))",
            "CREATE TABLE public.snap_was_here (x int)",
            "CREATE TABLE ops.snap_was_here (x int)",
            "CREATE SCHEMA snap_was_here",
            "SELECT ops.emit('info', 'job', 'snapshot', 'should not be written')",
        ] {
            sqlx::raw_sql("BEGIN READ WRITE")
                .execute(&mut *conn)
                .await
                .expect("begin");
            let err = sqlx::raw_sql(sqlx::AssertSqlSafe(stmt))
                .execute(&mut *conn)
                .await
                .expect_err(stmt);
            let code = err
                .as_database_error()
                .and_then(|e| e.code())
                .map(|c| c.into_owned());
            assert_eq!(code.as_deref(), Some("42501"), "{stmt}: {err}");
            sqlx::raw_sql("ROLLBACK")
                .execute(&mut *conn)
                .await
                .expect("rollback");
        }
        drop(conn);
        snap.close().await;

        // (a) the dump itself, as lanka_snapshot
        if client_tools_ok(&pool).await {
            let root = scratch("ro");
            let store_root = root.join("store");
            let gh = DiskGh::new(&root.join("gh"), true);
            let rep = snapshot::snapshot_with(&pool, &gh, &options(&as_snap, &store_root))
                .await
                .expect("snapshot as lanka_snapshot");
            assert_eq!(rep.status, "done", "{rep:?}");
            assert!(rep.bytes > 0 && !rep.parts.is_empty(), "{rep:?}");

            let dst = sibling_db(&url, "ro_restore").await;
            snapshot::restore_with(&gh, &RestoreOptions::new(&dst, REPO, &root.join("work")))
                .await
                .expect("restore");
            let tpool = PgPool::connect(&dst).await.expect("target");
            let n: i64 = sqlx::query_scalar("SELECT count(*) FROM later_plane.things")
                .fetch_one(&tpool)
                .await
                .expect("later table restored");
            assert_eq!(n, 1);
            let n: i64 = sqlx::query_scalar("SELECT count(*) FROM data.later_owned")
                .fetch_one(&tpool)
                .await
                .expect("owner table restored");
            assert_eq!(n, 1);
            tpool.close().await;
            drop_db(&dst).await;
            let _ = std::fs::remove_dir_all(&root);
        }
        pool.close().await;
    })
    .await;
}

fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// `url` with its password moved into `?password=` (libpq and sqlx accept both).
fn password_in_query(url: &str) -> (String, String) {
    let mut u = reqwest::Url::parse(url).expect("url");
    let pw = snapshot::parse_pg_url(url)
        .expect("url")
        .password
        .expect("the test URL has a password");
    u.set_password(None).expect("no password");
    let sep = if u.query().is_some() { '&' } else { '?' };
    (format!("{u}{sep}password={}", pct(&pw)), pw)
}

/// A wrapper around a PostgreSQL client tool that appends its arguments, and
/// whether PGPASSWORD was set, to `log`, then runs the real tool.
fn logging_wrapper(dir: &Path, name: &str, real: &str, log: &Path) -> String {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    std::fs::write(
        &p,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{log}'\nif [ -n \"$PGPASSWORD\" ]; then echo PGPASSWORD-set >> '{log}'; fi\nexec '{real}' \"$@\"\n",
            log = log.display()
        ),
    )
    .expect("wrapper");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    p.display().to_string()
}

/// Review fix: `state.json` must record the newest migration even when the
/// worker's pool role (lanka_ingest) cannot read `_sqlx_migrations`: it is
/// read through the snapshot's own URL (lanka_snapshot).
#[tokio::test]
async fn state_json_records_the_migration_the_worker_role_cannot_read() {
    with_database("snap_mig", |url| async move {
        let owner = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&owner).await.expect("migrate");
        if !client_tools_ok(&owner).await {
            return;
        }
        let real: i64 =
            sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success")
                .fetch_one(&owner)
                .await
                .expect("max migration");
        let worker = db::connect(
            &format!("{url}?options=-c%20role%3Dlanka_ingest"),
            PoolRole::Worker,
        )
        .await
        .expect("worker pool");
        // the precondition of the bug: the worker's role cannot read it
        let denied =
            sqlx::query_scalar::<_, Option<i64>>("SELECT max(version) FROM _sqlx_migrations")
                .fetch_one(&worker)
                .await
                .expect_err("lanka_ingest must not read _sqlx_migrations");
        assert!(
            format!("{denied}").contains("permission denied"),
            "{denied}"
        );

        let root = scratch("mig");
        let gh = DiskGh::new(&root.join("gh"), true);
        let as_snap = format!("{url}?options=-c%20role%3Dlanka_snapshot");
        let rep = snapshot::snapshot_with(&worker, &gh, &options(&as_snap, &root.join("store")))
            .await
            .expect("snapshot through the worker pool");
        assert_eq!(rep.status, "done", "{rep:?}");
        let m = gh.manifest("state-20261208");
        assert_eq!(m["max_migration"], serde_json::json!(real), "{m}");
        let db_name = url.rsplit_once('/').expect("db").1;
        assert_eq!(m["database"], db_name);
        assert_eq!(m["source_host"], "localhost");
        assert_eq!(
            m["source_port"],
            snapshot::parse_pg_url(&url).expect("url").port
        );
        worker.close().await;
        owner.close().await;
        let _ = std::fs::remove_dir_all(&root);
    })
    .await;
}

/// Review fix (uncaught mutation): GitHub's digest of an uploaded part
/// changes before the release is listed back. The run fails and retention
/// deletes nothing.
#[tokio::test]
async fn a_digest_changed_after_upload_fails_the_run_before_retention() {
    with_database("snap_tamper", |url| async move {
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        if !client_tools_ok(&pool).await {
            return;
        }
        let root = scratch("tamper");
        let gh = DiskGh::new(&root.join("gh"), true);
        for t in [
            "state-20261101",
            "state-20261108",
            "state-20261115",
            "state-20261122",
            "state-20261129",
        ] {
            gh.preseed(t, true);
        }
        gh.state().tamper_listed.insert(snapshot::part_name(0));
        let err = snapshot::snapshot_with(&pool, &gh, &options(&url, &root.join("store")))
            .await
            .expect_err("a changed digest must fail the run");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("lanka-state.dump.000 does not verify on GitHub after the upload"),
            "{msg}"
        );
        assert!(gh.state().deleted_releases.is_empty(), "retention ran");
        assert!(gh.tags().contains(&"state-20261101".to_owned()));
        let ok: bool = sqlx::query_scalar(
            "SELECT ok FROM ops.backups WHERE kind = 'pg' ORDER BY id DESC LIMIT 1",
        )
        .fetch_one(&pool)
        .await
        .expect("backup row");
        assert!(!ok);
        // the bad release lost its state.json again: it is incomplete, so a
        // restore refuses it ...
        let names = |tag: &str| -> Vec<String> {
            gh.state().releases[tag]
                .1
                .iter()
                .map(|a| a.name.clone())
                .collect()
        };
        let left = names("state-20261208");
        assert!(!left.iter().any(|n| n == MANIFEST), "{left:?}");
        assert!(
            left.iter().any(|n| n == &snapshot::part_name(0)),
            "{left:?}"
        );
        let target = sibling_db(&url, "inc").await;
        let mut r = RestoreOptions::new(&target, REPO, &root.join("work"));
        r.release = Some("state-20261208".to_owned());
        let err = snapshot::restore_with(&gh, &r)
            .await
            .expect_err("an incomplete release");
        assert!(format!("{err:#}").contains("incomplete"), "{err:#}");
        drop_db(&target).await;
        // ... and the next run's retention deletes it
        gh.state().tamper_listed.clear();
        let mut o = options(&url, &root.join("store"));
        o.now = Some(Utc.with_ymd_and_hms(2026, 12, 9, 1, 30, 0).unwrap());
        let rep = snapshot::snapshot_with(&pool, &gh, &o)
            .await
            .expect("the next run");
        assert_eq!(rep.release.as_deref(), Some("state-20261209"));
        assert!(
            rep.pruned.contains(&"state-20261208".to_owned()),
            "{:?}",
            rep.pruned
        );
        assert!(!gh.tags().contains(&"state-20261208".to_owned()));
        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    })
    .await;
}

/// Review fix (uncaught mutation): `state.json`'s whole-dump SHA-256 does
/// not match the parts. The restore refuses before `pg_restore` starts and
/// before `--replace` drops anything.
#[tokio::test]
async fn a_changed_whole_dump_checksum_refuses_before_pg_restore() {
    with_database("snap_sha", |url| async move {
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        if !client_tools_ok(&pool).await {
            return;
        }
        seed(&pool).await;
        let root = scratch("sha");
        let gh = DiskGh::new(&root.join("gh"), true);
        let rep = snapshot::snapshot_with(&pool, &gh, &options(&url, &root.join("store")))
            .await
            .expect("snapshot");
        let tag = rep.release.expect("tag");
        gh.rewrite_manifest(&tag, |m| m["sha256"] = serde_json::json!("0".repeat(64)));

        let target = sibling_db(&url, "sha_target").await;
        let tpool = PgPool::connect(&target).await.expect("target");
        sqlx::raw_sql("CREATE TABLE keep_me (x int); INSERT INTO keep_me VALUES (1)")
            .execute(&tpool)
            .await
            .expect("marker");
        tpool.close().await;
        let mut ropts = RestoreOptions::new(&target, REPO, &root.join("work"));
        ropts.release = Some(tag.clone());
        ropts.replace = true;
        // any start of pg_restore would fail with "starting …"
        ropts.pg_restore_bin = root.join("no-such-pg_restore").display().to_string();
        let err = snapshot::restore_with(&gh, &ropts)
            .await
            .expect_err("a wrong whole-dump checksum must be refused");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("restore refused") && msg.contains(&"0".repeat(64)),
            "{msg}"
        );
        let tpool = PgPool::connect(&target).await.expect("target");
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM keep_me")
            .fetch_one(&tpool)
            .await
            .expect("the target was not dropped");
        assert_eq!(n, 1);
        tpool.close().await;
        drop_db(&target).await;
        assert!(
            std::fs::read_dir(root.join("work"))
                .expect("work")
                .next()
                .is_none(),
            "restore scratch left behind"
        );
        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    })
    .await;
}

/// Review fix: the restore never lands on a maintenance database, the live
/// database (`DATABASE_URL`) or the database the snapshot came from, unless
/// `--i-understand-this-drops` repeats the name; `?dbname=` is the name that
/// counts; a password in `?password=` never reaches pg_dump's or
/// pg_restore's arguments.
#[tokio::test]
async fn restore_guards_the_live_source_and_maintenance_databases() {
    with_database("snap_guard", |url| async move {
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        if !client_tools_ok(&pool).await {
            return;
        }
        seed(&pool).await;
        let root = scratch("guard");
        std::fs::create_dir_all(root.join("bin")).expect("bin");
        let gh = DiskGh::new(&root.join("gh"), true);
        let (base, src_name) = url.rsplit_once('/').expect("db url");

        // the dump with the password in ?password=: never in pg_dump's arguments
        let dump_log = root.join("pg_dump.log");
        let (q_url, pw) = password_in_query(&url);
        let mut o = options(&q_url, &root.join("store"));
        o.pg_dump_bin = logging_wrapper(
            &root.join("bin"),
            "pg_dump",
            &std::env::var(snapshot::ENV_PG_DUMP).unwrap_or_else(|_| "pg_dump".to_owned()),
            &dump_log,
        );
        let rep = snapshot::snapshot_with(&pool, &gh, &o)
            .await
            .expect("snapshot");
        let tag = rep.release.expect("tag");
        let logged = std::fs::read_to_string(&dump_log).expect("pg_dump log");
        assert!(logged.contains("PGPASSWORD-set"), "{logged}");
        assert!(logged.contains("--dbname"), "{logged}");
        assert!(
            !logged.contains(&pw) && !logged.contains(&pct(&pw)),
            "password in pg_dump argv"
        );
        assert!(!logged.contains("password="), "{logged}");

        let restore = |target: &str| {
            let mut r = RestoreOptions::new(target, REPO, &root.join("work"));
            r.release = Some(tag.clone());
            // a guard that lets a refused target through fails at the start of
            // pg_restore, before anything is written there
            r.pg_restore_bin = root.join("no-such-pg_restore").display().to_string();
            r
        };

        // maintenance databases: refused even when empty and without --replace,
        // also when the name only comes from ?dbname=
        let downloads = gh.state().downloads;
        for target in [
            format!("{base}/postgres"),
            format!("{base}/{src_name}?dbname=postgres"),
        ] {
            let err = snapshot::restore_with(&gh, &restore(&target))
                .await
                .expect_err("maintenance database");
            assert!(
                format!("{err:#}").contains("maintenance database"),
                "{err:#}"
            );
        }

        // the live database, written another way (localhost for 127.0.0.1,
        // the name in ?dbname=): refused before anything is downloaded
        let live = sibling_db(&url, "live").await;
        let live_name = live.rsplit_once('/').expect("db").1.to_owned();
        let live_alias = format!(
            "{}/postgres?dbname={live_name}",
            base.replace("127.0.0.1", "localhost")
        );
        let mut r = restore(&live_alias);
        r.live_db_url = Some(live.clone());
        let err = snapshot::restore_with(&gh, &r)
            .await
            .expect_err("the live database");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("live database")
                && msg.contains(&format!("--i-understand-this-drops {live_name}")),
            "{msg}"
        );
        // a wrong name is no confirmation
        r.confirm_drop = Some("lanka".to_owned());
        let err = snapshot::restore_with(&gh, &r)
            .await
            .expect_err("wrong name");
        assert!(
            format!("{err:#}").contains("--i-understand-this-drops names"),
            "{err:#}"
        );
        assert_eq!(gh.state().downloads, downloads, "nothing was downloaded");

        // confirmed: it restores (the password from ?password=, never in pg_restore's arguments)
        let restore_log = root.join("pg_restore.log");
        let (live_q, _) = password_in_query(&live_alias);
        let mut r = restore(&live_q);
        r.live_db_url = Some(live.clone());
        r.confirm_drop = Some(live_name.clone());
        r.pg_restore_bin = logging_wrapper(
            &root.join("bin"),
            "pg_restore",
            &std::env::var(snapshot::ENV_PG_RESTORE).unwrap_or_else(|_| "pg_restore".to_owned()),
            &restore_log,
        );
        snapshot::restore_with(&gh, &r)
            .await
            .expect("confirmed restore");
        let logged = std::fs::read_to_string(&restore_log).expect("pg_restore log");
        assert!(logged.contains("PGPASSWORD-set"), "{logged}");
        assert!(
            !logged.contains(&pw) && !logged.contains(&pct(&pw)),
            "password in pg_restore argv"
        );
        assert!(!logged.contains("password="), "{logged}");
        let lpool = PgPool::connect(&live).await.expect("live");
        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM catalog.licences WHERE id = 'test-licence'")
                .fetch_one(&lpool)
                .await
                .expect("restored");
        assert_eq!(n, 1);
        lpool.close().await;
        drop_db(&live).await;

        // the database the snapshot was taken from (state.json's name and
        // server), even with --replace and no live URL: refused, untouched
        let mut r = restore(&url);
        r.replace = true;
        let err = snapshot::restore_with(&gh, &r)
            .await
            .expect_err("the source database");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("taken from") && msg.contains("--i-understand-this-drops"),
            "{msg}"
        );
        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM catalog.licences WHERE id = 'test-licence'")
                .fetch_one(&pool)
                .await
                .expect("source untouched");
        assert_eq!(n, 1);
        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    })
    .await;
}

/// Review fix (mutant M1 survived): when the newest migration cannot be read,
/// the run fails before anything is dumped or uploaded; `state.json` never
/// records a missing migration.
#[tokio::test]
async fn a_failed_migration_read_stops_the_snapshot() {
    with_database("snap_nomig", |url| async move {
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        if !client_tools_ok(&pool).await {
            return;
        }
        sqlx::raw_sql("ALTER TABLE _sqlx_migrations RENAME TO _sqlx_migrations_gone")
            .execute(&pool)
            .await
            .expect("rename");
        let root = scratch("nomig");
        let gh = DiskGh::new(&root.join("gh"), true);
        let err = snapshot::snapshot_with(&pool, &gh, &options(&url, &root.join("store")))
            .await
            .expect_err("an unreadable migration must fail the run");
        assert!(
            format!("{err:#}").contains("reading the newest migration"),
            "{err:#}"
        );
        assert!(gh.state().uploads.is_empty(), "{:?}", gh.state().uploads);
        assert!(gh.state().created_releases.is_empty());
        assert!(snapshot_dirs(&root.join("store")).is_empty());
        let ok: bool = sqlx::query_scalar(
            "SELECT ok FROM ops.backups WHERE kind = 'pg' ORDER BY id DESC LIMIT 1",
        )
        .fetch_one(&pool)
        .await
        .expect("backup row");
        assert!(!ok);
        sqlx::raw_sql("ALTER TABLE _sqlx_migrations_gone RENAME TO _sqlx_migrations")
            .execute(&pool)
            .await
            .expect("rename back");
        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    })
    .await;
}

/// `url` with its host (and optionally port) replaced; the rest, password
/// included, kept.
fn respell(url: &str, host: &str, port: Option<u16>) -> String {
    let mut u = reqwest::Url::parse(url).expect("url");
    u.set_host(Some(host)).expect("host");
    if let Some(p) = port {
        u.set_port(Some(p)).expect("port");
    }
    u.to_string()
}

async fn marker(url: &str) -> i64 {
    let p = PgPool::connect(url).await.expect("connect");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM keep_me")
        .fetch_one(&p)
        .await
        .expect("keep_me is still there");
    p.close().await;
    n
}

/// Re-review blocker: with `--replace`, the live database written as another
/// spelling of the same server (`?hostaddr=` behind a host that does not
/// exist, `[::ffff:127.0.0.1]`) was dropped. Each guard is checked on its own:
/// the URL form, the identity on the servers, and the name (live unreachable;
/// and the snapshot's source name). A target with another name on the same
/// server is still restored.
#[tokio::test]
async fn restore_refuses_other_spellings_of_the_live_server() {
    with_database("snap_spell", |url| async move {
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        if !client_tools_ok(&pool).await {
            return;
        }
        seed(&pool).await;
        let root = scratch("spell");
        let gh = DiskGh::new(&root.join("gh"), true);
        let rep = snapshot::snapshot_with(&pool, &gh, &options(&url, &root.join("store")))
            .await
            .expect("snapshot");
        let tag = rep.release.expect("tag");
        let port = snapshot::parse_pg_url(&url).expect("url").port;

        let live = sibling_db(&url, "live").await;
        let live_name = live.rsplit_once('/').expect("db").1.to_owned();
        let lp = PgPool::connect(&live).await.expect("live");
        sqlx::raw_sql("CREATE TABLE keep_me (x int); INSERT INTO keep_me VALUES (1)")
            .execute(&lp)
            .await
            .expect("marker");
        lp.close().await;

        let restore = |target: &str, live_url: Option<&str>| {
            let mut r = RestoreOptions::new(target, REPO, &root.join("work"));
            r.release = Some(tag.clone());
            r.replace = true;
            r.live_db_url = live_url.map(str::to_owned);
            // a guard that lets a refused target through fails at the start
            // of pg_restore, after --replace has dropped it (caught below)
            r.pg_restore_bin = root.join("no-such-pg_restore").display().to_string();
            r
        };
        let downloads = gh.state().downloads;

        // 1. the URL form: ?hostaddr= behind a host that does not exist
        let probe = format!(
            "{}?hostaddr=127.0.0.1",
            respell(&live, "not-live.invalid", Some(port))
        );
        for live_url in [Some(live.as_str()), None] {
            let err = snapshot::restore_with(&gh, &restore(&probe, live_url))
                .await
                .expect_err("?hostaddr=");
            let msg = format!("{err:#}");
            assert!(msg.contains("?hostaddr="), "{msg}");
            assert!(
                !msg.contains("not-live.invalid"),
                "the URL was echoed: {msg}"
            );
        }
        assert_eq!(marker(&live).await, 1);

        // 2. identity: [::ffff:127.0.0.1] is the live server
        let mapped = respell(&live, "[::ffff:127.0.0.1]", None);
        let err = snapshot::restore_with(&gh, &restore(&mapped, Some(&live)))
            .await
            .expect_err("the live database by another spelling");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("the same running server")
                && msg.contains(&format!("--i-understand-this-drops {live_name}")),
            "{msg}"
        );
        assert_eq!(marker(&live).await, 1);
        let a = snapshot::database_identity(&mapped).await.expect("id");
        let b = snapshot::database_identity(&live).await.expect("id");
        assert!(a.same_as(&b), "{a:?} vs {b:?}");
        assert!(!a.same_as(&snapshot::database_identity(&url).await.expect("id")));

        // 3. the name alone: the live URL cannot be reached
        let unreachable = respell(&live, "127.0.0.1", Some(1));
        let err = snapshot::restore_with(&gh, &restore(&mapped, Some(&unreachable)))
            .await
            .expect_err("the live database's name");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("the live database's name")
                && msg.contains(&format!("--i-understand-this-drops {live_name}")),
            "{msg}"
        );
        assert_eq!(marker(&live).await, 1);

        // 4. the name of the snapshot's source, on another spelling, no live URL
        let src_mapped = respell(&url, "[::ffff:127.0.0.1]", None);
        let err = snapshot::restore_with(&gh, &restore(&src_mapped, None))
            .await
            .expect_err("the source database's name");
        let msg = format!("{err:#}");
        assert!(msg.contains("taken from"), "{msg}");
        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM catalog.licences WHERE id = 'test-licence'")
                .fetch_one(&pool)
                .await
                .expect("source untouched");
        assert_eq!(n, 1);
        assert_eq!(gh.state().downloads, downloads + 1, "only state.json");

        // allowed: another name on the same server, live reachable, then
        // again over it (--replace) with the live URL unreachable (a warning)
        let other = sibling_db(&url, "other").await;
        let other_mapped = respell(&other, "[::ffff:127.0.0.1]", None);
        for (target, live_url) in [(&other, &live), (&other_mapped, &unreachable)] {
            let mut r = restore(target, Some(live_url));
            r.pg_restore_bin =
                std::env::var(snapshot::ENV_PG_RESTORE).unwrap_or_else(|_| "pg_restore".to_owned());
            let rep = snapshot::restore_with(&gh, &r)
                .await
                .expect("another database on the same server");
            assert_eq!(
                rep.warnings.is_empty(),
                live_url == &live,
                "{:?}",
                rep.warnings
            );
        }
        let op = PgPool::connect(&other).await.expect("other");
        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM catalog.licences WHERE id = 'test-licence'")
                .fetch_one(&op)
                .await
                .expect("restored");
        assert_eq!(n, 1);
        op.close().await;
        drop_db(&other).await;
        assert_eq!(marker(&live).await, 1);
        drop_db(&live).await;
        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    })
    .await;
}

/// Review fix: `state.json`'s migration is read in the snapshot pg_dump
/// imports. A wrapper commits a new `_sqlx_migrations` row after that read
/// and right before the real pg_dump starts: the dump must not contain it,
/// and the restored database's newest migration equals the recorded one.
#[tokio::test]
async fn a_migration_committed_during_the_run_is_neither_dumped_nor_recorded() {
    with_database("snap_race", |url| async move {
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        if !client_tools_ok(&pool).await {
            return;
        }
        let before: i64 =
            sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success")
                .fetch_one(&pool)
                .await
                .expect("max migration");
        let root = scratch("race");
        std::fs::create_dir_all(root.join("bin")).expect("bin");
        let real = std::env::var(snapshot::ENV_PG_DUMP).unwrap_or_else(|_| "pg_dump".to_owned());
        let psql = Path::new(&real)
            .parent()
            .map_or_else(|| "psql".to_owned(), |d| d.join("psql").display().to_string());
        let wrapper = root.join("bin").join("pg_dump");
        std::fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do if [ \"$prev\" = --dbname ]; then url=\"$a\"; fi; prev=\"$a\"; done\n\
                 case \"$1\" in --version) exec '{real}' \"$@\";; esac\n\
                 '{psql}' -X -q -v ON_ERROR_STOP=1 -d \"$url\" -c \"INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) VALUES ({late}, 'late', true, '\\\\x00', 0)\" || exit 3\n\
                 exec '{real}' \"$@\"\n",
                late = before + 1000
            ),
        )
        .expect("wrapper");
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))
                .expect("chmod");
        }
        let gh = DiskGh::new(&root.join("gh"), true);
        let mut o = options(&url, &root.join("store"));
        o.pg_dump_bin = wrapper.display().to_string();
        let rep = snapshot::snapshot_with(&pool, &gh, &o)
            .await
            .expect("snapshot");
        let tag = rep.release.expect("tag");
        // the row did commit on the source while the run was going
        let now: i64 = sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations")
            .fetch_one(&pool)
            .await
            .expect("max migration");
        assert_eq!(now, before + 1000);
        assert_eq!(
            gh.manifest(&tag)["max_migration"],
            serde_json::json!(before)
        );

        let target = sibling_db(&url, "race_target").await;
        let mut r = RestoreOptions::new(&target, REPO, &root.join("work"));
        r.release = Some(tag);
        snapshot::restore_with(&gh, &r).await.expect("restore");
        let tp = PgPool::connect(&target).await.expect("target");
        let restored: i64 = sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations")
            .fetch_one(&tp)
            .await
            .expect("restored max migration");
        tp.close().await;
        drop_db(&target).await;
        assert_eq!(restored, before, "the dump holds a migration state.json does not record");
        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    })
    .await;
}

// ── to a directory and back, without GitHub (T7b) ──────────────────────────

/// `snapshot --to-dir` writes the same parts and `state.json` a release
/// would hold, records nothing in `ops.backups`, and `restore-snapshot
/// --from-dir` restores them (every table equal, `ops.run_events` empty)
/// without touching the directory.
#[tokio::test]
async fn a_snapshot_directory_round_trips_without_github() {
    with_database("snap_dir", |url| async move {
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        if !client_tools_ok(&pool).await {
            return;
        }
        seed(&pool).await;
        let backups_before: i64 = sqlx::query_scalar("SELECT count(*) FROM ops.backups")
            .fetch_one(&pool)
            .await
            .expect("backups");
        let root = scratch("dir");
        let out = root.join("snap");
        let rep = snapshot::snapshot_to_dir(&options(&url, &root.join("unused")), &out)
            .await
            .expect("snapshot to dir");
        assert_eq!(rep.status, "done");
        assert_eq!(rep.release.as_deref(), Some("state-20261208"));
        assert!(rep.parts.len() >= 2, "{} part(s)", rep.parts.len());
        let manifest: snapshot::Manifest =
            serde_json::from_slice(&std::fs::read(out.join(MANIFEST)).expect("state.json"))
                .expect("manifest");
        assert_eq!(manifest.parts, rep.parts);
        assert_eq!(manifest.bytes, rep.bytes);
        assert_eq!(manifest.excluded_table_data, vec!["ops.run_events"]);
        let mut names: Vec<String> = std::fs::read_dir(&out)
            .expect("out")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let mut want: Vec<String> = rep.parts.iter().map(|p| p.name.clone()).collect();
        want.push(MANIFEST.to_owned());
        want.sort();
        assert_eq!(names, want, "only the parts and state.json");
        let backups_after: i64 = sqlx::query_scalar("SELECT count(*) FROM ops.backups")
            .fetch_one(&pool)
            .await
            .expect("backups");
        assert_eq!(
            backups_after, backups_before,
            "a local copy is not a backup"
        );
        let before = counts(&pool).await;

        let target = sibling_db(&url, "dir_target").await;
        // GitHub is never asked: the repository and work dir are nonsense
        let mut ropts = RestoreOptions::new(&target, "", &root.join("no-such-work-dir"));
        ropts.live_db_url = Some(url.clone());
        let rr = snapshot::restore_from_dir(&out, &ropts)
            .await
            .expect("restore from dir");
        assert_eq!(rr.release, "state-20261208");
        assert_eq!(
            rr.from_dir.as_deref(),
            Some(out.display().to_string().as_str())
        );
        assert!(rr.repo.is_empty());
        assert!(!root.join("no-such-work-dir").exists());
        let tpool = PgPool::connect(&target).await.expect("target");
        let after = counts(&tpool).await;
        for (t, n) in &before {
            if t == "ops.run_events" {
                continue;
            }
            assert_eq!(after.get(t), Some(n), "{t}");
        }
        assert_eq!(after.get("ops.run_events"), Some(&0));
        tpool.close().await;
        drop_db(&target).await;

        // the directory is the operator's: still complete, and verifies again
        for p in &rep.parts {
            assert!(out.join(&p.name).is_file(), "{} removed", p.name);
        }
        assert!(out.join(MANIFEST).is_file());
        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    })
    .await;
}

/// A changed or missing part, or another release than asked, is refused
/// before the target is dropped or `pg_restore` starts; `--to-dir` refuses a
/// non-empty directory and leaves nothing behind when the dump fails.
#[tokio::test]
async fn a_snapshot_directory_is_verified_before_anything_is_dropped() {
    with_database("snap_dirbad", |url| async move {
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        if !client_tools_ok(&pool).await {
            return;
        }
        seed(&pool).await;
        let root = scratch("dirbad");

        // a non-empty directory is refused and left alone
        let busy = root.join("busy");
        std::fs::create_dir_all(&busy).expect("busy");
        std::fs::write(busy.join("keep.txt"), b"mine").expect("keep");
        let err = snapshot::snapshot_to_dir(&options(&url, &root), &busy)
            .await
            .expect_err("non-empty");
        assert!(format!("{err:#}").contains("is not empty"), "{err:#}");
        assert_eq!(std::fs::read(busy.join("keep.txt")).expect("keep"), b"mine");

        // a failed dump removes the directory it created
        let failed = root.join("failed");
        let mut bad = options(&url, &root);
        bad.pg_dump_bin = root.join("no-such-pg_dump").display().to_string();
        snapshot::snapshot_to_dir(&bad, &failed)
            .await
            .expect_err("no pg_dump");
        assert!(!failed.exists(), "a failed run left {}", failed.display());

        let out = root.join("snap");
        let rep = snapshot::snapshot_to_dir(&options(&url, &root), &out)
            .await
            .expect("snapshot to dir");
        let first = rep.parts.first().expect("a part").name.clone();
        let original = std::fs::read(out.join(&first)).expect("part");

        let target = sibling_db(&url, "dirbad_target").await;
        let tpool = PgPool::connect(&target).await.expect("target");
        sqlx::raw_sql("CREATE TABLE keep_me (x int); INSERT INTO keep_me VALUES (1)")
            .execute(&tpool)
            .await
            .expect("marker");
        tpool.close().await;
        let mut ropts = RestoreOptions::new(&target, "", &root);
        ropts.replace = true;
        // any start of pg_restore would fail with "starting …"
        ropts.pg_restore_bin = root.join("no-such-pg_restore").display().to_string();

        // one byte changed, same size
        let mut changed = original.clone();
        changed[100] ^= 0xff;
        std::fs::write(out.join(&first), &changed).expect("tamper");
        let msg = format!(
            "{:#}",
            snapshot::restore_from_dir(&out, &ropts)
                .await
                .expect_err("a changed part")
        );
        assert!(msg.contains(&first) && msg.contains("sha256"), "{msg}");

        // missing
        std::fs::remove_file(out.join(&first)).expect("remove");
        let msg = format!(
            "{:#}",
            snapshot::restore_from_dir(&out, &ropts)
                .await
                .expect_err("a missing part")
        );
        assert!(msg.contains(&first) && msg.contains("missing"), "{msg}");
        std::fs::write(out.join(&first), &original).expect("put back");

        // another release than asked
        let mut other = ropts.clone();
        other.release = Some("state-20200101".to_owned());
        let msg = format!(
            "{:#}",
            snapshot::restore_from_dir(&out, &other)
                .await
                .expect_err("another release")
        );
        assert!(msg.contains("not state-20200101"), "{msg}");

        let tpool = PgPool::connect(&target).await.expect("target");
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM keep_me")
            .fetch_one(&tpool)
            .await
            .expect("the target was not dropped");
        assert_eq!(n, 1);
        tpool.close().await;

        // put back, it restores over the marker with --replace
        let mut good = ropts.clone();
        good.pg_restore_bin = RestoreOptions::new(&target, "", &root).pg_restore_bin;
        let rr = snapshot::restore_from_dir(&out, &good)
            .await
            .expect("restore");
        assert!(rr.replaced);
        let tpool = PgPool::connect(&target).await.expect("target");
        let gone: Option<String> = sqlx::query_scalar("SELECT to_regclass('keep_me')::text")
            .fetch_one(&tpool)
            .await
            .expect("regclass");
        assert_eq!(gone, None);
        tpool.close().await;
        drop_db(&target).await;
        pool.close().await;
        let _ = std::fs::remove_dir_all(&root);
    })
    .await;
}
