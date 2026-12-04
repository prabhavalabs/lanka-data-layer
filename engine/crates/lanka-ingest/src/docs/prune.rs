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

use anyhow::Result;
use lanka_store::{BlobStore, Ns};
use serde::Serialize;
use sqlx::PgPool;

use super::files::blob_ref;
use super::mirror::{human_bytes, month_range};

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
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PruneReport {
    pub dry_run: bool,
    /// Blobs that qualify.
    pub candidates: usize,
    pub pruned: usize,
    /// Qualified, but the blob was already gone from the store.
    pub already_absent: usize,
    pub bytes_freed: u64,
    pub freed: String,
    pub errors: Vec<String>,
    /// The text blobs, when `PruneOptions::text` was set.
    pub text: Option<super::textmirror::TextPruneReport>,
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
            super::textmirror::prune(
                pool,
                store,
                collection,
                &opts.months,
                opts.limit,
                opts.dry_run,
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
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT f.sha256, max(f.bytes)
           FROM docs.files f JOIN docs.documents d USING (doc_id)
          WHERE d.collection = $1 AND f.status = 'ok' AND f.sha256 IS NOT NULL AND f.local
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
    .bind(&opts.months)
    .bind(opts.limit.map_or(i64::MAX, |l| i64::try_from(l).unwrap_or(i64::MAX)))
    .fetch_all(pool)
    .await?;
    let mut rep = PruneReport {
        dry_run: opts.dry_run,
        candidates: rows.len(),
        ..PruneReport::default()
    };
    for (sha, bytes) in rows {
        let blob = blob_ref(&sha, bytes)?;
        let size = store
            .local_path(Ns::Raw, &blob.key)
            .and_then(|p| std::fs::metadata(p).ok())
            .map(|m| m.len());
        let present = store.exists(Ns::Raw, &blob.key).await?;
        if opts.dry_run {
            if present {
                rep.pruned += 1;
                rep.bytes_freed += size.unwrap_or(u64::try_from(bytes).unwrap_or(0));
            } else {
                rep.already_absent += 1;
            }
            continue;
        }
        if present {
            if let Err(e) = store.delete(Ns::Raw, &blob.key).await {
                rep.errors.push(format!("{sha}: {e:#}"));
                continue;
            }
            rep.pruned += 1;
            rep.bytes_freed += size.unwrap_or(u64::try_from(bytes).unwrap_or(0));
        } else {
            rep.already_absent += 1;
        }
        sqlx::query(
            "UPDATE docs.files SET local = false
              WHERE sha256 = $1 AND mirror_verified_at IS NOT NULL AND mirror_sha256 = sha256",
        )
        .bind(&sha)
        .execute(pool)
        .await?;
    }
    rep.freed = human_bytes(rep.bytes_freed);
    Ok(rep)
}
