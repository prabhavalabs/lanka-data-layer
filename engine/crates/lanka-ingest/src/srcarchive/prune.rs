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

use anyhow::Result;
use lanka_store::{BlobStore, Ns};
use serde::Serialize;
use sqlx::PgPool;

use crate::docs::files::blob_ref;
use crate::docs::mirror::human_bytes;

#[derive(Debug, Clone, Default)]
pub struct PruneOptions {
    pub dry_run: bool,
    /// Only these sources; empty = all.
    pub sources: Vec<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PruneReport {
    pub dry_run: bool,
    pub candidates: usize,
    pub pruned: usize,
    pub already_absent: usize,
    pub bytes_freed: u64,
    pub freed: String,
    pub errors: Vec<String>,
}

pub async fn run(pool: &PgPool, store: &dyn BlobStore, opts: &PruneOptions) -> Result<PruneReport> {
    let rows: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT a.id, encode(a.sha256, 'hex'), a.bytes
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
    .bind(&opts.sources)
    .bind(
        opts.limit
            .map_or(i64::MAX, |l| i64::try_from(l).unwrap_or(i64::MAX)),
    )
    .fetch_all(pool)
    .await?;
    let mut rep = PruneReport {
        dry_run: opts.dry_run,
        candidates: rows.len(),
        ..PruneReport::default()
    };
    for (id, sha, bytes) in rows {
        let blob = blob_ref(&sha, bytes)?;
        let size = store
            .local_path(Ns::Raw, &blob.key)
            .and_then(|p| std::fs::metadata(p).ok())
            .map_or(u64::try_from(bytes).unwrap_or(0), |m| m.len());
        let present = store.exists(Ns::Raw, &blob.key).await?;
        if present {
            if !opts.dry_run
                && let Err(e) = store.delete(Ns::Raw, &blob.key).await
            {
                rep.errors.push(format!("{sha}: {e:#}"));
                continue;
            }
            rep.pruned += 1;
            rep.bytes_freed += size;
        } else {
            rep.already_absent += 1;
        }
        if !opts.dry_run {
            sqlx::query("UPDATE ops.artifacts SET local = false WHERE id = $1")
                .bind(id)
                .execute(pool)
                .await?;
        }
    }
    rep.freed = human_bytes(rep.bytes_freed);
    Ok(rep)
}
