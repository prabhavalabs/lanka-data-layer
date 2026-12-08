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

use super::private::{
    PrivateSource, configured_private_repo, download_blob_from_env, download_blob_verified,
    download_blob_with_token, resolve_asset_id,
};
use super::{DEFAULT_REPO, Licence, classify};
use crate::connector::Fetched;
use crate::docs::files::blob_ref;
use crate::docs::gh::resolve_token_from;
use crate::docs::mirror::gh_err;
use crate::docs::readthrough::fetch_into_store;

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    sha256: String,
    bytes: i64,
    mirror_repo: Option<String>,
    mirror_tag: Option<String>,
    mirror_asset: Option<String>,
    mirror_asset_id: Option<i64>,
    mirror_url: Option<String>,
    mirror_sha256: Option<String>,
    mirror_verified_at: Option<chrono::DateTime<chrono::Utc>>,
    licence_id: Option<String>,
    licence_status: Option<String>,
    redistribution: Option<String>,
    non_commercial: Option<bool>,
}

impl Row {
    fn licence_allowed(&self) -> Option<bool> {
        let licence = Licence {
            id: self.licence_id.clone()?,
            status: self.licence_status.clone()?,
            redistribution: self.redistribution.clone()?,
            non_commercial: self.non_commercial?,
        };
        Some(classify(&licence).allowed())
    }
}

fn configured_sources_repo() -> String {
    std::env::var("LANKA_ARCHIVE_SOURCES_REPO")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_REPO.to_owned())
}

/// Decides from the row's `mirror_repo` (and optional licence metadata) whether
/// the asset must be fetched via the authenticated private archive API, without
/// requiring `LANKA_ARCHIVE_PRIVATE_REPO` to be set in the environment.
#[must_use]
pub fn is_private_mirror_repo(
    mirror_repo: Option<&str>,
    licence_allowed: Option<bool>,
    configured_private: Option<&str>,
    configured_sources: &str,
) -> bool {
    let Some(repo) = mirror_repo.map(str::trim).filter(|r| !r.is_empty()) else {
        return false;
    };
    if configured_private.is_some_and(|p| p == repo) {
        return true;
    }
    if repo == configured_sources {
        return false;
    }
    if repo.ends_with("/archive-private") {
        return true;
    }
    if repo.ends_with("/archive-sources") {
        return false;
    }
    !matches!(licence_allowed, Some(true))
}

async fn row(pool: &PgPool, sha_hex: &str) -> Result<Row> {
    sqlx::query_as(
        "SELECT a.id, encode(a.sha256, 'hex') AS sha256, a.bytes,
                a.mirror_repo, a.mirror_tag, a.mirror_asset, a.mirror_asset_id,
                a.mirror_url, a.mirror_sha256, a.mirror_verified_at,
                s.licence_id, l.status::text AS licence_status, l.redistribution, l.non_commercial
           FROM ops.artifacts a
           LEFT JOIN catalog.sources s ON s.id = a.source_id
           LEFT JOIN catalog.licences l ON l.id = s.licence_id
          WHERE a.sha256 = decode($1, 'hex')",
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
/// fetched back from its GitHub URL (or through the authenticated GitHub API
/// when archived in `LANKA_ARCHIVE_PRIVATE_REPO`), verified and cached.
pub async fn ensure_local(pool: &PgPool, store: &dyn BlobStore, sha_hex: &str) -> Result<BlobRef> {
    ensure_local_with(pool, store, sha_hex, None).await
}

/// [`ensure_local`] with an optional explicit [`PrivateSource`] (tests pass a
/// `FakeGh` or a local mock HTTP API endpoint so they never touch global env
/// vars).
pub async fn ensure_local_with(
    pool: &PgPool,
    store: &dyn BlobStore,
    sha_hex: &str,
    private: Option<&PrivateSource<'_>>,
) -> Result<BlobRef> {
    ensure_local_inner(
        pool,
        store,
        sha_hex,
        private,
        configured_private_repo().as_deref(),
        &configured_sources_repo(),
        None,
    )
    .await
}

/// Test helper that exercises the real `ensure_local` private-repo detection
/// and token-resolution path without reading process environment variables.
#[doc(hidden)]
pub async fn ensure_local_with_token_env(
    pool: &PgPool,
    store: &dyn BlobStore,
    sha_hex: &str,
    configured_private: Option<&str>,
    configured_sources: &str,
    env_token: Option<&str>,
    gh_bin: &str,
) -> Result<BlobRef> {
    ensure_local_inner(
        pool,
        store,
        sha_hex,
        None,
        configured_private,
        configured_sources,
        Some((env_token, gh_bin)),
    )
    .await
}

async fn ensure_local_inner(
    pool: &PgPool,
    store: &dyn BlobStore,
    sha_hex: &str,
    private: Option<&PrivateSource<'_>>,
    configured_private: Option<&str>,
    configured_sources: &str,
    token_override: Option<(Option<&str>, &str)>,
) -> Result<BlobRef> {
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
    let asset_id = r.mirror_asset_id.and_then(|id| u64::try_from(id).ok());
    let is_private = is_private_mirror_repo(
        r.mirror_repo.as_deref(),
        r.licence_allowed(),
        configured_private,
        configured_sources,
    );
    let got = if is_private {
        let priv_repo = r
            .mirror_repo
            .as_deref()
            .context("private artifact has no mirror_repo")?;
        if let Some(priv_src) = private {
            let id = match (asset_id, priv_src) {
                (Some(id), _) => id,
                (None, PrivateSource::Gh(gh)) => {
                    let tag = r
                        .mirror_tag
                        .as_deref()
                        .context("private artifact has no mirror_tag")?;
                    let asset = r
                        .mirror_asset
                        .as_deref()
                        .context("private artifact has no mirror_asset")?;
                    resolve_asset_id(*gh, tag, asset).await?
                }
                (None, PrivateSource::Api { .. }) => {
                    bail!(
                        "artifact {}: missing mirror_asset_id for private API download",
                        r.id
                    )
                }
            };
            tracing::info!(
                artifact = r.id,
                repo = priv_repo,
                asset_id = id,
                "artifact not in the store: reading it back from the private archive"
            );
            let (tmp, sha, len) =
                download_blob_verified(store, priv_src, id, &r.sha256, r.bytes).await?;
            let (got, _) = store.adopt_tmp(Ns::Raw, &tmp, sha, len).await?;
            got
        } else {
            tracing::info!(
                artifact = r.id,
                repo = priv_repo,
                "artifact not in the store: reading it back from the private archive API"
            );
            let (tmp, sha, len) = match token_override {
                Some((env_token, gh_bin)) => {
                    let token = resolve_token_from(None, env_token, None, gh_bin)
                        .await
                        .map_err(gh_err)
                        .context("private archive asset needs LANKA_ARCHIVE_GITHUB_TOKEN")?;
                    download_blob_with_token(
                        store,
                        gh_bin,
                        &token,
                        priv_repo,
                        r.mirror_tag.as_deref(),
                        r.mirror_asset.as_deref(),
                        asset_id,
                        &r.sha256,
                        r.bytes,
                    )
                    .await?
                }
                None => {
                    download_blob_from_env(
                        store,
                        priv_repo,
                        r.mirror_tag.as_deref(),
                        r.mirror_asset.as_deref(),
                        asset_id,
                        &r.sha256,
                        r.bytes,
                    )
                    .await?
                }
            };
            let (got, _) = store.adopt_tmp(Ns::Raw, &tmp, sha, len).await?;
            got
        }
    } else {
        tracing::info!(
            artifact = r.id,
            url,
            "artifact not in the store: reading it back from GitHub"
        );
        let http = crate::docs::client(Duration::from_secs(1800))?;
        fetch_into_store(store, &http, url, &r.sha256, r.bytes).await?
    };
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

/// [`raw_bytes`] with an explicit [`PrivateSource`] for tests.
pub async fn raw_bytes_with(
    pool: &PgPool,
    store: &dyn BlobStore,
    sha_hex: &str,
    private: Option<&PrivateSource<'_>>,
) -> Result<Bytes> {
    let blob = ensure_local_with(pool, store, sha_hex, private).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_private_rows_from_mirror_repo_without_env_var() {
        let def_src = DEFAULT_REPO;
        // Private repo name is detected even when LANKA_ARCHIVE_PRIVATE_REPO is unset.
        assert!(is_private_mirror_repo(
            Some("lanka-data-layer/archive-private"),
            Some(false),
            None,
            def_src
        ));
        assert!(is_private_mirror_repo(
            Some("lanka-data-layer/archive-private"),
            Some(true),
            None,
            def_src
        ));
        assert!(is_private_mirror_repo(
            Some("test-org/archive-private"),
            None,
            None,
            def_src
        ));
        // Custom private repo with denied licence -> private even when env var is unset.
        assert!(is_private_mirror_repo(
            Some("myorg/custom-vault"),
            Some(false),
            None,
            def_src
        ));
        // Explicitly configured private repo -> private.
        assert!(is_private_mirror_repo(
            Some("myorg/custom-vault"),
            Some(true),
            Some("myorg/custom-vault"),
            def_src
        ));
        // Public repos keep the public path.
        assert!(!is_private_mirror_repo(
            Some(def_src),
            Some(true),
            None,
            def_src
        ));
        assert!(!is_private_mirror_repo(
            Some("test-org/archive-sources"),
            Some(true),
            None,
            def_src
        ));
        assert!(!is_private_mirror_repo(
            Some("myorg/my-public-sources"),
            Some(true),
            None,
            "myorg/my-public-sources"
        ));
    }
}
