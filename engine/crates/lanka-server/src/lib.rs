//! Lanka Data Layer REST v2 (axum). A thin transport over `lanka_core::query`.
//!
//! - Envelope `{success, message, payload, meta}`; `meta` cites data_version,
//!   exact dataset versions, sources and licences for everything touched.
//! - Every GET carries `ETag: "<data_version>-<hash(route, query, dsvs)>"`
//!   and `Cache-Control: public, max-age=300, stale-while-revalidate=86400`
//!   (a day for release- or version-pinned frames); `If-None-Match` is
//!   answered with 304 — for current-release frames before any query.
//! - Errors: 400 validation, 404 not_found / not_in_coverage, 500 masked.
//! - The catalog snapshot is swapped atomically on `NOTIFY lanka_release`.

use std::hash::{Hash, Hasher};
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use lanka_core::envelope::Link;
use lanka_core::query::{self, CatalogQuery, MapQuery, SeriesQuery};
use lanka_core::status;
use lanka_core::{Catalog, CoreError, Envelope, Meta, Pcode};

use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use sqlx::postgres::PgListener;
use tower_http::compression::CompressionLayer;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;
use utoipa::{IntoParams, OpenApi};

pub mod analysis_api;
pub mod civic_api;
pub mod docs_api;
pub mod features_api;
pub mod frame_codec;
pub mod grids;
pub mod monitor;
pub mod openapi;
pub mod places_api;
pub mod points;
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
    /// snapshot, the grid fast path for reverse geocoding, and — when
    /// mounted — the analysis engine and the app plane.
    #[must_use]
    pub fn mcp_context(&self) -> lanka_mcp::McpContext {
        let st = self.clone();
        lanka_mcp::McpContext {
            pool: self.pool.clone(),
            catalog: self.catalog_fn(),
            analysis: self.analysis.clone(),
            app: self.app.clone(),
            public: Some(public_routes().with_state(self.clone())),
            reverse: Some(Arc::new(move |lat, lon| st.grids().reverse(lat, lon))),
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

pub struct ApiError {
    status: StatusCode,
    message: String,
    data_version: Option<String>,
    /// `payload.problem` of the error envelope (null otherwise).
    problem: Option<serde_json::Value>,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            data_version: None,
            problem: None,
        }
    }
    fn with_version(mut self, dv: Option<String>) -> Self {
        self.data_version = dv;
        self
    }
}

impl From<CoreError> for ApiError {
    fn from(e: CoreError) -> Self {
        match e {
            CoreError::NotFound(m) => Self::new(StatusCode::NOT_FOUND, format!("not_found: {m}")),
            CoreError::Gone(m) => Self::new(StatusCode::GONE, format!("gone: {m}")),
            CoreError::NotInCoverage => Self::new(StatusCode::NOT_FOUND, "not_in_coverage"),
            CoreError::BadRequest(m) => Self::new(StatusCode::BAD_REQUEST, m),
            CoreError::Invalid { message, problem } => Self {
                problem: Some(problem),
                ..Self::new(StatusCode::BAD_REQUEST, message)
            },
            CoreError::Db(err) => {
                tracing::error!(error = %err, "database error");
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
            }
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut res = match self.problem {
            None => {
                let body = Envelope::error(self.message, Meta::bare(self.data_version));
                (self.status, axum::Json(body)).into_response()
            }
            Some(p) => {
                let body = serde_json::json!({
                    "success": false, "message": self.message,
                    "payload": { "problem": p }, "meta": Meta::bare(self.data_version),
                });
                (self.status, axum::Json(body)).into_response()
            }
        };
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res
    }
}

type ApiResult = Result<Response, ApiError>;

/// Error response shape (documentation only): `success: false`, `payload: null`.
#[derive(Serialize, utoipa::ToSchema)]
pub struct ErrorBody {
    pub success: bool,
    pub message: String,
    #[schema(value_type = Option<Object>)]
    pub payload: Option<serde_json::Value>,
    pub meta: Meta,
}

/// `"<data_version>-<hash(path, query, dsvs touched)>"`.
fn etag_of(uri: &Uri, meta: &Meta) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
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
    let etag_val = HeaderValue::from_str(etag)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "etag"))?;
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
        axum::Json(Envelope::ok(payload, meta)).into_response(),
        &etag,
        cache,
    )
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

#[derive(Debug, Deserialize, IntoParams)]
pub struct HealthParams {
    /// `1` adds PostGIS version, migration version, replica lag and counts.
    pub deep: Option<String>,
}

fn no_store(mut res: Response) -> Response {
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// Liveness + readiness: 200 when Postgres answers and a release is loaded, else 503.
#[utoipa::path(get, path = "/v2/health", tag = "ops", params(HealthParams),
    responses((status = 200, body = Envelope<status::Health>), (status = 503, body = Envelope<status::Health>)))]
async fn health(State(st): State<AppState>, Query(p): Query<HealthParams>) -> Response {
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
    let code = if ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let body = Envelope::ok(h, Meta::bare(cat.data_version.clone()));
    no_store((code, axum::Json(body)).into_response())
}

/// Ops reads are never cached.
fn ops_ok<T: Serialize>(cat: &Catalog, payload: T) -> Response {
    no_store(
        axum::Json(Envelope::ok(payload, Meta::bare(cat.data_version.clone()))).into_response(),
    )
}

/// Health summary: `overall` (ok | degraded | down), per-component state and the version.
/// Always 200: the body says what is wrong. Cached in-process for 30 s; no secrets.
#[utoipa::path(get, path = "/v2/status", tag = "ops",
    responses((status = 200, body = Envelope<lanka_core::health::HealthReport>)))]
async fn status_summary(State(st): State<AppState>) -> Response {
    let cat = st.catalog();
    ops_ok(&cat, monitor::status_payload(&st).await)
}

/// Recent `incident` issues of the GitHub repository (the external probe's alerts; the same object as `public_incidents` in `/v2/status`),
/// cached for 10 minutes; fails soft with `stale: true`.
#[utoipa::path(get, path = "/v2/status/outages", tag = "ops",
    responses((status = 200, body = Envelope<Vec<monitor::Outage>>)))]
async fn status_outages(State(st): State<AppState>) -> Response {
    let cat = st.catalog();
    ops_ok(&cat, monitor::public_incidents(true).await)
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct SourcesParams {
    /// fresh | due | overdue | failing | in_review | expected_missing | never_run | paused | retired
    pub state: Option<String>,
    /// `1` = only sources with an implemented connector.
    pub schedulable: Option<String>,
}

/// Per-source freshness, last run and next check.
#[utoipa::path(get, path = "/v2/status/sources", tag = "ops", params(SourcesParams),
    responses((status = 200, body = Envelope<Vec<status::SourceStatus>>), (status = 400, body = ErrorBody)))]
async fn status_sources(State(st): State<AppState>, Query(p): Query<SourcesParams>) -> ApiResult {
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
pub struct DatasetsStatusParams {
    /// published | approved | in_review | unpublished | withdrawn
    pub state: Option<String>,
}

/// Per-dataset currency: released version, pending (approved / in review) version.
#[utoipa::path(get, path = "/v2/status/datasets", tag = "ops", params(DatasetsStatusParams),
    responses((status = 200, body = Envelope<Vec<status::DatasetStatus>>), (status = 400, body = ErrorBody)))]
async fn status_datasets(
    State(st): State<AppState>,
    Query(p): Query<DatasetsStatusParams>,
) -> ApiResult {
    let cat = st.catalog();
    let rows = status::datasets(&st.pool, p.state.as_deref().filter(|s| !s.is_empty()))
        .await
        .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    Ok(ops_ok(&cat, rows))
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct RunsParams {
    /// RFC 3339 timestamp: runs started at or after it.
    pub since: Option<String>,
    pub source: Option<String>,
    /// running | succeeded | no_change | needs_review | failed
    pub status: Option<String>,
    /// `next_cursor` of the previous page.
    pub cursor: Option<i64>,
    /// 1–200 (default 50).
    pub limit: Option<i64>,
}

/// Run history, newest first, cursor-paged.
#[utoipa::path(get, path = "/v2/status/runs", tag = "ops", params(RunsParams),
    responses((status = 200, body = Envelope<status::RunPage>), (status = 400, body = ErrorBody)))]
async fn status_runs(State(st): State<AppState>, Query(p): Query<RunsParams>) -> ApiResult {
    let cat = st.catalog();
    let since = match p.since.as_deref().filter(|s| !s.is_empty()) {
        None => None,
        Some(s) => Some(
            s.parse::<sqlx::types::chrono::DateTime<sqlx::types::chrono::Utc>>()
                .map_err(|_| {
                    ApiError::new(
                        StatusCode::BAD_REQUEST,
                        "since must be an RFC 3339 timestamp",
                    )
                })?,
        ),
    };
    let page = status::runs(
        &st.pool,
        since,
        p.source.as_deref().filter(|s| !s.is_empty()),
        p.status.as_deref().filter(|s| !s.is_empty()),
        p.cursor,
        p.limit.unwrap_or(50),
    )
    .await
    .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    Ok(ops_ok(&cat, page))
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct EventsParams {
    /// Last event id seen (exclusive); 0 or absent = from the beginning.
    pub after: Option<i64>,
    /// Minimum level: debug | info | warn | error.
    pub level: Option<String>,
    pub source: Option<String>,
    /// 1–1000 (default 100).
    pub limit: Option<i64>,
}

/// Append-only event feed with strictly increasing ids (`Accept: application/x-ndjson` for NDJSON).
#[utoipa::path(get, path = "/v2/status/events", tag = "ops", params(EventsParams),
    responses((status = 200, body = Envelope<Vec<status::EventRecord>>), (status = 400, body = ErrorBody)))]
async fn status_events(
    State(st): State<AppState>,
    Query(p): Query<EventsParams>,
    headers: HeaderMap,
) -> ApiResult {
    let cat = st.catalog();
    let rows = status::events(
        &st.pool,
        p.after.unwrap_or(0),
        p.level.as_deref().filter(|s| !s.is_empty()),
        p.source.as_deref().filter(|s| !s.is_empty()),
        p.limit.unwrap_or(100),
    )
    .await
    .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    let ndjson = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("application/x-ndjson"));
    if ndjson {
        let mut body = String::new();
        for r in &rows {
            body.push_str(
                &serde_json::to_string(r).map_err(|_| {
                    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
                })?,
            );
            body.push('\n');
        }
        let mut res = body.into_response();
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/x-ndjson"),
        );
        return Ok(no_store(res));
    }
    Ok(ops_ok(&cat, rows))
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct IncidentsParams {
    /// `1` = open incidents only.
    pub open: Option<String>,
    pub limit: Option<i64>,
}

/// Persistent conditions, opened and closed automatically.
#[utoipa::path(get, path = "/v2/status/incidents", tag = "ops", params(IncidentsParams),
    responses((status = 200, body = Envelope<Vec<status::Incident>>)))]
async fn status_incidents(
    State(st): State<AppState>,
    Query(p): Query<IncidentsParams>,
) -> ApiResult {
    let cat = st.catalog();
    let rows = status::incidents(
        &st.pool,
        matches!(p.open.as_deref(), Some("1" | "true")),
        p.limit.unwrap_or(100),
    )
    .await
    .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    Ok(ops_ok(&cat, rows))
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct CatalogParams {
    /// Free-text filter over titles, descriptions and indicator labels.
    pub q: Option<String>,
    /// EU DCAT theme code (ECON, SOCI, REGI …).
    pub theme: Option<String>,
}

/// Search the dataset catalog.
#[utoipa::path(get, path = "/v2/catalog", tag = "catalog", params(CatalogParams),
    responses((status = 200, body = Envelope<Vec<query::CatalogEntry>>)))]
async fn catalog(
    State(st): State<AppState>,
    Query(p): Query<CatalogParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let list = query::catalog_list(
        &cat,
        &CatalogQuery {
            q: p.q,
            theme: p.theme,
        },
    );
    let ids: Vec<&str> = list.iter().map(|e| e.id.as_str()).collect();
    let meta = cat.meta_for(ids, Vec::new());
    respond(&headers, &uri, list, meta)
}

/// Dataset card: description, limits, licences, sources, indicators, current version, freshness.
#[utoipa::path(get, path = "/v2/datasets/{id}", tag = "catalog",
    params(("id" = String, Path, description = "Dataset id, e.g. wdi-lka")),
    responses((status = 200, body = Envelope<query::DatasetCard>), (status = 404, body = ErrorBody), (status = 410, body = ErrorBody, description = "the dataset was withdrawn")))]
async fn dataset(
    State(st): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let card = query::dataset_card(&st.pool, &cat, &id)
        .await
        .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    let next = card
        .indicators
        .first()
        .map(|i| {
            vec![Link::new(
                "series",
                format!("/v2/indicators/{}/series?geo=LK", i.id),
            )]
        })
        .unwrap_or_default();
    let meta = cat.meta_for([id.as_str()], next);
    respond(&headers, &uri, card, meta)
}

/// Area profile: hierarchy, children and the latest value of every indicator for a p-code.
#[utoipa::path(get, path = "/v2/areas/{pcode}", tag = "areas",
    params(("pcode" = String, Path, description = "COD-AB p-code: LK, LK1, LK11, LK1103, LK1103005")),
    responses((status = 200, body = Envelope<query::AreaProfile>), (status = 400, body = ErrorBody),
              (status = 404, body = ErrorBody)))]
async fn area(
    State(st): State<AppState>,
    Path(pcode): Path<String>,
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

/// The `include` list of a series request: only `printed_label` is known.
fn include_labels(include: Option<&str>) -> Result<bool, ApiError> {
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
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    format!("include \"{other}\": valid values: printed_label"),
                ));
            }
        }
    }
    Ok(labels)
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct SeriesParams {
    /// Comma-separated p-codes (≤ 25), e.g. `LK,LK11`.
    pub geo: Option<String>,
    /// First period (inclusive): YYYY, YYYY-Qn, YYYY-MM or YYYY-MM-DD.
    pub from: Option<String>,
    /// Last period (inclusive).
    pub to: Option<String>,
    /// A dims key, e.g. `sex=female`, or only some of its pairs, e.g. `head=111`:
    /// every combination holding them is returned (an unknown value returns no series).
    pub dims: Option<String>,
    /// `printed_label`: also return, on each point, the row label as the source table printed it
    /// (`"111 Ministry of Health"`), where the source locator carries one.
    pub include: Option<String>,
}

/// Levels, current unit counts and available periods for each dimension combination.
#[utoipa::path(get,path="/v2/indicators/{id}/coverage",tag="indicators",
    params(("id" = String, Path, description="Indicator id")),
    responses((status=200,body=Envelope<Vec<query::LevelCoverage>>),(status=404,body=ErrorBody),(status=410,body=ErrorBody)))]
async fn indicator_coverage(
    State(st): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let rows = query::indicator_coverage(&st.pool, &cat, &id)
        .await
        .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    let ids = rows
        .iter()
        .map(|r| r.dataset_id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let meta = cat.meta_for(ids, vec![]);
    respond(&headers, &uri, rows, meta)
}

/// Time series of one indicator for up to 25 areas.
#[utoipa::path(get, path = "/v2/indicators/{id}/series", tag = "indicators",
    params(("id" = String, Path, description = "Indicator id, e.g. wdi.sp_pop_totl"), SeriesParams),
    responses((status = 200, body = Envelope<query::Series>), (status = 400, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 410, body = ErrorBody, description = "the dataset was withdrawn")))]
async fn series(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(p): Query<SeriesParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let geos: Vec<String> = p
        .geo
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let q = SeriesQuery {
        geos,
        from: p.from,
        to: p.to,
        dims: p.dims,
        labels: include_labels(p.include.as_deref())?,
    };
    let s = query::series(&st.pool, &cat, &id, &q)
        .await
        .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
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
    let sources = s
        .series
        .iter()
        .filter_map(|line| line.source_dataset.as_deref());
    let meta = cat.meta_for(
        std::iter::once(s.indicator.dataset_id.as_str()).chain(sources),
        next,
    );
    respond(&headers, &uri, s, meta)
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct MapParams {
    /// Admin level 0–4 (default 2, districts).
    pub level: Option<String>,
    /// Period; defaults to the latest held at that level.
    pub period: Option<String>,
    /// Restrict to units under this p-code.
    pub parent: Option<String>,
    /// Canonical dims key; defaults to the first available.
    pub dims: Option<String>,
}

/// Choropleth arrays (`pcodes[i]` ↔ `values[i]`) plus quantile breaks; no geometry.
#[utoipa::path(get, path = "/v2/indicators/{id}/map", tag = "indicators",
    params(("id" = String, Path, description = "Indicator id"), MapParams),
    responses((status = 200, body = Envelope<query::MapData>), (status = 400, body = ErrorBody),
              (status = 404, body = ErrorBody), (status = 410, body = ErrorBody, description = "the dataset was withdrawn")))]
async fn indicator_map(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(p): Query<MapParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let level: i16 = match p.level.as_deref() {
        None | Some("") => 2,
        Some(l) => l
            .parse()
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "level must be an integer 0..4"))?,
    };
    let q = MapQuery {
        level,
        period: p.period,
        parent: p.parent,
        dims: p.dims,
    };
    let m = query::map(&st.pool, &cat, &id, &q)
        .await
        .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    let ds = m.dataset_id.clone();
    let meta = cat.meta_for(with_boundaries(&cat, [ds.as_str()]), Vec::new());
    respond(&headers, &uri, m, meta)
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct FrameParams {
    /// Comma-separated indicator ids (≤ 8), e.g. `census24.pop_total,census24.sex_ratio`.
    pub indicators: Option<String>,
    /// Admin level (0 = national … 4).
    pub level: Option<String>,
    /// Geography scheme (default: the admin scheme; the only one served today).
    pub scheme: Option<String>,
    /// Restrict to units under this p-code.
    pub parent: Option<String>,
    /// Comma-separated period codes, or `latest` (default: the latest held at the level, per indicator).
    pub periods: Option<String>,
    /// First period (inclusive), instead of `periods`.
    pub from: Option<String>,
    /// Last period (inclusive).
    pub to: Option<String>,
    /// `[<indicator>:]<dims>` entries separated by `|`, e.g. `census24.pop_total:sex=total|sex=female`;
    /// an entry selects the combinations containing its pairs (default: every combination).
    pub dims: Option<String>,
    /// Comma-separated exact dataset versions (`dsv_…`) to read instead of the release's.
    pub dsv: Option<String>,
    /// `json` (default) | `arrow` (Arrow IPC stream) | `csv`.
    pub format: Option<String>,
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
    let level: i16 = match p.level.as_deref().map(str::trim) {
        None | Some("") => {
            return Err(
                ApiError::new(StatusCode::BAD_REQUEST, "level is required (0..4)")
                    .with_version(dv()),
            );
        }
        Some(l) => l.parse().map_err(|_| {
            ApiError::new(StatusCode::BAD_REQUEST, "level must be an integer 0..4")
                .with_version(dv())
        })?,
    };
    let format = p.format.as_deref().unwrap_or("json");
    if !matches!(format, "json" | "arrow" | "csv") {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            format!("format \"{format}\": valid values: json | arrow | csv (parquet with WP-09)"),
        )
        .with_version(dv()));
    }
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
        if let Some(r) = not_modified(headers, &etag, cache) {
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
    match format {
        "arrow" | "csv" => {
            let etag = etag_of(uri, &meta);
            if let Some(r) = not_modified(headers, &etag, cache) {
                return Ok(r);
            }
            let (body, ctype) = if format == "arrow" {
                let b = frame_codec::arrow(&f, &meta).map_err(|e| {
                    tracing::error!(error = %e, "arrow encode");
                    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
                })?;
                (b, frame_codec::ARROW_STREAM)
            } else {
                (frame_codec::csv(&f).into_bytes(), "text/csv; charset=utf-8")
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
            with_cache(res, &etag, cache)
        }
        _ => respond_cached(headers, uri, f, meta, cache),
    }
}

/// A frame: values of up to 8 indicators on one admin level, across periods and dims, as one code array
/// plus one value array per (indicator, dims, period) — for MapLibre `feature-state` joins (10 §3.1).
/// `codes` are every unit of the reference boundary set at the level (under `parent`); `null` = no value.
/// `format=arrow` returns the same table as an Arrow IPC stream (Float64 values), `format=csv` a CSV.
/// Limits: 64 columns, 64 periods per indicator, codes × columns ≤ 500,000.
#[utoipa::path(get, path = "/v2/frame", tag = "indicators", params(FrameParams),
    responses((status = 200, description = "Frame (JSON envelope; Arrow IPC stream with `format=arrow`; CSV with `format=csv`)",
               content((Envelope<lanka_core::frame::Frame> = "application/json"),
                       (Vec<u8> = "application/vnd.apache.arrow.stream"), (String = "text/csv"))),
              (status = 304, description = "Not modified (ETag tied to the release and dataset versions)"),
              (status = 400, body = ErrorBody), (status = 404, body = ErrorBody), (status = 410, body = ErrorBody, description = "the dataset was withdrawn")))]
async fn frame(
    State(st): State<AppState>,
    Query(p): Query<FrameParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    frame_response(&st, None, p, &headers, &uri).await
}

/// A frame pinned to a release (`data_version`): the values that release served, cacheable for a day.
#[utoipa::path(get, path = "/v2/r/{data_version}/frame", tag = "indicators",
    params(("data_version" = String, Path, description = "Release id, e.g. 20261122.1"), FrameParams),
    responses((status = 200, description = "Frame at that release",
               content((Envelope<lanka_core::frame::Frame> = "application/json"),
                       (Vec<u8> = "application/vnd.apache.arrow.stream"), (String = "text/csv"))),
              (status = 304, description = "Not modified"),
              (status = 400, body = ErrorBody), (status = 404, body = ErrorBody), (status = 410, body = ErrorBody, description = "the dataset was withdrawn")))]
async fn frame_release(
    State(st): State<AppState>,
    Path(data_version): Path<String>,
    Query(p): Query<FrameParams>,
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
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "data_version must be YYYYMMDD.N",
        ));
    }
    frame_response(&st, Some(data_version), p, &headers, &uri).await
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct ProvenanceParams {
    /// Derived rows: also explain contributors that are themselves derived, this many levels deep (1–3).
    pub depth: Option<u8>,
}

/// Row-level provenance of one observation. Extracted rows: artifact sha256,
/// locator, verbatim value, review. Derived rows (no extract, 04 §6): a
/// `derived` member with the derivation (recipe, method versions,
/// parameters, pinned input versions, fingerprint, code revision), the
/// formula and the contributing input rows recomputed by the method's
/// `explain` over the exact input versions the derivation pinned.
#[utoipa::path(get, path = "/v2/observations/{id}/provenance", tag = "provenance",
    params(("id" = i64, Path, description = "Observation id"), ProvenanceParams),
    responses((status = 200, body = Envelope<query::Provenance>), (status = 404, body = ErrorBody)))]
async fn provenance(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<ProvenanceParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let id: i64 = id
        .parse()
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "observation id must be an integer"))?;
    let p = query::provenance(&st.pool, &cat, id)
        .await
        .map_err(|e| ApiError::from(e).with_version(cat.data_version.clone()))?;
    let mut datasets = vec![p.dataset_id.clone()];
    let mut payload = serde_json::to_value(&p)
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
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
        let depth = q.depth.unwrap_or(1).clamp(1, 3);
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
pub struct ReverseParams {
    pub lat: Option<String>,
    pub lon: Option<String>,
}

/// Reverse geocode a WGS84 point to the deepest admin unit and grid cell.
#[utoipa::path(get, path = "/v2/reverse", tag = "areas", params(ReverseParams),
    responses((status = 200, body = Envelope<query::ReverseResult>), (status = 400, body = ErrorBody),
              (status = 404, body = ErrorBody)))]
async fn reverse(
    State(st): State<AppState>,
    Query(p): Query<ReverseParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let f = |v: Option<&String>, n: &str| -> Result<f64, ApiError> {
        v.and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|x| x.is_finite())
            .ok_or_else(|| {
                ApiError::new(
                    StatusCode::BAD_REQUEST,
                    format!("{n} is required (decimal degrees)"),
                )
            })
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
pub struct OEmbedParams {
    /// A map URL of this deployment: `/m/{id}`, `/m/{id}@{seq}`, `/embed/m/{id}`, `/id/map/{id}`.
    pub url: Option<String>,
    /// `json` (the only format served).
    pub format: Option<String>,
    pub maxwidth: Option<u32>,
    pub maxheight: Option<u32>,
}

/// oEmbed 1.0 (`rich`, an iframe to `/embed/m/{id}`) for map URLs
/// (10 §6.1). Depends only on the URL and the deployment: it never reads
/// the app plane, so it is cacheable like every `/v2` response.
#[utoipa::path(get, path = "/v2/oembed", tag = "embeds", params(OEmbedParams),
    responses((status = 200, description = "oEmbed 1.0 rich response"),
              (status = 404, body = ErrorBody, description = "not a map URL of this deployment, or maps are not hosted here"),
              (status = 501, body = ErrorBody, description = "format other than json")))]
async fn oembed(State(st): State<AppState>, Query(p): Query<OEmbedParams>) -> ApiResult {
    let cat = st.catalog();
    let dv = cat.data_version.clone();
    if p.format.as_deref().is_some_and(|f| f != "json") {
        return Err(
            ApiError::new(StatusCode::NOT_IMPLEMENTED, "only format=json is served")
                .with_version(dv),
        );
    }
    let Some(url) = p.url.as_deref().filter(|u| !u.trim().is_empty()) else {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "url is required").with_version(dv));
    };
    let Some(plane) = &st.app else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found: maps are not hosted on this deployment (app plane off)",
        )
        .with_version(dv));
    };
    let base = plane.public_url();
    let Some(m) = lanka_app::embed::parse_map_url(url, &base) else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            format!("not_found: not a map URL of {base}"),
        )
        .with_version(dv));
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

/// How to connect an MCP client: endpoint, transports, protocol revisions,
/// the stdio command and the registered tools. The server itself is `POST
/// /mcp` (Streamable HTTP, stateless; clients send `Accept: application/json,
/// text/event-stream`) and `lanka mcp` (stdio).
#[utoipa::path(get, path = "/v2/mcp", tag = "mcp",
    responses((status = 200, body = Envelope<McpDiscovery>)))]
async fn mcp_discovery(State(st): State<AppState>, headers: HeaderMap, uri: Uri) -> ApiResult {
    let cat = st.catalog();
    let payload = lanka_mcp::discovery(&st.mcp_context());
    respond(
        &headers,
        &uri,
        payload,
        Meta::bare(cat.data_version.clone()),
    )
}

async fn openapi_json() -> Response {
    let mut doc = openapi::ApiDoc::openapi();
    doc.merge(features_api::FeaturesDoc::openapi());
    doc.merge(units_api::UnitsDoc::openapi());
    doc.merge(civic_api::CivicDoc::openapi());
    doc.merge(docs_api::GazettesDoc::openapi());
    doc.merge(places_api::PlacesDoc::openapi());
    let mut res = axum::Json(doc).into_response();
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=300"),
    );
    res
}

async fn fallback() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "not_found: no such route (see /v2/openapi.json)",
    )
}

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
        .route("/v2/catalog", get(catalog))
        .route("/v2/datasets/{id}", get(dataset))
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
        .merge(features_api::routes())
        .merge(units_api::routes())
        .merge(civic_api::routes())
        .merge(docs_api::routes())
        .merge(places_api::routes())
}

pub fn router(state: AppState) -> Router {
    let mcp_state = state.clone();
    let app_plane = state.app.as_ref().map(lanka_app::AppPlane::router);
    // Analysis takes POST bodies (WP-29): its own CORS, so the rest of /v2
    // stays GET-only.
    let analysis = analysis_api::routes().with_state(state.clone()).layer(
        CorsLayer::new()
            .allow_origin(tower_http::cors::Any)
            .allow_methods([axum::http::Method::GET, axum::http::Method::POST])
            .allow_headers([header::CONTENT_TYPE]),
    );
    let v2 = public_routes()
        .route("/v2/mcp", get(mcp_discovery))
        .route("/v2/openapi.json", get(openapi_json))
        .fallback(fallback)
        .with_state(state)
        .layer(
            CorsLayer::new()
                .allow_origin(tower_http::cors::Any)
                .allow_methods([axum::http::Method::GET]),
        );
    // The app plane keeps its own CORS and limits; off = its routes do not
    // exist (404 through the /v2 fallback) and /v2 is unchanged.
    let v2 = analysis.merge(v2);
    let all = match app_plane {
        Some(app) => app.merge(v2),
        None => v2,
    };
    // MCP (Streamable HTTP, stateless) shares the process, the pool and the
    // swapped catalogue with REST; it has its own CORS.
    let all = all.merge(lanka_mcp::router(mcp_state.mcp_context()));
    all.layer(CompressionLayer::new())
        .layer(TraceLayer::new_for_http())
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
    use tower::ServiceExt;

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
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../registry");
        let profile = lanka_core::Profile::discover(&root)
            .and_then(lanka_core::Profile::load)
            .expect("repository profile");
        let cat = Catalog {
            profile: Some(Arc::new(profile)),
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
            assert_eq!(v["success"], false, "{uri}");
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
            assert_eq!((a.0, &a.2), (b.0, &b.2), "{uri}");
            assert_eq!(
                a.1.get(header::CACHE_CONTROL),
                b.1.get(header::CACHE_CONTROL),
                "{uri}"
            );
        }
        let (status, _, v) = send(off.clone(), get_req(MAP_URL)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(
            v["message"]
                .as_str()
                .is_some_and(|m| m.contains("app plane off"))
        );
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
        assert_eq!(v["payload"]["type"], "invalid_document");
        assert!(
            v["payload"]["problems"]
                .as_array()
                .is_some_and(|p| !p.is_empty())
        );
        assert_eq!(
            h.get(header::CACHE_CONTROL).map(|v| v.as_bytes()),
            Some(&b"no-store"[..])
        );
        assert_eq!(
            h.get("x-robots-tag").map(|v| v.as_bytes()),
            Some(&b"noindex"[..])
        );
        // a body over the read limit is 413 without being parsed
        let huge = format!("{{\"x\":\"{}\"}}", "a".repeat(lanka_app::routes::MAX_BODY));
        let (status, _, v) = send(app.clone(), post_json("/app/v1/maps/snapshots", huge)).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(v["payload"]["type"], "too_large");
        // saved maps are WP-31; bad ids are 400 before any query
        let (status, _, _) = send(app.clone(), get_req("/app/v1/maps/m_abc")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _, _) = send(app.clone(), get_req("/app/v1/maps/nope")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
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
                StatusCode::NOT_IMPLEMENTED,
            ),
            ("/v2/oembed", StatusCode::BAD_REQUEST),
        ] {
            let (status, _, v) = send(app.clone(), get_req(uri)).await;
            assert_eq!(status, code, "{uri}");
            assert_eq!(v["success"], false, "{uri}");
        }
    }

    async fn get(uri: &str) -> (StatusCode, serde_json::Value) {
        let res = app()
            .oneshot(
                axum::http::Request::get(uri)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        let status = res.status();
        let bytes = res.into_body().collect().await.expect("body").to_bytes();
        (status, serde_json::from_slice(&bytes).expect("json"))
    }

    #[tokio::test]
    async fn unknown_route_is_enveloped_404() {
        let (status, v) = get("/v2/nope").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(v["success"], false);
        assert!(v["payload"].is_null());
        assert_eq!(v["meta"]["contract_version"], lanka_core::CONTRACT_VERSION);
    }

    #[tokio::test]
    async fn invalid_pcode_is_400_before_any_query() {
        let (status, v) = get("/v2/areas/XX1").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(
            v["message"]
                .as_str()
                .is_some_and(|m| m.contains("invalid p-code"))
        );
    }

    #[tokio::test]
    async fn catalog_works_from_snapshot() {
        let (status, v) = get("/v2/catalog?q=anything").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(v["payload"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn mcp_discovery_lists_the_registered_tools() {
        let (status, v) = get("/v2/mcp").await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let p = &v["payload"];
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
        assert!(
            names.contains(&"search_catalog") && names.contains(&"resolve_place"),
            "{names:?}"
        );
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
            (status, &v["success"]),
            (StatusCode::NOT_FOUND, &serde_json::json!(false))
        );
    }

    #[tokio::test]
    async fn openapi_lists_all_routes() {
        let (status, v) = get("/v2/openapi.json").await;
        assert_eq!(status, StatusCode::OK);
        for p in [
            "/v2/health",
            "/v2/status",
            "/v2/status/sources",
            "/v2/status/datasets",
            "/v2/status/runs",
            "/v2/status/events",
            "/v2/status/incidents",
            "/v2/catalog",
            "/v2/datasets/{id}",
            "/v2/areas/{pcode}",
            "/v2/indicators/{id}/series",
            "/v2/indicators/{id}/map",
            "/v2/frame",
            "/v2/r/{data_version}/frame",
            "/v2/observations/{id}/provenance",
            "/v2/reverse",
            "/v2/oembed",
            "/v2/mcp",
            "/v2/units",
            "/v2/units/{pcode}/geometry",
            "/v2/gazettes",
            "/v2/gazettes/meta",
            "/v2/gazettes/{doc_id}",
            "/v2/gazettes/feed.atom",
            "/v2/qr.svg",
        ] {
            assert!(v["paths"].get(p).is_some(), "missing {p}");
        }
    }

    #[tokio::test]
    async fn health_is_503_without_database_or_release() {
        let (status, v) = get("/v2/health").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(v["payload"]["status"], "unavailable");
        assert_eq!(v["payload"]["db"]["ok"], false);
    }

    #[tokio::test]
    async fn status_is_200_even_when_the_database_is_down() {
        let (status, v) = get("/v2/status").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(v["payload"]["overall"], "failing");
    }

    #[tokio::test]
    async fn frame_validates_before_any_query() {
        for (uri, needle) in [
            ("/v2/frame?indicators=a.b", "level is required"),
            (
                "/v2/frame?indicators=a.b&level=x",
                "level must be an integer",
            ),
            ("/v2/frame?indicators=a.b&level=2&format=xml", "format"),
            ("/v2/r/latest/frame?indicators=a.b&level=2", "YYYYMMDD.N"),
        ] {
            let (status, v) = get(uri).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
            assert!(
                v["message"].as_str().is_some_and(|m| m.contains(needle)),
                "{uri}: {v}"
            );
        }
    }

    #[tokio::test]
    async fn reverse_validates_coordinates() {
        let (status, _) = get("/v2/reverse?lat=abc&lon=80").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn units_validate_before_the_database() {
        for (uri, needle) in [
            ("/v2/units", "level is required"),
            ("/v2/units?level=9", "expected 0"),
            ("/v2/units?level=2&limit=0", "limit"),
            ("/v2/units?level=2&parent=LK11", "must be above"),
            ("/v2/units?level=2&parent=nope", ""),
            ("/v2/units/LK11/geometry?simplify=0.5", "simplify"),
            ("/v2/units/LK11/geometry?format=kml", "format"),
            ("/v2/units/not-a-code/geometry", ""),
        ] {
            let (status, v) = get(uri).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {v}");
            assert!(
                v["message"].as_str().is_some_and(|m| m.contains(needle)),
                "{uri}: {v}"
            );
        }
    }
}
