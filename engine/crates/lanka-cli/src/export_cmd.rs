//! `lanka export build` (operator, 06 §5–6): the bulk downloads of a
//! release — per-dataset files under `<store>/datasets/`, the manifest and
//! changelog under `<store>/releases/<data_version>/` — and the release
//! hook that builds them after a train.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use clap::Subcommand;
use lanka_core::db::PoolRole;
use lanka_export::datasets::{self, BuildOpts};
use lanka_store::FsStore;
use sqlx::PgPool;

use crate::{Global, find_registry, pool, print_json, store};

#[derive(Subcommand)]
pub enum ExportCmd {
    /// Build the per-dataset files of a release and its manifest. Dataset
    /// versions already exported are kept (exports are per dsv, once).
    Build {
        /// The release (`data_version`); default the current one.
        #[arg(long)]
        release: Option<String>,
        /// Only (re)build these datasets (repeatable); the manifest still
        /// covers the whole release.
        #[arg(long = "dataset")]
        datasets: Vec<String>,
        /// Re-hash existing directories instead of trusting their sizes.
        #[arg(long)]
        verify: bool,
        /// Rebuild directories that are already complete.
        #[arg(long)]
        force: bool,
    },
}

/// The store root: `--store-dir` / `LANKA_STORE_DIR`, else the default
/// beside the registry.
fn export_store(g: &Global) -> Result<FsStore> {
    match &g.store_dir {
        Some(d) => Ok(FsStore::new(d)),
        None => Ok(store(g, &find_registry(g.registry.as_deref())?)),
    }
}

pub async fn run(g: &Global, cmd: ExportCmd) -> Result<()> {
    match cmd {
        ExportCmd::Build {
            release,
            datasets: only,
            verify,
            force,
        } => {
            let st = export_store(g)?;
            let pool = pool(g, PoolRole::Ingest).await?;
            let report = datasets::build(
                &pool,
                &st,
                &BuildOpts {
                    release,
                    datasets: only,
                    verify,
                    force,
                },
            )
            .await?;
            print_json(&report)?;
            anyhow::ensure!(
                report.failed == 0,
                "{} dataset export(s) failed",
                report.failed
            );
        }
    }
    Ok(())
}

/// After `lanka release cut` released something: build its downloads. A
/// failure is a warning, never an error of the cut (retried by the next
/// build or the worker).
pub async fn after_cut(g: &Global, pool: &PgPool) {
    if !hook_enabled() {
        return;
    }
    match export_store(g) {
        Ok(st) => {
            if let Some(r) = datasets::after_release(pool, &st).await {
                eprintln!(
                    "downloads: release {} manifest {} ({} dataset(s), {} failed)",
                    r.release.as_deref().unwrap_or("-"),
                    r.manifest.as_deref().unwrap_or("-"),
                    r.datasets.len(),
                    r.failed
                );
            } else {
                eprintln!("warning: downloads not built (see log); `lanka export build` retries");
            }
        }
        Err(e) => eprintln!("warning: downloads not built: {e:#}"),
    }
}

/// `LANKA_EXPORT_ON_RELEASE=0` turns the release hooks off.
fn hook_enabled() -> bool {
    !std::env::var("LANKA_EXPORT_ON_RELEASE")
        .is_ok_and(|v| matches!(v.as_str(), "0" | "false" | "off"))
}

/// The worker's export loop (batch lane): catch-up at start, then on every
/// release notification and hourly. `None` when disabled.
pub fn spawn_watch(pool: &PgPool, store_root: PathBuf) -> Option<tokio::task::JoinHandle<()>> {
    if !hook_enabled() {
        return None;
    }
    let pool = pool.clone();
    Some(tokio::spawn(datasets::watch_releases(
        pool,
        FsStore::new(store_root),
        Duration::from_secs(3600),
        std::future::pending::<()>(),
    )))
}
