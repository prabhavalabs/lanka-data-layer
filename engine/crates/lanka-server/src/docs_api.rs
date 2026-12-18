//! Gazette search and alerts (13 §1.5, 13 §1.6).
//!
//! | Route | Payload |
//! |---|---|
//! | `GET /v2/gazettes` | ranked documents with snippet segments, places, file links and facets by type, kind, year and language; `type=` picks extraordinary gazettes (default), weekly gazettes, acts and bills |
//! | `GET /v2/gazettes/{doc_id}` | one document (any type): every file with its SHA-256, and the start of its text unless it is title-only; an act and its bill link each other |
//! | `GET /v2/gazettes/meta` | counts of the archive: types, kinds, and how much text of each language is searchable |
//! | `GET /v2/gazettes/feed.atom` | the latest 50 matches as an Atom 1.0 feed (`?format=rss`: RSS 2.0), for alerts without accounts |
//! | `GET /v2/qr.svg` | a QR code of one of our own feed links |
//!
//! Documents of the categories that carry private personal data (land
//! acquisition, land title settlement, designation lists, and most sections
//! of the weekly gazette) are found by title, number, date and place only,
//! never by body text (the published Terms). Designation and freezing-order
//! lists (`RESTRICTED_KINDS`) go further: their files carry `host:
//! "publisher"` and the documents.gov.lk URL, and the feeds link the API's PDF
//! route, which redirects to the publisher, never to a copy of ours.
//! Nothing here stores or logs who asks: a feed is a plain cacheable GET.

use std::fmt::Write as _;

use crate::StrictQuery;
use crate::openapi::{
    BadRequest, InternalError, MethodNotAllowed, NotAcceptable, NotFound, Unavailable,
};
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::Response;
use axum::routing::get;
use chrono::{DateTime, NaiveDate, Utc};
use lanka_core::docs_search::{
    self, Detected, Facets, Gazette, GazetteDetail, GazetteMeta, PlaceExpansion, SearchParams,
    kind_label,
};
use lanka_core::envelope::{Link, PageMeta};
use lanka_core::http::page_limit;
use lanka_core::{CoreError, Envelope, Meta, ProblemCode};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, OpenApi, ToSchema};

use crate::{ApiError, ApiResult, AppState, CACHE_FLOATING, NoParams};

#[derive(OpenApi)]
#[openapi(
    paths(search, gazette_meta, gazette_one, feed, qr),
    components(schemas(Facets, GazetteSearchInfo)),
    tags((name = "gazettes", description = "Search the archived gazettes, follow a search as a feed"))
)]
pub struct GazettesDoc;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/gazettes", get(search))
        .route("/v2/gazettes/meta", get(gazette_meta))
        .route("/v2/gazettes/feed.atom", get(feed))
        .route("/v2/gazettes/{doc_id}", get(gazette_one))
        .route("/v2/qr.svg", get(qr))
}

/// The feeds are fresh within the hour (the archive grows once a day).
const CACHE_FEED: &str = "public, max-age=3600";
const FEED_PATH: &str = "/v2/gazettes/feed.atom";

fn fail(st: &AppState, e: CoreError) -> ApiError {
    ApiError::from(e).with_version(st.catalog().data_version.clone())
}

fn bad_request(st: &AppState, param: &str, msg: impl Into<String>) -> ApiError {
    ApiError::invalid_param(param, msg).with_version(st.catalog().data_version.clone())
}

fn meta(st: &AppState, next: Vec<Link>) -> Meta {
    let mut m = Meta::bare(st.catalog().data_version.clone());
    lanka_core::civic::gazette_meta(&mut m);
    m.next = next;
    m
}

fn scheme(st: &AppState) -> String {
    st.catalog()
        .profile
        .as_deref()
        .map_or_else(|| "admin".to_owned(), |p| p.admin_scheme().to_owned())
}

/// FNV-1a: a stable hash for ids and ETags (never changes between Rust versions).
fn fnv(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// 200 with an ETag that is a hash of the body (the archive changes with the
/// harvest, not with a data release), `Last-Modified` when known, and `304`
/// for a conditional request.
fn respond(
    headers: &HeaderMap,
    content_type: &'static str,
    cache: &'static str,
    body: Vec<u8>,
    modified: Option<DateTime<Utc>>,
) -> ApiResult {
    let etag = format!("\"gz-{:016x}\"", fnv(&body));
    let last_modified = modified.map(|m| m.format("%a, %d %b %Y %H:%M:%S GMT").to_string());
    let by_etag = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(',').any(|t| t.trim() == etag || t.trim() == "*"));
    let fresh = match (by_etag, modified) {
        (Some(hit), _) => hit,
        // If-Modified-Since only counts without If-None-Match (RFC 9110 §13.1.3)
        (None, Some(m)) => headers
            .get(header::IF_MODIFIED_SINCE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| DateTime::parse_from_rfc2822(v).ok())
            .is_some_and(|since| m.timestamp() <= since.timestamp()),
        (None, None) => false,
    };
    let mut res = if fresh {
        let mut r = Response::new(Body::empty());
        *r.status_mut() = StatusCode::NOT_MODIFIED;
        r
    } else {
        let mut r = Response::new(Body::from(crate::with_request_id(body)));
        r.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
        r
    };
    let h = res.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    if let Some(Ok(v)) = last_modified.as_deref().map(HeaderValue::from_str) {
        h.insert(header::LAST_MODIFIED, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    Ok(res)
}

fn json_body<T: serde::Serialize>(
    st: &AppState,
    payload: T,
    next: Vec<Link>,
) -> Result<Vec<u8>, ApiError> {
    crate::stable_envelope(payload, meta(st, next))
}

/// `meta.search` of `/v2/gazettes`: how the query was read and what it
/// covers (additive meta member, ADR 0030 §3).
#[derive(Debug, Serialize, ToSchema)]
pub struct GazetteSearchInfo {
    /// Matches over all pages (also `meta.page.total`); only the first 5,000 can be paged.
    pub total: i64,
    pub total_is_estimate: bool,
    /// Title-only gazettes that were checked by title only for this query (0 without words).
    pub restricted_in_scope: i64,
    pub detected: Detected,
    /// The gazette when `no` names exactly one.
    pub exact: Option<Gazette>,
    /// What `place` expanded to.
    pub place: Option<PlaceExpansion>,
}

/// Search the archived gazettes
///
/// Ranking (`sort=best`) is title hit, excerpt hit, `ts_rank` and a recency
/// term. Gazettes of the private-data kinds (`land_acquisition`,
/// `land_title_settlement`, `designation_lists`) match on title, number, date
/// and place only: `restricted` is true and `snippet` is null. Sinhala and
/// Tamil gazette text is mostly not Unicode yet: see `/v2/gazettes/meta`.
///
/// A cursor-paged collection: `data` is the array of matching gazettes of this
/// page. Two additive meta members describe the whole search:
/// `meta.facets` (`Facets`: counts by type, kind, year and language over every
/// match, not only this page) and `meta.search` (`GazetteSearchInfo`: `total`,
/// `total_is_estimate`, `restricted_in_scope`, `detected`, `exact`, `place`).
/// Paging is in `meta.page` (`total` = every match) and `links.next`; only the
/// first 5,000 results can be paged (`links.next` stops there: narrow the
/// search). 404 `unknown_area` for an unknown p-code in `place`.
#[utoipa::path(get, path = "/v2/gazettes", tag = "gazettes", operation_id = "gazettes", params(SearchParams),
    responses((status = 200, description = "A page of the search; `meta.facets` (`Facets`) and `meta.search` (`GazetteSearchInfo`) describe every match", body = Envelope<Vec<Gazette>>),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn search(
    State(st): State<AppState>,
    StrictQuery(mut p): StrictQuery<SearchParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let limit = page_limit(
        p.limit,
        u32::try_from(docs_search::DEFAULT_LIMIT).unwrap_or(20),
        u32::try_from(docs_search::MAX_LIMIT).unwrap_or(50),
    )?;
    // the opaque cursor carries the offset into the ranked results
    let offset: Option<i64> = crate::decode_cursor(&uri, p.cursor.as_deref())?;
    p.limit = Some(i64::from(limit));
    p.cursor = offset.map(|o| format!("c{o}"));
    let s = docs_search::validate(&p).map_err(|e| fail(&st, e))?;
    let page = docs_search::search(&st.pool, &scheme(&st), &s, false)
        .await
        .map_err(|e| fail(&st, e))?;
    let next = page
        .next_cursor
        .as_deref()
        .and_then(|c| c.strip_prefix('c'))
        .and_then(|n| n.parse::<i64>().ok())
        .map(|n| crate::encode_cursor(&uri, &n));
    let pm = PageMeta::new(
        limit,
        page.items.len(),
        (!page.total_is_estimate)
            .then(|| u64::try_from(page.total).ok())
            .flatten(),
        next,
    );
    let related = page
        .items
        .first()
        .map(|h| vec![Link::new("document", format!("/v2/documents/{}", h.doc_id))])
        .unwrap_or_default();
    let mut m = meta(&st, related);
    let info = GazetteSearchInfo {
        total: page.total,
        total_is_estimate: page.total_is_estimate,
        restricted_in_scope: page.restricted_in_scope,
        detected: page.detected,
        exact: page.exact,
        place: page.place,
    };
    m.extra.insert(
        "facets".to_owned(),
        serde_json::to_value(&page.facets).map_err(ApiError::internal)?,
    );
    m.extra.insert(
        "search".to_owned(),
        serde_json::to_value(&info).map_err(ApiError::internal)?,
    );
    crate::collection::hashed(
        &headers,
        &uri,
        page.items,
        m,
        Some(pm),
        "gz",
        CACHE_FLOATING,
    )
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MetaParams {
    /// Comma list of `extraordinary` (the default), `weekly`, `act`, `bill`, or
    /// `all`: the types the figures are about. `types` in the answer always
    /// lists every type.
    #[serde(rename = "type", alias = "types")]
    #[param(example = "all")]
    pub doc_type: Option<String>,
}

/// What the archive holds
///
/// Gazettes by kind (and which kinds are title only), the newest gazette, and
/// for each language how many PDFs have searchable text. One resource.
#[utoipa::path(get, path = "/v2/gazettes/meta", tag = "gazettes", operation_id = "gazettes_meta", params(MetaParams),
    responses((status = 200, description = "The archive's figures", body = Envelope<GazetteMeta>),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn gazette_meta(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<MetaParams>,
    headers: HeaderMap,
) -> ApiResult {
    let types = docs_search::parse_types(p.doc_type.as_deref(), &[]).map_err(|e| fail(&st, e))?;
    let m = docs_search::meta(&st.pool, &types)
        .await
        .map_err(|e| fail(&st, e))?;
    respond(
        &headers,
        "application/json",
        CACHE_FLOATING,
        json_body(&st, m, Vec::new())?,
        None,
    )
}

/// One gazette
///
/// One document by id (`gze-2412-08`, `gzw-2026-11-27-s1`, `act-2026-28`,
/// `bill-2026-092`) or, for an extraordinary gazette, by number (`2412/08`,
/// `2412-08`; a slash must be sent as `%2F`).
///
/// Every file with its pages, size, SHA-256 and links, and for a gazette that
/// is not title-only the start of its text (about 1,500 characters, plain
/// text) per language. A title-only gazette (`restricted`) has no excerpt and
/// no body text here, as everywhere else (13 §1.5). 404 `not_found` for an
/// unknown document.
#[utoipa::path(get, path = "/v2/gazettes/{doc_id}", tag = "gazettes", operation_id = "gazette",
    params(("doc_id" = String, Path, description = "`gze-2412-08`, `gzw-2026-11-27-s1`, `act-2026-28`, `bill-2026-092`, or `2412/08` / `2412-08`.", example = "gze-2412-08"),
           NoParams),
    responses((status = 200, description = "The document", body = Envelope<GazetteDetail>),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn gazette_one(
    State(st): State<AppState>,
    Path(doc_id): Path<String>,
    StrictQuery(_none): StrictQuery<NoParams>,
    headers: HeaderMap,
) -> ApiResult {
    let found = docs_search::get_gazette(&st.pool, &doc_id)
        .await
        .map_err(|e| fail(&st, e))?;
    let Some(g) = found else {
        return Err(ApiError::code(
            ProblemCode::NotFound,
            "No such document: use an id like gze-2412-08, gzw-2026-11-27-s1, act-2026-28 or bill-2026-092, or a gazette number like 2412/08.",
        )
        .with_version(st.catalog().data_version.clone()));
    };
    respond(
        &headers,
        "application/json",
        CACHE_FEED,
        json_body(&st, g, Vec::new())?,
        None,
    )
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FeedParams {
    /// Words to find, as for `/v2/gazettes`.
    #[param(example = "electricity tariff")]
    pub q: Option<String>,
    /// `extraordinary` (default), `weekly`, `act`, `bill` or `all`.
    #[serde(rename = "type", alias = "types")]
    #[param(example = "extraordinary")]
    pub doc_type: Option<String>,
    /// A gazette number or a part of one, as for `/v2/gazettes`.
    #[serde(alias = "number")]
    #[param(example = "2412")]
    pub no: Option<String>,
    /// Issued on or after this date (YYYY-MM-DD).
    #[param(example = "2024-01-01")]
    pub from: Option<String>,
    /// Issued on or before this date (YYYY-MM-DD).
    #[param(example = "2024-12-31")]
    pub to: Option<String>,
    /// Comma list of kinds, as for `/v2/gazettes`.
    #[param(example = "appointments")]
    pub kind: Option<String>,
    /// A p-code or a place name, as for `/v2/gazettes`.
    #[param(example = "LK21")]
    pub place: Option<String>,
    /// Language of the text to search: `en`, `si` or `ta`.
    #[serde(rename = "in", alias = "lang")]
    #[param(example = "en")]
    pub lang: Option<String>,
    /// `atom` (default) or `rss`; anything else is 406 `not_acceptable`.
    #[param(default = "atom", example = "rss")]
    pub format: Option<String>,
}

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

fn day_start(d: NaiveDate) -> DateTime<Utc> {
    d.and_hms_opt(0, 0, 0).unwrap_or_default().and_utc()
}

fn title_of(h: &Gazette) -> String {
    let name = h
        .title
        .en
        .clone()
        .or_else(|| h.title.si.clone())
        .or_else(|| h.title.ta.clone())
        .unwrap_or_else(|| "(the publisher gave no title)".to_owned());
    match &h.number {
        Some(n) if !h.untitled => format!("{n} \u{b7} {name}"),
        Some(n) => format!("{n} \u{b7} Gazette {n} (the publisher gave no title)"),
        None => name,
    }
}

/// Kind, date and, for gazettes that are not title-only, the snippet.
fn summary_of(h: &Gazette) -> String {
    let mut s = format!("{} \u{b7} issued {}", h.kind_label, h.issued_on);
    if !h.languages.is_empty() {
        let _ = write!(s, " \u{b7} PDF: {}", h.languages.join(", "));
    }
    if !h.restricted
        && let Some(sn) = &h.snippet
        && sn.source == "excerpt"
    {
        let text: String = sn.segments.iter().map(|x| x.t.as_str()).collect();
        let _ = write!(s, " \u{b7} {}", text.trim());
    }
    s
}

struct Links<'a> {
    /// the web site (gazette pages)
    site: &'a str,
    /// this API (PDFs that are not on GitHub yet)
    api: &'a str,
}

impl Links<'_> {
    fn page(&self, h: &Gazette) -> String {
        format!("{}/gazettes?doc={}", self.site, h.doc_id)
    }
    fn pdfs(&self, h: &Gazette) -> Vec<(String, String)> {
        h.files
            .iter()
            .filter(|f| f.status == "ok")
            .map(|f| {
                // the GitHub copy when there is one; otherwise (only on our
                // server, or a restricted list served by its publisher) the
                // API's own address, which redirects
                let api = || format!("{}/v2/documents/{}/{}.pdf", self.api, h.doc_id, f.lang);
                let url = match f.host.as_deref() {
                    Some("github") => f.url.clone().unwrap_or_else(api),
                    _ => api(),
                };
                (f.lang.clone(), url)
            })
            .collect()
    }
}

fn feed_title(p: &FeedParams) -> String {
    let mut t = String::from("Lanka Data Layer gazettes");
    let words = p.q.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let kinds: Vec<String> = p
        .kind
        .iter()
        .flat_map(|k| k.split(','))
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(|k| kind_label(k).to_owned())
        .collect();
    // the document types followed (`type=weekly,act`), named like the site names them
    let kinds: Vec<String> = p
        .doc_type
        .iter()
        .flat_map(|t| t.split(','))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| match t {
            "extraordinary" => "extraordinary gazettes".to_owned(),
            "weekly" => "weekly gazettes".to_owned(),
            "act" => "acts".to_owned(),
            "bill" => "bills".to_owned(),
            other => other.to_owned(),
        })
        .chain(kinds)
        .collect();
    let mut head: Vec<String> = Vec::new();
    if let Some(w) = words {
        head.push(w.to_owned());
    }
    if let Some(x) = p.place.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        head.push(x.to_owned());
    }
    if let Some(x) = p.no.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        head.push(format!("no. {x}"));
    }
    if !head.is_empty() {
        t.push_str(": ");
        t.push_str(&head.join(", "));
    }
    if !kinds.is_empty() {
        let _ = write!(t, " ({})", kinds.join(", "));
    }
    t
}

fn atom(
    items: &[Gazette],
    id: &str,
    title: &str,
    self_href: &str,
    site_href: &str,
    links: &Links<'_>,
) -> (String, Option<DateTime<Utc>>) {
    let updated = items.iter().map(|h| h.updated_at).max();
    let mut x = String::with_capacity(2048 + items.len() * 900);
    x.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
    x.push_str("<feed xmlns=\"http://www.w3.org/2005/Atom\" xml:lang=\"en\">\n");
    let _ = writeln!(x, "  <id>{}</id>", xml(id));
    let _ = writeln!(x, "  <title>{}</title>", xml(title));
    x.push_str("  <subtitle>The latest 50 matches of the archive of gazettes, acts and bills. Official texts of a legislative or administrative nature; Lanka Data Layer.</subtitle>\n");
    let _ = writeln!(
        x,
        "  <updated>{}</updated>",
        rfc3339(updated.unwrap_or(DateTime::UNIX_EPOCH))
    );
    let _ = writeln!(
        x,
        "  <link rel=\"self\" type=\"application/atom+xml\" href=\"{}\"/>",
        xml(self_href)
    );
    let _ = writeln!(
        x,
        "  <link rel=\"alternate\" type=\"text/html\" href=\"{}\"/>",
        xml(site_href)
    );
    x.push_str("  <generator uri=\"https://github.com/prabhavalabs/lanka-data-layer\">Lanka Data Layer</generator>\n");
    x.push_str("  <rights>Official gazette text, public domain (Intellectual Property Act No. 36 of 2003, s. 8). Source: Department of Government Printing.</rights>\n");
    for h in items {
        x.push_str("  <entry>\n");
        let _ = writeln!(
            x,
            "    <id>urn:lanka-data-layer:gazette:{}</id>",
            xml(&h.doc_id)
        );
        let _ = writeln!(x, "    <title>{}</title>", xml(&title_of(h)));
        let _ = writeln!(
            x,
            "    <link rel=\"alternate\" type=\"text/html\" href=\"{}\"/>",
            xml(&links.page(h))
        );
        for (lang, url) in links.pdfs(h) {
            let _ = writeln!(
                x,
                "    <link rel=\"enclosure\" type=\"application/pdf\" hreflang=\"{lang}\" href=\"{}\"/>",
                xml(&url)
            );
        }
        let _ = writeln!(
            x,
            "    <published>{}</published>",
            rfc3339(day_start(h.issued_on))
        );
        let _ = writeln!(
            x,
            "    <updated>{}</updated>",
            rfc3339(h.updated_at.max(day_start(h.issued_on)))
        );
        let _ = writeln!(
            x,
            "    <category term=\"{}\" label=\"{}\"/>",
            xml(&h.kind),
            xml(&h.kind_label)
        );
        let _ = writeln!(
            x,
            "    <summary type=\"text\">{}</summary>",
            xml(&summary_of(h))
        );
        x.push_str("  </entry>\n");
    }
    x.push_str("</feed>\n");
    (x, updated)
}

fn rss(
    items: &[Gazette],
    title: &str,
    self_href: &str,
    site_href: &str,
    links: &Links<'_>,
) -> (String, Option<DateTime<Utc>>) {
    let updated = items.iter().map(|h| h.updated_at).max();
    let http = |d: DateTime<Utc>| d.format("%a, %d %b %Y %H:%M:%S GMT").to_string();
    let mut x = String::with_capacity(2048 + items.len() * 800);
    x.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
    x.push_str("<rss version=\"2.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\">\n<channel>\n");
    let _ = writeln!(x, "  <title>{}</title>", xml(title));
    let _ = writeln!(x, "  <link>{}</link>", xml(site_href));
    x.push_str("  <description>The latest 50 matches of the archive of gazettes, acts and bills (Lanka Data Layer).</description>\n");
    x.push_str("  <language>en</language>\n");
    let _ = writeln!(
        x,
        "  <lastBuildDate>{}</lastBuildDate>",
        http(updated.unwrap_or(DateTime::UNIX_EPOCH))
    );
    let _ = writeln!(
        x,
        "  <atom:link rel=\"self\" type=\"application/rss+xml\" href=\"{}\"/>",
        xml(self_href)
    );
    for h in items {
        x.push_str("  <item>\n");
        let _ = writeln!(x, "    <title>{}</title>", xml(&title_of(h)));
        let _ = writeln!(x, "    <link>{}</link>", xml(&links.page(h)));
        let _ = writeln!(
            x,
            "    <guid isPermaLink=\"false\">urn:lanka-data-layer:gazette:{}</guid>",
            xml(&h.doc_id)
        );
        let _ = writeln!(x, "    <pubDate>{}</pubDate>", http(day_start(h.issued_on)));
        let _ = writeln!(x, "    <category>{}</category>", xml(&h.kind_label));
        let _ = writeln!(x, "    <description>{}</description>", xml(&summary_of(h)));
        // RSS allows one enclosure: the English PDF, else the first
        let pdfs = links.pdfs(h);
        if let Some((lang, url)) = pdfs.iter().find(|(l, _)| l == "en").or(pdfs.first()) {
            let bytes = h
                .files
                .iter()
                .find(|f| &f.lang == lang)
                .and_then(|f| f.bytes)
                .unwrap_or(0);
            let _ = writeln!(
                x,
                "    <enclosure url=\"{}\" length=\"{bytes}\" type=\"application/pdf\"/>",
                xml(url)
            );
        }
        x.push_str("  </item>\n");
    }
    x.push_str("</channel>\n</rss>\n");
    (x, updated)
}

/// The origins this deployment answers on: the site's, and the API's.
fn origins(st: &AppState, headers: &HeaderMap) -> (String, String) {
    let cat = st.catalog();
    let profile_base = cat
        .profile
        .as_deref()
        .map(|pr| pr.spec.site.base_url.as_str());
    let configured = lanka_core::PublicBase::global().origin(profile_base);
    let site = if configured.is_empty() {
        profile_base
            .unwrap_or_default()
            .trim_end_matches('/')
            .to_owned()
    } else {
        configured.clone()
    };
    let api = if configured.is_empty() {
        headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .map_or_else(|| site.clone(), |h| format!("https://{h}"))
    } else {
        configured
    };
    (site, api)
}

/// Gazette feed
///
/// The latest 50 gazettes matching the filters of `/v2/gazettes`, as an Atom
/// 1.0 feed (`?format=rss`: RSS 2.0), newest first. Subscribe in any feed
/// reader: no account, nothing stored about the reader. `ETag`,
/// `Last-Modified` and `Cache-Control` are set; `304` on a conditional
/// request. Title-only kinds are matched by title in feeds too, and their
/// entries carry no snippet. Not paged: a feed is the newest 50.
#[utoipa::path(get, path = "/v2/gazettes/feed.atom", tag = "gazettes", operation_id = "gazettes_feed", params(FeedParams),
    responses((status = 200, description = "Atom 1.0 (`application/atom+xml`) or RSS 2.0 (`application/rss+xml`)",
               content((String = "application/atom+xml"), (String = "application/rss+xml"))),
              (status = 304, description = "Not modified (`If-None-Match` / `If-Modified-Since`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 406, response = NotAcceptable),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn feed(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<FeedParams>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> ApiResult {
    let as_rss = crate::collection::negotiate(
        p.format.as_deref(),
        &headers,
        &[
            ("atom", "application/atom+xml"),
            ("rss", "application/rss+xml"),
        ],
    )
    .map_err(|e| e.with_version(st.catalog().data_version.clone()))?
        == "rss";
    let s = docs_search::validate(&SearchParams {
        q: p.q.clone(),
        no: p.no.clone(),
        from: p.from.clone(),
        to: p.to.clone(),
        kind: p.kind.clone(),
        doc_type: p.doc_type.clone(),
        place: p.place.clone(),
        lang: p.lang.clone(),
        sort: None,
        cursor: None,
        limit: None,
    })
    .map_err(|e| fail(&st, e))?;
    let page = docs_search::search(&st.pool, &scheme(&st), &s, true)
        .await
        .map_err(|e| fail(&st, e))?;

    let (site, api) = origins(&st, &headers);
    let links = Links {
        site: &site,
        api: &api,
    };

    // a feed's id depends on what it follows, never on how it is asked for
    let mut canon = String::new();
    for (k, v) in [
        ("q", &p.q),
        ("no", &p.no),
        ("from", &p.from),
        ("to", &p.to),
        ("in", &p.lang),
        ("kind", &p.kind),
        ("type", &p.doc_type),
        ("place", &p.place),
    ] {
        if let Some(v) = v
            .as_deref()
            .map(|v| v.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|v| !v.is_empty())
        {
            let _ = write!(canon, "{k}={};", v.to_lowercase());
        }
    }
    let id = if canon.is_empty() {
        "urn:lanka-data-layer:gazettes:feed:all".to_owned()
    } else {
        format!(
            "urn:lanka-data-layer:gazettes:feed:{:016x}",
            fnv(canon.as_bytes())
        )
    };
    let self_href = {
        let path = uri.path_and_query().map_or(FEED_PATH, |x| x.as_str());
        format!("{api}{path}")
    };
    let mut qs = String::new();
    for (k, v) in [
        ("q", &p.q),
        ("kind", &p.kind),
        ("type", &p.doc_type),
        ("place", &p.place),
        ("in", &p.lang),
        ("no", &p.no),
    ] {
        if let Some(v) = v.as_deref().filter(|v| !v.trim().is_empty()) {
            qs.push(if qs.is_empty() { '?' } else { '&' });
            let _ = write!(qs, "{k}={}", lanka_core::civic::percent_encode(v.trim()));
        }
    }
    let site_href = format!("{site}/gazettes{qs}");
    let title = feed_title(&p);
    let (body, updated, ct) = if as_rss {
        let (b, u) = rss(&page.items, &title, &self_href, &site_href, &links);
        (b, u, "application/rss+xml; charset=utf-8")
    } else {
        let (b, u) = atom(&page.items, &id, &title, &self_href, &site_href, &links);
        (b, u, "application/atom+xml; charset=utf-8")
    };
    respond(&headers, ct, CACHE_FEED, body.into_bytes(), updated)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct QrParams {
    /// A path and query on this site (one of `path`, `data` is required).
    #[param(example = "/v2/gazettes/feed.atom?q=electricity")]
    pub path: Option<String>,
    /// Or the absolute feed URL on this site's own origin.
    #[param(
        example = "https://lanka-data-layer.prabhavalabs.com/v2/gazettes/feed.atom?q=electricity"
    )]
    pub data: Option<String>,
}

/// Longest feed path (and query) a QR code is drawn for.
const QR_MAX_PATH: usize = 600;

/// The path and query of one of our own feed links, from a `path` or from an
/// absolute `data` URL whose host is one of ours.
fn feed_path(p: &QrParams, hosts: &[String]) -> Option<String> {
    let raw = p.path.as_deref().or(p.data.as_deref())?.trim();
    let path = if raw.starts_with('/') {
        raw
    } else {
        let rest = raw
            .strip_prefix("https://")
            .or_else(|| raw.strip_prefix("http://"))?;
        let (host, path) = rest.split_once('/')?;
        if !hosts.iter().any(|h| h.eq_ignore_ascii_case(host)) {
            return None;
        }
        &raw[raw.len() - path.len() - 1..]
    };
    let ok_path = path == FEED_PATH
        || path
            .strip_prefix(FEED_PATH)
            .is_some_and(|r| r.starts_with('?') || r.starts_with('#'));
    (path.len() <= QR_MAX_PATH
        && ok_path
        && path
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'\\' | b'"' | b'<' | b'>')))
    .then(|| path.to_owned())
}

fn qr_svg(url: &str) -> Option<String> {
    use qrcode::render::svg;
    let code =
        qrcode::QrCode::with_error_correction_level(url.as_bytes(), qrcode::EcLevel::M).ok()?;
    Some(
        code.render::<svg::Color<'_>>()
            .min_dimensions(176, 176)
            .quiet_zone(true)
            .dark_color(svg::Color("#000000"))
            .light_color(svg::Color("#ffffff"))
            .build(),
    )
}

/// QR code of a feed link
///
/// A QR code (SVG) of one of this site's own feed links, so a phone can
/// follow a search that was set up on a computer. Only links to
/// `/v2/gazettes/feed.atom` on this site's origin are drawn (up to 600
/// characters); anything else is 400 `invalid_parameter`, so the endpoint
/// cannot be used to make codes for other addresses.
#[utoipa::path(get, path = "/v2/qr.svg", tag = "gazettes", operation_id = "qr_svg", params(QrParams),
    responses((status = 200, description = "The QR code", content_type = "image/svg+xml", body = String),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError)))]
async fn qr(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<QrParams>,
    headers: HeaderMap,
) -> ApiResult {
    let (site, api) = origins(&st, &headers);
    let host_of = |o: &str| {
        o.strip_prefix("https://")
            .or_else(|| o.strip_prefix("http://"))
            .unwrap_or(o)
            .to_owned()
    };
    let mut hosts = vec![host_of(&site), host_of(&api)];
    if let Some(h) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) {
        hosts.push(h.to_owned());
    }
    hosts.retain(|h| !h.is_empty());
    let Some(path) = feed_path(&p, &hosts) else {
        return Err(bad_request(
            &st,
            if p.data.is_some() && p.path.is_none() {
                "data"
            } else {
                "path"
            },
            "path: expected one of this site's feed links, /v2/gazettes/feed.atom?… (at most 600 characters)",
        ));
    };
    let svg = qr_svg(&format!("{api}{path}"))
        .ok_or_else(|| bad_request(&st, "path", "the link is too long for a QR code"))?;
    respond(
        &headers,
        "image/svg+xml",
        "public, max-age=86400",
        svg.into_bytes(),
        None,
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, RwLock};

    use http_body_util::BodyExt;
    use lanka_core::Catalog;
    use sqlx::{Connection, Executor, PgConnection};
    use tower::ServiceExt;

    use super::*;
    use lanka_core::docs_search::{GazetteFile, GazetteTitle, Segment, Snippet};

    fn state(pool: sqlx::PgPool) -> AppState {
        AppState {
            pool,
            catalog: Arc::new(RwLock::new(Arc::new(Catalog::default()))),
            started: std::time::Instant::now(),
            store_dir: None,
            backups_enabled: true,
            archived_collections: vec![lanka_core::health::DEFAULT_ARCHIVE_COLLECTION.to_owned()],
            app: None,
            grids: Arc::new(RwLock::new(Arc::new(crate::grids::GridSet::default()))),
            analysis: None,
        }
    }

    async fn get(
        app: &Router,
        uri: &str,
        headers: &[(&str, &str)],
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut req = axum::http::Request::get(uri);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let res = app
            .clone()
            .oneshot(req.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        let (status, h) = (res.status(), res.headers().clone());
        let body = res
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec();
        (status, h, body)
    }

    fn json(b: &[u8]) -> serde_json::Value {
        serde_json::from_slice(b).expect("json")
    }

    /// A search page as one object (`items`, `facets` and the members of
    /// `meta.search`), so the assertions read like the search result; any
    /// other response: its `data`.
    fn flat(v: &serde_json::Value) -> serde_json::Value {
        if !v["data"].is_array() {
            return v["data"].clone();
        }
        let mut o = v["meta"]["search"].clone();
        o["items"] = v["data"].clone();
        o["facets"] = v["meta"]["facets"].clone();
        o
    }

    /// Requests that never reach the database: validation.
    #[tokio::test]
    async fn bad_requests_are_refused_before_any_query() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(300))
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .expect("lazy pool");
        let app = crate::router(state(pool));
        for uri in [
            "/v2/gazettes?limit=0",
            "/v2/gazettes?limit=51",
            "/v2/gazettes?from=yesterday",
            "/v2/gazettes?in=fr",
            "/v2/gazettes?kind=secret",
            "/v2/gazettes?sort=random",
            "/v2/gazettes?cursor=nope",
            "/v2/gazettes?no=abc",
            "/v2/gazettes?page=2",
            "/v2/gazettes/feed.atom?from=2025-01-02&to=2025-01-01",
            "/v2/qr.svg",
            "/v2/qr.svg?path=/v2/gazettes",
            "/v2/qr.svg?data=https://evil.example/v2/gazettes/feed.atom",
        ] {
            let (status, _, body) = get(&app, uri, &[]).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
            assert!(json(&body)["code"].is_string(), "{uri}");
        }
        // `page` is gone (ADR 0030 §5); a feed format that is not offered is 406
        let (_, _, body) = get(&app, "/v2/gazettes?page=2", &[]).await;
        assert_eq!(json(&body)["code"], "unknown_parameter");
        let (_, _, body) = get(&app, "/v2/gazettes?cursor=nope", &[]).await;
        assert_eq!(json(&body)["code"], "invalid_cursor");
        let (status, _, body) = get(&app, "/v2/gazettes/feed.atom?format=json", &[]).await;
        assert_eq!(status, StatusCode::NOT_ACCEPTABLE);
        let body = json(&body);
        assert_eq!(body["code"], "not_acceptable");
        assert_eq!(
            body["errors"][0]["valid"],
            serde_json::json!(["atom", "rss"])
        );
    }

    /// The search over a small database (gated like the other database tests).
    #[tokio::test(flavor = "multi_thread")]
    async fn gazette_search_feeds_and_the_privacy_rule() {
        let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
            eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
            return;
        };
        let db = format!("lanka_it_gazettes_{}", std::process::id());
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
        let result = tokio::spawn(run_gazettes(url)).await;
        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop)))
            .await
            .expect("drop");
        if let Err(e) = result {
            std::panic::resume_unwind(e.into_panic());
        }
    }

    type SeedDoc = (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        Option<&'static str>,
        bool,
        &'static [&'static str],
    );

    async fn run_gazettes(url: String) {
        let pool = lanka_core::db::connect(&url, lanka_core::db::PoolRole::Ingest)
            .await
            .expect("pool");
        lanka_core::db::migrate(&pool).await.expect("migrate");
        let q = |s: &'static str| sqlx::query(s);
        q("INSERT INTO geo.units (code, scheme_id, level, name_en) VALUES ('LK', 'admin', 0, 'Sri Lanka')")
            .execute(&pool).await.expect("country");
        for (code, level, en, si, parent) in [
            ("LK3", 1_i16, "Southern Province", "දකුණු පළාත", "LK"),
            ("LK32", 2, "Matara District", "මාතර දිස්ත්‍රික්කය", "LK3"),
            ("LK21", 2, "Kandy District", "මහනුවර දිස්ත්‍රික්කය", "LK"),
        ] {
            q("INSERT INTO geo.units (code, scheme_id, level, name_en, name_si, parent_key, anc_keys)
               SELECT $1, 'admin', $2, $3, $4, p.key, p.anc_keys || p.key FROM geo.units p WHERE p.code = $5")
                .bind(code).bind(level).bind(en).bind(si).bind(parent)
                .execute(&pool).await.expect("unit");
        }
        // (id, number, sub, date, title, kind, body_searchable, place codes)
        let docs: [SeedDoc; 5] = [
            (
                "gze-2412-08",
                "2412",
                "08",
                "2024-12-05",
                "Ministry of Health - Appointment of the Secretary",
                Some("appointments"),
                true,
                &[],
            ),
            (
                "gze-2500-01",
                "2500",
                "01",
                "2026-07-01",
                "Land Acquisition - Mirissa, Weligama D/S Division, Matara District",
                Some("land_acquisition"),
                false,
                &["LK3", "LK32"],
            ),
            (
                "gze-2300-05",
                "2300",
                "05",
                "2023-03-01",
                "Elections Commission - Order for the Kandy District",
                Some("elections"),
                true,
                &["LK21"],
            ),
            (
                "gze-2400-02",
                "2400",
                "02",
                "2024-06-01",
                "Ministry of Defence - Amendment to the Consolidated List",
                Some("designation_lists"),
                false,
                &[],
            ),
            (
                "gze-2510-09",
                "2510",
                "09",
                "2026-10-01",
                "Notice",
                None,
                false,
                &[],
            ),
        ];
        for (id, num, sub, date, title, kind, searchable, codes) in docs {
            let places = serde_json::json!(
                codes
                    .iter()
                    .filter(|c| c.len() > 3)
                    .map(|c| serde_json::json!({"pcode": c, "level": "adm2", "name": "Matara", "name_si": null, "name_ta": null}))
                    .collect::<Vec<_>>()
            );
            q("INSERT INTO docs.documents (doc_id, collection, number, sub_number, issued_on, title, upstream_id, meta_hash,
                                           kind, body_searchable, place_codes, places)
               VALUES ($1, 'lk-gazette-extraordinary', $2, $3, $4::date, jsonb_build_object('en', $5::text, 'si', $5::text, 'ta', $5::text),
                       $1, 'h', $6, $7, $8, $9)")
                .bind(id).bind(num).bind(sub).bind(date).bind(title).bind(kind).bind(searchable)
                .bind(codes.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>())
                .bind(places)
                .execute(&pool).await.expect("document");
            q("INSERT INTO docs.files (doc_id, lang, upstream_path, status, pages, bytes, text_status)
               VALUES ($1, 'en', 'p/x.pdf', 'ok', 2, 1000, 'text')")
                .bind(id).execute(&pool).await.expect("file");
        }
        // excerpts and the index only for what may be searched by body text
        q("UPDATE docs.files SET search_excerpt = 'The Minister of Health appoints the Secretary. Public health services.', excerpt_sha256 = 'x' WHERE doc_id = 'gze-2412-08'")
            .execute(&pool).await.expect("excerpt");
        q("UPDATE docs.files SET search_excerpt = 'Election of the Kandy Municipal Council members.', excerpt_sha256 = 'x' WHERE doc_id = 'gze-2300-05'")
            .execute(&pool).await.expect("excerpt");
        q("INSERT INTO docs.search (doc_id, lang, tsv) VALUES
             ('gze-2412-08', 'en', to_tsvector('simple', 'The Minister of Health appoints the Secretary. Public health services. Budget')),
             ('gze-2300-05', 'en', to_tsvector('simple', 'Election of the Kandy Municipal Council members. Colombo'))")
            .execute(&pool).await.expect("index");
        // a leak that must not matter: the body text of a land notice is in the index
        q("INSERT INTO docs.search (doc_id, lang, tsv) VALUES
             ('gze-2500-01', 'en', to_tsvector('simple', 'Owner Mr Perera of Mirissa Matara'))")
        .execute(&pool)
        .await
        .expect("leak");

        let app = crate::router(state(pool.clone()));
        let search = |uri: &'static str| {
            let app = app.clone();
            async move {
                let (status, h, body) = get(&app, uri, &[]).await;
                assert_eq!(
                    status,
                    StatusCode::OK,
                    "{uri}: {}",
                    String::from_utf8_lossy(&body)
                );
                (h, flat(&json(&body)))
            }
        };
        let ids = |p: &serde_json::Value| -> Vec<String> {
            p["items"]
                .as_array()
                .expect("items")
                .iter()
                .map(|i| i["doc_id"].as_str().expect("id").to_owned())
                .collect()
        };

        // words in the title and the body of an open gazette: a snippet with the hit marked
        let (h, p) = search("/v2/gazettes?q=health").await;
        assert_eq!(ids(&p), ["gze-2412-08"]);
        assert_eq!(p["total"], 1);
        let it = &p["items"][0];
        assert_eq!(it["number"], "2412/08");
        assert_eq!(
            (it["restricted"].clone(), it["kind"].clone()),
            (false.into(), "appointments".into())
        );
        assert_eq!(it["matched_in"], "title");
        assert_eq!(it["snippet"]["source"], "excerpt");
        let segs = it["snippet"]["segments"].as_array().expect("segments");
        assert!(
            segs.iter().any(|s| s["hit"] == true
                && s["t"]
                    .as_str()
                    .is_some_and(|t| t.eq_ignore_ascii_case("health"))),
            "{segs:?}"
        );
        assert_eq!(it["files"][0]["host"], "local");
        assert_eq!(it["files"][0]["href"], "/v2/documents/gze-2412-08/en.pdf");
        assert_eq!(p["facets"]["kind"][0]["id"], "appointments");
        assert!(h.get(header::ETAG).is_some());
        // a word only in the body
        let (_, p) = search("/v2/gazettes?q=budget").await;
        assert_eq!(ids(&p), ["gze-2412-08"]);
        assert_eq!(p["items"][0]["matched_in"], "body");

        // the privacy rule: a name in the body of a land notice finds nothing …
        let (_, p) = search("/v2/gazettes?q=perera").await;
        assert_eq!(p["total"], 0, "{p}");
        // … but its title, its place and its number do, and it has no snippet
        let (_, p) = search("/v2/gazettes?q=land+acquisition+matara").await;
        assert_eq!(ids(&p), ["gze-2500-01"]);
        assert_eq!(p["items"][0]["restricted"], true);
        assert_eq!(p["items"][0]["restricted_reason"], "private_data");
        assert!(p["items"][0]["snippet"].is_null());
        assert_eq!(p["items"][0]["places"][0]["pcode"], "LK32");
        assert!(p["restricted_in_scope"].as_i64().expect("n") >= 3, "{p}");
        let (_, p) = search("/v2/gazettes?q=mirissa").await;
        assert_eq!(ids(&p), ["gze-2500-01"]);
        let (_, p) = search("/v2/gazettes?q=consolidated+list").await;
        assert_eq!(ids(&p), ["gze-2400-02"]);
        // a designation list: every file names the publisher, never a copy of
        // ours, even when one is verified on GitHub (PDPA safeguard); a land
        // notice keeps its GitHub link
        q("UPDATE docs.files SET mirror_verified_at = now(), mirror_sha256 = repeat('a', 64), sha256 = repeat('a', 64),
                  mirror_repo = 'test-org/archive', mirror_tag = 't', mirror_asset = doc_id || '_en.pdf',
                  mirror_asset_id = 1, mirror_url = 'https://github.com/test-org/archive/x/' || doc_id || '.pdf'
            WHERE doc_id IN ('gze-2400-02', 'gze-2500-01')")
        .execute(&pool)
        .await
        .expect("mirrored");
        let publisher = "https://documents.gov.lk/api/content-file-proxy?file=p%2Fx.pdf";
        let (_, p) = search("/v2/gazettes?kind=designation_lists").await;
        assert_eq!(ids(&p), ["gze-2400-02"]);
        for f in p["items"][0]["files"].as_array().expect("files") {
            assert_eq!(
                (&f["host"], &f["url"]),
                (&"publisher".into(), &publisher.into()),
                "{f}"
            );
            assert_eq!(f["href"], "/v2/documents/gze-2400-02/en.pdf");
        }
        assert!(!p.to_string().contains("github.com"), "{p}");
        let (status, _, body) = get(&app, "/v2/gazettes/gze-2400-02", &[]).await;
        assert_eq!(status, StatusCode::OK);
        let d = json(&body);
        assert_eq!(d["data"]["files"][0]["host"], "publisher", "{d}");
        assert_eq!(d["data"]["files"][0]["url"], publisher);
        assert!(!d.to_string().contains("github.com"), "{d}");
        let (_, _, body) = get(&app, "/v2/gazettes/feed.atom?kind=designation_lists", &[]).await;
        let feed = String::from_utf8_lossy(&body);
        assert!(feed.contains("/v2/documents/gze-2400-02/en.pdf"), "{feed}");
        assert!(
            !feed.contains("test-org/archive") && !feed.contains("documents.gov.lk/api"),
            "{feed}"
        );
        let (_, p) = search("/v2/gazettes?kind=land_acquisition").await;
        assert_eq!(p["items"][0]["files"][0]["host"], "github");
        assert_eq!(
            p["items"][0]["files"][0]["url"],
            "https://github.com/test-org/archive/x/gze-2500-01.pdf"
        );
        q(
            "UPDATE docs.files SET mirror_verified_at = NULL, mirror_sha256 = NULL, sha256 = NULL,
                  mirror_repo = NULL, mirror_tag = NULL, mirror_asset = NULL,
                  mirror_asset_id = NULL, mirror_url = NULL
            WHERE doc_id IN ('gze-2400-02', 'gze-2500-01')",
        )
        .execute(&pool)
        .await
        .expect("unmirrored");
        // an unclassified gazette is title-only too
        let (_, p) = search("/v2/gazettes?no=2510/09").await;
        assert_eq!(p["items"][0]["restricted_reason"], "unclassified");
        assert_eq!(p["exact"]["doc_id"], "gze-2510-09");

        // numbers
        let (_, p) = search("/v2/gazettes?q=2412/08").await;
        assert_eq!(ids(&p), ["gze-2412-08"]);
        assert_eq!(p["detected"]["number"], "2412/08");
        assert_eq!(p["exact"]["doc_id"], "gze-2412-08");
        let (_, p) = search("/v2/gazettes?no=2412").await;
        assert_eq!(ids(&p), ["gze-2412-08"]);
        let (_, p) = search("/v2/gazettes?no=241").await;
        assert_eq!(ids(&p), ["gze-2412-08"]);
        assert_eq!(p["items"][0]["matched_in"], "number");

        // places: a p-code reaches the notices of its divisions, a name in any language the same
        for uri in [
            "/v2/gazettes?place=LK32",
            "/v2/gazettes?place=LK3",
            "/v2/gazettes?place=Matara",
            "/v2/gazettes?place=%E0%B6%B8%E0%B7%8F%E0%B6%AD%E0%B6%BB",
        ] {
            let (_, p) = search(uri).await;
            assert_eq!(ids(&p), ["gze-2500-01"], "{uri}");
            assert_eq!(p["items"][0]["matched_in"], "place");
        }
        let (_, p) = search("/v2/gazettes?place=LK21").await;
        assert_eq!(ids(&p), ["gze-2300-05"]);
        assert_eq!(p["place"]["units"][0]["pcode"], "LK21");
        let (_, p) = search("/v2/gazettes?q=LK21").await;
        assert_eq!(ids(&p), ["gze-2300-05"]);
        assert_eq!(p["detected"]["place"], "LK21");
        assert_eq!(
            get(&app, "/v2/gazettes?place=LK99", &[]).await.0,
            StatusCode::NOT_FOUND
        );

        // filters, facets, order, paging
        let (_, p) = search("/v2/gazettes?kind=land_acquisition,designation_lists&sort=old").await;
        assert_eq!(ids(&p), ["gze-2400-02", "gze-2500-01"]);
        let (_, p) = search("/v2/gazettes?from=2024-01-01&to=2024-12-31").await;
        assert_eq!(p["total"], 2);
        assert_eq!(
            p["facets"]["year"][0],
            serde_json::json!({"id": 2024, "count": 2})
        );
        // paging (ADR 0030 §5): follow links.next to the end; the facets
        // and total describe every match on every page
        let mut uri = "/v2/gazettes?sort=old&limit=2".to_owned();
        let mut seen: Vec<String> = Vec::new();
        let mut pages = 0;
        loop {
            let (status, h, body) = get(&app, &uri, &[]).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            let v = json(&body);
            pages += 1;
            assert_eq!(v["meta"]["page"]["limit"], 2);
            assert_eq!(v["meta"]["page"]["total"], 5);
            assert_eq!(v["meta"]["search"]["total"], 5);
            assert!(v["meta"]["facets"]["year"].is_array());
            assert_eq!(h["x-total-count"], "5");
            assert_eq!(v["links"]["first"], "/v2/gazettes?sort=old&limit=2");
            assert_eq!(
                v["meta"]["page"]["returned"].as_u64(),
                v["data"].as_array().map(|a| a.len() as u64)
            );
            seen.extend(ids(&flat(&v)));
            match v["links"]["next"].as_str() {
                Some(next) => {
                    assert!(
                        h[header::LINK]
                            .to_str()
                            .is_ok_and(|l| l.contains("rel=\"next\""))
                    );
                    uri = next.to_owned();
                }
                None => {
                    assert!(v["meta"]["page"]["next_cursor"].is_null());
                    break;
                }
            }
            assert!(pages < 10, "paging does not end");
        }
        assert_eq!(pages, 3);
        assert_eq!(
            seen,
            [
                "gze-2300-05",
                "gze-2400-02",
                "gze-2412-08",
                "gze-2500-01",
                "gze-2510-09"
            ]
        );
        // a cursor is bound to its filters, and `page` is not a parameter
        let (_, _, body) = get(&app, "/v2/gazettes?sort=old&limit=2", &[]).await;
        let next = json(&body)["links"]["next"]
            .as_str()
            .expect("next")
            .replace("sort=old", "sort=new");
        let (status, _, body) = get(&app, &next, &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(json(&body)["code"], "invalid_cursor");
        let (_, _, body) = get(&app, "/v2/gazettes?page=2", &[]).await;
        assert_eq!(json(&body)["code"], "unknown_parameter");
        // no results is an empty page with no next
        let (_, _, body) = get(&app, "/v2/gazettes?in=si", &[]).await;
        let v = json(&body);
        assert_eq!(v["meta"]["page"]["returned"], 0);
        assert!(v["links"]["next"].is_null());
        let (_, p) = search("/v2/gazettes?in=si").await;
        assert_eq!(p["total"], 0);
        let (_, p) = search("/v2/gazettes?q=").await;
        assert_eq!(p["total"], 5);
        assert_eq!(
            get(&app, "/v2/gazettes?q=%21%21", &[]).await.0,
            StatusCode::BAD_REQUEST
        );

        // the meta: kinds, which are title only, and how much text is searchable
        let (_, m) = search("/v2/gazettes/meta").await;
        assert_eq!(
            (
                m["total"].clone(),
                m["restricted_total"].clone(),
                m["files"].clone()
            ),
            (5.into(), 3.into(), 5.into())
        );
        assert_eq!(m["without_files"], 0);
        let kinds = m["kinds"].as_array().expect("kinds");
        assert_eq!(kinds.len(), 7);
        assert!(
            kinds.iter().any(|k| k["id"] == "land_acquisition"
                && k["restricted"] == true
                && k["count"] == 1)
        );
        assert_eq!(
            m["text_coverage"]["en"],
            serde_json::json!({"files": 2, "searchable": 2, "restricted_files": 3})
        );
        assert_eq!(m["text_coverage"]["si"]["files"], 0);
        assert_eq!(m["newest"], "2026-10-01");

        // one gazette: files with the SHA-256, the excerpt of an open gazette
        let sha = "ab".repeat(32);
        q("UPDATE docs.files SET sha256 = $1")
            .bind(&sha)
            .execute(&pool)
            .await
            .expect("sha");
        // a leak that must not matter: a land notice somehow has an excerpt
        q("UPDATE docs.files SET search_excerpt = 'Owner Mr Perera of Mirissa' WHERE doc_id = 'gze-2500-01'")
            .execute(&pool)
            .await
            .expect("land excerpt");
        let (status, h, body) = get(&app, "/v2/gazettes/gze-2412-08", &[]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(h[header::CACHE_CONTROL], "public, max-age=3600");
        assert!(h.contains_key(header::ETAG));
        let g = json(&body)["data"].clone();
        assert_eq!(g["doc_id"], "gze-2412-08");
        assert_eq!(g["number"], "2412/08");
        assert_eq!(g["restricted"], false);
        assert_eq!(g["languages"], serde_json::json!(["en"]));
        assert_eq!(g["files"][0]["sha256"], sha.as_str());
        assert_eq!(g["files"][0]["pages"], 2);
        assert_eq!(g["files"][0]["bytes"], 1000);
        assert_eq!(g["files"][0]["href"], "/v2/documents/gze-2412-08/en.pdf");
        assert_eq!(
            g["files"][0]["excerpt"],
            "The Minister of Health appoints the Secretary. Public health services."
        );
        let (s304, _, _) = get(
            &app,
            "/v2/gazettes/gze-2412-08",
            &[("if-none-match", h[header::ETAG].to_str().expect("etag"))],
        )
        .await;
        assert_eq!(s304, StatusCode::NOT_MODIFIED);
        // the number forms find the same gazette
        for uri in [
            "/v2/gazettes/2412%2F08",
            "/v2/gazettes/2412-08",
            "/v2/gazettes/2412%2F8",
        ] {
            let (status, _, body) = get(&app, uri, &[]).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(json(&body)["data"]["doc_id"], "gze-2412-08", "{uri}");
        }
        // a title-only gazette: files and hash, no excerpt and no body text anywhere
        for id in ["gze-2500-01", "gze-2400-02", "gze-2510-09"] {
            let (status, _, body) = get(&app, &format!("/v2/gazettes/{id}"), &[]).await;
            assert_eq!(status, StatusCode::OK, "{id}");
            let text = String::from_utf8_lossy(&body).into_owned();
            assert!(!text.contains("Perera"), "{id}: {text}");
            let g = json(&body)["data"].clone();
            assert_eq!(g["restricted"], true, "{id}");
            assert_eq!(g["files"][0]["sha256"], sha.as_str(), "{id}");
            assert!(g["files"][0]["excerpt"].is_null(), "{id}");
        }
        let (_, _, body) = get(&app, "/v2/gazettes/gze-2500-01", &[]).await;
        let g = json(&body)["data"].clone();
        assert_eq!(g["restricted_reason"], "private_data");
        assert_eq!(g["place_codes"], serde_json::json!(["LK3", "LK32"]));
        // unknown ids and malformed references: 404 with a hint
        for uri in [
            "/v2/gazettes/gze-9999-99",
            "/v2/gazettes/9999%2F01",
            "/v2/gazettes/nonsense",
        ] {
            let (status, _, body) = get(&app, uri, &[]).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert!(
                String::from_utf8_lossy(&body).contains("gze-2412-08"),
                "{uri}"
            );
        }

        // the feed: Atom, RSS, caching, nothing about the reader
        let host = [("host", "api.example")];
        let (status, h, body) = get(&app, "/v2/gazettes/feed.atom?q=health", &host).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            h[header::CONTENT_TYPE],
            "application/atom+xml; charset=utf-8"
        );
        assert_eq!(h[header::CACHE_CONTROL], "public, max-age=3600");
        let atom = String::from_utf8(body).expect("utf8");
        assert!(
            atom.contains("<entry>") && atom.contains("gze-2412-08"),
            "{atom}"
        );
        assert!(
            atom.contains("https://api.example/v2/documents/gze-2412-08/en.pdf"),
            "{atom}"
        );
        assert!(!atom.contains("gze-2500-01"));
        assert!(h.get(header::SET_COOKIE).is_none());
        let etag = h[header::ETAG].to_str().expect("etag").to_owned();
        let lm = h[header::LAST_MODIFIED].to_str().expect("lm").to_owned();
        let (st304, h304, b304) = get(
            &app,
            "/v2/gazettes/feed.atom?q=health",
            &[("host", "api.example"), ("if-none-match", &etag)],
        )
        .await;
        assert_eq!((st304, b304.len()), (StatusCode::NOT_MODIFIED, 0));
        assert_eq!(h304[header::ETAG].to_str().expect("etag"), etag);
        let (st304, _, _) = get(
            &app,
            "/v2/gazettes/feed.atom?q=health",
            &[("host", "api.example"), ("if-modified-since", &lm)],
        )
        .await;
        assert_eq!(st304, StatusCode::NOT_MODIFIED);
        let (_, h, body) = get(
            &app,
            "/v2/gazettes/feed.atom?kind=land_acquisition&format=rss",
            &host,
        )
        .await;
        assert_eq!(
            h[header::CONTENT_TYPE],
            "application/rss+xml; charset=utf-8"
        );
        let rss = String::from_utf8(body).expect("utf8");
        assert!(
            rss.contains("<rss version=\"2.0\"")
                && rss.contains("gze-2500-01")
                && rss.contains("Land acquisition")
        );
        let (_, _, body) = get(&app, "/v2/gazettes/feed.atom", &host).await;
        assert_eq!(
            String::from_utf8(body)
                .expect("utf8")
                .matches("<entry>")
                .count(),
            5
        );

        // the QR code of a feed link, and only of ours
        let (status, h, body) = get(
            &app,
            "/v2/qr.svg?path=/v2/gazettes/feed.atom%3Fq%3Dhealth",
            &host,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(h[header::CONTENT_TYPE], "image/svg+xml");
        assert!(String::from_utf8_lossy(&body).contains("<svg"));
        assert_eq!(
            get(
                &app,
                "/v2/qr.svg?data=https://evil.example/v2/gazettes/feed.atom",
                &host
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
    }

    fn hit(id: &str, with_url: bool, restricted: bool) -> Gazette {
        Gazette {
            doc_id: id.to_owned(),
            doc_type: "extraordinary".to_owned(),
            number: Some("2412/08".to_owned()),
            issued_on: NaiveDate::from_ymd_opt(2024, 12, 5).expect("date"),
            title: GazetteTitle {
                en: Some("Ministry <of> Health & \"Care\"".to_owned()),
                si: None,
                ta: None,
            },
            untitled: false,
            kind: "regulations".to_owned(),
            kind_label: "Regulations, rules and orders".to_owned(),
            restricted,
            restricted_reason: None,
            withdrawn: false,
            places: Vec::new(),
            languages: vec!["en".to_owned()],
            files: vec![GazetteFile {
                lang: "en".to_owned(),
                status: "ok".to_owned(),
                pages: Some(2),
                bytes: Some(1234),
                host: Some("github".to_owned()),
                url: with_url
                    .then(|| "https://github.com/x/y/releases/download/t/a.pdf".to_owned()),
                text: "text".to_owned(),
                searchable: true,
                href: None,
            }],
            matched_in: None,
            snippet: Some(Snippet {
                lang: "en".to_owned(),
                source: "excerpt".to_owned(),
                page: Some(1),
                segments: vec![
                    Segment {
                        t: "the ".to_owned(),
                        hit: false,
                    },
                    Segment {
                        t: "health".to_owned(),
                        hit: true,
                    },
                ],
            }),
            cited_by: Vec::new(),
            score: 1.0,
            archived_at: DateTime::UNIX_EPOCH,
            updated_at: "2024-12-06T01:02:03Z".parse().expect("ts"),
        }
    }

    #[test]
    fn atom_is_well_formed_and_escaped() {
        let links = Links {
            site: "https://s.example",
            api: "https://a.example",
        };
        let items = vec![
            hit("gze-2412-08", true, false),
            hit("gze-2412-09", false, true),
        ];
        let (x, updated) = atom(
            &items,
            "urn:x",
            "T & \"q\"",
            "https://a.example/v2/gazettes/feed.atom?q=a&b",
            "https://s.example/gazettes",
            &links,
        );
        assert!(x.starts_with("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\""));
        assert!(x.contains("<title>T &amp; &quot;q&quot;</title>"));
        assert!(x.contains("2412/08 \u{b7} Ministry &lt;of&gt; Health &amp; &quot;Care&quot;"));
        assert!(x.contains("href=\"https://github.com/x/y/releases/download/t/a.pdf\""));
        assert!(x.contains("href=\"https://a.example/v2/documents/gze-2412-09/en.pdf\""));
        assert!(x.contains("href=\"https://s.example/gazettes?doc=gze-2412-08\""));
        assert!(x.contains("<id>urn:lanka-data-layer:gazette:gze-2412-08</id>"));
        assert!(x.contains("<published>2024-12-05T00:00:00Z</published>"));
        assert_eq!(updated, Some("2024-12-06T01:02:03Z".parse().expect("ts")));
        assert_eq!(x.matches("<entry>").count(), 2);
        // the snippet is in the summary of an open gazette, never of a title-only one
        assert!(x.contains("the health</summary>"));
        assert_eq!(x.matches("the health").count(), 1);
    }

    #[test]
    fn rss_has_one_enclosure_with_its_size() {
        let links = Links {
            site: "https://s.example",
            api: "https://a.example",
        };
        let (x, _) = rss(
            &[hit("gze-2412-08", true, false)],
            "T",
            "https://a/self",
            "https://s/g",
            &links,
        );
        assert!(x.contains("<rss version=\"2.0\""));
        assert!(x.contains("length=\"1234\" type=\"application/pdf\""));
        assert!(x.contains("<pubDate>Thu, 05 Dec 2024 00:00:00 GMT</pubDate>"));
        assert!(x.contains("isPermaLink=\"false\""));
    }

    #[test]
    fn an_empty_feed_is_still_valid() {
        let links = Links {
            site: "https://s",
            api: "https://a",
        };
        let (x, updated) = atom(&[], "urn:x", "T", "https://a/f", "https://s/g", &links);
        assert!(updated.is_none() && x.contains("<updated>1970-01-01T00:00:00Z</updated>"));
    }

    #[test]
    fn xml_drops_control_characters() {
        assert_eq!(xml("a\u{0}b\u{8}c<d>"), "abc&lt;d&gt;");
    }

    #[test]
    fn feed_titles_name_what_is_followed() {
        let p = |q: &str, kind: &str| FeedParams {
            q: Some(q.to_owned()),
            no: None,
            from: None,
            to: None,
            kind: Some(kind.to_owned()),
            doc_type: None,
            place: None,
            lang: None,
            format: None,
        };
        assert_eq!(
            feed_title(&p("electricity", "regulations")),
            "Lanka Data Layer gazettes: electricity (Regulations, rules and orders)"
        );
        assert_eq!(feed_title(&p("", "")), "Lanka Data Layer gazettes");
    }

    #[test]
    fn qr_codes_are_drawn_only_for_our_own_feed_links() {
        let hosts = vec!["lanka.example".to_owned()];
        let q = |path: Option<&str>, data: Option<&str>| QrParams {
            path: path.map(str::to_owned),
            data: data.map(str::to_owned),
        };
        assert_eq!(
            feed_path(&q(Some("/v2/gazettes/feed.atom?q=health"), None), &hosts).as_deref(),
            Some("/v2/gazettes/feed.atom?q=health")
        );
        assert_eq!(
            feed_path(
                &q(
                    None,
                    Some("https://lanka.example/v2/gazettes/feed.atom?kind=elections")
                ),
                &hosts
            )
            .as_deref(),
            Some("/v2/gazettes/feed.atom?kind=elections")
        );
        assert!(feed_path(&q(Some("/v2/gazettes/feed.atom"), None), &hosts).is_some());
        for bad in [
            q(Some("/v2/gazettes"), None),
            q(Some("/v2/gazettes/feed.atomic"), None),
            q(Some("//evil.example/v2/gazettes/feed.atom"), None),
            q(None, Some("https://evil.example/v2/gazettes/feed.atom?q=a")),
            q(
                None,
                Some("https://lanka.example.evil.example/v2/gazettes/feed.atom"),
            ),
            q(Some("/v2/gazettes/feed.atom?q=a b"), None),
            q(
                Some(&format!("/v2/gazettes/feed.atom?q={}", "a".repeat(600))),
                None,
            ),
            q(None, None),
        ] {
            assert_eq!(feed_path(&bad, &hosts), None, "{bad:?}");
        }
        let svg = qr_svg("https://lanka.example/v2/gazettes/feed.atom?q=health").expect("svg");
        assert!(svg.contains("<svg") && svg.contains("</svg>"));
    }

    /// The weekly gazette, acts and bills in the search (13 §1.6): the type
    /// filter, its default, the privacy rule of the weekly sections, the number
    /// form of an act, and the link between an act and its bill.
    #[tokio::test(flavor = "multi_thread")]
    async fn weekly_gazettes_acts_and_bills_in_the_search() {
        let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
            eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
            return;
        };
        let db = format!("lanka_it_laws_{}", std::process::id());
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
        let result = tokio::spawn(run_laws(url)).await;
        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop)))
            .await
            .expect("drop");
        if let Err(e) = result {
            std::panic::resume_unwind(e.into_panic());
        }
    }

    async fn run_laws(url: String) {
        let pool = lanka_core::db::connect(&url, lanka_core::db::PoolRole::Ingest)
            .await
            .expect("pool");
        lanka_core::db::migrate(&pool).await.expect("migrate");
        let q = |s: &'static str| sqlx::query(s);
        // (doc_id, collection, number, sub, date, title, kind, body_searchable)
        type Seed = (
            &'static str,
            &'static str,
            Option<&'static str>,
            Option<&'static str>,
            &'static str,
            &'static str,
            &'static str,
            bool,
        );
        let docs: [Seed; 7] = [
            (
                "gze-2412-08",
                "lk-gazette-extraordinary",
                Some("2412"),
                Some("08"),
                "2024-12-05",
                "Ministry of Health - Appointment of the Secretary",
                "appointments",
                true,
            ),
            (
                "act-2026-28",
                "lk-acts",
                Some("28"),
                Some("2026"),
                "2026-11-05",
                "Trusts (Amendment)",
                "act",
                true,
            ),
            (
                "bill-2026-092",
                "lk-bills",
                Some("92"),
                Some("2026"),
                "2026-10-01",
                "Trusts (Amendment) - GS",
                "bill",
                true,
            ),
            (
                "bill-2020-005",
                "lk-bills",
                Some("5"),
                Some("2020"),
                "2020-02-01",
                "Trusts (Amendment) - Bill",
                "bill",
                true,
            ),
            (
                "gzw-2026-11-27-s1",
                "lk-gazette-weekly",
                None,
                None,
                "2026-11-27",
                "Weekly Gazette of 27 November 2026 - Part I, Section (I): General",
                "weekly_general",
                true,
            ),
            (
                "gzw-2026-11-27-s5",
                "lk-gazette-weekly",
                None,
                None,
                "2026-11-27",
                "Weekly Gazette of 27 November 2026 - Part II: Legal",
                "weekly_legal",
                false,
            ),
            (
                "gzw-2026-11-27-s2",
                "lk-gazette-weekly",
                None,
                None,
                "2026-11-27",
                "Weekly Gazette of 27 November 2026 - Part I, Section (IIA): Advertising",
                "weekly_advertising",
                false,
            ),
        ];
        for (id, col, num, sub, date, title, kind, open) in docs {
            q("INSERT INTO docs.documents (doc_id, collection, number, sub_number, issued_on, title, upstream_id, meta_hash,
                                           kind, body_searchable, place_codes)
               VALUES ($1, $2, $3, $4, $5::date, jsonb_build_object('en', $6::text, 'si', null, 'ta', null),
                       $1, 'h', $7, $8, '{}')")
                .bind(id).bind(col).bind(num).bind(sub).bind(date).bind(title).bind(kind).bind(open)
                .execute(&pool).await.expect("document");
            q("INSERT INTO docs.files (doc_id, lang, upstream_path, status, pages, bytes, text_status, sha256)
               VALUES ($1, 'en', 'p/x.pdf', 'ok', 2, 1000, 'text', 'abc')")
                .bind(id).execute(&pool).await.expect("file");
        }
        q("UPDATE docs.files SET search_excerpt = 'An Act to amend the Trusts Ordinance. Trustees of a public trust.', excerpt_sha256 = 'x' WHERE doc_id = 'act-2026-28'")
            .execute(&pool).await.expect("excerpt");
        q("UPDATE docs.files SET search_excerpt = 'Appointment of the Chairman of the Public Utilities Commission.', excerpt_sha256 = 'x' WHERE doc_id = 'gzw-2026-11-27-s1'")
            .execute(&pool).await.expect("excerpt");
        q("INSERT INTO docs.search (doc_id, lang, tsv) VALUES
             ('act-2026-28', 'en', to_tsvector('simple', 'An Act to amend the Trusts Ordinance. Trustees of a public trust. Beneficiary')),
             ('gzw-2026-11-27-s1', 'en', to_tsvector('simple', 'Appointment of the Chairman of the Public Utilities Commission. Budget'))")
            .execute(&pool).await.expect("index");
        // the body text of title-only sections must not matter even if it leaked into the index
        q("INSERT INTO docs.search (doc_id, lang, tsv) VALUES
             ('gzw-2026-11-27-s5', 'en', to_tsvector('simple', 'Testamentary action: the estate of Mr Perera of Galle')),
             ('gzw-2026-11-27-s2', 'en', to_tsvector('simple', 'Wanted: a driver. Mrs Silva, Kandy'))")
            .execute(&pool).await.expect("leak");

        let app = crate::router(state(pool.clone()));
        let get_ok = |uri: &'static str| {
            let app = app.clone();
            async move {
                let (status, _, body) = get(&app, uri, &[]).await;
                assert_eq!(
                    status,
                    StatusCode::OK,
                    "{uri}: {}",
                    String::from_utf8_lossy(&body)
                );
                flat(&json(&body))
            }
        };
        let ids = |p: &serde_json::Value| -> Vec<String> {
            let mut v: Vec<String> = p["items"]
                .as_array()
                .expect("items")
                .iter()
                .map(|i| i["doc_id"].as_str().expect("id").to_owned())
                .collect();
            v.sort();
            v
        };

        // the default is unchanged: the extraordinary gazettes only
        let p = get_ok("/v2/gazettes").await;
        assert_eq!(ids(&p), ["gze-2412-08"]);
        assert_eq!(p["items"][0]["type"], "extraordinary");
        assert_eq!(p["facets"]["type"][0]["id"], "extraordinary");
        // one type
        let p = get_ok("/v2/gazettes?type=act").await;
        assert_eq!(ids(&p), ["act-2026-28"]);
        assert_eq!(p["items"][0]["type"], "act");
        assert_eq!(p["items"][0]["number"], "28/2026");
        assert_eq!(p["items"][0]["restricted"], false);
        let p = get_ok("/v2/gazettes?type=bill&sort=old").await;
        assert_eq!(ids(&p), ["bill-2020-005", "bill-2026-092"]);
        // every type, with its facet
        let p = get_ok("/v2/gazettes?type=all").await;
        assert_eq!(p["total"], 7);
        let facet: std::collections::BTreeMap<String, i64> = p["facets"]["type"]
            .as_array()
            .expect("facet")
            .iter()
            .map(|f| {
                (
                    f["id"].as_str().expect("id").to_owned(),
                    f["count"].as_i64().expect("n"),
                )
            })
            .collect();
        assert_eq!(
            facet,
            [("act", 1), ("bill", 2), ("extraordinary", 1), ("weekly", 3)]
                .into_iter()
                .map(|(k, n)| (k.to_owned(), n))
                .collect()
        );
        // kinds name their type when `type` is not given
        let p = get_ok("/v2/gazettes?kind=bill").await;
        assert_eq!(ids(&p), ["bill-2020-005", "bill-2026-092"]);
        // a type that does not exist is a 400
        let (status, _, _) = get(&app, "/v2/gazettes?type=laws", &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // words: in the body of an act; a section that is open by body
        let p = get_ok("/v2/gazettes?type=act&q=beneficiary").await;
        assert_eq!(ids(&p), ["act-2026-28"]);
        assert_eq!(p["items"][0]["matched_in"], "body");
        let p = get_ok("/v2/gazettes?type=weekly&q=budget").await;
        assert_eq!(ids(&p), ["gzw-2026-11-27-s1"]);
        assert_eq!(p["items"][0]["kind"], "weekly_general");
        assert_eq!(p["items"][0]["number"], serde_json::Value::Null);
        assert_eq!(p["items"][0]["restricted"], false);
        // the privacy rule: names in a legal notice or an advertisement find nothing
        for uri in [
            "/v2/gazettes?type=all&q=perera",
            "/v2/gazettes?type=weekly&q=silva",
            "/v2/gazettes?type=weekly&q=driver",
        ] {
            let p = get_ok(uri).await;
            assert_eq!(p["total"], 0, "{uri}: {p}");
        }
        // … but the section is found by its title, and has no snippet
        let p = get_ok("/v2/gazettes?type=weekly&q=legal").await;
        assert_eq!(ids(&p), ["gzw-2026-11-27-s5"]);
        assert_eq!(p["items"][0]["restricted"], true);
        assert_eq!(p["items"][0]["restricted_reason"], "private_data");
        assert!(p["items"][0]["snippet"].is_null());
        assert!(p["restricted_in_scope"].as_i64().expect("n") >= 2, "{p}");
        // dates: the issue of a week
        let p = get_ok("/v2/gazettes?type=weekly&from=2026-11-27&to=2026-11-27").await;
        assert_eq!(p["total"], 3);

        // an act's number is number/year
        let p = get_ok("/v2/gazettes?type=all&no=28/2026").await;
        assert_eq!(ids(&p), ["act-2026-28"]);
        assert_eq!(p["exact"]["doc_id"], "act-2026-28");
        let p = get_ok("/v2/gazettes?type=bill&q=092/2026").await;
        assert_eq!(ids(&p), ["bill-2026-092"]);
        assert_eq!(p["detected"]["number"], "092/2026");

        // one document: any type, by id
        let p = get_ok("/v2/gazettes/act-2026-28").await;
        assert_eq!(
            (p["type"].clone(), p["kind"].clone()),
            ("act".into(), "act".into())
        );
        assert_eq!(p["restricted"], false);
        assert!(
            p["files"][0]["excerpt"]
                .as_str()
                .is_some_and(|e| e.contains("Trusts")),
            "{p}"
        );
        // an act and its bill link each other: the nearest earlier bill of the same title,
        // not the bill of 2020 (more than two years before) and not another title
        let related: Vec<(String, String)> = p["related"]
            .as_array()
            .expect("related")
            .iter()
            .map(|r| {
                (
                    r["rel"].as_str().expect("rel").to_owned(),
                    r["doc_id"].as_str().unwrap_or("").to_owned(),
                )
            })
            .collect();
        assert_eq!(related, [("bill".to_owned(), "bill-2026-092".to_owned())]);
        assert_eq!(p["related"][0]["href"], "/gazettes?doc=bill-2026-092");
        let p = get_ok("/v2/gazettes/bill-2026-092").await;
        assert_eq!(p["type"], "bill");
        assert_eq!(p["related"][0]["rel"], "act");
        assert_eq!(p["related"][0]["doc_id"], "act-2026-28");
        let p = get_ok("/v2/gazettes/bill-2020-005").await;
        assert_eq!(p["related"].as_array().expect("related").len(), 0);
        // a weekly section: its excerpt only when it may be searched by body
        let p = get_ok("/v2/gazettes/gzw-2026-11-27-s1").await;
        assert_eq!(p["type"], "weekly");
        assert!(p["files"][0]["excerpt"].as_str().is_some());
        let p = get_ok("/v2/gazettes/gzw-2026-11-27-s5").await;
        assert_eq!(p["restricted"], true);
        assert!(p["files"][0]["excerpt"].is_null());
        // the extraordinary number forms keep working, and only for extraordinary gazettes
        let p = get_ok("/v2/gazettes/2412%2F08").await;
        assert_eq!(p["doc_id"], "gze-2412-08");
        let (status, _, _) = get(&app, "/v2/gazettes/28%2F2026", &[]).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // the meta: the types asked for, and every type with its count
        let p = get_ok("/v2/gazettes/meta").await;
        assert_eq!(p["types_searched"], serde_json::json!(["extraordinary"]));
        assert_eq!(p["total"], 1);
        assert_eq!(p["types"].as_array().expect("types").len(), 4);
        let p = get_ok("/v2/gazettes/meta?type=weekly").await;
        assert_eq!(p["total"], 3);
        let kinds: Vec<(String, bool)> = p["kinds"]
            .as_array()
            .expect("kinds")
            .iter()
            .map(|k| {
                (
                    k["id"].as_str().expect("id").to_owned(),
                    k["restricted"].as_bool().expect("b"),
                )
            })
            .collect();
        assert!(
            kinds.iter().all(|(k, _)| k.starts_with("weekly_")),
            "{kinds:?}"
        );
        assert!(kinds.contains(&("weekly_legal".to_owned(), true)));
        assert!(kinds.contains(&("weekly_general".to_owned(), false)));

        // a feed follows a type
        let host = [("host", "api.example")];
        let (_, _, body) = get(&app, "/v2/gazettes/feed.atom?type=weekly", &host).await;
        let atom = String::from_utf8(body).expect("utf8");
        assert!(
            atom.contains("gzw-2026-11-27-s1") && !atom.contains("gze-2412-08"),
            "{atom}"
        );
        assert!(atom.contains("weekly gazettes"), "{atom}");
    }
}
