//! The general tabular slice (06 §2.1 `GET /v2/data`, `POST /v2/query`):
//! observations of up to 8 indicators (or every indicator of one dataset)
//! for a list of geographies or one admin level, in long form, one row per
//! observation, keyset-paged.
//!
//! One statement per page: the indicators to read go in as parallel arrays
//! (`unnest`), each read through a `LATERAL` subquery on its own dataset
//! partition at its pinned seq (`vfrom <= seq AND vto >= seq`, 05 §2), joined
//! to `geo.units` for codes and names. The page order is the requested
//! `sort` keys, then `dims_key`, then `obs_id` (unique), so it is total and
//! the cursor is the last row's key: no offset, no re-reads.
//!
//! Dimensions: no `dims` = every combination. With `dims`, an indicator that
//! has the given dimensions keeps the combinations with those codes and,
//! for each of its other dimensions, the total code (02 §3, `is_total`) when
//! its data carries one, else every code; an indicator with none of the
//! given dimensions is not filtered.

use std::collections::{BTreeMap, HashMap};

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};
use utoipa::ToSchema;

use crate::basis::{Basis, Status};
use crate::catalog::{Catalog, IndicatorInfo};
use crate::dims::Dims;
use crate::envelope::{DEFAULT_DECIMALS, round_value};
use crate::error::{CoreError, CoreResult};
use crate::period::{Freq, Period};
use crate::pin::Versions;
use crate::problem::{ProblemCode, ProblemItem};

/// Indicators per request (`indicators=`).
pub const MAX_DATA_INDICATORS: usize = 8;
/// Geographies per `GET /v2/data`.
pub const MAX_DATA_GEOS: usize = 25;
/// Geographies per `POST /v2/query` (the reason it exists: long lists).
pub const MAX_QUERY_GEOS: usize = 1000;
pub const DEFAULT_DATA_LIMIT: u32 = 1000;
pub const MAX_DATA_LIMIT: u32 = 10_000;
/// Rows of one `POST /v2/query` answer (it is not paged).
pub const MAX_QUERY_ROWS: u32 = 5000;
/// Counting stops here: beyond it `meta.page.total` is null.
pub const MAX_COUNT: i64 = 1_000_000;

/// Columns of a row, in output order.
pub const FIELDS: [&str; 14] = [
    "indicator",
    "geo",
    "geo_name",
    "geo_level",
    "period",
    "dims",
    "value",
    "unit",
    "unit_mult",
    "lo",
    "hi",
    "basis",
    "status",
    "obs_id",
];

/// Keys `sort` takes (a leading `-` sorts descending).
pub const SORT_KEYS: [&str; 4] = ["indicator", "geo", "period", "value"];

/// A value as served: rounded to [`DEFAULT_DECIMALS`] (no float noise).
#[must_use]
pub fn round_opt(v: Option<f64>) -> Option<f64> {
    v.map(|x| round_value(x, DEFAULT_DECIMALS))
}

/// One observation in long form.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct DataRow {
    /// Indicator id.
    #[schema(example = "census24.pop_total")]
    pub indicator: String,
    /// Geography code (p-code, or `scheme:code`).
    #[schema(example = "LK11")]
    pub geo: String,
    /// Unit name in the requested `lang` (English fallback).
    #[schema(example = "Colombo")]
    pub geo_name: Option<String>,
    /// Admin level of the unit (0 = country).
    #[schema(example = 2)]
    pub geo_level: Option<i16>,
    /// Period code (`2024`, `2024-Q1`, `2024-03`).
    #[schema(example = "2024")]
    pub period: String,
    /// Dimension codes, e.g. `{"sex": "female"}`; `{}` when the indicator has none.
    #[schema(value_type = crate::Dims)]
    pub dims: BTreeMap<String, String>,
    /// The value (rounded, no float noise); null when missing.
    #[schema(example = 2_374_461.0)]
    pub value: Option<f64>,
    /// UCUM unit code.
    #[schema(example = "{person}")]
    pub unit: Option<String>,
    /// Power of ten applied to values (SDMX `UNIT_MULT`).
    #[schema(example = 0)]
    pub unit_mult: i16,
    /// Lower interval bound.
    pub lo: Option<f64>,
    /// Upper interval bound.
    pub hi: Option<f64>,
    /// reported | computed | estimated | forecast
    #[schema(example = "reported")]
    pub basis: String,
    /// normal | provisional | revised | break | low_reliability | missing | nil | suppressed
    #[schema(example = "normal")]
    pub status: String,
    /// Observation id (`/v2/observations/{obs_id}/provenance`); null where the
    /// source representation has none (map CSV).
    #[schema(example = 1_099_511_627_777_i64)]
    pub obs_id: Option<i64>,
}

impl DataRow {
    /// The row as a JSON object with only `fields` (in [`FIELDS`] order).
    #[must_use]
    pub fn project(&self, fields: &[&str]) -> serde_json::Value {
        let full = serde_json::to_value(self).unwrap_or_default();
        let mut out = serde_json::Map::new();
        for f in FIELDS.iter().filter(|f| fields.contains(f)) {
            out.insert(
                (*f).to_owned(),
                full.get(*f).cloned().unwrap_or(serde_json::Value::Null),
            );
        }
        serde_json::Value::Object(out)
    }

    /// One CSV cell of `field`.
    #[must_use]
    pub fn cell(&self, field: &str) -> String {
        let num = |v: Option<f64>| v.map(|x| x.to_string()).unwrap_or_default();
        match field {
            "indicator" => self.indicator.clone(),
            "geo" => self.geo.clone(),
            "geo_name" => self.geo_name.clone().unwrap_or_default(),
            "geo_level" => self.geo_level.map(|l| l.to_string()).unwrap_or_default(),
            "period" => self.period.clone(),
            "dims" => dims_text(&self.dims),
            "value" => num(self.value),
            "unit" => self.unit.clone().unwrap_or_default(),
            "unit_mult" => self.unit_mult.to_string(),
            "lo" => num(self.lo),
            "hi" => num(self.hi),
            "basis" => self.basis.clone(),
            "status" => self.status.clone(),
            "obs_id" => self.obs_id.map(|o| o.to_string()).unwrap_or_default(),
            _ => String::new(),
        }
    }
}

/// Canonical dims text (`age_group=0-14;sex=total`).
#[must_use]
pub fn dims_text(d: &BTreeMap<String, String>) -> String {
    d.iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(";")
}

/// `k=v;k=v` → map.
#[must_use]
pub fn dims_map(text: &str) -> BTreeMap<String, String> {
    text.split(';')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

/// RFC 4180 CSV (CRLF, a header row, quoted where needed) of `rows` with
/// the columns `fields`; an empty cell is a null.
#[must_use]
pub fn to_csv(rows: &[DataRow], fields: &[&str]) -> String {
    let cols: Vec<&str> = FIELDS
        .iter()
        .copied()
        .filter(|f| fields.contains(f))
        .collect();
    let mut out = cols.join(",");
    out.push_str("\r\n");
    for r in rows {
        let line: Vec<String> = cols.iter().map(|c| csv_field(&r.cell(c))).collect();
        out.push_str(&line.join(","));
        out.push_str("\r\n");
    }
    out
}

/// `fields=`: a comma list of [`FIELDS`]; empty = all.
pub fn parse_fields(raw: Option<&str>) -> CoreResult<Vec<&'static str>> {
    let given: Vec<&str> = raw
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if given.is_empty() {
        return Ok(FIELDS.to_vec());
    }
    let mut out = Vec::new();
    for g in given {
        let Some(f) = FIELDS.iter().find(|f| **f == g) else {
            return Err(CoreError::coded(
                ProblemCode::InvalidParameter,
                format!("`fields`: \"{g}\" is not a column."),
            )
            .with_item(ProblemItem::new("fields", "not a column").suggest(g, FIELDS)));
        };
        if !out.contains(f) {
            out.push(*f);
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortField {
    Indicator,
    Geo,
    Period,
    Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortKey {
    pub field: SortField,
    pub desc: bool,
}

/// `sort=`: a comma list of [`SORT_KEYS`], `-` for descending; default
/// `indicator,geo,period`.
pub fn parse_sort(raw: Option<&str>) -> CoreResult<Vec<SortKey>> {
    let mut out: Vec<SortKey> = Vec::new();
    for t in raw
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let (desc, name) = match t.strip_prefix('-') {
            Some(n) => (true, n),
            None => (false, t.strip_prefix('+').unwrap_or(t)),
        };
        let field = match name {
            "indicator" => SortField::Indicator,
            "geo" => SortField::Geo,
            "period" => SortField::Period,
            "value" => SortField::Value,
            _ => {
                return Err(CoreError::coded(
                    ProblemCode::InvalidParameter,
                    format!("`sort`: \"{name}\" is not a sort key."),
                )
                .with_item(ProblemItem::new("sort", "not a sort key").suggest(name, SORT_KEYS)));
            }
        };
        if out.iter().any(|k| k.field == field) {
            return Err(CoreError::coded(
                ProblemCode::InvalidParameter,
                format!("`sort`: \"{name}\" is given twice."),
            )
            .with_item(ProblemItem::new("sort", "a key is given twice")));
        }
        out.push(SortKey { field, desc });
    }
    if out.is_empty() {
        out = [SortField::Indicator, SortField::Geo, SortField::Period]
            .into_iter()
            .map(|field| SortKey { field, desc: false })
            .collect();
    }
    Ok(out)
}

/// What to read.
#[derive(Debug, Clone, Default)]
pub struct DataQuery {
    /// Every indicator of this dataset (instead of `indicators`).
    pub dataset: Option<String>,
    pub indicators: Vec<String>,
    /// Geography codes (instead of `level`); neither = every geography.
    pub geos: Vec<String>,
    pub level: Option<i16>,
    /// With `level`: only units below this p-code.
    pub parent: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    /// `key:code,…` (or canonical `key=code;…`).
    pub dims: Option<String>,
    pub sort: Vec<SortKey>,
    /// `en` | `si` | `ta` for `geo_name`.
    pub lang: Option<String>,
    /// Geography limit ([`MAX_DATA_GEOS`] for GET, [`MAX_QUERY_GEOS`] for POST).
    pub max_geos: usize,
}

/// The key of the last row of a page (the next page starts after it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataPos {
    i: String,
    g: String,
    t: NaiveDate,
    /// value is null
    n: bool,
    /// value bits (exact round trip)
    v: u64,
    d: i32,
    o: i64,
    /// The total counted on the first page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    total: Option<u64>,
}

/// One page.
#[derive(Debug, Clone)]
pub struct DataPage {
    pub rows: Vec<DataRow>,
    /// Matching rows across all pages, when counted (≤ [`MAX_COUNT`]).
    pub total: Option<u64>,
    /// Where the next page starts; `None` on the last page.
    pub next: Option<DataPos>,
    /// Datasets read (for `meta`), sorted.
    pub datasets: Vec<String>,
}

fn limit_exceeded(param: &str, what: &str, max: usize) -> CoreError {
    CoreError::coded(
        ProblemCode::LimitExceeded,
        format!("At most {max} {what} per request; for more, use the bulk downloads (/dl/datasets/<id>/latest/)."),
    )
    .with_item(
        ProblemItem::new(param, format!("at most {max} {what}"))
            .extra("maximum", serde_json::json!(max))
            .extra("bulk", serde_json::json!("/dl/datasets/{id}/latest/data.parquet")),
    )
}

/// One indicator as read.
#[derive(Debug, Clone)]
struct Plan {
    /// Requested id (the row's `indicator`).
    shown: String,
    /// The indicator whose rows are read (`shown`, or its roll-up at `level`).
    key: i32,
    dataset: String,
    dataset_key: i32,
    seq: i32,
    unit: Option<String>,
    unit_mult: i16,
    /// Allowed dims keys; `None` = every combination.
    dims: Option<Vec<i32>>,
}

/// `(indicator, dimension) → total code` from the codelists (`is_total`).
pub async fn total_codes(
    pool: &PgPool,
    indicators: &[String],
) -> CoreResult<HashMap<(String, String), String>> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT i.id, d->>'id', c.code
         FROM catalog.indicators i
         CROSS JOIN LATERAL jsonb_array_elements(i.dim_defs) d
         JOIN catalog.codes c ON c.codelist_id = d->>'codelist' AND c.is_total
         WHERE i.id = ANY($1)",
    )
    .bind(indicators)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(i, d, c)| ((i, d), c)).collect())
}

/// Parses `dims` and checks every key is a dimension of some indicator.
pub fn parse_dims(cat: &Catalog, raw: Option<&str>, inds: &[&IndicatorInfo]) -> CoreResult<Dims> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Dims::new());
    };
    let d = Dims::parse(raw).map_err(|e| {
        CoreError::coded(ProblemCode::InvalidParameter, format!("`dims`: {e}."))
            .with_item(ProblemItem::new("dims", e.to_string()))
    })?;
    let d = cat.dims.canonicalise(&d);
    let mut known: Vec<&str> = inds
        .iter()
        .flat_map(|i| i.dims.iter().map(String::as_str))
        .collect();
    known.sort_unstable();
    known.dedup();
    for (k, _) in d.iter() {
        if !known.contains(&k) {
            return Err(CoreError::coded(
                ProblemCode::InvalidParameter,
                format!(
                    "`dims`: \"{k}\" is not a dimension of the requested indicators (they have: {}).",
                    if known.is_empty() {
                        "none".to_owned()
                    } else {
                        known.join(", ")
                    }
                ),
            )
            .with_item(ProblemItem::new("dims", "not a dimension").suggest(k, known.clone())));
        }
    }
    Ok(d)
}

/// The allowed dims keys of `ind` for the selection `sel` (see the module
/// docs); `None` = every combination.
async fn allowed_dims(
    pool: &PgPool,
    cat: &Catalog,
    ind: &IndicatorInfo,
    sel: &Dims,
    totals: &HashMap<(String, String), String>,
) -> CoreResult<Option<Vec<i32>>> {
    let mine: Vec<(&str, &str)> = sel
        .iter()
        .filter(|(k, _)| ind.dims.iter().any(|d| d == k))
        .collect();
    if mine.is_empty() {
        return Ok(None);
    }
    let mut want: Vec<String> = mine.iter().map(|(k, v)| format!("{k}={v}")).collect();
    for d in &ind.dims {
        if mine.iter().any(|(k, _)| k == d) {
            continue;
        }
        if let Some(t) = totals
            .get(&(ind.id.clone(), d.clone()))
            .and_then(|t| cat.dims.canonical_code(d, t))
        {
            want.push(format!("{d}={t}"));
        }
    }
    let keys: Vec<i32> = sqlx::query_scalar(
        "SELECT key FROM catalog.dim_sets WHERE string_to_array(dims, ';') @> $1::text[]",
    )
    .bind(&want)
    .fetch_all(pool)
    .await?;
    Ok(Some(keys))
}

/// Resolves the request to the indicators to read, under `v`.
async fn plan(pool: &PgPool, cat: &Catalog, q: &DataQuery, v: &Versions) -> CoreResult<Vec<Plan>> {
    let release = || v.release.clone().unwrap_or_else(|| "current".to_owned());
    let ids: Vec<String> = match (&q.dataset, q.indicators.is_empty()) {
        (Some(_), false) => {
            return Err(CoreError::coded(
                ProblemCode::InvalidQuery,
                "Give `dataset` or `indicators`, not both.",
            ));
        }
        (None, true) => {
            return Err(CoreError::coded(
                ProblemCode::MissingParameter,
                "`indicators` (comma-separated indicator ids) or `dataset` is required.",
            )
            .with_item(ProblemItem::new("indicators", "give indicators or dataset")));
        }
        (Some(ds), true) => {
            cat.check_dataset(ds)?;
            let d = cat.datasets.get(ds).ok_or_else(|| {
                CoreError::coded(
                    ProblemCode::UnknownDataset,
                    format!("No dataset \"{ds}\"; see /v2/datasets."),
                )
            })?;
            if d.indicator_ids.is_empty() {
                return Err(CoreError::coded(
                    ProblemCode::InvalidQuery,
                    format!(
                        "Dataset \"{ds}\" has no indicators (it is a {} dataset).",
                        d.kind
                    ),
                ));
            }
            if v.get(ds).is_none() {
                return Err(CoreError::not_found(format!(
                    "dataset \"{ds}\" has no data in release {}",
                    release()
                )));
            }
            d.indicator_ids.clone()
        }
        (None, false) => {
            let mut ids: Vec<String> = Vec::new();
            for i in &q.indicators {
                if !ids.contains(i) {
                    ids.push(i.clone());
                }
            }
            if ids.len() > MAX_DATA_INDICATORS {
                return Err(limit_exceeded(
                    "indicators",
                    "indicators",
                    MAX_DATA_INDICATORS,
                ));
            }
            ids
        }
    };
    let mut inds: Vec<&IndicatorInfo> = Vec::with_capacity(ids.len());
    for id in &ids {
        cat.check_indicator(id)?;
        let i = cat.indicators.get(id).ok_or_else(|| {
            CoreError::coded(
                ProblemCode::UnknownIndicator,
                format!("No indicator \"{id}\"; see /v2/indicators."),
            )
            .with_item(ProblemItem::new("indicators", format!("unknown: {id}")))
        })?;
        inds.push(i);
    }
    let sel = parse_dims(cat, q.dims.as_deref(), &inds)?;
    let totals = if sel.is_empty() {
        HashMap::new()
    } else {
        total_codes(pool, &ids).await?
    };
    let mut out = Vec::with_capacity(inds.len());
    for shown in inds {
        let src = match q.level {
            Some(level) => {
                crate::frame::source_at_level(pool, cat, shown, level, |d| v.seq_of(d)).await?
            }
            None => shown,
        };
        let Some(ver) = v.get(&src.dataset_id) else {
            if q.dataset.is_some() {
                continue;
            }
            return Err(CoreError::not_found(format!(
                "indicator \"{}\" has no data in release {}",
                shown.id,
                release()
            )));
        };
        let dataset_key = cat.datasets.get(&src.dataset_id).map_or(0, |d| d.key);
        out.push(Plan {
            shown: shown.id.clone(),
            key: src.key,
            dataset: src.dataset_id.clone(),
            dataset_key,
            seq: ver.seq,
            unit: shown.unit.clone(),
            unit_mult: shown.unit_mult,
            dims: allowed_dims(pool, cat, src, &sel, &totals).await?,
        });
    }
    Ok(out)
}

/// The geography filter: unit keys, or (level, parent key).
struct GeoFilter {
    keys: Option<Vec<i32>>,
    level: Option<i16>,
    parent: Option<i32>,
}

async fn geo_filter(pool: &PgPool, cat: &Catalog, q: &DataQuery) -> CoreResult<GeoFilter> {
    let profile = cat.profile()?;
    match (q.geos.is_empty(), q.level) {
        (false, Some(_)) => Err(CoreError::coded(
            ProblemCode::InvalidQuery,
            "Give `geo` or `level`, not both.",
        )),
        // neither: every geography (the whole indicator, paged)
        (true, None) => {
            if q.parent.as_deref().is_some_and(|p| !p.trim().is_empty()) {
                return Err(CoreError::coded(
                    ProblemCode::InvalidQuery,
                    "`parent` needs `level` (the level of the units below it).",
                )
                .with_item(ProblemItem::new("parent", "give level too")));
            }
            Ok(GeoFilter {
                keys: None,
                level: None,
                parent: None,
            })
        }
        (false, None) => {
            let mut codes: Vec<String> = Vec::new();
            for g in &q.geos {
                let c = profile
                    .admin
                    .parse_geo(g)
                    .map_err(|e| {
                        CoreError::coded(ProblemCode::InvalidParameter, format!("`geo`: {e}."))
                            .with_item(ProblemItem::new("geo", e.to_string()))
                    })?
                    .to_code();
                if !codes.contains(&c) {
                    codes.push(c);
                }
            }
            let max = if q.max_geos == 0 {
                MAX_DATA_GEOS
            } else {
                q.max_geos
            };
            if codes.len() > max {
                return Err(limit_exceeded("geo", "geographies", max));
            }
            let found: Vec<(i32, String)> =
                sqlx::query_as("SELECT key, code FROM geo.units WHERE code = ANY($1)")
                    .bind(&codes)
                    .fetch_all(pool)
                    .await?;
            let missing: Vec<&String> = codes
                .iter()
                .filter(|c| !found.iter().any(|f| &f.1 == *c))
                .collect();
            if !missing.is_empty() {
                let list: Vec<&str> = missing.iter().map(|s| s.as_str()).collect();
                return Err(CoreError::coded(
                    ProblemCode::UnknownArea,
                    format!("No unit {}.", list.join(", ")),
                )
                .with_item(ProblemItem::new(
                    "geo",
                    format!("unknown: {}", list.join(", ")),
                )));
            }
            Ok(GeoFilter {
                keys: Some(found.into_iter().map(|f| f.0).collect()),
                level: None,
                parent: None,
            })
        }
        (true, Some(level)) => {
            let max = i16::from(profile.admin.max_level());
            if !(0..=max).contains(&level) {
                return Err(CoreError::coded(
                    ProblemCode::InvalidParameter,
                    format!("`level={level}`: expected 0–{max}."),
                )
                .with_item(ProblemItem::new("level", format!("expected 0–{max}"))));
            }
            let parent = match q.parent.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                None => None,
                Some(p) => {
                    let pc = profile.admin.parse(p).map_err(|e| {
                        CoreError::coded(ProblemCode::InvalidParameter, format!("`parent`: {e}."))
                            .with_item(ProblemItem::new("parent", e.to_string()))
                    })?;
                    if i16::from(pc.level()) >= level {
                        return Err(CoreError::coded(
                            ProblemCode::InvalidQuery,
                            format!(
                                "`parent` {pc} (level {}) must be above `level` {level}.",
                                pc.level()
                            ),
                        ));
                    }
                    let k: Option<i32> =
                        sqlx::query_scalar("SELECT key FROM geo.units WHERE code = $1")
                            .bind(pc.as_str())
                            .fetch_optional(pool)
                            .await?;
                    Some(k.ok_or_else(|| {
                        CoreError::coded(ProblemCode::UnknownArea, format!("No unit {pc}."))
                    })?)
                }
            };
            Ok(GeoFilter {
                keys: None,
                level: Some(level),
                parent,
            })
        }
    }
}

/// A period bound of `from` / `to`.
fn bound(cat: &Catalog, name: &str, v: Option<&String>) -> CoreResult<Option<NaiveDate>> {
    let cal = &cat.profile()?.calendars;
    v.map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| {
            Period::infer(s, cal).map(|p| p.start).map_err(|e| {
                CoreError::coded(ProblemCode::InvalidParameter, format!("`{name}`: {e}."))
                    .with_item(ProblemItem::new(name, e.to_string()))
            })
        })
        .transpose()
}

#[derive(FromRow)]
struct RawRow {
    ind: String,
    obs_id: i64,
    code: String,
    name_en: String,
    name_si: Option<String>,
    name_ta: Option<String>,
    level: i16,
    dims_key: i32,
    freq: i8,
    time_start: NaiveDate,
    value: Option<f64>,
    lo: Option<f64>,
    hi: Option<f64>,
    basis: i16,
    status: i16,
}

/// A bound keyset value.
enum Arg {
    Text(String),
    Date(NaiveDate),
    Bool(bool),
    F64(f64),
    I32(i32),
    I64(i64),
}

const FROM_SQL: &str = "
FROM unnest($1::int4[], $2::int4[], $3::int4[], $4::text[], $5::int2[], $6::bool[])
       AS s(dk, ik, seq, ind, ord, dfilter)
CROSS JOIN LATERAL (
  SELECT o.* FROM data.observations o
  WHERE o.dataset_key = s.dk AND o.indicator_key = s.ik AND o.vfrom <= s.seq AND o.vto >= s.seq
    AND ($9::int4[] IS NULL OR o.geo_key = ANY($9))
    AND ($10::int2 IS NULL OR o.geo_level = $10)
    AND ($12::date IS NULL OR o.time_start >= $12)
    AND ($13::date IS NULL OR o.time_start <= $13)
    AND (NOT s.dfilter OR o.dims_key IN
         (SELECT a.k FROM unnest($7::int2[], $8::int4[]) AS a(ord, k) WHERE a.ord = s.ord))
) o
JOIN geo.units u ON u.key = o.geo_key
WHERE ($11::int4 IS NULL OR u.anc_keys @> ARRAY[$11::int4])";

/// The ordering terms: (SQL expression, descending, cursor value).
fn terms(sort: &[SortKey], pos: Option<&DataPos>) -> Vec<(&'static str, bool, Option<Arg>)> {
    let mut t: Vec<(&'static str, bool, Option<Arg>)> = Vec::new();
    for k in sort {
        match k.field {
            SortField::Indicator => t.push((
                "s.ind COLLATE \"C\"",
                k.desc,
                pos.map(|p| Arg::Text(p.i.clone())),
            )),
            SortField::Geo => t.push((
                "u.code COLLATE \"C\"",
                k.desc,
                pos.map(|p| Arg::Text(p.g.clone())),
            )),
            SortField::Period => t.push(("o.time_start", k.desc, pos.map(|p| Arg::Date(p.t)))),
            SortField::Value => {
                // nulls last in both directions
                t.push(("(o.value IS NULL)", false, pos.map(|p| Arg::Bool(p.n))));
                t.push((
                    "coalesce(o.value, 0::float8)",
                    k.desc,
                    pos.map(|p| Arg::F64(f64::from_bits(p.v))),
                ));
            }
        }
    }
    t.push(("o.dims_key", false, pos.map(|p| Arg::I32(p.d))));
    t.push(("o.obs_id", false, pos.map(|p| Arg::I64(p.o))));
    t
}

/// Reads one page: rows after `after` (exclusive), at most `limit`; counts
/// the total on the first page when `count`.
#[allow(clippy::too_many_lines)]
pub async fn data_page(
    pool: &PgPool,
    cat: &Catalog,
    q: &DataQuery,
    v: &Versions,
    after: Option<&DataPos>,
    limit: u32,
    count: bool,
) -> CoreResult<DataPage> {
    let geo = geo_filter(pool, cat, q).await?;
    let from = bound(cat, "from", q.from.as_ref())?;
    let to = bound(cat, "to", q.to.as_ref())?;
    let sort = if q.sort.is_empty() {
        parse_sort(None)?
    } else {
        q.sort.clone()
    };
    let plans = plan(pool, cat, q, v).await?;
    let mut datasets: Vec<String> = plans.iter().map(|p| p.dataset.clone()).collect();
    datasets.sort();
    datasets.dedup();
    let empty = DataPage {
        rows: Vec::new(),
        total: Some(0),
        next: None,
        datasets: datasets.clone(),
    };
    let plans: Vec<&Plan> = plans
        .iter()
        .filter(|p| p.dims.as_ref().is_none_or(|d| !d.is_empty()))
        .collect();
    if plans.is_empty() {
        return Ok(empty);
    }
    // the parallel arrays
    let dk: Vec<i32> = plans.iter().map(|p| p.dataset_key).collect();
    let ik: Vec<i32> = plans.iter().map(|p| p.key).collect();
    let seq: Vec<i32> = plans.iter().map(|p| p.seq).collect();
    let ind: Vec<String> = plans.iter().map(|p| p.shown.clone()).collect();
    let ord: Vec<i16> = (0..plans.len())
        .map(|i| i16::try_from(i).unwrap_or(i16::MAX))
        .collect();
    let dfilter: Vec<bool> = plans.iter().map(|p| p.dims.is_some()).collect();
    let (mut a_ord, mut a_key): (Vec<i16>, Vec<i32>) = (Vec::new(), Vec::new());
    for (o, p) in ord.iter().zip(&plans) {
        for k in p.dims.iter().flatten() {
            a_ord.push(*o);
            a_key.push(*k);
        }
    }

    let total = match after {
        Some(p) => p.total,
        None if count => {
            let sql = format!("SELECT count(*) FROM (SELECT 1 {FROM_SQL} LIMIT $14) t");
            let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
                .bind(&dk)
                .bind(&ik)
                .bind(&seq)
                .bind(&ind)
                .bind(&ord)
                .bind(&dfilter)
                .bind(&a_ord)
                .bind(&a_key)
                .bind(geo.keys.as_ref())
                .bind(geo.level)
                .bind(geo.parent)
                .bind(from)
                .bind(to)
                .bind(MAX_COUNT + 1)
                .fetch_one(pool)
                .await?;
            u64::try_from(n).ok().filter(|n| *n <= MAX_COUNT as u64)
        }
        None => None,
    };

    let t = terms(&sort, after);
    let mut sql = format!(
        "SELECT s.ind, o.obs_id, u.code, u.name_en, u.name_si, u.name_ta, u.level, o.dims_key,
                o.freq, o.time_start, o.value, o.lo, o.hi, o.basis, o.status {FROM_SQL}"
    );
    let mut args: Vec<Arg> = Vec::new();
    if after.is_some() {
        // (k1 > v1) OR (k1 = v1 AND k2 > v2) OR …  (`<` for descending keys)
        let first = 15;
        let mut ors: Vec<String> = Vec::new();
        for i in 0..t.len() {
            let mut ands: Vec<String> = (0..i)
                .map(|j| format!("{} = ${}", t[j].0, first + j))
                .collect();
            ands.push(format!(
                "{} {} ${}",
                t[i].0,
                if t[i].1 { "<" } else { ">" },
                first + i
            ));
            ors.push(format!("({})", ands.join(" AND ")));
        }
        sql.push_str(&format!("\n  AND ({})", ors.join(" OR ")));
    }
    for (_, _, a) in t.iter() {
        if let Some(a) = a {
            args.push(match a {
                Arg::Text(s) => Arg::Text(s.clone()),
                Arg::Date(d) => Arg::Date(*d),
                Arg::Bool(b) => Arg::Bool(*b),
                Arg::F64(f) => Arg::F64(*f),
                Arg::I32(i) => Arg::I32(*i),
                Arg::I64(i) => Arg::I64(*i),
            });
        }
    }
    let order: Vec<String> = t
        .iter()
        .map(|(e, desc, _)| format!("{e} {}", if *desc { "DESC" } else { "ASC" }))
        .collect();
    sql.push_str(&format!("\nORDER BY {}\nLIMIT $14", order.join(", ")));
    let mut qx = sqlx::query_as::<_, RawRow>(sqlx::AssertSqlSafe(sql))
        .bind(&dk)
        .bind(&ik)
        .bind(&seq)
        .bind(&ind)
        .bind(&ord)
        .bind(&dfilter)
        .bind(&a_ord)
        .bind(&a_key)
        .bind(geo.keys.as_ref())
        .bind(geo.level)
        .bind(geo.parent)
        .bind(from)
        .bind(to)
        .bind(i64::from(limit) + 1);
    for a in args {
        qx = match a {
            Arg::Text(s) => qx.bind(s),
            Arg::Date(d) => qx.bind(d),
            Arg::Bool(b) => qx.bind(b),
            Arg::F64(f) => qx.bind(f),
            Arg::I32(i) => qx.bind(i),
            Arg::I64(i) => qx.bind(i),
        };
    }
    let mut raw: Vec<RawRow> = qx.fetch_all(pool).await?;
    let more = raw.len() > limit as usize;
    raw.truncate(limit as usize);
    let next = if more {
        raw.last().map(|r| DataPos {
            i: r.ind.clone(),
            g: r.code.clone(),
            t: r.time_start,
            n: r.value.is_none(),
            v: r.value.unwrap_or(0.0).to_bits(),
            d: r.dims_key,
            o: r.obs_id,
            total,
        })
    } else {
        None
    };
    let cal = &cat.profile()?.calendars;
    let by_id: HashMap<&str, &&Plan> = plans.iter().map(|p| (p.shown.as_str(), p)).collect();
    let lang = q.lang.as_deref().unwrap_or("en");
    let mut rows = Vec::with_capacity(raw.len());
    for r in raw {
        let p = by_id.get(r.ind.as_str());
        let freq = Freq::from_db(r.freq)
            .ok_or_else(|| CoreError::bad_request(format!("unknown frequency code {}", r.freq)))?;
        let name = match lang {
            "si" => r.name_si.clone(),
            "ta" => r.name_ta.clone(),
            _ => None,
        }
        .unwrap_or(r.name_en);
        rows.push(DataRow {
            period: Period {
                freq,
                start: r.time_start,
            }
            .render(cal),
            dims: dims_map(cat.dims.text(r.dims_key).unwrap_or_default()),
            unit: p.and_then(|p| p.unit.clone()),
            unit_mult: p.map_or(0, |p| p.unit_mult),
            indicator: r.ind,
            geo: r.code,
            geo_name: Some(name),
            geo_level: Some(r.level),
            value: round_opt(r.value),
            lo: round_opt(r.lo),
            hi: round_opt(r.hi),
            basis: Basis::from_code(r.basis)
                .unwrap_or(Basis::Reported)
                .as_str()
                .to_owned(),
            status: Status::from_code(r.status)
                .unwrap_or(Status::Normal)
                .as_str()
                .to_owned(),
            obs_id: Some(r.obs_id),
        });
    }
    Ok(DataPage {
        rows,
        total,
        next,
        datasets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> DataRow {
        DataRow {
            indicator: "census24.pop_total".into(),
            geo: "LK11".into(),
            geo_name: Some("Colombo, \"the\" city".into()),
            geo_level: Some(2),
            period: "2024".into(),
            dims: dims_map("age_group=0-14;sex=total"),
            value: round_opt(Some(76.335_988_888_888_86)),
            unit: Some("{person}".into()),
            unit_mult: 0,
            lo: None,
            hi: None,
            basis: "reported".into(),
            status: "normal".into(),
            obs_id: Some(7),
        }
    }

    #[test]
    fn csv_is_rfc_4180() {
        let csv = to_csv(&[row()], &FIELDS);
        let mut lines = csv.split("\r\n");
        assert_eq!(lines.next(), Some(FIELDS.join(",").as_str()));
        assert_eq!(
            lines.next(),
            Some(
                "census24.pop_total,LK11,\"Colombo, \"\"the\"\" city\",2,2024,age_group=0-14;sex=total,76.335989,{person},0,,,reported,normal,7"
            )
        );
        assert_eq!(lines.next(), Some(""));
        let few = to_csv(&[row()], &["value", "geo"]);
        assert_eq!(few, "geo,value\r\nLK11,76.335989\r\n");
    }

    #[test]
    fn projection_keeps_nulls() {
        let v = row().project(&["lo", "geo", "value"]);
        let mut keys: Vec<&String> = v
            .as_object()
            .map(|o| o.keys().collect())
            .unwrap_or_default();
        keys.sort();
        assert_eq!(keys, ["geo", "lo", "value"]);
        assert!(v["lo"].is_null());
        assert_eq!(v["value"], 76.335_989);
    }

    #[test]
    fn fields_and_sort_are_validated() {
        assert_eq!(parse_fields(None).map(|f| f.len()).ok(), Some(FIELDS.len()));
        assert_eq!(
            parse_fields(Some("geo, value,geo")).ok(),
            Some(vec!["geo", "value"])
        );
        assert!(parse_fields(Some("valeu")).is_err());
        let s = parse_sort(Some("-value,geo")).unwrap_or_default();
        assert_eq!(
            s,
            vec![
                SortKey {
                    field: SortField::Value,
                    desc: true
                },
                SortKey {
                    field: SortField::Geo,
                    desc: false
                }
            ]
        );
        assert_eq!(parse_sort(None).map(|s| s.len()).ok(), Some(3));
        assert!(parse_sort(Some("geo,-geo")).is_err());
        match parse_sort(Some("perod")) {
            Err(CoreError::Coded(c)) => {
                assert_eq!(c.code, ProblemCode::InvalidParameter);
                assert_eq!(c.errors[0].did_you_mean.as_deref(), Some("period"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn keyset_terms_follow_the_sort() {
        let s = parse_sort(Some("-value")).unwrap_or_default();
        let t = terms(&s, None);
        let exprs: Vec<(&str, bool)> = t.iter().map(|(e, d, _)| (*e, *d)).collect();
        assert_eq!(
            exprs,
            vec![
                ("(o.value IS NULL)", false),
                ("coalesce(o.value, 0::float8)", true),
                ("o.dims_key", false),
                ("o.obs_id", false)
            ]
        );
        let pos: DataPos = serde_json::from_value(serde_json::json!({
            "i": "a", "g": "LK1", "t": "2024-01-01", "n": false, "v": 4_611_686_018_427_387_904_u64, "d": 3, "o": 9
        }))
        .expect("pos");
        assert_eq!(f64::from_bits(pos.v), 2.0);
        assert!(terms(&s, Some(&pos)).iter().all(|t| t.2.is_some()));
    }
}
