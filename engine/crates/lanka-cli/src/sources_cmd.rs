//! `lanka sources mirror | plan | prune-local | prove-extracts | prune-extracts | mirror-inputs | fetch-inputs | mirror-extracts`
//! (ADR 0029, batch 2 T5): dataset source files on GitHub (public and private),
//! hand-placed inputs and extracts.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use lanka_core::db::PoolRole;
use lanka_ingest::Env;
use lanka_ingest::docs::archive::parse_extra;
use lanka_ingest::registry::Registry;
use lanka_ingest::srcarchive::extracts::{self, ProveOptions};
use lanka_ingest::srcarchive::inputs::{self, FetchInputsOptions, MirrorInputsOptions};
use lanka_ingest::srcarchive::mirror::{self, SourcesOptions, Target};
use lanka_ingest::srcarchive::private::validate_private_dir_disjoint;
use lanka_ingest::srcarchive::{DEFAULT_REPO, prune};

use crate::{Global, find_registry, load_profile, pool, print_json, store};

#[derive(Subcommand)]
pub enum SourcesCmd {
    /// What the licence allowlist lets us publish: artifacts and bytes per
    /// licence bucket, allowed and kept local. Reads the database only.
    Plan,
    /// Publish the raw source files of datasets whose licence allows
    /// redistribution to GitHub (ADR 0029): one release per source in
    /// `lanka-data-layer/archive-sources`, one asset per file, verified with
    /// GitHub's own SHA-256 digest before it counts. With `--private`, mirrors
    /// denied-licence artifacts to `LANKA_ARCHIVE_PRIVATE_REPO` instead (only
    /// if GitHub confirms the repository is private). Idempotent and resumable.
    /// Needs an authenticated `gh` (or `LANKA_ARCHIVE_GITHUB_TOKEN`).
    Mirror {
        /// Local clone of the archive repository (default: `LANKA_ARCHIVE_SOURCES_DIR`
        /// for public, `LANKA_ARCHIVE_PRIVATE_DIR` for `--private`).
        #[arg(long)]
        repo_dir: Option<PathBuf>,
        /// Target the private archive repository (`LANKA_ARCHIVE_PRIVATE_REPO`)
        /// for denied-licence artifacts instead of the public repository.
        #[arg(long)]
        private: bool,
        /// Only this source id; repeatable. Default: every matching source.
        #[arg(long)]
        source: Vec<String>,
        /// At most N artifacts.
        #[arg(long)]
        limit: Option<usize>,
        /// Plan and check against GitHub (read-only); upload, record and
        /// commit nothing.
        #[arg(long)]
        dry_run: bool,
        /// Artifacts in flight at once.
        #[arg(long, default_value_t = 2)]
        concurrency: usize,
        /// Pacing of content-creating requests per minute (0 = unpaced).
        #[arg(long, default_value_t = 80)]
        per_minute: u32,
        /// Pacing of content-creating requests per hour (0 = unpaced).
        #[arg(long, default_value_t = 500)]
        per_hour: u32,
        /// GitHub repository, `owner/name` (default: `LANKA_ARCHIVE_SOURCES_REPO`
        /// for public, `LANKA_ARCHIVE_PRIVATE_REPO` for `--private`).
        #[arg(long)]
        github_repo: Option<String>,
        /// The GitHub CLI binary.
        #[arg(long, env = "LANKA_GH_BIN", default_value = "gh")]
        gh_bin: String,
        /// Token for `gh` and `git push` (default: the machine's login).
        #[arg(long, env = "LANKA_ARCHIVE_GITHUB_TOKEN", hide_env_values = true)]
        token: Option<String>,
    },
    /// Upload hand-placed files under `<dir>` to release `inputs` of the
    /// private archive repository with a verified `inputs.jsonl` manifest.
    /// Refuses unless GitHub confirms the repository is private.
    MirrorInputs {
        /// Local directory of hand-placed inputs (e.g. `store/inputs`).
        dir: PathBuf,
        /// Private GitHub repository, `owner/name`.
        #[arg(long, env = "LANKA_ARCHIVE_PRIVATE_REPO")]
        github_repo: String,
        /// Optional local clone of the private repository (commits `metadata/inputs.jsonl`).
        #[arg(long, env = "LANKA_ARCHIVE_PRIVATE_DIR")]
        repo_dir: Option<PathBuf>,
        /// Plan and check against GitHub (read-only); upload nothing.
        #[arg(long)]
        dry_run: bool,
        #[arg(long, default_value_t = 2)]
        concurrency: usize,
        #[arg(long, default_value_t = 80)]
        per_minute: u32,
        #[arg(long, default_value_t = 500)]
        per_hour: u32,
        #[arg(long, env = "LANKA_GH_BIN", default_value = "gh")]
        gh_bin: String,
        #[arg(long, env = "LANKA_ARCHIVE_GITHUB_TOKEN", hide_env_values = true)]
        token: Option<String>,
    },
    /// Download and verify every file listed in `inputs.jsonl` from release
    /// `inputs` of the private archive repository into `<dir>`.
    FetchInputs {
        /// Destination directory (created if missing).
        dir: PathBuf,
        /// Private GitHub repository, `owner/name`.
        #[arg(long, env = "LANKA_ARCHIVE_PRIVATE_REPO")]
        github_repo: String,
        #[arg(long, env = "LANKA_GH_BIN", default_value = "gh")]
        gh_bin: String,
        #[arg(long, env = "LANKA_ARCHIVE_GITHUB_TOKEN", hide_env_values = true)]
        token: Option<String>,
    },
    /// Mirror non-rebuildable extracts (OCR, LLM, manual, approved or corrected)
    /// to release `extracts` in the private archive repository. Refuses unless
    /// GitHub confirms the repository is private.
    MirrorExtracts {
        /// Private GitHub repository, `owner/name`.
        #[arg(long, env = "LANKA_ARCHIVE_PRIVATE_REPO")]
        github_repo: String,
        /// Optional local clone of the private repository (commits `metadata/extracts.jsonl`).
        #[arg(long, env = "LANKA_ARCHIVE_PRIVATE_DIR")]
        repo_dir: Option<PathBuf>,
        #[arg(long)]
        source: Vec<String>,
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long)]
        dry_run: bool,
        #[arg(long, default_value_t = 2)]
        concurrency: usize,
        #[arg(long, default_value_t = 80)]
        per_minute: u32,
        #[arg(long, default_value_t = 500)]
        per_hour: u32,
        #[arg(long, env = "LANKA_GH_BIN", default_value = "gh")]
        gh_bin: String,
        #[arg(long, env = "LANKA_ARCHIVE_GITHUB_TOKEN", hide_env_values = true)]
        token: Option<String>,
    },
    /// Delete the store's copy of source files that GitHub holds, verified:
    /// only blobs whose artifact has `mirror_verified_at` with the matching
    /// SHA-256 and that nothing else references. The read-through restores a
    /// blob when the engine needs it.
    PruneLocal {
        #[arg(long)]
        source: Vec<String>,
        #[arg(long)]
        limit: Option<usize>,
        /// Report what would be deleted; delete nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Rebuild extracts from their artifacts in memory and record the ones
    /// that come out with exactly the recorded SHA-256 (`rebuild_verified_at`).
    /// Only proven extracts can be pruned.
    ProveExtracts {
        #[arg(long)]
        source: Vec<String>,
        #[arg(long)]
        limit: Option<usize>,
        /// List what would be rebuilt; rebuild nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Delete the store's copy of proven extracts (derived, rebuildable). An
    /// extract that cannot be rebuilt bit-identically is never touched.
    PruneExtracts {
        #[arg(long)]
        source: Vec<String>,
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long)]
        dry_run: bool,
    },
}

pub async fn run(g: &Global, cmd: SourcesCmd) -> Result<()> {
    match cmd {
        SourcesCmd::Plan => {
            let pool = pool(g, PoolRole::Api).await?;
            let (rows, excluded) = mirror::load(&pool, &[]).await?;
            print_json(&mirror::plan(&rows, excluded))
        }
        SourcesCmd::Mirror {
            repo_dir,
            private,
            source,
            limit,
            dry_run,
            concurrency,
            per_minute,
            per_hour,
            github_repo,
            gh_bin,
            token,
        } => {
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            let (target, resolved_repo, resolved_dir) = if private {
                let repo = github_repo
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        std::env::var("LANKA_ARCHIVE_PRIVATE_REPO")
                            .ok()
                            .filter(|s| !s.trim().is_empty())
                    })
                    .context(
                        "private mirror requires --github-repo or LANKA_ARCHIVE_PRIVATE_REPO",
                    )?;
                let rdir = repo_dir
                    .or_else(|| {
                        std::env::var("LANKA_ARCHIVE_PRIVATE_DIR")
                            .ok()
                            .filter(|s| !s.trim().is_empty())
                            .map(PathBuf::from)
                    })
                    .unwrap_or_else(|| st.root().join("..").join("archive-private"));
                validate_private_cli_dir(&rdir, Some(st.root()))?;
                (Target::Private, repo, rdir)
            } else {
                let repo = github_repo
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        std::env::var("LANKA_ARCHIVE_SOURCES_REPO")
                            .ok()
                            .filter(|s| !s.trim().is_empty())
                    })
                    .unwrap_or_else(|| DEFAULT_REPO.to_owned());
                let rdir = repo_dir
                    .or_else(|| {
                        std::env::var("LANKA_ARCHIVE_SOURCES_DIR")
                            .ok()
                            .filter(|s| !s.trim().is_empty())
                            .map(PathBuf::from)
                    })
                    .context("public mirror requires --repo-dir or LANKA_ARCHIVE_SOURCES_DIR")?;
                (Target::Public, repo, rdir)
            };
            let mut opts = SourcesOptions::new(resolved_dir);
            opts.target = target;
            opts.sources = source;
            opts.limit = limit;
            opts.dry_run = dry_run;
            opts.concurrency = concurrency;
            opts.per_minute = per_minute;
            opts.per_hour = per_hour;
            opts.github_repo = resolved_repo;
            opts.gh_bin = gh_bin;
            opts.token = token.filter(|t| !t.trim().is_empty());
            let report = mirror::run(&pool, &st, &opts)
                .await
                .context("sources mirror")?;
            println!("{}", report.message);
            print_json(&report)?;
            anyhow::ensure!(report.failed == 0, "{} artifacts failed", report.failed);
            Ok(())
        }
        SourcesCmd::MirrorInputs {
            dir,
            github_repo,
            repo_dir,
            dry_run,
            concurrency,
            per_minute,
            per_hour,
            gh_bin,
            token,
        } => {
            if github_repo.trim().is_empty() {
                bail!("--github-repo (or LANKA_ARCHIVE_PRIVATE_REPO) must not be empty");
            }
            let mut opts = MirrorInputsOptions::new(dir, github_repo.trim());
            opts.repo_dir = repo_dir.filter(|p| !p.as_os_str().is_empty());
            if let Some(rdir) = opts.repo_dir.as_deref() {
                let st_root = find_registry(g.registry.as_deref())
                    .ok()
                    .map(|reg_dir| store(g, &reg_dir).root().to_path_buf());
                validate_private_cli_dir(rdir, st_root.as_deref())?;
            }
            opts.dry_run = dry_run;
            opts.concurrency = concurrency;
            opts.per_minute = per_minute;
            opts.per_hour = per_hour;
            opts.gh_bin = gh_bin;
            opts.token = token.filter(|t| !t.trim().is_empty());
            let report = inputs::mirror_inputs(&opts)
                .await
                .context("sources mirror-inputs")?;
            println!("{}", report.message);
            print_json(&report)?;
            anyhow::ensure!(report.failed == 0, "{} input files failed", report.failed);
            Ok(())
        }
        SourcesCmd::FetchInputs {
            dir,
            github_repo,
            gh_bin,
            token,
        } => {
            if github_repo.trim().is_empty() {
                bail!("--github-repo (or LANKA_ARCHIVE_PRIVATE_REPO) must not be empty");
            }
            let mut opts = FetchInputsOptions::new(dir, github_repo.trim());
            opts.gh_bin = gh_bin;
            opts.token = token.filter(|t| !t.trim().is_empty());
            let report = inputs::fetch_inputs(&opts)
                .await
                .context("sources fetch-inputs")?;
            println!("{}", report.message);
            print_json(&report)?;
            Ok(())
        }
        SourcesCmd::MirrorExtracts {
            github_repo,
            repo_dir,
            source,
            limit,
            dry_run,
            concurrency,
            per_minute,
            per_hour,
            gh_bin,
            token,
        } => {
            if github_repo.trim().is_empty() {
                bail!("--github-repo (or LANKA_ARCHIVE_PRIVATE_REPO) must not be empty");
            }
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            let mut opts = extracts::MirrorOptions::new(github_repo.trim());
            opts.repo_dir = repo_dir.filter(|p| !p.as_os_str().is_empty());
            if let Some(rdir) = opts.repo_dir.as_deref() {
                validate_private_cli_dir(rdir, Some(st.root()))?;
            }
            opts.sources = source;
            opts.limit = limit;
            opts.dry_run = dry_run;
            opts.concurrency = concurrency;
            opts.per_minute = per_minute;
            opts.per_hour = per_hour;
            opts.gh_bin = gh_bin;
            opts.token = token.filter(|t| !t.trim().is_empty());
            let report = extracts::mirror(&pool, &st, &opts)
                .await
                .context("sources mirror-extracts")?;
            println!("{}", report.message);
            print_json(&report)?;
            anyhow::ensure!(report.failed == 0, "{} extracts failed", report.failed);
            Ok(())
        }
        SourcesCmd::PruneLocal {
            source,
            limit,
            dry_run,
        } => {
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            let report = prune::run(
                &pool,
                &st,
                &prune::PruneOptions {
                    dry_run,
                    sources: source,
                    limit,
                    ..prune::PruneOptions::default()
                },
            )
            .await
            .context("sources prune-local")?;
            println!(
                "{}{} blobs, {} freed",
                if dry_run {
                    "dry run: would delete "
                } else {
                    "deleted "
                },
                report.pruned,
                report.freed
            );
            print_json(&report)?;
            anyhow::ensure!(report.errors.is_empty(), "{} errors", report.errors.len());
            Ok(())
        }
        SourcesCmd::ProveExtracts {
            source,
            limit,
            dry_run,
        } => {
            let (pool, reg, profile, st) = env_parts(g).await?;
            let env = Env {
                pool: &pool,
                registry: &reg,
                profile: &profile,
                store: &st,
            };
            let report = extracts::prove(
                &env,
                &ProveOptions {
                    sources: source,
                    limit,
                    dry_run,
                },
            )
            .await?;
            print_json(&report)
        }
        SourcesCmd::PruneExtracts {
            source,
            limit,
            dry_run,
        } => {
            let (pool, reg, profile, st) = env_parts(g).await?;
            let env = Env {
                pool: &pool,
                registry: &reg,
                profile: &profile,
                store: &st,
            };
            let report = extracts::prune(
                &env,
                &extracts::PruneOptions {
                    sources: source,
                    limit,
                    dry_run,
                },
            )
            .await?;
            println!(
                "{}{} extracts, {} freed, {} kept",
                if dry_run {
                    "dry run: would delete "
                } else {
                    "deleted "
                },
                report.pruned,
                report.freed,
                report.kept
            );
            print_json(&report)
        }
    }
}

fn validate_private_cli_dir(private_dir: &Path, store_root: Option<&Path>) -> Result<()> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let mut owned: Vec<(String, PathBuf)> = Vec::new();
    if let Some(p) = var("LANKA_ARCHIVE_SOURCES_DIR") {
        owned.push(("sources".to_owned(), PathBuf::from(p)));
    } else if let Some(root) = store_root {
        owned.push((
            "sources".to_owned(),
            root.join("..").join("archive-sources"),
        ));
    }
    if let Some(p) = var("LANKA_ARCHIVE_DIR") {
        owned.push(("gazettes".to_owned(), PathBuf::from(p)));
    } else if let Some(root) = store_root {
        owned.push((
            "gazettes".to_owned(),
            root.join("..").join("archive-gazettes"),
        ));
    }
    if let Some(extra) = var("LANKA_ARCHIVE_EXTRA") {
        let parent = var("LANKA_ARCHIVE_EXTRA_DIR")
            .map(PathBuf::from)
            .or_else(|| store_root.map(|r| r.join("..")));
        if let Some(parent) = parent {
            for (col, _, dir) in parse_extra(&extra, &parent) {
                owned.push((col, dir));
            }
        }
    }
    let refs: Vec<(&str, &Path)> = owned
        .iter()
        .map(|(l, p)| (l.as_str(), p.as_path()))
        .collect();
    validate_private_dir_disjoint(private_dir, &refs)
}

async fn env_parts(
    g: &Global,
) -> Result<(
    sqlx::PgPool,
    Registry,
    lanka_core::Profile,
    lanka_store::FsStore,
)> {
    let dir = find_registry(g.registry.as_deref())?;
    let reg = Registry::load(&dir)?;
    let profile = load_profile(g, &dir)?;
    let pool = pool(g, PoolRole::Ingest).await?;
    let st = store(g, &dir);
    Ok((pool, reg, profile, st))
}
