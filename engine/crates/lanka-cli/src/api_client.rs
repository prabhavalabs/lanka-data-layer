//! The REST client of the user commands (`lanka lookup`, `series`, …
//! `--api <url>`), written against the response contract of ADR 0030:
//!
//! - success: `{data, meta, links}`; collections are paged by following
//!   `links.next` until it is `null` (cursors are never built here);
//! - failure: `application/problem+json` with a stable `code`, printed as
//!   `code: detail` (plus one line per `errors[]` entry);
//! - `429` waits for `Retry-After` (capped) and retries a few times.
//!
//! Everything contract-specific lives in [`parse`], so a change to the
//! contract is a change to this file only. Until the server moves to
//! contract 3, [`parse`] also reads the contract-2 envelope
//! (`{success, message, payload, meta}`) so the CLI works against the
//! deployments of today.

use std::fmt;
use std::time::Duration;

use reqwest::{StatusCode, Url};
use serde_json::{Map, Value};

/// The public deployment (`--api` default when `LANKA_API` is unset).
pub const DEFAULT_API: &str = "https://lanka-data-layer.prabhavalabs.com";

/// Pages followed at most by [`ApiClient::get_all`] (a guard, not a limit
/// any real collection reaches).
const MAX_PAGES: usize = 1000;
/// Retries of a `429` / `503` that carries `Retry-After`.
const MAX_RETRIES: u32 = 3;
/// Longest `Retry-After` honoured, seconds.
const MAX_RETRY_AFTER: u64 = 60;

/// A success document: the resource and its provenance.
#[derive(Debug, Clone, PartialEq)]
pub struct Doc {
    pub data: Value,
    pub meta: Value,
    pub links: Value,
}

impl Doc {
    /// `links.next`, when the document is a page with a successor.
    #[must_use]
    pub fn next(&self) -> Option<&str> {
        self.links.get("next").and_then(Value::as_str)
    }

    /// The document as printed by `--json`.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("data".into(), self.data.clone());
        m.insert("meta".into(), self.meta.clone());
        if !self.links.is_null() {
            m.insert("links".into(), self.links.clone());
        }
        Value::Object(m)
    }
}

/// An RFC 9457 problem (or a transport failure shaped like one).
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    /// HTTP status; 0 for a network failure.
    pub status: u16,
    /// Stable machine code (`not_found`, `invalid_parameter`, …).
    pub code: String,
    pub detail: String,
    /// `errors[]` of a 400: `{parameter, message, valid?, did_you_mean?}`.
    pub errors: Vec<Value>,
    /// `Retry-After` seconds of a 429 / 503.
    pub retry_after: Option<u64>,
}

impl Problem {
    pub fn new(code: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            status: 0,
            code: code.into(),
            detail: detail.into(),
            errors: Vec::new(),
            retry_after: None,
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)?;
        for e in &self.errors {
            let field = e
                .get("parameter")
                .or_else(|| e.get("field"))
                .and_then(Value::as_str)
                .unwrap_or("-");
            let msg = e.get("message").and_then(Value::as_str).unwrap_or("");
            write!(f, "\n  {field}: {msg}")?;
            if let Some(v) = e.get("valid").and_then(Value::as_array)
                && !v.is_empty()
            {
                let v: Vec<String> = v.iter().map(scalar).collect();
                write!(f, " (valid: {})", v.join(", "))?;
            }
            if let Some(d) = e.get("did_you_mean").and_then(Value::as_str) {
                write!(f, " (did you mean {d}?)")?;
            }
        }
        Ok(())
    }
}

impl std::error::Error for Problem {}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The fallback code of an error status without a problem body.
fn code_for_status(status: u16) -> &'static str {
    match status {
        400 => "invalid_parameter",
        404 => "not_found",
        405 => "method_not_allowed",
        406 => "not_acceptable",
        410 => "withdrawn",
        413 => "result_too_large",
        429 => "rate_limited",
        503 => "unavailable",
        504 => "timeout",
        s if s >= 500 => "internal_error",
        _ => "http_error",
    }
}

fn is_code(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

/// Reads one response. `status` is the HTTP status, `body` the raw bytes.
///
/// # Errors
/// The response's problem: every non-2xx status, and a 2xx whose body is not
/// a success document (`invalid_response`).
pub fn parse(status: u16, body: &[u8]) -> Result<Doc, Problem> {
    let json: Option<Value> = serde_json::from_slice(body).ok();
    if (200..300).contains(&status) {
        let Some(Value::Object(mut m)) = json else {
            return Err(Problem {
                status,
                ..Problem::new(
                    "invalid_response",
                    "the server did not return a JSON document",
                )
            });
        };
        if let Some(data) = m.remove("data") {
            return Ok(Doc {
                data,
                meta: m.remove("meta").unwrap_or(Value::Null),
                links: m.remove("links").unwrap_or(Value::Null),
            });
        }
        // Contract 2: `{success, message, payload, meta}`.
        if m.get("success") == Some(&Value::Bool(true)) {
            return Ok(Doc {
                data: m.remove("payload").unwrap_or(Value::Null),
                meta: m.remove("meta").unwrap_or(Value::Null),
                links: Value::Null,
            });
        }
        return Err(Problem {
            status,
            ..Problem::new(
                "invalid_response",
                "the response has no `data` member (not a contract-3 document)",
            )
        });
    }
    let fallback = || {
        let text = String::from_utf8_lossy(body);
        let text = text.trim();
        let detail = if text.is_empty() || text.starts_with('<') {
            StatusCode::from_u16(status)
                .ok()
                .and_then(|s| s.canonical_reason())
                .unwrap_or("request failed")
                .to_owned()
        } else {
            text.chars().take(300).collect()
        };
        Problem {
            status,
            ..Problem::new(code_for_status(status), detail)
        }
    };
    let Some(Value::Object(m)) = json else {
        return Err(fallback());
    };
    let text = |k: &str| m.get(k).and_then(Value::as_str).map(str::to_owned);
    if let Some(code) = text("code") {
        return Err(Problem {
            status,
            detail: text("detail")
                .or_else(|| text("title"))
                .unwrap_or_else(|| fallback().detail),
            errors: m
                .get("errors")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            ..Problem::new(code, "")
        });
    }
    // Contract 2 error: `{success: false, message: "code: detail"}`.
    if let Some(msg) = text("message") {
        let (code, detail) = match msg.split_once(": ") {
            Some((c, d)) if is_code(c) => (c.to_owned(), d.to_owned()),
            _ if is_code(&msg) => (msg.clone(), msg.replace('_', " ")),
            _ => (code_for_status(status).to_owned(), msg.clone()),
        };
        return Err(Problem {
            status,
            ..Problem::new(code, detail)
        });
    }
    Err(fallback())
}

/// Percent-encodes one path segment (RFC 3986 unreserved characters kept).
#[must_use]
pub fn seg(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A client of one deployment.
#[derive(Debug, Clone)]
pub struct ApiClient {
    base: Url,
    http: reqwest::Client,
}

impl ApiClient {
    /// # Errors
    /// When `base` is not an `http(s)` URL or the TLS stack cannot start.
    pub fn new(base: &str) -> anyhow::Result<Self> {
        let base = Url::parse(base.trim())
            .map_err(|e| anyhow::anyhow!("--api {base:?} is not a URL: {e}"))?;
        anyhow::ensure!(
            matches!(base.scheme(), "http" | "https"),
            "--api must be an http(s) URL, got {base}"
        );
        let http = reqwest::Client::builder()
            .tls_backend_rustls()
            .user_agent(concat!("lanka-cli/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(120))
            .build()?;
        Ok(Self { base, http })
    }

    #[must_use]
    pub fn base(&self) -> &Url {
        &self.base
    }

    /// `path` (root-relative, e.g. `/v2/catalog`) with the non-empty
    /// `query` pairs.
    ///
    /// # Errors
    /// When `path` does not resolve against the base.
    pub fn url(&self, path: &str, query: &[(&str, String)]) -> Result<Url, Problem> {
        let mut u = self
            .base
            .join(path)
            .map_err(|e| Problem::new("invalid_parameter", format!("{path}: {e}")))?;
        let pairs: Vec<&(&str, String)> = query.iter().filter(|(_, v)| !v.is_empty()).collect();
        if !pairs.is_empty() {
            let mut q = u.query_pairs_mut();
            for (k, v) in pairs {
                q.append_pair(k, v);
            }
        }
        Ok(u)
    }

    /// One request, with polite retries of `429` / `503` + `Retry-After`.
    ///
    /// # Errors
    /// The response's [`Problem`], or `network_error`.
    pub async fn get_url(&self, url: Url) -> Result<Doc, Problem> {
        let mut attempt = 0;
        loop {
            let res = self
                .http
                .get(url.clone())
                .header("accept", "application/json")
                .send()
                .await
                .map_err(|e| Problem::new("network_error", format!("{url}: {e}")))?;
            let status = res.status().as_u16();
            let retry_after = res
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok());
            let body = res
                .bytes()
                .await
                .map_err(|e| Problem::new("network_error", format!("{url}: {e}")))?;
            match parse(status, &body) {
                Err(mut p) if matches!(status, 429 | 503) => {
                    p.retry_after = retry_after;
                    match retry_after {
                        Some(s) if attempt < MAX_RETRIES && s <= MAX_RETRY_AFTER => {
                            attempt += 1;
                            tokio::time::sleep(Duration::from_secs(s.max(1))).await;
                        }
                        _ => return Err(p),
                    }
                }
                other => return other,
            }
        }
    }

    /// `GET path?query` → one document.
    ///
    /// # Errors
    /// See [`ApiClient::get_url`].
    pub async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Doc, Problem> {
        self.get_url(self.url(path, query)?).await
    }

    /// A collection: follows `links.next` until it is `null` and returns one
    /// document whose `data` is every page's items in order (`meta` and
    /// `links.self` of the first page; `links.next` null).
    ///
    /// # Errors
    /// The first failing page's problem.
    pub async fn get_all(&self, path: &str, query: &[(&str, String)]) -> Result<Doc, Problem> {
        let mut doc = self.get(path, query).await?;
        let mut items = match std::mem::take(&mut doc.data) {
            Value::Array(a) => a,
            other => {
                // Not a collection: nothing to follow.
                doc.data = other;
                return Ok(doc);
            }
        };
        let mut next = doc.next().map(str::to_owned);
        let mut seen = std::collections::HashSet::new();
        let mut pages = 1;
        while let Some(n) = next.take() {
            if !seen.insert(n.clone()) || pages >= MAX_PAGES {
                return Err(Problem::new(
                    "invalid_response",
                    format!("paging does not end (links.next {n})"),
                ));
            }
            let url = self
                .base
                .join(&n)
                .map_err(|e| Problem::new("invalid_response", format!("links.next {n}: {e}")))?;
            let page = self.get_url(url).await?;
            next = page.next().map(str::to_owned);
            match page.data {
                Value::Array(a) => items.extend(a),
                _ => {
                    return Err(Problem::new(
                        "invalid_response",
                        "a later page's data is not an array",
                    ));
                }
            }
            pages += 1;
        }
        doc.data = Value::Array(items);
        if let Value::Object(l) = &mut doc.links {
            l.insert("next".into(), Value::Null);
        }
        Ok(doc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn body(v: &Value) -> Vec<u8> {
        serde_json::to_vec(v).expect("serializes")
    }

    #[test]
    fn success_document() {
        let d = parse(
            200,
            &body(&json!({"data": {"a": 1}, "meta": {"contract_version": 3}, "links": {"self": "/v2/x"}})),
        )
        .expect("ok");
        assert_eq!(d.data["a"], 1);
        assert_eq!(d.meta["contract_version"], 3);
        assert_eq!(d.next(), None);
    }

    #[test]
    fn legacy_envelope_is_read() {
        let d = parse(
            200,
            &body(&json!({"success": true, "message": "ok", "payload": [1, 2], "meta": {}})),
        )
        .expect("ok");
        assert_eq!(d.data, json!([1, 2]));
    }

    #[test]
    fn problem_document() {
        let p = parse(
            400,
            &body(&json!({"type": "…#unknown_parameter", "title": "Unknown query parameter", "status": 400,
                "detail": "This endpoint does not take `foo`.", "code": "unknown_parameter",
                "errors": [{"parameter": "foo", "message": "not a parameter of this endpoint",
                            "valid": ["q", "limit"], "did_you_mean": null}]})),
        )
        .expect_err("problem");
        assert_eq!(p.code, "unknown_parameter");
        assert_eq!(p.status, 400);
        assert_eq!(
            p.to_string(),
            "unknown_parameter: This endpoint does not take `foo`.\n  foo: not a parameter of this endpoint (valid: q, limit)"
        );
    }

    #[test]
    fn legacy_and_bare_errors() {
        let p = parse(
            404,
            &body(&json!({"success": false, "message": "not_found: no dataset \"x\""})),
        )
        .expect_err("problem");
        assert_eq!(p.to_string(), "not_found: no dataset \"x\"");
        let p = parse(502, b"<html>bad gateway</html>").expect_err("problem");
        assert_eq!(p.to_string(), "internal_error: Bad Gateway");
        let p = parse(429, b"").expect_err("problem");
        assert_eq!(p.code, "rate_limited");
    }

    #[test]
    fn success_without_data_is_invalid() {
        let p = parse(200, &body(&json!({"hello": 1}))).expect_err("problem");
        assert_eq!(p.code, "invalid_response");
        let p = parse(200, b"not json").expect_err("problem");
        assert_eq!(p.code, "invalid_response");
    }

    #[test]
    fn segments_are_escaped() {
        assert_eq!(seg("census24.pop_total"), "census24.pop_total");
        assert_eq!(seg("a/b c"), "a%2Fb%20c");
    }

    /// A tiny in-process server returning ADR-0030 documents.
    async fn stub() -> String {
        use axum::extract::Query;
        use axum::http::{StatusCode, header};
        use axum::response::IntoResponse;
        use axum::routing::get;
        use std::collections::HashMap;

        async fn items(Query(q): Query<HashMap<String, String>>) -> impl IntoResponse {
            let (data, next) = match q.get("cursor").map(String::as_str) {
                None => (json!([1, 2]), json!("/v2/items?limit=2&cursor=b")),
                Some("b") => (json!([3, 4]), json!("/v2/items?limit=2&cursor=c")),
                Some(_) => (json!([5]), Value::Null),
            };
            axum::Json(json!({
                "data": data,
                "meta": {"contract_version": 3, "page": {"limit": 2, "returned": 2, "total": 5}},
                "links": {"self": "/v2/items?limit=2", "first": "/v2/items?limit=2", "next": next}
            }))
        }
        async fn one() -> impl IntoResponse {
            axum::Json(
                json!({"data": {"pcode": "LK11"}, "meta": {"contract_version": 3}, "links": {"self": "/v2/one"}}),
            )
        }
        async fn missing() -> impl IntoResponse {
            (
                StatusCode::NOT_FOUND,
                [(header::CONTENT_TYPE, "application/problem+json")],
                serde_json::to_string(&json!({"type": "x#unknown_area", "title": "Unknown area",
                    "status": 404, "detail": "No area LK99.", "code": "unknown_area"}))
                .expect("serializes"),
            )
        }
        let app = axum::Router::new()
            .route("/v2/items", get(items))
            .route("/v2/one", get(one))
            .route("/v2/missing", get(missing));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("binds");
        let addr = l.local_addr().expect("addr");
        tokio::spawn(async move { axum::serve(l, app).await });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn client_against_stub() {
        let base = stub().await;
        let c = ApiClient::new(&base).expect("client");
        let d = c.get("/v2/one", &[]).await.expect("ok");
        assert_eq!(d.data["pcode"], "LK11");

        let all = c
            .get_all("/v2/items", &[("limit", "2".into())])
            .await
            .expect("pages");
        assert_eq!(all.data, json!([1, 2, 3, 4, 5]));
        assert_eq!(all.links["next"], Value::Null);
        assert_eq!(all.meta["page"]["total"], 5);

        let p = c.get("/v2/missing", &[]).await.expect_err("problem");
        assert_eq!(p.status, 404);
        assert_eq!(p.to_string(), "unknown_area: No area LK99.");

        let p = c.get("/v2/nowhere", &[]).await.expect_err("problem");
        assert_eq!(p.code, "not_found");
    }
}
