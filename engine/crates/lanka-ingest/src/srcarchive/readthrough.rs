//! Read-through for source artifacts (ADR 0029): code that needs the bytes of
//! an artifact (an ingest that must extract again, evidence sheets, class-C
//! proposals, an extract rebuild) asks [`ensure_local`] / [`raw_bytes`]. When
//! the blob was pruned, it is fetched from the artifact's stable GitHub URL,
//! its SHA-256 and size are checked against the database, and it is cached in
//! the store again (`ops.artifacts.local = true`).

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use bytes::Bytes;
use lanka_store::{BlobRef, BlobStore, Ns};
use sqlx::PgPool;

use crate::connector::Fetched;
use crate::docs::files::blob_ref;
use crate::docs::readthrough::fetch_into_store;

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    sha256: String,
    bytes: i64,
    mirror_url: Option<String>,
    mirror_sha256: Option<String>,
    mirror_verified_at: Option<chrono::DateTime<chrono::Utc>>,
}

async fn row(pool: &PgPool, sha_hex: &str) -> Result<Row> {
    sqlx::query_as(
        "SELECT id, encode(sha256, 'hex') AS sha256, bytes, mirror_url, mirror_sha256, mirror_verified_at
           FROM ops.artifacts WHERE sha256 = decode($1, 'hex')",
    )
    .bind(sha_hex)
    .fetch_optional(pool)
    .await?
    .with_context(|| format!("no artifact with sha256 {sha_hex}"))
}

/// Is the artifact verified on GitHub (so the store may not have it and that
/// is fine)?
pub async fn is_mirrored(pool: &PgPool, sha_hex: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT mirror_verified_at IS NOT NULL AND mirror_sha256 = encode(sha256, 'hex')
           FROM ops.artifacts WHERE sha256 = decode($1, 'hex')",
    )
    .bind(sha_hex)
    .fetch_optional(pool)
    .await?
    .unwrap_or(false))
}

/// The blob of the artifact with this sha256, in the store: already there, or
/// fetched back from its GitHub URL (verified) and cached.
pub async fn ensure_local(pool: &PgPool, store: &dyn BlobStore, sha_hex: &str) -> Result<BlobRef> {
    let r = row(pool, sha_hex).await?;
    let blob = blob_ref(&r.sha256, r.bytes)?;
    if store.exists(Ns::Raw, &blob.key).await? {
        return Ok(blob);
    }
    let (Some(url), Some(_), Some(m)) = (
        r.mirror_url.as_deref(),
        r.mirror_verified_at,
        r.mirror_sha256.as_deref(),
    ) else {
        bail!(
            "artifact {} ({sha_hex}) is neither in the store nor verified on GitHub",
            r.id
        );
    };
    ensure!(
        m.eq_ignore_ascii_case(&r.sha256),
        "artifact {}: the mirrored copy is of other bytes",
        r.id
    );
    tracing::info!(
        artifact = r.id,
        url,
        "artifact not in the store: reading it back from GitHub"
    );
    let http = crate::docs::client(Duration::from_secs(1800))?;
    let got = fetch_into_store(store, &http, url, &r.sha256, r.bytes).await?;
    sqlx::query("UPDATE ops.artifacts SET local = true WHERE id = $1")
        .bind(r.id)
        .execute(pool)
        .await?;
    Ok(got)
}

/// The bytes of an artifact (see [`ensure_local`]).
pub async fn raw_bytes(pool: &PgPool, store: &dyn BlobStore, sha_hex: &str) -> Result<Bytes> {
    let blob = ensure_local(pool, store, sha_hex).await?;
    store.get(&blob).await
}

/// The path of an artifact's blob in the store, fetched back first when needed.
pub async fn local_file(pool: &PgPool, store: &dyn BlobStore, sha_hex: &str) -> Result<PathBuf> {
    let blob = ensure_local(pool, store, sha_hex).await?;
    store
        .local_path(Ns::Raw, &blob.key)
        .context("the store has no local path for raw artifacts")
}

/// Makes every fetched artifact readable at its `path` before extraction: a
/// pruned one is read back from GitHub (verified). Artifacts that are missing
/// and not mirrored are an error: the file is gone.
pub async fn ensure_fetched(
    pool: &PgPool,
    store: &dyn BlobStore,
    fetched: &[Fetched],
) -> Result<()> {
    for f in fetched {
        if f.path.exists() {
            continue;
        }
        let sha = hex::encode(f.sha256);
        ensure_local(pool, store, &sha)
            .await
            .with_context(|| format!("{}: restoring the archived artifact", f.key))?;
    }
    Ok(())
}
