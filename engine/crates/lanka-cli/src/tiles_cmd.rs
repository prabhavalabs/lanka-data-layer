//! `lanka tiles build | status | list` (WP-04): vector tilesets from the
//! current release (05 §9). Builds are skipped when their inputs are
//! unchanged; on the server the worker runs the same build as a `tiles` job
//! after every release train (`LANKA_TILES_BUILD=1`), then removes old
//! builds past the retention (`lanka tiles prune` by hand).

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
        /// Leave the `dem` tileset out, with a warning, when the elevation
        /// grid file it is built from is missing from the store (a rebuild
        /// that skipped the raster sources). Without it the other tilesets
        /// are still built, `dem` is reported as failed (`missing_input`,
        /// its previous build stays current) and the command exits non-zero.
        #[arg(long)]
        skip_missing_dem: bool,
    },
    /// Which tilesets a build would rebuild, and why (reads only).
    Status {
        /// Only the tilesets that need a build.
        #[arg(long)]
        stale: bool,
    },
    /// The newest build of every tileset.
    List,
    /// Remove old builds (rows and files): keeps each tileset's current
    /// build, the `LANKA_TILES_KEEP_PREVIOUS` builds before it (default 1)
    /// and every build superseded less than `LANKA_TILES_KEEP_DAYS` ago
    /// (default 7, at least a day and five minutes).
    Prune {
        /// Report what would go; change nothing.
        #[arg(long)]
        dry_run: bool,
        /// Print the full report as JSON.
        #[arg(long)]
        json: bool,
    },
}

pub async fn run(g: &Global, cmd: TilesCmd) -> Result<()> {
    match cmd {
        TilesCmd::Build {
            tilesets,
            force,
            skip_missing_dem,
        } => {
            let dir = find_registry(g.registry.as_deref())?;
            let reg = Registry::load(&dir)?;
            let profile = load_profile(g, &dir)?;
            let pool = pool(g, PoolRole::Ingest).await?;
            let st = store(g, &dir);
            let opts = lanka_export::tiles::BuildOptions {
                skip_missing_dem,
                ..lanka_export::tiles::BuildOptions::default()
            };
            let report = lanka_export::tiles::build_all_with(
                &pool, &st, &reg, &profile, &tilesets, force, &opts,
            )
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
        TilesCmd::Prune { dry_run, json } => {
            let dir = find_registry(g.registry.as_deref())?;
            let pool = pool(g, PoolRole::Ingest).await?;
            let st = store(g, &dir);
            let r = lanka_export::tile_retention::Retention::from_env();
            let report = lanka_export::tile_retention::prune(&pool, &st, &r, dry_run).await?;
            if json {
                return print_json(&report);
            }
            let verb = if dry_run { "would remove" } else { "removed" };
            for p in &report.pruned {
                println!(
                    "{verb} {}/{} ({}, {:.1} MB)",
                    p.id,
                    p.sha16,
                    serde_json::to_value(p.file)?.as_str().unwrap_or("?"),
                    mb(p.bytes)
                );
            }
            for x in &report.refused {
                println!(
                    "left alone {}/{} at {}: {}",
                    x.id, x.sha16, x.path, x.reason
                );
            }
            println!(
                "{} of {} builds {verb}, {:.1} MB {}; {} kept (keep previous {}, grace {} h)",
                report.pruned.len(),
                report.builds,
                mb(report.bytes_freed),
                if dry_run { "would be freed" } else { "freed" },
                report.kept,
                r.keep_previous,
                r.grace.as_secs() / 3600
            );
            Ok(())
        }
    }
}

#[allow(clippy::cast_precision_loss)]
fn mb(bytes: u64) -> f64 {
    bytes as f64 / 1e6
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
/// stale tileset (or the payload's `only`), then
/// [`lanka_export::tile_retention::prune`] (`LANKA_TILES_PRUNE`, default on);
/// the result carries both (`prune.bytes_freed`). Fails, listing them, when
/// any tileset failed; those keep their previous build.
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
            let mut v = serde_json::to_value(&report)?;
            // Old builds go after every run, also when a tileset failed:
            // only non-current builds are removed, and a disk too full to
            // build is when the space is needed. A failed prune does not
            // fail the job (the builds are published).
            if lanka_export::tile_retention::enabled_from_env() {
                let retention = lanka_export::tile_retention::Retention::from_env();
                let pruned =
                    lanka_export::tile_retention::prune(&r.pool, &r.store, &retention, false).await;
                if let Some(o) = v.as_object_mut() {
                    match pruned {
                        Ok(p) => {
                            o.insert("prune".into(), serde_json::to_value(&p)?);
                        }
                        Err(e) => {
                            let error = format!("{e:#}");
                            tracing::error!(error = %error, "old tile builds not pruned");
                            o.insert("prune_error".into(), serde_json::json!(error));
                        }
                    }
                }
            }
            if report.failed.is_empty() {
                Ok(v)
            } else {
                anyhow::bail!(
                    "{} tileset(s) not built, their previous builds stay current: {}; built: [{}]{}",
                    report.failed.len(),
                    report
                        .failed
                        .iter()
                        .map(|f| format!("{}: {}", f.id, f.error))
                        .collect::<Vec<_>>()
                        .join("; "),
                    report.built().join(", "),
                    v.get("prune")
                        .map(|p| format!(
                            "; pruned {} old build(s), {} bytes freed",
                            p["pruned"].as_array().map_or(0, Vec::len),
                            p["bytes_freed"].as_u64().unwrap_or(0)
                        ))
                        .unwrap_or_default()
                )
            }
        })
    })
}
