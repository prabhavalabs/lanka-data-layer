//! `lanka archive export-state | import-state | status | prunable-keys`
//! (ADR 0028 and 0029, 07 §9.11): moves the "verified on GitHub" state from
//! the owner's database to production, and feeds the clean-up scripts.

use std::io::BufWriter;
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Subcommand, ValueEnum};
use flate2::Compression;
use flate2::write::GzEncoder;
use lanka_core::db::PoolRole;
use lanka_ingest::archive_state::{self, KeyKind, State};

use crate::{Global, find_registry, pool, print_json, store};

#[derive(Clone, Copy, ValueEnum)]
pub enum KindArg {
    Pdf,
    Text,
}

#[derive(Subcommand)]
pub enum ArchiveCmd {
    /// Write the archive verification state of this database (gazette PDF and
    /// text mirror, source file mirror, extract proofs, with each row's hash)
    /// as JSON lines; gzip when `--out` ends in `.gz`. Read-only.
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
    }
}
