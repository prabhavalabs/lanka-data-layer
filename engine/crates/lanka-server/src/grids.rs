//! Grid serving (06 §2 "Grid", 05 §8): layers flagged `serve` in
//! `geo.grid_layers` are memory-mapped from the store at start (and on every
//! catalogue reload); `/v2/point`, `/v2/radius`, `/v2/grids`,
//! `/v2/grids/{id}`, `/v2/grids/{id}/tiles/{z}/{x}/{y}.png` read them with no
//! database round trip, and `/v2/reverse` answers from `gnd_idx` whenever
//! `land_mask` says the cell lies wholly inside one unit (else the PostGIS
//! polygon path).
//!
//! Layers of a withdrawn dataset (`lanka dataset withdraw`, migration 0032)
//! are not mapped: they are in no listing and no `/v2/point` result, and a
//! request that names one (`/v2/grids/{id}`, its tiles and value tiles,
//! `/v2/radius`, `/v2/point?layers=`) answers 410 Gone with the reason. The
//! set reloads with the catalogue on `NOTIFY lanka_release`, which withdraw
//! and restore send.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use lanka_core::CoreError;
use lanka_core::catalog::Withdrawal;
use lanka_core::grid::Grid;
use lanka_core::query::{AreaRef, ReverseResult};
use lanka_grid::cog::Overview;
use lanka_grid::lookup::MASK_INTERIOR;
use lanka_grid::tile::{Painter, Style};
use lanka_grid::{CellValues, MappedGrid};
use serde::Serialize;
use sqlx::PgPool;
use utoipa::ToSchema;

/// A row of `geo.grid_layers`, as served.
#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct GridLayerInfo {
    pub id: String,
    pub period: String,
    pub dataset_id: String,
    pub indicator_id: Option<String>,
    pub dims: String,
    pub dtype: String,
    pub scale: f64,
    pub offset: f64,
    pub nodata: Option<f64>,
    pub unit: String,
    /// Zonal statistic of the layer (`sum`, `mean`, `class_share`, …; `none` for lookups).
    pub zonal: String,
    /// How coarser pixels are made: mean | sum | max | mode.
    pub overview: String,
    /// Mapped by the server (point, radius, tiles).
    pub serve: bool,
    pub source_res_m: f64,
    pub resampling: Option<String>,
    #[schema(value_type = Object)]
    pub stats: Option<serde_json::Value>,
    #[schema(value_type = Option<Object>)]
    pub style: Option<serde_json::Value>,
    /// Store-relative path of the COG.
    pub cog_path: Option<String>,
    #[serde(skip)]
    pub bin_path: String,
    pub sha256: String,
    pub bytes: Option<i64>,
    pub cog_bytes: Option<i64>,
}

/// (layer, period, dataset, withdrawn_at, withdrawn_reason) of a withdrawn
/// dataset's grid layer.
type WithheldRow = (
    String,
    String,
    String,
    chrono::DateTime<chrono::Utc>,
    Option<String>,
);

/// (key, code, level, name_en, name_si, name_ta, anc_keys)
type UnitTuple = (
    i32,
    String,
    i16,
    String,
    Option<String>,
    Option<String>,
    Vec<i32>,
);

#[derive(Debug, Clone)]
struct UnitInfo {
    area: AreaRef,
    anc_keys: Vec<i32>,
}

struct Lookups {
    gnd: Arc<MappedGrid>,
    mask: Arc<MappedGrid>,
    slot_unit: Vec<i32>,
}

/// Everything the grid routes read.
#[derive(Default)]
pub struct GridSet {
    pub grid: Option<Grid>,
    pub layers: Vec<GridLayerInfo>,
    mapped: HashMap<(String, String), (Arc<MappedGrid>, usize)>,
    lookups: Option<Lookups>,
    units: HashMap<i32, UnitInfo>,
    /// `(layer, period)` of a withdrawn dataset → (dataset, withdrawal): not
    /// mapped, not listed, 410 when asked for.
    withheld: HashMap<(String, String), (String, Withdrawal)>,
}

impl std::fmt::Debug for GridSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GridSet")
            .field("layers", &self.layers.len())
            .field("mapped", &self.mapped.len())
            .finish_non_exhaustive()
    }
}

/// How a reverse query was answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Path2 {
    Grid,
    Polygon,
}

impl GridSet {
    /// Maps every `serve` layer whose file exists under `root`, except the
    /// layers of withdrawn datasets.
    pub async fn load(pool: &PgPool, root: &Path, grid: Grid) -> Result<Self> {
        let layers: Vec<GridLayerInfo> = sqlx::query_as(
            "SELECT l.id, l.period, l.dataset_id, l.indicator_id, l.dims, l.dtype, l.scale, l.\"offset\" AS offset,
                    l.nodata, l.unit, l.zonal, l.overview, l.serve, l.source_res_m, l.resampling, l.stats,
                    l.style, l.cog_path, l.bin_path, encode(l.sha256, 'hex') AS sha256, l.bytes, l.cog_bytes
             FROM geo.grid_layers l JOIN catalog.datasets d ON d.id = l.dataset_id
             WHERE d.withdrawn_at IS NULL
             ORDER BY l.id, l.period",
        )
        .fetch_all(pool)
        .await?;
        let gone: Vec<WithheldRow> = sqlx::query_as(
            "SELECT l.id, l.period, d.id, d.withdrawn_at, d.withdrawn_reason
                 FROM geo.grid_layers l JOIN catalog.datasets d ON d.id = l.dataset_id
                 WHERE d.withdrawn_at IS NOT NULL",
        )
        .fetch_all(pool)
        .await?;
        let withheld = gone
            .into_iter()
            .map(|(id, period, dataset, at, reason)| {
                let w = Withdrawal {
                    at,
                    reason: reason.unwrap_or_default(),
                };
                ((id, period), (dataset, w))
            })
            .collect();
        let mut mapped = HashMap::new();
        for (i, l) in layers.iter().enumerate() {
            if !l.serve {
                continue;
            }
            let p: PathBuf = root.join(&l.bin_path);
            match MappedGrid::open(&p) {
                Ok(m) if m.header.grid == grid => {
                    mapped.insert((l.id.clone(), l.period.clone()), (Arc::new(m), i));
                }
                Ok(_) => {
                    tracing::warn!(layer = %l.id, "grid layer is not on the profile grid; not mapped")
                }
                Err(e) => tracing::warn!(layer = %l.id, error = %e, "grid layer not mapped"),
            }
        }
        // Lookups of the reference boundary set.
        let set: Option<String> = sqlx::query_scalar(
            "SELECT id FROM geo.boundary_sets WHERE is_reference ORDER BY id LIMIT 1",
        )
        .fetch_optional(pool)
        .await?;
        let mut lookups = None;
        let mut units = HashMap::new();
        if let Some(set) = set {
            let g = mapped
                .get(&("grid.gnd_idx".to_owned(), set.clone()))
                .map(|x| x.0.clone());
            let m = mapped
                .get(&("grid.land_mask".to_owned(), set.clone()))
                .map(|x| x.0.clone());
            if let (Some(gnd), Some(mask)) = (g, m) {
                let slots: Vec<(i32, i32)> = sqlx::query_as(
                    "SELECT idx, unit_key FROM geo.grid_lookup_units WHERE layer_id = 'grid.gnd_idx' AND period = $1
                     ORDER BY idx",
                )
                .bind(&set)
                .fetch_all(pool)
                .await?;
                let n = slots.last().map_or(0, |s| s.0);
                let mut slot_unit = vec![0; usize::try_from(n)? + 1];
                for (i, k) in slots {
                    slot_unit[usize::try_from(i)?] = k;
                }
                lookups = Some(Lookups {
                    gnd,
                    mask,
                    slot_unit,
                });
                let rows: Vec<UnitTuple> = sqlx::query_as(
                    "SELECT key, code, level, name_en, name_si, name_ta, anc_keys FROM geo.units WHERE valid_to IS NULL",
                )
                .fetch_all(pool)
                .await?;
                for (key, pcode, level, name_en, name_si, name_ta, anc_keys) in rows {
                    units.insert(
                        key,
                        UnitInfo {
                            area: AreaRef {
                                pcode,
                                level,
                                name_en,
                                name_si,
                                name_ta,
                            },
                            anc_keys,
                        },
                    );
                }
            }
        }
        Ok(Self {
            grid: Some(grid),
            layers,
            mapped,
            lookups,
            units,
            withheld,
        })
    }

    /// `Err(Gone)` when grid layer `id` (of `period`, or every period of it
    /// when `None`) belongs to a withdrawn dataset and is therefore not
    /// served. A layer with a live period is not gone when no period is named.
    pub fn check_layer(&self, id: &str, period: Option<&str>) -> Result<(), CoreError> {
        let hit = match period {
            Some(p) => self.withheld.get(&(id.to_owned(), p.to_owned())),
            None if self.layers.iter().any(|l| l.id == id) => None,
            None => self
                .withheld
                .iter()
                .filter(|((l, _), _)| l == id)
                .map(|(_, v)| v)
                .min_by(|a, b| a.0.cmp(&b.0)),
        };
        match hit {
            Some((dataset, w)) => Err(CoreError::gone(format!(
                "grid layer \"{id}\": {}",
                w.message(dataset)
            ))),
            None => Ok(()),
        }
    }

    /// Number of mapped layers (`/v2/health` `grids_mapped`).
    #[must_use]
    pub fn mapped_count(&self) -> usize {
        self.mapped.len()
    }

    /// A mapped layer as a shared handle (value tiles build pyramids off the
    /// request thread).
    #[must_use]
    pub fn layer_arc(&self, id: &str, period: &str) -> Option<(Arc<MappedGrid>, &GridLayerInfo)> {
        self.mapped
            .get(&(id.to_owned(), period.to_owned()))
            .map(|(m, i)| (Arc::clone(m), &self.layers[*i]))
    }

    #[must_use]
    pub fn layer(&self, id: &str, period: &str) -> Option<(&MappedGrid, &GridLayerInfo)> {
        self.mapped
            .get(&(id.to_owned(), period.to_owned()))
            .map(|(m, i)| (m.as_ref(), &self.layers[*i]))
    }

    /// Mapped periods of a layer, ascending.
    #[must_use]
    pub fn periods(&self, id: &str) -> Vec<&str> {
        let mut v: Vec<&str> = self
            .layers
            .iter()
            .filter(|l| l.id == id && self.mapped.contains_key(&(l.id.clone(), l.period.clone())))
            .map(|l| l.period.as_str())
            .collect();
        v.sort_unstable();
        v
    }

    /// Mapped `(layer, info)` pairs, excluding the lookups.
    pub fn served(&self) -> impl Iterator<Item = (&MappedGrid, &GridLayerInfo)> {
        let mut v: Vec<_> = self
            .mapped
            .values()
            .map(|(m, i)| (m.as_ref(), &self.layers[*i]))
            .filter(|(_, l)| l.dataset_id != "grid-lookups")
            .collect();
        v.sort_by(|a, b| (&a.1.id, &a.1.period).cmp(&(&b.1.id, &b.1.period)));
        v.into_iter()
    }

    /// The grid path of reverse geocoding: `Some` only when the cell lies
    /// wholly inside one unit (`land_mask = 1`), so the answer equals the
    /// polygon path for every point of the cell.
    #[must_use]
    pub fn reverse(&self, lat: f64, lon: f64) -> Option<ReverseResult> {
        let g = self.grid?;
        let lk = self.lookups.as_ref()?;
        let cell = g.cell_id(lat, lon)?;
        let i = cell as usize;
        if lk.mask.u8_at(i) != MASK_INTERIOR {
            return None;
        }
        let slot = lk.gnd.u16_at(i) as usize;
        let key = *lk.slot_unit.get(slot)?;
        let u = self.units.get(&key)?;
        let mut ancestors: Vec<AreaRef> = u
            .anc_keys
            .iter()
            .filter_map(|k| self.units.get(k).map(|a| a.area.clone()))
            .collect();
        ancestors.sort_by_key(|a| a.level);
        Some(ReverseResult {
            lat,
            lon,
            cell_id: cell,
            unit: u.area.clone(),
            ancestors,
            match_kind: "contains".to_owned(),
            distance_m: None,
        })
    }

    /// `land_mask` of the cell at a point (diagnostics).
    #[must_use]
    pub fn mask_at(&self, lat: f64, lon: f64) -> Option<u8> {
        let c = self.grid?.cell_id(lat, lon)?;
        Some(self.lookups.as_ref()?.mask.u8_at(c as usize))
    }
}

/// A layer's value at one cell.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PointValue {
    pub layer: String,
    pub period: String,
    pub indicator: Option<String>,
    pub dims: String,
    pub unit: String,
    /// `null` = no data in this cell.
    pub value: Option<f64>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PointResult {
    pub lat: f64,
    pub lon: f64,
    pub cell_id: u32,
    /// `[west, south, east, north]` of the cell.
    pub cell_bounds: [f64; 4],
    pub cell_area_m2: f64,
    /// Units at the point (grid path or polygon fallback); `null` off shore.
    pub reverse: Option<ReverseResult>,
    pub values: Vec<PointValue>,
    /// People within `radius_m` of the point (only with `radius_m`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radius: Option<PointRadius>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RadiusResult {
    pub lat: f64,
    pub lon: f64,
    pub km: f64,
    pub layer: String,
    pub period: String,
    pub unit: String,
    /// `sum` for count layers (zonal `sum`), else the area-weighted `mean`.
    pub stat: String,
    pub value: Option<f64>,
    /// Cells whose centre lies within the radius.
    pub cells: u64,
    /// … of which have data.
    pub cells_with_data: u64,
    pub area_km2: f64,
}

/// Rounds a decoded value to the decimals its storage scale carries
/// (`41 × 0.1` prints as 4.1, not 4.1000000000000005).
#[must_use]
pub fn round_to_scale(v: f64, scale: f64) -> f64 {
    if scale >= 1.0 || scale <= 0.0 {
        return v;
    }
    for d in 1..=9 {
        let p = 10f64.powi(d);
        let x = scale * p;
        if (x - x.round()).abs() < 1e-9 {
            return (v * p).round() / p;
        }
    }
    v
}

/// Haversine distance, km.
fn km_between(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    const R: f64 = 6_371.008_8;
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = p2 - p1;
    let dl = (lon2 - lon1).to_radians();
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * R * a.sqrt().asin()
}

/// Sum / area-weighted mean of a layer over the cells whose centre is within `km`.
#[must_use]
pub fn radius(
    g: &Grid,
    m: &MappedGrid,
    info: &GridLayerInfo,
    lat: f64,
    lon: f64,
    km: f64,
) -> RadiusResult {
    let dlat = km / 111.0;
    let dlon = km / (111.0 * lat.to_radians().cos().max(0.1));
    #[allow(clippy::cast_possible_truncation)]
    let rows = |la: f64| ((g.lat_max - la) / g.step).floor() as i64;
    #[allow(clippy::cast_possible_truncation)]
    let cols = |lo: f64| ((lo - g.lon_min) / g.step).floor() as i64;
    let (r0, r1) = (
        rows(lat + dlat).max(0),
        rows(lat - dlat).min(i64::from(g.rows) - 1),
    );
    let (c0, c1) = (
        cols(lon - dlon).max(0),
        cols(lon + dlon).min(i64::from(g.cols) - 1),
    );
    let sum_layer = info.zonal == "sum";
    let (mut n, mut nv, mut s, mut ws, mut wa, mut area) = (0u64, 0u64, 0.0, 0.0, 0.0, 0.0);
    for r in r0..=r1 {
        #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
        let a = lanka_grid::cell_area_m2(g, r as u32);
        #[allow(clippy::cast_precision_loss)]
        let clat = g.lat_max - (r as f64 + 0.5) * g.step;
        for c in c0..=c1 {
            #[allow(clippy::cast_precision_loss)]
            let clon = g.lon_min + (c as f64 + 0.5) * g.step;
            if km_between(lat, lon, clat, clon) > km {
                continue;
            }
            n += 1;
            area += a;
            #[allow(clippy::cast_sign_loss)]
            if let Some(v) = m.value((r * i64::from(g.cols) + c) as usize) {
                nv += 1;
                s += v;
                ws += v * a;
                wa += a;
            }
        }
    }
    let value = if nv == 0 {
        None
    } else if sum_layer {
        Some(s)
    } else {
        Some(ws / wa)
    };
    RadiusResult {
        lat,
        lon,
        km,
        layer: info.id.clone(),
        period: info.period.clone(),
        unit: info.unit.clone(),
        stat: if sum_layer { "sum" } else { "mean" }.to_owned(),
        value,
        cells: n,
        cells_with_data: nv,
        area_km2: area / 1e6,
    }
}

/// The grids at a point for the MCP `analyze_point` tool: the value of
/// every served layer in the cell (as `/v2/point`) and the population
/// within `km` (as `/v2/radius` on the newest WorldPop count layer).
/// `None` when no grid is mapped or the point is off the grid.
#[must_use]
pub fn mcp_probe(gs: &GridSet, lat: f64, lon: f64, km: f64) -> Option<lanka_mcp::GridProbe> {
    let g = gs.grid?;
    let cell = g.cell_id(lat, lon)?;
    if gs.mapped_count() == 0 {
        return None;
    }
    let values: Vec<lanka_mcp::GridValue> = gs
        .served()
        .map(|(m, l)| lanka_mcp::GridValue {
            layer: l.id.clone(),
            period: l.period.clone(),
            dataset: l.dataset_id.clone(),
            indicator: l.indicator_id.clone(),
            dims: l.dims.clone(),
            unit: l.unit.clone(),
            value: m.value(cell as usize).map(|v| round_to_scale(v, l.scale)),
        })
        .collect();
    // the population count layer: zonal `sum` in persons, WorldPop first, newest period
    let pop = gs
        .served()
        .filter(|(_, l)| l.zonal == "sum" && l.unit == "{person}")
        .max_by(|(_, a), (_, b)| {
            (a.id.starts_with("worldpop."), &a.period)
                .cmp(&(b.id.starts_with("worldpop."), &b.period))
        })
        .map(|(m, l)| {
            let r = radius(&g, m, l, lat, lon, km);
            lanka_mcp::GridRadius {
                layer: r.layer,
                period: r.period,
                dataset: l.dataset_id.clone(),
                unit: r.unit,
                km: r.km,
                stat: r.stat,
                value: r.value.map(f64::round),
                cells: r.cells,
                cells_with_data: r.cells_with_data,
                area_km2: (r.area_km2 * 1000.0).round() / 1000.0,
            }
        });
    Some(lanka_mcp::GridProbe {
        cell_id: cell,
        values,
        population: pop,
    })
}

/// Resolves a layer's style (ramp names via `spec/map/1/ramps.json`).
pub fn painter(info: &GridLayerInfo) -> Result<(Painter, Overview)> {
    let mut style: Style = match &info.style {
        Some(v) => serde_json::from_value(v.clone()).context("layer style")?,
        None => Style::default(),
    };
    if style.stops.is_empty() && style.classes.is_empty() {
        let name = style
            .ramp
            .clone()
            .unwrap_or_else(|| "viridis.viridis".to_owned());
        let ramp = lanka_mapdoc::ramps::REGISTRY
            .ramps
            .get(&name)
            .with_context(|| format!("unknown ramp {name}"))?;
        style.stops = ramp.stops_for(false).to_vec();
    }
    let stat = |k: &str| {
        info.stats
            .as_ref()
            .and_then(|s| s.get(k))
            .and_then(serde_json::Value::as_f64)
    };
    let domain = [stat("min").unwrap_or(0.0), stat("max").unwrap_or(1.0)];
    Ok((
        Painter::new(&style, domain)?,
        Overview::parse(&info.overview)?,
    ))
}

/// Layers grouped by id with their periods (`/v2/grids`).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct GridSummary {
    pub id: String,
    pub dataset_id: String,
    pub indicator_id: Option<String>,
    pub dims: String,
    pub unit: String,
    pub dtype: String,
    pub zonal: String,
    pub overview: String,
    pub serve: bool,
    pub periods: Vec<String>,
    /// Tile URL template (served layers only).
    pub tiles: Option<String>,
    /// `ldl-v16` value tile URL template (served layers only).
    pub values: Option<String>,
}

#[must_use]
pub fn summaries(gs: &GridSet) -> Vec<GridSummary> {
    let mut m: BTreeMap<&str, GridSummary> = BTreeMap::new();
    for l in &gs.layers {
        let e = m.entry(l.id.as_str()).or_insert_with(|| GridSummary {
            id: l.id.clone(),
            dataset_id: l.dataset_id.clone(),
            indicator_id: l.indicator_id.clone(),
            dims: l.dims.clone(),
            unit: l.unit.clone(),
            dtype: l.dtype.clone(),
            zonal: l.zonal.clone(),
            overview: l.overview.clone(),
            serve: false,
            periods: Vec::new(),
            tiles: None,
            values: None,
        });
        e.periods.push(l.period.clone());
        if l.serve && gs.layer(&l.id, &l.period).is_some() {
            e.serve = true;
            e.tiles = Some(format!("/v2/grids/{}/tiles/{{z}}/{{x}}/{{y}}.png", l.id));
            e.values = Some(format!("/v2/grids/{}/values/{{z}}/{{x}}/{{y}}.png", l.id));
        }
    }
    m.into_values().collect()
}

// ───────────────────────────── handlers ────────────────────────────────────

use crate::StrictQuery;
use crate::collection::r6;
use crate::openapi::{BadRequest, Gone, InternalError, MethodNotAllowed, NotFound, Unavailable};
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::IntoResponse;
use lanka_core::envelope::Link;
use lanka_core::http::page_limit;
use lanka_core::{ProblemCode, ProblemItem};
use serde::Deserialize;
use utoipa::IntoParams;

use crate::{ApiError, ApiResult, AppState, with_boundaries};

/// The population grid behind `/v2/point?radius_m=` (people in a radius).
pub const POPULATION_LAYER: &str = "worldpop.population";
/// Largest `radius_m` of `/v2/point` and `km` of `/v2/radius` (50 km).
pub const MAX_RADIUS_M: f64 = 50_000.0;

fn coord(v: Option<&String>, n: &str) -> Result<f64, ApiError> {
    let Some(s) = v.map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return Err(ApiError::missing_param(
            n,
            format!("{n} is required (decimal degrees)"),
        ));
    };
    s.parse::<f64>()
        .ok()
        .filter(|x| x.is_finite())
        .ok_or_else(|| ApiError::invalid_param(n, format!("{n} must be a number")))
}

fn no_grid() -> ApiError {
    ApiError::code(
        ProblemCode::Unavailable,
        "No grid layers are mapped on this server.",
    )
}

fn outside(lat: f64, lon: f64) -> ApiError {
    ApiError::code(
        ProblemCode::NotInCoverage,
        format!("({lat}, {lon}) is outside the country's grid."),
    )
}

fn unserved(id: &str, period: Option<&str>, gs: &GridSet) -> ApiError {
    let mut valid: Vec<String> = gs.served().map(|(_, l)| l.id.clone()).collect();
    valid.dedup();
    let what = match period {
        Some(p) => format!("Grid layer {id} {p} is not served; see /v2/grids."),
        None => format!("Grid layer {id} is not served; see /v2/grids."),
    };
    ApiError::code(ProblemCode::NotFound, what)
        .with_item(ProblemItem::new("layer", "not a served grid layer").suggest(id, valid))
}

fn over_radius(param: &str, given: f64, max: f64, unit: &str) -> ApiError {
    ApiError::code(
        ProblemCode::LimitExceeded,
        format!("`{param}={given}`: the radius is at most {max} {unit}."),
    )
    .with_item(
        ProblemItem::new(param, "over the maximum radius").extra("maximum", serde_json::json!(max)),
    )
}

fn datasets_of<'a>(it: impl IntoIterator<Item = &'a GridLayerInfo>) -> Vec<&'a str> {
    let mut v: Vec<&str> = it.into_iter().map(|l| l.dataset_id.as_str()).collect();
    v.sort_unstable();
    v.dedup();
    v
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PointParams {
    /// Latitude, WGS84 decimal degrees. Required.
    #[param(example = "6.9271")]
    pub lat: Option<String>,
    /// Longitude, WGS84 decimal degrees. Required.
    #[param(example = "79.8612")]
    pub lon: Option<String>,
    /// Comma-separated layer ids (default: every served layer, every mapped period). An id that is
    /// not served is 404 `not_found` listing the served ones.
    #[param(example = "worldpop.population,terrain.elevation")]
    pub layers: Option<String>,
    /// A radius in metres, 0 < r ≤ 50,000 (above is 400 `limit_exceeded`): adds `radius`, the people
    /// living within it (sum of the WorldPop population grid over the cells whose centre is inside).
    #[param(maximum = 50000.0, example = 1000)]
    pub radius_m: Option<f64>,
}

/// People within a radius of the point (`radius_m` of `/v2/point`).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PointRadius {
    pub radius_m: f64,
    /// People living within the radius (sum of the population grid), whole people; `null` when no
    /// cell in the radius has data (the sea).
    pub people: Option<f64>,
    /// The population layer and its period.
    pub layer: String,
    pub period: String,
    /// Cells whose centre lies within the radius …
    pub cells: u64,
    /// … of which have data.
    pub cells_with_data: u64,
    pub area_km2: f64,
}

/// Values at a point
///
/// The values of the served grid layers at one WGS84 point (the canonical 0.001° cell that contains
/// it: id, bounds, area), plus the admin units there (`reverse`; `null` off shore). With
/// `radius_m`, `radius` adds the people living within that radius. Values are rounded to the
/// precision their storage scale carries. 404 `not_in_coverage` outside the country's grid.
#[utoipa::path(get, path = "/v2/point", tag = "grids", operation_id = "point", params(PointParams),
    responses((status = 200, description = "The cell, its values and units", body = lanka_core::Envelope<PointResult>),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 410, response = Gone),
              (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
pub async fn point(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<PointParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let dv = || cat.data_version.clone();
    let (lat, lon) = (
        coord(p.lat.as_ref(), "lat").map_err(|e| e.with_version(dv()))?,
        coord(p.lon.as_ref(), "lon").map_err(|e| e.with_version(dv()))?,
    );
    if let Some(r) = p.radius_m {
        if !(r.is_finite() && r > 0.0) {
            return Err(
                ApiError::invalid_param("radius_m", "radius_m must be more than 0")
                    .with_version(dv()),
            );
        }
        if r > MAX_RADIUS_M {
            return Err(over_radius("radius_m", r, MAX_RADIUS_M, "m").with_version(dv()));
        }
    }
    let gs = st.grids();
    let g = gs.grid.ok_or_else(|| no_grid().with_version(dv()))?;
    let cell = g
        .cell_id(lat, lon)
        .ok_or_else(|| outside(lat, lon).with_version(dv()))?;
    let wanted: Option<Vec<&str>> = p
        .layers
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| s.split(',').map(str::trim).collect());
    let mut values = Vec::new();
    let mut touched = Vec::new();
    for (m, l) in gs.served() {
        if wanted.as_ref().is_some_and(|w| !w.contains(&l.id.as_str())) {
            continue;
        }
        values.push(PointValue {
            layer: l.id.clone(),
            period: l.period.clone(),
            indicator: l.indicator_id.clone(),
            dims: l.dims.clone(),
            unit: l.unit.clone(),
            value: m
                .value(cell as usize)
                .map(|v| r6(round_to_scale(v, l.scale))),
        });
        touched.push(l);
    }
    if let Some(w) = &wanted {
        for id in w {
            if !values.iter().any(|v| v.layer == *id) {
                gs.check_layer(id, None)
                    .map_err(|e| ApiError::from(e).with_version(dv()))?;
                return Err(unserved(id, None, &gs).with_version(dv()));
            }
        }
    }
    let radius = match p.radius_m {
        None => None,
        Some(r) => {
            let period = gs
                .periods(POPULATION_LAYER)
                .last()
                .map(|s| (*s).to_owned())
                .ok_or_else(|| unserved(POPULATION_LAYER, None, &gs).with_version(dv()))?;
            let (m, info) = gs
                .layer(POPULATION_LAYER, &period)
                .ok_or_else(|| unserved(POPULATION_LAYER, Some(&period), &gs).with_version(dv()))?;
            let rr = radius(&g, m, info, lat, lon, r / 1000.0);
            touched.push(info);
            Some(PointRadius {
                radius_m: r,
                people: rr.value.map(f64::round),
                layer: rr.layer,
                period: rr.period,
                cells: rr.cells,
                cells_with_data: rr.cells_with_data,
                area_km2: r6(rr.area_km2),
            })
        }
    };
    let reverse = match gs.reverse(lat, lon) {
        Some(r) => Some(r),
        None => match lanka_core::query::reverse(&st.pool, &cat, lat, lon).await {
            Ok(r) => Some(r),
            Err(lanka_core::CoreError::NotInCoverage) => None,
            Err(e) => return Err(ApiError::from(e).with_version(dv())),
        },
    };
    let (row, _) = lanka_core::grid::row_col(cell).unwrap_or((0, 0));
    let bounds = {
        let (r, c) = (f64::from(cell / g.cols), f64::from(cell % g.cols));
        let north = g.lat_max - r * g.step;
        let west = g.lon_min + c * g.step;
        [r6(west), r6(north - g.step), r6(west + g.step), r6(north)]
    };
    let res = PointResult {
        lat,
        lon,
        cell_id: cell,
        cell_bounds: bounds,
        cell_area_m2: r6(lanka_grid::cell_area_m2(&g, row)),
        reverse,
        values,
        radius,
    };
    let ids = datasets_of(touched);
    let meta = cat.meta_for(
        with_boundaries(&cat, ids),
        vec![Link::new("grids", "/v2/grids".to_owned())],
    );
    crate::respond(&headers, &uri, res, meta)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RadiusParams {
    /// Latitude, WGS84 decimal degrees. Required.
    #[param(example = "6.9271")]
    pub lat: Option<String>,
    /// Longitude, WGS84 decimal degrees. Required.
    #[param(example = "79.8612")]
    pub lon: Option<String>,
    /// Radius in km, 0 < km ≤ 50 (above is 400 `limit_exceeded`). Required.
    #[param(maximum = 50, example = "2")]
    pub km: Option<String>,
    /// A served layer id (`/v2/grids`). Required.
    #[param(example = "worldpop.population")]
    pub layer: Option<String>,
    /// Period of the layer (default: the latest mapped).
    #[param(example = "2025")]
    pub period: Option<String>,
}

/// Statistic within a radius
///
/// The sum (count layers, zonal `sum`, e.g. people) or the area-weighted mean (every other layer)
/// of one served grid layer over the cells whose centre lies within `km` of the point, with the
/// number of cells and the area covered. 404 `not_in_coverage` outside the country's grid,
/// `not_found` for a layer that is not served.
#[utoipa::path(get, path = "/v2/radius", tag = "grids", operation_id = "radius", params(RadiusParams),
    responses((status = 200, description = "The statistic", body = lanka_core::Envelope<RadiusResult>),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 410, response = Gone),
              (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
pub async fn radius_handler(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<RadiusParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let dv = || cat.data_version.clone();
    let (lat, lon) = (
        coord(p.lat.as_ref(), "lat").map_err(|e| e.with_version(dv()))?,
        coord(p.lon.as_ref(), "lon").map_err(|e| e.with_version(dv()))?,
    );
    let km = match p.km.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => {
            return Err(
                ApiError::missing_param("km", "km is required (0 < km ≤ 50)").with_version(dv()),
            );
        }
        Some(s) => s
            .parse::<f64>()
            .ok()
            .filter(|x| x.is_finite() && *x > 0.0)
            .ok_or_else(|| {
                ApiError::invalid_param("km", "km must be a number more than 0").with_version(dv())
            })?,
    };
    if km > MAX_RADIUS_M / 1000.0 {
        return Err(over_radius("km", km, MAX_RADIUS_M / 1000.0, "km").with_version(dv()));
    }
    let id = p
        .layer
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ApiError::missing_param("layer", "layer is required: a served layer of /v2/grids")
                .with_version(dv())
        })?;
    let gs = st.grids();
    let g = gs.grid.ok_or_else(|| no_grid().with_version(dv()))?;
    if g.cell_id(lat, lon).is_none() {
        return Err(outside(lat, lon).with_version(dv()));
    }
    gs.check_layer(id, p.period.as_deref().filter(|s| !s.is_empty()))
        .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    let period = match p.period.as_deref().filter(|s| !s.is_empty()) {
        Some(x) => x.to_owned(),
        None => gs
            .periods(id)
            .last()
            .map(|s| (*s).to_owned())
            .ok_or_else(|| unserved(id, None, &gs).with_version(dv()))?,
    };
    let (m, info) = gs
        .layer(id, &period)
        .ok_or_else(|| unserved(id, Some(&period), &gs).with_version(dv()))?;
    let mut r = radius(&g, m, info, lat, lon, km);
    r.value = r.value.map(r6);
    r.area_km2 = r6(r.area_km2);
    let meta = cat.meta_for([info.dataset_id.as_str()], Vec::new());
    crate::respond(&headers, &uri, r, meta)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct GridsParams {
    /// Opaque cursor from `links.next`.
    #[param(example = "AAAAAAAAAAAiNDIi")]
    pub cursor: Option<String>,
    /// Page size, 1–500 (default 200).
    #[param(default = 200, minimum = 1, maximum = 500, example = 200)]
    pub limit: Option<i64>,
}

/// Grid layers
///
/// Every grid layer on the canonical 0.001° grid with its periods, unit, encoding, zonal statistic
/// and overview reducer; served layers carry their PNG tile and `ldl-v16` value-tile templates. A
/// cursor-paged collection ordered by id (`meta.page.total` is the number of layers).
#[utoipa::path(get, path = "/v2/grids", tag = "grids", operation_id = "grids", params(GridsParams),
    responses((status = 200, description = "A page of grid layers", body = lanka_core::Envelope<Vec<GridSummary>>),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError)))]
pub async fn list(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<GridsParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let limit =
        page_limit(p.limit, 200, 500).map_err(|e| e.with_version(cat.data_version.clone()))?;
    let gs = st.grids();
    let (s, pm) = crate::collection::slice(&uri, summaries(&gs), p.cursor.as_deref(), limit)?;
    let ids: Vec<&str> = {
        let mut v: Vec<&str> = s.iter().map(|g| g.dataset_id.as_str()).collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let meta = cat.meta_for(ids, Vec::new());
    crate::respond_page(&headers, &uri, s, meta, pm, crate::CACHE_FLOATING)
}

/// A grid layer-period with its value-tile delivery (served layers).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct GridLayerDetail {
    #[serde(flatten)]
    pub info: GridLayerInfo,
    /// `ldl-v16` value tiles (served layers only).
    pub values: Option<ValuesInfo>,
}

/// One grid layer
///
/// The periods of one grid layer, oldest first, as a collection (`meta.page.total` is the number of
/// periods): encoding (`dtype`, `scale`, `offset`, `nodata`), statistics, style, COG path, content
/// hash and, for served layers, the `ldl-v16` value-tile delivery. 404 `not_found` for an unknown
/// layer.
#[utoipa::path(get, path = "/v2/grids/{id}", tag = "grids", operation_id = "grid",
    params(("id" = String, Path, description = "Grid layer id (`id` in `/v2/grids`).", example = "worldpop.population"),
           GridsParams),
    responses((status = 200, description = "The layer's periods", body = lanka_core::Envelope<Vec<GridLayerDetail>>),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 410, response = Gone),
              (status = 500, response = InternalError)))]
pub async fn detail(
    State(st): State<AppState>,
    UrlPath(id): UrlPath<String>,
    StrictQuery(p): StrictQuery<GridsParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let limit =
        page_limit(p.limit, 200, 500).map_err(|e| e.with_version(cat.data_version.clone()))?;
    let gs = st.grids();
    gs.check_layer(&id, None)
        .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    let rows: Vec<GridLayerInfo> = gs.layers.iter().filter(|l| l.id == id).cloned().collect();
    if rows.is_empty() {
        let mut valid: Vec<String> = gs.layers.iter().map(|l| l.id.clone()).collect();
        valid.dedup();
        return Err(ApiError::code(
            ProblemCode::NotFound,
            format!("No grid layer \"{id}\"; see /v2/grids."),
        )
        .with_item(ProblemItem::new("id", "no such grid layer").suggest(&id, valid))
        .with_version(cat.data_version.clone()));
    }
    let meta = cat.meta_for(datasets_of(&rows), Vec::new());
    let out: Vec<GridLayerDetail> = rows
        .into_iter()
        .map(|mut l| {
            if let Some(s) = l.stats.as_mut() {
                lanka_core::envelope::round_json(s, lanka_core::envelope::DEFAULT_DECIMALS);
            }
            GridLayerDetail {
                values: gs.layer(&l.id, &l.period).map(|(m, i)| values_info(m, i)),
                info: l,
            }
        })
        .collect();
    let (out, pm) = crate::collection::slice(&uri, out, p.cursor.as_deref(), limit)?;
    crate::respond_page(&headers, &uri, out, meta, pm, crate::CACHE_FLOATING)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TileParams {
    /// Period (default: the latest mapped).
    #[param(example = "2025")]
    pub period: Option<String>,
}

/// Grid PNG tile
///
/// A 256 × 256 PNG tile (web mercator, z ≤ 18) of a served layer, painted with the layer's style.
/// 204 outside the grid. The ETag carries the layer's content hash.
#[utoipa::path(get, path = "/v2/grids/{id}/tiles/{z}/{x}/{y}.png", tag = "grids", operation_id = "grid_tile",
    params(("id" = String, Path, description = "A served grid layer id.", example = "worldpop.population"),
           ("z" = u8, Path, description = "Zoom, 0–18.", example = 10),
           ("x" = u32, Path, description = "Column.", example = 739),
           ("y" = String, Path, description = "Row with `.png`.", example = "492.png"),
           TileParams),
    responses((status = 200, content_type = "image/png", body = Vec<u8>, description = "The tile"),
              (status = 204, description = "Outside the grid"),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 410, response = Gone),
              (status = 500, response = InternalError)))]
pub async fn tile(
    State(st): State<AppState>,
    UrlPath((id, z, x, y)): UrlPath<(String, u8, u32, String)>,
    StrictQuery(p): StrictQuery<TileParams>,
    headers: HeaderMap,
) -> ApiResult {
    let y: u32 = y
        .strip_suffix(".png")
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| ApiError::code(ProblemCode::NotFound, "Tiles are <y>.png."))?;
    if z > 18 || x >= (1u32 << z) || y >= (1u32 << z) {
        return Err(ApiError::invalid_param(
            "z",
            "tile coordinates out of range (z ≤ 18, x and y < 2^z)",
        ));
    }
    let gs = st.grids();
    gs.check_layer(&id, p.period.as_deref().filter(|s| !s.is_empty()))?;
    let period = match p.period.as_deref().filter(|s| !s.is_empty()) {
        Some(v) => v.to_owned(),
        None => gs
            .periods(&id)
            .last()
            .map(|s| (*s).to_owned())
            .ok_or_else(|| unserved(&id, None, &gs))?,
    };
    let (m, info) = gs
        .layer(&id, &period)
        .ok_or_else(|| unserved(&id, Some(&period), &gs))?;
    let etag = format!(
        "\"{}-{z}-{x}-{y}\"",
        &info.sha256[..16.min(info.sha256.len())]
    );
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag))
    {
        let mut r = StatusCode::NOT_MODIFIED.into_response();
        r.headers_mut().insert(
            header::ETAG,
            HeaderValue::from_str(&etag).map_err(|_| ApiError::internal("etag"))?,
        );
        return Ok(r);
    }
    let g = m.header.grid;
    if !lanka_grid::tile::intersects(&g, z, x, y) {
        let mut r = StatusCode::NO_CONTENT.into_response();
        r.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=86400"),
        );
        return Ok(r);
    }
    let (painter, ov) =
        painter(info).map_err(|e| ApiError::internal(format!("tile style of {id}: {e}")))?;
    let png = lanka_grid::tile::render_png(m, &g, z, x, y, ov, &painter)
        .map_err(|e| ApiError::internal(format!("tile render: {e}")))?;
    let mut r = png.into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    // The layer's content hash is in the ETag: a rebuilt layer is a new tile.
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=3600, stale-while-revalidate=86400"),
    );
    h.insert(
        header::ETAG,
        HeaderValue::from_str(&etag).map_err(|_| ApiError::internal("etag"))?,
    );
    Ok(r)
}

// ───────────────────────────── value tiles (WP-27) ─────────────────────────

use lanka_grid::values::{self as v16, Pyramid, Quant};

/// How a served layer is delivered as `ldl-v16` value tiles (10 §3.2):
/// `value = q × scale + offset`, `q = nodata` is no data.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ValuesInfo {
    pub layer: String,
    pub period: String,
    /// `{z}/{x}/{y}` template; `v` = the layer's sha16 (immutable URL).
    pub values: String,
    pub encoding: &'static str,
    pub scale: f64,
    pub offset: f64,
    pub nodata: u16,
    pub minzoom: u8,
    /// Native resolution; the client over-zooms above it.
    pub maxzoom: u8,
    /// Largest |decoded − source| at the native zoom (0 = exact).
    pub max_error: f64,
    /// Raw stored values pass through (decoding is exact).
    pub exact: bool,
    /// Overview reducer of z < native (`sum` layers: mean per valid cell).
    pub reducer: String,
    pub unit: String,
    pub sha16: String,
    /// `q` → class code, for categorical layers (`overview: mode`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub categories: Option<BTreeMap<u16, String>>,
}

/// Native zoom of value tiles on a grid: the first zoom whose pixel is no
/// wider than a cell (z11 on the 0.001° grid; z10 also samples native cells,
/// one pixel per 1.4 cells).
#[must_use]
pub fn native_zoom(g: &Grid) -> u8 {
    (0..=22u8)
        .find(|z| 360.0 / (f64::from(1u32 << z) * 256.0) <= g.step)
        .unwrap_or(22)
}

/// The quantisation of a mapped layer.
#[must_use]
pub fn quant_of(m: &MappedGrid, info: &GridLayerInfo) -> Quant {
    let stat = |k: &str| {
        info.stats
            .as_ref()
            .and_then(|s| s.get(k))
            .and_then(serde_json::Value::as_f64)
    };
    Quant::for_layer(&m.header.enc, stat("min"), stat("max"))
}

/// Value-tile metadata of a mapped layer.
#[must_use]
pub fn values_info(m: &MappedGrid, info: &GridLayerInfo) -> ValuesInfo {
    let q = quant_of(m, info);
    let sha16 = info.sha256[..16.min(info.sha256.len())].to_owned();
    let categories = (info.overview == "mode").then(|| {
        info.style
            .as_ref()
            .and_then(|s| s.get("classes"))
            .and_then(serde_json::Value::as_object)
            .map(|o| {
                o.keys()
                    .filter_map(|k| k.parse::<f64>().ok().map(|v| (q.q(v), k.clone())))
                    .collect()
            })
            .unwrap_or_default()
    });
    ValuesInfo {
        layer: info.id.clone(),
        period: info.period.clone(),
        values: format!(
            "/v2/grids/{}/values/{{z}}/{{x}}/{{y}}.png?period={}&v={sha16}",
            info.id, info.period
        ),
        encoding: v16::ENCODING,
        scale: q.scale,
        offset: q.offset,
        nodata: v16::NODATA_Q,
        minzoom: 5,
        maxzoom: native_zoom(&m.header.grid),
        max_error: crate::collection::r6(q.max_error),
        exact: q.exact,
        reducer: info.overview.clone(),
        unit: info.unit.clone(),
        sha16,
        categories,
    }
}

type PyramidCell = Arc<std::sync::OnceLock<Arc<Pyramid>>>;
static PYRAMIDS: std::sync::LazyLock<std::sync::Mutex<HashMap<String, PyramidCell>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

/// The layer's overview pyramid, built once per layer content (sha256) on
/// first use and kept for the life of the process (≈ 3 bytes per cell / 3).
pub fn pyramid(m: &MappedGrid, info: &GridLayerInfo) -> Result<Arc<Pyramid>> {
    let cell = {
        let mut g = PYRAMIDS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(g.entry(info.sha256.clone()).or_default())
    };
    let ov = Overview::parse(&info.overview)?;
    Ok(Arc::clone(cell.get_or_init(|| {
        let t = std::time::Instant::now();
        let p = Pyramid::build(m, m.header.grid, quant_of(m, info), ov, v16::MAX_LEVEL);
        tracing::info!(layer = %info.id, period = %info.period, ms = t.elapsed().as_millis(),
            bytes = p.bytes(), "value-tile pyramid built");
        Arc::new(p)
    })))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ValuesParams {
    /// Period (default: the latest mapped).
    #[param(example = "2025")]
    pub period: Option<String>,
    /// The layer's sha16 (`values` of `/v2/grids/{id}` carries it); when it matches, the tile is
    /// `immutable`.
    #[param(example = "0123456789abcdef")]
    pub v: Option<String>,
}

const CACHE_VALUES_FLOATING: &str = "public, max-age=300, stale-while-revalidate=86400";
const CACHE_VALUES_PINNED: &str = "public, max-age=31536000, immutable";

/// Grid value tile
///
/// A 256 × 256 `ldl-v16` value tile of a served layer (10 §3.2, z ≤ 16): `R·256+G` = q,
/// value = q·scale + offset (see `values` of `/v2/grids/{id}`), q = 65535 no data,
/// `B` = valid-cell share, `A` = 255. 204 outside the grid. Immutable when `v` is the layer's sha16.
#[utoipa::path(get, path = "/v2/grids/{id}/values/{z}/{x}/{y}.png", tag = "grids", operation_id = "grid_values_tile",
    params(("id" = String, Path, description = "A served grid layer id.", example = "worldpop.population"),
           ("z" = u8, Path, description = "Zoom, 0–16.", example = 10),
           ("x" = u32, Path, description = "Column.", example = 739),
           ("y" = String, Path, description = "Row with `.png`.", example = "492.png"),
           ValuesParams),
    responses((status = 200, content_type = "image/png", body = Vec<u8>, description = "The value tile"),
              (status = 204, description = "Outside the grid"),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 410, response = Gone),
              (status = 500, response = InternalError)))]
pub async fn values_tile(
    State(st): State<AppState>,
    UrlPath((id, z, x, y)): UrlPath<(String, u8, u32, String)>,
    StrictQuery(p): StrictQuery<ValuesParams>,
    headers: HeaderMap,
) -> ApiResult {
    let y: u32 = y
        .strip_suffix(".png")
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| ApiError::code(ProblemCode::NotFound, "Tiles are <y>.png."))?;
    if z > 16 || x >= (1u32 << z) || y >= (1u32 << z) {
        return Err(ApiError::invalid_param(
            "z",
            "tile coordinates out of range (z ≤ 16, x and y < 2^z)",
        ));
    }
    let gs = st.grids();
    gs.check_layer(&id, p.period.as_deref().filter(|s| !s.is_empty()))?;
    let period = match p.period.as_deref().filter(|s| !s.is_empty()) {
        Some(v) => v.to_owned(),
        None => gs
            .periods(&id)
            .last()
            .map(|s| (*s).to_owned())
            .ok_or_else(|| unserved(&id, None, &gs))?,
    };
    let (m, info) = gs
        .layer_arc(&id, &period)
        .ok_or_else(|| unserved(&id, Some(&period), &gs))?;
    let sha16 = info.sha256[..16.min(info.sha256.len())].to_owned();
    let cache = if p.v.as_deref() == Some(sha16.as_str()) {
        CACHE_VALUES_PINNED
    } else {
        CACHE_VALUES_FLOATING
    };
    let etag = format!("\"v16-{sha16}-{z}-{x}-{y}\"");
    if let Some(r) = crate::not_modified(&headers, &etag, cache) {
        return Ok(r);
    }
    let g = m.header.grid;
    if !lanka_grid::tile::intersects(&g, z, x, y) {
        let mut r = StatusCode::NO_CONTENT.into_response();
        r.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=86400"),
        );
        return Ok(r);
    }
    let info = info.clone();
    let png = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        let quant = quant_of(&m, &info);
        let pyr = if v16::level_for_zoom(&g, z, v16::MAX_LEVEL) > 0 {
            Some(pyramid(&m, &info)?)
        } else {
            None
        };
        v16::render(m.as_ref(), &g, &quant, pyr.as_deref(), z, x, y)
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(|e| ApiError::internal(format!("value tile of {id}: {e}")))?;
    let mut r = png.into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    h.insert("x-lanka-encoding", HeaderValue::from_static(v16::ENCODING));
    crate::with_cache(r, &etag, cache)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    #[test]
    fn rounding_follows_the_scale() {
        assert_eq!(round_to_scale(41.0 * 0.1, 0.1), 4.1);
        assert_eq!(round_to_scale(3.0 * 0.004, 0.004), 0.012);
        assert_eq!(round_to_scale(36.117_694, 1.0), 36.117_694);
    }

    /// A served 40 × 40 population layer of 2 people a cell over Colombo, and a
    /// second (unserved) layer; mapped from a temporary file.
    fn small_set(dir: &std::path::Path) -> GridSet {
        use lanka_grid::array::{Dtype, GridArray, LayerEncoding};
        let g = Grid {
            lat_max: 6.95,
            lon_min: 79.84,
            step: 0.001,
            rows: 40,
            cols: 40,
        };
        let enc = LayerEncoding {
            dtype: Dtype::U16,
            scale: 0.5,
            offset: 0.0,
            nodata: Some(65_535.0),
        };
        let a = GridArray::quantise(g, enc, &vec![2.0; 1600]).expect("quantise");
        std::fs::create_dir_all(dir).expect("dir");
        let p = dir.join("pop.bin");
        a.write_bin(&p, serde_json::Value::Null).expect("write");
        let m = Arc::new(MappedGrid::open(&p).expect("map"));
        let layer = |id: &str, serve: bool| GridLayerInfo {
            id: id.to_owned(),
            period: "2025".to_owned(),
            dataset_id: "worldpop-pop-grid".to_owned(),
            indicator_id: None,
            dims: String::new(),
            dtype: "u16".to_owned(),
            scale: 0.5,
            offset: 0.0,
            nodata: Some(65_535.0),
            unit: "{person}".to_owned(),
            zonal: "sum".to_owned(),
            overview: "sum".to_owned(),
            serve,
            source_res_m: 100.0,
            resampling: None,
            stats: Some(serde_json::json!({"min": 2.0, "max": 2.000_000_000_000_4})),
            style: None,
            cog_path: None,
            bin_path: "pop.bin".to_owned(),
            sha256: "0123456789abcdef0123".to_owned(),
            bytes: None,
            cog_bytes: None,
        };
        let mut mapped = HashMap::new();
        mapped.insert((POPULATION_LAYER.to_owned(), "2025".to_owned()), (m, 1));
        GridSet {
            grid: Some(g),
            layers: vec![layer("aaa.unserved", false), layer(POPULATION_LAYER, true)],
            mapped,
            lookups: None,
            units: HashMap::new(),
            ..GridSet::default()
        }
    }

    /// `/v2/point?radius_m=` and the grid collections over a small database
    /// (for the reverse geocode) and a mapped population layer.
    #[tokio::test(flavor = "multi_thread")]
    async fn point_counts_people_in_a_radius() {
        use crate::collection::fixture::{self, follow, get, json};
        fixture::with_db("grids", |pool| async move {
            let cat = fixture::seed(&pool).await;
            let dir = std::env::temp_dir().join(format!("lanka-grids-{}", std::process::id()));
            let app = crate::router(fixture::state(pool, cat, small_set(&dir)));

            let (s, _, b) = get(&app, "/v2/point?lat=6.9305&lon=79.8605&radius_m=150").await;
            let v = json(&b);
            assert_eq!(s, StatusCode::OK, "{v}");
            let p = &v["data"];
            assert_eq!(p["reverse"]["unit"]["pcode"], "LK11", "{p}");
            assert_eq!(p["values"][0]["layer"], POPULATION_LAYER);
            assert_eq!(p["values"][0]["value"], 2.0);
            let r = &p["radius"];
            assert_eq!(r["radius_m"], 150.0);
            assert_eq!(r["layer"], POPULATION_LAYER);
            let cells = r["cells"].as_u64().expect("cells");
            // 0.001° cells are about 111 m × 110 m here
            assert!((3..=12).contains(&cells), "{cells}");
            assert_eq!(r["cells_with_data"], cells);
            assert_eq!(r["people"].as_f64(), Some(2.0 * cells as f64));
            // bounds without float noise
            for b in p["cell_bounds"].as_array().expect("bounds") {
                let t = b.to_string();
                assert!(t.len() <= 10, "{t}");
            }
            assert!(v["meta"]["dataset_versions"].is_array());
            // without radius_m there is no radius block
            let (_, _, b) = get(&app, "/v2/point?lat=6.9305&lon=79.8605").await;
            assert!(json(&b)["data"].get("radius").is_none());
            // the specific codes
            for (uri, status, code) in [
                (
                    "/v2/point?lat=6.93&lon=79.86&radius_m=60000",
                    StatusCode::BAD_REQUEST,
                    "limit_exceeded",
                ),
                (
                    "/v2/point?lat=6.93&lon=79.86&radius_m=0",
                    StatusCode::BAD_REQUEST,
                    "invalid_parameter",
                ),
                (
                    "/v2/point?lat=6.93&lon=79.86&radius_m=x",
                    StatusCode::BAD_REQUEST,
                    "invalid_parameter",
                ),
                (
                    "/v2/point?lat=9.5&lon=79.86",
                    StatusCode::NOT_FOUND,
                    "not_in_coverage",
                ),
                (
                    "/v2/point?lon=79.86",
                    StatusCode::BAD_REQUEST,
                    "missing_parameter",
                ),
                (
                    "/v2/point?lat=6.93&lon=79.86&layers=nope",
                    StatusCode::NOT_FOUND,
                    "not_found",
                ),
                (
                    "/v2/radius?lat=6.93&lon=79.86&km=51&layer=worldpop.population",
                    StatusCode::BAD_REQUEST,
                    "limit_exceeded",
                ),
                (
                    "/v2/radius?lat=6.93&lon=79.86&km=1",
                    StatusCode::BAD_REQUEST,
                    "missing_parameter",
                ),
            ] {
                let (s, _, b) = get(&app, uri).await;
                assert_eq!(
                    (s, json(&b)["code"].as_str()),
                    (status, Some(code)),
                    "{uri}"
                );
            }
            let (s, _, b) = get(
                &app,
                "/v2/radius?lat=6.9305&lon=79.8605&km=0.15&layer=worldpop.population",
            )
            .await;
            assert_eq!(s, StatusCode::OK);
            assert_eq!(json(&b)["data"]["value"].as_f64(), Some(2.0 * cells as f64));

            // the layer list and a layer's periods are collections
            let pages = follow(&app, "/v2/grids?limit=1").await;
            let ids: Vec<&str> = pages.iter().filter_map(|p| p[0]["id"].as_str()).collect();
            assert_eq!(ids, ["aaa.unserved", POPULATION_LAYER]);
            assert!(pages[1][0]["tiles"].is_string() && pages[0][0]["tiles"].is_null());
            let (s, _, b) = get(&app, "/v2/grids/worldpop.population").await;
            let v = json(&b);
            assert_eq!(s, StatusCode::OK);
            assert_eq!(v["meta"]["page"]["total"], 1);
            assert_eq!(v["data"][0]["stats"]["max"], 2.0);
            let (s, _, b) = get(&app, "/v2/grids/nope").await;
            assert_eq!(
                (s, json(&b)["code"].as_str()),
                (StatusCode::NOT_FOUND, Some("not_found"))
            );
            let _ = std::fs::remove_dir_all(&dir);
        })
        .await;
    }

    fn info(id: &str, period: &str, dataset: &str) -> GridLayerInfo {
        GridLayerInfo {
            id: id.to_owned(),
            period: period.to_owned(),
            dataset_id: dataset.to_owned(),
            indicator_id: None,
            dims: String::new(),
            dtype: "u8".to_owned(),
            scale: 1.0,
            offset: 0.0,
            nodata: None,
            unit: "1".to_owned(),
            zonal: "sum".to_owned(),
            overview: "mean".to_owned(),
            serve: true,
            source_res_m: 100.0,
            resampling: None,
            stats: None,
            style: None,
            cog_path: None,
            bin_path: String::new(),
            sha256: String::new(),
            bytes: None,
            cog_bytes: None,
        }
    }

    #[test]
    fn a_withdrawn_layer_is_gone_and_a_live_period_is_not() {
        let w = || Withdrawal {
            at: chrono::Utc::now(),
            reason: "Licence ended".to_owned(),
        };
        // layer x: period 2024 live (another dataset), 2023 withdrawn;
        // layer y: withdrawn in every period
        let gs = GridSet {
            layers: vec![info("x", "2024", "live-ds")],
            withheld: HashMap::from([
                (
                    ("x".to_owned(), "2023".to_owned()),
                    ("old-ds".to_owned(), w()),
                ),
                (
                    ("y".to_owned(), "2025".to_owned()),
                    ("old-ds".to_owned(), w()),
                ),
            ]),
            ..GridSet::default()
        };
        let gone = |r: Result<(), CoreError>| match r {
            Err(CoreError::Gone(m)) => m.into_owned(),
            other => panic!("expected Gone, got {other:?}"),
        };
        assert!(gs.check_layer("x", None).is_ok(), "x has a live period");
        assert!(gs.check_layer("x", Some("2024")).is_ok());
        let m = gone(gs.check_layer("x", Some("2023")));
        assert!(
            m.contains("grid layer \"x\"") && m.contains("old-ds") && m.contains("Licence ended"),
            "{m}"
        );
        assert!(gone(gs.check_layer("y", None)).contains("old-ds"));
        assert!(gone(gs.check_layer("y", Some("2025"))).contains("old-ds"));
        assert!(
            gs.check_layer("y", Some("2020")).is_ok(),
            "unknown period: 404 later"
        );
        assert!(
            gs.check_layer("z", None).is_ok(),
            "unknown layer: 404 later"
        );
    }

    #[test]
    fn haversine_is_sane() {
        // Colombo Fort → Kandy ≈ 94 km.
        let d = km_between(6.9344, 79.8428, 7.2906, 80.6337);
        assert!((d - 96.0).abs() < 4.0, "{d}");
    }
}
