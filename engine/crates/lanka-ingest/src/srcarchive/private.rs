//! Reusable private-archive plumbing (batch 2, T5 and T6).
//!
//! Shared by denied-licence source artifacts ([`super::mirror`]), hand-placed
//! inputs ([`super::inputs`]), non-rebuildable extracts ([`super::extracts`])
//! and database state snapshots (T6):
//!
//! - [`PrivateRepoConfig`]: environment configuration (`LANKA_ARCHIVE_PRIVATE_REPO`,
//!   default empty = off; `LANKA_ARCHIVE_PRIVATE_DIR`).
//! - [`ensure_private_repo`]: verifies via GitHub's API that the target
//!   repository is reported `private: true` before any write or upload.
//! - [`download_blob_verified`] / [`download_file_verified`]: streams a
//!   private release asset through the GitHub REST API
//!   (`/repos/{repo}/releases/assets/{id}` with `Accept: application/octet-stream`
//!   and the token) or a [`Gh`] implementation, checks SHA-256 and byte length,
//!   and deletes the scratch file on any mismatch.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use lanka_store::BlobStore;

use crate::docs::files::blob_ref;
use crate::docs::gh::{
    API_BASE, Gh, GhCli, GhError, asset_download_clients, download_asset_api, resolve_token,
};
use crate::docs::mirror::{gh_err, sha_file};

/// Environment variable naming the private archive repository (`owner/name`).
/// Unset or empty disables all private-archive steps.
pub const ENV_PRIVATE_REPO: &str = "LANKA_ARCHIVE_PRIVATE_REPO";

/// Environment variable naming the local clone directory of the private archive.
pub const ENV_PRIVATE_DIR: &str = "LANKA_ARCHIVE_PRIVATE_DIR";

/// Configuration for the private archive repository (`lanka-data-layer/archive-private`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateRepoConfig {
    pub repo: String,
    pub dir: PathBuf,
    pub token: Option<String>,
    pub gh_bin: String,
}

impl PrivateRepoConfig {
    /// Reads the private archive configuration from the environment.
    /// Returns `None` when `LANKA_ARCHIVE_PRIVATE_REPO` is unset or blank (off).
    #[must_use]
    pub fn from_env(store_root: &Path) -> Option<Self> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        Self::from_values(
            store_root,
            var(ENV_PRIVATE_REPO).as_deref(),
            var(ENV_PRIVATE_DIR).as_deref(),
            var("LANKA_ARCHIVE_GITHUB_TOKEN").as_deref(),
            var("LANKA_GH_BIN").as_deref(),
        )
    }

    #[must_use]
    pub fn from_values(
        store_root: &Path,
        repo: Option<&str>,
        dir: Option<&str>,
        token: Option<&str>,
        gh_bin: Option<&str>,
    ) -> Option<Self> {
        let repo = repo.map(str::trim).filter(|s| !s.is_empty())?.to_owned();
        let dir = dir.map(str::trim).filter(|s| !s.is_empty()).map_or_else(
            || store_root.join("..").join("archive-private"),
            PathBuf::from,
        );
        let token = token
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let gh_bin = gh_bin
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("gh")
            .to_owned();
        Some(Self {
            repo,
            dir,
            token,
            gh_bin,
        })
    }

    /// Constructs a [`GhCli`] targeting this private repository.
    #[must_use]
    pub fn gh(&self, per_minute: u32, per_hour: u32) -> GhCli {
        GhCli::new(
            &self.gh_bin,
            &self.repo,
            self.token.clone(),
            per_minute,
            per_hour,
        )
    }
}

/// Returns the configured `LANKA_ARCHIVE_PRIVATE_REPO`, or `None` when unset or empty.
#[must_use]
pub fn configured_private_repo() -> Option<String> {
    std::env::var(ENV_PRIVATE_REPO)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

/// Refuses to use `repo` as a private archive unless the GitHub API explicitly
/// reports `private: true`. Must be called once before any release creation,
/// asset upload, or git push to a private archive repository.
pub async fn ensure_private_repo(gh: &dyn Gh, repo: &str) -> Result<()> {
    let is_private = gh
        .repo_is_private()
        .await
        .map_err(gh_err)
        .with_context(|| format!("checking visibility of private archive repository {repo}"))?;
    ensure!(
        is_private,
        "refusing to use {repo} as a private archive: GitHub reports it is public (not private)"
    );
    Ok(())
}

/// Parses a stable GitHub release-asset URL
/// (`https://github.com/{owner}/{name}/releases/download/{tag}/{asset}`) into
/// `(repo, tag, asset)`.
#[must_use]
pub fn parse_github_asset_url(url: &str) -> Option<(String, String, String)> {
    let rest = url.strip_prefix("https://github.com/")?;
    let (repo, after) = rest.split_once("/releases/download/")?;
    let (tag, asset) = after.split_once('/')?;
    if repo.split('/').count() != 2 || tag.is_empty() || asset.is_empty() || asset.contains('/') {
        return None;
    }
    Some((repo.to_owned(), tag.to_owned(), asset.to_owned()))
}

/// Looks up a release asset's numeric id from its release `tag` and `asset_name`.
/// Used as a fallback when a database row lacks `mirror_asset_id`.
pub async fn resolve_asset_id(gh: &dyn Gh, tag: &str, asset_name: &str) -> Result<u64> {
    let rel = gh
        .release_by_tag(tag)
        .await
        .map_err(gh_err)?
        .with_context(|| format!("release {tag:?} not found in private archive"))?;
    let assets = gh.list_assets(rel.id).await.map_err(gh_err)?;
    assets
        .into_iter()
        .find(|a| a.name == asset_name)
        .map(|a| a.id)
        .with_context(|| format!("asset {asset_name:?} not found on release {tag:?}"))
}

/// How authenticated read-through reaches a private release asset.
pub enum PrivateSource<'a> {
    /// Through any [`Gh`] implementation (used by CLI helpers and `FakeGh` tests).
    Gh(&'a dyn Gh),
    /// Direct HTTP against a GitHub REST API base (`https://api.github.com` in
    /// production, or a local HTTP server in tests).
    Api {
        api_base: &'a str,
        repo: &'a str,
        token: &'a str,
    },
}

/// Downloads a private release asset into a scratch file of `store`, verifies
/// its SHA-256 and byte length (`bytes == 0` skips the length check), and
/// deletes the scratch file on any mismatch or failure.
pub async fn download_blob_verified(
    store: &dyn BlobStore,
    src: &PrivateSource<'_>,
    asset_id: u64,
    sha256_hex: &str,
    bytes: i64,
) -> Result<(PathBuf, [u8; 32], u64)> {
    let want = blob_ref(sha256_hex, bytes)?;
    let tmp = store.tmp_file("private-readthrough")?;
    let (got_hex, len) = match src {
        PrivateSource::Gh(gh) => {
            if let Err(e) = gh.download_asset(asset_id, &tmp).await.map_err(gh_err) {
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(e.context(format!("downloading private asset {asset_id}")));
            }
            let p = tmp.clone();
            match tokio::task::spawn_blocking(move || sha_file(&p)).await? {
                Ok(res) => res,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&tmp).await;
                    return Err(e.context("hashing downloaded private asset"));
                }
            }
        }
        PrivateSource::Api {
            api_base,
            repo,
            token,
        } => {
            let (no_redirect, plain) = asset_download_clients(Duration::from_secs(1800))?;
            let (sha_bytes, len) = download_api_with_retries(
                &no_redirect,
                &plain,
                api_base,
                repo,
                asset_id,
                token,
                &tmp,
                &[0, 5, 30],
            )
            .await?;
            (hex::encode(sha_bytes), len)
        }
    };
    let got_bytes: [u8; 32] = hex::decode(&got_hex)
        .context("decoded sha256")?
        .try_into()
        .map_err(|_| anyhow!("sha256 is not 32 bytes"))?;
    if got_bytes != want.sha256 || (want.bytes != 0 && len != want.bytes) {
        let _ = tokio::fs::remove_file(&tmp).await;
        bail!(
            "private asset {asset_id} is sha256 {got_hex} / {len} bytes, expected {} / {} bytes: not adopted",
            want.hex(),
            want.bytes
        );
    }
    Ok((tmp, got_bytes, len))
}

#[allow(clippy::too_many_arguments)]
async fn download_api_with_retries(
    http_no_redirect: &reqwest::Client,
    http_plain: &reqwest::Client,
    api_base: &str,
    repo: &str,
    asset_id: u64,
    token: &str,
    dest: &Path,
    pauses_secs: &[u64],
) -> Result<([u8; 32], u64)> {
    let mut last = anyhow!("no attempt");
    for (i, &pause) in pauses_secs.iter().enumerate() {
        if i > 0 && pause > 0 {
            tokio::time::sleep(Duration::from_secs(pause)).await;
        }
        match download_asset_api(
            http_no_redirect,
            http_plain,
            api_base,
            repo,
            asset_id,
            token,
            dest,
        )
        .await
        {
            Ok(res) => return Ok(res),
            Err(GhError::RateLimited(msg, wait)) => {
                let extra = wait
                    .unwrap_or(Duration::from_secs(5))
                    .min(Duration::from_secs(60));
                tracing::warn!(repo, asset_id, wait_s = extra.as_secs(), %msg, "private asset rate-limited; retrying");
                tokio::time::sleep(extra).await;
                last = anyhow!("GitHub rate limit: {msg}");
            }
            Err(GhError::Http { status, message }) if status >= 500 => {
                tracing::warn!(repo, asset_id, status, %message, "private asset server error; retrying");
                last = anyhow!("GitHub answered HTTP {status}: {message}");
            }
            Err(GhError::Other(e)) => {
                tracing::warn!(repo, asset_id, error = %format!("{e:#}"), "private asset download failed; retrying");
                last = e;
            }
            Err(e) => return Err(gh_err(e)),
        }
    }
    Err(last.context(format!("downloading private asset {asset_id} from {repo}")))
}

static FILE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Downloads release asset `asset_id` through `gh` into a temporary file next
/// to `dest`, verifies its SHA-256 and exact byte length, and atomically
/// renames it into `dest`. On any mismatch, deletes the temporary file and
/// leaves `dest` untouched.
pub async fn download_file_verified(
    gh: &dyn Gh,
    asset_id: u64,
    dest: &Path,
    sha256_hex: &str,
    bytes: u64,
) -> Result<()> {
    let parent = dest
        .parent()
        .context("destination path has no parent directory")?;
    tokio::fs::create_dir_all(parent)
        .await
        .with_context(|| format!("creating {}", parent.display()))?;
    let tmp = parent.join(format!(
        ".lanka-dl-{}-{}.tmp",
        std::process::id(),
        FILE_TMP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    if let Err(e) = gh.download_asset(asset_id, &tmp).await.map_err(gh_err) {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e.context(format!(
            "downloading asset {asset_id} to {}",
            dest.display()
        )));
    }
    let p = tmp.clone();
    let (got_hex, len) = match tokio::task::spawn_blocking(move || sha_file(&p)).await? {
        Ok(res) => res,
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e.context("hashing downloaded file"));
        }
    };
    if !got_hex.eq_ignore_ascii_case(sha256_hex) || len != bytes {
        let _ = tokio::fs::remove_file(&tmp).await;
        bail!(
            "{}: downloaded sha256 {got_hex} / {len} bytes, expected {sha256_hex} / {bytes} bytes: not adopted",
            dest.display()
        );
    }
    tokio::fs::rename(&tmp, dest)
        .await
        .with_context(|| format!("renaming {} into {}", tmp.display(), dest.display()))?;
    Ok(())
}

/// Resolves a GitHub token and downloads a private release asset via the live
/// GitHub API (`https://api.github.com`), falling back to tag/asset lookup when
/// `asset_id` is absent.
pub async fn download_blob_from_env(
    store: &dyn BlobStore,
    repo: &str,
    tag: Option<&str>,
    asset_name: Option<&str>,
    asset_id: Option<u64>,
    sha256_hex: &str,
    bytes: i64,
) -> Result<(PathBuf, [u8; 32], u64)> {
    let gh_bin = std::env::var("LANKA_GH_BIN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "gh".to_owned());
    let token = resolve_token(None, &gh_bin).await.map_err(gh_err)?;
    let id = match asset_id {
        Some(id) => id,
        None => {
            let tag = tag.context("private asset has neither mirror_asset_id nor mirror_tag")?;
            let name =
                asset_name.context("private asset has neither mirror_asset_id nor mirror_asset")?;
            let gh = GhCli::new(&gh_bin, repo, Some(token.clone()), 0, 0);
            resolve_asset_id(&gh, tag, name).await?
        }
    };
    let src = PrivateSource::Api {
        api_base: API_BASE,
        repo,
        token: &token,
    };
    download_blob_verified(store, &src, id, sha256_hex, bytes).await
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn private_config_is_off_when_repo_is_empty() {
        let root = Path::new("/srv/lanka/store");
        assert!(PrivateRepoConfig::from_values(root, None, None, None, None).is_none());
        assert!(PrivateRepoConfig::from_values(root, Some(""), None, None, None).is_none());
        assert!(PrivateRepoConfig::from_values(root, Some("   "), None, None, None).is_none());

        let cfg = PrivateRepoConfig::from_values(
            root,
            Some(" lanka-data-layer/archive-private "),
            None,
            Some(" tok "),
            None,
        )
        .unwrap();
        assert_eq!(cfg.repo, "lanka-data-layer/archive-private");
        assert_eq!(
            cfg.dir,
            PathBuf::from("/srv/lanka/store/../archive-private")
        );
        assert_eq!(cfg.token.as_deref(), Some("tok"));
        assert_eq!(cfg.gh_bin, "gh");

        let custom = PrivateRepoConfig::from_values(
            root,
            Some("org/priv"),
            Some("/store/archive-private"),
            None,
            Some("/usr/local/bin/gh"),
        )
        .unwrap();
        assert_eq!(custom.dir, PathBuf::from("/store/archive-private"));
        assert_eq!(custom.gh_bin, "/usr/local/bin/gh");
    }

    #[test]
    fn parses_github_release_asset_urls() {
        assert_eq!(
            parse_github_asset_url(
                "https://github.com/lanka-data-layer/archive-private/releases/download/extracts/abc-x1.parquet"
            ),
            Some((
                "lanka-data-layer/archive-private".to_owned(),
                "extracts".to_owned(),
                "abc-x1.parquet".to_owned()
            ))
        );
        assert!(parse_github_asset_url("http://127.0.0.1:8080/a/b").is_none());
        assert!(parse_github_asset_url("https://github.com/only/releases/download/t/a").is_none());
    }
}
