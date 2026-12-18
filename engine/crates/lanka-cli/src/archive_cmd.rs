//! `lanka archive export-state | import-state | status | prunable-keys | sweep`
//! (ADR 0028 and 0029, 07 §9.7, §9.11): moves the "verified on GitHub" state
//! between databases, feeds clean-up scripts, and previews or runs the
//! store-wide verified cache sweep.
//! `lanka archive snapshot | restore-snapshot` (batch 2, T6): the database
//! state in the private archive, and the way back.

use std::fmt::Write as _;
use std::io::BufWriter;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Subcommand, ValueEnum};
use flate2::Compression;
use flate2::write::GzEncoder;
use lanka_core::db::PoolRole;
use lanka_ingest::archive_state::{self, KeyKind, State};
use lanka_ingest::docs::archive;
use lanka_ingest::docs::gh::GhCli;
use lanka_ingest::docs::mirror::human_bytes;
use lanka_ingest::docs::prune::{self, SweepOptions, SweepReport};
use lanka_ingest::srcarchive::snapshot::{self, RestoreOptions, RestoreReport, SnapshotOptions};
use serde::Serialize;

use crate::{Global, find_registry, pool, print_json, store};

#[derive(Clone, Copy, ValueEnum)]
pub enum KindArg {
    Pdf,
    Text,
}

#[derive(Subcommand)]
pub enum ArchiveCmd {
    /// Write the archive verification state of this database (gazette PDF and
    /// text mirror, source file mirror, extract proofs and the private extract
    /// mirror, with each row's hash) as JSON lines; gzip when `--out` ends in
    /// `.gz`. Read-only.
    ExportState {
        #[arg(long)]
        out: PathBuf,
    },
    /// Apply an export to this database, update only: rows are matched by
    /// natural key and equal hash, a newer verification is never replaced,
    /// rows missing from the export are never touched, missing text archive
    /// rows are inserted, and the `local` flags are recomputed from THIS
    /// machine's store. `--dry-run` runs everything and rolls back.
    ImportState {
        file: PathBuf,
        #[arg(long)]
        dry_run: bool,
    },
    /// How far the archive work is (counts); `key=value` lines, or `--json`.
    Status {
        /// Collection id (default `lk-gazette-extraordinary`).
        #[arg(default_value = "lk-gazette-extraordinary")]
        collection: String,
        #[arg(long)]
        json: bool,
    },
    /// Store keys of the PDFs or text blobs GitHub holds verified (the same
    /// conditions as `docs prune-local`, without the `local` filter), one per
    /// line: for removing the copies backup snapshots still hard-link.
    PrunableKeys {
        #[arg(value_enum)]
        kind: KindArg,
        #[arg(long, default_value = "lk-gazette-extraordinary")]
        collection: String,
    },
    /// Preview or run the store-wide verified cache sweep across PDFs,
    /// extracted text, dataset source files, and extracts mirrored to the
    /// private archive, using `LANKA_STORE_CACHE_DAYS` and
    /// `LANKA_STORE_CACHE_MAX_GB`.
    ///
    /// With `--dry-run`, prints candidates and what would be evicted without
    /// deleting files or updating the database (no token required). Without
    /// `--dry-run`, runs the real sweep under the same `LANKA_ARCHIVE_GITHUB_TOKEN`
    /// guard as the daily archive job.
    ///
    /// A manual sweep ignores `LANKA_ARCHIVE_AUTOPRUNE`: that switch only
    /// gates the daily job, and here only the token check applies.
    Sweep {
        /// Preview candidates and what would be evicted; delete and update nothing.
        #[arg(long)]
        dry_run: bool,
        /// Days a verified blob stays in cache before age-based eviction
        /// (defaults to `LANKA_STORE_CACHE_DAYS` or 2; 0 evicts the same night).
        #[arg(long, env = "LANKA_STORE_CACHE_DAYS")]
        cache_days: Option<String>,
        /// Cap in GiB on verified local cache across PDFs, text, sources and extracts
        /// (defaults to `LANKA_STORE_CACHE_MAX_GB` or 2).
        #[arg(long, env = "LANKA_STORE_CACHE_MAX_GB")]
        cache_max_gb: Option<String>,
        /// Token guard matching the daily job (`LANKA_ARCHIVE_GITHUB_TOKEN`);
        /// required unless `--dry-run` is set.
        #[arg(long, env = "LANKA_ARCHIVE_GITHUB_TOKEN", hide_env_values = true)]
        token: Option<String>,
        /// Print JSON instead of the summary table.
        #[arg(long)]
        json: bool,
    },
    /// Dump this database (`pg_dump -Fc --no-owner`, without the rows of
    /// `ops.run_events`) into release `state-YYYYMMDD` of the private archive,
    /// verified part by part against GitHub's digest, then delete `state-*`
    /// releases beyond the newest `--keep`. Runs now, whatever
    /// `LANKA_ARCHIVE_SNAPSHOT_EVERY` says. Dumps through
    /// `LANKA_ARCHIVE_SNAPSHOT_DATABASE_URL` when set (the read-only role
    /// `lanka_snapshot`), else `DATABASE_URL`. Refuses a repository GitHub
    /// does not report as private.
    ///
    /// With `--to-dir DIR` the same dump (parts and `state.json`) is written
    /// to DIR instead, which must be new or empty: GitHub is not contacted,
    /// nothing is uploaded, deleted or recorded in `ops.backups`. Restore it
    /// with `restore-snapshot --from-dir DIR`.
    Snapshot {
        /// Check the repository (or the directory), the disk and the plan;
        /// dump and upload nothing.
        #[arg(long)]
        dry_run: bool,
        /// Write the snapshot to this new or empty directory; no GitHub.
        #[arg(long, value_name = "DIR")]
        to_dir: Option<PathBuf>,
        /// Private GitHub repository, `owner/name` (not used with `--to-dir`).
        #[arg(long, env = "LANKA_ARCHIVE_PRIVATE_REPO")]
        github_repo: Option<String>,
        /// Complete `state-*` releases to keep.
        #[arg(long, env = "LANKA_ARCHIVE_SNAPSHOT_KEEP", default_value_t = snapshot::DEFAULT_KEEP)]
        keep: usize,
        #[arg(long)]
        json: bool,
        #[arg(long, env = "LANKA_GH_BIN", default_value = "gh")]
        gh_bin: String,
        #[arg(long, env = "LANKA_ARCHIVE_GITHUB_TOKEN", hide_env_values = true)]
        token: Option<String>,
    },
    /// Download a state snapshot from the private archive, verify every part
    /// and the whole dump against `state.json`, and restore it with
    /// `pg_restore --no-owner --single-transaction`. Refuses `postgres`,
    /// `template0` and `template1` always; a target URL with `?hostaddr=`,
    /// `?service=` or several hosts, and any run with `PGHOSTADDR` or
    /// `PGSERVICE` set, always; the live database (`DATABASE_URL`, compared
    /// on the servers themselves) and any target named like it or like the
    /// database the snapshot was taken from, on any host, unless
    /// `--i-understand-this-drops` names it; a database that already has
    /// tables unless `--replace` is given.
    ///
    /// With `--from-dir DIR` the snapshot is read from DIR (`state.json` and
    /// its parts, as `snapshot --to-dir` writes them) instead of GitHub, with
    /// the same size and SHA-256 checks; DIR is left as it is.
    RestoreSnapshot {
        /// The database to restore into (`?dbname=`, `?user=`, `?password=`
        /// are read as libpq reads them).
        #[arg(long)]
        db_url: String,
        /// Restore into the live database, or a database named like it or
        /// like the one the snapshot was taken from, anyway: repeat the
        /// target database's exact name.
        #[arg(long, value_name = "DBNAME")]
        i_understand_this_drops: Option<String>,
        /// Release tag (default: the newest complete `state-*`). With
        /// `--from-dir`, the snapshot in the directory must be this one.
        #[arg(long)]
        release: Option<String>,
        /// Read the snapshot from this directory (`state.json` and its
        /// parts) instead of GitHub.
        #[arg(long, value_name = "DIR")]
        from_dir: Option<PathBuf>,
        /// Private GitHub repository, `owner/name` (not used with `--from-dir`).
        #[arg(long, env = "LANKA_ARCHIVE_PRIVATE_REPO")]
        github_repo: Option<String>,
        /// Where the parts are downloaded (default `<store>/tmp`); removed
        /// afterwards. Not used with `--from-dir`.
        #[arg(long)]
        work_dir: Option<PathBuf>,
        /// Restore over a database that has tables: after every part has
        /// verified, the database is dropped and created again (same owner).
        #[arg(long)]
        replace: bool,
        #[arg(long)]
        json: bool,
        #[arg(long, env = "LANKA_GH_BIN", default_value = "gh")]
        gh_bin: String,
        #[arg(long, env = "LANKA_ARCHIVE_GITHUB_TOKEN", hide_env_values = true)]
        token: Option<String>,
    },
}

#[derive(Serialize)]
struct SweepCliReport {
    dry_run: bool,
    cache_days: u64,
    cache_max_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    skipped: Option<String>,
    sweep: SweepReport,
}

fn format_sweep_table(rep: &SweepCliReport) -> String {
    let mut out = String::new();
    let mode = if rep.dry_run { " (dry run)" } else { "" };
    let _ = writeln!(
        out,
        "cache sweep{mode} — LANKA_STORE_CACHE_DAYS={}d, LANKA_STORE_CACHE_MAX_GB={}",
        rep.cache_days,
        human_bytes(rep.cache_max_bytes)
    );
    if let Some(reason) = rep.skipped.as_deref() {
        let _ = writeln!(out, "skipped: {reason}");
    }
    let (evict_col, free_col) = if rep.dry_run {
        ("would evict", "would free")
    } else {
        ("evicted", "freed")
    };
    let _ = writeln!(
        out,
        "{:<8} {:>10} {:>12} {:>8} {:>11} {:>12}",
        "class", "candidates", "cand bytes", "absent", evict_col, free_col
    );
    let sw = &rep.sweep;
    let rows = [
        (
            "pdf",
            sw.pdfs.candidates,
            sw.pdfs.candidate_bytes,
            sw.pdfs.already_absent,
            sw.pdfs.pruned,
            sw.pdfs.bytes_freed,
        ),
        (
            "text",
            sw.text.candidates,
            sw.text.candidate_bytes,
            sw.text.already_absent,
            sw.text.pruned,
            sw.text.bytes_freed,
        ),
        (
            "source",
            sw.sources.candidates,
            sw.sources.candidate_bytes,
            sw.sources.already_absent,
            sw.sources.pruned,
            sw.sources.bytes_freed,
        ),
        (
            "extract",
            sw.extracts.candidates,
            sw.extracts.candidate_bytes,
            sw.extracts.already_absent,
            sw.extracts.pruned,
            sw.extracts.bytes_freed,
        ),
    ];
    for (name, cands, cbytes, absent, pruned, freed) in rows {
        let _ = writeln!(
            out,
            "{name:<8} {cands:>10} {:>12} {absent:>8} {pruned:>11} {:>12}",
            human_bytes(cbytes),
            human_bytes(freed)
        );
    }
    let _ = writeln!(
        out,
        "{:<8} {:>10} {:>12} {:>8} {:>11} {:>12}",
        "total",
        sw.candidates,
        human_bytes(sw.candidate_bytes),
        sw.already_absent,
        sw.pruned,
        human_bytes(sw.bytes_freed)
    );
    if rep.skipped.is_none() {
        let _ = writeln!(
            out,
            "remaining cache: {} ({} bytes)",
            sw.remaining, sw.remaining_bytes
        );
    }
    if let Some(reason) = sw.extracts.skipped.as_deref() {
        let _ = writeln!(out, "extract skipped: {reason}");
    }
    out
}

pub async fn run(g: &Global, cmd: ArchiveCmd) -> Result<()> {
    match cmd {
        ArchiveCmd::ExportState { out } => {
            let pool = pool(g, PoolRole::Ingest).await?;
            let tmp = out.with_extension("partial");
            let file = std::fs::File::create(&tmp)
                .with_context(|| format!("creating {}", tmp.display()))?;
            let gz = out.extension().is_some_and(|e| e == "gz");
            let rep = if gz {
                let mut w = GzEncoder::new(BufWriter::new(file), Compression::default());
                let rep = archive_state::export(&pool, &mut w).await?;
                w.finish()?;
                rep
            } else {
                archive_state::export(&pool, &mut BufWriter::new(file)).await?
            };
            std::fs::rename(&tmp, &out)?;
            eprintln!("wrote {}", out.display());
            print_json(&rep)
        }
        ArchiveCmd::ImportState { file, dry_run } => {
            let state = State::parse(
                std::fs::File::open(&file)
                    .with_context(|| format!("opening {}", file.display()))?,
            )?;
            archive_state::check_nonempty(&state)?;
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            let rep = archive_state::import(&pool, &st, &state, dry_run).await?;
            println!("{}", rep.table());
            print_json(&rep)
        }
        ArchiveCmd::Status { collection, json } => {
            let pool = pool(g, PoolRole::Ingest).await?;
            let s = archive_state::status(&pool, &collection).await?;
            if json {
                print_json(&s)
            } else {
                println!("{}", s.kv());
                Ok(())
            }
        }
        ArchiveCmd::PrunableKeys { kind, collection } => {
            let pool = pool(g, PoolRole::Ingest).await?;
            let keys = archive_state::prunable_keys(
                &pool,
                &collection,
                match kind {
                    KindArg::Pdf => KeyKind::Pdf,
                    KindArg::Text => KeyKind::Text,
                },
            )
            .await?;
            let mut out = String::with_capacity(keys.len() * 80);
            for k in keys {
                out += &k;
                out.push('\n');
            }
            print!("{out}");
            Ok(())
        }
        ArchiveCmd::Sweep {
            dry_run,
            cache_days,
            cache_max_gb,
            token,
            json,
        } => {
            let has_token = token.as_deref().is_some_and(|t| !t.trim().is_empty());
            if !dry_run && !has_token {
                let skipped = serde_json::json!({ "skipped": "no_token" });
                if json {
                    print_json(&skipped)?;
                } else {
                    eprintln!(
                        "sweep skipped: no_token (set LANKA_ARCHIVE_GITHUB_TOKEN, or pass --dry-run to preview)"
                    );
                }
                anyhow::bail!(
                    "LANKA_ARCHIVE_GITHUB_TOKEN is not set; refusing to sweep without --dry-run"
                );
            }
            let cache_days_val = cache_days
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let cache_max_val = cache_max_gb
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let cache_age = archive::parse_cache_days(cache_days_val);
            let cache_max_bytes = archive::parse_cache_max_bytes(cache_max_val);

            let dir = find_registry(g.registry.as_deref())?;
            let pool = pool(g, PoolRole::Ingest).await?;
            let st = store(g, &dir);

            let sw = prune::sweep(
                &pool,
                &st,
                &SweepOptions {
                    dry_run,
                    older_than: Some(cache_age),
                    keep_bytes: Some(cache_max_bytes),
                },
            )
            .await
            .context("archive sweep")?;
            let skipped = sw.skipped.clone();
            let errors = sw.errors.len();
            let cli_rep = SweepCliReport {
                dry_run,
                cache_days: cache_age.as_secs() / 86_400,
                cache_max_bytes,
                skipped: skipped.clone(),
                sweep: sw,
            };
            if json {
                print_json(&cli_rep)?;
            } else {
                print!("{}", format_sweep_table(&cli_rep));
            }
            if !dry_run && let Some(reason) = skipped {
                anyhow::bail!("archive sweep skipped: {reason}");
            }
            anyhow::ensure!(errors == 0, "{errors} sweep deletion errors");
            Ok(())
        }
        ArchiveCmd::Snapshot {
            dry_run,
            to_dir,
            github_repo,
            keep,
            json,
            gh_bin,
            token,
        } => {
            // the dump runs as the read-only role when it is configured, as the job does
            let db_url = std::env::var(snapshot::ENV_DATABASE_URL)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| g.database_url.clone());
            if let Some(out) = to_dir {
                // no repository, no store, no ops.backups row: a local copy only
                let mut opts = SnapshotOptions::new(&db_url, "", &out);
                opts.dry_run = dry_run;
                let rep = snapshot::snapshot_to_dir(&opts, &out).await?;
                return if json {
                    print_json(&rep)
                } else {
                    println!("{}", rep.message);
                    Ok(())
                };
            }
            let repo = github_repo.as_deref().unwrap_or_default().trim().to_owned();
            if repo.is_empty() {
                bail!(
                    "--github-repo (or LANKA_ARCHIVE_PRIVATE_REPO) must not be empty (or pass --to-dir)"
                );
            }
            let repo = repo.as_str();
            let dir = find_registry(g.registry.as_deref())?;
            let st = store(g, &dir);
            let pool = pool(g, PoolRole::Ingest).await?;
            let mut opts = SnapshotOptions::new(&db_url, repo, st.root());
            opts.keep = keep.max(1);
            opts.dry_run = dry_run;
            let gh = GhCli::new(
                &gh_bin,
                repo,
                token.filter(|t| !t.trim().is_empty()),
                80,
                500,
            );
            let rep = snapshot::snapshot_with(&pool, &gh, &opts).await?;
            if json {
                print_json(&rep)?;
            } else {
                println!("{}", rep.message);
            }
            if rep.skipped.is_some() {
                bail!("{}", rep.message);
            }
            Ok(())
        }
        ArchiveCmd::RestoreSnapshot {
            db_url,
            release,
            from_dir,
            github_repo,
            work_dir,
            replace,
            i_understand_this_drops,
            json,
            gh_bin,
            token,
        } => {
            let release = release.filter(|r| !r.trim().is_empty());
            if let Some(src) = from_dir {
                // no GitHub and no store: the directory is read in place
                let mut opts = RestoreOptions::new(&db_url, "", &src);
                opts.release = release;
                opts.replace = replace;
                opts.live_db_url = Some(g.database_url.clone());
                opts.confirm_drop = i_understand_this_drops;
                let rep = snapshot::restore_from_dir(&src, &opts).await?;
                return print_restore(&rep, json);
            }
            let repo = github_repo.as_deref().unwrap_or_default().trim().to_owned();
            if repo.is_empty() {
                bail!(
                    "--github-repo (or LANKA_ARCHIVE_PRIVATE_REPO) must not be empty (or pass --from-dir)"
                );
            }
            let repo = repo.as_str();
            let work_dir = match work_dir {
                Some(d) => d,
                None => {
                    let dir = find_registry(g.registry.as_deref())?;
                    store(g, &dir).root().join("tmp")
                }
            };
            let mut opts = RestoreOptions::new(&db_url, repo, &work_dir);
            opts.release = release;
            opts.replace = replace;
            opts.live_db_url = Some(g.database_url.clone());
            opts.confirm_drop = i_understand_this_drops;
            let gh = GhCli::new(&gh_bin, repo, token.filter(|t| !t.trim().is_empty()), 0, 0);
            let rep = snapshot::restore_with(&gh, &opts).await?;
            print_restore(&rep, json)
        }
    }
}

fn print_restore(rep: &RestoreReport, json: bool) -> Result<()> {
    if json {
        print_json(rep)
    } else {
        for w in &rep.warnings {
            eprintln!("warning: {w}");
        }
        println!("{}", rep.message);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lanka_ingest::docs::prune::PruneReport;
    use lanka_ingest::docs::textmirror::TextPruneReport;
    use lanka_ingest::srcarchive::prune as srcprune;

    #[test]
    fn sweep_table_lists_all_four_classes_and_totals() {
        let rep = SweepCliReport {
            dry_run: true,
            cache_days: 2,
            cache_max_bytes: 2 * 1024 * 1024 * 1024,
            skipped: None,
            sweep: SweepReport {
                dry_run: true,
                skipped: None,
                candidates: 6,
                candidate_bytes: 4_000,
                pruned: 3,
                already_absent: 1,
                bytes_freed: 2_500,
                freed: human_bytes(2_500),
                remaining_bytes: 1_500,
                remaining: human_bytes(1_500),
                errors: Vec::new(),
                pdfs: PruneReport {
                    dry_run: true,
                    candidates: 3,
                    candidate_bytes: 2_000,
                    pruned: 1,
                    already_absent: 1,
                    bytes_freed: 1_000,
                    freed: human_bytes(1_000),
                    ..PruneReport::default()
                },
                text: TextPruneReport {
                    candidates: 2,
                    candidate_bytes: 1_000,
                    pruned: 1,
                    already_absent: 0,
                    bytes_freed: 500,
                    freed: human_bytes(500),
                    errors: Vec::new(),
                },
                sources: srcprune::PruneReport {
                    dry_run: true,
                    candidates: 1,
                    candidate_bytes: 1_000,
                    pruned: 1,
                    already_absent: 0,
                    bytes_freed: 1_000,
                    freed: human_bytes(1_000),
                    ..srcprune::PruneReport::default()
                },
                extracts: srcprune::PruneReport {
                    dry_run: true,
                    candidates: 2,
                    candidate_bytes: 800,
                    pruned: 1,
                    bytes_freed: 800,
                    freed: human_bytes(800),
                    skipped: Some("store_not_ready".to_owned()),
                    ..srcprune::PruneReport::default()
                },
            },
        };
        let table = format_sweep_table(&rep);
        assert!(table.contains("cache sweep (dry run)"), "{table}");
        assert!(table.contains("LANKA_STORE_CACHE_DAYS=2d"), "{table}");
        assert!(
            table.contains("LANKA_STORE_CACHE_MAX_GB=2.0 GiB"),
            "{table}"
        );
        assert!(table.contains("would evict"), "{table}");
        assert!(table.contains("would free"), "{table}");
        for class in ["pdf", "text", "source", "extract", "total"] {
            assert!(table.contains(class), "missing {class} in {table}");
        }
        assert!(table.contains("remaining cache"), "{table}");
        assert!(
            table.contains("extract skipped: store_not_ready"),
            "{table}"
        );
        let extract_row = table
            .lines()
            .find(|l| l.starts_with("extract "))
            .expect("extract row");
        assert!(extract_row.contains(" 2 "), "{extract_row}");
        assert!(extract_row.contains("800 B"), "{extract_row}");
    }
}
