//! The autonomous documents job (13 §1.4, ADR 0028): one daily run that
//! lists the publisher's site, fetches and reads the new gazettes, mirrors
//! them to GitHub and, when enabled, frees the local copies of what GitHub
//! now holds.
//!
//! It is a `maintenance` job (`payload.task = "docs_archive"`) that the
//! scheduler tick enqueues once a day, only when `LANKA_ARCHIVE_GITHUB_TOKEN`
//! is set. All settings come from the environment:
//!
//! | variable | meaning |
//! |---|---|
//! | `LANKA_ARCHIVE_GITHUB_TOKEN` | token with write access to the archive repository (passed to `gh` as `GH_TOKEN` and used for `git push`); the job is off without it |
//! | `LANKA_ARCHIVE_AUTOPRUNE` | `1` = delete the local copy of every PDF, extracted text blob and dataset source file after GitHub verified it, and of every extract proven rebuildable (ADR 0029) |
//! | `LANKA_ARCHIVE_AT` | UTC time of day, `HH:MM` (default `01:30`) |
//! | `LANKA_ARCHIVE_REPO` | `owner/name` (default [`super::mirror::DEFAULT_REPO`]) |
//! | `LANKA_ARCHIVE_DIR` | local clone of the repository (default `<store>/../archive-gazettes`) |
//! | `LANKA_ARCHIVE_COLLECTION` | collection id (default `lk-gazette-extraordinary`) |
//! | `LANKA_ARCHIVE_SOURCES_REPO` | `owner/name` of the dataset source files (default [`crate::srcarchive::DEFAULT_REPO`]) |
//! | `LANKA_ARCHIVE_SOURCES_DIR` | local clone of that repository (default `<store>/../archive-sources`) |

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::NaiveTime;
use lanka_store::BlobStore;
use serde_json::{Value, json};
use sqlx::PgPool;

use super::excerpts;
use super::harvest::{self, Mode, Options};
use super::mirror::{self, DEFAULT_REPO, MirrorOptions};
use super::prune::{self, PruneOptions};
use crate::pipeline::Env;
use crate::srcarchive::extracts::{self, ProveOptions};
use crate::srcarchive::mirror::{self as srcmirror, SourcesOptions};
use crate::srcarchive::prune as srcprune;

pub const DEFAULT_COLLECTION: &str = "lk-gazette-extraordinary";

#[derive(Debug, Clone)]
pub struct ArchiveConfig {
    pub token: String,
    pub repo: String,
    pub dir: PathBuf,
    pub collection: String,
    pub autoprune: bool,
    /// The repository of the dataset source files and its local clone.
    pub sources_repo: String,
    pub sources_dir: PathBuf,
}

fn truthy(v: &str) -> bool {
    matches!(v.trim(), "1" | "true" | "yes" | "on")
}

impl ArchiveConfig {
    /// `None` when `LANKA_ARCHIVE_GITHUB_TOKEN` is unset or empty.
    #[must_use]
    pub fn from_env(store_root: &Path) -> Option<Self> {
        let token = std::env::var("LANKA_ARCHIVE_GITHUB_TOKEN").ok()?;
        if token.trim().is_empty() {
            return None;
        }
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        Some(Self {
            token: token.trim().to_owned(),
            repo: var("LANKA_ARCHIVE_REPO").unwrap_or_else(|| DEFAULT_REPO.to_owned()),
            dir: var("LANKA_ARCHIVE_DIR").map_or_else(
                || store_root.join("..").join("archive-gazettes"),
                PathBuf::from,
            ),
            collection: var("LANKA_ARCHIVE_COLLECTION")
                .unwrap_or_else(|| DEFAULT_COLLECTION.to_owned()),
            autoprune: var("LANKA_ARCHIVE_AUTOPRUNE").is_some_and(|v| truthy(&v)),
            sources_repo: var("LANKA_ARCHIVE_SOURCES_REPO")
                .unwrap_or_else(|| crate::srcarchive::DEFAULT_REPO.to_owned()),
            sources_dir: var("LANKA_ARCHIVE_SOURCES_DIR").map_or_else(
                || store_root.join("..").join("archive-sources"),
                PathBuf::from,
            ),
        })
    }
}

/// The time of day the scheduler enqueues the job; `None` when the job is off.
#[must_use]
pub fn schedule_from_env() -> Option<NaiveTime> {
    let on = std::env::var("LANKA_ARCHIVE_GITHUB_TOKEN").is_ok_and(|t| !t.trim().is_empty());
    on.then(|| {
        std::env::var("LANKA_ARCHIVE_AT")
            .ok()
            .and_then(|v| NaiveTime::parse_from_str(v.trim(), "%H:%M").ok())
            .or_else(|| NaiveTime::from_hms_opt(1, 30, 0))
            .unwrap_or_default()
    })
}

/// Extracts proven per run (each proof reruns a connector's extraction).
const PROVE_PER_RUN: usize = 5;

/// Incremental harvest, fetch and text of the new files, mirror of the PDFs and
/// text, mirror of the dataset source files, optional prune of what GitHub now
/// holds. `env` is needed only to prove and prune extracts.
pub async fn run_job(
    pool: &PgPool,
    store: &dyn BlobStore,
    cfg: &ArchiveConfig,
    env: Option<&Env<'_>>,
) -> Result<Value> {
    let h = harvest::run(
        pool,
        store,
        &cfg.collection,
        &Options {
            mode: Some(Mode::Incremental),
            ..Options::default()
        },
    )
    .await
    .context("incremental harvest")?;
    // text of files that arrived without it (no sandbox earlier, or a failed read)
    let t = harvest::run(
        pool,
        store,
        &cfg.collection,
        &Options {
            mode: Some(Mode::Text),
            ..Options::default()
        },
    )
    .await
    .context("text extraction")?;

    // kinds and search excerpts of the new files, before the mirror and the
    // prune can move their text off the server (13 §1.5)
    // A failure here must not stop the archive: the excerpts are recomputed
    // (and the text read back from GitHub if need be) by the next run.
    let ex: Option<Result<excerpts::Report>> = match env {
        Some(env) => Some(
            async {
                let rules = excerpts::KindRules::load(&env.registry.root)?;
                excerpts::run(
                    pool,
                    store,
                    &rules,
                    &cfg.collection,
                    &excerpts::Options::default(),
                )
                .await
            }
            .await,
        ),
        None => None,
    };

    let mut opts = MirrorOptions::new(&cfg.dir);
    opts.github_repo.clone_from(&cfg.repo);
    opts.token = Some(cfg.token.clone());
    let m = mirror::run(pool, store, &cfg.collection, &opts)
        .await
        .context("mirror")?;

    let mut out = json!({ "harvest": h, "text": t, "mirror": m });
    match &ex {
        Some(Ok(ex)) => {
            out["excerpts"] = json!({
                "documents": ex.documents, "classified": ex.classified, "promoted": ex.promoted,
                "excerpts_stored": ex.excerpts_stored, "failed": ex.failed,
            });
        }
        Some(Err(e)) => {
            tracing::warn!(error = %format!("{e:#}"), "search excerpts failed");
            out["excerpts"] = json!({ "error": format!("{e:#}") });
        }
        None => {}
    }
    if cfg.autoprune {
        let months: Vec<String> = m
            .months
            .iter()
            .filter(|x| x.failed == 0 && x.uploaded + x.adopted > 0)
            .map(|x| x.month.clone())
            .collect();
        // text of months whose checkpoint succeeded is verified in its tarball now
        let text_months: Vec<String> = m
            .months
            .iter()
            .filter(|x| x.failed == 0 && (x.uploaded + x.adopted > 0 || x.text_published))
            .map(|x| x.month.clone())
            .collect();
        if !months.is_empty() || !text_months.is_empty() {
            let p = prune::run(
                pool,
                store,
                &cfg.collection,
                &PruneOptions {
                    skip_pdf: months.is_empty(),
                    months: if months.is_empty() {
                        text_months
                    } else {
                        months
                    },
                    text: true,
                    ..PruneOptions::default()
                },
            )
            .await
            .context("prune")?;
            out["prune"] = serde_json::to_value(&p)?;
        }
    }

    // dataset source files after the ingests, only where the licence allows it
    let mut sopts = SourcesOptions::new(&cfg.sources_dir);
    sopts.github_repo.clone_from(&cfg.sources_repo);
    sopts.token = Some(cfg.token.clone());
    // a failure here (the repository missing, GitHub down) must not hide the gazette results
    let s = match srcmirror::run(pool, store, &sopts).await {
        Ok(s) => s,
        Err(e) => {
            let msg = format!("{e:#}");
            out["sources"] = json!({ "error": msg });
            anyhow::ensure!(
                m.failed == 0,
                "mirror: {} PDFs failed ({}); sources mirror failed: {msg}",
                m.failed,
                m.errors.first().map_or("", String::as_str)
            );
            anyhow::bail!("sources mirror: {msg}");
        }
    };
    out["sources"] = json!({
        "selected": s.selected, "uploaded": s.uploaded, "adopted": s.adopted,
        "failed": s.failed, "message": s.message,
    });
    if cfg.autoprune {
        let p = srcprune::run(pool, store, &srcprune::PruneOptions::default())
            .await
            .context("sources prune")?;
        out["sources_prune"] = serde_json::to_value(&p)?;
        if let Some(env) = env {
            let pr = extracts::prove(
                env,
                &ProveOptions {
                    limit: Some(PROVE_PER_RUN),
                    ..ProveOptions::default()
                },
            )
            .await
            .context("prove extracts")?;
            let xp = extracts::prune(env, &extracts::PruneOptions::default())
                .await
                .context("prune extracts")?;
            out["extracts"] = json!({ "prove": pr, "prune": xp });
        }
    }
    anyhow::ensure!(
        m.failed == 0 && s.failed == 0,
        "mirror: {} PDFs and {} source files failed ({})",
        m.failed,
        s.failed,
        m.errors
            .first()
            .or(s.errors.first())
            .map_or("", String::as_str)
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_read_as_booleans() {
        assert!(truthy("1") && truthy(" true ") && truthy("on"));
        assert!(!truthy("0") && !truthy("") && !truthy("off"));
    }
}
