//! Lanka Data Layer REST v2 (axum). A thin transport over `lanka_core::query`.
//!
//! - The response contract of ADR 0030: `{data, meta, links}` on success
//!   (`meta` cites the request id, data_version, exact dataset versions,
//!   sources and licences), RFC 9457 problem documents on failure, opaque
//!   cursors on collections, unknown query parameters rejected
//!   ([`StrictQuery`]), and `X-Request-Id` / `X-Contract-Version` /
//!   `X-Data-Version` on every response ([`lanka_core::http::contract_layer`]).
//! - Every GET carries `ETag: "<data_version>-<hash(route, query, dsvs)>"`
//!   and `Cache-Control: public, max-age=300, stale-while-revalidate=86400`
//!   (a day for release- or version-pinned frames); `If-None-Match` is
//!   answered with 304 — for current-release frames before any query.
//! - Errors: the codes of ADR 0030 §4.1; 5xx details are masked.
//! - The catalog snapshot is swapped atomically on `NOTIFY lanka_release`.

use std::hash::{Hash, Hasher};
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use lanka_core::envelope::{Link, PageMeta};
pub use lanka_core::http::{ApiError, StrictQuery};
use lanka_core::http::{page_limit, paging_headers};
use lanka_core::query;
use lanka_core::status;
use lanka_core::{Catalog, Envelope, Meta, Pcode};
use lanka_core::{ProblemCode, ProblemItem, cursor};

use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use sqlx::postgres::PgListener;
use tower_http::compression::CompressionLayer;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;
use utoipa::IntoParams;

pub mod analysis_api;
pub mod catalog_api;
pub mod civic_api;
mod collection;
pub mod data_api;
pub mod docs_api;
pub mod features_api;
pub mod frame_codec;
pub mod grids;
pub mod monitor;
pub mod openapi;
pub mod places_api;
pub mod points;
pub mod search_api;
pub mod units_api;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    catalog: Arc<RwLock<Arc<Catalog>>>,
    started: std::time::Instant,
    /// Blob store root (read-only for the server); checked by /v2/health.
    store_dir: Option<std::path::PathBuf>,
    /// Whether this deployment runs backups (`LANKA_BACKUPS_ENABLED`, default true).
    backups_enabled: bool,
    /// Document collections mirrored by the daily archive job (`LANKA_ARCHIVE_COLLECTION`
    /// plus `LANKA_ARCHIVE_EXTRA`), used to scope staging counts in `/v2/status`.
    archived_collections: Vec<String>,
    /// The app plane (`/app/v1`), when `LANKA_APP_PLANE=on`. `/v2` handlers
    /// only ask whether it is mounted (oEmbed) and never use its pool.
    app: Option<lanka_app::AppPlane>,
    /// Memory-mapped grid layers (WP-05), swapped with the catalogue.
    grids: Arc<RwLock<Arc<grids::GridSet>>>,
    /// The analysis engine (WP-29) on its `lanka_analysis` pool; `None`
    /// when the role or the blob store is unavailable.
    analysis: Option<Arc<lanka_analysis::Engine>>,
}

/// Maps the served grid layers; an empty set when there is no store or profile.
async fn load_grids(
    pool: &PgPool,
    cat: &Catalog,
    store: Option<&std::path::Path>,
) -> grids::GridSet {
    let (Some(dir), Some(p)) = (store, cat.profile.as_deref()) else {
        return grids::GridSet::default();
    };
    match grids::GridSet::load(pool, dir, p.grid).await {
        Ok(g) => {
            tracing::info!(mapped = g.mapped_count(), "grid layers mapped");
            g
        }
        Err(e) => {
            tracing::warn!(error = %e, "grid layers not loaded");
            grids::GridSet::default()
        }
    }
}

impl AppState {
    pub async fn new(pool: PgPool) -> anyhow::Result<Self> {
        let cat = Catalog::load(&pool).await?;
        let store_dir: Option<std::path::PathBuf> = std::env::var_os("LANKA_STORE_DIR")
            .or_else(|| std::env::var_os("LANKA_DATA_DIR"))
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from);
        let grids = load_grids(&pool, &cat, store_dir.as_deref()).await;
        let backups_enabled = status::backups_enabled_from_env();
        let archived_collections = lanka_core::health::archived_collections_from_env();
        Ok(Self {
            pool,
            catalog: Arc::new(RwLock::new(Arc::new(cat))),
            started: std::time::Instant::now(),
            store_dir,
            backups_enabled,
            archived_collections,
            grids: Arc::new(RwLock::new(Arc::new(grids))),
            app: None,
            analysis: None,
        })
    }

    /// Overrides whether this server reports backups as enabled (`LANKA_BACKUPS_ENABLED`).
    #[must_use]
    pub fn with_backups_enabled(mut self, enabled: bool) -> Self {
        self.backups_enabled = enabled;
        self
    }

    /// Overrides the mirrored document collections counted in `/v2/status` staging.
    #[must_use]
    pub fn with_archived_collections(mut self, collections: Vec<String>) -> Self {
        self.archived_collections = collections;
        self
    }

    /// Sets the blob store the grid layers are mapped from (otherwise
    /// `LANKA_STORE_DIR`); takes effect on the next [`AppState::reload`].
    #[must_use]
    pub fn with_store_dir(mut self, dir: Option<std::path::PathBuf>) -> Self {
        self.store_dir = dir;
        self
    }

    /// Mounts the analysis engine (`/v2/analyses`).
    #[must_use]
    pub fn with_analysis(mut self, engine: lanka_analysis::Engine) -> Self {
        self.analysis = Some(Arc::new(engine));
        self
    }

    /// Builds the analysis engine on its own pool (role `lanka_analysis`).
    pub async fn analysis_engine(&self) -> anyhow::Result<lanka_analysis::Engine> {
        let pool = analysis_api::connect(&self.pool.connect_options()).await?;
        let base = lanka_core::PublicBase::global().origin(
            self.catalog()
                .profile
                .as_deref()
                .map(|p| p.spec.site.base_url.as_str()),
        );
        let rev = std::env::var("LANKA_GIT_REV").unwrap_or_else(|_| "unknown".to_owned());
        let cat = self.catalog_fn();
        let st = self.clone();
        let mapped: lanka_analysis::engine::MappedGridFn = Arc::new(move |id, period| {
            let gs = st.grids();
            gs.layer_arc(id, period)
                .map(|(grid, info)| lanka_analysis::engine::MappedLayer {
                    grid,
                    dataset_id: info.dataset_id.clone(),
                })
        });
        Ok(lanka_analysis::Engine::new(
            pool,
            Arc::new(move || cat()),
            self.store_dir.clone(),
            base,
            rev,
        )
        .with_mapped_grids(mapped))
    }

    /// A catalogue accessor for the app plane (the same swapped snapshot).
    #[must_use]
    pub fn catalog_fn(&self) -> lanka_app::CatalogFn {
        let st = self.clone();
        Arc::new(move || st.catalog())
    }

    /// What the MCP tools read from: the pool, the swapped catalogue
    /// snapshot, the grid fast path for reverse geocoding, the mapped grid
    /// layers (`analyze_point`), the store (release manifests for
    /// `get_download`) and — when mounted — the analysis engine and the app
    /// plane.
    #[must_use]
    pub fn mcp_context(&self) -> lanka_mcp::McpContext {
        let st = self.clone();
        let gs = self.clone();
        lanka_mcp::McpContext {
            pool: self.pool.clone(),
            catalog: self.catalog_fn(),
            analysis: self.analysis.clone(),
            app: self.app.clone(),
            // in process, under the same contract layer as HTTP: problem
            // documents, request ids and the `{data, meta, links}` envelope
            public: Some(lanka_core::http::contract_layer(
                public_routes()
                    .fallback(lanka_core::http::not_found_fallback)
                    .with_state(self.clone()),
                contract(self),
            )),
            reverse: Some(Arc::new(move |lat, lon| st.grids().reverse(lat, lon))),
            grids: Some(Arc::new(move |lat, lon, km| {
                grids::mcp_probe(&gs.grids(), lat, lon, km)
            })),
            store_dir: self.store_dir.clone(),
        }
    }

    /// Mounts the app plane (`/app/v1`).
    #[must_use]
    pub fn with_app_plane(mut self, plane: lanka_app::AppPlane) -> Self {
        self.app = Some(plane);
        self
    }

    /// The current grid set (an `Arc` clone).
    #[must_use]
    pub fn grids(&self) -> Arc<grids::GridSet> {
        match self.grids.read() {
            Ok(g) => Arc::clone(&g),
            Err(p) => Arc::clone(&p.into_inner()),
        }
    }

    /// The current snapshot (an `Arc` clone; never blocks on reloads).
    #[must_use]
    pub fn catalog(&self) -> Arc<Catalog> {
        match self.catalog.read() {
            Ok(g) => Arc::clone(&g),
            Err(p) => Arc::clone(&p.into_inner()),
        }
    }

    pub async fn reload(&self) -> anyhow::Result<()> {
        let fresh = Arc::new(Catalog::load(&self.pool).await?);
        let dv = fresh.data_version.clone();
        let g = Arc::new(load_grids(&self.pool, &fresh, self.store_dir.as_deref()).await);
        match self.grids.write() {
            Ok(mut w) => *w = g,
            Err(p) => *p.into_inner() = g,
        }
        match self.catalog.write() {
            Ok(mut g) => *g = fresh,
            Err(p) => *p.into_inner() = fresh,
        }
        tracing::info!(data_version = ?dv, "catalog reloaded");
        Ok(())
    }

    /// Reloads on `NOTIFY lanka_release`, with a 5-minute safety refresh.
    pub fn spawn_reloader(&self) {
        let state = self.clone();
        tokio::spawn(async move {
            loop {
                match PgListener::connect_with(&state.pool).await {
                    Ok(mut l) => {
                        if let Err(e) = l.listen("lanka_release").await {
                            tracing::warn!(error = %e, "LISTEN failed");
                        } else {
                            loop {
                                match tokio::time::timeout(Duration::from_secs(300), l.recv()).await
                                {
                                    Ok(Ok(n)) => tracing::info!(
                                        payload = n.payload(),
                                        "release notification"
                                    ),
                                    Ok(Err(e)) => {
                                        tracing::warn!(error = %e, "listener error; reconnecting");
                                        break;
                                    }
                                    Err(_) => {} // periodic refresh
                                }
                                if let Err(e) = state.reload().await {
                                    tracing::error!(error = %e, "catalog reload failed");
                                }
                            }
                        }
                    }
                    Err(e) => tracing::warn!(error = %e, "listener connect failed"),
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });
    }
}

// ───────────────────────────── errors ──────────────────────────────────────

type ApiResult = Result<Response, ApiError>;

/// The problem document (documentation name used by the handler annotations).
pub type ErrorBody = lanka_core::Problem;

/// The public site origin: `LANKA_PUBLIC_BASE_URL` when set and absolute,
/// else the profile's `site.base_url` (06 §2.0); `""` when neither is known.
fn site_origin(cat: &Catalog) -> String {
    let profile = cat
        .profile
        .as_deref()
        .map(|p| p.spec.site.base_url.as_str());
    match lanka_core::PublicBase::global().configured() {
        Some(c) if !c.is_empty() => c.to_owned(),
        _ => profile
            .map(|b| b.trim_end_matches('/').to_owned())
            .unwrap_or_default(),
    }
}

/// The request path and query (`links.self`).
fn path_and_query(uri: &Uri) -> String {
    uri.path_and_query()
        .map_or_else(|| uri.path().to_owned(), |p| p.as_str().to_owned())
}

/// The revision of the response representations within a contract version.
/// Bump it when responses gain or change fields with no contract bump and no
/// data change (2: the exact geometry counts on `/v2/tiles` layers and
/// `/v2/datasets/{id}`), so a deploy does not revalidate (304) bodies cached
/// before it.
const REPRESENTATION: u32 = 2;

/// `"<data_version>-<hash(path, query, dsvs touched)>"`.
fn etag_of(uri: &Uri, meta: &Meta) -> String {
    etag_with(uri, meta, None)
}

/// [`etag_of`] with a hash of what else the body is built from (`extra`):
/// the tilesets of `/v2/tiles`, which a rebuild changes with the same dsvs.
fn etag_with(uri: &Uri, meta: &Meta, extra: Option<u64>) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    // the response shape is part of the representation: a body cached under
    // an earlier contract, or an earlier revision of it, must not be
    // revalidated (304) as this one
    lanka_core::envelope::CONTRACT_VERSION.hash(&mut h);
    REPRESENTATION.hash(&mut h);
    extra.hash(&mut h);
    uri.path().hash(&mut h);
    uri.query().unwrap_or_default().hash(&mut h);
    meta.dataset_versions
        .iter()
        .for_each(|d| d.dsv.hash(&mut h));
    format!(
        "\"{}-{:016x}\"",
        meta.data_version.as_deref().unwrap_or("0"),
        h.finish()
    )
}

const CACHE_FLOATING: &str = "public, max-age=300, stale-while-revalidate=86400";
/// Responses pinned to a release or exact versions: their data never
/// changes (boundary geometry is release-pinned with WP-10, hence not
/// `immutable` yet).
const CACHE_PINNED: &str = "public, max-age=86400, stale-while-revalidate=604800";

/// 304 when `If-None-Match` carries `etag`.
fn not_modified(headers: &HeaderMap, etag: &str, cache: &'static str) -> Option<Response> {
    let hit = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag || t.trim() == "*"));
    if !hit {
        return None;
    }
    let mut res = StatusCode::NOT_MODIFIED.into_response();
    if let Ok(v) = HeaderValue::from_str(etag) {
        res.headers_mut().insert(header::ETAG, v);
    }
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    Some(res)
}

fn with_cache(mut res: Response, etag: &str, cache: &'static str) -> ApiResult {
    let etag_val = HeaderValue::from_str(etag).map_err(|_| ApiError::internal("etag"))?;
    res.headers_mut().insert(header::ETAG, etag_val);
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    Ok(res)
}

/// Serialises an OK envelope with ETag/Cache-Control, honouring If-None-Match.
fn respond<T: Serialize>(
    headers: &HeaderMap,
    uri: &axum::http::Uri,
    payload: T,
    meta: Meta,
) -> ApiResult {
    respond_cached(headers, uri, payload, meta, CACHE_FLOATING)
}

fn respond_cached<T: Serialize>(
    headers: &HeaderMap,
    uri: &axum::http::Uri,
    payload: T,
    meta: Meta,
    cache: &'static str,
) -> ApiResult {
    let etag = etag_of(uri, &meta);
    if let Some(r) = not_modified(headers, &etag, cache) {
        return Ok(r);
    }
    with_cache(
        axum::Json(Envelope::ok(payload, meta).with_self(&path_and_query(uri))).into_response(),
        &etag,
        cache,
    )
}

/// A page of a collection (ADR 0030 §5): the envelope with `meta.page`,
/// `links.first` / `links.next`, plus `Link: <…>; rel="next"` and
/// `X-Total-Count`. No caching headers (see [`respond_page`]).
pub(crate) fn page_response<T: Serialize>(
    uri: &Uri,
    items: Vec<T>,
    meta: Meta,
    page: PageMeta,
) -> Response {
    let pq = path_and_query(uri);
    let mut res =
        axum::Json(Envelope::page(items, meta, page.clone()).with_self(&pq)).into_response();
    paging_headers(res.headers_mut(), &pq, &page);
    res
}

/// [`page_response`] with ETag/Cache-Control, honouring If-None-Match.
pub(crate) fn respond_page<T: Serialize>(
    headers: &HeaderMap,
    uri: &Uri,
    items: Vec<T>,
    meta: Meta,
    page: PageMeta,
    cache: &'static str,
) -> ApiResult {
    respond_page_with(headers, uri, items, meta, page, cache, None)
}

/// [`respond_page`] whose ETag also covers `extra`, a hash of what else the
/// page is built from (see [`etag_with`]).
pub(crate) fn respond_page_with<T: Serialize>(
    headers: &HeaderMap,
    uri: &Uri,
    items: Vec<T>,
    meta: Meta,
    page: PageMeta,
    cache: &'static str,
    extra: Option<u64>,
) -> ApiResult {
    let etag = etag_with(uri, &meta, extra);
    if let Some(r) = not_modified(headers, &etag, cache) {
        return Ok(r);
    }
    with_cache(page_response(uri, items, meta, page), &etag, cache)
}

/// An OK envelope serialized with an empty `meta.request_id`: bytes that
/// are the same for every request (for body-hash ETags). Pass the final
/// body through [`with_request_id`].
pub(crate) fn stable_envelope<T: Serialize>(payload: T, meta: Meta) -> Result<Vec<u8>, ApiError> {
    let mut env = Envelope::ok(payload, meta);
    lanka_core::envelope::to_vec_stable(&mut env).map_err(ApiError::internal)
}

/// Puts the request id into bytes made by [`stable_envelope`] (a no-op
/// for any other body).
pub(crate) fn with_request_id(body: Vec<u8>) -> Vec<u8> {
    match lanka_core::request::current() {
        Some(c) => lanka_core::envelope::insert_request_id(body, &c.request_id),
        None => body,
    }
}

/// The position encoded in `cursor`, if one was sent; `invalid_cursor` when
/// it was not issued for this endpoint with these filters.
pub(crate) fn decode_cursor<P: serde::de::DeserializeOwned>(
    uri: &Uri,
    cursor: Option<&str>,
) -> Result<Option<P>, ApiError> {
    let fp = cursor::fingerprint(uri.path(), uri.query());
    cursor
        .filter(|c| !c.is_empty())
        .map(|c| cursor::decode(&fp, c))
        .transpose()
        .map_err(ApiError::from)
}

/// A cursor for `position`, bound to the filters of `uri`.
pub(crate) fn encode_cursor<P: Serialize>(uri: &Uri, position: &P) -> String {
    cursor::encode(&cursor::fingerprint(uri.path(), uri.query()), position)
}

fn parse_pcode(cat: &Catalog, s: &str) -> Result<Pcode, ApiError> {
    query::parse_pcode(cat, s).map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))
}

/// Dataset ids touched by a response plus the boundary dataset (from the profile).
fn with_boundaries<'a>(cat: &'a Catalog, ids: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let mut v: Vec<&str> = ids.into_iter().collect();
    v.extend(cat.boundary_dataset());
    v
}

// ───────────────────────────── handlers ────────────────────────────────────

use crate::openapi::{
    BadRequest, Gone, InternalError, MethodNotAllowed, NotAcceptable, NotFound, Unavailable,
};

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct HealthParams {
    /// `1` (or `true`) adds the PostGIS version, migration version, replica lag and counts.
    #[param(example = "1")]
    pub deep: Option<String>,
}

fn no_store(mut res: Response) -> Response {
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// Liveness and readiness
///
/// 200 when Postgres answers and a release is loaded; otherwise 503 `unavailable`, with the
/// same health object in the problem's `health` member. Never cached.
#[utoipa::path(get, path = "/v2/health", tag = "ops", operation_id = "health", params(HealthParams),
    responses((status = 200, description = "Ready", body = Envelope<status::Health>),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 503, response = Unavailable)))]
async fn health(State(st): State<AppState>, StrictQuery(p): StrictQuery<HealthParams>) -> Response {
    let cat = st.catalog();
    let latency = status::db_latency_ms(&st.pool).await;
    let deep = if latency.is_some() && matches!(p.deep.as_deref(), Some("1" | "true")) {
        let scheme = cat.profile.as_deref().map_or("admin", |p| p.admin_scheme());
        match status::deep_health(&st.pool, scheme).await {
            Ok((postgis, migration_version, replica_lag_s, admin_units)) => {
                Some(status::DeepHealth {
                    postgis,
                    migration_version,
                    replica_lag_s,
                    admin_units,
                    datasets_published: cat
                        .datasets
                        .values()
                        .filter(|d| d.current.is_some())
                        .count(),
                })
            }
            Err(e) => {
                tracing::warn!(error = %e, "deep health failed");
                None
            }
        }
    } else {
        None
    };
    let ready = latency.is_some() && cat.data_version.is_some();
    let h = status::Health {
        status: if ready { "ok" } else { "unavailable" }.to_owned(),
        data_version: cat.data_version.clone(),
        db: status::DbHealth {
            ok: latency.is_some(),
            latency_ms: latency,
        },
        store: status::StoreHealth {
            ok: st.store_dir.as_ref().is_none_or(|d| d.is_dir()),
        },
        grids_mapped: u32::try_from(st.grids().mapped_count()).unwrap_or(u32::MAX),
        uptime_s: st.started.elapsed().as_secs(),
        engine_version: lanka_core::ENGINE_VERSION.to_owned(),
        git_rev: lanka_core::git_rev(),
        country: cat.profile.as_deref().map(|p| p.spec.id.clone()),
        deep,
    };
    if !ready {
        let why = if latency.is_none() {
            "The database is unreachable."
        } else {
            "No release is loaded yet."
        };
        return ApiError::code(ProblemCode::Unavailable, why)
            .with_version(cat.data_version.clone())
            .with_extension(
                "health",
                serde_json::to_value(&h).unwrap_or(serde_json::Value::Null),
            )
            .into_response();
    }
    let body = Envelope::ok(h, Meta::bare(cat.data_version.clone()));
    no_store(axum::Json(body).into_response())
}

/// Ops reads are never cached.
fn ops_ok<T: Serialize>(cat: &Catalog, payload: T) -> Response {
    no_store(
        axum::Json(Envelope::ok(payload, Meta::bare(cat.data_version.clone()))).into_response(),
    )
}

/// Health summary
///
/// `overall` (ok | degraded | down), the state of every component and the engine version.
/// Always 200: the body says what is wrong. Cached in-process for 30 s; holds no secrets.
#[utoipa::path(get, path = "/v2/status", tag = "ops", operation_id = "status_summary",
    responses((status = 200, description = "Health report", body = Envelope<lanka_core::health::HealthReport>),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError)))]
async fn status_summary(
    State(st): State<AppState>,
    StrictQuery(_none): StrictQuery<NoParams>,
) -> Response {
    let cat = st.catalog();
    ops_ok(&cat, monitor::status_payload(&st).await)
}

/// An endpoint without query parameters (only `lang`).
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct NoParams {}

/// Public incidents
///
/// Recent `incident` issues of the GitHub repository (the external probe's alerts; the same
/// object as `public_incidents` in `/v2/status`), cached for 10 minutes; fails soft with
/// `stale: true`.
#[utoipa::path(get, path = "/v2/status/outages", tag = "ops", operation_id = "status_outages",
    responses((status = 200, description = "Public incidents", body = Envelope<Vec<monitor::Outage>>),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError)))]
async fn status_outages(
    State(st): State<AppState>,
    StrictQuery(_none): StrictQuery<NoParams>,
) -> Response {
    let cat = st.catalog();
    ops_ok(&cat, monitor::public_incidents(true).await)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SourcesParams {
    /// Only sources in this state: fresh | due | overdue | failing | in_review |
    /// expected_missing | never_run | paused | retired.
    #[param(example = "overdue")]
    pub state: Option<String>,
    /// `1` (or `true`) = only sources with an implemented connector.
    #[param(example = "1")]
    pub schedulable: Option<String>,
}

/// Source freshness
///
/// Per-source freshness, last run and next check, for every registered source.
#[utoipa::path(get, path = "/v2/status/sources", tag = "ops", operation_id = "status_sources", params(SourcesParams),
    responses((status = 200, description = "Every source", body = Envelope<Vec<status::SourceStatus>>),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn status_sources(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<SourcesParams>,
) -> ApiResult {
    let cat = st.catalog();
    let sched = p.schedulable.as_deref().map(|v| matches!(v, "1" | "true"));
    let rows = status::sources(
        &st.pool,
        p.state.as_deref().filter(|s| !s.is_empty()),
        sched,
    )
    .await
    .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    Ok(ops_ok(&cat, rows))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DatasetsStatusParams {
    /// Only datasets in this state: published | approved | in_review | unpublished | withdrawn.
    #[param(example = "published")]
    pub state: Option<String>,
}

/// Dataset currency
///
/// Per-dataset currency: the released version and any pending (approved or in review) version.
#[utoipa::path(get, path = "/v2/status/datasets", tag = "ops", operation_id = "status_datasets", params(DatasetsStatusParams),
    responses((status = 200, description = "Every dataset", body = Envelope<Vec<status::DatasetStatus>>),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn status_datasets(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<DatasetsStatusParams>,
) -> ApiResult {
    let cat = st.catalog();
    let rows = status::datasets(&st.pool, p.state.as_deref().filter(|s| !s.is_empty()))
        .await
        .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    Ok(ops_ok(&cat, rows))
}

const RUNS_DEFAULT: u32 = 50;
const RUNS_MAX: u32 = 200;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RunsParams {
    /// RFC 3339 timestamp: only runs started at or after it.
    #[param(example = "2026-12-01T00:00:00Z")]
    pub since: Option<String>,
    /// Only runs of this source id.
    #[param(example = "wdi-lka")]
    pub source: Option<String>,
    /// Only runs with this outcome: running | succeeded | no_change | needs_review | failed.
    #[param(example = "failed")]
    pub status: Option<String>,
    /// Opaque cursor from `links.next` of the previous page.
    #[param(example = "dGhpcy1pcy1vcGFxdWU")]
    pub cursor: Option<String>,
    /// Page size, 1–200.
    #[param(default = 50, minimum = 1, maximum = 200, example = 50)]
    pub limit: Option<i64>,
}

/// Run history
///
/// Ingestion runs, newest first, as a cursor-paged collection (`meta.page.total` is null).
#[utoipa::path(get, path = "/v2/status/runs", tag = "ops", operation_id = "status_runs", params(RunsParams),
    responses((status = 200, description = "A page of runs", body = Envelope<Vec<status::RunRecord>>),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn status_runs(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<RunsParams>,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let dv = || cat.data_version.clone();
    let limit = page_limit(p.limit, RUNS_DEFAULT, RUNS_MAX)?;
    let since = match p.since.as_deref().filter(|s| !s.is_empty()) {
        None => None,
        Some(s) => Some(
            s.parse::<sqlx::types::chrono::DateTime<sqlx::types::chrono::Utc>>()
                .map_err(|_| {
                    ApiError::invalid_param("since", "since must be an RFC 3339 timestamp")
                        .with_version(dv())
                })?,
        ),
    };
    let before: Option<i64> = decode_cursor(&uri, p.cursor.as_deref())?;
    let page = status::runs(
        &st.pool,
        since,
        p.source.as_deref().filter(|s| !s.is_empty()),
        p.status.as_deref().filter(|s| !s.is_empty()),
        before,
        i64::from(limit),
    )
    .await
    .map_err(|e| ApiError::from(e).with_version(dv()))?;
    let next = page.next_cursor.map(|id| encode_cursor(&uri, &id));
    let pm = PageMeta::new(limit, page.runs.len(), None, next);
    Ok(no_store(page_response(
        &uri,
        page.runs,
        Meta::bare(dv()),
        pm,
    )))
}

const EVENTS_DEFAULT: u32 = 100;
const EVENTS_MAX: u32 = 1000;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct EventsParams {
    /// Only events with an id greater than this one (to follow the feed from the last id seen).
    #[param(default = 0, minimum = 0, example = 1200)]
    pub after: Option<i64>,
    /// Minimum level: debug | info | warn | error.
    #[param(example = "warn")]
    pub level: Option<String>,
    /// Only events of this source id.
    #[param(example = "wdi-lka")]
    pub source: Option<String>,
    /// Opaque cursor from `links.next` of the previous page.
    #[param(example = "dGhpcy1pcy1vcGFxdWU")]
    pub cursor: Option<String>,
    /// Page size, 1–1000.
    #[param(default = 100, minimum = 1, maximum = 1000, example = 100)]
    pub limit: Option<i64>,
}

/// Event feed
///
/// Append-only run events with strictly increasing ids, oldest first, as a cursor-paged
/// collection. `Accept: application/x-ndjson` returns the page as NDJSON with the paging in the
/// `Link` header.
#[utoipa::path(get, path = "/v2/status/events", tag = "ops", operation_id = "status_events", params(EventsParams),
    responses((status = 200, description = "A page of events",
               content((Envelope<Vec<status::EventRecord>> = "application/json"), (String = "application/x-ndjson"))),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn status_events(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<EventsParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let dv = || cat.data_version.clone();
    let limit = page_limit(p.limit, EVENTS_DEFAULT, EVENTS_MAX)?;
    if p.after.is_some_and(|a| a < 0) {
        return Err(ApiError::invalid_param("after", "after must be 0 or more").with_version(dv()));
    }
    let from: Option<i64> = decode_cursor(&uri, p.cursor.as_deref())?;
    let after = p.after.unwrap_or(0).max(from.unwrap_or(0));
    let rows = status::events(
        &st.pool,
        after,
        p.level.as_deref().filter(|s| !s.is_empty()),
        p.source.as_deref().filter(|s| !s.is_empty()),
        i64::from(limit),
    )
    .await
    .map_err(|e| ApiError::from(e).with_version(dv()))?;
    let full = rows.len() >= usize::try_from(limit).unwrap_or(usize::MAX);
    let next = rows
        .last()
        .filter(|_| full)
        .map(|r| encode_cursor(&uri, &r.id));
    let pm = PageMeta::new(limit, rows.len(), None, next);
    let ndjson = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("application/x-ndjson"));
    if ndjson {
        let mut body = String::new();
        for r in &rows {
            body.push_str(&serde_json::to_string(r).map_err(ApiError::internal)?);
            body.push('\n');
        }
        let mut res = body.into_response();
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/x-ndjson"),
        );
        paging_headers(res.headers_mut(), &path_and_query(&uri), &pm);
        return Ok(no_store(res));
    }
    Ok(no_store(page_response(&uri, rows, Meta::bare(dv()), pm)))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct IncidentsParams {
    /// `1` (or `true`) = open incidents only.
    #[param(example = "1")]
    pub open: Option<String>,
    /// At most this many incidents, newest first (1–500).
    #[param(default = 100, minimum = 1, maximum = 500, example = 20)]
    pub limit: Option<i64>,
}

/// Incidents
///
/// Persistent conditions, opened and closed automatically, newest first.
#[utoipa::path(get, path = "/v2/status/incidents", tag = "ops", operation_id = "status_incidents", params(IncidentsParams),
    responses((status = 200, description = "Incidents", body = Envelope<Vec<status::Incident>>),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn status_incidents(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<IncidentsParams>,
) -> ApiResult {
    let cat = st.catalog();
    let limit = page_limit(p.limit, 100, 500)?;
    let rows = status::incidents(
        &st.pool,
        matches!(p.open.as_deref(), Some("1" | "true")),
        i64::from(limit),
    )
    .await
    .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    Ok(ops_ok(&cat, rows))
}

/// Area profile
///
/// Hierarchy, children and the latest value of every indicator for one p-code.
#[utoipa::path(get, path = "/v2/areas/{pcode}", tag = "areas", operation_id = "area",
    params(("pcode" = String, Path, description = "COD-AB p-code: LK, LK1, LK11, LK1103, LK1103005", example = "LK11"),
           NoParams),
    responses((status = 200, description = "The area profile", body = Envelope<query::AreaProfile>),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn area(
    State(st): State<AppState>,
    Path(pcode): Path<String>,
    StrictQuery(_none): StrictQuery<NoParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let pcode = parse_pcode(&cat, &pcode)?;
    let (profile, touched) = query::area_profile(&st.pool, &cat, &pcode)
        .await
        .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    let mut next: Vec<Link> = profile
        .indicators
        .iter()
        .take(3)
        .map(|i| {
            Link::new(
                "series",
                format!(
                    "/v2/indicators/{}/series?geo={}",
                    i.indicator_id, profile.pcode
                ),
            )
        })
        .collect();
    if let Some(p) = profile.ancestors.last() {
        next.push(Link::new("parent", format!("/v2/areas/{}", p.pcode)));
    }
    let meta = cat.meta_for(
        with_boundaries(&cat, touched.iter().map(String::as_str)),
        next,
    );
    respond(&headers, &uri, profile, meta)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SeriesParams {
    /// Comma-separated p-codes (at most 25).
    #[param(example = "LK,LK11")]
    pub geo: Option<String>,
    /// First period (inclusive): YYYY, YYYY-Qn, YYYY-MM or YYYY-MM-DD.
    #[param(example = "2015")]
    pub from: Option<String>,
    /// Last period (inclusive).
    #[param(example = "2024")]
    pub to: Option<String>,
    /// Dimension codes `key:code,…` (the canonical `key=code;…` is accepted too): the exact
    /// combination, or only some of its pairs (`head:111`), which returns every combination
    /// holding them (an unknown code returns no series); default: every combination.
    #[param(example = "sex:female")]
    pub dims: Option<String>,
    /// `printed_label`: also return, on each point, the row label as the source table printed it
    /// (`"111 Ministry of Health"`), where the source locator carries one.
    #[param(example = "printed_label")]
    pub include: Option<String>,
    /// `json` (default) | `csv` (RFC 4180, the long-form columns of `/v2/data`); or `Accept`.
    #[param(default = "json", example = "csv")]
    pub format: Option<String>,
    /// `YYYY-MM-DD`: redirect (302) to this URL pinned to the last release on or before that
    /// date. Not taken by `/v2/r/{data_version}/…`.
    #[param(example = "2026-12-01")]
    pub as_of: Option<String>,
}

/// The `include` list of a series request: only `printed_label` is known.
pub(crate) fn include_labels(include: Option<&str>) -> Result<bool, ApiError> {
    let mut labels = false;
    for part in include
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match part {
            "printed_label" => labels = true,
            other => {
                return Err(ApiError::invalid_param(
                    "include",
                    format!("include \"{other}\": valid values: printed_label"),
                ));
            }
        }
    }
    Ok(labels)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CoverageParams {
    /// Opaque cursor from `links.next` of the previous page.
    #[param(example = "AAAAAAAAAAAiNDIi")]
    pub cursor: Option<String>,
    /// Page size, 1–5 (there are at most five admin levels).
    #[param(default = 5, minimum = 1, maximum = 5, example = 5)]
    pub limit: Option<i64>,
}

/// Indicator coverage
///
/// For each admin level the indicator is published at (directly or completed from a roll-up):
/// the number of units with a value in the latest period, that period, the dataset the values
/// come from, and the periods each dimension combination holds (`combinations[].dims` is an
/// object). A collection of at most five levels, national first (one page in practice); a level
/// without data is absent.
#[utoipa::path(get, path = "/v2/indicators/{id}/coverage", tag = "indicators", operation_id = "indicator_coverage",
    params(("id" = String, Path, description = "Indicator id", example = "census24.pop_total"), CoverageParams),
    responses((status = 200, description = "Coverage by level", body = Envelope<Vec<query::LevelSupport>>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 410, response = Gone),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn indicator_coverage(
    State(st): State<AppState>,
    Path(id): Path<String>,
    StrictQuery(p): StrictQuery<CoverageParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let limit = page_limit(p.limit, 5, 5).map_err(|e| e.with_version(cat.data_version.clone()))?;
    let rows = query::indicator_coverage(&st.pool, &cat, &id)
        .await
        .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    let (rows, pm) = collection::slice(&uri, rows, p.cursor.as_deref(), limit)?;
    let ids = rows
        .iter()
        .map(|r| r.dataset_id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let meta = cat.meta_for(ids, vec![]);
    respond_page(&headers, &uri, rows, meta, pm, CACHE_FLOATING)
}

/// Indicator time series
///
/// Time series of one indicator for up to 25 areas, with the observation id of every point;
/// values rounded. A line completed from a published roll-up names it in `completed_from` and
/// its dataset in `source_dataset`. `format=csv` returns the long-form rows of `/v2/data` (RFC
/// 4180, provenance in `Link: rel="describedby"`). The response carries `Link:
/// </v2/r/<data_version>/…>; rel="permalink"`; `as_of=YYYY-MM-DD` redirects (302) to the URL
/// pinned to the last release on or before that date (404 `unknown_release` when none).
#[utoipa::path(get, path = "/v2/indicators/{id}/series", tag = "indicators", operation_id = "series",
    params(("id" = String, Path, description = "Indicator id", example = "wdi.sp_pop_totl"), SeriesParams),
    responses((status = 200, description = "The series (JSON envelope; CSV with `format=csv`)",
               content((Envelope<query::Series> = "application/json"), (String = "text/csv"))),
              (status = 302, description = "`as_of`: the pinned URL of the release in `Location`"),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 406, response = NotAcceptable),
              (status = 410, response = Gone),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn series(
    State(st): State<AppState>,
    Path(id): Path<String>,
    StrictQuery(p): StrictQuery<SeriesParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    data_api::series_response(&st, None, id, p, &headers, &uri).await
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MapParams {
    /// Admin level 0–4.
    #[param(default = 2, minimum = 0, maximum = 4, example = "2")]
    pub level: Option<String>,
    /// Period; default: the latest held at that level.
    #[param(example = "2024")]
    pub period: Option<String>,
    /// Only units under this p-code.
    #[param(example = "LK1")]
    pub parent: Option<String>,
    /// Dimension codes `key:code,…` (the canonical `key=code;…` is accepted too): the exact
    /// combination; default: the first available.
    #[param(example = "sex:total")]
    pub dims: Option<String>,
    /// `json` (default) | `csv` (RFC 4180, the long-form columns of `/v2/data`); or `Accept`.
    #[param(default = "json", example = "csv")]
    pub format: Option<String>,
    /// `YYYY-MM-DD`: redirect (302) to this URL pinned to the last release on or before that
    /// date. Not taken by `/v2/r/{data_version}/…`.
    #[param(example = "2026-12-01")]
    pub as_of: Option<String>,
}

fn parse_level(v: Option<&str>, default: Option<i16>) -> Result<i16, ApiError> {
    match v.map(str::trim) {
        None | Some("") => {
            default.ok_or_else(|| ApiError::missing_param("level", "level is required (0..4)"))
        }
        Some(l) => l
            .parse()
            .map_err(|_| ApiError::invalid_param("level", "level must be an integer 0..4")),
    }
}

/// Choropleth data
///
/// Values of one indicator on one admin level as parallel arrays (`pcodes[i]` ↔ `values[i]`)
/// plus quantile breaks; no geometry; values rounded. `format=csv` returns one long-form row per
/// unit (the columns of `/v2/data`, `obs_id` empty). The response carries `Link:
/// </v2/r/<data_version>/…>; rel="permalink"`; `as_of=YYYY-MM-DD` redirects (302) to the URL
/// pinned to the last release on or before that date (404 `unknown_release` when none).
#[utoipa::path(get, path = "/v2/indicators/{id}/map", tag = "indicators", operation_id = "indicator_map",
    params(("id" = String, Path, description = "Indicator id", example = "census24.pop_total"), MapParams),
    responses((status = 200, description = "The map arrays (JSON envelope; CSV with `format=csv`)",
               content((Envelope<query::MapData> = "application/json"), (String = "text/csv"))),
              (status = 302, description = "`as_of`: the pinned URL of the release in `Location`"),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 406, response = NotAcceptable),
              (status = 410, response = Gone),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn indicator_map(
    State(st): State<AppState>,
    Path(id): Path<String>,
    StrictQuery(p): StrictQuery<MapParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    data_api::map_response(&st, None, id, p, &headers, &uri).await
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FrameParams {
    /// Comma-separated indicator ids (at most 8).
    #[param(example = "census24.pop_total,census24.sex_ratio")]
    pub indicators: Option<String>,
    /// Admin level (0 = national … 4). Required.
    #[param(minimum = 0, maximum = 4, example = "2")]
    pub level: Option<String>,
    /// Geography scheme; default: the admin scheme (the only one served today).
    #[param(example = "admin")]
    pub scheme: Option<String>,
    /// Only units under this p-code.
    #[param(example = "LK1")]
    pub parent: Option<String>,
    /// Comma-separated period codes, or `latest` (default: the latest held at the level, per indicator).
    #[param(example = "2012,2024")]
    pub periods: Option<String>,
    /// First period (inclusive), instead of `periods`.
    #[param(example = "2015")]
    pub from: Option<String>,
    /// Last period (inclusive).
    #[param(example = "2024")]
    pub to: Option<String>,
    /// `[<indicator>:]<pairs>` entries separated by `|`, pairs `key:code,…` (or the canonical
    /// `key=code;…`); an entry selects the combinations containing its pairs (default: every
    /// combination).
    #[param(example = "census24.pop_total:sex:total|sex:female")]
    pub dims: Option<String>,
    /// Comma-separated exact dataset versions (`dsv_…`) to read instead of the release's.
    #[param(example = "dsv_0123456789abcdef")]
    pub dsv: Option<String>,
    /// `json` | `arrow` (Arrow IPC stream) | `parquet` | `csv`; or `Accept`.
    #[param(default = "json", example = "json")]
    pub format: Option<String>,
    /// `YYYY-MM-DD`: redirect (302) to this URL pinned to the last release on or before that
    /// date. Not taken by `/v2/r/{data_version}/frame`.
    #[param(example = "2026-12-01")]
    pub as_of: Option<String>,
}

fn split_list(s: Option<&str>) -> Vec<String> {
    s.unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

async fn frame_response(
    st: &AppState,
    release: Option<String>,
    p: FrameParams,
    headers: &HeaderMap,
    uri: &Uri,
) -> ApiResult {
    let cat = st.catalog();
    let dv = || cat.data_version.clone();
    if p.as_of.is_some() && release.is_some() {
        return Err(ApiError::code(
            ProblemCode::InvalidQuery,
            "`as_of` resolves an unpinned URL to a release; this URL is already pinned.",
        )
        .with_item(ProblemItem::new("as_of", "not taken by pinned URLs")));
    }
    if let Some(a) = p.as_of.as_deref() {
        return data_api::as_of_redirect(st, uri, a).await;
    }
    let level = parse_level(p.level.as_deref(), None).map_err(|e| e.with_version(dv()))?;
    let format = data_api::negotiate(
        p.format.as_deref(),
        headers,
        &["json", "arrow", "parquet", "csv"],
    )
    .map_err(|e| e.with_version(dv()))?;
    let q = lanka_core::frame::FrameQuery {
        indicators: split_list(p.indicators.as_deref()),
        level,
        scheme: p.scheme.filter(|s| !s.is_empty()),
        parent: p.parent.filter(|s| !s.is_empty()),
        periods: split_list(p.periods.as_deref()),
        from: p.from.filter(|s| !s.is_empty()),
        to: p.to.filter(|s| !s.is_empty()),
        dims: p.dims.filter(|s| !s.is_empty()),
        pin: lanka_core::frame::FramePin {
            release,
            dsvs: split_list(p.dsv.as_deref()),
        },
    };
    let pinned = !q.pin.is_current();
    let cache = if pinned { CACHE_PINNED } else { CACHE_FLOATING };
    // Current release: the dsv set is known from the snapshot, so a
    // revalidation is answered without touching Postgres.
    if !pinned {
        let ds: Vec<&str> = q
            .indicators
            .iter()
            .filter_map(|i| cat.indicators.get(i).map(|x| x.dataset_id.as_str()))
            .collect();
        let etag = etag_of(uri, &cat.meta_for(with_boundaries(&cat, ds), Vec::new()));
        if let Some(mut r) = not_modified(headers, &etag, cache) {
            data_api::permalink(&mut r, &cat, uri);
            return Ok(r);
        }
    }
    let f = lanka_core::frame::frame(&st.pool, &cat, &q)
        .await
        .map_err(|e| ApiError::from(e).with_version(dv()))?;
    let mut meta = cat.meta_for(
        with_boundaries(&cat, f.versions.iter().map(|v| v.dataset.as_str())),
        Vec::new(),
    );
    if pinned {
        meta.data_version.clone_from(&f.data_version);
        for v in &f.versions {
            if let Some(m) = meta
                .dataset_versions
                .iter_mut()
                .find(|m| m.dataset == v.dataset)
            {
                *m = v.clone();
            }
        }
    }
    let mut res = match format {
        "arrow" | "parquet" | "csv" => {
            let etag = etag_of(uri, &meta);
            if let Some(r) = not_modified(headers, &etag, cache) {
                return Ok(r);
            }
            let (body, ctype) = match format {
                "arrow" => (
                    frame_codec::arrow(&f, &meta)
                        .map_err(|e| ApiError::internal(format!("arrow encode: {e}")))?,
                    frame_codec::ARROW_STREAM,
                ),
                "parquet" => (
                    frame_codec::parquet(&f, &meta)
                        .map_err(|e| ApiError::internal(format!("parquet encode: {e}")))?,
                    frame_codec::PARQUET,
                ),
                _ => (frame_codec::csv(&f).into_bytes(), "text/csv; charset=utf-8"),
            };
            let mut res = body.into_response();
            let h = res.headers_mut();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ctype));
            if let Some(v) = meta
                .data_version
                .as_deref()
                .and_then(|v| HeaderValue::from_str(v).ok())
            {
                h.insert("x-data-version", v);
            }
            let versions: Vec<String> = meta
                .dataset_versions
                .iter()
                .map(|d| format!("{}={}", d.dataset, d.dsv))
                .collect();
            if let Ok(v) = HeaderValue::from_str(&versions.join(",")) {
                h.insert("x-dataset-versions", v);
            }
            if let Some(d) = meta.dataset_versions.first() {
                lanka_core::http::described_by(h, &format!("/v2/datasets/{}", d.dataset));
            }
            with_cache(res, &etag, cache)?
        }
        _ => respond_cached(headers, uri, f, meta, cache)?,
    };
    if !pinned {
        data_api::permalink(&mut res, &cat, uri);
    }
    Ok(res)
}

/// Indicator frame
///
/// Values of up to 8 indicators on one admin level, across periods and dims, as one code array
/// plus one value array per (indicator, dims, period) — for MapLibre `feature-state` joins
/// (10 §3.1). `codes` are every unit of the reference boundary set at the level (under
/// `parent`); `null` = no value; values rounded. `format=arrow` returns the same table as an
/// Arrow IPC stream (Float64 values), `format=parquet` as Parquet (zstd; the Arrow schema with
/// `ldl:frame` / `ldl:meta` embedded), `format=csv` a CSV. Limits: 64 columns, 64 periods per
/// indicator, codes × columns ≤ 500,000. The response carries `Link:
/// </v2/r/<data_version>/frame?…>; rel="permalink"`; `as_of=YYYY-MM-DD` redirects (302) to the
/// frame pinned to the last release on or before that date.
#[utoipa::path(get, path = "/v2/frame", tag = "indicators", operation_id = "frame", params(FrameParams),
    responses((status = 200, description = "Frame (JSON envelope; Arrow IPC stream with `format=arrow`; Parquet with `format=parquet`; CSV with `format=csv`)",
               content((Envelope<lanka_core::frame::Frame> = "application/json"),
                       (Vec<u8> = "application/vnd.apache.arrow.stream"),
                       (Vec<u8> = "application/vnd.apache.parquet"), (String = "text/csv"))),
              (status = 302, description = "`as_of`: the pinned URL of the release in `Location`"),
              (status = 304, description = "Not modified (ETag tied to the release and dataset versions)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 406, response = NotAcceptable),
              (status = 410, response = Gone),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn frame(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<FrameParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    frame_response(&st, None, p, &headers, &uri).await
}

/// Indicator frame at a release
///
/// A frame pinned to a release (`data_version`): the values that release served, cacheable
/// for a day. Same parameters (except `as_of`) and formats as `/v2/frame`.
#[utoipa::path(get, path = "/v2/r/{data_version}/frame", tag = "indicators", operation_id = "frame_release",
    params(("data_version" = String, Path, description = "Release id (YYYYMMDD.N)", example = "20261122.1"), FrameParams),
    responses((status = 200, description = "Frame at that release",
               content((Envelope<lanka_core::frame::Frame> = "application/json"),
                       (Vec<u8> = "application/vnd.apache.arrow.stream"),
                       (Vec<u8> = "application/vnd.apache.parquet"), (String = "text/csv"))),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 406, response = NotAcceptable),
              (status = 410, response = Gone),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn frame_release(
    State(st): State<AppState>,
    Path(data_version): Path<String>,
    StrictQuery(p): StrictQuery<FrameParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let valid = data_version.split_once('.').is_some_and(|(d, n)| {
        d.len() == 8
            && d.bytes().all(|b| b.is_ascii_digit())
            && !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
    });
    if !valid {
        return Err(ApiError::invalid_param(
            "data_version",
            "data_version must be YYYYMMDD.N",
        ));
    }
    frame_response(&st, Some(data_version), p, &headers, &uri).await
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ProvenanceParams {
    /// Derived rows: also explain contributors that are themselves derived, this many levels deep (1–3).
    #[param(default = 1, minimum = 1, maximum = 3, example = 1)]
    pub depth: Option<u8>,
}

/// Observation provenance
///
/// Row-level provenance of one observation. Extracted rows: artifact sha256, locator,
/// verbatim value, review. Derived rows (no extract, 04 §6): a `derived` member with the
/// derivation (recipe, method versions, parameters, pinned input versions, fingerprint, code
/// revision), the formula and the contributing input rows recomputed by the method's
/// `explain` over the exact input versions the derivation pinned.
#[utoipa::path(get, path = "/v2/observations/{id}/provenance", tag = "provenance", operation_id = "provenance",
    params(("id" = i64, Path, description = "Observation id", example = 123_456), ProvenanceParams),
    responses((status = 200, description = "The provenance", body = Envelope<query::Provenance>),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn provenance(
    State(st): State<AppState>,
    Path(id): Path<String>,
    StrictQuery(q): StrictQuery<ProvenanceParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let id: i64 = id
        .parse()
        .map_err(|_| ApiError::invalid_param("id", "observation id must be an integer"))?;
    if q.depth.is_some_and(|d| !(1..=3).contains(&d)) {
        return Err(ApiError::invalid_param("depth", "depth must be 1–3"));
    }
    let p = query::provenance(&st.pool, &cat, id)
        .await
        .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    let mut datasets = vec![p.dataset_id.clone()];
    let mut payload = serde_json::to_value(&p).map_err(ApiError::internal)?;
    if p.artifact_sha256.is_none()
        && let Ok(profile) = cat.profile()
    {
        let geo = lanka_enrich::provenance::GeoContext {
            calendars: profile.calendars.clone(),
            reference_set: profile.spec.admin.reference_boundary_set.clone(),
            scheme: profile.spec.admin.scheme.clone(),
            store_root: st.store_dir.clone(),
        };
        let methods = lanka_enrich::Methods::builtin();
        let depth = q.depth.unwrap_or(1);
        match lanka_enrich::provenance::explain_obs(&st.pool, &geo, &methods, id, depth).await {
            Ok(Some(d)) => {
                if let Some(ins) = d
                    .pointer("/derivation/inputs")
                    .and_then(serde_json::Value::as_array)
                {
                    datasets.extend(
                        ins.iter()
                            .filter_map(|i| i["dataset"].as_str().map(str::to_owned)),
                    );
                }
                payload["derived"] = d;
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(obs_id = id, error = %format!("{e:#}"), "explaining a derived row");
                payload["derived"] = serde_json::json!({ "error": format!("{e:#}") });
            }
        }
    }
    let meta = cat.meta_for(datasets.iter().map(String::as_str), Vec::new());
    respond(&headers, &uri, payload, meta)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReverseParams {
    /// Latitude, WGS84 decimal degrees. Required.
    #[param(example = "6.9271")]
    pub lat: Option<String>,
    /// Longitude, WGS84 decimal degrees. Required.
    #[param(example = "79.8612")]
    pub lon: Option<String>,
}

/// Reverse geocode
///
/// The deepest admin unit and the grid cell containing a WGS84 point. 404 `not_in_coverage`
/// outside the country.
#[utoipa::path(get, path = "/v2/reverse", tag = "areas", operation_id = "reverse", params(ReverseParams),
    responses((status = 200, description = "The unit and cell", body = Envelope<query::ReverseResult>),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn reverse(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<ReverseParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let f = |v: Option<&String>, n: &str| -> Result<f64, ApiError> {
        match v.map(|s| s.trim()).filter(|s| !s.is_empty()) {
            None => Err(ApiError::missing_param(
                n,
                format!("{n} is required (decimal degrees)"),
            )),
            Some(s) => s
                .parse::<f64>()
                .ok()
                .filter(|x| x.is_finite())
                .ok_or_else(|| ApiError::invalid_param(n, format!("{n} must be decimal degrees"))),
        }
    };
    let (lat, lon) = (f(p.lat.as_ref(), "lat")?, f(p.lon.as_ref(), "lon")?);
    // Grid path first (O(1), no database) when the cell lies wholly inside one
    // unit; otherwise the polygon path (WP-05).
    let (r, path) = match st.grids().reverse(lat, lon) {
        Some(r) => (r, "grid"),
        None => (
            query::reverse(&st.pool, &cat, lat, lon)
                .await
                .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?,
            "polygon",
        ),
    };
    let next = vec![Link::new("area", format!("/v2/areas/{}", r.unit.pcode))];
    let meta = cat.meta_for(with_boundaries(&cat, []), next);
    let mut res = respond(&headers, &uri, r, meta)?;
    res.headers_mut()
        .insert("x-lanka-reverse", HeaderValue::from_static(path));
    Ok(res)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OEmbedParams {
    /// A map URL of this deployment: `/m/{id}`, `/m/{id}@{seq}`, `/embed/m/{id}`, `/id/map/{id}`. Required.
    #[param(example = "https://lanka-data-layer.prabhavalabs.com/m/ms_0123456789abcdef")]
    pub url: Option<String>,
    /// `json`, the only format served.
    #[param(default = "json", example = "json")]
    pub format: Option<String>,
    /// Maximum iframe width in pixels.
    #[param(example = 800)]
    pub maxwidth: Option<u32>,
    /// Maximum iframe height in pixels.
    #[param(example = 600)]
    pub maxheight: Option<u32>,
}

/// oEmbed of a map URL
///
/// oEmbed 1.0 (`rich`, an iframe to `/embed/m/{id}`) for map URLs (10 §6.1). The body is the
/// oEmbed document itself (a file format, not enveloped). Depends only on the URL and the
/// deployment: it never reads the app plane, so it is cacheable like every `/v2` response.
#[utoipa::path(get, path = "/v2/oembed", tag = "embeds", operation_id = "oembed", params(OEmbedParams),
    responses((status = 200, description = "oEmbed 1.0 rich response", body = lanka_app::embed::OEmbed),
              (status = 400, response = BadRequest),
              (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 406, response = NotAcceptable)))]
async fn oembed(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<OEmbedParams>,
) -> ApiResult {
    let cat = st.catalog();
    let dv = cat.data_version.clone();
    if p.format.as_deref().is_some_and(|f| f != "json") {
        return Err(
            ApiError::code(ProblemCode::NotAcceptable, "Only format=json is served.")
                .with_item(ProblemItem::new("format", "not offered").valid(["json"]))
                .with_version(dv),
        );
    }
    let Some(url) = p.url.as_deref().filter(|u| !u.trim().is_empty()) else {
        return Err(ApiError::missing_param("url", "url is required").with_version(dv));
    };
    let Some(plane) = &st.app else {
        return Err(ApiError::code(
            ProblemCode::NotFound,
            "Maps are not hosted on this deployment (app plane off).",
        )
        .with_version(dv));
    };
    let base = plane.public_url();
    let Some(m) = lanka_app::embed::parse_map_url(url, &base) else {
        return Err(
            ApiError::code(ProblemCode::NotFound, format!("Not a map URL of {base}."))
                .with_version(dv),
        );
    };
    let o = lanka_app::embed::oembed(&m, &base, "Lanka Data Layer", p.maxwidth, p.maxheight);
    let mut res = axum::Json(o).into_response();
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(CACHE_FLOATING),
    );
    Ok(res)
}

/// One tool of the MCP server (documentation shape of [`McpDiscovery`]).
#[derive(Serialize, utoipa::ToSchema)]
pub struct McpToolSummary {
    pub name: String,
    pub title: String,
    pub description: String,
    /// `false` only for `create_map_link`.
    pub read_only: bool,
}

/// What `GET /v2/mcp` returns (documentation shape).
#[derive(Serialize, utoipa::ToSchema)]
pub struct McpDiscovery {
    pub name: String,
    pub title: String,
    /// The `lanka-mcp` crate version.
    pub version: String,
    /// Streamable HTTP endpoint, relative to the site origin.
    pub endpoint: String,
    /// `streamable-http`, `stdio`.
    pub transports: Vec<String>,
    /// Every MCP protocol revision the server speaks, oldest first.
    pub protocol_versions: Vec<String>,
    /// The command that runs the stdio transport.
    pub stdio_command: String,
    /// The registered tools (generated, not hand-written).
    pub tools: Vec<McpToolSummary>,
}

/// MCP discovery
///
/// How to connect an MCP client: endpoint, transports, protocol revisions, the stdio command
/// and the registered tools. The server itself is `POST /mcp` (Streamable HTTP, stateless;
/// clients send `Accept: application/json, text/event-stream`) and `lanka mcp` (stdio).
#[utoipa::path(get, path = "/v2/mcp", tag = "mcp", operation_id = "mcp_discovery",
    responses((status = 200, description = "The MCP server", body = Envelope<McpDiscovery>),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed)))]
async fn mcp_discovery(
    State(st): State<AppState>,
    StrictQuery(_none): StrictQuery<NoParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let payload = lanka_mcp::discovery(&st.mcp_context());
    respond(
        &headers,
        &uri,
        payload,
        Meta::bare(cat.data_version.clone()),
    )
}

/// OpenAPI document
///
/// This document: OpenAPI 3.1, generated from the handlers (ADR 0030 §10). The committed copy
/// is `spec/openapi/v2.json`.
#[utoipa::path(get, path = "/v2/openapi.json", tag = "meta", operation_id = "openapi",
    params(NoParams),
    responses((status = 200, description = "OpenAPI 3.1 document", body = Object),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed)))]
async fn openapi_json(
    State(st): State<AppState>,
    StrictQuery(_none): StrictQuery<NoParams>,
) -> Response {
    let doc = openapi::document(&site_origin(&st.catalog()));
    let mut res = axum::Json(doc).into_response();
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=300"),
    );
    res
}

/// The contract layer's view of the server: the release being served and
/// the public site origin (for problem `type` URIs).
fn contract(state: &AppState) -> lanka_core::http::Contract {
    let st = state.clone();
    lanka_core::http::Contract::new(move || {
        let cat = st.catalog();
        lanka_core::http::ContractInfo {
            data_version: cat.data_version.clone(),
            site: site_origin(&cat),
        }
    })
}

/// The public GET routes of `/v2` (without the MCP discovery and the
/// OpenAPI document): the router serves them, and the MCP tool
/// `read_public_data` calls them in process.
fn public_routes() -> Router<AppState> {
    Router::new()
        .route("/v2/health", get(health))
        .route("/v2/status", get(status_summary))
        .route("/v2/status/sources", get(status_sources))
        .route("/v2/status/datasets", get(status_datasets))
        .route("/v2/status/runs", get(status_runs))
        .route("/v2/status/events", get(status_events))
        .route("/v2/status/incidents", get(status_incidents))
        .route("/v2/status/outages", get(status_outages))
        .route("/v2/areas/{pcode}", get(area))
        .route("/v2/indicators/{id}/coverage", get(indicator_coverage))
        .route("/v2/indicators/{id}/series", get(series))
        .route("/v2/indicators/{id}/map", get(indicator_map))
        .route("/v2/frame", get(frame))
        .route("/v2/r/{data_version}/frame", get(frame_release))
        .route("/v2/observations/{id}/provenance", get(provenance))
        .route("/v2/reverse", get(reverse))
        .route("/v2/oembed", get(oembed))
        .route("/v2/point", get(grids::point))
        .route("/v2/radius", get(grids::radius_handler))
        .route("/v2/grids", get(grids::list))
        .route("/v2/grids/{id}", get(grids::detail))
        .route("/v2/grids/{id}/tiles/{z}/{x}/{y}", get(grids::tile))
        .route("/v2/grids/{id}/values/{z}/{x}/{y}", get(grids::values_tile))
        .merge(catalog_api::routes())
        .merge(features_api::routes())
        .merge(units_api::routes())
        .merge(civic_api::routes())
        .merge(docs_api::routes())
        .merge(places_api::routes())
        .merge(data_api::routes())
        .merge(search_api::routes())
}

pub fn router(state: AppState) -> Router {
    let mcp_state = state.clone();
    let contract = contract(&state);
    let app_plane = state.app.as_ref().map(lanka_app::AppPlane::router);
    // Analysis takes POST bodies (WP-29): its own CORS, so the rest of /v2
    // stays GET-only.
    let analysis = analysis_api::routes().with_state(state.clone()).layer(
        CorsLayer::new()
            .allow_origin(tower_http::cors::Any)
            .allow_methods([axum::http::Method::GET, axum::http::Method::POST])
            .allow_headers([
                header::CONTENT_TYPE,
                header::IF_NONE_MATCH,
                lanka_core::http::X_REQUEST_ID,
            ])
            .expose_headers(lanka_core::http::EXPOSE_HEADERS),
    );
    // POST /v2/query (data_api) likewise has its own CORS.
    let query_post = data_api::post_routes().with_state(state.clone()).layer(
        CorsLayer::new()
            .allow_origin(tower_http::cors::Any)
            .allow_methods([axum::http::Method::POST])
            .allow_headers([
                header::CONTENT_TYPE,
                header::ACCEPT,
                lanka_core::http::X_REQUEST_ID,
            ])
            .expose_headers(lanka_core::http::EXPOSE_HEADERS),
    );
    let v2 = public_routes()
        .route("/v2/mcp", get(mcp_discovery))
        .route("/v2/openapi.json", get(openapi_json))
        .fallback(lanka_core::http::not_found_fallback)
        .with_state(state)
        .layer(
            CorsLayer::new()
                .allow_origin(tower_http::cors::Any)
                .allow_methods([axum::http::Method::GET])
                .allow_headers([header::IF_NONE_MATCH, lanka_core::http::X_REQUEST_ID])
                .expose_headers(lanka_core::http::EXPOSE_HEADERS),
        );
    // The app plane keeps its own CORS and limits; off = its routes do not
    // exist (404 through the /v2 fallback) and /v2 is unchanged.
    let v2 = analysis.merge(query_post).merge(v2);
    let all = match app_plane {
        Some(app) => app.merge(v2),
        None => v2,
    };
    // MCP (Streamable HTTP, stateless) shares the process, the pool and the
    // swapped catalogue with REST; it has its own CORS.
    let all = all.merge(lanka_mcp::router(mcp_state.mcp_context()));
    // The contract layer is outermost: every response, 404/405 and
    // framework rejections included, carries the contract headers and
    // errors are problem documents (ADR 0030).
    lanka_core::http::contract_layer(
        all.layer(CompressionLayer::new())
            .layer(TraceLayer::new_for_http()),
        contract,
    )
}

/// Binds and serves until SIGINT/SIGTERM. `LANKA_APP_PLANE=on` mounts the
/// app plane on its own pool (role `lanka_app`, see `lanka_app::connect`).
pub async fn serve(pool: PgPool, bind: SocketAddr) -> anyhow::Result<()> {
    let mut state = AppState::new(pool).await?;
    state.spawn_reloader();
    let cfg = lanka_app::AppConfig::from_env()?;
    if cfg.enabled {
        let app_pool = lanka_app::connect(&cfg, &state.pool.connect_options()).await?;
        let plane = lanka_app::AppPlane::new(app_pool, state.catalog_fn(), cfg);
        plane.spawn_expiry();
        tracing::info!(snapshot_rate = %plane.config().snapshot_rate, "app plane on (/app/v1)");
        state = state.with_app_plane(plane);
    } else {
        tracing::info!("app plane off (LANKA_APP_PLANE): /app/v1 is 404");
    }
    match state.analysis_engine().await {
        Ok(e) => {
            tracing::info!("analysis engine on (/v2/analyses, role lanka_analysis)");
            state = state.with_analysis(e);
        }
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "analysis engine off: /v2/analyses answers 503")
        }
    }
    let app = router(state);
    let listener = tokio::net::TcpListener::bind(bind).await?;
    tracing::info!(%bind, "lanka-server listening");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown())
    .await?;
    Ok(())
}

/// Runs the MCP stdio transport (`lanka mcp`): the same query core and tools
/// as `/mcp`, over stdin/stdout, until the client closes the pipe. The app
/// plane (`create_map_link`) and the analysis engine are mounted under the
/// same environment switches as `serve`.
pub async fn serve_mcp_stdio(pool: PgPool) -> anyhow::Result<()> {
    let mut state = AppState::new(pool).await?;
    state.spawn_reloader();
    let cfg = lanka_app::AppConfig::from_env()?;
    if cfg.enabled {
        let app_pool = lanka_app::connect(&cfg, &state.pool.connect_options()).await?;
        let plane = lanka_app::AppPlane::new(app_pool, state.catalog_fn(), cfg);
        state = state.with_app_plane(plane);
    }
    match state.analysis_engine().await {
        Ok(e) => state = state.with_analysis(e),
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "analysis engine off: analyze_relationship and get_analysis are not offered")
        }
    }
    lanka_mcp::serve_stdio(state.mcp_context()).await
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { () = ctrl_c => {}, () = term => {} }
    tracing::info!("shutting down");
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use http_body_util::BodyExt;
    use lanka_core::http::{PROBLEM_JSON, X_CONTRACT_VERSION, X_REQUEST_ID};
    use tower::ServiceExt;

    fn registry_profile() -> lanka_core::Profile {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../registry");
        lanka_core::Profile::discover(&root)
            .and_then(lanka_core::Profile::load)
            .expect("repository profile")
    }

    /// A router over a lazy (never-connected) pool: exercises every path
    /// that must not touch the database.
    fn app() -> Router {
        app_with(false)
    }

    fn app_with(plane: bool) -> Router {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(Duration::from_millis(500))
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .expect("lazy pool");
        let cat = Catalog {
            profile: Some(Arc::new(registry_profile())),
            ..Catalog::default()
        };
        let mut state = AppState {
            pool: pool.clone(),
            catalog: Arc::new(RwLock::new(Arc::new(cat))),
            started: std::time::Instant::now(),
            store_dir: None,
            backups_enabled: true,
            archived_collections: vec![lanka_core::health::DEFAULT_ARCHIVE_COLLECTION.to_owned()],
            app: None,
            grids: Arc::new(RwLock::new(Arc::new(grids::GridSet::default()))),
            analysis: None,
        };
        if plane {
            let cfg = lanka_app::AppConfig {
                enabled: true,
                public_url: Some("https://maps.example.org".into()),
                ip_salt: Some("test".into()),
                ..lanka_app::AppConfig::default()
            };
            let p = lanka_app::AppPlane::new(pool, state.catalog_fn(), cfg);
            state = state.with_app_plane(p);
        }
        router(state)
    }

    async fn send(
        router: Router,
        req: axum::http::Request<Body>,
    ) -> (StatusCode, HeaderMap, serde_json::Value) {
        let res = router.oneshot(req).await.expect("response");
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = res.into_body().collect().await.expect("body").to_bytes();
        let v = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        (status, headers, v)
    }

    fn post_json(uri: &str, body: String) -> axum::http::Request<Body> {
        axum::http::Request::post(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .expect("request")
    }

    fn get_req(uri: &str) -> axum::http::Request<Body> {
        axum::http::Request::get(uri)
            .body(Body::empty())
            .expect("request")
    }

    /// A body without the per-request members (request ids).
    fn without_ids(mut v: serde_json::Value) -> serde_json::Value {
        if let Some(o) = v.as_object_mut() {
            o.remove("request_id");
            if let Some(m) = o.get_mut("meta").and_then(serde_json::Value::as_object_mut) {
                m.remove("request_id");
            }
        }
        v
    }

    fn detail(v: &serde_json::Value) -> String {
        v["detail"].as_str().unwrap_or_default().to_lowercase()
    }

    const MAP_URL: &str =
        "/v2/oembed?url=https%3A%2F%2Fmaps.example.org%2Fm%2Fms_0123456789abcdef%3Ft%3D2024";

    #[tokio::test]
    async fn app_plane_off_is_404_and_v2_is_unaffected() {
        let (on, off) = (app_with(true), app_with(false));
        // /app/v1 does not exist with the plane off
        for req in [
            post_json("/app/v1/maps/snapshots", "{}".into()),
            post_json("/app/v1/maps/resolve", "{}".into()),
            get_req("/app/v1/maps/ms_0123456789abcdef"),
            get_req("/app/v1/maps/ms_0123456789abcdef/resolved"),
            get_req("/app/v1/maps/ms_0123456789abcdef/package"),
            get_req("/app/v1/openapi.json"),
        ] {
            let uri = req.uri().to_string();
            let (status, _, v) = send(off.clone(), req).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_eq!(v["code"], "not_found", "{uri}");
        }
        // /v2 answers identically either way
        for uri in [
            "/v2/catalog?q=x",
            "/v2/openapi.json",
            "/v2/areas/XX1",
            "/v2/frame?indicators=a.b",
            "/v2/nope",
        ] {
            let a = send(on.clone(), get_req(uri)).await;
            let b = send(off.clone(), get_req(uri)).await;
            assert_eq!((a.0, without_ids(a.2)), (b.0, without_ids(b.2)), "{uri}");
            assert_eq!(
                a.1.get(header::CACHE_CONTROL),
                b.1.get(header::CACHE_CONTROL),
                "{uri}"
            );
        }
        let (status, _, v) = send(off.clone(), get_req(MAP_URL)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(detail(&v).contains("app plane off"), "{v}");
    }

    #[tokio::test]
    async fn app_plane_on_mounts_its_routes() {
        let app = app_with(true);
        // validation before any query
        let (status, h, v) = send(
            app.clone(),
            post_json("/app/v1/maps/resolve", r#"{"spec":"ldl-map/1"}"#.into()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(v["code"], "invalid_body");
        assert!(v["errors"].as_array().is_some_and(|p| !p.is_empty()), "{v}");
        assert!(v["errors"][0]["parameter"].is_string(), "{v}");
        assert_eq!(h[header::CONTENT_TYPE], PROBLEM_JSON);
        assert_eq!(
            h.get(header::CACHE_CONTROL).map(|v| v.as_bytes()),
            Some(&b"no-store"[..])
        );
        assert_eq!(
            h.get("x-robots-tag").map(|v| v.as_bytes()),
            Some(&b"noindex"[..])
        );
        assert!(h.get(X_REQUEST_ID).is_some());
        // a body over the read limit is 413 without being parsed
        let huge = format!("{{\"x\":\"{}\"}}", "a".repeat(lanka_app::routes::MAX_BODY));
        let (status, _, v) = send(app.clone(), post_json("/app/v1/maps/snapshots", huge)).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(v["code"], "body_too_large");
        // saved maps are WP-31; bad ids are 400 before any query
        let (status, _, _) = send(app.clone(), get_req("/app/v1/maps/m_abc")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _, v) = send(app.clone(), get_req("/app/v1/maps/nope")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(v["errors"][0]["parameter"], "id");
        // its own OpenAPI document
        let (status, _, v) = send(app.clone(), get_req("/app/v1/openapi.json")).await;
        assert_eq!(status, StatusCode::OK);
        for p in [
            "/app/v1/maps/snapshots",
            "/app/v1/maps/resolve",
            "/app/v1/maps/{id}",
            "/app/v1/maps/{id}/resolved",
            "/app/v1/maps/{id}/package",
        ] {
            assert!(v["paths"].get(p).is_some(), "missing {p}");
        }
        // CORS: POST from any origin (no credentials) on /app/v1; /v2 stays GET-only
        let pre = |uri: &str| {
            axum::http::Request::options(uri)
                .header(header::ORIGIN, "https://host.example")
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
                .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "content-type")
                .body(Body::empty())
                .expect("request")
        };
        let (_, h, _) = send(app.clone(), pre("/app/v1/maps/snapshots")).await;
        let methods = h
            .get(header::ACCESS_CONTROL_ALLOW_METHODS)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        assert!(methods.contains("POST"), "{methods}");
        assert!(h.get(header::ACCESS_CONTROL_ALLOW_CREDENTIALS).is_none());
        let (_, h, _) = send(app.clone(), pre("/v2/catalog")).await;
        let methods = h
            .get(header::ACCESS_CONTROL_ALLOW_METHODS)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        assert!(!methods.contains("POST"), "{methods}");
    }

    #[tokio::test]
    async fn cors_exposes_the_contract_headers() {
        for uri in ["/v2/catalog", "/v2/analysis/methods"] {
            let req = axum::http::Request::get(uri)
                .header(header::ORIGIN, "https://host.example")
                .body(Body::empty())
                .expect("request");
            let (_, h, _) = send(app(), req).await;
            let exposed = h
                .get(header::ACCESS_CONTROL_EXPOSE_HEADERS)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_lowercase();
            for name in [
                "x-request-id",
                "x-contract-version",
                "x-data-version",
                "x-total-count",
                "link",
                "etag",
                "retry-after",
            ] {
                assert!(exposed.contains(name), "{uri}: {name} in {exposed}");
            }
        }
    }

    #[tokio::test]
    async fn oembed_answers_for_map_urls() {
        let app = app_with(true);
        let (status, h, v) = send(app.clone(), get_req(MAP_URL)).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        assert_eq!(
            (v["version"].as_str(), v["type"].as_str()),
            (Some("1.0"), Some("rich"))
        );
        assert!(
            v["html"].as_str().is_some_and(
                |s| s.contains("https://maps.example.org/embed/m/ms_0123456789abcdef?t=2024")
            ),
            "{v}"
        );
        assert!(h.get(header::CACHE_CONTROL).is_some());
        for (uri, code) in [
            (
                "/v2/oembed?url=https%3A%2F%2Fevil.example%2Fm%2Fms_0123456789abcdef",
                StatusCode::NOT_FOUND,
            ),
            (
                "/v2/oembed?url=https%3A%2F%2Fmaps.example.org%2Fdatasets%2Fx",
                StatusCode::NOT_FOUND,
            ),
            (
                "/v2/oembed?url=https%3A%2F%2Fmaps.example.org%2Fm%2Fms_0123456789abcdef&format=xml",
                StatusCode::NOT_ACCEPTABLE,
            ),
            ("/v2/oembed", StatusCode::BAD_REQUEST),
        ] {
            let (status, _, v) = send(app.clone(), get_req(uri)).await;
            assert_eq!(status, code, "{uri}");
            assert_eq!(v["status"], code.as_u16(), "{uri}");
        }
    }

    async fn get(uri: &str) -> (StatusCode, serde_json::Value) {
        let (s, _, v) = send(app(), get_req(uri)).await;
        (s, v)
    }

    #[tokio::test]
    async fn unknown_route_is_a_problem_404() {
        let (status, h, v) = send(app(), get_req("/v2/nope?x=1")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(h[header::CONTENT_TYPE], PROBLEM_JSON);
        assert_eq!(v["code"], "not_found");
        assert_eq!(v["status"], 404);
        assert_eq!(v["instance"], "/v2/nope?x=1");
        assert_eq!(h[X_CONTRACT_VERSION], "3");
    }

    #[tokio::test]
    async fn wrong_method_is_405_with_allow() {
        let req = axum::http::Request::post("/v2/catalog")
            .body(Body::empty())
            .expect("request");
        let (status, h, v) = send(app(), req).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(v["code"], "method_not_allowed");
        assert_eq!(v["title"], "Method not allowed");
        let allow = h
            .get(header::ALLOW)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        assert!(allow.contains("GET"), "{allow}");
        assert_eq!(h[header::CACHE_CONTROL], "no-store");
    }

    /// The problem document of ADR 0030 §4, with its headers.
    #[tokio::test]
    async fn unknown_parameters_are_rejected() {
        let req = axum::http::Request::get("/v2/catalog?q=x&theem=SOCI")
            .header(X_REQUEST_ID, "test-request-0001")
            .body(Body::empty())
            .expect("request");
        let (status, h, v) = send(app(), req).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(h[header::CONTENT_TYPE], PROBLEM_JSON);
        assert_eq!(h[header::CACHE_CONTROL], "no-store");
        assert_eq!(h[X_REQUEST_ID], "test-request-0001");
        assert_eq!(h[X_CONTRACT_VERSION], "3");
        let site = registry_profile().spec.site.base_url;
        let want = serde_json::json!({
            "type": format!("{}/developers/errors#unknown_parameter", site.trim_end_matches('/')),
            "title": "Unknown query parameter",
            "status": 400,
            "detail": "This endpoint does not take `theem`.",
            "instance": "/v2/catalog?q=x&theem=SOCI",
            "code": "unknown_parameter",
            "request_id": "test-request-0001",
            "data_version": null,
            "errors": [{
                "parameter": "theem",
                "message": "not a parameter of this endpoint",
                "valid": ["q", "theme", "level", "class", "licence_status", "kind", "published",
                          "updated_since", "sort", "fields", "cursor", "limit", "lang"],
                "did_you_mean": "theme",
            }],
        });
        assert_eq!(v, want);
        // every lib.rs operation rejects them, before any query
        for uri in [
            "/v2/health?x=1",
            "/v2/status?x=1",
            "/v2/status/runs?page=2",
            "/v2/status/events?offset=10",
            "/v2/datasets/wdi-lka?x=1",
            "/v2/areas/LK11?x=1",
            "/v2/indicators/a.b/series?geos=LK",
            "/v2/indicators/a.b/map?levels=2",
            "/v2/frame?indicator=a.b&level=2",
            "/v2/reverse?lat=7&lng=80",
            "/v2/mcp?x=1",
            "/v2/openapi.json?x=1",
            "/v2/units?level=2&page=2",
            "/v2/gazettes?x=1",
        ] {
            let (status, v) = get(uri).await;
            assert_eq!(
                (status, v["code"].as_str()),
                (StatusCode::BAD_REQUEST, Some("unknown_parameter")),
                "{uri}: {v}"
            );
        }
        // `lang` is accepted everywhere
        let (status, _) = get("/v2/catalog?q=x&lang=si").await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn bad_values_name_their_parameter() {
        for (uri, code, param) in [
            ("/v2/status/runs?limit=abc", "invalid_parameter", "limit"),
            ("/v2/status/runs?limit=201", "invalid_parameter", "limit"),
            ("/v2/status/events?limit=0", "invalid_parameter", "limit"),
            (
                "/v2/observations/1/provenance?depth=x",
                "invalid_parameter",
                "depth",
            ),
            ("/v2/reverse?lon=80", "missing_parameter", "lat"),
            ("/v2/frame?indicators=a.b", "missing_parameter", "level"),
            ("/v2/catalog?lang=fr", "invalid_parameter", "lang"),
        ] {
            let (status, v) = get(uri).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {v}");
            assert_eq!(v["code"], code, "{uri}: {v}");
            assert_eq!(v["errors"][0]["parameter"], param, "{uri}: {v}");
        }
    }

    #[tokio::test]
    async fn foreign_or_tampered_cursors_are_invalid_cursor() {
        let fp = lanka_core::cursor::fingerprint("/v2/status/runs", Some("source=a"));
        let good = lanka_core::cursor::encode(&fp, &42_i64);
        for uri in [
            // issued for other filters
            format!("/v2/status/runs?source=b&cursor={good}"),
            // issued for another endpoint
            format!("/v2/status/events?source=a&cursor={good}"),
            // edited, or made up
            format!(
                "/v2/status/runs?source=a&cursor={}x",
                &good[..good.len() - 1]
            ),
            "/v2/status/runs?cursor=bm90LWEtY3Vyc29y".to_owned(),
            "/v2/status/events?cursor=42".to_owned(),
        ] {
            let (status, v) = get(&uri).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
            assert_eq!(v["code"], "invalid_cursor", "{uri}: {v}");
            assert_eq!(v["errors"][0]["parameter"], "cursor", "{uri}");
        }
    }

    #[tokio::test]
    async fn invalid_pcode_is_400_before_any_query() {
        let (status, v) = get("/v2/areas/XX1").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(detail(&v).contains("invalid p-code"), "{v}");
    }

    /// The success document of ADR 0030 §3.
    #[tokio::test]
    async fn catalog_works_from_snapshot() {
        let req = axum::http::Request::get("/v2/catalog?q=anything")
            .header(X_REQUEST_ID, "test-request-0002")
            .body(Body::empty())
            .expect("request");
        let (status, h, v) = send(app(), req).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(h[X_REQUEST_ID], "test-request-0002");
        let want = serde_json::json!({
            "data": [],
            "meta": {
                "request_id": "test-request-0002",
                "contract_version": 3,
                "data_version": null,
                "dataset_versions": [],
                "sources": [],
                "licences": [],
                "page": { "limit": 100, "returned": 0, "total": 0, "next_cursor": null },
            },
            "links": {
                "self": "/v2/catalog?q=anything",
                "first": "/v2/catalog?q=anything",
                "next": null,
                "related": [],
            },
        });
        assert_eq!(v, want);
        // a 304 carries the contract headers too
        let etag = h[header::ETAG].clone();
        let req = axum::http::Request::get("/v2/catalog?q=anything")
            .header(header::IF_NONE_MATCH, etag)
            .body(Body::empty())
            .expect("request");
        let (status, h, _) = send(app(), req).await;
        assert_eq!(status, StatusCode::NOT_MODIFIED);
        assert!(h.get(X_REQUEST_ID).is_some() && h.get(X_CONTRACT_VERSION).is_some());
    }

    #[tokio::test]
    async fn mcp_discovery_lists_the_registered_tools() {
        let (status, v) = get("/v2/mcp").await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let p = &v["data"];
        assert_eq!(p["name"], "lanka-data-layer");
        assert_eq!(p["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(p["endpoint"], "/mcp");
        assert_eq!(
            p["transports"],
            serde_json::json!(["streamable-http", "stdio"])
        );
        assert_eq!(p["stdio_command"], "lanka mcp");
        let versions: Vec<&str> = p["protocol_versions"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
            .unwrap_or_default();
        let want: Vec<&str> = lanka_mcp::PROTOCOL_VERSIONS
            .iter()
            .map(|x| x.as_str())
            .collect();
        assert_eq!(versions, want);
        // generated from the registered tools: no engine and no app plane here
        let names: Vec<&str> = p["tools"]
            .as_array()
            .map(|a| a.iter().filter_map(|t| t["name"].as_str()).collect())
            .unwrap_or_default();
        for t in [
            "search_catalog",
            "resolve_place",
            "analyze_point",
            "get_provenance",
            "get_download",
            "get_changelog",
        ] {
            assert!(names.contains(&t), "{t}: {names:?}");
        }
        assert!(
            !names.contains(&"analyze_relationship") && !names.contains(&"create_map_link"),
            "{names:?}"
        );
        assert!(
            p["tools"]
                .as_array()
                .is_some_and(|a| a.iter().all(|t| t["read_only"] == true
                    && t["title"].is_string()
                    && t["description"].is_string()))
        );
        assert_eq!(v["meta"]["contract_version"], lanka_core::CONTRACT_VERSION);
    }

    #[tokio::test]
    async fn mcp_is_mounted_next_to_rest() {
        let app = app();
        let init = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "protocolVersion": "2025-06-18", "capabilities": {},
                        "clientInfo": { "name": "t", "version": "1" } }
        });
        let req = axum::http::Request::post("/mcp")
            .header(header::HOST, "api.example.org")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-06-18")
            .body(Body::from(init.to_string()))
            .expect("request");
        let (status, _, v) = send(app.clone(), req).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        assert_eq!(v["result"]["protocolVersion"], "2025-06-18");
        // CORS preflight for browser clients
        let pre = axum::http::Request::options("/mcp")
            .header(header::HOST, "api.example.org")
            .header(header::ORIGIN, "https://app.example.org")
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .header(
                header::ACCESS_CONTROL_REQUEST_HEADERS,
                "content-type,mcp-protocol-version",
            )
            .body(Body::empty())
            .expect("request");
        let (_, h, _) = send(app.clone(), pre).await;
        assert_eq!(
            h.get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );
        // REST is unaffected
        let (status, _, v) = send(app, get_req("/v2/nope")).await;
        assert_eq!(
            (status, &v["code"]),
            (StatusCode::NOT_FOUND, &serde_json::json!("not_found"))
        );
    }

    #[tokio::test]
    async fn health_is_503_without_database_or_release() {
        let (status, v) = get("/v2/health").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(v["code"], "unavailable");
        assert_eq!(v["health"]["status"], "unavailable");
        assert_eq!(v["health"]["db"]["ok"], false);
    }

    #[tokio::test]
    async fn status_is_200_even_when_the_database_is_down() {
        let (status, v) = get("/v2/status").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(v["data"]["overall"], "failing");
    }

    #[tokio::test]
    async fn frame_validates_before_any_query() {
        for (uri, status, needle) in [
            (
                "/v2/frame?indicators=a.b",
                StatusCode::BAD_REQUEST,
                "level is required",
            ),
            (
                "/v2/frame?indicators=a.b&level=x",
                StatusCode::BAD_REQUEST,
                "level must be an integer",
            ),
            (
                "/v2/frame?indicators=a.b&level=2&format=xml",
                StatusCode::NOT_ACCEPTABLE,
                "format",
            ),
            (
                "/v2/r/latest/frame?indicators=a.b&level=2",
                StatusCode::BAD_REQUEST,
                "yyyymmdd.n",
            ),
        ] {
            let (s, v) = get(uri).await;
            assert_eq!(s, status, "{uri}");
            assert!(detail(&v).contains(needle), "{uri}: {v}");
        }
    }

    #[tokio::test]
    async fn reverse_validates_coordinates() {
        let (status, v) = get("/v2/reverse?lat=abc&lon=80").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(v["errors"][0]["parameter"], "lat");
    }

    #[tokio::test]
    async fn units_validate_before_the_database() {
        for (uri, needle) in [
            ("/v2/units?level=9", "expected 0"),
            ("/v2/areas?level=9", "expected 0"),
            ("/v2/units?level=2&limit=0", "limit"),
            ("/v2/areas?limit=20001", "limit"),
            ("/v2/units?level=2&parent=LK11", "must be above"),
            ("/v2/units?level=2&parent=nope", ""),
            ("/v2/units/LK11/geometry?simplify=0.5", "simplify"),
            ("/v2/areas/LK11/geometry?simplify=0.5", "simplify"),
            ("/v2/units/not-a-code/geometry", ""),
        ] {
            let (status, v) = get(uri).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {v}");
            assert!(detail(&v).contains(needle), "{uri}: {v}");
        }
        // the parameter is named; an unsupported format is 406
        let (_, v) = get("/v2/areas?level=9").await;
        assert_eq!(v["errors"][0]["parameter"], "level");
        for uri in [
            "/v2/units/LK11/geometry?format=kml",
            "/v2/areas/LK11/geometry?format=kml",
        ] {
            let (status, v) = get(uri).await;
            assert_eq!(status, StatusCode::NOT_ACCEPTABLE, "{uri}: {v}");
            assert_eq!(v["code"], "not_acceptable");
            assert_eq!(v["errors"][0]["parameter"], "format");
        }
    }

    // ───────────────────────── OpenAPI (ADR 0030 §10) ─────────────────────

    /// Operations (`METHOD path`) of the router that the document does not
    /// describe yet, or the reverse. MUST BE EMPTY BEFORE MERGE: each entry
    /// is an endpoint still to be annotated by its owner.
    const ROUTE_GAPS: &[&str] = &[];

    /// Operations below the ADR 0030 §10 bar (operationId, summary,
    /// description, tags, described parameters with examples, a typed 2xx,
    /// shared problem responses). MUST BE EMPTY BEFORE MERGE: every entry is
    /// defined outside lib.rs and waits for its file's migration.
    const INCOMPLETE: &[&str] = &[];

    fn doc() -> serde_json::Value {
        let site = registry_profile().spec.site.base_url;
        openapi::document(site.trim_end_matches('/'))
    }

    const METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

    fn doc_operations(d: &serde_json::Value) -> Vec<(String, serde_json::Value)> {
        let mut out = Vec::new();
        for (path, item) in d["paths"].as_object().into_iter().flatten() {
            for m in METHODS {
                if let Some(op) = item.get(m) {
                    out.push((format!("{} {path}", m.to_uppercase()), op.clone()));
                }
            }
        }
        out
    }

    /// Every `.route("…")` literal of this crate and the app plane.
    fn source_routes() -> Vec<String> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut out = Vec::new();
        for e in std::fs::read_dir(&dir).expect("src").flatten() {
            let text = std::fs::read_to_string(e.path()).unwrap_or_default();
            let mut rest = text.as_str();
            while let Some(i) = rest.find(".route(") {
                rest = &rest[i + 7..];
                let t = rest.trim_start();
                if let Some(lit) = t.strip_prefix('"').and_then(|t| t.split('"').next()) {
                    out.push(lit.to_owned());
                }
            }
        }
        out.retain(|p| p.starts_with('/') && !p.starts_with("/app/") && p != "/mcp");
        out.sort();
        out.dedup();
        out
    }

    /// The methods the assembled router serves on `path` (from the `Allow`
    /// header of a 405 to a method no route uses).
    async fn router_methods(app: Router, path: &str) -> Vec<String> {
        // every `{param}` (whole segment or not) → `x1`
        let mut concrete = String::new();
        let mut rest = path;
        while let Some(i) = rest.find('{') {
            concrete.push_str(&rest[..i]);
            concrete.push_str("x1");
            rest = rest[i..].split_once('}').map_or("", |(_, r)| r);
        }
        concrete.push_str(rest);
        let req = axum::http::Request::builder()
            .method("TRACE")
            .uri(&concrete)
            .body(Body::empty())
            .expect("request");
        let (status, h, _) = send(app, req).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{path}");
        let allow = h
            .get(header::ALLOW)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let methods: Vec<String> = allow
            .split(',')
            .map(|m| m.trim().to_uppercase())
            .filter(|m| !m.is_empty())
            .collect();
        methods
            .iter()
            .filter(|m| !(*m == "HEAD" && methods.iter().any(|x| x == "GET")))
            .cloned()
            .collect()
    }

    /// Whether the documented path `doc` is served by the route pattern
    /// `route` (`{p}` matches one segment, `{*p}` the rest).
    fn route_matches(route: &str, doc: &str) -> bool {
        let (r, d): (Vec<&str>, Vec<&str>) = (route.split('/').collect(), doc.split('/').collect());
        for (i, seg) in r.iter().enumerate() {
            if seg.starts_with("{*") {
                return d.len() > i;
            }
            let Some(ds) = d.get(i) else {
                return false;
            };
            if !(seg.starts_with('{') && seg.ends_with('}')) && seg != ds {
                return false;
            }
        }
        r.len() == d.len()
    }

    #[tokio::test]
    async fn router_and_openapi_list_the_same_operations() {
        let app = app();
        let mut routed: Vec<(String, String)> = Vec::new();
        for p in source_routes() {
            for m in router_methods(app.clone(), &p).await {
                routed.push((m, p.clone()));
            }
        }
        let documented: Vec<(String, String)> = doc_operations(&doc())
            .into_iter()
            .filter_map(|(k, _)| k.split_once(' ').map(|(m, p)| (m.to_owned(), p.to_owned())))
            .collect();
        // the most specific route serving a documented path (literal
        // segments beat parameters, as in the router)
        let serving = |m: &str, d: &str| {
            routed
                .iter()
                .filter(|(rm, rp)| rm == m && route_matches(rp, d))
                .max_by_key(|(_, rp)| rp.split('/').filter(|s| !s.starts_with('{')).count())
                .map(|(_, rp)| rp.clone())
        };
        let served: Vec<(String, String)> = documented
            .iter()
            .filter_map(|(m, d)| serving(m, d).map(|r| (m.clone(), r)))
            .collect();
        let mut gaps: Vec<String> = routed
            .iter()
            .filter(|r| !served.contains(r))
            .map(|(m, p)| format!("{m} {p}"))
            .chain(
                documented
                    .iter()
                    .filter(|(m, d)| serving(m, d).is_none())
                    .map(|(m, d)| format!("{m} {d}")),
            )
            .collect();
        gaps.sort();
        let mut known: Vec<String> = ROUTE_GAPS.iter().map(|s| (*s).to_owned()).collect();
        known.sort();
        assert_eq!(
            gaps, known,
            "router ↔ OpenAPI: every routed operation must be documented and every documented one routed \
             (ROUTE_GAPS lists the known gaps; remove an entry once it is fixed)"
        );
    }

    /// What an operation lacks for the ADR 0030 §10 bar.
    fn op_problems(d: &serde_json::Value, op: &serde_json::Value) -> Vec<String> {
        let mut p = Vec::new();
        let nonempty = |v: &serde_json::Value| v.as_str().is_some_and(|s| !s.trim().is_empty());
        for k in ["operationId", "summary", "description"] {
            if !nonempty(&op[k]) {
                p.push(format!("no {k}"));
            }
        }
        if op["tags"].as_array().is_none_or(Vec::is_empty) {
            p.push("no tags".into());
        }
        for param in op["parameters"].as_array().into_iter().flatten() {
            let param = match param["$ref"].as_str() {
                Some(r) => d
                    .pointer(&r.replacen('#', "", 1))
                    .cloned()
                    .unwrap_or_default(),
                None => param.clone(),
            };
            let name = param["name"].as_str().unwrap_or("?");
            if !nonempty(&param["description"]) {
                p.push(format!("parameter {name} has no description"));
            }
            if param.get("example").is_none() && param["schema"].get("example").is_none() {
                p.push(format!("parameter {name} has no example"));
            }
            if name == "limit"
                && (param["schema"].get("maximum").is_none()
                    || param["schema"].get("default").is_none())
            {
                p.push("limit has no default/maximum".into());
            }
        }
        let responses = op["responses"].as_object().cloned().unwrap_or_default();
        let typed = responses.iter().any(|(code, r)| {
            code.starts_with('2')
                && r["content"]
                    .as_object()
                    .is_some_and(|c| c.values().any(|m| m.get("schema").is_some()))
        });
        if !typed {
            p.push("no typed 2xx".into());
        }
        let refs_problems = responses.values().any(|r| {
            r["$ref"]
                .as_str()
                .is_some_and(|s| s.starts_with("#/components/responses/"))
        });
        if !refs_problems {
            p.push("no shared problem responses".into());
        }
        p
    }

    #[test]
    fn every_operation_meets_the_documentation_bar() {
        let d = doc();
        let mut failing: Vec<String> = Vec::new();
        let mut report = String::new();
        for (key, op) in doc_operations(&d) {
            let p = op_problems(&d, &op);
            if !p.is_empty() {
                report.push_str(&format!("{key}: {}\n", p.join("; ")));
                failing.push(key);
            }
        }
        failing.sort();
        let mut known: Vec<String> = INCOMPLETE.iter().map(|s| (*s).to_owned()).collect();
        known.sort();
        assert_eq!(
            failing, known,
            "operations below the ADR 0030 §10 bar (INCOMPLETE lists the known ones; remove an entry once fixed):\n{report}"
        );
    }

    #[test]
    fn openapi_document_is_complete_and_versioned() {
        let d = doc();
        assert_eq!(d["openapi"].as_str().map(|v| &v[..3]), Some("3.1"));
        assert_eq!(d["info"]["version"], openapi::API_VERSION);
        assert!(
            d["servers"][0]["url"]
                .as_str()
                .is_some_and(|u| u.starts_with("http"))
        );
        let comp = &d["components"];
        for s in [
            "Problem",
            "ProblemCode",
            "ProblemItem",
            "PageMeta",
            "Links",
            "Meta",
        ] {
            assert!(comp["schemas"].get(s).is_some(), "schema {s}");
        }
        for r in [
            "BadRequest",
            "NotFound",
            "MethodNotAllowed",
            "NotAcceptable",
            "RateLimited",
            "InternalError",
            "Unavailable",
        ] {
            assert!(
                comp["responses"][r]["content"][PROBLEM_JSON].is_object(),
                "response {r}"
            );
        }
        for p in ["Limit", "Cursor"] {
            assert!(comp["parameters"].get(p).is_some(), "parameter {p}");
        }
        let codes: Vec<&str> = comp["schemas"]["ProblemCode"]["enum"]
            .as_array()
            .map(|a| a.iter().filter_map(|c| c.as_str()).collect())
            .unwrap_or_default();
        for c in lanka_core::ProblemCode::ALL {
            assert!(codes.contains(&c.as_str()), "{c}");
        }
        // collections reference the shared cursor
        let runs = &d["paths"]["/v2/status/runs"]["get"]["parameters"];
        assert!(
            runs.as_array().is_some_and(|a| a
                .iter()
                .any(|p| p["$ref"] == "#/components/parameters/Cursor")),
            "{runs}"
        );
    }

    /// `spec/openapi/v2.json` is the generated document. Regenerate with
    /// `UPDATE_OPENAPI=1 cargo test -p lanka-server openapi_snapshot`.
    #[test]
    fn openapi_snapshot() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../spec/openapi/v2.json");
        let mut want = serde_json::to_string_pretty(&doc()).expect("json");
        want.push('\n');
        if std::env::var_os("UPDATE_OPENAPI").is_some() {
            std::fs::create_dir_all(path.parent().expect("dir")).expect("mkdir");
            std::fs::write(&path, &want).expect("write");
            return;
        }
        let got = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            got == want,
            "spec/openapi/v2.json is out of date; regenerate it with \
             `UPDATE_OPENAPI=1 cargo test -p lanka-server openapi_snapshot` and commit the result"
        );
    }

    // ───────────────────────── paging (database) ─────────────────────────

    /// Paging of a migrated collection over a real database (gated like the
    /// other database tests).
    #[tokio::test(flavor = "multi_thread")]
    async fn status_collections_page_with_opaque_cursors() {
        use sqlx::{Connection, Executor, PgConnection};
        let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
            eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
            return;
        };
        let db = format!("lanka_it_contract_{}", std::process::id());
        let mut admin = PgConnection::connect(&admin_url).await.expect("admin");
        let drop = format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)");
        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop.clone())))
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
        let result = tokio::spawn(run_paging(format!("{base}/{db}"))).await;
        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop)))
            .await
            .expect("drop");
        if let Err(e) = result {
            std::panic::resume_unwind(e.into_panic());
        }
    }

    async fn run_paging(url: String) {
        let pool = lanka_core::db::connect(&url, lanka_core::db::PoolRole::Ingest)
            .await
            .expect("pool");
        lanka_core::db::migrate(&pool).await.expect("migrate");
        sqlx::raw_sql(
            "INSERT INTO catalog.licences (id, status) VALUES ('cc-by-4.0', 'open');
             INSERT INTO catalog.sources (id, publisher, title, homepage, access_method, endpoint, auth, licence_id,
                cadence, geo_levels, geo_join, themes, priority, effort, status, spec, spec_sha256)
             VALUES ('src-a', 'P', 'A', 'https://example.org', 'csv', 'https://example.org/x', 'none', 'cc-by-4.0',
                'annual', '{national}', 'none', '{ECON}', 'P1', 'S', 'active', '{}', '\\x00');
             INSERT INTO ops.ingestion_runs (source_id, trigger, status, engine_version, finished_at)
             SELECT 'src-a', 'test', 'succeeded', 'test', now() FROM generate_series(1, 5);
             INSERT INTO ops.run_events (level, stage, kind, source_id, message)
             SELECT 'info', 'run', 'run', 'src-a', 'event ' || g FROM generate_series(1, 5) g;",
        )
        .execute(&pool)
        .await
        .expect("seed");
        let app = router(AppState::new(pool).await.expect("state"));

        // runs: newest first, two per page, followed through links.next
        let mut uri = "/v2/status/runs?source=src-a&limit=2".to_owned();
        let mut ids: Vec<i64> = Vec::new();
        let mut pages = 0;
        loop {
            let (status, h, v) = send(app.clone(), get_req(&uri)).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {v}");
            pages += 1;
            let data = v["data"].as_array().expect("array");
            ids.extend(data.iter().filter_map(|r| r["id"].as_i64()));
            assert_eq!(v["meta"]["page"]["limit"], 2);
            assert_eq!(v["meta"]["page"]["returned"], data.len());
            assert!(v["meta"]["page"]["total"].is_null());
            assert_eq!(v["links"]["self"], uri.as_str());
            assert_eq!(v["links"]["first"], "/v2/status/runs?source=src-a&limit=2");
            match v["links"]["next"].as_str() {
                Some(next) => {
                    assert_eq!(
                        v["meta"]["page"]["next_cursor"]
                            .as_str()
                            .map(|c| next.ends_with(c)),
                        Some(true)
                    );
                    let link = h[header::LINK].to_str().expect("link");
                    assert_eq!(link, format!("<{next}>; rel=\"next\""));
                    uri = next.to_owned();
                }
                None => {
                    assert!(
                        v["links"]["next"].is_null() && v["meta"]["page"]["next_cursor"].is_null()
                    );
                    assert!(h.get(header::LINK).is_none());
                    break;
                }
            }
            assert!(pages < 10, "paging does not end");
        }
        assert_eq!(ids.len(), 5, "{ids:?}");
        assert!(ids.windows(2).all(|w| w[0] > w[1]), "newest first: {ids:?}");
        // the last page's cursor with other filters is refused
        let (_, _, v) = send(app.clone(), get_req("/v2/status/runs?source=src-a&limit=2")).await;
        let next = v["links"]["next"]
            .as_str()
            .expect("next")
            .replace("source=src-a", "source=src-b");
        let (status, _, v) = send(app.clone(), get_req(&next)).await;
        assert_eq!(
            (status, v["code"].as_str()),
            (StatusCode::BAD_REQUEST, Some("invalid_cursor"))
        );

        // events: oldest first, NDJSON pages carry the Link header
        let (status, _, v) = send(
            app.clone(),
            get_req("/v2/status/events?source=src-a&limit=3"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let first: Vec<i64> = v["data"]
            .as_array()
            .expect("array")
            .iter()
            .filter_map(|e| e["id"].as_i64())
            .collect();
        assert_eq!(first.len(), 3);
        let next = v["links"]["next"].as_str().expect("next").to_owned();
        let (_, _, v) = send(app.clone(), get_req(&next)).await;
        let rest: Vec<i64> = v["data"]
            .as_array()
            .expect("array")
            .iter()
            .filter_map(|e| e["id"].as_i64())
            .collect();
        assert_eq!(rest.len(), 2);
        assert!(rest[0] > first[2]);
        assert!(v["links"]["next"].is_null());
        let req = axum::http::Request::get("/v2/status/events?source=src-a&limit=3")
            .header(header::ACCEPT, "application/x-ndjson")
            .body(Body::empty())
            .expect("request");
        let res = app.clone().oneshot(req).await.expect("response");
        assert!(
            res.headers()
                .get(header::LINK)
                .is_some_and(|l| l.to_str().is_ok_and(|l| l.contains("rel=\"next\"")))
        );
        assert!(res.headers().get(X_REQUEST_ID).is_some());
    }
}
