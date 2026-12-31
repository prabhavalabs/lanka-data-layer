//! The ingestion pipeline: one code path for every source (03 §1).
//!
//! ```text
//! discover ─► fetch ─► archive ─► extract ─► standardise ─► validate ─► stage ─► gate ─► publish | review
//!   │           │         L0         L1
//!   └ fingerprint└ conditional GET, per-host politeness, streamed to the store
//! ```
//!
//! Change detection is layered, cheapest first: (1) the candidate-set
//! fingerprint from `discover` equals the last successful run's → `no_change`
//! before anything is fetched; (2) the artifact set (sha256 per key) equals
//! the last successful run's → `no_change` before extract; (3) the staged
//! content equals the published version → `unchanged` with nothing written.
//! Every stage writes `ops.run_events`; any error closes the run as failed
//! (an `error` event of the status feed) — nothing fails silently.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use bytes::Bytes;
use futures::StreamExt;
use lanka_core::Profile;
use lanka_store::{BlobStore, FsStore, Ns};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::io::AsyncWriteExt;
use tokio::sync::{Mutex, Semaphore};

use crate::connector::{
    Candidate, CollectSink, Connector, DiscoverCtx, ExtractCtx, Fetched, HttpMethod, Lookup,
    ObsRow, Output, RunOptions, StdCtx, UnitRef, connector_for, implemented,
};
use crate::extract::{ExtractArtifact, ExtractOut, ExtractRef, from_parquet, to_parquet};
use crate::geo_load::{publish_admin_units, upsert_crosswalks};
use crate::publish::{PublishOpts, PublishResult, StageInput, publish_observations_with};
use crate::registry::Registry;
use crate::run::{Level, RunStatus, RunTracker, Stage};

const FETCH_ATTEMPTS: u32 = 3;
/// Concurrent requests per upstream host (03 §1).
const PER_HOST: usize = 2;
/// Longest `Retry-After` we honour inside a run.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);
/// Largest HTTP 200 body we open to check for an embedded JSON error envelope.
const ERROR_ENVELOPE_MAX_BYTES: u64 = 4096;

#[derive(Debug, Clone, Serialize)]
pub struct RunReport {
    pub run_id: i64,
    pub source_id: String,
    pub status: RunStatus,
    pub artifacts: usize,
    /// Artifacts actually downloaded (not 304, not local).
    pub fetched: usize,
    pub extracts: usize,
    pub published: Vec<PublishResult>,
    pub crosswalks: u64,
    /// Why the run ended early, if it did (`fingerprint`, `artifacts`).
    pub short_circuit: Option<String>,
}

impl RunReport {
    fn empty(source_id: &str, status: RunStatus) -> Self {
        Self {
            run_id: 0,
            source_id: source_id.to_owned(),
            status,
            artifacts: 0,
            fetched: 0,
            extracts: 0,
            published: Vec::new(),
            crosswalks: 0,
            short_circuit: None,
        }
    }
}

pub use crate::http::USER_AGENT;

/// The rustls connector client (see [`crate::http`] for the legacy hosts).
pub fn http_client() -> Result<reqwest::Client> {
    crate::http::client(crate::http::Tls::Modern)
}

/// Everything a run needs.
pub struct Env<'a> {
    pub pool: &'a PgPool,
    pub registry: &'a Registry,
    pub profile: &'a Profile,
    pub store: &'a dyn BlobStore,
}

fn connector(env: &Env<'_>, source_id: &str) -> Result<Arc<dyn Connector>> {
    env.registry
        .source(source_id)
        .with_context(|| format!("source {source_id:?} is not in the registry"))?;
    connector_for(env.registry, source_id)?.with_context(|| {
        format!(
            "no connector for source {source_id:?} (implemented: {})",
            implemented(env.registry).join(", ")
        )
    })
}

/// Runs one source end to end. The registry must already be synced.
pub async fn run_source(env: &Env<'_>, source_id: &str, opts: &RunOptions) -> Result<RunReport> {
    let c = connector(env, source_id)?;
    let trigger = if opts.trigger.is_empty() {
        "manual"
    } else {
        opts.trigger.as_str()
    };
    let run = RunTracker::start_for_job(env.pool, source_id, trigger, opts.job_id).await?;
    let result = execute(env, &run, c.as_ref(), opts).await;
    close(run, result).await
}

/// Re-runs `standardise` (and everything after it) over the extracts of the
/// source's latest extracting run — no network, no parsing of raw bytes.
/// Used after a registry, crosswalk or codelist change (03 §7).
pub async fn restandardise(env: &Env<'_>, source_id: &str) -> Result<RunReport> {
    restandardise_for_job(env, source_id, None).await
}

/// [`restandardise`] executed by a worker job.
pub async fn restandardise_for_job(
    env: &Env<'_>,
    source_id: &str,
    job_id: Option<i64>,
) -> Result<RunReport> {
    let c = connector(env, source_id)?;
    let run = RunTracker::start_for_job(env.pool, source_id, "restandardise", job_id).await?;
    let result = restandardise_inner(env, &run, c.as_ref()).await;
    close(run, result).await
}

async fn close(run: RunTracker, result: Result<RunReport>) -> Result<RunReport> {
    let run_id = run.run_id;
    match result {
        Ok(mut report) => {
            report.run_id = run_id;
            let mut msg = report
                .published
                .iter()
                .map(|p| format!("{} {} {}", p.dataset_id, p.dsv, p.outcome))
                .collect::<Vec<_>>()
                .join("; ");
            if let Some(s) = &report.short_circuit {
                msg = format!("{s} unchanged");
            }
            run.finish(report.status, &msg).await?;
            Ok(report)
        }
        Err(e) => {
            run.fail(&e).await?;
            Err(e)
        }
    }
}

/// Hash of everything about the source's configuration that changes what a
/// run produces: connector version, the source/dataset registry files and
/// the connector spec.
fn config_hash(env: &Env<'_>, c: &dyn Connector) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(c.version().as_bytes());
    h.update([0]);
    if let Some(s) = c.spec_sha256() {
        h.update(s);
    }
    if let Some(src) = env.registry.sources.get(c.source_id()) {
        h.update(src.sha256);
        for d in &src.spec.datasets {
            if let Some(ds) = env.registry.datasets.get(d) {
                h.update(ds.sha256);
            }
        }
    }
    h.update(env.profile.sha256);
    h.finalize().into()
}

/// Fingerprint of local candidate files (path, size, mtime) when the
/// connector gives none and every candidate is a local file.
fn local_fingerprint(cands: &[Candidate]) -> Option<[u8; 32]> {
    let mut h = Sha256::new();
    for c in cands {
        let p = c.local_path.as_ref()?;
        let m = std::fs::metadata(p).ok()?;
        let mtime = m
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos();
        h.update(format!(
            "{}\u{1f}{}\u{1f}{}\u{1f}{mtime}\n",
            c.key,
            p.display(),
            m.len()
        ));
    }
    Some(h.finalize().into())
}

fn keyed(tag: &[u8], config: &[u8; 32], payload: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(tag);
    h.update(config);
    h.update(payload);
    h.finalize().into()
}

/// (fingerprint, input_hash) of the source's last successful run.
///
/// A reviewer's rejection of one of the source's versions invalidates every
/// change key recorded before it: the next run fetches, extracts and stages
/// again instead of short-circuiting on the inputs that produced the
/// rejected version (no `--force` needed after a reject).
pub async fn last_change_keys(
    pool: &PgPool,
    source_id: &str,
) -> Result<(Option<Vec<u8>>, Option<Vec<u8>>)> {
    Ok(sqlx::query_as(
        "SELECT r.fingerprint, r.input_hash FROM ops.ingestion_runs r
         WHERE r.source_id = $1 AND r.status IN ('succeeded', 'no_change', 'needs_review')
           AND r.trigger <> 'restandardise'
           AND NOT EXISTS (
             SELECT 1 FROM data.dataset_versions v
             JOIN catalog.dataset_sources ds ON ds.dataset_id = v.dataset_id AND ds.source_id = $1
             WHERE v.status = 'rejected' AND v.reviewed_by IS NOT NULL AND v.reviewed_at >= r.started_at)
         ORDER BY r.id DESC LIMIT 1",
    )
    .bind(source_id)
    .fetch_optional(pool)
    .await?
    .unwrap_or_default())
}

async fn execute(
    env: &Env<'_>,
    run: &RunTracker,
    c: &dyn Connector,
    opts: &RunOptions,
) -> Result<RunReport> {
    let source_id = c.source_id().to_owned();
    let http = crate::http::Http::for_source(env.profile, env.registry.source(&source_id))?;
    let config = config_hash(env, c);
    let (prev_fp, prev_input) = last_change_keys(env.pool, &source_id).await?;

    // ── discover ──
    let dctx = DiscoverCtx {
        registry: env.registry,
        profile: env.profile,
        http: &http,
        opts,
        run: Some(run),
    };
    let disc = c.discover(&dctx).await.context("discover")?;
    ensure!(
        !disc.candidates.is_empty(),
        "discover found nothing to fetch"
    );
    let fingerprint = disc
        .fingerprint
        .or_else(|| local_fingerprint(&disc.candidates))
        .map(|f| keyed(b"lanka-fp-v1", &config, &f));
    run.info(
        Stage::Discover,
        &format!(
            "{} candidate(s); fingerprint {}",
            disc.candidates.len(),
            fingerprint.map_or_else(|| "none".to_owned(), |f| hex::encode(&f[..8]))
        ),
        Some(json!(
            disc.candidates.iter().map(|c| &c.key).collect::<Vec<_>>()
        )),
    )
    .await;
    if !opts.force
        && let Some(fp) = fingerprint
        && prev_fp.as_deref() == Some(fp.as_slice())
    {
        run.set_change_keys(
            c.version(),
            Some(fp),
            prev_input
                .as_deref()
                .and_then(|b| <[u8; 32]>::try_from(b).ok()),
        )
        .await?;
        run.info(
            Stage::Discover,
            "fingerprint unchanged: nothing fetched",
            None,
        )
        .await;
        let mut r = RunReport::empty(&source_id, RunStatus::NoChange);
        r.short_circuit = Some("fingerprint".to_owned());
        return Ok(r);
    }

    // ── fetch + archive ──
    let fetcher = Fetcher::new(env, run, &http, &source_id);
    let results = futures::future::join_all(
        disc.candidates
            .iter()
            .map(|c| fetcher.fetch(c, !opts.force && disc.settled.contains(&c.key))),
    )
    .await;
    let mut fetched = Vec::with_capacity(results.len());
    let mut downloaded = 0;
    for r in results {
        let (f, dl) = r?;
        downloaded += usize::from(dl);
        fetched.push(f);
    }
    let bytes: u64 = fetched.iter().map(|f| f.bytes).sum();
    run.info(
        Stage::Archive,
        &format!(
            "{} artifact(s), {bytes} bytes ({downloaded} downloaded)",
            fetched.len()
        ),
        None,
    )
    .await;
    let mut set = Sha256::new();
    let mut keys: Vec<(&str, &[u8; 32])> = fetched
        .iter()
        .map(|f| (f.key.as_str(), &f.sha256))
        .collect();
    keys.sort_unstable();
    for (k, s) in keys {
        set.update(k.as_bytes());
        set.update([0x1f]);
        set.update(s);
    }
    let input_hash = keyed(b"lanka-in-v1", &config, &set.finalize());
    run.set_change_keys(c.version(), fingerprint, Some(input_hash))
        .await?;
    if !opts.force && prev_input.as_deref() == Some(input_hash.as_slice()) {
        run.info(
            Stage::Archive,
            "artifacts identical to the last successful run",
            None,
        )
        .await;
        let mut r = RunReport::empty(&source_id, RunStatus::NoChange);
        r.artifacts = fetched.len();
        r.fetched = downloaded;
        r.short_circuit = Some("artifacts".to_owned());
        return Ok(r);
    }

    // the files are needed from here on: read back any that were pruned (ADR 0029)
    crate::srcarchive::readthrough::ensure_fetched(env.pool, env.store, &fetched).await?;

    // ── grid (rasters, WP-05): canonical arrays are the L1 of a raster ──
    if let Some(r) = c.grid() {
        let mut report = crate::grid::build_and_publish(env, run, c, r, &fetched).await?;
        if report.published.iter().any(|p| p.outcome == "held") {
            run.set_change_keys(c.version(), None, None).await?;
        }
        report.fetched = downloaded;
        return Ok(report);
    }

    // ── extract (L1) ──
    let sandbox = lanka_extractd::Sandbox::from_env()?;
    let ectx = ExtractCtx {
        registry: env.registry,
        profile: env.profile,
        sandbox: &sandbox,
    };
    let outs = c.extract(&ectx, &fetched).await.context("extract")?;
    let artifacts: Vec<ExtractArtifact> = fetched
        .iter()
        .map(|f| ExtractArtifact {
            artifact_id: f.artifact_id,
            key: f.key.clone(),
            url: f.url.clone(),
            sha256: f.sha256,
        })
        .collect();
    let mut extracts = Vec::with_capacity(outs.len());
    for out in outs {
        extracts.push(persist_extract(env, run, c, out, &artifacts).await?);
    }
    run.info(
        Stage::Extract,
        &format!(
            "{} extract(s): {}",
            extracts.len(),
            extracts
                .iter()
                .map(|e| format!("{} rows {}", e.data.len(), hex::encode(&e.sha256[..8])))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        None,
    )
    .await;

    let artifact_ids: Vec<i64> = fetched.iter().map(|f| f.artifact_id).collect();
    let mut report = standardise_and_publish(env, run, c, extracts, &artifact_ids).await?;
    if report.published.iter().any(|p| p.outcome == "held") {
        // Nothing was staged for the held dataset(s); clear change keys so the
        // run after the release train does not short-circuit on these inputs.
        run.set_change_keys(c.version(), None, None).await?;
    }
    report.fetched = downloaded;
    Ok(report)
}

async fn restandardise_inner(
    env: &Env<'_>,
    run: &RunTracker,
    c: &dyn Connector,
) -> Result<RunReport> {
    let ids: Vec<StoredExtract> = sqlx::query_as(
        "SELECT e.id, e.sha256, e.store_key, e.extractor, e.extractor_ver
         FROM ops.run_extracts re JOIN ops.extracts e ON e.id = re.extract_id
         WHERE re.run_id = (SELECT max(re2.run_id) FROM ops.run_extracts re2
                            JOIN ops.ingestion_runs r ON r.id = re2.run_id
                            WHERE r.source_id = $1 AND r.status <> 'failed')
         ORDER BY e.id",
    )
    .bind(c.source_id())
    .fetch_all(env.pool)
    .await?;
    ensure!(
        !ids.is_empty(),
        "no stored extracts for {}: run `lanka ingest run {}` first",
        c.source_id(),
        c.source_id()
    );
    let (extracts, artifact_ids) = load_stored(env, run, c, ids).await?;
    run.info(
        Stage::Extract,
        &format!("{} stored extract(s) loaded (offline)", extracts.len()),
        None,
    )
    .await;
    standardise_and_publish(env, run, c, extracts, &artifact_ids).await
}

/// `(id, sha256, store_key, extractor, extractor_ver)` of a stored extract.
type StoredExtract = (i64, Vec<u8>, String, String, String);

/// Loads stored extracts (store + artifact lists) and links them to `run`.
async fn load_stored(
    env: &Env<'_>,
    run: &RunTracker,
    c: &dyn Connector,
    ids: Vec<StoredExtract>,
) -> Result<(Vec<ExtractRef>, Vec<i64>)> {
    let mut extracts = Vec::new();
    let mut artifact_ids: Vec<i64> = Vec::new();
    for (id, sha, key, extractor, ver) in ids {
        if ver != c.version() {
            run.warn(
                Stage::Extract,
                &format!(
                    "extract {id} was written by {extractor} {ver}; connector is {}",
                    c.version()
                ),
                None,
            )
            .await;
        }
        let sha256: [u8; 32] = sha.as_slice().try_into().context("extract sha256")?;
        let blob = lanka_store::BlobRef {
            ns: Ns::Extract,
            key,
            sha256,
            bytes: 0,
        };
        // a pruned extract is rebuilt from its artifacts and proven (ADR 0029)
        let bytes = crate::srcarchive::extracts::extract_bytes(env, c, id, &blob).await?;
        let data = tokio::task::spawn_blocking(move || from_parquet(bytes)).await??;
        let arts: Vec<(i32, i64, String, String, Vec<u8>)> = sqlx::query_as(
            "SELECT x.idx, x.artifact_id, x.key, x.url, a.sha256
             FROM ops.extract_artifacts x JOIN ops.artifacts a ON a.id = x.artifact_id
             WHERE x.extract_id = $1 ORDER BY x.idx",
        )
        .bind(id)
        .fetch_all(env.pool)
        .await?;
        let mut artifacts = Vec::with_capacity(arts.len());
        for (idx, aid, key, url, sha) in arts {
            let i = usize::try_from(idx)?;
            ensure!(
                i == artifacts.len(),
                "extract {id}: artifact list has a gap at {i}"
            );
            if artifact_ids.len() <= i {
                artifact_ids.resize(i + 1, 0);
            }
            ensure!(
                artifact_ids[i] == 0 || artifact_ids[i] == aid,
                "extracts disagree about artifact {i}"
            );
            artifact_ids[i] = aid;
            artifacts.push(ExtractArtifact {
                artifact_id: aid,
                key,
                url,
                sha256: sha.as_slice().try_into().context("artifact sha256")?,
            });
        }
        sqlx::query("INSERT INTO ops.run_extracts VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(run.run_id)
            .bind(id)
            .execute(env.pool)
            .await?;
        extracts.push(ExtractRef {
            id,
            sha256,
            extractor,
            extractor_ver: ver,
            artifacts,
            data: Arc::new(data),
        });
    }
    Ok((extracts, artifact_ids))
}

/// The extract `lanka extract publish x<id>` standardises: an approved
/// class-C extract, or the reviewer's corrected child of one (`manual`,
/// written by `lanka review approve` when cells were corrected or rejected;
/// a child supersedes its parent). Anything else is refused.
pub async fn approved_class_c(pool: &PgPool, extract_id: i64) -> Result<i64> {
    let row = crate::review::extract_row(pool, extract_id).await?;
    let class_c = if row.is_class_c() {
        true
    } else if let Some(parent) = row.parent_id {
        crate::review::extract_row(pool, parent).await?.is_class_c()
    } else {
        false
    };
    ensure!(
        class_c,
        "x{extract_id} is not a class-C extract (reader {}); class A/B extracts are published by `lanka ingest run`",
        row.reader.as_deref().unwrap_or("none")
    );
    ensure!(
        row.approved_at.is_some(),
        "x{extract_id} is not approved: sign its cells with `lanka review sign x{extract_id} …`, \
         then `lanka review approve x{extract_id} --by NAME`"
    );
    let child: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM ops.extracts WHERE parent_id = $1 AND approved_at IS NOT NULL
         ORDER BY id DESC LIMIT 1",
    )
    .bind(extract_id)
    .fetch_optional(pool)
    .await?;
    Ok(child.unwrap_or(extract_id))
}

/// `lanka extract publish x<id>`: standardise (and everything after it:
/// expectations, staging, the review gate) over one approved class-C
/// extract, as a run of the extract's source. The version is created with
/// the dataset's class (B/C stay in review for the owner).
pub async fn publish_extract(env: &Env<'_>, extract_id: i64) -> Result<RunReport> {
    let use_id = approved_class_c(env.pool, extract_id).await?;
    let row = crate::review::extract_row(env.pool, use_id).await?;
    let c = connector(env, &row.source_id)?;
    let run = RunTracker::start(env.pool, &row.source_id, "manual").await?;
    let result = async {
        run.info(
            Stage::Extract,
            &format!(
                "class-C extract x{use_id} (approved by {})",
                row.approved_by.as_deref().unwrap_or("?")
            ),
            Some(json!({ "extract_id": use_id, "requested": extract_id })),
        )
        .await;
        let ids = vec![(
            row.id,
            row.sha256.clone(),
            row.store_key.clone(),
            row.extractor.clone(),
            row.extractor_ver.clone(),
        )];
        let (extracts, artifact_ids) = load_stored(env, &run, c.as_ref(), ids).await?;
        standardise_and_publish(env, &run, c.as_ref(), extracts, &artifact_ids).await
    }
    .await;
    close(run, result).await
}

/// The Parquet bytes of an extract: what `persist_extract` stores and what an
/// extract rebuild must reproduce exactly (ADR 0029).
pub(crate) fn encode_extract(
    out: &ExtractOut,
    extractor: &str,
    ver: &str,
    source: &str,
) -> Result<Vec<u8>> {
    to_parquet(
        out,
        &[
            ("extractor", extractor),
            ("extractor_ver", ver),
            ("source", source),
        ],
    )
}

/// Writes an extract to the store (content-addressed Parquet) and indexes it.
pub(crate) async fn persist_extract(
    env: &Env<'_>,
    run: &RunTracker,
    c: &dyn Connector,
    out: ExtractOut,
    artifacts: &[ExtractArtifact],
) -> Result<ExtractRef> {
    let shape = out.shape();
    let rows = i64::try_from(out.len())?;
    let (extractor, ver, source) = (
        c.extractor().to_owned(),
        c.version().to_owned(),
        c.source_id().to_owned(),
    );
    let reader = extract_reader(&out);
    let out = Arc::new(out);
    let enc = {
        let (o, e, v, s) = (out.clone(), extractor.clone(), ver.clone(), source.clone());
        tokio::task::spawn_blocking(move || encode_extract(&o, &e, &v, &s)).await??
    };
    let (blob, created) = env.store.put_cas(Ns::Extract, Bytes::from(enc)).await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ops.extracts (sha256, source_id, shape, extractor, extractor_ver, template_sha256, rows,
            bytes, store_key, run_id, reader)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
         ON CONFLICT (sha256) DO UPDATE SET reader = coalesce(ops.extracts.reader, EXCLUDED.reader),
                                                local = true
         RETURNING id",
    )
    .bind(blob.sha256.as_slice())
    .bind(&source)
    .bind(shape.as_str())
    .bind(&extractor)
    .bind(&ver)
    .bind(c.spec_sha256().as_ref().map(<[u8; 32]>::as_slice))
    .bind(rows)
    .bind(i64::try_from(blob.bytes)?)
    .bind(&blob.key)
    .bind(run.run_id)
    .bind(reader)
    .fetch_one(env.pool)
    .await?;
    let idx: Vec<i32> = (0..artifacts.len())
        .map(i32::try_from)
        .collect::<std::result::Result<_, _>>()?;
    sqlx::query(
        "INSERT INTO ops.extract_artifacts (extract_id, idx, artifact_id, key, url)
         SELECT $1, * FROM unnest($2::int[], $3::bigint[], $4::text[], $5::text[])
         ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(&idx)
    .bind(artifacts.iter().map(|a| a.artifact_id).collect::<Vec<_>>())
    .bind(artifacts.iter().map(|a| a.key.clone()).collect::<Vec<_>>())
    .bind(artifacts.iter().map(|a| a.url.clone()).collect::<Vec<_>>())
    .execute(env.pool)
    .await?;
    sqlx::query("INSERT INTO ops.run_extracts VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(run.run_id)
        .bind(id)
        .execute(env.pool)
        .await?;
    run.event(
        Level::Debug,
        Stage::Extract,
        &format!("{} extract {} ({rows} rows)", shape.as_str(), blob.hex()),
        Some(json!({ "extract_id": id, "new": created, "bytes": blob.bytes })),
    )
    .await;
    Ok(ExtractRef {
        id,
        sha256: blob.sha256,
        extractor,
        extractor_ver: ver,
        artifacts: artifacts.to_vec(),
        data: out,
    })
}

/// Admin units of the profile's scheme for `standardise` (read once per run),
/// and the country's land area buffered by the snap distance (features).
pub async fn load_lookup(pool: &PgPool, profile: &Profile) -> Result<Lookup> {
    let coverage = crate::features::load_coverage(pool, profile).await?;
    let units: Vec<(String, i16, String, Option<String>)> =
        sqlx::query_as("SELECT pcode, level, name_en, parent_pcode FROM geo.admin_units")
            .fetch_all(pool)
            .await?;
    Ok(Lookup {
        units: units
            .into_iter()
            .map(|(code, level, name_en, parent)| UnitRef {
                code,
                level,
                name_en,
                parent,
            })
            .collect(),
        coverage,
    })
}

/// Takes the extracts by value and hands them to
/// [`Connector::standardise_owned`]: their rows are freed as soon as they are
/// standardised, so a large extract (the OSM features) is not held next to
/// its standardised rows, nor kept while those are published.
async fn standardise_and_publish(
    env: &Env<'_>,
    run: &RunTracker,
    c: &dyn Connector,
    extracts: Vec<ExtractRef>,
    artifact_ids: &[i64],
) -> Result<RunReport> {
    let lookup = load_lookup(env.pool, env.profile).await?;
    let sctx = StdCtx::new(env.registry, env.profile, &lookup);
    let mut sink = CollectSink::default();
    let extract_ids: Vec<i64> = extracts.iter().map(|e| e.id).collect();
    c.standardise_owned(&sctx, extracts, &mut sink)
        .context("standardise")?;
    for w in sctx.take_warnings() {
        run.warn(Stage::Standardise, &w, None).await;
    }
    let outputs = sink.finish()?;
    let parsed: usize = outputs
        .iter()
        .map(|o| match o {
            Output::Observations { rows, .. } => rows.len(),
            Output::AdminUnits { units, .. } => units.len(),
            Output::Crosswalks { rows, .. } => rows.len(),
            Output::Features { rows, .. } => rows.len(),
        })
        .sum();
    run.info(
        Stage::Standardise,
        &format!("{parsed} record(s) standardised"),
        None,
    )
    .await;
    // Grid unit assignment for features (WP-05 lookups), when built.
    let grid_units = if outputs.iter().any(|o| matches!(o, Output::Features { .. })) {
        match crate::features::load_grid_units(env.pool, env.store, env.profile).await {
            Ok(g) => g,
            Err(e) => {
                run.warn(
                    Stage::Validate,
                    &format!("grid unit lookup not used (polygon path only): {e:#}"),
                    None,
                )
                .await;
                None
            }
        }
    } else {
        None
    };

    let mut published = Vec::new();
    let mut crosswalks = 0;
    let mut written: i64 = 0;
    for out in outputs {
        match out {
            Output::Observations {
                dataset_id,
                vintage,
                rows,
            } => {
                run.info(
                    Stage::Validate,
                    &format!("validating {} rows for {dataset_id}", rows.len()),
                    None,
                )
                .await;
                let opts = expectations(env, run, &lookup, &dataset_id, &rows).await?;
                let r = publish_observations_with(
                    env.pool,
                    env.registry,
                    env.profile,
                    StageInput {
                        run_id: run.run_id,
                        dataset_id: &dataset_id,
                        vintage: vintage.as_deref(),
                        rows: &rows,
                        artifact_ids,
                        extract_ids: &extract_ids,
                    },
                    &opts,
                )
                .await
                .with_context(|| format!("publishing {dataset_id}"))?;
                run.info(
                    Stage::Publish,
                    &format!("{dataset_id}: {} — {}", r.outcome, r.note),
                    Some(json!(r)),
                )
                .await;
                written += r.rows_written;
                published.push(r);
            }
            Output::AdminUnits {
                dataset_id,
                boundary_set,
                units,
            } => {
                let r = publish_admin_units(
                    env.pool,
                    env.profile,
                    run.run_id,
                    &dataset_id,
                    &boundary_set,
                    &units,
                    artifact_ids,
                    &extract_ids,
                )
                .await
                .with_context(|| format!("publishing {dataset_id}"))?;
                run.info(
                    Stage::Publish,
                    &format!("{dataset_id}: {} — {}", r.outcome, r.note),
                    Some(json!(r)),
                )
                .await;
                written += r.rows_written;
                published.push(r);
            }
            Output::Features {
                dataset_id,
                vintage,
                rows,
            } => {
                run.info(
                    Stage::Validate,
                    &format!("validating {} features for {dataset_id}", rows.len()),
                    None,
                )
                .await;
                {
                    let exps = crate::expect::for_dataset(env.registry, &dataset_id)?;
                    let class = env
                        .registry
                        .dataset(&dataset_id)
                        .map_or("A", |d| d.publication_class.as_str());
                    let results = crate::expect::check_geometry(
                        &exps,
                        &crate::expect::feature_items(&rows),
                        env.profile,
                        class,
                    );
                    log_results(run, &dataset_id, &results).await;
                    crate::expect::ensure_passed(&dataset_id, &results)?;
                }
                let r = crate::features::publish_features(
                    env.pool,
                    env.registry,
                    env.profile,
                    crate::features::FeatureStageInput {
                        run_id: run.run_id,
                        dataset_id: &dataset_id,
                        vintage: vintage.as_deref(),
                        rows: &rows,
                        artifact_ids,
                        extract_ids: &extract_ids,
                        coverage: lookup.coverage.as_deref(),
                        grid_units: grid_units.as_ref(),
                    },
                )
                .await
                .with_context(|| format!("publishing {dataset_id}"))?;
                run.info(
                    Stage::Publish,
                    &format!("{dataset_id}: {} — {}", r.outcome, r.note),
                    Some(json!(r)),
                )
                .await;
                written += r.rows_written;
                published.push(r);
            }
            Output::Crosswalks { source_id, rows } => {
                crosswalks += upsert_crosswalks(env.pool, &source_id, &rows).await?;
                run.info(
                    Stage::Publish,
                    &format!("{} crosswalk row(s) upserted", rows.len()),
                    None,
                )
                .await;
            }
        }
    }
    run.add_counts(
        i32::try_from(artifact_ids.len())?,
        i64::try_from(parsed)?,
        written,
    )
    .await?;
    let status = if published.iter().any(|p| p.outcome == "in_review") {
        RunStatus::NeedsReview
    } else if published
        .iter()
        .all(|p| matches!(p.outcome, "unchanged" | "held"))
    {
        RunStatus::NoChange
    } else {
        RunStatus::Succeeded
    };
    Ok(RunReport {
        run_id: 0,
        source_id: c.source_id().to_owned(),
        status,
        artifacts: artifact_ids.len(),
        fetched: 0,
        extracts: extract_ids.len(),
        published,
        crosswalks,
        short_circuit: None,
    })
}

/// Writes expectation results to the run log.
async fn log_results(run: &RunTracker, dataset_id: &str, results: &[crate::expect::CheckResult]) {
    for r in results {
        let msg = format!("{dataset_id}: {}", r.line());
        if r.passed {
            run.info(Stage::Validate, &msg, None).await;
        } else {
            run.warn(Stage::Validate, &msg, None).await;
        }
    }
}

/// Evaluates a dataset's expectations on the standardised rows (03 §5.2).
/// Class A fails here on an error; B/C carry the failures into review.
pub(crate) async fn expectations(
    env: &Env<'_>,
    run: &RunTracker,
    lookup: &Lookup,
    dataset_id: &str,
    rows: &[ObsRow],
) -> Result<PublishOpts> {
    let exps = crate::expect::for_dataset(env.registry, dataset_id)?;
    if exps.is_empty() {
        return Ok(PublishOpts::default());
    }
    let class = env
        .registry
        .dataset(dataset_id)
        .map_or_else(|| "A".to_owned(), |d| d.publication_class.clone());
    let prev_rows: Option<i64> = sqlx::query_scalar(
        "SELECT row_count FROM data.dataset_versions
         WHERE dataset_id = $1 AND status = 'published' ORDER BY seq DESC LIMIT 1",
    )
    .bind(dataset_id)
    .fetch_optional(env.pool)
    .await?;
    let ctx = crate::expect::ObsCtx {
        registry: env.registry,
        profile: env.profile,
        lookup,
        class: &class,
        prev_rows,
        today: chrono::Utc::now().date_naive(),
    };
    let results = crate::expect::check_observations(&exps, rows, &ctx);
    log_results(run, dataset_id, &results).await;
    if class == "A" {
        crate::expect::ensure_passed(dataset_id, &results)?;
    }
    let staged: Vec<crate::expect::Expectation> = exps
        .into_iter()
        .filter(|e| {
            matches!(
                e.check,
                crate::expect::Check::Sql { .. } | crate::expect::Check::RevisionLimit { .. }
            )
        })
        .collect();
    Ok(PublishOpts {
        gate: crate::expect::revision_limits(
            &staged,
            (
                crate::publish::MAX_CHANGED_SHARE,
                crate::publish::MAX_REMOVED_SHARE,
            ),
        ),
        results,
        staged,
    })
}

// ───────────────────────────── fetch ───────────────────────────────────────

/// The previous artifact fetched from a URL (conditional-GET validators).
struct Prior {
    id: i64,
    sha256: [u8; 32],
    bytes: i64,
    etag: Option<String>,
    last_modified: Option<String>,
    media_type: Option<String>,
}

/// (id, sha256, bytes, etag, last_modified, media_type)
type PriorRow = (
    i64,
    Vec<u8>,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// Per-host politeness: at most [`PER_HOST`] requests in flight and at most
/// `LANKA_FETCH_RPS` request starts per second (default 1).
struct HostGate {
    sem: Semaphore,
    next: Mutex<Instant>,
}

struct Fetcher<'a> {
    env: &'a Env<'a>,
    run: &'a RunTracker,
    http: &'a crate::http::Http,
    source_id: &'a str,
    hosts: std::sync::Mutex<HashMap<String, Arc<HostGate>>>,
    interval: Duration,
    max_retry_after: Duration,
    backoff_base: Duration,
}

impl<'a> Fetcher<'a> {
    fn new(
        env: &'a Env<'a>,
        run: &'a RunTracker,
        http: &'a crate::http::Http,
        source_id: &'a str,
    ) -> Self {
        let rps: f64 = std::env::var("LANKA_FETCH_RPS")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|v: &f64| *v > 0.0)
            .unwrap_or(1.0);
        Self {
            env,
            run,
            http,
            source_id,
            hosts: std::sync::Mutex::new(HashMap::new()),
            interval: Duration::from_secs_f64(1.0 / rps),
            max_retry_after: MAX_RETRY_AFTER,
            backoff_base: Duration::from_millis(500),
        }
    }

    fn gate(&self, url: &str) -> Arc<HostGate> {
        let host = reqwest::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default();
        let mut m = self
            .hosts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        m.entry(host)
            .or_insert_with(|| {
                Arc::new(HostGate {
                    sem: Semaphore::new(PER_HOST),
                    next: Mutex::new(Instant::now()),
                })
            })
            .clone()
    }

    async fn prior(&self, url: &str) -> Result<Option<Prior>> {
        let r: Option<PriorRow> = sqlx::query_as(
            "SELECT id, sha256, bytes, etag, last_modified, media_type FROM ops.artifacts
             WHERE source_id = $1 AND url = $2 AND purged_at IS NULL
             ORDER BY fetched_at DESC, id DESC LIMIT 1",
        )
        .bind(self.source_id)
        .bind(url)
        .fetch_optional(self.env.pool)
        .await?;
        Ok(
            r.and_then(|(id, sha, bytes, etag, last_modified, media_type)| {
                Some(Prior {
                    id,
                    sha256: sha.as_slice().try_into().ok()?,
                    bytes,
                    etag,
                    last_modified,
                    media_type,
                })
            }),
        )
    }

    /// Whether an archived raw blob is available locally or in the verified
    /// GitHub mirror (`ensure_fetched` reads mirrored blobs back before extract).
    async fn blob_available(&self, sha256: &[u8; 32]) -> Result<bool> {
        let key = Ns::Raw.cas_key(sha256);
        Ok(self.env.store.exists(Ns::Raw, &key).await?
            || crate::srcarchive::readthrough::is_mirrored(
                self.env.pool,
                &hex::encode(sha256.as_slice()),
            )
            .await?)
    }

    /// Fetches (or reads) one candidate into the store and records the
    /// artifact. Returns whether bytes were downloaded.
    async fn fetch(&self, c: &Candidate, reuse: bool) -> Result<(Fetched, bool)> {
        let store = self.env.store;
        let (blob, created, etag, last_modified, media_type, status, downloaded) = match &c
            .local_path
        {
            Some(p) => {
                let (b, created) = store
                    .put_cas_file(Ns::Raw, p)
                    .await
                    .with_context(|| format!("archiving {}", p.display()))?;
                (b, created, None, None, c.media_type.clone(), None, false)
            }
            None => {
                let prior = self.prior(&c.url).await?;
                if reuse
                    && let Some(p) = &prior
                    && self.blob_available(&p.sha256).await?
                {
                    self.run
                        .event(
                            Level::Debug,
                            Stage::Fetch,
                            &format!("{}: settled, archived copy reused", c.key),
                            None,
                        )
                        .await;
                    return Ok((
                        self.link(
                            c,
                            p.id,
                            p.sha256,
                            u64::try_from(p.bytes)?,
                            p.media_type.clone(),
                        )
                        .await?,
                        false,
                    ));
                }
                match self.http_get(c, prior.as_ref()).await? {
                    Got::NotModified => {
                        let p = prior.context("304 without a prior artifact")?;
                        if self.blob_available(&p.sha256).await? {
                            self.run
                                .event(
                                    Level::Debug,
                                    Stage::Fetch,
                                    &format!("{}: 304 not modified", c.key),
                                    None,
                                )
                                .await;
                            return Ok((
                                self.link(c, p.id, p.sha256, u64::try_from(p.bytes)?, p.media_type)
                                    .await?,
                                false,
                            ));
                        }
                        // Blob missing (purged or restored store): fetch it again.
                        match self.http_get(c, None).await? {
                            Got::Body(b) => b.into_parts(store).await?,
                            Got::NotModified => bail!("{}: 304 to an unconditional GET", c.url),
                        }
                    }
                    Got::Body(b) => b.into_parts(store).await?,
                }
            }
        };
        let artifact_id: i64 = sqlx::query_scalar(
            "INSERT INTO ops.artifacts (sha256, source_id, url, fetched_at, bytes, media_type, etag, last_modified,
                edition, archive_path, http_status)
             VALUES ($1, $2, $3, now(), $4, $5, $6, $7, $8, $9, $10)
             ON CONFLICT (sha256) DO UPDATE SET
               fetched_at = CASE
                 WHEN ops.artifacts.source_id = EXCLUDED.source_id
                  AND ops.artifacts.url = EXCLUDED.url
                 THEN EXCLUDED.fetched_at
                 ELSE ops.artifacts.fetched_at
               END,
               etag = coalesce(EXCLUDED.etag, ops.artifacts.etag),
               last_modified = coalesce(EXCLUDED.last_modified, ops.artifacts.last_modified),
               local = true
             RETURNING id",
        )
        .bind(blob.sha256.as_slice())
        .bind(self.source_id)
        .bind(&c.url)
        .bind(i64::try_from(blob.bytes)?)
        .bind(&media_type)
        .bind(etag)
        .bind(last_modified)
        .bind(&c.edition)
        .bind(blob.rel_path())
        .bind(status)
        .fetch_one(self.env.pool)
        .await?;
        self.run
            .event(
                Level::Debug,
                Stage::Fetch,
                &format!("{} → {}", c.key, blob.hex()),
                Some(json!({ "url": c.url, "bytes": blob.bytes, "new": created })),
            )
            .await;
        Ok((
            self.link(c, artifact_id, blob.sha256, blob.bytes, media_type)
                .await?,
            downloaded,
        ))
    }

    async fn link(
        &self,
        c: &Candidate,
        artifact_id: i64,
        sha256: [u8; 32],
        bytes: u64,
        media_type: Option<String>,
    ) -> Result<Fetched> {
        sqlx::query("INSERT INTO ops.run_artifacts (run_id, artifact_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(self.run.run_id)
            .bind(artifact_id)
            .execute(self.env.pool)
            .await?;
        let key = Ns::Raw.cas_key(&sha256);
        let path =
            self.env.store.local_path(Ns::Raw, &key).context(
                "the store has no local path for raw artifacts (S3 cache not implemented)",
            )?;
        Ok(Fetched {
            key: c.key.clone(),
            url: c.url.clone(),
            artifact_id,
            sha256,
            path,
            bytes,
            media_type,
        })
    }

    async fn http_get(&self, c: &Candidate, prior: Option<&Prior>) -> Result<Got> {
        let gate = self.gate(&c.url);
        let _permit = gate.sem.acquire().await?;
        let mut last_err = anyhow!("no attempt made");
        for attempt in 1..=FETCH_ATTEMPTS {
            {
                let mut next = gate.next.lock().await;
                let now = Instant::now();
                if *next > now {
                    tokio::time::sleep(*next - now).await;
                }
                *next = Instant::now() + self.interval;
            }
            let mut req = match c.method {
                HttpMethod::Get => self.http.get(&c.url),
                HttpMethod::Post => self.http.post(&c.url),
            };
            for (k, v) in &c.headers {
                req = req.header(k, v);
            }
            if let Some(b) = &c.body {
                req = req.body(b.clone());
            }
            if let Some(p) = prior {
                if let Some(e) = &p.etag {
                    req = req.header(reqwest::header::IF_NONE_MATCH, e);
                }
                if let Some(lm) = &p.last_modified {
                    req = req.header(reqwest::header::IF_MODIFIED_SINCE, lm);
                }
            }
            let mut wait = self.backoff_base * (attempt * attempt);
            match req.send().await {
                Ok(resp) if resp.status() == reqwest::StatusCode::NOT_MODIFIED => {
                    return Ok(Got::NotModified);
                }
                Ok(resp) if resp.status().is_success() => match self.stream_body(c, resp).await {
                    Ok(b) => match inspect_body(&c.url, &b, wait, self.max_retry_after).await {
                        Ok(EnvelopeDecision::Accept) => return Ok(Got::Body(b)),
                        Ok(EnvelopeDecision::Reject {
                            error,
                            wait: next_wait,
                            stop,
                        }) => {
                            let _ = tokio::fs::remove_file(&b.tmp).await;
                            last_err = anyhow!("{error}");
                            wait = next_wait;
                            if stop {
                                break;
                            }
                        }
                        Err(e) => {
                            let _ = tokio::fs::remove_file(&b.tmp).await;
                            last_err = e;
                        }
                    },
                    Err(e) => last_err = e,
                },
                Ok(resp) => {
                    if let Some(s) = resp
                        .headers()
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.trim().parse::<u64>().ok())
                    {
                        wait = Duration::from_secs(s).min(self.max_retry_after);
                    }
                    let status = resp.status();
                    last_err = anyhow!("HTTP {status}");
                    if status.is_client_error() && status != reqwest::StatusCode::TOO_MANY_REQUESTS
                    {
                        break; // 4xx other than 429 will not get better by retrying
                    }
                }
                Err(e) => last_err = e.into(),
            }
            if attempt < FETCH_ATTEMPTS {
                self.run
                    .warn(
                        Stage::Fetch,
                        &format!("{} attempt {attempt} failed: {last_err:#}", c.key),
                        None,
                    )
                    .await;
                tokio::time::sleep(wait).await;
            }
        }
        Err(last_err.context(format!("fetching {}", c.url)))
    }

    /// Streams a response body into a store scratch file, hashing as it goes.
    async fn stream_body(&self, c: &Candidate, resp: reqwest::Response) -> Result<Body> {
        let header = |n: reqwest::header::HeaderName| {
            resp.headers()
                .get(n)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let etag = header(reqwest::header::ETAG);
        let last_modified = header(reqwest::header::LAST_MODIFIED);
        let media_type = header(reqwest::header::CONTENT_TYPE).or_else(|| c.media_type.clone());
        let status = i16::try_from(resp.status().as_u16()).ok();
        let tmp = self.env.store.tmp_file(&c.key)?;
        let mut file = tokio::fs::File::create(&tmp)
            .await
            .with_context(|| format!("creating {}", tmp.display()))?;
        let mut h = Sha256::new();
        let mut len = 0u64;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = match chunk {
                Ok(c) => c,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&tmp).await;
                    return Err(e.into());
                }
            };
            h.update(&chunk);
            len += chunk.len() as u64;
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        drop(file);
        Ok(Body {
            tmp,
            sha256: h.finalize().into(),
            bytes: len,
            etag,
            last_modified,
            media_type,
            status,
        })
    }
}

/// Outcome of inspecting an HTTP 200 body for an embedded JSON error envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
enum EnvelopeDecision {
    /// Normal payload (or larger than [`ERROR_ENVELOPE_MAX_BYTES`]): keep it.
    Accept,
    /// Upstream error inside a 200 answer: discard the body and retry unless `stop`.
    Reject {
        error: String,
        wait: Duration,
        stop: bool,
    },
}

/// Pure decision for a small HTTP 200 body: rejects JSON error envelopes,
/// waits `max_retry_after` on 429, keeps `default_wait` otherwise, and stops
/// retrying on 4xx other than 429.
fn decide_error_envelope(
    body: &[u8],
    default_wait: Duration,
    max_retry_after: Duration,
) -> EnvelopeDecision {
    let Some((code, message)) = crate::http::error_envelope(body) else {
        return EnvelopeDecision::Accept;
    };
    let wait = if code == 429 {
        max_retry_after
    } else {
        default_wait
    };
    let stop = (400..=499).contains(&code) && code != 429;
    EnvelopeDecision::Reject {
        error: format!("upstream error {code} in a 200 answer: {message}"),
        wait,
        stop,
    }
}

/// Everything a 200 answer must pass before it is archived: it is not a web
/// page sent in place of a data file, and not a JSON error envelope.
async fn inspect_body(
    url: &str,
    b: &Body,
    default_wait: Duration,
    max_retry_after: Duration,
) -> Result<EnvelopeDecision> {
    use tokio::io::AsyncReadExt;
    let mut head = Vec::with_capacity(crate::http::WEB_PAGE_HEAD);
    tokio::fs::File::open(&b.tmp)
        .await
        .with_context(|| format!("opening {} to check what it is", b.tmp.display()))?
        .take(crate::http::WEB_PAGE_HEAD as u64)
        .read_to_end(&mut head)
        .await?;
    if let Some(title) = crate::http::web_page_for_data(url, &head) {
        return Ok(EnvelopeDecision::Reject {
            error: format!(
                "the publisher answered with a web page instead of the file (\"{title}\"): {url}"
            ),
            wait: default_wait,
            stop: false,
        });
    }
    inspect_200_body(&b.tmp, b.bytes, default_wait, max_retry_after).await
}

/// Reads `path` only when `bytes <= ERROR_ENVELOPE_MAX_BYTES` and runs
/// [`decide_error_envelope`]. Bodies over 4 KiB are never opened.
async fn inspect_200_body(
    path: &Path,
    bytes: u64,
    default_wait: Duration,
    max_retry_after: Duration,
) -> Result<EnvelopeDecision> {
    if bytes > ERROR_ENVELOPE_MAX_BYTES {
        return Ok(EnvelopeDecision::Accept);
    }
    let buf = tokio::fs::read(path)
        .await
        .with_context(|| format!("reading {} to check for error envelope", path.display()))?;
    Ok(decide_error_envelope(&buf, default_wait, max_retry_after))
}

enum Got {
    NotModified,
    Body(Body),
}

struct Body {
    tmp: std::path::PathBuf,
    sha256: [u8; 32],
    bytes: u64,
    etag: Option<String>,
    last_modified: Option<String>,
    media_type: Option<String>,
    status: Option<i16>,
}

type Parts = (
    lanka_store::BlobRef,
    bool,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i16>,
    bool,
);

impl Body {
    async fn into_parts(self, store: &dyn BlobStore) -> Result<Parts> {
        let (b, created) = store
            .adopt_tmp(Ns::Raw, &self.tmp, self.sha256, self.bytes)
            .await?;
        Ok((
            b,
            created,
            self.etag,
            self.last_modified,
            self.media_type,
            self.status,
            true,
        ))
    }
}

/// The store root a CLI or test uses: `LANKA_STORE_DIR`, else the
/// deprecated `LANKA_DATA_DIR`, else `<repo>/data/v2` beside the registry.
#[must_use]
pub fn default_store(registry_dir: &Path) -> FsStore {
    FsStore::new(lanka_store::root_from_env(
        registry_dir
            .parent()
            .unwrap_or(Path::new("."))
            .join("data/v2"),
    ))
}

/// Convenience used by the CLI and tests: a shared, loaded registry.
pub fn load_registry(dir: &Path) -> Result<Arc<Registry>> {
    Ok(Arc::new(Registry::load(dir)?))
}

/// The reader of a cells extract when every cell has the same one
/// (`pdftotext`, `calamine`, `llm_dual`, …), recorded on `ops.extracts`.
#[must_use]
pub fn extract_reader(out: &ExtractOut) -> Option<String> {
    let cells = out.cells();
    let first = cells.first()?.reader.as_str();
    cells
        .iter()
        .all(|c| c.reader == first)
        .then(|| first.to_owned())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use sqlx::{Connection, Executor, PgConnection};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    const ARCGIS_429: &[u8] = br#"{"error":{"code":429,"message":"Unable to perform query. Too many requests.","details":["API calls quota exceeded (542 request units)! maximum allowed request units (500) per Minute. Retry after 60 sec."]}}"#;

    #[test]
    fn decide_error_envelope_handles_429_4xx_5xx_and_valid_bodies() {
        let default_wait = Duration::from_millis(500);

        assert_eq!(
            decide_error_envelope(ARCGIS_429, default_wait, MAX_RETRY_AFTER),
            EnvelopeDecision::Reject {
                error: "upstream error 429 in a 200 answer: Unable to perform query. Too many requests."
                    .to_owned(),
                wait: MAX_RETRY_AFTER,
                stop: false,
            }
        );

        assert_eq!(
            decide_error_envelope(
                br#"{"error":{"code":500,"message":"server busy"}}"#,
                default_wait,
                MAX_RETRY_AFTER,
            ),
            EnvelopeDecision::Reject {
                error: "upstream error 500 in a 200 answer: server busy".to_owned(),
                wait: default_wait,
                stop: false,
            }
        );

        for code in [400, 403, 404, 499] {
            let body = format!(r#"{{"error":{{"code":{code},"message":"bad"}}}}"#);
            assert_eq!(
                decide_error_envelope(body.as_bytes(), default_wait, MAX_RETRY_AFTER),
                EnvelopeDecision::Reject {
                    error: format!("upstream error {code} in a 200 answer: bad"),
                    wait: default_wait,
                    stop: true,
                }
            );
        }

        let geojson = br#"{"type":"FeatureCollection","features":[]}"#;
        assert_eq!(
            decide_error_envelope(geojson, default_wait, MAX_RETRY_AFTER),
            EnvelopeDecision::Accept
        );
    }

    #[tokio::test]
    async fn inspect_200_body_never_opens_bodies_over_4096_bytes() {
        let default_wait = Duration::from_millis(500);
        let dir = std::env::temp_dir().join(format!("lanka-env-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");

        // A missing path proves `inspect_200_body` does not open the file:
        // opening it would return Err.
        let missing = dir.join("does-not-exist.json");
        assert_eq!(
            inspect_200_body(&missing, 5120, default_wait, MAX_RETRY_AFTER)
                .await
                .expect("5 KB body must be accepted without opening"),
            EnvelopeDecision::Accept
        );
        assert_eq!(
            inspect_200_body(
                &missing,
                ERROR_ENVELOPE_MAX_BYTES + 1,
                default_wait,
                MAX_RETRY_AFTER
            )
            .await
            .expect("4097 B body must be accepted without opening"),
            EnvelopeDecision::Accept
        );
        assert!(
            inspect_200_body(
                &missing,
                ERROR_ENVELOPE_MAX_BYTES,
                default_wait,
                MAX_RETRY_AFTER
            )
            .await
            .is_err(),
            "4096 B body must be opened and checked"
        );

        // Also check a real 5 KB valid JSON file on disk and a small error envelope.
        let mut big = String::from(r#"{"type":"FeatureCollection","features":[],"pad":""#);
        big.push_str(&"x".repeat(5120 - big.len() - 2));
        big.push_str("\"}");
        assert_eq!(big.len(), 5120);
        let big_path = dir.join("big.json");
        std::fs::write(&big_path, big.as_bytes()).expect("write big");
        assert_eq!(
            inspect_200_body(&big_path, big.len() as u64, default_wait, MAX_RETRY_AFTER)
                .await
                .expect("big"),
            EnvelopeDecision::Accept
        );

        let err_path = dir.join("err.json");
        std::fs::write(&err_path, ARCGIS_429).expect("write err");
        assert_eq!(
            inspect_200_body(
                &err_path,
                ARCGIS_429.len() as u64,
                default_wait,
                MAX_RETRY_AFTER
            )
            .await
            .expect("err"),
            EnvelopeDecision::Reject {
                error: "upstream error 429 in a 200 answer: Unable to perform query. Too many requests."
                    .to_owned(),
                wait: MAX_RETRY_AFTER,
                stop: false,
            }
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Serves a scripted sequence of HTTP 200 bodies on a local loopback port.
    async fn serve_sequence(bodies: Vec<Vec<u8>>) -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let idx = hits_srv.fetch_add(1, Ordering::SeqCst);
                let body = bodies
                    .get(idx)
                    .cloned()
                    .unwrap_or_else(|| bodies.last().cloned().unwrap_or_default());
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = stream.read(&mut buf).await;
                    let mut resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .into_bytes();
                    resp.extend_from_slice(&body);
                    let _ = stream.write_all(&resp).await;
                });
            }
        });
        (format!("http://{addr}"), hits)
    }

    fn count_files(dir: &Path) -> usize {
        if !dir.exists() {
            return 0;
        }
        let mut n = 0;
        let mut stack = vec![dir.to_path_buf()];
        while let Some(p) = stack.pop() {
            for entry in std::fs::read_dir(&p).expect("read_dir") {
                let entry = entry.expect("entry");
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    n += 1;
                }
            }
        }
        n
    }

    async fn run_fetcher_test<F, Fut>(tag: &str, f: F)
    where
        F: FnOnce(PgPool, std::path::PathBuf, Registry, Profile) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send,
    {
        let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
            eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
            return;
        };
        let db = format!("lanka_it_{tag}_{}", std::process::id());
        let mut admin = PgConnection::connect(&admin_url)
            .await
            .expect("connect admin");
        let drop_sql = format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)");
        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop_sql.clone())))
            .await
            .expect("drop");
        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
                "CREATE DATABASE {db}"
            ))))
            .await
            .expect("create");
        let base = admin_url
            .rsplit_once('/')
            .map_or(admin_url.as_str(), |(b, _)| b);
        let db_url = format!("{base}/{db}");
        let store_dir = std::env::temp_dir().join(format!("lanka-{tag}-{}", std::process::id()));

        let res = tokio::spawn(async move {
            let pool = lanka_core::db::connect(&db_url, lanka_core::db::PoolRole::Ingest)
                .await
                .expect("connect");
            lanka_core::db::migrate(&pool).await.expect("migrate");
            let reg_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../registry");
            let reg = Registry::load(&reg_root).expect("registry");
            let profile = Profile::discover(&reg_root)
                .and_then(Profile::load)
                .expect("profile");
            reg.sync(&pool, &profile).await.expect("sync");
            let _ = std::fs::remove_dir_all(&store_dir);

            f(pool.clone(), store_dir.clone(), reg, profile).await;

            pool.close().await;
            let _ = std::fs::remove_dir_all(&store_dir);
        })
        .await;

        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop_sql)))
            .await
            .expect("drop test db");
        if let Err(e) = res {
            std::panic::resume_unwind(e.into_panic());
        }
    }

    #[tokio::test]
    async fn fetch_retries_error_envelope_and_archives_only_valid_body() {
        run_fetcher_test("fetch_err_env", |pool, store_dir, reg, profile| async move {
            let store = FsStore::new(&store_dir);
            let env = Env {
                pool: &pool,
                registry: &reg,
                profile: &profile,
                store: &store,
            };
            let run = RunTracker::start(&pool, "irrigation-river-gauges", "manual")
                .await
                .expect("run");
            let http = crate::http::Http::modern().expect("http");
            let mut fetcher = Fetcher::new(&env, &run, &http, "irrigation-river-gauges");
            fetcher.interval = Duration::ZERO;
            fetcher.max_retry_after = Duration::from_millis(5);
            fetcher.backoff_base = Duration::from_millis(5);

            // 1. Two 429 error envelopes in HTTP 200, followed by valid GeoJSON on attempt 3.
            let valid = br#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"station":"A"}}]}"#.to_vec();
            let (base_url, hits) = serve_sequence(vec![
                ARCGIS_429.to_vec(),
                ARCGIS_429.to_vec(),
                valid.clone(),
            ])
            .await;
            let cand = Candidate {
                key: "gauges".to_owned(),
                url: format!("{base_url}/query"),
                ..Default::default()
            };
            let (fetched, downloaded) = fetcher
                .fetch(&cand, false)
                .await
                .expect("must succeed on attempt 3");
            assert!(downloaded);
            assert_eq!(hits.load(Ordering::SeqCst), 3);
            assert_eq!(fetched.bytes, valid.len() as u64);
            assert_eq!(std::fs::read(&fetched.path).expect("read blob"), valid);

            let artifact_count: i64 = sqlx::query_scalar("SELECT count(*) FROM ops.artifacts")
                .fetch_one(&pool)
                .await
                .expect("count");
            assert_eq!(artifact_count, 1, "only the valid artifact must be archived");
            assert_eq!(
                count_files(&store_dir.join("raw")),
                1,
                "only one raw blob must exist in store"
            );
            assert_eq!(
                count_files(&store_dir.join("tmp")),
                0,
                "rejected temp files must be deleted"
            );

            // 2. A 400 error envelope in HTTP 200 stops after the first attempt without retrying.
            let err_400 = br#"{"error":{"code":400,"message":"Invalid query."}}"#.to_vec();
            let (bad_url, bad_hits) = serve_sequence(vec![err_400, valid.clone()]).await;
            let bad_cand = Candidate {
                key: "gauges-bad".to_owned(),
                url: format!("{bad_url}/query"),
                ..Default::default()
            };
            let err = fetcher
                .fetch(&bad_cand, false)
                .await
                .expect_err("400 error envelope must fail");
            assert_eq!(bad_hits.load(Ordering::SeqCst), 1, "400 must not retry");
            assert!(
                format!("{err:#}").contains("upstream error 400 in a 200 answer: Invalid query."),
                "unexpected error: {err:#}"
            );
            assert_eq!(
                count_files(&store_dir.join("tmp")),
                0,
                "rejected 400 temp file must be deleted"
            );

            // A maintenance page in place of a file: refused, never archived, and the file is
            // taken when it is back.
            let page = b"<!DOCTYPE html><html><head><title>Temporary unavailability of services</title>".to_vec();
            let (page_url, page_hits) = serve_sequence(vec![page.clone(), page.clone(), page]).await;
            let page_cand = Candidate {
                key: "rp10".to_owned(),
                url: format!("{page_url}/RP10_depth.tif"),
                ..Default::default()
            };
            let err = fetcher
                .fetch(&page_cand, false)
                .await
                .expect_err("a web page is not a TIFF");
            assert_eq!(
                page_hits.load(Ordering::SeqCst),
                usize::try_from(FETCH_ATTEMPTS).expect("attempts")
            );
            assert!(
                format!("{err:#}").contains("web page instead of the file (\"Temporary unavailability of services\")"),
                "unexpected error: {err:#}"
            );
            assert_eq!(count_files(&store_dir.join("raw")), 1, "the page is not archived");
            assert_eq!(count_files(&store_dir.join("tmp")), 0);

            // 3. A 5 KB valid JSON body succeeds cleanly on attempt 1.
            let mut big = String::from(r#"{"type":"FeatureCollection","features":[],"pad":""#);
            big.push_str(&"x".repeat(5120 - big.len() - 2));
            big.push_str("\"}");
            let (big_url, big_hits) = serve_sequence(vec![big.as_bytes().to_vec()]).await;
            let big_cand = Candidate {
                key: "gauges-big".to_owned(),
                url: format!("{big_url}/query"),
                ..Default::default()
            };
            let (big_fetched, _) = fetcher.fetch(&big_cand, false).await.expect("5 KB fetch");
            assert_eq!(big_hits.load(Ordering::SeqCst), 1);
            assert_eq!(big_fetched.bytes, 5120);

            run.finish(RunStatus::Succeeded, "done")
                .await
                .expect("finish");
        })
        .await;
    }

    #[tokio::test]
    async fn fetch_fails_after_three_error_envelopes_with_upstream_message() {
        run_fetcher_test("fetch_err_exhausted", |pool, store_dir, reg, profile| async move {
            let store = FsStore::new(&store_dir);
            let env = Env {
                pool: &pool,
                registry: &reg,
                profile: &profile,
                store: &store,
            };
            let run = RunTracker::start(&pool, "irrigation-river-gauges", "manual")
                .await
                .expect("run");
            let http = crate::http::Http::modern().expect("http");
            let mut fetcher = Fetcher::new(&env, &run, &http, "irrigation-river-gauges");
            fetcher.interval = Duration::ZERO;
            fetcher.max_retry_after = Duration::from_millis(5);
            fetcher.backoff_base = Duration::from_millis(5);

            let (base_url, hits) = serve_sequence(vec![
                ARCGIS_429.to_vec(),
                ARCGIS_429.to_vec(),
                ARCGIS_429.to_vec(),
            ])
            .await;
            let cand = Candidate {
                key: "gauges".to_owned(),
                url: format!("{base_url}/query"),
                ..Default::default()
            };
            let err = fetcher
                .fetch(&cand, false)
                .await
                .expect_err("three error envelopes in a row must fail the fetch");
            assert_eq!(
                hits.load(Ordering::SeqCst),
                usize::try_from(FETCH_ATTEMPTS).expect("attempts")
            );
            assert!(
                format!("{err:#}").contains(
                    "upstream error 429 in a 200 answer: Unable to perform query. Too many requests."
                ),
                "unexpected error: {err:#}"
            );

            let artifact_count: i64 = sqlx::query_scalar("SELECT count(*) FROM ops.artifacts")
                .fetch_one(&pool)
                .await
                .expect("count");
            assert_eq!(artifact_count, 0, "error envelopes must not be archived");
            assert_eq!(count_files(&store_dir.join("raw")), 0);
            assert_eq!(count_files(&store_dir.join("tmp")), 0);

            run.finish(RunStatus::Failed, "exhausted")
                .await
                .expect("finish");
        })
        .await;
    }

    #[tokio::test]
    async fn fetch_repeated_artifact_updates_fetched_at_for_prior() {
        run_fetcher_test("fetch_aba", |pool, store_dir, reg, profile| async move {
            let store = FsStore::new(&store_dir);
            let env = Env {
                pool: &pool,
                registry: &reg,
                profile: &profile,
                store: &store,
            };
            let run = RunTracker::start(&pool, "irrigation-river-gauges", "manual")
                .await
                .expect("run");
            let http = crate::http::Http::modern().expect("http");
            let mut fetcher = Fetcher::new(&env, &run, &http, "irrigation-river-gauges");
            fetcher.interval = Duration::ZERO;
            fetcher.max_retry_after = Duration::from_millis(5);
            fetcher.backoff_base = Duration::from_millis(5);

            let body_a = br#"{"version":"A","value":1}"#.to_vec();
            let body_b = br#"{"version":"B","value":2}"#.to_vec();
            let (base_url, hits) =
                serve_sequence(vec![body_a.clone(), body_b.clone(), body_a.clone()]).await;
            let cand = Candidate {
                key: "series".to_owned(),
                url: format!("{base_url}/series"),
                ..Default::default()
            };

            let (f1, dl1) = fetcher.fetch(&cand, false).await.expect("fetch A1");
            assert!(dl1);
            assert_eq!(
                fetcher
                    .prior(&cand.url)
                    .await
                    .expect("prior")
                    .expect("A1")
                    .sha256,
                f1.sha256
            );

            let (f2, dl2) = fetcher.fetch(&cand, false).await.expect("fetch B");
            assert!(dl2);
            assert_ne!(f2.sha256, f1.sha256);
            assert_eq!(
                fetcher
                    .prior(&cand.url)
                    .await
                    .expect("prior")
                    .expect("B")
                    .sha256,
                f2.sha256
            );

            // Seeing A again hits ON CONFLICT (sha256) and must advance fetched_at.
            let (f3, dl3) = fetcher.fetch(&cand, false).await.expect("fetch A2");
            assert!(dl3);
            assert_eq!(f3.artifact_id, f1.artifact_id);
            let p3 = fetcher.prior(&cand.url).await.expect("prior").expect("A2");
            assert_eq!(
                p3.sha256, f1.sha256,
                "prior must return A after sequence A, B, A"
            );
            assert_eq!(p3.id, f1.artifact_id);

            // Settled reuse must now return A without making another HTTP request.
            let (f4, dl4) = fetcher.fetch(&cand, true).await.expect("reuse A");
            assert!(!dl4);
            assert_eq!(f4.sha256, f1.sha256);
            assert_eq!(hits.load(Ordering::SeqCst), 3);

            run.finish(RunStatus::Succeeded, "done")
                .await
                .expect("finish");
        })
        .await;
    }

    #[tokio::test]
    async fn fetch_other_url_same_bytes_does_not_override_prior() {
        run_fetcher_test(
            "fetch_other_url",
            |pool, store_dir, reg, profile| async move {
                let store = FsStore::new(&store_dir);
                let env = Env {
                    pool: &pool,
                    registry: &reg,
                    profile: &profile,
                    store: &store,
                };
                let run = RunTracker::start(&pool, "irrigation-river-gauges", "manual")
                    .await
                    .expect("run");
                let http = crate::http::Http::modern().expect("http");
                let mut fetcher = Fetcher::new(&env, &run, &http, "irrigation-river-gauges");
                fetcher.interval = Duration::ZERO;
                fetcher.max_retry_after = Duration::from_millis(5);
                fetcher.backoff_base = Duration::from_millis(5);

                let placeholder_a = br#"{"status":"placeholder","rows":[]}"#.to_vec();
                let full_b = br#"{"status":"ready","rows":[{"value":42}]}"#.to_vec();
                let (base_url, hits) = serve_sequence(vec![
                    placeholder_a.clone(),
                    full_b.clone(),
                    placeholder_a.clone(),
                    placeholder_a.clone(),
                ])
                .await;

                let cand_d = Candidate {
                    key: "day_2026-12-01".to_owned(),
                    url: format!("{base_url}/day/2026-12-01"),
                    ..Default::default()
                };
                let cand_d1 = Candidate {
                    key: "day_2026-12-02".to_owned(),
                    url: format!("{base_url}/day/2026-12-02"),
                    ..Default::default()
                };

                // 1. URL D fetches placeholder A.
                let (f_a, dl_a) = fetcher.fetch(&cand_d, false).await.expect("fetch D -> A");
                assert!(dl_a);
                let fetched_at_a: chrono::DateTime<chrono::Utc> =
                    sqlx::query_scalar("SELECT fetched_at FROM ops.artifacts WHERE id = $1")
                        .bind(f_a.artifact_id)
                        .fetch_one(&pool)
                        .await
                        .expect("fetched_at A");

                // 2. URL D then fetches full body B.
                let (f_b, dl_b) = fetcher.fetch(&cand_d, false).await.expect("fetch D -> B");
                assert!(dl_b);
                assert_ne!(f_b.sha256, f_a.sha256);
                assert_eq!(
                    fetcher
                        .prior(&cand_d.url)
                        .await
                        .expect("prior D")
                        .expect("B")
                        .sha256,
                    f_b.sha256
                );

                // 3. Different URL D+1 fetches the same placeholder bytes A.
                //    This conflicts on sha256 with D's row for A, so fetched_at must stay unchanged.
                let (f_d1, dl_d1) = fetcher
                    .fetch(&cand_d1, false)
                    .await
                    .expect("fetch D+1 -> A");
                assert!(dl_d1);
                assert_eq!(f_d1.artifact_id, f_a.artifact_id);
                let fetched_at_a_after_d1: chrono::DateTime<chrono::Utc> =
                    sqlx::query_scalar("SELECT fetched_at FROM ops.artifacts WHERE id = $1")
                        .bind(f_a.artifact_id)
                        .fetch_one(&pool)
                        .await
                        .expect("fetched_at A after D+1");
                assert_eq!(
                    fetched_at_a_after_d1, fetched_at_a,
                    "conflict from a different URL must not advance fetched_at"
                );

                // prior(D) and settled reuse of D must still return B.
                let prior_d = fetcher
                    .prior(&cand_d.url)
                    .await
                    .expect("prior D")
                    .expect("B");
                assert_eq!(
                    prior_d.sha256, f_b.sha256,
                    "prior(D) must still return B after D+1 fetched A"
                );
                assert_eq!(prior_d.id, f_b.artifact_id);

                let (reused_d, dl_reuse) = fetcher.fetch(&cand_d, true).await.expect("reuse D");
                assert!(!dl_reuse);
                assert_eq!(reused_d.sha256, f_b.sha256);
                assert_eq!(hits.load(Ordering::SeqCst), 3);

                // 4. A different source fetching URL D with bytes A also must not advance fetched_at.
                let other_run = RunTracker::start(&pool, "cbsl-exchange-rates", "manual")
                    .await
                    .expect("other run");
                let mut other_fetcher =
                    Fetcher::new(&env, &other_run, &http, "cbsl-exchange-rates");
                other_fetcher.interval = Duration::ZERO;
                other_fetcher.max_retry_after = Duration::from_millis(5);
                other_fetcher.backoff_base = Duration::from_millis(5);

                let (f_other, dl_other) = other_fetcher
                    .fetch(&cand_d, false)
                    .await
                    .expect("fetch other source -> A");
                assert!(dl_other);
                assert_eq!(f_other.artifact_id, f_a.artifact_id);
                let fetched_at_a_after_other: chrono::DateTime<chrono::Utc> =
                    sqlx::query_scalar("SELECT fetched_at FROM ops.artifacts WHERE id = $1")
                        .bind(f_a.artifact_id)
                        .fetch_one(&pool)
                        .await
                        .expect("fetched_at A after other source");
                assert_eq!(
                    fetched_at_a_after_other, fetched_at_a,
                    "conflict from a different source must not advance fetched_at"
                );
                assert_eq!(
                    fetcher
                        .prior(&cand_d.url)
                        .await
                        .expect("prior D after other source")
                        .expect("B")
                        .sha256,
                    f_b.sha256
                );
                assert_eq!(hits.load(Ordering::SeqCst), 4);

                other_run
                    .finish(RunStatus::Succeeded, "done")
                    .await
                    .expect("finish other");
                run.finish(RunStatus::Succeeded, "done")
                    .await
                    .expect("finish");
            },
        )
        .await;
    }

    /// Serves `[{"date":"<day>","value":10}]` for `GET /day/<day>` and records
    /// every requested path.
    async fn serve_days() -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits = Arc::new(std::sync::Mutex::new(Vec::new()));
        let hits_srv = Arc::clone(&hits);
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let hits_req = Arc::clone(&hits_srv);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let line = std::str::from_utf8(&buf[..n])
                        .unwrap_or("")
                        .lines()
                        .next()
                        .unwrap_or("");
                    let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
                    let day = path.rsplit('/').next().unwrap_or("");
                    let body = format!(r#"[{{"date":"{day}","value":10}}]"#);
                    hits_req.lock().expect("hits").push(path);
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                });
            }
        });
        (format!("http://{addr}"), hits)
    }

    #[tokio::test]
    async fn dates_refetch_days_reuses_settled_artifacts() {
        let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
            eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
            return;
        };
        let db = format!("lanka_it_dates_refetch_{}", std::process::id());
        let mut admin = PgConnection::connect(&admin_url)
            .await
            .expect("connect admin");
        let drop_sql = format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)");
        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop_sql.clone())))
            .await
            .expect("drop");
        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
                "CREATE DATABASE {db}"
            ))))
            .await
            .expect("create");
        let base = admin_url
            .rsplit_once('/')
            .map_or(admin_url.as_str(), |(b, _)| b);
        let db_url = format!("{base}/{db}");

        let res = tokio::spawn(async move {
            let pool = lanka_core::db::connect(&db_url, lanka_core::db::PoolRole::Ingest)
                .await
                .expect("connect");
            lanka_core::db::migrate(&pool).await.expect("migrate");

            let (base_url, hits) = serve_days().await;
            let tmp = std::env::temp_dir().join(format!("lanka-dates-refetch-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&tmp);
            let reg_dir = tmp.join("registry");
            for d in ["schema", "sources", "datasets", "codelists", "connectors"] {
                std::fs::create_dir_all(reg_dir.join(d)).expect("mkdir");
            }
            let repo_reg = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../registry");
            for f in [
                "source.schema.json",
                "dataset.schema.json",
                "codelist.schema.json",
                "units.schema.json",
                "connector.schema.json",
            ] {
                std::fs::copy(repo_reg.join("schema").join(f), reg_dir.join("schema").join(f))
                    .expect("copy schema");
            }
            std::fs::write(
                reg_dir.join("units.yaml"),
                "units:\n  - { code: '{thing}', label: things, kind: count }\n",
            )
            .expect("units");
            std::fs::write(
                reg_dir.join("sources/daily-test.yaml"),
                "id: daily-test\npublisher: Test\ntitle: Daily test\nhomepage: https://example.org\n\
                 access: {method: api, endpoint: https://example.org, auth: none}\n\
                 licence: {id: cc-by-4.0, status: open}\ncadence: {frequency: daily}\n\
                 geo: {levels: [national], join: none}\nthemes: [ECON]\ndatasets: [daily-ds]\n\
                 priority: P3\neffort: S\nstatus: active\n",
            )
            .expect("source");
            std::fs::write(
                reg_dir.join("datasets/daily-ds.yaml"),
                "id: daily-ds\ntitle: Daily ds\ndescription: Test daily dataset.\nsource_ids: [daily-test]\n\
                 indicators:\n  - {id: test.daily_val, label: Daily, unit: '{thing}', measure_type: count,\n\
                 \x20     aggregation: sum, class: official, dims: [], geo_levels: [national], period_type: day}\n\
                 time_coverage: {from: '2026-12-01'}\nmethod: Test.\nlimits: [Test.]\npublication_class: A\n",
            )
            .expect("dataset");
            std::fs::write(
                reg_dir.join("connectors/daily-test.yaml"),
                format!(
                    "source: daily-test\ndriver: http_json\nversion: 1.0.0\n\
                     discover:\n  kind: dates\n  dates: {{ from: '2026-12-01', to: '2026-12-04', refetch_days: 2 }}\n\
                     \x20 files:\n    - {{ key: v, url: '{base_url}/day/{{date}}' }}\n\
                     extract:\n  format: json\n  tables:\n    - {{ id: t, path: $, fields: {{ date: date, value: value }} }}\n\
                     standardise:\n  dataset: daily-ds\n  tables: [{{ id: t, source: ^t$ }}]\n  outputs:\n\
                     \x20   - table: t\n      method: api\n      indicator: {{ value: test.daily_val }}\n\
                     \x20     geo: {{ root: true }}\n      period: {{ column: date, freq: D, parse: '%Y-%m-%d' }}\n\
                     \x20     value: {{ column: value }}\n"
                ),
            )
            .expect("connector");

            let reg = Registry::load(&reg_dir).expect("load registry");
            let profile = Profile::discover(&repo_reg)
                .and_then(Profile::load)
                .expect("profile");
            reg.sync(&pool, &profile).await.expect("sync");
            sqlx::query(
                "INSERT INTO geo.units (code, scheme_id, level, name_en) VALUES ('LK', 'admin', 0, 'Sri Lanka')",
            )
            .execute(&pool)
            .await
            .expect("geo root");

            let store = FsStore::new(tmp.join("store"));
            let env = Env {
                pool: &pool,
                registry: &reg,
                profile: &profile,
                store: &store,
            };
            let take_hits = || {
                let mut v = std::mem::take(&mut *hits.lock().expect("hits"));
                v.sort();
                v
            };

            // 1. First run fetches every candidate (4 days).
            let r1 = run_source(&env, "daily-test", &RunOptions::default())
                .await
                .expect("run 1");
            assert_eq!(r1.status, RunStatus::Succeeded);
            assert_eq!(r1.artifacts, 4);
            assert_eq!(r1.fetched, 4);
            assert_eq!(
                take_hits(),
                vec![
                    "/day/2026-12-01",
                    "/day/2026-12-02",
                    "/day/2026-12-03",
                    "/day/2026-12-04",
                ]
            );
            let h1: Vec<u8> =
                sqlx::query_scalar("SELECT input_hash FROM ops.ingestion_runs WHERE id = $1")
                    .bind(r1.run_id)
                    .fetch_one(&pool)
                    .await
                    .expect("h1");
            let linked1: Vec<i64> = sqlx::query_scalar(
                "SELECT artifact_id FROM ops.run_artifacts WHERE run_id = $1 ORDER BY artifact_id",
            )
            .bind(r1.run_id)
            .fetch_all(&pool)
            .await
            .expect("linked1");
            assert_eq!(linked1.len(), 4);

            // 2. Second run requests only the last `refetch_days` (2) days and ends no_change.
            let r2 = run_source(&env, "daily-test", &RunOptions::default())
                .await
                .expect("run 2");
            assert_eq!(r2.status, RunStatus::NoChange);
            assert_eq!(r2.short_circuit.as_deref(), Some("artifacts"));
            assert_eq!(r2.artifacts, 4);
            assert_eq!(r2.fetched, 2);
            assert_eq!(take_hits(), vec!["/day/2026-12-03", "/day/2026-12-04"]);
            let h2: Vec<u8> =
                sqlx::query_scalar("SELECT input_hash FROM ops.ingestion_runs WHERE id = $1")
                    .bind(r2.run_id)
                    .fetch_one(&pool)
                    .await
                    .expect("h2");
            assert_eq!(h2, h1, "input_hash must still cover every candidate");
            let linked2: Vec<i64> = sqlx::query_scalar(
                "SELECT artifact_id FROM ops.run_artifacts WHERE run_id = $1 ORDER BY artifact_id",
            )
            .bind(r2.run_id)
            .fetch_all(&pool)
            .await
            .expect("linked2");
            assert_eq!(linked2, linked1, "reused artifacts must be linked to the run");
            let reused_msgs: Vec<String> = sqlx::query_scalar(
                "SELECT message FROM ops.run_events WHERE run_id = $1 AND message LIKE '%settled, archived copy reused' ORDER BY message",
            )
            .bind(r2.run_id)
            .fetch_all(&pool)
            .await
            .expect("reused events");
            assert_eq!(
                reused_msgs,
                vec![
                    "v_2026-12-01: settled, archived copy reused",
                    "v_2026-12-02: settled, archived copy reused",
                ]
            );

            // 3. Removing one settled artifact's blob (not mirrored) re-fetches that candidate.
            let sha01: Vec<u8> = sqlx::query_scalar(
                "SELECT sha256 FROM ops.artifacts WHERE source_id = 'daily-test' AND url LIKE '%/day/2026-12-01'",
            )
            .fetch_one(&pool)
            .await
            .expect("sha01");
            let sha01: [u8; 32] = sha01.as_slice().try_into().expect("32 bytes");
            let blob_path = store
                .local_path(Ns::Raw, &Ns::Raw.cas_key(&sha01))
                .expect("local path");
            std::fs::remove_file(&blob_path).expect("remove blob");
            assert!(!store.exists(Ns::Raw, &Ns::Raw.cas_key(&sha01)).await.expect("exists"));

            let r3 = run_source(&env, "daily-test", &RunOptions::default())
                .await
                .expect("run 3");
            assert_eq!(r3.status, RunStatus::NoChange);
            assert_eq!(r3.artifacts, 4);
            assert_eq!(r3.fetched, 3);
            assert_eq!(
                take_hits(),
                vec!["/day/2026-12-01", "/day/2026-12-03", "/day/2026-12-04"]
            );
            assert!(store.exists(Ns::Raw, &Ns::Raw.cas_key(&sha01)).await.expect("restored"));

            // 4. `--force` fetches everything.
            let r4 = run_source(
                &env,
                "daily-test",
                &RunOptions {
                    force: true,
                    ..RunOptions::default()
                },
            )
            .await
            .expect("run 4");
            assert_eq!(r4.artifacts, 4);
            assert_eq!(r4.fetched, 4);
            assert_eq!(
                take_hits(),
                vec![
                    "/day/2026-12-01",
                    "/day/2026-12-02",
                    "/day/2026-12-03",
                    "/day/2026-12-04",
                ]
            );

            pool.close().await;
            let _ = std::fs::remove_dir_all(&tmp);
        })
        .await;

        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop_sql)))
            .await
            .expect("drop test db");
        if let Err(e) = res {
            std::panic::resume_unwind(e.into_panic());
        }
    }
}
