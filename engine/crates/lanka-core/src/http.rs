//! The axum side of the response contract (ADR 0030), shared by the REST
//! server (`/v2`) and the app plane (`/app/v1`):
//!
//! - [`ApiError`]: every error as an `application/problem+json` document
//!   with `Cache-Control: no-store`.
//! - [`contract_layer`]: the request id (ULID, or a valid incoming
//!   `X-Request-Id`), the request context of [`crate::request`], the
//!   `X-Request-Id` / `X-Contract-Version` / `X-Data-Version` headers on
//!   every response, and a safety net that turns any error response that is
//!   not yet a problem document (framework rejections, 404/405 of the
//!   router, body limits) into one.
//! - [`StrictQuery`]: a query extractor that rejects unknown parameters and
//!   names the parameter of every parse failure.
//! - [`paging_headers`]: `Link: <…>; rel="next"` and `X-Total-Count` for
//!   collections and non-JSON pages; [`EXPOSE_HEADERS`] for CORS.

use std::sync::Arc;

use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;

use crate::envelope::PageMeta;
use crate::error::{Coded, CoreError};
use crate::problem::{Problem, ProblemCode, ProblemItem, closest};
use crate::request::{self, RequestContext};

pub const PROBLEM_JSON: &str = "application/problem+json";
pub const X_REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");
pub const X_CONTRACT_VERSION: HeaderName = HeaderName::from_static("x-contract-version");
pub const X_DATA_VERSION: HeaderName = HeaderName::from_static("x-data-version");
pub const X_TOTAL_COUNT: HeaderName = HeaderName::from_static("x-total-count");

/// Headers every CORS layer exposes (ADR 0030 §7).
pub const EXPOSE_HEADERS: [HeaderName; 7] = [
    X_REQUEST_ID,
    X_CONTRACT_VERSION,
    X_DATA_VERSION,
    X_TOTAL_COUNT,
    header::LINK,
    header::ETAG,
    header::RETRY_AFTER,
];

/// Query parameters every endpoint accepts.
pub const GLOBAL_PARAMS: &[&str] = &["lang"];
pub const LANGS: &[&str] = &["en", "si", "ta"];

const INTERNAL_DETAIL: &str =
    "An unexpected error occurred; quote the request id when reporting it.";

// ───────────────────────────── ApiError ────────────────────────────────────

/// An error answer: a problem document (ADR 0030 §4).
#[derive(Debug)]
pub struct ApiError(Box<Coded>, ErrorExtras);

#[derive(Debug, Default)]
struct ErrorExtras {
    data_version: Option<String>,
    headers: Vec<(HeaderName, HeaderValue)>,
}

impl ApiError {
    /// An error with `code`; its status and title are the code's.
    pub fn code(code: ProblemCode, detail: impl Into<String>) -> Self {
        Self(Box::new(Coded::new(code, detail)), ErrorExtras::default())
    }

    /// From a status and a message (compat with the pre-contract handlers):
    /// a `"<code>: …"` prefix naming a problem code selects that code, else
    /// the status does (`400` → `invalid_parameter`, `404` → `not_found` …).
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        let message = message.into();
        if let Some((code, rest)) = message
            .split_once(": ")
            .and_then(|(c, r)| ProblemCode::parse(c).map(|c| (c, r)))
        {
            return Self::code(code, capitalise(rest));
        }
        let code = ProblemCode::for_status(status.as_u16());
        if code == ProblemCode::InternalError {
            return Self::internal(message);
        }
        Self::code(code, capitalise(&message))
    }

    /// `invalid_parameter` naming the parameter.
    pub fn invalid_param(parameter: &str, message: impl Into<String>) -> Self {
        let message = message.into();
        Self::code(ProblemCode::InvalidParameter, capitalise(&message))
            .with_item(ProblemItem::new(parameter, message))
    }

    /// `missing_parameter` naming the parameter.
    pub fn missing_param(parameter: &str, message: impl Into<String>) -> Self {
        let message = message.into();
        Self::code(ProblemCode::MissingParameter, capitalise(&message))
            .with_item(ProblemItem::new(parameter, message))
    }

    /// `internal_error`: logs `cause` with the request id; the detail is generic.
    pub fn internal(cause: impl std::fmt::Display) -> Self {
        let rid = request::current().map(|c| c.request_id).unwrap_or_default();
        tracing::error!(request_id = %rid, error = %cause, "internal error");
        Self::code(ProblemCode::InternalError, INTERNAL_DETAIL)
    }

    #[must_use]
    pub fn with_version(mut self, dv: Option<String>) -> Self {
        self.1.data_version = dv;
        self
    }

    #[must_use]
    pub fn with_item(mut self, item: ProblemItem) -> Self {
        self.0.errors.push(item);
        self
    }

    #[must_use]
    pub fn with_extension(mut self, key: impl Into<String>, value: serde_json::Value) -> Self {
        self.0.extensions.insert(key.into(), value);
        self
    }

    /// Merges the members of a JSON object as extension members.
    #[must_use]
    pub fn with_extensions(mut self, v: serde_json::Value) -> Self {
        if let serde_json::Value::Object(o) = v {
            self.0.extensions.extend(o);
        }
        self
    }

    #[must_use]
    pub fn with_header(mut self, name: HeaderName, value: HeaderValue) -> Self {
        self.1.headers.push((name, value));
        self
    }

    /// `Retry-After: <seconds>`.
    #[must_use]
    pub fn retry_after(self, secs: u64) -> Self {
        self.with_header(header::RETRY_AFTER, HeaderValue::from(secs))
    }

    #[must_use]
    pub fn problem_code(&self) -> ProblemCode {
        self.0.code
    }

    #[must_use]
    pub fn status(&self) -> StatusCode {
        StatusCode::from_u16(self.0.code.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
    }

    #[must_use]
    pub fn detail(&self) -> &str {
        &self.0.detail
    }

    /// The problem document (in the current request context).
    #[must_use]
    pub fn to_problem(&self) -> Problem {
        let c = &self.0;
        let mut p = Problem::new(c.code, c.detail.clone());
        if self.1.data_version.is_some() {
            p.data_version.clone_from(&self.1.data_version);
        }
        p.errors.clone_from(&c.errors);
        p.extensions.clone_from(&c.extensions);
        p
    }
}

impl From<CoreError> for ApiError {
    fn from(e: CoreError) -> Self {
        Self(Box::new(e.problem_parts()), ErrorExtras::default())
    }
}

impl From<Coded> for ApiError {
    fn from(c: Coded) -> Self {
        Self(Box::new(c), ErrorExtras::default())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut res = problem_response(&self.to_problem());
        for (k, v) in self.1.headers {
            res.headers_mut().insert(k, v);
        }
        res
    }
}

/// A problem document as a response: its status, `application/problem+json`,
/// `Cache-Control: no-store`.
#[must_use]
pub fn problem_response(p: &Problem) -> Response {
    let body = serde_json::to_vec(p).unwrap_or_default();
    let status = StatusCode::from_u16(p.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut res = (status, body).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(PROBLEM_JSON));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

// ───────────────────────────── middleware ──────────────────────────────────

/// What the contract layer reads at the start of every request.
#[derive(Debug, Clone, Default)]
pub struct ContractInfo {
    /// The release being served.
    pub data_version: Option<String>,
    /// The public site origin for problem `type` URIs.
    pub site: String,
}

/// State of [`contract_layer`]: a cheap snapshot of the release and site.
#[derive(Clone)]
pub struct Contract(Arc<dyn Fn() -> ContractInfo + Send + Sync>);

impl Contract {
    pub fn new(f: impl Fn() -> ContractInfo + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }
}

/// Wraps `router` in the contract middleware (outermost layer).
pub fn contract_layer(router: axum::Router, contract: Contract) -> axum::Router {
    router.layer(axum::middleware::from_fn_with_state(
        contract,
        contract_middleware,
    ))
}

/// Paths whose errors keep their own protocol (JSON-RPC for MCP).
fn own_protocol(path: &str) -> bool {
    path == "/mcp" || path.starts_with("/mcp/")
}

async fn contract_middleware(State(c): State<Contract>, mut req: Request, next: Next) -> Response {
    let info = (c.0)();
    let request_id = req
        .headers()
        .get(X_REQUEST_ID)
        .and_then(|v| v.to_str().ok())
        .filter(|v| request::valid_request_id(v))
        .map_or_else(request::new_request_id, str::to_owned);
    let ctx = RequestContext {
        request_id: request_id.clone(),
        instance: req
            .uri()
            .path_and_query()
            .map_or_else(|| req.uri().path().to_owned(), |p| p.as_str().to_owned()),
        data_version: info.data_version.clone(),
        site: info.site,
    };
    req.extensions_mut().insert(ctx.clone());
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let mut res = request::scope(ctx.clone(), next.run(req)).await;
    if convertible(res.status().as_u16()) && !own_protocol(&path) && !is_problem(res.headers()) {
        res = request::scope(ctx, as_problem(res, &method)).await;
    }
    let h = res.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&request_id) {
        h.insert(X_REQUEST_ID, v);
    }
    h.insert(
        X_CONTRACT_VERSION,
        HeaderValue::from(crate::envelope::CONTRACT_VERSION),
    );
    if !h.contains_key(X_DATA_VERSION)
        && let Some(v) = info
            .data_version
            .as_deref()
            .and_then(|v| HeaderValue::from_str(v).ok())
    {
        h.insert(X_DATA_VERSION, v);
    }
    res
}

/// Error statuses that have a problem code. Others (401, 403, 409, 416 of
/// a range request …) are plain HTTP semantics and pass through untouched.
fn convertible(status: u16) -> bool {
    matches!(
        status,
        400 | 404 | 405 | 406 | 408 | 410 | 413 | 415 | 422 | 429 | 500..=599
    )
}

fn is_problem(h: &HeaderMap) -> bool {
    h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with(PROBLEM_JSON))
}

/// Turns an error response that is not a problem document into one,
/// keeping `Allow`, `Retry-After` and the framework's 4xx text as detail.
async fn as_problem(res: Response, method: &Method) -> Response {
    let (parts, body) = res.into_parts();
    let status = parts.status.as_u16();
    let text_body = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_none_or(|v| v.starts_with("text/plain"));
    let text = if text_body {
        axum::body::to_bytes(body, 16 * 1024)
            .await
            .ok()
            .and_then(|b| String::from_utf8(b.to_vec()).ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    } else {
        None
    };
    let has_body = matches!(*method, Method::POST | Method::PUT | Method::PATCH);
    let code = match status {
        400 | 422 if has_body => ProblemCode::InvalidBody,
        s => ProblemCode::for_status(s),
    };
    let detail = match code {
        // (the router fallback answers unknown routes itself)
        ProblemCode::NotFound => text.unwrap_or_else(|| "Not found.".to_owned()),
        ProblemCode::MethodNotAllowed => {
            format!("This route does not accept {method}; see the Allow header.")
        }
        ProblemCode::InternalError => {
            tracing::error!(status, body = ?text, "error response without a problem document");
            INTERNAL_DETAIL.to_owned()
        }
        _ => text.unwrap_or_else(|| code.title().to_owned()),
    };
    let mut out = problem_response(&Problem::new(code, detail));
    for k in [header::ALLOW, header::RETRY_AFTER] {
        if let Some(v) = parts.headers.get(&k) {
            out.headers_mut().insert(k, v.clone());
        }
    }
    out
}

/// Router fallback: 404 `not_found`.
pub async fn not_found_fallback() -> ApiError {
    ApiError::code(
        ProblemCode::NotFound,
        "No such route; see /v2/openapi.json.",
    )
}

// ───────────────────────────── strict query ────────────────────────────────

/// Like `Query<T>`, but an unknown parameter is a 400 `unknown_parameter`
/// listing the valid names (from `T`'s `IntoParams`, plus `lang`), and a
/// parameter that does not parse is `invalid_parameter` /
/// `missing_parameter` naming it.
#[derive(Debug, Clone, Copy, Default)]
pub struct StrictQuery<T>(pub T);

impl<T, S> FromRequestParts<S> for StrictQuery<T>
where
    T: DeserializeOwned + utoipa::IntoParams,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        parse_query::<T>(parts.uri.query().unwrap_or_default()).map(Self)
    }
}

/// The parameter names `T` documents.
#[must_use]
pub fn param_names<T: utoipa::IntoParams>() -> Vec<String> {
    T::into_params(|| Some(utoipa::openapi::path::ParameterIn::Query))
        .into_iter()
        .map(|p| p.name)
        .collect()
}

/// Parses a query string strictly (see [`StrictQuery`]).
pub fn parse_query<T: DeserializeOwned + utoipa::IntoParams>(query: &str) -> Result<T, ApiError> {
    let names = param_names::<T>();
    check_names(query, &names)?;
    let de = serde_urlencoded::Deserializer::new(form_urlencoded::parse(query.as_bytes()));
    serde_path_to_error::deserialize::<_, T>(de).map_err(|e| {
        let inner = e.inner().to_string();
        let path = e.path().to_string();
        if let Some(field) = inner
            .strip_prefix("missing field `")
            .and_then(|r| r.split('`').next())
        {
            return ApiError::missing_param(field, format!("`{field}` is required"));
        }
        let param = if path.is_empty() || path == "." {
            names
                .iter()
                .find(|n| inner.contains(&format!("`{n}`")))
                .cloned()
                .unwrap_or_default()
        } else {
            path
        };
        let given = form_urlencoded::parse(query.as_bytes())
            .find(|(k, _)| *k == param)
            .map(|(_, v)| v.into_owned());
        let msg = match &given {
            Some(v) => format!("`{param}={v}`: {inner}"),
            None => format!("`{param}`: {inner}"),
        };
        ApiError::code(ProblemCode::InvalidParameter, capitalise(&msg))
            .with_item(ProblemItem::new(param, inner))
    })
}

/// Rejects names `T` does not take (and a `lang` outside en|si|ta).
fn check_names(query: &str, names: &[String]) -> Result<(), ApiError> {
    let mut valid: Vec<String> = names.to_vec();
    valid.extend(GLOBAL_PARAMS.iter().map(|s| (*s).to_owned()));
    let mut unknown: Vec<String> = Vec::new();
    for (k, v) in form_urlencoded::parse(query.as_bytes()) {
        if k == "lang" && !names.iter().any(|n| n == "lang") && !LANGS.contains(&v.as_ref()) {
            return Err(ApiError::code(
                ProblemCode::InvalidParameter,
                format!("`lang={v}`: valid values are en, si, ta."),
            )
            .with_item(
                ProblemItem::new("lang", "not a served language")
                    .suggest(&v, LANGS.iter().copied()),
            ));
        }
        if !valid.iter().any(|n| *n == k) && !unknown.iter().any(|u| *u == k) {
            unknown.push(k.into_owned());
        }
    }
    if unknown.is_empty() {
        return Ok(());
    }
    let list = unknown
        .iter()
        .map(|u| format!("`{u}`"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut e = ApiError::code(
        ProblemCode::UnknownParameter,
        format!("This endpoint does not take {list}."),
    );
    for u in unknown {
        let mut item = ProblemItem::new(u.clone(), "not a parameter of this endpoint");
        item.valid.clone_from(&valid);
        item.did_you_mean = closest(&u, &valid);
        e = e.with_item(item);
    }
    Err(e)
}

/// `limit` checked against an endpoint's default and maximum (ADR 0030 §5:
/// above the maximum is an error, never clamped).
pub fn page_limit(limit: Option<i64>, default: u32, max: u32) -> Result<u32, ApiError> {
    match limit {
        None => Ok(default),
        Some(l) if l >= 1 && l <= i64::from(max) => Ok(u32::try_from(l).unwrap_or(max)),
        Some(l) => Err(ApiError::code(
            ProblemCode::InvalidParameter,
            format!("`limit={l}`: must be 1–{max}."),
        )
        .with_item(
            ProblemItem::new("limit", format!("must be between 1 and {max}"))
                .extra("maximum", serde_json::json!(max)),
        )),
    }
}

// ───────────────────────────── paging headers ──────────────────────────────

/// `Link: <next>; rel="next"` and `X-Total-Count` for a page (JSON or not).
/// `self_path` is the request path and query.
pub fn paging_headers(h: &mut HeaderMap, self_path: &str, page: &PageMeta) {
    if let Some(c) = &page.next_cursor {
        let next = crate::cursor::with_cursor(self_path, Some(c));
        if let Ok(v) = HeaderValue::from_str(&format!("<{next}>; rel=\"next\"")) {
            h.append(header::LINK, v);
        }
    }
    if let Some(t) = page.total {
        h.insert(X_TOTAL_COUNT, HeaderValue::from(t));
    }
}

/// `Link: <href>; rel="describedby"` (provenance and licence of non-JSON data).
pub fn described_by(h: &mut HeaderMap, href: &str) {
    if let Ok(v) = HeaderValue::from_str(&format!("<{href}>; rel=\"describedby\"")) {
        h.append(header::LINK, v);
    }
}

/// The request context of a request (inside the contract layer).
#[must_use]
pub fn context(parts_or_req: &axum::http::Extensions) -> Option<RequestContext> {
    parts_or_req.get::<RequestContext>().cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::body::Body;
    use axum::routing::get;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    #[derive(Debug, serde::Deserialize, utoipa::IntoParams)]
    #[allow(dead_code)]
    struct P {
        /// A level.
        level: Option<i16>,
        /// Required.
        q: String,
        limit: Option<i64>,
    }

    async fn handler(StrictQuery(p): StrictQuery<P>) -> String {
        format!("{p:?}")
    }

    fn app() -> Router {
        contract_layer(
            Router::new()
                .route("/x", get(handler))
                .route(
                    "/boom",
                    get(|| async { ApiError::internal("secret cause") }),
                )
                .fallback(not_found_fallback),
            Contract::new(|| ContractInfo {
                data_version: Some("20261204.1".into()),
                site: "https://site.example".into(),
            }),
        )
    }

    async fn call(req: axum::http::Request<Body>) -> (StatusCode, HeaderMap, serde_json::Value) {
        let res = app().oneshot(req).await.expect("response");
        let (s, h) = (res.status(), res.headers().clone());
        let b = res.into_body().collect().await.expect("body").to_bytes();
        (
            s,
            h,
            serde_json::from_slice(&b).unwrap_or(serde_json::Value::Null),
        )
    }

    fn get_req(uri: &str) -> axum::http::Request<Body> {
        axum::http::Request::get(uri)
            .body(Body::empty())
            .expect("req")
    }

    #[tokio::test]
    async fn strict_query_and_problems() {
        let (s, h, v) = call(get_req("/x?q=a&levle=2")).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(h[header::CONTENT_TYPE], PROBLEM_JSON);
        assert_eq!(h[header::CACHE_CONTROL], "no-store");
        assert_eq!(v["code"], "unknown_parameter");
        assert_eq!(
            v["type"],
            "https://site.example/developers/errors#unknown_parameter"
        );
        assert_eq!(v["instance"], "/x?q=a&levle=2");
        assert_eq!(v["data_version"], "20261204.1");
        assert_eq!(v["request_id"], h[X_REQUEST_ID].to_str().expect("ascii"));
        assert_eq!(v["errors"][0]["parameter"], "levle");
        assert_eq!(v["errors"][0]["did_you_mean"], "level");
        assert!(
            v["errors"][0]["valid"]
                .as_array()
                .is_some_and(|a| a.contains(&"lang".into()))
        );

        let (_, _, v) = call(get_req("/x?q=a&level=x")).await;
        assert_eq!(
            (v["code"].as_str(), v["errors"][0]["parameter"].as_str()),
            (Some("invalid_parameter"), Some("level"))
        );
        let (_, _, v) = call(get_req("/x?level=1")).await;
        assert_eq!(
            (v["code"].as_str(), v["errors"][0]["parameter"].as_str()),
            (Some("missing_parameter"), Some("q"))
        );
        let (_, _, v) = call(get_req("/x?q=a&lang=fr")).await;
        assert_eq!(v["code"], "invalid_parameter");
        let (s, _, _) = call(get_req("/x?q=a&lang=si&level=2")).await;
        assert_eq!(s, StatusCode::OK);
    }

    #[tokio::test]
    async fn fallbacks_request_ids_and_masking() {
        let (s, h, v) = call(get_req("/nope")).await;
        assert_eq!(
            (s, v["code"].as_str()),
            (StatusCode::NOT_FOUND, Some("not_found"))
        );
        assert_eq!(h[X_CONTRACT_VERSION], "3");
        assert_eq!(h[X_DATA_VERSION], "20261204.1");
        let req = axum::http::Request::post("/x?q=a")
            .header(X_REQUEST_ID, "client-req.0001")
            .body(Body::empty())
            .expect("req");
        let (s, h, v) = call(req).await;
        assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(v["code"], "method_not_allowed");
        assert!(h.get(header::ALLOW).is_some());
        assert_eq!(h[X_REQUEST_ID], "client-req.0001");
        assert_eq!(v["request_id"], "client-req.0001");
        // an invalid incoming id is replaced
        let req = axum::http::Request::get("/x?q=a")
            .header(X_REQUEST_ID, "bad id")
            .body(Body::empty())
            .expect("req");
        let (_, h, _) = call(req).await;
        assert_eq!(h[X_REQUEST_ID].len(), 26);
        let (s, _, v) = call(get_req("/boom")).await;
        assert_eq!(
            (s, v["code"].as_str()),
            (StatusCode::INTERNAL_SERVER_ERROR, Some("internal_error"))
        );
        assert!(!v.to_string().contains("secret"));
    }

    #[test]
    fn limits_and_paging_headers() {
        assert_eq!(page_limit(None, 50, 200).ok(), Some(50));
        assert_eq!(page_limit(Some(200), 50, 200).ok(), Some(200));
        assert!(page_limit(Some(201), 50, 200).is_err());
        assert!(page_limit(Some(0), 50, 200).is_err());
        let mut h = HeaderMap::new();
        paging_headers(
            &mut h,
            "/v2/x?a=1",
            &PageMeta::new(1, 1, Some(9), Some("c1".into())),
        );
        assert_eq!(h[header::LINK], "</v2/x?a=1&cursor=c1>; rel=\"next\"");
        assert_eq!(h[X_TOTAL_COUNT], "9");
    }

    #[test]
    fn compat_constructor() {
        let e = ApiError::new(StatusCode::NOT_FOUND, "not_found: tileset x");
        assert_eq!(
            (e.problem_code(), e.detail()),
            (ProblemCode::NotFound, "Tileset x")
        );
        let e = ApiError::new(StatusCode::BAD_REQUEST, "level must be an integer");
        assert_eq!(e.problem_code(), ProblemCode::InvalidParameter);
        let e = ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "db exploded");
        assert!(!e.detail().contains("exploded"));
    }
}
