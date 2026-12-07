//! `lanka sources mirror | plan | prune-local | prove-extracts | prune-extracts`
//! (ADR 0029): dataset source files on GitHub, and extracts rebuilt on demand.

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Subcommand;
use lanka_core::db::PoolRole;
use lanka_ingest::Env;
use lanka_ingest::registry::Registry;
use lanka_ingest::srcarchive::extracts::{self, ProveOptions};
use lanka_ingest::srcarchive::mirror::{self, SourcesOptions};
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
    /// GitHub's own SHA-256 digest before it counts. Idempotent and resumable.
    /// Needs an authenticated `gh` (or `LANKA_ARCHIVE_GITHUB_TOKEN`).
    Mirror {
        /// Local clone of the archive-sources repository (cloned when missing).
        #[arg(long, env = "LANKA_ARCHIVE_SOURCES_DIR")]
        repo_dir: PathBuf,
        /// Only this source id; repeatable. Default: every allowed source.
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
        /// GitHub repository, `owner/name`.
        #[arg(long, env = "LANKA_ARCHIVE_SOURCES_REPO", default_value = DEFAULT_REPO)]
        github_repo: String,
        /// The GitHub CLI binary.
        #[arg(long, env = "LANKA_GH_BIN", default_value = "gh")]
        gh_bin: String,
        /// Token for `gh` and `git push` (default: the machine's login).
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
            let mut opts = SourcesOptions::new(repo_dir);
            opts.sources = source;
            opts.limit = limit;
            opts.dry_run = dry_run;
            opts.concurrency = concurrency;
            opts.per_minute = per_minute;
            opts.per_hour = per_hour;
            opts.github_repo = github_repo;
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
