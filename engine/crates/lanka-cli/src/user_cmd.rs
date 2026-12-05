//! The user commands (06 §5): `lookup`, `reverse`, `area`, `series`,
//! `search`, `dataset`, `prov`. Each one runs in one of two modes:
//!
//! - **API** (`--api <url>`; else `LANKA_API`; else the public site): the
//!   REST API through [`crate::api_client`], no database needed;
//! - **database**: when `DATABASE_URL` (or `--database-url`) is set and
//!   `--api` is not given, the query core reads Postgres directly, as the
//!   server does.
//!
//! Both modes produce the same `data` shape (the query core's structs), so
//! [`crate::render`] prints the same text from either. `--json` prints the
//! document: `{data, meta, links}` from the API, `{data, meta}` from the
//! database.

use anyhow::Result;
use clap::Args;
use lanka_core::catalogue::{self, DatasetFilter};
use lanka_core::db::{self, PoolRole};
use lanka_core::features::FeatureQuery;
use lanka_core::places::PlaceQuery;
use lanka_core::query::{self, SeriesQuery};
use lanka_core::{Catalog, CoreError};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::Global;
use crate::api_client::{ApiClient, DEFAULT_API, Doc, Problem, seg};
use crate::render;

/// The postal-code features dataset (GeoNames).
pub const POSTAL_DATASET: &str = "geonames-postal-codes";

/// `--api`: where the user commands read from.
#[derive(Args, Debug, Clone, Default)]
pub struct Remote {
    /// Read from the REST API at this base URL instead of the database.
    /// Default without `DATABASE_URL`: `$LANKA_API`, else the public site.
    #[arg(long, value_name = "URL")]
    pub api: Option<String>,
}

/// Where a command reads from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Api(String),
    Db(String),
}

/// `--api` wins; then a configured database; then `LANKA_API`; then the
/// public deployment.
#[must_use]
pub fn resolve_mode(api_flag: Option<&str>, env_api: Option<&str>, db_url: Option<&str>) -> Mode {
    fn nonempty(s: Option<&str>) -> Option<&str> {
        s.map(str::trim).filter(|s| !s.is_empty())
    }
    if let Some(a) = nonempty(api_flag) {
        return Mode::Api(a.to_owned());
    }
    if let Some(d) = nonempty(db_url) {
        return Mode::Db(d.to_owned());
    }
    Mode::Api(nonempty(env_api).unwrap_or(DEFAULT_API).to_owned())
}

/// `DATABASE_URL` set (non-empty) or `--database-url` on the command line:
/// the global's default URL alone does not select the database mode.
fn database_configured() -> bool {
    std::env::var_os("DATABASE_URL").is_some_and(|v| !v.is_empty())
        || std::env::args_os().any(|a| a.to_string_lossy().starts_with("--database-url"))
}

pub fn mode(g: &Global, r: &Remote) -> Mode {
    let env_api = std::env::var("LANKA_API").ok();
    let db = database_configured().then_some(g.database_url.as_str());
    resolve_mode(r.api.as_deref(), env_api.as_deref(), db)
}

/// The database side: pool + catalogue snapshot.
pub struct DbSide {
    pub pool: PgPool,
    pub cat: Catalog,
}

impl DbSide {
    pub async fn connect(url: &str) -> Result<Self> {
        let pool = db::connect(url, PoolRole::Api).await.map_err(|e| {
            anyhow::anyhow!("connecting to the database in DATABASE_URL: {e} (or pass --api to use the REST API)")
        })?;
        let cat = Catalog::load(&pool).await?;
        Ok(Self { pool, cat })
    }

    /// The response meta for the datasets touched (as the server builds it).
    fn meta<'a>(&self, datasets: impl IntoIterator<Item = &'a str>) -> Value {
        serde_json::to_value(self.cat.meta_for(datasets, Vec::new())).unwrap_or(Value::Null)
    }

    fn doc<T: Serialize>(&self, data: &T, meta: Value) -> Result<Doc> {
        Ok(Doc {
            data: serde_json::to_value(data)?,
            meta,
            links: Value::Null,
        })
    }
}

pub enum Backend {
    Api(ApiClient),
    Db(Box<DbSide>),
}

impl Backend {
    pub async fn open(g: &Global, r: &Remote) -> Result<Self> {
        Ok(match mode(g, r) {
            Mode::Api(url) => Self::Api(ApiClient::new(&url)?),
            Mode::Db(url) => Self::Db(Box::new(DbSide::connect(&url).await?)),
        })
    }
}

/// A query-core error as the problem the REST API would return.
#[must_use]
pub fn core_problem(e: CoreError) -> Problem {
    match e {
        CoreError::NotFound(m) => Problem::new("not_found", m),
        CoreError::NotInCoverage => Problem::new(
            "not_in_coverage",
            "there is no data for this request (outside the country or the coverage)",
        ),
        CoreError::BadRequest(m) => Problem::new("invalid_parameter", m),
        CoreError::Invalid { message, .. } => Problem::new("invalid_parameter", message),
        CoreError::Coded(c) => Problem::new(c.code.as_str(), c.detail),
        CoreError::Db(e) => Problem::new("internal_error", e.to_string()),
    }
}

fn emit(doc: &Doc, json: bool, text: impl FnOnce(&Doc) -> String) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(&doc.to_json())?);
    } else {
        print!("{}", text(doc));
    }
    Ok(())
}

// ───────────────────────────── lookup ──────────────────────────────────────

/// What a lookup query is.
#[derive(Debug, Clone, PartialEq)]
pub enum Query {
    Coordinates {
        lat: f64,
        lon: f64,
    },
    /// Exactly five digits.
    Postal(String),
    /// `LK` followed by digits (upper-cased).
    Pcode(String),
    Name(String),
}

/// One number of a coordinate pair: `-?d{1,3}(.d+)?`, with an optional
/// hemisphere letter (`N S E W`) that sets the sign.
fn coord_number(tok: &str) -> Option<(f64, Option<char>)> {
    let (digits, hemi) = match tok.chars().last() {
        Some(c) if "NSEWnsew".contains(c) => (&tok[..tok.len() - 1], Some(c.to_ascii_uppercase())),
        _ => (tok, None),
    };
    let digits = digits.trim_end();
    let body = digits.strip_prefix('-').unwrap_or(digits);
    let (int, frac) = body.split_once('.').unwrap_or((body, ""));
    let ok_int = (1..=3).contains(&int.len()) && int.bytes().all(|b| b.is_ascii_digit());
    let ok_frac = body.contains('.') != frac.is_empty() && frac.bytes().all(|b| b.is_ascii_digit());
    if !(ok_int && ok_frac) {
        return None;
    }
    let mut x: f64 = digits.parse().ok()?;
    match hemi {
        Some('S' | 'W') => x = -x.abs(),
        Some(_) => x = x.abs(),
        None => {}
    }
    Some((x, hemi))
}

/// `"6.9271,79.8612"`, `"6.9271 79.8612"`, `"6.93° N, 79.84° E"`.
#[must_use]
pub fn parse_coordinates(q: &str) -> Option<(f64, f64)> {
    let cleaned = q.replace('°', " ");
    let mut toks: Vec<String> = Vec::new();
    for t in cleaned.split(|c: char| c == ',' || c.is_whitespace()) {
        if t.is_empty() {
            continue;
        }
        let lone_hemi = t.len() == 1 && "NSEWnsew".contains(t);
        match toks.last_mut() {
            Some(prev) if lone_hemi && !prev.ends_with(|c: char| c.is_ascii_alphabetic()) => {
                prev.push_str(t);
            }
            _ => toks.push(t.to_owned()),
        }
    }
    if toks.len() != 2 || q.matches(',').count() > 1 {
        return None;
    }
    let (lat, h1) = coord_number(&toks[0])?;
    let (lon, h2) = coord_number(&toks[1])?;
    if matches!(h1, Some('E' | 'W')) || matches!(h2, Some('N' | 'S')) {
        return None;
    }
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)).then_some((lat, lon))
}

/// The lookup classifier (v1 semantics): coordinates → reverse, a 5-digit
/// postal code, a p-code, else a name.
#[must_use]
pub fn classify(q: &str) -> Query {
    let q = q.trim();
    if let Some((lat, lon)) = parse_coordinates(q) {
        return Query::Coordinates { lat, lon };
    }
    if q.len() == 5 && q.bytes().all(|b| b.is_ascii_digit()) {
        return Query::Postal(q.to_owned());
    }
    if let (Some(prefix), Some(rest)) = (q.get(..2), q.get(2..))
        && prefix.eq_ignore_ascii_case("LK")
        && rest.bytes().all(|b| b.is_ascii_digit())
    {
        return Query::Pcode(q.to_ascii_uppercase());
    }
    Query::Name(q.to_owned())
}

#[derive(Args, Debug)]
pub struct LookupArgs {
    /// A place name, a 5-digit postal code, a p-code, or "lat,lon"
    /// (a negative latitude after `--`).
    #[arg(required = true, num_args = 1..)]
    pub query: Vec<String>,
    /// Most candidates to print.
    #[arg(long, default_value_t = 8)]
    pub limit: usize,
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub remote: Remote,
}

/// A unit as a lookup result: the unit's members, its ancestors, extras.
fn unit_item(kind: &str, unit: &query::AreaRef, ancestors: &[query::AreaRef]) -> Value {
    let mut v = serde_json::to_value(unit).unwrap_or(Value::Null);
    if let Value::Object(m) = &mut v {
        m.insert("type".into(), kind.into());
        m.insert(
            "ancestors".into(),
            serde_json::to_value(ancestors).unwrap_or(Value::Null),
        );
    }
    v
}

fn reverse_item(r: &query::ReverseResult) -> Value {
    let mut v = unit_item("coordinate", &r.unit, &r.ancestors);
    if let Value::Object(m) = &mut v {
        m.insert("lat".into(), r.lat.into());
        m.insert("lon".into(), r.lon.into());
        m.insert("cell_id".into(), r.cell_id.into());
        m.insert("match".into(), r.match_kind.clone().into());
        m.insert("distance_m".into(), json!(r.distance_m));
    }
    v
}

/// A postal point of the GeoNames dataset.
#[derive(Debug, Clone, PartialEq)]
pub struct PostalPoint {
    pub code: String,
    /// Place name of the point.
    pub place: String,
    pub lat: f64,
    pub lon: f64,
    /// District as printed by GeoNames (`admin2`).
    pub admin2: String,
}

/// Postal points from GeoJSON features (`properties.postal_code`, `rep`).
#[must_use]
pub fn postal_points(features: &[Value]) -> Vec<PostalPoint> {
    features
        .iter()
        .filter_map(|f| {
            let p = f.get("properties")?;
            let code = p.get("postal_code")?.as_str()?.to_owned();
            let rep = p.get("rep")?.as_array()?;
            let (lon, lat) = (rep.first()?.as_f64()?, rep.get(1)?.as_f64()?);
            Some(PostalPoint {
                code,
                place: p
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                lat,
                lon,
                admin2: p
                    .get("admin2")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
            })
        })
        .collect()
}

/// Every feature of the postal dataset, from the database.
pub async fn postal_features_db(dbs: &DbSide) -> Result<Vec<Value>, Problem> {
    let mut out = Vec::new();
    let mut cursor = None;
    loop {
        let page = lanka_core::features::features(
            &dbs.pool,
            &dbs.cat,
            POSTAL_DATASET,
            &FeatureQuery {
                cursor,
                limit: Some(lanka_core::features::MAX_PAGE),
                ..FeatureQuery::default()
            },
        )
        .await
        .map_err(core_problem)?;
        let v = serde_json::to_value(&page.features)
            .map_err(|e| Problem::new("internal_error", e.to_string()))?;
        out.extend(v.as_array().cloned().unwrap_or_default());
        match page.next_cursor {
            Some(c) => cursor = Some(c),
            None => return Ok(out),
        }
    }
}

/// Every feature of the postal dataset, from the API (`data` is a
/// FeatureCollection, or a list of features).
pub async fn postal_features_api(c: &ApiClient) -> Result<Vec<Value>, Problem> {
    let path = format!("/v2/features/{}", seg(POSTAL_DATASET));
    let mut url = c.url(&path, &[("limit", "2000".into())])?;
    let mut out = Vec::new();
    for _ in 0..100 {
        let doc = c.get_url(url.clone()).await?;
        let feats = doc
            .data
            .get("features")
            .or(Some(&doc.data))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        out.extend(feats);
        // Contract 3: links.next; contract 2: payload.next_cursor.
        let next = doc.next().map(str::to_owned).or_else(|| {
            doc.data
                .get("next_cursor")
                .filter(|v| !v.is_null())
                .map(|v| format!("{path}?limit=2000&cursor={}", scalar_text(v)))
        });
        match next {
            Some(n) => {
                url = c
                    .base()
                    .join(&n)
                    .map_err(|e| Problem::new("invalid_response", e.to_string()))?;
            }
            None => return Ok(out),
        }
    }
    Err(Problem::new("invalid_response", "paging does not end"))
}

fn scalar_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

async fn lookup_db(dbs: &DbSide, q: &Query, raw: &str, limit: usize) -> Result<Doc, Problem> {
    let boundary: Vec<&str> = dbs.cat.boundary_dataset().into_iter().collect();
    let lim = i64::try_from(limit.clamp(1, 25)).unwrap_or(8);
    let (kind, results, mut datasets) = match q {
        Query::Coordinates { lat, lon } => {
            let r = query::reverse(&dbs.pool, &dbs.cat, *lat, *lon)
                .await
                .map_err(core_problem)?;
            ("coordinates", vec![reverse_item(&r)], boundary.clone())
        }
        Query::Postal(code) => {
            let feats = postal_features_db(dbs).await?;
            let mut items = Vec::new();
            for p in postal_points(&feats)
                .into_iter()
                .filter(|p| &p.code == code)
            {
                let mut v = match query::reverse(&dbs.pool, &dbs.cat, p.lat, p.lon).await {
                    Ok(r) => unit_item("postal", &r.unit, &r.ancestors),
                    Err(CoreError::NotInCoverage) => json!({"type": "postal"}),
                    Err(e) => return Err(core_problem(e)),
                };
                if let Value::Object(m) = &mut v {
                    m.insert("postal_code".into(), p.code.clone().into());
                    m.insert("place".into(), p.place.clone().into());
                    m.insert("lat".into(), p.lat.into());
                    m.insert("lon".into(), p.lon.into());
                }
                items.push(v);
            }
            if items.is_empty() {
                return Err(Problem::new(
                    "not_found",
                    format!("no postal code {code} in {POSTAL_DATASET}"),
                ));
            }
            let mut ds = boundary.clone();
            ds.push(POSTAL_DATASET);
            ("postal", items, ds)
        }
        Query::Pcode(code) | Query::Name(code) => {
            let hits = lanka_core::places::place_search(
                &dbs.pool,
                &dbs.cat,
                &PlaceQuery {
                    q: code.clone(),
                    limit: Some(lim),
                    ..PlaceQuery::default()
                },
            )
            .await
            .map_err(core_problem)?;
            let is_code = matches!(q, Query::Pcode(_));
            let items: Vec<Value> = hits
                .iter()
                .filter(|h| !is_code || h.match_kind == "code")
                .map(|h| {
                    let mut v = unit_item("area", &h.unit, &h.ancestors);
                    if let Value::Object(m) = &mut v {
                        m.insert("confidence".into(), h.confidence.into());
                        m.insert("match_kind".into(), h.match_kind.clone().into());
                    }
                    v
                })
                .collect();
            if is_code && items.is_empty() {
                return Err(Problem::new("not_found", format!("no admin unit {code}")));
            }
            (if is_code { "pcode" } else { "name" }, items, boundary)
        }
    };
    datasets.dedup();
    Ok(Doc {
        data: json!({"query": raw, "kind": kind, "results": results}),
        meta: dbs.meta(datasets),
        links: Value::Null,
    })
}

pub async fn lookup(g: &Global, a: LookupArgs) -> Result<()> {
    let raw = a.query.join(" ");
    let q = classify(&raw);
    let doc = match Backend::open(g, &a.remote).await? {
        Backend::Api(c) => c.get("/v2/lookup", &[("q", raw.clone())]).await?,
        Backend::Db(dbs) => lookup_db(&dbs, &q, &raw, a.limit).await?,
    };
    emit(&doc, a.json, |d| {
        let mut data = d.data.clone();
        truncate_results(&mut data, a.limit);
        render::lookup(&data)
    })
}

fn truncate_results(v: &mut Value, n: usize) {
    if let Value::Array(a) = v {
        a.truncate(n);
    } else if let Some(Value::Array(a)) = v.get_mut("results") {
        a.truncate(n);
    }
}

// ───────────────────────────── reverse ─────────────────────────────────────

#[derive(Args, Debug)]
#[command(allow_negative_numbers = true)]
pub struct ReverseArgs {
    pub lat: f64,
    pub lon: f64,
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub remote: Remote,
}

pub async fn reverse(g: &Global, a: ReverseArgs) -> Result<()> {
    let doc = match Backend::open(g, &a.remote).await? {
        Backend::Api(c) => {
            c.get(
                "/v2/reverse",
                &[("lat", a.lat.to_string()), ("lon", a.lon.to_string())],
            )
            .await?
        }
        Backend::Db(dbs) => {
            let r = query::reverse(&dbs.pool, &dbs.cat, a.lat, a.lon)
                .await
                .map_err(core_problem)?;
            dbs.doc(&r, dbs.meta(dbs.cat.boundary_dataset()))?
        }
    };
    emit(&doc, a.json, |d| render::reverse(&d.data))
}

// ───────────────────────────── area ────────────────────────────────────────

#[derive(Args, Debug)]
pub struct AreaArgs {
    /// Admin unit p-code (`LK11`).
    pub pcode: String,
    /// Print the response document as JSON (the default).
    #[arg(long, conflicts_with = "md")]
    pub json: bool,
    /// Print a readable Markdown profile instead.
    #[arg(long)]
    pub md: bool,
    #[command(flatten)]
    pub remote: Remote,
}

pub async fn area(g: &Global, a: AreaArgs) -> Result<()> {
    let doc = match Backend::open(g, &a.remote).await? {
        Backend::Api(c) => c.get(&format!("/v2/areas/{}", seg(&a.pcode)), &[]).await?,
        Backend::Db(dbs) => {
            let p = query::parse_pcode(&dbs.cat, &a.pcode).map_err(core_problem)?;
            let (profile, touched) = query::area_profile(&dbs.pool, &dbs.cat, &p)
                .await
                .map_err(core_problem)?;
            let mut ds: Vec<&str> = touched.iter().map(String::as_str).collect();
            ds.extend(dbs.cat.boundary_dataset());
            dbs.doc(&profile, dbs.meta(ds))?
        }
    };
    emit(&doc, !a.md, |d| render::area_markdown(&d.data, &d.meta))
}

// ───────────────────────────── series ──────────────────────────────────────

#[derive(Args, Debug)]
pub struct SeriesArgs {
    /// Indicator id (`census24.pop_total`).
    pub indicator: String,
    /// Geography codes, comma-separated (at most 25).
    #[arg(long, required = true, value_delimiter = ',')]
    pub geo: Vec<String>,
    /// First period (inclusive), e.g. 2012.
    #[arg(long)]
    pub from: Option<String>,
    /// Last period (inclusive).
    #[arg(long)]
    pub to: Option<String>,
    /// Dimension filter, `key:code[,key:code]`.
    #[arg(long)]
    pub dims: Option<String>,
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub remote: Remote,
}

pub async fn series(g: &Global, a: SeriesArgs) -> Result<()> {
    let geos: Vec<String> = a
        .geo
        .iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let doc = match Backend::open(g, &a.remote).await? {
        Backend::Api(c) => {
            let q = [
                ("geo", geos.join(",")),
                ("from", a.from.clone().unwrap_or_default()),
                ("to", a.to.clone().unwrap_or_default()),
                ("dims", a.dims.clone().unwrap_or_default()),
            ];
            c.get(&format!("/v2/indicators/{}/series", seg(&a.indicator)), &q)
                .await?
        }
        Backend::Db(dbs) => {
            let s = query::series(
                &dbs.pool,
                &dbs.cat,
                &a.indicator,
                &SeriesQuery {
                    geos,
                    from: a.from.clone(),
                    to: a.to.clone(),
                    dims: a.dims.clone(),
                },
            )
            .await
            .map_err(core_problem)?;
            let ds = s.indicator.dataset_id.clone();
            dbs.doc(&s, dbs.meta([ds.as_str()]))?
        }
    };
    emit(&doc, a.json, |d| render::series(&d.data))
}

// ───────────────────────────── search / dataset ────────────────────────────

#[derive(Args, Debug)]
pub struct SearchArgs {
    /// Words to find in dataset titles, descriptions and indicator labels.
    #[arg(required = true, num_args = 1..)]
    pub text: Vec<String>,
    /// Restrict to one theme (e.g. POP).
    #[arg(long)]
    pub theme: Option<String>,
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub remote: Remote,
}

pub async fn search(g: &Global, a: SearchArgs) -> Result<()> {
    let text = a.text.join(" ");
    let doc = match Backend::open(g, &a.remote).await? {
        Backend::Api(c) => {
            c.get_all(
                "/v2/datasets",
                &[("q", text), ("theme", a.theme.clone().unwrap_or_default())],
            )
            .await?
        }
        Backend::Db(dbs) => {
            // the same filter and default (published datasets only) as /v2/datasets
            let list = catalogue::datasets(
                &dbs.cat,
                &DatasetFilter {
                    q: Some(text),
                    theme: a.theme.clone(),
                    ..DatasetFilter::default()
                },
            );
            let ids: Vec<&str> = list.iter().map(|e| e.id.as_str()).collect();
            let meta = dbs.meta(ids);
            dbs.doc(&list, meta)?
        }
    };
    emit(&doc, a.json, |d| render::catalog(&d.data))
}

#[derive(Args, Debug)]
pub struct DatasetArgs {
    /// Dataset id (`dcs-census-2024-population`).
    pub id: String,
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub remote: Remote,
}

pub async fn dataset(g: &Global, a: DatasetArgs) -> Result<()> {
    let doc = match Backend::open(g, &a.remote).await? {
        Backend::Api(c) => c.get(&format!("/v2/datasets/{}", seg(&a.id)), &[]).await?,
        Backend::Db(dbs) => {
            let card = query::dataset_card(&dbs.pool, &dbs.cat, &a.id)
                .await
                .map_err(core_problem)?;
            dbs.doc(&card, dbs.meta([a.id.as_str()]))?
        }
    };
    emit(&doc, a.json, |d| render::dataset(&d.data))
}

// ───────────────────────────── provenance ──────────────────────────────────

#[derive(Args, Debug)]
pub struct ProvArgs {
    /// Observation id (as in `series` output; an `obs_` prefix is accepted).
    #[arg(value_parser = parse_obs_id)]
    pub obs_id: i64,
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub remote: Remote,
}

/// `123`, `obs_123`.
pub fn parse_obs_id(s: &str) -> Result<i64, String> {
    let t = s.trim();
    let t = t.strip_prefix("obs_").unwrap_or(t);
    t.parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| format!("{s:?} is not an observation id (a positive integer)"))
}

pub async fn prov(g: &Global, a: ProvArgs) -> Result<()> {
    let doc = match Backend::open(g, &a.remote).await? {
        Backend::Api(c) => {
            c.get(&format!("/v2/observations/{}/provenance", a.obs_id), &[])
                .await?
        }
        Backend::Db(dbs) => {
            let p = query::provenance(&dbs.pool, &dbs.cat, a.obs_id)
                .await
                .map_err(core_problem)?;
            let ds = p.dataset_id.clone();
            dbs.doc(&p, dbs.meta([ds.as_str()]))?
        }
    };
    emit(&doc, a.json, |d| render::provenance(&d.data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_precedence() {
        assert_eq!(
            resolve_mode(Some("http://x"), Some("http://y"), Some("postgres://db")),
            Mode::Api("http://x".into())
        );
        assert_eq!(
            resolve_mode(None, Some("http://y"), Some("postgres://db")),
            Mode::Db("postgres://db".into())
        );
        assert_eq!(
            resolve_mode(None, Some("http://y"), None),
            Mode::Api("http://y".into())
        );
        assert_eq!(
            resolve_mode(Some(" "), Some(""), Some("")),
            Mode::Api(DEFAULT_API.into())
        );
    }

    #[test]
    fn classifier() {
        assert_eq!(
            classify("6.9271,79.8612"),
            Query::Coordinates {
                lat: 6.9271,
                lon: 79.8612
            }
        );
        assert_eq!(
            classify(" 6.9271 79.8612 "),
            Query::Coordinates {
                lat: 6.9271,
                lon: 79.8612
            }
        );
        assert_eq!(
            classify("6.93° N, 79.84° E"),
            Query::Coordinates {
                lat: 6.93,
                lon: 79.84
            }
        );
        assert_eq!(
            classify("6.93S 79.84E"),
            Query::Coordinates {
                lat: -6.93,
                lon: 79.84
            }
        );
        assert_eq!(classify("10250"), Query::Postal("10250".into()));
        assert_eq!(classify("lk1103"), Query::Pcode("LK1103".into()));
        assert_eq!(classify("LK"), Query::Pcode("LK".into()));
        assert_eq!(classify("nugegoda"), Query::Name("nugegoda".into()));
        assert_eq!(classify("කොළඹ"), Query::Name("කොළඹ".into()));
        assert_eq!(classify("lක"), Query::Name("lක".into()));
        assert_eq!(classify("1025"), Query::Name("1025".into()));
        assert_eq!(classify("102500"), Query::Name("102500".into()));
        assert_eq!(
            classify("flat 6 lane 2"),
            Query::Name("flat 6 lane 2".into())
        );
        assert_eq!(classify("LK11a"), Query::Name("LK11a".into()));
        // out of range, wrong hemisphere letters, three numbers
        assert_eq!(classify("96.1, 79.8"), Query::Name("96.1, 79.8".into()));
        assert_eq!(classify("6.9E, 79.8N"), Query::Name("6.9E, 79.8N".into()));
        assert_eq!(classify("1, 2, 3"), Query::Name("1, 2, 3".into()));
        assert_eq!(classify("6., 79.8"), Query::Name("6., 79.8".into()));
    }

    #[test]
    fn obs_ids() {
        assert_eq!(parse_obs_id("123"), Ok(123));
        assert_eq!(parse_obs_id("obs_77"), Ok(77));
        assert!(parse_obs_id("obs_9a41c07e").is_err());
        assert!(parse_obs_id("-4").is_err());
    }

    #[test]
    fn postal_points_from_features() {
        let f = serde_json::json!([
            {"type": "Feature", "properties": {"key": "20000/Kandy", "name": "Kandy", "postal_code": "20000",
             "admin2": "Kandy", "rep": [80.63, 7.29]}},
            {"type": "Feature", "properties": {"key": "x", "rep": [80.0, 7.0]}}
        ]);
        let pts = postal_points(f.as_array().expect("array"));
        assert_eq!(pts.len(), 1);
        assert_eq!(pts[0].code, "20000");
        assert!((pts[0].lat - 7.29).abs() < 1e-9);
    }
}

/// The command lines of 06 §5 and the Developers page parse as written.
#[cfg(test)]
mod cli_tests {
    use clap::Parser;

    use crate::{Cli, Cmd};

    fn parse(args: &[&str]) -> Cmd {
        let mut v = vec!["lanka"];
        v.extend_from_slice(args);
        match Cli::try_parse_from(v) {
            Ok(c) => c.cmd,
            Err(e) => panic!("{args:?}: {e}"),
        }
    }

    fn fails(args: &[&str]) -> bool {
        let mut v = vec!["lanka"];
        v.extend_from_slice(args);
        Cli::try_parse_from(v).is_err()
    }

    #[test]
    fn lookup_forms() {
        let Cmd::Lookup(a) = parse(&["lookup", "nugegoda"]) else {
            panic!("lookup")
        };
        assert_eq!(a.query, ["nugegoda"]);
        assert_eq!(a.remote.api, None);
        let Cmd::Lookup(a) = parse(&[
            "lookup",
            "--api",
            "http://127.0.0.1:8601",
            "--",
            "-6.9,79.8",
        ]) else {
            panic!("lookup")
        };
        assert_eq!(a.query, ["-6.9,79.8"]);
        assert_eq!(a.remote.api.as_deref(), Some("http://127.0.0.1:8601"));
        let Cmd::Lookup(a) = parse(&["lookup", "6.9271", "79.8612", "--json"]) else {
            panic!("lookup")
        };
        assert_eq!(a.query.join(" "), "6.9271 79.8612");
        assert!(a.json);
        assert!(fails(&["lookup"]));
    }

    #[test]
    fn data_commands() {
        let Cmd::Series(a) = parse(&[
            "series",
            "pop.total",
            "--geo",
            "LK11,LK21",
            "--from",
            "2012",
        ]) else {
            panic!("series")
        };
        assert_eq!(a.geo, ["LK11", "LK21"]);
        assert_eq!(a.from.as_deref(), Some("2012"));
        assert!(fails(&["series", "pop.total"]), "--geo is required");
        let Cmd::Reverse(a) = parse(&["reverse", "6.9271", "79.8612"]) else {
            panic!("reverse")
        };
        assert!((a.lat - 6.9271).abs() < 1e-12);
        assert!(matches!(
            parse(&["reverse", "-1.5", "-70"]),
            Cmd::Reverse(_)
        ));
        let Cmd::Area(a) = parse(&["area", "LK11", "--md"]) else {
            panic!("area")
        };
        assert!(a.md && !a.json);
        assert!(fails(&["area", "LK11", "--md", "--json"]));
        let Cmd::Search(a) = parse(&["search", "school", "census"]) else {
            panic!("search")
        };
        assert_eq!(a.text.join(" "), "school census");
        assert!(matches!(parse(&["dataset", "wdi-lka"]), Cmd::Dataset(_)));
        let Cmd::Prov(a) = parse(&["prov", "obs_42"]) else {
            panic!("prov")
        };
        assert_eq!(a.obs_id, 42);
        assert!(matches!(parse(&["provenance", "42"]), Cmd::Prov(_)));
        assert!(fails(&["prov", "obs_9a41c07e"]));
    }

    #[test]
    fn geocode_csv() {
        let Cmd::GeocodeCsv(a) = parse(&[
            "geocode-csv",
            "clinics.csv",
            "--lat",
            "lat",
            "--lon",
            "lon",
            "-o",
            "out.csv",
        ]) else {
            panic!("geocode-csv")
        };
        assert_eq!(a.levels, [1, 2, 3, 4]);
        assert_eq!(a.lang, "en");
        assert_eq!(a.output.as_deref(), Some(std::path::Path::new("out.csv")));
        let Cmd::GeocodeCsv(a) = parse(&[
            "geocode-csv",
            "-",
            "--lat",
            "y",
            "--lon",
            "x",
            "--levels",
            "2,4",
            "--lang",
            "ta",
        ]) else {
            panic!("geocode-csv")
        };
        assert_eq!(a.levels, [2, 4]);
        assert!(
            fails(&["geocode-csv", "in.csv", "--lat", "y"]),
            "--lon is required"
        );
        assert!(fails(&[
            "geocode-csv",
            "in.csv",
            "--lat",
            "y",
            "--lon",
            "x",
            "--lang",
            "fr"
        ]));
    }
}

/// DB-backed tests (`LANKA_TEST_DATABASE_URL`; skipped when unset).
#[cfg(test)]
mod db_tests {
    use super::*;

    async fn side() -> Option<DbSide> {
        let url = std::env::var("LANKA_TEST_DATABASE_URL").ok()?;
        match DbSide::connect(&url).await {
            Ok(s) if s.cat.profile.is_some() && s.cat.reference_set.is_some() => Some(s),
            Ok(_) => {
                eprintln!("skipping: the test database has no profile or boundaries");
                None
            }
            Err(e) => {
                eprintln!("skipping: {e:#}");
                None
            }
        }
    }

    #[tokio::test]
    async fn lookup_in_db_mode() {
        let Some(s) = side().await else { return };
        let d = lookup_db(&s, &classify("LK11"), "LK11", 8)
            .await
            .expect("pcode lookup");
        assert_eq!(d.data["kind"], "pcode");
        assert_eq!(d.data["results"][0]["pcode"], "LK11");
        let d = lookup_db(&s, &classify("colombo"), "colombo", 8)
            .await
            .expect("name lookup");
        assert!(!d.data["results"].as_array().expect("array").is_empty());
        let d = lookup_db(&s, &classify("6.9271,79.8612"), "6.9271,79.8612", 8)
            .await
            .expect("coordinate lookup");
        assert_eq!(d.data["results"][0]["level"], 4);
        let p = lookup_db(&s, &classify("LK99999"), "LK99999", 8)
            .await
            .expect_err("unknown p-code");
        assert_eq!(p.code, "not_found");
        if s.cat
            .datasets
            .get(POSTAL_DATASET)
            .is_some_and(|d| d.current.is_some())
        {
            let d = lookup_db(&s, &classify("20000"), "20000", 8)
                .await
                .expect("postal lookup");
            assert_eq!(d.data["results"][0]["postal_code"], "20000");
        }
    }

    #[tokio::test]
    async fn series_and_search_in_db_mode() {
        let Some(s) = side().await else { return };
        let list = catalogue::datasets(
            &s.cat,
            &DatasetFilter {
                q: Some("population".into()),
                ..DatasetFilter::default()
            },
        );
        assert!(!list.is_empty(), "the catalogue has population datasets");
        let text = render::catalog(&serde_json::to_value(&list).expect("json"));
        assert!(text.contains("dataset(s)"));
        // The first published indicator with data at the country or a province.
        let Some(ind) = s
            .cat
            .indicators
            .values()
            .find(|i| i.id == "census24.pop_total")
        else {
            return;
        };
        let r = query::series(
            &s.pool,
            &s.cat,
            &ind.id,
            &SeriesQuery {
                geos: vec!["LK11".into(), "LK12".into()],
                ..SeriesQuery::default()
            },
        )
        .await
        .expect("series");
        let text = render::series(&serde_json::to_value(&r).expect("json"));
        assert!(text.contains("LK11"));
    }
}
