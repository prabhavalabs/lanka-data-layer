//! Analysis routes (WP-29, 11 §11.1):
//!
//! | Route | |
//! |---|---|
//! | `GET /v2/analysis/methods`, `/{id}` | catalogue: roles, supports, parameter/estimate schemas, min n, guards, citations, page |
//! | `POST /v2/analyses` | `ldl-analysis/1` → the result document, `201` computed now / `200` stored before, `Location: /v2/analyses/{id}`; 400 `invalid_body` with `errors[]`/`hints`; 400 `limit_exceeded` over the sync budget; 503 `unavailable` pool busy |
//! | `POST /v2/analyses/plan` | dry run: id, support, alignment, cost, guards known in advance |
//! | `GET /v2/analyses/{id}` | the result document, `immutable` |
//! | `GET /v2/analyses/{id}/outputs/{output}?format=json\|csv\|arrow` | frame/chart outputs |
//! | `GET /v2/analyses/{id}/bundle` | zip: result.json, outputs, README.md, datapackage.json, prov.jsonld |
//!
//! The engine runs on its own pool as `lanka_analysis` (reads the data
//! plane, writes `analysis.*`); without it every route but the method
//! catalogue answers 503.

use std::sync::Arc;

use arrow_array::{ArrayRef, Float64Array, RecordBatch, StringArray};
use arrow_ipc::writer::StreamWriter;
use arrow_schema::{DataType, Field, Schema};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use lanka_analysis::{Engine, EngineError};
use lanka_core::{Meta, ProblemCode, ProblemItem};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::openapi::{
    BadRequest, InternalError, MethodNotAllowed, NotAcceptable, NotFound, Unavailable,
};
use crate::{ApiError, AppState, NoParams, StrictQuery};
use lanka_core::Envelope;
use utoipa::{OpenApi, ToSchema};

const IMMUTABLE: &str = "public, max-age=31536000, immutable";
pub const ANALYSIS_ROLE: &str = "lanka_analysis";

#[derive(OpenApi)]
#[openapi(
    paths(methods, method, create, plan, result, output, bundle),
    tags((name = "analysis", description = "Relate indicators and areas: the method catalogue, analyses (`ldl-analysis/1`) and their stored, immutable results"))
)]
pub struct AnalysisDoc;

/// The method catalogue (`/v2/analysis/methods`).
#[derive(ToSchema)]
#[allow(dead_code)] // documentation shape
pub struct MethodCatalogue {
    /// One card per method: id, roles, supports, parameter and estimate schemas, minimum n, guards, citations.
    #[schema(value_type = Vec<Object>)]
    pub methods: Vec<Value>,
    /// Every guard: id, what it checks, its severity.
    #[schema(value_type = Vec<Object>)]
    pub guards: Vec<Value>,
}

/// A JSON document whose schema is `ldl-analysis/1` (a method card, a plan,
/// a result document, an output); see `spec/analysis/1/` and the method
/// catalogue.
#[derive(ToSchema)]
#[schema(value_type = Object)]
#[allow(dead_code)] // documentation shape
pub struct AnalysisDocument(Value);

/// `415 unsupported_media_type` unless the request says `application/json`.
#[allow(clippy::result_large_err)]
fn json_content(headers: &axum::http::HeaderMap) -> Result<(), Response> {
    let ok = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"));
    if ok {
        Ok(())
    } else {
        Err(problem(
            ProblemCode::UnsupportedMediaType,
            "Send the analysis request as `Content-Type: application/json`.",
        ))
    }
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/analysis/methods", get(methods))
        .route("/v2/analysis/methods/{id}", get(method))
        .route("/v2/analyses", post(create))
        .route("/v2/analyses/plan", post(plan))
        .route("/v2/analyses/{id}", get(result))
        .route("/v2/analyses/{id}/outputs/{output}", get(output))
        .route("/v2/analyses/{id}/bundle", get(bundle))
}

/// Connects the analysis pool: `LANKA_ANALYSIS_DATABASE_URL`, or the
/// server's own connection options with `SET ROLE lanka_analysis`.
pub async fn connect(fallback: &sqlx::postgres::PgConnectOptions) -> anyhow::Result<sqlx::PgPool> {
    let url = std::env::var("LANKA_ANALYSIS_DATABASE_URL").ok();
    connect_to(url.as_deref(), fallback).await
}

/// [`connect`] with the URL given: an empty or absent `url` falls back to
/// `fallback` plus `SET ROLE lanka_analysis`.
///
/// One connection is opened and checked before the pool exists, because a
/// pool reports a failing `after_connect` (a refused `SET ROLE`) only as
/// "pool timed out while waiting for an open connection" once its acquire
/// timeout has passed; this way the refusal itself is the error, at once.
/// The pool then opens its connections on demand.
pub async fn connect_to(
    url: Option<&str>,
    fallback: &sqlx::postgres::PgConnectOptions,
) -> anyhow::Result<sqlx::PgPool> {
    use anyhow::Context;
    use sqlx::{Connection, Executor};
    let (opts, set_role) = match url.filter(|s| !s.is_empty()) {
        Some(u) => (
            u.parse::<sqlx::postgres::PgConnectOptions>()
                .context("LANKA_ANALYSIS_DATABASE_URL is not a valid PostgreSQL URL")?,
            false,
        ),
        None => (fallback.clone(), true),
    };
    let opts = opts
        .application_name("lanka-analysis")
        .options([("statement_timeout", "30s"), ("timezone", "UTC")]);
    let mut probe = sqlx::PgConnection::connect_with(&opts)
        .await
        .with_context(|| {
            if set_role {
                "connecting with the server's own login".to_owned()
            } else {
                format!("connecting as {ANALYSIS_ROLE} (LANKA_ANALYSIS_DATABASE_URL)")
            }
        })?;
    if set_role {
        probe
            .execute("SET ROLE lanka_analysis")
            .await
            .with_context(|| {
                format!(
                    "SET ROLE {ANALYSIS_ROLE} as {}: set LANKA_ANALYSIS_DATABASE_URL to a login as {ANALYSIS_ROLE}",
                    opts.get_username()
                )
            })?;
    }
    let who: String = sqlx::query_scalar("SELECT current_user::text")
        .fetch_one(&mut probe)
        .await?;
    probe.close().await.ok();
    anyhow::ensure!(
        who == ANALYSIS_ROLE,
        "the analysis engine must run as {ANALYSIS_ROLE}, not {who} (set LANKA_ANALYSIS_DATABASE_URL)"
    );
    Ok(sqlx::postgres::PgPoolOptions::new()
        .max_connections(6)
        .min_connections(0)
        .acquire_timeout(std::time::Duration::from_secs(5))
        .idle_timeout(lanka_core::db::IDLE_TIMEOUT)
        .after_connect(move |conn, _| {
            Box::pin(async move {
                if set_role {
                    conn.execute("SET ROLE lanka_analysis").await?;
                }
                Ok(())
            })
        })
        .connect_lazy_with(opts))
}

/// `{data, meta, links}` around already-serialized `data` bytes.
fn envelope_raw(payload: &[u8], data_version: Option<&str>) -> Vec<u8> {
    let env = lanka_core::Envelope::ok((), Meta::bare(data_version.map(str::to_owned)));
    let meta = serde_json::to_vec(&env.meta).unwrap_or_default();
    let links = serde_json::to_vec(&env.links).unwrap_or_default();
    let mut out = Vec::with_capacity(payload.len() + meta.len() + links.len() + 32);
    out.extend_from_slice(br#"{"data":"#);
    out.extend_from_slice(payload);
    out.extend_from_slice(br#","meta":"#);
    out.extend_from_slice(&meta);
    out.extend_from_slice(br#","links":"#);
    out.extend_from_slice(&links);
    out.push(b'}');
    out
}

fn json_response(status: StatusCode, body: Vec<u8>, cache: &'static str) -> Response {
    let mut res = (status, body).into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    res
}

fn problem(code: ProblemCode, detail: impl Into<String>) -> Response {
    ApiError::code(code, detail).into_response()
}

fn engine_error(e: EngineError) -> Response {
    match e {
        EngineError::Bad {
            message,
            problems,
            hints,
        } => {
            let mut err = ApiError::code(ProblemCode::InvalidBody, message);
            for p in problems {
                err = err.with_item(ProblemItem::new(p.path, p.message));
            }
            if !hints.is_null() {
                err = err.with_extension("hints", hints);
            }
            err.into_response()
        }
        EngineError::Busy => ApiError::code(
            ProblemCode::Unavailable,
            "The analysis pool is busy; retry shortly.",
        )
        .retry_after(2)
        .into_response(),
        EngineError::TooCostly { expected_ms } => ApiError::code(
            ProblemCode::LimitExceeded,
            "This analysis is over the synchronous budget; the interactive job lane arrives with WP-30 — narrow `within` or use a coarser level.",
        )
        .with_item(
            ProblemItem::general("over the synchronous budget")
                .extra("expected_ms", json!(expected_ms))
                .extra("budget_ms", json!(lanka_analysis::engine::SYNC_BUDGET_MS)),
        )
        .into_response(),
        EngineError::Gone(m) => ApiError::code(ProblemCode::Withdrawn, capitalise_first(&m)).into_response(),
        EngineError::Internal(e) => ApiError::internal(format!("analysis failed: {e:#}")).into_response(),
    }
}

fn capitalise_first(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

fn unavailable() -> Response {
    problem(
        ProblemCode::Unavailable,
        "The analysis engine is not available on this server (role lanka_analysis / blob store).",
    )
}

fn engine(st: &AppState) -> Option<Arc<Engine>> {
    st.analysis.clone()
}

/// Analysis methods
///
/// The method catalogue: every analysis method with its roles, supported supports (areas, grid,
/// points), parameter and estimate schemas, minimum n, guards and citations, and every guard. One
/// resource. Served even when the analysis engine is off.
#[utoipa::path(get, path = "/v2/analysis/methods", tag = "analysis", operation_id = "analysis_methods",
    params(NoParams),
    responses((status = 200, description = "The method catalogue", body = Envelope<MethodCatalogue>),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError)))]
async fn methods(
    State(st): State<AppState>,
    StrictQuery(_none): StrictQuery<NoParams>,
) -> Response {
    let reg = lanka_analysis::methods::Registry::builtin();
    let body = json!({
        "methods": reg.iter().map(|m| m.info().to_json()).collect::<Vec<_>>(),
        "guards": lanka_analysis::guards::registry_json(),
    });
    let mut r = axum::Json(lanka_core::Envelope::ok(
        body,
        Meta::bare(st.catalog().data_version.clone()),
    ))
    .into_response();
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=300"),
    );
    r
}

/// One analysis method
///
/// One method's card: roles, supports, parameter and estimate schemas, minimum n, guards and
/// citations. 404 `not_found` for an unknown method (the ids are in `/v2/analysis/methods`).
#[utoipa::path(get, path = "/v2/analysis/methods/{id}", tag = "analysis", operation_id = "analysis_method",
    params(("id" = String, Path, description = "Method id.", example = "relate"), NoParams),
    responses((status = 200, description = "The method card", body = Envelope<AnalysisDocument>),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError)))]
async fn method(
    State(st): State<AppState>,
    Path(id): Path<String>,
    StrictQuery(_none): StrictQuery<NoParams>,
) -> Response {
    let reg = lanka_analysis::methods::Registry::builtin();
    match reg.get(&id) {
        Some(m) => {
            let mut r = axum::Json(lanka_core::Envelope::ok(
                m.info().to_json(),
                Meta::bare(st.catalog().data_version.clone()),
            ))
            .into_response();
            r.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=300"),
            );
            r
        }
        None => problem(
            ProblemCode::NotFound,
            format!("No analysis method \"{id}\"."),
        ),
    }
}

#[allow(clippy::result_large_err)]
fn parse_body(body: &Bytes) -> Result<Value, Response> {
    if body.len() > 262_144 {
        return Err(problem(
            ProblemCode::BodyTooLarge,
            "Requests are limited to 256 KB.",
        ));
    }
    serde_json::from_slice(body).map_err(|e| {
        ApiError::code(ProblemCode::InvalidBody, "The body is not JSON.")
            .with_item(ProblemItem::new("", e.to_string()))
            .into_response()
    })
}

/// Run an analysis
///
/// Runs an `ldl-analysis/1` request (JSON body, at most 256 KB) and answers with the result
/// document: `201 Created` when this request computed it, `200 OK` when it was stored already (the
/// id is the content address of the request), with `Location: /v2/analyses/{id}`, where the same
/// immutable document stays. 400 `invalid_body` with `errors[]`
/// (JSON pointers) and `hints`; 400 `limit_exceeded` over the synchronous budget; 413
/// `body_too_large`; 415 `unsupported_media_type` without `Content-Type: application/json`; 503
/// `unavailable` when the engine is off or its pool is busy (`Retry-After`).
#[utoipa::path(post, path = "/v2/analyses", tag = "analysis", operation_id = "analysis_create",
    params(NoParams),
    request_body(content = AnalysisDocument, content_type = "application/json", description = "An `ldl-analysis/1` request."),
    responses((status = 200, description = "The result, stored before (`Location`)", body = Envelope<AnalysisDocument>,
               headers(("Location" = String, description = "/v2/analyses/{id}"))),
              (status = 201, description = "The result, computed now and stored (`Location`)", body = Envelope<AnalysisDocument>,
               headers(("Location" = String, description = "/v2/analyses/{id}"))),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 413, description = "`body_too_large`: over 256 KB", body = lanka_core::Problem, content_type = "application/problem+json"),
              (status = 415, description = "`unsupported_media_type`", body = lanka_core::Problem, content_type = "application/problem+json"),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn create(
    State(st): State<AppState>,
    StrictQuery(_none): StrictQuery<NoParams>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> Response {
    let Some(e) = engine(&st) else {
        return unavailable();
    };
    if let Err(r) = json_content(&headers) {
        return r;
    }
    let v = match parse_body(&body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match e.run(&v).await {
        Ok(ran) => {
            let loc = format!("/v2/analyses/{}", ran.id);
            let status = if ran.computed {
                StatusCode::CREATED
            } else {
                StatusCode::OK
            };
            let mut r = json_response(status, result_body(&e, &ran), "no-store");
            if let Ok(h) = HeaderValue::from_str(&loc) {
                r.headers_mut().insert(header::LOCATION, h);
            }
            r
        }
        Err(err) => engine_error(err),
    }
}

/// Plan an analysis
///
/// A dry run of an `ldl-analysis/1` request: its id, the support and alignment it would use, the
/// expected n and cost, and the guards known in advance. Nothing is computed or stored. Errors as
/// for `POST /v2/analyses`.
#[utoipa::path(post, path = "/v2/analyses/plan", tag = "analysis", operation_id = "analysis_plan",
    params(NoParams),
    request_body(content = AnalysisDocument, content_type = "application/json", description = "An `ldl-analysis/1` request."),
    responses((status = 200, description = "The plan", body = Envelope<AnalysisDocument>),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 413, description = "`body_too_large`: over 256 KB", body = lanka_core::Problem, content_type = "application/problem+json"),
              (status = 415, description = "`unsupported_media_type`", body = lanka_core::Problem, content_type = "application/problem+json"),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn plan(
    State(st): State<AppState>,
    StrictQuery(_none): StrictQuery<NoParams>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> Response {
    let Some(e) = engine(&st) else {
        return unavailable();
    };
    if let Err(r) = json_content(&headers) {
        return r;
    }
    let v = match parse_body(&body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match e.plan(&v).await {
        Ok(p) => json_response(
            StatusCode::OK,
            serde_json::to_vec(&lanka_core::Envelope::ok(
                p,
                Meta::bare(st.catalog().data_version.clone()),
            ))
            .unwrap_or_default(),
            "no-store",
        ),
        Err(err) => engine_error(err),
    }
}

/// The envelope of a stored result document (links relative to this
/// server, `meta.data_version` = the release it was computed on).
fn result_body(e: &Engine, ran: &lanka_analysis::engine::Ran) -> Vec<u8> {
    let mut doc = serde_json::from_slice::<Value>(&ran.bytes).ok();
    let dv: Option<String> = doc
        .as_ref()
        .and_then(|d| d["provenance"]["data_version"].as_str().map(str::to_owned));
    let bytes = match doc.as_mut() {
        Some(d) => {
            lanka_analysis::result::relink(d, e.base_url());
            serde_json::to_vec(d).unwrap_or_else(|_| ran.bytes.to_vec())
        }
        None => ran.bytes.to_vec(),
    };
    envelope_raw(&bytes, dv.as_deref())
}

fn valid_id(id: &str) -> bool {
    id.len() == 19
        && id.starts_with("an_")
        && id[3..]
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn not_found(id: &str) -> Response {
    problem(ProblemCode::NotFound, format!("No analysis \"{id}\"."))
}

/// An analysis result
///
/// The stored result document of an analysis (estimates, guards that fired, outputs with their
/// hrefs, provenance with the data version and dataset versions). Immutable (`ETag` = the id). 404
/// `not_found` for an unknown id; 503 `unavailable` when the engine is off.
#[utoipa::path(get, path = "/v2/analyses/{id}", tag = "analysis", operation_id = "analysis_result",
    params(("id" = String, Path, description = "Analysis id: `an_` + 16 hex digits.", example = "an_0123456789abcdef"), NoParams),
    responses((status = 200, description = "The result document", body = Envelope<AnalysisDocument>),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn result(
    State(st): State<AppState>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    StrictQuery(_none): StrictQuery<NoParams>,
) -> Response {
    let Some(e) = engine(&st) else {
        return unavailable();
    };
    if !valid_id(&id) {
        return not_found(&id);
    }
    // before the 304 shortcut: a client holding the ETag of a result that
    // read a since-withdrawn dataset must get the 410, not "not modified"
    if let Err(err) = e.check_withdrawn(&id).await {
        return engine_error(err);
    }
    // with the contract version: a result stored in a cache under the old
    // envelope is a different representation
    let etag = format!("\"{id}-c{}\"", lanka_core::envelope::CONTRACT_VERSION);
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag))
    {
        let mut r = StatusCode::NOT_MODIFIED.into_response();
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(IMMUTABLE));
        if let Ok(h) = HeaderValue::from_str(&etag) {
            r.headers_mut().insert(header::ETAG, h);
        }
        return r;
    }
    match e.get(&id).await {
        Ok(Some(ran)) => {
            let mut r = json_response(StatusCode::OK, result_body(&e, &ran), IMMUTABLE);
            if let Ok(h) = HeaderValue::from_str(&etag) {
                r.headers_mut().insert(header::ETAG, h);
            }
            r
        }
        Ok(None) => not_found(&id),
        Err(err) => engine_error(err),
    }
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OutputParams {
    /// `json` (every output, enveloped) | `csv` | `arrow` (frame outputs only). Anything else is 406
    /// `not_acceptable` listing what this output offers.
    #[param(default = "json", example = "csv")]
    pub format: Option<String>,
}

/// Arrow IPC stream of a frame output: `code` + one column per field
/// (numbers → Float64, anything else → Utf8).
fn frame_arrow(data: &Value) -> anyhow::Result<Vec<u8>> {
    let codes: Vec<Option<String>> = data["codes"]
        .as_array()
        .map(|a| a.iter().map(|c| c.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    let mut fields = vec![Field::new("code", DataType::Utf8, false)];
    let mut arrays: Vec<ArrayRef> = vec![Arc::new(StringArray::from(codes))];
    if let Some(cols) = data["columns"].as_object() {
        for (name, vals) in cols {
            let vals = vals.as_array().cloned().unwrap_or_default();
            if vals.iter().all(|v| v.is_number() || v.is_null()) {
                fields.push(Field::new(name, DataType::Float64, true));
                arrays.push(Arc::new(Float64Array::from(
                    vals.iter().map(Value::as_f64).collect::<Vec<_>>(),
                )));
            } else {
                fields.push(Field::new(name, DataType::Utf8, true));
                arrays.push(Arc::new(StringArray::from(
                    vals.iter()
                        .map(|v| match v {
                            Value::Null => None,
                            Value::String(s) => Some(s.clone()),
                            v => Some(v.to_string()),
                        })
                        .collect::<Vec<_>>(),
                )));
            }
        }
    }
    let schema = Arc::new(Schema::new(fields));
    let batch = RecordBatch::try_new(Arc::clone(&schema), arrays)?;
    let mut buf = Vec::new();
    {
        let mut w = StreamWriter::try_new(&mut buf, &schema)?;
        w.write(&batch)?;
        w.finish()?;
    }
    Ok(buf)
}

/// An analysis output
///
/// One output of an analysis: a frame (`codes` + one column per field), a chart or features. JSON
/// in the envelope for every output; frames also as CSV or an Arrow IPC stream. Immutable. 404
/// `not_found` for an unknown analysis or output.
#[utoipa::path(get, path = "/v2/analyses/{id}/outputs/{output}", tag = "analysis", operation_id = "analysis_output",
    params(("id" = String, Path, description = "Analysis id.", example = "an_0123456789abcdef"),
           ("output" = String, Path, description = "Output id (`outputs[].id` of the result).", example = "bivariate"),
           OutputParams),
    responses((status = 200, description = "The output",
               content((Envelope<AnalysisDocument> = "application/json"), (String = "text/csv"), (Vec<u8> = "application/vnd.apache.arrow.stream"))),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 406, response = NotAcceptable),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn output(
    State(st): State<AppState>,
    Path((id, out)): Path<(String, String)>,
    StrictQuery(q): StrictQuery<OutputParams>,
) -> Response {
    let Some(e) = engine(&st) else {
        return unavailable();
    };
    if !valid_id(&id) {
        return not_found(&id);
    }
    let data = match e.output(&id, &out).await {
        Ok(Some(d)) => d,
        Ok(None) => {
            return problem(
                ProblemCode::NotFound,
                format!("{id} has no output \"{out}\"."),
            );
        }
        Err(err) => return engine_error(err),
    };
    let is_frame = data.get("codes").is_some();
    let typed = |ct: &'static str, body: Vec<u8>| {
        let mut r = (StatusCode::OK, body).into_response();
        r.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(IMMUTABLE));
        r
    };
    match q.format.as_deref().unwrap_or("json") {
        "json" => json_response(
            StatusCode::OK,
            envelope_raw(&serde_json::to_vec(&data).unwrap_or_default(), None),
            IMMUTABLE,
        ),
        "csv" if is_frame => {
            let order: Vec<String> = data["columns"]
                .as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            typed(
                "text/csv; charset=utf-8",
                lanka_analysis::bundle::frame_csv(&data, &order).into_bytes(),
            )
        }
        "arrow" if is_frame => match frame_arrow(&data) {
            Ok(b) => typed("application/vnd.apache.arrow.stream", b),
            Err(err) => engine_error(EngineError::Internal(err)),
        },
        f => ApiError::code(
            ProblemCode::NotAcceptable,
            format!(
                "format \"{f}\": json for every output; csv and arrow for frames (parquet/geojson with WP-30)"
            ),
        )
        .with_item(ProblemItem::new("format", "not offered for this output").valid(
            if is_frame { vec!["json", "csv", "arrow"] } else { vec!["json"] },
        ))
        .into_response(),
    }
}

/// An analysis bundle
///
/// A zip of everything about one analysis: `result.json`, every output (JSON, frames also CSV),
/// `README.md`, `datapackage.json` and `prov.jsonld`. Immutable. 404 `not_found` for an unknown id.
#[utoipa::path(get, path = "/v2/analyses/{id}/bundle", tag = "analysis", operation_id = "analysis_bundle",
    params(("id" = String, Path, description = "Analysis id.", example = "an_0123456789abcdef"), NoParams),
    responses((status = 200, description = "The zip", content_type = "application/zip", body = Vec<u8>),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn bundle(
    State(st): State<AppState>,
    Path(id): Path<String>,
    StrictQuery(_none): StrictQuery<NoParams>,
) -> Response {
    let Some(e) = engine(&st) else {
        return unavailable();
    };
    if !valid_id(&id) {
        return not_found(&id);
    }
    let ran = match e.get(&id).await {
        Ok(Some(r)) => r,
        Ok(None) => return not_found(&id),
        Err(err) => return engine_error(err),
    };
    let doc: Value = serde_json::from_slice(&ran.bytes).unwrap_or(Value::Null);
    let mut entries: Vec<(String, Vec<u8>)> = vec![("result.json".to_owned(), ran.bytes.to_vec())];
    let mut files: Vec<(String, &'static str)> = vec![("result.json".to_owned(), "json")];
    for o in doc["outputs"].as_array().into_iter().flatten() {
        let Some(oid) = o["id"].as_str() else {
            continue;
        };
        let Ok(Some(data)) = e.output(&id, oid).await else {
            continue;
        };
        entries.push((
            format!("outputs/{oid}.json"),
            serde_json::to_vec(&data).unwrap_or_default(),
        ));
        files.push((format!("outputs/{oid}.json"), "json"));
        if data.get("codes").is_some() {
            let order: Vec<String> = o["columns"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|c| c.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            entries.push((
                format!("outputs/{oid}.csv"),
                lanka_analysis::bundle::frame_csv(&data, &order).into_bytes(),
            ));
            files.push((format!("outputs/{oid}.csv"), "csv"));
        }
    }
    entries.push((
        "README.md".to_owned(),
        lanka_analysis::bundle::readme(&doc).into_bytes(),
    ));
    entries.push((
        "datapackage.json".to_owned(),
        serde_json::to_vec_pretty(&lanka_analysis::bundle::datapackage(&doc, &files))
            .unwrap_or_default(),
    ));
    entries.push((
        "prov.jsonld".to_owned(),
        serde_json::to_vec_pretty(&lanka_analysis::bundle::prov(&doc)).unwrap_or_default(),
    ));
    let mut r = (StatusCode::OK, lanka_analysis::bundle::zip(&entries)).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(IMMUTABLE));
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{id}.zip\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    r
}

#[cfg(test)]
mod tests {
    use std::sync::RwLock;

    use axum::body::Body;
    use http_body_util::BodyExt;
    use lanka_core::Catalog;
    use tower::ServiceExt;

    use super::*;

    /// The router over a never-connected pool and no analysis engine.
    async fn send(req: axum::http::Request<Body>) -> (StatusCode, Value) {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(300))
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .expect("lazy pool");
        let state = AppState {
            pool,
            catalog: Arc::new(RwLock::new(Arc::new(Catalog::default()))),
            started: std::time::Instant::now(),
            store_dir: None,
            backups_enabled: true,
            archived_collections: vec![lanka_core::health::DEFAULT_ARCHIVE_COLLECTION.to_owned()],
            app: None,
            grids: Arc::new(RwLock::new(Arc::new(crate::grids::GridSet::default()))),
            analysis: None,
        };
        let res = crate::router(state).oneshot(req).await.expect("response");
        let status = res.status();
        let bytes = res.into_body().collect().await.expect("body").to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    #[tokio::test]
    async fn method_catalogue_and_unavailable_engine() {
        let get = |u: &str| {
            axum::http::Request::get(u)
                .body(Body::empty())
                .expect("req")
        };
        let (s, v) = send(get("/v2/analysis/methods")).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["data"]["methods"].as_array().map(Vec::len), Some(7));
        assert!(
            v["data"]["guards"]
                .as_array()
                .is_some_and(|g| g.len() == 25)
        );
        let (s, v) = send(get("/v2/analysis/methods/relate")).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["data"]["min_n"]["block"], 10);
        assert_eq!(
            send(get("/v2/analysis/methods/gwr")).await.0,
            StatusCode::NOT_FOUND
        );
        let post = axum::http::Request::post("/v2/analyses")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"spec":"ldl-analysis/1"}"#))
            .expect("req");
        assert_eq!(send(post).await.0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            send(get("/v2/analyses/an_0123456789abcdef")).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert!(valid_id("an_0123456789abcdef"));
        assert!(!valid_id("an_0123456789ABCDEF") && !valid_id("an_../../etc"));
    }

    #[test]
    fn a_withdrawn_input_is_a_410() {
        let r = engine_error(EngineError::Gone("analysis x used dataset \"d\"".into()));
        assert_eq!(r.status(), StatusCode::GONE);
        assert_eq!(
            r.headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
    }

    /// The pool's login: the server's own role with `SET ROLE lanka_analysis`
    /// works only for a member of `lanka_analysis`; anyone else gets the
    /// refusal itself (not "pool timed out") and the setting to fix it; a URL
    /// that logs in as another role is refused; a member gets a working pool.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_analysis_pool_reports_why_it_cannot_start() {
        use sqlx::{Connection, Executor, PgConnection};
        let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
            eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
            return;
        };
        let pid = std::process::id();
        let db = format!("lanka_it_an_connect_{pid}");
        let role = format!("lanka_it_an_nomember_{pid}");
        let mut admin = PgConnection::connect(&admin_url).await.expect("admin");
        let teardown = [
            format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)"),
            format!("DROP ROLE IF EXISTS {role}"),
        ];
        for sql in teardown.iter().cloned().chain([
            format!("CREATE DATABASE {db}"),
            format!("CREATE ROLE {role} LOGIN PASSWORD 'it-{pid}'"),
        ]) {
            admin
                .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone())))
                .await
                .expect(&sql);
        }
        let base = admin_url
            .rsplit_once('/')
            .map_or(admin_url.as_str(), |(b, _)| b);
        let url = format!("{base}/{db}");
        let result = tokio::spawn(run_connect_checks(url, role.clone(), pid)).await;
        for sql in teardown {
            admin
                .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone())))
                .await
                .expect(&sql);
        }
        if let Err(e) = result {
            std::panic::resume_unwind(e.into_panic());
        }
    }

    async fn run_connect_checks(url: String, role: String, pid: u32) {
        // migrations create lanka_analysis (cluster-wide) if it is missing
        let pool = lanka_core::db::connect(&url, lanka_core::db::PoolRole::Ingest)
            .await
            .expect("pool");
        lanka_core::db::migrate(&pool).await.expect("migrate");
        pool.close().await;
        let admin: sqlx::postgres::PgConnectOptions = url.parse().expect("url");

        // the production case: a login role that is not a member of lanka_analysis
        let nomember = admin.clone().username(&role).password(&format!("it-{pid}"));
        let started = std::time::Instant::now();
        let err = connect_to(None, &nomember)
            .await
            .expect_err("a non-member cannot SET ROLE");
        let msg = format!("{err:#}");
        assert!(msg.contains("permission denied to set role"), "{msg}");
        assert!(msg.contains("LANKA_ANALYSIS_DATABASE_URL"), "{msg}");
        assert!(!msg.contains("timed out"), "{msg}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "the refusal must not wait for the acquire timeout: {:?}",
            started.elapsed()
        );

        // an explicit URL that logs in as some other role
        let (_, host_db) = url.split_once('@').expect("credentials in the test URL");
        let other = format!("postgres://{role}:it-{pid}@{host_db}");
        let err = connect_to(Some(&other), &admin)
            .await
            .expect_err("not lanka_analysis");
        let msg = format!("{err:#}");
        assert!(msg.contains(&format!("not {role}")), "{msg}");

        // an empty URL is no URL: the admin (superuser) may SET ROLE
        let pool = connect_to(Some(""), &admin).await.expect("analysis pool");
        let who: String = sqlx::query_scalar("SELECT current_user::text")
            .fetch_one(&pool)
            .await
            .expect("query");
        assert_eq!(who, ANALYSIS_ROLE);
        pool.close().await;
    }

    /// A stored result whose input dataset is withdrawn: 410 with the reason
    /// for the result (also when the client holds its ETag), its outputs and
    /// its bundle; served again once the dataset is restored.
    #[tokio::test(flavor = "multi_thread")]
    async fn stored_analyses_of_a_withdrawn_dataset_are_gone() {
        use sqlx::{Connection, Executor, PgConnection};
        let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
            eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
            return;
        };
        let db = format!("lanka_it_an_withdrawn_{}", std::process::id());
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
        let result = tokio::spawn(run_withdrawn_analysis(format!("{base}/{db}"))).await;
        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop)))
            .await
            .expect("drop");
        if let Err(e) = result {
            std::panic::resume_unwind(e.into_panic());
        }
    }

    async fn run_withdrawn_analysis(url: String) {
        let pool = lanka_core::db::connect(&url, lanka_core::db::PoolRole::Ingest)
            .await
            .expect("pool");
        lanka_core::db::migrate(&pool).await.expect("migrate");
        let id = "an_0101010101010101";
        for sql in [
            "INSERT INTO catalog.datasets (id, title, description, method, limits, publication_class, spec, spec_sha256)
             VALUES ('wd-ds', 'T', 'D', 'M', '{}', 'A', '{}', '\\x00')",
            "INSERT INTO analysis.results (id, fingerprint, method, method_version, request, state, outputs, data_version)
             VALUES ('an_0101010101010101', decode(repeat('01', 32), 'hex'), 'relate', '1', '{}', 'ready',
                     '[{\"id\": \"bivariate\"}]', 'dv1')",
            "INSERT INTO analysis.result_inputs (result_id, dataset_ref, dsv, role)
             VALUES ('an_0101010101010101', 'wd-ds', 'dsv_1', 'x')",
        ] {
            sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&pool).await.expect(sql);
        }
        let store = std::env::temp_dir().join(format!("lanka-an-withdrawn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&store);
        let dir = store.join("analysis").join(id);
        std::fs::create_dir_all(dir.join("outputs")).expect("mkdir");
        std::fs::write(
            dir.join("result.json"),
            br#"{"outputs":[{"id":"bivariate"}],"inputs":[]}"#,
        )
        .expect("result");
        std::fs::write(dir.join("outputs/bivariate.json"), br#"{"points":[]}"#).expect("output");
        let catalog = Arc::new(RwLock::new(Arc::new(Catalog::default())));
        let cat = catalog.clone();
        let engine = Engine::new(
            pool.clone(),
            Arc::new(move || cat.read().expect("lock").clone()),
            Some(store.clone()),
            String::new(),
            "test".into(),
        );
        let state = AppState {
            pool: pool.clone(),
            catalog,
            started: std::time::Instant::now(),
            store_dir: None,
            backups_enabled: true,
            archived_collections: vec![lanka_core::health::DEFAULT_ARCHIVE_COLLECTION.to_owned()],
            app: None,
            grids: Arc::new(RwLock::new(Arc::new(crate::grids::GridSet::default()))),
            analysis: Some(Arc::new(engine)),
        };
        let call = |uri: String, etag: bool| {
            let state = state.clone();
            async move {
                let mut req = axum::http::Request::get(uri);
                if etag {
                    req = req.header(
                        header::IF_NONE_MATCH,
                        format!("\"{id}-c{}\"", lanka_core::envelope::CONTRACT_VERSION),
                    );
                }
                let res = crate::router(state)
                    .oneshot(req.body(Body::empty()).expect("req"))
                    .await
                    .expect("response");
                let status = res.status();
                let bytes = res.into_body().collect().await.expect("body").to_bytes();
                (status, String::from_utf8_lossy(&bytes).into_owned())
            }
        };
        let uris = [
            (format!("/v2/analyses/{id}"), false),
            (format!("/v2/analyses/{id}"), true),
            (format!("/v2/analyses/{id}/outputs/bivariate"), false),
            (format!("/v2/analyses/{id}/bundle"), false),
        ];
        // served while the input is live
        for (u, etag) in &uris {
            let (s, _) = call(u.clone(), *etag).await;
            let want = if *etag {
                StatusCode::NOT_MODIFIED
            } else {
                StatusCode::OK
            };
            assert_eq!(s, want, "{u} etag={etag}");
        }
        sqlx::query(
            "UPDATE catalog.datasets SET withdrawn_at = now(), withdrawn_by = 't', withdrawn_reason = 'Licence revoked'
              WHERE id = 'wd-ds'",
        )
        .execute(&pool)
        .await
        .expect("withdraw");
        // the engine itself (MCP get_analysis reads through it)
        let eng = state.analysis.clone().expect("engine");
        for r in [
            eng.get(id).await.map(|_| ()),
            eng.output(id, "bivariate").await.map(|_| ()),
        ] {
            match r {
                Err(EngineError::Gone(m)) => assert!(m.contains("Licence revoked"), "{m}"),
                Err(e) => panic!("expected Gone, got {e}"),
                Ok(()) => panic!("expected Gone, got a result"),
            }
        }
        for (u, etag) in &uris {
            let (s, body) = call(u.clone(), *etag).await;
            assert_eq!(s, StatusCode::GONE, "{u} etag={etag}: {body}");
            assert!(
                body.contains("Licence revoked") && body.contains("wd-ds"),
                "{u}: {body}"
            );
        }
        sqlx::query(
            "UPDATE catalog.datasets SET withdrawn_at = NULL, withdrawn_by = NULL, withdrawn_reason = NULL
              WHERE id = 'wd-ds'",
        )
        .execute(&pool)
        .await
        .expect("restore");
        for (u, etag) in &uris {
            let want = if *etag {
                StatusCode::NOT_MODIFIED
            } else {
                StatusCode::OK
            };
            assert_eq!(call(u.clone(), *etag).await.0, want, "{u} after restore");
        }
        let _ = std::fs::remove_dir_all(&store);
    }
}
