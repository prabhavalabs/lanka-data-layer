//! Bulk downloads (06 §6): per-dataset-version files and release manifests,
//! written into the store where nginx serves them under `/dl/`.
//!
//! ```text
//! <store>/datasets/<dataset_id>/<dsv>/
//!     data.parquet         observations (long form, see `files`), zstd, sorted by indicator, geo, period, dims
//!     data.csv.gz          the same rows, RFC 4180 CSV, gzip
//!     features.geojson.gz  features / boundary datasets: one FeatureCollection, WGS 84, 6 decimals
//!     README.md  LICENSE.txt  datapackage.json
//!     files.json           sizes + sha256 of the above; written last = the directory is complete
//! <store>/datasets/<dataset_id>/latest -> <dsv>       (current release only; symlink)
//! <store>/releases/<data_version>/manifest.json  CHANGELOG.md
//! <store>/releases/latest.json                       pointer to the current release
//! <store>/releases/current -> <data_version>         (symlink)
//! ```
//!
//! Redistribution tier decides presence (02 §8): `bulk` and `api` datasets
//! get the files (an `api` README and LICENSE open with the licence notice;
//! only `bulk` is `in_aggregate`); `link` datasets are listed in the manifest
//! with their sources and no files; `internal` datasets are not listed. A
//! directory left over from a stricter tier is removed.
//!
//! A dataset version is exported once: a directory whose `files.json`
//! matches its files (sizes; sha256 too with `verify`) is kept. Every build
//! runs under one advisory lock, writes into `<store>/tmp/` and renames into
//! place, so readers never see a half-written directory. A dataset that
//! fails is reported and left out of the manifest's files (note "export
//! pending"); the next build retries it.

pub mod docs;
pub mod files;
pub mod manifest;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use futures::TryStreamExt;
use lanka_core::{Basis, Calendars, Catalog, Flags, Freq, Period, Status};
use lanka_store::{FsStore, Ns};
use serde::Serialize;
use sqlx::PgPool;
use sqlx::postgres::PgListener;

pub use manifest::{
    DL_PREFIX, DatasetEntry, DirIndex, EXPORT_FORMAT, FILES_JSON, FileEntry, Latest, LicenceEntry,
    MANIFEST_VERSION, Manifest, SourceEntry, Tier,
};

use self::docs::DsvMeta;
use self::files::{GeoJsonWriter, ObsOut, ObsWriter, ROW_GROUP};
use self::manifest::{dataset_dir_url, media_type, release_dir_url, safe_segment};

const LOCK: &str = "SELECT pg_advisory_lock(hashtext('lanka-export'))";
const UNLOCK: &str = "SELECT pg_advisory_unlock(hashtext('lanka-export'))";

#[derive(Debug, Clone, Default)]
pub struct BuildOpts {
    /// A `data_version`; `None` = the current release.
    pub release: Option<String>,
    /// Only (re)build these datasets; the manifest still covers the release.
    pub datasets: Vec<String>,
    /// Re-hash kept directories instead of trusting their sizes.
    pub verify: bool,
    /// Rebuild directories that are already complete.
    pub force: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DatasetOutcome {
    pub dataset: String,
    pub dsv: String,
    pub redistribution: Tier,
    /// built | kept | no_files | removed | not_listed | skipped | failed
    pub outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub features: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub ms: u128,
}

#[derive(Debug, Clone, Serialize)]
pub struct BuildReport {
    pub release: Option<String>,
    /// The release is the current one (pointers were updated).
    pub current: bool,
    pub datasets: Vec<DatasetOutcome>,
    /// Root-relative URL of the manifest.
    pub manifest: Option<String>,
    /// false = an identical manifest was already in place.
    pub manifest_written: bool,
    pub failed: usize,
    pub duration_ms: u128,
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct ReleaseRow {
    data_version: String,
    created_at: DateTime<Utc>,
    notes: Option<String>,
    previous: Option<String>,
    is_current: Option<bool>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct VersionRow {
    dataset_id: String,
    dataset_key: i32,
    kind: String,
    title: String,
    description: String,
    method: String,
    limits: Vec<String>,
    boundary_set: Option<String>,
    version_id: i64,
    seq: i32,
    dsv: String,
    vintage: Option<String>,
    row_count: i64,
    first_release: Option<String>,
}

/// One dataset version to export, with its licensing resolved.
#[derive(Debug, Clone)]
struct Job {
    v: VersionRow,
    meta: DsvMeta,
}

fn rfc3339(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// sha256 (hex) and size of a file.
pub async fn file_sha256(path: &Path) -> Result<(String, u64)> {
    let (sha, n) = FsStore::hash_file(path).await?;
    Ok((hex::encode(sha), n))
}

async fn file_entry(dir: &Path, name: &str, url_dir: &str) -> Result<FileEntry> {
    let (sha256, bytes) = file_sha256(&dir.join(name)).await?;
    let (mt, comp) = media_type(name);
    Ok(FileEntry {
        name: name.to_owned(),
        url: format!("{url_dir}{name}"),
        bytes,
        sha256,
        media_type: mt.to_owned(),
        compression: comp.map(str::to_owned),
    })
}

/// Writes `bytes` to `path` through a temp file and a rename, unless the
/// file already holds exactly these bytes. Returns whether it wrote.
async fn write_atomic(path: &Path, bytes: &[u8]) -> Result<bool> {
    if tokio::fs::read(path).await.is_ok_and(|old| old == bytes) {
        return Ok(false);
    }
    let dir = path.parent().context("path has no parent")?;
    tokio::fs::create_dir_all(dir).await?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    tokio::fs::write(&tmp, bytes)
        .await
        .with_context(|| format!("writing {}", tmp.display()))?;
    tokio::fs::rename(&tmp, path)
        .await
        .with_context(|| format!("renaming into {}", path.display()))?;
    Ok(true)
}

/// Points the symlink `link` at `target` (a sibling name), atomically.
async fn point(link: &Path, target: &str) -> Result<()> {
    #[cfg(unix)]
    {
        if tokio::fs::read_link(link)
            .await
            .is_ok_and(|t| t == Path::new(target))
        {
            return Ok(());
        }
        let dir = link.parent().context("link has no parent")?;
        let tmp = dir.join(format!(".link.tmp-{}", std::process::id()));
        let _ = tokio::fs::remove_file(&tmp).await;
        tokio::fs::symlink(target, &tmp).await?;
        tokio::fs::rename(&tmp, link)
            .await
            .with_context(|| format!("pointing {} at {target}", link.display()))?;
    }
    #[cfg(not(unix))]
    {
        let _ = (link, target);
    }
    Ok(())
}

/// The directory's index, when the directory is complete and current.
async fn read_complete(
    dir: &Path,
    id: &str,
    dsv: &str,
    tier: Tier,
    verify: bool,
) -> Option<DirIndex> {
    let text = tokio::fs::read(dir.join(FILES_JSON)).await.ok()?;
    let idx: DirIndex = serde_json::from_slice(&text).ok()?;
    if idx.format != EXPORT_FORMAT
        || idx.dataset != id
        || idx.dsv != dsv
        || idx.redistribution != tier
    {
        return None;
    }
    for f in &idx.files {
        let p = dir.join(&f.name);
        let len = tokio::fs::metadata(&p).await.ok()?.len();
        if len != f.bytes {
            return None;
        }
        if verify && file_sha256(&p).await.ok()?.0 != f.sha256 {
            return None;
        }
    }
    Some(idx)
}

fn licensing(cat: &Catalog, source_ids: &[String]) -> (Vec<SourceEntry>, Vec<LicenceEntry>, Tier) {
    let mut sources = Vec::new();
    let mut licences: BTreeMap<String, LicenceEntry> = BTreeMap::new();
    for sid in source_ids {
        let Some(s) = cat.sources.get(sid) else {
            continue;
        };
        sources.push(SourceEntry {
            id: s.id.clone(),
            publisher: s.publisher.clone(),
            title: s.title.clone(),
            homepage: s.homepage.clone(),
            licence: s.licence_id.clone(),
            attribution: s.attribution.clone(),
        });
        let entry = cat.licences.get(&s.licence_id).map_or_else(
            // A source whose licence row is missing: metadata only.
            || LicenceEntry {
                id: s.licence_id.clone(),
                spdx: None,
                status: "permission_unclear".to_owned(),
                url: None,
                redistribution: Tier::Link,
            },
            |l| LicenceEntry {
                id: l.id.clone(),
                spdx: l.spdx.clone(),
                status: l.status.clone(),
                url: l.url.clone(),
                redistribution: Tier::parse(&l.redistribution),
            },
        );
        licences.insert(entry.id.clone(), entry);
    }
    let tier = Tier::strictest(licences.values().map(|l| l.redistribution));
    (sources, licences.into_values().collect(), tier)
}

/// Sources behind a version: its dataset's, and — for derived versions —
/// those of every input version, recursively (02 §8).
async fn version_sources(pool: &PgPool, version_id: i64) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "WITH RECURSIVE v(id) AS (
             SELECT $1::int8
             UNION
             SELECT vi.input_version_id FROM data.version_inputs vi JOIN v ON vi.version_id = v.id)
         SELECT DISTINCT ds.source_id FROM v
         JOIN data.dataset_versions dv ON dv.id = v.id
         JOIN catalog.dataset_sources ds ON ds.dataset_id = dv.dataset_id
         ORDER BY 1",
    )
    .bind(version_id)
    .fetch_all(pool)
    .await?)
}

async fn release_row(pool: &PgPool, release: Option<&str>) -> Result<Option<ReleaseRow>> {
    Ok(sqlx::query_as(
        "SELECT r.data_version, r.created_at, r.notes,
                (SELECT p.data_version FROM data.releases p WHERE p.seq < r.seq
                 ORDER BY p.seq DESC LIMIT 1) AS previous,
                (SELECT c.data_version FROM data.current_release c) = r.data_version AS is_current
         FROM data.releases r
         WHERE r.data_version = coalesce($1, (SELECT data_version FROM data.current_release))",
    )
    .bind(release)
    .fetch_optional(pool)
    .await?)
}

async fn release_versions(pool: &PgPool, release: &str) -> Result<Vec<VersionRow>> {
    Ok(sqlx::query_as(
        "SELECT rd.dataset_id, d.key AS dataset_key, d.kind, d.title, d.description, d.method, d.limits,
                d.boundary_set, v.id AS version_id, v.seq, v.dsv, v.vintage, v.row_count,
                (SELECT x.data_version FROM data.release_datasets x
                 JOIN data.releases r2 ON r2.data_version = x.data_version
                 WHERE x.version_id = v.id ORDER BY r2.seq LIMIT 1) AS first_release
         FROM data.release_datasets rd
         JOIN data.dataset_versions v ON v.id = rd.version_id
         JOIN catalog.datasets d ON d.id = rd.dataset_id
         WHERE rd.data_version = $1
         ORDER BY rd.dataset_id",
    )
    .bind(release)
    .fetch_all(pool)
    .await?)
}

/// Builds the bulk files of a release (or the current one) and writes its
/// manifest, changelog and — for the current release — the pointers. The
/// pool must not carry a statement timeout (`PoolRole::Ingest` / `Worker`).
pub async fn build(pool: &PgPool, store: &FsStore, opts: &BuildOpts) -> Result<BuildReport> {
    if let Some(r) = &opts.release {
        ensure!(safe_segment(r), "invalid release {r:?}");
    }
    let mut lock = pool.acquire().await?;
    sqlx::query(LOCK).execute(&mut *lock).await?;
    let res = build_locked(pool, store, opts).await;
    if let Err(e) = sqlx::query(UNLOCK).execute(&mut *lock).await {
        tracing::warn!(error = %e, "export: unlock failed (released with the session)");
    }
    res
}

#[allow(clippy::too_many_lines)]
async fn build_locked(pool: &PgPool, store: &FsStore, opts: &BuildOpts) -> Result<BuildReport> {
    let t0 = Instant::now();
    clean_stale_tmp(store).await;
    let Some(rel) = release_row(pool, opts.release.as_deref()).await? else {
        if let Some(r) = &opts.release {
            bail!("no release {r:?}");
        }
        return Ok(BuildReport {
            release: None,
            current: false,
            datasets: Vec::new(),
            manifest: None,
            manifest_written: false,
            failed: 0,
            duration_ms: t0.elapsed().as_millis(),
        });
    };
    let cat = Catalog::load(pool).await?;
    let cal = cat
        .profile
        .as_deref()
        .map(|p| p.calendars.clone())
        .unwrap_or_default();
    let site = cat
        .profile
        .as_deref()
        .map(|p| p.spec.site.base_url.trim_end_matches('/').to_owned())
        .unwrap_or_default();
    let versions = release_versions(pool, &rel.data_version).await?;
    for d in &opts.datasets {
        ensure!(
            versions.iter().any(|v| &v.dataset_id == d),
            "dataset {d:?} is not in release {}",
            rel.data_version
        );
    }

    let mut jobs = Vec::with_capacity(versions.len());
    for mut v in versions {
        // The profile's boundary dataset holds the reference set even when
        // the registry does not name it.
        if v.kind == "boundaries"
            && v.boundary_set.is_none()
            && let Some(p) = cat.profile.as_deref()
            && p.boundary_dataset() == v.dataset_id
        {
            v.boundary_set = Some(p.reference_boundary_set().to_owned());
        }
        let srcs = version_sources(pool, v.version_id).await?;
        let (sources, licences, tier) = licensing(&cat, &srcs);
        let meta = DsvMeta {
            id: v.dataset_id.clone(),
            title: v.title.clone(),
            description: v.description.clone(),
            method: v.method.clone(),
            limits: v.limits.clone(),
            kind: v.kind.clone(),
            dsv: v.dsv.clone(),
            vintage: v.vintage.clone(),
            first_release: v
                .first_release
                .clone()
                .unwrap_or_else(|| rel.data_version.clone()),
            rows: v.row_count,
            tier,
            licences,
            sources,
            site: site.clone(),
        };
        jobs.push(Job { v, meta });
    }

    let mut outcomes = Vec::with_capacity(jobs.len());
    let mut index: HashMap<String, DirIndex> = HashMap::new();
    for job in &jobs {
        let id = &job.v.dataset_id;
        let dsv = &job.v.dsv;
        let tier = job.meta.tier;
        let t = Instant::now();
        let mut out = DatasetOutcome {
            dataset: id.clone(),
            dsv: dsv.clone(),
            redistribution: tier,
            outcome: "skipped",
            rows: None,
            features: None,
            bytes: None,
            error: None,
            ms: 0,
        };
        if !(safe_segment(id) && safe_segment(dsv)) {
            out.outcome = "failed";
            out.error = Some("dataset id or dsv is not a safe path segment".to_owned());
            outcomes.push(out);
            continue;
        }
        let dir = store.path(Ns::Dataset, &format!("{id}/{dsv}"))?;
        if !tier.has_files() {
            if tokio::fs::try_exists(&dir).await.unwrap_or(false) {
                tokio::fs::remove_dir_all(&dir).await?;
                tracing::warn!(dataset = %id, dsv = %dsv, tier = tier.as_str(), "export: removed files of a dataset that may not be redistributed");
                out.outcome = "removed";
            } else {
                out.outcome = if tier.listed() {
                    "no_files"
                } else {
                    "not_listed"
                };
            }
            outcomes.push(out);
            continue;
        }
        let selected = opts.datasets.is_empty() || opts.datasets.contains(id);
        if !opts.force || !selected {
            let verify = opts.verify && selected;
            if let Some(idx) = read_complete(&dir, id, dsv, tier, verify).await {
                out.outcome = "kept";
                out.bytes = Some(idx.files.iter().map(|f| f.bytes).sum());
                index.insert(id.clone(), idx);
                outcomes.push(out);
                continue;
            }
        }
        if !selected {
            outcomes.push(out);
            continue;
        }
        match export_dsv(pool, store, &cal, job, &dir).await {
            Ok(Some((idx, rows, features))) => {
                out.outcome = "built";
                out.rows = rows;
                out.features = features;
                out.bytes = Some(idx.files.iter().map(|f| f.bytes).sum());
                tracing::info!(dataset = %id, dsv = %dsv, rows = ?rows, features = ?features, "export: built");
                index.insert(id.clone(), idx);
            }
            Ok(None) => out.outcome = "no_files",
            Err(e) => {
                tracing::warn!(dataset = %id, dsv = %dsv, error = %format!("{e:#}"), "export: failed");
                out.outcome = "failed";
                out.error = Some(format!("{e:#}"));
            }
        }
        out.ms = t.elapsed().as_millis();
        outcomes.push(out);
    }

    // ── manifest, changelog, pointers ──
    let release = rel.data_version.clone();
    let rel_dir = store.path(Ns::Release, &release)?;
    let mut datasets = Vec::new();
    for job in jobs.iter().filter(|j| j.meta.tier.listed()) {
        let id = &job.v.dataset_id;
        let idx = index.get(id);
        let failed = outcomes
            .iter()
            .any(|o| &o.dataset == id && o.outcome == "failed");
        let note = match (job.meta.tier, idx) {
            (_, Some(_)) => None,
            (Tier::Link, _) => Some(
                "the licence permits linking to the source only: no files; see sources".to_owned(),
            ),
            _ if failed => Some("export pending".to_owned()),
            _ if outcomes
                .iter()
                .any(|o| &o.dataset == id && o.outcome == "no_files") =>
            {
                Some(format!("no bulk files for a {} dataset yet", job.v.kind))
            }
            _ => Some("export pending".to_owned()),
        };
        datasets.push(DatasetEntry {
            id: id.clone(),
            title: job.v.title.clone(),
            kind: job.v.kind.clone(),
            dsv: job.v.dsv.clone(),
            vintage: job.v.vintage.clone(),
            first_release: job.meta.first_release.clone(),
            rows: job.v.row_count,
            redistribution: job.meta.tier,
            in_aggregate: job.meta.tier.in_aggregate(),
            licences: job.meta.licences.clone(),
            sources: job.meta.sources.clone(),
            attribution: job.meta.attribution(),
            path: idx.map(|_| dataset_dir_url(id, &job.v.dsv)),
            files: idx.map(|i| i.files.clone()).unwrap_or_default(),
            note,
        });
    }
    let mut m = Manifest {
        manifest_version: MANIFEST_VERSION,
        release: release.clone(),
        created_at: rfc3339(rel.created_at),
        previous_release: rel.previous.clone(),
        notes: rel.notes.clone(),
        files: Vec::new(),
        datasets,
    };

    let listed: BTreeMap<String, String> = m
        .datasets
        .iter()
        .map(|d| (d.id.clone(), d.dsv.clone()))
        .collect();
    let prev: BTreeMap<String, String> = match &rel.previous {
        Some(p) => sqlx::query_as::<_, (String, String)>(
            "SELECT rd.dataset_id, v.dsv FROM data.release_datasets rd
             JOIN data.dataset_versions v ON v.id = rd.version_id WHERE rd.data_version = $1",
        )
        .bind(p)
        .fetch_all(pool)
        .await?
        .into_iter()
        // A dataset no longer in the catalogue, or now internal, is not named.
        .filter(|(id, _)| {
            cat.datasets
                .get(id)
                .is_some_and(|d| licensing(&cat, &d.source_ids).2.listed())
                || listed.contains_key(id)
        })
        .collect(),
        None => BTreeMap::new(),
    };
    let titles: BTreeMap<String, String> = cat
        .datasets
        .values()
        .map(|d| (d.id.clone(), d.title.clone()))
        .collect();
    let summaries: BTreeMap<String, String> = sqlx::query_as::<_, (String, String)>(
        "SELECT dataset_id, summary FROM data.changelog WHERE data_version = $1",
    )
    .bind(&release)
    .fetch_all(pool)
    .await?
    .into_iter()
    .collect();
    let diff = manifest::diff_releases(&prev, &listed);
    let changelog = manifest::changelog_md(&m, &diff, &titles, &summaries);
    write_atomic(&rel_dir.join("CHANGELOG.md"), changelog.as_bytes()).await?;
    m.files
        .push(file_entry(&rel_dir, "CHANGELOG.md", &release_dir_url(&release)).await?);
    let bytes = serde_json::to_vec_pretty(&m)?;
    let manifest_path = rel_dir.join("manifest.json");
    let manifest_written = write_atomic(&manifest_path, &bytes).await?;
    let manifest_url = format!("{}manifest.json", release_dir_url(&release));

    let current = rel.is_current.unwrap_or(false);
    if current {
        let (sha, n) = file_sha256(&manifest_path).await?;
        let latest = Latest {
            release: release.clone(),
            created_at: m.created_at.clone(),
            manifest: manifest_url.clone(),
            manifest_sha256: sha,
            manifest_bytes: n,
            changelog: format!("{}CHANGELOG.md", release_dir_url(&release)),
        };
        let releases_root = store.root().join(Ns::Release.dir());
        write_atomic(
            &releases_root.join("latest.json"),
            &serde_json::to_vec_pretty(&latest)?,
        )
        .await?;
        if let Err(e) = point(&releases_root.join("current"), &release).await {
            tracing::warn!(error = %format!("{e:#}"), "export: releases/current not updated");
        }
        for d in m.datasets.iter().filter(|d| !d.files.is_empty()) {
            let link = store
                .root()
                .join(Ns::Dataset.dir())
                .join(&d.id)
                .join("latest");
            if let Err(e) = point(&link, &d.dsv).await {
                tracing::warn!(dataset = %d.id, error = %format!("{e:#}"), "export: latest link not updated");
            }
        }
    }
    let failed = outcomes.iter().filter(|o| o.outcome == "failed").count();
    tracing::info!(release = %release, manifest_written, failed, "export: release manifest");
    Ok(BuildReport {
        release: Some(release),
        current,
        datasets: outcomes,
        manifest: Some(manifest_url),
        manifest_written,
        failed,
        duration_ms: t0.elapsed().as_millis(),
    })
}

/// Under the lock no other export runs, so every `.export-*` work
/// directory in `tmp/` is left over from a killed build.
async fn clean_stale_tmp(store: &FsStore) {
    let tmp = store.root().join(Ns::Tmp.dir());
    let Ok(mut rd) = tokio::fs::read_dir(&tmp).await else {
        return;
    };
    while let Ok(Some(e)) = rd.next_entry().await {
        if e.file_name().to_string_lossy().starts_with(".export-") {
            let _ = tokio::fs::remove_dir_all(e.path()).await;
        }
    }
}

/// Writes one dataset version's directory. `None` when there is nothing to
/// export for it (no observations, no features).
async fn export_dsv(
    pool: &PgPool,
    store: &FsStore,
    cal: &Calendars,
    job: &Job,
    dir: &Path,
) -> Result<Option<(DirIndex, Option<u64>, Option<u64>)>> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = &job.v.dataset_id;
    let dsv = &job.v.dsv;
    let work: PathBuf = store.root().join(Ns::Tmp.dir()).join(format!(
        ".export-{}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        id.chars().take(40).collect::<String>()
    ));
    let _ = tokio::fs::remove_dir_all(&work).await;
    tokio::fs::create_dir_all(&work).await?;
    let res = export_into(pool, cal, job, &work).await;
    let res = match res {
        Ok(Some(r)) => {
            if tokio::fs::try_exists(dir).await.unwrap_or(false) {
                tokio::fs::remove_dir_all(dir).await?;
            }
            tokio::fs::create_dir_all(dir.parent().context("dataset dir has no parent")?).await?;
            tokio::fs::rename(&work, dir)
                .await
                .with_context(|| format!("moving the export of {id} {dsv} into place"))?;
            Ok(Some(r))
        }
        other => other,
    };
    let _ = tokio::fs::remove_dir_all(&work).await;
    res
}

async fn export_into(
    pool: &PgPool,
    cal: &Calendars,
    job: &Job,
    work: &Path,
) -> Result<Option<(DirIndex, Option<u64>, Option<u64>)>> {
    let url_dir = dataset_dir_url(&job.v.dataset_id, &job.v.dsv);
    let (rows, dims) = write_observations(pool, cal, job, work).await?;
    let features = write_features(pool, job, &work.join("features.geojson.gz")).await?;
    let mut data_files: Vec<&str> = Vec::new();
    if rows.is_some() {
        data_files.extend(["data.parquet", "data.csv.gz"]);
    }
    if features.is_some() {
        data_files.push("features.geojson.gz");
    }
    if data_files.is_empty() {
        return Ok(None);
    }
    let mut entries = Vec::new();
    for f in &data_files {
        entries.push(file_entry(work, f, &url_dir).await?);
    }
    let cols = if rows.is_some() {
        files::columns(&dims)
    } else {
        Vec::new()
    };
    let mut meta = job.meta.clone();
    if let Some(n) = rows {
        meta.rows = i64::try_from(n).unwrap_or(i64::MAX);
    }
    let pkg = docs::datapackage(&meta, &entries, &cols);
    tokio::fs::write(
        work.join("datapackage.json"),
        serde_json::to_vec_pretty(&pkg)?,
    )
    .await?;
    let mut listed: Vec<&str> = data_files.clone();
    listed.extend(["datapackage.json", "LICENSE.txt"]);
    tokio::fs::write(work.join("README.md"), docs::readme(&meta, &listed, &cols)).await?;
    tokio::fs::write(work.join("LICENSE.txt"), docs::licence_txt(&meta)).await?;
    for f in ["README.md", "LICENSE.txt", "datapackage.json"] {
        entries.push(file_entry(work, f, &url_dir).await?);
    }
    let idx = DirIndex {
        format: EXPORT_FORMAT.to_owned(),
        dataset: job.v.dataset_id.clone(),
        dsv: job.v.dsv.clone(),
        redistribution: job.meta.tier,
        files: entries,
    };
    tokio::fs::write(work.join(FILES_JSON), serde_json::to_vec_pretty(&idx)?).await?;
    Ok(Some((idx, rows, features)))
}

/// (obs_id, indicator key, geo code, geo level, freq, time_start, dims key,
/// value, lo, hi, basis, status, flags)
type ObsRow = (
    i64,
    i32,
    String,
    i16,
    i8,
    NaiveDate,
    i32,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    i16,
    i16,
    i32,
);

/// Streams the version's observations into `data.parquet` + `data.csv.gz`.
/// Returns the row count (`None` when the version has none) and the
/// dimension ids used.
async fn write_observations(
    pool: &PgPool,
    cal: &Calendars,
    job: &Job,
    work: &Path,
) -> Result<(Option<u64>, Vec<String>)> {
    let (key, seq) = (job.v.dataset_key, job.v.seq);
    let present: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM data.observations
                        WHERE dataset_key = $1 AND vfrom <= $2 AND vto >= $2)",
    )
    .bind(key)
    .bind(seq)
    .fetch_one(pool)
    .await?;
    if !present {
        return Ok((None, Vec::new()));
    }
    // Dimension combinations the version uses → the dimension columns.
    let combos: Vec<(i32, Option<String>)> = sqlx::query_as(
        "SELECT k.dims_key, ds.dims FROM (
             SELECT DISTINCT dims_key FROM data.observations
             WHERE dataset_key = $1 AND vfrom <= $2 AND vto >= $2) k
         LEFT JOIN catalog.dim_sets ds ON ds.key = k.dims_key",
    )
    .bind(key)
    .bind(seq)
    .fetch_all(pool)
    .await?;
    let parsed: Vec<(i32, BTreeMap<String, String>)> = combos
        .into_iter()
        .map(|(k, text)| {
            let m = text
                .unwrap_or_default()
                .split(';')
                .filter_map(|p| p.split_once('='))
                .map(|(a, b)| (a.to_owned(), b.to_owned()))
                .collect();
            (k, m)
        })
        .collect();
    let dims: Vec<String> = parsed
        .iter()
        .flat_map(|(_, m)| m.keys().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let dim_cols: HashMap<i32, Vec<Option<String>>> = parsed
        .into_iter()
        .map(|(k, m)| (k, dims.iter().map(|d| m.get(d).cloned()).collect()))
        .collect();
    // Indicator key → (id, unit, unit_mult, decimals).
    let inds: HashMap<i32, (String, Option<String>, i16, Option<i16>)> =
        sqlx::query_as::<_, (i32, String, Option<String>, i16, Option<i16>)>(
            "SELECT key, id, unit_code, unit_mult, decimals FROM catalog.indicators
             WHERE key IN (SELECT DISTINCT indicator_key FROM data.observations
                           WHERE dataset_key = $1 AND vfrom <= $2 AND vto >= $2)",
        )
        .bind(key)
        .bind(seq)
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(|(k, id, u, m, d)| (k, (id, u, m, d)))
        .collect();

    let kv = vec![
        ("ldl:dataset".to_owned(), job.v.dataset_id.clone()),
        ("ldl:dsv".to_owned(), job.v.dsv.clone()),
        (
            "ldl:first_release".to_owned(),
            job.meta.first_release.clone(),
        ),
        (
            "ldl:redistribution".to_owned(),
            job.meta.tier.as_str().to_owned(),
        ),
        (
            "ldl:attribution".to_owned(),
            job.meta.attribution().join("; "),
        ),
        ("ldl:citation".to_owned(), job.meta.citation()),
    ];
    let (wd, id, dcols) = (work.to_path_buf(), job.v.dataset_id.clone(), dims.clone());
    let mut writer =
        tokio::task::spawn_blocking(move || ObsWriter::create(&wd, &id, &dcols, kv)).await??;

    let mut rows = sqlx::query_as::<_, ObsRow>(
        "SELECT o.obs_id, o.indicator_key, u.code, o.geo_level, o.freq, o.time_start, o.dims_key,
                o.value, o.lo, o.hi, o.basis, o.status, o.flags
         FROM data.observations o
         JOIN geo.units u ON u.key = o.geo_key
         JOIN catalog.indicators i ON i.key = o.indicator_key
         LEFT JOIN catalog.dim_sets ds ON ds.key = o.dims_key
         WHERE o.dataset_key = $1 AND o.vfrom <= $2 AND o.vto >= $2
         ORDER BY i.id COLLATE \"C\", u.code COLLATE \"C\", o.time_start, o.freq,
                  coalesce(ds.dims, '') COLLATE \"C\"",
    )
    .bind(key)
    .bind(seq)
    .fetch(pool);
    let mut chunk: Vec<ObsOut> = Vec::with_capacity(ROW_GROUP.min(65_536));
    let mut period_cache: HashMap<(i8, NaiveDate), String> = HashMap::new();
    while let Some((obs_id, ik, geo, level, freq, start, dk, value, lo, hi, basis, status, flags)) =
        rows.try_next().await?
    {
        let (ind, unit, mult, dec) = inds
            .get(&ik)
            .with_context(|| format!("observation {obs_id}: unknown indicator key {ik}"))?;
        let period = match period_cache.get(&(freq, start)) {
            Some(p) => p.clone(),
            None => {
                let f = Freq::from_db(freq)
                    .with_context(|| format!("observation {obs_id}: bad freq {freq}"))?;
                let p = Period { freq: f, start }.render(cal);
                period_cache.insert((freq, start), p.clone());
                p
            }
        };
        let names = Flags::from_db_lossy(flags).names();
        chunk.push(ObsOut {
            indicator: ind.clone(),
            geo,
            geo_level: level,
            period,
            time_start: start,
            dims: dim_cols
                .get(&dk)
                .cloned()
                .unwrap_or_else(|| vec![None; dims.len()]),
            value: value.map(|v| manifest::round_value(v, *dec)),
            unit: unit.clone(),
            unit_mult: *mult,
            lo: lo.map(|v| manifest::round_value(v, *dec)),
            hi: hi.map(|v| manifest::round_value(v, *dec)),
            basis: Basis::from_code(basis).map_or("reported", Basis::as_str),
            status: Status::from_code(status).map_or("normal", Status::as_str),
            flags: (!names.is_empty()).then(|| names.join(";")),
            obs_id,
        });
        if chunk.len() >= ROW_GROUP {
            let full = std::mem::take(&mut chunk);
            writer = tokio::task::spawn_blocking(move || -> Result<ObsWriter> {
                writer.write(&full)?;
                Ok(writer)
            })
            .await??;
        }
    }
    drop(rows);
    let n = tokio::task::spawn_blocking(move || -> Result<u64> {
        writer.write(&chunk)?;
        writer.finish()
    })
    .await??;
    Ok((Some(n), dims))
}

/// Streams a features dataset (or a boundary dataset's units) into
/// `features.geojson.gz`. `None` when there is nothing to write.
async fn write_features(pool: &PgPool, job: &Job, path: &Path) -> Result<Option<u64>> {
    let flag_bits: Vec<i32> = lanka_core::flags::REGISTRY
        .iter()
        .map(|(b, _)| i32::from(*b))
        .collect();
    let flag_names: Vec<String> = lanka_core::flags::REGISTRY
        .iter()
        .map(|(_, n)| (*n).to_owned())
        .collect();
    let mut stream = match (job.v.kind.as_str(), &job.v.boundary_set) {
        ("features", _) => sqlx::query_scalar::<_, String>(
            "SELECT json_build_object('type', 'Feature', 'id', f.feature_key,
                'properties', coalesce(f.attrs, '{}'::jsonb) || jsonb_strip_nulls(jsonb_build_object(
                    'key', f.feature_key, 'kind', f.kind,
                    'name_en', f.name_en, 'name_si', f.name_si, 'name_ta', f.name_ta,
                    'pcode', u.code,
                    'flags', (SELECT string_agg(r.n, ';' ORDER BY r.b)
                              FROM unnest($3::int[], $4::text[]) AS r(b, n)
                              WHERE f.flags & (1 << r.b) <> 0))),
                'geometry', ST_AsGeoJSON(f.geom, 6)::json)::text
             FROM geo.features f LEFT JOIN geo.units u ON u.key = f.unit_key
             WHERE f.dataset_key = $1 AND f.vfrom <= $2 AND f.vto >= $2
             ORDER BY f.feature_id",
        )
        .bind(job.v.dataset_key)
        .bind(job.v.seq)
        .bind(flag_bits)
        .bind(flag_names)
        .fetch(pool),
        ("boundaries", Some(set)) => sqlx::query_scalar::<_, String>(
            "SELECT json_build_object('type', 'Feature', 'id', u.code,
                'properties', json_strip_nulls(json_build_object(
                    'pcode', u.code, 'level', u.level, 'parent', p.code,
                    'name_en', u.name_en, 'name_si', u.name_si, 'name_ta', u.name_ta,
                    'area_km2', round(g.area_km2::numeric, 3), 'boundary_set', g.boundary_set)),
                'geometry', ST_AsGeoJSON(g.geom, 6)::json)::text
             FROM geo.unit_geoms g JOIN geo.units u ON u.key = g.unit_key
             LEFT JOIN geo.units p ON p.key = u.parent_key
             WHERE g.boundary_set = $1
             ORDER BY u.level, u.code COLLATE \"C\"",
        )
        .bind(set)
        .fetch(pool),
        _ => return Ok(None),
    };
    let p = path.to_path_buf();
    let mut w = tokio::task::spawn_blocking(move || GeoJsonWriter::create(&p)).await??;
    let mut chunk: Vec<String> = Vec::with_capacity(4096);
    while let Some(f) = stream.try_next().await? {
        chunk.push(f);
        if chunk.len() >= 4096 {
            let full = std::mem::take(&mut chunk);
            w = tokio::task::spawn_blocking(move || -> Result<GeoJsonWriter> {
                w.write(&full)?;
                Ok(w)
            })
            .await??;
        }
    }
    drop(stream);
    let n = tokio::task::spawn_blocking(move || -> Result<u64> {
        w.write(&chunk)?;
        w.finish()
    })
    .await??;
    if n == 0 {
        tokio::fs::remove_file(path).await?;
        return Ok(None);
    }
    Ok(Some(n))
}

/// The release hook: exports the current release and never fails the
/// caller (a release is never rolled back for its downloads). Failures are
/// logged; the next release, worker start or hourly retry tries again.
pub async fn after_release(pool: &PgPool, store: &FsStore) -> Option<BuildReport> {
    match build(pool, store, &BuildOpts::default()).await {
        Ok(r) => {
            if r.failed > 0 {
                tracing::warn!(release = ?r.release, failed = r.failed, "export: some datasets failed; retried next time");
            }
            Some(r)
        }
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "export: release downloads not built; retried next time");
            None
        }
    }
}

/// `true` for a `NOTIFY lanka_release` payload that announces a release
/// (the channel also carries `registry-sync`, `serve-rebuild` …).
#[must_use]
pub fn is_release_payload(p: &str) -> bool {
    p.split_once('.').is_some_and(|(d, n)| {
        d.len() == 8
            && d.bytes().all(|b| b.is_ascii_digit())
            && !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
    })
}

/// Keeps the bulk downloads of the current release built: once at start
/// (catch-up), on every `NOTIFY lanka_release` that announces a release,
/// and every `retry` (picks up datasets that failed). Runs until `shutdown`.
pub async fn watch_releases(
    pool: PgPool,
    store: FsStore,
    retry: Duration,
    shutdown: impl std::future::Future<Output = ()>,
) {
    tokio::pin!(shutdown);
    let mut tick = tokio::time::interval(retry.max(Duration::from_secs(60)));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let mut listener = match PgListener::connect_with(&pool).await {
            Ok(mut l) => match l.listen("lanka_release").await {
                Ok(()) => Some(l),
                Err(e) => {
                    tracing::warn!(error = %e, "export: LISTEN lanka_release failed");
                    None
                }
            },
            Err(e) => {
                tracing::warn!(error = %e, "export: listener connection failed");
                None
            }
        };
        loop {
            let run = tokio::select! {
                () = &mut shutdown => return,
                _ = tick.tick() => true,
                n = async {
                    match listener.as_mut() {
                        Some(l) => l.recv().await,
                        None => std::future::pending().await,
                    }
                } => match n {
                    Ok(n) => is_release_payload(n.payload()),
                    Err(e) => {
                        tracing::warn!(error = %e, "export: listener lost; reconnecting");
                        break;
                    }
                },
            };
            if run {
                let _ = after_release(&pool, &store).await;
            }
            if listener.is_none() {
                // Retry the LISTEN at the next tick.
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_payloads() {
        assert!(is_release_payload("20261205.1"));
        assert!(is_release_payload("20261205.12"));
        for p in [
            "registry-sync",
            "serve-rebuild",
            "hash-backfill",
            "2026.1",
            "20261205.",
            "20261205",
        ] {
            assert!(!is_release_payload(p), "{p}");
        }
    }

    #[test]
    fn licensing_takes_the_strictest_tier() {
        use lanka_core::catalog::{LicenceInfo, SourceInfo};
        let mut cat = Catalog::default();
        for (id, status, red) in [
            ("cc-by-4.0", "open", "bulk"),
            ("lk-gov", "permission_unclear", "api"),
        ] {
            cat.licences.insert(
                id.to_owned(),
                LicenceInfo {
                    id: id.into(),
                    status: status.into(),
                    url: None,
                    spdx: None,
                    redistribution: red.into(),
                },
            );
        }
        for (id, lic) in [("a", "cc-by-4.0"), ("b", "lk-gov"), ("c", "missing")] {
            cat.sources.insert(
                id.to_owned(),
                SourceInfo {
                    id: id.into(),
                    publisher: format!("Pub {id}"),
                    title: format!("Source {id}"),
                    homepage: "https://example.org".into(),
                    licence_id: lic.into(),
                    attribution: format!("Pub {id}"),
                    cadence: "annual".into(),
                    access_method: "api".into(),
                    themes: Vec::new(),
                    status: "active".into(),
                },
            );
        }
        let (s, l, t) = licensing(&cat, &["a".into()]);
        assert_eq!((s.len(), l.len(), t), (1, 1, Tier::Bulk));
        let (_, l, t) = licensing(&cat, &["a".into(), "b".into()]);
        assert_eq!((l.len(), t), (2, Tier::Api));
        // A licence the catalogue does not know: metadata only.
        assert_eq!(licensing(&cat, &["a".into(), "c".into()]).2, Tier::Link);
        // No sources at all: metadata only.
        assert_eq!(licensing(&cat, &[]).2, Tier::Link);
    }

    #[tokio::test]
    async fn atomic_writes_and_complete_directories() {
        let root = std::env::temp_dir().join(format!("lanka-export-dir-{}", std::process::id()));
        let _ = tokio::fs::remove_dir_all(&root).await;
        let dir = root.join("datasets/x/dsv_1");
        assert!(
            write_atomic(&dir.join("a.txt"), b"hello")
                .await
                .unwrap_or(false)
        );
        assert!(
            !write_atomic(&dir.join("a.txt"), b"hello")
                .await
                .unwrap_or(true)
        );
        let e = file_entry(&dir, "a.txt", "/dl/datasets/x/dsv_1/")
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            e.sha256,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        assert_eq!(e.bytes, 5);
        let idx = DirIndex {
            format: EXPORT_FORMAT.into(),
            dataset: "x".into(),
            dsv: "dsv_1".into(),
            redistribution: Tier::Bulk,
            files: vec![e],
        };
        tokio::fs::write(
            dir.join(FILES_JSON),
            serde_json::to_vec(&idx).unwrap_or_default(),
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
        assert!(
            read_complete(&dir, "x", "dsv_1", Tier::Bulk, true)
                .await
                .is_some()
        );
        // A tier change or a different format invalidates the directory.
        assert!(
            read_complete(&dir, "x", "dsv_1", Tier::Api, false)
                .await
                .is_none()
        );
        assert!(
            read_complete(&dir, "x", "dsv_2", Tier::Bulk, false)
                .await
                .is_none()
        );
        // Same size, different bytes: only `verify` notices.
        tokio::fs::write(dir.join("a.txt"), b"jello")
            .await
            .unwrap_or_default();
        assert!(
            read_complete(&dir, "x", "dsv_1", Tier::Bulk, false)
                .await
                .is_some()
        );
        assert!(
            read_complete(&dir, "x", "dsv_1", Tier::Bulk, true)
                .await
                .is_none()
        );
        tokio::fs::remove_file(dir.join("a.txt"))
            .await
            .unwrap_or_default();
        assert!(
            read_complete(&dir, "x", "dsv_1", Tier::Bulk, false)
                .await
                .is_none()
        );
        point(&root.join("datasets/x/latest"), "dsv_1")
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        point(&root.join("datasets/x/latest"), "dsv_2")
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        #[cfg(unix)]
        assert_eq!(
            tokio::fs::read_link(root.join("datasets/x/latest"))
                .await
                .unwrap_or_default(),
            PathBuf::from("dsv_2")
        );
        let _ = tokio::fs::remove_dir_all(&root).await;
    }
}
