//! The autonomous documents job (13 §1.4, ADR 0028): one daily run that
//! lists the publisher's site, fetches and reads the new gazettes, mirrors
//! them to GitHub and, when enabled, frees the local copies of what GitHub
//! now holds.
//!
//! It is a `maintenance` job (`payload.task = "docs_archive"`) that the
//! scheduler tick enqueues once a day. It runs with or without a GitHub token:
//! harvest, file download, text extraction, excerpts and the government-to-places
//! derivation never need one. Without `LANKA_ARCHIVE_GITHUB_TOKEN` only the
//! GitHub steps (mirror of PDFs, text and dataset sources, and every prune,
//! which relies on GitHub having verified the copy) are skipped; the job result
//! records them as `{"skipped": "no_token"}` and the job still succeeds. All
//! settings come from the environment:
//!
//! | variable | meaning |
//! |---|---|
//! | `LANKA_ARCHIVE_ENABLED` | `0`/`false`/`no`/`off` switches the whole job off; anything else, or unset, leaves it on |
//! | `LANKA_ARCHIVE_GITHUB_TOKEN` | token with write access to the archive repository (passed to `gh` as `GH_TOKEN` and used for `git push`); without it the job runs but skips the GitHub mirror and the prune |
//! | `LANKA_ARCHIVE_AUTOPRUNE` | `1` = evict verified local PDFs, extracted text and dataset source files once they exceed the cache age or cap (ADR 0028, 0029), and prune extracts proven rebuildable |
//! | `LANKA_STORE_CACHE_DAYS` | days a verified blob stays in the local cache before eviction (default `2`; `0` evicts the same night) |
//! | `LANKA_STORE_CACHE_MAX_GB` | cap in GiB on the verified local cache across PDFs, text and sources; oldest verified blobs are evicted first when exceeded (default `2`) |
//! | `LANKA_ARCHIVE_AT` | UTC time of day, `HH:MM` (default `01:30`) |
//! | `LANKA_ARCHIVE_REPO` | `owner/name` (default [`super::mirror::DEFAULT_REPO`]) |
//! | `LANKA_ARCHIVE_DIR` | local clone of the repository (default `<store>/../archive-gazettes`) |
//! | `LANKA_ARCHIVE_COLLECTION` | collection id (default `lk-gazette-extraordinary`) |
//! | `LANKA_ARCHIVE_EXTRA` | more collections to archive the same way, each with its own repository: `lk-gazette-weekly=owner/archive-gazettes-weekly,lk-acts=owner/archive-acts` (default: none). A repository is never shared between collections (`metadata/` is per collection) |
//! | `LANKA_ARCHIVE_EXTRA_DIR` | parent directory of the clones of the extra repositories (default `<store>/..`; a clone is `<parent>/<repository name>`) |
//! | `LANKA_ARCHIVE_SOURCES_REPO` | `owner/name` of the dataset source files (default [`crate::srcarchive::DEFAULT_REPO`]) |
//! | `LANKA_ARCHIVE_SOURCES_DIR` | local clone of that repository (default `<store>/../archive-sources`) |
//! | `LANKA_ARCHIVE_PRIVATE_REPO` | `owner/name` of the private archive repository for denied-licence sources, `inputs/` and non-rebuildable extracts (default: empty = off) |
//! | `LANKA_ARCHIVE_PRIVATE_DIR` | local clone of the private archive repository (default `<store>/../archive-private`) |
//! | `LANKA_ARCHIVE_SNAPSHOT_EVERY` | ISO 8601 interval of the database state snapshot in the private archive, e.g. `P1D` (default: empty = off); see [`crate::srcarchive::snapshot`] |
//! | `LANKA_ARCHIVE_SNAPSHOT_KEEP` | complete `state-*` releases kept (default `4`) |
//! | `LANKA_ARCHIVE_SNAPSHOT_DATABASE_URL` | database the snapshot dumps, as the read-only role `lanka_snapshot` (migration 0030; default `DATABASE_URL`) |

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::NaiveTime;
use lanka_store::BlobStore;
use serde_json::{Value, json};
use sqlx::PgPool;

use super::excerpts;
use super::harvest::{self, Mode, Options};
use super::mirror::{self, DEFAULT_REPO, MirrorOptions};
use super::prune::{self, PruneOptions, SweepOptions};
use crate::pipeline::Env;
use crate::srcarchive::extracts::{self, ProveOptions};
use crate::srcarchive::mirror::{self as srcmirror, SourcesOptions};
use crate::srcarchive::private::{
    ENV_PRIVATE_DIR, ENV_PRIVATE_REPO, PrivateRepoConfig, validate_private_dir_disjoint,
};
use crate::srcarchive::prune as srcprune;
use crate::srcarchive::snapshot::{self, SnapshotOptions, SnapshotSettings};

pub const DEFAULT_COLLECTION: &str = lanka_core::health::DEFAULT_ARCHIVE_COLLECTION;
/// Default age before a verified local blob is evicted from the store cache.
pub const DEFAULT_CACHE_DAYS: u64 = 2;
/// Default ceiling (in GiB) on the verified local store cache.
pub const DEFAULT_CACHE_MAX_GB: f64 = 2.0;
const SECS_PER_DAY: u64 = 86_400;
const GIB_BYTES: f64 = 1_073_741_824.0;

#[derive(Clone)]
pub struct ArchiveConfig {
    /// `None` = no GitHub mirror (and no prune): every other step still runs.
    pub token: Option<String>,
    pub repo: String,
    pub dir: PathBuf,
    pub collection: String,
    /// More collections archived the same way: `(collection, owner/name, local clone)`.
    pub extra: Vec<(String, String, PathBuf)>,
    pub autoprune: bool,
    /// Verified local blobs at least this old are evicted (`LANKA_STORE_CACHE_DAYS`).
    pub cache_age: Duration,
    /// Evict oldest verified local blobs while above this byte cap (`LANKA_STORE_CACHE_MAX_GB`).
    pub cache_max_bytes: u64,
    /// The repository of the dataset source files and its local clone.
    pub sources_repo: String,
    pub sources_dir: PathBuf,
    /// Private archive repository for denied-licence source files, `inputs/`
    /// and non-rebuildable extracts (`LANKA_ARCHIVE_PRIVATE_REPO`, empty = off).
    pub private_repo: Option<String>,
    pub private_dir: PathBuf,
    /// The regular database state snapshot (`LANKA_ARCHIVE_SNAPSHOT_*`, off by default).
    pub snapshot: SnapshotSettings,
}

// by hand: the token and the snapshot's database URL (with its password)
// must never reach a log through `{:?}`
impl std::fmt::Debug for ArchiveConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArchiveConfig")
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .field("repo", &self.repo)
            .field("dir", &self.dir)
            .field("collection", &self.collection)
            .field("extra", &self.extra)
            .field("autoprune", &self.autoprune)
            .field("cache_age", &self.cache_age)
            .field("cache_max_bytes", &self.cache_max_bytes)
            .field("sources_repo", &self.sources_repo)
            .field("sources_dir", &self.sources_dir)
            .field("private_repo", &self.private_repo)
            .field("private_dir", &self.private_dir)
            .field("snapshot", &self.snapshot)
            .finish()
    }
}

fn truthy(v: &str) -> bool {
    matches!(v.trim(), "1" | "true" | "yes" | "on")
}

#[must_use]
pub fn parse_cache_days(v: Option<&str>) -> Duration {
    let days = match v {
        None => DEFAULT_CACHE_DAYS,
        Some(s) => match s.trim().parse::<u64>() {
            Ok(d) => d,
            Err(_) => {
                tracing::warn!(
                    value = s,
                    default = DEFAULT_CACHE_DAYS,
                    "LANKA_STORE_CACHE_DAYS: expected a non-negative integer; using default"
                );
                DEFAULT_CACHE_DAYS
            }
        },
    };
    Duration::from_secs(days.saturating_mul(SECS_PER_DAY))
}

#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn parse_cache_max_bytes(v: Option<&str>) -> u64 {
    let gb = match v {
        None => DEFAULT_CACHE_MAX_GB,
        Some(s) => match s.trim().parse::<f64>() {
            Ok(n) if n.is_finite() && n >= 0.0 => n,
            _ => {
                tracing::warn!(
                    value = s,
                    default = DEFAULT_CACHE_MAX_GB,
                    "LANKA_STORE_CACHE_MAX_GB: expected a non-negative number; using default"
                );
                DEFAULT_CACHE_MAX_GB
            }
        },
    };
    let bytes = (gb * GIB_BYTES).round();
    if !bytes.is_finite() || bytes <= 0.0 {
        0
    } else if bytes >= u64::MAX as f64 {
        u64::MAX
    } else {
        bytes as u64
    }
}

/// Reads `LANKA_STORE_CACHE_DAYS` and `LANKA_STORE_CACHE_MAX_GB` with the same
/// defaults and fallback rules as [`ArchiveConfig::from_env`].
#[must_use]
pub fn cache_policy_from_env() -> (Duration, u64) {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    (
        parse_cache_days(var("LANKA_STORE_CACHE_DAYS").as_deref()),
        parse_cache_max_bytes(var("LANKA_STORE_CACHE_MAX_GB").as_deref()),
    )
}

/// Formats a cache sweep outcome for the `docs_archive` job result:
/// `{"skipped": "<reason>"}` when skipped (e.g. root guard tripped), otherwise
/// the full [`prune::SweepReport`].
pub fn sweep_result_json(sw: &prune::SweepReport) -> Result<Value> {
    if let Some(reason) = sw.skipped.as_deref() {
        Ok(json!({ "skipped": reason }))
    } else {
        Ok(serde_json::to_value(sw)?)
    }
}

/// Whether the daily job is on: it is, unless `LANKA_ARCHIVE_ENABLED` says no.
fn enabled() -> bool {
    enabled_value(std::env::var("LANKA_ARCHIVE_ENABLED").ok().as_deref())
}

fn enabled_value(v: Option<&str>) -> bool {
    v.is_none_or(|v| {
        !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        )
    })
}

impl ArchiveConfig {
    /// `None` only when the job is switched off (`LANKA_ARCHIVE_ENABLED=0`). A
    /// missing `LANKA_ARCHIVE_GITHUB_TOKEN` leaves `token` empty: no mirror.
    #[must_use]
    pub fn from_env(store_root: &Path) -> Option<Self> {
        if !enabled() {
            return None;
        }
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let extra_parent =
            var("LANKA_ARCHIVE_EXTRA_DIR").map_or_else(|| store_root.join(".."), PathBuf::from);
        Some(Self {
            extra: parse_extra(
                var("LANKA_ARCHIVE_EXTRA").as_deref().unwrap_or_default(),
                &extra_parent,
            ),
            token: var("LANKA_ARCHIVE_GITHUB_TOKEN").map(|t| t.trim().to_owned()),
            repo: var("LANKA_ARCHIVE_REPO").unwrap_or_else(|| DEFAULT_REPO.to_owned()),
            dir: var("LANKA_ARCHIVE_DIR").map_or_else(
                || store_root.join("..").join("archive-gazettes"),
                PathBuf::from,
            ),
            collection: var("LANKA_ARCHIVE_COLLECTION")
                .unwrap_or_else(|| DEFAULT_COLLECTION.to_owned()),
            autoprune: var("LANKA_ARCHIVE_AUTOPRUNE").is_some_and(|v| truthy(&v)),
            cache_age: parse_cache_days(var("LANKA_STORE_CACHE_DAYS").as_deref()),
            cache_max_bytes: parse_cache_max_bytes(var("LANKA_STORE_CACHE_MAX_GB").as_deref()),
            sources_repo: var("LANKA_ARCHIVE_SOURCES_REPO")
                .unwrap_or_else(|| crate::srcarchive::DEFAULT_REPO.to_owned()),
            sources_dir: var("LANKA_ARCHIVE_SOURCES_DIR").map_or_else(
                || store_root.join("..").join("archive-sources"),
                PathBuf::from,
            ),
            private_repo: var(ENV_PRIVATE_REPO).map(|r| r.trim().to_owned()),
            private_dir: var(ENV_PRIVATE_DIR).map_or_else(
                || store_root.join("..").join("archive-private"),
                PathBuf::from,
            ),
            snapshot: SnapshotSettings::from_env(),
        })
    }

    /// Reusable private-archive config for T5 and T6, or `None` when
    /// `LANKA_ARCHIVE_PRIVATE_REPO` is unset/empty.
    #[must_use]
    pub fn private_archive(&self) -> Option<PrivateRepoConfig> {
        self.private_repo.as_ref().map(|repo| PrivateRepoConfig {
            repo: repo.clone(),
            dir: self.private_dir.clone(),
            token: self.token.clone(),
            gh_bin: std::env::var("LANKA_GH_BIN")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| "gh".to_owned()),
        })
    }

    /// Validates that the private archive repository and local clone directory
    /// do not collide or overlap with any public archive (sources, gazettes, or
    /// extra collections).
    pub fn validate_private_archive(&self) -> Result<()> {
        let Some(priv_repo) = self.private_repo.as_deref() else {
            return Ok(());
        };
        let same_as_public = priv_repo == self.sources_repo
            || priv_repo == self.repo
            || self.extra.iter().any(|(_, r, _)| r == priv_repo);
        anyhow::ensure!(
            !same_as_public,
            "refusing private archive {priv_repo}: matches a configured public archive repository"
        );
        let mut public_dirs: Vec<(&str, &Path)> = vec![
            ("sources", self.sources_dir.as_path()),
            ("gazettes", self.dir.as_path()),
        ];
        for (col, _, dir) in &self.extra {
            public_dirs.push((col.as_str(), dir.as_path()));
        }
        validate_private_dir_disjoint(&self.private_dir, &public_dirs)
    }
}

/// `lk-gazette-weekly=owner/archive-gazettes-weekly,lk-acts=owner/archive-acts`:
/// the extra collections with their repositories. An entry without a valid
/// `collection=owner/name` is ignored (the job logs it), so a typo cannot push a
/// collection into another collection's repository.
#[must_use]
pub fn parse_extra(spec: &str, parent: &Path) -> Vec<(String, String, PathBuf)> {
    lanka_core::health::parse_archive_extra(spec)
        .into_iter()
        .map(|(collection, repo, name)| (collection, repo, parent.join(name)))
        .collect()
}

/// The time of day the scheduler enqueues the job; `None` when the job is off
/// (`LANKA_ARCHIVE_ENABLED=0`). The GitHub token does not matter here.
#[must_use]
pub fn schedule_from_env() -> Option<NaiveTime> {
    enabled().then(|| {
        std::env::var("LANKA_ARCHIVE_AT")
            .ok()
            .and_then(|v| NaiveTime::parse_from_str(v.trim(), "%H:%M").ok())
            .or_else(|| NaiveTime::from_hms_opt(1, 30, 0))
            .unwrap_or_default()
    })
}

/// Extracts proven per run (each proof reruns a connector's extraction).
const PROVE_PER_RUN: usize = 5;

/// How far back the daily job reads Governor and Chief Secretary notices: a
/// gazette can be published weeks after the day it takes effect.
const PLACE_OFFICE_DAYS: i64 = 60;

/// What one collection's run reports: the JSON, how many PDFs failed to
/// mirror, and the first error.
struct CollectionRun {
    out: Value,
    failed: usize,
    first_error: Option<String>,
}

/// The steps of one collection: incremental harvest, fetch and text of the new
/// files, kinds and excerpts, mirror of the PDFs and text to its repository,
/// optional prune of what GitHub now holds.
async fn run_collection(
    pool: &PgPool,
    store: &dyn BlobStore,
    cfg: &ArchiveConfig,
    env: Option<&Env<'_>>,
    collection: &str,
    repo: &str,
    dir: &Path,
) -> Result<CollectionRun> {
    let h = harvest::run(
        pool,
        store,
        collection,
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
        collection,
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
                    collection,
                    &excerpts::Options::default(),
                )
                .await
            }
            .await,
        ),
        None => None,
    };

    // government linked to places (13 §2.5): the issuing body of the new
    // gazettes and the Governor and Chief Secretary notices among them, read
    // while their text is still on the server. Derived data: a failure here
    // must not stop the archive, the next run (or the CLI) derives it again.
    let places: Option<Result<Value>> = if collection == DEFAULT_COLLECTION {
        Some(
            async {
                use crate::civic::place_run;
                let issuers = place_run::issuers(pool, false).await?;
                let since =
                    chrono::Utc::now().date_naive() - chrono::Duration::days(PLACE_OFFICE_DAYS);
                let rows = place_run::extract(
                    pool,
                    store,
                    &place_run::ExtractOptions {
                        doc: None,
                        since: Some(since),
                    },
                )
                .await?;
                let built = place_run::build(pool).await?;
                Ok(json!({
                    "issuers_derived": issuers.derived, "office_rows": rows.rows,
                    "office_rows_waiting": built.rows_waiting, "tenures": built.tenures,
                }))
            }
            .await,
        )
    } else {
        None
    };

    // the GitHub mirror needs a token; without one it is skipped, not failed
    let m = match &cfg.token {
        Some(token) => {
            let mut opts = MirrorOptions::new(dir);
            opts.github_repo = repo.to_owned();
            opts.token = Some(token.clone());
            Some(
                mirror::run(pool, store, collection, &opts)
                    .await
                    .context("mirror")?,
            )
        }
        None => None,
    };

    let mut out = json!({
        "harvest": h, "text": t,
        "mirror": m.as_ref().map_or_else(|| json!({ "skipped": "no_token" }), |m| json!(m)),
    });
    match places {
        None => {}
        Some(Ok(p)) => out["places"] = p,
        Some(Err(e)) => {
            tracing::warn!(error = %format!("{e:#}"), "government-to-places derivation failed");
            out["places"] = json!({ "error": format!("{e:#}") });
        }
    }
    match &ex {
        Some(Ok(ex)) => {
            out["excerpts"] = json!({
                "documents": ex.documents, "classified": ex.classified, "promoted": ex.promoted,
                "excerpts_stored": ex.excerpts_stored, "failed": ex.failed,
            });
        }
        Some(Err(e)) => {
            tracing::warn!(error = %format!("{e:#}"), collection, "search excerpts failed");
            out["excerpts"] = json!({ "error": format!("{e:#}") });
        }
        None => {}
    }
    // a prune trusts GitHub's verification, so it needs the mirror to have run
    if let (true, Some(m)) = (cfg.autoprune, m.as_ref()) {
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
                collection,
                &PruneOptions {
                    skip_pdf: months.is_empty(),
                    months: if months.is_empty() {
                        text_months
                    } else {
                        months
                    },
                    text: true,
                    older_than: Some(cfg.cache_age),
                    keep_bytes: Some(cfg.cache_max_bytes),
                    ..PruneOptions::default()
                },
            )
            .await
            .context("prune")?;
            out["prune"] = serde_json::to_value(&p)?;
        }
    }
    Ok(CollectionRun {
        out,
        failed: m.as_ref().map_or(0, |m| m.failed),
        first_error: m.as_ref().and_then(|m| m.errors.first().cloned()),
    })
}

/// Incremental harvest, fetch and text of the new files, mirror of the PDFs and
/// text (all GitHub steps are skipped without a token), mirror of the dataset source files, optional prune of what GitHub now
/// holds. `env` is needed only to prove and prune extracts. The configured
/// extra collections (weekly gazettes, acts, bills) run after the primary one,
/// each to its own repository; a failure of one is reported and fails the job
/// at the end, but never stops the others.
pub async fn run_job(
    pool: &PgPool,
    store: &dyn BlobStore,
    cfg: &ArchiveConfig,
    env: Option<&Env<'_>>,
) -> Result<Value> {
    let primary =
        run_collection(pool, store, cfg, env, &cfg.collection, &cfg.repo, &cfg.dir).await?;
    let mut out = primary.out;
    let (m_failed, m_first_error) = (primary.failed, primary.first_error);

    let mut extra_errors: Vec<String> = Vec::new();
    let mut extra_failed = 0usize;
    if !cfg.extra.is_empty() {
        out["collections"] = json!({});
    }
    for (collection, repo, dir) in &cfg.extra {
        match run_collection(pool, store, cfg, env, collection, repo, dir).await {
            Ok(r) => {
                extra_failed += r.failed;
                if r.failed > 0 {
                    extra_errors.push(format!(
                        "{collection}: {} PDFs failed ({})",
                        r.failed,
                        r.first_error.as_deref().unwrap_or("")
                    ));
                }
                out["collections"][collection] = r.out;
            }
            Err(e) => {
                let msg = format!("{e:#}");
                tracing::warn!(error = %msg, collection, "archive of an extra collection failed");
                out["collections"][collection] = json!({ "error": msg });
                extra_errors.push(format!("{collection}: {msg}"));
            }
        }
    }

    // dataset source files after the ingests, only where the licence allows it
    let Some(token) = cfg.token.as_ref() else {
        out["sources"] = json!({ "skipped": "no_token" });
        out["sweep"] = json!({ "skipped": "no_token" });
        // the snapshot writes to GitHub too: reported, never run, without a token
        out["snapshot"] = if cfg.snapshot.every.is_some() {
            json!({ "skipped": "no_token" })
        } else {
            json!({ "skipped": "off" })
        };
        anyhow::ensure!(
            m_failed == 0 && extra_errors.is_empty(),
            "extra collections: {}",
            extra_errors.join("; ")
        );
        return Ok(out);
    };
    let mut sopts = SourcesOptions::new(&cfg.sources_dir);
    sopts.github_repo.clone_from(&cfg.sources_repo);
    sopts.token = Some(token.clone());
    // a failure here (the repository missing, GitHub down) must not hide the gazette results
    let s = match srcmirror::run(pool, store, &sopts).await {
        Ok(s) => s,
        Err(e) => {
            let msg = format!("{e:#}");
            out["sources"] = json!({ "error": msg });
            anyhow::ensure!(
                m_failed == 0,
                "mirror: {m_failed} PDFs failed ({}); sources mirror failed: {msg}",
                m_first_error.as_deref().unwrap_or("")
            );
            anyhow::bail!("sources mirror: {msg}");
        }
    };
    out["sources"] = json!({
        "selected": s.selected, "uploaded": s.uploaded, "adopted": s.adopted,
        "failed": s.failed, "message": s.message,
    });
    let mut private_failed = 0usize;
    let mut private_errors: Vec<String> = Vec::new();
    if let Some(priv_cfg) = cfg.private_archive() {
        if let Err(e) = cfg.validate_private_archive() {
            let msg = format!("{e:#}");
            out["sources_private"] = json!({ "error": msg });
            private_failed += 1;
            private_errors.push(msg);
        } else {
            let mut popts = SourcesOptions::private(&priv_cfg.dir, &priv_cfg.repo);
            popts.gh_bin.clone_from(&priv_cfg.gh_bin);
            popts.token = Some(token.clone());
            match srcmirror::run(pool, store, &popts).await {
                Ok(ps) => {
                    private_failed += ps.failed;
                    if let Some(err) = ps.errors.first() {
                        private_errors.push(format!("sources_private: {err}"));
                    }
                    out["sources_private"] = json!({
                        "selected": ps.selected, "uploaded": ps.uploaded, "adopted": ps.adopted,
                        "failed": ps.failed, "message": ps.message,
                    });
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    tracing::warn!(error = %msg, repo = %priv_cfg.repo, "private sources mirror failed");
                    out["sources_private"] = json!({ "error": msg });
                    private_failed += 1;
                    private_errors.push(format!("sources_private: {msg}"));
                }
            }

            let mut eopts = extracts::MirrorOptions::new(&priv_cfg.repo);
            eopts.repo_dir = Some(priv_cfg.dir.clone());
            eopts.gh_bin.clone_from(&priv_cfg.gh_bin);
            eopts.token = Some(token.clone());
            match extracts::mirror(pool, store, &eopts).await {
                Ok(pe) => {
                    private_failed += pe.failed;
                    if let Some(err) = pe.errors.first() {
                        private_errors.push(format!("extracts_private: {err}"));
                    }
                    out["extracts_private"] = serde_json::to_value(&pe)?;
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    tracing::warn!(error = %msg, repo = %priv_cfg.repo, "private extracts mirror failed");
                    out["extracts_private"] = json!({ "error": msg });
                    private_failed += 1;
                    private_errors.push(format!("extracts_private: {msg}"));
                }
            }
        }
    }
    if cfg.autoprune {
        let p = srcprune::run(
            pool,
            store,
            &srcprune::PruneOptions {
                older_than: Some(cfg.cache_age),
                keep_bytes: Some(cfg.cache_max_bytes),
                ..srcprune::PruneOptions::default()
            },
        )
        .await
        .context("sources prune")?;
        out["sources_prune"] = serde_json::to_value(&p)?;
        let sw = prune::sweep(
            pool,
            store,
            &SweepOptions {
                dry_run: false,
                older_than: Some(cfg.cache_age),
                keep_bytes: Some(cfg.cache_max_bytes),
            },
        )
        .await
        .context("cache sweep")?;
        if !sw.errors.is_empty() {
            tracing::warn!(
                errors = sw.errors.len(),
                first = sw.errors[0].as_str(),
                "cache sweep had deletion errors"
            );
        }
        out["sweep"] = sweep_result_json(&sw)?;
        if sw.skipped.is_none()
            && let Some(env) = env
        {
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
    } else {
        out["sweep"] = json!({ "skipped": "autoprune_off" });
    }
    // the database state snapshot, last: after everything above has written its rows
    match snapshot_step(pool, cfg, token).await {
        Ok(v) => out["snapshot"] = v,
        Err(e) => {
            let msg = format!("{e:#}");
            tracing::warn!(error = %msg, "database state snapshot failed");
            out["snapshot"] = json!({ "error": msg });
            private_failed += 1;
            private_errors.push(format!("snapshot: {msg}"));
        }
    }
    let all_mirrored =
        m_failed == 0 && s.failed == 0 && private_failed == 0 && extra_errors.is_empty();
    if all_mirrored && cfg.snapshot.enabled() {
        record_files_backup(pool).await?;
    }
    anyhow::ensure!(
        all_mirrored,
        "mirror: {} PDFs, {} source files and {} private items failed ({}){}{}",
        m_failed + extra_failed,
        s.failed,
        private_failed,
        m_first_error
            .as_deref()
            .or(s.errors.first().map(String::as_str))
            .or(private_errors.first().map(String::as_str))
            .unwrap_or(""),
        if extra_errors.is_empty() {
            String::new()
        } else {
            format!("; extra collections: {}", extra_errors.join("; "))
        },
        if private_errors.is_empty() {
            String::new()
        } else {
            format!("; private archive: {}", private_errors.join("; "))
        }
    );
    Ok(out)
}

/// The store's half of a backup: every file the job had to mirror is verified
/// on GitHub, so `/v2/status` can say when that was last true. Recorded only
/// where the database snapshot runs too (a deployment that has backups).
pub async fn record_files_backup(pool: &PgPool) -> Result<()> {
    sqlx::query("INSERT INTO ops.backups (kind, ok, detail) VALUES ('store', true, $1)")
        .bind(json!({ "target": "github-archive" }))
        .execute(pool)
        .await
        .context("recording the files backup in ops.backups")?;
    Ok(())
}

/// The snapshot step of the job: `{"skipped": "off"}` while
/// `LANKA_ARCHIVE_SNAPSHOT_EVERY` is empty, `{"skipped": "no_private_repo"}`
/// without `LANKA_ARCHIVE_PRIVATE_REPO`, otherwise the [`snapshot::SnapshotReport`]
/// (which may itself say `not_due` or `insufficient_disk`). An error fails the job.
pub async fn snapshot_step(pool: &PgPool, cfg: &ArchiveConfig, token: &str) -> Result<Value> {
    snapshot_step_with(pool, cfg, token, None).await
}

/// [`snapshot_step`] with the GitHub side supplied (tests use a double).
pub async fn snapshot_step_with(
    pool: &PgPool,
    cfg: &ArchiveConfig,
    token: &str,
    gh: Option<&dyn crate::docs::gh::Gh>,
) -> Result<Value> {
    let set = &cfg.snapshot;
    if let Some(bad) = &set.invalid {
        anyhow::bail!("{bad}");
    }
    let Some(every) = set.every else {
        return Ok(json!({ "skipped": "off" }));
    };
    let Some(priv_cfg) = cfg.private_archive() else {
        return Ok(json!({ "skipped": "no_private_repo" }));
    };
    cfg.validate_private_archive()?;
    let db_url = set.db_url.as_deref().context(
        "no database URL for the snapshot: set LANKA_ARCHIVE_SNAPSHOT_DATABASE_URL or DATABASE_URL",
    )?;
    let mut opts = SnapshotOptions::new(db_url, &priv_cfg.repo, &std::env::temp_dir());
    opts.every = Some(every);
    opts.keep = set.keep;
    let rep = match gh {
        Some(gh) => snapshot::snapshot_with(pool, gh, &opts).await?,
        None => {
            let mut p = priv_cfg.clone();
            p.token = Some(token.to_owned());
            snapshot::snapshot_with(pool, &p.gh(80, 500), &opts).await?
        }
    };
    Ok(serde_json::to_value(&rep)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_collections_each_get_their_own_repository() {
        let parent = Path::new("/srv/lanka");
        let x = parse_extra(
            "lk-gazette-weekly=lanka-data-layer/archive-gazettes-weekly, lk-acts=lanka-data-layer/archive-acts",
            parent,
        );
        assert_eq!(
            x,
            vec![
                (
                    "lk-gazette-weekly".to_owned(),
                    "lanka-data-layer/archive-gazettes-weekly".to_owned(),
                    PathBuf::from("/srv/lanka/archive-gazettes-weekly")
                ),
                (
                    "lk-acts".to_owned(),
                    "lanka-data-layer/archive-acts".to_owned(),
                    PathBuf::from("/srv/lanka/archive-acts")
                ),
            ]
        );
        // typos are dropped, never guessed; a repository serves one collection
        assert!(parse_extra("", parent).is_empty());
        assert!(parse_extra("lk-acts", parent).is_empty());
        assert!(parse_extra("lk-acts=archive-acts", parent).is_empty());
        assert!(parse_extra("=a/b", parent).is_empty());
        let dup = parse_extra("lk-acts=a/x,lk-bills=a/x,lk-acts=a/y", parent);
        assert_eq!(dup.len(), 1);
    }

    #[test]
    fn the_job_is_on_unless_switched_off() {
        assert!(enabled_value(None) && enabled_value(Some("")) && enabled_value(Some("1")));
        assert!(!enabled_value(Some("0")) && !enabled_value(Some(" False ")));
        assert!(!enabled_value(Some("off")) && !enabled_value(Some("no")));
    }

    #[test]
    fn flags_read_as_booleans() {
        assert!(truthy("1") && truthy(" true ") && truthy("on"));
        assert!(!truthy("0") && !truthy("") && !truthy("off"));
    }

    #[test]
    fn cache_settings_use_approved_defaults_and_reject_bad_values() {
        assert_eq!(parse_cache_days(None), Duration::from_secs(2 * 86_400));
        assert_eq!(parse_cache_days(Some("0")), Duration::ZERO);
        assert_eq!(
            parse_cache_days(Some(" 7 ")),
            Duration::from_secs(7 * 86_400)
        );
        assert_eq!(
            parse_cache_days(Some("-1")),
            Duration::from_secs(2 * 86_400)
        );
        assert_eq!(
            parse_cache_days(Some("abc")),
            Duration::from_secs(2 * 86_400)
        );

        let two_gib = 2 * 1024 * 1024 * 1024;
        assert_eq!(parse_cache_max_bytes(None), two_gib);
        assert_eq!(parse_cache_max_bytes(Some("0")), 0);
        assert_eq!(parse_cache_max_bytes(Some("0.5")), 512 * 1024 * 1024);
        assert_eq!(parse_cache_max_bytes(Some("-2")), two_gib);
        assert_eq!(parse_cache_max_bytes(Some("NaN")), two_gib);
    }

    #[test]
    fn private_archive_is_none_when_repo_unset() {
        let mut cfg = ArchiveConfig {
            token: Some("tok".to_owned()),
            repo: DEFAULT_REPO.to_owned(),
            dir: PathBuf::from("/store/archive-gazettes"),
            collection: DEFAULT_COLLECTION.to_owned(),
            extra: Vec::new(),
            autoprune: false,
            cache_age: Duration::from_secs(2 * SECS_PER_DAY),
            cache_max_bytes: 2 * 1024 * 1024 * 1024,
            sources_repo: crate::srcarchive::DEFAULT_REPO.to_owned(),
            sources_dir: PathBuf::from("/store/archive-sources"),
            private_repo: None,
            private_dir: PathBuf::from("/store/archive-private"),
            snapshot: SnapshotSettings::default(),
        };
        assert!(cfg.private_archive().is_none());

        cfg.private_repo = Some("lanka-data-layer/archive-private".to_owned());
        let p = cfg.private_archive().expect("private config");
        assert_eq!(p.repo, "lanka-data-layer/archive-private");
        assert_eq!(p.dir, PathBuf::from("/store/archive-private"));
        assert_eq!(p.token.as_deref(), Some("tok"));
        cfg.validate_private_archive()
            .expect("distinct private repo and dir");

        // Pointing private_dir at sources_dir, inside it, above it, or at gazettes dir is refused.
        for bad_dir in [
            PathBuf::from("/store/archive-sources"),
            PathBuf::from("/store/archive-sources/sub"),
            PathBuf::from("/store"),
            PathBuf::from("/store/archive-gazettes"),
            PathBuf::from("/store/archive-gazettes/sub"),
        ] {
            let mut bad = cfg.clone();
            bad.private_dir = bad_dir.clone();
            let err = bad
                .validate_private_archive()
                .expect_err("overlapping private dir must be refused");
            assert!(
                format!("{err:#}").contains("overlaps"),
                "dir {}: {err:#}",
                bad_dir.display()
            );
        }
    }

    #[test]
    fn debug_output_redacts_the_token_and_the_snapshot_password() {
        let cfg = ArchiveConfig {
            token: Some("ghp_SECRET_TOKEN".to_owned()),
            repo: DEFAULT_REPO.to_owned(),
            dir: PathBuf::from("/store/archive-gazettes"),
            collection: DEFAULT_COLLECTION.to_owned(),
            extra: Vec::new(),
            autoprune: false,
            cache_age: Duration::from_secs(2 * SECS_PER_DAY),
            cache_max_bytes: 1,
            sources_repo: crate::srcarchive::DEFAULT_REPO.to_owned(),
            sources_dir: PathBuf::from("/store/archive-sources"),
            private_repo: Some("o/archive-private".to_owned()),
            private_dir: PathBuf::from("/store/archive-private"),
            snapshot: SnapshotSettings::from_values(
                Some("P7D"),
                None,
                Some("postgres://lanka_snapshot:s3cr3t-pw@db:5432/lanka?password=also-s3cr3t"),
            ),
        };
        let d = format!("{cfg:?}");
        for secret in ["ghp_SECRET_TOKEN", "s3cr3t-pw", "also-s3cr3t"] {
            assert!(!d.contains(secret), "{secret} in {d}");
        }
        assert!(
            d.contains("lanka_snapshot") && d.contains("db:5432/lanka"),
            "{d}"
        );
        assert!(d.contains("o/archive-private"), "{d}");
    }

    #[test]
    fn sweep_result_json_reports_skipped_reason_or_full_report() {
        let skipped = prune::SweepReport {
            skipped: Some(prune::SKIP_STORE_NOT_READY.to_owned()),
            ..prune::SweepReport::default()
        };
        assert_eq!(
            sweep_result_json(&skipped).expect("json"),
            json!({ "skipped": "store_not_ready" })
        );

        let ran = prune::SweepReport {
            candidates: 4,
            pruned: 2,
            ..prune::SweepReport::default()
        };
        let v = sweep_result_json(&ran).expect("json");
        assert!(v.get("skipped").is_none());
        assert_eq!(v["pruned"], 2);
        assert_eq!(v["candidates"], 4);
    }
}
