//! `lanka sources prune-local`: frees the store's copy of source artifacts that
//! GitHub holds (ADR 0029).
//!
//! A raw blob is deleted only when its artifact row is verified
//! (`mirror_verified_at` set and `mirror_sha256` equal to the artifact's
//! sha256: GitHub's own digest matched ours) and nothing else in the database
//! points at the same bytes (a gazette PDF, a portrait). Nothing but the
//! `Ns::Raw` blobs of such artifacts is touched; afterwards
//! `ops.artifacts.local` is false and the read-through restores a blob when
//! the engine needs it.

use std::time::{Duration, SystemTime};

use anyhow::Result;
use chrono::{DateTime, Utc};
use lanka_store::{BlobStore, Ns};
use serde::Serialize;
use sqlx::PgPool;

use crate::docs::files::blob_ref;
use crate::docs::mirror::human_bytes;
use crate::docs::prune::{
    ABSENT_BATCH, file_meta, should_evict, store_namespaces_ready_for_repair,
};

#[derive(Debug, Clone, Default)]
pub struct PruneOptions {
    pub dry_run: bool,
    /// Only these sources; empty = all.
    pub sources: Vec<String>,
    pub limit: Option<usize>,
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
    /// Set when this class was left alone (for example `"store_not_ready"`
    /// when its store namespace directory is missing or empty).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    pub candidates: usize,
    pub candidate_bytes: u64,
    pub pruned: usize,
    pub already_absent: usize,
    pub bytes_freed: u64,
    pub freed: String,
    pub errors: Vec<String>,
}

pub(crate) struct SourceCandidate {
    pub id: i64,
    pub sha: String,
    pub bytes: i64,
    pub verified_at: DateTime<Utc>,
}

pub(crate) async fn load_source_candidates(
    pool: &PgPool,
    sources: &[String],
    sql_limit: Option<usize>,
) -> Result<Vec<SourceCandidate>> {
    let rows: Vec<(i64, String, i64, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT a.id, encode(a.sha256, 'hex'), a.bytes, a.mirror_verified_at
           FROM ops.artifacts a
          WHERE a.local AND a.mirror_verified_at IS NOT NULL
            AND a.mirror_sha256 = encode(a.sha256, 'hex')
            AND (cardinality($1::text[]) = 0 OR a.source_id = ANY($1))
            AND NOT EXISTS (SELECT 1 FROM docs.files f WHERE f.sha256 = encode(a.sha256, 'hex'))
            AND NOT EXISTS (SELECT 1 FROM civic.person_media m
                             WHERE m.sha256 = encode(a.sha256, 'hex')
                                OR m.derivatives::text LIKE '%' || encode(a.sha256, 'hex') || '%')
          ORDER BY a.id
          LIMIT $2",
    )
    .bind(sources)
    .bind(sql_limit.map_or(i64::MAX, |l| i64::try_from(l).unwrap_or(i64::MAX)))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, sha, bytes, verified_at)| SourceCandidate {
            id,
            sha,
            bytes,
            verified_at: verified_at.unwrap_or_else(Utc::now),
        })
        .collect())
}

/// Re-checks the source artifact deletion guard for a single `(id, sha256)`
/// immediately before deleting the blob, protecting against a concurrent ingest
/// adding a matching `docs.files` row or portrait between load and delete.
pub(crate) async fn source_blob_safe_to_delete(pool: &PgPool, id: i64, sha: &str) -> Result<bool> {
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM ops.artifacts a
              WHERE a.id = $1
                AND a.local
                AND a.mirror_verified_at IS NOT NULL
                AND a.mirror_sha256 = encode(a.sha256, 'hex')
                AND encode(a.sha256, 'hex') = $2
         )
         AND NOT EXISTS (
             SELECT 1 FROM docs.files f WHERE f.sha256 = $2
         )
         AND NOT EXISTS (
             SELECT 1 FROM civic.person_media m
              WHERE m.sha256 = $2
                 OR EXISTS (SELECT 1 FROM jsonb_each_text(m.derivatives) d WHERE d.value = $2)
         )",
    )
    .bind(id)
    .bind(sha)
    .fetch_one(pool)
    .await?;
    Ok(ok)
}

pub(crate) async fn clear_source_local(pool: &PgPool, id: i64) -> Result<()> {
    sqlx::query(
        "UPDATE ops.artifacts SET local = false
          WHERE id = $1 AND mirror_verified_at IS NOT NULL
            AND mirror_sha256 = encode(sha256, 'hex')",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn clear_source_local_batch(pool: &PgPool, ids: &[i64]) -> Result<()> {
    for chunk in ids.chunks(ABSENT_BATCH) {
        sqlx::query(
            "UPDATE ops.artifacts SET local = false
              WHERE id = ANY($1) AND mirror_verified_at IS NOT NULL
                AND mirror_sha256 = encode(sha256, 'hex')",
        )
        .bind(chunk)
        .execute(pool)
        .await?;
    }
    Ok(())
}

pub async fn run(pool: &PgPool, store: &dyn BlobStore, opts: &PruneOptions) -> Result<PruneReport> {
    let bounded = opts.older_than.is_some() || opts.keep_bytes.is_some();
    let candidates =
        load_source_candidates(pool, &opts.sources, if bounded { None } else { opts.limit })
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
    let mut absent: Vec<i64> = Vec::new();
    let mut present: Vec<(i64, String, String, u64, SystemTime)> = Vec::new();
    for c in candidates {
        let blob = blob_ref(&c.sha, c.bytes)?;
        if store.exists(Ns::Raw, &blob.key).await? {
            let fallback_bytes = u64::try_from(c.bytes).unwrap_or(0);
            let (size, mtime) = file_meta(store, Ns::Raw, &blob.key, fallback_bytes, c.verified_at);
            rep.candidate_bytes += size;
            present.push((c.id, c.sha, blob.key, size, mtime));
        } else {
            rep.already_absent += 1;
            absent.push(c.id);
        }
    }
    if !opts.dry_run && !absent.is_empty() {
        clear_source_local_batch(pool, &absent).await?;
    }
    if bounded {
        present.sort_by(|a, b| a.4.cmp(&b.4).then_with(|| a.1.cmp(&b.1)));
    }
    let now = SystemTime::now();
    let mut remaining_bytes: u64 = present.iter().map(|(_, _, _, sz, _)| *sz).sum();
    for (id, sha, key, size, mtime) in present {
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
            if !source_blob_safe_to_delete(pool, id, &sha).await? {
                tracing::info!(
                    id,
                    sha,
                    "skipping source delete: guard no longer holds before delete"
                );
                remaining_bytes = remaining_bytes.saturating_sub(size);
                continue;
            }
            if let Err(e) = store.delete(Ns::Raw, &key).await {
                rep.errors.push(format!("{sha}: {e:#}"));
                continue;
            }
            clear_source_local(pool, id).await?;
        }
        remaining_bytes = remaining_bytes.saturating_sub(size);
        rep.pruned += 1;
        rep.bytes_freed += size;
    }
    rep.freed = human_bytes(rep.bytes_freed);
    Ok(rep)
}
