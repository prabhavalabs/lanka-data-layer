//! Contract helpers (ADR 0030) shared by the endpoints outside `lib.rs`:
//! paging of bounded in-memory lists, `format=` / `Accept` negotiation, bare
//! (non-enveloped) bodies with the paging and provenance headers, and
//! envelopes whose ETag is a hash of the body (the civic record and the
//! gazette archive change with their own builds, not with a data release).

use std::hash::{Hash, Hasher};

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Uri, header};
use axum::response::{IntoResponse, Response};
use lanka_core::envelope::PageMeta;
use lanka_core::http::{described_by, paging_headers};
use lanka_core::{Envelope, Meta, ProblemCode, ProblemItem};
use serde::Serialize;

use crate::{ApiError, ApiResult};

pub(crate) const GEOJSON: &str = "application/geo+json";
pub(crate) const CSV: &str = "text/csv; charset=utf-8";

/// One page of a bounded list held in memory: `limit` items after the
/// position of `cursor` (an opaque offset bound to the request's filters).
/// `meta.page.total` is the length of the list.
pub(crate) fn slice<T>(
    uri: &Uri,
    items: Vec<T>,
    cursor: Option<&str>,
    limit: u32,
) -> Result<(Vec<T>, PageMeta), ApiError> {
    let offset = crate::decode_cursor::<u64>(uri, cursor)?.unwrap_or(0);
    let offset = usize::try_from(offset).unwrap_or(usize::MAX);
    let total = items.len();
    let page: Vec<T> = items
        .into_iter()
        .skip(offset)
        .take(usize::try_from(limit).unwrap_or(usize::MAX))
        .collect();
    let end = offset.saturating_add(page.len());
    let next = (end < total).then(|| crate::encode_cursor(uri, &(end as u64)));
    let pm = PageMeta::new(limit, page.len(), Some(total as u64), next);
    Ok((page, pm))
}

/// The representation a request asks for: `format=` when given (one of the
/// names of `offered`, else 406 `not_acceptable` listing them), otherwise
/// the first of `offered` whose media type the `Accept` header names, else
/// the first (the default). `offered` is `(name, media type)`.
pub(crate) fn negotiate(
    format: Option<&str>,
    headers: &HeaderMap,
    offered: &[(&'static str, &'static str)],
) -> Result<&'static str, ApiError> {
    let names = || offered.iter().map(|(n, _)| *n);
    if let Some(f) = format.map(str::trim).filter(|f| !f.is_empty()) {
        return offered
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(f))
            .map(|(n, _)| *n)
            .ok_or_else(|| {
                let list = names().collect::<Vec<_>>().join(", ");
                ApiError::code(
                    ProblemCode::NotAcceptable,
                    format!("`format={f}` is not offered here; this endpoint serves {list}."),
                )
                .with_item(
                    ProblemItem::new("format", "not offered by this endpoint").suggest(f, names()),
                )
            });
    }
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    Ok(offered
        .iter()
        .skip(1)
        .find(|(_, mt)| {
            let essence = mt.split(';').next().unwrap_or(mt);
            accept
                .split(',')
                .any(|a| a.split(';').next().is_some_and(|x| x.trim() == essence))
        })
        .or(offered.first())
        .map_or("json", |(n, _)| *n))
}

/// A page of a collection whose `data` is any value (a GeoJSON
/// FeatureCollection, a list): `meta.page`, `links.first` / `links.next`,
/// the paging headers, and ETag / Cache-Control from the request and the
/// dataset versions of `meta`.
pub(crate) fn page_of<T: Serialize>(
    headers: &HeaderMap,
    uri: &Uri,
    data: T,
    meta: Meta,
    page: PageMeta,
) -> ApiResult {
    let etag = crate::etag_of(uri, &meta);
    if let Some(r) = crate::not_modified(headers, &etag, crate::CACHE_FLOATING) {
        return Ok(r);
    }
    let pq = crate::path_and_query(uri);
    let mut res =
        axum::Json(Envelope::page(data, meta, page.clone()).with_self(&pq)).into_response();
    paging_headers(res.headers_mut(), &pq, &page);
    crate::with_cache(res, &etag, crate::CACHE_FLOATING)
}

/// A non-JSON (or bare GeoJSON) body (ADR 0030 §7): its content type, the
/// paging headers of `page`, `Link: <described_by>; rel="describedby"`, and
/// ETag / Cache-Control from the request and the dataset versions of `meta`.
pub(crate) fn bare(
    headers: &HeaderMap,
    uri: &Uri,
    body: Vec<u8>,
    content_type: &'static str,
    meta: &Meta,
    page: Option<&PageMeta>,
    described: Option<&str>,
) -> ApiResult {
    let etag = crate::etag_of(uri, meta);
    if let Some(r) = crate::not_modified(headers, &etag, crate::CACHE_FLOATING) {
        return Ok(r);
    }
    let mut res = body.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Some(p) = page {
        paging_headers(h, &crate::path_and_query(uri), p);
    }
    if let Some(d) = described {
        described_by(h, d);
    }
    crate::with_cache(res, &etag, crate::CACHE_FLOATING)
}

/// An envelope (with `meta.page` when `page` is given) whose ETag is
/// `"<prefix>-<hash of the body>"`, with `Cache-Control: cache`, `304` for a
/// matching `If-None-Match`, and the paging headers of a collection.
pub(crate) fn hashed<T: Serialize>(
    headers: &HeaderMap,
    uri: &Uri,
    payload: T,
    meta: Meta,
    page: Option<PageMeta>,
    prefix: &str,
    cache: &'static str,
) -> ApiResult {
    let pq = crate::path_and_query(uri);
    let mut env = match &page {
        Some(p) => Envelope::page(payload, meta, p.clone()),
        None => Envelope::ok(payload, meta),
    }
    .with_self(&pq);
    let body = lanka_core::envelope::to_vec_stable(&mut env).map_err(ApiError::internal)?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    body.hash(&mut hasher);
    let etag = format!("\"{prefix}-{:016x}\"", hasher.finish());
    if let Some(r) = crate::not_modified(headers, &etag, cache) {
        return Ok(r);
    }
    let mut res = Response::new(Body::from(crate::with_request_id(body)));
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    if let Some(p) = &page {
        paging_headers(h, &pq, p);
    }
    crate::with_cache(res, &etag, cache)
}

/// A comma-separated list: trimmed, empty entries dropped.
pub(crate) fn list(s: Option<&str>) -> Vec<String> {
    s.unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// One CSV field (RFC 4180 quoting).
pub(crate) fn csv_field(out: &mut String, v: &str) {
    if v.contains([',', '"', '\n', '\r']) {
        out.push('"');
        out.push_str(&v.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(v);
    }
}

/// A CSV row of fields.
pub(crate) fn csv_row<'a>(out: &mut String, fields: impl IntoIterator<Item = &'a str>) {
    for (i, f) in fields.into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        csv_field(out, f);
    }
    out.push_str("\r\n");
}

/// A JSON value as CSV text: strings raw, `null` empty, arrays joined with
/// `;`, objects as JSON.
pub(crate) fn csv_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(a) => a.iter().map(csv_text).collect::<Vec<_>>().join(";"),
        other => other.to_string(),
    }
}

/// Rounds a float to 6 decimals (ADR 0030 §3: no float noise).
#[must_use]
pub(crate) fn r6(v: f64) -> f64 {
    lanka_core::envelope::round_value(v, lanka_core::envelope::DEFAULT_DECIMALS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiation() {
        let offered = [
            ("json", "application/json"),
            ("geojson", GEOJSON),
            ("csv", CSV),
        ];
        let h = HeaderMap::new();
        assert_eq!(negotiate(None, &h, &offered).ok(), Some("json"));
        assert_eq!(negotiate(Some("CSV"), &h, &offered).ok(), Some("csv"));
        let e = negotiate(Some("kml"), &h, &offered).expect_err("406");
        assert_eq!(e.problem_code(), ProblemCode::NotAcceptable);
        let mut h = HeaderMap::new();
        h.insert(
            header::ACCEPT,
            HeaderValue::from_static("application/geo+json"),
        );
        assert_eq!(negotiate(None, &h, &offered).ok(), Some("geojson"));
        h.insert(header::ACCEPT, HeaderValue::from_static("text/html, */*"));
        assert_eq!(negotiate(None, &h, &offered).ok(), Some("json"));
    }

    #[test]
    fn csv_quoting() {
        let mut s = String::new();
        csv_row(&mut s, ["a", "b,c", "say \"hi\"", ""]);
        assert_eq!(s, "a,\"b,c\",\"say \"\"hi\"\"\",\r\n");
        assert_eq!(csv_text(&serde_json::json!(["X", "Y"])), "X;Y");
        assert_eq!(r6(0.1 + 0.2).to_string(), "0.3");
    }

    #[test]
    fn slices_follow_the_cursor() {
        let uri: Uri = "/v2/x?a=1&limit=2".parse().expect("uri");
        let (p, m) = slice(&uri, vec![1, 2, 3, 4, 5], None, 2).expect("page");
        assert_eq!((p, m.total), (vec![1, 2], Some(5)));
        let next = m.next_cursor.expect("next");
        let (p, m) = slice(&uri, vec![1, 2, 3, 4, 5], Some(&next), 2).expect("page");
        assert_eq!(p, vec![3, 4]);
        let (p, m) = slice(&uri, vec![1, 2, 3, 4, 5], m.next_cursor.as_deref(), 2).expect("page");
        assert_eq!((p, m.next_cursor), (vec![5], None));
        let other: Uri = "/v2/x?a=2".parse().expect("uri");
        assert!(slice(&other, vec![1], Some(&next), 2).is_err());
    }
}

/// A small geography for database tests (gated on `LANKA_TEST_DATABASE_URL`):
/// a fresh migrated database with six admin units and their polygons around
/// Colombo, and a released `features` dataset of seven points, plus the
/// catalogue that serves them.
#[cfg(test)]
pub(crate) mod fixture {
    use std::collections::HashMap;
    use std::sync::{Arc, RwLock};

    use axum::Router;
    use axum::body::Body;
    use axum::http::{HeaderMap, StatusCode};
    use http_body_util::BodyExt;
    use lanka_core::Catalog;
    use lanka_core::catalog::{CurrentVersion, DatasetInfo};
    use sqlx::{Connection, Executor, PgConnection, PgPool};
    use tower::ServiceExt;

    use crate::AppState;
    use crate::grids::GridSet;

    pub(crate) const FEATURES: &str = "test-pois";
    pub(crate) const SET: &str = "test-set";

    /// Runs `f` on a fresh migrated database named after `name`; `false`
    /// (skipped) without `LANKA_TEST_DATABASE_URL`.
    pub(crate) async fn with_db<F, Fut>(name: &str, f: F) -> bool
    where
        F: FnOnce(PgPool) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send,
    {
        let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
            eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
            return false;
        };
        let db = format!("lanka_it_{name}_{}", std::process::id());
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
        let url = format!("{base}/{db}");
        let result = tokio::spawn(async move {
            let pool = lanka_core::db::connect(&url, lanka_core::db::PoolRole::Ingest)
                .await
                .expect("pool");
            lanka_core::db::migrate(&pool).await.expect("migrate");
            f(pool).await;
        })
        .await;
        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop)))
            .await
            .expect("drop");
        if let Err(e) = result {
            std::panic::resume_unwind(e.into_panic());
        }
        true
    }

    /// Seeds the units, polygons and features; returns the catalogue.
    pub(crate) async fn seed(pool: &PgPool) -> Catalog {
        let q = |s: &'static str| sqlx::query(s);
        q("INSERT INTO geo.boundary_sets (id, title, scheme_id, is_reference) VALUES ('test-set', 'Fixture', 'admin', true)")
            .execute(pool).await.expect("set");
        q("INSERT INTO geo.units (code, scheme_id, level, name_en, name_si) VALUES ('LK', 'admin', 0, 'Sri Lanka', 'ශ්‍රී ලංකාව')")
            .execute(pool).await.expect("country");
        // (code, level, name, parent, west, south): 0.02° squares, children inside parents
        for (code, level, en, parent, w, s, d) in [
            ("LK1", 1_i16, "Western", "LK", 79.80, 6.80, 0.20),
            ("LK2", 1, "Central", "LK", 80.50, 7.20, 0.20),
            ("LK11", 2, "Colombo", "LK1", 79.84, 6.91, 0.04),
            ("LK12", 2, "Gampaha", "LK1", 79.90, 7.00, 0.04),
            ("LK21", 2, "Kandy", "LK2", 80.60, 7.25, 0.04),
        ] {
            q("INSERT INTO geo.units (code, scheme_id, level, name_en, parent_key, anc_keys)
               SELECT $1, 'admin', $2, $3, p.key, p.anc_keys || p.key FROM geo.units p WHERE p.code = $4")
                .bind(code).bind(level).bind(en).bind(parent)
                .execute(pool).await.expect("unit");
            q("INSERT INTO geo.unit_geoms (unit_key, boundary_set, geom, geom_simplified, area_km2, centroid, bbox, geom_sha256)
               SELECT u.key, 'test-set', ST_Multi(ST_MakeEnvelope($2, $3, $2 + $4, $3 + $4, 4326)),
                      ST_Multi(ST_MakeEnvelope($2, $3, $2 + $4, $3 + $4, 4326)),
                      $4 * $4 * 12321.0 / 3.0, ST_SetSRID(ST_MakePoint($2 + $4 / 2, $3 + $4 / 2), 4326),
                      ST_MakeEnvelope($2, $3, $2 + $4, $3 + $4, 4326)::box2d, sha256($1::bytea)
               FROM geo.units u WHERE u.code = $1")
                .bind(code).bind(w).bind(s).bind(d)
                .execute(pool).await.expect("geom");
        }
        q("INSERT INTO catalog.datasets (id, title, description, method, limits, publication_class, spec, spec_sha256, kind)
           VALUES ('test-pois', 'Test points', 'Fixture', 'fixture', '{}', 'A', '{}', '\\x00', 'features')")
            .execute(pool).await.expect("dataset");
        let key: i32 =
            sqlx::query_scalar("SELECT key FROM catalog.datasets WHERE id = 'test-pois'")
                .fetch_one(pool)
                .await
                .expect("key");
        // seven points in Colombo (LK11), one in Kandy (LK21)
        q("INSERT INTO geo.features (feature_id, dataset_key, feature_key, kind, name_en, unit_key, unit_match,
                                     geom, rep, cell_id, attrs, content_sha256, vfrom)
           SELECT f.n, $1, f.k, f.kind, f.name, u.key, 0,
                  ST_SetSRID(ST_MakePoint(f.lon, f.lat), 4326), ST_SetSRID(ST_MakePoint(f.lon, f.lat), 4326),
                  0, f.attrs::jsonb, sha256(f.k::bytea), 1
           FROM (VALUES (1, 'node/1', 'hospital', 'General Hospital', 'LK11', 79.861, 6.921, '{\"beds\": 3000}'),
                        (2, 'node/2', 'school', 'Royal College', 'LK11', 79.862, 6.922, '{}'),
                        (3, 'node/3', 'school', 'Ananda, College', 'LK11', 79.863, 6.923, '{\"note\": \"a \\\"quoted\\\" note\"}'),
                        (4, 'node/4', 'clinic', 'Clinic A', 'LK11', 79.864, 6.924, '{}'),
                        (5, 'node/5', 'clinic', 'Clinic B', 'LK11', 79.865, 6.925, '{}'),
                        (6, 'way/6', 'school', 'Kandy School', 'LK21', 80.62, 7.27, '{}'),
                        (7, 'node/7', 'hospital', 'Base Hospital', 'LK11', 79.8701234567, 6.93, '{}'))
                f(n, k, kind, name, unit, lon, lat, attrs)
           JOIN geo.units u ON u.code = f.unit")
            .bind(key)
            .execute(pool).await.expect("features");
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../registry");
        let profile = lanka_core::Profile::discover(&root)
            .and_then(lanka_core::Profile::load)
            .expect("profile");
        let mut datasets = HashMap::new();
        datasets.insert(
            FEATURES.to_owned(),
            DatasetInfo {
                id: FEATURES.to_owned(),
                key,
                kind: "features".to_owned(),
                title: "Test points".to_owned(),
                description: String::new(),
                method: String::new(),
                limits: Vec::new(),
                publication_class: "A".to_owned(),
                time_from: None,
                time_to: None,
                source_ids: Vec::new(),
                indicator_ids: Vec::new(),
                current: Some(CurrentVersion {
                    version_id: 1,
                    seq: 1,
                    dsv: "dsv_test".to_owned(),
                    vintage: None,
                    row_count: 7,
                    published_at: None,
                }),
            },
        );
        Catalog {
            data_version: Some("20261205.1".to_owned()),
            datasets,
            profile: Some(Arc::new(profile)),
            reference_set: Some(SET.to_owned()),
            ..Catalog::default()
        }
    }

    pub(crate) fn state(pool: PgPool, cat: Catalog, grids: GridSet) -> AppState {
        AppState {
            pool,
            catalog: Arc::new(RwLock::new(Arc::new(cat))),
            started: std::time::Instant::now(),
            store_dir: None,
            backups_enabled: true,
            archived_collections: vec![lanka_core::health::DEFAULT_ARCHIVE_COLLECTION.to_owned()],
            app: None,
            grids: Arc::new(RwLock::new(Arc::new(grids))),
            analysis: None,
        }
    }

    /// GET `uri`: status, headers and the body (JSON or text).
    pub(crate) async fn get(app: &Router, uri: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
        let res = app
            .clone()
            .oneshot(
                axum::http::Request::get(uri)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        let (s, h) = (res.status(), res.headers().clone());
        let b = res.into_body().collect().await.expect("body").to_bytes();
        (s, h, b.to_vec())
    }

    pub(crate) fn json(b: &[u8]) -> serde_json::Value {
        serde_json::from_slice(b).unwrap_or(serde_json::Value::Null)
    }

    /// Follows `links.next` from `uri` to the last page: every page's `data`.
    pub(crate) async fn follow(app: &Router, uri: &str) -> Vec<serde_json::Value> {
        let mut uri = uri.to_owned();
        let mut pages = Vec::new();
        loop {
            let (s, h, b) = get(app, &uri).await;
            let v = json(&b);
            assert_eq!(s, StatusCode::OK, "{uri}: {v}");
            assert!(v["meta"]["page"].is_object(), "{uri}: no meta.page");
            assert!(v["links"]["first"].is_string(), "{uri}: no links.first");
            match v["links"]["next"].as_str() {
                Some(next) => {
                    let link = h["link"].to_str().expect("link");
                    assert_eq!(link, format!("<{next}>; rel=\"next\""));
                    uri = next.to_owned();
                }
                None => {
                    assert!(v["links"].get("next").is_some(), "links.next is present");
                    assert!(v["meta"]["page"]["next_cursor"].is_null());
                    pages.push(v["data"].clone());
                    break;
                }
            }
            pages.push(v["data"].clone());
            assert!(pages.len() < 50, "paging does not end");
        }
        pages
    }
}
