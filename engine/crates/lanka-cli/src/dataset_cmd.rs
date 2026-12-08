//! `lanka dataset withdraw | restore` (migration 0032): stop serving a
//! published dataset, or serve it again, without deleting anything.

use anyhow::Result;
use clap::Subcommand;
use lanka_core::db::PoolRole;
use lanka_ingest::withdraw;

use crate::{Global, pool, print_json};

#[derive(Subcommand)]
pub enum DatasetCmd {
    /// Withdraw a published dataset: it leaves every listing and its
    /// endpoints, indicators and tilesets answer 410 Gone with the reason, at
    /// once (servers reload on NOTIFY). Versions, releases, observations,
    /// features and archived files are kept; `restore` undoes it.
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
    },
    /// Serve a withdrawn dataset again, from the current release.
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
    },
}

pub async fn run(g: &Global, cmd: DatasetCmd) -> Result<()> {
    let pool = pool(g, PoolRole::Ingest).await?;
    let report = match cmd {
        DatasetCmd::Withdraw {
            id,
            reason,
            by,
            dry_run,
        } => withdraw::withdraw(&pool, &id, &reason, &by, dry_run).await?,
        DatasetCmd::Restore {
            id,
            reason,
            by,
            dry_run,
        } => withdraw::restore(&pool, &id, reason.as_deref(), &by, dry_run).await?,
    };
    print_json(&report)
}
