//! Intermediate extracts on demand (ADR 0029).
//!
//! An extract (`ops.extracts`, `Ns::Extract`) is derived from its artifacts by
//! a connector's `extract`, which "reads archived files only: no network, no
//! database". So a missing extract blob can be recomputed, and it is *proven*
//! right: it is adopted only when its sha256 equals the one recorded.
//!
//! * [`extract_bytes`] is the read-through used by re-standardise: a blob that
//!   is not in the store is rebuilt from its artifacts (themselves read back
//!   from GitHub when pruned).
//! * [`prove`] rebuilds extracts in memory and records
//!   `rebuild_verified_at` / `rebuild_extractor_ver` when the sha256 came out
//!   identical; an extract that does not reproduce is left alone.
//! * [`prune`] deletes only proven extracts, whose connector (code or driver
//!   spec) is still at the version that wrote them and whose artifacts are all
//!   still obtainable (in the store or verified on GitHub).
//!
//! Never rebuildable, so never pruned: reviewed or corrected extracts
//! (`approved_at`, `parent_id`, an extract that has a corrected child), and
//! extracts read by anything but a deterministic reader (OCR, LLM, manual).

use anyhow::{Context, Result, anyhow, bail, ensure};
use bytes::Bytes;
use lanka_store::{BlobRef, Ns};
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::readthrough::local_file;
use crate::connector::{Connector, ExtractCtx, Fetched, connector_for};
use crate::docs::mirror::human_bytes;
use crate::pipeline::{Env, encode_extract};

/// Readers whose output is a pure function of the file's bytes.
#[must_use]
pub fn deterministic_reader(reader: Option<&str>) -> bool {
    matches!(reader, None | Some("calamine" | "scraper" | "pdftotext"))
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Meta {
    pub id: i64,
    pub sha256: Vec<u8>,
    pub source_id: String,
    pub extractor: String,
    pub extractor_ver: String,
    pub reader: Option<String>,
    pub parent_id: Option<i64>,
    pub approved: bool,
    pub has_child: bool,
    pub store_key: String,
    pub bytes: i64,
    pub local: bool,
    pub rebuild_verified: bool,
    pub rebuild_extractor_ver: Option<String>,
}

const META: &str =
    "SELECT e.id, e.sha256, e.source_id, e.extractor, e.extractor_ver, e.reader, e.parent_id,
        e.approved_at IS NOT NULL AS approved,
        EXISTS (SELECT 1 FROM ops.extracts c WHERE c.parent_id = e.id) AS has_child,
        e.store_key, e.bytes, e.local,
        e.rebuild_verified_at IS NOT NULL AS rebuild_verified, e.rebuild_extractor_ver
   FROM ops.extracts e";

impl Meta {
    /// Why this extract can never be rebuilt, if so.
    #[must_use]
    pub fn never_rebuildable(&self) -> Option<String> {
        if self.approved {
            return Some("it was approved by a reviewer".to_owned());
        }
        if self.parent_id.is_some() || self.has_child {
            return Some("it is part of a corrected (reviewed) pair".to_owned());
        }
        if !deterministic_reader(self.reader.as_deref()) {
            return Some(format!(
                "its reader `{}` is not deterministic",
                self.reader.as_deref().unwrap_or("")
            ));
        }
        None
    }

    /// Proven by a rebuild with the extractor version that wrote it.
    #[must_use]
    pub fn proven(&self) -> bool {
        self.rebuild_verified
            && self.rebuild_extractor_ver.as_deref() == Some(self.extractor_ver.as_str())
    }
}

pub async fn meta(pool: &sqlx::PgPool, id: i64) -> Result<Meta> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{META} WHERE e.id = $1")))
        .bind(id)
        .fetch_optional(pool)
        .await?
        .with_context(|| format!("no extract {id}"))
}

#[derive(sqlx::FromRow)]
struct ArtifactRow {
    key: String,
    url: String,
    artifact_id: i64,
    sha256: Vec<u8>,
    bytes: i64,
    media_type: Option<String>,
}

/// Recomputes the Parquet bytes of an extract from its artifacts and returns
/// them when their sha256 is exactly the recorded one. Artifacts that were
/// pruned are read back from GitHub first.
pub async fn rebuild(env: &Env<'_>, c: &dyn Connector, m: &Meta) -> Result<Vec<u8>> {
    if let Some(why) = m.never_rebuildable() {
        bail!("extract x{} cannot be rebuilt: {why}", m.id);
    }
    ensure!(
        c.version() == m.extractor_ver && c.extractor() == m.extractor,
        "extract x{} was written by {} {}; the connector is now {} {}: it cannot be rebuilt bit-identically",
        m.id,
        m.extractor,
        m.extractor_ver,
        c.extractor(),
        c.version()
    );
    let arts: Vec<ArtifactRow> = sqlx::query_as(
        "SELECT x.key, x.url, x.artifact_id, a.sha256, a.bytes, a.media_type
           FROM ops.extract_artifacts x JOIN ops.artifacts a ON a.id = x.artifact_id
          WHERE x.extract_id = $1 ORDER BY x.idx",
    )
    .bind(m.id)
    .fetch_all(env.pool)
    .await?;
    ensure!(!arts.is_empty(), "extract x{} lists no artifacts", m.id);
    let mut fetched = Vec::with_capacity(arts.len());
    for ArtifactRow {
        key,
        url,
        artifact_id,
        sha256: sha,
        bytes,
        media_type,
    } in arts
    {
        let sha256: [u8; 32] = sha.as_slice().try_into().context("artifact sha256")?;
        let path = local_file(env.pool, env.store, &hex::encode(sha256)).await?;
        fetched.push(Fetched {
            key,
            url,
            artifact_id,
            sha256,
            path,
            bytes: u64::try_from(bytes)?,
            media_type,
        });
    }
    let sandbox = lanka_extractd::Sandbox::from_env()?;
    let ectx = ExtractCtx {
        registry: env.registry,
        profile: env.profile,
        sandbox: &sandbox,
    };
    let outs = c.extract(&ectx, &fetched).await.context("extract")?;
    let mut seen = Vec::new();
    for out in outs {
        let (e, v, s) = (
            m.extractor.clone(),
            m.extractor_ver.clone(),
            m.source_id.clone(),
        );
        let enc = tokio::task::spawn_blocking(move || encode_extract(&out, &e, &v, &s)).await??;
        let got = Sha256::digest(&enc);
        if got.as_slice() == m.sha256.as_slice() {
            return Ok(enc);
        }
        seen.push(hex::encode(&got[..6]));
    }
    Err(anyhow!(
        "extract x{}: rebuilding gave {} extract(s) ({}), none with sha256 {}: not reproducible",
        m.id,
        seen.len(),
        seen.join(", "),
        hex::encode(&m.sha256[..6])
    ))
}

/// The bytes of a stored extract: from the store, or rebuilt from its
/// artifacts (verified) and cached.
pub async fn extract_bytes(
    env: &Env<'_>,
    c: &dyn Connector,
    id: i64,
    blob: &BlobRef,
) -> Result<Bytes> {
    if env.store.exists(Ns::Extract, &blob.key).await? {
        return env.store.get(blob).await;
    }
    let m = meta(env.pool, id).await?;
    tracing::info!(
        extract = id,
        "extract not in the store: rebuilding it from its artifacts"
    );
    let enc = rebuild(env, c, &m)
        .await
        .with_context(|| format!("extract x{id} is not in the store"))?;
    let (b, _) = env.store.put_cas(Ns::Extract, Bytes::from(enc)).await?;
    ensure!(
        b.sha256 == blob.sha256,
        "extract x{id}: rebuilt blob has another sha256"
    );
    sqlx::query("UPDATE ops.extracts SET local = true WHERE id = $1")
        .bind(id)
        .execute(env.pool)
        .await?;
    env.store.get(&b).await
}

// ── prove ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct ProveOptions {
    pub sources: Vec<String>,
    pub limit: Option<usize>,
    /// List what would be proven; rebuild nothing.
    pub dry_run: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ProveReport {
    pub dry_run: bool,
    pub candidates: usize,
    /// Rebuilt with exactly the recorded sha256.
    pub proven: usize,
    /// Rebuilt, different bytes.
    pub not_reproducible: usize,
    /// Never rebuildable, no connector, or the connector moved on.
    pub skipped: usize,
    pub notes: Vec<String>,
}

pub async fn prove(env: &Env<'_>, opts: &ProveOptions) -> Result<ProveReport> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT e.id FROM ops.extracts e
          WHERE (cardinality($1::text[]) = 0 OR e.source_id = ANY($1))
            AND (e.rebuild_verified_at IS NULL OR e.rebuild_extractor_ver IS DISTINCT FROM e.extractor_ver)
          ORDER BY e.id LIMIT $2",
    )
    .bind(&opts.sources)
    .bind(opts.limit.map_or(i64::MAX, |l| i64::try_from(l).unwrap_or(i64::MAX)))
    .fetch_all(env.pool)
    .await?;
    let mut rep = ProveReport {
        dry_run: opts.dry_run,
        candidates: ids.len(),
        ..ProveReport::default()
    };
    for id in ids {
        let m = meta(env.pool, id).await?;
        let skip = |rep: &mut ProveReport, why: String| {
            rep.skipped += 1;
            if rep.notes.len() < 50 {
                rep.notes.push(format!("x{id} ({}): {why}", m.source_id));
            }
        };
        if let Some(why) = m.never_rebuildable() {
            skip(&mut rep, why);
            continue;
        }
        let c = match connector_for(env.registry, &m.source_id) {
            Ok(Some(c)) => c,
            _ => {
                skip(&mut rep, "no connector".to_owned());
                continue;
            }
        };
        if c.version() != m.extractor_ver || c.extractor() != m.extractor {
            skip(
                &mut rep,
                format!(
                    "written by {} {}, connector is {} {}",
                    m.extractor,
                    m.extractor_ver,
                    c.extractor(),
                    c.version()
                ),
            );
            continue;
        }
        if opts.dry_run {
            rep.proven += 1;
            continue;
        }
        match rebuild(env, c.as_ref(), &m).await {
            Ok(_) => {
                sqlx::query(
                    "UPDATE ops.extracts SET rebuild_verified_at = now(), rebuild_extractor_ver = extractor_ver
                      WHERE id = $1",
                )
                .bind(id)
                .execute(env.pool)
                .await?;
                rep.proven += 1;
            }
            Err(e) => {
                rep.not_reproducible += 1;
                if rep.notes.len() < 50 {
                    rep.notes.push(format!("x{id} ({}): {e:#}", m.source_id));
                }
            }
        }
    }
    Ok(rep)
}

// ── prune ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct PruneOptions {
    pub sources: Vec<String>,
    pub limit: Option<usize>,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PruneReport {
    pub dry_run: bool,
    pub candidates: usize,
    pub pruned: usize,
    pub already_absent: usize,
    pub bytes_freed: u64,
    pub freed: String,
    /// Extracts that stay: not proven, connector moved on, artifacts unobtainable.
    pub kept: usize,
    pub notes: Vec<String>,
}

pub async fn prune(env: &Env<'_>, opts: &PruneOptions) -> Result<PruneReport> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT e.id FROM ops.extracts e
          WHERE e.local AND e.rebuild_verified_at IS NOT NULL
            AND e.rebuild_extractor_ver = e.extractor_ver
            AND (cardinality($1::text[]) = 0 OR e.source_id = ANY($1))
            -- every artifact must still be obtainable: in the store or verified on GitHub
            AND NOT EXISTS (
              SELECT 1 FROM ops.extract_artifacts x JOIN ops.artifacts a ON a.id = x.artifact_id
               WHERE x.extract_id = e.id
                 AND (a.purged_at IS NOT NULL
                      OR NOT (a.local OR (a.mirror_verified_at IS NOT NULL
                                          AND a.mirror_sha256 = encode(a.sha256, 'hex')))))
          ORDER BY e.id LIMIT $2",
    )
    .bind(&opts.sources)
    .bind(
        opts.limit
            .map_or(i64::MAX, |l| i64::try_from(l).unwrap_or(i64::MAX)),
    )
    .fetch_all(env.pool)
    .await?;
    let mut rep = PruneReport {
        dry_run: opts.dry_run,
        candidates: ids.len(),
        ..PruneReport::default()
    };
    for id in ids {
        let m = meta(env.pool, id).await?;
        let keep = |rep: &mut PruneReport, why: String| {
            rep.kept += 1;
            if rep.notes.len() < 50 {
                rep.notes.push(format!("x{id} ({}): {why}", m.source_id));
            }
        };
        if let Some(why) = m.never_rebuildable() {
            keep(&mut rep, why);
            continue;
        }
        // the connector must still be the one that wrote it, or a rebuild is impossible
        match connector_for(env.registry, &m.source_id) {
            Ok(Some(c)) if c.version() == m.extractor_ver && c.extractor() == m.extractor => {}
            _ => {
                keep(&mut rep, "the connector changed since the proof".to_owned());
                continue;
            }
        }
        let sha: [u8; 32] = m.sha256.as_slice().try_into().context("extract sha256")?;
        let key = m.store_key.clone();
        let size = env
            .store
            .local_path(Ns::Extract, &key)
            .and_then(|p| std::fs::metadata(p).ok())
            .map_or(u64::try_from(m.bytes).unwrap_or(0), |md| md.len());
        let _ = sha;
        if env.store.exists(Ns::Extract, &key).await? {
            if !opts.dry_run {
                env.store.delete(Ns::Extract, &key).await?;
            }
            rep.pruned += 1;
            rep.bytes_freed += size;
        } else {
            rep.already_absent += 1;
        }
        if !opts.dry_run {
            sqlx::query("UPDATE ops.extracts SET local = false WHERE id = $1")
                .bind(id)
                .execute(env.pool)
                .await?;
        }
    }
    rep.freed = human_bytes(rep.bytes_freed);
    Ok(rep)
}
