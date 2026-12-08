//! Intermediate extracts on demand (ADR 0029).
//!
//! An extract (`ops.extracts`, `Ns::Extract`) is derived from its artifacts by
//! a connector's `extract`, which "reads archived files only: no network, no
//! database". So a missing extract blob can be recomputed, and it is *proven*
//! right: it is adopted only when its sha256 equals the one recorded.
//!
//! * [`extract_bytes`] is the read-through used by re-standardise: a blob that
//!   is not in the store is rebuilt from its artifacts (themselves read back
//!   from GitHub when pruned).
//! * [`prove`] rebuilds extracts in memory and records
//!   `rebuild_verified_at` / `rebuild_extractor_ver` when the sha256 came out
//!   identical; an extract that does not reproduce is left alone.
//! * [`prune`] deletes only proven extracts, whose connector (code or driver
//!   spec) is still at the version that wrote them and whose artifacts are all
//!   still obtainable (in the store or verified on GitHub).
//!
//! Never rebuildable, so never pruned: reviewed or corrected extracts
//! (`approved_at`, `parent_id`, an extract that has a corrected child), and
//! extracts read by anything but a deterministic reader (OCR, LLM, manual).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use bytes::Bytes;
use chrono::{DateTime, Utc};
use futures::StreamExt;
use lanka_store::{BlobRef, BlobStore, Ns};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use super::private::{
    PrivateSource, download_blob_from_env, download_blob_verified, ensure_private_repo,
    parse_github_asset_url, resolve_asset_id,
};
use super::readthrough::local_file;
use super::{MAX_ASSETS, asset_url, release_tag, sanitize_tag};
use crate::connector::{Connector, ExtractCtx, Fetched, connector_for};
use crate::docs::gh::{Gh, GhCli, GhStats};
use crate::docs::mirror::{
    Ctx, DEFAULT_DB_RETRY_WAITS, db_unavailable, db_unavailable_err, git, human_bytes,
    prepare_clone, push_pinned, put_verified, retry_db, sha_file, to_jsonl, verify_clone_origin,
};
use crate::docs::prune::ABSENT_BATCH;
use crate::pipeline::{Env, encode_extract};

/// Release tag for non-rebuildable extracts in the private archive repository.
pub const EXTRACTS_TAG: &str = "extracts";

/// Readers whose output is a pure function of the file's bytes.
#[must_use]
pub fn deterministic_reader(reader: Option<&str>) -> bool {
    matches!(reader, None | Some("calamine" | "scraper" | "pdftotext"))
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Meta {
    pub id: i64,
    pub sha256: Vec<u8>,
    pub source_id: String,
    pub extractor: String,
    pub extractor_ver: String,
    pub reader: Option<String>,
    pub parent_id: Option<i64>,
    pub approved: bool,
    pub has_child: bool,
    pub store_key: String,
    pub bytes: i64,
    pub local: bool,
    pub rebuild_verified: bool,
    pub rebuild_extractor_ver: Option<String>,
    pub mirror_repo: Option<String>,
    pub mirror_tag: Option<String>,
    pub mirror_asset: Option<String>,
    pub mirror_asset_id: Option<i64>,
    pub mirror_url: Option<String>,
    pub mirror_verified_at: Option<DateTime<Utc>>,
}

const META: &str =
    "SELECT e.id, e.sha256, e.source_id, e.extractor, e.extractor_ver, e.reader, e.parent_id,
        e.approved_at IS NOT NULL AS approved,
        EXISTS (SELECT 1 FROM ops.extracts c WHERE c.parent_id = e.id) AS has_child,
        e.store_key, e.bytes, e.local,
        e.rebuild_verified_at IS NOT NULL AS rebuild_verified, e.rebuild_extractor_ver,
        e.mirror_repo, e.mirror_tag, e.mirror_asset, e.mirror_asset_id,
        e.mirror_url, e.mirror_verified_at
   FROM ops.extracts e";

impl Meta {
    /// Why this extract can never be rebuilt, if so.
    #[must_use]
    pub fn never_rebuildable(&self) -> Option<String> {
        if self.approved {
            return Some("it was approved by a reviewer".to_owned());
        }
        if self.parent_id.is_some() || self.has_child {
            return Some("it is part of a corrected (reviewed) pair".to_owned());
        }
        if !deterministic_reader(self.reader.as_deref()) {
            return Some(format!(
                "its reader `{}` is not deterministic",
                self.reader.as_deref().unwrap_or("")
            ));
        }
        None
    }

    /// Proven by a rebuild with the extractor version that wrote it.
    #[must_use]
    pub fn proven(&self) -> bool {
        self.rebuild_verified
            && self.rebuild_extractor_ver.as_deref() == Some(self.extractor_ver.as_str())
    }

    /// Verified in the private archive repository.
    #[must_use]
    pub fn is_mirrored(&self) -> bool {
        self.mirror_verified_at.is_some() && self.mirror_url.is_some()
    }
}

pub async fn meta(pool: &sqlx::PgPool, id: i64) -> Result<Meta> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{META} WHERE e.id = $1")))
        .bind(id)
        .fetch_optional(pool)
        .await?
        .with_context(|| format!("no extract {id}"))
}

#[derive(sqlx::FromRow)]
struct ArtifactRow {
    key: String,
    url: String,
    artifact_id: i64,
    sha256: Vec<u8>,
    bytes: i64,
    media_type: Option<String>,
}

/// Recomputes the Parquet bytes of an extract from its artifacts and returns
/// them when their sha256 is exactly the recorded one. Artifacts that were
/// pruned are read back from GitHub first.
pub async fn rebuild(env: &Env<'_>, c: &dyn Connector, m: &Meta) -> Result<Vec<u8>> {
    if let Some(why) = m.never_rebuildable() {
        bail!("extract x{} cannot be rebuilt: {why}", m.id);
    }
    ensure!(
        c.version() == m.extractor_ver && c.extractor() == m.extractor,
        "extract x{} was written by {} {}; the connector is now {} {}: it cannot be rebuilt bit-identically",
        m.id,
        m.extractor,
        m.extractor_ver,
        c.extractor(),
        c.version()
    );
    let arts: Vec<ArtifactRow> = sqlx::query_as(
        "SELECT x.key, x.url, x.artifact_id, a.sha256, a.bytes, a.media_type
           FROM ops.extract_artifacts x JOIN ops.artifacts a ON a.id = x.artifact_id
          WHERE x.extract_id = $1 ORDER BY x.idx",
    )
    .bind(m.id)
    .fetch_all(env.pool)
    .await?;
    ensure!(!arts.is_empty(), "extract x{} lists no artifacts", m.id);
    let mut fetched = Vec::with_capacity(arts.len());
    for ArtifactRow {
        key,
        url,
        artifact_id,
        sha256: sha,
        bytes,
        media_type,
    } in arts
    {
        let sha256: [u8; 32] = sha.as_slice().try_into().context("artifact sha256")?;
        let path = local_file(env.pool, env.store, &hex::encode(sha256)).await?;
        fetched.push(Fetched {
            key,
            url,
            artifact_id,
            sha256,
            path,
            bytes: u64::try_from(bytes)?,
            media_type,
        });
    }
    let sandbox = lanka_extractd::Sandbox::from_env()?;
    let ectx = ExtractCtx {
        registry: env.registry,
        profile: env.profile,
        sandbox: &sandbox,
    };
    let outs = c.extract(&ectx, &fetched).await.context("extract")?;
    let mut seen = Vec::new();
    for out in outs {
        let (e, v, s) = (
            m.extractor.clone(),
            m.extractor_ver.clone(),
            m.source_id.clone(),
        );
        let enc = tokio::task::spawn_blocking(move || encode_extract(&out, &e, &v, &s)).await??;
        let got = Sha256::digest(&enc);
        if got.as_slice() == m.sha256.as_slice() {
            return Ok(enc);
        }
        seen.push(hex::encode(&got[..6]));
    }
    Err(anyhow!(
        "extract x{}: rebuilding gave {} extract(s) ({}), none with sha256 {}: not reproducible",
        m.id,
        seen.len(),
        seen.join(", "),
        hex::encode(&m.sha256[..6])
    ))
}

/// The bytes of a stored extract: from the store, or downloaded from the
/// private archive when verified there, or rebuilt from its artifacts
/// (verified) and cached.
pub async fn extract_bytes(
    env: &Env<'_>,
    c: &dyn Connector,
    id: i64,
    blob: &BlobRef,
) -> Result<Bytes> {
    extract_bytes_with(env, c, id, blob, None).await
}

/// [`extract_bytes`] with an explicit [`PrivateSource`] for tests.
pub async fn extract_bytes_with(
    env: &Env<'_>,
    c: &dyn Connector,
    id: i64,
    blob: &BlobRef,
    private: Option<&PrivateSource<'_>>,
) -> Result<Bytes> {
    if env.store.exists(Ns::Extract, &blob.key).await? {
        return env.store.get(blob).await;
    }
    let m = meta(env.pool, id).await?;
    if m.is_mirrored() {
        return read_mirrored_extract(env.pool, env.store, &m, blob, private).await;
    }
    tracing::info!(
        extract = id,
        "extract not in the store: rebuilding it from its artifacts"
    );
    let enc = rebuild(env, c, &m)
        .await
        .with_context(|| format!("extract x{id} is not in the store"))?;
    let (b, _) = env.store.put_cas(Ns::Extract, Bytes::from(enc)).await?;
    ensure!(
        b.sha256 == blob.sha256,
        "extract x{id}: rebuilt blob has another sha256"
    );
    sqlx::query("UPDATE ops.extracts SET local = true WHERE id = $1")
        .bind(id)
        .execute(env.pool)
        .await?;
    env.store.get(&b).await
}

/// Reads an extract from the store or, when pruned and verified in the private
/// archive, downloads it verified and caches it back in `Ns::Extract`.
pub async fn read_mirrored_with(
    pool: &PgPool,
    store: &dyn BlobStore,
    id: i64,
    blob: &BlobRef,
    private: Option<&PrivateSource<'_>>,
) -> Result<Bytes> {
    if store.exists(Ns::Extract, &blob.key).await? {
        return store.get(blob).await;
    }
    let m = meta(pool, id).await?;
    ensure!(
        m.is_mirrored(),
        "extract x{id} is neither in the store nor verified in the private archive"
    );
    read_mirrored_extract(pool, store, &m, blob, private).await
}

async fn read_mirrored_extract(
    pool: &PgPool,
    store: &dyn BlobStore,
    m: &Meta,
    blob: &BlobRef,
    private: Option<&PrivateSource<'_>>,
) -> Result<Bytes> {
    let sha_hex = hex::encode(&m.sha256);
    let asset_id = m.mirror_asset_id.and_then(|id| u64::try_from(id).ok());
    let parsed = m.mirror_url.as_deref().and_then(parse_github_asset_url);
    let repo = m
        .mirror_repo
        .as_deref()
        .or_else(|| parsed.as_ref().map(|(r, _, _)| r.as_str()));
    let tag = m
        .mirror_tag
        .as_deref()
        .or_else(|| parsed.as_ref().map(|(_, t, _)| t.as_str()));
    let asset = m
        .mirror_asset
        .as_deref()
        .or_else(|| parsed.as_ref().map(|(_, _, a)| a.as_str()));

    let (tmp, sha, len) = if let Some(priv_src) = private {
        let id = match (asset_id, priv_src) {
            (Some(id), _) => id,
            (None, PrivateSource::Gh(gh)) => {
                let tag = tag.context("mirrored extract has no mirror_tag")?;
                let asset = asset.context("mirrored extract has no mirror_asset")?;
                resolve_asset_id(*gh, tag, asset).await?
            }
            (None, PrivateSource::Api { .. }) => {
                bail!(
                    "extract x{}: missing mirror_asset_id for private API download",
                    m.id
                )
            }
        };
        tracing::info!(
            extract = m.id,
            asset_id = id,
            "extract not in the store: reading it back from the private archive"
        );
        download_blob_verified(store, priv_src, id, &sha_hex, m.bytes).await?
    } else {
        let repo = repo.context("mirrored extract has no mirror_repo or parseable mirror_url")?;
        tracing::info!(
            extract = m.id,
            repo,
            "extract not in the store: reading it back from the private archive API"
        );
        download_blob_from_env(store, repo, tag, asset, asset_id, &sha_hex, m.bytes).await?
    };

    if sha != blob.sha256 {
        let _ = tokio::fs::remove_file(&tmp).await;
        bail!(
            "extract x{}: downloaded blob sha256 {} does not match expected {}: not adopted",
            m.id,
            hex::encode(sha),
            blob.hex()
        );
    }
    let (b, _) = store.adopt_tmp(Ns::Extract, &tmp, sha, len).await?;
    sqlx::query("UPDATE ops.extracts SET local = true WHERE id = $1")
        .bind(m.id)
        .execute(pool)
        .await?;
    store.get(&b).await
}

// ── prove ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct ProveOptions {
    pub sources: Vec<String>,
    pub limit: Option<usize>,
    /// List what would be proven; rebuild nothing.
    pub dry_run: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ProveReport {
    pub dry_run: bool,
    pub candidates: usize,
    /// Rebuilt with exactly the recorded sha256.
    pub proven: usize,
    /// Rebuilt, different bytes.
    pub not_reproducible: usize,
    /// Never rebuildable, no connector, or the connector moved on.
    pub skipped: usize,
    pub notes: Vec<String>,
}

pub async fn prove(env: &Env<'_>, opts: &ProveOptions) -> Result<ProveReport> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT e.id FROM ops.extracts e
          WHERE (cardinality($1::text[]) = 0 OR e.source_id = ANY($1))
            AND (e.rebuild_verified_at IS NULL OR e.rebuild_extractor_ver IS DISTINCT FROM e.extractor_ver)
          ORDER BY e.id LIMIT $2",
    )
    .bind(&opts.sources)
    .bind(opts.limit.map_or(i64::MAX, |l| i64::try_from(l).unwrap_or(i64::MAX)))
    .fetch_all(env.pool)
    .await?;
    let mut rep = ProveReport {
        dry_run: opts.dry_run,
        candidates: ids.len(),
        ..ProveReport::default()
    };
    for id in ids {
        let m = meta(env.pool, id).await?;
        let skip = |rep: &mut ProveReport, why: String| {
            rep.skipped += 1;
            if rep.notes.len() < 50 {
                rep.notes.push(format!("x{id} ({}): {why}", m.source_id));
            }
        };
        if let Some(why) = m.never_rebuildable() {
            skip(&mut rep, why);
            continue;
        }
        let c = match connector_for(env.registry, &m.source_id) {
            Ok(Some(c)) => c,
            _ => {
                skip(&mut rep, "no connector".to_owned());
                continue;
            }
        };
        if c.version() != m.extractor_ver || c.extractor() != m.extractor {
            skip(
                &mut rep,
                format!(
                    "written by {} {}, connector is {} {}",
                    m.extractor,
                    m.extractor_ver,
                    c.extractor(),
                    c.version()
                ),
            );
            continue;
        }
        if opts.dry_run {
            rep.proven += 1;
            continue;
        }
        match rebuild(env, c.as_ref(), &m).await {
            Ok(_) => {
                sqlx::query(
                    "UPDATE ops.extracts SET rebuild_verified_at = now(), rebuild_extractor_ver = extractor_ver
                      WHERE id = $1",
                )
                .bind(id)
                .execute(env.pool)
                .await?;
                rep.proven += 1;
            }
            Err(e) => {
                rep.not_reproducible += 1;
                if rep.notes.len() < 50 {
                    rep.notes.push(format!("x{id} ({}): {e:#}", m.source_id));
                }
            }
        }
    }
    Ok(rep)
}

// ── prune ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct PruneOptions {
    pub sources: Vec<String>,
    pub limit: Option<usize>,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PruneReport {
    pub dry_run: bool,
    pub candidates: usize,
    pub candidate_bytes: u64,
    pub pruned: usize,
    pub already_absent: usize,
    pub bytes_freed: u64,
    pub freed: String,
    /// Extracts that stay: not proven, connector moved on, artifacts unobtainable.
    pub kept: usize,
    pub notes: Vec<String>,
}

pub async fn prune(env: &Env<'_>, opts: &PruneOptions) -> Result<PruneReport> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT e.id FROM ops.extracts e
          WHERE e.local AND e.rebuild_verified_at IS NOT NULL
            AND e.rebuild_extractor_ver = e.extractor_ver
            AND (cardinality($1::text[]) = 0 OR e.source_id = ANY($1))
            -- every artifact must still be obtainable: in the store or verified on GitHub
            AND NOT EXISTS (
              SELECT 1 FROM ops.extract_artifacts x JOIN ops.artifacts a ON a.id = x.artifact_id
               WHERE x.extract_id = e.id
                 AND (a.purged_at IS NOT NULL
                      OR NOT (a.local OR (a.mirror_verified_at IS NOT NULL
                                          AND a.mirror_sha256 = encode(a.sha256, 'hex')))))
          ORDER BY e.id LIMIT $2",
    )
    .bind(&opts.sources)
    .bind(
        opts.limit
            .map_or(i64::MAX, |l| i64::try_from(l).unwrap_or(i64::MAX)),
    )
    .fetch_all(env.pool)
    .await?;
    let mut rep = PruneReport {
        dry_run: opts.dry_run,
        candidates: ids.len(),
        ..PruneReport::default()
    };
    for id in ids {
        let m = meta(env.pool, id).await?;
        let keep = |rep: &mut PruneReport, why: String| {
            rep.kept += 1;
            if rep.notes.len() < 50 {
                rep.notes.push(format!("x{id} ({}): {why}", m.source_id));
            }
        };
        if let Some(why) = m.never_rebuildable() {
            keep(&mut rep, why);
            continue;
        }
        // the connector must still be the one that wrote it, or a rebuild is impossible
        match connector_for(env.registry, &m.source_id) {
            Ok(Some(c)) if c.version() == m.extractor_ver && c.extractor() == m.extractor => {}
            _ => {
                keep(&mut rep, "the connector changed since the proof".to_owned());
                continue;
            }
        }
        let sha: [u8; 32] = m.sha256.as_slice().try_into().context("extract sha256")?;
        let key = m.store_key.clone();
        let size = env
            .store
            .local_path(Ns::Extract, &key)
            .and_then(|p| std::fs::metadata(p).ok())
            .map_or(u64::try_from(m.bytes).unwrap_or(0), |md| md.len());
        let _ = sha;
        if env.store.exists(Ns::Extract, &key).await? {
            rep.candidate_bytes += size;
            if !opts.dry_run {
                env.store.delete(Ns::Extract, &key).await?;
            }
            rep.pruned += 1;
            rep.bytes_freed += size;
        } else {
            rep.already_absent += 1;
        }
        if !opts.dry_run {
            sqlx::query("UPDATE ops.extracts SET local = false WHERE id = $1")
                .bind(id)
                .execute(env.pool)
                .await?;
        }
    }
    rep.freed = human_bytes(rep.bytes_freed);
    Ok(rep)
}

// ── private-archive mirror for non-rebuildable extracts ────────────────────

/// Stable asset name for a non-rebuildable extract in release `extracts`.
#[must_use]
pub fn extract_asset_name(id: i64, sha256_hex: &str, source_id: &str) -> String {
    let prefix = &sha256_hex[..sha256_hex.len().min(12)];
    let src: String = sanitize_tag(source_id).chars().take(48).collect();
    format!("{prefix}-x{id}-{src}.parquet")
}

#[derive(Debug, Clone)]
pub struct MirrorOptions {
    pub github_repo: String,
    /// Optional local clone of the private archive; when set, `metadata/extracts.jsonl`
    /// is committed and pushed.
    pub repo_dir: Option<PathBuf>,
    pub sources: Vec<String>,
    pub limit: Option<usize>,
    pub dry_run: bool,
    pub gh_bin: String,
    pub token: Option<String>,
    pub clone_url: Option<String>,
    pub concurrency: usize,
    pub per_minute: u32,
    pub per_hour: u32,
    pub max_assets: usize,
    pub db_retry_waits: Vec<Duration>,
}

impl MirrorOptions {
    #[must_use]
    pub fn new(github_repo: impl Into<String>) -> Self {
        Self {
            github_repo: github_repo.into(),
            repo_dir: None,
            sources: Vec::new(),
            limit: None,
            dry_run: false,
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
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MirrorReport {
    pub dry_run: bool,
    pub repo: String,
    pub selected: usize,
    pub selected_bytes: u64,
    pub uploaded: usize,
    pub adopted: usize,
    pub would_upload: usize,
    pub would_adopt: usize,
    pub failed: usize,
    pub bytes_uploaded: u64,
    pub committed: bool,
    pub errors: Vec<String>,
    pub github: GhStats,
    pub elapsed_secs: u64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
struct ExtractMetaLine {
    extract_id: i64,
    source_id: String,
    sha256: String,
    bytes: i64,
    reader: Option<String>,
    approved: bool,
    parent_id: Option<i64>,
    release: String,
    asset: String,
    asset_id: Option<i64>,
    url: String,
}

#[derive(Debug, PartialEq, Eq)]
enum ExtractOutcome {
    Uploaded,
    Adopted,
    WouldUpload,
    WouldAdopt,
}

fn extracts_release_notes(tag: &str) -> String {
    format!(
        "Private archive copy of non-rebuildable extracts (`{tag}`): OCR, LLM, manual, approved \
         or corrected Parquet extracts from `ops.extracts`.\n\n\
         Each file is verified against GitHub's SHA-256 digest before local eviction."
    )
}

/// Non-rebuildable extracts not yet mirrored, except those dropped with a
/// retired source (no new uploads for a source dropped from the registry,
/// unless a run of a live source also uses the extract).
async fn load_non_rebuildable_unmirrored(
    pool: &PgPool,
    sources: &[String],
    limit: Option<usize>,
) -> Result<Vec<Meta>> {
    let sql = format!(
        "{META}
          WHERE e.mirror_verified_at IS NULL
            AND (cardinality($1::text[]) = 0 OR e.source_id = ANY($1))
            -- a retired source (dropped from the registry) gets no new
            -- uploads; extracts mirrored before it was retired stay. An
            -- extract (one row per sha256) that a run of a source that is
            -- not retired also produced or reused is still uploaded.
            AND NOT (EXISTS (SELECT 1 FROM catalog.sources s
                              WHERE s.id = e.source_id AND s.status = 'retired')
                     AND NOT EXISTS (SELECT 1 FROM ops.run_extracts rx
                                       JOIN ops.ingestion_runs r ON r.id = rx.run_id
                                       JOIN catalog.sources rs ON rs.id = r.source_id
                                      WHERE rx.extract_id = e.id AND rs.status <> 'retired'))
            AND (
              e.approved_at IS NOT NULL
              OR e.parent_id IS NOT NULL
              OR EXISTS (SELECT 1 FROM ops.extracts c WHERE c.parent_id = e.id)
              OR (e.reader IS NOT NULL AND e.reader NOT IN ('calamine', 'scraper', 'pdftotext'))
            )
          ORDER BY e.id
          LIMIT $2"
    );
    let rows: Vec<Meta> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(sources)
        .bind(limit.map_or(i64::MAX, |l| i64::try_from(l).unwrap_or(i64::MAX)))
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .filter(|m| m.never_rebuildable().is_some())
        .collect())
}

async fn mirror_one_extract(ctx: &Ctx<'_>, m: &Meta, tag: &str) -> Result<ExtractOutcome> {
    ensure!(
        m.never_rebuildable().is_some(),
        "refusing to mirror rebuildable extract x{} to the private archive",
        m.id
    );
    let sha_hex = hex::encode(&m.sha256);
    let name = extract_asset_name(m.id, &sha_hex, &m.source_id);
    let bytes = u64::try_from(m.bytes).context("negative extract byte count")?;
    let Some(rel) = ctx
        .release(
            tag,
            &format!("Private extracts ({tag})"),
            &extracts_release_notes(tag),
        )
        .await?
    else {
        return Ok(ExtractOutcome::WouldUpload);
    };
    if ctx.dry_run {
        let st = rel.lock().await;
        return Ok(match st.assets.get(&name) {
            Some(a) if a.matches(&sha_hex, bytes) => ExtractOutcome::WouldAdopt,
            _ => ExtractOutcome::WouldUpload,
        });
    }
    let existing = rel.lock().await.assets.get(&name).cloned();
    let adopt = existing
        .as_ref()
        .is_some_and(|a| a.matches(&sha_hex, bytes));
    let path = if adopt {
        PathBuf::new()
    } else {
        let path = ctx
            .store
            .local_path(Ns::Extract, &m.store_key)
            .with_context(|| format!("{name}: the store is not local, cannot upload from it"))?;
        ensure!(
            ctx.store.exists(Ns::Extract, &m.store_key).await?,
            "{name}: extract blob is not in the store (and not verified on GitHub yet)"
        );
        let (p2, want) = (path.clone(), sha_hex.clone());
        let (got, len) = tokio::task::spawn_blocking(move || sha_file(&p2))
            .await?
            .with_context(|| format!("{name}: reading local extract blob"))?;
        ensure!(
            got.eq_ignore_ascii_case(&want) && len == bytes,
            "{name}: local extract blob is sha256 {got} / {len} bytes, database says {want} / {bytes}"
        );
        path
    };
    let (asset, existed) = put_verified(ctx.gh, &rel, &name, &path, &sha_hex, bytes).await?;
    ctx.note_uploaded();
    let url = asset_url(ctx.repo, tag, &name);
    let asset_id = i64::try_from(asset.id).unwrap_or(i64::MAX);
    let n = retry_db(ctx.db_retry_waits, "record mirrored extract", || async {
        sqlx::query(
            "UPDATE ops.extracts
                SET mirror_repo = $2, mirror_tag = $3, mirror_asset = $4,
                    mirror_asset_id = $5, mirror_url = $6, mirror_verified_at = now()
              WHERE id = $1 AND sha256 = decode($7, 'hex')",
        )
        .bind(m.id)
        .bind(ctx.repo)
        .bind(tag)
        .bind(&name)
        .bind(asset_id)
        .bind(&url)
        .bind(&sha_hex)
        .execute(ctx.pool)
        .await
    })
    .await?
    .rows_affected();
    ctx.note_recorded();
    ensure!(
        n == 1,
        "{name}: extract row changed while it was uploaded; not recorded"
    );
    Ok(if existed {
        ExtractOutcome::Adopted
    } else {
        ExtractOutcome::Uploaded
    })
}

/// Mirrors non-rebuildable extracts (`ops.extracts`) to release `extracts` in
/// the private archive repository.
pub async fn mirror(
    pool: &PgPool,
    store: &dyn BlobStore,
    opts: &MirrorOptions,
) -> Result<MirrorReport> {
    let gh = GhCli::new(
        &opts.gh_bin,
        &opts.github_repo,
        opts.token.clone(),
        opts.per_minute,
        opts.per_hour,
    );
    mirror_with(pool, store, opts, &gh).await
}

/// [`mirror`] with the GitHub side supplied (tests use `FakeGh`).
#[allow(clippy::too_many_lines)]
pub async fn mirror_with(
    pool: &PgPool,
    store: &dyn BlobStore,
    opts: &MirrorOptions,
    gh: &dyn Gh,
) -> Result<MirrorReport> {
    let started = Instant::now();
    // Safety guard: refuse any public repository before any write or upload.
    ensure_private_repo(gh, &opts.github_repo).await?;

    let todo = load_non_rebuildable_unmirrored(pool, &opts.sources, opts.limit).await?;
    let mut report = MirrorReport {
        dry_run: opts.dry_run,
        repo: opts.github_repo.clone(),
        selected: todo.len(),
        selected_bytes: todo
            .iter()
            .map(|m| u64::try_from(m.bytes).unwrap_or(0))
            .sum(),
        ..MirrorReport::default()
    };

    // Chunk across `extracts`, `extracts-2`, ... under `max_assets`.
    let counted: Vec<(String, i64)> = sqlx::query_as(
        "SELECT mirror_tag, count(*) FROM ops.extracts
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
    for m in &todo {
        let tag = (1..)
            .map(|n| release_tag(EXTRACTS_TAG, n))
            .find(|t| counts.get(t).copied().unwrap_or(0) < opts.max_assets)
            .unwrap_or_else(|| EXTRACTS_TAG.to_owned());
        *counts.entry(tag.clone()).or_default() += 1;
        tags.insert(m.id, tag);
    }

    if !opts.dry_run
        && !todo.is_empty()
        && let Some(repo_dir) = &opts.repo_dir
        && repo_dir.join(".git").exists()
    {
        verify_clone_origin(repo_dir, &opts.github_repo, opts.clone_url.as_deref())?;
    }

    let ctx = Ctx::new(pool, store, gh, &opts.github_repo, opts.dry_run)
        .with_db_retry_waits(&opts.db_retry_waits);
    let width = opts.concurrency.clamp(1, 4);
    const UPLOAD_BATCH: usize = 32;
    for batch in todo.chunks(UPLOAD_BATCH) {
        if !opts.dry_run {
            ensure_private_repo(gh, &opts.github_repo).await?;
        }
        let mut queue = batch.iter();
        let mut inflight = futures::stream::FuturesUnordered::new();
        loop {
            while inflight.len() < width {
                let Some(m) = queue.next() else { break };
                let tag = tags[&m.id].clone();
                let ctx = &ctx;
                inflight.push(async move { (m, mirror_one_extract(ctx, m, &tag).await) });
            }
            let Some((m, res)) = inflight.next().await else {
                break;
            };
            match res {
                Ok(ExtractOutcome::Uploaded) => {
                    report.uploaded += 1;
                    report.bytes_uploaded += u64::try_from(m.bytes).unwrap_or(0);
                }
                Ok(ExtractOutcome::Adopted) => report.adopted += 1,
                Ok(ExtractOutcome::WouldUpload) => report.would_upload += 1,
                Ok(ExtractOutcome::WouldAdopt) => report.would_adopt += 1,
                Err(e) => {
                    if let Some(u) = db_unavailable(&e) {
                        drop(inflight);
                        return Err(db_unavailable_err(&u.source, ctx.unrecorded()));
                    }
                    report.failed += 1;
                    let msg = format!("x{} ({}): {e:#}", m.id, m.source_id);
                    eprintln!("extracts: FAILED {msg}");
                    if report.errors.len() < 50 {
                        report.errors.push(msg);
                    }
                }
            }
        }
        drop(inflight);
    }

    if !opts.dry_run
        && report.uploaded + report.adopted > 0
        && let Some(repo_dir) = &opts.repo_dir
    {
        match commit_extracts_metadata(pool, opts, gh, repo_dir).await {
            Ok(c) => report.committed = c,
            Err(e) => {
                if let Some(u) = db_unavailable(&e) {
                    return Err(db_unavailable_err(&u.source, ctx.unrecorded()));
                }
                let msg = format!("extracts: commit failed: {e:#}");
                eprintln!("{msg}");
                report.failed += 1;
                report.errors.push(msg);
            }
        }
    }

    report.github = gh.stats();
    report.elapsed_secs = started.elapsed().as_secs();
    report.message = if opts.dry_run {
        format!(
            "dry run: {} extracts ({}) selected, {} would be uploaded, {} already on GitHub",
            report.selected,
            human_bytes(report.selected_bytes),
            report.would_upload,
            report.would_adopt
        )
    } else if report.selected == 0 {
        "nothing to mirror".to_owned()
    } else {
        format!(
            "extracts: {} uploaded, {} adopted, {} failed ({} bytes) in {}s",
            report.uploaded,
            report.adopted,
            report.failed,
            report.bytes_uploaded,
            report.elapsed_secs
        )
    };
    Ok(report)
}

async fn commit_extracts_metadata(
    pool: &PgPool,
    opts: &MirrorOptions,
    gh: &dyn Gh,
    repo_dir: &Path,
) -> Result<bool> {
    let _ = prepare_clone(
        repo_dir,
        &opts.github_repo,
        opts.clone_url.as_deref(),
        opts.token.as_deref(),
    )?;
    ensure_private_repo(gh, &opts.github_repo).await?;
    let sql = format!(
        "{META}
          WHERE e.mirror_verified_at IS NOT NULL
            AND e.mirror_repo = $1
          ORDER BY e.id"
    );
    let rows: Vec<Meta> = retry_db(&opts.db_retry_waits, "load mirrored extracts", || {
        sqlx::query_as(sqlx::AssertSqlSafe(sql.clone()))
            .bind(&opts.github_repo)
            .fetch_all(pool)
    })
    .await?;
    let lines: Vec<ExtractMetaLine> = rows
        .into_iter()
        .filter_map(|m| {
            Some(ExtractMetaLine {
                extract_id: m.id,
                source_id: m.source_id,
                sha256: hex::encode(&m.sha256),
                bytes: m.bytes,
                reader: m.reader,
                approved: m.approved,
                parent_id: m.parent_id,
                release: m.mirror_tag?,
                asset: m.mirror_asset?,
                asset_id: m.mirror_asset_id,
                url: m.mirror_url?,
            })
        })
        .collect();
    let bytes = to_jsonl(&lines)?;
    let path = repo_dir.join("metadata").join("extracts.jsonl");
    if std::fs::read(&path).ok().as_deref() != Some(bytes.as_slice()) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, &bytes)?;
    }
    git(repo_dir, None, &["add", "--", "metadata/extracts.jsonl"])?;
    if git(repo_dir, None, &["diff", "--cached", "--name-only"])?
        .trim()
        .is_empty()
    {
        return Ok(false);
    }
    verify_clone_origin(repo_dir, &opts.github_repo, opts.clone_url.as_deref())?;
    ensure_private_repo(gh, &opts.github_repo).await?;
    git(repo_dir, None, &["commit", "-m", "data: mirror extracts"])?;
    push_pinned(
        repo_dir,
        &opts.github_repo,
        opts.clone_url.as_deref(),
        opts.token.as_deref(),
    )?;
    Ok(true)
}

// ── sweep helpers for mirrored extracts (PR #95 integration) ───────────────

pub(crate) struct MirroredExtractCandidate {
    pub id: i64,
    pub sha: String,
    pub store_key: String,
    pub bytes: i64,
    pub verified_at: DateTime<Utc>,
}

pub(crate) async fn load_mirrored_extract_candidates(
    pool: &PgPool,
) -> Result<Vec<MirroredExtractCandidate>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        id: i64,
        sha: String,
        store_key: String,
        bytes: i64,
        mirror_verified_at: Option<DateTime<Utc>>,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT e.id, encode(e.sha256, 'hex') AS sha, e.store_key, e.bytes, e.mirror_verified_at
           FROM ops.extracts e
          WHERE e.local
            AND e.mirror_verified_at IS NOT NULL
            AND e.mirror_url IS NOT NULL
          ORDER BY e.id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| MirroredExtractCandidate {
            id: r.id,
            sha: r.sha,
            store_key: r.store_key,
            bytes: r.bytes,
            verified_at: r.mirror_verified_at.unwrap_or_else(Utc::now),
        })
        .collect())
}

/// Re-checks the mirrored extract deletion guard for a single `(id, sha256)`
/// immediately before deleting its `Ns::Extract` blob. `ops.extracts.sha256`
/// is unique and lives in its own namespace (`Ns::Extract`), so verifying the
/// row is still local, verified on GitHub, and has the matching sha256 is
/// sufficient and complete.
pub(crate) async fn extract_blob_safe_to_delete(pool: &PgPool, id: i64, sha: &str) -> Result<bool> {
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM ops.extracts e
              WHERE e.id = $1
                AND e.local
                AND e.mirror_verified_at IS NOT NULL
                AND e.mirror_url IS NOT NULL
                AND encode(e.sha256, 'hex') = $2
         )",
    )
    .bind(id)
    .bind(sha)
    .fetch_one(pool)
    .await?;
    Ok(ok)
}

pub(crate) async fn clear_extract_local(pool: &PgPool, id: i64) -> Result<()> {
    sqlx::query(
        "UPDATE ops.extracts SET local = false
          WHERE id = $1 AND mirror_verified_at IS NOT NULL AND mirror_url IS NOT NULL",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn clear_extract_local_batch(pool: &PgPool, ids: &[i64]) -> Result<()> {
    for chunk in ids.chunks(ABSENT_BATCH) {
        sqlx::query(
            "UPDATE ops.extracts SET local = false
              WHERE id = ANY($1) AND mirror_verified_at IS NOT NULL AND mirror_url IS NOT NULL",
        )
        .bind(chunk)
        .execute(pool)
        .await?;
    }
    Ok(())
}
