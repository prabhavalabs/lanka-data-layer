//! `lanka docs harvest | status | search` (13 §1): the documents archive.

use anyhow::{Context, Result};
use chrono::NaiveDate;
use clap::{Subcommand, ValueEnum};
use lanka_core::db::PoolRole;
use lanka_ingest::docs::harvest::{self, Mode, Options};
use lanka_ingest::docs::mirror::{self, MirrorOptions};
use lanka_ingest::docs::prune::{self, PruneOptions};

use crate::{Global, find_registry, pool, print_json, store};

#[derive(Clone, Copy, ValueEnum)]
pub enum ModeArg {
    Incremental,
    Sweep,
    Files,
    Text,
    Gaps,
}

impl From<ModeArg> for Mode {
    fn from(m: ModeArg) -> Self {
        match m {
            ModeArg::Incremental => Self::Incremental,
            ModeArg::Sweep => Self::Sweep,
            ModeArg::Files => Self::Files,
            ModeArg::Text => Self::Text,
            ModeArg::Gaps => Self::Gaps,
        }
    }
}

#[derive(Subcommand)]
pub enum DocsCmd {
    /// List a collection from the publisher's site and archive its files.
    /// `incremental` walks from the newest page until nothing is new;
    /// `sweep` walks every page and withdraws what is no longer listed;
    /// `files` downloads pending and failed files; `text` reads the text of
    /// archived files that have none yet.
    Harvest {
        /// Collection id, e.g. `lk-gazette-extraordinary`.
        collection: String,
        #[arg(long, value_enum, default_value = "incremental")]
        mode: ModeArg,
        /// Stop after N documents (listing) or N files (files, text, tail).
        #[arg(long)]
        limit: Option<usize>,
        /// Ignore documents issued before this date (YYYY-MM-DD).
        #[arg(long)]
        since: Option<NaiveDate>,
        /// Walk at most N listing pages.
        #[arg(long)]
        max_pages: Option<u32>,
        /// After a listing, do not download files (run `--mode files` later).
        #[arg(long)]
        skip_files: bool,
        /// Restrict the files tail to documents issued in this month
        /// (YYYY-MM), so a month can be completed on demand.
        #[arg(long, value_name = "YYYY-MM")]
        month: Option<String>,
    },
    /// Publish the PDFs to GitHub, one release asset each (13 §1.4, ADR 0028):
    /// releases `gazettes-YYYY-MM-<lang>`, the text and manifest of the month in
    /// `text-YYYY-MM`, and the metadata, README and the weekly verify workflow
    /// committed to the archive repository after every month. Idempotent and
    /// resumable: a file counts as mirrored only after GitHub's own SHA-256
    /// digest and size matched ours; an asset that is already there with the
    /// right digest is recorded, a wrong one is replaced. Needs an
    /// authenticated `gh` (or `LANKA_ARCHIVE_GITHUB_TOKEN`).
    Mirror {
        /// Collection id (default `lk-gazette-extraordinary`).
        #[arg(default_value = "lk-gazette-extraordinary")]
        collection: String,
        /// Local clone of the archive repository (cloned when missing).
        #[arg(long, env = "LANKA_ARCHIVE_DIR")]
        repo_dir: std::path::PathBuf,
        /// Mirror this month (YYYY-MM); repeatable. Default: every month with
        /// files not yet on GitHub, oldest first.
        #[arg(long, value_name = "YYYY-MM")]
        month: Vec<String>,
        /// Stop after N files.
        #[arg(long)]
        limit: Option<usize>,
        /// Plan and check against GitHub (read-only); upload, record and
        /// commit nothing.
        #[arg(long)]
        dry_run: bool,
        /// Files in flight at once.
        #[arg(long, default_value_t = 3)]
        concurrency: usize,
        /// Pacing of content-creating requests per minute (0 = unpaced).
        #[arg(long, default_value_t = 80)]
        per_minute: u32,
        /// Pacing of content-creating requests per hour (0 = unpaced).
        #[arg(long, default_value_t = 500)]
        per_hour: u32,
        /// Keep the old tar release of a month after migrating it.
        #[arg(long)]
        keep_legacy: bool,
        /// GitHub repository, `owner/name`.
        #[arg(long, env = "LANKA_ARCHIVE_REPO", default_value = mirror::DEFAULT_REPO)]
        github_repo: String,
        /// The GitHub CLI binary.
        #[arg(long, env = "LANKA_GH_BIN", default_value = "gh")]
        gh_bin: String,
        /// Token for `gh` and `git push` (default: the machine's login).
        #[arg(long, env = "LANKA_ARCHIVE_GITHUB_TOKEN", hide_env_values = true)]
        token: Option<String>,
        /// Directory for the temporary text and manifest files.
        #[arg(long)]
        work_dir: Option<std::path::PathBuf>,
    },
    /// Delete the store's copy of PDFs that GitHub holds, verified: only blobs
    /// whose every row has `mirror_verified_at` set with the matching SHA-256,
    /// and that nothing else references. Frees disk; the API then redirects to
    /// GitHub and the read-through fetches a blob back when the engine needs it.
    PruneLocal {
        /// Collection id (default `lk-gazette-extraordinary`).
        #[arg(default_value = "lk-gazette-extraordinary")]
        collection: String,
        /// Only these months (YYYY-MM); repeatable.
        #[arg(long, value_name = "YYYY-MM")]
        month: Vec<String>,
        /// At most N blobs.
        #[arg(long)]
        limit: Option<usize>,
        /// Report what would be deleted and the bytes freed; delete nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Counts by file and text status, the last harvests, withdrawn documents.
    Status {
        /// Collection id (default: every collection).
        collection: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Full-text search over the archived text (a quick check).
    Search {
        query: String,
        #[arg(long, default_value_t = 10)]
        limit: i64,
    },
}

pub async fn run(g: &Global, cmd: DocsCmd) -> Result<()> {
    match cmd {
        DocsCmd::Harvest {
            collection,
            mode,
            limit,
            since,
            max_pages,
            skip_files,
            month,
        } => {
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            let report = harvest::run(
                &pool,
                &st,
                &collection,
                &Options {
                    mode: Some(mode.into()),
                    limit,
                    since,
                    max_pages,
                    skip_files,
                    month,
                },
            )
            .await
            .with_context(|| format!("docs harvest {collection}"))?;
            print_json(&report)
        }
        DocsCmd::Mirror {
            collection,
            repo_dir,
            month,
            limit,
            dry_run,
            concurrency,
            per_minute,
            per_hour,
            keep_legacy,
            github_repo,
            gh_bin,
            token,
            work_dir,
        } => {
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            let mut opts = MirrorOptions::new(repo_dir);
            opts.months = month;
            opts.dry_run = dry_run;
            opts.limit = limit;
            opts.concurrency = concurrency;
            opts.per_minute = per_minute;
            opts.per_hour = per_hour;
            opts.retire_legacy = !keep_legacy;
            opts.github_repo = github_repo;
            opts.gh_bin = gh_bin;
            opts.token = token.filter(|t| !t.trim().is_empty());
            opts.work_dir = work_dir;
            let report = mirror::run(&pool, &st, &collection, &opts)
                .await
                .with_context(|| format!("docs mirror {collection}"))?;
            println!("{}", report.message);
            print_json(&report)?;
            anyhow::ensure!(report.failed == 0, "{} files failed", report.failed);
            Ok(())
        }
        DocsCmd::PruneLocal {
            collection,
            month,
            limit,
            dry_run,
        } => {
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            let report = prune::run(
                &pool,
                &st,
                &collection,
                &PruneOptions {
                    dry_run,
                    months: month,
                    limit,
                },
            )
            .await
            .with_context(|| format!("docs prune-local {collection}"))?;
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
        DocsCmd::Status { collection, json } => {
            let pool = pool(g, PoolRole::Api).await?;
            let ids = match collection {
                Some(c) => vec![c],
                None => harvest::collections(&pool).await?,
            };
            let mut all = Vec::new();
            for id in &ids {
                all.push(harvest::status(&pool, id).await?);
            }
            if json {
                return print_json(&all);
            }
            for s in &all {
                print_status(s);
            }
            Ok(())
        }
        DocsCmd::Search { query, limit } => {
            let pool = pool(g, PoolRole::Api).await?;
            let hits = harvest::search(&pool, &query, limit).await?;
            if hits.is_empty() {
                println!("no match");
            }
            for h in hits {
                println!(
                    "{:<18} {}  {}  {:.4}  {}",
                    h.doc_id,
                    h.lang,
                    h.issued_on,
                    h.rank,
                    h.title.as_deref().unwrap_or("")
                );
            }
            Ok(())
        }
    }
}

fn fmt_counts(v: &[(String, i64)]) -> String {
    if v.is_empty() {
        return "-".to_owned();
    }
    v.iter()
        .map(|(k, n)| format!("{k}={n}"))
        .collect::<Vec<_>>()
        .join("  ")
}

fn print_status(s: &harvest::Status) {
    println!("{}", s.collection);
    println!(
        "  documents  {}  (withdrawn {}, issued {} .. {})",
        s.documents,
        s.withdrawn,
        s.oldest.map_or("-".to_owned(), |d| d.to_string()),
        s.newest.map_or("-".to_owned(), |d| d.to_string()),
    );
    println!("  files      {}", fmt_counts(&s.files_by_status));
    println!(
        "  text       {}  (searchable {})",
        fmt_counts(&s.text_by_status),
        s.searchable
    );
    println!("  harvests (newest first)");
    for h in &s.harvests {
        println!(
            "    #{:<4} {:<11} {}  {}  listed {} new {} changed {} withdrawn {} files ok {} failed {}{}",
            h.id,
            h.mode,
            h.started_at.format("%Y-%m-%d %H:%M"),
            h.finished_at
                .map_or("running/aborted".to_owned(), |f| format!(
                    "{}s",
                    (f - h.started_at).num_seconds()
                )),
            h.listed,
            h.new,
            h.changed,
            h.withdrawn,
            h.files_ok,
            h.files_failed,
            h.error
                .as_deref()
                .map(|e| format!("  ERROR {e}"))
                .unwrap_or_default()
        );
    }
}
