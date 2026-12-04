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
//! | `LANKA_ARCHIVE_AUTOPRUNE` | `1` = delete the local copy of every PDF after GitHub verified it |
//! | `LANKA_ARCHIVE_AT` | UTC time of day, `HH:MM` (default `01:30`) |
//! | `LANKA_ARCHIVE_REPO` | `owner/name` (default [`super::mirror::DEFAULT_REPO`]) |
//! | `LANKA_ARCHIVE_DIR` | local clone of the repository (default `<store>/../archive-gazettes`) |
//! | `LANKA_ARCHIVE_COLLECTION` | collection id (default `lk-gazette-extraordinary`) |

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::NaiveTime;
use lanka_store::BlobStore;
use serde_json::{Value, json};
use sqlx::PgPool;

use super::harvest::{self, Mode, Options};
use super::mirror::{self, DEFAULT_REPO, MirrorOptions};
use super::prune::{self, PruneOptions};

pub const DEFAULT_COLLECTION: &str = "lk-gazette-extraordinary";

#[derive(Debug, Clone)]
pub struct ArchiveConfig {
    pub token: String,
    pub repo: String,
    pub dir: PathBuf,
    pub collection: String,
    pub autoprune: bool,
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

/// Incremental harvest, fetch and text of the new files, mirror, optional prune.
pub async fn run_job(pool: &PgPool, store: &dyn BlobStore, cfg: &ArchiveConfig) -> Result<Value> {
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

    let mut opts = MirrorOptions::new(&cfg.dir);
    opts.github_repo.clone_from(&cfg.repo);
    opts.token = Some(cfg.token.clone());
    let m = mirror::run(pool, store, &cfg.collection, &opts)
        .await
        .context("mirror")?;

    let mut out = json!({ "harvest": h, "text": t, "mirror": m });
    if cfg.autoprune {
        let months: Vec<String> = m
            .months
            .iter()
            .filter(|x| x.failed == 0 && x.uploaded + x.adopted > 0)
            .map(|x| x.month.clone())
            .collect();
        if !months.is_empty() {
            let p = prune::run(
                pool,
                store,
                &cfg.collection,
                &PruneOptions {
                    months,
                    ..PruneOptions::default()
                },
            )
            .await
            .context("prune")?;
            out["prune"] = serde_json::to_value(&p)?;
        }
    }
    anyhow::ensure!(
        m.failed == 0,
        "mirror: {} files failed ({})",
        m.failed,
        m.errors.first().map_or("", String::as_str)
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
