//! Database state snapshot in the private archive (batch 2, T6).
//!
//! A regular `pg_dump -Fc --no-owner` of the whole database, without the data
//! of `ops.run_events` (the event feed, which only grows and is not needed to
//! serve or rebuild), uploaded to release `state-YYYYMMDD` of the private
//! archive repository (`LANKA_ARCHIVE_PRIVATE_REPO`).
//!
//! - The dump never lies whole on the server's disk: `pg_dump`'s stdout is cut
//!   into parts of [`PART_BYTES`] (64 MiB); each part is written under
//!   `<scratch>/snapshot-<ts>/`, uploaded, verified and deleted before the next
//!   one is read, while `pg_dump` waits on its pipe. The scratch directory is
//!   the system's temporary one, which is a RAM disk (`/tmp`, 512 MB) in the
//!   worker's container, so a snapshot of any size uses no disk. It is removed
//!   when the run ends, whether it succeeded or failed.
//! - Before the dump starts the scratch directory must have room for two parts;
//!   otherwise the run reports `skipped: insufficient_disk` and changes nothing.
//! - [`ensure_private_repo`] runs before any GitHub write. Every part goes up
//!   with [`put_verified`] (GitHub's own SHA-256 digest must match), then the
//!   manifest `state.json` (parts, SHA-256, bytes, engine version, newest
//!   migration, `data_version`, excluded tables). The newest migration and
//!   `data_version` are read in the transaction whose snapshot `pg_dump`
//!   imports (`--snapshot`), so they describe exactly the dumped state.
//! - If the release does not list back with every asset matching after the
//!   upload, its `state.json` is deleted again: the release stays incomplete
//!   and a later run's retention removes it.
//! - Retention: only after the new release has been listed back and every
//!   asset matched, `state-*` releases older than it are deleted beyond the
//!   newest [`DEFAULT_KEEP`] complete ones (`LANKA_ARCHIVE_SNAPSHOT_KEEP`).
//!   Older incomplete releases (no `state.json`, from a failed run) go too.
//!   Nothing newer than the new release is ever touched.
//! - A row in `ops.backups` (`kind = 'pg'`, `detail.target = "archive-private"`).
//!
//! [`restore_with`] is the way back: it downloads every part with
//! [`download_file_verified`] (SHA-256 and size from `state.json`), checks the
//! whole dump's SHA-256 before anything is dropped or `pg_restore` starts (and
//! again while streaming the parts into `pg_restore --no-owner
//! --single-transaction`, before its input ends), and refuses:
//! - a maintenance database (`postgres`, `template0`, `template1`), always;
//! - a target URL whose server libpq could resolve differently from its host
//!   (`?hostaddr=`, `?service=`, a list of hosts) and any restore while
//!   `PGHOSTADDR` or `PGSERVICE` is set, always;
//! - unless `--i-understand-this-drops <dbname>` repeats the target's name:
//!   the live database (`DATABASE_URL`), identified on the servers themselves
//!   (postmaster start time, the database's oid and name, the cluster's
//!   system identifier when readable), not by how the URLs spell the host;
//!   and any target whose database name is the live database's name or the
//!   name of the database the snapshot was taken from, on whatever host;
//! - a target database that already has tables, unless `replace` is set.
//!
//! [`snapshot_to_dir`] and [`restore_from_dir`] are the same two halves
//! without GitHub (`lanka archive snapshot --to-dir`, `restore-snapshot
//! --from-dir`): the parts and `state.json` in a local directory, verified
//! the same way, for restore drills and for hosts that must not upload.
//!
//! The database name, user and password are read as libpq reads the URL
//! (`?dbname=`, `?user=`, `?password=` override the URL's parts); a password
//! goes to `pg_dump`/`pg_restore` as `PGPASSWORD`, never in their arguments.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::Mutex;

use super::private::{download_file_verified, ensure_private_repo};
use crate::docs::gh::{Asset, Gh, Release};
use crate::docs::mirror::{RelState, gh_err, put_verified, sha_file};

/// How often the archive job takes a snapshot (ISO 8601 duration such as
/// `P7D`); unset or empty = never (the default).
pub const ENV_EVERY: &str = "LANKA_ARCHIVE_SNAPSHOT_EVERY";
/// How many complete `state-*` releases to keep (default [`DEFAULT_KEEP`]).
pub const ENV_KEEP: &str = "LANKA_ARCHIVE_SNAPSHOT_KEEP";
/// Database the archive job dumps (default: `DATABASE_URL`), as the read-only
/// role `lanka_snapshot` (migration 0030; the owner sets its password).
pub const ENV_DATABASE_URL: &str = "LANKA_ARCHIVE_SNAPSHOT_DATABASE_URL";
/// The `pg_dump` and `pg_restore` binaries (defaults `pg_dump`, `pg_restore`).
pub const ENV_PG_DUMP: &str = "LANKA_PG_DUMP_BIN";
pub const ENV_PG_RESTORE: &str = "LANKA_PG_RESTORE_BIN";

pub const DEFAULT_KEEP: usize = 4;
/// 64 MiB: one part at a time fits easily in the worker's `/tmp` (RAM).
pub const PART_BYTES: u64 = 64 * 1024 * 1024;
/// GitHub takes 1,000 assets per release; `state.json` is one of them.
const MAX_PARTS: usize = 999;
/// Release tags are `state-YYYYMMDD`, `state-YYYYMMDD-2`, …
pub const TAG_PREFIX: &str = "state-";
/// The manifest asset; a release without it is incomplete.
pub const MANIFEST: &str = "state.json";
/// Tables whose rows are left out of the dump (their definitions stay).
pub const EXCLUDED_TABLE_DATA: &[&str] = &["ops.run_events"];
/// Free disk [`snapshot_to_dir`] needs before its dump starts, as a multiple of
/// `pg_database_size` (it keeps every part).
pub const FREE_FACTOR: f64 = 1.5;

// ── settings ───────────────────────────────────────────────────────────────

/// Parses an ISO 8601 duration (`P7D`, `P1W`, `PT12H`, `P1DT6H30M`). Empty
/// means off (`None`). Years and months are refused (their length varies).
pub fn parse_every(v: &str) -> Result<Option<chrono::Duration>> {
    let s = v.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let upper = s.to_ascii_uppercase();
    let body = upper
        .strip_prefix('P')
        .with_context(|| format!("{ENV_EVERY}={s:?}: expected an ISO 8601 duration such as P7D"))?;
    let mut secs: i64 = 0;
    let mut num = String::new();
    let mut in_time = false;
    let mut any = false;
    for c in body.chars() {
        match c {
            '0'..='9' => num.push(c),
            'T' if !in_time && num.is_empty() => in_time = true,
            'W' | 'D' | 'H' | 'M' | 'S' => {
                let n: i64 = num
                    .parse()
                    .with_context(|| format!("{ENV_EVERY}={s:?}: a number must precede {c}"))?;
                num.clear();
                let unit = match (c, in_time) {
                    ('W', false) => 7 * 86_400,
                    ('D', false) => 86_400,
                    ('H', true) => 3_600,
                    ('M', true) => 60,
                    ('S', true) => 1,
                    ('M', false) => bail!("{ENV_EVERY}={s:?}: months are not supported, use days"),
                    _ => bail!("{ENV_EVERY}={s:?}: unexpected {c}"),
                };
                secs = secs
                    .checked_add(n.checked_mul(unit).context("duration overflow")?)
                    .context("duration overflow")?;
                any = true;
            }
            _ => bail!("{ENV_EVERY}={s:?}: unexpected {c:?} (years are not supported)"),
        }
    }
    ensure!(
        any && num.is_empty(),
        "{ENV_EVERY}={s:?}: expected an ISO 8601 duration such as P7D"
    );
    ensure!(secs > 0, "{ENV_EVERY}={s:?}: must be longer than zero");
    Ok(Some(chrono::Duration::seconds(secs)))
}

/// `LANKA_ARCHIVE_SNAPSHOT_KEEP`, at least 1.
#[must_use]
pub fn parse_keep(v: Option<&str>) -> usize {
    match v.map(str::trim).filter(|s| !s.is_empty()) {
        None => DEFAULT_KEEP,
        Some(s) => match s.parse::<usize>() {
            Ok(n) if n >= 1 => n,
            _ => {
                tracing::warn!(
                    value = s,
                    default = DEFAULT_KEEP,
                    "{ENV_KEEP}: expected a whole number of at least 1; using the default"
                );
                DEFAULT_KEEP
            }
        },
    }
}

/// The snapshot settings of the archive job.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SnapshotSettings {
    /// `None` = off.
    pub every: Option<chrono::Duration>,
    /// The setting could not be read (the job reports it as an error).
    pub invalid: Option<String>,
    pub keep: usize,
    pub db_url: Option<String>,
}

impl std::fmt::Debug for SnapshotSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SnapshotSettings")
            .field("every", &self.every)
            .field("invalid", &self.invalid)
            .field("keep", &self.keep)
            .field("db_url", &self.db_url.as_deref().map(redact_url))
            .finish()
    }
}

impl SnapshotSettings {
    #[must_use]
    pub fn from_env() -> Self {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        Self::from_values(
            var(ENV_EVERY).as_deref(),
            var(ENV_KEEP).as_deref(),
            var(ENV_DATABASE_URL)
                .or_else(|| var("DATABASE_URL"))
                .as_deref(),
        )
    }

    #[must_use]
    pub fn from_values(every: Option<&str>, keep: Option<&str>, db_url: Option<&str>) -> Self {
        let (every, invalid) = match parse_every(every.unwrap_or_default()) {
            Ok(e) => (e, None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        Self {
            every,
            invalid,
            keep: parse_keep(keep),
            db_url: db_url
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        }
    }

    /// Off unless a valid interval is set.
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.every.is_some()
    }
}

// ── names ──────────────────────────────────────────────────────────────────

/// The date and sequence of a `state-YYYYMMDD[-n]` tag; `None` for any other tag.
#[must_use]
pub fn tag_key(tag: &str) -> Option<(NaiveDate, u32)> {
    let rest = tag.strip_prefix(TAG_PREFIX)?;
    let (date, n) = match rest.split_once('-') {
        Some((d, n)) => (d, n.parse::<u32>().ok().filter(|n| *n >= 2)?),
        None => (rest, 1),
    };
    if date.len() != 8 || !date.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((NaiveDate::parse_from_str(date, "%Y%m%d").ok()?, n))
}

fn tag_for(date: NaiveDate, n: u32) -> String {
    if n <= 1 {
        format!("{TAG_PREFIX}{}", date.format("%Y%m%d"))
    } else {
        format!("{TAG_PREFIX}{}-{n}", date.format("%Y%m%d"))
    }
}

/// Asset name of part `i` (`lanka-state.dump.000`, …).
#[must_use]
pub fn part_name(i: usize) -> String {
    format!("lanka-state.dump.{i:03}")
}

// ── the manifest ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartEntry {
    pub name: String,
    pub sha256: String,
    pub bytes: u64,
}

/// `state.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    pub release: String,
    pub created_at: DateTime<Utc>,
    pub engine_version: String,
    pub max_migration: Option<i64>,
    pub data_version: Option<String>,
    pub database: String,
    /// Host and port the dump was taken from (as in the snapshot's URL,
    /// normalised; no credentials). Informational: a restore into a database
    /// named [`Manifest::database`] needs `--i-understand-this-drops` on any
    /// host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_port: Option<u16>,
    pub database_bytes: i64,
    pub pg_dump: String,
    pub server_version: String,
    pub dump_format: String,
    pub excluded_table_data: Vec<String>,
    /// SHA-256 and size of the whole dump (the parts concatenated).
    pub sha256: String,
    pub bytes: u64,
    pub parts: Vec<PartEntry>,
}

// ── a state release on GitHub ──────────────────────────────────────────────

/// One `state-*` release as listed from GitHub.
#[derive(Debug, Clone)]
pub struct StateRelease {
    pub release: Release,
    pub key: (NaiveDate, u32),
    pub assets: Vec<Asset>,
}

impl StateRelease {
    fn manifest_asset(&self) -> Option<&Asset> {
        self.assets
            .iter()
            .find(|a| a.name == MANIFEST && a.state == "uploaded")
    }

    /// Has its manifest (the last asset a run uploads).
    #[must_use]
    pub fn complete(&self) -> bool {
        self.manifest_asset().is_some()
    }
}

/// Every `state-YYYYMMDD[-n]` release with its assets, oldest first.
pub async fn list_state_releases(gh: &dyn Gh) -> Result<Vec<StateRelease>> {
    let mut out = Vec::new();
    for r in gh.list_releases().await.map_err(gh_err)? {
        let Some(key) = tag_key(&r.tag_name) else {
            continue;
        };
        let assets = gh.list_assets(r.id).await.map_err(gh_err)?;
        out.push(StateRelease {
            release: r,
            key,
            assets,
        });
    }
    out.sort_by_key(|s| s.key);
    Ok(out)
}

/// The tags to delete once `new_key` has verified: state releases older than
/// it that are incomplete, or complete but beyond the newest `keep` complete
/// ones (the new one counts). Never anything at or after `new_key`.
#[must_use]
pub fn retention_plan(
    releases: &[(String, (NaiveDate, u32), bool)],
    new_key: (NaiveDate, u32),
    keep: usize,
) -> Vec<String> {
    let keep = keep.max(1);
    let mut older_complete: Vec<&(String, (NaiveDate, u32), bool)> = releases
        .iter()
        .filter(|(_, k, complete)| *complete && *k < new_key)
        .collect();
    older_complete.sort_by_key(|r| std::cmp::Reverse(r.1));
    let mut del: Vec<String> = older_complete
        .iter()
        .skip(keep - 1)
        .map(|r| r.0.clone())
        .collect();
    del.extend(
        releases
            .iter()
            .filter(|(_, k, complete)| !*complete && *k < new_key)
            .map(|r| r.0.clone()),
    );
    del.sort();
    del
}

// ── options and report ─────────────────────────────────────────────────────

#[derive(Clone)]
pub struct SnapshotOptions {
    /// The database to dump (its password goes to `pg_dump` as `PGPASSWORD`,
    /// never on the command line).
    pub db_url: String,
    /// The private archive repository, `owner/name`.
    pub repo: String,
    /// Where the one part being uploaded lies, in `snapshot-<ts>-<pid>/`.
    pub scratch_root: PathBuf,
    pub keep: usize,
    pub dry_run: bool,
    /// The job's interval: skip while the newest complete snapshot is younger.
    /// `None` = run now (the CLI).
    pub every: Option<chrono::Duration>,
    pub part_bytes: u64,
    pub pg_dump_bin: String,
    /// Measured free space override (tests).
    pub free_bytes: Option<u64>,
    /// The time the run counts as (tests); default now.
    pub now: Option<DateTime<Utc>>,
}

impl std::fmt::Debug for SnapshotOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SnapshotOptions")
            .field("db_url", &redact_url(&self.db_url))
            .field("repo", &self.repo)
            .field("scratch_root", &self.scratch_root)
            .field("keep", &self.keep)
            .field("dry_run", &self.dry_run)
            .field("every", &self.every)
            .field("part_bytes", &self.part_bytes)
            .field("pg_dump_bin", &self.pg_dump_bin)
            .field("free_bytes", &self.free_bytes)
            .field("now", &self.now)
            .finish()
    }
}

impl SnapshotOptions {
    #[must_use]
    pub fn new(db_url: &str, repo: &str, scratch_root: &Path) -> Self {
        Self {
            db_url: db_url.to_owned(),
            repo: repo.to_owned(),
            scratch_root: scratch_root.to_path_buf(),
            keep: DEFAULT_KEEP,
            dry_run: false,
            every: None,
            part_bytes: PART_BYTES,
            pg_dump_bin: std::env::var(ENV_PG_DUMP)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| "pg_dump".to_owned()),
            free_bytes: None,
            now: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SnapshotReport {
    /// `done`, `dry_run` or `skipped`.
    pub status: String,
    /// Why it was skipped: `not_due` or `insufficient_disk`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    pub repo: String,
    pub release: Option<String>,
    pub newest_before: Option<String>,
    pub database_bytes: i64,
    pub free_bytes: u64,
    pub need_bytes: u64,
    pub bytes: u64,
    pub parts: Vec<PartEntry>,
    /// Releases deleted by retention (or that would be, in a dry run).
    pub pruned: Vec<String>,
    pub seconds: f64,
    pub message: String,
}

// ── helpers ────────────────────────────────────────────────────────────────

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (
                char::from(b[i + 1]).to_digit(16),
                char::from(b[i + 2]).to_digit(16),
            )
        {
            out.push(u8::try_from(h * 16 + l).unwrap_or(b'?'));
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A `postgres://` URL as libpq (and sqlx) read it: the query parameters
/// `dbname`, `user`, `password`, `host` and `port` override the parts of the
/// URL itself.
#[derive(Clone, PartialEq, Eq)]
pub struct PgUrl {
    /// The URL without any password (neither in the user info nor as
    /// `?password=`): safe for a command line and a log.
    pub conn: String,
    /// The decoded password, for `PGPASSWORD`.
    pub password: Option<String>,
    /// Lower case; `127.0.0.1`, `::1`, an empty host and a socket directory
    /// all read as `localhost`.
    pub host: String,
    pub port: u16,
    /// The database the connection opens.
    pub dbname: String,
}

impl std::fmt::Debug for PgUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgUrl")
            .field("conn", &self.conn)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("host", &self.host)
            .field("port", &self.port)
            .field("dbname", &self.dbname)
            .finish()
    }
}

/// Refuses a restore target whose server is not simply its host: libpq (and
/// sqlx) connect to `?hostaddr=` whatever the host says, `?service=` and
/// `PGSERVICE` read host and port from a service file, `PGHOSTADDR` applies to
/// every connection, and a list of hosts connects to whichever answers. The
/// URL is never quoted (it may hold a password).
pub fn check_target_url(url: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<()> {
    for k in ["PGHOSTADDR", "PGSERVICE"] {
        ensure!(
            env(k).is_none_or(|v| v.trim().is_empty()),
            "refusing to restore while {k} is set in the environment: it can point the connection at another server than the target URL names; unset it"
        );
    }
    let u = reqwest::Url::parse(url)
        .map_err(|e| anyhow!("the restore target is not a valid URL ({e})"))?;
    ensure!(
        !u.host_str().unwrap_or_default().contains(','),
        "refusing to restore: the target URL lists several hosts; name exactly one"
    );
    for (k, v) in u.query_pairs() {
        match &*k {
            "hostaddr" | "service" => bail!(
                "refusing to restore: the target URL sets ?{k}=, which can point the connection at another server than its host; name the server by host and port only"
            ),
            "host" | "port" if v.contains(',') => {
                bail!("refusing to restore: the target URL lists several hosts; name exactly one");
            }
            _ => {}
        }
    }
    Ok(())
}

/// Who a connection really reached, as the server reports it: the same
/// server and database give the same identity however the URL spells the
/// host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbIdentity {
    /// `pg_postmaster_start_time()` as epoch seconds (exact text).
    pub started: String,
    /// The database's oid in `pg_database`.
    pub oid: i64,
    /// `current_database()`.
    pub datname: String,
    /// `pg_control_system().system_identifier`, when the role may read it.
    pub system_identifier: Option<String>,
}

impl DbIdentity {
    /// The same database of the same running server.
    #[must_use]
    pub fn same_as(&self, other: &Self) -> bool {
        self.started == other.started
            && self.oid == other.oid
            && self.datname == other.datname
            && match (&self.system_identifier, &other.system_identifier) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            }
    }
}

/// The [`DbIdentity`] of the database `db_url` connects to.
pub async fn database_identity(db_url: &str) -> Result<DbIdentity> {
    let p = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_secs(15))
        .connect(db_url)
        .await
        .context("connecting")?;
    let id = identity_of(&p).await;
    p.close().await;
    id
}

async fn identity_of(p: &PgPool) -> Result<DbIdentity> {
    let (started, oid, datname): (String, i64, String) = sqlx::query_as(
        "SELECT extract(epoch FROM pg_postmaster_start_time())::text,
                (SELECT oid::bigint FROM pg_database WHERE datname = current_database()),
                current_database()::text",
    )
    .fetch_one(p)
    .await
    .context("reading the server's identity")?;
    let readable: bool =
        sqlx::query_scalar("SELECT has_function_privilege('pg_control_system()', 'EXECUTE')")
            .fetch_one(p)
            .await
            .unwrap_or(false);
    let system_identifier = if readable {
        sqlx::query_scalar("SELECT system_identifier::text FROM pg_control_system()")
            .fetch_one(p)
            .await
            .ok()
    } else {
        None
    };
    Ok(DbIdentity {
        started,
        oid,
        datname,
        system_identifier,
    })
}

fn normalise_host(h: &str) -> String {
    let h = h.trim().trim_start_matches('[').trim_end_matches(']');
    let h = h.to_ascii_lowercase();
    if h.is_empty() || h.starts_with('/') || matches!(h.as_str(), "localhost" | "127.0.0.1" | "::1")
    {
        "localhost".to_owned()
    } else {
        h
    }
}

/// Reads a `postgres://` URL the way libpq does (see [`PgUrl`]). Errors never
/// quote the URL, which may hold a password.
pub fn parse_pg_url(url: &str) -> Result<PgUrl> {
    let mut u = reqwest::Url::parse(url)
        .map_err(|e| anyhow!("the database URL is not a valid URL ({e})"))?;
    ensure!(
        matches!(u.scheme(), "postgres" | "postgresql"),
        "the database URL must start with postgres://"
    );
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let mut password = u.password().map(percent_decode);
    let mut user = Some(u.username())
        .filter(|s| !s.is_empty())
        .map(percent_decode);
    let mut host = u.host_str().map(percent_decode);
    let mut port = u.port();
    let path = u.path().trim_start_matches('/');
    let mut dbname = Some(path).filter(|s| !s.is_empty()).map(percent_decode);
    let mut kept: Vec<(String, String)> = Vec::new();
    let mut had_query_password = false;
    for (k, v) in u.query_pairs() {
        match &*k {
            "password" => {
                password = Some(v.into_owned());
                had_query_password = true;
                continue;
            }
            "dbname" => dbname = Some(v.to_string()),
            "user" => user = Some(v.to_string()),
            "host" => host = Some(v.to_string()),
            "port" => {
                port = Some(
                    v.parse()
                        .map_err(|_| anyhow!("the database URL has a bad ?port="))?,
                );
            }
            _ => {}
        }
        kept.push((k.into_owned(), v.into_owned()));
    }
    if u.password().is_some() {
        u.set_password(None)
            .map_err(|()| anyhow!("cannot remove the password from the database URL"))?;
    }
    if had_query_password {
        if kept.is_empty() {
            u.set_query(None);
        } else {
            u.query_pairs_mut().clear().extend_pairs(&kept);
        }
    }
    let host = normalise_host(
        &host
            .or_else(|| env("PGHOST"))
            .unwrap_or_else(|| "localhost".to_owned()),
    );
    let port = match port {
        Some(p) => p,
        None => env("PGPORT").and_then(|p| p.parse().ok()).unwrap_or(5432),
    };
    let dbname = dbname
        .or_else(|| env("PGDATABASE"))
        .or(user)
        .or_else(|| env("PGUSER"))
        .context("the database URL names no database")?;
    ensure!(
        !dbname.contains('/'),
        "the database URL names no single database"
    );
    Ok(PgUrl {
        conn: u.to_string(),
        password,
        host,
        port,
        dbname,
    })
}

/// Splits the password out of a `postgres://` URL: the URL without it (for
/// the command line; also without `?password=`) and the decoded password (for
/// `PGPASSWORD`).
pub fn split_password(url: &str) -> Result<(String, Option<String>)> {
    let p = parse_pg_url(url)?;
    Ok((p.conn, p.password))
}

/// The URL with any password replaced by `<redacted>`, for `Debug` output.
#[must_use]
pub fn redact_url(url: &str) -> String {
    let Ok(mut u) = reqwest::Url::parse(url) else {
        return "<unparsed database URL>".to_owned();
    };
    if u.password().is_some() && u.set_password(Some("redacted")).is_err() {
        return "<unparsed database URL>".to_owned();
    }
    if u.query_pairs().any(|(k, _)| k == "password") {
        let pairs: Vec<(String, String)> = u
            .query_pairs()
            .map(|(k, v)| {
                let v = if k == "password" {
                    "redacted".to_owned()
                } else {
                    v.into_owned()
                };
                (k.into_owned(), v)
            })
            .collect();
        u.query_pairs_mut().clear().extend_pairs(&pairs);
    }
    u.to_string()
}

/// Free bytes on the filesystem holding `path` (or its nearest existing ancestor).
pub fn free_bytes(path: &Path) -> Result<u64> {
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            bail!("no existing directory above {}", path.display());
        }
    }
    let st = nix::sys::statvfs::statvfs(&probe)
        .with_context(|| format!("statvfs {}", probe.display()))?;
    #[allow(clippy::useless_conversion)]
    Ok(u64::from(st.blocks_available()).saturating_mul(u64::from(st.fragment_size())))
}

/// The major version in `pg_dump (PostgreSQL) 18.1 (Debian …)`.
fn major_of(version_line: &str) -> Option<u32> {
    let after = version_line
        .split(')')
        .nth(1)
        .unwrap_or(version_line)
        .trim();
    after
        .split(|c: char| !c.is_ascii_digit())
        .find(|p| !p.is_empty())?
        .parse()
        .ok()
}

async fn tool_version(bin: &str) -> Result<String> {
    let o = Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .await
        .with_context(|| {
            format!("running {bin} --version (is the PostgreSQL client installed?)")
        })?;
    ensure!(o.status.success(), "{bin} --version failed");
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_owned())
}

/// Removes the directory when dropped (success, error or panic).
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(dir = %self.0.display(), error = %e, "could not remove snapshot scratch directory");
        }
    }
}

async fn read_tail(mut r: impl tokio::io::AsyncRead + Unpin) -> String {
    let mut buf = Vec::new();
    let _ = r.read_to_end(&mut buf).await;
    let s = String::from_utf8_lossy(&buf);
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(20)..].join("\n")
}

/// What happens to a part once it is complete in the directory.
enum PartSink<'a> {
    /// It stays there ([`snapshot_to_dir`]).
    Keep,
    /// It goes to the release, verified, and its local copy is deleted.
    Upload(Upload<'a>),
}

impl PartSink<'_> {
    async fn take(&mut self, dir: &Path, part: &PartEntry) -> Result<()> {
        let Self::Upload(up) = self else {
            return Ok(());
        };
        let path = dir.join(&part.name);
        up.put(&part.name, &path, &part.sha256, part.bytes).await?;
        tokio::fs::remove_file(&path)
            .await
            .with_context(|| format!("deleting {}", path.display()))
    }
}

/// The release a snapshot goes to. It is created with the first complete part,
/// so a dump that fails at once leaves nothing on GitHub.
struct Upload<'a> {
    gh: &'a dyn Gh,
    repo: &'a str,
    tag: &'a str,
    rel: Option<std::sync::Arc<Mutex<RelState>>>,
}

impl Upload<'_> {
    async fn put(&mut self, name: &str, path: &Path, sha: &str, bytes: u64) -> Result<()> {
        if self.rel.is_none() {
            self.rel = Some(self.open().await?);
        }
        let rel = self.rel.as_ref().context("release")?;
        put_verified(self.gh, rel, name, path, sha, bytes)
            .await
            .with_context(|| format!("uploading {name}"))?;
        Ok(())
    }

    async fn open(&self) -> Result<std::sync::Arc<Mutex<RelState>>> {
        let (gh, tag) = (self.gh, self.tag);
        // checked again right before the first write
        ensure_private_repo(gh, self.repo).await?;
        let release = match gh.release_by_tag(tag).await.map_err(gh_err)? {
            Some(r) => r,
            None => gh
                .create_release(
                    tag,
                    &format!("Database state {tag}"),
                    &format!(
                        "`pg_dump -Fc --no-owner` of the Lanka Data Layer database, without the rows of {}.\n\n\
                         Parts and checksums are listed in `{MANIFEST}`. Restore with `lanka archive restore-snapshot --release {tag}`.",
                        EXCLUDED_TABLE_DATA.join(", ")
                    ),
                )
                .await
                .map_err(gh_err)?,
        };
        let mut assets: std::collections::HashMap<String, Asset> = gh
            .list_assets(release.id)
            .await
            .map_err(gh_err)?
            .into_iter()
            .map(|a| (a.name.clone(), a))
            .collect();
        // a manifest left by an earlier attempt of this tag would mark it complete
        if let Some(old) = assets.remove(MANIFEST) {
            gh.delete_asset(old.id).await.map_err(gh_err)?;
        }
        Ok(std::sync::Arc::new(Mutex::new(RelState {
            release,
            assets,
        })))
    }
}

/// Closes a part's file, records it and hands it to the sink.
async fn finish_part(
    (mut f, h, len, name): (tokio::fs::File, Sha256, u64, String),
    dir: &Path,
    parts: &mut Vec<PartEntry>,
    sink: &mut PartSink<'_>,
) -> Result<()> {
    f.flush().await?;
    f.sync_all().await?;
    drop(f);
    let part = PartEntry {
        name,
        sha256: hex::encode(h.finalize()),
        bytes: len,
    };
    sink.take(dir, &part).await?;
    parts.push(part);
    Ok(())
}

/// Runs `pg_dump`, splits its stdout into parts of `part_bytes` in `dir` and
/// gives each to `sink` before the next one is read. Returns the parts and the
/// SHA-256 and size of the whole dump.
async fn dump_to_parts(
    bin: &str,
    db_url: &str,
    snapshot: &str,
    dir: &Path,
    part_bytes: u64,
    sink: &mut PartSink<'_>,
) -> Result<(Vec<PartEntry>, String, u64)> {
    ensure!(part_bytes > 0, "part size must be positive");
    let (conn, password) = split_password(db_url)?;
    let mut cmd = Command::new(bin);
    cmd.arg("--format=custom")
        .arg("--no-owner")
        .arg(format!("--snapshot={snapshot}"));
    for t in EXCLUDED_TABLE_DATA {
        cmd.arg(format!("--exclude-table-data={t}"));
    }
    cmd.arg("--dbname").arg(&conn);
    if let Some(p) = password {
        cmd.env("PGPASSWORD", p);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().with_context(|| format!("starting {bin}"))?;
    let mut stdout = child.stdout.take().context("pg_dump stdout")?;
    let stderr = child.stderr.take().context("pg_dump stderr")?;
    let err_task = tokio::spawn(read_tail(stderr));

    let mut parts: Vec<PartEntry> = Vec::new();
    let mut whole = Sha256::new();
    let mut total: u64 = 0;
    let mut buf = vec![0u8; 1 << 20];
    let mut cur: Option<(tokio::fs::File, Sha256, u64, String)> = None;
    let streamed: Result<()> = async {
        loop {
            let n = stdout
                .read(&mut buf)
                .await
                .context("reading pg_dump output")?;
            if n == 0 {
                break;
            }
            let mut chunk = &buf[..n];
            whole.update(chunk);
            total += n as u64;
            while !chunk.is_empty() {
                if cur.is_none() {
                    ensure!(
                        parts.len() < MAX_PARTS,
                        "the dump needs more than {MAX_PARTS} parts of {part_bytes} bytes, GitHub's limit for a release: raise PART_BYTES"
                    );
                    let name = part_name(parts.len());
                    let f = tokio::fs::File::create(dir.join(&name))
                        .await
                        .with_context(|| format!("creating {}", dir.join(&name).display()))?;
                    cur = Some((f, Sha256::new(), 0, name));
                }
                let (f, h, len, _) = cur.as_mut().context("current part")?;
                let room = usize::try_from(part_bytes - *len).unwrap_or(usize::MAX);
                let take = room.min(chunk.len());
                f.write_all(&chunk[..take])
                    .await
                    .context("writing a dump part")?;
                h.update(&chunk[..take]);
                *len += take as u64;
                chunk = &chunk[take..];
                if *len >= part_bytes {
                    let done = cur.take().context("current part")?;
                    finish_part(done, dir, &mut parts, sink).await?;
                }
            }
        }
        if let Some(done) = cur.take() {
            finish_part(done, dir, &mut parts, sink).await?;
        }
        Ok(())
    }
    .await;
    if streamed.is_err() {
        let _ = child.kill().await;
    }
    let status = child.wait().await.context("waiting for pg_dump")?;
    let err_tail = err_task.await.unwrap_or_default();
    streamed?;
    ensure!(
        status.success(),
        "pg_dump failed ({status}): {}",
        err_tail.trim()
    );
    ensure!(total > 0, "pg_dump wrote nothing");
    Ok((parts, hex::encode(whole.finalize()), total))
}

/// `pg_dump` needs SELECT on every table and sequence (and USAGE on their
/// schemas) as the role of `db_url`; checked before anything is written, so a
/// role such as `lanka_ingest` is refused with the list instead of failing
/// half-way.
pub async fn check_dump_privileges(db_url: &str) -> Result<()> {
    let p = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(db_url)
        .await
        .context("connecting with the snapshot's database URL")?;
    let mut missing: Vec<String> = sqlx::query_scalar(
        "SELECT n.nspname || '.' || c.relname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
          WHERE c.relkind IN ('r', 'p', 'S', 'm')
            AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg_toast%'
            AND NOT (has_schema_privilege(n.oid, 'USAGE') AND has_table_privilege(c.oid, 'SELECT'))
          ORDER BY 1",
    )
    .fetch_all(&p)
    .await
    .context("checking the dump role's privileges")?;
    // pg_read_all_data (migration 0030) does not cover large objects; the
    // schema has none, but one would fail pg_dump half-way, so it is refused
    // here too (has_largeobject_privilege exists from PostgreSQL 17)
    let unreadable_lobs: i64 = sqlx::query_scalar(
        "SELECT CASE WHEN to_regprocedure('pg_catalog.has_largeobject_privilege(oid, text)') IS NULL THEN 0
                ELSE (SELECT count(*) FROM pg_largeobject_metadata m
                       WHERE NOT has_largeobject_privilege(m.oid, 'SELECT')) END",
    )
    .fetch_one(&p)
    .await
    .context("checking the dump role's large object privileges")?;
    if unreadable_lobs > 0 {
        missing.push(format!("{unreadable_lobs} large object(s)"));
    }
    let who: String = sqlx::query_scalar("SELECT current_user::text")
        .fetch_one(&p)
        .await?;
    p.close().await;
    ensure!(
        missing.is_empty(),
        "the role {who} cannot read {} object(s) the dump needs ({}{}); set {ENV_DATABASE_URL} to the read-only role lanka_snapshot (migration 0030)",
        missing.len(),
        missing
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join(", "),
        if missing.len() > 8 { ", …" } else { "" }
    );
    Ok(())
}

struct DumpedMeta {
    database: String,
    max_migration: Option<i64>,
    data_version: Option<String>,
}

/// An open `REPEATABLE READ` transaction on the dump's connection whose
/// snapshot `pg_dump --snapshot` imports, so what `state.json` says about the
/// database is read from exactly the state that is dumped. It must stay open
/// until `pg_dump` has finished.
struct DumpSnapshot {
    conn: sqlx::PgConnection,
    id: String,
}

impl DumpSnapshot {
    /// Opens the transaction as the dump's role (the role
    /// [`check_dump_privileges`] has just cleared to read everything).
    async fn open(db_url: &str) -> Result<Self> {
        use sqlx::Connection;
        let mut conn = sqlx::PgConnection::connect(db_url)
            .await
            .context("connecting with the snapshot's database URL")?;
        sqlx::raw_sql("BEGIN ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut conn)
            .await
            .context("starting the dump's transaction")?;
        let id: String = sqlx::query_scalar("SELECT pg_export_snapshot()")
            .fetch_one(&mut conn)
            .await
            .context("exporting the dump's snapshot")?;
        Ok(Self { conn, id })
    }

    /// The database's name, newest migration and `data_version`, in the
    /// exported snapshot. A failed read of the migration fails the run.
    async fn meta(&mut self) -> Result<DumpedMeta> {
        let c = &mut self.conn;
        let database: String = sqlx::query_scalar("SELECT current_database()::text")
            .fetch_one(&mut *c)
            .await?;
        let max_migration: Option<i64> =
            sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success")
                .fetch_one(&mut *c)
                .await
                .context("reading the newest migration")?;
        // optional: a database without a published release has no row; a
        // failure must not abort the transaction the dump imports
        sqlx::raw_sql("SAVEPOINT data_version")
            .execute(&mut *c)
            .await?;
        let data_version: Option<String> =
            match sqlx::query_scalar("SELECT data_version::text FROM data.current_release")
                .fetch_optional(&mut *c)
                .await
            {
                Ok(v) => v.flatten(),
                Err(_) => {
                    sqlx::raw_sql("ROLLBACK TO SAVEPOINT data_version")
                        .execute(&mut *c)
                        .await?;
                    None
                }
            };
        Ok(DumpedMeta {
            database,
            max_migration,
            data_version,
        })
    }

    async fn close(mut self) {
        use sqlx::Connection;
        let _ = sqlx::raw_sql("COMMIT").execute(&mut self.conn).await;
        let _ = self.conn.close().await;
    }
}

/// Records the run in `ops.backups` (best effort for failures).
async fn record_backup(pool: &PgPool, ok: bool, detail: serde_json::Value) -> Result<()> {
    sqlx::query("INSERT INTO ops.backups (kind, ok, detail) VALUES ('pg', $1, $2)")
        .bind(ok)
        .bind(detail)
        .execute(pool)
        .await
        .context("recording the snapshot in ops.backups")?;
    Ok(())
}

// ── snapshot ───────────────────────────────────────────────────────────────

/// Takes a snapshot of `pool`'s database (dumped through `opts.db_url`) into
/// the private repository behind `gh`.
#[allow(clippy::too_many_lines)]
pub async fn snapshot_with(
    pool: &PgPool,
    gh: &dyn Gh,
    opts: &SnapshotOptions,
) -> Result<SnapshotReport> {
    let started = Instant::now();
    let now = opts.now.unwrap_or_else(Utc::now);
    let mut rep = SnapshotReport {
        repo: opts.repo.clone(),
        ..SnapshotReport::default()
    };

    // never a byte to a public repository
    ensure_private_repo(gh, &opts.repo).await?;

    let existing = list_state_releases(gh).await?;
    let newest = existing.iter().rev().find(|r| r.complete());
    rep.newest_before = newest.map(|r| r.release.tag_name.clone());
    if let (Some(every), Some(n)) = (opts.every, newest) {
        let taken = n
            .key
            .0
            .and_hms_opt(0, 0, 0)
            .map(|t| t.and_utc())
            .unwrap_or(now);
        // a run at the same hour each night must not slip a day: compare dates
        let due_on = (taken + every).date_naive();
        if now.date_naive() < due_on {
            rep.status = "skipped".to_owned();
            rep.skipped = Some("not_due".to_owned());
            rep.message = format!(
                "snapshot not due: {} is the newest, next on {due_on}",
                n.release.tag_name
            );
            rep.seconds = started.elapsed().as_secs_f64();
            return Ok(rep);
        }
    }

    let (db_name, db_bytes, server_version): (String, i64, String) = sqlx::query_as(
        "SELECT current_database()::text, pg_database_size(current_database()), current_setting('server_version')",
    )
    .fetch_one(pool)
    .await
    .context("reading the database size")?;
    rep.database_bytes = db_bytes;
    let tmp_root = &opts.scratch_root;
    rep.free_bytes = match opts.free_bytes {
        Some(f) => f,
        None => free_bytes(tmp_root)?,
    };
    rep.need_bytes = opts.part_bytes.saturating_mul(2);
    if rep.free_bytes < rep.need_bytes {
        rep.status = "skipped".to_owned();
        rep.skipped = Some("insufficient_disk".to_owned());
        rep.message = format!(
            "snapshot skipped: insufficient_disk ({} free under {}, {} needed for the part being uploaded)",
            human(rep.free_bytes),
            tmp_root.display(),
            human(rep.need_bytes)
        );
        tracing::warn!(
            free = rep.free_bytes,
            need = rep.need_bytes,
            "{}",
            rep.message
        );
        rep.seconds = started.elapsed().as_secs_f64();
        return Ok(rep);
    }

    // the tag: today's, or the next free sequence when today's is complete
    let today = now.date_naive();
    let mut n = 1u32;
    let tag = loop {
        let t = tag_for(today, n);
        match existing.iter().find(|r| r.release.tag_name == t) {
            Some(r) if r.complete() => n += 1,
            _ => break t,
        }
    };
    let new_key = tag_key(&tag).context("new tag")?;
    rep.release = Some(tag.clone());
    let as_rows: Vec<(String, (NaiveDate, u32), bool)> = existing
        .iter()
        .map(|r| (r.release.tag_name.clone(), r.key, r.complete()))
        .collect();

    // the PostgreSQL client must be able to dump this server
    let pg_dump_version = tool_version(&opts.pg_dump_bin).await?;
    let server_major: u32 = server_version
        .split(|c: char| !c.is_ascii_digit())
        .find(|p| !p.is_empty())
        .and_then(|p| p.parse().ok())
        .unwrap_or(0);
    let dump_major = major_of(&pg_dump_version).unwrap_or(0);
    ensure!(
        dump_major >= server_major,
        "{pg_dump_version} cannot dump PostgreSQL {server_version}: install the client of major version {server_major} (or set {ENV_PG_DUMP})"
    );

    check_dump_privileges(&opts.db_url).await?;

    if opts.dry_run {
        let mut planned = as_rows.clone();
        planned.push((tag.clone(), new_key, true));
        rep.pruned = retention_plan(&planned, new_key, opts.keep);
        rep.status = "dry_run".to_owned();
        rep.message = format!(
            "would dump {db_name} ({} on disk) into release {tag} of {}; would delete {} older release(s)",
            human(u64::try_from(db_bytes).unwrap_or(0)),
            opts.repo,
            rep.pruned.len()
        );
        rep.seconds = started.elapsed().as_secs_f64();
        return Ok(rep);
    }

    let outcome = async {
        tokio::fs::create_dir_all(tmp_root)
            .await
            .with_context(|| format!("creating {}", tmp_root.display()))?;
        let dir = tmp_root.join(format!(
            "snapshot-{}-{}",
            now.format("%Y%m%dT%H%M%S"),
            std::process::id()
        ));
        tokio::fs::create_dir(&dir)
            .await
            .with_context(|| format!("creating {}", dir.display()))?;
        let guard = TempDir(dir.clone());

        // read through the dump's own connection (the worker's pool role,
        // lanka_ingest, cannot read _sqlx_migrations; lanka_snapshot can) and
        // in the snapshot pg_dump imports: a migration committed meanwhile is
        // neither dumped nor recorded
        let mut snap = DumpSnapshot::open(&opts.db_url).await?;
        let meta = match snap.meta().await {
            Ok(m) => m,
            Err(e) => {
                snap.close().await;
                return Err(e);
            }
        };
        let mut sink = PartSink::Upload(Upload {
            gh,
            repo: &opts.repo,
            tag: &tag,
            rel: None,
        });
        let dumped = dump_to_parts(
            &opts.pg_dump_bin,
            &opts.db_url,
            &snap.id,
            &dir,
            opts.part_bytes,
            &mut sink,
        )
        .await;
        snap.close().await;
        let (parts, whole_sha, total) = dumped?;
        rep.parts.clone_from(&parts);
        rep.bytes = total;
        tracing::info!(release = %tag, bytes = total, parts = parts.len(), "database dumped and uploaded");

        let source = parse_pg_url(&opts.db_url)?;
        let manifest = Manifest {
            format: 1,
            release: tag.clone(),
            created_at: now,
            engine_version: lanka_core::ENGINE_VERSION.to_owned(),
            max_migration: meta.max_migration,
            data_version: meta.data_version,
            database: meta.database,
            source_host: Some(source.host),
            source_port: Some(source.port),
            database_bytes: db_bytes,
            pg_dump: pg_dump_version.clone(),
            server_version: server_version.clone(),
            dump_format: "custom".to_owned(),
            excluded_table_data: EXCLUDED_TABLE_DATA.iter().map(|s| (*s).to_owned()).collect(),
            sha256: whole_sha,
            bytes: total,
            parts: parts.clone(),
        };
        let mpath = dir.join(MANIFEST);
        tokio::fs::write(&mpath, serde_json::to_vec_pretty(&manifest)?)
            .await
            .context("writing state.json")?;
        let mp = mpath.clone();
        let (msha, mlen) = tokio::task::spawn_blocking(move || sha_file(&mp)).await??;

        // last: a release without its manifest is an incomplete snapshot
        let PartSink::Upload(mut up) = sink else {
            bail!("the snapshot has no release");
        };
        up.put(MANIFEST, &mpath, &msha, mlen).await?;
        let rel = up.rel.context("the snapshot has no release")?;
        let release = rel.lock().await.release.clone();

        // listed back: every asset must match before anything older is deleted
        let listed = gh.list_assets(release.id).await.map_err(gh_err)?;
        let bad = parts
            .iter()
            .map(|p| (p.name.as_str(), p.sha256.as_str(), p.bytes))
            .chain(std::iter::once((MANIFEST, msha.as_str(), mlen)))
            .find(|(name, sha, bytes)| {
                !listed
                    .iter()
                    .any(|a| a.name == *name && a.matches(sha, *bytes))
            });
        if let Some((name, _, _)) = bad {
            // the release must not look complete: without its state.json a
            // restore refuses it and a later run's retention deletes it
            let mut undo = String::new();
            for a in listed.iter().filter(|a| a.name == MANIFEST) {
                if let Err(e) = gh.delete_asset(a.id).await.map_err(gh_err) {
                    undo = format!(" (and its {MANIFEST} could not be deleted: {e:#})");
                }
            }
            bail!("{tag}/{name} does not verify on GitHub after the upload{undo}");
        }
        drop(guard);

        // retention, only now that the new snapshot has verified
        let now_listed = list_state_releases(gh).await?;
        let rows: Vec<(String, (NaiveDate, u32), bool)> = now_listed
            .iter()
            .map(|r| (r.release.tag_name.clone(), r.key, r.complete()))
            .collect();
        let doomed = retention_plan(&rows, new_key, opts.keep);
        for t in &doomed {
            if let Some(r) = now_listed.iter().find(|r| &r.release.tag_name == t) {
                gh.delete_release(r.release.id, t).await.map_err(gh_err)?;
                tracing::info!(release = %t, "old state snapshot deleted");
                rep.pruned.push(t.clone());
            }
        }
        anyhow::Ok(())
    }
    .await;

    rep.seconds = started.elapsed().as_secs_f64();
    match outcome {
        Ok(()) => {
            rep.status = "done".to_owned();
            rep.message = format!(
                "snapshot {tag}: {} in {} part(s) verified in {}; {} older release(s) deleted",
                human(rep.bytes),
                rep.parts.len(),
                opts.repo,
                rep.pruned.len()
            );
            record_backup(
                pool,
                true,
                json!({
                    "target": "archive-private", "repo": opts.repo, "release": tag,
                    "bytes": rep.bytes, "parts": rep.parts.len(), "pruned": rep.pruned,
                }),
            )
            .await?;
            Ok(rep)
        }
        Err(e) => {
            let msg = format!("{e:#}");
            if let Err(re) = record_backup(
                pool,
                false,
                json!({ "target": "archive-private", "repo": opts.repo, "release": tag, "error": msg }),
            )
            .await
            {
                tracing::warn!(error = %format!("{re:#}"), "could not record the failed snapshot");
            }
            Err(e.context(format!("snapshot {tag}")))
        }
    }
}

// ── snapshot to a directory ────────────────────────────────────────────────

/// Removes what [`snapshot_to_dir`] wrote when the run fails: the directory
/// itself when the run created it, else only the files it wrote there.
struct DirOutput {
    dir: PathBuf,
    created: bool,
    keep: bool,
}

impl Drop for DirOutput {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        if self.created {
            let _ = std::fs::remove_dir_all(&self.dir);
        } else if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let n = e.file_name();
                let n = n.to_string_lossy();
                if n == MANIFEST || n.starts_with("lanka-state.dump.") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
}

/// Dumps `opts.db_url` into `out` exactly as [`snapshot_with`] would upload
/// it (the same `pg_dump`, parts and `state.json`), without GitHub: no
/// repository is contacted, nothing is uploaded or deleted, and nothing is
/// recorded in `ops.backups` (a local copy is not an off-site backup). For
/// drills and for moving a state by hand; restore it with
/// [`restore_from_dir`] (`lanka archive restore-snapshot --from-dir`).
///
/// `out` must not exist or be an empty directory. When the run fails, what
/// it wrote is removed again (the directory too when the run created it).
/// `opts.repo`, `opts.scratch_root`, `opts.keep` and `opts.every` are not used.
#[allow(clippy::too_many_lines)]
pub async fn snapshot_to_dir(opts: &SnapshotOptions, out: &Path) -> Result<SnapshotReport> {
    let started = Instant::now();
    let now = opts.now.unwrap_or_else(Utc::now);
    let mut rep = SnapshotReport::default();

    let created = match std::fs::read_dir(out) {
        Ok(mut rd) => {
            ensure!(
                rd.next().is_none(),
                "{} is not empty: a snapshot directory must be new or empty",
                out.display()
            );
            false
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
        Err(e) => {
            return Err(
                anyhow!(e).context(format!("{} is not a readable directory", out.display()))
            );
        }
    };

    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(&opts.db_url)
        .await
        .context("connecting with the snapshot's database URL")?;
    let row: Result<(String, i64, String)> = sqlx::query_as(
        "SELECT current_database()::text, pg_database_size(current_database()), current_setting('server_version')",
    )
    .fetch_one(&pool)
    .await
    .context("reading the database size");
    pool.close().await;
    let (db_name, db_bytes, server_version) = row?;
    rep.database_bytes = db_bytes;
    rep.free_bytes = match opts.free_bytes {
        Some(f) => f,
        None => free_bytes(out)?,
    };
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    {
        rep.need_bytes = (db_bytes.max(0) as f64 * FREE_FACTOR).ceil() as u64;
    }
    ensure!(
        rep.free_bytes >= rep.need_bytes,
        "not enough free disk under {}: {} free, {} needed ({FREE_FACTOR} x database size {})",
        out.display(),
        human(rep.free_bytes),
        human(rep.need_bytes),
        human(u64::try_from(db_bytes).unwrap_or(0))
    );

    let pg_dump_version = tool_version(&opts.pg_dump_bin).await?;
    let server_major: u32 = server_version
        .split(|c: char| !c.is_ascii_digit())
        .find(|p| !p.is_empty())
        .and_then(|p| p.parse().ok())
        .unwrap_or(0);
    let dump_major = major_of(&pg_dump_version).unwrap_or(0);
    ensure!(
        dump_major >= server_major,
        "{pg_dump_version} cannot dump PostgreSQL {server_version}: install the client of major version {server_major} (or set {ENV_PG_DUMP})"
    );
    check_dump_privileges(&opts.db_url).await?;

    let tag = tag_for(now.date_naive(), 1);
    rep.release = Some(tag.clone());
    if opts.dry_run {
        rep.status = "dry_run".to_owned();
        rep.message = format!(
            "would dump {db_name} ({} on disk) as {tag} into {}",
            human(u64::try_from(db_bytes).unwrap_or(0)),
            out.display()
        );
        rep.seconds = started.elapsed().as_secs_f64();
        return Ok(rep);
    }

    tokio::fs::create_dir_all(out)
        .await
        .with_context(|| format!("creating {}", out.display()))?;
    let mut guard = DirOutput {
        dir: out.to_path_buf(),
        created,
        keep: false,
    };

    let mut snap = DumpSnapshot::open(&opts.db_url).await?;
    let meta = match snap.meta().await {
        Ok(m) => m,
        Err(e) => {
            snap.close().await;
            return Err(e);
        }
    };
    let dumped = dump_to_parts(
        &opts.pg_dump_bin,
        &opts.db_url,
        &snap.id,
        out,
        opts.part_bytes,
        &mut PartSink::Keep,
    )
    .await;
    snap.close().await;
    let (parts, whole_sha, total) = dumped?;
    let source = parse_pg_url(&opts.db_url)?;
    let manifest = Manifest {
        format: 1,
        release: tag.clone(),
        created_at: now,
        engine_version: lanka_core::ENGINE_VERSION.to_owned(),
        max_migration: meta.max_migration,
        data_version: meta.data_version,
        database: meta.database,
        source_host: Some(source.host),
        source_port: Some(source.port),
        database_bytes: db_bytes,
        pg_dump: pg_dump_version,
        server_version,
        dump_format: "custom".to_owned(),
        excluded_table_data: EXCLUDED_TABLE_DATA
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        sha256: whole_sha,
        bytes: total,
        parts: parts.clone(),
    };
    // state.json last: a directory without it is an incomplete snapshot
    tokio::fs::write(out.join(MANIFEST), serde_json::to_vec_pretty(&manifest)?)
        .await
        .context("writing state.json")?;
    guard.keep = true;

    rep.status = "done".to_owned();
    rep.parts = parts;
    rep.bytes = total;
    rep.seconds = started.elapsed().as_secs_f64();
    rep.message = format!(
        "snapshot {tag}: {} in {} part(s) written to {} in {:.0}s; nothing uploaded. Restore with `lanka archive restore-snapshot --from-dir {} --db-url …`",
        human(total),
        rep.parts.len(),
        out.display(),
        rep.seconds,
        out.display()
    );
    Ok(rep)
}

#[allow(clippy::cast_precision_loss)]
fn human(b: u64) -> String {
    let gib = b as f64 / 1_073_741_824.0;
    if gib >= 1.0 {
        format!("{gib:.2} GiB")
    } else {
        format!("{:.1} MiB", b as f64 / 1_048_576.0)
    }
}

// ── restore ────────────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct RestoreOptions {
    pub db_url: String,
    /// The live database (`DATABASE_URL` of the CLI): restoring into it, or
    /// into the database the snapshot was taken from on that server, is
    /// refused unless `confirm_drop` repeats its name.
    pub live_db_url: Option<String>,
    /// `--i-understand-this-drops <dbname>`: must equal the target's name.
    pub confirm_drop: Option<String>,
    pub repo: String,
    /// `None` = the newest complete `state-*` release.
    pub release: Option<String>,
    /// Parts are downloaded into `<work_dir>/restore-<ts>/`, removed afterwards.
    pub work_dir: PathBuf,
    /// Restore over a database that already has tables: once every part has
    /// verified, the database is dropped and created again (same owner).
    pub replace: bool,
    pub pg_restore_bin: String,
}

impl std::fmt::Debug for RestoreOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RestoreOptions")
            .field("db_url", &redact_url(&self.db_url))
            .field("live_db_url", &self.live_db_url.as_deref().map(redact_url))
            .field("confirm_drop", &self.confirm_drop)
            .field("repo", &self.repo)
            .field("release", &self.release)
            .field("work_dir", &self.work_dir)
            .field("replace", &self.replace)
            .field("pg_restore_bin", &self.pg_restore_bin)
            .finish()
    }
}

impl RestoreOptions {
    #[must_use]
    pub fn new(db_url: &str, repo: &str, work_dir: &Path) -> Self {
        Self {
            db_url: db_url.to_owned(),
            live_db_url: None,
            confirm_drop: None,
            repo: repo.to_owned(),
            release: None,
            work_dir: work_dir.to_path_buf(),
            replace: false,
            pg_restore_bin: std::env::var(ENV_PG_RESTORE)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| "pg_restore".to_owned()),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RestoreReport {
    pub repo: String,
    /// The snapshot directory read instead of GitHub (`--from-dir`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_dir: Option<String>,
    pub release: String,
    pub bytes: u64,
    pub parts: usize,
    pub sha256: String,
    pub max_migration: Option<i64>,
    pub data_version: Option<String>,
    pub excluded_table_data: Vec<String>,
    pub replaced: bool,
    /// Checks that could not run (the live database unreachable).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub seconds: f64,
    pub message: String,
}

fn is_maintenance_db(name: &str) -> bool {
    matches!(name, "postgres" | "template0" | "template1")
}

fn confirmed(opts: &RestoreOptions, target: &PgUrl) -> bool {
    opts.confirm_drop.as_deref() == Some(target.dbname.as_str())
}

/// SHA-256 of the files concatenated in order.
fn sha_concat(paths: &[PathBuf]) -> Result<String> {
    use std::io::Read;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    for p in paths {
        let mut f = std::fs::File::open(p).with_context(|| format!("opening {}", p.display()))?;
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
    }
    Ok(hex::encode(h.finalize()))
}

/// User tables in the target database (extension-owned ones, such as
/// PostGIS's `spatial_ref_sys`, do not count).
pub async fn user_tables(pool: &PgPool) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
          WHERE c.relkind IN ('r', 'p')
            AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg_toast%'
            AND NOT EXISTS (SELECT 1 FROM pg_depend d
                             WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.deptype = 'e')",
    )
    .fetch_one(pool)
    .await?)
}

/// Drops the database of `db_url` and creates it again with the same owner,
/// through the server's `postgres` database. (`pg_restore --clean` cannot drop
/// the constraints of partitioned tables in order.)
async fn recreate_database(db_url: &str) -> Result<()> {
    let target = parse_pg_url(db_url)?;
    let name = target.dbname.clone();
    ensure!(
        !is_maintenance_db(&name),
        "refusing to replace the {name} database"
    );
    // the server's postgres database, whether the name is in the path or in ?dbname=
    let mut u = reqwest::Url::parse(db_url).context("the database URL is not a valid URL")?;
    u.set_path("/postgres");
    if u.query_pairs().any(|(k, _)| k == "dbname") {
        let pairs: Vec<(String, String)> = u
            .query_pairs()
            .map(|(k, v)| {
                let v = if k == "dbname" {
                    "postgres".to_owned()
                } else {
                    v.into_owned()
                };
                (k.into_owned(), v)
            })
            .collect();
        u.query_pairs_mut().clear().extend_pairs(&pairs);
    }
    let admin = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(u.as_str())
        .await
        .context("connecting to the server's postgres database to replace the target")?;
    let owner: String = sqlx::query_scalar(
        "SELECT pg_get_userbyid(datdba)::text FROM pg_database WHERE datname = $1",
    )
    .bind(&name)
    .fetch_one(&admin)
    .await
    .with_context(|| format!("database {name} not found"))?;
    let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE {} WITH (FORCE)",
        q(&name)
    )))
    .execute(&admin)
    .await
    .with_context(|| format!("dropping {name}"))?;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE DATABASE {} OWNER {}",
        q(&name),
        q(&owner)
    )))
    .execute(&admin)
    .await
    .with_context(|| format!("creating {name}"))?;
    admin.close().await;
    tracing::warn!(database = %name, "restore --replace: database dropped and created again");
    Ok(())
}

/// Where [`restore_from`] reads a snapshot.
#[derive(Clone, Copy)]
enum RestoreSource<'a> {
    /// A `state-*` release of the private archive, downloaded part by part.
    Github(&'a dyn Gh),
    /// A directory holding `state.json` and its parts, as `lanka archive
    /// snapshot --to-dir` writes it. Read in place: nothing is copied or
    /// removed.
    Dir(&'a Path),
}

/// Downloads a state snapshot, verifies it and restores it into `opts.db_url`.
pub async fn restore_with(gh: &dyn Gh, opts: &RestoreOptions) -> Result<RestoreReport> {
    restore_from(RestoreSource::Github(gh), opts).await
}

/// Restores the snapshot in `dir` (`state.json` and the parts it lists, as
/// `lanka archive snapshot --to-dir` writes them) into `opts.db_url`, with
/// the same guards and checks as [`restore_with`]: every part's SHA-256 and
/// size, then the whole dump's, before anything is dropped or `pg_restore`
/// starts. GitHub is not contacted; `opts.repo` and `opts.work_dir` are not
/// used. When `opts.release` is set it must equal the manifest's release.
pub async fn restore_from_dir(dir: &Path, opts: &RestoreOptions) -> Result<RestoreReport> {
    restore_from(RestoreSource::Dir(dir), opts).await
}

/// Reads `state.json` from a snapshot directory and checks its format.
fn read_dir_manifest(dir: &Path, want: Option<&str>) -> Result<Manifest> {
    let mpath = dir.join(MANIFEST);
    let raw = std::fs::read(&mpath).with_context(|| format!("reading {}", mpath.display()))?;
    let manifest: Manifest =
        serde_json::from_slice(&raw).with_context(|| format!("parsing {}", mpath.display()))?;
    if let Some(w) = want {
        ensure!(
            manifest.release == w,
            "{} holds snapshot {}, not {w}",
            dir.display(),
            manifest.release
        );
    }
    Ok(manifest)
}

/// Every part of `manifest` in `dir` must have the size and SHA-256 the
/// manifest lists.
fn verify_dir_parts(dir: &Path, manifest: &Manifest) -> Result<()> {
    for p in &manifest.parts {
        let path = dir.join(&p.name);
        ensure!(
            path.is_file(),
            "{}: part {} is missing",
            dir.display(),
            p.name
        );
        let (sha, len) = sha_file(&path)?;
        ensure!(
            len == p.bytes,
            "{}: part {} is {len} bytes, {MANIFEST} says {}",
            dir.display(),
            p.name,
            p.bytes
        );
        ensure!(
            sha.eq_ignore_ascii_case(&p.sha256),
            "{}: part {} is sha256 {sha}, {MANIFEST} says {}",
            dir.display(),
            p.name,
            p.sha256
        );
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
async fn restore_from(source: RestoreSource<'_>, opts: &RestoreOptions) -> Result<RestoreReport> {
    let started = Instant::now();
    // the target first: never a maintenance database, never a URL whose
    // server is not simply its host, never the live database (by identity on
    // the servers, and by name on any host) unconfirmed, and a database with
    // tables is never touched without --replace
    check_target_url(&opts.db_url, &|k| std::env::var(k).ok())?;
    let target_url = parse_pg_url(&opts.db_url).context("the restore target")?;
    let live_url = opts
        .live_db_url
        .as_deref()
        .map(parse_pg_url)
        .transpose()
        .context("the live database URL (DATABASE_URL)")?;
    if let Some(c) = &opts.confirm_drop {
        ensure!(
            *c == target_url.dbname,
            "--i-understand-this-drops names {c:?}, but the target database is {:?}",
            target_url.dbname
        );
    }
    let target = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(&opts.db_url)
        .await
        .context("connecting to the restore target")?;
    let target_id = identity_of(&target).await;
    let tables = user_tables(&target).await;
    target.close().await;
    let target_id = target_id?;
    let tables = tables?;
    let current = target_id.datname.clone();
    for name in [&target_url.dbname, &current] {
        ensure!(
            !is_maintenance_db(name),
            "refusing to restore into the {name} database (a maintenance database, never a restore target)"
        );
    }
    let mut warnings: Vec<String> = Vec::new();
    if let (Some(live_raw), Some(live)) = (opts.live_db_url.as_deref(), &live_url) {
        // 1. identity: the live server says who it is, however either URL
        //    spells the host
        match database_identity(live_raw).await {
            Ok(live_id) => ensure!(
                !target_id.same_as(&live_id) || confirmed(opts, &target_url),
                "refusing to restore into {}: the target is the live database (DATABASE_URL): the same running server and database (oid {}); pass --i-understand-this-drops {} to do it anyway",
                target_url.dbname,
                live_id.oid,
                target_url.dbname
            ),
            Err(e) => {
                let w = format!(
                    "the live database (DATABASE_URL) could not be reached to compare it with the target ({}); only the database names are compared",
                    format!("{e:#}").lines().next().unwrap_or_default()
                );
                tracing::warn!("{w}");
                warnings.push(w);
            }
        }
        // 2. by name, on any host
        let named_live = [&target_url.dbname, &current]
            .into_iter()
            .any(|n| *n == live.dbname);
        ensure!(
            !named_live || confirmed(opts, &target_url),
            "refusing to restore into {} on {}:{}: it has the live database's name ({}, DATABASE_URL), and on another spelling of the same server it is that database; pass --i-understand-this-drops {} to do it anyway",
            target_url.dbname,
            target_url.host,
            target_url.port,
            live.dbname,
            target_url.dbname
        );
    }
    ensure!(
        tables == 0 || opts.replace,
        "refusing to restore: the target database already has {tables} table(s); pass --replace to restore over it"
    );

    // the manifest: from GitHub into a scratch directory (removed when this
    // returns), or read in place from a snapshot directory
    let (tag, manifest, dir, remote, scratch) = match source {
        RestoreSource::Github(gh) => {
            ensure_private_repo(gh, &opts.repo).await?;
            let releases = list_state_releases(gh).await?;
            let rel = match &opts.release {
                Some(t) => releases
                    .iter()
                    .find(|r| &r.release.tag_name == t)
                    .with_context(|| format!("release {t} not found in {}", opts.repo))?,
                None => releases
                    .iter()
                    .rev()
                    .find(|r| r.complete())
                    .with_context(|| format!("no complete state-* release in {}", opts.repo))?,
            }
            .clone();
            let tag = rel.release.tag_name.clone();
            let masset = rel
                .manifest_asset()
                .with_context(|| format!("{tag} has no {MANIFEST}: the snapshot is incomplete"))?;
            let mdigest = masset
                .digest
                .as_deref()
                .and_then(|d| d.strip_prefix("sha256:"))
                .with_context(|| format!("{tag}/{MANIFEST} has no GitHub digest"))?
                .to_owned();

            tokio::fs::create_dir_all(&opts.work_dir)
                .await
                .with_context(|| format!("creating {}", opts.work_dir.display()))?;
            let dir = opts.work_dir.join(format!(
                "restore-{}-{}",
                Utc::now().format("%Y%m%dT%H%M%S"),
                std::process::id()
            ));
            tokio::fs::create_dir(&dir)
                .await
                .with_context(|| format!("creating {}", dir.display()))?;
            let guard = TempDir(dir.clone());

            let mpath = dir.join(MANIFEST);
            download_file_verified(gh, masset.id, &mpath, &mdigest, masset.size).await?;
            let manifest: Manifest = serde_json::from_slice(&tokio::fs::read(&mpath).await?)
                .with_context(|| format!("reading {tag}/{MANIFEST}"))?;
            (tag, manifest, dir, Some((gh, rel)), Some(guard))
        }
        RestoreSource::Dir(d) => {
            let manifest = read_dir_manifest(d, opts.release.as_deref())?;
            (
                manifest.release.clone(),
                manifest,
                d.to_path_buf(),
                None,
                None,
            )
        }
    };
    ensure!(
        manifest.format == 1,
        "{tag}/{MANIFEST}: unknown format {}",
        manifest.format
    );
    ensure!(
        !manifest.parts.is_empty(),
        "{tag}/{MANIFEST} lists no parts"
    );
    // the database the snapshot was taken from, by name on any host
    let from_source = [&target_url.dbname, &current]
        .into_iter()
        .any(|n| *n == manifest.database);
    ensure!(
        !from_source || confirmed(opts, &target_url),
        "refusing to restore {tag} into {} on {}:{}: it has the name of the database the snapshot was taken from ({}); pass --i-understand-this-drops {} to do it anyway",
        target_url.dbname,
        target_url.host,
        target_url.port,
        manifest.database,
        target_url.dbname
    );
    let sum: u64 = manifest.parts.iter().map(|p| p.bytes).sum();
    ensure!(
        sum == manifest.bytes,
        "{tag}/{MANIFEST}: the parts add up to {sum} bytes, not {}",
        manifest.bytes
    );
    for p in &manifest.parts {
        ensure!(
            !p.name.contains('/') && !p.name.contains("..") && p.name != MANIFEST,
            "{tag}/{MANIFEST}: bad part name {:?}",
            p.name
        );
    }
    if let Some((gh, rel)) = remote {
        let need = sum.saturating_add(sum / 10);
        let free = free_bytes(&dir)?;
        ensure!(
            free >= need,
            "not enough free disk under {}: {} free, {} needed",
            dir.display(),
            human(free),
            human(need)
        );
        for p in &manifest.parts {
            let a = rel
                .assets
                .iter()
                .find(|a| a.name == p.name)
                .with_context(|| format!("{tag}/{} is missing on GitHub", p.name))?;
            download_file_verified(gh, a.id, &dir.join(&p.name), &p.sha256, p.bytes)
                .await
                .with_context(|| format!("{tag}/{}", p.name))?;
        }
    } else {
        let (d, m) = (dir.clone(), manifest.clone());
        tokio::task::spawn_blocking(move || verify_dir_parts(&d, &m)).await??;
    }

    // every part is here and matches state.json; the whole dump must too,
    // before anything is dropped or pg_restore starts
    let paths: Vec<PathBuf> = manifest.parts.iter().map(|p| dir.join(&p.name)).collect();
    let whole = tokio::task::spawn_blocking(move || sha_concat(&paths)).await??;
    ensure!(
        whole.eq_ignore_ascii_case(&manifest.sha256),
        "the concatenated parts are sha256 {whole}, {tag}/{MANIFEST} says {}: restore refused, the target is untouched",
        manifest.sha256
    );

    // every part is here and verified: only now may --replace empty the target
    if opts.replace && tables > 0 {
        recreate_database(&opts.db_url).await?;
    }

    // stream the parts, in order, into pg_restore; check the whole dump's hash on the way
    let (conn, password) = split_password(&opts.db_url)?;
    let mut cmd = Command::new(&opts.pg_restore_bin);
    cmd.arg("--no-owner")
        .arg("--single-transaction")
        .arg("--exit-on-error");
    cmd.arg("--dbname").arg(&conn);
    if let Some(pw) = password {
        cmd.env("PGPASSWORD", pw);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .with_context(|| format!("starting {}", opts.pg_restore_bin))?;
    let mut stdin = child.stdin.take().context("pg_restore stdin")?;
    let stderr = child.stderr.take().context("pg_restore stderr")?;
    let err_task = tokio::spawn(read_tail(stderr));
    let fed: Result<String> = async {
        let mut whole = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        for p in &manifest.parts {
            let path = dir.join(&p.name);
            let mut f = tokio::fs::File::open(&path)
                .await
                .with_context(|| format!("opening {}", path.display()))?;
            loop {
                let n = f.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                whole.update(&buf[..n]);
                stdin
                    .write_all(&buf[..n])
                    .await
                    .context("feeding pg_restore")?;
            }
            drop(f);
            // a downloaded part is done with; a snapshot directory is the
            // operator's and stays as it is
            if scratch.is_some() {
                let _ = tokio::fs::remove_file(&path).await;
            }
        }
        // checked before end of input: pg_restore commits only after EOF,
        // so a mismatch here is killed with nothing committed
        let h = hex::encode(whole.finalize());
        ensure!(
            h.eq_ignore_ascii_case(&manifest.sha256),
            "the parts changed on disk: sha256 {h}, {MANIFEST} says {}: restore aborted",
            manifest.sha256
        );
        stdin.shutdown().await.ok();
        drop(stdin);
        Ok(h)
    }
    .await;
    if fed.is_err() {
        let _ = child.kill().await;
    }
    let status = child.wait().await.context("waiting for pg_restore")?;
    let err_tail = err_task.await.unwrap_or_default();
    let sha = fed?;
    ensure!(
        status.success(),
        "pg_restore failed ({status}): {}",
        err_tail.trim()
    );

    let seconds = started.elapsed().as_secs_f64();
    let remote_used = scratch.is_some();
    drop(scratch);
    Ok(RestoreReport {
        repo: if remote_used {
            opts.repo.clone()
        } else {
            String::new()
        },
        from_dir: (!remote_used).then(|| dir.display().to_string()),
        release: tag.clone(),
        bytes: manifest.bytes,
        parts: manifest.parts.len(),
        sha256: sha,
        max_migration: manifest.max_migration,
        data_version: manifest.data_version.clone(),
        excluded_table_data: manifest.excluded_table_data.clone(),
        replaced: opts.replace && tables > 0,
        warnings,
        seconds,
        message: format!(
            "restored {tag} ({}, {} part(s), migration {}) in {seconds:.0}s; run `lanka db migrate` next. Rows of {} were not in the snapshot",
            human(manifest.bytes),
            manifest.parts.len(),
            manifest
                .max_migration
                .map_or_else(|| "unknown".to_owned(), |m| m.to_string()),
            manifest.excluded_table_data.join(", ")
        ),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y%m%d").unwrap()
    }

    #[test]
    fn every_reads_iso_durations_and_empty_is_off() {
        assert_eq!(parse_every("").unwrap(), None);
        assert_eq!(parse_every("  ").unwrap(), None);
        assert_eq!(parse_every("P7D").unwrap(), Some(chrono::Duration::days(7)));
        assert_eq!(parse_every("p1w").unwrap(), Some(chrono::Duration::days(7)));
        assert_eq!(
            parse_every("P1DT6H30M").unwrap(),
            Some(chrono::Duration::minutes(24 * 60 + 6 * 60 + 30))
        );
        assert_eq!(
            parse_every("PT12H").unwrap(),
            Some(chrono::Duration::hours(12))
        );
        for bad in ["7d", "P", "PT", "P1M", "P1Y", "P0D", "PD", "P7", "P1H"] {
            assert!(parse_every(bad).is_err(), "{bad}");
        }
        let s = SnapshotSettings::from_values(None, None, Some("postgres://x/y"));
        assert!(!s.enabled() && s.invalid.is_none() && s.keep == DEFAULT_KEEP);
        let s = SnapshotSettings::from_values(Some("weekly"), Some("0"), None);
        assert!(!s.enabled() && s.invalid.is_some() && s.keep == DEFAULT_KEEP);
        let s = SnapshotSettings::from_values(Some("P7D"), Some("2"), None);
        assert!(s.enabled() && s.keep == 2);
    }

    #[test]
    fn tags_order_by_date_then_sequence() {
        assert_eq!(tag_key("state-20261208"), Some((d("20261208"), 1)));
        assert_eq!(tag_key("state-20261208-2"), Some((d("20261208"), 2)));
        assert!(tag_key("state-20261208-10") > tag_key("state-20261208-2"));
        assert!(tag_key("state-20261209") > tag_key("state-20261208-10"));
        for other in [
            "state-2026120",
            "state-20261332",
            "state-20261208-1",
            "state-20261208-x",
            "inputs",
            "extracts",
            "state-latest",
        ] {
            assert_eq!(tag_key(other), None, "{other}");
        }
        assert_eq!(tag_for(d("20261208"), 1), "state-20261208");
        assert_eq!(tag_for(d("20261208"), 3), "state-20261208-3");
        assert_eq!(part_name(7), "lanka-state.dump.007");
    }

    #[test]
    fn retention_keeps_the_newest_and_never_touches_newer_ones() {
        let r = |t: &str, c: bool| (t.to_owned(), tag_key(t).unwrap(), c);
        let rows = vec![
            r("state-20261101", true),
            r("state-20261108", true),
            r("state-20261110", false),
            r("state-20261115", true),
            r("state-20261122", true),
            r("state-20261129", true),
            r("state-20261206", true),
            r("state-20261231", true), // newer than the new one (clock skew): kept
        ];
        let new_key = tag_key("state-20261206").unwrap();
        assert_eq!(
            retention_plan(&rows, new_key, 4),
            vec![
                "state-20261101".to_owned(),
                "state-20261108".to_owned(),
                "state-20261110".to_owned()
            ]
        );
        // keep 1: only the new one stays (and anything newer)
        let del = retention_plan(&rows, new_key, 1);
        assert_eq!(del.len(), 6);
        assert!(!del.contains(&"state-20261206".to_owned()));
        assert!(!del.contains(&"state-20261231".to_owned()));
        // keep 0 is read as 1
        assert_eq!(retention_plan(&rows, new_key, 0), del);
    }

    #[test]
    fn the_password_leaves_the_url() {
        let (u, p) = split_password(
            "postgres://lanka:p%40ss%2Fw0rd@127.0.0.1:55432/lanka_t6?sslmode=disable",
        )
        .unwrap();
        assert_eq!(
            u,
            "postgres://lanka@127.0.0.1:55432/lanka_t6?sslmode=disable"
        );
        assert_eq!(p.as_deref(), Some("p@ss/w0rd"));
        let (u, p) = split_password("postgresql://db/x").unwrap();
        assert_eq!((u.as_str(), p), ("postgresql://db/x", None));
        assert!(split_password("mysql://a@b/c").is_err());
    }

    #[test]
    fn query_parameters_are_read_as_libpq_reads_them() {
        // ?dbname= overrides the path, ?password= leaves the URL too
        let p = parse_pg_url(
            "postgres://lanka@DB.example:5433/scratch?dbname=lanka&password=p%26w&sslmode=require",
        )
        .unwrap();
        assert_eq!(p.dbname, "lanka");
        assert_eq!((p.host.as_str(), p.port), ("db.example", 5433));
        assert_eq!(p.password.as_deref(), Some("p&w"));
        assert!(
            !p.conn.contains("p%26w") && !p.conn.contains("password"),
            "{}",
            p.conn
        );
        assert_eq!(
            p.conn,
            "postgres://lanka@DB.example:5433/scratch?dbname=lanka&sslmode=require"
        );
        // both forms of password: the query one wins, neither stays
        let (u, pw) = split_password("postgres://u:one@h/d?password=two").unwrap();
        assert_eq!(
            (u.as_str(), pw.as_deref()),
            ("postgres://u@h/d", Some("two"))
        );
        // ?user= without a database: the user's name is the database
        let p = parse_pg_url("postgres://h:5432?user=lanka").unwrap();
        assert_eq!(p.dbname, "lanka");
        // local aliases and the default port read the same
        let a = parse_pg_url("postgres://u:x@127.0.0.1/lanka").unwrap();
        let b = parse_pg_url("postgresql://v@localhost:5432/lanka?sslmode=disable").unwrap();
        assert_eq!((a.host, a.port), (b.host, b.port));
        // errors never quote the URL
        let e = parse_pg_url("postgres://u:topsecret@h:notaport/d").unwrap_err();
        assert!(!format!("{e:#}").contains("topsecret"), "{e:#}");
    }

    #[test]
    fn target_urls_that_libpq_could_redirect_are_refused() {
        let none = |_: &str| None;
        let ok = "postgres://u:pw@db.example:5432/lanka_restore?sslmode=disable";
        check_target_url(ok, &none).unwrap();
        check_target_url("postgres://u:pw@db/x?host=db2&port=5433", &none).unwrap();
        for (url, what) in [
            (
                "postgres://u:hunter2@not-live.invalid:5432/lanka?hostaddr=127.0.0.1",
                "?hostaddr=",
            ),
            ("postgres://u:hunter2@h/lanka?service=prod", "?service="),
            ("postgres://u:hunter2@h/lanka?host=a,b", "several hosts"),
            (
                "postgres://u:hunter2@h/lanka?host=a&port=1,2",
                "several hosts",
            ),
            ("postgres://u:hunter2@a,b/lanka", "several hosts"),
        ] {
            let e = format!("{:#}", check_target_url(url, &none).unwrap_err());
            assert!(e.contains(what), "{url}: {e}");
            assert!(!e.contains("hunter2") && !e.contains("not-live"), "{e}");
        }
        for k in ["PGHOSTADDR", "PGSERVICE"] {
            let env = |name: &str| (name == k).then(|| "127.0.0.1".to_owned());
            let e = format!("{:#}", check_target_url(ok, &env).unwrap_err());
            assert!(e.contains(k) && !e.contains("pw@"), "{e}");
            // set but empty is unset, as for libpq
            let empty = |name: &str| (name == k).then(String::new);
            check_target_url(ok, &empty).unwrap();
        }
    }

    #[test]
    fn identities_compare_server_database_and_cluster() {
        let a = DbIdentity {
            started: "1765000000.123456".to_owned(),
            oid: 16384,
            datname: "lanka".to_owned(),
            system_identifier: None,
        };
        assert!(a.same_as(&a.clone()));
        let restarted = DbIdentity {
            started: "1765000001.000001".to_owned(),
            ..a.clone()
        };
        assert!(!a.same_as(&restarted));
        let other_db = DbIdentity {
            oid: 16385,
            ..a.clone()
        };
        assert!(!a.same_as(&other_db));
        let other_name = DbIdentity {
            datname: "lanka2".to_owned(),
            ..a.clone()
        };
        assert!(!a.same_as(&other_name));
        let sys1 = DbIdentity {
            system_identifier: Some("7400000000000000001".to_owned()),
            ..a.clone()
        };
        let sys2 = DbIdentity {
            system_identifier: Some("7400000000000000002".to_owned()),
            ..a.clone()
        };
        assert!(sys1.same_as(&a) && sys1.same_as(&sys1.clone()));
        assert!(!sys1.same_as(&sys2));
    }

    #[test]
    fn debug_output_never_shows_a_password() {
        let url = "postgres://lanka_snapshot:hunter2@db:5432/lanka?password=hunter3";
        let mut o = SnapshotOptions::new(url, "o/archive-private", Path::new("/store"));
        o.keep = 2;
        let d = format!("{o:?}");
        assert!(!d.contains("hunter2") && !d.contains("hunter3"), "{d}");
        assert!(d.contains("lanka_snapshot:redacted@db"), "{d}");
        let mut r = RestoreOptions::new(url, "o/archive-private", Path::new("/w"));
        r.live_db_url = Some("postgres://lanka:hunter4@db/lanka".to_owned());
        let d = format!("{r:?}");
        assert!(!d.contains("hunter"), "{d}");
        let s = SnapshotSettings::from_values(Some("P7D"), None, Some(url));
        assert!(!format!("{s:?}").contains("hunter"));
        let p = parse_pg_url(url).unwrap();
        assert!(!format!("{p:?}").contains("hunter"));
        assert_eq!(redact_url("not a url hunter2"), "<unparsed database URL>");
    }

    #[test]
    fn versions_are_read() {
        assert_eq!(
            major_of("pg_dump (PostgreSQL) 18.1 (Debian 18.1-1.pgdg13+2)"),
            Some(18)
        );
        assert_eq!(major_of("pg_dump (PostgreSQL) 14.17 (Homebrew)"), Some(14));
    }
}
