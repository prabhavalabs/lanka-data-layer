//! The civic record (13 §2.1): ministries and the institutions in their
//! charge over time, and the archived gazettes they come from.
//!
//! | Route | Payload |
//! |---|---|
//! | `GET /v2/civic/instruments` | every instrument (baselines and amendments, with `status`), newest first |
//! | `GET /v2/civic/instruments/{doc_id}/changes` | what an amending gazette changes, change by change, and whether each applied |
//! | `GET /v2/civic/structure?at=` | the ministries in force on a date (default today), with functions, institutions, laws |
//! | `GET /v2/civic/diff?from=&to=` | institutions that moved, were added or removed between two dates |
//! | `GET /v2/civic/entities?q=&limit=` | institutions by name |
//! | `GET /v2/civic/entities/{key}` | one institution and the ministries it sat under |
//! | `GET /v2/civic/presidents` | the presidents since 1978, with term, evidence and portrait (13 §2.3) |
//! | `GET /v2/civic/offices?at=` | everyone in office on a date: the Cabinet slot by slot with its holder and state, state and deputy ministers (13 §2.4) |
//! | `GET /v2/civic/offices/counts?from=&to=` | how many people hold each kind of ministerial office, as a step series |
//! | `GET /v2/civic/tenures?office=\|person=\|family=` | the tenures of an office, a person, or a ministry over its renames |
//! | `GET /v2/civic/portfolio-families` | the ministries that are one over time |
//! | `GET /v2/civic/lineage?from=&to=` | one column per full list of ministries and the ribbons between consecutive lists |
//! | `GET /v2/civic/eras?from=&to=` | the spine: intervals of constant president, prime minister and structure |
//! | `GET /v2/civic/persons/{key}` | one person: portrait and every tenure |
//! | `GET /v2/civic/persons/{key}/portrait/{96\|256}.webp` | the portrait, `Link: <Commons page or parliament.lk member page>; rel="via"`; 404 = show initials (also while official photos are withdrawn) |
//! | `GET /v2/documents/{doc_id}` | an archived gazette: files, pages, hashes, the publisher's URL |
//! | `GET /v2/documents/{doc_id}/{lang}.pdf` | the archived PDF from the store, or a 302 to its stable GitHub URL once pruned (13 §1.4) |
//!
//! Civic routes serve `validated` and `approved` instruments only, except
//! the instrument list. Every response cites the gazette collection and its
//! licence in `meta`; the ETag is a hash of the payload, because the
//! structure changes with `lanka civic build`, not with a data release.

use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::NaiveDate;
use futures::stream;
use lanka_core::civic::{
    self, AmendmentChanges, Diff, Document, EntityDetail, EntityRow, InstrumentRow, Lineage,
    Structure,
};
use lanka_core::civic_ministers::{
    self, CountPoint, Family, OfficesAt, TenureQuery, TenuresResponse,
};
use lanka_core::civic_offices::{self, EraRow, PersonDetail, Portrait, PresidentRow};
use lanka_core::envelope::Link;
use lanka_core::{CoreError, Envelope, Meta};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;
use utoipa::{IntoParams, OpenApi};

use crate::{ApiError, ApiResult, AppState, CACHE_FLOATING, ErrorBody};

#[derive(OpenApi)]
#[openapi(
    paths(instruments, amendment_changes, structure, diff, lineage, entities, entity, presidents, eras, person, portrait, offices, offices_counts, tenures, portfolio_families, document, document_pdf),
    tags(
        (name = "civic", description = "Ministries and the institutions in their charge, over time (Article 44 gazettes)"),
        (name = "documents", description = "The archived gazettes: record, files, PDF"),
    )
)]
pub struct CivicDoc;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/civic/instruments", get(instruments))
        .route(
            "/v2/civic/instruments/{doc_id}/changes",
            get(amendment_changes),
        )
        .route("/v2/civic/structure", get(structure))
        .route("/v2/civic/diff", get(diff))
        .route("/v2/civic/lineage", get(lineage))
        .route("/v2/civic/entities", get(entities))
        .route("/v2/civic/entities/{key}", get(entity))
        .route("/v2/civic/presidents", get(presidents))
        .route("/v2/civic/eras", get(eras))
        .route("/v2/civic/offices", get(offices))
        .route("/v2/civic/offices/counts", get(offices_counts))
        .route("/v2/civic/tenures", get(tenures))
        .route("/v2/civic/portfolio-families", get(portfolio_families))
        .route("/v2/civic/persons/{key}", get(person))
        .route("/v2/civic/persons/{key}/portrait/{file}", get(portrait))
        .route("/v2/documents/{doc_id}", get(document))
        .route("/v2/documents/{doc_id}/{file}", get(document_pdf))
}

fn fail(st: &AppState, e: CoreError) -> ApiError {
    ApiError::from(e).with_version(st.catalog().data_version.clone())
}

/// A 404 for a date before the first parsed schedule, with the first date in
/// `payload.problem.earliest`.
async fn fail_dated(st: &AppState, e: CoreError) -> ApiError {
    let CoreError::NotFound(msg) = &e else {
        return fail(st, e);
    };
    let earliest = civic::earliest(&st.pool).await.ok().flatten();
    ApiError {
        problem: Some(serde_json::json!({
            "code": "not_in_coverage",
            "earliest": earliest.map(|d| d.to_string()),
        })),
        ..ApiError::new(StatusCode::NOT_FOUND, format!("not_found: {msg}"))
            .with_version(st.catalog().data_version.clone())
    }
}

fn bad(st: &AppState, msg: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, msg).with_version(st.catalog().data_version.clone())
}

fn meta(st: &AppState, next: Vec<Link>) -> Meta {
    let mut m = Meta::bare(st.catalog().data_version.clone());
    civic::gazette_meta(&mut m);
    m.next = next;
    m
}

fn parse_date(st: &AppState, name: &str, v: &str) -> Result<NaiveDate, ApiError> {
    NaiveDate::parse_from_str(v.trim(), "%Y-%m-%d").map_err(|_| {
        bad(
            st,
            format!("{name}: expected a date as YYYY-MM-DD, got {v:?}"),
        )
    })
}

fn today() -> NaiveDate {
    chrono::Utc::now().date_naive()
}

/// An OK envelope whose ETag is a hash of the payload (the data changes with
/// `lanka civic build`, which no release id tracks).
fn respond_payload<T: Serialize>(headers: &HeaderMap, payload: T, meta: Meta) -> ApiResult {
    let body = serde_json::to_vec(&Envelope::ok(payload, meta))
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal error"))?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    body.hash(&mut h);
    let etag = format!("\"civic-{:016x}\"", h.finish());
    if let Some(r) = crate::not_modified(headers, &etag, CACHE_FLOATING) {
        return Ok(r);
    }
    let mut res = Response::new(Body::from(body));
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    crate::with_cache(res, &etag, CACHE_FLOATING)
}

/// Every instrument, newest first, with its status.
#[utoipa::path(get, path = "/v2/civic/instruments", tag = "civic",
    responses((status = 200, body = Envelope<Vec<InstrumentRow>>), (status = 500, body = ErrorBody)))]
async fn instruments(State(st): State<AppState>, headers: HeaderMap) -> ApiResult {
    let rows = civic::instruments(&st.pool)
        .await
        .map_err(|e| fail(&st, e))?;
    let next = rows
        .iter()
        .find(|r| r.kind == "baseline" && matches!(r.status.as_str(), "validated" | "approved"))
        .map(|r| {
            vec![Link::new(
                "structure",
                format!("/v2/civic/structure?at={}", r.effective_from),
            )]
        })
        .unwrap_or_default();
    respond_payload(&headers, rows, meta(&st, next))
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct StructureParams {
    /// `YYYY-MM-DD`; default today.
    pub at: Option<String>,
}

/// The ministries in force on a date: functions, institutions and laws, with the amendments since.
#[utoipa::path(get, path = "/v2/civic/structure", tag = "civic", params(StructureParams),
    responses((status = 200, body = Envelope<Structure>), (status = 400, body = ErrorBody),
              (status = 404, body = ErrorBody)))]
async fn structure(
    State(st): State<AppState>,
    Query(p): Query<StructureParams>,
    headers: HeaderMap,
) -> ApiResult {
    let at = match p.at.as_deref().filter(|s| !s.is_empty()) {
        Some(v) => parse_date(&st, "at", v)?,
        None => today(),
    };
    let s = match civic::structure_with_holders(&st.pool, at).await {
        Ok(s) => s,
        Err(e) => return Err(fail_dated(&st, e).await),
    };
    let next = vec![Link::new(
        "document",
        format!("/v2/documents/{}", s.instrument.doc_id),
    )];
    let mut m = meta(&st, next);
    let holders: Vec<&civic_ministers::Holder> = s
        .portfolios
        .iter()
        .filter_map(|p| p.holders.as_ref())
        .flat_map(|h| {
            h.holder
                .iter()
                .chain(h.other_holders.iter())
                .chain(h.deputies.iter())
                .chain(h.state_ministers.iter())
                .chain(h.non_cabinet_ministers.iter())
        })
        .collect();
    let portraits = civic_ministers::portraits_of(holders.iter().copied());
    civic_offices::offices_meta(&mut m, false, &portraits);
    respond_payload(&headers, s, m)
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct DiffParams {
    /// `YYYY-MM-DD`
    pub from: Option<String>,
    /// `YYYY-MM-DD`; default today.
    pub to: Option<String>,
}

/// What changed between the schedules in force on two dates.
#[utoipa::path(get, path = "/v2/civic/diff", tag = "civic", params(DiffParams),
    responses((status = 200, body = Envelope<Diff>), (status = 400, body = ErrorBody),
              (status = 404, body = ErrorBody)))]
async fn diff(
    State(st): State<AppState>,
    Query(p): Query<DiffParams>,
    headers: HeaderMap,
) -> ApiResult {
    let Some(from) = p.from.as_deref().filter(|s| !s.is_empty()) else {
        return Err(bad(
            &st,
            "from is required: /v2/civic/diff?from=YYYY-MM-DD&to=YYYY-MM-DD",
        ));
    };
    let from = parse_date(&st, "from", from)?;
    let to = match p.to.as_deref().filter(|s| !s.is_empty()) {
        Some(v) => parse_date(&st, "to", v)?,
        None => today(),
    };
    let d = match civic::diff(&st.pool, from, to).await {
        Ok(d) => d,
        Err(e) => return Err(fail_dated(&st, e).await),
    };
    let next = vec![
        Link::new("from", format!("/v2/civic/structure?at={from}")),
        Link::new("to", format!("/v2/civic/structure?at={to}")),
    ];
    respond_payload(&headers, d, meta(&st, next))
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct LineageParams {
    /// `YYYY-MM-DD`: columns (and interim lists) effective on or after this date.
    pub from: Option<String>,
    /// `YYYY-MM-DD`: columns (and interim lists) effective on or before this date.
    pub to: Option<String>,
}

/// The lineage computed last, with the signal of the record it was computed
/// from (see `civic::lineage_signal`); one per process.
static LINEAGE_CACHE: std::sync::Mutex<Option<(String, std::sync::Arc<Lineage>)>> =
    std::sync::Mutex::new(None);

async fn cached_lineage(st: &AppState) -> Result<std::sync::Arc<Lineage>, ApiError> {
    let signal = civic::lineage_signal(&st.pool)
        .await
        .map_err(|e| fail(st, e))?;
    if let Some((s, l)) = LINEAGE_CACHE.lock().ok().and_then(|g| g.clone())
        && s == signal
    {
        return Ok(l);
    }
    let l = std::sync::Arc::new(civic::lineage(&st.pool).await.map_err(|e| fail(st, e))?);
    if let Ok(mut g) = LINEAGE_CACHE.lock() {
        *g = Some((signal, l.clone()));
    }
    Ok(l)
}

/// How the ministries of the full lists (baseline gazettes) flow from one
/// list to the next: one column per list, oldest first, and a link for every
/// ministry pair between consecutive columns. `relation` uses the words of
/// `/v2/civic/diff`: `same` (same ministry key), `renamed` (a new name,
/// institutions overlap by at least half), `successor` (took most of the old
/// ministry's institutions: a split or a merge) and `moved` (institutions that
/// changed ministry between ministries that are not such a pair). `institutions`
/// on a link counts the institutions carried along it; added and removed
/// institutions have no ribbon. `from` and `to` keep the columns effective in
/// that range; links are between the columns kept. A full list the next one
/// replaces within 30 days is not a column: the columns around it are linked
/// directly, and `interim` lists it (`doc_id`, `effective_from`, `number`,
/// `head_of_state_key`, `days_in_force`, `portfolios` as a count). `from` and
/// `to` filter `interim` by `effective_from` too.
#[utoipa::path(get, path = "/v2/civic/lineage", tag = "civic", params(LineageParams),
    responses((status = 200, body = Envelope<Lineage>), (status = 400, body = ErrorBody)))]
async fn lineage(
    State(st): State<AppState>,
    Query(p): Query<LineageParams>,
    headers: HeaderMap,
) -> ApiResult {
    let date = |name: &str, v: &Option<String>| -> Result<Option<NaiveDate>, ApiError> {
        v.as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| parse_date(&st, name, s))
            .transpose()
    };
    let (from, to) = (date("from", &p.from)?, date("to", &p.to)?);
    if let (Some(f), Some(t)) = (from, to)
        && f > t
    {
        return Err(bad(&st, "from must not be after to"));
    }
    let full = cached_lineage(&st).await?;
    let mut l = (*full).clone();
    if from.is_some() || to.is_some() {
        l.columns.retain(|c| {
            from.is_none_or(|f| c.effective_from >= f) && to.is_none_or(|t| c.effective_from <= t)
        });
        l.interim.retain(|c| {
            from.is_none_or(|f| c.effective_from >= f) && to.is_none_or(|t| c.effective_from <= t)
        });
        let docs: Vec<&str> = l.columns.iter().map(|c| c.doc_id.as_str()).collect();
        l.links.retain(|k| {
            docs.iter()
                .position(|d| *d == k.from_doc)
                .zip(docs.iter().position(|d| *d == k.to_doc))
                .is_some_and(|(a, b)| b == a + 1)
        });
    }
    let next = l
        .columns
        .last()
        .map(|c| {
            Link::new(
                "latest",
                format!("/v2/civic/structure?at={}", c.effective_from),
            )
        })
        .into_iter()
        .collect();
    respond_payload(&headers, l, meta(&st, next))
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct EntitiesParams {
    /// Case-insensitive substring of the name, an alias or the key.
    pub q: Option<String>,
    /// 1–500 (default 50).
    pub limit: Option<i64>,
}

/// Institutions by name, those in a ministry now first.
#[utoipa::path(get, path = "/v2/civic/entities", tag = "civic", params(EntitiesParams),
    responses((status = 200, body = Envelope<Vec<EntityRow>>), (status = 400, body = ErrorBody)))]
async fn entities(
    State(st): State<AppState>,
    Query(p): Query<EntitiesParams>,
    headers: HeaderMap,
) -> ApiResult {
    let rows = civic::entities(&st.pool, p.q.as_deref(), p.limit)
        .await
        .map_err(|e| fail(&st, e))?;
    let next = rows
        .first()
        .map(|r| {
            vec![Link::new(
                "entity",
                format!("/v2/civic/entities/{}", r.entity_key),
            )]
        })
        .unwrap_or_default();
    respond_payload(&headers, rows, meta(&st, next))
}

/// What an amending gazette changes, change by change: the clause as
/// printed, the change read from it, and whether it applied.
#[utoipa::path(get, path = "/v2/civic/instruments/{doc_id}/changes", tag = "civic",
    params(("doc_id" = String, Path, description = "an amendment's document id, e.g. gze-2458-65")),
    responses((status = 200, body = Envelope<AmendmentChanges>), (status = 404, body = ErrorBody)))]
async fn amendment_changes(
    State(st): State<AppState>,
    Path(doc_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult {
    let c = civic::amendment_changes(&st.pool, &doc_id)
        .await
        .map_err(|e| fail(&st, e))?;
    let next = vec![Link::new("document", format!("/v2/documents/{doc_id}"))];
    respond_payload(&headers, c, meta(&st, next))
}

/// One institution and the ministries it sat under, oldest first.
#[utoipa::path(get, path = "/v2/civic/entities/{key}", tag = "civic",
    params(("key" = String, Path, description = "entity key, e.g. department-of-meteorology")),
    responses((status = 200, body = Envelope<EntityDetail>), (status = 404, body = ErrorBody)))]
async fn entity(
    State(st): State<AppState>,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> ApiResult {
    let e = civic::entity(&st.pool, &key)
        .await
        .map_err(|e| fail(&st, e))?;
    let next = e
        .history
        .iter()
        .filter_map(|h| h.doc_id.as_deref())
        .next_back()
        .map(|d| vec![Link::new("document", format!("/v2/documents/{d}"))])
        .unwrap_or_default();
    respond_payload(&headers, e, meta(&st, next))
}

/// The presidents since 1978, oldest first: term, how it began and ended, the
/// gazette that prints it (or `verified: false` for the hand-reviewed seed),
/// and a portrait with its artist and licence (or `null`: show the initials).
#[utoipa::path(get, path = "/v2/civic/presidents", tag = "civic",
    responses((status = 200, body = Envelope<Vec<PresidentRow>>), (status = 500, body = ErrorBody)))]
async fn presidents(State(st): State<AppState>, headers: HeaderMap) -> ApiResult {
    let rows = civic_offices::presidents(&st.pool)
        .await
        .map_err(|e| fail(&st, e))?;
    let mut m = meta(&st, vec![Link::new("eras", "/v2/civic/eras")]);
    let portraits: Vec<&Portrait> = rows.iter().filter_map(|r| r.portrait.as_ref()).collect();
    civic_offices::offices_meta(&mut m, rows.iter().any(|r| !r.verified), &portraits);
    respond_payload(&headers, rows, m)
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct ErasParams {
    /// `YYYY-MM-DD`: eras that end after this date.
    pub from: Option<String>,
    /// `YYYY-MM-DD`: eras that start on or before this date.
    pub to: Option<String>,
}

/// The spine of the Government page: one era per interval in which the
/// president, the prime minister and the Article 44 structure are all constant.
#[utoipa::path(get, path = "/v2/civic/eras", tag = "civic", params(ErasParams),
    responses((status = 200, body = Envelope<Vec<EraRow>>), (status = 400, body = ErrorBody)))]
async fn eras(
    State(st): State<AppState>,
    Query(p): Query<ErasParams>,
    headers: HeaderMap,
) -> ApiResult {
    let date = |name: &str, v: &Option<String>| -> Result<Option<NaiveDate>, ApiError> {
        v.as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| parse_date(&st, name, s))
            .transpose()
    };
    let (from, to) = (date("from", &p.from)?, date("to", &p.to)?);
    let rows = civic_offices::eras(&st.pool, from, to)
        .await
        .map_err(|e| fail(&st, e))?;
    let mut m = meta(&st, vec![Link::new("presidents", "/v2/civic/presidents")]);
    civic_offices::offices_meta(&mut m, true, &[]);
    respond_payload(&headers, rows, m)
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct OfficesParams {
    /// `YYYY-MM-DD`; default today.
    pub at: Option<String>,
}

/// Everyone in ministerial office on a date. `cabinet` has one slot for each
/// heading of the structure in force, in the gazette's order, each with its
/// `holder_state` (`known`, `none_found`, `vacant`, `multiple`,
/// `held_by_president`, `not_covered`), the holder, and the deputy and state
/// ministers matched to it by their words; the ones that match no heading are
/// in `unmatched`. A heading with no matched holder has `holder: null`: it is
/// never a guess.
#[utoipa::path(get, path = "/v2/civic/offices", tag = "civic", params(OfficesParams),
    responses((status = 200, body = Envelope<OfficesAt>), (status = 400, body = ErrorBody)))]
async fn offices(
    State(st): State<AppState>,
    Query(p): Query<OfficesParams>,
    headers: HeaderMap,
) -> ApiResult {
    let at = match p.at.as_deref().filter(|s| !s.is_empty()) {
        Some(v) => parse_date(&st, "at", v)?,
        None => today(),
    };
    let o = civic_ministers::offices(&st.pool, at)
        .await
        .map_err(|e| fail(&st, e))?;
    let mut m = meta(
        &st,
        vec![
            Link::new("structure", format!("/v2/civic/structure?at={at}")),
            Link::new("counts", "/v2/civic/offices/counts"),
        ],
    );
    let all = civic_ministers::all_holders(&o);
    let portraits = civic_ministers::portraits_of(all.iter().copied());
    civic_offices::offices_meta(
        &mut m,
        all.iter().any(|h| !h.verified && h.evidence.is_none()),
        &portraits,
    );
    respond_payload(&headers, o, m)
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct CountsParams {
    /// `YYYY-MM-DD`: the series starts with the value in force on this date.
    pub from: Option<String>,
    /// `YYYY-MM-DD`
    pub to: Option<String>,
}

/// How many people hold each kind of ministerial office, as a step series:
/// one point on each date a number changes. Acting appointments are left out.
#[utoipa::path(get, path = "/v2/civic/offices/counts", tag = "civic", params(CountsParams),
    responses((status = 200, body = Envelope<Vec<CountPoint>>), (status = 400, body = ErrorBody)))]
async fn offices_counts(
    State(st): State<AppState>,
    Query(p): Query<CountsParams>,
    headers: HeaderMap,
) -> ApiResult {
    let date = |name: &str, v: &Option<String>| -> Result<Option<NaiveDate>, ApiError> {
        v.as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| parse_date(&st, name, s))
            .transpose()
    };
    let (from, to) = (date("from", &p.from)?, date("to", &p.to)?);
    if let (Some(f), Some(t)) = (from, to)
        && f > t
    {
        return Err(bad(&st, "from must not be after to"));
    }
    let rows = civic_ministers::counts(&st.pool, from, to)
        .await
        .map_err(|e| fail(&st, e))?;
    respond_payload(
        &headers,
        rows,
        meta(&st, vec![Link::new("offices", "/v2/civic/offices")]),
    )
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct TenuresParams {
    /// An office key, e.g. `minister:finance` or `state-minister:health`.
    pub office: Option<String>,
    /// A person key.
    pub person: Option<String>,
    /// A ministry family key (`/v2/civic/portfolio-families`): who was minister of this subject over its renames.
    pub family: Option<String>,
}

/// The tenures of one office, one person, or one ministry family. Give exactly
/// one of `office`, `person`, `family`. With `family` the payload is
/// `{family_key, label, periods, tenures, gaps}`: the printed ministry title in
/// each period, every kind of minister, and the stretches of two days or more
/// with no Cabinet minister on record. Otherwise it is a list, oldest first.
#[utoipa::path(get, path = "/v2/civic/tenures", tag = "civic", params(TenuresParams),
    responses((status = 200, body = Envelope<TenuresResponse>), (status = 400, body = ErrorBody),
              (status = 404, body = ErrorBody)))]
async fn tenures(
    State(st): State<AppState>,
    Query(p): Query<TenuresParams>,
    headers: HeaderMap,
) -> ApiResult {
    fn given(v: &Option<String>) -> Option<&str> {
        v.as_deref().map(str::trim).filter(|s| !s.is_empty())
    }
    let (office, person, family) = (given(&p.office), given(&p.person), given(&p.family));
    let n = [office, person, family]
        .iter()
        .filter(|x| x.is_some())
        .count();
    if n != 1 {
        return Err(bad(
            &st,
            "give exactly one of office, person, family: /v2/civic/tenures?office=minister:finance",
        ));
    }
    let body = if let Some(f) = family {
        TenuresResponse::Family(
            civic_ministers::family_tenures(&st.pool, f)
                .await
                .map_err(|e| fail(&st, e))?,
        )
    } else {
        let q = match (office, person) {
            (Some(o), _) => TenureQuery::Office(o),
            (_, Some(pk)) => TenureQuery::Person(pk),
            _ => unreachable!("one of them is given"),
        };
        TenuresResponse::Items(
            civic_ministers::tenures(&st.pool, q)
                .await
                .map_err(|e| fail(&st, e))?,
        )
    };
    let mut m = meta(
        &st,
        vec![Link::new("families", "/v2/civic/portfolio-families")],
    );
    let ports: Vec<&Portrait> = match &body {
        TenuresResponse::Items(v) => civic_ministers::portraits_of(v.iter().map(|t| &t.holder)),
        TenuresResponse::Family(f) => civic_ministers::portraits_of(f.tenures.iter()),
    };
    civic_offices::offices_meta(&mut m, false, &ports);
    respond_payload(&headers, body, m)
}

/// The ministries that are one over time: renamed, never split or merged.
/// `family_key` is what `/v2/civic/tenures?family=` takes.
#[utoipa::path(get, path = "/v2/civic/portfolio-families", tag = "civic",
    responses((status = 200, body = Envelope<Vec<Family>>)))]
async fn portfolio_families(State(st): State<AppState>, headers: HeaderMap) -> ApiResult {
    let f = civic_ministers::families(&st.pool)
        .await
        .map_err(|e| fail(&st, e))?;
    respond_payload(&headers, f, meta(&st, Vec::new()))
}

/// One person: the portrait, aliases and every tenure with its evidence.
#[utoipa::path(get, path = "/v2/civic/persons/{key}", tag = "civic",
    params(("key" = String, Path, description = "person key, e.g. ranil-wickremesinghe")),
    responses((status = 200, body = Envelope<PersonDetail>), (status = 404, body = ErrorBody)))]
async fn person(
    State(st): State<AppState>,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> ApiResult {
    let p = civic_offices::person(&st.pool, &key)
        .await
        .map_err(|e| fail(&st, e))?;
    let mut m = meta(&st, Vec::new());
    let portraits: Vec<&Portrait> = p.portrait.iter().collect();
    civic_offices::offices_meta(&mut m, p.tenures.iter().any(|t| !t.verified), &portraits);
    respond_payload(&headers, p, m)
}

/// A person's portrait as a square WebP of 96 or 256 px. The licence travels
/// with it: `Link: <Commons file page>; rel="via"`, `X-Licence`,
/// `X-Licence-Url` and `X-Artist` (percent-encoded). 404 when there is no
/// portrait with an allowed licence: the web shows the person's initials.
#[utoipa::path(get, path = "/v2/civic/persons/{key}/portrait/{size}.webp", tag = "civic",
    params(("key" = String, Path, description = "person key"),
           ("size" = String, Path, description = "`96` or `256`, as `96.webp`")),
    responses((status = 200, description = "square WebP; immutable (the payload's URL carries `?v=` of the content)", content_type = "image/webp"),
              (status = 404, body = ErrorBody), (status = 503, body = ErrorBody)))]
async fn portrait(
    State(st): State<AppState>,
    Path((key, file)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult {
    let size: u16 = match file.as_str() {
        "96.webp" => 96,
        "256.webp" => 256,
        _ => {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "not_found: expected /v2/civic/persons/{key}/portrait/{96|256}.webp",
            )
            .with_version(st.catalog().data_version.clone()));
        }
    };
    let f = civic_offices::portrait_file(&st.pool, &key, size)
        .await
        .map_err(|e| fail(&st, e))?;
    let Some(root) = st.store_dir.as_deref() else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "the document store is not configured",
        )
        .with_version(st.catalog().data_version.clone()));
    };
    let etag = format!("\"{}\"", f.sha256);
    const IMMUTABLE: &str = "public, max-age=31536000, immutable";
    // an official photo can be withdrawn at any time: caches keep it a day at most
    const WITHDRAWABLE: &str = "public, max-age=86400";
    let official = f.rights_class == civic_offices::OFFICIAL_RIGHTS;
    let cache = if official { WITHDRAWABLE } else { IMMUTABLE };
    if let Some(r) = crate::not_modified(&headers, &etag, cache) {
        return Ok(r);
    }
    let path = blob_path(root, &f.sha256);
    let bytes = tokio::fs::read(&path).await.map_err(|e| {
        tracing::error!(path = %path.display(), error = %e, "portrait not readable");
        ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found: the portrait is not in the store",
        )
        .with_version(st.catalog().data_version.clone())
    })?;
    let mut res = Response::new(Body::from(bytes));
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/webp"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    let mut put = |name: header::HeaderName, v: String| {
        if let Ok(v) = HeaderValue::from_str(&v) {
            h.insert(name, v);
        }
    };
    put(header::ETAG, etag);
    put(header::LINK, format!("<{}>; rel=\"via\"", f.source_url));
    put(header::HeaderName::from_static("x-licence"), f.licence);
    if let Some(u) = f.licence_url {
        put(header::HeaderName::from_static("x-licence-url"), u);
    }
    if let Some(r) = f.rights_statement {
        put(
            header::HeaderName::from_static("x-rights"),
            civic::percent_encode(&r),
        );
    }
    put(
        header::HeaderName::from_static("x-artist"),
        civic::percent_encode(&f.artist),
    );
    Ok(res)
}

/// An archived gazette: its title, files (status, pages, size, hash) and the publisher's URL.
#[utoipa::path(get, path = "/v2/documents/{doc_id}", tag = "documents",
    params(("doc_id" = String, Path, description = "document id, e.g. gze-2412-08")),
    responses((status = 200, body = Envelope<Document>), (status = 404, body = ErrorBody)))]
async fn document(
    State(st): State<AppState>,
    Path(doc_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult {
    let d = civic::document(&st.pool, &doc_id)
        .await
        .map_err(|e| fail(&st, e))?;
    let next = d
        .files
        .iter()
        .filter(|f| f.status == "ok")
        .map(|f| {
            Link::new(
                format!("pdf-{}", f.lang),
                format!("/v2/documents/{}/{}.pdf", d.doc_id, f.lang),
            )
        })
        .collect();
    respond_payload(&headers, d, meta(&st, next))
}

/// `<store>/raw/ab/cd/<sha>` for a hex sha256.
fn blob_path(root: &std::path::Path, sha: &str) -> PathBuf {
    root.join("raw").join(&sha[0..2]).join(&sha[2..4]).join(sha)
}

/// The archived PDF of one language: streamed from the blob store while the
/// store has it, otherwise a `302` to the file's stable GitHub URL, where the
/// public PDFs live (13 §1.4). `404` when the file is neither in the store
/// nor mirrored.
#[utoipa::path(get, path = "/v2/documents/{doc_id}/{lang}.pdf", tag = "documents",
    params(("doc_id" = String, Path, description = "document id, e.g. gze-2412-08"),
           ("lang" = String, Path, description = "`en`, `si` or `ta`")),
    responses((status = 200, description = "the PDF, from the store; `Link: <publisher URL>; rel=\"via\"`", content_type = "application/pdf"),
              (status = 302, description = "the PDF is not in the store: redirect to its stable GitHub release-asset URL (`Location`)"),
              (status = 404, body = ErrorBody), (status = 503, body = ErrorBody)))]
async fn document_pdf(
    State(st): State<AppState>,
    Path((doc_id, file)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult {
    let not_found = || {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found: no such file (expected /v2/documents/{doc_id}/{en|si|ta}.pdf)",
        )
        .with_version(st.catalog().data_version.clone())
    };
    let lang = file.strip_suffix(".pdf").ok_or_else(not_found)?;
    if !matches!(lang, "en" | "si" | "ta") {
        return Err(not_found());
    }
    let f = civic::pdf_file(&st.pool, &doc_id, lang)
        .await
        .map_err(|e| fail(&st, e))?;
    let redirect = |f: &civic::PdfFile| -> Option<Response> {
        let url = f.mirror_url.as_deref()?;
        let mut res = Response::new(Body::empty());
        *res.status_mut() = StatusCode::FOUND;
        let h = res.headers_mut();
        h.insert(header::LOCATION, HeaderValue::from_str(url).ok()?);
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=3600"),
        );
        if let Some(src) = &f.source_url
            && let Ok(v) = HeaderValue::from_str(&format!("<{src}>; rel=\"via\""))
        {
            h.insert(header::LINK, v);
        }
        Some(res)
    };
    let Some(root) = st.store_dir.as_deref() else {
        return redirect(&f).ok_or_else(|| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "the document store is not configured",
            )
            .with_version(st.catalog().data_version.clone())
        });
    };
    let path = blob_path(root, &f.sha256);
    let file = match tokio::fs::File::open(&path).await {
        Ok(file) => file,
        Err(e) => {
            if let Some(r) = redirect(&f) {
                return Ok(r);
            }
            tracing::error!(path = %path.display(), error = %e, "archived PDF not readable");
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "not_found: the archived file is neither in the store nor mirrored",
            )
            .with_version(st.catalog().data_version.clone()));
        }
    };
    let etag = format!("\"{}\"", f.sha256);
    if let Some(r) = crate::not_modified(&headers, &etag, "public, max-age=86400") {
        return Ok(r);
    }
    let len = file.metadata().await.ok().map(|m| m.len());
    let body = Body::from_stream(stream::unfold(Some(file), |state| async move {
        let mut file = state?;
        let mut buf = vec![0u8; 256 * 1024];
        match file.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((
                    Ok::<_, std::io::Error>(axum::body::Bytes::from(buf)),
                    Some(file),
                ))
            }
            Err(e) => Some((Err(e), None)),
        }
    }));
    let mut res = body.into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/pdf"),
    );
    if let Some(l) = len {
        h.insert(header::CONTENT_LENGTH, HeaderValue::from(l));
    }
    if let Ok(v) = HeaderValue::from_str(&format!("inline; filename=\"{doc_id}-{lang}.pdf\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    if let Some(src) = &f.source_url
        && let Ok(v) = HeaderValue::from_str(&format!("<{src}>; rel=\"via\""))
    {
        h.insert(header::LINK, v);
    }
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    Ok(res)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, RwLock};

    use axum::body::Body;
    use http_body_util::BodyExt;
    use lanka_core::Catalog;
    use sqlx::{Connection, Executor, PgConnection};
    use tower::ServiceExt;

    use super::*;

    #[test]
    fn blob_paths_follow_the_store_layout() {
        let sha = "d2bf638391bfff8e05fc2e38d997268901e242212dc496033f5f62bec6a0a600";
        assert_eq!(
            blob_path(std::path::Path::new("/s"), sha),
            PathBuf::from(format!("/s/raw/d2/bf/{sha}"))
        );
    }

    fn state(pool: sqlx::PgPool, store: Option<PathBuf>) -> AppState {
        AppState {
            pool,
            catalog: Arc::new(RwLock::new(Arc::new(Catalog::default()))),
            started: std::time::Instant::now(),
            store_dir: store,
            backups_enabled: true,
            archived_collections: vec![lanka_core::health::DEFAULT_ARCHIVE_COLLECTION.to_owned()],
            app: None,
            grids: Arc::new(RwLock::new(Arc::new(crate::grids::GridSet::default()))),
            analysis: None,
        }
    }

    async fn get(app: &Router, uri: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
        get_with(app, uri, &[]).await
    }

    async fn get_with(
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

    /// Requests that never reach the database: validation and unknown files.
    #[tokio::test]
    async fn bad_requests_are_refused_before_any_query() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(300))
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .expect("lazy pool");
        let app = crate::router(state(pool, None));
        for (uri, want) in [
            ("/v2/civic/structure?at=yesterday", StatusCode::BAD_REQUEST),
            ("/v2/civic/diff", StatusCode::BAD_REQUEST),
            ("/v2/civic/diff?from=2024-13-40", StatusCode::BAD_REQUEST),
            (
                "/v2/civic/diff?from=2024-10-01&to=soon",
                StatusCode::BAD_REQUEST,
            ),
            ("/v2/civic/eras?from=yesterday", StatusCode::BAD_REQUEST),
            ("/v2/civic/lineage?from=yesterday", StatusCode::BAD_REQUEST),
            ("/v2/civic/lineage?to=2024-13-40", StatusCode::BAD_REQUEST),
            (
                "/v2/civic/lineage?from=2024-02-01&to=2024-01-01",
                StatusCode::BAD_REQUEST,
            ),
            (
                "/v2/civic/persons/x/portrait/512.webp",
                StatusCode::NOT_FOUND,
            ),
            ("/v2/civic/persons/x/portrait/96.png", StatusCode::NOT_FOUND),
            ("/v2/documents/gze-2412-08/en.txt", StatusCode::NOT_FOUND),
            ("/v2/documents/gze-2412-08/fr.pdf", StatusCode::NOT_FOUND),
            ("/v2/documents/gze-2412-08/en", StatusCode::NOT_FOUND),
        ] {
            let (status, _, body) = get(&app, uri).await;
            assert_eq!(status, want, "{uri}");
            assert_eq!(json(&body)["success"], false, "{uri}");
        }
    }

    #[tokio::test]
    async fn the_routes_are_in_the_openapi_document() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .expect("lazy pool");
        let app = crate::router(state(pool, None));
        let (status, _, body) = get(&app, "/v2/openapi.json").await;
        assert_eq!(status, StatusCode::OK);
        let paths = &json(&body)["paths"];
        for p in [
            "/v2/civic/instruments",
            "/v2/civic/instruments/{doc_id}/changes",
            "/v2/civic/structure",
            "/v2/civic/diff",
            "/v2/civic/lineage",
            "/v2/civic/entities",
            "/v2/civic/entities/{key}",
            "/v2/civic/presidents",
            "/v2/civic/eras",
            "/v2/civic/persons/{key}",
            "/v2/civic/offices",
            "/v2/civic/offices/counts",
            "/v2/civic/tenures",
            "/v2/civic/portfolio-families",
            "/v2/civic/persons/{key}/portrait/{size}.webp",
            "/v2/documents/{doc_id}",
            "/v2/documents/{doc_id}/{lang}.pdf",
        ] {
            assert!(
                paths.get(p).is_some(),
                "{p} missing from the OpenAPI document"
            );
        }
    }

    /// The endpoints over a small database (gated like the other database
    /// tests): two baselines, an amendment, one archived PDF.
    #[tokio::test(flavor = "multi_thread")]
    async fn civic_endpoints_serve_the_built_structure() {
        let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
            eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
            return;
        };
        let db = format!("lanka_it_civicapi_{}", std::process::id());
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
        let result = tokio::spawn(run_civic(url)).await;
        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop)))
            .await
            .expect("drop");
        if let Err(e) = result {
            std::panic::resume_unwind(e.into_panic());
        }
    }

    async fn run_civic(url: String) {
        let pool = lanka_core::db::connect(&url, lanka_core::db::PoolRole::Ingest)
            .await
            .expect("pool");
        lanka_core::db::migrate(&pool).await.expect("migrate");
        let sql = |q: &'static str| sqlx::query(q);
        // the archived PDF: a blob in a temporary store
        let sha = "ab12".to_owned() + &"0".repeat(60);
        let store = std::env::temp_dir().join(format!("lanka_civic_store_{}", std::process::id()));
        let blob = blob_path(&store, &sha);
        std::fs::create_dir_all(blob.parent().expect("parent")).expect("mkdir");
        std::fs::write(&blob, b"%PDF-1.4 a small test document").expect("write blob");

        for (id, num, sub, date) in [
            ("gze-1000-01", "1000", "01", "2020-01-01"),
            ("gze-2000-01", "2000", "01", "2021-01-01"),
            ("gze-1500-01", "1500", "01", "2020-06-01"),
        ] {
            sql("INSERT INTO docs.documents (doc_id, collection, number, sub_number, issued_on, title, upstream_id, meta_hash)
                 VALUES ($1, 'lk-gazette-extraordinary', $2, $3, $4::date, $5, $1, 'h')")
                .bind(id).bind(num).bind(sub).bind(date)
                .bind(serde_json::json!({"en": format!("Duties and Functions {id}"), "si": "", "ta": ""}))
                .execute(&pool).await.expect("document");
        }
        sql("INSERT INTO docs.files (doc_id, lang, upstream_path, status, sha256, bytes, pages, text_status)
             VALUES ('gze-2000-01', 'en', 'extra-gazette-content/G 1 (E).pdf', 'ok', $1, 30, 2, 'text'),
                    ('gze-2000-01', 'si', 'extra-gazette-content/G 1 (S).pdf', 'missing', NULL, NULL, NULL, NULL)")
            .bind(&sha).execute(&pool).await.expect("files");
        sql("INSERT INTO civic.instruments (doc_id, kind, effective_from, amends, head_of_state, parser, status) VALUES
              ('gze-1000-01', 'baseline', '2020-01-01', NULL, 'A. President', 't', 'validated'),
              ('gze-2000-01', 'baseline', '2021-01-01', NULL, 'B. President', 't', 'validated'),
              ('gze-1500-01', 'amendment', '2020-06-01', 'gze-1000-01', NULL, 't', 'validated')")
            .execute(&pool).await.expect("instruments");
        sql("INSERT INTO civic.portfolios (doc_id, seq, title, portfolio_key, first_page) VALUES
              ('gze-1000-01', 1, 'Minister of Alpha', 'alpha', 2), ('gze-1000-01', 2, 'Minister of Beta', 'beta', 4),
              ('gze-2000-01', 1, 'Minister of Alpha', 'alpha', 2)")
            .execute(&pool).await.expect("portfolios");
        sql("INSERT INTO civic.items (doc_id, seq, col, item_no, text, entity_key, page) VALUES
              ('gze-1000-01', 1, 'institution', 1, 'Department of Excise', 'department-of-excise', 2),
              ('gze-1000-01', 2, 'institution', 1, 'Sri Lanka Customs', 'sri-lanka-customs', 4),
              ('gze-1000-01', 1, 'function', 1, 'Formulation of policies', NULL, 2),
              ('gze-1000-01', 1, 'law', 1, 'Excise Ordinance (Chapter 52)', NULL, 2),
              ('gze-2000-01', 1, 'institution', 1, 'Department of Excise', 'department-of-excise', 2)")
            .execute(&pool).await.expect("items");
        sql(
            "INSERT INTO civic.entities (entity_key, name, kind, aliases) VALUES
              ('department-of-excise', 'Department of Excise', 'department', '{}'),
              ('sri-lanka-customs', 'Sri Lanka Customs', 'other', '{Customs}')",
        )
        .execute(&pool)
        .await
        .expect("entities");
        sql("INSERT INTO civic.assignments (entity_key, doc_id, seq, portfolio_title, portfolio_key, valid_from, valid_to, page) VALUES
              ('department-of-excise', 'gze-1000-01', 1, 'Minister of Alpha', 'alpha', '2020-01-01', NULL, 2),
              ('sri-lanka-customs', 'gze-1000-01', 2, 'Minister of Beta', 'beta', '2020-01-01', '2021-01-01', 4)")
            .execute(&pool).await.expect("assignments");

        let app = crate::router(state(pool.clone(), Some(store.clone())));

        // instruments: every kind and status, newest first, with counts
        let (status, h, body) = get(&app, "/v2/civic/instruments").await;
        assert_eq!(status, StatusCode::OK);
        assert!(h.get(header::ETAG).is_some());
        let v = json(&body);
        assert_eq!(v["success"], true);
        let rows = v["payload"].as_array().expect("rows");
        let ids: Vec<&str> = rows
            .iter()
            .map(|r| r["doc_id"].as_str().expect("id"))
            .collect();
        assert_eq!(ids, ["gze-2000-01", "gze-1500-01", "gze-1000-01"]);
        assert_eq!(rows[2]["portfolios"], 2);
        assert_eq!(rows[2]["institutions"], 2);
        assert_eq!(rows[1]["kind"], "amendment");
        assert_eq!(rows[1]["amends"], "gze-1000-01");
        assert_eq!(rows[0]["number"], "2000/01");
        assert_eq!(rows[0]["status"], "validated");
        assert_eq!(
            v["meta"]["source"][0]["licence"],
            "public-domain-official-text"
        );

        // structure at a date
        let (status, _, body) = get(&app, "/v2/civic/structure?at=2020-09-01").await;
        assert_eq!(status, StatusCode::OK);
        let p = &json(&body)["payload"];
        assert_eq!(p["instrument"]["doc_id"], "gze-1000-01");
        assert_eq!(p["composed_of"][0]["doc_id"], "gze-1000-01");
        assert_eq!(p["portfolios"][0]["short_title"], "Alpha");
        assert_eq!(p["portfolios"][0]["doc_id"], "gze-1000-01");
        assert_eq!(p["amendments_since"][0]["doc_id"], "gze-1500-01");
        assert_eq!(p["portfolios"][0]["institutions"][0]["kind"], "department");
        assert_eq!(
            p["portfolios"][0]["functions"][0]["text"],
            "Formulation of policies"
        );
        assert_eq!(p["portfolios"][0]["laws"][0]["item_no"], 1);
        // without `at`: today, which is after the second baseline
        let (_, _, body) = get(&app, "/v2/civic/structure").await;
        assert_eq!(
            json(&body)["payload"]["instrument"]["doc_id"],
            "gze-2000-01"
        );
        let (status, _, body) = get(&app, "/v2/civic/structure?at=2019-01-01").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body)["payload"]["problem"]["earliest"], "2020-01-01");

        // diff: Customs is not in the second baseline's assignments
        let (status, _, body) = get(&app, "/v2/civic/diff?from=2020-03-01&to=2021-06-01").await;
        assert_eq!(status, StatusCode::OK);
        let p = &json(&body)["payload"];
        assert_eq!(p["from"]["doc_id"], "gze-1000-01");
        assert_eq!(p["to"]["doc_id"], "gze-2000-01");
        assert_eq!(p["removed"][0]["entity_key"], "sri-lanka-customs");
        assert_eq!(p["removed"][0]["from"]["portfolio_key"], "beta");
        assert_eq!(p["removed"][0]["from"]["short_title"], "Beta");
        assert_eq!(p["removed"][0]["from"]["page"], 4);
        assert_eq!(p["portfolios"]["removed"][0], "Minister of Beta");
        assert_eq!(p["counts"]["removed"], 1);
        assert_eq!(p["counts"]["portfolios_removed"], 1);
        assert_eq!(p["counts"]["portfolios_renamed"], 0);
        assert_eq!(p["portfolios"]["kept"][0]["from_key"], "alpha");
        assert_eq!(
            get(&app, "/v2/civic/diff?from=2021-06-01&to=2020-03-01")
                .await
                .0,
            StatusCode::BAD_REQUEST
        );

        // lineage: one column per baseline, one ribbon per kept ministry pair
        let (status, _, body) = get(&app, "/v2/civic/lineage").await;
        assert_eq!(status, StatusCode::OK);
        let v = json(&body);
        let cols = v["payload"]["columns"].as_array().expect("columns");
        assert_eq!(cols.len(), 2, "the amendment is not a full list");
        assert_eq!(cols[0]["doc_id"], "gze-1000-01");
        assert_eq!(cols[0]["number"], "1000/01");
        assert_eq!(cols[1]["effective_from"], "2021-01-01");
        assert_eq!(cols[0]["portfolios"][0]["portfolio_key"], "alpha");
        assert_eq!(cols[0]["portfolios"][0]["short_title"], "Alpha");
        assert_eq!(cols[0]["portfolios"][0]["institutions"], 1);
        assert_eq!(cols[0]["portfolios"][1]["institutions"], 1);
        let links = v["payload"]["links"].as_array().expect("links");
        assert_eq!(links.len(), 1, "beta has no successor, customs no ribbon");
        assert_eq!(links[0]["from_doc"], "gze-1000-01");
        assert_eq!(links[0]["to_doc"], "gze-2000-01");
        assert_eq!(links[0]["from_key"], "alpha");
        assert_eq!(links[0]["to_key"], "alpha");
        assert_eq!(links[0]["institutions"], 1);
        assert_eq!(links[0]["relation"], "same");
        assert_eq!(
            v["meta"]["next"][0]["href"],
            "/v2/civic/structure?at=2021-01-01"
        );
        // a date range keeps the columns in it, and links only between them
        let (_, _, body) = get(&app, "/v2/civic/lineage?from=2020-06-01").await;
        let p = &json(&body)["payload"];
        assert_eq!(p["columns"].as_array().expect("columns").len(), 1);
        assert_eq!(p["links"].as_array().expect("links").len(), 0);
        assert_eq!(p["interim"].as_array().expect("interim").len(), 0);

        // a short-lived full list (replaced 7 days later) is not a column: it
        // is listed as interim and the columns around it stay linked
        sql("INSERT INTO docs.documents (doc_id, collection, number, sub_number, issued_on, title, upstream_id, meta_hash)
             VALUES ('gze-1900-01', 'lk-gazette-extraordinary', '1900', '01', '2020-12-25'::date, $1, 'gze-1900-01', 'h')")
            .bind(serde_json::json!({"en": "Interim", "si": "", "ta": ""}))
            .execute(&pool).await.expect("interim document");
        sql("INSERT INTO civic.instruments (doc_id, kind, effective_from, amends, head_of_state, parser, status) VALUES
              ('gze-1900-01', 'baseline', '2020-12-25', NULL, 'A. President', 't', 'validated')")
            .execute(&pool).await.expect("interim instrument");
        sql("INSERT INTO civic.portfolios (doc_id, seq, title, portfolio_key, first_page) VALUES
              ('gze-1900-01', 1, 'Minister of Alpha', 'alpha', 2), ('gze-1900-01', 2, 'Minister of Beta', 'beta', 4)")
            .execute(&pool).await.expect("interim portfolios");
        let (_, _, body) = get(&app, "/v2/civic/lineage").await;
        let p = &json(&body)["payload"];
        let cols = p["columns"].as_array().expect("columns");
        assert_eq!(cols.len(), 2, "the interim list is not a column");
        assert_eq!(cols[1]["doc_id"], "gze-2000-01");
        let interim = p["interim"].as_array().expect("interim");
        assert_eq!(interim.len(), 1);
        assert_eq!(interim[0]["doc_id"], "gze-1900-01");
        assert_eq!(interim[0]["number"], "1900/01");
        assert_eq!(interim[0]["effective_from"], "2020-12-25");
        assert_eq!(interim[0]["days_in_force"], 7);
        assert_eq!(interim[0]["portfolios"], 2);
        let links = p["links"].as_array().expect("links");
        assert_eq!(links.len(), 1, "bridged over the interim list");
        assert_eq!(links[0]["from_doc"], "gze-1000-01");
        assert_eq!(links[0]["to_doc"], "gze-2000-01");
        assert_eq!(links[0]["relation"], "same");
        // interim lists follow the same range filter, by effective_from
        let (_, _, body) = get(&app, "/v2/civic/lineage?from=2021-01-01").await;
        let p = &json(&body)["payload"];
        assert_eq!(p["interim"].as_array().expect("interim").len(), 0);
        let (_, _, body) = get(&app, "/v2/civic/lineage?to=2020-12-30").await;
        let p = &json(&body)["payload"];
        assert_eq!(p["columns"].as_array().expect("columns").len(), 1);
        assert_eq!(p["interim"].as_array().expect("interim").len(), 1);
        sql("DELETE FROM civic.portfolios WHERE doc_id = 'gze-1900-01'")
            .execute(&pool)
            .await
            .expect("interim portfolios gone");
        sql("DELETE FROM civic.instruments WHERE doc_id = 'gze-1900-01'")
            .execute(&pool)
            .await
            .expect("interim instrument gone");
        sql("DELETE FROM docs.documents WHERE doc_id = 'gze-1900-01'")
            .execute(&pool)
            .await
            .expect("interim document gone");

        // entities
        let (_, _, body) = get(&app, "/v2/civic/entities?q=customs&limit=5").await;
        let rows = json(&body)["payload"].clone();
        assert_eq!(rows[0]["entity_key"], "sri-lanka-customs");
        assert!(
            rows[0]["current"].is_null(),
            "no assignment is open any more"
        );
        let (_, _, body) = get(&app, "/v2/civic/entities?q=excise").await;
        assert_eq!(
            json(&body)["payload"][0]["current"]["portfolio_title"],
            "Minister of Alpha"
        );
        assert_eq!(
            get(&app, "/v2/civic/entities?limit=0").await.0,
            StatusCode::BAD_REQUEST
        );
        let (status, _, body) = get(&app, "/v2/civic/entities/sri-lanka-customs").await;
        assert_eq!(status, StatusCode::OK);
        let p = &json(&body)["payload"];
        assert_eq!(p["aliases"][0], "Customs");
        assert_eq!(p["history"][0]["valid_to"], "2021-01-01");
        assert_eq!(p["history"][0]["doc_id"], "gze-1000-01");
        assert_eq!(p["history"][0]["page"], 4);
        assert_eq!(
            get(&app, "/v2/civic/entities/nobody").await.0,
            StatusCode::NOT_FOUND
        );

        // documents
        let (status, _, body) = get(&app, "/v2/documents/gze-2000-01").await;
        assert_eq!(status, StatusCode::OK);
        let p = &json(&body)["payload"];
        assert_eq!(p["number"], "2000/01");
        assert_eq!(p["files"][0]["lang"], "en");
        assert_eq!(p["files"][0]["pages"], 2);
        assert_eq!(p["files"][0]["sha256"], sha);
        assert_eq!(p["files"][1]["status"], "missing");
        assert_eq!(
            p["source_url"],
            "https://documents.gov.lk/api/content-file-proxy?file=extra-gazette-content%2FG%201%20%28E%29.pdf"
        );
        assert_eq!(
            get(&app, "/v2/documents/gze-0000-00").await.0,
            StatusCode::NOT_FOUND
        );

        // the PDF: the blob, its type and the publisher's URL in `Link`
        let (status, h, body) = get(&app, "/v2/documents/gze-2000-01/en.pdf").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, b"%PDF-1.4 a small test document");
        assert_eq!(
            h.get(header::CONTENT_TYPE).expect("type"),
            "application/pdf"
        );
        assert_eq!(h.get(header::CONTENT_LENGTH).expect("length"), "30");
        assert_eq!(
            h.get(header::LINK).expect("link").to_str().expect("link"),
            "<https://documents.gov.lk/api/content-file-proxy?file=extra-gazette-content%2FG%201%20%28E%29.pdf>; rel=\"via\""
        );
        let etag = h
            .get(header::ETAG)
            .expect("etag")
            .to_str()
            .expect("etag")
            .to_owned();
        let (status, _, body) = get_with(
            &app,
            "/v2/documents/gze-2000-01/en.pdf",
            &[("if-none-match", &etag)],
        )
        .await;
        assert_eq!((status, body.len()), (StatusCode::NOT_MODIFIED, 0));
        // not archived, no such language, no such document
        assert_eq!(
            get(&app, "/v2/documents/gze-2000-01/si.pdf").await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            get(&app, "/v2/documents/gze-2000-01/ta.pdf").await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            get(&app, "/v2/documents/gze-0000-00/en.pdf").await.0,
            StatusCode::NOT_FOUND
        );
        // ── GitHub is the home of the PDF (13 §1.4) ──
        let gh_url = "https://github.com/test-org/archive/releases/download/gazettes-2021-01-en/gze-2000-01_en.pdf";
        // not mirrored: no url in the record
        let (_, _, body) = get(&app, "/v2/documents/gze-2000-01").await;
        assert!(json(&body)["payload"]["files"][0]["url"].is_null());
        // mirrored and verified: the record links GitHub, the store still serves the bytes
        sql("UPDATE docs.files SET mirror_repo = 'test-org/archive', mirror_tag = 'gazettes-2021-01-en',
                    mirror_asset = 'gze-2000-01_en.pdf', mirror_asset_id = 7, mirror_url = $2,
                    mirror_sha256 = $1, mirror_verified_at = now()
              WHERE doc_id = 'gze-2000-01' AND lang = 'en'")
            .bind(&sha)
            .bind(gh_url)
            .execute(&app_pool(&url).await)
            .await
            .expect("mirror row");
        let (_, _, body) = get(&app, "/v2/documents/gze-2000-01").await;
        let f = &json(&body)["payload"]["files"][0];
        assert_eq!(
            (f["url"].as_str(), f["sha256"].as_str(), f["bytes"].as_i64()),
            (Some(gh_url), Some(sha.as_str()), Some(30))
        );
        let (status, _, body) = get(&app, "/v2/documents/gze-2000-01/en.pdf").await;
        assert_eq!(
            (status, body.as_slice()),
            (StatusCode::OK, &b"%PDF-1.4 a small test document"[..])
        );
        // pruned from the store: 302 to the stable GitHub URL
        let hidden = blob.with_extension("hidden");
        std::fs::rename(&blob, &hidden).expect("hide blob");
        let (status, h, body) = get(&app, "/v2/documents/gze-2000-01/en.pdf").await;
        assert_eq!(status, StatusCode::FOUND);
        assert_eq!(h.get(header::LOCATION).expect("location"), gh_url);
        assert!(body.is_empty());
        // a verified copy of an older version of the file is not linked
        sql(
            "UPDATE docs.files SET mirror_sha256 = $1 WHERE doc_id = 'gze-2000-01' AND lang = 'en'",
        )
        .bind("e".repeat(64))
        .execute(&app_pool(&url).await)
        .await
        .expect("stale");
        assert_eq!(
            get(&app, "/v2/documents/gze-2000-01/en.pdf").await.0,
            StatusCode::NOT_FOUND
        );
        let (_, _, body) = get(&app, "/v2/documents/gze-2000-01").await;
        assert!(json(&body)["payload"]["files"][0]["url"].is_null());
        sql(
            "UPDATE docs.files SET mirror_sha256 = $1 WHERE doc_id = 'gze-2000-01' AND lang = 'en'",
        )
        .bind(&sha)
        .execute(&app_pool(&url).await)
        .await
        .expect("fresh again");
        // no store configured: the redirect still works
        let bare = crate::router(state(app_pool(&url).await, None));
        let (status, h, _) = get(&bare, "/v2/documents/gze-2000-01/en.pdf").await;
        assert_eq!(
            (
                status,
                h.get(header::LOCATION)
                    .expect("location")
                    .to_str()
                    .expect("str")
            ),
            (StatusCode::FOUND, gh_url)
        );
        std::fs::rename(&hidden, &blob).expect("restore blob");
        // back in the store, the store wins again
        assert_eq!(
            get(&app, "/v2/documents/gze-2000-01/en.pdf").await.0,
            StatusCode::OK
        );
        // the mirror link goes: nothing in the store (hidden again) and nothing mirrored is a 404
        std::fs::rename(&blob, &hidden).expect("hide blob");
        sql("UPDATE docs.files SET mirror_verified_at = NULL WHERE doc_id = 'gze-2000-01' AND lang = 'en'")
            .execute(&app_pool(&url).await)
            .await
            .expect("unverify");
        assert_eq!(
            get(&app, "/v2/documents/gze-2000-01/en.pdf").await.0,
            StatusCode::NOT_FOUND
        );
        std::fs::rename(&hidden, &blob).expect("restore blob");
        // ── persons, presidents, eras, portraits (13 §2.3) ──
        let pic = "cd34".to_owned() + &"1".repeat(60);
        let pic96 = "ef56".to_owned() + &"2".repeat(60);
        for (sha, body) in [
            (&pic, &b"RIFF....WEBPsmall"[..]),
            (&pic96, &b"RIFF....WEBPtiny"[..]),
        ] {
            let blob = blob_path(&store, sha);
            std::fs::create_dir_all(blob.parent().expect("parent")).expect("mkdir");
            std::fs::write(&blob, body).expect("write portrait");
        }
        sql(
            "INSERT INTO civic.persons (person_key, name, short_name, aliases, wikidata_qid) VALUES
              ('old-president', 'Old President', 'Old', '{}', 'Q1'),
              ('new-president', 'New President', 'New', '{O. P.}', NULL),
              ('plain-person', 'Plain Person', 'Plain', '{}', NULL)",
        )
        .execute(&app_pool(&url).await)
        .await
        .expect("persons");
        sql("INSERT INTO civic.offices (office_key, kind, title, rank) VALUES
              ('president', 'head_of_state', 'President', 1), ('prime-minister', 'head_of_government', 'Prime Minister', 2)")
            .execute(&app_pool(&url).await).await.expect("offices");
        sql("INSERT INTO civic.tenures (office_key, person_key, valid_from, valid_to, basis, ended_by, party, election,
                evidence_doc, evidence_page, evidence_quote, end_evidence_doc, end_evidence_page, contested, note, source, status) VALUES
              ('president', 'old-president', '1980-01-01', '2020-06-01', 'elected', 'term_end', 'UNP', 'pres-1980',
                NULL, NULL, NULL, NULL, NULL, false, NULL, 'seed', 'needs_review'),
              ('president', 'new-president', '2020-06-01', NULL, 'elected', NULL, NULL, 'pres-2020',
                'gze-1000-01', 1, 'declared elected', 'gze-2000-01', 1, true, 'contested once', 'gazette', 'validated')")
            .execute(&app_pool(&url).await).await.expect("tenures");
        sql("INSERT INTO civic.eras (era_id, valid_from, valid_to, president, prime_minister, structure_doc) VALUES
              ('era-1980-01-01', '1980-01-01', '2020-06-01', 'old-president', NULL, NULL),
              ('era-2020-06-01', '2020-06-01', NULL, 'new-president', NULL, 'gze-1000-01')")
            .execute(&app_pool(&url).await).await.expect("eras");
        sql("INSERT INTO civic.person_media (person_key, role, sha256, derivatives, width, height, source_url, licence,
                licence_url, artist, credit, taken_on, verified_at) VALUES
              ('new-president', 'portrait', $1, $2, 700, 900, 'https://commons.wikimedia.org/wiki/File:New.jpg', 'CC-BY-SA-4.0',
               'https://creativecommons.org/licenses/by-sa/4.0/', 'Zo\u{eb} Artist', NULL, '2019-05-01', now())")
            .bind(&pic)
            .bind(serde_json::json!({"96": pic96, "256": pic}))
            .execute(&app_pool(&url).await).await.expect("media");

        let (status, h, body) = get(&app, "/v2/civic/presidents").await;
        assert_eq!(status, StatusCode::OK);
        assert!(h.get(header::ETAG).is_some());
        let v = json(&body);
        let rows = v["payload"].as_array().expect("rows");
        assert_eq!(rows.len(), 2);
        // a pre-2010-style seed term: no gazette, not verified, initials only
        assert_eq!(rows[0]["person_key"], "old-president");
        assert_eq!(rows[0]["verified"], false);
        assert!(rows[0]["evidence"].is_null());
        assert!(rows[0]["portrait"].is_null());
        assert_eq!(rows[0]["initials"], "OP");
        assert_eq!(rows[0]["short_name"], "Old");
        assert_eq!(rows[0]["election"], "pres-1980");
        // a gazette term: evidence with the number, a licensed portrait
        assert_eq!(rows[1]["verified"], true);
        assert_eq!(rows[1]["contested"], true);
        assert_eq!(rows[1]["to"], serde_json::Value::Null);
        assert_eq!(rows[1]["evidence"]["doc_id"], "gze-1000-01");
        assert_eq!(rows[1]["evidence"]["number"], "1000/01");
        assert_eq!(rows[1]["evidence"]["quote"], "declared elected");
        assert_eq!(rows[1]["end_evidence"]["number"], "2000/01");
        let por = &rows[1]["portrait"];
        assert_eq!(por["licence"], "CC-BY-SA-4.0");
        assert_eq!(por["artist"], "Zo\u{eb} Artist");
        assert_eq!(
            por["source_url"],
            "https://commons.wikimedia.org/wiki/File:New.jpg"
        );
        assert_eq!(
            por["src_96"],
            "/v2/civic/persons/new-president/portrait/96.webp?v=ef562222"
        );
        assert_eq!(
            por["src_256"],
            "/v2/civic/persons/new-president/portrait/256.webp?v=cd341111"
        );
        assert_eq!(por["alt"], "Portrait of New President");
        // attribution: the gazettes, the seed (a seed term is in the list), the portrait
        let ids: Vec<&str> = v["meta"]["source"]
            .as_array()
            .expect("sources")
            .iter()
            .map(|s| s["id"].as_str().expect("id"))
            .collect();
        assert_eq!(
            ids,
            [
                "lk-gazette-extraordinary",
                "civic-seed",
                "commons:File:New.jpg"
            ]
        );
        let lic = v["meta"]["licences"].as_array().expect("licences");
        assert!(lic.iter().any(|l| {
            l["id"] == "CC-BY-SA-4.0"
                && l["attribution"]
                    .as_str()
                    .is_some_and(|a| a.contains("Artist"))
        }));

        // eras: the spine, with the structure's number; a window narrows it
        let (status, _, body) = get(&app, "/v2/civic/eras").await;
        assert_eq!(status, StatusCode::OK);
        let rows = json(&body)["payload"].clone();
        assert_eq!(rows.as_array().expect("eras").len(), 2);
        assert_eq!(rows[1]["president"]["short_name"], "New");
        assert!(rows[1]["prime_minister"].is_null());
        assert_eq!(rows[1]["structure"]["number"], "1000/01");
        let (_, _, body) = get(&app, "/v2/civic/eras?from=2021-01-01").await;
        assert_eq!(json(&body)["payload"].as_array().expect("eras").len(), 1);
        let (_, _, body) = get(&app, "/v2/civic/eras?to=1990-01-01").await;
        assert_eq!(json(&body)["payload"][0]["era_id"], "era-1980-01-01");
        assert_eq!(
            get(&app, "/v2/civic/eras?from=2021-01-01&to=2020-01-01")
                .await
                .0,
            StatusCode::BAD_REQUEST
        );

        // a person
        let (status, _, body) = get(&app, "/v2/civic/persons/new-president").await;
        assert_eq!(status, StatusCode::OK);
        let p = &json(&body)["payload"];
        assert_eq!(p["aliases"][0], "O. P.");
        assert_eq!(p["tenures"][0]["office_key"], "president");
        assert_eq!(p["tenures"][0]["title"], "President");
        assert_eq!(p["tenures"][0]["verified"], true);
        assert_eq!(p["portrait"]["licence"], "CC-BY-SA-4.0");
        let (_, _, body) = get(&app, "/v2/civic/persons/old-president").await;
        let p = &json(&body)["payload"];
        assert_eq!(p["wikidata_url"], "https://www.wikidata.org/wiki/Q1");
        assert_eq!(p["tenures"][0]["verified"], false);
        assert_eq!(
            get(&app, "/v2/civic/persons/nobody").await.0,
            StatusCode::NOT_FOUND
        );

        // the portrait: immutable, with the Commons page and the licence
        let (status, h, body) =
            get(&app, "/v2/civic/persons/new-president/portrait/256.webp").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, b"RIFF....WEBPsmall");
        assert_eq!(h.get(header::CONTENT_TYPE).expect("type"), "image/webp");
        assert_eq!(
            h.get(header::CACHE_CONTROL).expect("cache"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(
            h.get(header::LINK).expect("link").to_str().expect("link"),
            "<https://commons.wikimedia.org/wiki/File:New.jpg>; rel=\"via\""
        );
        assert_eq!(h.get("x-licence").expect("licence"), "CC-BY-SA-4.0");
        assert_eq!(
            h.get("x-licence-url").expect("licence url"),
            "https://creativecommons.org/licenses/by-sa/4.0/"
        );
        assert_eq!(h.get("x-artist").expect("artist"), "Zo%C3%AB%20Artist");
        let (_, _, body) = get(&app, "/v2/civic/persons/new-president/portrait/96.webp").await;
        assert_eq!(body, b"RIFF....WEBPtiny");
        let etag = h
            .get(header::ETAG)
            .expect("etag")
            .to_str()
            .expect("etag")
            .to_owned();
        let (status, _, body) = get_with(
            &app,
            "/v2/civic/persons/new-president/portrait/256.webp",
            &[("if-none-match", &etag)],
        )
        .await;
        assert_eq!((status, body.len()), (StatusCode::NOT_MODIFIED, 0));
        // no portrait (or no such person): 404, so the web shows initials
        for uri in [
            "/v2/civic/persons/old-president/portrait/256.webp",
            "/v2/civic/persons/plain-person/portrait/96.webp",
            "/v2/civic/persons/nobody/portrait/96.webp",
        ] {
            let (status, _, body) = get(&app, uri).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_eq!(json(&body)["success"], false, "{uri}");
        }
        // an official Parliament photo: all rights reserved, hidden until its switch is on
        sql("INSERT INTO civic.person_media (person_key, role, sha256, derivatives, width, height, source_url, licence,
                licence_url, artist, credit, taken_on, verified_at, rights_class, publisher, original_url,
                rights_statement, rights_basis) VALUES
              ('old-president', 'portrait', $1, $2, 300, 364, 'https://www.parliament.lk/en/members-of-parliament/mp-profile/1',
               'All-rights-reserved', NULL, 'Parliament of Sri Lanka', 'Photo: Parliament of Sri Lanka', NULL, now(),
               'official_all_rights_reserved', 'Parliament of Sri Lanka (parliament.lk)',
               'https://www.parliament.lk/uploads/images/members/profile_images/thumbs/1.jpg',
               '\u{a9} Parliament of Sri Lanka, all rights reserved; no reuse licence stated', 'the owner''s decision')")
            .bind(&pic)
            .bind(serde_json::json!({"96": pic96, "256": pic}))
            .execute(&app_pool(&url).await).await.expect("official media");
        // it may never pose as a free licence
        assert!(
            sql("UPDATE civic.person_media SET licence = 'PD' WHERE person_key = 'old-president'")
                .execute(&app_pool(&url).await)
                .await
                .is_err()
        );
        let official = "/v2/civic/persons/old-president/portrait/96.webp";
        assert_eq!(
            get(&app, official).await.0,
            StatusCode::NOT_FOUND,
            "no switch row: hidden"
        );
        let (status, _, body) = get(&app, "/v2/civic/persons/old-president").await;
        assert_eq!(status, StatusCode::OK);
        assert!(json(&body)["payload"]["portrait"].is_null());
        sql("INSERT INTO civic.media_switches (rights_class, shown) VALUES ('official_all_rights_reserved', true)")
            .execute(&app_pool(&url).await).await.expect("switch on");
        let (status, h, _) = get(&app, official).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            h.get(header::CACHE_CONTROL).expect("cache"),
            "public, max-age=86400"
        );
        assert_eq!(h.get("x-licence").expect("licence"), "All-rights-reserved");
        assert!(h.get("x-licence-url").is_none());
        assert!(h.get("x-rights").is_some());
        let (status, _, body) = get(&app, "/v2/civic/persons/old-president").await;
        assert_eq!(status, StatusCode::OK);
        let v = json(&body);
        let por = &v["payload"]["portrait"];
        assert_eq!(por["rights_class"], "official_all_rights_reserved");
        assert_eq!(por["licence"], "All-rights-reserved");
        assert!(por["licence_url"].is_null());
        assert_eq!(por["publisher"], "Parliament of Sri Lanka (parliament.lk)");
        assert_eq!(por["credit"], "Photo: Parliament of Sri Lanka");
        let src = &v["meta"]["source"].as_array().expect("sources");
        assert!(
            src.iter()
                .any(|s| s["id"] == "parliament:member-1" && s["licence"] == "All-rights-reserved")
        );
        let lic = v["meta"]["licences"].as_array().expect("licences");
        assert!(
            lic.iter()
                .any(|l| l["id"] == "All-rights-reserved" && l["status"] == "restricted")
        );
        // the one switch withdraws it again; the row stays
        sql("UPDATE civic.media_switches SET shown = false")
            .execute(&app_pool(&url).await)
            .await
            .expect("switch off");
        assert_eq!(get(&app, official).await.0, StatusCode::NOT_FOUND);
        let (status, _, body) = get(&app, "/v2/civic/persons/old-president").await;
        assert_eq!(status, StatusCode::OK);
        assert!(json(&body)["payload"]["portrait"].is_null());
        // the Commons portrait is not touched by the official switch
        assert_eq!(
            get(&app, "/v2/civic/persons/new-president/portrait/96.webp")
                .await
                .0,
            StatusCode::OK
        );
        sql("DELETE FROM civic.person_media WHERE person_key = 'old-president'")
            .execute(&app_pool(&url).await)
            .await
            .expect("cleanup");
        // instruments carry the person behind the printed head of state
        sql("UPDATE civic.instruments SET head_of_state_key = 'new-president' WHERE doc_id = 'gze-2000-01'")
            .execute(&app_pool(&url).await).await.expect("link");
        let (_, _, body) = get(&app, "/v2/civic/instruments").await;
        let rows = json(&body)["payload"].clone();
        assert_eq!(rows[0]["head_of_state_key"], "new-president");
        assert!(rows[2]["head_of_state_key"].is_null());

        // no store configured: 503, not a panic
        let bare = crate::router(state(app_pool(&url).await, None));
        assert_eq!(
            get(&bare, "/v2/documents/gze-2000-01/en.pdf").await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        let _ = std::fs::remove_dir_all(&store);
    }

    /// Ministers (13 §2.4): holders on the structure, the offices on a date,
    /// the counts, the tenures of an office, a person and a ministry family.
    #[tokio::test(flavor = "multi_thread")]
    async fn minister_endpoints_serve_who_held_each_ministry() {
        let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
            eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
            return;
        };
        let db = format!("lanka_it_ministers_{}", std::process::id());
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
        let result = tokio::spawn(run_ministers(format!("{base}/{db}"))).await;
        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop)))
            .await
            .expect("drop");
        if let Err(e) = result {
            std::panic::resume_unwind(e.into_panic());
        }
    }

    async fn run_ministers(url: String) {
        let pool = lanka_core::db::connect(&url, lanka_core::db::PoolRole::Ingest)
            .await
            .expect("pool");
        lanka_core::db::migrate(&pool).await.expect("migrate");
        let sql = |q: &'static str| sqlx::query(q);
        for (id, num, date) in [
            ("gze-1000-01", "1000", "2020-01-01"),
            ("gze-1100-01", "1100", "2020-02-01"),
            ("gze-1100-02", "1100", "2020-03-01"),
            ("gze-1100-03", "1100", "2020-09-01"),
            ("gze-1100-04", "1100", "2020-04-01"),
        ] {
            sql("INSERT INTO docs.documents (doc_id, collection, number, sub_number, issued_on, title, upstream_id, meta_hash)
                 VALUES ($1, 'lk-gazette-extraordinary', $2, '01', $3::date, $4, $1, 'h')")
                .bind(id).bind(num).bind(date)
                .bind(serde_json::json!({"en": format!("Presidential Secretariat - {id}"), "si": "", "ta": ""}))
                .execute(&pool).await.expect("document");
        }
        sql(
            "INSERT INTO civic.instruments (doc_id, kind, effective_from, parser, status)
             VALUES ('gze-1000-01', 'baseline', '2020-01-01', 't', 'validated')",
        )
        .execute(&pool)
        .await
        .expect("instruments");
        sql("INSERT INTO civic.portfolios (doc_id, seq, title, portfolio_key, first_page) VALUES
              ('gze-1000-01', 1, 'Minister of Alpha', 'alpha', 2), ('gze-1000-01', 2, 'Minister of Beta', 'beta', 4),
              ('gze-1000-01', 3, 'Minister of Gamma', 'gamma', 6), ('gze-1000-01', 4, 'Minister of Delta', 'delta', 8)")
            .execute(&pool).await.expect("portfolios");
        sql("INSERT INTO civic.persons (person_key, name, short_name, aliases) VALUES
              ('alice-one', 'Alice One', 'A. One', '{}'), ('bob-two', 'Bob Two', 'B. Two', '{}'),
              ('carol-three', 'Carol Three', 'C. Three', '{}'), ('dan-four', 'Dan Four', 'D. Four', '{}'),
              ('the-president', 'The President', 'President', '{}'), ('lonely', 'Lonely Person', 'Lonely', '{}')")
            .execute(&pool).await.expect("persons");
        sql("INSERT INTO civic.offices (office_key, kind, title, portfolio_key, rank) VALUES
              ('president', 'head_of_state', 'President', NULL, 1), ('prime-minister', 'head_of_government', 'Prime Minister', NULL, 2),
              ('minister:alpha', 'cabinet_minister', 'Minister of Alpha', 'alpha', 10),
              ('minister:beta', 'cabinet_minister', 'Minister of Beta', 'beta', 10),
              ('minister:gamma', 'cabinet_minister', 'Minister of Gamma', 'gamma', 10),
              ('state-minister:alpha', 'state_minister', 'State Minister of Alpha', NULL, 30),
              ('deputy-minister:space-tourism', 'deputy_minister', 'Deputy Minister of Space Tourism', NULL, 40)")
            .execute(&pool).await.expect("offices");
        sql("INSERT INTO civic.portfolio_families (portfolio_key, family_key, label, first_seen, last_seen) VALUES
              ('alpha', 'alpha', 'Alpha', '2020-01-01', NULL), ('beta', 'beta', 'Beta', '2020-01-01', NULL),
              ('gamma', 'gamma', 'Gamma', '2020-01-01', NULL), ('delta', 'delta', 'Delta', '2020-01-01', NULL)")
            .execute(&pool).await.expect("families");
        sql("INSERT INTO civic.tenures (office_key, person_key, valid_from, valid_to, basis, ended_by, title_printed,
                evidence_doc, evidence_page, evidence_quote, end_evidence_doc, end_evidence_page, contested, note, source, status) VALUES
              ('president', 'the-president', '2019-01-01', NULL, 'elected', NULL, NULL, NULL, NULL, NULL, NULL, NULL, false, NULL, 'seed', 'needs_review'),
              ('minister:alpha', 'alice-one', '2020-02-01', NULL, 'appointed', NULL, 'Minister of Alpha',
                'gze-1100-01', 1, 'Hon. Alice One, M.P. - Minister of Alpha', NULL, NULL, false, NULL, 'gazette', 'validated'),
              ('minister:beta', 'bob-two', '2020-02-01', '2020-09-01', 'appointed', 'resigned', 'Minister of Beta',
                'gze-1100-01', 1, 'Hon. Bob Two, M.P. - Minister of Beta', 'gze-1100-03', 1, false, NULL, 'gazette', 'validated'),
              ('minister:gamma', 'the-president', '2020-02-01', NULL, 'appointed', NULL, 'Minister of Gamma',
                'gze-1100-04', 1, 'Minister of Gamma', NULL, NULL, false, 'In the President''s charge (Article 44).', 'gazette', 'validated'),
              ('state-minister:alpha', 'carol-three', '2020-03-01', NULL, 'appointed', NULL, 'State Minister of Alpha',
                'gze-1100-02', 1, 'Hon. Carol Three - State Minister of Alpha', NULL, NULL, false, NULL, 'gazette', 'needs_review'),
              ('deputy-minister:space-tourism', 'dan-four', '2020-03-01', NULL, 'appointed', NULL, 'Deputy Minister of Space Tourism',
                'gze-1100-02', 1, 'Hon. Dan Four - Deputy Minister of Space Tourism', NULL, NULL, false, NULL, 'gazette', 'validated')")
            .execute(&pool).await.expect("tenures");

        let app = crate::router(state(pool.clone(), None));

        // the structure on 2020-06-01: each heading with its holder state
        let (status, h, body) = get(&app, "/v2/civic/structure?at=2020-06-01").await;
        assert_eq!(status, StatusCode::OK);
        assert!(h.get(header::ETAG).is_some());
        let p = &json(&body)["payload"];
        let by = |key: &str| {
            p["portfolios"]
                .as_array()
                .expect("portfolios")
                .iter()
                .find(|x| x["portfolio_key"] == key)
                .expect("heading")
                .clone()
        };
        let alpha = by("alpha");
        assert_eq!(alpha["holder_state"], "known");
        assert_eq!(alpha["holder"]["person_key"], "alice-one");
        assert_eq!(alpha["holder"]["short_name"], "A. One");
        assert_eq!(alpha["holder"]["initials"], "AO");
        assert_eq!(alpha["holder"]["office_kind"], "cabinet_minister");
        assert_eq!(alpha["holder"]["verified"], true);
        assert_eq!(alpha["holder"]["evidence"]["doc_id"], "gze-1100-01");
        assert_eq!(alpha["holder"]["evidence"]["number"], "1100/01");
        assert_eq!(
            alpha["holder"]["evidence"]["quote"],
            "Hon. Alice One, M.P. - Minister of Alpha"
        );
        assert_eq!(alpha["family_key"], "alpha");
        // the state minister is matched to its ministry by its words, and is not verified yet
        assert_eq!(alpha["state_ministers"][0]["person_key"], "carol-three");
        assert_eq!(alpha["state_ministers"][0]["verified"], false);
        assert_eq!(alpha["state_ministers"][0]["status"], "needs_review");
        assert_eq!(by("gamma")["holder_state"], "held_by_president");
        // nobody is named for delta: not a guess
        assert_eq!(by("delta")["holder_state"], "none_found");
        assert!(by("delta")["holder"].is_null());
        assert_eq!(p["holders_coverage"]["ministries"], 4);
        assert_eq!(p["holders_coverage"]["with_holder"], 3);
        assert_eq!(p["holders_coverage"]["from"], "2020-02-01");
        // after beta's minister resigned: vacant, with the last holder and the gazette that ended it
        let (_, _, body) = get(&app, "/v2/civic/structure?at=2020-10-01").await;
        let beta = json(&body)["payload"]["portfolios"][1].clone();
        assert_eq!(beta["holder_state"], "vacant");
        assert_eq!(beta["last_holder"]["person_key"], "bob-two");
        assert_eq!(beta["last_holder"]["ended_by"], "resigned");
        assert_eq!(beta["last_holder"]["end_evidence"]["doc_id"], "gze-1100-03");
        // before appointments were read
        let (_, _, body) = get(&app, "/v2/civic/structure?at=2020-01-15").await;
        assert_eq!(
            json(&body)["payload"]["portfolios"][0]["holder_state"],
            "not_covered"
        );

        // offices on a date
        let (status, _, body) = get(&app, "/v2/civic/offices?at=2020-06-01").await;
        assert_eq!(status, StatusCode::OK);
        let o = &json(&body)["payload"];
        assert_eq!(o["at"], "2020-06-01");
        assert_eq!(o["president"]["person_key"], "the-president");
        assert!(o["prime_minister"].is_null());
        assert_eq!(o["cabinet"].as_array().expect("cabinet").len(), 4);
        assert_eq!(o["cabinet"][0]["office_key"], "minister:alpha");
        assert_eq!(o["cabinet"][0]["holder_state"], "known");
        assert_eq!(o["state_ministers"].as_array().expect("state").len(), 1);
        // a deputy that matches no heading is listed, not attached to a guess
        assert_eq!(
            o["unmatched"]["deputy_ministers"][0]["person_key"],
            "dan-four"
        );
        assert_eq!(o["coverage"]["with_holder"], 3);
        assert_eq!(
            get(&app, "/v2/civic/offices?at=nope").await.0,
            StatusCode::BAD_REQUEST
        );

        // counts: a step series, changes only
        let (status, _, body) = get(&app, "/v2/civic/offices/counts").await;
        assert_eq!(status, StatusCode::OK);
        let c = json(&body)["payload"].clone();
        let c = c.as_array().expect("counts");
        assert_eq!(c[0]["date"], "2020-02-01");
        assert_eq!(c[0]["cabinet"], 3);
        assert_eq!(c[1]["date"], "2020-03-01");
        assert_eq!(
            (c[1]["state"].as_i64(), c[1]["deputy"].as_i64()),
            (Some(1), Some(1))
        );
        assert_eq!(c[2]["date"], "2020-09-01");
        assert_eq!(c[2]["cabinet"], 2);
        assert_eq!(
            get(
                &app,
                "/v2/civic/offices/counts?from=2021-01-01&to=2020-01-01"
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );

        // tenures of an office, of a person, of a family
        let (status, _, body) = get(&app, "/v2/civic/tenures?office=minister:beta").await;
        assert_eq!(status, StatusCode::OK);
        let t = &json(&body)["payload"][0];
        assert_eq!(t["person_key"], "bob-two");
        assert_eq!(t["from"], "2020-02-01");
        assert_eq!(t["to"], "2020-09-01");
        assert_eq!(t["ended_by"], "resigned");
        assert_eq!(t["portfolio_key"], "beta");
        assert_eq!(t["family_key"], "beta");
        let (_, _, body) = get(&app, "/v2/civic/tenures?person=alice-one").await;
        assert_eq!(json(&body)["payload"][0]["office_key"], "minister:alpha");
        let (_, _, body) = get(&app, "/v2/civic/tenures?family=alpha").await;
        let f = &json(&body)["payload"];
        assert_eq!(f["family_key"], "alpha");
        assert_eq!(f["label"], "Alpha");
        assert_eq!(f["periods"][0]["title_printed"], "Minister of Alpha");
        let kinds: Vec<&str> = f["tenures"]
            .as_array()
            .expect("tenures")
            .iter()
            .map(|h| h["office_kind"].as_str().expect("kind"))
            .collect();
        assert_eq!(kinds, ["cabinet_minister", "state_minister"]);
        for bad in [
            "/v2/civic/tenures",
            "/v2/civic/tenures?office=minister:alpha&person=alice-one",
        ] {
            assert_eq!(get(&app, bad).await.0, StatusCode::BAD_REQUEST, "{bad}");
        }
        for missing in [
            "/v2/civic/tenures?family=nope",
            "/v2/civic/tenures?office=minister:nope",
            "/v2/civic/tenures?person=nobody",
        ] {
            assert_eq!(
                get(&app, missing).await.0,
                StatusCode::NOT_FOUND,
                "{missing}"
            );
        }
        // the families
        let (_, _, body) = get(&app, "/v2/civic/portfolio-families").await;
        let fam = json(&body)["payload"].clone();
        assert_eq!(fam.as_array().expect("families").len(), 4);
        assert_eq!(fam[0]["current"], true);

        // a person with offices: every tenure with its kind and ministry; one with none is not a record
        let (status, _, body) = get(&app, "/v2/civic/persons/alice-one").await;
        assert_eq!(status, StatusCode::OK);
        let pp = &json(&body)["payload"];
        assert_eq!(pp["tenures"][0]["office_kind"], "cabinet_minister");
        assert_eq!(pp["tenures"][0]["portfolio_key"], "alpha");
        assert_eq!(pp["tenures"][0]["family_key"], "alpha");
        assert_eq!(pp["tenures"][0]["title_printed"], "Minister of Alpha");
        assert_eq!(pp["tenures"][0]["short_title"], "Alpha");
        assert_eq!(pp["first_gazetted"], "2020-02-01");
        assert_eq!(pp["current"][0]["office_key"], "minister:alpha");
        assert_eq!(
            get(&app, "/v2/civic/persons/lonely").await.0,
            StatusCode::NOT_FOUND
        );
    }

    async fn app_pool(url: &str) -> sqlx::PgPool {
        lanka_core::db::connect(url, lanka_core::db::PoolRole::Api)
            .await
            .expect("api pool")
    }
}
