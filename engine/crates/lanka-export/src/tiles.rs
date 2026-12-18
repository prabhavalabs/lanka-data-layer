//! Vector tilesets (05 §9, ADR 0014): Postgres → GeoJSON text sequences →
//! tippecanoe → PMTiles, content-named in the store
//! (`tiles/<tileset>/<sha16>.pmtiles`) and indexed in `geo.tilesets`.
//!
//! Tilesets:
//! - `admin` (built in): one layer per admin level `adm0…adm4` (zoom-gated:
//!   adm0–adm2 from z0, adm3 from z5, adm4 from z9 — at least one zoom
//!   below the `byZoom` switch of 10 §2 so a level is in the tiles before a
//!   map asks for it; adm3 also covers island views on narrow screens,
//!   whose fitted zoom is below 6), each feature
//!   carrying `pcode` (for MapLibre `promoteId`), `level` and the three
//!   names, plus a `centroids` point layer (point on surface) for labels and
//!   symbols (10 §2: the frame/value join is by p-code, never by name).
//! - one per `features` dataset that declares `tiles:` in the registry
//!   (datasets sharing `tiles.tileset` become layers of one tileset):
//!   the flat feature schema of `lanka_core::features::FeatureProps`:
//!   `key`, `kind`, `name`, the declared `tiles.attrs` at the top level,
//!   `flags` (comma-joined names, MVT has no arrays) when set; per-kind
//!   minimum zooms from `tiles.minzoom_by_kind`.
//!
//! A build is skipped when its input hash (spec, every input dataset
//! version, tippecanoe version, export format) equals the newest build's,
//! so `lanka tiles build` after a release rebuilds only changed tilesets
//! ([`staleness`]; `lanka tiles status` reports it without building).
//!
//! A build never replaces anything in place: it exports and runs tippecanoe
//! in a scratch directory under the store's `tmp/` (the store disk), copies
//! the result to its content name `tiles/<id>/<sha16>.pmtiles` (written to a
//! temporary file and renamed), and only then, under the `lanka-release`
//! lock, inserts the `geo.tilesets` row that makes it current. A build that
//! fails at any step leaves the previous build current and its file served,
//! and removes its scratch directory. [`build_all`] holds a session lock
//! (`lanka-tiles-build`) for its whole run, so one build runs at a time
//! (the worker's `tiles` job or `lanka tiles build`), and keeps going past a
//! tileset that fails, reporting it in [`Report::failed`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};
use futures::TryStreamExt;
use lanka_core::Profile;
use lanka_core::features::GeometryCounts;
use lanka_ingest::Registry;
use lanka_store::{BlobStore, Ns};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::io::AsyncWriteExt;

use crate::pmtiles::PmTiles;
use crate::tippecanoe;

/// Bumped when the exported properties or layout change.
/// v2: per-layer `minzoom`/`maxzoom` in the layer index, source attribution,
/// `flags` as names.
/// v3: per-layer `geometry_types` and `geometry_types_by_kind` in the layer
/// index (the tiles themselves are unchanged; the bump makes the next build
/// record them for every tileset).
const EXPORT_FORMAT: &str = "lanka-tiles-v3";
pub const ADMIN: &str = "admin";
const ADMIN_MAXZOOM: u8 = 12;
/// Minimum zoom of each admin level's polygons and of its centroids. The
/// TileJSON's `vector_layers[].minzoom` states these (10 §3.1).
/// adm3 from z5: the island tile then holds every DS division (largest z5
/// tile 60 KB gzip, z6 81 KB; tippecanoe simplifies per zoom, nothing is
/// coalesced or dropped).
pub const ADMIN_ZOOMS: [(i16, u8, u8); 5] = [(0, 0, 0), (1, 0, 0), (2, 0, 0), (3, 5, 5), (4, 9, 9)];

#[derive(Debug, Clone, Serialize)]
pub enum LayerSource {
    Admin {
        level: i16,
        minzoom: u8,
    },
    AdminCentroids,
    Features {
        dataset_id: String,
        dataset_key: i32,
        seq: i32,
        minzoom: u8,
        minzoom_by_kind: BTreeMap<String, u8>,
        attrs: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct LayerPlan {
    pub id: String,
    pub source: LayerSource,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub id: String,
    pub layers: Vec<LayerPlan>,
    pub minzoom: u8,
    pub maxzoom: u8,
    pub drop_densest: bool,
    /// (dataset id, version id, dsv) of every input.
    pub inputs: Vec<(String, i64, String)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Built {
    pub id: String,
    pub sha16: String,
    pub path: String,
    pub bytes: u64,
    /// false = skipped, identical inputs.
    pub built: bool,
    pub features: BTreeMap<String, u64>,
    pub export_ms: u128,
    pub tippecanoe_ms: u128,
    pub warnings: Vec<String>,
}

/// A tileset that failed to build; its previous build stays current.
#[derive(Debug, Clone, Serialize)]
pub struct Failed {
    pub id: String,
    pub error: String,
}

/// What [`build_all`] did: every tileset built or found unchanged, and the
/// ones that failed.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    /// `tippecanoe v2.79.0`.
    pub tool: String,
    pub tilesets: Vec<Built>,
    pub failed: Vec<Failed>,
}

impl Report {
    /// Tilesets written by this run (not skipped as unchanged).
    #[must_use]
    pub fn built(&self) -> Vec<&str> {
        self.tilesets
            .iter()
            .filter(|b| b.built)
            .map(|b| b.id.as_str())
            .collect()
    }
}

/// Whether a tileset needs a build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Staleness {
    /// The newest build has this input hash and its file is in the store.
    Fresh,
    /// No build at all (a new `tiles:` block, a first deploy).
    NeverBuilt,
    /// The newest build was made from other inputs: a dataset version, the
    /// tileset's spec, the tippecanoe version or the export format changed.
    InputsChanged,
    /// The newest build matches but its file is missing from the store.
    FileMissing,
}

/// Compares the newest build of a tileset (its input hash, `None` when it
/// has none, and whether its file exists) with the input hash it would be
/// built from now.
#[must_use]
pub fn staleness(newest: Option<&[u8]>, want: &[u8; 32], file_exists: bool) -> Staleness {
    match newest {
        None => Staleness::NeverBuilt,
        Some(h) if h != want.as_slice() => Staleness::InputsChanged,
        Some(_) if !file_exists => Staleness::FileMissing,
        Some(_) => Staleness::Fresh,
    }
}

/// The input datasets whose released version is not the one the newest
/// build recorded (`recorded`: its `dataset_ids` and `version_ids`); a
/// dataset new to the tileset counts as changed. Empty while the input hash
/// still differs means the spec, the tool or the export format changed.
#[must_use]
pub fn changed_inputs(plan: &Plan, recorded: &[(String, i64)]) -> Vec<String> {
    plan.inputs
        .iter()
        .filter(|(id, vid, _)| !recorded.iter().any(|(r, rv)| r == id && rv == vid))
        .map(|(id, _, _)| id.clone())
        .collect()
}

/// The newest build of a tileset.
#[derive(Debug, Clone, sqlx::FromRow)]
struct Newest {
    sha16: String,
    path: String,
    bytes: i64,
    input_hash: Option<Vec<u8>>,
    dataset_ids: Vec<String>,
    version_ids: Vec<i64>,
    built_at: chrono::DateTime<chrono::Utc>,
}

async fn newest(pool: &PgPool, id: &str) -> Result<Option<Newest>> {
    Ok(sqlx::query_as(
        "SELECT sha16, path, bytes, input_hash, dataset_ids, version_ids, built_at
           FROM geo.current_tilesets WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

async fn newest_state(
    store: &dyn BlobStore,
    newest: Option<&Newest>,
    hash: &[u8; 32],
) -> Result<Staleness> {
    let exists = match newest {
        Some(n) => {
            store
                .exists(Ns::Tile, n.path.trim_start_matches("tiles/"))
                .await?
        }
        None => false,
    };
    Ok(staleness(
        newest.and_then(|n| n.input_hash.as_deref()),
        hash,
        exists,
    ))
}

/// One tileset in `lanka tiles status`.
#[derive(Debug, Clone, Serialize)]
pub struct TilesetState {
    pub id: String,
    pub state: Staleness,
    /// The current build (what is served), if any.
    pub sha16: Option<String>,
    pub built_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Input datasets released since the current build.
    pub changed: Vec<String>,
}

/// Every plannable vector tileset and whether it needs a build (the `dem`
/// raster tileset is not listed). Reads only; needs tippecanoe for its version.
pub async fn status(
    pool: &PgPool,
    store: &dyn BlobStore,
    registry: &Registry,
    profile: &Profile,
) -> Result<Vec<TilesetState>> {
    let tool = tippecanoe::version()?;
    let mut out = Vec::new();
    for plan in plans(pool, registry, profile).await? {
        let hash = input_hash(&plan, &tool)?;
        let n = newest(pool, &plan.id).await?;
        let state = newest_state(store, n.as_ref(), &hash).await?;
        let changed = n.as_ref().map_or_else(
            || plan.inputs.iter().map(|i| i.0.clone()).collect(),
            |n| {
                let rec: Vec<(String, i64)> = n
                    .dataset_ids
                    .iter()
                    .cloned()
                    .zip(n.version_ids.iter().copied())
                    .collect();
                changed_inputs(&plan, &rec)
            },
        );
        out.push(TilesetState {
            id: plan.id.clone(),
            state,
            sha16: n.as_ref().map(|n| n.sha16.clone()),
            built_at: n.as_ref().map(|n| n.built_at),
            changed,
        });
    }
    Ok(out)
}

/// `(version id, seq, dsv)` of a dataset's released version; `None` when it
/// has none or was withdrawn (`lanka dataset withdraw`): a withdrawn dataset is
/// in no tileset plan, so the next build of a tileset it shared leaves it out.
async fn released(pool: &PgPool, dataset: &str) -> Result<Option<(i64, i32, String)>> {
    Ok(sqlx::query_as(
        "SELECT c.version_id, c.seq, c.dsv FROM data.current_versions c
           JOIN catalog.datasets d ON d.id = c.dataset_id
          WHERE c.dataset_id = $1 AND d.withdrawn_at IS NULL",
    )
    .bind(dataset)
    .fetch_optional(pool)
    .await?)
}

/// Opens the transaction a new build is published in: it holds the
/// `lanka-release` advisory lock that `lanka dataset withdraw | restore` (and
/// the release train) take, then refuses when one of `datasets` is withdrawn.
/// The plan was made before the build ran (minutes earlier): a withdrawal in
/// between must not see its files moved and then find a fresh tileset carrying
/// the dataset written behind it. With the lock held, either the withdrawal
/// committed first (and the build is refused here) or the build is committed
/// first (and the withdrawal finds it in `geo.current_tilesets`).
pub async fn publish_lock(
    pool: &PgPool,
    datasets: &[String],
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('lanka-release'))")
        .execute(&mut *tx)
        .await?;
    let gone: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM catalog.datasets WHERE id = ANY ($1) AND withdrawn_at IS NOT NULL ORDER BY id",
    )
    .bind(datasets)
    .fetch_all(&mut *tx)
    .await?;
    ensure!(
        gone.is_empty(),
        "not published: {} withdrawn while the tileset was built (`lanka dataset withdraw`); \
         build it again to leave {} out",
        gone.join(", "),
        if gone.len() == 1 { "it" } else { "them" }
    );
    Ok(tx)
}

/// Every tileset that can be built now (inputs released and not withdrawn).
pub async fn plans(pool: &PgPool, registry: &Registry, profile: &Profile) -> Result<Vec<Plan>> {
    let mut out = Vec::new();
    let boundary = profile.boundary_dataset();
    if let Some((vid, _, dsv)) = released(pool, boundary).await? {
        let mut layers: Vec<LayerPlan> = ADMIN_ZOOMS
            .iter()
            .filter(|(l, _, _)| *l <= i16::from(profile.admin.max_level()))
            .map(|(level, minzoom, _)| LayerPlan {
                id: format!("adm{level}"),
                source: LayerSource::Admin {
                    level: *level,
                    minzoom: *minzoom,
                },
            })
            .collect();
        layers.push(LayerPlan {
            id: "centroids".to_owned(),
            source: LayerSource::AdminCentroids,
        });
        out.push(Plan {
            id: ADMIN.to_owned(),
            layers,
            minzoom: 0,
            maxzoom: ADMIN_MAXZOOM,
            drop_densest: false,
            inputs: vec![(boundary.to_owned(), vid, dsv)],
        });
    }
    let mut grouped: BTreeMap<String, Plan> = BTreeMap::new();
    for l in registry.datasets.values() {
        let d = &l.spec;
        let Some(t) = &d.tiles else { continue };
        if d.kind() != "features" {
            continue;
        }
        let Some((vid, seq, dsv)) = released(pool, &d.id).await? else {
            continue;
        };
        let key: i32 = sqlx::query_scalar("SELECT key FROM catalog.datasets WHERE id = $1")
            .bind(&d.id)
            .fetch_one(pool)
            .await?;
        let tid = t.tileset.clone().unwrap_or_else(|| d.id.clone());
        let p = grouped.entry(tid.clone()).or_insert_with(|| Plan {
            id: tid,
            layers: Vec::new(),
            minzoom: t.minzoom,
            maxzoom: t.maxzoom,
            drop_densest: false,
            inputs: Vec::new(),
        });
        p.minzoom = p.minzoom.min(t.minzoom);
        p.maxzoom = p.maxzoom.max(t.maxzoom);
        p.drop_densest |= t.drop_densest;
        p.inputs.push((d.id.clone(), vid, dsv));
        p.layers.push(LayerPlan {
            id: t.layer.clone().unwrap_or_else(|| d.id.clone()),
            source: LayerSource::Features {
                dataset_id: d.id.clone(),
                dataset_key: key,
                seq,
                minzoom: t.minzoom,
                minzoom_by_kind: t.minzoom_by_kind.clone(),
                attrs: t.attrs.clone(),
            },
        });
    }
    out.extend(grouped.into_values());
    Ok(out)
}

/// The lowest zoom at which a layer has any feature.
fn layer_minzoom(source: &LayerSource, tileset_min: u8) -> u8 {
    let z = match source {
        LayerSource::Admin { minzoom, .. } => *minzoom,
        LayerSource::AdminCentroids => ADMIN_ZOOMS
            .iter()
            .filter(|(l, _, _)| *l >= 1)
            .map(|(_, _, c)| *c)
            .min()
            .unwrap_or(0),
        LayerSource::Features {
            minzoom,
            minzoom_by_kind,
            ..
        } => minzoom_by_kind
            .values()
            .copied()
            .chain(std::iter::once(*minzoom))
            .min()
            .unwrap_or(*minzoom),
    };
    z.max(tileset_min)
}

fn input_hash(plan: &Plan, tool: &str) -> Result<[u8; 32]> {
    let mut h = Sha256::new();
    h.update(EXPORT_FORMAT.as_bytes());
    h.update([0x1f]);
    h.update(tool.as_bytes());
    h.update([0x1f]);
    h.update(serde_json::to_vec(plan)?);
    Ok(h.finalize().into())
}

/// One exported feature: its GeoJSON line, PostGIS geometry type and kind.
type ExportRow = (String, Option<String>, Option<String>);

/// Writes one layer as a GeoJSON text sequence; returns the feature count
/// and the exact geometry counts of what was written (by kind for features).
async fn export_layer(
    pool: &PgPool,
    profile: &Profile,
    l: &LayerPlan,
    path: &Path,
) -> Result<(u64, GeometryCounts)> {
    let set = profile.reference_boundary_set();
    let mut rows = match &l.source {
        LayerSource::Admin { level, minzoom } => sqlx::query_as::<_, ExportRow>(
            "SELECT json_build_object('type', 'Feature', 'tippecanoe', json_build_object('minzoom', $3::int),
                'properties', json_strip_nulls(json_build_object('pcode', u.code, 'level', u.level,
                    'name_en', u.name_en, 'name_si', u.name_si, 'name_ta', u.name_ta)),
                'geometry', ST_AsGeoJSON(g.geom, 6)::json)::text,
                GeometryType(g.geom), NULL::text
             FROM geo.unit_geoms g JOIN geo.units u ON u.key = g.unit_key
             WHERE g.boundary_set = $1 AND u.level = $2 ORDER BY u.code",
        )
        .bind(set)
        .bind(*level)
        .bind(i32::from(*minzoom))
        .fetch(pool),
        LayerSource::AdminCentroids => sqlx::query_as::<_, ExportRow>(
            "SELECT json_build_object('type', 'Feature',
                'tippecanoe', json_build_object('minzoom', (($2::int[])[u.level + 1])),
                'properties', json_strip_nulls(json_build_object('pcode', u.code, 'level', u.level,
                    'name_en', u.name_en, 'name_si', u.name_si, 'name_ta', u.name_ta)),
                'geometry', ST_AsGeoJSON(g.centroid, 6)::json)::text,
                GeometryType(g.centroid), NULL::text
             FROM geo.unit_geoms g JOIN geo.units u ON u.key = g.unit_key
             WHERE g.boundary_set = $1 AND u.level >= 1 AND g.centroid IS NOT NULL ORDER BY u.level, u.code",
        )
        .bind(set)
        .bind(
            ADMIN_ZOOMS
                .iter()
                .map(|(_, _, c)| i32::from(*c))
                .collect::<Vec<i32>>(),
        )
        .fetch(pool),
        LayerSource::Features {
            dataset_key,
            seq,
            minzoom,
            minzoom_by_kind,
            attrs,
            ..
        } => sqlx::query_as::<_, ExportRow>(
            "SELECT json_build_object('type', 'Feature',
                'tippecanoe', json_build_object('minzoom', coalesce(($3::jsonb ->> f.kind)::int, $4::int)),
                'properties', jsonb_strip_nulls(
                    jsonb_build_object('key', f.feature_key, 'kind', f.kind, 'name', f.name_en,
                                       'flags', (SELECT string_agg(r.n, ',' ORDER BY r.b)
                                                 FROM unnest($6::int[], $7::text[]) AS r(b, n)
                                                 WHERE f.flags & (1 << r.b) <> 0))
                    || CASE WHEN 'name_si' = ANY($5) THEN jsonb_build_object('name_si', f.name_si) ELSE '{}' END
                    || CASE WHEN 'name_ta' = ANY($5) THEN jsonb_build_object('name_ta', f.name_ta) ELSE '{}' END
                    || coalesce((SELECT jsonb_object_agg(a.key, a.value) FROM jsonb_each(f.attrs) a
                                 WHERE a.key = ANY($5) AND NOT a.key = ANY($8)), '{}')),
                'geometry', ST_AsGeoJSON(f.geom, 6)::json)::text,
                GeometryType(f.geom), f.kind
             FROM geo.features f
             WHERE f.dataset_key = $1 AND f.vto = 2147483647 AND f.vfrom <= $2
             ORDER BY f.feature_id",
        )
        .bind(*dataset_key)
        .bind(*seq)
        .bind(serde_json::to_value(minzoom_by_kind)?)
        .bind(i32::from(*minzoom))
        .bind(attrs)
        .bind(
            lanka_core::flags::REGISTRY
                .iter()
                .map(|(b, _)| i32::from(*b))
                .collect::<Vec<i32>>(),
        )
        .bind(
            lanka_core::flags::REGISTRY
                .iter()
                .map(|(_, n)| (*n).to_owned())
                .collect::<Vec<String>>(),
        )
        .bind(
            lanka_core::features::CORE_PROPS
                .iter()
                .map(|s| (*s).to_owned())
                .collect::<Vec<String>>(),
        )
        .fetch(pool),
    };
    let f = tokio::fs::File::create(path)
        .await
        .with_context(|| format!("creating {}", path.display()))?;
    let mut w = tokio::io::BufWriter::with_capacity(1 << 20, f);
    let mut n = 0u64;
    let mut geometry = GeometryCounts::default();
    while let Some((line, g, kind)) = rows.try_next().await? {
        w.write_all(line.as_bytes()).await?;
        w.write_all(b"\n").await?;
        n += 1;
        if let Some(g) = g {
            geometry.add(kind.as_deref(), &g, 1);
        }
    }
    w.flush().await?;
    Ok((n, geometry))
}

/// The tileset's attribution: each input dataset's sources, as
/// `<the source's attribution, else its publisher> (<licence>)`.
async fn attribution(pool: &PgPool, datasets: &[String]) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT string_agg(DISTINCT a.t, '; ' ORDER BY a.t) FROM (
            SELECT coalesce(nullif(btrim(s.spec #>> '{licence,attribution}'), ''), s.publisher)
                   || ' (' || coalesce(l.spdx, s.licence_id) || ')' AS t
            FROM catalog.dataset_sources ds JOIN catalog.sources s ON s.id = ds.source_id
            LEFT JOIN catalog.licences l ON l.id = s.licence_id
            WHERE ds.dataset_id = ANY($1)) a",
    )
    .bind(datasets)
    .fetch_one(pool)
    .await?)
}

/// Builds one tileset unless its inputs are unchanged (`force` rebuilds).
#[allow(clippy::too_many_lines)]
pub async fn build(
    pool: &PgPool,
    store: &dyn BlobStore,
    profile: &Profile,
    plan: &Plan,
    force: bool,
) -> Result<Built> {
    let tool = tippecanoe::version()?;
    let hash = input_hash(plan, &tool)?;
    let prev = newest(pool, &plan.id).await?;
    if let Some(p) = &prev
        && !force
        && newest_state(store, Some(p), &hash).await? == Staleness::Fresh
    {
        return Ok(Built {
            id: plan.id.clone(),
            sha16: p.sha16.clone(),
            path: p.path.clone(),
            bytes: u64::try_from(p.bytes)?,
            built: false,
            features: BTreeMap::new(),
            export_ms: 0,
            tippecanoe_ms: 0,
            warnings: Vec::new(),
        });
    }
    let work: PathBuf = store.tmp_file(&format!("tiles-{}", plan.id))?;
    tokio::fs::create_dir_all(&work).await?;
    // The scratch directory goes whether the build is published or not.
    let r = build_in(pool, store, profile, plan, &work, &tool, &hash).await;
    let _ = tokio::fs::remove_dir_all(&work).await;
    r
}

/// Exports, runs tippecanoe and publishes one build from `work`.
#[allow(clippy::too_many_lines)]
async fn build_in(
    pool: &PgPool,
    store: &dyn BlobStore,
    profile: &Profile,
    plan: &Plan,
    work: &Path,
    tool: &str,
    hash: &[u8; 32],
) -> Result<Built> {
    let t0 = Instant::now();
    let mut layers = Vec::new();
    let mut features = BTreeMap::new();
    let mut geometry: BTreeMap<String, GeometryCounts> = BTreeMap::new();
    for l in &plan.layers {
        let p = work.join(format!("{}.geojsonl", l.id));
        let (n, g) = export_layer(pool, profile, l, &p).await?;
        features.insert(l.id.clone(), n);
        geometry.insert(l.id.clone(), g);
        layers.push(tippecanoe::Layer {
            name: l.id.clone(),
            file: p,
        });
    }
    let export_ms = t0.elapsed().as_millis();
    let datasets: Vec<String> = plan.inputs.iter().map(|i| i.0.clone()).collect();
    let out = work.join(format!("{}.pmtiles", plan.id));
    let op = tippecanoe::Op {
        layers,
        output: out.clone(),
        minzoom: plan.minzoom,
        maxzoom: plan.maxzoom,
        drop_densest: plan.drop_densest,
        name: plan.id.clone(),
        attribution: attribution(pool, &datasets).await?,
    };
    let t1 = Instant::now();
    let warnings = tokio::task::spawn_blocking(move || tippecanoe::run(&op)).await??;
    let tippecanoe_ms = t1.elapsed().as_millis();

    let (sha, bytes) = lanka_store::FsStore::hash_file(&out).await?;
    let sha16 = hex::encode(&sha[..8]);
    let key = format!("{}/{sha16}.pmtiles", plan.id);
    let mut tx = publish_lock(pool, &datasets).await?;
    let blob = store.put_named(Ns::Tile, &key, &out).await?;
    let local = store
        .local_path(Ns::Tile, &key)
        .context("tiles need a local store")?;
    let pm = PmTiles::open(&local)?;
    let h = pm.header.clone();
    let meta = pm.metadata().unwrap_or_default();
    let vector_layers = meta.get("vector_layers").cloned().unwrap_or(json!([]));
    let layer_info: Vec<serde_json::Value> = plan
        .layers
        .iter()
        .map(|l| {
            let minzoom = layer_minzoom(&l.source, plan.minzoom);
            let fields = vector_layers
                .as_array()
                .and_then(|vs| vs.iter().find(|v| v["id"] == l.id.as_str()))
                .map(|v| v["fields"].clone())
                .unwrap_or(json!({}));
            let dataset = match &l.source {
                LayerSource::Features { dataset_id, .. } => json!(dataset_id),
                _ => json!(profile.boundary_dataset()),
            };
            let g = geometry.get(&l.id).cloned().unwrap_or_default();
            json!({ "id": l.id, "dataset": dataset, "fields": fields,
                    "minzoom": minzoom, "maxzoom": plan.maxzoom,
                    "features": features.get(&l.id).copied().unwrap_or(0),
                    "geometry_types": g.geometry_types,
                    "geometry_types_by_kind": g.geometry_types_by_kind })
        })
        .collect();
    ensure!(
        h.tile_type == 1,
        "tippecanoe wrote tile type {}",
        h.tile_type
    );
    let rel = blob.rel_path();
    sqlx::query(
        "INSERT INTO geo.tilesets (id, sha16, path, bytes, minzoom, maxzoom, bounds, layers, dataset_ids,
            version_ids, input_hash, tool, attribution, build_ms)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
         ON CONFLICT (id, sha16) DO UPDATE SET built_at = now(), input_hash = EXCLUDED.input_hash,
            version_ids = EXCLUDED.version_ids, tool = EXCLUDED.tool, build_ms = EXCLUDED.build_ms,
            layers = EXCLUDED.layers",
    )
    .bind(&plan.id)
    .bind(&sha16)
    .bind(&rel)
    .bind(i64::try_from(bytes)?)
    .bind(i16::from(h.min_zoom))
    .bind(i16::from(h.max_zoom))
    .bind(h.bounds.to_vec())
    .bind(json!(layer_info))
    .bind(&datasets)
    .bind(plan.inputs.iter().map(|i| i.1).collect::<Vec<i64>>())
    .bind(hash.as_slice())
    .bind(tool)
    .bind(meta.get("attribution").and_then(|a| a.as_str()))
    .bind(i64::try_from(export_ms + tippecanoe_ms)?)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Built {
        id: plan.id.clone(),
        sha16,
        path: rel,
        bytes,
        built: true,
        features,
        export_ms,
        tippecanoe_ms,
        warnings,
    })
}

/// The session lock that keeps tile builds one at a time.
const BUILD_LOCK: &str = "lanka-tiles-build";

/// Takes [`BUILD_LOCK`] on a connection of its own (detached from the pool,
/// so the lock goes when the connection is closed or dropped).
async fn build_lock(pool: &PgPool) -> Result<sqlx::PgConnection> {
    let mut conn = pool.acquire().await?.detach();
    let got: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtext($1))")
        .bind(BUILD_LOCK)
        .fetch_one(&mut conn)
        .await?;
    ensure!(
        got,
        "another tile build is running (the worker's `tiles` job or `lanka tiles build`); \
         run this again when it has finished"
    );
    Ok(conn)
}

/// Builds every plannable tileset (or the named ones) whose inputs changed,
/// one at a time (`force` rebuilds them all). A tileset that fails is
/// reported in [`Report::failed`] and keeps its previous build; the others
/// are still built. Refused while another build runs.
pub async fn build_all(
    pool: &PgPool,
    store: &dyn BlobStore,
    registry: &Registry,
    profile: &Profile,
    only: &[String],
    force: bool,
) -> Result<Report> {
    let tool = tippecanoe::version()?;
    let plans = plans(pool, registry, profile).await?;
    // The raster-dem tileset (WP-27) is built from the elevation grid layer,
    // when there is one.
    let has_dem: bool =
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM geo.grid_layers l JOIN catalog.datasets d ON d.id = l.dataset_id
                             WHERE l.id = $1 AND d.withdrawn_at IS NULL)",
        )
            .bind(crate::dem::ELEVATION_LAYER)
            .fetch_one(pool)
            .await?;
    for o in only {
        if o == crate::dem::DEM && has_dem {
            continue;
        }
        if !plans.iter().any(|p| &p.id == o) {
            bail!(
                "no tileset {o:?} can be built (known: {})",
                plans
                    .iter()
                    .map(|p| p.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    let lock = build_lock(pool).await?;
    let mut report = Report {
        tool,
        tilesets: Vec::new(),
        failed: Vec::new(),
    };
    for p in plans
        .iter()
        .filter(|p| only.is_empty() || only.contains(&p.id))
    {
        match build(pool, store, profile, p, force).await {
            Ok(b) => {
                tracing::info!(tileset = %b.id, sha16 = %b.sha16, bytes = b.bytes, built = b.built,
                    export_ms = b.export_ms as u64, tippecanoe_ms = b.tippecanoe_ms as u64, "tileset");
                report.tilesets.push(b);
            }
            Err(e) => {
                let error = format!("{e:#}");
                tracing::error!(tileset = %p.id, error = %error, "tileset not built; the previous build stays current");
                report.failed.push(Failed {
                    id: p.id.clone(),
                    error,
                });
            }
        }
    }
    if has_dem && (only.is_empty() || only.iter().any(|o| o == crate::dem::DEM)) {
        match crate::dem::build(pool, store, force).await {
            Ok(b) => {
                tracing::info!(tileset = %b.id, sha16 = %b.sha16, bytes = b.bytes, built = b.built, "tileset");
                report.tilesets.push(b);
            }
            Err(e) => report.failed.push(Failed {
                id: crate::dem::DEM.to_owned(),
                error: format!("{e:#}"),
            }),
        }
    }
    let _ = sqlx::Connection::close(lock).await;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(inputs: &[(&str, i64)]) -> Plan {
        Plan {
            id: "t".into(),
            layers: Vec::new(),
            minzoom: 0,
            maxzoom: 12,
            drop_densest: false,
            inputs: inputs
                .iter()
                .map(|(d, v)| ((*d).to_owned(), *v, format!("{d}@{v}")))
                .collect(),
        }
    }

    #[test]
    fn staleness_compares_the_newest_build() {
        let want = [7u8; 32];
        assert_eq!(staleness(None, &want, false), Staleness::NeverBuilt);
        // no build: never built, whatever the store holds
        assert_eq!(staleness(None, &want, true), Staleness::NeverBuilt);
        assert_eq!(
            staleness(Some(&[1u8; 32]), &want, true),
            Staleness::InputsChanged
        );
        assert_eq!(
            staleness(Some(&[1u8; 32]), &want, false),
            Staleness::InputsChanged
        );
        assert_eq!(staleness(Some(&want), &want, false), Staleness::FileMissing);
        assert_eq!(staleness(Some(&want), &want, true), Staleness::Fresh);
        assert_eq!(staleness(Some(&[]), &want, true), Staleness::InputsChanged);
    }

    #[test]
    fn the_input_hash_follows_versions_spec_and_tool() {
        let a = plan(&[("roads", 10)]);
        let h = input_hash(&a, "tippecanoe v2.79.0").expect("hash");
        assert_eq!(h, input_hash(&a, "tippecanoe v2.79.0").expect("hash"));
        // a new dataset version
        assert_ne!(
            h,
            input_hash(&plan(&[("roads", 11)]), "tippecanoe v2.79.0").expect("hash")
        );
        // another tool version (a Linux build of another release would rebuild everything)
        assert_ne!(h, input_hash(&a, "tippecanoe v2.80.0").expect("hash"));
        // the spec
        let mut z = a.clone();
        z.maxzoom = 14;
        assert_ne!(h, input_hash(&z, "tippecanoe v2.79.0").expect("hash"));
    }

    #[test]
    fn changed_inputs_names_the_new_versions() {
        let p = plan(&[("roads", 11), ("rail", 5), ("new", 1)]);
        let recorded = vec![("roads".to_owned(), 10), ("rail".to_owned(), 5)];
        assert_eq!(changed_inputs(&p, &recorded), vec!["roads", "new"]);
        let same = vec![
            ("roads".to_owned(), 11),
            ("rail".to_owned(), 5),
            ("new".to_owned(), 1),
        ];
        assert!(changed_inputs(&p, &same).is_empty());
    }

    #[test]
    fn report_lists_what_was_built() {
        let b = |id: &str, built| Built {
            id: id.into(),
            sha16: "0".repeat(16),
            path: String::new(),
            bytes: 0,
            built,
            features: BTreeMap::new(),
            export_ms: 0,
            tippecanoe_ms: 0,
            warnings: Vec::new(),
        };
        let r = Report {
            tool: "tippecanoe v2.79.0".into(),
            tilesets: vec![b("admin", false), b("roads", true)],
            failed: vec![Failed {
                id: "rail".into(),
                error: "boom".into(),
            }],
        };
        assert_eq!(r.built(), vec!["roads"]);
        let v = serde_json::to_value(&r).expect("json");
        assert_eq!(v["failed"][0]["id"], "rail");
    }
}
