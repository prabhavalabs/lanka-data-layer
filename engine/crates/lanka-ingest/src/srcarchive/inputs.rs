//! Hand-placed dataset inputs (`inputs/`) in the private archive (batch 2, T5).
//!
//! - [`mirror_inputs`]: walks a local directory, uploads every file to release
//!   `inputs` (and `inputs-2`, … if needed) in the private archive repository
//!   with GitHub digest verification, and publishes a manifest asset
//!   `inputs.jsonl` (relative path, sha256, bytes, release, asset, asset_id, url).
//! - [`fetch_inputs`]: downloads `inputs.jsonl` from release `inputs`, checks
//!   every relative path against traversal, and fetches every file verified
//!   against its recorded sha256 and byte length.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use super::private::{download_file_verified, ensure_private_repo};
use super::{MAX_ASSETS, asset_url, release_tag};
use crate::docs::gh::{Asset, Gh, GhCli, GhStats};
use crate::docs::mirror::{
    RelState, gh_err, git, human_bytes, prepare_clone, push_pinned, put_verified, sha_file,
    to_jsonl, verify_clone_origin,
};

/// Release tag for hand-placed inputs in the private archive repository.
pub const INPUTS_TAG: &str = "inputs";

/// Manifest asset name on release `inputs`.
pub const INPUTS_MANIFEST: &str = "inputs.jsonl";

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// One line of `inputs.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputEntry {
    /// Relative POSIX path under the inputs directory (e.g. `copernicus-dem/tile.tif`).
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
    pub release: String,
    pub asset: String,
    #[serde(default)]
    pub asset_id: u64,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct MirrorInputsOptions {
    pub input_dir: PathBuf,
    /// Optional local clone of the private repository; when set, `metadata/inputs.jsonl`
    /// is also committed and pushed.
    pub repo_dir: Option<PathBuf>,
    pub dry_run: bool,
    pub github_repo: String,
    pub gh_bin: String,
    pub token: Option<String>,
    pub clone_url: Option<String>,
    pub concurrency: usize,
    pub per_minute: u32,
    pub per_hour: u32,
    pub max_assets: usize,
}

impl MirrorInputsOptions {
    #[must_use]
    pub fn new(input_dir: impl Into<PathBuf>, github_repo: impl Into<String>) -> Self {
        Self {
            input_dir: input_dir.into(),
            repo_dir: None,
            dry_run: false,
            github_repo: github_repo.into(),
            gh_bin: "gh".to_owned(),
            token: None,
            clone_url: None,
            concurrency: 2,
            per_minute: 80,
            per_hour: 500,
            max_assets: MAX_ASSETS,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MirrorInputsReport {
    pub dry_run: bool,
    pub repo: String,
    pub files: usize,
    pub bytes: u64,
    pub uploaded: usize,
    pub adopted: usize,
    pub would_upload: usize,
    pub would_adopt: usize,
    pub failed: usize,
    pub bytes_uploaded: u64,
    pub manifest_uploaded: bool,
    pub committed: bool,
    pub errors: Vec<String>,
    pub github: GhStats,
    pub elapsed_secs: u64,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct FetchInputsOptions {
    pub dest_dir: PathBuf,
    pub github_repo: String,
    pub gh_bin: String,
    pub token: Option<String>,
}

impl FetchInputsOptions {
    #[must_use]
    pub fn new(dest_dir: impl Into<PathBuf>, github_repo: impl Into<String>) -> Self {
        Self {
            dest_dir: dest_dir.into(),
            github_repo: github_repo.into(),
            gh_bin: "gh".to_owned(),
            token: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct FetchInputsReport {
    pub repo: String,
    pub files: usize,
    pub downloaded: usize,
    pub already_present: usize,
    pub bytes_downloaded: u64,
    pub message: String,
}

/// Validates that `rel` is a safe relative POSIX path (no root, no `..`, no
/// Windows drive prefix, no empty segments, no backslashes).
pub fn validate_rel_path(rel: &str) -> Result<PathBuf> {
    ensure!(!rel.is_empty(), "empty relative input path");
    ensure!(
        !rel.contains('\\') && !rel.starts_with('/'),
        "unsafe relative input path {rel:?}"
    );
    let mut out = PathBuf::new();
    for seg in rel.split('/') {
        ensure!(
            !seg.is_empty() && seg != "." && seg != "..",
            "unsafe segment in relative input path {rel:?}"
        );
        let p = Path::new(seg);
        let mut comps = p.components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(c)), None) => out.push(c),
            _ => bail!("unsafe component in relative input path {rel:?}"),
        }
    }
    Ok(out)
}

/// Stable GitHub release asset name for an input file:
/// `<first 12 hex of sha256>-<sanitized relative path>`.
#[must_use]
pub fn input_asset_name(sha256_hex: &str, rel_path: &str) -> String {
    let prefix = &sha256_hex[..sha256_hex.len().min(12)];
    let clean: String = rel_path
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let clean = clean.trim_matches(['.', '_', '-']);
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e))
            if (1..=10).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            (s.to_owned(), Some(e.to_ascii_lowercase()))
        }
        _ => (clean.to_owned(), None),
    };
    let stem: String = stem
        .trim_matches(['.', '_', '-'])
        .chars()
        .take(80)
        .collect();
    let stem = if stem.is_empty() {
        "input".to_owned()
    } else {
        stem
    };
    match ext {
        Some(e) => format!("{prefix}-{stem}.{e}"),
        None => format!("{prefix}-{stem}"),
    }
}

fn walk_inputs(root: &Path) -> Result<Vec<(String, PathBuf)>> {
    ensure!(root.is_dir(), "{}: not a directory", root.display());
    let mut out = Vec::new();
    walk_dir(root, root, &mut out)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn walk_dir(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    let mut entries: Vec<std::fs::DirEntry> = std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .collect::<std::result::Result<_, _>>()
        .with_context(|| format!("iterating {}", dir.display()))?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        if name == ".DS_Store" {
            continue;
        }
        let path = entry.path();
        let ft = entry
            .file_type()
            .with_context(|| format!("stat {}", path.display()))?;
        if ft.is_dir() {
            walk_dir(root, &path, out)?;
        } else if ft.is_file() {
            let rel = path
                .strip_prefix(root)
                .with_context(|| format!("stripping {} from {}", root.display(), path.display()))?;
            let rel_str = rel
                .components()
                .map(|c| match c {
                    Component::Normal(s) => s
                        .to_str()
                        .map(str::to_owned)
                        .with_context(|| format!("non-UTF-8 input path {}", path.display())),
                    _ => bail!("unexpected path component in {}", path.display()),
                })
                .collect::<Result<Vec<_>>>()?
                .join("/");
            validate_rel_path(&rel_str)?;
            out.push((rel_str, path));
        } else {
            bail!(
                "{}: refusing non-regular file (symlink or special file) in inputs directory",
                path.display()
            );
        }
    }
    Ok(())
}

fn inputs_release_notes(tag: &str) -> String {
    format!(
        "Private archive copy of hand-placed dataset inputs (`{tag}`).\n\n\
         Each file is verified against GitHub's SHA-256 digest and listed in `{INPUTS_MANIFEST}` \
         with its relative path, SHA-256 and byte length. Restored by `lanka sources fetch-inputs`."
    )
}

async fn get_or_create_release(
    gh: &dyn Gh,
    cache: &Mutex<HashMap<String, Arc<Mutex<RelState>>>>,
    tag: &str,
    dry_run: bool,
) -> Result<Option<Arc<Mutex<RelState>>>> {
    let mut map = cache.lock().await;
    if let Some(r) = map.get(tag) {
        return Ok(Some(Arc::clone(r)));
    }
    let release = match gh.release_by_tag(tag).await.map_err(gh_err)? {
        Some(r) => r,
        None if dry_run => return Ok(None),
        None => gh
            .create_release(
                tag,
                &format!("Private inputs ({tag})"),
                &inputs_release_notes(tag),
            )
            .await
            .map_err(gh_err)?,
    };
    let assets = gh
        .list_assets(release.id)
        .await
        .map_err(gh_err)?
        .into_iter()
        .map(|a| (a.name.clone(), a))
        .collect();
    let st = Arc::new(Mutex::new(RelState { release, assets }));
    map.insert(tag.to_owned(), Arc::clone(&st));
    Ok(Some(st))
}

/// Uploads every file under `opts.input_dir` to release `inputs` in the private
/// repository, followed by `inputs.jsonl`.
pub async fn mirror_inputs(opts: &MirrorInputsOptions) -> Result<MirrorInputsReport> {
    let gh = GhCli::new(
        &opts.gh_bin,
        &opts.github_repo,
        opts.token.clone(),
        opts.per_minute,
        opts.per_hour,
    );
    mirror_inputs_with(opts, &gh).await
}

/// [`mirror_inputs`] with the GitHub side supplied (tests use `FakeGh`).
#[allow(clippy::too_many_lines)]
pub async fn mirror_inputs_with(
    opts: &MirrorInputsOptions,
    gh: &dyn Gh,
) -> Result<MirrorInputsReport> {
    let started = Instant::now();
    // Safety guard: refuse any public repository before reading or uploading.
    ensure_private_repo(gh, &opts.github_repo).await?;

    let files = walk_inputs(&opts.input_dir)?;
    let mut report = MirrorInputsReport {
        dry_run: opts.dry_run,
        repo: opts.github_repo.clone(),
        files: files.len(),
        ..MirrorInputsReport::default()
    };

    // Hash every file first so we know exact sizes and digests before touching GitHub.
    let mut hashed: Vec<(String, PathBuf, String, u64)> = Vec::with_capacity(files.len());
    for (rel, path) in files {
        let p = path.clone();
        let (sha, len) = tokio::task::spawn_blocking(move || sha_file(&p))
            .await?
            .with_context(|| format!("hashing {}", path.display()))?;
        report.bytes += len;
        hashed.push((rel, path, sha, len));
    }

    // Reserve one slot on the first `inputs` release for `inputs.jsonl`.
    let per_chunk = opts.max_assets.max(2) - 1;
    let releases: Mutex<HashMap<String, Arc<Mutex<RelState>>>> = Mutex::new(HashMap::new());
    let mut entries: Vec<InputEntry> = Vec::with_capacity(hashed.len());

    // Keep track of unique (tag, asset_name) -> chunk index so files are chunked cleanly.
    let mut seen_assets: BTreeMap<String, (String, u64)> = BTreeMap::new();
    let mut chunk_idx = 1usize;
    let mut chunk_count = 0usize;

    if !opts.dry_run
        && let Some(repo_dir) = &opts.repo_dir
        && repo_dir.join(".git").exists()
    {
        verify_clone_origin(repo_dir, &opts.github_repo, opts.clone_url.as_deref())?;
    }

    const UPLOAD_BATCH: usize = 32;
    for (idx, (rel_path, path, sha, bytes)) in hashed.into_iter().enumerate() {
        if !opts.dry_run && idx % UPLOAD_BATCH == 0 {
            ensure_private_repo(gh, &opts.github_repo).await?;
        }
        let name = input_asset_name(&sha, &rel_path);
        let tag = if let Some((existing_tag, _)) = seen_assets.get(&name) {
            existing_tag.clone()
        } else {
            if chunk_count >= per_chunk {
                chunk_idx += 1;
                chunk_count = 0;
            }
            chunk_count += 1;
            release_tag(INPUTS_TAG, chunk_idx)
        };
        let Some(rel) = get_or_create_release(gh, &releases, &tag, opts.dry_run).await? else {
            report.would_upload += 1;
            continue;
        };
        if opts.dry_run {
            let st = rel.lock().await;
            match st.assets.get(&name) {
                Some(a) if a.matches(&sha, bytes) => report.would_adopt += 1,
                _ => report.would_upload += 1,
            }
            continue;
        }
        match put_verified(gh, &rel, &name, &path, &sha, bytes).await {
            Ok((asset, existed)) => {
                if existed {
                    report.adopted += 1;
                } else {
                    report.uploaded += 1;
                    report.bytes_uploaded += bytes;
                }
                seen_assets.insert(name.clone(), (tag.clone(), asset.id));
                entries.push(InputEntry {
                    path: rel_path,
                    sha256: sha,
                    bytes,
                    release: tag.clone(),
                    asset: name.clone(),
                    asset_id: asset.id,
                    url: asset_url(&opts.github_repo, &tag, &name),
                });
            }
            Err(e) => {
                report.failed += 1;
                let msg = format!("{rel_path}: {e:#}");
                eprintln!("inputs: FAILED {msg}");
                if report.errors.len() < 50 {
                    report.errors.push(msg);
                }
            }
        }
    }

    if !opts.dry_run && report.failed == 0 {
        ensure_private_repo(gh, &opts.github_repo).await?;
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        let manifest_bytes = to_jsonl(&entries)?;
        let tmp = std::env::temp_dir().join(format!(
            "lanka-inputs-manifest-{}-{}.jsonl",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&tmp, &manifest_bytes)
            .with_context(|| format!("writing {}", tmp.display()))?;
        let p = tmp.clone();
        let (msha, mlen) = tokio::task::spawn_blocking(move || sha_file(&p)).await??;
        let rel = get_or_create_release(gh, &releases, INPUTS_TAG, false)
            .await?
            .ok_or_else(|| anyhow!("failed to create release {INPUTS_TAG}"))?;
        let upload_res = put_verified(gh, &rel, INPUTS_MANIFEST, &tmp, &msha, mlen).await;
        let _ = std::fs::remove_file(&tmp);
        let (_, existed) = upload_res.context("uploading inputs.jsonl manifest")?;
        report.manifest_uploaded = !existed;

        if let Some(repo_dir) = &opts.repo_dir {
            let _ = prepare_clone(
                repo_dir,
                &opts.github_repo,
                opts.clone_url.as_deref(),
                opts.token.as_deref(),
            )?;
            ensure_private_repo(gh, &opts.github_repo).await?;
            let meta_path = repo_dir.join("metadata").join(INPUTS_MANIFEST);
            if std::fs::read(&meta_path).ok().as_deref() != Some(manifest_bytes.as_slice()) {
                if let Some(parent) = meta_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&meta_path, &manifest_bytes)?;
            }
            git(repo_dir, None, &["add", "--", "metadata/inputs.jsonl"])?;
            if !git(repo_dir, None, &["diff", "--cached", "--name-only"])?
                .trim()
                .is_empty()
            {
                verify_clone_origin(repo_dir, &opts.github_repo, opts.clone_url.as_deref())?;
                ensure_private_repo(gh, &opts.github_repo).await?;
                git(repo_dir, None, &["commit", "-m", "data: mirror inputs"])?;
                push_pinned(
                    repo_dir,
                    &opts.github_repo,
                    opts.clone_url.as_deref(),
                    opts.token.as_deref(),
                )?;
                report.committed = true;
            }
        }
    }

    report.github = gh.stats();
    report.elapsed_secs = started.elapsed().as_secs();
    report.message = if opts.dry_run {
        format!(
            "dry run: {} input files ({}), {} would be uploaded, {} already on GitHub",
            report.files,
            human_bytes(report.bytes),
            report.would_upload,
            report.would_adopt
        )
    } else {
        format!(
            "inputs: {} uploaded, {} adopted, {} failed ({} bytes) in {}s",
            report.uploaded,
            report.adopted,
            report.failed,
            report.bytes_uploaded,
            report.elapsed_secs
        )
    };
    Ok(report)
}

/// Downloads and verifies every file listed in `inputs.jsonl` on release
/// `inputs` of the private archive repository into `opts.dest_dir`.
pub async fn fetch_inputs(opts: &FetchInputsOptions) -> Result<FetchInputsReport> {
    let gh = GhCli::new(&opts.gh_bin, &opts.github_repo, opts.token.clone(), 0, 0);
    fetch_inputs_with(opts, &gh).await
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Checks that `dest_dir` itself (or its deepest existing ancestor when it does
/// not exist yet) is not a symlink and is a directory.
fn check_dest_root(dest_dir: &Path) -> Result<()> {
    match std::fs::symlink_metadata(dest_dir) {
        Ok(md) => {
            ensure!(
                !md.file_type().is_symlink(),
                "{}: refusing to write inputs through symlink",
                dest_dir.display()
            );
            ensure!(
                md.file_type().is_dir(),
                "{}: destination is not a directory",
                dest_dir.display()
            );
            return Ok(());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(e).with_context(|| format!("checking destination {}", dest_dir.display()));
        }
    }
    for anc in dest_dir.ancestors().skip(1) {
        if anc.as_os_str().is_empty() {
            break;
        }
        match std::fs::symlink_metadata(anc) {
            Ok(md) => {
                ensure!(
                    !md.file_type().is_symlink(),
                    "{}: refusing to create destination under symlink {}",
                    dest_dir.display(),
                    anc.display()
                );
                ensure!(
                    md.file_type().is_dir(),
                    "{}: parent {} is not a directory",
                    dest_dir.display(),
                    anc.display()
                );
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                return Err(e).with_context(|| format!("checking ancestor {}", anc.display()));
            }
        }
    }
    Ok(())
}

/// Checks every existing component of `dest_dir / rel_path` with
/// `symlink_metadata`, refusing any symlink (live or dangling), non-directory
/// intermediate component, or non-regular destination file. Returns `true` when
/// the final destination already exists as a regular file.
fn check_dest_entry(dest_dir: &Path, rel_path: &Path) -> Result<bool> {
    check_dest_root(dest_dir)?;
    let comps: Vec<_> = rel_path.components().collect();
    let mut cur = dest_dir.to_path_buf();
    for (idx, comp) in comps.iter().enumerate() {
        let is_last = idx + 1 == comps.len();
        cur.push(comp.as_os_str());
        match std::fs::symlink_metadata(&cur) {
            Ok(md) => {
                ensure!(
                    !md.file_type().is_symlink(),
                    "{}: refusing to write through symlink",
                    cur.display()
                );
                if is_last {
                    ensure!(
                        md.file_type().is_file(),
                        "{}: destination exists and is not a regular file",
                        cur.display()
                    );
                    return Ok(true);
                }
                ensure!(
                    md.file_type().is_dir(),
                    "{}: path component is not a directory",
                    cur.display()
                );
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => {
                return Err(e).with_context(|| format!("checking {}", cur.display()));
            }
        }
    }
    Ok(false)
}

/// [`fetch_inputs`] with the GitHub side supplied (tests use `FakeGh`).
#[allow(clippy::too_many_lines)]
pub async fn fetch_inputs_with(
    opts: &FetchInputsOptions,
    gh: &dyn Gh,
) -> Result<FetchInputsReport> {
    ensure_private_repo(gh, &opts.github_repo).await?;
    check_dest_root(&opts.dest_dir)?;

    let rel = gh
        .release_by_tag(INPUTS_TAG)
        .await
        .map_err(gh_err)?
        .with_context(|| {
            format!(
                "release {INPUTS_TAG:?} not found in private archive {}",
                opts.github_repo
            )
        })?;
    let first_assets: HashMap<String, Asset> = gh
        .list_assets(rel.id)
        .await
        .map_err(gh_err)?
        .into_iter()
        .map(|a| (a.name.clone(), a))
        .collect();
    let manifest_asset = first_assets
        .get(INPUTS_MANIFEST)
        .with_context(|| format!("{INPUTS_MANIFEST} not found on release {INPUTS_TAG:?}"))?
        .clone();
    let want_manifest_sha = manifest_asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|h| is_valid_sha256_hex(h))
        .with_context(|| format!("{INPUTS_MANIFEST}: release asset has no valid sha256 digest"))?
        .to_owned();

    tokio::fs::create_dir_all(&opts.dest_dir)
        .await
        .with_context(|| format!("creating {}", opts.dest_dir.display()))?;
    check_dest_root(&opts.dest_dir)?;

    let tmp_manifest = opts.dest_dir.join(format!(
        ".lanka-inputs-manifest-{}-{}.tmp",
        std::process::id(),
        TMP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let dl_res = gh.download_asset(manifest_asset.id, &tmp_manifest).await;
    if let Err(e) = dl_res {
        let _ = tokio::fs::remove_file(&tmp_manifest).await;
        return Err(gh_err(e).context("downloading inputs.jsonl"));
    }
    let p = tmp_manifest.clone();
    let (got_sha, got_len) = tokio::task::spawn_blocking(move || sha_file(&p)).await??;
    if !got_sha.eq_ignore_ascii_case(&want_manifest_sha) || got_len != manifest_asset.size {
        let _ = tokio::fs::remove_file(&tmp_manifest).await;
        bail!(
            "{INPUTS_MANIFEST}: downloaded sha256 {got_sha} / {got_len} bytes, expected {want_manifest_sha} / {} bytes: not adopted",
            manifest_asset.size
        );
    }
    let manifest_text = std::fs::read_to_string(&tmp_manifest)
        .with_context(|| format!("reading {}", tmp_manifest.display()))?;
    let _ = tokio::fs::remove_file(&tmp_manifest).await;

    let mut entries: Vec<InputEntry> = Vec::new();
    for (idx, line) in manifest_text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let entry: InputEntry = serde_json::from_str(trimmed)
            .with_context(|| format!("{INPUTS_MANIFEST} line {}: invalid JSON", idx + 1))?;
        validate_rel_path(&entry.path)?;
        ensure!(
            is_valid_sha256_hex(&entry.sha256),
            "{INPUTS_MANIFEST} line {}: missing or invalid sha256 digest for {:?}",
            idx + 1,
            entry.path
        );
        entries.push(entry);
    }

    let mut release_assets: HashMap<String, HashMap<String, Asset>> = HashMap::new();
    release_assets.insert(INPUTS_TAG.to_owned(), first_assets);

    let mut report = FetchInputsReport {
        repo: opts.github_repo.clone(),
        files: entries.len(),
        ..FetchInputsReport::default()
    };

    for entry in entries {
        let rel_path = validate_rel_path(&entry.path)?;
        let exists = check_dest_entry(&opts.dest_dir, &rel_path)?;
        let dest = opts.dest_dir.join(&rel_path);
        if exists {
            let p = dest.clone();
            let (existing_sha, existing_len) =
                tokio::task::spawn_blocking(move || sha_file(&p)).await??;
            if existing_sha.eq_ignore_ascii_case(&entry.sha256) && existing_len == entry.bytes {
                report.already_present += 1;
                continue;
            }
            bail!(
                "{}: destination file already exists with different content (sha256 {existing_sha} / {existing_len} bytes, manifest expects {} / {} bytes): refusing to overwrite",
                dest.display(),
                entry.sha256,
                entry.bytes
            );
        }
        if !release_assets.contains_key(&entry.release) {
            let r = gh
                .release_by_tag(&entry.release)
                .await
                .map_err(gh_err)?
                .with_context(|| {
                    format!(
                        "release {:?} (for {}) not found in {}",
                        entry.release, entry.path, opts.github_repo
                    )
                })?;
            let list = gh
                .list_assets(r.id)
                .await
                .map_err(gh_err)?
                .into_iter()
                .map(|a| (a.name.clone(), a))
                .collect();
            release_assets.insert(entry.release.clone(), list);
        }
        let asset = release_assets[&entry.release]
            .get(&entry.asset)
            .with_context(|| {
                format!(
                    "asset {:?} (for {}) not found on release {:?}",
                    entry.asset, entry.path, entry.release
                )
            })?;
        let asset_sha = asset
            .digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"))
            .filter(|h| is_valid_sha256_hex(h))
            .with_context(|| {
                format!(
                    "asset {:?} (for {}) on release {:?} has no valid sha256 digest",
                    entry.asset, entry.path, entry.release
                )
            })?;
        ensure!(
            asset_sha.eq_ignore_ascii_case(&entry.sha256) && asset.size == entry.bytes,
            "asset {:?} (for {}) on release {:?} reports sha256 {asset_sha} / {} bytes, manifest expects {} / {} bytes",
            entry.asset,
            entry.path,
            entry.release,
            asset.size,
            entry.sha256,
            entry.bytes
        );
        ensure!(
            !check_dest_entry(&opts.dest_dir, &rel_path)?,
            "{}: destination file appeared before download: refusing to overwrite",
            dest.display()
        );
        download_file_verified(gh, asset.id, &dest, &entry.sha256, entry.bytes).await?;
        report.downloaded += 1;
        report.bytes_downloaded += entry.bytes;
    }

    report.message = format!(
        "fetched {} input files ({} downloaded, {} already present, {})",
        report.files,
        report.downloaded,
        report.already_present,
        human_bytes(report.bytes_downloaded)
    );
    Ok(report)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn validates_relative_input_paths() {
        assert_eq!(
            validate_rel_path("copernicus-dem/tile_1.tif").unwrap(),
            PathBuf::from("copernicus-dem/tile_1.tif")
        );
        assert_eq!(
            validate_rel_path("plain.bin").unwrap(),
            PathBuf::from("plain.bin")
        );
        for bad in [
            "",
            "/etc/passwd",
            "../escape",
            "a/../../escape",
            "a/./b",
            "a//b",
            "a\\b",
        ] {
            assert!(validate_rel_path(bad).is_err(), "{bad:?} must be refused");
        }
    }

    #[test]
    fn input_asset_names_are_safe_and_include_sha_prefix() {
        let sha = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";
        assert_eq!(
            input_asset_name(sha, "copernicus-dem/N07E080.tif"),
            "abcdef012345-copernicus-dem_N07E080.tif"
        );
        assert_eq!(
            input_asset_name(sha, "w1/sub dir/file (1).GPKG"),
            "abcdef012345-w1_sub_dir_file__1.gpkg"
        );
        let long = format!("{}/x.tif", "a".repeat(200));
        assert!(input_asset_name(sha, &long).len() < 110);
    }
}
