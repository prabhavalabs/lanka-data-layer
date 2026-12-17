//! Data and query endpoints (06 §2.1), over `lanka_core::{rows, compare,
//! aggregate, lookup, pin}`:
//!
//! | Route | |
//! |---|---|
//! | `GET /v2/data` · `GET /v2/r/{data_version}/data` | long-form observations, cursor-paged; `json` · `csv` · `parquet` |
//! | `POST /v2/query` | the same request as a JSON body (long geography lists), ≤ 5,000 rows, unpaged |
//! | `GET /v2/compare` | 2–25 areas × 1–8 indicators with ranks within the level |
//! | `GET /v2/aggregate` | one indicator rolled up by admin ancestor, dimension, period |
//! | `GET /v2/lookup` | universal lookup: coordinates, postal code, p-code, name |
//! | `GET /v2/r/{data_version}/indicators/{id}/series` · `…/map` | series and map pinned to a release |
//!
//! Versioned URLs (06 §2.2): unpinned series, map, data and frame responses
//! carry `Link: </v2/r/<data_version>/…>; rel="permalink"`; `?as_of=YYYY-MM-DD`
//! on them answers 302 to the pinned URL of the last release on or before
//! that date. Pinned responses are cached for a day.

use std::collections::BTreeMap;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use lanka_core::aggregate::{self, AggFn, AggregateQuery, AggregateRow};
use lanka_core::compare::{self, CompareQuery, Comparison};
use lanka_core::envelope::{Link, PageMeta};
use lanka_core::lookup::{self, LookupItem, LookupQuery};
use lanka_core::pin::{self, Versions};
use lanka_core::query::{self, MapQuery, SeriesQuery};
use lanka_core::rows::{self, DataPos, DataQuery, DataRow};
use lanka_core::{Catalog, Envelope, Meta, ProblemCode, ProblemItem};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, OpenApi, ToSchema};

use crate::openapi::{
    BadRequest, InternalError, MethodNotAllowed, NotAcceptable, NotFound, Unavailable,
};
use crate::{
    ApiError, ApiResult, AppState, CACHE_FLOATING, CACHE_PINNED, MapParams, NoParams, SeriesParams,
    StrictQuery, decode_cursor, encode_cursor, etag_of, frame_codec, not_modified, path_and_query,
    respond_cached, respond_page, with_boundaries, with_cache,
};

#[derive(OpenApi)]
#[openapi(
    paths(data, data_release, query_post, compare_areas, aggregate_handler, lookup_handler,
          series_release, map_release),
    components(schemas(DataRow, QueryBody, Comparison, AggregateRow, LookupItem)),
    tags((name = "data", description = "Observations as tables: slices, queries, comparisons, aggregates"))
)]
pub struct DataDoc;

/// The GET routes (under the `/v2` CORS policy).
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/data", get(data))
        .route("/v2/r/{data_version}/data", get(data_release))
        .route("/v2/compare", get(compare_areas))
        .route("/v2/aggregate", get(aggregate_handler))
        .route("/v2/lookup", get(lookup_handler))
        .route(
            "/v2/r/{data_version}/indicators/{id}/series",
            get(series_release),
        )
        .route("/v2/r/{data_version}/indicators/{id}/map", get(map_release))
}

/// `POST /v2/query` (its own CORS policy allows POST).
pub fn post_routes() -> Router<AppState> {
    Router::new().route("/v2/query", post(query_post))
}

// ───────────────────────────── shared ──────────────────────────────────────

fn err(cat: &Catalog, e: lanka_core::CoreError) -> ApiError {
    ApiError::from(e).with_version(cat.data_version.clone())
}

/// `meta` for the datasets read under `v` (pinned: that release's versions).
fn meta_at<'a>(
    cat: &Catalog,
    v: &Versions,
    datasets: impl IntoIterator<Item = &'a str>,
    next: Vec<Link>,
) -> Meta {
    let ds: Vec<&str> = datasets.into_iter().collect();
    let mut m = cat.meta_for(ds.iter().copied(), next);
    if v.is_pinned() {
        m.data_version.clone_from(&v.data_version);
        m.dataset_versions = v.refs(ds.iter().copied());
    }
    m
}

/// The pinned form of an unpinned `/v2/…` path and query (no cursor:
/// cursors are bound to their path).
fn pinned_path(pq: &str, dv: &str) -> String {
    let pq = lanka_core::cursor::with_cursor(pq, None);
    match pq.strip_prefix("/v2/") {
        Some(rest) => format!("/v2/r/{dv}/{rest}"),
        None => pq,
    }
}

/// Adds `Link: <pinned>; rel="permalink"` to an unpinned response.
pub(crate) fn permalink(res: &mut Response, cat: &Catalog, uri: &Uri) {
    if let Some(dv) = cat.data_version.as_deref() {
        let href = pinned_path(&path_and_query(uri), dv);
        if let Ok(v) = HeaderValue::from_str(&format!("<{href}>; rel=\"permalink\"")) {
            res.headers_mut().append(header::LINK, v);
        }
    }
}

/// `?as_of=` on an unpinned URL: 302 to the pinned URL of the last release
/// on or before that date (without `as_of` and `cursor`).
pub(crate) async fn as_of_redirect(st: &AppState, uri: &Uri, as_of: &str) -> ApiResult {
    let cat = st.catalog();
    let date = pin::parse_as_of(as_of).map_err(|e| err(&cat, e))?;
    let dv = pin::release_as_of(&st.pool, date)
        .await
        .map_err(|e| err(&cat, e))?;
    let kept: Vec<&str> = uri
        .query()
        .unwrap_or_default()
        .split('&')
        .filter(|kv| !kv.is_empty() && !matches!(kv.split('=').next(), Some("as_of" | "cursor")))
        .collect();
    let pq = if kept.is_empty() {
        uri.path().to_owned()
    } else {
        format!("{}?{}", uri.path(), kept.join("&"))
    };
    let location = pinned_path(&pq, &dv);
    let mut res = StatusCode::FOUND.into_response();
    let h = res.headers_mut();
    h.insert(
        header::LOCATION,
        HeaderValue::from_str(&location).map_err(ApiError::internal)?,
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(CACHE_FLOATING),
    );
    Ok(res)
}

/// `as_of` is for unpinned URLs only.
fn no_as_of_when_pinned(release: Option<&String>, as_of: Option<&String>) -> Result<(), ApiError> {
    if release.is_some() && as_of.is_some() {
        return Err(ApiError::code(
            ProblemCode::InvalidQuery,
            "`as_of` resolves an unpinned URL to a release; this URL is already pinned.",
        )
        .with_item(ProblemItem::new("as_of", "not taken by pinned URLs")));
    }
    Ok(())
}

/// The representation from `format`, else `Accept`; 406 for one not offered.
pub(crate) fn negotiate(
    format: Option<&str>,
    headers: &HeaderMap,
    offered: &[&'static str],
) -> Result<&'static str, ApiError> {
    if let Some(f) = format.map(str::trim).filter(|f| !f.is_empty()) {
        return offered.iter().copied().find(|o| *o == f).ok_or_else(|| {
            ApiError::code(
                ProblemCode::NotAcceptable,
                format!(
                    "format \"{f}\" is not offered here; valid values: {}",
                    offered.join(" | ")
                ),
            )
            .with_item(
                ProblemItem::new("format", "not offered by this endpoint")
                    .suggest(f, offered.iter().copied()),
            )
        });
    }
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    for (mime, f) in [
        ("text/csv", "csv"),
        ("application/vnd.apache.parquet", "parquet"),
        ("application/x-parquet", "parquet"),
        ("application/vnd.apache.arrow.stream", "arrow"),
    ] {
        if accept.contains(mime) && offered.contains(&f) {
            return Ok(f);
        }
    }
    Ok("json")
}

fn parse_level(v: Option<&str>) -> Result<Option<i16>, ApiError> {
    match v.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(l) => l
            .parse()
            .map(Some)
            .map_err(|_| ApiError::invalid_param("level", "level must be an integer 0..4")),
    }
}

fn check_lang(lang: Option<&str>) -> Result<(), ApiError> {
    match lang {
        None | Some("en" | "si" | "ta") => Ok(()),
        Some(l) => Err(ApiError::code(
            ProblemCode::InvalidParameter,
            format!("`lang={l}`: valid values are en, si, ta."),
        )
        .with_item(
            ProblemItem::new("lang", "not a served language").suggest(l, ["en", "si", "ta"]),
        )),
    }
}

/// A non-JSON body with the contract headers of ADR 0030 §7: paging
/// (`Link: rel="next"`, `X-Total-Count`), `rel="describedby"` per dataset,
/// the release, ETag and caching.
#[allow(clippy::too_many_arguments)]
fn file_response(
    headers: &HeaderMap,
    uri: &Uri,
    meta: &Meta,
    page: Option<&PageMeta>,
    body: Vec<u8>,
    ctype: &'static str,
    cache: &'static str,
) -> ApiResult {
    let etag = etag_of(uri, meta);
    if let Some(r) = not_modified(headers, &etag, cache) {
        return Ok(r);
    }
    let mut res = body.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ctype));
    if let Some(p) = page {
        lanka_core::http::paging_headers(h, &path_and_query(uri), p);
    }
    if let Some(v) = meta
        .data_version
        .as_deref()
        .and_then(|v| HeaderValue::from_str(v).ok())
    {
        h.insert("x-data-version", v);
    }
    for d in &meta.dataset_versions {
        lanka_core::http::described_by(h, &format!("/v2/datasets/{}", d.dataset));
    }
    with_cache(res, &etag, cache)
}

const CSV: &str = "text/csv; charset=utf-8; header=present";

// ───────────────────────────── /v2/data ────────────────────────────────────

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DataParams {
    /// Comma-separated indicator ids (at most 8). Give this or `dataset`.
    #[param(example = "census24.pop_total,census24.sex_ratio")]
    pub indicators: Option<String>,
    /// Every indicator of this dataset (instead of `indicators`).
    #[param(example = "dcs-census-2024-population")]
    pub dataset: Option<String>,
    /// Comma-separated geography codes (at most 25; p-codes or `scheme:code`), or `level`; neither =
    /// every geography.
    #[param(example = "LK11,LK12")]
    pub geo: Option<String>,
    /// Admin level 0 (national) … 4 (GN division): every unit of the level (instead of `geo`).
    #[param(minimum = 0, maximum = 4, example = "2")]
    pub level: Option<String>,
    /// With `level`: only units below this p-code.
    #[param(example = "LK1")]
    pub parent: Option<String>,
    /// First period (inclusive): YYYY, YYYY-Qn, YYYY-MM or YYYY-MM-DD.
    #[param(example = "2012")]
    pub from: Option<String>,
    /// Last period (inclusive, compared by period start).
    #[param(example = "2024")]
    pub to: Option<String>,
    /// Dimension codes `key:code,…` (the canonical `key=code;…` is accepted too). An indicator
    /// with these dimensions keeps those codes and the total of its other dimensions; default:
    /// every combination.
    #[param(example = "sex:female")]
    pub dims: Option<String>,
    /// Comma-separated columns (default all): indicator, geo, geo_name, geo_level, period, dims,
    /// value, unit, unit_mult, lo, hi, basis, status, obs_id.
    #[param(example = "geo,period,value")]
    pub fields: Option<String>,
    /// Comma-separated sort keys of indicator, geo, period, value; `-` descending (default
    /// `indicator,geo,period`; ties by dims and observation id; nulls last).
    #[param(example = "-value")]
    pub sort: Option<String>,
    /// `json` (default) | `csv` (RFC 4180) | `parquet`; or `Accept`.
    #[param(default = "json", example = "csv")]
    pub format: Option<String>,
    /// Page size, 1–10,000.
    #[param(default = 1000, minimum = 1, maximum = 10000, example = 1000)]
    pub limit: Option<i64>,
    /// Opaque cursor from `links.next`.
    #[param(example = "AAAAAAAAAAAiNDIi")]
    pub cursor: Option<String>,
    /// `YYYY-MM-DD`: redirect (302) to this URL pinned to the last release on or before that
    /// date. Not taken by `/v2/r/{data_version}/…`.
    #[param(example = "2026-12-01")]
    pub as_of: Option<String>,
    /// `en` | `si` | `ta`: the language of `geo_name` (English fallback).
    #[param(default = "en", example = "si")]
    pub lang: Option<String>,
}

fn data_query(p: &DataParams, max_geos: usize) -> Result<DataQuery, ApiError> {
    Ok(DataQuery {
        dataset: p.dataset.clone().filter(|s| !s.trim().is_empty()),
        indicators: crate::split_list(p.indicators.as_deref()),
        geos: crate::split_list(p.geo.as_deref()),
        level: parse_level(p.level.as_deref())?,
        parent: p.parent.clone().filter(|s| !s.trim().is_empty()),
        from: p.from.clone().filter(|s| !s.trim().is_empty()),
        to: p.to.clone().filter(|s| !s.trim().is_empty()),
        dims: p.dims.clone().filter(|s| !s.trim().is_empty()),
        sort: Vec::new(),
        lang: p.lang.clone(),
        max_geos,
    })
}

/// `links.related`: the bulk files of the datasets read (larger pulls).
fn bulk_links(datasets: &[String]) -> Vec<Link> {
    datasets
        .iter()
        .take(4)
        .map(|d| {
            Link::new("bulk", format!("/dl/datasets/{d}/latest/data.parquet"))
                .titled(format!("Every row of {d} (Parquet)"))
        })
        .collect()
}

async fn data_response(
    st: &AppState,
    release: Option<String>,
    p: DataParams,
    headers: &HeaderMap,
    uri: &Uri,
) -> ApiResult {
    let cat = st.catalog();
    no_as_of_when_pinned(release.as_ref(), p.as_of.as_ref())?;
    if let Some(a) = p.as_of.as_deref() {
        return as_of_redirect(st, uri, a).await;
    }
    let dv = || cat.data_version.clone();
    check_lang(p.lang.as_deref())?;
    let format = negotiate(p.format.as_deref(), headers, &["json", "csv", "parquet"])
        .map_err(|e| e.with_version(dv()))?;
    let limit =
        lanka_core::http::page_limit(p.limit, rows::DEFAULT_DATA_LIMIT, rows::MAX_DATA_LIMIT)?;
    let pos: Option<DataPos> = decode_cursor(uri, p.cursor.as_deref())?;
    let fields = rows::parse_fields(p.fields.as_deref()).map_err(|e| err(&cat, e))?;
    let mut q = data_query(&p, rows::MAX_DATA_GEOS)?;
    q.sort = rows::parse_sort(p.sort.as_deref()).map_err(|e| err(&cat, e))?;
    let v = Versions::resolve(&st.pool, &cat, release.as_deref())
        .await
        .map_err(|e| err(&cat, e))?;
    let page = rows::data_page(&st.pool, &cat, &q, &v, pos.as_ref(), limit, true)
        .await
        .map_err(|e| err(&cat, e))?;
    let next = page.next.as_ref().map(|n| encode_cursor(uri, n));
    let meta = meta_at(
        &cat,
        &v,
        page.datasets.iter().map(String::as_str),
        bulk_links(&page.datasets),
    );
    let pm = PageMeta::new(limit, page.rows.len(), page.total, next);
    let cache = if v.is_pinned() {
        CACHE_PINNED
    } else {
        CACHE_FLOATING
    };
    let mut res = match format {
        "csv" => file_response(
            headers,
            uri,
            &meta,
            Some(&pm),
            rows::to_csv(&page.rows, &fields).into_bytes(),
            CSV,
            cache,
        )?,
        "parquet" => file_response(
            headers,
            uri,
            &meta,
            Some(&pm),
            frame_codec::rows_parquet(&page.rows, &fields, &meta)
                .map_err(|e| ApiError::internal(format!("parquet encode: {e}")))?,
            frame_codec::PARQUET,
            cache,
        )?,
        _ => {
            let items: Vec<serde_json::Value> =
                page.rows.iter().map(|r| r.project(&fields)).collect();
            respond_page(headers, uri, items, meta, pm, cache)?
        }
    };
    if !v.is_pinned() {
        permalink(&mut res, &cat, uri);
    }
    Ok(res)
}

/// Observations as a table
///
/// The general tabular slice: observations of up to 8 indicators (or every indicator of one
/// `dataset`) for up to 25 geographies (`geo`), every unit of one admin `level` (optionally
/// under `parent`) or, with neither, every geography, in long form — one row per observation with `indicator, geo, geo_name,
/// geo_level, period, dims, value, unit, unit_mult, lo, hi, basis, status, obs_id`. Values are
/// rounded (no float noise); missing values are null. Filters: `from`/`to` (inclusive),
/// `dims=key:code,…` (an indicator with those dimensions keeps those codes and the total of its
/// other dimensions; omitted = every combination). `fields=` selects columns, `sort=` orders
/// (`indicator`, `geo`, `period`, `value`, `-` descending). Cursor-paged: `limit` 1–10,000
/// (default 1,000), follow `links.next`; `meta.page.total` is the full count up to 1,000,000.
/// Formats: `json` (default), `csv` (RFC 4180, header row; paging in `Link`/`X-Total-Count`,
/// provenance in `Link: rel="describedby"`), `parquet` (zstd; `ldl:meta` in the schema
/// metadata). For whole datasets use the bulk files in `links.related`. Unpinned responses carry
/// `Link: rel="permalink"`; `as_of=YYYY-MM-DD` redirects to the pinned URL. 400
/// `limit_exceeded` above 8 indicators or 25 geographies; 404 `unknown_indicator`,
/// `unknown_dataset`, `unknown_area`.
#[utoipa::path(get, path = "/v2/data", tag = "data", operation_id = "data", params(DataParams),
    responses((status = 200, description = "A page of rows (JSON envelope; CSV with `format=csv`; Parquet with `format=parquet`)",
               content((Envelope<Vec<DataRow>> = "application/json"), (String = "text/csv"),
                       (Vec<u8> = "application/vnd.apache.parquet"))),
              (status = 302, description = "`as_of`: the pinned URL of the release in `Location`"),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 406, response = NotAcceptable),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn data(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<DataParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    data_response(&st, None, p, &headers, &uri).await
}

/// Observations as a table, at a release
///
/// `/v2/data` pinned to a release (`data_version`): the rows that release served, cached for a
/// day. Same parameters (except `as_of`), formats and paging as `/v2/data`; 404
/// `unknown_release` for a release that does not exist.
#[utoipa::path(get, path = "/v2/r/{data_version}/data", tag = "data", operation_id = "data_release",
    params(("data_version" = String, Path, description = "Release id (YYYYMMDD.N)", example = "20261204.1"), DataParams),
    responses((status = 200, description = "A page of rows at that release",
               content((Envelope<Vec<DataRow>> = "application/json"), (String = "text/csv"),
                       (Vec<u8> = "application/vnd.apache.parquet"))),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 406, response = NotAcceptable),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn data_release(
    State(st): State<AppState>,
    Path(data_version): Path<String>,
    StrictQuery(p): StrictQuery<DataParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    pin::check_data_version(&data_version).map_err(ApiError::from)?;
    data_response(&st, Some(data_version), p, &headers, &uri).await
}

// ───────────────────────────── POST /v2/query ──────────────────────────────

/// The body of `POST /v2/query`: the parameters of `GET /v2/data` as JSON.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct QueryBody {
    /// Indicator ids (at most 8). Give this or `dataset`.
    #[schema(example = json!(["census24.pop_total"]))]
    pub indicators: Option<Vec<String>>,
    /// Every indicator of this dataset.
    pub dataset: Option<String>,
    /// Geography codes (at most 1,000), or `level`; neither = every geography.
    #[schema(example = json!(["LK11", "LK12", "LK13"]))]
    pub geo: Option<Vec<String>>,
    /// Admin level 0–4 (instead of `geo`).
    #[schema(minimum = 0, maximum = 4)]
    pub level: Option<i16>,
    /// With `level`: only units below this p-code.
    pub parent: Option<String>,
    /// First period (inclusive).
    #[schema(example = "2012")]
    pub from: Option<String>,
    /// Last period (inclusive).
    #[schema(example = "2024")]
    pub to: Option<String>,
    /// Dimension codes, e.g. `{"sex": "female"}` (as `dims` of `/v2/data`).
    #[schema(example = json!({"sex": "female"}))]
    pub dims: Option<BTreeMap<String, String>>,
    /// Columns (default all).
    #[schema(example = json!(["geo", "period", "value"]))]
    pub fields: Option<Vec<String>>,
    /// Sort keys (`indicator`, `geo`, `period`, `value`; `-` descending).
    #[schema(example = json!(["-value"]))]
    pub sort: Option<Vec<String>>,
    /// `json` (default) | `csv` | `parquet`.
    #[schema(example = "json")]
    pub format: Option<String>,
    /// `en` | `si` | `ta` for `geo_name`.
    #[schema(example = "en")]
    pub lang: Option<String>,
}

fn invalid_body(msg: impl Into<String>) -> ApiError {
    ApiError::code(ProblemCode::InvalidBody, msg)
}

/// Query observations (JSON body)
///
/// The request of `GET /v2/data` as a JSON body (`Content-Type: application/json`, else 415
/// `unsupported_media_type`), for geography lists too long for a URL: `geo` takes up to 1,000
/// codes. Members: `indicators` or `dataset`; `geo` or `level` (+ `parent`); `from`, `to`;
/// `dims` (an object, `{"sex": "female"}`); `fields`; `sort`; `format` (`json` | `csv` |
/// `parquet`); `lang`. Unknown members or a body that is not JSON → 400 `invalid_body`. The
/// answer is the whole result in one page (same shape as `/v2/data`), at most 5,000 rows:
/// larger results are 400 `limit_exceeded` (page through `GET /v2/data` or use the bulk files).
/// Not cached.
#[utoipa::path(post, path = "/v2/query", tag = "data", operation_id = "query",
    params(NoParams),
    request_body(content = QueryBody, content_type = "application/json", description = "The query"),
    responses((status = 200, description = "Every matching row (≤ 5,000)",
               content((Envelope<Vec<DataRow>> = "application/json"), (String = "text/csv"),
                       (Vec<u8> = "application/vnd.apache.parquet"))),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 406, response = NotAcceptable),
              (status = 415, description = "`unsupported_media_type`: the body is not `application/json`",
               body = lanka_core::Problem, content_type = "application/problem+json"),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn query_post(
    State(st): State<AppState>,
    StrictQuery(_none): StrictQuery<NoParams>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> ApiResult {
    let cat = st.catalog();
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|m| {
            let m = m.trim().to_ascii_lowercase();
            m == "application/json" || (m.starts_with("application/") && m.ends_with("+json"))
        });
    if !json {
        return Err(ApiError::code(
            ProblemCode::UnsupportedMediaType,
            "POST /v2/query takes a JSON body: send `Content-Type: application/json`.",
        ));
    }
    let b: QueryBody = serde_json::from_slice(&body).map_err(|e| {
        invalid_body(format!("The body is not a valid query: {e}."))
            .with_item(ProblemItem::new("body", e.to_string()))
    })?;
    check_lang(b.lang.as_deref())?;
    let format = negotiate(b.format.as_deref(), &headers, &["json", "csv", "parquet"])?;
    let join = |v: &Option<Vec<String>>| v.as_ref().map(|x| x.join(","));
    let fields = rows::parse_fields(join(&b.fields).as_deref()).map_err(|e| err(&cat, e))?;
    let dims = b.dims.as_ref().map(|d| {
        d.iter()
            .map(|(k, v)| format!("{k}:{v}"))
            .collect::<Vec<_>>()
            .join(",")
    });
    let q = DataQuery {
        dataset: b.dataset.clone(),
        indicators: b.indicators.clone().unwrap_or_default(),
        geos: b.geo.clone().unwrap_or_default(),
        level: b.level,
        parent: b.parent.clone(),
        from: b.from.clone(),
        to: b.to.clone(),
        dims,
        sort: rows::parse_sort(join(&b.sort).as_deref()).map_err(|e| err(&cat, e))?,
        lang: b.lang.clone(),
        max_geos: rows::MAX_QUERY_GEOS,
    };
    let v = Versions::current(&cat);
    let page = rows::data_page(&st.pool, &cat, &q, &v, None, rows::MAX_QUERY_ROWS, true)
        .await
        .map_err(|e| err(&cat, e))?;
    if page.next.is_some() {
        let total = page
            .total
            .map_or_else(|| "over 1,000,000".to_owned(), |t| t.to_string());
        return Err(ApiError::code(
            ProblemCode::LimitExceeded,
            format!(
                "The result has {total} rows; POST /v2/query returns at most {}. Page through GET /v2/data, or use the bulk files.",
                rows::MAX_QUERY_ROWS
            ),
        )
        .with_item(
            ProblemItem::general(format!("at most {} rows", rows::MAX_QUERY_ROWS))
                .extra("maximum", serde_json::json!(rows::MAX_QUERY_ROWS))
                .extra("total", serde_json::json!(page.total))
                .extra("alternative", serde_json::json!("/v2/data"))
                .extra(
                    "bulk",
                    serde_json::json!(
                        page.datasets
                            .iter()
                            .map(|d| format!("/dl/datasets/{d}/latest/data.parquet"))
                            .collect::<Vec<_>>()
                    ),
                ),
        )
        .with_version(cat.data_version.clone()));
    }
    let meta = meta_at(
        &cat,
        &v,
        page.datasets.iter().map(String::as_str),
        bulk_links(&page.datasets),
    );
    let pm = PageMeta::new(rows::MAX_QUERY_ROWS, page.rows.len(), page.total, None);
    let mut res = match format {
        "csv" | "parquet" => {
            let (body, ctype) = if format == "csv" {
                (rows::to_csv(&page.rows, &fields).into_bytes(), CSV)
            } else {
                (
                    frame_codec::rows_parquet(&page.rows, &fields, &meta)
                        .map_err(|e| ApiError::internal(format!("parquet encode: {e}")))?,
                    frame_codec::PARQUET,
                )
            };
            let mut r = body.into_response();
            let h = r.headers_mut();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ctype));
            lanka_core::http::paging_headers(h, &path_and_query(&uri), &pm);
            for d in &meta.dataset_versions {
                lanka_core::http::described_by(h, &format!("/v2/datasets/{}", d.dataset));
            }
            r
        }
        _ => {
            let items: Vec<serde_json::Value> =
                page.rows.iter().map(|r| r.project(&fields)).collect();
            crate::page_response(&uri, items, meta, pm)
        }
    };
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}

// ───────────────────────────── /v2/compare ─────────────────────────────────

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CompareParams {
    /// Comma-separated p-codes, 2–25 (ranks are given when they share a level).
    #[param(example = "LK11,LK21,LK31")]
    pub geo: Option<String>,
    /// Comma-separated indicator ids, 1–8.
    #[param(example = "census24.pop_total,census24.sex_ratio")]
    pub indicators: Option<String>,
    /// One period for every area; default: each area's latest.
    #[param(example = "2024")]
    pub period: Option<String>,
    /// Dimension codes `key:code,…` (the canonical `key=code;…` is accepted too); default: every
    /// combination (at most 6 per indicator).
    #[param(example = "sex:total")]
    pub dims: Option<String>,
}

/// Compare areas
///
/// Side-by-side values of 2–25 areas on 1–8 indicators: for every (indicator, dims, area) the
/// latest value (or the value in `period`) with its rank among every unit of the areas' level in
/// that period (`rank` 1 = highest, `of` = units with a value). `data.rows` is the matrix in long
/// form, ordered by indicator, dims and area as requested; `data.geos` and `data.indicators`
/// label it; `data.notes` says what is missing. Ranks are null when the areas are at different
/// levels. At most 6 dimension combinations per indicator (filter with `dims`). 400
/// `limit_exceeded` outside 2–25 areas or 1–8 indicators; 404 `unknown_area`,
/// `unknown_indicator`.
#[utoipa::path(get, path = "/v2/compare", tag = "data", operation_id = "compare", params(CompareParams),
    responses((status = 200, description = "The comparison", body = Envelope<Comparison>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn compare_areas(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<CompareParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let q = CompareQuery {
        geos: crate::split_list(p.geo.as_deref()),
        indicators: crate::split_list(p.indicators.as_deref()),
        period: p.period.filter(|s| !s.trim().is_empty()),
        dims: p.dims.filter(|s| !s.trim().is_empty()),
    };
    let c = compare::compare(&st.pool, &cat, &q)
        .await
        .map_err(|e| err(&cat, e))?;
    let mut next: Vec<Link> = Vec::new();
    if let Some(i) = c.indicators.first() {
        let geos: Vec<&str> = c.geos.iter().map(|g| g.geo.as_str()).collect();
        next.push(Link::new(
            "series",
            format!("/v2/indicators/{}/series?geo={}", i.id, geos.join(",")),
        ));
    }
    if let Some(g) = c.geos.first() {
        next.push(Link::new("area", format!("/v2/areas/{}", g.geo)));
    }
    let meta = cat.meta_for(
        with_boundaries(&cat, c.datasets.iter().map(String::as_str)),
        next,
    );
    respond_cached(&headers, &uri, c, meta, CACHE_FLOATING)
}

// ───────────────────────────── /v2/aggregate ───────────────────────────────

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AggregateParams {
    /// Indicator id. Required.
    #[param(example = "census24.pop_total")]
    pub indicator: Option<String>,
    /// Admin level of the observations aggregated, 0–4. Required.
    #[param(minimum = 0, maximum = 4, example = "3")]
    pub level: Option<String>,
    /// Only units below this p-code.
    #[param(example = "LK1")]
    pub parent: Option<String>,
    /// Comma list of groupings: `adm<N>` (one admin level at or above `level`: roll units up to
    /// their ancestors), `period`, and dimension ids. Default: one total.
    #[param(example = "adm2,sex")]
    pub group_by: Option<String>,
    /// `sum` | `mean` | `min` | `max` | `count`. Required. `sum` needs an additive indicator
    /// (`measure_type` count or sum); `mean` is unweighted.
    #[serde(rename = "fn")]
    #[param(example = "sum")]
    pub func: Option<String>,
    /// First period (inclusive). Without `period` in `group_by` the latest period in range is used.
    #[param(example = "2012")]
    pub from: Option<String>,
    /// Last period (inclusive).
    #[param(example = "2024")]
    pub to: Option<String>,
    /// Dimension codes `key:code,…` to keep (the canonical `key=code;…` is accepted too); other
    /// ungrouped dimensions use their total code.
    #[param(example = "sex:female")]
    pub dims: Option<String>,
    /// Page size, 1–10,000.
    #[param(default = 1000, minimum = 1, maximum = 10000, example = 1000)]
    pub limit: Option<i64>,
    /// Opaque cursor from `links.next`.
    #[param(example = "AAAAAAAAAAAiNDIi")]
    pub cursor: Option<String>,
    /// `en` | `si` | `ta`: the language of `geo_name`.
    #[param(default = "en", example = "en")]
    pub lang: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct AggPos {
    o: usize,
}

/// Aggregate an indicator
///
/// Groups and totals one indicator's observations: the units of `level` (under `parent`) rolled
/// up to their ancestors at a coarser level (`group_by=adm1`, `adm2`, …) and/or grouped by
/// dimension codes and `period`, with `fn=sum|mean|min|max|count`. Each item is one group: `geo`
/// (the ancestor, null when units are not grouped), `period`, `dims` (grouped codes plus the
/// codes held fixed), `value` (rounded), `n` (values aggregated), `missing`. Dimensions neither
/// grouped nor filtered use their total code, so totals and their parts are never added
/// together. Without `period` in `group_by` the latest period (within `from`/`to`) is used.
/// Summing a rate, share, ratio, mean, index, score, rank or category is refused: 400
/// `invalid_query` explaining why (sum the numerator and denominator instead); `mean` is the
/// unweighted mean of the units. Paged: `limit` 1–10,000 (default 1,000), `meta.page.total`
/// is the number of groups.
#[utoipa::path(get, path = "/v2/aggregate", tag = "data", operation_id = "aggregate", params(AggregateParams),
    responses((status = 200, description = "A page of groups", body = Envelope<Vec<AggregateRow>>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn aggregate_handler(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<AggregateParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    check_lang(p.lang.as_deref())?;
    let limit =
        lanka_core::http::page_limit(p.limit, rows::DEFAULT_DATA_LIMIT, rows::MAX_DATA_LIMIT)?;
    let pos: Option<AggPos> = decode_cursor(&uri, p.cursor.as_deref())?;
    let Some(indicator) = p.indicator.filter(|s| !s.trim().is_empty()) else {
        return Err(ApiError::missing_param(
            "indicator",
            "indicator is required",
        ));
    };
    let Some(level) = parse_level(p.level.as_deref())? else {
        return Err(ApiError::missing_param("level", "level is required (0..4)"));
    };
    let func = p
        .func
        .as_deref()
        .map(AggFn::parse)
        .transpose()
        .map_err(|e| err(&cat, e))?;
    let q = AggregateQuery {
        indicator,
        level,
        parent: p.parent,
        group_by: crate::split_list(p.group_by.as_deref()),
        func,
        from: p.from,
        to: p.to,
        dims: p.dims,
        lang: p.lang,
    };
    let v = Versions::current(&cat);
    let a = aggregate::aggregate(&st.pool, &cat, &q, &v)
        .await
        .map_err(|e| err(&cat, e))?;
    let total = a.rows.len();
    let start = pos.map_or(0, |p| p.o).min(total);
    let end = (start + limit as usize).min(total);
    let items: Vec<AggregateRow> = a.rows[start..end].to_vec();
    let next = (end < total).then(|| encode_cursor(&uri, &AggPos { o: end }));
    let meta = cat.meta_for(with_boundaries(&cat, [a.dataset.as_str()]), Vec::new());
    respond_page(
        &headers,
        &uri,
        items,
        meta,
        PageMeta::new(limit, end - start, Some(total as u64), next),
        CACHE_FLOATING,
    )
}

// ───────────────────────────── /v2/lookup ──────────────────────────────────

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LookupParams {
    /// A place name (English, Sinhala or Tamil), a 5-digit postal code, a p-code, or `lat,lon`. Required.
    #[param(example = "Nugegoda")]
    pub q: Option<String>,
    /// Most candidates: 1–25 (default 8); with `suggest`, 1–10 (default 10).
    #[param(default = 8, minimum = 1, maximum = 25, example = 8)]
    pub limit: Option<i64>,
    /// `1` | `true`: type-ahead mode (at most 10 items, no ancestors).
    #[param(default = "0", example = "1")]
    pub suggest: Option<String>,
    /// `en` | `si` | `ta`: the language of `label` and `sublabel`.
    #[param(default = "en", example = "en")]
    pub lang: Option<String>,
}

/// Universal lookup
///
/// Classifies `q` and answers from the matching source: a coordinate pair (`6.9271,79.8612`,
/// `6.93° N, 79.84° E`) → the unit containing it (404 `not_in_coverage` outside the country);
/// five digits → the points of the GeoNames postal-code dataset with that code and their units;
/// a p-code → that unit (404 `unknown_area` when none); anything else → fuzzy admin-unit name
/// search in English, Sinhala and Tamil, best first. `data` is the list of candidates, best
/// first; each carries `kind` (the classification: `coordinate` | `postal` | `pcode` | `name`),
/// the unit (`pcode`, `level`, `name_en` / `name_si` / `name_ta`, `ancestors`), `label` and
/// `sublabel` for display, `score` (0–1), `match_kind`, the point (`lat`, `lon`; the unit's
/// centroid for p-codes and names) and, for postal codes, `postal_code` and `place`; members
/// that do not apply are null. A postal code or name with no match is an empty list. One page
/// (`limit` 1–25, default 8; `meta.page.next_cursor` is always null). `suggest=1` is for
/// type-ahead: at most 10 results (default 10), no ancestors.
#[utoipa::path(get, path = "/v2/lookup", tag = "areas", operation_id = "lookup", params(LookupParams),
    responses((status = 200, description = "The candidates", body = Envelope<Vec<LookupItem>>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn lookup_handler(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<LookupParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    check_lang(p.lang.as_deref())?;
    let suggest = match p.suggest.as_deref().map(str::trim) {
        None | Some("" | "0" | "false") => false,
        Some("1" | "true") => true,
        Some(s) => {
            return Err(ApiError::invalid_param(
                "suggest",
                format!("suggest={s}: expected 1, true, 0 or false"),
            ));
        }
    };
    let r = lookup::lookup(
        &st.pool,
        &cat,
        &LookupQuery {
            q: p.q.unwrap_or_default(),
            limit: p.limit,
            suggest,
            lang: p.lang,
        },
    )
    .await
    .map_err(|e| err(&cat, e))?;
    let next: Vec<Link> = r
        .results
        .iter()
        .filter_map(|i| i.pcode.as_ref())
        .take(1)
        .map(|c| Link::new("area", format!("/v2/areas/{c}")))
        .collect();
    let meta = cat.meta_for(r.datasets.iter().map(String::as_str), next);
    let max = if suggest {
        lookup::MAX_SUGGEST
    } else {
        lookup::DEFAULT_LOOKUP
    };
    let limit = u32::try_from(p.limit.unwrap_or(max)).unwrap_or(25);
    let n = r.results.len();
    respond_page(
        &headers,
        &uri,
        r.results,
        meta,
        PageMeta::new(limit, n, Some(n as u64), None),
        CACHE_FLOATING,
    )
}

// ───────────────────────────── series / map ────────────────────────────────

/// A series as long-form rows (CSV).
fn series_rows(cat: &Catalog, s: &query::Series) -> Vec<DataRow> {
    let level = |code: &str| {
        cat.profile()
            .ok()
            .and_then(|p| p.admin.parse(code).ok())
            .map(|p| i16::from(p.level()))
    };
    let mut out = Vec::new();
    for l in &s.series {
        for p in &l.points {
            out.push(DataRow {
                indicator: s.indicator.id.clone(),
                geo: l.geo.clone(),
                geo_name: l.name.clone(),
                geo_level: level(&l.geo),
                period: p.period.clone(),
                dims: l.dims.clone(),
                value: p.value,
                unit: s.indicator.unit.clone(),
                unit_mult: s.indicator.unit_mult,
                lo: p.lo,
                hi: p.hi,
                basis: p.basis.clone(),
                status: p.status.clone(),
                obs_id: Some(p.obs_id),
            });
        }
    }
    out
}

/// A map as long-form rows (CSV); names from `geo.units`.
async fn map_rows(st: &AppState, m: &query::MapData) -> Result<Vec<DataRow>, ApiError> {
    let names = lanka_core::places::unit_names(&st.pool, &m.pcodes)
        .await
        .map_err(ApiError::from)?;
    Ok((0..m.pcodes.len())
        .map(|i| DataRow {
            indicator: m.indicator_id.clone(),
            geo: m.pcodes[i].clone(),
            geo_name: names.get(&m.pcodes[i]).cloned(),
            geo_level: Some(m.level),
            period: m.period.clone(),
            dims: m.dims.clone(),
            value: m.values[i],
            unit: m.unit.clone(),
            unit_mult: m.unit_mult,
            lo: m.lo[i],
            hi: m.hi[i],
            basis: m.basis[i].clone(),
            status: m.status[i].clone(),
            obs_id: None,
        })
        .collect())
}

/// `/v2/indicators/{id}/series` and its pinned form.
pub(crate) async fn series_response(
    st: &AppState,
    release: Option<String>,
    id: String,
    p: SeriesParams,
    headers: &HeaderMap,
    uri: &Uri,
) -> ApiResult {
    let cat = st.catalog();
    no_as_of_when_pinned(release.as_ref(), p.as_of.as_ref())?;
    if let Some(a) = p.as_of.as_deref() {
        return as_of_redirect(st, uri, a).await;
    }
    let format = negotiate(p.format.as_deref(), headers, &["json", "csv"])
        .map_err(|e| e.with_version(cat.data_version.clone()))?;
    let q = SeriesQuery {
        geos: crate::split_list(p.geo.as_deref()),
        from: p.from,
        to: p.to,
        dims: p.dims,
        labels: crate::include_labels(p.include.as_deref())
            .map_err(|e| e.with_version(cat.data_version.clone()))?,
    };
    let v = Versions::resolve(&st.pool, &cat, release.as_deref())
        .await
        .map_err(|e| err(&cat, e))?;
    let s = query::series_at(&st.pool, &cat, &id, &q, &v)
        .await
        .map_err(|e| err(&cat, e))?;
    let next = s
        .series
        .iter()
        .take(1)
        .filter_map(|l| l.points.last())
        .map(|pt| {
            Link::new(
                "provenance",
                format!("/v2/observations/{}/provenance", pt.obs_id),
            )
        })
        .collect();
    // a line completed from a roll-up cites the roll-up's dataset too
    let sources = s
        .series
        .iter()
        .filter_map(|line| line.source_dataset.as_deref());
    let meta = meta_at(
        &cat,
        &v,
        std::iter::once(s.indicator.dataset_id.as_str()).chain(sources),
        next,
    );
    let cache = if v.is_pinned() {
        CACHE_PINNED
    } else {
        CACHE_FLOATING
    };
    let mut res = if format == "csv" {
        let rows = series_rows(&cat, &s);
        file_response(
            headers,
            uri,
            &meta,
            None,
            rows::to_csv(&rows, &rows::FIELDS).into_bytes(),
            CSV,
            cache,
        )?
    } else {
        respond_cached(headers, uri, s, meta, cache)?
    };
    if !v.is_pinned() {
        permalink(&mut res, &cat, uri);
    }
    Ok(res)
}

/// `/v2/indicators/{id}/map` and its pinned form.
pub(crate) async fn map_response(
    st: &AppState,
    release: Option<String>,
    id: String,
    p: MapParams,
    headers: &HeaderMap,
    uri: &Uri,
) -> ApiResult {
    let cat = st.catalog();
    no_as_of_when_pinned(release.as_ref(), p.as_of.as_ref())?;
    if let Some(a) = p.as_of.as_deref() {
        return as_of_redirect(st, uri, a).await;
    }
    let format = negotiate(p.format.as_deref(), headers, &["json", "csv"])
        .map_err(|e| e.with_version(cat.data_version.clone()))?;
    let level = crate::parse_level(p.level.as_deref(), Some(2))?;
    let q = MapQuery {
        level,
        period: p.period,
        parent: p.parent,
        dims: p.dims,
    };
    let v = Versions::resolve(&st.pool, &cat, release.as_deref())
        .await
        .map_err(|e| err(&cat, e))?;
    let m = query::map_at(&st.pool, &cat, &id, &q, &v)
        .await
        .map_err(|e| err(&cat, e))?;
    let ds = with_boundaries(&cat, [m.dataset_id.as_str()]);
    let meta = meta_at(&cat, &v, ds, Vec::new());
    let cache = if v.is_pinned() {
        CACHE_PINNED
    } else {
        CACHE_FLOATING
    };
    let mut res = if format == "csv" {
        let rows = map_rows(st, &m).await?;
        file_response(
            headers,
            uri,
            &meta,
            None,
            rows::to_csv(&rows, &rows::FIELDS).into_bytes(),
            CSV,
            cache,
        )?
    } else {
        respond_cached(headers, uri, m, meta, cache)?
    };
    if !v.is_pinned() {
        permalink(&mut res, &cat, uri);
    }
    Ok(res)
}

/// Indicator time series at a release
///
/// `/v2/indicators/{id}/series` pinned to a release (`data_version`): the values that release
/// served, cached for a day. Same parameters (except `as_of`) and formats (`json`, `csv`); 404
/// `unknown_release` for a release that does not exist.
#[utoipa::path(get, path = "/v2/r/{data_version}/indicators/{id}/series", tag = "indicators",
    operation_id = "series_release",
    params(("data_version" = String, Path, description = "Release id (YYYYMMDD.N)", example = "20261204.1"),
           ("id" = String, Path, description = "Indicator id", example = "wdi.sp_pop_totl"), SeriesParams),
    responses((status = 200, description = "The series at that release (JSON envelope; CSV with `format=csv`)",
               content((Envelope<query::Series> = "application/json"), (String = "text/csv"))),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 406, response = NotAcceptable),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn series_release(
    State(st): State<AppState>,
    Path((data_version, id)): Path<(String, String)>,
    StrictQuery(p): StrictQuery<SeriesParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    pin::check_data_version(&data_version).map_err(ApiError::from)?;
    series_response(&st, Some(data_version), id, p, &headers, &uri).await
}

/// Choropleth data at a release
///
/// `/v2/indicators/{id}/map` pinned to a release (`data_version`), cached for a day. Same
/// parameters (except `as_of`) and formats (`json`, `csv`); 404 `unknown_release` for a release
/// that does not exist.
#[utoipa::path(get, path = "/v2/r/{data_version}/indicators/{id}/map", tag = "indicators",
    operation_id = "indicator_map_release",
    params(("data_version" = String, Path, description = "Release id (YYYYMMDD.N)", example = "20261204.1"),
           ("id" = String, Path, description = "Indicator id", example = "census24.pop_total"), MapParams),
    responses((status = 200, description = "The map arrays at that release (JSON envelope; CSV with `format=csv`)",
               content((Envelope<query::MapData> = "application/json"), (String = "text/csv"))),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 406, response = NotAcceptable),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn map_release(
    State(st): State<AppState>,
    Path((data_version, id)): Path<(String, String)>,
    StrictQuery(p): StrictQuery<MapParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    pin::check_data_version(&data_version).map_err(ApiError::from)?;
    map_response(&st, Some(data_version), id, p, &headers, &uri).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_paths_drop_the_cursor() {
        assert_eq!(
            pinned_path("/v2/data?geo=LK11&cursor=abc&limit=5", "20261204.1"),
            "/v2/r/20261204.1/data?geo=LK11&limit=5"
        );
        assert_eq!(
            pinned_path("/v2/indicators/x/series?geo=LK", "20261204.1"),
            "/v2/r/20261204.1/indicators/x/series?geo=LK"
        );
    }

    #[test]
    fn formats_follow_the_parameter_then_accept() {
        let mut h = HeaderMap::new();
        let off = ["json", "csv", "parquet"];
        assert_eq!(negotiate(None, &h, &off).ok(), Some("json"));
        assert_eq!(negotiate(Some("csv"), &h, &off).ok(), Some("csv"));
        assert_eq!(
            negotiate(Some("xml"), &h, &off)
                .map_err(|e| e.problem_code())
                .err(),
            Some(ProblemCode::NotAcceptable)
        );
        h.insert(header::ACCEPT, HeaderValue::from_static("text/csv"));
        assert_eq!(negotiate(None, &h, &off).ok(), Some("csv"));
        assert_eq!(negotiate(None, &h, &["json"]).ok(), Some("json"));
    }
}
