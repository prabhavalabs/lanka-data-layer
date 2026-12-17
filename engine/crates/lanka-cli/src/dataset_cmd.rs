//! `lanka dataset withdraw | restore` (migration 0032): stop serving a
//! published dataset, or serve it again, without deleting anything.

use anyhow::Result;
use clap::Subcommand;
use lanka_core::db::PoolRole;
use lanka_ingest::withdraw;

use crate::{Global, find_registry, pool, print_json, store};

#[derive(Subcommand)]
pub enum DatasetCmd {
    /// Withdraw a published dataset: it leaves every listing and its
    /// endpoints, indicators, tilesets and stored analyses answer 410 Gone
    /// with the reason, at once (servers reload on NOTIFY). Its own published
    /// files (tiles/<tileset>/, datasets/<id>/) move to withheld/<id>/ in the
    /// store, out of nginx's /dl. Versions, releases, observations, features
    /// and archived files are kept; `restore` undoes it. Run it on every
    /// machine whose store nginx serves: a re-run withholds what is left.
    Withdraw {
        id: String,
        /// Why (shown to API clients in the 410 answer).
        #[arg(long)]
        reason: String,
        /// Who withdraws it (recorded with the reason).
        #[arg(long, env = "USER")]
        by: String,
        /// Report what would change; change nothing.
        #[arg(long)]
        dry_run: bool,
        /// Change the catalogue only, move no file. Without it, a store that
        /// holds none of the dataset's tileset builds is refused as the wrong
        /// store directory.
        #[arg(long)]
        no_files: bool,
    },
    /// Serve a withdrawn dataset again, from the current release, its
    /// withheld files moved back.
    Restore {
        id: String,
        /// Why (recorded).
        #[arg(long)]
        reason: Option<String>,
        /// Who restores it (recorded).
        #[arg(long, env = "USER")]
        by: String,
        /// Report what would change; change nothing.
        #[arg(long)]
        dry_run: bool,
        /// Change the catalogue only, move no file. Without it, a store that
        /// holds none of the dataset's tileset builds is refused as the wrong
        /// store directory.
        #[arg(long)]
        no_files: bool,
    },
}

pub async fn run(g: &Global, cmd: DatasetCmd) -> Result<()> {
    let pool = pool(g, PoolRole::Ingest).await?;
    let st = store(g, &find_registry(g.registry.as_deref())?);
    let report = match cmd {
        DatasetCmd::Withdraw {
            id,
            reason,
            by,
            dry_run,
            no_files,
        } => {
            let opts = withdraw::Options { dry_run, no_files };
            withdraw::withdraw_with(&pool, st.root(), &id, &reason, &by, opts).await?
        }
        DatasetCmd::Restore {
            id,
            reason,
            by,
            dry_run,
            no_files,
        } => {
            let opts = withdraw::Options { dry_run, no_files };
            withdraw::restore_with(&pool, st.root(), &id, reason.as_deref(), &by, opts).await?
        }
    };
    if report.no_files {
        eprintln!("note: --no-files: no file in {} was moved", report.store);
    } else {
        eprintln!("store: {}", report.store);
    }
    for w in &report.warnings {
        eprintln!("warning: {w}");
    }
    print_json(&report)
}
