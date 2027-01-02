//! `lanka` — the Lanka Data Layer command-line tool.
//!
//! ```text
//! lanka db migrate | set-passwords
//! lanka registry validate | sync
//! lanka ingest run <source> [--from DIR] [--force]
//! lanka ingest restandardise <source>
//! lanka ingest status
//! lanka connector test <source> [--from DIR] [--rows N] [--json] | list
//! lanka review list | approve <dsv|x<extract>> --by NAME | reject … --note TEXT
//! lanka review open <dsv|x<extract>> [--bind 127.0.0.1:8790] | evidence … | sign … | status x<extract>
//! lanka template test <id> <pdf> [--edition E] | propose <pdf> --page N …
//! lanka extract propose <source> --artifact <sha> --table <hint> (class C, operator-run)
//! lanka extract publish x<extract>   (approved class C → dataset version; B/C stay in review)
//! lanka release cut [--note TEXT] | list
//! lanka dataset withdraw <id> --reason TEXT [--by NAME] [--dry-run] | restore <id> [--reason TEXT] [--by NAME] [--dry-run]
//! lanka worker [--lane batch|interactive] [--slots 4] [--once]
//! lanka jobs list | show <id> | enqueue ingest|restandardise|release|recipe|archive|tiles … | cancel <id>
//! lanka ops tick | record-backup --kind pg|store|drill (--ok|--failed)
//! lanka serve [--bind 127.0.0.1:8601] | serve rebuild
//! lanka mcp [--api URL]       (MCP over stdio: the public server, or DATABASE_URL like serve)
//!
//! user commands (REST API by default; the database when DATABASE_URL is set and no --api):
//! lanka lookup <text|postal code|p-code|"lat,lon"> [--json] [--api URL]
//! lanka reverse <lat> <lon> [--json] | area <pcode> [--json|--md]
//! lanka series <indicator> --geo LK11,LK12 [--from P] [--to P] [--dims key:code]
//! lanka compare <series> <series> [--from P] [--to P] | related <series> | guide [topic] | connect [client]
//! lanka search <text> [--theme T] | dataset <id> | prov <obs_id>   (alias: provenance)
//! lanka geocode-csv <in.csv> --lat <col> --lon <col> [--levels 1,2,3,4] [--lang en|si|ta] [-o out.csv]
//!
//! lanka map validate <file>… | hash <file> | refs <file> | resolve <file> [--freeze] | types
//! lanka tiles build [--tileset ID]… [--force] | status [--stale] | list | prune [--dry-run] [--json]
//! lanka docs harvest <collection> [--mode incremental|sweep|files|text|gaps] [--limit N] [--since YYYY-MM-DD] [--max-pages N] [--skip-files]
//! lanka docs mirror [<collection>] --repo-dir DIR [--month YYYY-MM]... [--limit N] [--dry-run] [--concurrency 3] [--per-minute 80] [--per-hour 500]
//! lanka docs prune-local [<collection>] [--month YYYY-MM]... [--limit N] [--dry-run]
//! lanka docs status [<collection>] [--json] | search <query> [--limit N]
//! lanka civic discover | extract <doc_id>|--all | approve|reject <doc_id> --by NAME | build | show [--at YYYY-MM-DD]
//! lanka civic appointments extract --all|--doc ID | build | review [--out F] | coverage; civic persons suggest
//! lanka civic places extract --all|--doc ID | build | issuers [--all]
//! lanka grid lookups | list | parity --v1-dir DIR [--v1-geojson FILE] | reverse-check [--n 100000]
//! ```

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use lanka_core::db::{self, PoolRole};
use lanka_core::{Catalog, Profile, query};
use lanka_ingest::jobs::{self, NewJob};
use lanka_ingest::{
    Env, Registry, RunOptions, derive, implemented, publish, restandardise, run_source, scheduler,
    train, worker,
};
use lanka_store::FsStore;
use sqlx::PgPool;
use tracing_subscriber::EnvFilter;

mod answers_cmd;
mod api_client;
mod archive_cmd;
mod civic_cmd;
mod dataset_cmd;
mod doc_cmd;
mod docs_cmd;
mod export_cmd;
mod geocode_cmd;
mod grid_cmd;
mod mcp_cmd;
mod propose;
mod pull_cmd;
mod render;
mod review_cmd;
mod sources_cmd;
mod tiles_cmd;
mod user_cmd;

#[derive(Parser)]
#[command(
    name = "lanka",
    version,
    about = "Lanka Data Layer: open data for Sri Lanka at the command line, and for your AI assistant",
    after_help = "Examples:\n  lanka search potato price\n  lanka compare price.wfp_median/commodity:wfp_potatoes_local,pricetype:retail econ.cpi.ccpi_index/coicop_group:total\n  lanka guide buy-or-rent\n  lanka connect claude-code\n\nTo run the platform itself (each needs DATABASE_URL): db, registry, ingest, connector, review,\nrelease, recipe, worker, jobs, ops, serve, tiles, export, template, extract, docs, archive,\nsources, civic, grid. See lanka <command> --help."
)]
struct Cli {
    #[command(flatten)]
    global: Global,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Args)]
struct Global {
    /// Postgres URL.
    #[arg(
        long,
        env = "DATABASE_URL",
        hide_env_values = true,
        hide_default_value = true,
        global = true,
        default_value = "postgres://lanka:lanka-local-dev@127.0.0.1:55432/lanka"
    )]
    database_url: String,
    /// Registry directory (defaults to the nearest `registry/` above the working directory).
    #[arg(long, env = "LANKA_REGISTRY_DIR", global = true)]
    registry: Option<PathBuf>,
    /// Blob store root (raw artifacts, extracts, distributions). Falls back
    /// to the deprecated `LANKA_DATA_DIR`, then `<repo>/data/v2`.
    #[arg(long, env = "LANKA_STORE_DIR", global = true)]
    store_dir: Option<PathBuf>,
    /// Country profile (defaults to the only `country/*/profile.yaml` beside the registry).
    #[arg(long, env = "LANKA_COUNTRY_PROFILE", global = true)]
    profile: Option<PathBuf>,
    /// Log as JSON lines (for journald / log shippers).
    #[arg(long, env = "LANKA_LOG_JSON", global = true)]
    log_json: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// Database maintenance.
    #[command(subcommand, hide = true)]
    Db(DbCmd),
    /// Validate or sync the source/dataset registry.
    #[command(subcommand, hide = true)]
    Registry(RegistryCmd),
    /// Run connectors and inspect ingestion state.
    #[command(subcommand, hide = true)]
    Ingest(IngestCmd),
    /// Declarative connectors: dry-run a spec against fixtures or upstream.
    #[command(subcommand, hide = true)]
    Connector(ConnectorCmd),
    /// Review gate for class B/C dataset versions.
    #[command(subcommand, hide = true)]
    Review(review_cmd::ReviewCmd),
    /// Release trains: approved versions become visible in one release.
    #[command(subcommand, hide = true)]
    Release(ReleaseCmd),
    /// Derived datasets: check, list, run and explain recipes.
    #[command(subcommand, hide = true)]
    Recipe(RecipeCmd),
    /// Run the job worker: scheduler tick + executor over ops.jobs.
    #[command(hide = true)]
    Worker(WorkerArgs),
    /// Inspect and manage the job queue.
    #[command(subcommand, hide = true)]
    Jobs(JobsCmd),
    /// Operations: scheduler tick, backup records.
    #[command(subcommand, hide = true)]
    Ops(OpsCmd),
    /// Run the REST v2 server (or `serve rebuild` the serving projections).
    #[command(args_conflicts_with_subcommands = true, hide = true)]
    Serve {
        #[arg(long, env = "LANKA_BIND", default_value = "127.0.0.1:8601")]
        bind: SocketAddr,
        #[command(subcommand)]
        action: Option<ServeCmd>,
    },
    /// The MCP server for an AI assistant that starts programs (stdio): the
    /// public server's tools, or your own database's when DATABASE_URL is set.
    #[command(display_order = 7)]
    Mcp {
        /// Offline data pack (PackBackend, ADR 0015): not wired yet.
        #[arg(long, env = "LANKA_PACK", hide = true)]
        pack: Option<PathBuf>,
        #[command(flatten)]
        remote: user_cmd::Remote,
    },
    /// How to connect an AI assistant (Claude, Codex, Gemini, Cursor, VS Code).
    #[command(display_order = 6)]
    Connect(mcp_cmd::ConnectArgs),
    /// Do two series move together over time?
    #[command(display_order = 3)]
    Compare(answers_cmd::CompareArgs),
    /// What moves with a monthly series.
    #[command(display_order = 4)]
    Related(answers_cmd::RelatedArgs),
    /// How to answer a common question from the data, and what it cannot tell.
    #[command(display_order = 5)]
    Guide(answers_cmd::GuideArgs),
    /// Reverse geocode a point to admin units and the canonical grid cell.
    Reverse(user_cmd::ReverseArgs),
    /// The area profile of a p-code (JSON, or Markdown with --md).
    Area(user_cmd::AreaArgs),
    /// Resolve a place name, a postal code, a p-code or "lat,lon".
    Lookup(user_cmd::LookupArgs),
    /// The values of a series over time, for up to 25 areas.
    #[command(display_order = 2)]
    Series(user_cmd::SeriesArgs),
    /// Find series and datasets by everyday words.
    #[command(display_order = 1)]
    Search(user_cmd::SearchArgs),
    /// What a dataset holds and cannot tell: limits, sources, licences, indicators.
    ///
    /// Operators also withdraw a published dataset here (410 Gone, nothing
    /// deleted) or restore it: `lanka dataset withdraw|restore`.
    #[command(args_conflicts_with_subcommands = true)]
    Dataset {
        /// Dataset id (`dcs-census-2024-population`).
        id: Option<String>,
        /// Print the JSON document.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        remote: user_cmd::Remote,
        #[command(subcommand)]
        action: Option<dataset_cmd::DatasetCmd>,
    },
    /// Where one value came from: document, locator, verbatim value, hash.
    #[command(alias = "provenance")]
    Prov(user_cmd::ProvArgs),
    /// Append p-codes, names, postal code and match to a CSV of coordinates.
    GeocodeCsv(geocode_cmd::GeocodeArgs),
    /// Map documents (`ldl-map/1`): validate, hash, references, resolve.
    #[command(subcommand)]
    Map(MapCmd),
    /// Vector tilesets (PMTiles) from the current release.
    #[command(subcommand, hide = true)]
    Tiles(tiles_cmd::TilesCmd),
    /// Bulk downloads (operator): per-dataset files and the release manifest in the store.
    #[command(subcommand, hide = true)]
    Export(export_cmd::ExportCmd),
    /// Download a release's bulk files and verify their sha256 against its manifest (no database).
    Pull(pull_cmd::PullArgs),
    /// PDF table templates: test one against a document, propose a new one.
    #[command(subcommand, hide = true)]
    Template(doc_cmd::TemplateCmd),
    /// Class C (operator-run): propose an anchored extract from two model readings.
    #[command(subcommand, hide = true)]
    Extract(ExtractCmd),
    /// Documents archive (gazettes): harvest, status, full-text search.
    #[command(subcommand, hide = true)]
    Docs(docs_cmd::DocsCmd),
    /// Archive state: move the verified-on-GitHub record between databases.
    #[command(subcommand, hide = true)]
    Archive(archive_cmd::ArchiveCmd),
    /// Dataset source files on GitHub, and extracts rebuilt on demand (ADR 0029).
    #[command(subcommand, hide = true)]
    Sources(sources_cmd::SourcesCmd),
    /// The civic record: ministries and their institutions over time (13 §2.1).
    #[command(subcommand, hide = true)]
    Civic(civic_cmd::CivicCmd),
    /// Grid engine: lookup arrays, layers, v1 parity, reverse-geocoding check.
    #[command(subcommand, hide = true)]
    Grid(grid_cmd::GridCmd),
    /// HTTP GET a local URL and exit 0 on 200 (container health checks; the
    /// image has no curl). Only plain `http://host:port/path` is supported.
    #[command(hide = true)]
    Probe {
        #[arg(default_value = "http://127.0.0.1:8601/v2/health")]
        url: String,
    },
}

#[derive(Subcommand)]
enum MapCmd {
    /// Validate documents against spec/map/1 (schema + limits + references); exit 1 on any problem.
    Validate {
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Print problems as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Content hash and snapshot id (RFC 8785 canonical JSON, without `id` / `meta.updated_at`).
    Hash { file: PathBuf },
    /// What a document depends on (`app.map_refs` rows).
    Refs { file: PathBuf },
    /// Resolve against the catalogue: versions, frame URLs, attribution, notices, problems.
    Resolve {
        file: PathBuf,
        /// Pin the document to the current release first.
        #[arg(long)]
        freeze: bool,
    },
    /// Print the generated TypeScript declarations (spec/map/1/index.d.ts).
    Types,
}

#[derive(Subcommand)]
enum DbCmd {
    /// Apply pending migrations (engine/migrations), ownership and grants.
    /// Run as the database admin role, never as lanka_api / lanka_ingest.
    Migrate {
        /// Also set the application roles' passwords from LANKA_API_PASSWORD,
        /// LANKA_INGEST_PASSWORD, LANKA_RECIPE_PASSWORD, LANKA_APP_PASSWORD, LANKA_ANALYSIS_PASSWORD,
        /// LANKA_SNAPSHOT_PASSWORD (when set).
        #[arg(long)]
        set_role_passwords: bool,
    },
    /// Set the application roles' passwords from LANKA_API_PASSWORD,
    /// LANKA_INGEST_PASSWORD, LANKA_RECIPE_PASSWORD, LANKA_APP_PASSWORD, LANKA_ANALYSIS_PASSWORD
    /// and LANKA_SNAPSHOT_PASSWORD (the read-only snapshot role, migration 0030), each when set.
    SetPasswords,
}

#[derive(Subcommand)]
enum RecipeCmd {
    /// Validate registry/recipes against the schema, the method library and
    /// the registry; prove the global DAG acyclic.
    Check,
    /// Every recipe with what the next train would do (reused / would_run / waiting_inputs …).
    List,
    /// The method library.
    Methods,
    /// Run one recipe now (stages a version; the next train releases it if approved).
    Run {
        id: String,
        /// Run even when a derivation with the current fingerprint exists.
        #[arg(long)]
        force: bool,
        /// Report the fingerprint and what would run; stage nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Lineage of a derived observation: derivation, formula, contributors.
    Explain {
        obs_id: i64,
        #[arg(long, default_value_t = 1)]
        depth: u8,
    },
}

#[derive(Subcommand)]
enum ReleaseCmd {
    /// Run a release train now (manual trigger): every approved version is
    /// released together; nothing approved = no_change.
    Cut {
        #[arg(long)]
        note: Option<String>,
    },
    /// Recent releases and trains.
    List {
        #[arg(long, default_value_t = 10)]
        limit: i64,
    },
}

#[derive(Args)]
struct WorkerArgs {
    #[arg(long, env = "LANKA_WORKER_LANE", default_value = "batch", value_parser = ["batch", "interactive"])]
    lane: String,
    /// Slot budget (sum of running jobs' weights; an ingest weighs 2).
    #[arg(long, env = "LANKA_WORKER_SLOTS", default_value_t = 4)]
    slots: i16,
    /// Scheduler tick interval in seconds.
    #[arg(long, env = "LANKA_WORKER_TICK", default_value_t = 60)]
    tick: u64,
    /// Seconds running jobs may finish after SIGTERM before being re-queued.
    #[arg(long, env = "LANKA_WORKER_GRACE", default_value_t = 25)]
    grace: u64,
    /// One tick, run what is runnable, exit.
    #[arg(long)]
    once: bool,
}

#[derive(Subcommand)]
enum JobsCmd {
    /// Recent jobs (newest first).
    List {
        #[arg(long, value_parser = ["queued", "running", "succeeded", "failed", "cancelled"])]
        state: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: i64,
    },
    /// One job as JSON.
    Show { id: i64 },
    /// Enqueue a job (idempotent: a live job with the same key is returned).
    #[command(subcommand)]
    Enqueue(EnqueueCmd),
    /// Cancel a job (queued: at once; running: on its next heartbeat).
    Cancel { id: i64 },
}

#[derive(Subcommand)]
enum EnqueueCmd {
    Ingest {
        source: String,
        #[arg(long)]
        from: Option<PathBuf>,
        #[arg(long)]
        force: bool,
    },
    Restandardise {
        source: String,
    },
    /// A manual release train.
    Release {
        #[arg(long)]
        note: Option<String>,
    },
    /// Recompute one recipe (or every stale one) outside the train.
    Recipe {
        recipe: Option<String>,
        #[arg(long)]
        force: bool,
    },
    /// Run the documents archive job now (harvest, mirror, prune).
    Archive,
    /// Build the stale vector tilesets now (the worker must run with
    /// `LANKA_TILES_BUILD=1`). Refused, naming it, while another tile job
    /// that does not already cover these options is queued or running.
    Tiles {
        /// Only these tilesets (repeatable).
        #[arg(long = "tileset")]
        tilesets: Vec<String>,
        /// Rebuild even when the inputs are unchanged.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
enum OpsCmd {
    /// Run one scheduler tick (enqueue due work, reap abandoned jobs, sync incidents).
    Tick,
    /// Record a backup / restore-drill outcome (called by the backup scripts).
    RecordBackup {
        #[arg(long, value_parser = ["pg", "store", "drill"])]
        kind: String,
        #[arg(long, conflicts_with = "failed")]
        ok: bool,
        #[arg(long)]
        failed: bool,
        /// JSON detail (size, duration, repository …).
        #[arg(long)]
        detail: Option<String>,
    },
    /// Delete the stored analysis results whose files (`analysis/<id>/…` in
    /// the store) are missing, as after a rebuild from the archive: the
    /// database snapshot brings the rows back, not the files, and a row
    /// without its file errors on every request. A deleted result is computed
    /// again, under the same id, on the next request for it. Refuses (deleting
    /// nothing) when the store has no `analysis/` files or when more than 10%
    /// of the rows would go, unless `--force`: a wrong store makes every row
    /// look missing.
    PruneAnalyses {
        /// List them; delete nothing.
        #[arg(long)]
        dry_run: bool,
        /// Delete even when the store has no analysis files or more than 10%
        /// would go (a rebuild into a new store, where every file is missing).
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
enum ServeCmd {
    /// Rebuild the serving projections (serve.area_latest) from the current release.
    Rebuild,
}

#[derive(Subcommand)]
enum RegistryCmd {
    /// Validate every registry file and the country profile against registry/schema/*.schema.json.
    Validate,
    /// Mechanical WP-01 migration of datasets/*.yaml to the standard model
    /// (UCUM units, measure_type/aggregation/class, kind); prints a review list.
    Migrate {
        /// Rewrite the files (default: dry run).
        #[arg(long)]
        write: bool,
        /// Write the review list (CSV) here.
        #[arg(long)]
        review_out: Option<PathBuf>,
    },
    /// Mirror the registry into catalog.* (also done before every ingest run).
    Sync,
}

#[derive(Subcommand)]
enum IngestCmd {
    /// Run one source end to end (discover → fetch → archive → extract → standardise →
    /// validate → stage → publish).
    Run {
        source: String,
        /// Read inputs from a local directory instead of the network (where supported).
        #[arg(long)]
        from: Option<PathBuf>,
        #[arg(long, default_value = "manual", value_parser = ["manual", "schedule", "retry", "test", "backfill"])]
        trigger: String,
        /// Ignore the fingerprint and artifact-set short-circuits.
        #[arg(long)]
        force: bool,
    },
    /// Re-run standardise → publish over the source's stored extracts (offline:
    /// no network, no re-parsing). Accepts a source id or a dataset id.
    Restandardise { source: String },
    /// Freshness and last-run state of every source.
    Status {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum ConnectorCmd {
    /// Discover (unless --from), fetch, extract and standardise one source in
    /// memory and evaluate its expectations; nothing is archived or published.
    /// Exits 1 when an error-severity expectation fails.
    Test {
        source: String,
        /// Fixture directory: each file is one artifact keyed by its name
        /// without the last extension.
        #[arg(long)]
        from: Option<PathBuf>,
        /// Rows to print per output.
        #[arg(long, default_value_t = 5)]
        rows: usize,
        /// Print the full report as JSON.
        #[arg(long)]
        json: bool,
        /// Do not read the unit lookup from the database (name matching off).
        #[arg(long)]
        no_db: bool,
    },
    /// Sources with a connector, and their driver.
    List,
}

#[derive(Subcommand)]
enum ExtractCmd {
    /// Two readings → anchored class-C `cells` extract + review with evidence.
    Propose(Box<propose::ExtractProposeArgs>),
    /// Standardise an approved class-C extract into a dataset version
    /// (refused until `lanka review approve x<id>`; B/C versions stay in review).
    Publish {
        /// The extract: `x<id>` (or `extract:<id>`).
        extract: String,
    },
}

fn init_tracing(json: bool) {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn"));
    let b = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr);
    if json {
        b.json().init();
    } else {
        b.compact().init();
    }
}

fn find_registry(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(p) = explicit {
        return Ok(p.to_owned());
    }
    let mut dir = std::env::current_dir()?;
    loop {
        let cand = dir.join("registry");
        if cand.join("schema").is_dir() {
            return Ok(cand);
        }
        if !dir.pop() {
            anyhow::bail!(
                "no registry/ directory found; pass --registry or set LANKA_REGISTRY_DIR"
            );
        }
    }
}

fn load_profile(g: &Global, registry: &Path) -> Result<Profile> {
    let path = match &g.profile {
        Some(p) => p.clone(),
        None => Profile::discover(registry)?,
    };
    Profile::load(&path).with_context(|| format!("loading country profile {}", path.display()))
}

fn store(g: &Global, registry: &Path) -> FsStore {
    match &g.store_dir {
        Some(d) => FsStore::new(d),
        None => lanka_ingest::default_store(registry),
    }
}

async fn pool(g: &Global, role: PoolRole) -> Result<PgPool> {
    db::connect(&g.database_url, role)
        .await
        .context("connecting to Postgres (is infra/v2 up?)")
}

fn read_doc(file: &Path) -> Result<serde_json::Value> {
    let text =
        std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    serde_json::from_str(&text).with_context(|| format!("{} is not JSON", file.display()))
}

fn checked_doc(file: &Path) -> Result<(serde_json::Value, lanka_mapdoc::MapDocument)> {
    let v = read_doc(file)?;
    match lanka_mapdoc::validate(&v) {
        Ok(d) => Ok((v, d)),
        Err(problems) => {
            for p in &problems {
                eprintln!("{}: {p}", file.display());
            }
            anyhow::bail!("{}: {} problem(s)", file.display(), problems.len())
        }
    }
}

async fn map_cmd(g: &Global, cmd: MapCmd) -> Result<()> {
    match cmd {
        MapCmd::Validate { files, json } => {
            let mut bad = 0usize;
            let mut report = Vec::new();
            for f in &files {
                let res = match read_doc(f) {
                    Ok(v) => lanka_mapdoc::validate(&v).map(|_| ()),
                    Err(e) => Err(vec![lanka_mapdoc::Problem {
                        path: String::new(),
                        code: "JSON",
                        message: format!("{e:#}"),
                    }]),
                };
                match res {
                    Ok(()) => {
                        if !json {
                            println!("{}: ok", f.display());
                        }
                        report.push(serde_json::json!({ "file": f, "ok": true }));
                    }
                    Err(problems) => {
                        bad += 1;
                        if !json {
                            for p in &problems {
                                println!("{}: {p}", f.display());
                            }
                        }
                        report.push(
                            serde_json::json!({ "file": f, "ok": false, "problems": problems }),
                        );
                    }
                }
            }
            if json {
                print_json(&report)?;
            }
            anyhow::ensure!(bad == 0, "{bad} of {} document(s) invalid", files.len());
        }
        MapCmd::Hash { file } => {
            let (v, _) = checked_doc(&file)?;
            print_json(&serde_json::json!({
                "snapshot_id": lanka_mapdoc::canon::snapshot_id(&v),
                "sha256": lanka_mapdoc::canon::content_sha256(&v).iter().map(|b| format!("{b:02x}")).collect::<String>(),
                "canonical_bytes": lanka_mapdoc::canon::jcs(&v).len(),
            }))?;
        }
        MapCmd::Refs { file } => {
            let (_, doc) = checked_doc(&file)?;
            let refs = lanka_mapdoc::refs::references(&doc);
            let cat = match pool(g, PoolRole::Api).await {
                Ok(p) => Catalog::load(&p).await.ok(),
                Err(_) => None,
            };
            let rows = lanka_mapdoc::refs::map_refs(&refs, |id| {
                cat.as_ref()
                    .and_then(|c| c.indicators.get(id).map(|i| i.dataset_id.clone()))
            });
            print_json(&serde_json::json!({ "references": refs, "map_refs": rows }))?;
        }
        MapCmd::Resolve { file, freeze } => {
            let (_, mut doc) = checked_doc(&file)?;
            let pool = pool(g, PoolRole::Api).await?;
            let cat = Catalog::load(&pool).await?;
            if freeze {
                anyhow::ensure!(
                    lanka_mapdoc::resolve::freeze(&mut doc, &cat),
                    "no release to pin to"
                );
            }
            let ctx = lanka_mapdoc::resolve::load_context(&pool, &doc).await?;
            let resolved = lanka_mapdoc::resolve::resolve(&doc, &cat, &ctx);
            print_json(&lanka_mapdoc::resolve::ResolvedMap {
                doc: &doc,
                resolved,
            })?;
        }
        MapCmd::Types => print!("{}", lanka_mapdoc::ts::declarations()),
    }
    Ok(())
}

/// Registry, profile and checked recipes.
/// The blob store root when a registry is found (grid inputs of recipes).
fn store_root(g: &Global) -> Option<PathBuf> {
    let dir = find_registry(g.registry.as_deref()).ok()?;
    Some(store(g, &dir).root().to_path_buf())
}

async fn derive_parts(g: &Global) -> Result<(Registry, Profile, lanka_enrich::Recipes)> {
    let dir = find_registry(g.registry.as_deref())?;
    let reg = Registry::load(&dir)?;
    let profile = load_profile(g, &dir)?;
    let (recipes, warnings) = derive::load_checked(&reg, &lanka_enrich::Methods::builtin())?;
    for w in warnings {
        eprintln!("warning: {w}");
    }
    Ok((reg, profile, recipes))
}

async fn recipe_cmd(g: &Global, cmd: RecipeCmd) -> Result<()> {
    let methods = lanka_enrich::Methods::builtin();
    match cmd {
        RecipeCmd::Check => {
            let dir = find_registry(g.registry.as_deref())?;
            let reg = Registry::load(&dir)?;
            let recipes = lanka_enrich::Recipes::load(&dir)?;
            let rep = recipes.check(&derive::registry_view(&reg), &methods);
            for w in &rep.warnings {
                eprintln!("warning: {w}");
            }
            for e in &rep.errors {
                eprintln!("error: {e}");
            }
            anyhow::ensure!(
                rep.errors.is_empty(),
                "{} recipe error(s)",
                rep.errors.len()
            );
            println!(
                "recipes OK: {} (order: {})",
                recipes.list.len(),
                rep.order.join(" → ")
            );
        }
        RecipeCmd::Methods => {
            let list: Vec<serde_json::Value> = methods.iter().map(|m| m.info().to_json()).collect();
            print_json(&list)?;
        }
        RecipeCmd::Explain { obs_id, depth } => {
            let pool = pool(g, PoolRole::Api).await?;
            let dir = find_registry(g.registry.as_deref())?;
            let profile = load_profile(g, &dir)?;
            let geo = lanka_enrich::provenance::GeoContext {
                calendars: profile.calendars.clone(),
                reference_set: profile.spec.admin.reference_boundary_set.clone(),
                scheme: profile.spec.admin.scheme.clone(),
                store_root: Some(store(g, &dir).root().to_path_buf()),
            };
            match lanka_enrich::provenance::explain_obs(&pool, &geo, &methods, obs_id, depth)
                .await?
            {
                Some(v) => print_json(&v)?,
                None => {
                    anyhow::bail!("observation {obs_id} is not a derived row (or does not exist)")
                }
            }
        }
        cmd @ (RecipeCmd::List | RecipeCmd::Run { .. }) => {
            let (reg, profile, recipes) = derive_parts(g).await?;
            let pool = pool(g, PoolRole::Ingest).await?;
            reg.sync(&pool, &profile)
                .await
                .context("syncing registry")?;
            let sroot = store_root(g);
            let env = derive::DeriveEnv {
                pool: &pool,
                registry: &reg,
                profile: &profile,
                recipes: &recipes,
                methods: &methods,
                store_root: sroot.as_deref(),
            };
            let report = match cmd {
                RecipeCmd::Run { id, force, dry_run } => {
                    anyhow::ensure!(
                        recipes.get(&id).is_some(),
                        "no recipe {id:?} in the registry"
                    );
                    derive::recompute(
                        &env,
                        &derive::RecomputeOpts {
                            trigger: "manual".into(),
                            only: Some(id),
                            force,
                            dry_run,
                            include_scheduled: true,
                            ..derive::RecomputeOpts::default()
                        },
                    )
                    .await?
                }
                _ => derive::status(&env).await?,
            };
            print_json(&report)?;
            anyhow::ensure!(report.failed == 0, "{} recipe(s) failed", report.failed);
        }
    }
    Ok(())
}

fn print_json<T: serde::Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

/// jemalloc on Linux. glibc malloc keeps what a large job freed (per-thread
/// arenas, fragmentation): the idle production worker held 1.5 GB for days
/// and the next large job could then reach the container limit. jemalloc's
/// background threads give freed pages back to the system after the decay
/// time (`_RJEM_MALLOC_CONF`, set in the images; defaults otherwise). Measured
/// in perf/worker-memory: the same job sequence peaks lower and the idle
/// worker returns to about 100 MB. Other systems keep their own allocator.
#[cfg(target_os = "linux")]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    init_tracing(cli.global.log_json);
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<()> {
    let g = &cli.global;
    match cli.cmd {
        Cmd::Db(DbCmd::SetPasswords) => {
            let pool = pool(g, PoolRole::Ingest).await?;
            set_role_passwords(&pool).await?;
        }
        Cmd::Db(DbCmd::Migrate {
            set_role_passwords: pw,
        }) => {
            let pool = pool(g, PoolRole::Ingest).await?;
            db::migrate(&pool).await?;
            if pw {
                set_role_passwords(&pool).await?;
            }
            let n: i64 = sqlx::query_scalar("SELECT count(*) FROM _sqlx_migrations WHERE success")
                .fetch_one(&pool)
                .await?;
            println!("migrations applied: {n}");
            // Migrated versions need the registry + profile to get their hashes.
            if let Ok(dir) = find_registry(g.registry.as_deref()) {
                let reg = Registry::load(&dir)?;
                let profile = load_profile(g, &dir)?;
                let r = reg.sync(&pool, &profile).await?;
                println!(
                    "registry synced ({}); {} version hash(es) backfilled",
                    reg.summary(),
                    r.hashes_backfilled
                );
                let methods = lanka_enrich::Methods::builtin();
                let (recipes, _) = derive::load_checked(&reg, &methods)?;
                let (m, n) = derive::sync(&pool, &recipes, &methods).await?;
                println!("method library synced ({m} methods); {n} recipe(s)");
            }
        }
        Cmd::Registry(RegistryCmd::Migrate { write, review_out }) => {
            let dir = find_registry(g.registry.as_deref())?;
            let profile = load_profile(g, &dir)?;
            let r = lanka_ingest::registry_migrate::migrate(&dir, &profile, write)?;
            eprintln!(
                "{} dataset file(s) {}, {} indicator(s) migrated, {} for review",
                r.files_changed,
                if write { "rewritten" } else { "would change" },
                r.indicators,
                r.review.len()
            );
            if let Some(out) = review_out {
                std::fs::write(&out, r.review_csv())?;
                eprintln!("review list: {}", out.display());
            }
        }
        Cmd::Registry(cmd) => {
            let dir = find_registry(g.registry.as_deref())?;
            let reg = Registry::load(&dir)?;
            let profile = load_profile(g, &dir)?;
            for w in &reg.warnings {
                eprintln!("warning: {w}");
            }
            match cmd {
                RegistryCmd::Validate => {
                    Registry::validate_profile(&dir, &profile)?;
                    let (recipes, warnings) =
                        derive::load_checked(&reg, &lanka_enrich::Methods::builtin())?;
                    for w in warnings {
                        eprintln!("warning: {w}");
                    }
                    println!("recipes OK: {}", recipes.list.len());
                    println!(
                        "registry OK ({}): {}; country profile {:?}",
                        dir.display(),
                        reg.summary(),
                        profile.spec.id
                    );
                }
                RegistryCmd::Migrate { .. } => unreachable!("handled above"),
                RegistryCmd::Sync => {
                    let pool = pool(g, PoolRole::Ingest).await?;
                    let r = reg.sync(&pool, &profile).await?;
                    sqlx::query("SELECT pg_notify('lanka_release', 'registry-sync')")
                        .execute(&pool)
                        .await?;
                    print_json(&r)?;
                }
            }
        }
        Cmd::Ingest(cmd @ (IngestCmd::Run { .. } | IngestCmd::Restandardise { .. })) => {
            let dir = find_registry(g.registry.as_deref())?;
            let reg = Registry::load(&dir)?;
            let profile = load_profile(g, &dir)?;
            let pool = pool(g, PoolRole::Ingest).await?;
            reg.sync(&pool, &profile)
                .await
                .context("syncing registry")?;
            let store = store(g, &dir);
            let env = Env {
                pool: &pool,
                registry: &reg,
                profile: &profile,
                store: &store,
            };
            let report = match cmd {
                IngestCmd::Run {
                    source,
                    from,
                    trigger,
                    force,
                } => {
                    let opts = RunOptions {
                        from_dir: from,
                        trigger,
                        force,
                        job_id: None,
                    };
                    run_source(&env, &source, &opts).await?
                }
                IngestCmd::Restandardise { source } => {
                    // A dataset id resolves to its (first) source.
                    let source = if reg.source(&source).is_some() {
                        source
                    } else {
                        reg.dataset(&source)
                            .and_then(|d| d.source_ids.first().cloned())
                            .with_context(|| {
                                format!("{source:?} is neither a source nor a dataset")
                            })?
                    };
                    restandardise(&env, &source).await?
                }
                IngestCmd::Status { .. } => unreachable!("matched above"),
            };
            print_json(&report)?;
            let in_review: Vec<String> = report
                .published
                .iter()
                .filter(|p| p.outcome == "in_review")
                .map(|p| p.dsv.clone())
                .collect();
            review_cmd::after_run(g, &pool, &in_review).await;
            if report.published.iter().any(|p| p.outcome == "approved") {
                eprintln!(
                    "approved version(s) are released by the next train (daily, or `lanka release cut`)"
                );
            }
        }
        Cmd::Connector(cmd) => connector_cmd(g, cmd).await?,
        Cmd::Ingest(IngestCmd::Status { json }) => {
            let implemented = find_registry(g.registry.as_deref())
                .ok()
                .and_then(|d| Registry::load(&d).ok())
                .map(|r| implemented(&r))
                .unwrap_or_default();
            ingest_status(&pool(g, PoolRole::Api).await?, json, &implemented).await?
        }
        Cmd::Review(cmd) => review_cmd::run(g, cmd).await?,
        Cmd::Serve {
            action: Some(ServeCmd::Rebuild),
            ..
        } => {
            let pool = pool(g, PoolRole::Ingest).await?;
            let n = train::rebuild_serve(&pool).await?;
            sqlx::query("SELECT pg_notify('lanka_release', 'serve-rebuild')")
                .execute(&pool)
                .await?;
            println!("serve.area_latest rebuilt: {n} rows");
        }
        Cmd::Serve { bind, action: None } => {
            let pool = pool(g, PoolRole::Api).await?;
            lanka_server::serve(pool, bind).await?;
        }
        Cmd::Mcp { pack, remote } => {
            if let Some(p) = pack {
                // TODO(WP-14): the PackBackend (SQLite pack + grid arrays) is not wired yet;
                // until then `lanka mcp` needs a Postgres database.
                anyhow::bail!(
                    "--pack {}: the offline pack backend is not available yet; run `lanka mcp` against DATABASE_URL",
                    p.display()
                );
            }
            if remote.api.is_some() || !user_cmd::database_configured() {
                mcp_cmd::bridge(&user_cmd::api_base(&remote)).await?;
            } else {
                let pool = pool(g, PoolRole::Api).await?;
                lanka_server::serve_mcp_stdio(pool).await?;
            }
        }
        Cmd::Release(cmd) => {
            let pool = pool(g, PoolRole::Ingest).await?;
            match cmd {
                ReleaseCmd::Cut { note } => {
                    let parts = derive_parts(g).await;
                    if let Err(e) = &parts {
                        eprintln!("warning: derived recompute skipped: {e:#}");
                    }
                    let methods = lanka_enrich::Methods::builtin();
                    let parts = parts.ok();
                    let sroot = store_root(g);
                    let env = parts
                        .as_ref()
                        .map(|(reg, profile, recipes)| derive::DeriveEnv {
                            pool: &pool,
                            registry: reg,
                            profile,
                            recipes,
                            methods: &methods,
                            store_root: sroot.as_deref(),
                        });
                    let report =
                        train::run_train_with(&pool, "manual", None, note.as_deref(), env.as_ref())
                            .await?;
                    print_json(&report)?;
                    if report.outcome == "released" {
                        export_cmd::after_cut(g, &pool).await;
                    }
                    if report.outcome != "failed" && tiles_cmd::server_builds_enabled() {
                        match jobs::enqueue(&pool, &NewJob::tiles("train", &[], false)).await {
                            Ok((id, _)) => eprintln!("tiles: job {id} rebuilds the stale tilesets"),
                            Err(e) => eprintln!("warning: tile build not enqueued: {e:#}"),
                        }
                    }
                }
                ReleaseCmd::List { limit } => release_list(&pool, limit).await?,
            }
        }
        Cmd::Recipe(cmd) => recipe_cmd(g, cmd).await?,
        Cmd::Worker(w) => {
            let dir = find_registry(g.registry.as_deref())?;
            let pool = pool(g, PoolRole::Worker).await?;
            let exports = if w.lane == "batch" && !w.once {
                export_cmd::spawn_watch(&pool, store(g, &dir).root().to_path_buf())
            } else {
                None
            };
            let cfg = worker::WorkerConfig {
                lane: w.lane,
                slots: w.slots.max(1),
                tick: std::time::Duration::from_secs(w.tick.max(1)),
                profile_path: g.profile.clone(),
                store_root: store(g, &dir).root().to_path_buf(),
                registry_dir: dir,
                grace: std::time::Duration::from_secs(w.grace),
                once: w.once,
                tick_cfg: scheduler::TickConfig::from_env(),
                tiles: tiles_cmd::server_builds_enabled().then(tiles_cmd::builder),
            };
            let res = worker::run(pool, cfg, shutdown_signal()).await;
            if let Some(h) = exports {
                h.abort();
            }
            res?;
        }
        Cmd::Jobs(cmd) => {
            let pool = pool(g, PoolRole::Ingest).await?;
            match cmd {
                JobsCmd::List { state, limit } => {
                    let list = jobs::list(&pool, state.as_deref(), limit).await?;
                    println!(
                        "{:>6} {:<14} {:<34} {:<10} {:>4} {:<20} ERROR",
                        "ID", "KIND", "DEDUPE KEY", "STATE", "TRY", "RUN AFTER / FINISHED"
                    );
                    for j in list {
                        println!(
                            "{:>6} {:<14} {:<34} {:<10} {:>4} {:<20} {}",
                            j.id,
                            j.kind,
                            j.dedupe_key,
                            j.state,
                            format!("{}/{}", j.attempts, j.max_attempts),
                            j.finished_at
                                .unwrap_or(j.run_after)
                                .format("%Y-%m-%d %H:%M:%S"),
                            j.error
                                .as_deref()
                                .and_then(|e| e.lines().next())
                                .unwrap_or_default()
                        );
                    }
                }
                JobsCmd::Show { id } => match jobs::get(&pool, id).await? {
                    Some(j) => print_json(&j)?,
                    None => anyhow::bail!("no job {id}"),
                },
                JobsCmd::Cancel { id } => println!("job {id}: {}", jobs::cancel(&pool, id).await?),
                JobsCmd::Enqueue(e) => {
                    let job = match e {
                        EnqueueCmd::Ingest {
                            source,
                            from,
                            force,
                        } => NewJob::ingest(
                            &source,
                            "manual",
                            serde_json::json!({ "from": from, "force": force }),
                        ),
                        EnqueueCmd::Restandardise { source } => {
                            let mut j = NewJob::ingest(&source, "manual", serde_json::json!({}));
                            j.kind = "restandardise".into();
                            j.dedupe_key = format!("restandardise:{source}");
                            j
                        }
                        EnqueueCmd::Recipe { recipe, force } => {
                            NewJob::recipe(recipe.as_deref(), "manual", force)
                        }
                        EnqueueCmd::Release { note } => {
                            let mut j = NewJob::release(
                                &format!("manual:{}", chrono::Utc::now().format("%Y%m%dT%H%M%S")),
                                "manual",
                                "manual",
                            );
                            j.payload =
                                serde_json::json!({ "train_trigger": "manual", "note": note });
                            j
                        }
                        EnqueueCmd::Archive => {
                            let day = chrono::Utc::now().format("%Y%m%d").to_string();
                            NewJob::docs_archive(&day, "manual")
                        }
                        EnqueueCmd::Tiles { tilesets, force } => {
                            NewJob::tiles("manual", &tilesets, force)
                        }
                    };
                    let (id, created) = if job.kind == "tiles" {
                        jobs::enqueue_tiles(&pool, &job).await?
                    } else {
                        jobs::enqueue(&pool, &job).await?
                    };
                    println!(
                        "job {id} {} ({})",
                        if created { "queued" } else { "already live" },
                        job.dedupe_key
                    );
                }
            }
        }
        Cmd::Ops(OpsCmd::Tick) => {
            let pool = pool(g, PoolRole::Ingest).await?;
            let mut cfg = scheduler::TickConfig::from_env();
            if let Ok(dir) = find_registry(g.registry.as_deref()) {
                cfg.store_pct = worker::store_pct(store(g, &dir).root());
            }
            print_json(&scheduler::tick(&pool, &cfg).await?)?;
        }
        Cmd::Ops(OpsCmd::RecordBackup {
            kind,
            ok,
            failed,
            detail,
        }) => {
            anyhow::ensure!(ok || failed, "pass --ok or --failed");
            let detail: Option<serde_json::Value> = detail
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .context("--detail must be JSON")?;
            let pool = pool(g, PoolRole::Ingest).await?;
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO ops.backups (kind, ok, detail) VALUES ($1, $2, $3) RETURNING id",
            )
            .bind(&kind)
            .bind(ok)
            .bind(&detail)
            .fetch_one(&pool)
            .await?;
            println!(
                "backup record {id}: {kind} {}",
                if ok { "ok" } else { "failed" }
            );
        }
        Cmd::Ops(OpsCmd::PruneAnalyses { dry_run, force }) => {
            let dir = find_registry(g.registry.as_deref())?;
            let root = store(g, &dir).root().to_path_buf();
            let pool = pool(g, PoolRole::Ingest).await?;
            let r = lanka_analysis::prune::prune_missing(&pool, &root, dry_run, force).await?;
            for id in &r.missing {
                println!("{id}\tfiles missing");
            }
            println!(
                "{} stored analysis result(s), {} with files missing under {}, {} {}",
                r.checked,
                r.missing.len(),
                root.join("analysis").display(),
                if dry_run {
                    r.missing.len() as u64
                } else {
                    r.deleted
                },
                if dry_run {
                    "would be deleted (--dry-run)"
                } else {
                    "deleted (computed again on the next request)"
                }
            );
            if dry_run
                && !force
                && let Some(why) = &r.refusal
            {
                println!("a run without --force would refuse: {why}");
            }
        }
        Cmd::Reverse(a) => user_cmd::reverse(g, a).await?,
        Cmd::Area(a) => user_cmd::area(g, a).await?,
        Cmd::Lookup(a) => user_cmd::lookup(g, a).await?,
        Cmd::Series(a) => user_cmd::series(g, a).await?,
        Cmd::Search(a) => user_cmd::search(g, a).await?,
        Cmd::Compare(a) => answers_cmd::compare(g, a).await?,
        Cmd::Related(a) => answers_cmd::related(g, a).await?,
        Cmd::Guide(a) => answers_cmd::show_guide(&a)?,
        Cmd::Connect(a) => {
            mcp_cmd::connect(&user_cmd::api_base(&user_cmd::Remote::default()), &a)?;
        }
        Cmd::Dataset {
            action: Some(cmd), ..
        } => dataset_cmd::run(g, cmd).await?,
        Cmd::Dataset {
            id: Some(id),
            json,
            remote,
            action: None,
        } => user_cmd::dataset(g, user_cmd::DatasetArgs { id, json, remote }).await?,
        Cmd::Dataset {
            id: None,
            action: None,
            ..
        } => anyhow::bail!("lanka dataset: give a dataset id, or `withdraw` / `restore`"),
        Cmd::Prov(a) => user_cmd::prov(g, a).await?,
        Cmd::GeocodeCsv(a) => geocode_cmd::run(g, a).await?,
        Cmd::Probe { url } => probe(&url).await?,
        Cmd::Tiles(cmd) => tiles_cmd::run(g, cmd).await?,
        Cmd::Export(cmd) => export_cmd::run(g, cmd).await?,
        Cmd::Pull(a) => pull_cmd::run(a).await?,
        Cmd::Docs(cmd) => docs_cmd::run(g, cmd).await?,
        Cmd::Archive(cmd) => archive_cmd::run(g, cmd).await?,
        Cmd::Sources(cmd) => sources_cmd::run(g, cmd).await?,
        Cmd::Civic(cmd) => civic_cmd::run(g, cmd).await?,
        Cmd::Template(cmd) => doc_cmd::template(g, cmd).await?,
        Cmd::Extract(ExtractCmd::Propose(a)) => propose::extract_propose(g, *a).await?,
        Cmd::Extract(ExtractCmd::Publish { extract }) => {
            let lanka_ingest::review::Target::Extract(id) =
                lanka_ingest::review::Target::parse(&extract)?
            else {
                anyhow::bail!("expected an extract (x<id>), got {extract:?}");
            };
            let dir = find_registry(g.registry.as_deref())?;
            let reg = Registry::load(&dir)?;
            let profile = load_profile(g, &dir)?;
            let pool = pool(g, PoolRole::Ingest).await?;
            reg.sync(&pool, &profile)
                .await
                .context("syncing registry")?;
            let store = store(g, &dir);
            let env = Env {
                pool: &pool,
                registry: &reg,
                profile: &profile,
                store: &store,
            };
            let report = lanka_ingest::pipeline::publish_extract(&env, id).await?;
            print_json(&report)?;
            let in_review: Vec<String> = report
                .published
                .iter()
                .filter(|p| p.outcome == "in_review")
                .map(|p| p.dsv.clone())
                .collect();
            review_cmd::after_run(g, &pool, &in_review).await;
        }
        Cmd::Map(cmd) => map_cmd(g, cmd).await?,
        Cmd::Grid(cmd) => {
            let dir = find_registry(g.registry.as_deref())?;
            let reg = Registry::load(&dir)?;
            let profile = load_profile(g, &dir)?;
            let pool = pool(g, PoolRole::Ingest).await?;
            reg.sync(&pool, &profile)
                .await
                .context("syncing registry")?;
            let store = store(g, &dir);
            let env = Env {
                pool: &pool,
                registry: &reg,
                profile: &profile,
                store: &store,
            };
            grid_cmd::run(cmd, &env, &profile).await?;
        }
    }
    Ok(())
}

/// (id, kind, subject, opened_at)
type IncidentRow = (i64, String, String, chrono::DateTime<chrono::Utc>);

async fn connector_cmd(g: &Global, cmd: ConnectorCmd) -> Result<()> {
    let dir = find_registry(g.registry.as_deref())?;
    let reg = Registry::load(&dir)?;
    let profile = load_profile(g, &dir)?;
    match cmd {
        ConnectorCmd::List => {
            for (id, c) in &reg.connectors {
                println!("{id}\t{}\t{}", c.spec.driver, c.spec.version);
            }
            for id in lanka_ingest::connector::CODE_CONNECTORS {
                println!("{id}\tcode\t-");
            }
        }
        ConnectorCmd::Test {
            source,
            from,
            rows,
            json,
            no_db,
        } => {
            let lookup = if no_db {
                lanka_ingest::connector::Lookup::default()
            } else {
                match pool(g, PoolRole::Ingest).await {
                    Ok(p) => lanka_ingest::pipeline::load_lookup(&p, &profile)
                        .await
                        .unwrap_or_default(),
                    Err(_) => lanka_ingest::connector::Lookup::default(),
                }
            };
            let work = std::env::temp_dir().join(format!(
                "lanka-connector-test-{source}-{}",
                std::process::id()
            ));
            let report = lanka_ingest::connector_test::run(
                &reg,
                &profile,
                &source,
                from.as_deref(),
                &work,
                &lookup,
                rows,
            )
            .await;
            let _ = std::fs::remove_dir_all(&work);
            let report = report?;
            if json {
                print_json(&report)?;
            } else {
                println!(
                    "{} ({}): {} artifact(s), extracts {}",
                    report.source,
                    report.driver,
                    report.artifacts.len(),
                    report
                        .extracts
                        .iter()
                        .map(|e| format!("{}×{}", e["shape"].as_str().unwrap_or("?"), e["rows"]))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                for w in &report.warnings {
                    println!("warning: {w}");
                }
                for o in &report.outputs {
                    println!(
                        "\n{} [{}] {} row(s){}",
                        o.dataset,
                        o.kind,
                        o.rows,
                        o.vintage
                            .as_ref()
                            .map(|v| format!(", vintage {v:?}"))
                            .unwrap_or_default()
                    );
                    for r in &o.first {
                        println!("  {r}");
                    }
                    for e in &o.expectations {
                        println!("  {}", e.line());
                    }
                }
            }
            if report.failed() {
                anyhow::bail!("an error-severity expectation failed");
            }
        }
    }
    Ok(())
}

async fn ingest_status(pool: &PgPool, json: bool, implemented: &[String]) -> Result<()> {
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM catalog.sources ORDER BY id")
        .fetch_all(pool)
        .await?;
    let fresh = query::source_freshness(pool, &ids).await?;
    let pending = publish::pending_reviews(pool).await?;
    let incidents: Vec<IncidentRow> = sqlx::query_as(
        "SELECT id, kind, subject, opened_at FROM ops.incidents WHERE closed_at IS NULL ORDER BY id DESC LIMIT 20",
    )
    .fetch_all(pool)
    .await?;
    if json {
        return print_json(&serde_json::json!({
            "sources": fresh,
            "pending_reviews": pending,
            "open_incidents": incidents.iter().map(|i| serde_json::json!({
                "id": i.0, "kind": i.1, "subject": i.2, "opened_at": i.3.to_rfc3339()
            })).collect::<Vec<_>>(),
        }));
    }
    println!(
        "{:<30} {:<10} {:<16} {:<13} {:<17} CONNECTOR",
        "SOURCE", "CADENCE", "STATE", "LAST", "LAST SUCCESS"
    );
    for f in &fresh {
        println!(
            "{:<30} {:<10} {:<16} {:<13} {:<17} {}",
            f.source_id,
            f.cadence,
            f.state,
            f.last_status.as_deref().unwrap_or("-"),
            f.last_success_at.map_or_else(
                || "-".to_owned(),
                |t| t.format("%Y-%m-%d %H:%M").to_string()
            ),
            if implemented.contains(&f.source_id) {
                "yes"
            } else {
                "-"
            }
        );
    }
    if !pending.is_empty() {
        println!("\npending review:");
        for p in &pending {
            println!(
                "  {} {} ({} rows, class {})",
                p.dsv, p.dataset_id, p.row_count, p.publication_class
            );
        }
    }
    if !incidents.is_empty() {
        println!("\nopen incidents:");
        for i in &incidents {
            println!(
                "  #{} {} {} since {}",
                i.0,
                i.1,
                i.2,
                i.3.format("%Y-%m-%d %H:%M")
            );
        }
    }
    Ok(())
}

/// (data_version, created_at, train id, notes)
type ReleaseRow = (
    String,
    chrono::DateTime<chrono::Utc>,
    Option<i64>,
    Option<String>,
);

/// (id, trigger, started_at, outcome, data_version, versions)
type TrainRow = (
    i64,
    String,
    chrono::DateTime<chrono::Utc>,
    String,
    Option<String>,
    i32,
);

async fn release_list(pool: &PgPool, limit: i64) -> Result<()> {
    let rel: Vec<ReleaseRow> = sqlx::query_as(
        "SELECT data_version, created_at, train_id, notes FROM data.releases ORDER BY seq DESC LIMIT $1",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;
    println!("releases:");
    for r in rel {
        println!(
            "  {:<12} {}  train {:<6} {}",
            r.0,
            r.1.format("%Y-%m-%d %H:%M:%S"),
            r.2.map_or_else(|| "-".to_owned(), |t| t.to_string()),
            r.3.unwrap_or_default()
        );
    }
    let trains: Vec<TrainRow> = sqlx::query_as(
        "SELECT id, trigger, started_at, outcome, data_version, versions FROM ops.trains
             ORDER BY id DESC LIMIT $1",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;
    println!("trains:");
    for t in trains {
        println!(
            "  #{:<5} {:<8} {}  {:<9} {} ({} version(s))",
            t.0,
            t.1,
            t.2.format("%Y-%m-%d %H:%M:%S"),
            t.3,
            t.4.unwrap_or_else(|| "-".to_owned()),
            t.5
        );
    }
    Ok(())
}

/// ALTER ROLE … PASSWORD for the application roles, from the environment.
/// The password travels as a bound parameter into a transaction-local
/// setting and is quoted server-side, so no statement text (client or
/// server log) ever contains it.
async fn set_role_passwords(pool: &PgPool) -> Result<()> {
    for (role, var) in [
        ("lanka_api", "LANKA_API_PASSWORD"),
        ("lanka_ingest", "LANKA_INGEST_PASSWORD"),
        ("lanka_recipe", "LANKA_RECIPE_PASSWORD"),
        ("lanka_app", "LANKA_APP_PASSWORD"),
        ("lanka_analysis", "LANKA_ANALYSIS_PASSWORD"),
        ("lanka_snapshot", "LANKA_SNAPSHOT_PASSWORD"),
    ] {
        let Some(pw) = std::env::var(var).ok().filter(|v| !v.is_empty()) else {
            continue;
        };
        let mut tx = pool.begin().await?;
        sqlx::query("SELECT set_config('lanka.role', $1, true), set_config('lanka.pw', $2, true)")
            .bind(role)
            .bind(&pw)
            .execute(&mut *tx)
            .await?;
        sqlx::raw_sql(
            "DO $$ BEGIN
               EXECUTE format('ALTER ROLE %I PASSWORD %L', current_setting('lanka.role'), current_setting('lanka.pw'));
             END $$",
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        println!("password set for {role}");
    }
    Ok(())
}

/// Minimal HTTP/1.0 GET over TCP: succeeds on a 200 status line.
async fn probe(url: &str) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let rest = url
        .strip_prefix("http://")
        .context("probe supports http:// URLs only")?;
    let (hostport, path) = rest.split_once('/').unwrap_or((rest, ""));
    let fut = async {
        let mut s = tokio::net::TcpStream::connect(hostport).await?;
        s.write_all(format!("GET /{path} HTTP/1.0\r\nHost: {hostport}\r\n\r\n").as_bytes())
            .await?;
        let mut buf = vec![0u8; 64];
        let n = s.read(&mut buf).await?;
        anyhow::Ok(String::from_utf8_lossy(&buf[..n]).into_owned())
    };
    let head = tokio::time::timeout(std::time::Duration::from_secs(5), fut)
        .await
        .context("probe timed out")??;
    let line = head.lines().next().unwrap_or_default();
    anyhow::ensure!(
        line.split_whitespace().nth(1) == Some("200"),
        "probe: {line}"
    );
    Ok(())
}

/// Resolves on SIGINT or SIGTERM.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { () = ctrl_c => {}, () = term => {} }
    tracing::info!("shutdown requested");
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::Cli;

    fn assert_secret_env_values_hidden(cmd: &clap::Command, path: &str) {
        const SECRET_PARTS: [&str; 5] = ["URL", "PASSWORD", "TOKEN", "SECRET", "KEY"];
        for arg in cmd.get_arguments() {
            let Some(env) = arg.get_env().and_then(|s| s.to_str()) else {
                continue;
            };
            let upper = env.to_ascii_uppercase();
            if SECRET_PARTS.iter().any(|part| upper.contains(part)) {
                assert!(
                    arg.is_hide_env_values_set(),
                    "arg --{} in `{path}` reads {env} without hide_env_values = true",
                    arg.get_id()
                );
            }
        }
        for sub in cmd.get_subcommands() {
            let sub_path = format!("{path} {}", sub.get_name());
            assert_secret_env_values_hidden(sub, &sub_path);
        }
    }

    #[test]
    fn secret_env_args_hide_values_across_all_subcommands() {
        let cmd = Cli::command();
        assert_secret_env_values_hidden(&cmd, "lanka");
    }
}
