//! The catalogue, its metadata, releases, changes and the machine-readable
//! guides (ADR 0030).
//!
//! | Route | Payload |
//! |---|---|
//! | `GET /v2` | API index: contract, release, links to everything below |
//! | `GET /v2/datasets` (alias `/v2/catalog`, deprecated) | the catalogue, cursor-paged, filtered, sorted |
//! | `GET /v2/datasets/{id}` | dataset card + citation, licence terms, related links |
//! | `GET /v2/datasets/{id}/attribution?format=text\|html\|json` | ready-made credit line |
//! | `GET /v2/datasets/{id}/versions` | released versions, newest first, paged |
//! | `GET /v2/indicators` · `/v2/indicators/{id}` | indicator list (paged) and definition |
//! | `GET /v2/themes` | DCAT themes with dataset and indicator counts |
//! | `GET /v2/releases` · `/{v}` · `/{v}/changelog` | releases, manifest, changelog |
//! | `GET /v2/changes` · `/v2/changes.atom` | datasets whose version changed, as JSON or Atom 1.0 |
//! | `GET /v2/llms.txt` | Markdown guide for AI agents, generated from OpenAPI + catalogue |
//! | `GET /v2/docs` | HTML reference rendering `/v2/openapi.json` (Redoc) |
//!
//! The pure logic lives in `lanka_core::catalogue` and `lanka_core::releases`
//! (shared with MCP, the CLI and the bulk-download exporter).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Uri, header};
use axum::response::IntoResponse;
use axum::routing::get;
use chrono::{DateTime, Utc};
use lanka_core::catalogue::{
    self, Attribution, CatalogEntry, Citation, DatasetFilter, IndicatorDetail, IndicatorFilter,
    IndicatorSummary, ListPosition, Published, ThemeInfo,
};
use lanka_core::changelog::{self, ReleaseChangelog};
use lanka_core::envelope::{Link, PageMeta};
use lanka_core::features::GeometryTypes;
use lanka_core::query::{self, DatasetCard};
use lanka_core::releases::{
    self, ChangePosition, DatasetChange, DatasetVersion, ReleaseDetail, ReleaseSummary,
};
use lanka_core::{Catalog, CoreError, Envelope, Meta, ProblemCode, ProblemItem};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::openapi::Deprecated;
use utoipa::{IntoParams, OpenApi, ToSchema};

use crate::openapi::{
    BadRequest, Gone, InternalError, MethodNotAllowed, NotAcceptable, NotFound, Unavailable,
};
use crate::{
    ApiError, ApiResult, AppState, CACHE_FLOATING, NoParams, StrictQuery, decode_cursor,
    encode_cursor, etag_of, not_modified, respond, respond_page, site_origin, with_cache,
};

#[derive(OpenApi)]
#[openapi(
    paths(
        api_index,
        datasets_list,
        catalog_alias,
        dataset,
        dataset_attribution,
        dataset_versions,
        indicators_list,
        indicator,
        themes,
        releases_list,
        release,
        release_changelog,
        changes,
        changes_atom,
        llms_txt,
        api_docs,
    ),
    tags((name = "releases", description = "Releases, their manifests and changelogs, and the change feed"))
)]
pub struct CatalogDoc;

/// The document of this module, with `/v2/catalog` marked deprecated.
#[must_use]
pub fn doc() -> utoipa::openapi::OpenApi {
    let mut d = CatalogDoc::openapi();
    if let Some(op) = d
        .paths
        .paths
        .get_mut("/v2/catalog")
        .and_then(|p| p.get.as_mut())
    {
        op.deprecated = Some(Deprecated::True);
    }
    d
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2", get(api_index))
        .route("/v2/datasets", get(datasets_list))
        .route("/v2/catalog", get(catalog_alias))
        .route("/v2/datasets/{id}", get(dataset))
        .route("/v2/datasets/{id}/attribution", get(dataset_attribution))
        .route("/v2/datasets/{id}/versions", get(dataset_versions))
        .route("/v2/indicators", get(indicators_list))
        .route("/v2/indicators/{id}", get(indicator))
        .route("/v2/themes", get(themes))
        .route("/v2/releases", get(releases_list))
        .route("/v2/releases/{data_version}", get(release))
        .route(
            "/v2/releases/{data_version}/changelog",
            get(release_changelog),
        )
        .route("/v2/changes", get(changes))
        .route("/v2/changes.atom", get(changes_atom))
        .route("/v2/llms.txt", get(llms_txt))
        .route("/v2/docs", get(api_docs))
}

fn fail(cat: &Catalog, e: CoreError) -> ApiError {
    ApiError::from(e).with_version(cat.data_version.clone())
}

/// A non-empty, trimmed value.
fn given(v: Option<&String>) -> Option<String> {
    v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

/// A body that is not an envelope (text, HTML, Atom, Markdown): body-hash
/// ETag, `Cache-Control`, 304 on `If-None-Match`.
fn respond_body(
    headers: &HeaderMap,
    content_type: &'static str,
    body: String,
    extra: impl FnOnce(&mut HeaderMap),
) -> ApiResult {
    let digest = Sha256::digest(body.as_bytes());
    let etag = format!("\"b-{}\"", hex::encode(&digest[..10]));
    if let Some(r) = not_modified(headers, &etag, CACHE_FLOATING) {
        return Ok(r);
    }
    let mut res = body.into_response();
    res.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    extra(res.headers_mut());
    with_cache(res, &etag, CACHE_FLOATING)
}

// ───────────────────────────── /v2/datasets ────────────────────────────────

const DATASETS_DEFAULT: u32 = 100;
const DATASETS_MAX: u32 = 500;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DatasetsParams {
    /// Words that must all appear in the title, the description, or an indicator id or label (case-insensitive).
    #[param(example = "population")]
    pub q: Option<String>,
    /// EU DCAT theme code of the dataset's sources: AGRI, ECON, EDUC, ENER, ENVI, GOVE, HEAL, INTR,
    /// JUST, REGI, SOCI, TECH, TRAN (see `/v2/themes`).
    #[param(example = "SOCI")]
    pub theme: Option<String>,
    /// Only datasets with an indicator published at this admin level: 0 (national) … 4, or `adm2`.
    #[param(example = "2")]
    pub level: Option<String>,
    /// Publication class: A | B | C.
    #[param(example = "A")]
    pub class: Option<String>,
    /// Only datasets with a source under a licence of this status: open | attribution |
    /// permission_unclear | restricted.
    #[param(example = "open")]
    pub licence_status: Option<String>,
    /// indicators | features | boundaries | grid | crosswalk | codelist.
    #[param(example = "indicators")]
    pub kind: Option<String>,
    /// `true` (default): datasets in the current release; `false`: registered but not released;
    /// `all`: the whole registry.
    #[param(default = "true", example = "all")]
    pub published: Option<String>,
    /// YYYY-MM-DD: only datasets whose current version was published on or after this day (UTC).
    #[param(example = "2026-11-01")]
    pub updated_since: Option<String>,
    /// Comma-separated keys `id`, `title`, `updated_at`; a leading `-` sorts descending. Default `id`.
    #[param(default = "id", example = "-updated_at,title")]
    pub sort: Option<String>,
    /// Comma-separated members to return (`id` is always kept): id, title, description, kind,
    /// publication_class, themes, levels, licences, licence_statuses, indicator_count, published,
    /// dsv, vintage, updated_at, time_from, time_to.
    #[param(example = "id,title,dsv")]
    pub fields: Option<String>,
    /// Opaque cursor from `links.next` of the previous page.
    #[param(example = "AAAAAAAAAAAiNDIi")]
    pub cursor: Option<String>,
    /// Page size, 1–500.
    #[param(default = 100, minimum = 1, maximum = 500, example = 100)]
    pub limit: Option<i64>,
}

/// The filters of a `/v2/datasets` request, validated.
fn dataset_filter(cat: &Catalog, p: &DatasetsParams) -> Result<DatasetFilter, CoreError> {
    let theme = match given(p.theme.as_ref()) {
        None => None,
        Some(t) => {
            let codes = catalogue::theme_codes(cat);
            let valid: Vec<&str> = codes.iter().map(String::as_str).collect();
            catalogue::parse_choice("theme", Some(&t), &valid)?
        }
    };
    Ok(DatasetFilter {
        q: given(p.q.as_ref()),
        theme,
        level: catalogue::parse_level("level", p.level.as_deref())?,
        publication_class: catalogue::parse_choice(
            "class",
            p.class.as_deref(),
            catalogue::PUBLICATION_CLASSES,
        )?,
        indicator_class: None,
        licence_status: catalogue::parse_choice(
            "licence_status",
            p.licence_status.as_deref(),
            catalogue::LICENCE_STATUSES,
        )?,
        kind: catalogue::parse_choice("kind", p.kind.as_deref(), catalogue::DATASET_KINDS)?,
        published: Published::parse(p.published.as_deref())?,
        updated_since: catalogue::parse_date("updated_since", p.updated_since.as_deref())?,
    })
}

async fn datasets_page(
    st: &AppState,
    p: DatasetsParams,
    headers: &HeaderMap,
    uri: &Uri,
) -> ApiResult {
    let cat = st.catalog();
    let limit = crate::page_limit(p.limit, DATASETS_DEFAULT, DATASETS_MAX)?;
    let f = dataset_filter(&cat, &p).map_err(|e| fail(&cat, e))?;
    let sort = catalogue::parse_sort(p.sort.as_deref(), catalogue::DATASET_SORT_KEYS)
        .map_err(|e| fail(&cat, e))?;
    let fields = catalogue::parse_fields(p.fields.as_deref(), catalogue::DATASET_FIELDS)
        .map_err(|e| fail(&cat, e))?;
    let pos: Option<ListPosition> = decode_cursor(uri, p.cursor.as_deref())?;
    let mut list = catalogue::datasets(&cat, &f);
    catalogue::sort_datasets(&mut list, &sort);
    let total = list.len();
    let (page, next) =
        catalogue::page_window(list, |e| e.id.as_str(), pos.as_ref(), limit as usize);
    let ids: Vec<&str> = page.iter().map(|e| e.id.as_str()).collect();
    let mut related = Vec::new();
    if let Some(first) = page.first() {
        related.push(Link::new("dataset", format!("/v2/datasets/{}", first.id)));
    }
    let meta = cat.meta_for(ids, related);
    let items = catalogue::project(&page, &fields).map_err(|e| fail(&cat, e))?;
    let next = next.map(|n| encode_cursor(uri, &n));
    let pm = PageMeta::new(limit, items.len(), Some(total as u64), next);
    respond_page(headers, uri, items, meta, pm, CACHE_FLOATING)
}

/// List datasets
///
/// The catalogue as a cursor-paged collection: every dataset of the current release by default
/// (`published=all` adds the registered but unreleased ones), with its themes, admin levels,
/// licences, current version and when it was last updated. Filters combine with AND; an unknown
/// filter value is 400 `invalid_parameter` listing the valid values. Ordered by `id` unless
/// `sort` says otherwise. Pages hold 100 items by default (at most 500); `meta.page.total` is the
/// full count. `fields=` trims each item to the members named. `meta.sources` and
/// `meta.licences` cite the datasets of the page.
#[utoipa::path(get, path = "/v2/datasets", tag = "catalog", operation_id = "list_datasets",
    params(DatasetsParams),
    responses((status = 200, description = "A page of datasets", body = Envelope<Vec<CatalogEntry>>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError)))]
async fn datasets_list(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<DatasetsParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    datasets_page(&st, p, &headers, &uri).await
}

/// List datasets (deprecated alias)
///
/// Deprecated alias of `GET /v2/datasets`: the same handler, parameters, paging and items. Use
/// `/v2/datasets`; this path stays for existing clients of `/v2`.
#[utoipa::path(get, path = "/v2/catalog", tag = "catalog", operation_id = "catalog",
    params(DatasetsParams),
    responses((status = 200, description = "A page of datasets", body = Envelope<Vec<CatalogEntry>>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError)))]
async fn catalog_alias(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<DatasetsParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    datasets_page(&st, p, &headers, &uri).await
}

// ───────────────────────────── /v2/datasets/{id} ───────────────────────────

/// The dataset card with its citation.
#[derive(Debug, Serialize, ToSchema)]
pub struct DatasetDetail {
    #[serde(flatten)]
    pub card: DatasetCard,
    /// A ready-made citation of the current version.
    pub citation: Citation,
    /// Features datasets: the current version's features by geometry type, exact (`Multi*` folded
    /// into point, line or polygon). Null for other datasets and before the first release.
    pub geometry_types: Option<GeometryTypes>,
    /// Features datasets: the same by feature `kind`. Null like `geometry_types`.
    pub geometry_types_by_kind: Option<BTreeMap<String, GeometryTypes>>,
}

/// Dataset card
///
/// Description, method, limits, sources, licences (with `terms_url` and `checked_on`, the date
/// the registry last verified the terms), indicators, current version, freshness and a
/// ready-made `citation` of one dataset; for a features dataset, its features counted by geometry
/// type, in all and by `kind` (`geometry_types`, `geometry_types_by_kind`). `links.related`
/// points at its data (`/v2/data`), bulk downloads (`/dl/datasets/{id}/latest/`), versions and
/// attribution. 404 `unknown_dataset` for an unknown id.
#[utoipa::path(get, path = "/v2/datasets/{id}", tag = "catalog", operation_id = "dataset",
    params(("id" = String, Path, description = "Dataset id", example = "wdi-lka"), NoParams),
    responses((status = 200, description = "The dataset card", body = Envelope<DatasetDetail>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 410, response = Gone),
              (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn dataset(
    State(st): State<AppState>,
    Path(id): Path<String>,
    StrictQuery(_none): StrictQuery<NoParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let card = query::dataset_card(&st.pool, &cat, &id)
        .await
        .map_err(|e| fail(&cat, e))?;
    let citation = catalogue::citation(&cat, &id, &site_origin(&cat)).map_err(|e| fail(&cat, e))?;
    let mut related = Vec::new();
    if let Some(i) = card.indicators.first() {
        related.push(Link::new(
            "series",
            format!("/v2/indicators/{}/series?geo=LK", i.id),
        ));
    }
    related.extend([
        Link::new("data", format!("/v2/data?dataset={id}")).titled("Rows of this dataset"),
        Link::new("downloads", format!("/dl/datasets/{id}/latest/"))
            .titled("Bulk files of the current version"),
        Link::new("versions", format!("/v2/datasets/{id}/versions")),
        Link::new("attribution", format!("/v2/datasets/{id}/attribution")),
    ]);
    let meta = cat.meta_for([id.as_str()], related);
    // a revalidation that matches answers before the geometry counts are read (or counted)
    if let Some(r) = crate::not_modified(
        &headers,
        &crate::etag_of(&uri, &meta),
        crate::CACHE_FLOATING,
    ) {
        return Ok(r);
    }
    let geometry = crate::features_api::geometry_of(&st, &cat, &id).await?;
    let detail = DatasetDetail {
        card,
        citation,
        geometry_types: geometry.as_ref().map(|g| g.geometry_types),
        geometry_types_by_kind: geometry.map(|g| g.geometry_types_by_kind.clone()),
    };
    respond(&headers, &uri, detail, meta)
}

// ───────────────────────────── attribution ─────────────────────────────────

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AttributionParams {
    /// `json` (default, the envelope), `text` (`text/plain`) or `html` (`text/html` fragment).
    /// Without `format`, `Accept: text/plain` or `text/html` selects those.
    #[param(default = "json", example = "text")]
    pub format: Option<String>,
}

/// Dataset attribution
///
/// The ready-made credit line of a dataset: each source's credit text with its licence (SPDX id
/// when known), then the dataset, its version, the release and its page. `format=text` and
/// `format=html` return the bare line (`text/plain`, or an HTML fragment with links) with
/// `Link: </v2/datasets/{id}>; rel="describedby"`; `json` returns the envelope with the line in
/// both forms and the sources. Other formats are 406 `not_acceptable`.
#[utoipa::path(get, path = "/v2/datasets/{id}/attribution", tag = "catalog", operation_id = "dataset_attribution",
    params(("id" = String, Path, description = "Dataset id", example = "wdi-lka"), AttributionParams),
    responses((status = 200, description = "The credit line",
               content((Envelope<Attribution> = "application/json"), (String = "text/plain"), (String = "text/html"))),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 406, response = NotAcceptable),
              (status = 500, response = InternalError)))]
async fn dataset_attribution(
    State(st): State<AppState>,
    Path(id): Path<String>,
    StrictQuery(p): StrictQuery<AttributionParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let format = match given(p.format.as_ref()) {
        Some(f) => f.to_ascii_lowercase(),
        None => {
            let accept = headers
                .get(header::ACCEPT)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            if accept.starts_with("text/plain") {
                "text".to_owned()
            } else if accept.starts_with("text/html") {
                "html".to_owned()
            } else {
                "json".to_owned()
            }
        }
    };
    if !matches!(format.as_str(), "json" | "text" | "html") {
        return Err(ApiError::code(
            ProblemCode::NotAcceptable,
            format!("format \"{format}\" is not offered here; valid values: json | text | html"),
        )
        .with_item(
            ProblemItem::new("format", "not offered by this endpoint")
                .suggest(&format, ["json", "text", "html"]),
        )
        .with_version(cat.data_version.clone()));
    }
    let a = catalogue::attribution(&cat, &id, &site_origin(&cat)).map_err(|e| fail(&cat, e))?;
    let described = format!("/v2/datasets/{id}");
    match format.as_str() {
        "text" => respond_body(&headers, "text/plain; charset=utf-8", a.text + "\n", |h| {
            lanka_core::http::described_by(h, &described);
        }),
        "html" => respond_body(&headers, "text/html; charset=utf-8", a.html, |h| {
            lanka_core::http::described_by(h, &described);
        }),
        _ => {
            let meta = cat.meta_for([id.as_str()], Vec::new());
            respond(&headers, &uri, a, meta)
        }
    }
}

// ───────────────────────────── versions ────────────────────────────────────

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct VersionsParams {
    /// Opaque cursor from `links.next` of the previous page.
    #[param(example = "AAAAAAAAAAAiNDIi")]
    pub cursor: Option<String>,
    /// Page size, 1–200.
    #[param(default = 50, minimum = 1, maximum = 200, example = 50)]
    pub limit: Option<i64>,
}

/// Dataset versions
///
/// Every released version of a dataset (published, superseded or withdrawn), newest first: dsv,
/// sequence number, vintage, status, row count, when it was published, the releases that carried
/// it and whether it is current. Cursor-paged (default 50, at most 200); `meta.page.total` is the
/// full count. Bulk files of a version: `/dl/datasets/{id}/{dsv}/`.
#[utoipa::path(get, path = "/v2/datasets/{id}/versions", tag = "catalog", operation_id = "dataset_versions",
    params(("id" = String, Path, description = "Dataset id", example = "wdi-lka"), VersionsParams),
    responses((status = 200, description = "A page of versions", body = Envelope<Vec<DatasetVersion>>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn dataset_versions(
    State(st): State<AppState>,
    Path(id): Path<String>,
    StrictQuery(p): StrictQuery<VersionsParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let limit = crate::page_limit(p.limit, 50, 200)?;
    let before: Option<i32> = decode_cursor(&uri, p.cursor.as_deref())?;
    let (rows, next, total) =
        releases::dataset_versions(&st.pool, &cat, &id, before, i64::from(limit))
            .await
            .map_err(|e| fail(&cat, e))?;
    let next = next.map(|s| encode_cursor(&uri, &s));
    let pm = PageMeta::new(limit, rows.len(), u64::try_from(total).ok(), next);
    let meta = cat.meta_for(
        [id.as_str()],
        vec![Link::new("dataset", format!("/v2/datasets/{id}"))],
    );
    respond_page(&headers, &uri, rows, meta, pm, CACHE_FLOATING)
}

// ───────────────────────────── indicators ──────────────────────────────────

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct IndicatorsParams {
    /// Words that must all appear in the id, the label or the dataset title (case-insensitive).
    #[param(example = "population")]
    pub q: Option<String>,
    /// Only indicators of this dataset.
    #[param(example = "dcs-census-2024-population")]
    pub dataset: Option<String>,
    /// Only indicators published at this admin level: 0 (national) … 4, or `adm2`.
    #[param(example = "2")]
    pub level: Option<String>,
    /// Indicator class: official | third_party | derived | estimated.
    #[param(example = "official")]
    pub class: Option<String>,
    /// EU DCAT theme code of the dataset's sources (see `/v2/themes`).
    #[param(example = "SOCI")]
    pub theme: Option<String>,
    /// `true` (default): indicators of released datasets; `false`: of unreleased ones; `all`: both.
    #[param(default = "true", example = "all")]
    pub published: Option<String>,
    /// Opaque cursor from `links.next` of the previous page.
    #[param(example = "AAAAAAAAAAAiNDIi")]
    pub cursor: Option<String>,
    /// Page size, 1–500.
    #[param(default = 100, minimum = 1, maximum = 500, example = 100)]
    pub limit: Option<i64>,
}

/// List indicators
///
/// Every indicator of the current release by default, in id order, as a cursor-paged collection
/// (100 per page, at most 500; `meta.page.total` is the full count): label, unit, class, admin
/// levels, dimension names, frequency, aggregation rule, themes and dataset. An unknown filter
/// value is 400 `invalid_parameter` listing the valid values; an unknown `dataset` is 404
/// `unknown_dataset`. The definition with dimension codes and coverage is
/// `/v2/indicators/{id}`.
#[utoipa::path(get, path = "/v2/indicators", tag = "indicators", operation_id = "list_indicators",
    params(IndicatorsParams),
    responses((status = 200, description = "A page of indicators", body = Envelope<Vec<IndicatorSummary>>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError)))]
async fn indicators_list(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<IndicatorsParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let limit = crate::page_limit(p.limit, 100, 500)?;
    let parse = || -> Result<IndicatorFilter, CoreError> {
        let dataset = given(p.dataset.as_ref());
        if let Some(d) = &dataset
            && !cat.datasets.contains_key(d)
        {
            return Err(CoreError::not_found(format!("no dataset \"{d}\"")));
        }
        let theme = match given(p.theme.as_ref()) {
            None => None,
            Some(t) => {
                let codes = catalogue::theme_codes(&cat);
                let valid: Vec<&str> = codes.iter().map(String::as_str).collect();
                catalogue::parse_choice("theme", Some(&t), &valid)?
            }
        };
        Ok(IndicatorFilter {
            q: given(p.q.as_ref()),
            dataset,
            theme,
            level: catalogue::parse_level("level", p.level.as_deref())?,
            class: catalogue::parse_choice(
                "class",
                p.class.as_deref(),
                catalogue::INDICATOR_CLASSES,
            )?,
            published: Published::parse(p.published.as_deref())?,
        })
    };
    let f = parse().map_err(|e| fail(&cat, e))?;
    let pos: Option<ListPosition> = decode_cursor(&uri, p.cursor.as_deref())?;
    let list: Vec<IndicatorSummary> = catalogue::indicators(&cat, &f)
        .into_iter()
        .map(|i| catalogue::indicator_summary(&cat, i))
        .collect();
    let total = list.len();
    let (page, next) =
        catalogue::page_window(list, |i| i.id.as_str(), pos.as_ref(), limit as usize);
    let mut ds: Vec<&str> = page.iter().map(|i| i.dataset.as_str()).collect();
    ds.dedup();
    let related = page
        .first()
        .map(|i| vec![Link::new("indicator", format!("/v2/indicators/{}", i.id))])
        .unwrap_or_default();
    let meta = cat.meta_for(ds, related);
    let next = next.map(|n| encode_cursor(&uri, &n));
    let pm = PageMeta::new(limit, page.len(), Some(total as u64), next);
    respond_page(&headers, &uri, page, meta, pm, CACHE_FLOATING)
}

/// Indicator definition
///
/// The definition of one indicator: label, unit (UCUM) and multiplier, measure type, aggregation
/// rule, class, admin levels, frequency, every dimension with its codes, its dataset (limits,
/// period, current version), the roll-ups that complete it, sibling indicators, themes, and
/// `coverage`: the first and last period and the number of periods held at each level in the
/// current release. 404 `unknown_indicator` for an unknown id.
#[utoipa::path(get, path = "/v2/indicators/{id}", tag = "indicators", operation_id = "indicator",
    params(("id" = String, Path, description = "Indicator id", example = "census24.pop_total"), NoParams),
    responses((status = 200, description = "The definition", body = Envelope<IndicatorDetail>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn indicator(
    State(st): State<AppState>,
    Path(id): Path<String>,
    StrictQuery(_none): StrictQuery<NoParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let mut d = catalogue::indicator_detail(&cat, &id).map_err(|e| fail(&cat, e))?;
    let meta = {
        let ds = d.indicator.dataset_id.clone();
        let level = d
            .indicator
            .geo_levels
            .iter()
            .filter_map(|l| catalogue::level_of(l))
            .min()
            .unwrap_or(0);
        let mut related = vec![
            Link::new("series", format!("/v2/indicators/{id}/series?geo=LK")),
            Link::new("map", format!("/v2/indicators/{id}/map?level={level}")),
            Link::new("dataset", format!("/v2/datasets/{ds}")),
        ];
        related.push(Link::new(
            "data",
            format!("/v2/data?indicators={id}&level={level}"),
        ));
        cat.meta_for([ds.as_str()], related)
    };
    if let Some(r) = not_modified(&headers, &etag_of(&uri, &meta), CACHE_FLOATING) {
        return Ok(r);
    }
    d.coverage = Some(
        catalogue::indicator_coverage(&st.pool, &cat, &id)
            .await
            .map_err(|e| fail(&cat, e))?,
    );
    d.themes = Some(catalogue::indicator_summary(&cat, &d.indicator).themes);
    respond(&headers, &uri, d, meta)
}

// ───────────────────────────── themes ──────────────────────────────────────

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ThemesParams {
    /// Opaque cursor from `links.next` of the previous page.
    #[param(example = "AAAAAAAAAAAiNDIi")]
    pub cursor: Option<String>,
    /// Page size, 1–100 (there are 13 themes).
    #[param(default = 100, minimum = 1, maximum = 100, example = 100)]
    pub limit: Option<i64>,
}

/// List themes
///
/// The EU DCAT-AP data themes with the number of published datasets and their indicators under
/// each, and of registered datasets. A collection (one page in practice: at most 100 per page);
/// filter the catalogue with `/v2/datasets?theme=` and `/v2/indicators?theme=`.
#[utoipa::path(get, path = "/v2/themes", tag = "catalog", operation_id = "list_themes",
    params(ThemesParams),
    responses((status = 200, description = "Every theme", body = Envelope<Vec<ThemeInfo>>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError)))]
async fn themes(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<ThemesParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let limit = crate::page_limit(p.limit, 100, 100)?;
    let pos: Option<ListPosition> = decode_cursor(&uri, p.cursor.as_deref())?;
    let list = catalogue::themes(&cat);
    let total = list.len();
    let (page, next) =
        catalogue::page_window(list, |t| t.id.as_str(), pos.as_ref(), limit as usize);
    let next = next.map(|n| encode_cursor(&uri, &n));
    let pm = PageMeta::new(limit, page.len(), Some(total as u64), next);
    respond_page(
        &headers,
        &uri,
        page,
        Meta::bare(cat.data_version.clone()),
        pm,
        CACHE_FLOATING,
    )
}

// ───────────────────────────── releases ────────────────────────────────────

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReleasesParams {
    /// Opaque cursor from `links.next` of the previous page.
    #[param(example = "AAAAAAAAAAAiNDIi")]
    pub cursor: Option<String>,
    /// Page size, 1–200.
    #[param(default = 50, minimum = 1, maximum = 200, example = 50)]
    pub limit: Option<i64>,
}

/// List releases
///
/// Every release, newest first: id (`YYYYMMDD.N`), when it was cut, notes, the release before it,
/// whether it is the one being served and how many datasets it holds (those that may be named:
/// not the internal ones). Cursor-paged (default 50,
/// at most 200); `meta.page.total` is the full count.
#[utoipa::path(get, path = "/v2/releases", tag = "releases", operation_id = "list_releases",
    params(ReleasesParams),
    responses((status = 200, description = "A page of releases", body = Envelope<Vec<ReleaseSummary>>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn releases_list(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<ReleasesParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let limit = crate::page_limit(p.limit, 50, 200)?;
    let before: Option<i64> = decode_cursor(&uri, p.cursor.as_deref())?;
    let (rows, next, total) = releases::release_page(&st.pool, &cat, before, i64::from(limit))
        .await
        .map_err(|e| fail(&cat, e))?;
    let related = rows
        .first()
        .map(|r| {
            vec![Link::new(
                "changelog",
                format!("/v2/releases/{}/changelog", r.data_version),
            )]
        })
        .unwrap_or_default();
    let next = next.map(|s| encode_cursor(&uri, &s));
    let pm = PageMeta::new(limit, rows.len(), u64::try_from(total).ok(), next);
    let mut meta = Meta::bare(cat.data_version.clone());
    meta.next = related;
    respond_page(&headers, &uri, rows, meta, pm, CACHE_FLOATING)
}

fn release_path(st: &AppState, v: &str) -> Result<(), ApiError> {
    releases::check_release_id("data_version", v).map_err(|e| fail(&st.catalog(), e))
}

/// Release
///
/// One release as a manifest: when it was cut, notes, the release before it, every dataset
/// version it holds (dsv, sequence number, vintage, rows, status, the first release that carried
/// it) and where its bulk files are (`/dl/releases/{v}/manifest.json`, with checksums). 400
/// `invalid_parameter` for a malformed id, 404 `unknown_release` for an unknown one.
#[utoipa::path(get, path = "/v2/releases/{data_version}", tag = "releases", operation_id = "release",
    params(("data_version" = String, Path, description = "Release id (YYYYMMDD.N)", example = "20261204.1"), NoParams),
    responses((status = 200, description = "The release", body = Envelope<ReleaseDetail>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn release(
    State(st): State<AppState>,
    Path(v): Path<String>,
    StrictQuery(_none): StrictQuery<NoParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    release_path(&st, &v)?;
    let cat = st.catalog();
    let mut meta = Meta::bare(cat.data_version.clone());
    if let Some(r) = not_modified(&headers, &etag_of(&uri, &meta), CACHE_FLOATING) {
        return Ok(r);
    }
    let d = releases::release_detail(&st.pool, &cat, &v)
        .await
        .map_err(|e| fail(&cat, e))?;
    meta.next = vec![
        Link::new("changelog", format!("/v2/releases/{v}/changelog")),
        Link::new("manifest", d.downloads.manifest.clone()),
    ];
    respond(&headers, &uri, d, meta)
}

/// Release changelog
///
/// What a release changed against the release before it, by dataset version: datasets added,
/// changed (`from_dsv` → `to_dsv`, with the row counts when recorded) and removed, and how many
/// were unchanged. The first release lists every dataset as added; datasets whose licence keeps
/// them internal are never named. The same diff as `/dl/releases/{v}/CHANGELOG.md` and the MCP
/// `get_changelog` tool (`lanka_core::changelog`).
#[utoipa::path(get, path = "/v2/releases/{data_version}/changelog", tag = "releases", operation_id = "release_changelog",
    params(("data_version" = String, Path, description = "Release id (YYYYMMDD.N)", example = "20261204.1"), NoParams),
    responses((status = 200, description = "The changelog", body = Envelope<ReleaseChangelog>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn release_changelog(
    State(st): State<AppState>,
    Path(v): Path<String>,
    StrictQuery(_none): StrictQuery<NoParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    release_path(&st, &v)?;
    let cat = st.catalog();
    let mut meta = Meta::bare(cat.data_version.clone());
    if let Some(r) = not_modified(&headers, &etag_of(&uri, &meta), CACHE_FLOATING) {
        return Ok(r);
    }
    let c = changelog::release_changelog(&st.pool, &cat, Some(&v))
        .await
        .map_err(|e| fail(&cat, e))?;
    meta.next = vec![Link::new("release", format!("/v2/releases/{v}"))];
    respond(&headers, &uri, c, meta)
}

// ───────────────────────────── changes ─────────────────────────────────────

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ChangesParams {
    /// YYYY-MM-DD: only releases cut on or after this day (UTC). Default: every release.
    #[param(example = "2026-11-01")]
    pub since: Option<String>,
    /// Opaque cursor from `links.next` of the previous page.
    #[param(example = "AAAAAAAAAAAiNDIi")]
    pub cursor: Option<String>,
    /// Page size, 1–500.
    #[param(default = 100, minimum = 1, maximum = 500, example = 100)]
    pub limit: Option<i64>,
}

/// Dataset changes
///
/// Every dataset whose version changed in a release, newest release first (by dataset id within
/// a release): `dataset`, `change` (added | changed | removed), `dsv`, `previous_dsv`,
/// `data_version` and `published_at` (when the release was cut). Poll it with `since=` to keep a
/// copy current; the same feed as Atom is `/v2/changes.atom`. Cursor-paged (default 100, at most
/// 500); `meta.page.total` is null.
#[utoipa::path(get, path = "/v2/changes", tag = "releases", operation_id = "list_changes",
    params(ChangesParams),
    responses((status = 200, description = "A page of changes", body = Envelope<Vec<DatasetChange>>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn changes(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<ChangesParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let limit = crate::page_limit(p.limit, 100, 500)?;
    let since = catalogue::parse_date("since", p.since.as_deref()).map_err(|e| fail(&cat, e))?;
    let after: Option<ChangePosition> = decode_cursor(&uri, p.cursor.as_deref())?;
    let (rows, next) = releases::changes(&st.pool, &cat, since, after.as_ref(), i64::from(limit))
        .await
        .map_err(|e| fail(&cat, e))?;
    let next = next.map(|n| encode_cursor(&uri, &n));
    let pm = PageMeta::new(limit, rows.len(), None, next);
    respond_page(
        &headers,
        &uri,
        rows,
        Meta::bare(cat.data_version.clone()),
        pm,
        CACHE_FLOATING,
    )
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ChangesFeedParams {
    /// YYYY-MM-DD: only releases cut on or after this day (UTC). Default: every release.
    #[param(example = "2026-11-01")]
    pub since: Option<String>,
}

/// How many entries the Atom feed carries.
const FEED_ENTRIES: i64 = 50;

fn xml(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c if c.is_control() && !matches!(c, '\n' | '\t') => {}
            c => o.push(c),
        }
    }
    o
}

fn rfc3339(d: DateTime<Utc>) -> String {
    d.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// The change feed as Atom 1.0.
fn changes_feed(items: &[DatasetChange], site: &str, self_href: &str) -> String {
    let updated = items
        .iter()
        .map(|c| c.published_at)
        .max()
        .unwrap_or(DateTime::UNIX_EPOCH);
    let mut x = String::with_capacity(1024 + items.len() * 700);
    x.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
    x.push_str("<feed xmlns=\"http://www.w3.org/2005/Atom\" xml:lang=\"en\">\n");
    x.push_str("  <id>urn:lanka-data-layer:changes</id>\n");
    x.push_str("  <title>Lanka Data Layer: dataset changes</title>\n");
    let _ = writeln!(
        x,
        "  <subtitle>Datasets whose version changed in a release, newest first (the latest {FEED_ENTRIES}).</subtitle>"
    );
    let _ = writeln!(x, "  <updated>{}</updated>", rfc3339(updated));
    let _ = writeln!(
        x,
        "  <link rel=\"self\" type=\"application/atom+xml\" href=\"{}\"/>",
        xml(self_href)
    );
    let _ = writeln!(
        x,
        "  <link rel=\"alternate\" type=\"application/json\" href=\"{}/v2/changes\"/>",
        xml(site)
    );
    x.push_str("  <author><name>Lanka Data Layer</name></author>\n");
    x.push_str("  <generator uri=\"https://github.com/prabhavalabs/lanka-data-layer\">Lanka Data Layer</generator>\n");
    for c in items {
        let title = c.title.as_deref().unwrap_or(&c.dataset);
        let versions = match (&c.previous_dsv, &c.dsv) {
            (Some(p), Some(v)) => format!("{p} → {v}"),
            (None, Some(v)) => format!("new, {v}"),
            (Some(p), None) => format!("removed, was {p}"),
            (None, None) => String::new(),
        };
        x.push_str("  <entry>\n");
        let _ = writeln!(
            x,
            "    <id>urn:lanka-data-layer:change:{}:{}</id>",
            xml(&c.data_version),
            xml(&c.dataset)
        );
        let _ = writeln!(
            x,
            "    <title>{} {} ({})</title>",
            xml(title),
            xml(&c.change),
            xml(&versions)
        );
        let _ = writeln!(
            x,
            "    <link rel=\"alternate\" type=\"text/html\" href=\"{}\"/>",
            xml(&catalogue::dataset_page(site, &c.dataset))
        );
        let _ = writeln!(
            x,
            "    <link rel=\"related\" type=\"application/json\" href=\"{}/v2/datasets/{}\"/>",
            xml(site),
            xml(&c.dataset)
        );
        let _ = writeln!(x, "    <published>{}</published>", rfc3339(c.published_at));
        let _ = writeln!(x, "    <updated>{}</updated>", rfc3339(c.published_at));
        let _ = writeln!(x, "    <category term=\"{}\"/>", xml(&c.change));
        let _ = writeln!(
            x,
            "    <summary type=\"text\">Dataset {} ({}) {} in release {}: {}.</summary>",
            xml(&c.dataset),
            xml(title),
            xml(&c.change),
            xml(&c.data_version),
            xml(&versions)
        );
        x.push_str("  </entry>\n");
    }
    x.push_str("</feed>\n");
    x
}

/// Dataset changes (Atom)
///
/// The latest 50 entries of `/v2/changes` as an Atom 1.0 feed (`application/atom+xml`, not
/// enveloped), for feed readers and alerts without polling code: one entry per dataset version
/// change, linking to the dataset page and its card. `ETag` and `Cache-Control` are set; 304 on
/// `If-None-Match`.
#[utoipa::path(get, path = "/v2/changes.atom", tag = "releases", operation_id = "changes_atom",
    params(ChangesFeedParams),
    responses((status = 200, description = "Atom 1.0 feed", content((String = "application/atom+xml"))),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn changes_atom(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<ChangesFeedParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let since = catalogue::parse_date("since", p.since.as_deref()).map_err(|e| fail(&cat, e))?;
    let (rows, _) = releases::changes(&st.pool, &cat, since, None, FEED_ENTRIES)
        .await
        .map_err(|e| fail(&cat, e))?;
    let site = site_origin(&cat);
    let self_href = format!(
        "{site}{}",
        uri.path_and_query()
            .map_or("/v2/changes.atom", |x| x.as_str())
    );
    respond_body(
        &headers,
        "application/atom+xml; charset=utf-8",
        changes_feed(&rows, &site, &self_href),
        |_| {},
    )
}

// ───────────────────────────── /v2 index ───────────────────────────────────

/// Where everything is (`GET /v2`).
#[derive(Debug, Serialize, ToSchema)]
pub struct ApiIndex {
    #[schema(example = "Lanka Data Layer API")]
    pub name: String,
    pub description: String,
    /// Major version in the path.
    #[schema(example = "v2")]
    pub version: String,
    /// The response contract (ADR 0030).
    pub contract_version: u32,
    /// `info.version` of the OpenAPI document.
    #[schema(example = "3.0.0")]
    pub api_version: String,
    /// The release being served.
    pub data_version: Option<String>,
    /// Published datasets in that release.
    pub datasets_published: usize,
    pub links: IndexLinks,
}

/// The entry points of the API.
#[derive(Debug, Serialize, ToSchema)]
pub struct IndexLinks {
    pub openapi: String,
    pub docs: String,
    pub llms: String,
    pub datasets: String,
    pub indicators: String,
    pub themes: String,
    pub releases: String,
    pub changes: String,
    pub status: String,
    pub health: String,
    /// The developer pages of the site (absolute when the site is known).
    pub developers: String,
    /// The MCP server (Streamable HTTP, `POST`).
    pub mcp: String,
    /// How to connect an MCP client.
    pub mcp_discovery: String,
}

/// API index
///
/// The entry point of `/v2`: name, contract version, the release being served and links to the
/// OpenAPI document, the HTML reference, the guide for AI agents, the catalogue, releases and
/// changes, status, the developer pages and the MCP server.
#[utoipa::path(get, path = "/v2", tag = "meta", operation_id = "api_index", params(NoParams),
    responses((status = 200, description = "The index", body = Envelope<ApiIndex>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed)))]
async fn api_index(
    State(st): State<AppState>,
    StrictQuery(_none): StrictQuery<NoParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let site = site_origin(&cat);
    let links = IndexLinks {
        openapi: "/v2/openapi.json".into(),
        docs: "/v2/docs".into(),
        llms: "/v2/llms.txt".into(),
        datasets: "/v2/datasets".into(),
        indicators: "/v2/indicators".into(),
        themes: "/v2/themes".into(),
        releases: "/v2/releases".into(),
        changes: "/v2/changes".into(),
        status: "/v2/status".into(),
        health: "/v2/health".into(),
        developers: format!("{site}/developers"),
        mcp: "/mcp".into(),
        mcp_discovery: "/v2/mcp".into(),
    };
    let mut meta = Meta::bare(cat.data_version.clone());
    meta.next = vec![
        Link::new("service-desc", "/v2/openapi.json").titled("OpenAPI 3.1"),
        Link::new("service-doc", "/v2/docs").titled("HTML reference"),
        Link::new("describedby", "/v2/llms.txt").titled("Guide for AI agents"),
        Link::new("datasets", "/v2/datasets"),
    ];
    let payload = ApiIndex {
        name: "Lanka Data Layer API".into(),
        description: "Open, p-code keyed data for Sri Lanka with row-level provenance.".into(),
        version: "v2".into(),
        contract_version: lanka_core::CONTRACT_VERSION,
        api_version: crate::openapi::API_VERSION.into(),
        data_version: cat.data_version.clone(),
        datasets_published: cat
            .datasets
            .values()
            .filter(|d| d.current.is_some())
            .count(),
        links,
    };
    respond(&headers, &uri, payload, meta)
}

// ───────────────────────────── /v2/llms.txt ────────────────────────────────

/// The parameter object behind a `$ref` (or the object itself).
fn resolve<'a>(doc: &'a serde_json::Value, p: &'a serde_json::Value) -> &'a serde_json::Value {
    p["$ref"]
        .as_str()
        .and_then(|r| doc.pointer(r.trim_start_matches('#')))
        .unwrap_or(p)
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The Markdown guide for AI agents, from the OpenAPI document and the catalogue.
#[must_use]
pub fn llms_markdown(doc: &serde_json::Value, cat: &Catalog, origin: &str) -> String {
    let base = if origin.is_empty() {
        "/v2".to_owned()
    } else {
        format!("{origin}/v2")
    };
    let mut s = String::with_capacity(64 * 1024);
    s.push_str("# Lanka Data Layer API v2\n\n");
    s.push_str("> Open, p-code keyed data for Sri Lanka (census, economy, environment, government, places) with row-level provenance. This guide is generated from the live OpenAPI document and catalogue; everything it lists exists.\n\n");
    let _ = writeln!(s, "- Base URL: `{base}`");
    let _ = writeln!(
        s,
        "- Contract version: {} (ADR 0030); OpenAPI {}: `{base}/openapi.json`; HTML reference: `{base}/docs`",
        lanka_core::CONTRACT_VERSION,
        doc["info"]["version"].as_str().unwrap_or("?")
    );
    let _ = writeln!(
        s,
        "- Release served: {}",
        cat.data_version.as_deref().unwrap_or("none yet")
    );
    s.push_str("- MCP server: `POST /mcp` (Streamable HTTP; discovery at `/v2/mcp`) or `lanka mcp` (stdio)\n\n");

    s.push_str("## How to work with this API\n\n");
    for rule in [
        "No key, no account, no sign-up: every `GET` is public. CORS is open.",
        "Every JSON response is `{data, meta, links}`. Read `data`; cite from `meta`.",
        "Collections are cursor-paged: follow `links.next` until it is `null`. Never build cursors and never send `page` or `offset`; a `limit` above the documented maximum is an error, not clamped.",
        "Errors are `application/problem+json` with a stable `code`: branch on `code`, not on `title` or `detail`. A 400 carries `errors[]` naming the parameter with `valid` values and `did_you_mean`.",
        "Unknown query parameters are rejected (`unknown_parameter`); `lang=en|si|ta` is accepted everywhere.",
        "Show your sources: quote `meta.sources[].attribution` and `meta.licences` with any number you use. `GET /v2/datasets/{id}/attribution?format=text` gives a ready-made credit line; the dataset card has a `citation`.",
        "Ask for slices, not everything: use `/v2/data` and `/v2/aggregate` (or `/v2/indicators/{id}/series` and `/map`) for the rows you need; bulk files are under `/dl/datasets/{id}/latest/` and `/dl/releases/`.",
        "Pin what you cite: `meta.data_version` names the release; release-pinned paths live under `/v2/r/{data_version}/`.",
        "Stay current: poll `/v2/changes?since=YYYY-MM-DD` (or subscribe to `/v2/changes.atom`) instead of re-downloading.",
        "Geography joins use p-codes (`LK`, `LK1`, `LK11`, `LK1103` …), never names.",
        "Honour `ETag` / `If-None-Match` and `Retry-After` on 429 and 503.",
    ] {
        let _ = writeln!(s, "- {rule}");
    }

    s.push_str("\n## Response envelope\n\n```jsonc\n{\n  \"data\": { … } | [ … ],\n  \"meta\": {\n    \"request_id\": \"01JEX3…\", \"contract_version\": 3, \"data_version\": \"20261204.1\",\n    \"dataset_versions\": [{ \"dataset\": \"…\", \"dsv\": \"dsv_…\", \"vintage\": \"…\" }],\n    \"sources\": [{ \"id\", \"publisher\", \"title\", \"url\", \"licence\", \"attribution\" }],\n    \"licences\": [{ \"id\", \"status\", \"url\", \"attribution\" }],\n    \"page\": { \"limit\": 100, \"returned\": 100, \"total\": 277, \"next_cursor\": \"…\" }   // collections only\n  },\n  \"links\": { \"self\": \"…\", \"first\": \"…\", \"next\": \"…\" | null, \"related\": [{ \"rel\", \"href\", \"title\" }] }\n}\n```\n\n");
    s.push_str("Non-JSON bodies (CSV, Arrow, GeoJSON with `format=geojson`, Atom, Markdown, HTML) are not wrapped; paging travels in `Link: <…>; rel=\"next\"` and `X-Total-Count`, provenance in `Link: </v2/datasets/{id}>; rel=\"describedby\"`. Every response carries `X-Request-Id`, `X-Contract-Version` and `X-Data-Version`.\n\n");

    s.push_str("## Errors\n\nEvery error is `{type, title, status, detail, instance, code, request_id, data_version, errors[]}`.\n\n| `code` | status | title |\n|---|---|---|\n");
    for c in lanka_core::ProblemCode::ALL {
        let _ = writeln!(s, "| `{}` | {} | {} |", c.as_str(), c.status(), c.title());
    }

    s.push_str("\n## Endpoints\n\n");
    for (path, item) in doc["paths"].as_object().into_iter().flatten() {
        for m in ["get", "post", "put", "patch", "delete"] {
            let Some(op) = item.get(m) else { continue };
            let _ = write!(s, "### {} {path}", m.to_uppercase());
            if let Some(t) = op["summary"].as_str() {
                let _ = write!(s, " — {t}");
            }
            if op["deprecated"] == true {
                s.push_str(" (deprecated)");
            }
            s.push_str("\n\n");
            if let Some(d) = op["description"].as_str().filter(|d| !d.trim().is_empty()) {
                let _ = writeln!(s, "{}\n", one_line(d));
            }
            let params: Vec<&serde_json::Value> = op["parameters"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|p| resolve(doc, p))
                .collect();
            if !params.is_empty() {
                s.push_str("Parameters:\n");
                for p in params {
                    let name = p["name"].as_str().unwrap_or("?");
                    let mut facts: Vec<String> =
                        vec![p["in"].as_str().unwrap_or("query").to_owned()];
                    let schema = &p["schema"];
                    let ty = schema["type"]
                        .as_str()
                        .map(str::to_owned)
                        .or_else(|| {
                            schema["type"].as_array().map(|a| {
                                a.iter()
                                    .filter_map(|t| t.as_str())
                                    .filter(|t| *t != "null")
                                    .collect::<Vec<_>>()
                                    .join("|")
                            })
                        })
                        .unwrap_or_else(|| "string".to_owned());
                    facts.push(ty);
                    if p["required"] == true {
                        facts.push("required".into());
                    }
                    if let Some(d) = schema.get("default") {
                        facts.push(format!("default {d}"));
                    }
                    if let Some(mx) = schema.get("maximum") {
                        facts.push(format!("max {mx}"));
                    }
                    let _ = write!(s, "- `{name}` ({})", facts.join(", "));
                    if let Some(d) = p["description"].as_str() {
                        let _ = write!(s, ": {}", one_line(d));
                    }
                    if let Some(e) = p.get("example").or_else(|| schema.get("example")) {
                        let _ = write!(
                            s,
                            " Example: `{}`",
                            e.as_str().map_or_else(|| e.to_string(), str::to_owned)
                        );
                    }
                    s.push('\n');
                }
                s.push('\n');
            }
        }
    }

    s.push_str("## Published datasets\n\n");
    let mut published: Vec<_> = cat
        .datasets
        .values()
        .filter(|d| d.current.is_some())
        .collect();
    published.sort_by(|a, b| a.id.cmp(&b.id));
    if published.is_empty() {
        s.push_str("No release is loaded yet.\n");
    }
    for d in published {
        let _ = writeln!(s, "- `{}`: {}", d.id, one_line(&d.title));
    }
    s.push_str("\nEach dataset's card: `GET /v2/datasets/{id}`; its indicators: `GET /v2/indicators?dataset={id}`.\n");
    s
}

/// Guide for AI agents
///
/// A Markdown guide for AI agents and coding assistants (`text/markdown`, not enveloped),
/// generated at request time from this OpenAPI document and the live catalogue: base URL, how to
/// work with the API (no key; follow `links.next`; branch on the problem `code`; cite
/// `meta.sources` and licences; ask for slices; pin releases; poll `/v2/changes`), the envelope,
/// the error codes, every endpoint with its parameters, and the published datasets. Cached by
/// `ETag`. The site-level `/llms.txt` serves the same document.
#[utoipa::path(get, path = "/v2/llms.txt", tag = "meta", operation_id = "llms_txt", params(NoParams),
    responses((status = 200, description = "The guide", content((String = "text/markdown"))),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError)))]
async fn llms_txt(
    State(st): State<AppState>,
    StrictQuery(_none): StrictQuery<NoParams>,
    headers: HeaderMap,
) -> ApiResult {
    let cat = st.catalog();
    let origin = site_origin(&cat);
    let doc = crate::openapi::document(&origin);
    respond_body(
        &headers,
        "text/markdown; charset=utf-8",
        llms_markdown(&doc, &cat, &origin),
        |_| {},
    )
}

// ───────────────────────────── /v2/docs ────────────────────────────────────

/// Redoc, pinned to an exact version and checked by its SRI hash.
const REDOC_SRC: &str = "https://cdn.jsdelivr.net/npm/redoc@2.1.5/bundles/redoc.standalone.js";
const REDOC_SRI: &str = "sha384-0GrsyTQc9Oqd8h+b2dbc4XdR2T/DYpy0tLNNstyx+LBMUyiBbcWPbEs9aRmUcaxD";

/// What the page may load: the one Redoc script, its injected styles, the
/// spec from this origin and Redoc's search worker.
fn docs_csp() -> String {
    format!(
        "default-src 'none'; script-src {REDOC_SRC}; style-src 'unsafe-inline'; \
         img-src 'self' data: https:; font-src 'self' data:; connect-src 'self'; \
         worker-src blob:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    )
}

fn docs_html() -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>Lanka Data Layer API v2 reference</title>\n\
         <meta name=\"description\" content=\"Reference of the Lanka Data Layer REST API v2, rendered from its OpenAPI document.\">\n\
         <style>body{{margin:0}}</style>\n</head>\n<body>\n\
         <noscript><p>This reference needs JavaScript. The OpenAPI document is at <a href=\"/v2/openapi.json\">/v2/openapi.json</a>; \
         a plain-text guide is at <a href=\"/v2/llms.txt\">/v2/llms.txt</a>.</p></noscript>\n\
         <redoc spec-url=\"/v2/openapi.json\" hide-download-button=\"false\" path-in-middle-panel=\"true\"></redoc>\n\
         <script src=\"{REDOC_SRC}\" integrity=\"{REDOC_SRI}\" crossorigin=\"anonymous\"></script>\n\
         </body>\n</html>\n"
    )
}

/// API reference (HTML)
///
/// An HTML page rendering `/v2/openapi.json` with Redoc 2.1.5 (loaded from jsDelivr, pinned by
/// version and SRI hash). Its `Content-Security-Policy` allows exactly that script, its styles,
/// the spec from this origin and Redoc's search worker.
#[utoipa::path(get, path = "/v2/docs", tag = "meta", operation_id = "api_docs", params(NoParams),
    responses((status = 200, description = "The reference page", content((String = "text/html"))),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed)))]
async fn api_docs(StrictQuery(_none): StrictQuery<NoParams>, headers: HeaderMap) -> ApiResult {
    respond_body(&headers, "text/html; charset=utf-8", docs_html(), |h| {
        if let Ok(v) = HeaderValue::from_str(&docs_csp()) {
            h.insert(header::CONTENT_SECURITY_POLICY, v);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use http_body_util::BodyExt;
    use std::sync::{Arc, RwLock};
    use std::time::Duration;
    use tower::ServiceExt;

    #[test]
    fn the_feed_escapes_and_links() {
        let items = vec![DatasetChange {
            dataset: "a-b".into(),
            title: Some("Fish & <chips>".into()),
            change: "changed".into(),
            dsv: Some("dsv_2".into()),
            previous_dsv: Some("dsv_1".into()),
            data_version: "20261204.1".into(),
            published_at: DateTime::UNIX_EPOCH,
        }];
        let x = changes_feed(
            &items,
            "https://x.example",
            "https://x.example/v2/changes.atom",
        );
        assert!(x.starts_with(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\""
        ));
        assert!(x.contains("Fish &amp; &lt;chips&gt;"));
        assert!(x.contains("<id>urn:lanka-data-layer:change:20261204.1:a-b</id>"));
        assert!(x.contains("href=\"https://x.example/data/a-b\""));
        assert!(x.contains("dsv_1 → dsv_2"));
        assert_eq!(x.matches("<entry>").count(), 1);
        assert!(x.trim_end().ends_with("</feed>"));
    }

    #[test]
    fn the_docs_page_loads_only_the_pinned_script() {
        let h = docs_html();
        assert!(h.contains(REDOC_SRC) && h.contains(REDOC_SRI));
        assert!(h.contains("spec-url=\"/v2/openapi.json\""));
        assert!(!h.contains("<script>"), "no inline script");
        let csp = docs_csp();
        assert!(csp.contains(&format!("script-src {REDOC_SRC};")));
        assert!(csp.starts_with("default-src 'none'"));
    }

    fn registry_profile() -> lanka_core::Profile {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../registry");
        lanka_core::Profile::discover(&root)
            .and_then(lanka_core::Profile::load)
            .expect("repository profile")
    }

    /// A router over a lazy (never-connected) pool and an empty catalogue.
    fn offline() -> Router {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(Duration::from_millis(500))
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .expect("lazy pool");
        let cat = Catalog {
            profile: Some(Arc::new(registry_profile())),
            ..Catalog::default()
        };
        crate::router(AppState {
            pool,
            catalog: Arc::new(RwLock::new(Arc::new(cat))),
            started: std::time::Instant::now(),
            store_dir: None,
            backups_enabled: true,
            archived_collections: vec![lanka_core::health::DEFAULT_ARCHIVE_COLLECTION.to_owned()],
            app: None,
            grids: Arc::new(RwLock::new(Arc::new(crate::grids::GridSet::default()))),
            analysis: None,
        })
    }

    struct Got {
        status: u16,
        headers: HeaderMap,
        body: String,
    }

    impl Got {
        fn json(&self) -> serde_json::Value {
            serde_json::from_str(&self.body).unwrap_or(serde_json::Value::Null)
        }
        fn header(&self, h: &str) -> &str {
            self.headers
                .get(h)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
        }
    }

    async fn fetch(app: &Router, uri: &str, accept: Option<&str>) -> Got {
        let mut req = axum::http::Request::get(uri);
        if let Some(a) = accept {
            req = req.header(header::ACCEPT, a);
        }
        let res = app
            .clone()
            .oneshot(req.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        let status = res.status().as_u16();
        let headers = res.headers().clone();
        let bytes = res.into_body().collect().await.expect("body").to_bytes();
        Got {
            status,
            headers,
            body: String::from_utf8_lossy(&bytes).into_owned(),
        }
    }

    async fn get(app: &Router, uri: &str) -> (u16, serde_json::Value) {
        let g = fetch(app, uri, None).await;
        (g.status, g.json())
    }

    #[tokio::test]
    async fn filters_and_paths_are_validated_before_any_query() {
        let app = offline();
        for (uri, code, param) in [
            ("/v2/datasets?class=Z", "invalid_parameter", "class"),
            ("/v2/datasets?theme=XXX", "invalid_parameter", "theme"),
            (
                "/v2/datasets?licence_status=free",
                "invalid_parameter",
                "licence_status",
            ),
            ("/v2/datasets?kind=table", "invalid_parameter", "kind"),
            ("/v2/datasets?level=7", "invalid_parameter", "level"),
            (
                "/v2/datasets?published=yes",
                "invalid_parameter",
                "published",
            ),
            (
                "/v2/datasets?updated_since=2026-02-30",
                "invalid_parameter",
                "updated_since",
            ),
            ("/v2/datasets?sort=size", "invalid_parameter", "sort"),
            ("/v2/datasets?fields=size", "invalid_parameter", "fields"),
            ("/v2/datasets?limit=501", "invalid_parameter", "limit"),
            ("/v2/datasets?page=2", "unknown_parameter", "page"),
            ("/v2/catalog?class=Z", "invalid_parameter", "class"),
            ("/v2/indicators?class=A", "invalid_parameter", "class"),
            ("/v2/indicators?dataset=nope", "unknown_dataset", ""),
            ("/v2/indicators/nope.x", "unknown_indicator", ""),
            ("/v2/datasets/nope/attribution", "unknown_dataset", ""),
            (
                "/v2/datasets/nope/attribution?format=xml",
                "not_acceptable",
                "format",
            ),
            ("/v2/releases/latest", "invalid_parameter", "data_version"),
            (
                "/v2/releases/latest/changelog",
                "invalid_parameter",
                "data_version",
            ),
            ("/v2/changes?since=yesterday", "invalid_parameter", "since"),
            (
                "/v2/changes.atom?since=yesterday",
                "invalid_parameter",
                "since",
            ),
            ("/v2/themes?limit=101", "invalid_parameter", "limit"),
        ] {
            let (status, v) = get(&app, uri).await;
            assert_eq!(v["code"], code, "{uri}: {v}");
            assert!(status >= 400, "{uri}");
            if !param.is_empty() {
                assert_eq!(v["errors"][0]["parameter"], param, "{uri}: {v}");
            }
        }
        // the valid values come with the error
        let (_, v) = get(&app, "/v2/datasets?class=Z").await;
        assert_eq!(v["errors"][0]["valid"], serde_json::json!(["A", "B", "C"]));
        let (_, v) = get(&app, "/v2/datasets?theme=soc").await;
        assert!(
            v["errors"][0]["valid"]
                .as_array()
                .is_some_and(|a| a.iter().any(|t| t == "SOCI")),
            "{v}"
        );
    }

    #[tokio::test]
    async fn an_empty_catalogue_is_one_empty_page() {
        let app = offline();
        for path in ["/v2/datasets", "/v2/catalog", "/v2/indicators"] {
            let g = fetch(&app, path, None).await;
            let v = g.json();
            assert_eq!(g.status, 200, "{path}: {v}");
            assert_eq!(v["data"], serde_json::json!([]));
            assert_eq!(
                v["meta"]["page"],
                serde_json::json!({"limit": 100, "returned": 0, "total": 0, "next_cursor": null})
            );
            assert_eq!(v["links"]["first"], path);
            assert!(v["links"]["next"].is_null());
            assert_eq!(g.header("x-total-count"), "0");
        }
        // themes: every DCAT theme, counted
        let (status, v) = get(&app, "/v2/themes").await;
        assert_eq!(status, 200);
        let ids: Vec<&str> = v["data"]
            .as_array()
            .map(|a| a.iter().filter_map(|t| t["id"].as_str()).collect())
            .unwrap_or_default();
        assert!(ids.contains(&"SOCI") && ids.contains(&"TRAN"), "{ids:?}");
        assert_eq!(v["data"][0]["datasets"], 0);
    }

    #[tokio::test]
    async fn the_index_points_everywhere() {
        let (status, v) = get(&offline(), "/v2").await;
        assert_eq!(status, 200, "{v}");
        assert_eq!(v["data"]["contract_version"], 3);
        for (k, want) in [
            ("openapi", "/v2/openapi.json"),
            ("docs", "/v2/docs"),
            ("llms", "/v2/llms.txt"),
            ("datasets", "/v2/datasets"),
            ("status", "/v2/status"),
            ("mcp", "/mcp"),
        ] {
            assert_eq!(v["data"]["links"][k], want, "{k}");
        }
        assert!(
            v["data"]["links"]["developers"]
                .as_str()
                .is_some_and(|d| d.ends_with("/developers"))
        );
    }

    #[tokio::test]
    async fn llms_txt_lists_every_path_and_error_code() {
        let app = offline();
        let g = fetch(&app, "/v2/llms.txt", None).await;
        assert_eq!(g.status, 200);
        assert_eq!(g.header("content-type"), "text/markdown; charset=utf-8");
        let site = registry_profile().spec.site.base_url;
        let doc = crate::openapi::document(site.trim_end_matches('/'));
        for (path, item) in doc["paths"].as_object().into_iter().flatten() {
            for m in ["get", "post"] {
                if item.get(m).is_some() {
                    let head = format!("### {} {path}", m.to_uppercase());
                    assert!(g.body.contains(&head), "missing {head}");
                }
            }
        }
        for c in lanka_core::ProblemCode::ALL {
            assert!(
                g.body.contains(&format!("| `{}` |", c.as_str())),
                "missing {c}"
            );
        }
        assert!(g.body.contains("links.next") && g.body.contains("/v2/changes"));
        assert!(
            g.body
                .contains("- `limit` (query, integer, default 100, max 500)")
        );
        // cached by ETag
        let etag = g.header("etag").to_owned();
        let req = axum::http::Request::get("/v2/llms.txt")
            .header(header::IF_NONE_MATCH, etag)
            .body(Body::empty())
            .expect("request");
        let res = app.clone().oneshot(req).await.expect("response");
        assert_eq!(res.status().as_u16(), 304);
    }

    #[tokio::test]
    async fn the_docs_page_is_served_with_its_policy() {
        let g = fetch(&offline(), "/v2/docs", None).await;
        assert_eq!(g.status, 200);
        assert_eq!(g.header("content-type"), "text/html; charset=utf-8");
        assert!(g.body.contains("<redoc spec-url=\"/v2/openapi.json\""));
        assert_eq!(g.header("content-security-policy"), docs_csp());
    }

    // ───────────────────── over the loaded catalogue ─────────────────────

    /// The router over the loaded `lanka` database next to
    /// `LANKA_TEST_DATABASE_URL` (read only); `None` (skip) without one.
    async fn loaded() -> Option<Router> {
        let Ok(url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
            eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
            return None;
        };
        let base = url.rsplit_once('/').map_or(url.as_str(), |(b, _)| b);
        let pool = lanka_core::db::connect(&format!("{base}/lanka"), lanka_core::db::PoolRole::Api)
            .await
            .ok()?;
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM data.releases")
            .fetch_one(&pool)
            .await
            .ok()?;
        if n < 2 {
            eprintln!("skipping: the lanka database holds fewer than two releases");
            return None;
        }
        Some(crate::router(AppState::new(pool).await.ok()?))
    }

    /// Every item of a collection, following `links.next`; checks the paging members.
    async fn walk(app: &Router, first: &str) -> (Vec<serde_json::Value>, serde_json::Value) {
        let mut uri = first.to_owned();
        let mut out = Vec::new();
        for _ in 0..1000 {
            let g = fetch(app, &uri, None).await;
            let v = g.json();
            assert_eq!(g.status, 200, "{uri}: {v}");
            let data = v["data"].as_array().expect("array").clone();
            assert_eq!(v["meta"]["page"]["returned"], data.len());
            let total = v["meta"]["page"]["total"].clone();
            out.extend(data);
            match v["links"]["next"].as_str() {
                Some(n) => {
                    assert!(g.header("link").contains("rel=\"next\""));
                    uri = n.to_owned();
                }
                None => return (out, total),
            }
        }
        panic!("paging does not end: {first}");
    }

    fn strs<'a>(items: &'a [serde_json::Value], k: &str) -> Vec<&'a str> {
        items.iter().filter_map(|i| i[k].as_str()).collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_catalogue_pages_and_filters() {
        let Some(app) = loaded().await else { return };
        // published only by default, every page followed to the end
        let (items, total) = walk(&app, "/v2/datasets?limit=7").await;
        assert!(!items.is_empty());
        assert_eq!(total, items.len());
        assert!(items.iter().all(|i| i["published"] == true));
        let ids = strs(&items, "id");
        assert!(ids.windows(2).all(|w| w[0] < w[1]), "id order, no repeats");
        let (all, _) = walk(&app, "/v2/datasets?published=all&limit=500").await;
        let (unpublished, _) = walk(&app, "/v2/datasets?published=false&limit=500").await;
        assert_eq!(all.len(), items.len() + unpublished.len());
        assert!(
            unpublished
                .iter()
                .all(|i| i["published"] == false && i["dsv"].is_null())
        );
        // the alias is the same collection
        let (alias, _) = walk(&app, "/v2/catalog?limit=500").await;
        assert_eq!(strs(&alias, "id"), ids);
        // filters
        for (q, check) in [
            (
                "class=A",
                Box::new(|i: &serde_json::Value| i["publication_class"] == "A")
                    as Box<dyn Fn(&serde_json::Value) -> bool>,
            ),
            ("kind=indicators", Box::new(|i| i["kind"] == "indicators")),
            (
                "licence_status=open",
                Box::new(|i| {
                    i["licence_statuses"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|s| s == "open"))
                }),
            ),
            (
                "level=adm2",
                Box::new(|i| {
                    i["levels"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|s| s == "adm2"))
                }),
            ),
            (
                "theme=soci",
                Box::new(|i| {
                    i["themes"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|s| s == "SOCI"))
                }),
            ),
            ("q=population", Box::new(|i| i["published"] == true)),
        ] {
            let (got, _) = walk(&app, &format!("/v2/datasets?{q}&limit=500")).await;
            assert!(got.iter().all(&*check), "{q}");
            assert!(got.len() <= items.len(), "{q}");
        }
        let (none, _) = walk(&app, "/v2/datasets?updated_since=2999-01-01").await;
        assert!(none.is_empty());
        // sort and fields
        let (sorted, _) = walk(&app, "/v2/datasets?sort=-updated_at&limit=500").await;
        let times: Vec<&str> = strs(&sorted, "updated_at");
        assert!(times.windows(2).all(|w| w[0] >= w[1]), "newest first");
        let g = fetch(&app, "/v2/datasets?fields=title&limit=3", None).await;
        let first = &g.json()["data"][0];
        let keys: Vec<&String> = first
            .as_object()
            .map(|o| o.keys().collect())
            .unwrap_or_default();
        assert_eq!(keys, ["id", "title"]);
        // a cursor of one filter set is refused with another
        let v = fetch(&app, "/v2/datasets?limit=2", None).await.json();
        let next = v["links"]["next"]
            .as_str()
            .expect("next")
            .replace("limit=2", "limit=2&class=A");
        assert_eq!(get(&app, &next).await.1["code"], "invalid_cursor");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_dataset_cites_credits_and_lists_its_versions() {
        let Some(app) = loaded().await else { return };
        let v = fetch(&app, "/v2/datasets?limit=1&kind=indicators", None)
            .await
            .json();
        let id = v["data"][0]["id"].as_str().expect("a dataset").to_owned();
        let (status, card) = get(&app, &format!("/v2/datasets/{id}")).await;
        assert_eq!(status, 200, "{card}");
        let cite = card["data"]["citation"]["text"].as_str().expect("citation");
        assert!(
            cite.contains("[dataset], version dsv_") && cite.contains("Lanka Data Layer release"),
            "{cite}"
        );
        assert!(cite.ends_with(&format!("/data/{id}")), "{cite}");
        let lic = &card["data"]["licences"][0];
        assert!(
            lic.get("terms_url").is_some() && lic.get("checked_on").is_some(),
            "{lic}"
        );
        let rels: Vec<(&str, &str)> = card["links"]["related"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|l| Some((l["rel"].as_str()?, l["href"].as_str()?)))
                    .collect()
            })
            .unwrap_or_default();
        for want in [
            ("downloads", format!("/dl/datasets/{id}/latest/")),
            ("data", format!("/v2/data?dataset={id}")),
            ("versions", format!("/v2/datasets/{id}/versions")),
            ("attribution", format!("/v2/datasets/{id}/attribution")),
        ] {
            assert!(
                rels.contains(&(want.0, want.1.as_str())),
                "{want:?} in {rels:?}"
            );
        }
        // attribution in three formats
        let t = fetch(
            &app,
            &format!("/v2/datasets/{id}/attribution?format=text"),
            None,
        )
        .await;
        assert_eq!(
            (t.status, t.header("content-type")),
            (200, "text/plain; charset=utf-8")
        );
        assert!(
            t.body.contains("Compiled by Lanka Data Layer") && t.body.ends_with('\n'),
            "{}",
            t.body
        );
        assert_eq!(
            t.header("link"),
            format!("</v2/datasets/{id}>; rel=\"describedby\"")
        );
        assert!(t.json().is_null(), "not wrapped");
        let h = fetch(
            &app,
            &format!("/v2/datasets/{id}/attribution"),
            Some("text/html"),
        )
        .await;
        assert_eq!(h.header("content-type"), "text/html; charset=utf-8");
        assert!(h.body.contains("<a href="));
        let (_, j) = get(&app, &format!("/v2/datasets/{id}/attribution?format=json")).await;
        assert_eq!(j["data"]["text"].as_str(), Some(t.body.trim_end()));
        assert!(
            j["data"]["sources"]
                .as_array()
                .is_some_and(|s| !s.is_empty())
        );
        // versions, newest first, one per page
        let (versions, total) = walk(&app, &format!("/v2/datasets/{id}/versions?limit=1")).await;
        assert_eq!(total, versions.len());
        let seqs: Vec<i64> = versions.iter().filter_map(|v| v["seq"].as_i64()).collect();
        assert!(seqs.windows(2).all(|w| w[0] > w[1]), "{seqs:?}");
        assert_eq!(versions.iter().filter(|v| v["current"] == true).count(), 1);
        assert!(versions.iter().all(|v| v["releases"].is_array()));
        assert_eq!(
            get(&app, "/v2/datasets/nope/versions").await.1["code"],
            "unknown_dataset"
        );
        assert_eq!(
            get(&app, "/v2/datasets/nope").await.1["code"],
            "unknown_dataset"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn indicators_list_and_define() {
        let Some(app) = loaded().await else { return };
        let (items, total) = walk(&app, "/v2/indicators?limit=97").await;
        assert_eq!(total, items.len());
        assert!(items.iter().all(|i| i["published"] == true));
        let ids = strs(&items, "id");
        assert!(ids.windows(2).all(|w| w[0] < w[1]));
        let (official, _) = walk(&app, "/v2/indicators?class=official&limit=500").await;
        assert!(official.iter().all(|i| i["class"] == "official"));
        let ds = items[0]["dataset"].as_str().expect("dataset");
        let (of_ds, _) = walk(&app, &format!("/v2/indicators?dataset={ds}&limit=500")).await;
        assert!(!of_ds.is_empty() && of_ds.iter().all(|i| i["dataset"] == ds));
        let (lvl, _) = walk(&app, "/v2/indicators?level=1&limit=500").await;
        assert!(lvl.iter().all(|i| {
            i["levels"]
                .as_array()
                .is_some_and(|a| a.iter().any(|l| l == "adm1"))
        }));
        let (status, d) = get(&app, &format!("/v2/indicators/{}", ids[0])).await;
        assert_eq!(status, 200, "{d}");
        assert_eq!(d["data"]["indicator"]["id"], ids[0]);
        assert!(d["data"]["dimensions"].is_array());
        let cov = d["data"]["coverage"].as_array().expect("coverage");
        assert!(!cov.is_empty(), "a published indicator holds periods");
        assert!(
            cov.iter()
                .all(|c| c["periods"].as_i64().is_some_and(|n| n >= 1))
        );
        let (_, themes) = get(&app, "/v2/themes").await;
        let soci = themes["data"]
            .as_array()
            .and_then(|a| a.iter().find(|t| t["id"] == "SOCI"))
            .expect("SOCI");
        assert!(soci["datasets"].as_u64() <= soci["registered_datasets"].as_u64());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn releases_changelogs_and_changes_agree() {
        let Some(app) = loaded().await else { return };
        let (rels, total) = walk(&app, "/v2/releases?limit=5").await;
        assert_eq!(total, rels.len());
        let created: Vec<&str> = strs(&rels, "created_at");
        assert!(created.windows(2).all(|w| w[0] >= w[1]), "newest first");
        assert_eq!(rels.iter().filter(|r| r["current"] == true).count(), 1);
        let oldest = rels.last().expect("a release");
        assert!(oldest["previous_release"].is_null());
        let mut expected_changes = 0;
        for r in &rels {
            let v = r["data_version"].as_str().expect("id");
            let (status, d) = get(&app, &format!("/v2/releases/{v}")).await;
            assert_eq!(status, 200, "{d}");
            let n = d["data"]["dataset_versions"].as_array().map_or(0, Vec::len);
            assert_eq!(r["datasets"], n);
            assert_eq!(
                d["data"]["downloads"]["manifest"],
                format!("/dl/releases/{v}/manifest.json")
            );
            let (_, c) = get(&app, &format!("/v2/releases/{v}/changelog")).await;
            let len = |k: &str| c["data"][k].as_array().map_or(0, Vec::len);
            assert_eq!(
                len("added")
                    + len("changed")
                    + c["data"]["unchanged"].as_u64().unwrap_or(0) as usize,
                n,
                "{v}"
            );
            if r["previous_release"].is_null() {
                assert_eq!(len("added"), n);
            }
            expected_changes += len("added") + len("changed") + len("removed");
        }
        assert_eq!(
            get(&app, "/v2/releases/19990101.1").await.1["code"],
            "unknown_release"
        );
        // the change feed is the changelogs, newest release first
        let (changes, _) = walk(&app, "/v2/changes?since=2000-01-01&limit=37").await;
        assert_eq!(changes.len(), expected_changes);
        let at: Vec<&str> = strs(&changes, "published_at");
        assert!(at.windows(2).all(|w| w[0] >= w[1]));
        for c in &changes {
            match c["change"].as_str() {
                Some("added") => assert!(c["previous_dsv"].is_null() && c["dsv"].is_string()),
                Some("removed") => assert!(c["dsv"].is_null() && c["previous_dsv"].is_string()),
                Some("changed") => assert!(c["dsv"] != c["previous_dsv"]),
                o => panic!("change {o:?}"),
            }
        }
        let (none, _) = walk(&app, "/v2/changes?since=2999-01-01").await;
        assert!(none.is_empty());
        // Atom: the latest 50, well-formed enough for a reader
        let a = fetch(&app, "/v2/changes.atom", None).await;
        assert_eq!(
            (a.status, a.header("content-type")),
            (200, "application/atom+xml; charset=utf-8")
        );
        let entries = a.body.matches("<entry>").count();
        assert_eq!(entries, changes.len().min(50));
        assert_eq!(entries, a.body.matches("</entry>").count());
        assert_eq!(entries, a.body.matches("<updated>").count() - 1);
        assert!(a.body.starts_with("<?xml") && a.body.trim_end().ends_with("</feed>"));
        assert!(!a.header("etag").is_empty());
    }
}
