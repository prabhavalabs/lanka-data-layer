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

use std::path::{Component, Path, PathBuf};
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
/// reports `private: true`. Must be called before any release creation,
/// upload batch, or git commit/push to a private archive repository.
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

/// Resolves `path` into a canonicalised absolute path even when its trailing
/// components do not exist yet, so overlap checks work both before and after
/// the first `git clone` and across symlinks or `..` segments.
fn normalize_path(path: &Path) -> Result<PathBuf> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .context("reading current working directory")?
            .join(path)
    };
    let mut cur = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::Prefix(p) => cur.push(p.as_os_str()),
            Component::RootDir => cur.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if let Ok(canon) = std::fs::canonicalize(&cur) {
                    cur = canon;
                }
                cur.pop();
            }
            Component::Normal(seg) => {
                cur.push(seg);
                if let Ok(canon) = std::fs::canonicalize(&cur) {
                    cur = canon;
                }
            }
        }
    }
    Ok(cur)
}

/// Returns `true` when `a` and `b` canonicalise to the same path, or one sits
/// inside or above the other.
pub fn paths_overlap(a: &Path, b: &Path) -> Result<bool> {
    let na = normalize_path(a)?;
    let nb = normalize_path(b)?;
    Ok(na == nb || na.starts_with(&nb) || nb.starts_with(&na))
}

/// Refuses a private archive clone directory that canonicalises to the same
/// path as any public archive clone directory (sources, gazettes, extra
/// collections), or sits inside or above any of them.
pub fn validate_private_dir_disjoint(
    private_dir: &Path,
    public_dirs: &[(&str, &Path)],
) -> Result<()> {
    let norm_priv = normalize_path(private_dir)?;
    for (label, pub_dir) in public_dirs {
        let norm_pub = normalize_path(pub_dir)?;
        if norm_priv == norm_pub
            || norm_priv.starts_with(&norm_pub)
            || norm_pub.starts_with(&norm_priv)
        {
            bail!(
                "refusing private archive directory {}: overlaps {label} archive directory {} (canonical {} vs {})",
                private_dir.display(),
                pub_dir.display(),
                norm_priv.display(),
                norm_pub.display()
            );
        }
    }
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
/// deletes the scratch file on any mismatch or failure (including HTTP errors).
pub async fn download_blob_verified(
    store: &dyn BlobStore,
    src: &PrivateSource<'_>,
    asset_id: u64,
    sha256_hex: &str,
    bytes: i64,
) -> Result<(PathBuf, [u8; 32], u64)> {
    let want = blob_ref(sha256_hex, bytes)?;
    let tmp = store.tmp_file("private-readthrough")?;
    let outcome: Result<([u8; 32], u64)> = async {
        let (got_hex, len) = match src {
            PrivateSource::Gh(gh) => {
                gh.download_asset(asset_id, &tmp)
                    .await
                    .map_err(gh_err)
                    .with_context(|| format!("downloading private asset {asset_id}"))?;
                let p = tmp.clone();
                tokio::task::spawn_blocking(move || sha_file(&p))
                    .await?
                    .context("hashing downloaded private asset")?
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
            bail!(
                "private asset {asset_id} is sha256 {got_hex} / {len} bytes, expected {} / {} bytes: not adopted",
                want.hex(),
                want.bytes
            );
        }
        Ok((got_bytes, len))
    }
    .await;

    match outcome {
        Ok((got_bytes, len)) => Ok((tmp, got_bytes, len)),
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            Err(e)
        }
    }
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
    if let Ok(md) = std::fs::symlink_metadata(dest)
        && md.file_type().is_symlink()
    {
        let _ = tokio::fs::remove_file(&tmp).await;
        bail!("{}: refusing to overwrite symlink", dest.display());
    }
    if let Err(e) = tokio::fs::rename(&tmp, dest).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e)
            .with_context(|| format!("renaming {} into {}", tmp.display(), dest.display()));
    }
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
    let token = resolve_token(None, &gh_bin)
        .await
        .map_err(gh_err)
        .context("private archive asset needs LANKA_ARCHIVE_GITHUB_TOKEN")?;
    download_blob_with_token(
        store, &gh_bin, &token, repo, tag, asset_name, asset_id, sha256_hex, bytes,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn download_blob_with_token(
    store: &dyn BlobStore,
    gh_bin: &str,
    token: &str,
    repo: &str,
    tag: Option<&str>,
    asset_name: Option<&str>,
    asset_id: Option<u64>,
    sha256_hex: &str,
    bytes: i64,
) -> Result<(PathBuf, [u8; 32], u64)> {
    let id = match asset_id {
        Some(id) => id,
        None => {
            let tag = tag.context("private asset has neither mirror_asset_id nor mirror_tag")?;
            let name =
                asset_name.context("private asset has neither mirror_asset_id nor mirror_asset")?;
            let gh = GhCli::new(gh_bin, repo, Some(token.to_owned()), 0, 0);
            resolve_asset_id(&gh, tag, name).await?
        }
    };
    let src = PrivateSource::Api {
        api_base: API_BASE,
        repo,
        token,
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

    #[test]
    fn validate_private_dir_disjoint_refuses_same_inside_above_and_symlink() {
        let root = std::env::temp_dir().join(format!("lanka-priv-dir-ut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sources = root.join("archive-sources");
        let gazettes = root.join("archive-gazettes");
        let private = root.join("archive-private");
        std::fs::create_dir_all(&sources).unwrap();
        std::fs::create_dir_all(&gazettes).unwrap();
        let pubs = [
            ("sources", sources.as_path()),
            ("gazettes", gazettes.as_path()),
        ];

        // Sibling directory (even non-existent) is accepted.
        validate_private_dir_disjoint(&private, &pubs).unwrap();
        // Sibling with shared name prefix is accepted (component-wise check).
        validate_private_dir_disjoint(&root.join("archive-sources-private"), &pubs).unwrap();

        // Same directory -> refused.
        assert!(validate_private_dir_disjoint(&sources, &pubs).is_err());
        assert!(validate_private_dir_disjoint(&gazettes, &pubs).is_err());
        // Via `..` resolving to the same directory -> refused.
        assert!(
            validate_private_dir_disjoint(&root.join("store/../archive-sources"), &pubs).is_err()
        );
        // Inside sources -> refused.
        assert!(validate_private_dir_disjoint(&sources.join("nested"), &pubs).is_err());
        // Above sources -> refused.
        assert!(validate_private_dir_disjoint(&root, &pubs).is_err());

        #[cfg(unix)]
        {
            let sym = root.join("private-link");
            std::os::unix::fs::symlink(&sources, &sym).unwrap();
            assert!(validate_private_dir_disjoint(&sym, &pubs).is_err());
            assert!(validate_private_dir_disjoint(&sym.join("child"), &pubs).is_err());
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn download_blob_verified_api_removes_scratch_file_on_http_error() {
        use lanka_store::FsStore;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let _ = s
                        .write_all(
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        )
                        .await;
                });
            }
        });

        let root = std::env::temp_dir().join(format!("lanka-priv-tmp-ut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = FsStore::new(&root);
        let base = format!("http://{addr}");
        let src = PrivateSource::Api {
            api_base: &base,
            repo: "org/priv",
            token: "tok",
        };
        let err = download_blob_verified(&store, &src, 42, &"a".repeat(64), 10)
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("not found"), "{err:#}");

        let tmp_dir = root.join("tmp");
        let leftovers: Vec<_> = if tmp_dir.exists() {
            std::fs::read_dir(&tmp_dir)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect()
        } else {
            Vec::new()
        };
        assert!(
            leftovers.is_empty(),
            "scratch file must be removed on HTTP error, found: {leftovers:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
