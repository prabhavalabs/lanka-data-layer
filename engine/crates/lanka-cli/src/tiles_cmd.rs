//! `lanka tiles build | status | list` (WP-04): vector tilesets from the
//! current release (05 §9). Builds are skipped when their inputs are
//! unchanged; on the server the worker runs the same build as a `tiles` job
//! after every release train (`LANKA_TILES_BUILD=1`).

use anyhow::Result;
use clap::Subcommand;
use lanka_core::db::PoolRole;
use lanka_ingest::Registry;

use crate::{Global, find_registry, load_profile, pool, print_json, store};

#[derive(Subcommand)]
pub enum TilesCmd {
    /// Build (or skip when unchanged) the admin tileset and every features
    /// dataset's tileset declared with `tiles:` in the registry. One build
    /// runs at a time; a tileset that fails keeps its previous build, the
    /// others are still built, and the command then exits non-zero.
    Build {
        /// Only these tilesets (repeatable).
        #[arg(long = "tileset")]
        tilesets: Vec<String>,
        /// Rebuild even when the inputs are unchanged.
        #[arg(long)]
        force: bool,
    },
    /// Which tilesets a build would rebuild, and why (reads only).
    Status {
        /// Only the tilesets that need a build.
        #[arg(long)]
        stale: bool,
    },
    /// The newest build of every tileset.
    List,
}

pub async fn run(g: &Global, cmd: TilesCmd) -> Result<()> {
    match cmd {
        TilesCmd::Build { tilesets, force } => {
            let dir = find_registry(g.registry.as_deref())?;
            let reg = Registry::load(&dir)?;
            let profile = load_profile(g, &dir)?;
            let pool = pool(g, PoolRole::Ingest).await?;
            let st = store(g, &dir);
            let report =
                lanka_export::tiles::build_all(&pool, &st, &reg, &profile, &tilesets, force)
                    .await?;
            print_json(&report)?;
            anyhow::ensure!(
                report.failed.is_empty(),
                "{} tileset(s) not built: {}",
                report.failed.len(),
                report
                    .failed
                    .iter()
                    .map(|f| f.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            Ok(())
        }
        TilesCmd::Status { stale } => {
            let dir = find_registry(g.registry.as_deref())?;
            let reg = Registry::load(&dir)?;
            let profile = load_profile(g, &dir)?;
            let pool = pool(g, PoolRole::Ingest).await?;
            let st = store(g, &dir);
            let mut all = lanka_export::tiles::status(&pool, &st, &reg, &profile).await?;
            if stale {
                all.retain(|t| t.state != lanka_export::tiles::Staleness::Fresh);
            }
            print_json(&all)
        }
        TilesCmd::List => {
            let pool = pool(g, PoolRole::Api).await?;
            print_json(&lanka_core::features::tilesets(&pool).await?)
        }
    }
}

/// `LANKA_TILES_BUILD=1` (or `true`, `on`, `yes`): this deployment builds
/// its own tiles: the worker runs `tiles` jobs and enqueues one after every
/// release train. Off by default (a Mac without tippecanoe).
#[must_use]
pub fn server_builds_enabled() -> bool {
    std::env::var("LANKA_TILES_BUILD")
        .is_ok_and(|v| matches!(v.trim(), "1" | "true" | "on" | "yes"))
}

/// The worker's `tiles` job: [`lanka_export::tiles::build_all`] of every
/// stale tileset (or the payload's `only`). Fails, listing them, when any
/// tileset failed; those keep their previous build.
pub fn builder() -> lanka_ingest::worker::TilesBuilder {
    std::sync::Arc::new(|r: lanka_ingest::worker::TilesRequest| {
        Box::pin(async move {
            let report = lanka_export::tiles::build_all(
                &r.pool,
                &r.store,
                &r.registry,
                &r.profile,
                &r.only,
                r.force,
            )
            .await?;
            let v = serde_json::to_value(&report)?;
            if report.failed.is_empty() {
                Ok(v)
            } else {
                anyhow::bail!(
                    "{} tileset(s) not built, their previous builds stay current: {}; built: [{}]",
                    report.failed.len(),
                    report
                        .failed
                        .iter()
                        .map(|f| format!("{}: {}", f.id, f.error))
                        .collect::<Vec<_>>()
                        .join("; "),
                    report.built().join(", ")
                )
            }
        })
    })
}
