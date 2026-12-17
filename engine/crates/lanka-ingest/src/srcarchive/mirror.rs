//! `lanka sources mirror`: publish the raw source files of the datasets whose
//! licence allows it to `lanka-data-layer/archive-sources` (ADR 0029).
//!
//! **Per artifact** (idempotent, resumable; a few at a time), the same steps as
//! the gazette PDFs ([`crate::docs::mirror`]):
//!
//! 1. an asset of that name whose GitHub digest and size equal ours is adopted;
//! 2. one with a wrong digest (or a broken upload) is deleted;
//! 3. otherwise the local blob is re-hashed against the database, uploaded and
//!    the asset's `digest` and size compared with our SHA-256 and byte count;
//! 4. only then is `ops.artifacts.mirror_verified_at` set.
//!
//! **Per source**, after its artifacts: `metadata/<source>.jsonl`, the README,
//! the NOTICE (licence and attribution per source) and the weekly `verify`
//! workflow are written, committed and pushed.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, SecondsFormat, Utc};
use futures::StreamExt;
use lanka_store::{BlobStore, Ns};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgPool;

use super::private::ensure_private_repo;
use super::{
    BucketTotals, DEFAULT_REPO, Licence, MAX_ASSETS, Plan, Verdict, asset_name, asset_url,
    classify, release_tag,
};
use crate::docs::files::blob_ref;
use crate::docs::gh::{Gh, GhCli, GhStats};
use crate::docs::mirror::{
    Ctx, DEFAULT_DB_RETRY_WAITS, db_unavailable, db_unavailable_err, git, human_bytes,
    prepare_clone, push_pinned, put_verified, refused, refused_err, retry_db, sha_file, to_jsonl,
    verify_clone_origin,
};

const VERIFY_WORKFLOW: &str = include_str!("../../assets/sources/verify.yml");
const VERIFY_WORKFLOW_PRIVATE: &str = include_str!("../../assets/sources/verify-private.yml");
const VERIFY_SCRIPT: &str = include_str!("../../assets/sources/verify.py");

/// Which archive repository a source mirror run targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Target {
    /// Public archive (`archive-sources`): ONLY artifacts whose licence
    /// verdict is [`Verdict::Allowed`]. Denied files can never reach it.
    #[default]
    Public,
    /// Private archive (`archive-private`): ONLY artifacts whose licence
    /// verdict is [`Verdict::Denied`]. Refused unless GitHub confirms the
    /// repository is `private: true`.
    Private,
}

#[derive(Debug, Clone)]
pub struct SourcesOptions {
    /// Local clone of the archive repository (cloned when missing).
    pub repo_dir: PathBuf,
    /// Only these source ids; empty = every source matching [`Self::target`].
    pub sources: Vec<String>,
    /// Plan and check against GitHub (read-only); upload, record and commit nothing.
    pub dry_run: bool,
    /// At most this many artifacts in the run.
    pub limit: Option<usize>,
    pub github_repo: String,
    /// Public (allowlisted licences only) or private (denied licences only).
    pub target: Target,
    pub gh_bin: String,
    pub token: Option<String>,
    pub clone_url: Option<String>,
    /// Artifacts in flight (1-4).
    pub concurrency: usize,
    /// Content-creating requests allowed per minute and per hour (0 = no pacing).
    pub per_minute: u32,
    pub per_hour: u32,
    pub max_assets: usize,
    /// Waits between database retries when the database is unavailable.
    pub db_retry_waits: Vec<Duration>,
}

impl SourcesOptions {
    #[must_use]
    pub fn new(repo_dir: impl Into<PathBuf>) -> Self {
        Self {
            repo_dir: repo_dir.into(),
            sources: Vec::new(),
            dry_run: false,
            limit: None,
            github_repo: DEFAULT_REPO.to_owned(),
            target: Target::Public,
            gh_bin: "gh".to_owned(),
            token: None,
            clone_url: None,
            concurrency: 2,
            per_minute: 80,
            per_hour: 500,
            max_assets: MAX_ASSETS,
            db_retry_waits: DEFAULT_DB_RETRY_WAITS.to_vec(),
        }
    }

    /// Options targeting the private archive repository for denied-licence artifacts.
    #[must_use]
    pub fn private(repo_dir: impl Into<PathBuf>, github_repo: impl Into<String>) -> Self {
        Self {
            github_repo: github_repo.into(),
            target: Target::Private,
            ..Self::new(repo_dir)
        }
    }
}

// ── database ───────────────────────────────────────────────────────────────

/// An artifact with the licence of its source.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Row {
    pub id: i64,
    pub source_id: String,
    pub sha256: String,
    pub bytes: i64,
    pub url: String,
    pub fetched_at: DateTime<Utc>,
    pub media_type: Option<String>,
    pub edition: Option<String>,
    pub mirror_repo: Option<String>,
    pub mirror_tag: Option<String>,
    pub mirror_asset: Option<String>,
    pub mirror_url: Option<String>,
    pub mirror_sha256: Option<String>,
    pub mirror_verified_at: Option<DateTime<Utc>>,
    pub local: bool,
    pub licence_id: String,
    pub licence_status: String,
    pub redistribution: String,
    pub non_commercial: bool,
    pub attribution: Option<String>,
    pub licence_url: Option<String>,
    pub publisher: String,
    pub title: String,
    pub homepage: Option<String>,
    /// The source was dropped from the registry (registry sync marks it
    /// retired): its files get no new uploads, but the ones already mirrored
    /// stay listed, with their attribution, in that repository's README and
    /// NOTICE.
    pub retired: bool,
    /// A source that is not retired also uses these bytes (`ops.artifacts`
    /// is one row per sha256, owned by whichever source fetched it first):
    /// an extract of that source read it, or one of its runs fetched it.
    pub live_use: bool,
}

impl Row {
    #[must_use]
    pub fn licence(&self) -> Licence {
        Licence {
            id: self.licence_id.clone(),
            status: self.licence_status.clone(),
            redistribution: self.redistribution.clone(),
            non_commercial: self.non_commercial,
        }
    }

    #[must_use]
    pub fn verdict(&self) -> Verdict {
        classify(&self.licence())
    }

    /// Verified on GitHub against the artifact's current checksum.
    #[must_use]
    pub fn mirrored(&self) -> bool {
        self.mirror_verified_at.is_some()
            && self
                .mirror_sha256
                .as_deref()
                .is_some_and(|m| m.eq_ignore_ascii_case(&self.sha256))
    }

    /// Verified on GitHub specifically in `repo`.
    #[must_use]
    pub fn mirrored_in(&self, repo: &str) -> bool {
        self.mirrored() && self.mirror_repo.as_deref() == Some(repo)
    }

    /// Dropped with its retired source: owned by a retired source and used
    /// by no source that is not retired. A retired owner's file that a live
    /// source still uses is archived like any other (the archive gate,
    /// `infra/v2/verify-archive.sh`, requires it).
    #[must_use]
    pub fn dropped(&self) -> bool {
        self.retired && !self.live_use
    }

    /// Still to be uploaded to the repository of `target`: on its side of the
    /// licence allowlist, not yet verified there, and not [`Row::dropped`].
    #[must_use]
    pub fn wants_upload(&self, target: Target) -> bool {
        !self.dropped()
            && !self.mirrored()
            && self.verdict().allowed() == (target == Target::Public)
    }

    #[must_use]
    pub fn bytes_u64(&self) -> u64 {
        u64::try_from(self.bytes).unwrap_or(0)
    }
}

/// Every artifact that is not a gazette PDF or a portrait, with its source's
/// licence, oldest first. `sources` filters when non-empty. Artifacts of a
/// retired source are included (README and NOTICE still credit what is
/// mirrored); [`Row::wants_upload`] and [`plan`] leave them out unless a live
/// source uses them too ([`Row::dropped`]).
pub async fn load(pool: &PgPool, sources: &[String]) -> Result<(Vec<Row>, usize)> {
    Ok(load_sqlx(pool, sources).await?)
}

async fn load_sqlx(
    pool: &PgPool,
    sources: &[String],
) -> std::result::Result<(Vec<Row>, usize), sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT a.id, a.source_id, encode(a.sha256, 'hex') AS sha256, a.bytes, a.url, a.fetched_at,
                a.media_type, a.edition, a.mirror_repo, a.mirror_tag, a.mirror_asset, a.mirror_url,
                a.mirror_sha256, a.mirror_verified_at, a.local,
                s.licence_id, l.status::text AS licence_status, l.redistribution, l.non_commercial,
                s.spec #>> '{licence,attribution}' AS attribution,
                coalesce(s.spec #>> '{licence,url}', l.url) AS licence_url,
                s.publisher, s.title, s.homepage, s.status = 'retired' AS retired,
                (EXISTS (SELECT 1 FROM ops.extract_artifacts ea
                           JOIN ops.extracts e ON e.id = ea.extract_id
                           JOIN catalog.sources es ON es.id = e.source_id
                          WHERE ea.artifact_id = a.id AND es.status <> 'retired')
                 OR EXISTS (SELECT 1 FROM ops.run_artifacts ra
                              JOIN ops.ingestion_runs r ON r.id = ra.run_id
                              JOIN catalog.sources rs ON rs.id = r.source_id
                             WHERE ra.artifact_id = a.id AND rs.status <> 'retired')) AS live_use
           FROM ops.artifacts a
           JOIN catalog.sources s ON s.id = a.source_id
           JOIN catalog.licences l ON l.id = s.licence_id
          WHERE a.purged_at IS NULL
            AND (cardinality($1::text[]) = 0 OR a.source_id = ANY($1))
            AND NOT EXISTS (SELECT 1 FROM docs.files f WHERE f.sha256 = encode(a.sha256, 'hex'))
            AND NOT EXISTS (SELECT 1 FROM civic.person_media m
                             WHERE m.sha256 = encode(a.sha256, 'hex')
                                OR m.derivatives::text LIKE '%' || encode(a.sha256, 'hex') || '%')
          ORDER BY a.source_id, a.id",
    )
    .bind(sources)
    .fetch_all(pool)
    .await?;
    let excluded: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ops.artifacts a
          WHERE EXISTS (SELECT 1 FROM docs.files f WHERE f.sha256 = encode(a.sha256, 'hex'))
             OR EXISTS (SELECT 1 FROM civic.person_media m WHERE m.sha256 = encode(a.sha256, 'hex'))",
    )
    .fetch_one(pool)
    .await?;
    Ok((rows, usize::try_from(excluded).unwrap_or(0)))
}

/// Counts and bytes per licence bucket, allowed and denied. Artifacts dropped
/// with a retired source ([`Row::dropped`]) are only counted in
/// `retired_artifacts`: they are not planned for either archive.
#[must_use]
pub fn plan(rows: &[Row], excluded: usize) -> Plan {
    let mut p = Plan {
        excluded_other_archive: excluded,
        ..Plan::default()
    };
    for r in rows {
        if r.dropped() {
            p.retired_artifacts += 1;
            continue;
        }
        let v = r.verdict();
        let (map, n, b) = if v.allowed() {
            (
                &mut p.allowed,
                &mut p.allowed_artifacts,
                &mut p.allowed_bytes,
            )
        } else {
            (&mut p.denied, &mut p.denied_artifacts, &mut p.denied_bytes)
        };
        let t: &mut BucketTotals = map.entry(v.bucket().to_owned()).or_default();
        t.artifacts += 1;
        t.bytes += r.bytes_u64();
        if !t.sources.contains(&r.source_id) {
            t.sources.push(r.source_id.clone());
        }
        if r.mirrored() {
            t.mirrored += 1;
            t.mirrored_bytes += r.bytes_u64();
        }
        *n += 1;
        *b += r.bytes_u64();
    }
    p
}

// ── report ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, Serialize)]
pub struct SourceReport {
    pub source: String,
    pub licence: String,
    pub artifacts: usize,
    pub bytes: u64,
    pub uploaded: usize,
    pub adopted: usize,
    pub would_upload: usize,
    pub failed: usize,
    pub releases: BTreeMap<String, usize>,
    pub committed: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SourcesReport {
    pub dry_run: bool,
    pub repo: String,
    pub plan: Plan,
    pub selected: usize,
    pub selected_bytes: u64,
    pub uploaded: usize,
    pub adopted: usize,
    pub would_upload: usize,
    pub would_adopt: usize,
    pub failed: usize,
    pub bytes_uploaded: u64,
    pub sources: Vec<SourceReport>,
    pub errors: Vec<String>,
    pub github: GhStats,
    pub elapsed_secs: u64,
    pub message: String,
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Uploaded,
    Adopted,
    WouldUpload,
    WouldAdopt,
}

// ── one artifact ───────────────────────────────────────────────────────────

fn source_release_notes(r: &Row, target: Target) -> String {
    match target {
        Target::Public => format!(
            "Source files of {} ({}), as fetched by Lanka Data Layer and redistributed unchanged under {}{}.\n\n\
             One asset per file, named `<first 12 hex of the SHA-256>-<original name>`. Each file's upstream URL, \
             SHA-256, size, licence and link are in the repository's `metadata/{}.jsonl` (GitHub also computes a \
             SHA-256 digest for every asset). Attribution and licence terms: NOTICE.md.",
            r.title,
            r.publisher,
            r.licence_id,
            r.attribution
                .as_deref()
                .map(|a| format!(" (attribution: {a})"))
                .unwrap_or_default(),
            super::sanitize_tag(&r.source_id),
        ),
        Target::Private => format!(
            "Private archive copy of source files for {} ({}, licence `{}`).\n\n\
             Held privately because the licence does not clearly allow public redistribution. \
             One asset per file, named `<first 12 hex of the SHA-256>-<original name>`, verified against \
             GitHub's SHA-256 digest and listed in `metadata/{}.jsonl`.",
            r.title,
            r.publisher,
            r.licence_id,
            super::sanitize_tag(&r.source_id),
        ),
    }
}

async fn mirror_one(ctx: &Ctx<'_>, r: &Row, tag: &str, target: Target) -> Result<Outcome> {
    // Defense in depth: never allow a denied-licence artifact to reach a public
    // repository, and never send an open-licence artifact to the private one.
    match target {
        Target::Public => ensure!(
            r.verdict().allowed(),
            "refusing to upload denied-licence artifact #{} ({}, licence {}) to public repository {}",
            r.id,
            r.source_id,
            r.licence_id,
            ctx.repo
        ),
        Target::Private => ensure!(
            !r.verdict().allowed(),
            "refusing to upload allowlisted artifact #{} ({}, licence {}) to private repository {}",
            r.id,
            r.source_id,
            r.licence_id,
            ctx.repo
        ),
    }
    let name = asset_name(&r.sha256, &r.url, r.id, r.media_type.as_deref());
    let bytes = u64::try_from(r.bytes).context("negative byte count")?;
    let Some(rel) = ctx
        .release(
            tag,
            &format!("{} source files", r.title),
            &source_release_notes(r, target),
        )
        .await?
    else {
        return Ok(Outcome::WouldUpload);
    };
    if ctx.dry_run {
        let st = rel.lock().await;
        return Ok(match st.assets.get(&name) {
            Some(a) if a.matches(&r.sha256, bytes) => Outcome::WouldAdopt,
            _ => Outcome::WouldUpload,
        });
    }
    let existing = rel.lock().await.assets.get(&name).cloned();
    let adopt = existing
        .as_ref()
        .is_some_and(|a| a.matches(&r.sha256, bytes));
    let path = if adopt {
        PathBuf::new()
    } else {
        let blob = blob_ref(&r.sha256, r.bytes)?;
        let path = ctx
            .store
            .local_path(Ns::Raw, &blob.key)
            .with_context(|| format!("{name}: the store is not local, cannot upload from it"))?;
        ensure!(
            ctx.store.exists(Ns::Raw, &blob.key).await?,
            "{name}: the blob is not in the store (and not verified on GitHub yet)"
        );
        let (p2, want) = (path.clone(), r.sha256.clone());
        let (got, len) = tokio::task::spawn_blocking(move || sha_file(&p2))
            .await?
            .with_context(|| format!("{name}: reading the local blob"))?;
        ensure!(
            got.eq_ignore_ascii_case(&want) && len == bytes,
            "{name}: the local blob is sha256 {got} / {len} bytes, the database says {want} / {bytes}"
        );
        path
    };
    let (asset, existed) = put_verified(ctx.gh, &rel, &name, &path, &r.sha256, bytes).await?;
    ctx.note_uploaded();
    let url = asset_url(ctx.repo, tag, &name);
    let asset_id = i64::try_from(asset.id).unwrap_or(i64::MAX);
    let n = retry_db(ctx.db_retry_waits, "record mirrored artifact", || async {
        sqlx::query(
            "UPDATE ops.artifacts SET mirror_repo = $2, mirror_tag = $3, mirror_asset = $4,
                    mirror_asset_id = $5, mirror_url = $6, mirror_sha256 = $7, mirror_verified_at = now()
              WHERE id = $1 AND sha256 = decode($7, 'hex')",
        )
        .bind(r.id)
        .bind(ctx.repo)
        .bind(tag)
        .bind(&name)
        .bind(asset_id)
        .bind(&url)
        .bind(&r.sha256)
        .execute(ctx.pool)
        .await
    })
    .await?
    .rows_affected();
    ctx.note_recorded();
    ensure!(
        n == 1,
        "{name}: the artifact row changed while it was uploaded; not recorded"
    );
    Ok(if existed {
        Outcome::Adopted
    } else {
        Outcome::Uploaded
    })
}

// ── metadata and documents ─────────────────────────────────────────────────

/// One line of `metadata/<source>.jsonl`.
#[derive(Debug, Clone, Serialize)]
pub struct MetaLine {
    pub artifact_id: i64,
    pub source_id: String,
    pub sha256: String,
    pub bytes: i64,
    pub media_type: Option<String>,
    pub edition: Option<String>,
    pub upstream_url: String,
    pub fetched_at: String,
    pub licence: String,
    pub release: String,
    pub asset: String,
    pub url: String,
}

#[must_use]
pub fn meta_lines(rows: &[&Row]) -> Vec<MetaLine> {
    let mut v: Vec<MetaLine> = rows
        .iter()
        .filter(|r| r.mirrored())
        .filter_map(|r| {
            Some(MetaLine {
                artifact_id: r.id,
                source_id: r.source_id.clone(),
                sha256: r.sha256.clone(),
                bytes: r.bytes,
                media_type: r.media_type.clone(),
                edition: r.edition.clone(),
                upstream_url: r.url.clone(),
                fetched_at: r.fetched_at.to_rfc3339_opts(SecondsFormat::Secs, true),
                licence: r.licence_id.clone(),
                release: r.mirror_tag.clone()?,
                asset: r.mirror_asset.clone()?,
                url: r.mirror_url.clone()?,
            })
        })
        .collect();
    v.sort_by_key(|l| l.artifact_id);
    v
}

/// The README of the repository, with the statistics of what is mirrored.
#[must_use]
pub fn render_readme(rows: &[Row], repo: &str, at: DateTime<Utc>) -> String {
    render_readme_for(rows, repo, at, Target::Public)
}

#[must_use]
fn render_readme_for(rows: &[Row], repo: &str, at: DateTime<Utc>, target: Target) -> String {
    let mut by: BTreeMap<&str, (usize, u64, &str)> = BTreeMap::new();
    for r in rows.iter().filter(|r| r.mirrored()) {
        let e = by.entry(&r.source_id).or_insert((0, 0, &r.licence_id));
        e.0 += 1;
        e.1 += r.bytes_u64();
    }
    let total: (usize, u64) = by.values().fold((0, 0), |a, v| (a.0 + v.0, a.1 + v.1));
    let mut t = String::new();
    t.push_str("| Source | Licence | Files | Size |\n|---|---|---:|---:|\n");
    for (s, (n, b, l)) in &by {
        t.push_str(&format!(
            "| [{s}](metadata/{s}.jsonl) | {l} | {n} | {} |\n",
            human_bytes(*b)
        ));
    }
    t.push_str(&format!(
        "| **Total** | | **{}** | **{}** |\n",
        total.0,
        human_bytes(total.1)
    ));
    match target {
        Target::Public => format!(
            "# archive-sources\n\n\
             The raw source files behind the open datasets of [Lanka Data Layer](https://github.com/prabhavalabs/lanka-data-layer): \
             the exact bytes fetched from each publisher, kept so that every number can be traced to its source and re-derived. \
             It holds only files whose licence clearly allows redistribution (CC0, public domain, ODbL, CC BY and CC BY-SA, OGL, \
             CDLA-Permissive, MIT, and Sri Lankan official texts excluded from copyright by the Intellectual Property Act s. 8(b)); \
             files with unclear, restricted, non-commercial or no-derivatives terms are not published here.\n\n\
             Maintained by `lanka sources mirror`. **The files are also kept on the Lanka Data Layer server until they are verified here**; \
             after that the server may delete its copy and read it back from this repository.\n\n\
             ## Layout\n\n\
             | Path | What |\n|---|---|\n\
             | Release `<source id>` | One asset per file, named `<first 12 hex of the SHA-256>-<original name>.<ext>`. A release never holds more than {MAX_ASSETS} assets; a larger source continues in `<source id>-2`, `-3`, … |\n\
             | `metadata/<source id>.jsonl` | One line per file: the upstream URL, SHA-256, size, media type, edition, fetch time, licence, and the GitHub release, asset and `url` |\n\
             | `NOTICE.md` | The licence, attribution and terms of every source |\n\
             | `.github/workflows/verify.yml` | A weekly check of every asset against the metadata |\n\n\
             A file's link has the form `https://github.com/{repo}/releases/download/<release>/<asset>`. It redirects to a time-limited download URL; keep the stable link.\n\n\
             ## Verifying a file\n\n\
             GitHub computes a SHA-256 `digest` for every release asset. `lanka sources mirror` records a file as archived only after that digest and the size matched its own checksum, and `verify.yml` repeats the comparison every week for every file; a mismatch or a missing asset fails the workflow.\n\n\
             ```bash\n\
             jq -c 'select(.source_id == \"geonames\") | {{sha256, url}}' metadata/geonames.jsonl\n\
             curl -sL -o f.bin \"<url>\" && shasum -a 256 f.bin\n\
             ```\n\n\
             ## Statistics\n\n\
             Last mirrored: {}.\n\n{t}",
            at.format("%Y-%m-%d %H:%M UTC")
        ),
        Target::Private => format!(
            "# archive-private\n\n\
             Private archive for [Lanka Data Layer](https://github.com/prabhavalabs/lanka-data-layer): \
             holds raw source files whose licence does not clearly allow public redistribution, \
             hand-placed raster/GeoPackage `inputs/`, and non-rebuildable extracts (OCR, LLM, manual, approved or corrected).\n\n\
             **This repository must remain private.** The engine refuses to upload if GitHub reports it as public.\n\n\
             ## Layout\n\n\
             | Path | What |\n|---|---|\n\
             | Release `<source id>` | Denied-licence source artifacts, up to {MAX_ASSETS} assets per release |\n\
             | Release `inputs` | Hand-placed `inputs/` files and their `inputs.jsonl` manifest |\n\
             | Release `extracts` | Non-rebuildable Parquet extracts (`ops.extracts`) |\n\
             | `metadata/*.jsonl` | Manifests checked on demand via `.github/workflows/verify.yml` (`workflow_dispatch`) |\n\n\
             ## Statistics\n\n\
             Last mirrored: {}.\n\n{t}",
            at.format("%Y-%m-%d %H:%M UTC")
        ),
    }
}

/// NOTICE.md: licence and attribution of every source that has files here.
#[must_use]
pub fn render_notice(rows: &[Row]) -> String {
    render_notice_for(rows, Target::Public)
}

#[must_use]
fn render_notice_for(rows: &[Row], target: Target) -> String {
    let mut by: BTreeMap<&str, &Row> = BTreeMap::new();
    for r in rows.iter().filter(|r| r.mirrored()) {
        by.entry(&r.source_id).or_insert(r);
    }
    let mut out = match target {
        Target::Public => String::from(
            "# Notice\n\n\
             These files are copies of data published by third parties, redistributed **unchanged** as fetched and under the \
             licence their publisher chose. Lanka Data Layer claims no rights in them. Reuse them under the terms below and give \
             the attribution shown. The metadata in this repository (`metadata/*.jsonl`, this notice, the README) is CC BY 4.0.\n\n\
             A publisher who wants a file removed can write to the maintainers (see the Lanka Data Layer repository); it is deleted \
             from the release and its metadata line removed.\n",
        ),
        Target::Private => String::from(
            "# Notice (private archive)\n\n\
             These files are private archival copies of third-party source files whose licence does not clearly allow public \
             redistribution. They are retained solely for internal reproducibility and re-derivation by Lanka Data Layer and \
             must not be made public.\n",
        ),
    };
    for (id, r) in by {
        out.push_str(&format!(
            "\n## {id}\n\n- **Publisher:** {}\n- **Dataset:** {}\n- **Homepage:** {}\n- **Licence:** `{}`{}\n- **Attribution:** {}\n",
            r.publisher,
            r.title,
            r.homepage.as_deref().unwrap_or("-"),
            r.licence_id,
            r.licence_url
                .as_deref()
                .map(|u| format!(" ({u})"))
                .unwrap_or_default(),
            r.attribution.as_deref().unwrap_or(&r.publisher),
        ));
        match r.licence_id.as_str() {
            l if l.contains("odbl") => out.push_str(
                "- **Terms:** attribution and share-alike apply to the database; keep this notice with any copy.\n",
            ),
            l if l.contains("-sa") => {
                out.push_str("- **Terms:** attribution and share-alike apply; keep this notice with any copy.\n");
            }
            _ => {}
        }
    }
    out
}

// ── the run ────────────────────────────────────────────────────────────────

/// Mirrors the artifacts whose source licence allows it. See the module docs.
pub async fn run(
    pool: &PgPool,
    store: &dyn BlobStore,
    opts: &SourcesOptions,
) -> Result<SourcesReport> {
    let gh = GhCli::new(
        &opts.gh_bin,
        &opts.github_repo,
        opts.token.clone(),
        opts.per_minute,
        opts.per_hour,
    );
    run_with(pool, store, opts, &gh).await
}

/// [`run`] with the GitHub side supplied (tests use an in-memory one).
pub async fn run_with(
    pool: &PgPool,
    store: &dyn BlobStore,
    opts: &SourcesOptions,
    gh: &dyn Gh,
) -> Result<SourcesReport> {
    run_with_record_pool(pool, pool, store, opts, gh).await
}

/// Like [`run_with`], using `record_pool` for recording verified artifacts and committing.
#[doc(hidden)]
#[allow(clippy::too_many_lines)]
pub async fn run_with_record_pool(
    pool: &PgPool,
    record_pool: &PgPool,
    store: &dyn BlobStore,
    opts: &SourcesOptions,
    gh: &dyn Gh,
) -> Result<SourcesReport> {
    let started = Instant::now();
    // Safety guard: refuse to use a private target unless GitHub reports the
    // repository as private, checked once before any clone, release or upload.
    if opts.target == Target::Private {
        ensure_private_repo(gh, &opts.github_repo).await?;
    }
    let mut report = SourcesReport {
        dry_run: opts.dry_run,
        repo: opts.github_repo.clone(),
        ..SourcesReport::default()
    };
    let (rows, excluded) = load(pool, &[]).await?;
    report.plan = plan(&rows, excluded);

    // what to do: public = allowed only; private = denied only; never cross-wired
    let want_allowed = opts.target == Target::Public;
    let mut todo: Vec<&Row> = rows
        .iter()
        .filter(|r| r.wants_upload(opts.target))
        .filter(|r| opts.sources.is_empty() || opts.sources.contains(&r.source_id))
        .collect();
    if let Some(l) = opts.limit {
        todo.truncate(l);
    }
    report.selected = todo.len();
    report.selected_bytes = todo.iter().map(|r| r.bytes_u64()).sum();
    for s in &opts.sources {
        ensure!(
            rows.iter().any(|r| &r.source_id == s),
            "source {s:?} has no artifacts (or only gazette PDFs)"
        );
        ensure!(
            rows.iter().any(|r| &r.source_id == s && !r.dropped()),
            "source {s:?} is retired (dropped from the registry); its files are not mirrored"
        );
        let wrong_bucket = rows
            .iter()
            .find(|r| &r.source_id == s)
            .filter(|r| r.verdict().allowed() != want_allowed);
        if let Some(r) = wrong_bucket {
            if want_allowed {
                eprintln!(
                    "sources: {s}: licence {} is not on the allowlist ({}); its files stay local (or go to the private archive)",
                    r.licence_id,
                    r.verdict().bucket()
                );
            } else {
                eprintln!(
                    "sources: {s}: licence {} is on the public allowlist; skipping private archive",
                    r.licence_id
                );
            }
        }
    }
    eprintln!(
        "sources: {} artifacts ({}) to mirror{}",
        todo.len(),
        human_bytes(report.selected_bytes),
        if opts.dry_run { " (dry run)" } else { "" }
    );
    if !opts.dry_run && !todo.is_empty() {
        // Discarded paths are ignored: a source's metadata is rebuilt the next
        // time the source is mirrored.
        let _ = prepare_clone(
            &opts.repo_dir,
            &opts.github_repo,
            opts.clone_url.as_deref(),
            opts.token.as_deref(),
        )
        .map_err(|e| {
            if refused(&e) {
                refused_err(&opts.github_repo, &e)
            } else {
                e
            }
        })?;
    }

    // chunking: assets each tag already holds
    let counted: Vec<(String, i64)> = sqlx::query_as(
        "SELECT mirror_tag, count(*) FROM ops.artifacts
          WHERE mirror_tag IS NOT NULL AND mirror_verified_at IS NOT NULL AND mirror_repo = $1
          GROUP BY 1",
    )
    .bind(&opts.github_repo)
    .fetch_all(pool)
    .await?;
    let mut counts: HashMap<String, usize> = counted
        .into_iter()
        .map(|(t, n)| (t, usize::try_from(n).unwrap_or(0)))
        .collect();
    let mut tags: HashMap<i64, String> = HashMap::new();
    for r in &todo {
        let tag = match &r.mirror_tag {
            Some(t) => t.clone(),
            None => (1..)
                .map(|n| release_tag(&r.source_id, n))
                .find(|t| counts.get(t).copied().unwrap_or(0) < opts.max_assets)
                .unwrap_or_default(),
        };
        *counts.entry(tag.clone()).or_default() += usize::from(r.mirror_tag.is_none());
        tags.insert(r.id, tag);
    }

    let ctx = Ctx::new(record_pool, store, gh, &opts.github_repo, opts.dry_run)
        .with_db_retry_waits(&opts.db_retry_waits);
    let mut source_ids: Vec<&str> = todo.iter().map(|r| r.source_id.as_str()).collect();
    source_ids.dedup();
    for sid in source_ids {
        if opts.target == Target::Private && !opts.dry_run {
            ensure_private_repo(gh, &opts.github_repo).await?;
        }
        let items: Vec<&Row> = todo
            .iter()
            .copied()
            .filter(|r| r.source_id == sid)
            .collect();
        let mut sr = SourceReport {
            source: sid.to_owned(),
            licence: items[0].licence_id.clone(),
            artifacts: items.len(),
            bytes: items.iter().map(|r| r.bytes_u64()).sum(),
            ..SourceReport::default()
        };
        for r in &items {
            *sr.releases.entry(tags[&r.id].clone()).or_default() += 1;
        }
        let width = opts.concurrency.clamp(1, 4);
        let mut queue = items.into_iter();
        let mut inflight = futures::stream::FuturesUnordered::new();
        loop {
            while inflight.len() < width {
                let Some(r) = queue.next() else { break };
                let tag = tags[&r.id].clone();
                let ctx = &ctx;
                let target = opts.target;
                inflight.push(async move { (r, mirror_one(ctx, r, &tag, target).await) });
            }
            let Some((r, res)) = inflight.next().await else {
                break;
            };
            match res {
                Ok(Outcome::Uploaded) => {
                    sr.uploaded += 1;
                    report.bytes_uploaded += r.bytes_u64();
                }
                Ok(Outcome::Adopted) => sr.adopted += 1,
                Ok(Outcome::WouldAdopt) => report.would_adopt += 1,
                Ok(Outcome::WouldUpload) => sr.would_upload += 1,
                Err(e) => {
                    if let Some(u) = db_unavailable(&e) {
                        drop(inflight);
                        return Err(db_unavailable_err(&u.source, ctx.unrecorded()));
                    }
                    sr.failed += 1;
                    let msg = format!("{} #{}: {e:#}", r.source_id, r.id);
                    eprintln!("sources: FAILED {msg}");
                    if report.errors.len() < 50 {
                        report.errors.push(msg);
                    }
                }
            }
        }
        drop(inflight);
        report.uploaded += sr.uploaded;
        report.adopted += sr.adopted;
        report.would_upload += sr.would_upload;
        report.failed += sr.failed;
        if !opts.dry_run && sr.uploaded + sr.adopted > 0 {
            match commit_source(record_pool, opts, gh, sid).await {
                Ok(c) => sr.committed = c,
                Err(e) => {
                    if let Some(u) = db_unavailable(&e) {
                        return Err(db_unavailable_err(&u.source, ctx.unrecorded()));
                    }
                    let msg = format!("{sid}: commit failed: {e:#}");
                    eprintln!("sources: {msg}");
                    report.failed += 1;
                    report.errors.push(msg);
                }
            }
        }
        report.sources.push(sr);
    }
    report.github = gh.stats();
    report.elapsed_secs = started.elapsed().as_secs();
    report.message = if opts.dry_run {
        format!(
            "dry run: {} artifacts ({}) selected, {} would be uploaded, {} already on GitHub with the right digest",
            report.selected,
            human_bytes(report.selected_bytes),
            report.would_upload,
            report.would_adopt
        )
    } else if report.selected == 0 {
        "nothing to mirror".to_owned()
    } else {
        format!(
            "mirrored {} uploaded, {} adopted, {} failed ({} bytes) in {}s; {} rate-limit hits",
            report.uploaded,
            report.adopted,
            report.failed,
            report.bytes_uploaded,
            report.elapsed_secs,
            report.github.rate_limit_hits
        )
    };
    Ok(report)
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<()> {
    if std::fs::read(path).ok().as_deref() == Some(bytes) {
        return Ok(());
    }
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

fn strip_stamp(s: &str) -> String {
    s.lines()
        .filter(|l| !l.starts_with("Last mirrored:"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Rewrites the metadata of `source`, the README, NOTICE and workflow from the
/// database, then commits and pushes. Returns whether a commit was made.
async fn commit_source(
    pool: &PgPool,
    opts: &SourcesOptions,
    gh: &dyn Gh,
    source: &str,
) -> Result<bool> {
    let repo = &opts.repo_dir;
    verify_clone_origin(repo, &opts.github_repo, opts.clone_url.as_deref())?;
    if opts.target == Target::Private {
        ensure_private_repo(gh, &opts.github_repo).await?;
    }
    let (all_rows, _) = retry_db(&opts.db_retry_waits, "commit source load", || {
        load_sqlx(pool, &[])
    })
    .await?;
    let want_allowed = opts.target == Target::Public;
    // Keep each repository's metadata, README and NOTICE strictly scoped to
    // artifacts verified in THAT repository (and matching its licence target).
    let rows: Vec<Row> = all_rows
        .into_iter()
        .filter(|r| r.mirrored_in(&opts.github_repo) && r.verdict().allowed() == want_allowed)
        .collect();
    let mine: Vec<&Row> = rows.iter().filter(|r| r.source_id == source).collect();
    write_if_changed(
        &repo
            .join("metadata")
            .join(format!("{}.jsonl", super::sanitize_tag(source))),
        &to_jsonl(&meta_lines(&mine))?,
    )?;
    let readme_path = repo.join("README.md");
    let old = std::fs::read_to_string(&readme_path).unwrap_or_default();
    let mut readme = render_readme_for(&rows, &opts.github_repo, Utc::now(), opts.target);
    if strip_stamp(&readme) == strip_stamp(&old) {
        readme = old;
    }
    write_if_changed(&readme_path, readme.as_bytes())?;
    write_if_changed(
        &repo.join("NOTICE.md"),
        render_notice_for(&rows, opts.target).as_bytes(),
    )?;
    let verify_workflow = match opts.target {
        Target::Public => VERIFY_WORKFLOW,
        Target::Private => VERIFY_WORKFLOW_PRIVATE,
    };
    write_if_changed(
        &repo.join(".github/workflows/verify.yml"),
        verify_workflow.as_bytes(),
    )?;
    write_if_changed(
        &repo.join(".github/scripts/verify.py"),
        VERIFY_SCRIPT.as_bytes(),
    )?;
    let t = opts.token.as_deref();
    git(
        repo,
        None,
        &["add", "--", "metadata", "README.md", "NOTICE.md", ".github"],
    )?;
    if git(repo, None, &["diff", "--cached", "--name-only"])?
        .trim()
        .is_empty()
    {
        return Ok(false);
    }
    verify_clone_origin(repo, &opts.github_repo, opts.clone_url.as_deref())?;
    if opts.target == Target::Private {
        ensure_private_repo(gh, &opts.github_repo).await?;
    }
    git(
        repo,
        None,
        &["commit", "-m", &format!("data: mirror {source}")],
    )?;
    push_pinned(repo, &opts.github_repo, opts.clone_url.as_deref(), t)?;
    Ok(true)
}

/// A JSON summary of a [`Plan`] for the CLI.
#[must_use]
pub fn plan_json(p: &Plan) -> Value {
    json!(p)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn row(id: i64, source: &str, lic: &str, status: &str, bytes: i64) -> Row {
        Row {
            id,
            source_id: source.to_owned(),
            sha256: format!("{id:064x}"),
            bytes,
            url: format!("https://x.org/{id}.csv"),
            fetched_at: DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
            media_type: Some("text/csv".to_owned()),
            edition: None,
            mirror_repo: None,
            mirror_tag: None,
            mirror_asset: None,
            mirror_url: None,
            mirror_sha256: None,
            mirror_verified_at: None,
            local: true,
            licence_id: lic.to_owned(),
            licence_status: status.to_owned(),
            redistribution: "bulk".to_owned(),
            non_commercial: lic.contains("-nc"),
            attribution: Some("The Publisher".to_owned()),
            licence_url: None,
            publisher: "Publisher".to_owned(),
            title: "Title".to_owned(),
            homepage: None,
            retired: false,
            live_use: false,
        }
    }

    #[test]
    fn the_plan_counts_buckets() {
        let rows = vec![
            row(1, "a", "cc-by-4.0", "attribution", 100),
            row(2, "a", "cc-by-4.0", "attribution", 50),
            row(3, "b", "odbl-1.0", "attribution", 10),
            row(4, "c", "lk-gov-unstated", "permission_unclear", 7),
            row(5, "d", "cc-by-nc-4.0", "restricted", 3),
        ];
        let p = plan(&rows, 2);
        assert_eq!(p.allowed_artifacts, 3);
        assert_eq!(p.allowed_bytes, 160);
        assert_eq!(p.allowed["CC BY family"].artifacts, 2);
        assert_eq!(p.allowed["ODbL"].bytes, 10);
        assert_eq!(p.denied_artifacts, 2);
        assert_eq!(p.denied["permission unclear (kept local)"].artifacts, 1);
        assert_eq!(p.denied["non-commercial / no-derivatives"].bytes, 3);
        assert_eq!(p.excluded_other_archive, 2);
    }

    #[test]
    fn a_retired_source_is_not_planned_or_uploaded() {
        let mut gone_open = row(1, "gone", "cc-by-4.0", "attribution", 100);
        gone_open.retired = true;
        let mut gone_gov = row(2, "gone-gov", "lk-gov-unstated", "permission_unclear", 7);
        gone_gov.retired = true;
        let live = row(3, "live", "cc-by-4.0", "attribution", 10);
        let p = plan(&[gone_open.clone(), gone_gov.clone(), live.clone()], 0);
        assert_eq!(p.allowed_artifacts, 1);
        assert_eq!(p.denied_artifacts, 0);
        assert_eq!(p.retired_artifacts, 2);
        assert!(!gone_open.wants_upload(Target::Public));
        assert!(!gone_gov.wants_upload(Target::Private));
        assert!(live.wants_upload(Target::Public) && !live.wants_upload(Target::Private));
    }

    #[test]
    fn a_retired_owners_file_that_a_live_source_uses_is_still_mirrored() {
        let mut shared = row(1, "gone", "cc-by-4.0", "attribution", 100);
        shared.retired = true;
        shared.live_use = true;
        let mut shared_gov = row(2, "gone-gov", "lk-gov-unstated", "permission_unclear", 7);
        shared_gov.retired = true;
        shared_gov.live_use = true;
        assert!(!shared.dropped() && !shared_gov.dropped());
        assert!(shared.wants_upload(Target::Public) && !shared.wants_upload(Target::Private));
        assert!(shared_gov.wants_upload(Target::Private));
        let p = plan(&[shared, shared_gov], 0);
        assert_eq!(
            (p.allowed_artifacts, p.denied_artifacts, p.retired_artifacts),
            (1, 1, 0)
        );
    }

    #[test]
    fn notice_and_readme_name_every_mirrored_source() {
        let mut r = row(1, "geonames", "cc-by-4.0", "attribution", 100);
        r.mirror_verified_at = Some(Utc::now());
        r.mirror_sha256 = Some(r.sha256.clone());
        r.mirror_tag = Some("geonames".to_owned());
        r.mirror_asset = Some("a.csv".to_owned());
        r.mirror_url = Some("https://github.com/o/r/releases/download/geonames/a.csv".to_owned());
        let unmirrored = row(2, "other", "cc-by-4.0", "attribution", 5);
        let rows = vec![r, unmirrored];
        let n = render_notice(&rows);
        assert!(
            n.contains("## geonames") && n.contains("The Publisher") && !n.contains("## other")
        );
        let md = render_readme(&rows, "o/r", Utc::now());
        assert!(md.contains("[geonames](metadata/geonames.jsonl)") && !md.contains("[other]"));
        let lines = meta_lines(&rows.iter().collect::<Vec<_>>());
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].asset, "a.csv");
    }
}
