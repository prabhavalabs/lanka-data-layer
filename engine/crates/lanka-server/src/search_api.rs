//! Finding data and comparing it over time, over `lanka_core::{search,
//! relate, guides}`: what an assistant or a person at a terminal needs to
//! answer a question from the data.
//!
//! | Route | Payload |
//! |---|---|
//! | `GET /v2/search?q=` | series, indicators and datasets for everyday words |
//! | `GET /v2/series/compare?a=&b=` | do two series move together over time? |
//! | `GET /v2/series/related?series=` | what moves with a monthly series |
//! | `GET /v2/guides` | how to answer common questions from the data |

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, Uri};
use axum::routing::get;
use lanka_core::catalogue::{self, Published};
use lanka_core::envelope::Link;
use lanka_core::guides::{GUIDES, Guide, RULES, Read};
use lanka_core::relate::{self, Related, SeriesComparison};
use lanka_core::search::{self, SearchQuery, SearchResult};
use lanka_core::{Catalog, Envelope, ProblemCode, ProblemItem};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, OpenApi, ToSchema};

use crate::openapi::{BadRequest, InternalError, MethodNotAllowed, NotFound, Unavailable};
use crate::{ApiError, ApiResult, AppState, CACHE_FLOATING, NoParams, StrictQuery, respond_cached};

#[derive(OpenApi)]
#[openapi(
    paths(search_handler, compare_handler, related_handler, guides_handler),
    components(schemas(SearchResult, SeriesComparison, Related, Guides, Guide, Read)),
    tags((name = "answers", description = "From a question to data: search, comparisons over time, guides"))
)]
pub struct SearchDoc;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/search", get(search_handler))
        .route("/v2/series/compare", get(compare_handler))
        .route("/v2/series/related", get(related_handler))
        .route("/v2/guides", get(guides_handler))
}

fn err(cat: &Catalog, e: lanka_core::CoreError) -> ApiError {
    ApiError::from(e).with_version(cat.data_version.clone())
}

fn given(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn required(cat: &Catalog, name: &str, v: Option<String>) -> Result<String, ApiError> {
    given(v).ok_or_else(|| {
        err(
            cat,
            lanka_core::CoreError::coded(
                ProblemCode::InvalidParameter,
                format!("`{name}` is required."),
            )
            .with_item(ProblemItem::new(name, "required")),
        )
    })
}

// ───────────────────────────── /v2/search ──────────────────────────────────

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SearchParams {
    /// A question or a few words, in English. Required.
    #[param(example = "potato price")]
    pub q: Option<String>,
    /// EU DCAT theme code (`ECON`, `SOCI` …; see `/v2/themes`).
    #[param(example = "ECON")]
    pub theme: Option<String>,
    /// Only indicators published at this admin level: 0 (national) … 4, or `adm2`.
    #[param(example = "0")]
    pub level: Option<String>,
    /// Only indicators of this class: `official` | `third_party` | `derived` | `estimated`.
    #[param(example = "official")]
    pub class: Option<String>,
    /// Results per list, 1–50; default 15.
    #[param(value_type = Option<u32>, minimum = 1, maximum = 50, default = 15, example = 15)]
    pub limit: Option<String>,
}

/// Search the data
///
/// Finds series, indicators and datasets for everyday words: "potato price" finds the price series
/// of potatoes although no indicator has that name, because the names of the dimension codes are
/// searched too. Plurals and common other words match (`dollar` finds USD, `forecast` finds
/// outlooks). `data.exact` is false when nothing has all the words and the nearest matches are
/// listed; `data.not_found` names the words the catalogue does not know at all. Each of
/// `data.series` has a `series` name that `/v2/series/compare` and `/v2/series/related` take.
#[utoipa::path(get, path = "/v2/search", tag = "answers", operation_id = "search", params(SearchParams),
    responses((status = 200, description = "What was found, best match first", body = Envelope<SearchResult>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed),
              (status = 500, response = InternalError)))]
async fn search_handler(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<SearchParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let limit = match given(p.limit) {
        None => None,
        Some(l) => match l.parse::<usize>() {
            Ok(n) if (1..=search::MAX_LIMIT).contains(&n) => Some(n),
            _ => {
                return Err(err(
                    &cat,
                    lanka_core::CoreError::coded(
                        ProblemCode::InvalidParameter,
                        format!("`limit` must be 1 to {}.", search::MAX_LIMIT),
                    )
                    .with_item(ProblemItem::new("limit", "out of range")),
                ));
            }
        },
    };
    let q = SearchQuery {
        q: required(&cat, "q", p.q)?,
        theme: given(p.theme),
        level: catalogue::parse_level("level", p.level.as_deref()).map_err(|e| err(&cat, e))?,
        class: catalogue::parse_choice("class", p.class.as_deref(), catalogue::INDICATOR_CLASSES)
            .map_err(|e| err(&cat, e))?,
        published: Published::default(),
        limit,
    };
    let found = search::search(&cat, &q);
    let mut next = Vec::new();
    if let [a, b, ..] = &found.series[..] {
        next.push(Link::new(
            "compare",
            format!("/v2/series/compare?a={}&b={}", a.series, b.series),
        ));
    }
    if let Some(i) = found.indicators.first() {
        next.push(Link::new("indicator", format!("/v2/indicators/{}", i.id)));
    }
    let meta = cat.meta_for(
        found
            .datasets
            .iter()
            .take(10)
            .map(|d| d.id.as_str())
            .chain(found.series.iter().map(|s| s.dataset.as_str())),
        next,
    );
    respond_cached(&headers, &uri, found, meta, CACHE_FLOATING)
}

// ───────────────────────────── /v2/series/compare ──────────────────────────

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SeriesCompareParams {
    /// One series: `indicator/dimension:code,…@area`, as `/v2/search` names it. Required.
    #[param(example = "fx.rate_monthly_avg/currency:USD")]
    pub a: Option<String>,
    /// The other series. Required.
    #[param(example = "econ.cpi.ccpi_index/coicop_group:food")]
    pub b: Option<String>,
    /// First period compared, e.g. `2019-01`; default: everything both have.
    #[param(example = "2019-01")]
    pub from: Option<String>,
    /// Last period compared.
    #[param(example = "2026-11")]
    pub to: Option<String>,
}

/// Compare two series over time
///
/// Whether two monthly, quarterly or yearly series move together. Compared is the change on the
/// same period of the year before (per cent; points for values that are percentages), because the
/// values of any two growing series look alike. `data.link` has Pearson's r, its 95 % range with
/// as many observations as the series are worth (neighbouring months repeat each other), and a
/// `strength` that is `none` when the range holds zero. `data.answer` says it in a sentence,
/// `data.pairs` are the points. Forecasts are left out; the finer series is averaged to the
/// coarser one. It never shows a cause. 400 `invalid_parameter` when a name fits several series
/// (they are listed in `errors[].valid`); 404 `not_in_coverage` with too little time in common.
#[utoipa::path(get, path = "/v2/series/compare", tag = "answers", operation_id = "compare_series", params(SeriesCompareParams),
    responses((status = 200, description = "The comparison", body = Envelope<SeriesComparison>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn compare_handler(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<SeriesCompareParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let (a, b) = (required(&cat, "a", p.a)?, required(&cat, "b", p.b)?);
    let (from, to) = (given(p.from), given(p.to));
    let c = relate::compare(&st.pool, &cat, &a, &b, from.as_deref(), to.as_deref())
        .await
        .map_err(|e| err(&cat, e))?;
    let next = [&c.a, &c.b]
        .map(|s| {
            Link::new(
                "related",
                format!("/v2/series/related?series={}", s.series.series),
            )
        })
        .to_vec();
    let meta = cat.meta_for(
        [c.a.series.dataset.as_str(), c.b.series.dataset.as_str()],
        next,
    );
    respond_cached(&headers, &uri, c, meta, CACHE_FLOATING)
}

// ───────────────────────────── /v2/series/related ──────────────────────────

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RelatedParams {
    /// A monthly series, named as in `/v2/series/compare`. Required.
    #[param(example = "price.wfp_median/commodity:wfp_potatoes_local,pricetype:retail")]
    pub series: Option<String>,
}

/// What moves with a series
///
/// The monthly series of prices, interest rates, exchange rates, trade and tourism whose yearly
/// changes move with those of `series`, closest first, at most 10. About 44 are tried, so a link
/// has to hold at 99 in 100 over at least 24 months. An empty list is a finding too: nothing
/// moves with it clearly. It never shows a cause.
#[utoipa::path(get, path = "/v2/series/related", tag = "answers", operation_id = "related_series", params(RelatedParams),
    responses((status = 200, description = "The related series", body = Envelope<Related>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn related_handler(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<RelatedParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let series = required(&cat, "series", p.series)?;
    let r = relate::related(&st.pool, &cat, &series)
        .await
        .map_err(|e| err(&cat, e))?;
    let next = r
        .related
        .first()
        .map(|x| {
            Link::new(
                "compare",
                format!(
                    "/v2/series/compare?a={}&b={}",
                    r.series.series, x.series.series
                ),
            )
        })
        .into_iter()
        .collect();
    let meta = cat.meta_for(
        std::iter::once(r.series.dataset.as_str())
            .chain(r.related.iter().map(|x| x.series.dataset.as_str())),
        next,
    );
    respond_cached(&headers, &uri, r, meta, CACHE_FLOATING)
}

// ───────────────────────────── /v2/guides ──────────────────────────────────

/// Guides and the rules every answer keeps to.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Guides {
    #[schema(value_type = Vec<String>)]
    pub rules: &'static [&'static str],
    #[schema(value_type = Vec<Guide>)]
    pub guides: &'static [Guide],
}

/// Guides to common questions
///
/// How to answer the questions people ask, from the data: what to read and why, how to work it
/// out, and what the data cannot tell. Written for AI assistants and people alike; a guide holds
/// no results.
#[utoipa::path(get, path = "/v2/guides", tag = "answers", operation_id = "guides", params(NoParams),
    responses((status = 200, description = "The guides", body = Envelope<Guides>),
              (status = 304, description = "Not modified"),
              (status = 400, response = BadRequest), (status = 405, response = MethodNotAllowed)))]
async fn guides_handler(
    State(st): State<AppState>,
    StrictQuery(_none): StrictQuery<NoParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let all = Guides {
        rules: RULES,
        guides: GUIDES,
    };
    let meta = cat.meta_for(std::iter::empty(), Vec::new());
    respond_cached(&headers, &uri, all, meta, CACHE_FLOATING)
}
