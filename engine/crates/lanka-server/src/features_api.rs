//! Features and vector tiles (WP-04, 06 §2, ADR 0014).
//!
//! | Route | |
//! |---|---|
//! | `GET /v2/features/{dataset}?bbox=&within=&kind=&q=&cursor=&limit=&format=` | cursor-paged FeatureCollection (≤ 2,000 a page) in `data`; `format=geojson` = bare FeatureCollection, `format=csv` = CSV |
//! | `GET /v2/features/{dataset}/{key}` | one feature by upstream key (`way/123`) |
//! | `GET /v2/nearest?lat=&lon=&dataset=&kind=&limit=&radius_km=` | KNN ≤ 50 within ≤ 50 km: a one-page collection |
//! | `GET /v2/tiles?limit=&cursor=` | tileset index (a collection) |
//! | `GET /v2/tiles/{tileset}.json` | TileJSON 3.0.0 |
//! | `GET /v2/tiles/{tileset}/{z}/{x}/{y}.mvt` | one MVT tile read from the PMTiles file (gzip, as stored) |
//! | `GET /dl/tiles/{tileset}/{sha16}.pmtiles` | the file itself, with HTTP range requests (nginx serves this path in production) |
//!
//! PMTiles archives are opened once and their directories cached; the
//! tileset index (`geo.current_tilesets`) is re-read at most every 30 s.

use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant};

use crate::StrictQuery;
use crate::collection;
use crate::openapi::{
    BadRequest, Gone, InternalError, MethodNotAllowed, NotAcceptable, NotFound, Unavailable,
};
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::IntoResponse;
use axum::routing::get;
use lanka_core::envelope::{Link, PageMeta};
use lanka_core::features::{
    self, FeatureQuery, GeoFeature, GeometryCounts, NearestHit, NearestQuery, Tileset,
};
use lanka_core::http::page_limit;
use lanka_core::{Envelope, ProblemCode, ProblemItem};
use lanka_export::pmtiles::PmTiles;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, OpenApi, ToSchema};

use crate::{ApiError, ApiResult, AppState, respond};

const CACHE_TILE: &str = "public, max-age=300, stale-while-revalidate=86400";
const CACHE_FILE: &str = "public, max-age=31536000, immutable";

#[derive(OpenApi)]
#[openapi(
    paths(features_list, feature_one, nearest, tiles_index, tilejson, tile, pmtiles_file, crate::points::points),
    tags((name = "features", description = "Points, lines and polygons (OSM, agency GIS) and vector tiles"))
)]
pub struct FeaturesDoc;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/features/{dataset}", get(features_list))
        .route("/v2/features/{dataset}/points", get(crate::points::points))
        .route("/v2/features/{dataset}/{*key}", get(feature_one))
        .route("/v2/nearest", get(nearest))
        .route("/v2/tiles", get(tiles_index))
        .route("/v2/tiles/{file}", get(tilejson))
        .route("/v2/tiles/{tileset}/{z}/{x}/{y}", get(tile))
        .route("/dl/tiles/{tileset}/{file}", get(pmtiles_file))
}

fn err(st: &AppState, e: lanka_core::CoreError) -> ApiError {
    ApiError::from(e).with_version(st.catalog().data_version.clone())
}

/// 404 `unknown_dataset` unless `id` is a features dataset of the catalogue
/// (the valid ids in `errors[].valid`); 410 `withdrawn` for a withdrawn one.
pub(crate) fn features_dataset(cat: &lanka_core::Catalog, id: &str) -> Result<(), ApiError> {
    cat.check_dataset(id)
        .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    if cat.datasets.get(id).is_some_and(|d| d.kind == "features") {
        return Ok(());
    }
    let mut valid: Vec<&str> = cat
        .datasets
        .values()
        .filter(|d| d.kind == "features")
        .map(|d| d.id.as_str())
        .collect();
    valid.sort_unstable();
    Err(ApiError::code(
        ProblemCode::UnknownDataset,
        format!("There is no features dataset \"{id}\"; see /v2/catalog."),
    )
    .with_item(ProblemItem::new("dataset", "not a features dataset").suggest(id, valid))
    .with_version(cat.data_version.clone()))
}

/// `west,south,east,north` (WGS84), west < east and south < north.
pub(crate) fn parse_bbox(s: Option<&str>) -> Result<Option<[f64; 4]>, ApiError> {
    let Some(b) = s.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let bad = || {
        ApiError::invalid_param(
            "bbox",
            "bbox must be four numbers west,south,east,north with west < east and south < north",
        )
    };
    let v: Vec<f64> = b
        .split(',')
        .map(|x| x.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .map_err(|_| bad())?;
    let a: [f64; 4] = v.try_into().map_err(|_| bad())?;
    if !(a.iter().all(|x| x.is_finite()) && a[0] < a[2] && a[1] < a[3]) {
        return Err(bad());
    }
    Ok(Some(a))
}

const FEATURES_DEFAULT: u32 = 500;
const FEATURES_MAX: u32 = 2000;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FeaturesParams {
    /// Bounding box `west,south,east,north` (WGS84 decimal degrees): features whose geometry intersects it.
    #[param(example = "79.84,6.90,79.88,6.94")]
    pub bbox: Option<String>,
    /// Admin p-code: features whose unit is it or lies below it (404 `unknown_area` for no such unit).
    #[param(example = "LK11")]
    pub within: Option<String>,
    /// Comma-separated feature kinds.
    #[param(example = "hospital,clinic")]
    pub kind: Option<String>,
    /// Case-insensitive substring of the English name.
    #[param(example = "general")]
    pub q: Option<String>,
    /// Opaque cursor from `links.next`.
    #[param(example = "AAAAAAAAAAAiNDIi")]
    pub cursor: Option<String>,
    /// Page size, 1–2000 (default 500). Above 2000 is 400 `invalid_parameter`; the whole dataset is a bulk file (`/dl/datasets/{id}/latest/`).
    #[param(default = 500, minimum = 1, maximum = 2000, example = 500)]
    pub limit: Option<i64>,
    /// `json` (default): the envelope with a GeoJSON FeatureCollection in `data`; `geojson`: the bare
    /// FeatureCollection as `application/geo+json` (paging in the `Link` header); `csv`: one row per
    /// feature with its properties (the dataset's fields after the core ones) and `lon`, `lat` of its
    /// representative point (the point itself for points, an on-geometry point for lines and polygons;
    /// the full geometry is in `geojson`). `Accept: application/geo+json` or `text/csv` select the same.
    /// Anything else is 406 `not_acceptable`.
    #[param(default = "json", example = "geojson")]
    pub format: Option<String>,
}

/// A page of features: a GeoJSON FeatureCollection (ADR 0030 §3).
#[derive(Debug, Serialize, ToSchema)]
pub struct FeaturePage {
    /// `FeatureCollection`
    #[serde(rename = "type")]
    #[schema(example = "FeatureCollection")]
    pub ty: &'static str,
    pub features: Vec<GeoFeature>,
}

/// The core columns of the CSV form, before the dataset's own fields.
const CSV_CORE: &[&str] = &[
    "key",
    "kind",
    "name",
    "name_si",
    "name_ta",
    "unit",
    "unit_match",
    "cell_id",
    "flags",
    "geometry_type",
    "lon",
    "lat",
];

/// The CSV form of a page of features (see `format` of `/v2/features/{dataset}`).
fn features_csv(features: &[GeoFeature]) -> Result<String, ApiError> {
    #[derive(Deserialize)]
    struct Geom {
        #[serde(rename = "type")]
        ty: String,
    }
    let mut attrs: Vec<&str> = features
        .iter()
        .flat_map(|f| f.properties.attrs.keys().map(String::as_str))
        .collect();
    attrs.sort_unstable();
    attrs.dedup();
    let mut out = String::new();
    collection::csv_row(
        &mut out,
        CSV_CORE.iter().copied().chain(attrs.iter().copied()),
    );
    for f in features {
        let p = &f.properties;
        let ty = serde_json::from_str::<Geom>(f.geometry.get())
            .map(|g| g.ty)
            .unwrap_or_default();
        let flags = serde_json::to_value(p.flags).map_err(ApiError::internal)?;
        let opt = |s: &Option<String>| s.clone().unwrap_or_default();
        let mut row: Vec<String> = vec![
            p.key.clone(),
            p.kind.clone(),
            opt(&p.name),
            opt(&p.name_si),
            opt(&p.name_ta),
            opt(&p.unit),
            opt(&p.unit_match),
            p.cell_id.to_string(),
            collection::csv_text(&flags),
            ty,
            p.rep[0].to_string(),
            p.rep[1].to_string(),
        ];
        row.extend(attrs.iter().map(|a| {
            p.attrs
                .get(*a)
                .map(collection::csv_text)
                .unwrap_or_default()
        }));
        collection::csv_row(&mut out, row.iter().map(String::as_str));
    }
    Ok(out)
}

/// Features of a dataset
///
/// The features of a `features` dataset in the current release, ordered by feature id, as a
/// cursor-paged collection: `data` is a GeoJSON FeatureCollection (`{type, features}`), paging is
/// in `meta.page` and `links.next` (`meta.page.total` is null). Each feature's `properties` are one
/// flat schema: `key`, `kind`, `name`, `name_si`, `name_ta`, `unit`, `unit_match`, `cell_id`, `rep`,
/// `flags`, then the dataset's own fields. Coordinates carry at most 6 decimals.
///
/// `format=geojson` returns the bare FeatureCollection (`application/geo+json`) and `format=csv` a
/// CSV page; both carry the paging in `Link: <…>; rel="next"` and provenance in
/// `Link: </v2/datasets/{id}>; rel="describedby"`. 404 `unknown_dataset` for a dataset that is not
/// a features dataset, `unknown_area` for an unknown `within`.
#[utoipa::path(get, path = "/v2/features/{dataset}", tag = "features", operation_id = "features",
    params(("dataset" = String, Path, description = "A features dataset id (kind `features` in `/v2/catalog`).", example = "osm-pois-amenities"),
           FeaturesParams),
    responses((status = 200, description = "A page of features",
               content((Envelope<FeaturePage> = "application/json"), (FeaturePage = "application/geo+json"), (String = "text/csv"))),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 406, response = NotAcceptable),
              (status = 410, response = Gone),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn features_list(
    State(st): State<AppState>,
    Path(dataset): Path<String>,
    StrictQuery(p): StrictQuery<FeaturesParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let dv = || cat.data_version.clone();
    let fmt = collection::negotiate(
        p.format.as_deref(),
        &headers,
        &[
            ("json", "application/json"),
            ("geojson", collection::GEOJSON),
            ("csv", collection::CSV),
        ],
    )
    .map_err(|e| e.with_version(dv()))?;
    let limit =
        page_limit(p.limit, FEATURES_DEFAULT, FEATURES_MAX).map_err(|e| e.with_version(dv()))?;
    let bbox = parse_bbox(p.bbox.as_deref()).map_err(|e| e.with_version(dv()))?;
    features_dataset(&cat, &dataset)?;
    let after: Option<i64> = crate::decode_cursor(&uri, p.cursor.as_deref())?;
    let q = FeatureQuery {
        bbox,
        within: p.within.filter(|s| !s.is_empty()),
        kinds: collection::list(p.kind.as_deref()),
        q: p.q,
        cursor: after,
        limit: Some(i64::from(limit)),
    };
    let fc = features::features(&st.pool, &cat, &dataset, &q)
        .await
        .map_err(|e| err(&st, e))?;
    let next = fc.next_cursor.map(|id| crate::encode_cursor(&uri, &id));
    let pm = PageMeta::new(limit, fc.features.len(), None, next);
    let meta = cat.meta_for(
        [dataset.as_str()],
        vec![Link::new("dataset", format!("/v2/datasets/{dataset}"))],
    );
    let page = FeaturePage {
        ty: "FeatureCollection",
        features: fc.features,
    };
    let described = format!("/v2/datasets/{dataset}");
    match fmt {
        "geojson" => collection::bare(
            &headers,
            &uri,
            serde_json::to_vec(&page).map_err(ApiError::internal)?,
            collection::GEOJSON,
            &meta,
            Some(&pm),
            Some(&described),
        ),
        "csv" => collection::bare(
            &headers,
            &uri,
            features_csv(&page.features)?.into_bytes(),
            collection::CSV,
            &meta,
            Some(&pm),
            Some(&described),
        ),
        _ => collection::page_of(&headers, &uri, page, meta, pm),
    }
}

/// One feature
///
/// One feature of a features dataset in the current release by its upstream key (e.g.
/// `way/123456789`, `node/42`): a GeoJSON Feature with the flat property schema of
/// `/v2/features/{dataset}`. 404 `unknown_dataset` or `unknown_feature`.
#[utoipa::path(get, path = "/v2/features/{dataset}/{key}", tag = "features", operation_id = "feature",
    params(("dataset" = String, Path, description = "A features dataset id.", example = "osm-pois-amenities"),
           ("key" = String, Path, description = "Upstream key; may contain `/` (`node/123`, `way/456`).", example = "way/123456789"),
           crate::NoParams),
    responses((status = 200, description = "The feature", body = Envelope<GeoFeature>),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 410, response = Gone),
              (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn feature_one(
    State(st): State<AppState>,
    Path((dataset, key)): Path<(String, String)>,
    StrictQuery(_none): StrictQuery<crate::NoParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    features_dataset(&cat, &dataset)?;
    let f = features::feature(&st.pool, &cat, &dataset, &key)
        .await
        .map_err(|e| err(&st, e))?;
    let next = f
        .properties
        .unit
        .as_ref()
        .map(|u| vec![Link::new("area", format!("/v2/areas/{u}"))])
        .unwrap_or_default();
    let meta = cat.meta_for([dataset.as_str()], next);
    respond(&headers, &uri, f, meta)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct NearestParams {
    /// Latitude, WGS84 decimal degrees. Required.
    #[param(example = 6.9271)]
    pub lat: Option<f64>,
    /// Longitude, WGS84 decimal degrees. Required.
    #[param(example = 79.8612)]
    pub lon: Option<f64>,
    /// Comma-separated features datasets, 1–8 (more is 400 `limit_exceeded`). Required.
    #[param(example = "osm-pois-amenities")]
    pub dataset: Option<String>,
    /// Comma-separated feature kinds.
    #[param(example = "hospital")]
    pub kind: Option<String>,
    /// How many features, 1–50 (default 10).
    #[param(default = 10, minimum = 1, maximum = 50, example = 10)]
    pub limit: Option<i64>,
    /// Search radius in km, 0 < r ≤ 50 (default 50); above 50 is 400 `limit_exceeded`.
    #[param(default = 50.0, maximum = 50.0, example = 5.0)]
    pub radius_km: Option<f64>,
}

const NEAREST_DEFAULT: u32 = 10;

/// Nearest features
///
/// The features of one or more features datasets nearest to a WGS84 point, by geodesic distance to
/// the geometry (`distance_m`, whole metres), nearest first, within `radius_km`. A collection with
/// a single page: at most `limit` (≤ 50) features, `links.next` is always null and
/// `meta.page.total` is null. 404 `not_in_coverage` for a point outside the country,
/// `unknown_dataset` for a dataset that is not a features dataset.
#[utoipa::path(get, path = "/v2/nearest", tag = "features", operation_id = "nearest", params(NearestParams),
    responses((status = 200, description = "The nearest features (one page)", body = Envelope<Vec<NearestHit>>),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 410, response = Gone),
              (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn nearest(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<NearestParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let dv = || cat.data_version.clone();
    let lat = p
        .lat
        .ok_or_else(|| ApiError::missing_param("lat", "lat is required (decimal degrees)"))?;
    let lon = p
        .lon
        .ok_or_else(|| ApiError::missing_param("lon", "lon is required (decimal degrees)"))?;
    if !(lat.is_finite() && (-90.0..=90.0).contains(&lat)) {
        return Err(ApiError::invalid_param("lat", "lat must be in [-90, 90]").with_version(dv()));
    }
    if !(lon.is_finite() && (-180.0..=180.0).contains(&lon)) {
        return Err(ApiError::invalid_param("lon", "lon must be in [-180, 180]").with_version(dv()));
    }
    let limit = page_limit(
        p.limit,
        NEAREST_DEFAULT,
        u32::try_from(features::MAX_NEAREST).unwrap_or(50),
    )
    .map_err(|e| e.with_version(dv()))?;
    let radius_km = p.radius_km.unwrap_or(features::MAX_RADIUS_KM);
    if !(radius_km.is_finite() && radius_km > 0.0) {
        return Err(
            ApiError::invalid_param("radius_km", "radius_km must be more than 0")
                .with_version(dv()),
        );
    }
    if radius_km > features::MAX_RADIUS_KM {
        return Err(ApiError::code(
            ProblemCode::LimitExceeded,
            format!(
                "`radius_km={radius_km}`: the search radius is at most {} km.",
                features::MAX_RADIUS_KM
            ),
        )
        .with_item(
            ProblemItem::new("radius_km", "over the maximum radius")
                .extra("maximum", serde_json::json!(features::MAX_RADIUS_KM)),
        )
        .with_version(dv()));
    }
    let datasets = collection::list(p.dataset.as_deref());
    if datasets.is_empty() {
        return Err(ApiError::missing_param(
            "dataset",
            "dataset is required: 1–8 comma-separated features datasets",
        )
        .with_version(dv()));
    }
    if datasets.len() > 8 {
        return Err(ApiError::code(
            ProblemCode::LimitExceeded,
            format!("{} datasets: at most 8 per request.", datasets.len()),
        )
        .with_item(
            ProblemItem::new("dataset", "more than 8 datasets")
                .extra("maximum", serde_json::json!(8)),
        )
        .with_version(dv()));
    }
    for d in &datasets {
        features_dataset(&cat, d)?;
    }
    if cat
        .profile
        .as_deref()
        .is_some_and(|pr| pr.grid.cell_id(lat, lon).is_none())
    {
        return Err(ApiError::code(
            ProblemCode::NotInCoverage,
            format!("({lat}, {lon}) is outside the country's grid."),
        )
        .with_version(dv()));
    }
    let q = NearestQuery {
        lat,
        lon,
        datasets: datasets.clone(),
        kinds: collection::list(p.kind.as_deref()),
        limit: Some(i64::from(limit)),
        radius_km: Some(radius_km),
    };
    let hits = features::nearest(&st.pool, &cat, &q)
        .await
        .map_err(|e| err(&st, e))?;
    let pm = PageMeta::new(limit, hits.len(), None, None);
    let meta = cat.meta_for(datasets.iter().map(String::as_str), Vec::new());
    crate::respond_page(&headers, &uri, hits, meta, pm, crate::CACHE_FLOATING)
}

// ─────────────────────────── geometry counts ───────────────────────────────

/// Geometry counts by dataset id: the version (dsv) they are counted on and
/// a cell that holds them once counted. A version's features never change, so
/// an entry is right until the dataset's next version replaces it.
type GeometryCell = Arc<tokio::sync::OnceCell<Arc<GeometryCounts>>>;
type GeometryCache = HashMap<String, (String, GeometryCell)>;
static GEOMETRY: LazyLock<Mutex<GeometryCache>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The exact geometry counts of a features dataset's current version, counted
/// once per version and process; `None` for other datasets and for a dataset
/// with no released version. Single-flight: requests that arrive while a
/// version is being counted wait for that count instead of starting their
/// own scan. A failed count is not kept; the next request counts again.
pub(crate) async fn geometry_of(
    st: &AppState,
    cat: &lanka_core::Catalog,
    id: &str,
) -> Result<Option<Arc<GeometryCounts>>, ApiError> {
    let Some(d) = cat.datasets.get(id).filter(|d| d.kind == "features") else {
        return Ok(None);
    };
    let Some(cur) = &d.current else {
        return Ok(None);
    };
    let cell = {
        let mut g = GEOMETRY
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match g.get(id).filter(|(dsv, _)| *dsv == cur.dsv) {
            Some((_, c)) => Arc::clone(c),
            None => {
                let c = GeometryCell::default();
                g.insert(id.to_owned(), (cur.dsv.clone(), Arc::clone(&c)));
                c
            }
        }
    };
    let c = cell
        .get_or_try_init(|| async {
            features::geometry_counts(&st.pool, d.key, cur.seq)
                .await
                .map(Arc::new)
                .map_err(|e| err(st, e))
        })
        .await?;
    Ok(Some(Arc::clone(c)))
}

// ───────────────────────────── tiles ───────────────────────────────────────

struct Index {
    at: Instant,
    sets: Arc<Vec<Tileset>>,
}

static INDEX: LazyLock<RwLock<Option<Index>>> = LazyLock::new(|| RwLock::new(None));
static OPEN: LazyLock<Mutex<HashMap<PathBuf, Arc<PmTiles>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

async fn tileset_index(st: &AppState) -> Result<Arc<Vec<Tileset>>, ApiError> {
    if let Ok(g) = INDEX.read()
        && let Some(i) = g.as_ref()
        && i.at.elapsed() < Duration::from_secs(30)
    {
        return Ok(Arc::clone(&i.sets));
    }
    let sets = Arc::new(features::tilesets(&st.pool).await.map_err(|e| err(st, e))?);
    if let Ok(mut g) = INDEX.write() {
        *g = Some(Index {
            at: Instant::now(),
            sets: Arc::clone(&sets),
        });
    }
    Ok(sets)
}

fn store_root(st: &AppState) -> PathBuf {
    st.store_dir
        .clone()
        .unwrap_or_else(|| PathBuf::from("data/v2"))
}

fn open_archive(path: &FsPath) -> Result<Arc<PmTiles>, ApiError> {
    let mut g = OPEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(p) = g.get(path) {
        return Ok(Arc::clone(p));
    }
    let pm = Arc::new(PmTiles::open(path).map_err(|e| {
        tracing::error!(error = %e, path = %path.display(), "opening tileset");
        ApiError::internal("tile read")
    })?);
    g.insert(path.to_owned(), Arc::clone(&pm));
    Ok(pm)
}

/// `Err(410)` when the tileset contains a withdrawn dataset: its tiles carry
/// that dataset's features, so it is not served until rebuilt without it.
fn check_withdrawn(st: &AppState, t: &Tileset) -> Result<(), ApiError> {
    let cat = st.catalog();
    for d in &t.dataset_ids {
        cat.check_dataset(d).map_err(|e| err(st, e))?;
    }
    Ok(())
}

async fn find_set(st: &AppState, id: &str) -> Result<Tileset, ApiError> {
    let t = tileset_index(st)
        .await?
        .iter()
        .find(|t| t.id == id)
        .cloned()
        .ok_or_else(|| {
            ApiError::code(
                ProblemCode::NotFound,
                format!("No tileset \"{id}\"; see /v2/tiles."),
            )
        })?;
    check_withdrawn(st, &t)?;
    Ok(t)
}

/// tippecanoe's `vector_layers` with each layer's real zoom range from the
/// build's layer index (tippecanoe states the tileset's range on every
/// layer, although per-feature minzooms leave e.g. `adm4` empty below z9).
fn vector_layers(
    from_tiles: Option<&serde_json::Value>,
    index: &serde_json::Value,
) -> serde_json::Value {
    let mut vl = from_tiles.cloned().unwrap_or_else(|| serde_json::json!([]));
    if let Some(arr) = vl.as_array_mut() {
        for v in arr {
            let Some(l) = index
                .as_array()
                .and_then(|ls| ls.iter().find(|l| l["id"] == v["id"]))
            else {
                continue;
            };
            for k in ["minzoom", "maxzoom"] {
                if let Some(z) = l.get(k).filter(|z| z.is_u64()) {
                    v[k] = z.clone();
                }
            }
        }
    }
    vl
}

/// The TCP peer, when the server runs with connect info.
pub(crate) type Peer = Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>;

pub(crate) fn peer_ip(p: &Peer) -> Option<std::net::IpAddr> {
    p.as_ref().map(|axum::Extension(c)| c.0.ip())
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TilesetEntry {
    #[serde(flatten)]
    pub tileset: Tileset,
    /// TileJSON 3.0.0 document.
    pub tilejson: String,
    /// `{z}/{x}/{y}` template.
    pub tiles: String,
    /// The PMTiles file (range requests).
    pub pmtiles: String,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TilesParams {
    /// Opaque cursor from `links.next`.
    #[param(example = "AAAAAAAAAAAiNDIi")]
    pub cursor: Option<String>,
    /// Page size, 1–500 (default 100).
    #[param(default = 100, minimum = 1, maximum = 500, example = 100)]
    pub limit: Option<i64>,
}

/// Vector tilesets
///
/// The built tilesets (the newest build of each), ordered by id, as a cursor-paged collection
/// (`meta.page.total` is the number of tilesets): id, content hash (`sha16`), zoom range, bounds,
/// layers, the datasets drawn, and the TileJSON, tile template and PMTiles file URLs. Each layer
/// names its dataset and counts its features exactly by geometry type (`geometry_types`, with
/// `Multi*` folded into point, line or polygon) and by `kind` (`geometry_types_by_kind`), as the
/// build wrote them.
#[utoipa::path(get, path = "/v2/tiles", tag = "features", operation_id = "tiles", params(TilesParams),
    responses((status = 200, description = "A page of tilesets", body = Envelope<Vec<TilesetEntry>>),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn tiles_index(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<TilesParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let limit =
        page_limit(p.limit, 100, 500).map_err(|e| e.with_version(cat.data_version.clone()))?;
    let sets = listed_sets(&cat, &tileset_index(&st).await?);
    let out: Vec<TilesetEntry> = sets
        .iter()
        .map(|t| TilesetEntry {
            tilejson: format!("/v2/tiles/{}.json", t.id),
            tiles: format!(
                "/v2/tiles/{}/{{z}}/{{x}}/{{y}}.{}",
                t.id,
                if t.id == lanka_export::dem::DEM {
                    "png"
                } else {
                    "mvt"
                }
            ),
            pmtiles: format!("/dl/tiles/{}/{}.pmtiles", t.id, t.sha16),
            tileset: Tileset {
                bounds: t
                    .bounds
                    .as_ref()
                    .map(|b| b.iter().map(|x| collection::r6(*x)).collect()),
                ..t.clone()
            },
        })
        .collect();
    let (out, pm) = collection::slice(&uri, out, p.cursor.as_deref(), limit)?;
    let meta = cat.meta_for(
        out.iter()
            .flat_map(|t| t.tileset.dataset_ids.iter().map(String::as_str)),
        Vec::new(),
    );
    let built = listing_hash(&sets);
    crate::respond_page_with(
        &headers,
        &uri,
        out,
        meta,
        pm,
        crate::CACHE_FLOATING,
        Some(built),
    )
}

/// What the `/v2/tiles` ETag hashes besides the dsvs: a tile build changes the listing (a new
/// file, the layer index of a byte-identical one, its `built_at`) without changing a dsv, so every
/// listed build is hashed whole, as it is served.
fn listing_hash(sets: &[Tileset]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for t in sets {
        std::hash::Hash::hash(&serde_json::to_vec(t).unwrap_or_default(), &mut h);
    }
    std::hash::Hasher::finish(&h)
}

/// The tilesets `/v2/tiles` lists: those with no withdrawn dataset (a
/// tileset that carries one answers 410 until rebuilt without it).
fn listed_sets(cat: &lanka_core::Catalog, sets: &[Tileset]) -> Vec<Tileset> {
    sets.iter()
        .filter(|t| t.dataset_ids.iter().all(|d| !cat.withdrawn.contains_key(d)))
        .cloned()
        .collect()
}

/// TileJSON
///
/// The TileJSON 3.0.0 document of a tileset: absolute tile URLs on the origin the client called,
/// zoom range, bounds, centre, attribution, `vector_layers` with each layer's real zoom range (raster
/// DEM tilesets: `encoding`, `tileSize`), the PMTiles file and the datasets drawn (`lanka`). Not
/// wrapped in the envelope (TileJSON is a standard document); the ETag is the tileset's content hash.
/// 410 `withdrawn` while the tileset still draws a withdrawn dataset.
#[utoipa::path(get, path = "/v2/tiles/{tileset}.json", tag = "features", operation_id = "tilejson",
    params(("tileset" = String, Path, description = "Tileset id (`id` in `/v2/tiles`).", example = "admin"),
           crate::NoParams),
    responses((status = 200, description = "TileJSON 3.0.0", body = Object),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 410, response = Gone),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn tilejson(
    State(st): State<AppState>,
    Path(file): Path<String>,
    StrictQuery(_none): StrictQuery<crate::NoParams>,
    headers: HeaderMap,
    peer: Peer,
) -> ApiResult {
    let Some(id) = file.strip_suffix(".json") else {
        return Err(ApiError::code(
            ProblemCode::NotFound,
            "No such route: /v2/tiles/{tileset}.json or /v2/tiles/{tileset}/{z}/{x}/{y}.mvt.",
        ));
    };
    let t = find_set(&st, id).await?;
    let etag = format!("\"{}-tilejson\"", t.sha16);
    if let Some(r) = crate::not_modified(&headers, &etag, CACHE_TILE) {
        return Ok(r);
    }
    let pm = open_archive(&store_root(&st).join(&t.path))?;
    let meta = pm.metadata().unwrap_or_default();
    let h = &pm.header;
    let base = {
        let h = |n: &str| headers.get(n).and_then(|v| v.to_str().ok());
        let cat = st.catalog();
        lanka_core::PublicBase::global().absolute_origin_for(
            peer_ip(&peer),
            h("x-forwarded-proto"),
            h("x-forwarded-host"),
            h("host"),
            cat.profile
                .as_deref()
                .map(|p| p.spec.site.base_url.as_str()),
        )
    };
    let raster = h.tile_type != 1;
    let ext = if raster { "png" } else { "mvt" };
    let mut doc = serde_json::json!({
        "tilejson": "3.0.0",
        "name": t.id,
        "version": t.sha16,
        "scheme": "xyz",
        "tiles": [format!("{base}/v2/tiles/{}/{{z}}/{{x}}/{{y}}.{ext}", t.id)],
        "minzoom": h.min_zoom,
        "maxzoom": h.max_zoom,
        "bounds": h.bounds,
        "center": [h.center[0], h.center[1], h.center_zoom],
        "attribution": t.attribution,
        "vector_layers": vector_layers(meta.get("vector_layers"), &t.layers),
        "pmtiles": format!("{base}/dl/tiles/{}/{}.pmtiles", t.id, t.sha16),
        "lanka": { "layers": t.layers, "datasets": t.dataset_ids, "built_at": t.built_at },
    });
    if raster {
        // raster-dem (WP-27 `dem`): MapLibre reads `encoding` and `tileSize`.
        doc["tileSize"] = serde_json::json!(256);
        doc["format"] = serde_json::json!("png");
        doc["encoding"] = meta
            .get("encoding")
            .cloned()
            .unwrap_or(serde_json::json!("terrarium"));
        if let Some(o) = doc.as_object_mut() {
            o.remove("vector_layers");
        }
    }
    crate::with_cache(axum::Json(doc).into_response(), &etag, CACHE_TILE)
}

/// Vector tile
///
/// One Mapbox Vector Tile of a tileset, read from its PMTiles archive and sent as stored (gzip,
/// `Content-Encoding: gzip`); a raster tileset (`dem`) serves PNG under the same template (`.png`).
/// 204 when the archive has no tile there. A zoom outside the archive's range is 404 `not_found`
/// with `X-Tileset-Maxzoom`: set `minzoom`/`maxzoom` from the TileJSON and over-zoom. Cached by the
/// tileset's content hash (`X-Tileset-Version`).
#[utoipa::path(get, path = "/v2/tiles/{tileset}/{z}/{x}/{y}.mvt", tag = "features", operation_id = "vector_tile",
    params(("tileset" = String, Path, description = "Tileset id.", example = "admin"),
           ("z" = u8, Path, description = "Zoom.", example = 8),
           ("x" = u64, Path, description = "Column.", example = 190),
           ("y" = String, Path, description = "Row with its extension: `.mvt` (also `.pbf`, `.png`).", example = "123.mvt"),
           crate::NoParams),
    responses((status = 200, description = "The tile", content((Vec<u8> = "application/vnd.mapbox-vector-tile"), (Vec<u8> = "image/png"))),
              (status = 204, description = "No tile at this position"),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 410, response = Gone),
              (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn tile(
    State(st): State<AppState>,
    Path((tileset, z, x, y)): Path<(String, String, String, String)>,
    StrictQuery(_none): StrictQuery<crate::NoParams>,
    headers: HeaderMap,
) -> ApiResult {
    let y = y
        .strip_suffix(".mvt")
        .or_else(|| y.strip_suffix(".pbf"))
        .or_else(|| y.strip_suffix(".png"))
        .unwrap_or(&y);
    let (Ok(z), Ok(x), Ok(y)) = (z.parse::<u8>(), x.parse::<u64>(), y.parse::<u64>()) else {
        return Err(ApiError::invalid_param(
            "z",
            "tile coordinates must be integers: /{z}/{x}/{y}.mvt",
        ));
    };
    let t = find_set(&st, &tileset).await?;
    let etag = format!("\"{}-{z}-{x}-{y}\"", t.sha16);
    if let Some(r) = crate::not_modified(&headers, &etag, CACHE_TILE) {
        return Ok(r);
    }
    let pm = open_archive(&store_root(&st).join(&t.path))?;
    // Beyond the archive's zoom range there is never a tile: say so (with the
    // range) instead of an empty 204, which a client that did not read the
    // TileJSON takes for "no data here" and draws nothing (WP-27: the empty
    // admin tiles of the merge smoke test were z13+ requests against a z0–12
    // tileset). Clients set `minzoom`/`maxzoom` from the TileJSON and over-zoom.
    if z < pm.header.min_zoom || z > pm.header.max_zoom {
        let mut e = ApiError::code(
            ProblemCode::NotFound,
            format!(
                "Tileset {tileset} has zooms {}–{}; over-zoom z{} (TileJSON /v2/tiles/{tileset}.json).",
                pm.header.min_zoom, pm.header.max_zoom, pm.header.max_zoom
            ),
        )
        .into_response();
        e.headers_mut().insert(
            "x-tileset-maxzoom",
            HeaderValue::from(u16::from(pm.header.max_zoom)),
        );
        e.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(CACHE_TILE));
        return Ok(e);
    }
    let enc = pm.header.tile_compression.content_encoding();
    let content_type = match pm.header.tile_type {
        2 => "image/png",
        3 => "image/jpeg",
        4 => "image/webp",
        _ => "application/vnd.mapbox-vector-tile",
    };
    let data = tokio::task::spawn_blocking(move || pm.tile(z, x, y))
        .await
        .map_err(|_| ApiError::internal("tile read"))?
        .map_err(|e| {
            tracing::error!(error = %e, "reading tile");
            ApiError::internal("tile read")
        })?;
    let mut res = match data {
        None => StatusCode::NO_CONTENT.into_response(),
        Some(b) => {
            let mut r = b.into_response();
            r.headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
            if let Some(e) = enc {
                r.headers_mut()
                    .insert(header::CONTENT_ENCODING, HeaderValue::from_static(e));
            }
            r
        }
    };
    res.headers_mut().insert(
        "x-tileset-version",
        HeaderValue::from_str(&t.sha16).unwrap_or(HeaderValue::from_static("0")),
    );
    crate::with_cache(res, &etag, CACHE_TILE)
}

/// `bytes=a-b` | `bytes=a-` | `bytes=-n` → `[start, end]` inclusive.
fn parse_range(h: &str, len: u64) -> Option<(u64, u64)> {
    let spec = h.strip_prefix("bytes=")?;
    if spec.contains(',') || len == 0 {
        return None;
    }
    let (a, b) = spec.split_once('-')?;
    let (start, end) = match (a.trim(), b.trim()) {
        ("", n) => {
            let n: u64 = n.parse().ok()?;
            (len.saturating_sub(n), len - 1)
        }
        (s, "") => (s.parse().ok()?, len - 1),
        (s, e) => (s.parse().ok()?, e.parse::<u64>().ok()?.min(len - 1)),
    };
    (start <= end && start < len).then_some((start, end))
}

/// PMTiles file
///
/// A tileset's PMTiles archive (`pmtiles` in `/v2/tiles` and the TileJSON), immutable by name
/// (`<sha16>.pmtiles`, the content hash), with single HTTP range requests (`Range: bytes=a-b` →
/// 206 with `Content-Range`; an unsatisfiable range → 416). Production serves this path from nginx
/// with the same semantics. 404 `not_found` for any other file name.
#[utoipa::path(get, path = "/dl/tiles/{tileset}/{file}", tag = "features", operation_id = "pmtiles_file",
    params(("tileset" = String, Path, description = "Tileset id.", example = "admin"),
           ("file" = String, Path, description = "`<sha16>.pmtiles`: the 16 hex digits of the build's content hash.", example = "0123456789abcdef.pmtiles"),
           ("Range" = Option<String>, Header, description = "One byte range, `bytes=a-b`, `bytes=a-` or `bytes=-n`.", example = "bytes=0-16383"),
           crate::NoParams),
    responses((status = 200, description = "The whole file", content((Vec<u8> = "application/vnd.pmtiles"))),
              (status = 206, description = "The requested byte range (`Content-Range`)", content((Vec<u8> = "application/vnd.pmtiles"))),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed),
              (status = 416, description = "Range not satisfiable (`Content-Range: bytes */<length>`)"),
              (status = 500, response = InternalError)))]
async fn pmtiles_file(
    State(st): State<AppState>,
    Path((tileset, file)): Path<(String, String)>,
    StrictQuery(_none): StrictQuery<crate::NoParams>,
    headers: HeaderMap,
) -> ApiResult {
    let not_found = || ApiError::code(ProblemCode::NotFound, "No such tileset file.");
    let sha16 = file.strip_suffix(".pmtiles").ok_or_else(not_found)?;
    let safe_name = tileset
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !(sha16.len() == 16 && sha16.bytes().all(|b| b.is_ascii_hexdigit()) && safe_name) {
        return Err(not_found());
    }
    if let Some(t) = tileset_index(&st).await?.iter().find(|t| t.id == tileset) {
        check_withdrawn(&st, t)?;
    }
    let path = store_root(&st).join("tiles").join(&tileset).join(&file);
    let meta = tokio::fs::metadata(&path).await.map_err(|_| not_found())?;
    let len = meta.len();
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|r| parse_range(r, len));
    let etag = format!("\"{sha16}\"");
    let (status, start, end) = match range {
        None => (StatusCode::OK, 0, len.saturating_sub(1)),
        Some(Some((s, e))) => (StatusCode::PARTIAL_CONTENT, s, e),
        Some(None) => {
            let mut r = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            if let Ok(v) = HeaderValue::from_str(&format!("bytes */{len}")) {
                r.headers_mut().insert(header::CONTENT_RANGE, v);
            }
            return Ok(r);
        }
    };
    let n = if len == 0 { 0 } else { end - start + 1 };
    let body = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
        use std::os::unix::fs::FileExt;
        let f = std::fs::File::open(&path)?;
        let mut b = vec![0u8; usize::try_from(n).unwrap_or(0)];
        f.read_exact_at(&mut b, start)?;
        Ok(b)
    })
    .await
    .map_err(|_| ApiError::internal("tile read"))?
    .map_err(|_| not_found())?;
    let mut res = (status, body).into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.pmtiles"),
    );
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    // Already compressed internally: keep the compression layer off ranges.
    h.insert(
        header::CONTENT_ENCODING,
        HeaderValue::from_static("identity"),
    );
    if status == StatusCode::PARTIAL_CONTENT
        && let Ok(v) = HeaderValue::from_str(&format!("bytes {start}-{end}/{len}"))
    {
        h.insert(header::CONTENT_RANGE, v);
    }
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(CACHE_FILE));
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;

    #[test]
    fn vector_layers_carry_the_layer_zoom_range() {
        let from_tiles = serde_json::json!([
            {"id": "adm3", "minzoom": 0, "maxzoom": 12, "fields": {}},
            {"id": "adm4", "minzoom": 0, "maxzoom": 12, "fields": {}},
            {"id": "other", "minzoom": 0, "maxzoom": 12, "fields": {}}
        ]);
        let index = serde_json::json!([
            {"id": "adm3", "minzoom": 6, "maxzoom": 12},
            {"id": "adm4", "minzoom": 9, "maxzoom": 12}
        ]);
        let v = vector_layers(Some(&from_tiles), &index);
        assert_eq!(v[0]["minzoom"], 6);
        assert_eq!(v[1]["minzoom"], 9);
        // an index without zooms (built before lanka-tiles-v2) leaves tippecanoe's
        assert_eq!(v[2]["minzoom"], 0);
    }
    use http_body_util::BodyExt;
    use lanka_core::Catalog;
    use tower::ServiceExt;

    /// The full router over a never-connected pool: these paths must answer
    /// without a database.
    async fn get(uri: &str) -> (StatusCode, serde_json::Value) {
        get_with(uri, |_| {}).await
    }

    async fn get_with(
        uri: &str,
        edit: impl FnOnce(&mut Catalog),
    ) -> (StatusCode, serde_json::Value) {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(Duration::from_millis(300))
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .expect("lazy pool");
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../registry");
        let profile = lanka_core::Profile::discover(&root)
            .and_then(lanka_core::Profile::load)
            .expect("profile");
        let mut cat = Catalog {
            profile: Some(Arc::new(profile)),
            ..Catalog::default()
        };
        edit(&mut cat);
        let state = AppState {
            pool,
            catalog: Arc::new(RwLock::new(Arc::new(cat))),
            started: Instant::now(),
            store_dir: None,
            backups_enabled: true,
            archived_collections: vec![lanka_core::health::DEFAULT_ARCHIVE_COLLECTION.to_owned()],
            app: None,
            grids: Arc::new(RwLock::new(Arc::new(crate::grids::GridSet::default()))),
            analysis: None,
        };
        let res = crate::router(state)
            .oneshot(
                axum::http::Request::get(uri)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        let status = res.status();
        let bytes = res.into_body().collect().await.expect("body").to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    #[tokio::test]
    async fn validation_happens_before_any_query() {
        for (uri, code) in [
            (
                "/v2/features/osm-pois-amenities?bbox=1,2",
                StatusCode::BAD_REQUEST,
            ),
            ("/v2/features/osm-pois-amenities", StatusCode::NOT_FOUND),
            (
                "/v2/features/osm-pois-amenities/node/1",
                StatusCode::NOT_FOUND,
            ),
            ("/v2/nearest?lon=80", StatusCode::BAD_REQUEST),
            ("/v2/nearest?lat=7&lon=80", StatusCode::BAD_REQUEST),
            ("/v2/tiles/admin/z/1/2.mvt", StatusCode::BAD_REQUEST),
            ("/v2/tiles/admin", StatusCode::NOT_FOUND),
            ("/dl/tiles/admin/not-a-hash.pmtiles", StatusCode::NOT_FOUND),
            (
                "/dl/tiles/..%2Fetc/0123456789abcdef.pmtiles",
                StatusCode::NOT_FOUND,
            ),
        ] {
            let (status, v) = get(uri).await;
            assert_eq!(status, code, "{uri}: {v}");
            assert!(v["code"].is_string(), "{uri}");
        }
    }

    fn tileset(id: &str, datasets: &[&str]) -> Tileset {
        Tileset {
            id: id.to_owned(),
            sha16: "0123456789abcdef".to_owned(),
            path: format!("tiles/{id}/0123456789abcdef.pmtiles"),
            bytes: 1,
            minzoom: 0,
            maxzoom: 12,
            bounds: None,
            layers: serde_json::json!([]),
            dataset_ids: datasets.iter().map(|d| (*d).to_owned()).collect(),
            attribution: None,
            built_at: chrono::Utc::now(),
        }
    }

    fn withdraw(cat: &mut Catalog) {
        cat.withdrawn.insert(
            "wd-feat".to_owned(),
            lanka_core::catalog::Withdrawal {
                at: chrono::Utc::now(),
                reason: "Source dropped".to_owned(),
            },
        );
        cat.withdrawn_indicators
            .insert("wd.stops".to_owned(), "wd-feat".to_owned());
    }

    #[test]
    fn the_tiles_listing_hash_changes_with_any_served_field_of_a_build() {
        let sets = [tileset("a", &["d"]), tileset("b", &["e"])];
        let base = listing_hash(&sets);
        assert_eq!(
            base,
            listing_hash(&sets.clone()),
            "stable for the same builds"
        );
        let mut rebuilt = sets.clone();
        rebuilt[1].built_at += chrono::Duration::seconds(1);
        assert_ne!(
            base,
            listing_hash(&rebuilt),
            "a rebuild of the same file at a new time"
        );
        let mut relayered = sets.clone();
        relayered[0].layers = serde_json::json!([{ "id": "a", "dataset": "d" }]);
        assert_ne!(base, listing_hash(&relayered), "a new layer index");
        let mut rehashed = sets.clone();
        rehashed[0].sha16 = "ffffffffffffffff".to_owned();
        assert_ne!(base, listing_hash(&rehashed), "a new file");
    }

    #[test]
    fn the_tiles_listing_leaves_out_every_tileset_with_a_withdrawn_dataset() {
        let sets = [
            tileset("own", &["wd-feat"]),
            tileset("shared-first", &["wd-feat", "wd-other"]),
            tileset("shared-last", &["wd-other", "wd-feat"]),
            tileset("live", &["wd-other"]),
            tileset("live-two", &["wd-other", "wd-geo"]),
            tileset("none", &[]),
        ];
        let ids = |cat: &Catalog| -> Vec<String> {
            listed_sets(cat, &sets).into_iter().map(|t| t.id).collect()
        };
        let mut cat = Catalog::default();
        assert_eq!(ids(&cat).len(), 6, "nothing withdrawn: all listed");
        withdraw(&mut cat);
        assert_eq!(ids(&cat), vec!["live", "live-two", "none"]);
    }

    #[tokio::test]
    async fn a_withdrawn_dataset_answers_410_and_its_tilesets_are_not_served() {
        // The tileset index is cached for 30 s: seed it (no database here).
        // Only ids no other test uses.
        *INDEX.write().expect("index") = Some(Index {
            at: Instant::now(),
            sets: Arc::new(vec![
                tileset("wd-feat", &["wd-feat"]),
                tileset("wd-shared", &["wd-other", "wd-feat"]),
                Tileset {
                    layers: serde_json::json!([{
                        "id": "water", "dataset": "wd-other", "fields": {}, "minzoom": 6, "maxzoom": 14,
                        "features": 750,
                        "geometry_types": {"point": 0, "line": 2, "polygon": 748},
                        "geometry_types_by_kind": {
                            "reservoir": {"point": 0, "line": 0, "polygon": 748},
                            "river": {"point": 0, "line": 2, "polygon": 0}
                        }
                    }]),
                    ..tileset("wd-other", &["wd-other"])
                },
                // the terrain tileset's raster layer, as `lanka tiles build` writes it
                Tileset {
                    layers: serde_json::json!([{
                        "id": "wd-dem", "dataset": "wd-other", "encoding": "terrarium",
                        "grid_layer": "terrain.elevation", "period": "2021", "tiles": 1365
                    }]),
                    ..tileset("wd-dem", &["wd-other"])
                },
            ]),
        });
        for uri in [
            "/v2/datasets/wd-feat",
            "/v2/datasets/wd-feat/attribution",
            "/v2/datasets/wd-feat/versions",
            "/v2/indicators/wd.stops",
            "/v2/indicators/wd.stops/coverage",
            "/v2/features/wd-feat",
            "/v2/features/wd-feat/node/1",
            "/v2/features/wd-feat/points",
            "/v2/nearest?lat=7&lon=80&dataset=wd-feat",
            "/v2/indicators/wd.stops/series?geo=LK",
            "/v2/indicators/wd.stops/map?level=1",
            "/v2/frame?indicators=wd.stops&level=1",
            "/v2/tiles/wd-feat.json",
            "/v2/tiles/wd-feat/7/1/2.mvt",
            "/v2/tiles/wd-shared.json",
            "/dl/tiles/wd-feat/0123456789abcdef.pmtiles",
        ] {
            let (status, v) = get_with(uri, withdraw).await;
            assert_eq!(status, StatusCode::GONE, "{uri}: {v}");
            assert_eq!(v["code"], "withdrawn", "{uri}: {v}");
            let m = v["detail"].as_str().unwrap_or_default();
            assert!(m.contains("Source dropped"), "{uri}: {m}");
        }
        // The tileset index leaves out every tileset with a withdrawn dataset.
        let (status, v) = get_with("/v2/tiles", withdraw).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let ids: Vec<&str> = v["data"]
            .as_array()
            .expect("data")
            .iter()
            .filter_map(|t| t["id"].as_str())
            .collect();
        assert_eq!(ids, vec!["wd-other", "wd-dem"], "{v}");
        // Each listed tileset, raster or vector, is the documented `TilesetEntry`.
        let (_, doc) = get("/v2/openapi.json").await;
        let schema = serde_json::json!({
            "$ref": "#/components/schemas/TilesetEntry",
            "components": doc["components"],
        });
        let valid = jsonschema::draft202012::new(&schema).expect("the schema compiles");
        for t in v["data"].as_array().expect("data") {
            let errors: Vec<String> = valid
                .iter_errors(t)
                .map(|e| format!("{e} at {}", e.instance_path()))
                .collect();
            assert!(errors.is_empty(), "{}: {errors:?}", t["id"]);
        }
        // ...and the schema bites: a layer that is neither kind is not one.
        let mut odd = v["data"][1].clone();
        odd["layers"] = serde_json::json!([{"id": "wd-dem", "dataset": "wd-other"}]);
        assert!(!valid.is_valid(&odd), "{odd}");
        // Each layer carries the counts the build wrote.
        let water = v["data"][0]["layers"][0].clone();
        assert_eq!(water["geometry_types"]["polygon"], 748, "{v}");
        assert_eq!(
            water["geometry_types_by_kind"]["reservoir"]["polygon"], 748,
            "{v}"
        );
        // Restored (not in the withdrawn map): its tileset is listed again.
        let (_, v) = get("/v2/tiles").await;
        assert_eq!(v["data"].as_array().map(Vec::len), Some(4), "{v}");
        // Not withdrawn, not known: still 404.
        let (status, _) = get_with("/v2/datasets/wd-unknown", withdraw).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn openapi_lists_the_feature_routes() {
        let (status, v) = get("/v2/openapi.json").await;
        assert_eq!(status, StatusCode::OK);
        for p in [
            "/v2/features/{dataset}",
            "/v2/features/{dataset}/{key}",
            "/v2/nearest",
            "/v2/tiles",
            "/v2/tiles/{tileset}.json",
            "/v2/tiles/{tileset}/{z}/{x}/{y}.mvt",
        ] {
            assert!(v["paths"].get(p).is_some(), "missing {p}");
        }
    }

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-126", 1000), Some((0, 126)));
        assert_eq!(parse_range("bytes=900-", 1000), Some((900, 999)));
        assert_eq!(parse_range("bytes=-100", 1000), Some((900, 999)));
        assert_eq!(parse_range("bytes=990-5000", 1000), Some((990, 999)));
        assert_eq!(parse_range("bytes=1000-", 1000), None);
        assert_eq!(parse_range("bytes=5-1", 1000), None);
        assert_eq!(parse_range("bytes=0-1,5-6", 1000), None);
        assert_eq!(parse_range("items=0-1", 1000), None);
    }
}

#[cfg(test)]
mod db_tests {
    use axum::http::StatusCode;

    use crate::collection::fixture::{self, FEATURES, follow, get, json};

    /// Features, the CSV and GeoJSON forms, nearest and the tileset index
    /// over a small database.
    #[tokio::test(flavor = "multi_thread")]
    async fn features_page_and_answer_in_every_format() {
        fixture::with_db("features", |pool| async move {
            let cat = fixture::seed(&pool).await;
            let app = crate::router(fixture::state(pool, cat, Default::default()));

            // a collection of FeatureCollections, followed to the end
            let pages = follow(&app, &format!("/v2/features/{FEATURES}?limit=3")).await;
            assert_eq!(pages.len(), 3);
            let keys: Vec<String> = pages
                .iter()
                .inspect(|p| {
                    assert_eq!(p["type"], "FeatureCollection");
                    assert!(p.get("next_cursor").is_none() && p.get("numberReturned").is_none());
                })
                .flat_map(|p| p["features"].as_array().expect("features").iter())
                .map(|f| f["id"].as_str().expect("id").to_owned())
                .collect();
            assert_eq!(keys.len(), 7);
            assert_eq!(keys[0], "node/1");
            // representative points carry at most 6 decimals
            let last = pages[2]["features"][0].clone();
            assert_eq!(last["properties"]["rep"], serde_json::json!([79.870123, 6.93]));
            // filters
            let pages = follow(&app, &format!("/v2/features/{FEATURES}?within=LK11&kind=school")).await;
            assert_eq!(pages[0]["features"].as_array().map(Vec::len), Some(2));
            // bare GeoJSON: paging and provenance in the headers
            let (s, h, b) = get(&app, &format!("/v2/features/{FEATURES}?limit=3&format=geojson")).await;
            assert_eq!(s, StatusCode::OK);
            assert_eq!(h["content-type"], "application/geo+json");
            let links: Vec<&str> = h.get_all("link").iter().filter_map(|v| v.to_str().ok()).collect();
            assert!(links.iter().any(|l| l.contains("rel=\"next\"") && l.contains("format=geojson")), "{links:?}");
            assert!(links.iter().any(|l| l.contains(&format!("</v2/datasets/{FEATURES}>; rel=\"describedby\""))));
            let v = json(&b);
            assert_eq!(v["type"], "FeatureCollection");
            assert!(v.get("data").is_none());
            // CSV: core columns, the dataset's fields, quoting
            let (s, h, b) = get(&app, &format!("/v2/features/{FEATURES}?format=csv")).await;
            assert_eq!(s, StatusCode::OK);
            assert_eq!(h["content-type"], "text/csv; charset=utf-8");
            let text = String::from_utf8(b).expect("utf8");
            let mut lines = text.lines();
            assert_eq!(
                lines.next(),
                Some("key,kind,name,name_si,name_ta,unit,unit_match,cell_id,flags,geometry_type,lon,lat,beds,note")
            );
            assert_eq!(text.lines().count(), 8);
            assert!(text.contains("node/1,hospital,General Hospital,,,LK11,contains,0,,Point,79.861,6.921,3000,"));
            assert!(text.contains("\"Ananda, College\""));
            assert!(text.contains("\"a \"\"quoted\"\" note\""));
            // 406 and the specific codes
            let (s, _, b) = get(&app, &format!("/v2/features/{FEATURES}?format=kml")).await;
            let v = json(&b);
            assert_eq!((s, v["code"].as_str()), (StatusCode::NOT_ACCEPTABLE, Some("not_acceptable")));
            assert_eq!(v["errors"][0]["valid"], serde_json::json!(["json", "geojson", "csv"]));
            let (s, _, b) = get(&app, "/v2/features/nope").await;
            let v = json(&b);
            assert_eq!((s, v["code"].as_str()), (StatusCode::NOT_FOUND, Some("unknown_dataset")));
            assert_eq!(v["errors"][0]["valid"], serde_json::json!([FEATURES]));
            let (_, _, b) = get(&app, &format!("/v2/features/{FEATURES}?within=LK19")).await;
            assert_eq!(json(&b)["code"], "unknown_area");
            let (s, _, b) = get(&app, &format!("/v2/features/{FEATURES}/way/6")).await;
            assert_eq!((s, json(&b)["data"]["properties"]["unit"].as_str()), (StatusCode::OK, Some("LK21")));
            let (s, _, b) = get(&app, &format!("/v2/features/{FEATURES}/way/999")).await;
            assert_eq!((s, json(&b)["code"].as_str()), (StatusCode::NOT_FOUND, Some("unknown_feature")));
            let (_, _, b) = get(&app, &format!("/v2/features/{FEATURES}/way/6?x=1")).await;
            assert_eq!(json(&b)["code"], "unknown_parameter");

            // nearest: a collection of one page
            let (s, h, b) = get(&app, &format!("/v2/nearest?lat=6.921&lon=79.861&dataset={FEATURES}&limit=3")).await;
            assert_eq!(s, StatusCode::OK);
            let v = json(&b);
            assert_eq!(v["data"].as_array().map(Vec::len), Some(3));
            assert_eq!(v["data"][0]["id"], "node/1");
            assert_eq!(v["data"][0]["distance_m"], 0.0);
            assert_eq!(v["meta"]["page"]["returned"], 3);
            assert!(v["meta"]["page"]["total"].is_null());
            assert!(v["links"]["next"].is_null() && v["links"].get("next").is_some());
            assert!(h.get("link").is_none());
            for (uri, status, code) in [
                (format!("/v2/nearest?lat=6.9&lon=79.8&dataset={FEATURES}&radius_km=60"), StatusCode::BAD_REQUEST, "limit_exceeded"),
                (format!("/v2/nearest?lat=6.9&lon=79.8&dataset={FEATURES}&limit=51"), StatusCode::BAD_REQUEST, "invalid_parameter"),
                ("/v2/nearest?lat=6.9&lon=79.8&dataset=a,b,c,d,e,f,g,h,i".to_owned(), StatusCode::BAD_REQUEST, "limit_exceeded"),
                (format!("/v2/nearest?lat=0&lon=0&dataset={FEATURES}"), StatusCode::NOT_FOUND, "not_in_coverage"),
                ("/v2/nearest?lat=6.9&lon=79.8&dataset=nope".to_owned(), StatusCode::NOT_FOUND, "unknown_dataset"),
                ("/v2/nearest?lat=6.9&lon=79.8".to_owned(), StatusCode::BAD_REQUEST, "missing_parameter"),
            ] {
                let (s, _, b) = get(&app, &uri).await;
                assert_eq!((s, json(&b)["code"].as_str()), (status, Some(code)), "{uri}");
            }

            // the dataset record counts the current features exactly by
            // geometry type, in all and by kind (counted once per version)
            for _ in 0..2 {
                let (s, _, b) = get(&app, &format!("/v2/datasets/{FEATURES}")).await;
                let v = json(&b);
                assert_eq!(s, StatusCode::OK, "{v}");
                assert_eq!(v["data"]["geometry_types"], serde_json::json!({"point": 7, "line": 0, "polygon": 0}));
                assert_eq!(
                    v["data"]["geometry_types_by_kind"],
                    serde_json::json!({
                        "clinic": {"point": 2, "line": 0, "polygon": 0},
                        "hospital": {"point": 2, "line": 0, "polygon": 0},
                        "school": {"point": 3, "line": 0, "polygon": 0}
                    })
                );
            }

            // the tileset index is a collection (its process-wide cache may
            // hold the sets another test registered)
            let (s, _, b) = get(&app, "/v2/tiles").await;
            let v = json(&b);
            assert_eq!(s, StatusCode::OK);
            assert!(v["meta"]["page"]["total"].is_u64(), "{v}");
            assert!(v["data"].is_array(), "{v}");
        })
        .await;
    }
}
