//! `lanka docs harvest | excerpts | status | search` (13 §1): the documents archive.

use anyhow::{Context, Result};
use chrono::NaiveDate;
use clap::{Subcommand, ValueEnum};
use lanka_core::db::PoolRole;
use lanka_ingest::docs::duplicates;
use lanka_ingest::docs::excerpts;
use lanka_ingest::docs::harvest::{self, Mode, Options};
use lanka_ingest::docs::legacy_scan;
use lanka_ingest::docs::mirror::{self, MirrorOptions};
use lanka_ingest::docs::prune::{self, PruneOptions};
use lanka_ingest::docs::textmirror;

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
        /// With `--mode text`: read the files marked `too_large` again (after
        /// raising `LANKA_EXTRACTD_MAX_INPUT_MB` of the tools container).
        #[arg(long)]
        retry_too_large: bool,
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
        /// Also delete the extracted text blobs that are verified in a month's
        /// tarball on GitHub (ADR 0029).
        #[arg(long)]
        text: bool,
        /// Leave the PDFs alone (with `--text`: prune text only).
        #[arg(long)]
        no_pdf: bool,
    },
    /// Recognise the `text-YYYY-MM` releases already on GitHub: build each
    /// month's text tarball and manifest from our blobs and compare them with
    /// the assets GitHub holds. A match marks every file's text verified
    /// (`--record`); `--upload` publishes a month that does not match, after
    /// uploading the month's title-only text to the private archive
    /// (`LANKA_ARCHIVE_PRIVATE_REPO`; without one that text is held in the
    /// store). Does not touch git. Without `--record` and `--upload` it only
    /// reports.
    TextVerify {
        /// Collection id (default `lk-gazette-extraordinary`).
        #[arg(default_value = "lk-gazette-extraordinary")]
        collection: String,
        /// Only this month (YYYY-MM); repeatable. Default: every month with text.
        #[arg(long, value_name = "YYYY-MM")]
        month: Vec<String>,
        /// Mark the files verified when the release matches.
        #[arg(long)]
        record: bool,
        /// Publish (replace) the text assets of a month that does not match.
        #[arg(long)]
        upload: bool,
        /// Read-only: create, upload and record nothing.
        #[arg(long)]
        dry_run: bool,
        /// GitHub repository, `owner/name`.
        #[arg(long, env = "LANKA_ARCHIVE_REPO", default_value = mirror::DEFAULT_REPO)]
        github_repo: String,
        /// The private archive for the title-only text, `owner/name` (must be
        /// private on GitHub).
        #[arg(long, env = "LANKA_ARCHIVE_PRIVATE_REPO")]
        private_repo: Option<String>,
        /// The GitHub CLI binary.
        #[arg(long, env = "LANKA_GH_BIN", default_value = "gh")]
        gh_bin: String,
        /// Token for `gh` (default: the machine's login).
        #[arg(long, env = "LANKA_ARCHIVE_GITHUB_TOKEN", hide_env_values = true)]
        token: Option<String>,
        /// Directory for the temporary tarball.
        #[arg(long)]
        work_dir: Option<std::path::PathBuf>,
    },
    /// Split the gazette text (PDPA safeguard, migration 0031): the text of the
    /// title-only kinds (land, designation lists, the weekly sections other
    /// than General and Provincial Councils, and every gazette not yet
    /// classified) leaves the public `text-YYYY-MM` tarballs of the gazette
    /// archive for the private archive (`LANKA_ARCHIVE_PRIVATE_REPO`).
    /// Exactly one of `--stage`, `--promote` or `--check`. Works from GitHub,
    /// not the store.
    ///
    /// `--stage`: per month, download the verified public tarball, upload and
    /// verify the private tarball, then the new public tarball and manifest
    /// as `text-M.next.tar.gz` and `manifest-M.next.jsonl`; record both only
    /// when every upload is verified. Deletes nothing.
    ///
    /// `--promote` (IRREVERSIBLE): only when every title-only text row is
    /// verified in a private tarball whose GitHub digest matches; deletes the
    /// old public tarball and manifest of each staged month, renames the
    /// `.next` assets to the stable names and records them; then, with
    /// `--repo-dir`, refreshes `months/<M>.json` in the archive repository
    /// (a `docs mirror` of the promoted months). Run it with `--dry-run` first.
    ///
    /// `--check`: exits 0 only when no recorded public tarball holds a
    /// title-only text, every title-only text is verified in a private
    /// tarball, every month is promoted and the digests on GitHub match.
    #[command(group(clap::ArgGroup::new("step").required(true).args(["stage", "promote", "check"])))]
    TextSplit {
        /// Collection id (default `lk-gazette-extraordinary`).
        #[arg(default_value = "lk-gazette-extraordinary")]
        collection: String,
        #[arg(long)]
        stage: bool,
        #[arg(long)]
        promote: bool,
        #[arg(long)]
        check: bool,
        /// Only this month (YYYY-MM); repeatable. Default: every month.
        #[arg(long, value_name = "YYYY-MM")]
        month: Vec<String>,
        /// Report only. `--stage --dry-run` reads only the database;
        /// `--promote --dry-run` runs the preflight and lists what it would
        /// delete and rename.
        #[arg(long)]
        dry_run: bool,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
        /// `--check` without GitHub: the database only.
        #[arg(long)]
        no_github: bool,
        /// The public gazette archive, `owner/name`.
        #[arg(long, env = "LANKA_ARCHIVE_REPO", default_value = mirror::DEFAULT_REPO)]
        github_repo: String,
        /// The private archive, `owner/name` (must be private on GitHub).
        #[arg(long, env = "LANKA_ARCHIVE_PRIVATE_REPO")]
        private_repo: Option<String>,
        /// Local clone of the public archive repository: with `--promote`, the
        /// promoted months' `months/<M>.json` are refreshed and pushed.
        #[arg(long, env = "LANKA_ARCHIVE_DIR")]
        repo_dir: Option<std::path::PathBuf>,
        /// The GitHub CLI binary.
        #[arg(long, env = "LANKA_GH_BIN", default_value = "gh")]
        gh_bin: String,
        /// Token for `gh` (default: the machine's login).
        #[arg(long, env = "LANKA_ARCHIVE_GITHUB_TOKEN", hide_env_values = true)]
        token: Option<String>,
        /// Directory for the temporary tarballs.
        #[arg(long)]
        work_dir: Option<std::path::PathBuf>,
    },
    /// Move the PDFs of the restricted kinds (designation and freezing-order
    /// lists) out of the public gazette archive (PDPA safeguard, 13 §1.5).
    /// The daily mirror already sends new ones to the private archive only.
    ///
    /// `--stage`: copy every restricted PDF still verified in the public
    /// archive to the private archive (release `gazettes-restricted-YYYY`),
    /// verified against GitHub's digest; write the deletion plan
    /// `restricted-public-assets-YYYYMMDD.jsonl` to the private release
    /// `restricted-plans`; only then re-point the rows to the private copies.
    /// Deletes nothing. `--stage --dry-run` reads only the database.
    ///
    /// `--delete-public --plan <asset>` (IRREVERSIBLE): delete exactly the
    /// public assets the plan lists, each only when its gazette is of a
    /// restricted kind, no row points at it, its private copy is verified on
    /// GitHub and its digest is still the planned one. Run it with
    /// `--dry-run` first. Exits non-zero when any line is refused.
    #[command(group(clap::ArgGroup::new("step").required(true).args(["stage", "delete_public"])))]
    Restrict {
        /// Collection id (default `lk-gazette-extraordinary`).
        #[arg(default_value = "lk-gazette-extraordinary")]
        collection: String,
        #[arg(long)]
        stage: bool,
        #[arg(long, requires = "plan")]
        delete_public: bool,
        /// The deletion plan's asset name (`--delete-public`).
        #[arg(long, value_name = "ASSET")]
        plan: Option<String>,
        /// `--stage`: report from the database only. `--delete-public`:
        /// check every line against GitHub, delete nothing.
        #[arg(long)]
        dry_run: bool,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
        /// The public gazette archive, `owner/name`.
        #[arg(long, env = "LANKA_ARCHIVE_REPO", default_value = mirror::DEFAULT_REPO)]
        github_repo: String,
        /// The private archive, `owner/name` (must be private on GitHub).
        #[arg(long, env = "LANKA_ARCHIVE_PRIVATE_REPO")]
        private_repo: Option<String>,
        /// The GitHub CLI binary.
        #[arg(long, env = "LANKA_GH_BIN", default_value = "gh")]
        gh_bin: String,
        /// Token for `gh` (default: the machine's login).
        #[arg(long, env = "LANKA_ARCHIVE_GITHUB_TOKEN", hide_env_values = true)]
        token: Option<String>,
        /// Directory for downloads and the plan file.
        #[arg(long)]
        work_dir: Option<std::path::PathBuf>,
    },
    /// Compute the search excerpts (about the first 1,500 cleaned characters
    /// of each file's text) and the kind of every gazette from the title, by
    /// the rules of `registry/docs/kinds.yaml` (13 §1.5). Reads the text
    /// through the read-through, so it works while the text is still on the
    /// server and after it moved to GitHub. Idempotent: only what is missing
    /// is computed. The private-data kinds (land acquisition, land title
    /// settlement, designation lists) get no excerpt and are never searched by
    /// body text. Run it before `prune-local --text`.
    Excerpts {
        /// Collection id (default `lk-gazette-extraordinary`).
        #[arg(default_value = "lk-gazette-extraordinary")]
        collection: String,
        /// Recompute every gazette and file (after the rules changed).
        #[arg(long)]
        all: bool,
        /// At most N gazettes.
        #[arg(long)]
        limit: Option<usize>,
        /// Compute and report; write nothing.
        #[arg(long)]
        dry_run: bool,
        /// Gazettes in flight at once.
        #[arg(long, default_value_t = 6)]
        concurrency: usize,
    },
    /// Dry-run report of the legacy-font conversion of the Sinhala and Tamil
    /// text (FM Abhaya, Bamini): per encoding, how many files there are and
    /// how many read as their own script (the 20% excerpt threshold) before
    /// and after conversion, the glyph codes the converter did not know, and
    /// a few converted sentences to read. Writes nothing; reads only the
    /// gazettes that are searchable by body text.
    LegacyScan {
        /// Collection id (default `lk-gazette-extraordinary`).
        #[arg(default_value = "lk-gazette-extraordinary")]
        collection: String,
        /// Only `si` or only `ta` (default both).
        #[arg(long, value_parser = ["si", "ta"])]
        lang: Option<String>,
        /// At most N files (a stable pseudo-random sample).
        #[arg(long)]
        limit: Option<usize>,
        /// Converted sentences to print per language.
        #[arg(long, default_value_t = 5)]
        samples: usize,
        /// Files in flight at once.
        #[arg(long, default_value_t = 6)]
        concurrency: usize,
    },
    /// Print the extracted text of one file (through the read-through: a text
    /// blob that is not in the store is read back from GitHub, verified).
    Text {
        doc_id: String,
        #[arg(long, default_value = "en")]
        lang: String,
        /// Print only the first N characters.
        #[arg(long, default_value_t = 2000)]
        head: usize,
    },
    /// Counts by file and text status, the last harvests, withdrawn documents.
    Status {
        /// Collection id (default: every collection).
        collection: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Gazettes whose archived PDF is byte-identical to another gazette's
    /// (same SHA-256): the upstream published one file twice, or under a wrong
    /// number or year. Read-only; nothing is changed or deleted.
    Duplicates {
        /// Collection id (default `lk-gazette-extraordinary`).
        #[arg(default_value = "lk-gazette-extraordinary")]
        collection: String,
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
            retry_too_large,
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
                    retry_too_large,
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
        DocsCmd::TextVerify {
            collection,
            month,
            record,
            upload,
            dry_run,
            github_repo,
            private_repo,
            gh_bin,
            token,
            work_dir,
        } => {
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            let token = token.filter(|t| !t.trim().is_empty());
            let gh =
                lanka_ingest::docs::gh::GhCli::new(&gh_bin, &github_repo, token.clone(), 80, 500);
            let private_repo = private_repo
                .map(|r| r.trim().to_owned())
                .filter(|r| !r.is_empty());
            let private_gh = private_repo
                .as_deref()
                .map(|r| lanka_ingest::docs::gh::GhCli::new(&gh_bin, r, token.clone(), 80, 500));
            let private = match (&private_repo, &private_gh) {
                (Some(repo), Some(pgh)) => Some(textmirror::PrivateTarget {
                    gh: pgh as &dyn lanka_ingest::docs::gh::Gh,
                    repo: repo.as_str(),
                }),
                _ => None,
            };
            let work = work_dir
                .unwrap_or_else(std::env::temp_dir)
                .join(format!("lanka-text-verify-{}", std::process::id()));
            std::fs::create_dir_all(&work)?;
            let res = textmirror::check_months_with_private(
                &pool,
                &st,
                &gh,
                &github_repo,
                private,
                &textmirror::CheckOptions {
                    collection,
                    months: month,
                    work: work.clone(),
                    record_rows: record,
                    upload,
                    dry_run,
                },
            )
            .await;
            let _ = std::fs::remove_dir_all(&work);
            print_json(&res?)
        }
        DocsCmd::Restrict {
            collection,
            stage,
            delete_public,
            plan,
            dry_run,
            json,
            github_repo,
            private_repo,
            gh_bin,
            token,
            work_dir,
        } => {
            debug_assert!(stage != delete_public);
            restrict(
                g,
                RestrictArgs {
                    collection,
                    stage,
                    plan,
                    dry_run,
                    json,
                    github_repo,
                    private_repo,
                    gh_bin,
                    token,
                    work_dir,
                },
            )
            .await
        }
        DocsCmd::TextSplit {
            collection,
            stage,
            promote,
            check,
            month,
            dry_run,
            json,
            no_github,
            github_repo,
            private_repo,
            repo_dir,
            gh_bin,
            token,
            work_dir,
        } => {
            let step = if stage {
                TextSplitStep::Stage
            } else if promote {
                TextSplitStep::Promote
            } else {
                debug_assert!(check);
                TextSplitStep::Check
            };
            text_split(
                g,
                step,
                TextSplitArgs {
                    collection,
                    month,
                    dry_run,
                    json,
                    no_github,
                    github_repo,
                    private_repo,
                    repo_dir,
                    gh_bin,
                    token,
                    work_dir,
                },
            )
            .await
        }
        DocsCmd::PruneLocal {
            collection,
            month,
            limit,
            dry_run,
            text,
            no_pdf,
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
                    text,
                    skip_pdf: no_pdf,
                    ..PruneOptions::default()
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
        DocsCmd::Excerpts {
            collection,
            all,
            limit,
            dry_run,
            concurrency,
        } => {
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            let rules = excerpts::KindRules::load(&dir)?;
            let report = excerpts::run(
                &pool,
                &st,
                &rules,
                &collection,
                &excerpts::Options {
                    all,
                    limit,
                    dry_run,
                    concurrency,
                },
            )
            .await
            .with_context(|| format!("docs excerpts {collection}"))?;
            print_json(&report)?;
            anyhow::ensure!(report.failed == 0, "{} gazettes failed", report.failed);
            Ok(())
        }
        DocsCmd::LegacyScan {
            collection,
            lang,
            limit,
            samples,
            concurrency,
        } => {
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            let report = legacy_scan::run(
                &pool,
                &st,
                &collection,
                &legacy_scan::Options {
                    lang,
                    limit,
                    concurrency,
                    samples,
                },
            )
            .await
            .with_context(|| format!("docs legacy-scan {collection}"))?;
            print_json(&report)?;
            anyhow::ensure!(report.failed == 0, "{} files failed", report.failed);
            Ok(())
        }
        DocsCmd::Text { doc_id, lang, head } => {
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            let sha: Option<String> = sqlx::query_scalar(
                "SELECT text_sha256 FROM docs.files WHERE doc_id = $1 AND lang = $2",
            )
            .bind(&doc_id)
            .bind(&lang)
            .fetch_optional(&pool)
            .await?
            .flatten();
            let sha = sha.with_context(|| format!("{doc_id} {lang} has no extracted text"))?;
            let bytes = textmirror::text_bytes(&pool, &st, &sha).await?;
            let text = String::from_utf8_lossy(&bytes);
            eprintln!("text {sha}: {} bytes", bytes.len());
            println!("{}", text.chars().take(head).collect::<String>());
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
        DocsCmd::Duplicates { collection, json } => {
            let pool = pool(g, PoolRole::Api).await?;
            let groups = duplicates::find(&pool, &collection).await?;
            if json {
                return print_json(&groups);
            }
            if groups.is_empty() {
                println!("no file is shared by two gazettes");
            }
            for grp in &groups {
                println!(
                    "{}  {} bytes  {} gazettes",
                    &grp.sha256[..12.min(grp.sha256.len())],
                    grp.bytes,
                    grp.documents
                );
                for m in &grp.members {
                    println!(
                        "    {:<14} {}  {}  {}",
                        m.doc_id,
                        m.lang,
                        m.issued_on,
                        m.title.as_deref().unwrap_or("")
                    );
                }
            }
            if !groups.is_empty() {
                println!("{} shared files", groups.len());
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

struct RestrictArgs {
    collection: String,
    stage: bool,
    plan: Option<String>,
    dry_run: bool,
    json: bool,
    github_repo: String,
    private_repo: Option<String>,
    gh_bin: String,
    token: Option<String>,
    work_dir: Option<std::path::PathBuf>,
}

async fn restrict(g: &Global, a: RestrictArgs) -> Result<()> {
    use lanka_ingest::docs::gh::GhCli;
    use lanka_ingest::docs::restrict::{self, RestrictOptions};

    let private_repo = a
        .private_repo
        .map(|r| r.trim().to_owned())
        .filter(|r| !r.is_empty())
        .context(
            "the private archive is not configured (--private-repo or LANKA_ARCHIVE_PRIVATE_REPO)",
        )?;
    let dir = find_registry(g.registry.as_deref())?;
    let st = store(g, &dir);
    let pool = pool(g, PoolRole::Ingest).await?;
    let token = a.token.filter(|t| !t.trim().is_empty());
    let public_gh = GhCli::new(&a.gh_bin, &a.github_repo, token.clone(), 80, 500);
    let private_gh = GhCli::new(&a.gh_bin, &private_repo, token, 80, 500);
    let o = RestrictOptions {
        collection: a.collection,
        public_repo: a.github_repo,
        private_repo,
        work: a
            .work_dir
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("lanka-restrict-{}", std::process::id())),
        dry_run: a.dry_run,
    };
    if a.stage {
        let rep = restrict::stage(&pool, &st, &public_gh, &private_gh, &o).await;
        let _ = std::fs::remove_dir_all(&o.work);
        let rep = rep?;
        if a.json {
            print_json(&rep)?;
        } else {
            println!("restrict --stage: {}", rep.message);
            for f in &rep.failures {
                println!(
                    "  {} {} ({}) failed: {}",
                    f.doc_id, f.lang, f.public_tag, f.error
                );
            }
        }
        anyhow::ensure!(rep.failed == 0, "{} files failed", rep.failed);
        return Ok(());
    }
    let plan = a.plan.context("--delete-public needs --plan <asset>")?;
    let rep = restrict::delete_public(&pool, &public_gh, &private_gh, &plan, &o).await;
    let _ = std::fs::remove_dir_all(&o.work);
    let rep = rep?;
    if a.json {
        print_json(&rep)?;
    } else {
        println!("restrict --delete-public: {}", rep.message);
        for r in &rep.refusals {
            println!("  refused {r}");
        }
    }
    anyhow::ensure!(rep.refused == 0, "{} lines refused", rep.refused);
    Ok(())
}

enum TextSplitStep {
    Stage,
    Promote,
    Check,
}

struct TextSplitArgs {
    collection: String,
    month: Vec<String>,
    dry_run: bool,
    json: bool,
    no_github: bool,
    github_repo: String,
    private_repo: Option<String>,
    repo_dir: Option<std::path::PathBuf>,
    gh_bin: String,
    token: Option<String>,
    work_dir: Option<std::path::PathBuf>,
}

async fn text_split(g: &Global, step: TextSplitStep, a: TextSplitArgs) -> Result<()> {
    use lanka_ingest::docs::gh::GhCli;
    use lanka_ingest::docs::textmirror::PrivateTarget;
    use lanka_ingest::docs::textsplit::{self, CheckScope, SplitOptions};

    let dir = find_registry(g.registry.as_deref())?;
    let st = store(g, &dir);
    let pool = pool(g, PoolRole::Ingest).await?;
    let token = a.token.filter(|t| !t.trim().is_empty());
    let private_repo = a
        .private_repo
        .map(|r| r.trim().to_owned())
        .filter(|r| !r.is_empty());
    let public_gh = GhCli::new(&a.gh_bin, &a.github_repo, token.clone(), 80, 500);
    let private_gh = private_repo
        .as_deref()
        .map(|r| GhCli::new(&a.gh_bin, r, token.clone(), 80, 500));
    let private = match (&private_repo, &private_gh) {
        (Some(repo), Some(gh)) => Some(PrivateTarget {
            gh: gh as &dyn lanka_ingest::docs::gh::Gh,
            repo: repo.as_str(),
        }),
        _ => None,
    };
    let work = a
        .work_dir
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("lanka-text-split-{}", std::process::id()));
    let o = SplitOptions {
        collection: a.collection.clone(),
        months: a.month,
        work: work.clone(),
        dry_run: a.dry_run,
    };
    let out = match step {
        TextSplitStep::Stage => {
            let rep = textsplit::stage(&pool, &st, &public_gh, &a.github_repo, private, &o).await;
            let _ = std::fs::remove_dir_all(&work);
            let rep = rep?;
            if a.json {
                print_json(&rep)?;
            } else {
                let t = &rep.totals;
                println!(
                    "text-split --stage{}: {} months; to stage {}, staged {}, already staged {}, clean {}, \
                     without public archive {}, failed {}; {} title-only text files to the private \
                     archive, {} stay public",
                    if rep.dry_run { " (dry run)" } else { "" },
                    t.months,
                    t.months_to_stage,
                    t.months_staged,
                    t.months_already_staged,
                    t.months_clean,
                    t.months_without_public_archive,
                    t.months_failed,
                    t.private_members,
                    t.public_members
                );
                for m in rep.months.iter().filter(|m| m.outcome == "failed") {
                    println!(
                        "  {} failed: {}",
                        m.month,
                        m.detail.as_deref().unwrap_or("")
                    );
                }
            }
            anyhow::ensure!(
                rep.totals.months_failed == 0,
                "{} months failed",
                rep.totals.months_failed
            );
            return Ok(());
        }
        TextSplitStep::Promote => {
            let rep = textsplit::promote(&pool, &public_gh, &a.github_repo, private, &o).await?;
            let promoted = rep.promoted_months();
            let refresh = match (&a.repo_dir, rep.dry_run || promoted.is_empty()) {
                (Some(repo_dir), false) => {
                    let mut mo = MirrorOptions::new(repo_dir.clone());
                    mo.months.clone_from(&promoted);
                    mo.github_repo.clone_from(&a.github_repo);
                    mo.gh_bin.clone_from(&a.gh_bin);
                    mo.token.clone_from(&token);
                    mo.private_repo.clone_from(&private_repo);
                    mo.work_dir = Some(work.clone());
                    Some(mirror::run(&pool, &st, &a.collection, &mo).await)
                }
                _ => None,
            };
            let _ = std::fs::remove_dir_all(&work);
            if a.json {
                print_json(&rep)?;
            } else {
                println!(
                    "text-split --promote{}: {} months promoted, {} failed",
                    if rep.dry_run { " (dry run)" } else { "" },
                    rep.promoted,
                    rep.failed
                );
                for m in &rep.months {
                    println!(
                        "  {} {} {}{}",
                        m.month,
                        m.outcome,
                        if m.deleted.is_empty() {
                            String::new()
                        } else {
                            format!("deleted {}", m.deleted.join(", "))
                        },
                        m.detail
                            .as_deref()
                            .map(|d| format!(" {d}"))
                            .unwrap_or_default()
                    );
                }
            }
            match refresh {
                Some(Ok(m)) => {
                    eprintln!("text-split: months refreshed: {}", m.message);
                    anyhow::ensure!(m.failed == 0, "refreshing months/: {} failed", m.failed);
                }
                Some(Err(e)) => return Err(e.context("refreshing months/ after the promote")),
                None if !rep.dry_run && !promoted.is_empty() => eprintln!(
                    "text-split: no --repo-dir: run `lanka docs mirror --month M` for the promoted \
                     months so months/<M>.json carries the new digests"
                ),
                None => {}
            }
            anyhow::ensure!(rep.failed == 0, "{} months failed", rep.failed);
            return Ok(());
        }
        TextSplitStep::Check => {
            textsplit::check(
                &pool,
                Some((&public_gh, a.github_repo.as_str())),
                private,
                &o,
                CheckScope {
                    public: true,
                    github: !a.no_github,
                },
            )
            .await?
        }
    };
    if a.json {
        print_json(&out)?;
    } else {
        println!(
            "text-split --check: {}: {} title-only text files, {} without a verified private copy, \
             {} in a public tarball, {} months not promoted; {} private and {} public tarballs \
             compared with GitHub",
            if out.ok { "OK" } else { "FAIL" },
            out.title_only_files,
            out.title_only_not_private,
            out.title_only_in_public,
            out.months_not_promoted.len(),
            out.private_archives_checked,
            out.public_archives_checked
        );
        for p in &out.problems {
            println!("  {p}");
        }
    }
    anyhow::ensure!(
        out.ok,
        "text-split --check failed: {} problems",
        out.problem_count
    );
    Ok(())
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
