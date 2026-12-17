//! `lanka docs prune-local`: frees the store's copy of PDFs that GitHub holds
//! (13 §1.4, ADR 0028).
//!
//! A raw blob is deleted only when **every** `docs.files` row that points at
//! it is an archived file whose asset is verified (`mirror_verified_at` set
//! and `mirror_sha256` equal to the file's current `sha256`: GitHub's own
//! digest matched ours), and nothing else references the blob (an ingest
//! artifact, a portrait). Nothing but `Ns::Raw` blobs of docs PDFs is ever
//! touched; the extracted text and every other namespace stay unless the
//! caller asks for the text too (`PruneOptions::text`, ADR 0029), which is then
//! pruned by [`super::textmirror::prune`] under its own verified-in-a-tarball
//! rule. Afterwards `docs.files.local` is false and the API redirects to
//! GitHub; the read-through puts a blob back when engine code needs one.

use std::time::{Duration, SystemTime};

use anyhow::Result;
use chrono::{DateTime, Utc};
use lanka_store::{BlobStore, Ns};
use serde::Serialize;
use sqlx::PgPool;

use super::files::blob_ref;
use super::mirror::{human_bytes, month_range};
use super::textmirror::{self, TextPruneReport, text_ref};
use crate::srcarchive::extracts;
use crate::srcarchive::prune as srcprune;

/// Batch size for updating `local = false` on already-absent blobs so large
/// flag-repair sweeps (e.g. after a dump restore) finish in milliseconds.
pub(crate) const ABSENT_BATCH: usize = 1000;

/// Skip reason recorded when the store's `raw/` or `text/` namespace directory
/// is missing, unreadable, or empty.
pub const SKIP_STORE_NOT_READY: &str = "store_not_ready";

#[derive(Debug, Clone, Default)]
pub struct PruneOptions {
    pub dry_run: bool,
    /// Only files of documents issued in these months (`YYYY-MM`).
    pub months: Vec<String>,
    /// At most this many blobs.
    pub limit: Option<usize>,
    /// Also prune the extracted text blobs that are verified in a GitHub
    /// tarball (ADR 0029).
    pub text: bool,
    /// Leave the PDFs alone (with `text`: prune text only).
    pub skip_pdf: bool,
    /// Evict present verified blobs whose file is at least this old. When both
    /// `older_than` and `keep_bytes` are `None`, every qualifying candidate is
    /// deleted.
    pub older_than: Option<Duration>,
    /// Continue evicting oldest present verified blobs while their total size
    /// exceeds this cap.
    pub keep_bytes: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PruneReport {
    pub dry_run: bool,
    /// Blobs that qualify.
    pub candidates: usize,
    /// Present local bytes across qualifying candidate blobs.
    pub candidate_bytes: u64,
    pub pruned: usize,
    /// Qualified, but the blob was already gone from the store.
    pub already_absent: usize,
    pub bytes_freed: u64,
    pub freed: String,
    pub errors: Vec<String>,
    /// The text blobs, when `PruneOptions::text` was set.
    pub text: Option<TextPruneReport>,
}

/// Options for the store-wide cache sweep over all verified PDFs, text and
/// source artifacts.
#[derive(Debug, Clone, Default)]
pub struct SweepOptions {
    pub dry_run: bool,
    /// Evict present verified blobs whose file is at least this old.
    pub older_than: Option<Duration>,
    /// Continue evicting oldest present verified blobs while the combined
    /// verified local cache exceeds this cap.
    pub keep_bytes: Option<u64>,
}

/// Result of one store-wide cache sweep across verified PDFs, text and source
/// artifacts.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SweepReport {
    pub dry_run: bool,
    /// Set when the sweep was skipped (for example `"store_not_ready"` when
    /// `root/raw` or `root/text` is missing or empty).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    pub candidates: usize,
    pub candidate_bytes: u64,
    pub pruned: usize,
    pub already_absent: usize,
    pub bytes_freed: u64,
    pub freed: String,
    pub remaining_bytes: u64,
    pub remaining: String,
    pub errors: Vec<String>,
    pub pdfs: PruneReport,
    pub text: TextPruneReport,
    pub sources: srcprune::PruneReport,
    pub extracts: srcprune::PruneReport,
}

/// File length and cache timestamp (`max(verified_at, mtime)`) of a store blob,
/// falling back to `verified_at` when the backend has no local path or stat
/// fails. Using `max(verified_at, mtime)` keeps freshly-verified old files
/// (e.g. after an archive restore) and freshly-restored read-through blobs for
/// the full cache window.
pub(crate) fn file_meta(
    store: &dyn BlobStore,
    ns: Ns,
    key: &str,
    fallback_bytes: u64,
    verified_at: DateTime<Utc>,
) -> (u64, SystemTime) {
    let meta = store
        .local_path(ns, key)
        .and_then(|p| std::fs::metadata(p).ok());
    let size = meta.as_ref().map_or(fallback_bytes, std::fs::Metadata::len);
    let verified = SystemTime::from(verified_at);
    let cache_time = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .map_or(verified, |mtime| mtime.max(verified));
    (size, cache_time)
}

/// Checks that each required namespace directory under a local store root
/// exists, is readable, and is non-empty before pruning or repairing `local` /
/// `text_local` flags.
///
/// Checking `root` itself is not enough: the archive git clones live under
/// `/store`, so `/store` is never empty even when `raw/` and `text/` are
/// missing or unmounted.
pub(crate) fn store_namespaces_ready_for_repair(store: &dyn BlobStore, namespaces: &[Ns]) -> bool {
    let Some(root) = store.local_root() else {
        return true;
    };
    for &ns in namespaces {
        let dir = root.join(ns.dir());
        if !dir.is_dir() {
            tracing::warn!(
                root = %root.display(),
                dir = %dir.display(),
                "store namespace directory does not exist; skipping prune and local-flag repair"
            );
            return false;
        }
        match std::fs::read_dir(&dir) {
            Ok(mut entries) => {
                if entries.next().is_none() {
                    tracing::warn!(
                        root = %root.display(),
                        dir = %dir.display(),
                        "store namespace directory is empty; skipping prune and local-flag repair"
                    );
                    return false;
                }
            }
            Err(e) => {
                tracing::warn!(
                    root = %root.display(),
                    dir = %dir.display(),
                    error = %e,
                    "cannot read store namespace directory; skipping prune and local-flag repair"
                );
                return false;
            }
        }
    }
    true
}

/// Checks that `root/raw` and `root/text` exist, are readable, and are
/// non-empty before a store-wide cache sweep or combined PDF+text prune.
pub(crate) fn store_root_ready_for_repair(store: &dyn BlobStore) -> bool {
    store_namespaces_ready_for_repair(store, &[Ns::Raw, Ns::Text])
}

/// Whether the oldest remaining blob should be evicted under the configured
/// age and byte-cap policy.
pub(crate) fn should_evict(
    now: SystemTime,
    mtime: SystemTime,
    remaining_bytes: u64,
    older_than: Option<Duration>,
    keep_bytes: Option<u64>,
) -> bool {
    if older_than.is_none() && keep_bytes.is_none() {
        return true;
    }
    let age = now.duration_since(mtime).unwrap_or(Duration::ZERO);
    let too_old = older_than.is_some_and(|d| age >= d);
    let over_cap = keep_bytes.is_some_and(|cap| remaining_bytes > cap);
    too_old || over_cap
}

pub(crate) struct PdfCandidate {
    pub sha: String,
    pub bytes: i64,
    pub verified_at: DateTime<Utc>,
}

pub(crate) async fn load_pdf_candidates(
    pool: &PgPool,
    collection: Option<&str>,
    months: &[String],
    sql_limit: Option<usize>,
) -> Result<Vec<PdfCandidate>> {
    let rows: Vec<(String, i64, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT f.sha256, coalesce(max(f.bytes), 0), max(f.mirror_verified_at)
           FROM docs.files f JOIN docs.documents d USING (doc_id)
          WHERE ($1::text IS NULL OR d.collection = $1)
            AND f.status = 'ok' AND f.sha256 IS NOT NULL AND f.local
            AND f.mirror_verified_at IS NOT NULL AND f.mirror_sha256 = f.sha256
            AND (cardinality($2::text[]) = 0 OR to_char(d.issued_on, 'YYYY-MM') = ANY($2))
            -- every file that uses this blob must be verified on GitHub too
            AND NOT EXISTS (SELECT 1 FROM docs.files o
                             WHERE o.sha256 = f.sha256
                               AND NOT (o.status = 'ok' AND o.mirror_verified_at IS NOT NULL
                                        AND o.mirror_sha256 = o.sha256))
            -- and nothing else may point at it
            AND NOT EXISTS (SELECT 1 FROM ops.artifacts a WHERE a.sha256 = decode(f.sha256, 'hex'))
            AND NOT EXISTS (SELECT 1 FROM civic.person_media m
                             WHERE m.sha256 = f.sha256 OR m.derivatives::text LIKE '%' || f.sha256 || '%')
          GROUP BY f.sha256
          ORDER BY min(d.issued_on), f.sha256
          LIMIT $3",
    )
    .bind(collection)
    .bind(months)
    .bind(sql_limit.map_or(i64::MAX, |l| i64::try_from(l).unwrap_or(i64::MAX)))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(sha, bytes, verified_at)| PdfCandidate {
            sha,
            bytes,
            verified_at: verified_at.unwrap_or_else(Utc::now),
        })
        .collect())
}

/// Re-checks the full PDF deletion guard for a single `sha256` immediately
/// before deleting the blob, protecting against a concurrent ingest adding an
/// unverified sibling row, artifact, or portrait between load and delete.
pub(crate) async fn pdf_blob_safe_to_delete(pool: &PgPool, sha: &str) -> Result<bool> {
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM docs.files f
              WHERE f.sha256 = $1
                AND f.status = 'ok' AND f.local
                AND f.mirror_verified_at IS NOT NULL
                AND f.mirror_sha256 = f.sha256
         )
         AND NOT EXISTS (
             SELECT 1 FROM docs.files o
              WHERE o.sha256 = $1
                AND NOT (o.status = 'ok' AND o.mirror_verified_at IS NOT NULL
                         AND o.mirror_sha256 = o.sha256)
         )
         AND NOT EXISTS (
             SELECT 1 FROM ops.artifacts a WHERE a.sha256 = decode($1, 'hex')
         )
         AND NOT EXISTS (
             SELECT 1 FROM civic.person_media m
              WHERE m.sha256 = $1
                 OR EXISTS (SELECT 1 FROM jsonb_each_text(m.derivatives) d WHERE d.value = $1)
         )",
    )
    .bind(sha)
    .fetch_one(pool)
    .await?;
    Ok(ok)
}

async fn clear_pdf_local(pool: &PgPool, sha: &str) -> Result<()> {
    sqlx::query(
        "UPDATE docs.files SET local = false
          WHERE sha256 = $1 AND mirror_verified_at IS NOT NULL AND mirror_sha256 = sha256",
    )
    .bind(sha)
    .execute(pool)
    .await?;
    Ok(())
}

async fn clear_pdf_local_batch(pool: &PgPool, shas: &[String]) -> Result<()> {
    for chunk in shas.chunks(ABSENT_BATCH) {
        sqlx::query(
            "UPDATE docs.files SET local = false
              WHERE sha256 = ANY($1) AND mirror_verified_at IS NOT NULL AND mirror_sha256 = sha256",
        )
        .bind(chunk)
        .execute(pool)
        .await?;
    }
    Ok(())
}

pub async fn run(
    pool: &PgPool,
    store: &dyn BlobStore,
    collection: &str,
    opts: &PruneOptions,
) -> Result<PruneReport> {
    for m in &opts.months {
        month_range(m)?;
    }
    let bounded = opts.older_than.is_some() || opts.keep_bytes.is_some();
    if bounded && !opts.skip_pdf && opts.text {
        return prune_pdfs_and_text_bounded(pool, store, collection, opts).await;
    }
    let mut rep = if opts.skip_pdf {
        PruneReport {
            dry_run: opts.dry_run,
            ..PruneReport::default()
        }
    } else {
        prune_pdfs(pool, store, collection, opts).await?
    };
    if opts.text {
        rep.text = Some(
            textmirror::prune_with(
                pool,
                store,
                collection,
                &opts.months,
                opts.limit,
                opts.dry_run,
                opts.older_than,
                opts.keep_bytes,
            )
            .await?,
        );
    }
    Ok(rep)
}

async fn prune_pdfs(
    pool: &PgPool,
    store: &dyn BlobStore,
    collection: &str,
    opts: &PruneOptions,
) -> Result<PruneReport> {
    let bounded = opts.older_than.is_some() || opts.keep_bytes.is_some();
    let candidates = load_pdf_candidates(
        pool,
        Some(collection),
        &opts.months,
        if bounded { None } else { opts.limit },
    )
    .await?;
    let mut rep = PruneReport {
        dry_run: opts.dry_run,
        candidates: candidates.len(),
        ..PruneReport::default()
    };
    if !candidates.is_empty() && !store_namespaces_ready_for_repair(store, &[Ns::Raw]) {
        rep.freed = human_bytes(0);
        return Ok(rep);
    }
    let mut absent: Vec<String> = Vec::new();
    let mut present: Vec<(String, String, u64, SystemTime)> = Vec::new();
    for c in candidates {
        let blob = blob_ref(&c.sha, c.bytes)?;
        if store.exists(Ns::Raw, &blob.key).await? {
            let fallback_bytes = u64::try_from(c.bytes).unwrap_or(0);
            let (size, mtime) = file_meta(store, Ns::Raw, &blob.key, fallback_bytes, c.verified_at);
            rep.candidate_bytes += size;
            present.push((c.sha, blob.key, size, mtime));
        } else {
            rep.already_absent += 1;
            absent.push(c.sha);
        }
    }
    if !opts.dry_run && !absent.is_empty() {
        clear_pdf_local_batch(pool, &absent).await?;
    }
    if bounded {
        present.sort_by(|a, b| a.3.cmp(&b.3).then_with(|| a.0.cmp(&b.0)));
    }
    let now = SystemTime::now();
    let mut remaining_bytes: u64 = present.iter().map(|(_, _, sz, _)| *sz).sum();
    for (sha, key, size, mtime) in present {
        if !should_evict(
            now,
            mtime,
            remaining_bytes,
            opts.older_than,
            opts.keep_bytes,
        ) {
            break;
        }
        if opts.limit.is_some_and(|l| rep.pruned >= l) {
            break;
        }
        if !opts.dry_run {
            if !pdf_blob_safe_to_delete(pool, &sha).await? {
                tracing::info!(
                    sha,
                    "skipping PDF delete: guard no longer holds before delete"
                );
                remaining_bytes = remaining_bytes.saturating_sub(size);
                continue;
            }
            if let Err(e) = store.delete(Ns::Raw, &key).await {
                rep.errors.push(format!("{sha}: {e:#}"));
                continue;
            }
            clear_pdf_local(pool, &sha).await?;
        }
        remaining_bytes = remaining_bytes.saturating_sub(size);
        rep.pruned += 1;
        rep.bytes_freed += size;
    }
    rep.freed = human_bytes(rep.bytes_freed);
    Ok(rep)
}

enum BoundedItem {
    Pdf { sha: String, key: String },
    Text { sha: String, key: String },
    Source { id: i64, sha: String, key: String },
    Extract { id: i64, sha: String, key: String },
}

impl BoundedItem {
    fn ns(&self) -> Ns {
        match self {
            Self::Pdf { .. } | Self::Source { .. } => Ns::Raw,
            Self::Text { .. } => Ns::Text,
            Self::Extract { .. } => Ns::Extract,
        }
    }

    fn key(&self) -> &str {
        match self {
            Self::Pdf { key, .. }
            | Self::Text { key, .. }
            | Self::Source { key, .. }
            | Self::Extract { key, .. } => key,
        }
    }

    fn tie_key(&self) -> (&'static str, &str) {
        match self {
            Self::Pdf { sha, .. } => ("pdf", sha),
            Self::Text { sha, .. } => ("text", sha),
            Self::Source { sha, .. } => ("source", sha),
            Self::Extract { sha, .. } => ("extract", sha),
        }
    }
}

async fn prune_pdfs_and_text_bounded(
    pool: &PgPool,
    store: &dyn BlobStore,
    collection: &str,
    opts: &PruneOptions,
) -> Result<PruneReport> {
    let pdf_cands = load_pdf_candidates(pool, Some(collection), &opts.months, None).await?;
    let text_cands =
        textmirror::load_text_candidates(pool, Some(collection), &opts.months, None).await?;
    let mut rep = PruneReport {
        dry_run: opts.dry_run,
        candidates: pdf_cands.len(),
        ..PruneReport::default()
    };
    let mut trep = TextPruneReport {
        candidates: text_cands.len(),
        ..TextPruneReport::default()
    };
    if (!pdf_cands.is_empty() || !text_cands.is_empty()) && !store_root_ready_for_repair(store) {
        rep.freed = human_bytes(0);
        trep.freed = human_bytes(0);
        rep.text = Some(trep);
        return Ok(rep);
    }
    let mut absent_pdfs: Vec<String> = Vec::new();
    let mut absent_text: Vec<String> = Vec::new();
    let mut present: Vec<(SystemTime, u64, BoundedItem)> = Vec::new();

    for c in pdf_cands {
        let blob = blob_ref(&c.sha, c.bytes)?;
        if store.exists(Ns::Raw, &blob.key).await? {
            let fallback_bytes = u64::try_from(c.bytes).unwrap_or(0);
            let (size, mtime) = file_meta(store, Ns::Raw, &blob.key, fallback_bytes, c.verified_at);
            rep.candidate_bytes += size;
            present.push((
                mtime,
                size,
                BoundedItem::Pdf {
                    sha: c.sha,
                    key: blob.key,
                },
            ));
        } else {
            rep.already_absent += 1;
            absent_pdfs.push(c.sha);
        }
    }
    for c in text_cands {
        let r = text_ref(&c.sha)?;
        if store.exists(Ns::Text, &r.key).await? {
            let (size, mtime) = file_meta(store, Ns::Text, &r.key, 0, c.verified_at);
            trep.candidate_bytes += size;
            present.push((
                mtime,
                size,
                BoundedItem::Text {
                    sha: c.sha,
                    key: r.key,
                },
            ));
        } else {
            trep.already_absent += 1;
            absent_text.push(c.sha);
        }
    }
    if !opts.dry_run {
        if !absent_pdfs.is_empty() {
            clear_pdf_local_batch(pool, &absent_pdfs).await?;
        }
        if !absent_text.is_empty() {
            textmirror::clear_text_local_batch(pool, &absent_text).await?;
        }
    }

    present.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.2.tie_key().cmp(&b.2.tie_key()))
    });
    let now = SystemTime::now();
    let mut remaining_bytes: u64 = present.iter().map(|(_, sz, _)| *sz).sum();
    let mut total_pruned = 0usize;
    for (mtime, size, item) in present {
        if !should_evict(
            now,
            mtime,
            remaining_bytes,
            opts.older_than,
            opts.keep_bytes,
        ) {
            break;
        }
        if opts.limit.is_some_and(|l| total_pruned >= l) {
            break;
        }
        if !opts.dry_run {
            let safe = match &item {
                BoundedItem::Pdf { sha, .. } => pdf_blob_safe_to_delete(pool, sha).await?,
                BoundedItem::Text { sha, .. } => {
                    textmirror::text_blob_safe_to_delete(pool, sha).await?
                }
                BoundedItem::Source { id, sha, .. } => {
                    srcprune::source_blob_safe_to_delete(pool, *id, sha).await?
                }
                BoundedItem::Extract { id, sha, .. } => {
                    extracts::extract_blob_safe_to_delete(pool, *id, sha).await?
                }
            };
            if !safe {
                tracing::info!(
                    key = item.key(),
                    "skipping blob delete: guard no longer holds before delete"
                );
                remaining_bytes = remaining_bytes.saturating_sub(size);
                continue;
            }
            if let Err(e) = store.delete(item.ns(), item.key()).await {
                match &item {
                    BoundedItem::Pdf { sha, .. } => rep.errors.push(format!("{sha}: {e:#}")),
                    BoundedItem::Text { sha, .. } => trep.errors.push(format!("{sha}: {e:#}")),
                    BoundedItem::Source { .. } | BoundedItem::Extract { .. } => {}
                }
                continue;
            }
            match &item {
                BoundedItem::Pdf { sha, .. } => clear_pdf_local(pool, sha).await?,
                BoundedItem::Text { sha, .. } => textmirror::clear_text_local(pool, sha).await?,
                BoundedItem::Source { .. } | BoundedItem::Extract { .. } => {}
            }
        }
        remaining_bytes = remaining_bytes.saturating_sub(size);
        total_pruned += 1;
        match item {
            BoundedItem::Pdf { .. } => {
                rep.pruned += 1;
                rep.bytes_freed += size;
            }
            BoundedItem::Text { .. } => {
                trep.pruned += 1;
                trep.bytes_freed += size;
            }
            BoundedItem::Source { .. } | BoundedItem::Extract { .. } => {}
        }
    }
    rep.freed = human_bytes(rep.bytes_freed);
    trep.freed = human_bytes(trep.bytes_freed);
    rep.text = Some(trep);
    Ok(rep)
}

/// Sweeps every verified local blob across all document collections (PDFs and
/// text) and all dataset source artifacts, using each class's existing
/// verification and reference guards.
///
/// 1. If a local store root is missing or empty, logs a warning and does
///    nothing (prevents an unmounted volume from clearing every local flag).
/// 2. Any verified row marked `local` / `text_local` whose blob is already gone
///    from the store is repaired to `false` and counted in `already_absent`.
/// 3. Present verified blobs are sorted oldest-first by `max(verified_at, mtime)`;
///    blobs at least `older_than` old are deleted after re-checking their guard,
///    and eviction continues while the combined verified local bytes exceed
///    `keep_bytes`.
pub async fn sweep(
    pool: &PgPool,
    store: &dyn BlobStore,
    opts: &SweepOptions,
) -> Result<SweepReport> {
    let pdf_cands = load_pdf_candidates(pool, None, &[], None).await?;
    let text_cands = textmirror::load_text_candidates(pool, None, &[], None).await?;
    let src_cands = srcprune::load_source_candidates(pool, &[], None).await?;
    let ext_cands = extracts::load_mirrored_extract_candidates(pool).await?;

    let mut pdfs = PruneReport {
        dry_run: opts.dry_run,
        candidates: pdf_cands.len(),
        ..PruneReport::default()
    };
    let mut text = TextPruneReport {
        candidates: text_cands.len(),
        ..TextPruneReport::default()
    };
    let mut sources = srcprune::PruneReport {
        dry_run: opts.dry_run,
        candidates: src_cands.len(),
        ..srcprune::PruneReport::default()
    };
    let mut mirrored_extracts = srcprune::PruneReport {
        dry_run: opts.dry_run,
        candidates: ext_cands.len(),
        ..srcprune::PruneReport::default()
    };

    if !store_root_ready_for_repair(store) {
        pdfs.freed = human_bytes(0);
        text.freed = human_bytes(0);
        sources.freed = human_bytes(0);
        mirrored_extracts.freed = human_bytes(0);
        return Ok(SweepReport {
            dry_run: opts.dry_run,
            skipped: Some(SKIP_STORE_NOT_READY.to_owned()),
            candidates: pdfs.candidates
                + text.candidates
                + sources.candidates
                + mirrored_extracts.candidates,
            freed: human_bytes(0),
            remaining: human_bytes(0),
            pdfs,
            text,
            sources,
            extracts: mirrored_extracts,
            ..SweepReport::default()
        });
    }

    let mut absent_pdfs: Vec<String> = Vec::new();
    let mut absent_text: Vec<String> = Vec::new();
    let mut absent_sources: Vec<i64> = Vec::new();
    let mut absent_extracts: Vec<i64> = Vec::new();
    let mut present: Vec<(SystemTime, u64, BoundedItem)> = Vec::new();

    for c in pdf_cands {
        let blob = blob_ref(&c.sha, c.bytes)?;
        if store.exists(Ns::Raw, &blob.key).await? {
            let fallback_bytes = u64::try_from(c.bytes).unwrap_or(0);
            let (size, mtime) = file_meta(store, Ns::Raw, &blob.key, fallback_bytes, c.verified_at);
            pdfs.candidate_bytes += size;
            present.push((
                mtime,
                size,
                BoundedItem::Pdf {
                    sha: c.sha,
                    key: blob.key,
                },
            ));
        } else {
            pdfs.already_absent += 1;
            absent_pdfs.push(c.sha);
        }
    }
    for c in text_cands {
        let r = text_ref(&c.sha)?;
        if store.exists(Ns::Text, &r.key).await? {
            let (size, mtime) = file_meta(store, Ns::Text, &r.key, 0, c.verified_at);
            text.candidate_bytes += size;
            present.push((
                mtime,
                size,
                BoundedItem::Text {
                    sha: c.sha,
                    key: r.key,
                },
            ));
        } else {
            text.already_absent += 1;
            absent_text.push(c.sha);
        }
    }
    for c in src_cands {
        let blob = blob_ref(&c.sha, c.bytes)?;
        if store.exists(Ns::Raw, &blob.key).await? {
            let fallback_bytes = u64::try_from(c.bytes).unwrap_or(0);
            let (size, mtime) = file_meta(store, Ns::Raw, &blob.key, fallback_bytes, c.verified_at);
            sources.candidate_bytes += size;
            present.push((
                mtime,
                size,
                BoundedItem::Source {
                    id: c.id,
                    sha: c.sha,
                    key: blob.key,
                },
            ));
        } else {
            sources.already_absent += 1;
            absent_sources.push(c.id);
        }
    }

    // Mirrored extracts live under `root/extract`; an unmounted or empty
    // namespace must not clear their `local` flags or count them as absent.
    let ext_cands =
        if !ext_cands.is_empty() && !store_namespaces_ready_for_repair(store, &[Ns::Extract]) {
            mirrored_extracts.skipped = Some(SKIP_STORE_NOT_READY.to_owned());
            Vec::new()
        } else {
            ext_cands
        };
    for c in ext_cands {
        if store.exists(Ns::Extract, &c.store_key).await? {
            let fallback_bytes = u64::try_from(c.bytes).unwrap_or(0);
            let (size, mtime) = file_meta(
                store,
                Ns::Extract,
                &c.store_key,
                fallback_bytes,
                c.verified_at,
            );
            mirrored_extracts.candidate_bytes += size;
            present.push((
                mtime,
                size,
                BoundedItem::Extract {
                    id: c.id,
                    sha: c.sha,
                    key: c.store_key,
                },
            ));
        } else {
            mirrored_extracts.already_absent += 1;
            absent_extracts.push(c.id);
        }
    }

    if !opts.dry_run {
        if !absent_pdfs.is_empty() {
            clear_pdf_local_batch(pool, &absent_pdfs).await?;
        }
        if !absent_text.is_empty() {
            textmirror::clear_text_local_batch(pool, &absent_text).await?;
        }
        if !absent_sources.is_empty() {
            srcprune::clear_source_local_batch(pool, &absent_sources).await?;
        }
        if !absent_extracts.is_empty() {
            extracts::clear_extract_local_batch(pool, &absent_extracts).await?;
        }
    }

    present.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.2.tie_key().cmp(&b.2.tie_key()))
    });
    let now = SystemTime::now();
    let mut remaining_bytes: u64 = present.iter().map(|(_, sz, _)| *sz).sum();
    let mut errors: Vec<String> = Vec::new();

    for (mtime, size, item) in present {
        if !should_evict(
            now,
            mtime,
            remaining_bytes,
            opts.older_than,
            opts.keep_bytes,
        ) {
            break;
        }
        if !opts.dry_run {
            let safe = match &item {
                BoundedItem::Pdf { sha, .. } => pdf_blob_safe_to_delete(pool, sha).await?,
                BoundedItem::Text { sha, .. } => {
                    textmirror::text_blob_safe_to_delete(pool, sha).await?
                }
                BoundedItem::Source { id, sha, .. } => {
                    srcprune::source_blob_safe_to_delete(pool, *id, sha).await?
                }
                BoundedItem::Extract { id, sha, .. } => {
                    extracts::extract_blob_safe_to_delete(pool, *id, sha).await?
                }
            };
            if !safe {
                tracing::info!(
                    key = item.key(),
                    "skipping blob delete: guard no longer holds before delete"
                );
                remaining_bytes = remaining_bytes.saturating_sub(size);
                continue;
            }
            if let Err(e) = store.delete(item.ns(), item.key()).await {
                let msg = match &item {
                    BoundedItem::Pdf { sha, .. } => {
                        let m = format!("{sha}: {e:#}");
                        pdfs.errors.push(m.clone());
                        m
                    }
                    BoundedItem::Text { sha, .. } => {
                        let m = format!("{sha}: {e:#}");
                        text.errors.push(m.clone());
                        m
                    }
                    BoundedItem::Source { sha, .. } => {
                        let m = format!("{sha}: {e:#}");
                        sources.errors.push(m.clone());
                        m
                    }
                    BoundedItem::Extract { sha, .. } => {
                        let m = format!("{sha}: {e:#}");
                        mirrored_extracts.errors.push(m.clone());
                        m
                    }
                };
                errors.push(msg);
                continue;
            }
            match &item {
                BoundedItem::Pdf { sha, .. } => clear_pdf_local(pool, sha).await?,
                BoundedItem::Text { sha, .. } => textmirror::clear_text_local(pool, sha).await?,
                BoundedItem::Source { id, .. } => srcprune::clear_source_local(pool, *id).await?,
                BoundedItem::Extract { id, .. } => {
                    extracts::clear_extract_local(pool, *id).await?;
                }
            }
        }
        remaining_bytes = remaining_bytes.saturating_sub(size);
        match item {
            BoundedItem::Pdf { .. } => {
                pdfs.pruned += 1;
                pdfs.bytes_freed += size;
            }
            BoundedItem::Text { .. } => {
                text.pruned += 1;
                text.bytes_freed += size;
            }
            BoundedItem::Source { .. } => {
                sources.pruned += 1;
                sources.bytes_freed += size;
            }
            BoundedItem::Extract { .. } => {
                mirrored_extracts.pruned += 1;
                mirrored_extracts.bytes_freed += size;
            }
        }
    }

    pdfs.freed = human_bytes(pdfs.bytes_freed);
    text.freed = human_bytes(text.bytes_freed);
    sources.freed = human_bytes(sources.bytes_freed);
    mirrored_extracts.freed = human_bytes(mirrored_extracts.bytes_freed);
    let bytes_freed =
        pdfs.bytes_freed + text.bytes_freed + sources.bytes_freed + mirrored_extracts.bytes_freed;
    let candidate_bytes = pdfs.candidate_bytes
        + text.candidate_bytes
        + sources.candidate_bytes
        + mirrored_extracts.candidate_bytes;
    Ok(SweepReport {
        dry_run: opts.dry_run,
        skipped: None,
        candidates: pdfs.candidates
            + text.candidates
            + sources.candidates
            + mirrored_extracts.candidates,
        candidate_bytes,
        pruned: pdfs.pruned + text.pruned + sources.pruned + mirrored_extracts.pruned,
        already_absent: pdfs.already_absent
            + text.already_absent
            + sources.already_absent
            + mirrored_extracts.already_absent,
        bytes_freed,
        freed: human_bytes(bytes_freed),
        remaining_bytes,
        remaining: human_bytes(remaining_bytes),
        errors,
        pdfs,
        text,
        sources,
        extracts: mirrored_extracts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eviction_policy_respects_age_and_byte_cap() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10 * 86_400);
        let old = now - Duration::from_secs(3 * 86_400);
        let fresh = now - Duration::from_secs(3_600);
        let two_days = Some(Duration::from_secs(2 * 86_400));

        assert!(should_evict(now, old, 100, two_days, Some(10_000)));
        assert!(!should_evict(now, fresh, 100, two_days, Some(10_000)));
        // fresh blob is still evicted when remaining bytes exceed the cap
        assert!(should_evict(now, fresh, 200, two_days, Some(150)));
        assert!(!should_evict(now, fresh, 150, two_days, Some(150)));
        // zero-day age evicts immediately
        assert!(should_evict(
            now,
            fresh,
            100,
            Some(Duration::ZERO),
            Some(10_000)
        ));
        // neither bound set: unbounded prune
        assert!(should_evict(now, fresh, 100, None, None));
    }

    #[tokio::test]
    async fn file_meta_uses_max_of_verified_at_and_mtime() {
        let root = std::env::temp_dir().join(format!("lanka-file-meta-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = lanka_store::FsStore::new(&root);
        let (blob, _) = store
            .put_cas(Ns::Raw, bytes::Bytes::from_static(b"payload"))
            .await
            .expect("put");
        let path = store.local_path(Ns::Raw, &blob.key).expect("path");

        let day = Duration::from_secs(86_400);
        let hour = Duration::from_secs(3_600);
        let now = SystemTime::now();

        // File mtime 90 days ago, verified 1 hour ago -> cache time is verified_at (~1 h ago)
        let old_mtime = now - 90 * day;
        std::fs::File::options()
            .write(true)
            .open(&path)
            .expect("open")
            .set_modified(old_mtime)
            .expect("set_modified");
        let recent_verified = Utc::now() - chrono::Duration::hours(1);
        let (sz, ts) = file_meta(&store, Ns::Raw, &blob.key, 0, recent_verified);
        assert_eq!(sz, 7);
        assert!(
            !should_evict(now, ts, sz, Some(2 * day), None),
            "recently verified file with 90-day-old mtime must not be evicted"
        );

        // File mtime 90 days ago, verified 3 days ago -> cache time is 3 days ago -> evicted
        let old_verified = Utc::now() - chrono::Duration::days(3);
        let (_, ts_old) = file_meta(&store, Ns::Raw, &blob.key, 0, old_verified);
        assert!(
            should_evict(now, ts_old, sz, Some(2 * day), None),
            "file verified 3 days ago must be evicted"
        );

        // File verified 10 days ago, restored by read-through 1 hour ago -> mtime wins -> kept
        let fresh_mtime = now - hour;
        std::fs::File::options()
            .write(true)
            .open(&path)
            .expect("open")
            .set_modified(fresh_mtime)
            .expect("set_modified");
        let older_verified = Utc::now() - chrono::Duration::days(10);
        let (_, ts_restored) = file_meta(&store, Ns::Raw, &blob.key, 0, older_verified);
        assert!(
            !should_evict(now, ts_restored, sz, Some(2 * day), None),
            "recently restored read-through file must not be evicted"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn store_root_guard_checks_raw_and_text_not_root_itself() {
        let base = std::env::temp_dir().join(format!("lanka-root-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("base");

        // 1. Missing root
        let missing = lanka_store::FsStore::new(base.join("missing"));
        assert!(!store_root_ready_for_repair(&missing));

        // 2. Empty root
        let empty = base.join("empty");
        std::fs::create_dir_all(&empty).expect("empty");
        assert!(!store_root_ready_for_repair(&lanka_store::FsStore::new(
            &empty
        )));

        // 3. Root populated only with archive git clones (never empty, but no raw/ or text/)
        let clones_only = base.join("clones-only");
        std::fs::create_dir_all(clones_only.join("archive-gazettes")).expect("ag");
        std::fs::create_dir_all(clones_only.join("archive-sources")).expect("as");
        let clones_store = lanka_store::FsStore::new(&clones_only);
        assert!(
            !store_root_ready_for_repair(&clones_store),
            "archive clones under /store must not satisfy the guard"
        );
        assert!(!store_namespaces_ready_for_repair(
            &clones_store,
            &[Ns::Raw]
        ));
        assert!(!store_namespaces_ready_for_repair(
            &clones_store,
            &[Ns::Text]
        ));

        // 4. Empty raw/ and text/ directories still fail
        std::fs::create_dir_all(clones_only.join("raw")).expect("raw");
        std::fs::create_dir_all(clones_only.join("text")).expect("text");
        assert!(!store_root_ready_for_repair(&clones_store));

        // 5. Only raw/ non-empty -> raw-only passes, full sweep guard still fails
        std::fs::create_dir_all(clones_only.join("raw/aa")).expect("raw/aa");
        assert!(store_namespaces_ready_for_repair(&clones_store, &[Ns::Raw]));
        assert!(!store_namespaces_ready_for_repair(
            &clones_store,
            &[Ns::Text]
        ));
        assert!(!store_root_ready_for_repair(&clones_store));

        // 6. Both raw/ and text/ non-empty -> full sweep guard passes
        std::fs::create_dir_all(clones_only.join("text/bb")).expect("text/bb");
        assert!(store_root_ready_for_repair(&clones_store));

        let _ = std::fs::remove_dir_all(&base);
    }
}
