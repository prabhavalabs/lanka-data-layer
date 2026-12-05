//! `lanka geocode-csv` (06 §5): official p-codes on a spreadsheet of
//! coordinates. Streams the CSV through in chunks and appends
//! `adm<L>_pcode`, `adm<L>_name_<lang>`, `postal_code` and `match`
//! (`contains | nearest | outside | invalid`) to every row.
//!
//! **Database mode** (`DATABASE_URL` set, no `--api`) answers exactly like
//! `/v2/reverse`: the grid path first (`grid.gnd_idx` where `grid.land_mask`
//! says the cell lies wholly inside one unit; one array read, memoised per
//! cell), the PostGIS polygon path for the remaining cells (boundary and
//! near-shore cells, `--concurrency` queries at a time; for cells over 2 km
//! offshore only its containment test, see [`far_offshore`]). It needs the grid
//! files of the store (`LANKA_STORE_DIR`, mapped like `lanka serve` does);
//! without them every row takes the polygon path.
//!
//! **API mode** calls `/v2/reverse` once per distinct coordinate, at most
//! `--rate` (≤ 10) requests per second: correct but slow, for small files.
//!
//! `postal_code` is the nearest GeoNames postal point within the row's
//! district (v1's rule: GeoNames points are often misplaced, so the search
//! never crosses a district line); approximate, not a delivery-zone map.

use std::collections::HashMap;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Args;
use futures::StreamExt;
use lanka_core::geo_units::UnitsQuery;
use lanka_core::grid::Grid;
use lanka_core::query::{self, AreaRef, ReverseResult};
use lanka_core::{Catalog, CoreError};
use lanka_server::grids::GridSet;
use serde::Deserialize;
use serde_json::Value;
use sqlx::PgPool;

use crate::Global;
use crate::api_client::ApiClient;
use crate::render::fmt_num;
use crate::user_cmd::{
    self, DbSide, Mode, PostalPoint, Remote, core_problem, postal_features_api, postal_features_db,
    postal_points,
};

/// Rows resolved together (one batch of polygon queries).
const CHUNK: usize = 16384;
/// Memoised grid cells before the cache is reset.
const MAX_CACHED_CELLS: usize = 2_000_000;
/// API mode: the politeness ceiling, requests per second.
const MAX_RATE: f64 = 10.0;

#[derive(Args, Debug)]
pub struct GeocodeArgs {
    /// Input CSV with a header row (`-` = standard input).
    pub input: PathBuf,
    /// Latitude column (header name; case-insensitive).
    #[arg(long)]
    pub lat: String,
    /// Longitude column (header name; case-insensitive).
    #[arg(long)]
    pub lon: String,
    /// Admin levels to append (1 province … 4 GN division).
    #[arg(long, value_delimiter = ',', default_value = "1,2,3,4")]
    pub levels: Vec<u8>,
    /// Language of the name columns.
    #[arg(long, default_value = "en", value_parser = ["en", "si", "ta"])]
    pub lang: String,
    /// Output CSV (default: standard output).
    #[arg(short = 'o', long)]
    pub output: Option<PathBuf>,
    /// Field delimiter of input and output.
    #[arg(long, default_value_t = ',')]
    pub delimiter: char,
    /// Leave out the `postal_code` column.
    #[arg(long)]
    pub no_postal: bool,
    /// Database mode: polygon look-ups in flight at once (boundary cells).
    #[arg(long, default_value_t = 32)]
    pub concurrency: usize,
    /// API mode: requests per second (at most 10).
    #[arg(long, default_value_t = MAX_RATE)]
    pub rate: f64,
    #[command(flatten)]
    pub remote: Remote,
}

/// One admin unit of a result.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Unit {
    pub pcode: String,
    pub level: i16,
    #[serde(default)]
    pub name_en: String,
    #[serde(default)]
    pub name_si: Option<String>,
    #[serde(default)]
    pub name_ta: Option<String>,
}

impl From<&AreaRef> for Unit {
    fn from(a: &AreaRef) -> Self {
        Self {
            pcode: a.pcode.clone(),
            level: a.level,
            name_en: a.name_en.clone(),
            name_si: a.name_si.clone(),
            name_ta: a.name_ta.clone(),
        }
    }
}

/// A resolved point: the unit chain (any order) and how it matched.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub units: Vec<Unit>,
    /// `contains` | `nearest`
    pub match_kind: String,
}

impl Hit {
    fn from_reverse(r: &ReverseResult) -> Self {
        let mut units: Vec<Unit> = r.ancestors.iter().map(Unit::from).collect();
        units.push(Unit::from(&r.unit));
        Self {
            units,
            match_kind: r.match_kind.clone(),
        }
    }

    /// A `/v2/reverse` `data` member.
    fn from_json(v: &Value) -> Option<Self> {
        #[derive(Deserialize)]
        struct R {
            unit: Unit,
            #[serde(default)]
            ancestors: Vec<Unit>,
            #[serde(rename = "match", default)]
            match_kind: Option<String>,
        }
        let r: R = serde_json::from_value(v.clone()).ok()?;
        let mut units = r.ancestors;
        units.push(r.unit);
        Some(Self {
            units,
            match_kind: r.match_kind.unwrap_or_else(|| "contains".into()),
        })
    }

    fn at(&self, level: u8) -> Option<&Unit> {
        self.units.iter().find(|u| u.level == i16::from(level))
    }
}

/// The answer for one row.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Lat/lon missing or not a number.
    Invalid,
    /// Not in any unit (sea, another country, off the grid).
    Outside,
    Hit(Arc<Hit>),
}

/// Resolves a chunk of points (`None` = the row has no valid coordinate).
trait Resolver {
    async fn resolve(&mut self, pts: &[Option<(f64, f64)>]) -> Result<Vec<Outcome>>;
    /// `(grid, polygon or api)` answers so far.
    fn paths(&self) -> (u64, u64);
}

// ───────────────────────────── postal index ────────────────────────────────

fn norm_district(s: &str) -> String {
    let s = s.trim().to_lowercase();
    s.strip_suffix(" district")
        .unwrap_or(&s)
        .trim()
        .replace(['-', '_'], " ")
}

/// Nearest postal point within a district.
#[derive(Debug, Default)]
pub struct PostalIndex {
    by_district: HashMap<String, Vec<(f64, f64, String)>>,
    all: Vec<(f64, f64, String)>,
}

impl PostalIndex {
    /// `districts`: `(p-code, English name)` of the level-2 units. A point
    /// whose GeoNames district matches no name is only in the global list.
    #[must_use]
    pub fn build(points: &[PostalPoint], districts: &[(String, String)]) -> Self {
        let by_name: HashMap<String, &str> = districts
            .iter()
            .map(|(p, n)| (norm_district(n), p.as_str()))
            .collect();
        let mut ix = Self::default();
        for p in points {
            let e = (p.lat, p.lon, p.code.clone());
            if let Some(d) = by_name.get(&norm_district(&p.admin2)) {
                ix.by_district
                    .entry((*d).to_owned())
                    .or_default()
                    .push(e.clone());
            }
            ix.all.push(e);
        }
        ix
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.all.len()
    }

    /// The nearest code in `district` (all codes when the district has none).
    #[must_use]
    pub fn nearest(&self, district: Option<&str>, lat: f64, lon: f64) -> Option<&str> {
        let list = district
            .and_then(|d| self.by_district.get(d))
            .filter(|l| !l.is_empty())
            .unwrap_or(&self.all);
        let k = lat.to_radians().cos();
        list.iter()
            .map(|(la, lo, c)| {
                let (dy, dx) = (la - lat, (lo - lon) * k);
                (dy * dy + dx * dx, c)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)))
            .map(|(_, c)| c.as_str())
    }
}

// ───────────────────────────── the stream ──────────────────────────────────

/// What to append.
#[derive(Debug, Clone)]
pub struct Opts {
    pub lat_col: String,
    pub lon_col: String,
    pub levels: Vec<u8>,
    /// `en` | `si` | `ta`
    pub lang: String,
    pub postal: bool,
    pub delimiter: u8,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Stats {
    pub rows: u64,
    pub contains: u64,
    pub nearest: u64,
    pub outside: u64,
    pub invalid: u64,
}

fn find_col(headers: &csv::ByteRecord, name: &str) -> Result<usize> {
    let want = name.trim();
    let text = |h: &[u8]| String::from_utf8_lossy(h).trim().to_owned();
    headers
        .iter()
        .position(|h| text(h) == want)
        .or_else(|| {
            headers
                .iter()
                .position(|h| text(h).eq_ignore_ascii_case(want))
        })
        .with_context(|| {
            let have: Vec<String> = headers.iter().map(text).collect();
            format!(
                "no column {want:?} in the header (columns: {})",
                have.join(", ")
            )
        })
}

fn added_columns(o: &Opts) -> Vec<String> {
    let mut cols: Vec<String> = o.levels.iter().map(|l| format!("adm{l}_pcode")).collect();
    cols.extend(o.levels.iter().map(|l| format!("adm{l}_name_{}", o.lang)));
    if o.postal {
        cols.push("postal_code".into());
    }
    cols.push("match".into());
    cols
}

fn coord(rec: &csv::ByteRecord, i: usize) -> Option<f64> {
    let s = std::str::from_utf8(rec.get(i)?).ok()?.trim();
    s.parse::<f64>().ok().filter(|x| x.is_finite())
}

fn name_of<'a>(u: &'a Unit, lang: &str) -> &'a str {
    match lang {
        "si" => u.name_si.as_deref().unwrap_or(""),
        "ta" => u.name_ta.as_deref().unwrap_or(""),
        _ => &u.name_en,
    }
}

/// Reads `input`, resolves every row and writes `output`. The header must
/// name the lat/lon columns; rows keep their fields (any count) and gain the
/// added columns.
async fn run_stream<R: Read, W: Write>(
    input: R,
    output: W,
    o: &Opts,
    resolver: &mut impl Resolver,
    postal: Option<&PostalIndex>,
) -> Result<Stats> {
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(o.delimiter)
        .flexible(true)
        .has_headers(true)
        .from_reader(input);
    let mut wtr = csv::WriterBuilder::new()
        .delimiter(o.delimiter)
        .flexible(true)
        .from_writer(output);
    let mut headers = rdr
        .byte_headers()
        .context("reading the header row")?
        .clone();
    if let Some(first) = headers.get(0)
        && let Some(rest) = first.strip_prefix(b"\xEF\xBB\xBF")
    {
        let mut h = csv::ByteRecord::new();
        h.push_field(rest);
        for f in headers.iter().skip(1) {
            h.push_field(f);
        }
        headers = h;
    }
    if headers.is_empty() {
        bail!("the input has no header row");
    }
    let (ilat, ilon) = (
        find_col(&headers, &o.lat_col)?,
        find_col(&headers, &o.lon_col)?,
    );
    let added = added_columns(o);
    for c in &added {
        if headers.iter().any(|h| h == c.as_bytes()) {
            bail!("the input already has a column {c:?}; rename it first");
        }
    }
    let mut out_headers = headers.clone();
    for c in &added {
        out_headers.push_field(c.as_bytes());
    }
    wtr.write_byte_record(&out_headers)?;

    let mut stats = Stats::default();
    let postal = postal.filter(|_| o.postal);
    let mut chunk: Vec<csv::ByteRecord> = Vec::with_capacity(CHUNK);
    let mut pts: Vec<Option<(f64, f64)>> = Vec::with_capacity(CHUNK);
    let mut done = false;
    while !done {
        chunk.clear();
        pts.clear();
        while chunk.len() < CHUNK {
            let mut rec = csv::ByteRecord::new();
            let line = stats.rows + chunk.len() as u64 + 2;
            if !rdr
                .read_byte_record(&mut rec)
                .with_context(|| format!("reading CSV line {line}"))?
            {
                done = true;
                break;
            }
            pts.push(coord(&rec, ilat).zip(coord(&rec, ilon)));
            chunk.push(rec);
        }
        if chunk.is_empty() {
            break;
        }
        let outcomes = resolver.resolve(&pts).await?;
        anyhow::ensure!(outcomes.len() == chunk.len(), "resolver lost rows");
        for ((rec, out), pt) in chunk.iter_mut().zip(&outcomes).zip(&pts) {
            stats.rows += 1;
            let hit = match out {
                Outcome::Invalid => {
                    stats.invalid += 1;
                    None
                }
                Outcome::Outside => {
                    stats.outside += 1;
                    None
                }
                Outcome::Hit(h) => {
                    if h.match_kind == "nearest" {
                        stats.nearest += 1;
                    } else {
                        stats.contains += 1;
                    }
                    Some(h)
                }
            };
            for l in &o.levels {
                let v = hit.and_then(|h| h.at(*l)).map_or("", |u| u.pcode.as_str());
                rec.push_field(v.as_bytes());
            }
            for l in &o.levels {
                let v = hit
                    .and_then(|h| h.at(*l))
                    .map_or("", |u| name_of(u, &o.lang));
                rec.push_field(v.as_bytes());
            }
            if o.postal {
                let code = match (hit, pt, postal) {
                    (Some(h), Some((lat, lon)), Some(ix)) => {
                        ix.nearest(h.at(2).map(|u| u.pcode.as_str()), *lat, *lon)
                    }
                    _ => None,
                };
                rec.push_field(code.unwrap_or("").as_bytes());
            }
            let m = match out {
                Outcome::Invalid => "invalid",
                Outcome::Outside => "outside",
                Outcome::Hit(h) => h.match_kind.as_str(),
            };
            rec.push_field(m.as_bytes());
            wtr.write_byte_record(rec)?;
        }
    }
    wtr.flush()?;
    Ok(stats)
}

// ───────────────────────────── resolvers ───────────────────────────────────

/// Is every point of `cell` farther than the reverse snap distance (2 km)
/// from every unit of the **deepest level** (the units of `gnd_idx`)? Then
/// `/v2/reverse` can only answer from a polygon of a higher level that
/// covers more than its children (a district polygon over a lagoon), never
/// from the near-shore snap, so one `ST_Intersects` decides the row.
///
/// `land_mask` 0 means no deepest unit within 2 km of the cell *centre*; a
/// point of the cell can be ~78 m from its centre, so the cell alone does
/// not prove it. When the cell and its eight neighbours are all 0 it does:
/// a unit within 2,078 m of the centre would lie within 2 km of the centre
/// of the neighbour in its direction (≤ 22.5° off, 110–155 m closer:
/// ≤ 1,977 m). Only for grids of ≤ 0.001° cells.
/// Does any unit (level > 0) of the reference set contain the point? The
/// first statement of `query::reverse`, without its near-shore fallback.
async fn in_any_unit(pool: &PgPool, set: &str, lat: f64, lon: f64) -> Result<bool, CoreError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM geo.unit_geoms g JOIN geo.units u ON u.key = g.unit_key
           WHERE g.boundary_set = $3 AND u.level > 0
             AND ST_Intersects(g.geom, ST_SetSRID(ST_MakePoint($2, $1), 4326)))",
    )
    .bind(lat)
    .bind(lon)
    .bind(set)
    .fetch_one(pool)
    .await?)
}

fn far_offshore(gs: &GridSet, g: &Grid, cell: u32) -> bool {
    if g.step > 0.001 + 1e-12 || g.cols == 0 {
        return false;
    }
    let (row, col) = (i64::from(cell / g.cols), i64::from(cell % g.cols));
    for dr in -1..=1_i64 {
        for dc in -1..=1_i64 {
            let (r, c) = (row + dr, col + dc);
            if r < 0 || c < 0 || r >= i64::from(g.rows) || c >= i64::from(g.cols) {
                return false;
            }
            #[allow(clippy::cast_precision_loss)]
            let (lat, lon) = (
                g.lat_max - (r as f64 + 0.5) * g.step,
                g.lon_min + (c as f64 + 0.5) * g.step,
            );
            if gs.mask_at(lat, lon) != Some(lanka_grid::lookup::MASK_NONE) {
                return false;
            }
        }
    }
    true
}

/// The `/v2/reverse` answer, from the server's own code (grid, then polygon).
struct DbResolver<'a> {
    gs: &'a GridSet,
    pool: &'a PgPool,
    cat: &'a Catalog,
    grid: Grid,
    concurrency: usize,
    /// Interior cells: one unit for every point of the cell.
    cells: HashMap<u32, Outcome>,
    by_grid: u64,
    by_polygon: u64,
}

impl Resolver for DbResolver<'_> {
    async fn resolve(&mut self, pts: &[Option<(f64, f64)>]) -> Result<Vec<Outcome>> {
        let mut out = vec![Outcome::Invalid; pts.len()];
        let mut slow: Vec<(usize, f64, f64, bool)> = Vec::new();
        if self.cells.len() > MAX_CACHED_CELLS {
            self.cells.clear();
        }
        for (i, p) in pts.iter().enumerate() {
            let Some((lat, lon)) = *p else { continue };
            let Some(cell) = self.grid.cell_id(lat, lon) else {
                out[i] = Outcome::Outside;
                continue;
            };
            if let Some(o) = self.cells.get(&cell) {
                self.by_grid += 1;
                out[i] = o.clone();
            } else if let Some(r) = self.gs.reverse(lat, lon) {
                // Interior cell: the answer is the same for every point in it.
                self.by_grid += 1;
                let o = Outcome::Hit(Arc::new(Hit::from_reverse(&r)));
                self.cells.insert(cell, o.clone());
                out[i] = o;
            } else {
                let offshore = far_offshore(self.gs, &self.grid, cell);
                slow.push((i, lat, lon, offshore));
            }
        }
        self.by_polygon += slow.len() as u64;
        let (pool, cat) = (self.pool, self.cat);
        let set = cat.reference_set.as_deref().unwrap_or_default();
        let answers: Vec<(usize, Result<Option<ReverseResult>, CoreError>)> =
            futures::stream::iter(slow)
                .map(|(i, lat, lon, offshore)| async move {
                    if offshore {
                        match in_any_unit(pool, set, lat, lon).await {
                            Ok(false) => return (i, Ok(None)),
                            Ok(true) => {}
                            Err(e) => return (i, Err(e)),
                        }
                    }
                    (i, query::reverse(pool, cat, lat, lon).await.map(Some))
                })
                .buffer_unordered(self.concurrency.max(1))
                .collect()
                .await;
        for (i, r) in answers {
            out[i] = match r {
                Ok(Some(r)) => Outcome::Hit(Arc::new(Hit::from_reverse(&r))),
                Ok(None) | Err(CoreError::NotInCoverage) => Outcome::Outside,
                Err(e) => return Err(core_problem(e).into()),
            };
        }
        Ok(out)
    }

    fn paths(&self) -> (u64, u64) {
        (self.by_grid, self.by_polygon)
    }
}

/// `/v2/reverse` over HTTP, politely: one request per distinct point, at a
/// fixed rate.
struct ApiResolver {
    client: ApiClient,
    tick: tokio::time::Interval,
    seen: HashMap<(u64, u64), Outcome>,
    requests: u64,
    reused: u64,
}

impl Resolver for ApiResolver {
    async fn resolve(&mut self, pts: &[Option<(f64, f64)>]) -> Result<Vec<Outcome>> {
        let mut out = Vec::with_capacity(pts.len());
        for p in pts {
            let Some((lat, lon)) = *p else {
                out.push(Outcome::Invalid);
                continue;
            };
            let key = (lat.to_bits(), lon.to_bits());
            if let Some(o) = self.seen.get(&key) {
                self.reused += 1;
                out.push(o.clone());
                continue;
            }
            self.tick.tick().await;
            self.requests += 1;
            let res = self
                .client
                .get(
                    "/v2/reverse",
                    &[("lat", lat.to_string()), ("lon", lon.to_string())],
                )
                .await;
            let o = match res {
                Ok(doc) => {
                    Outcome::Hit(Arc::new(Hit::from_json(&doc.data).with_context(|| {
                        format!("unexpected /v2/reverse answer for {lat},{lon}")
                    })?))
                }
                Err(p) if p.code == "not_in_coverage" || p.status == 404 => Outcome::Outside,
                Err(p) if p.status == 400 => Outcome::Invalid,
                Err(p) => return Err(p.into()),
            };
            self.seen.insert(key, o.clone());
            out.push(o);
        }
        Ok(out)
    }

    fn paths(&self) -> (u64, u64) {
        (self.reused, self.requests)
    }
}

// ───────────────────────────── command ─────────────────────────────────────

fn opts(a: &GeocodeArgs) -> Result<Opts> {
    let mut levels = a.levels.clone();
    levels.sort_unstable();
    levels.dedup();
    if let Some(l) = levels.iter().find(|l| !(1..=4).contains(*l)) {
        bail!("--levels {l}: expected 1 (province) to 4 (GN division)");
    }
    anyhow::ensure!(!levels.is_empty(), "--levels must name at least one level");
    anyhow::ensure!(
        a.delimiter.is_ascii() && a.delimiter != '"' && a.delimiter != '\n',
        "--delimiter must be one ASCII character other than a quote or newline"
    );
    Ok(Opts {
        lat_col: a.lat.clone(),
        lon_col: a.lon.clone(),
        levels,
        lang: a.lang.clone(),
        postal: !a.no_postal,
        delimiter: u8::try_from(a.delimiter).unwrap_or(b','),
    })
}

fn districts_from(units: &[Value]) -> Vec<(String, String)> {
    units
        .iter()
        .filter_map(|u| {
            Some((
                u.get("pcode")?.as_str()?.to_owned(),
                u.get("name_en")?.as_str()?.to_owned(),
            ))
        })
        .collect()
}

async fn postal_db(dbs: &DbSide) -> Result<PostalIndex> {
    let feats = postal_features_db(dbs).await?;
    let list = lanka_core::geo_units::units(
        &dbs.pool,
        &dbs.cat,
        &UnitsQuery {
            level: 2,
            limit: Some(2000),
            ..UnitsQuery::default()
        },
    )
    .await
    .map_err(core_problem)?;
    let units = serde_json::to_value(&list.units)?;
    Ok(PostalIndex::build(
        &postal_points(&feats),
        &districts_from(units.as_array().map_or(&[][..], Vec::as_slice)),
    ))
}

async fn postal_api(c: &ApiClient) -> Result<PostalIndex> {
    let feats = postal_features_api(c).await?;
    let doc = c
        .get_all(
            "/v2/units",
            &[("level", "2".into()), ("limit", "2000".into())],
        )
        .await?;
    // Contract 3: `data` is the list; contract 2: `payload.units`.
    let units = doc
        .data
        .as_array()
        .or_else(|| doc.data.get("units").and_then(Value::as_array))
        .map_or(&[][..], Vec::as_slice);
    Ok(PostalIndex::build(
        &postal_points(&feats),
        &districts_from(units),
    ))
}

fn open_input(p: &PathBuf) -> Result<Box<dyn Read>> {
    Ok(if p.as_os_str() == "-" {
        Box::new(BufReader::with_capacity(1 << 20, std::io::stdin()))
    } else {
        Box::new(BufReader::with_capacity(
            1 << 20,
            std::fs::File::open(p).with_context(|| format!("opening {}", p.display()))?,
        ))
    })
}

fn open_output(p: Option<&PathBuf>) -> Result<Box<dyn Write>> {
    Ok(match p {
        Some(p) if p.as_os_str() != "-" => Box::new(BufWriter::with_capacity(
            1 << 20,
            std::fs::File::create(p).with_context(|| format!("creating {}", p.display()))?,
        )),
        _ => Box::new(BufWriter::with_capacity(1 << 20, std::io::stdout())),
    })
}

#[allow(clippy::cast_precision_loss)]
fn report(stats: &Stats, secs: f64, added: &[String], paths: (u64, u64), api: bool) {
    let rate = if secs > 0.0 {
        stats.rows as f64 / secs
    } else {
        0.0
    };
    let rate = if rate >= 1e6 {
        format!("{:.2} M rows/s", rate / 1e6)
    } else if rate >= 1e3 {
        format!("{:.0} k rows/s", rate / 1e3)
    } else {
        format!("{rate:.1} rows/s")
    };
    eprintln!("{} rows · {secs:.2} s · {rate}", fmt_num(stats.rows as f64));
    eprintln!("  + {}", added.join(" "));
    eprintln!(
        "  contains {} · nearest {} · outside {} · invalid {}",
        fmt_num(stats.contains as f64),
        fmt_num(stats.nearest as f64),
        fmt_num(stats.outside as f64),
        fmt_num(stats.invalid as f64)
    );
    if api {
        eprintln!(
            "  /v2/reverse requests {} · repeated points reused {}",
            fmt_num(paths.1 as f64),
            fmt_num(paths.0 as f64)
        );
    } else {
        eprintln!(
            "  grid path {} · polygon path {}",
            fmt_num(paths.0 as f64),
            fmt_num(paths.1 as f64)
        );
    }
    if stats.outside > 0 {
        eprintln!(
            "  {} row(s) fell outside the country (kept, p-codes empty)",
            fmt_num(stats.outside as f64)
        );
    }
}

pub async fn run(g: &Global, a: GeocodeArgs) -> Result<()> {
    let o = opts(&a)?;
    let added = added_columns(&o);
    match user_cmd::mode(g, &a.remote) {
        Mode::Db(url) => {
            let dbs = DbSide::connect(&url).await?;
            let profile = dbs.cat.profile().map_err(core_problem)?;
            let grid = profile.grid;
            let root = g.store_dir.clone().or_else(|| crate::store_root(g));
            let gs = match &root {
                Some(r) => GridSet::load(&dbs.pool, r, grid)
                    .await
                    .with_context(|| format!("mapping the grid files under {}", r.display()))?,
                None => GridSet::default(),
            };
            // A cell well inside Kandy district: no mask there = no grid path.
            if gs.mask_at(7.2906, 80.6337).is_none() {
                eprintln!(
                    "warning: the grid lookups (grid.gnd_idx, grid.land_mask) are not mapped{}; \
                     every row takes the polygon path (slow). Set LANKA_STORE_DIR to the store.",
                    root.as_ref()
                        .map(|r| format!(" from {}", r.display()))
                        .unwrap_or_default()
                );
            }
            let postal = if o.postal {
                match postal_db(&dbs).await {
                    Ok(ix) if ix.len() > 0 => Some(ix),
                    Ok(_) => {
                        eprintln!(
                            "warning: no postal codes in the database; postal_code stays empty"
                        );
                        None
                    }
                    Err(e) => {
                        eprintln!(
                            "warning: postal codes unavailable ({e:#}); postal_code stays empty"
                        );
                        None
                    }
                }
            } else {
                None
            };
            let mut r = DbResolver {
                gs: &gs,
                pool: &dbs.pool,
                cat: &dbs.cat,
                grid,
                concurrency: a.concurrency,
                cells: HashMap::new(),
                by_grid: 0,
                by_polygon: 0,
            };
            let t = Instant::now();
            let stats = run_stream(
                open_input(&a.input)?,
                open_output(a.output.as_ref())?,
                &o,
                &mut r,
                postal.as_ref(),
            )
            .await?;
            report(&stats, t.elapsed().as_secs_f64(), &added, r.paths(), false);
        }
        Mode::Api(url) => {
            let client = ApiClient::new(&url)?;
            let rate = a.rate.clamp(0.1, MAX_RATE);
            eprintln!(
                "API mode ({url}): one /v2/reverse request per distinct point at ≤ {rate} req/s. \
                 For large files use the database mode (DATABASE_URL + LANKA_STORE_DIR)."
            );
            let postal = if o.postal {
                match postal_api(&client).await {
                    Ok(ix) if ix.len() > 0 => Some(ix),
                    Ok(_) => None,
                    Err(e) => {
                        eprintln!(
                            "warning: postal codes unavailable ({e:#}); postal_code stays empty"
                        );
                        None
                    }
                }
            } else {
                None
            };
            let mut tick = tokio::time::interval(Duration::from_secs_f64(1.0 / rate));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut r = ApiResolver {
                client,
                tick,
                seen: HashMap::new(),
                requests: 0,
                reused: 0,
            };
            let t = Instant::now();
            let stats = run_stream(
                open_input(&a.input)?,
                open_output(a.output.as_ref())?,
                &o,
                &mut r,
                postal.as_ref(),
            )
            .await?;
            report(&stats, t.elapsed().as_secs_f64(), &added, r.paths(), true);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// lat > 0 → a unit chain; lat ≤ 0 → outside; lat > 50 → nearest.
    struct Fake;

    impl Resolver for Fake {
        async fn resolve(&mut self, pts: &[Option<(f64, f64)>]) -> Result<Vec<Outcome>> {
            Ok(pts
                .iter()
                .map(|p| match p {
                    None => Outcome::Invalid,
                    Some((lat, _)) if *lat <= 0.0 => Outcome::Outside,
                    Some((lat, _)) => {
                        let u = |pcode: &str, level: i16, en: &str| Unit {
                            pcode: pcode.into(),
                            level,
                            name_en: en.into(),
                            name_si: Some(format!("{en}-si")),
                            name_ta: None,
                        };
                        Outcome::Hit(Arc::new(Hit {
                            units: vec![
                                u("LK", 0, "Sri Lanka"),
                                u("LK1", 1, "Western"),
                                u("LK11", 2, "Colombo, \"District\""),
                                u("LK1103", 3, "Colombo"),
                                u("LK1103140", 4, "Suduwella"),
                            ],
                            match_kind: if *lat > 50.0 { "nearest" } else { "contains" }.into(),
                        }))
                    }
                })
                .collect())
        }
        fn paths(&self) -> (u64, u64) {
            (0, 0)
        }
    }

    fn opts(levels: &[u8], postal: bool) -> Opts {
        Opts {
            lat_col: "lat".into(),
            lon_col: "lon".into(),
            levels: levels.to_vec(),
            lang: "en".into(),
            postal,
            delimiter: b',',
        }
    }

    async fn run(input: &str, o: &Opts, postal: Option<&PostalIndex>) -> Result<(String, Stats)> {
        let mut out = Vec::new();
        let stats = run_stream(input.as_bytes(), &mut out, o, &mut Fake, postal).await?;
        Ok((String::from_utf8(out).expect("utf8"), stats))
    }

    #[tokio::test]
    async fn appends_columns_and_keeps_fields() {
        let (out, stats) = run(
            "id,Lat,LON,note\n1,6.9,79.8,\"a, \"\"quoted\"\" note\"\n2,-1,79.8,x\n",
            &opts(&[2, 4], false),
            None,
        )
        .await
        .expect("runs");
        let expected = "id,Lat,LON,note,adm2_pcode,adm4_pcode,adm2_name_en,adm4_name_en,match\n\
1,6.9,79.8,\"a, \"\"quoted\"\" note\",LK11,LK1103140,\"Colombo, \"\"District\"\"\",Suduwella,contains\n\
2,-1,79.8,x,,,,,outside\n";
        assert_eq!(out, expected);
        assert_eq!(
            stats,
            Stats {
                rows: 2,
                contains: 1,
                outside: 1,
                ..Stats::default()
            }
        );
    }

    #[tokio::test]
    async fn bad_rows_are_kept_and_marked_invalid() {
        let (out, stats) = run(
            "lat,lon\n,79.8\nabc,79.8\n6.9\nNaN,1\n60,80\n\"6.9\",\" 79.8 \"\n",
            &opts(&[1], false),
            None,
        )
        .await
        .expect("runs");
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "lat,lon,adm1_pcode,adm1_name_en,match");
        assert_eq!(lines[1], ",79.8,,,invalid");
        assert_eq!(lines[2], "abc,79.8,,,invalid");
        assert_eq!(
            lines[3], "6.9,,,invalid",
            "short rows keep their own fields"
        );
        assert_eq!(lines[4], "NaN,1,,,invalid");
        assert_eq!(lines[5], "60,80,LK1,Western,nearest");
        assert!(lines[6].ends_with(",LK1,Western,contains"), "{}", lines[6]);
        assert_eq!(stats.invalid, 4);
        assert_eq!(stats.rows, 6);
    }

    #[tokio::test]
    async fn header_handling() {
        // UTF-8 BOM before the first header, case-insensitive match.
        let (out, _) = run("\u{feff}LAT,Lon\n7,80\n", &opts(&[1], false), None)
            .await
            .expect("runs");
        assert!(out.starts_with("LAT,Lon,adm1_pcode"));
        let e = run("x,y\n1,2\n", &opts(&[1], false), None)
            .await
            .expect_err("missing column");
        assert!(e.to_string().contains("no column \"lat\""));
        assert!(e.to_string().contains("columns: x, y"));
        let e = run("lat,lon,match\n1,2,3\n", &opts(&[1], false), None)
            .await
            .expect_err("clashing column");
        assert!(e.to_string().contains("already has a column \"match\""));
        let (out, s) = run("lat,lon\n", &opts(&[1], false), None)
            .await
            .expect("header only");
        assert_eq!(out, "lat,lon,adm1_pcode,adm1_name_en,match\n");
        assert_eq!(s.rows, 0);
    }

    #[tokio::test]
    async fn other_delimiter_language_and_large_input() {
        let mut o = opts(&[3], false);
        o.delimiter = b';';
        o.lang = "si".into();
        let mut input = String::from("lat;lon\n");
        for i in 0..(CHUNK * 2 + 5) {
            input.push_str(&format!("{};80\n", 1 + i % 3));
        }
        let (out, s) = run(&input, &o, None).await.expect("runs");
        assert_eq!(s.rows, (CHUNK * 2 + 5) as u64);
        assert_eq!(out.lines().nth(1), Some("1;80;LK1103;Colombo-si;contains"));
        assert_eq!(out.lines().count(), CHUNK * 2 + 6);
    }

    #[tokio::test]
    async fn postal_column() {
        let pts = vec![
            PostalPoint {
                code: "00100".into(),
                place: "Colombo 1".into(),
                lat: 6.93,
                lon: 79.85,
                admin2: "Colombo".into(),
            },
            // Closer to the test point, but printed in another district.
            PostalPoint {
                code: "11000".into(),
                place: "Gampaha".into(),
                lat: 6.9,
                lon: 79.8,
                admin2: "Gampaha".into(),
            },
        ];
        let ix = PostalIndex::build(
            &pts,
            &[
                ("LK11".into(), "Colombo District".into()),
                ("LK12".into(), "Gampaha District".into()),
            ],
        );
        assert_eq!(ix.nearest(Some("LK12"), 6.93, 79.85), Some("11000"));
        assert_eq!(ix.nearest(Some("LK99"), 6.9, 79.8), Some("11000"));
        let (out, _) = run("lat,lon\n6.9,79.8\n-1,0\n", &opts(&[2], true), Some(&ix))
            .await
            .expect("runs");
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(
            lines[0],
            "lat,lon,adm2_pcode,adm2_name_en,postal_code,match"
        );
        assert!(lines[1].ends_with(",00100,contains"), "{}", lines[1]);
        assert_eq!(lines[2], "-1,0,,,,outside");
    }

    #[test]
    fn district_names_normalise() {
        assert_eq!(norm_district("Nuwara Eliya District"), "nuwara eliya");
        assert_eq!(norm_district(" Kandy "), "kandy");
    }

    #[test]
    fn reverse_json_parses() {
        let h = Hit::from_json(&serde_json::json!({
            "lat": 6.9, "lon": 79.8, "cell_id": 1,
            "unit": {"pcode": "LK1103140", "level": 4, "name_en": "Suduwella", "name_si": null, "name_ta": null},
            "ancestors": [{"pcode": "LK", "level": 0, "name_en": "Sri Lanka"}],
            "match": "nearest", "distance_m": 12.0
        }))
        .expect("parses");
        assert_eq!(h.match_kind, "nearest");
        assert_eq!(h.at(4).map(|u| u.pcode.as_str()), Some("LK1103140"));
        assert_eq!(h.at(0).map(|u| u.name_en.as_str()), Some("Sri Lanka"));
    }
}

/// DB-backed: the grid-or-polygon answers equal `query::reverse`
/// (`LANKA_TEST_DATABASE_URL`; skipped when unset).
#[cfg(test)]
mod db_tests {
    use super::*;

    #[tokio::test]
    async fn db_resolver_equals_reverse() {
        let Ok(url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
            return;
        };
        let Ok(dbs) = DbSide::connect(&url).await else {
            eprintln!("skipping: no database");
            return;
        };
        let Ok(profile) = dbs.cat.profile() else {
            return;
        };
        let grid = profile.grid;
        let root = std::env::var_os("LANKA_STORE_DIR").map(PathBuf::from);
        let gs = match &root {
            Some(r) => GridSet::load(&dbs.pool, r, grid).await.expect("grids"),
            None => GridSet::default(),
        };
        let mut r = DbResolver {
            gs: &gs,
            pool: &dbs.pool,
            cat: &dbs.cat,
            grid,
            concurrency: 4,
            cells: HashMap::new(),
            by_grid: 0,
            by_polygon: 0,
        };
        let pts = [
            Some((6.9271, 79.8612)),
            Some((7.2906, 80.6337)),
            Some((0.0, 0.0)),
            None,
        ];
        let out = r.resolve(&pts).await.expect("resolves");
        for (p, o) in pts.iter().zip(&out) {
            match (p, o) {
                (Some((lat, lon)), Outcome::Hit(h)) => {
                    let want = query::reverse(&dbs.pool, &dbs.cat, *lat, *lon)
                        .await
                        .expect("reverse");
                    assert_eq!(**h, Hit::from_reverse(&want));
                }
                (Some(_), Outcome::Outside) | (None, Outcome::Invalid) => {}
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(out[2], Outcome::Outside);
    }
}
