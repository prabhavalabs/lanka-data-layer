//! Bulk unit lists and unit geometry.
//!
//! | Route | Payload |
//! |---|---|
//! | `GET /v2/areas?level=&parent=&q=&cursor=&limit=` | the admin units (geographic areas): codes, names (en/si/ta), parent, centroid `[lon, lat]`, area; a cursor-paged collection ordered by code |
//! | `GET /v2/units?…` | the same resource under its older name |
//! | `GET /v2/areas/{pcode}/geometry?simplify=&format=` | one GeoJSON Feature (≤ 6 decimals); `format=geojson` = bare Feature |
//! | `GET /v2/units/{pcode}/geometry?…` | the same |
//!
//! All read the reference boundary set; `meta` cites the boundary dataset,
//! so the ETag changes with the release and the boundary dsv. The area
//! profile `GET /v2/areas/{pcode}` lives in `lib.rs`.

use crate::StrictQuery;
use crate::collection;
use crate::openapi::{
    BadRequest, InternalError, MethodNotAllowed, NotAcceptable, NotFound, Unavailable,
};
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Uri};
use axum::routing::get;
use lanka_core::envelope::{Link, PageMeta};
use lanka_core::geo_units::{
    self, Simplify, UNITS_DEFAULT_LIMIT, UNITS_MAX_LIMIT, UnitGeometry, UnitItem, UnitsQuery,
};
use lanka_core::http::page_limit;
use lanka_core::{CoreError, Envelope};
use serde::Deserialize;
use utoipa::{IntoParams, OpenApi};

use crate::{ApiError, ApiResult, AppState, respond};

#[derive(OpenApi)]
#[openapi(
    paths(areas_list, units_list, area_geometry, unit_geometry),
    tags((name = "areas"))
)]
pub struct UnitsDoc;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/areas", get(areas_list))
        .route("/v2/areas/{pcode}/geometry", get(area_geometry))
        .route("/v2/units", get(units_list))
        .route("/v2/units/{pcode}/geometry", get(unit_geometry))
}

/// A core error as a problem; a 400 whose message starts with a parameter
/// name names that parameter in `errors[]`.
fn err(st: &AppState, e: CoreError) -> ApiError {
    let dv = st.catalog().data_version.clone();
    let e = match e {
        CoreError::BadRequest(m) => {
            match ["level", "parent", "simplify", "cursor", "limit"]
                .iter()
                .find(|p| m.starts_with(**p))
            {
                Some(p) => ApiError::invalid_param(p, m.to_string()),
                None => ApiError::from(CoreError::BadRequest(m)),
            }
        }
        e => ApiError::from(e),
    };
    e.with_version(dv)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UnitsParams {
    /// Admin level, 0 (country) … 4 (GN division). Without it, every level.
    #[param(minimum = 0, maximum = 4, example = 2)]
    pub level: Option<i16>,
    /// Any ancestor p-code: only units below it (`LK1`, `LK1103`). With `level`, it must be above
    /// that level. An unknown code is 404 `unknown_area`.
    #[param(example = "LK1")]
    pub parent: Option<String>,
    /// Case-insensitive substring of a unit's name (English, Sinhala or Tamil) or code.
    #[param(example = "Colombo")]
    pub q: Option<String>,
    /// Opaque cursor from `links.next`.
    #[param(example = "AAAAAAAAAAAiTEsxMSI")]
    pub cursor: Option<String>,
    /// Page size, 1–20000 (default 2000): every GN division fits in one page at the maximum.
    #[param(default = 2000, minimum = 1, maximum = 20000, example = 2000)]
    pub limit: Option<i64>,
}

/// The unit list behind `/v2/areas` and `/v2/units`.
async fn list(st: AppState, p: UnitsParams, headers: HeaderMap, uri: Uri) -> ApiResult {
    let cat = st.catalog();
    let dv = || cat.data_version.clone();
    let max = u32::try_from(UNITS_MAX_LIMIT).unwrap_or(20_000);
    let def = u32::try_from(UNITS_DEFAULT_LIMIT).unwrap_or(2_000);
    let limit = page_limit(p.limit, def, max).map_err(|e| e.with_version(dv()))?;
    let after: Option<String> = crate::decode_cursor(&uri, p.cursor.as_deref())?;
    let q = UnitsQuery {
        level: p.level.unwrap_or(0),
        any_level: p.level.is_none(),
        parent: p.parent,
        q: p.q,
        cursor: after,
        limit: Some(i64::from(limit)),
    };
    let list = geo_units::units(&st.pool, &cat, &q)
        .await
        .map_err(|e| err(&st, e))?;
    let next = list
        .next_cursor
        .as_ref()
        .map(|c| crate::encode_cursor(&uri, c));
    let pm = PageMeta::new(
        limit,
        list.units.len(),
        u64::try_from(list.total).ok(),
        next,
    );
    let related = list
        .units
        .first()
        .map(|u| {
            vec![Link::new(
                "geometry",
                format!("/v2/areas/{}/geometry?simplify=display", u.pcode),
            )]
        })
        .unwrap_or_default();
    let meta = cat.meta_for(cat.boundary_dataset(), related);
    crate::respond_page(&headers, &uri, list.units, meta, pm, crate::CACHE_FLOATING)
}

/// Geographic areas
///
/// The admin units (geographic areas) of the reference boundary set: p-code, level, parent, names
/// in English, Sinhala and Tamil, centroid `[lon, lat]` (a point on the surface, 6 decimals) and
/// area in km². Filter by `level`, by an ancestor (`parent`) and by name (`q`). A cursor-paged
/// collection ordered by code; `meta.page.total` is the number of matching units. The same resource
/// as `/v2/units`. A unit's profile is `/v2/areas/{pcode}`, its boundary
/// `/v2/areas/{pcode}/geometry`.
#[utoipa::path(get, path = "/v2/areas", tag = "areas", operation_id = "areas", params(UnitsParams),
    responses((status = 200, description = "A page of areas", body = Envelope<Vec<UnitItem>>),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn areas_list(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<UnitsParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    list(st, p, headers, uri).await
}

/// Admin units
///
/// The same resource as `/v2/areas` (its older name): the admin units of the reference boundary
/// set, as a cursor-paged collection ordered by code, with the same parameters.
#[utoipa::path(get, path = "/v2/units", tag = "areas", operation_id = "units", params(UnitsParams),
    responses((status = 200, description = "A page of units", body = Envelope<Vec<UnitItem>>),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn units_list(
    State(st): State<AppState>,
    StrictQuery(p): StrictQuery<UnitsParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    list(st, p, headers, uri).await
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct GeometryParams {
    /// `full` (default) | `display` (stored, 0.0005° ≈ 55 m) | `coarse` (0.005°) |
    /// a tolerance in degrees, `0 < t ≤ 0.1` (`ST_SimplifyPreserveTopology`).
    #[param(default = "full", example = "display")]
    pub simplify: Option<String>,
    /// `json` (default): the envelope with the Feature in `data`; `geojson`: the bare Feature as
    /// `application/geo+json` (also `Accept: application/geo+json`). Anything else is 406.
    #[param(default = "json", example = "geojson")]
    pub format: Option<String>,
}

async fn geometry(
    st: AppState,
    pcode: String,
    p: GeometryParams,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let cat = st.catalog();
    let fmt = collection::negotiate(
        p.format.as_deref(),
        &headers,
        &[
            ("json", "application/json"),
            ("geojson", collection::GEOJSON),
        ],
    )
    .map_err(|e| e.with_version(cat.data_version.clone()))?;
    let code = crate::parse_pcode(&cat, &pcode)?;
    let simplify = Simplify::parse(p.simplify.as_deref()).map_err(|e| err(&st, e))?;
    let f = geo_units::unit_geometry(&st.pool, &cat, code.as_str(), simplify)
        .await
        .map_err(|e| err(&st, e))?;
    let meta = cat.meta_for(
        cat.boundary_dataset(),
        vec![Link::new("area", format!("/v2/areas/{}", f.id))],
    );
    if fmt == "geojson" {
        let described = cat.boundary_dataset().map(|d| format!("/v2/datasets/{d}"));
        return collection::bare(
            &headers,
            &uri,
            serde_json::to_vec(&f).map_err(ApiError::internal)?,
            collection::GEOJSON,
            &meta,
            None,
            described.as_deref(),
        );
    }
    respond(&headers, &uri, f, meta)
}

/// Area boundary
///
/// One admin unit's boundary from the reference boundary set as a GeoJSON Feature (`id` = p-code,
/// `bbox`, MultiPolygon with ≤ 6 decimals), optionally simplified. `format=geojson` returns the
/// bare Feature with `Link: </v2/datasets/{boundary dataset}>; rel="describedby"`. 404
/// `unknown_area` for a code that is not a unit.
#[utoipa::path(get, path = "/v2/areas/{pcode}/geometry", tag = "areas", operation_id = "area_geometry",
    params(("pcode" = String, Path, description = "p-code of any level.", example = "LK11"), GeometryParams),
    responses((status = 200, description = "The boundary",
               content((Envelope<UnitGeometry> = "application/json"), (UnitGeometry = "application/geo+json"))),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 406, response = NotAcceptable),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn area_geometry(
    State(st): State<AppState>,
    Path(pcode): Path<String>,
    StrictQuery(p): StrictQuery<GeometryParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    geometry(st, pcode, p, headers, uri).await
}

/// Unit boundary
///
/// The same as `/v2/areas/{pcode}/geometry`: one admin unit's boundary as a GeoJSON Feature.
#[utoipa::path(get, path = "/v2/units/{pcode}/geometry", tag = "areas", operation_id = "unit_geometry",
    params(("pcode" = String, Path, description = "p-code of any level.", example = "LK1103005"), GeometryParams),
    responses((status = 200, description = "The boundary",
               content((Envelope<UnitGeometry> = "application/json"), (UnitGeometry = "application/geo+json"))),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 406, response = NotAcceptable),
              (status = 500, response = InternalError), (status = 503, response = Unavailable)))]
async fn unit_geometry(
    State(st): State<AppState>,
    Path(pcode): Path<String>,
    StrictQuery(p): StrictQuery<GeometryParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    geometry(st, pcode, p, headers, uri).await
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use crate::collection::fixture::{self, follow, get, json};

    fn codes(pages: &[serde_json::Value]) -> Vec<String> {
        pages
            .iter()
            .flat_map(|p| p.as_array().expect("page").iter())
            .map(|u| u["pcode"].as_str().expect("pcode").to_owned())
            .collect()
    }

    /// `/v2/areas` (= `/v2/units`) over a small database: paging, filters,
    /// specific errors and the geometry alias.
    #[tokio::test(flavor = "multi_thread")]
    async fn areas_are_a_paged_collection() {
        fixture::with_db("areas", |pool| async move {
            let cat = fixture::seed(&pool).await;
            let app = crate::router(fixture::state(pool, cat, Default::default()));

            // every level with a boundary (the fixture's country has none),
            // ordered by code, two a page to the end
            let pages = follow(&app, "/v2/areas?limit=2").await;
            assert_eq!(pages.len(), 3);
            assert_eq!(codes(&pages), ["LK1", "LK11", "LK12", "LK2", "LK21"]);
            let (s, h, b) = get(&app, "/v2/areas?level=2&limit=2").await;
            assert_eq!(s, StatusCode::OK);
            let v = json(&b);
            assert_eq!(v["meta"]["page"]["total"], 3);
            assert_eq!(h["x-total-count"], "3");
            assert_eq!(v["data"][0]["name_en"], "Colombo");
            assert_eq!(v["data"][0]["parent"], "LK1");
            assert_eq!(v["data"][0]["centroid"], serde_json::json!([79.86, 6.93]));
            assert!(v["data"][0].get("units").is_none());
            // /v2/units is the same resource
            let (_, _, b2) = get(&app, "/v2/units?level=2&limit=2").await;
            assert_eq!(json(&b2)["data"], v["data"]);
            // a cursor is bound to its path and filters
            let next = v["links"]["next"].as_str().expect("next");
            let (s, _, b) = get(&app, &next.replace("level=2", "level=1")).await;
            assert_eq!(
                (s, json(&b)["code"].as_str()),
                (StatusCode::BAD_REQUEST, Some("invalid_cursor"))
            );
            // below a parent (any level), and by name
            let pages = follow(&app, "/v2/areas?parent=LK1").await;
            assert_eq!(codes(&pages), ["LK11", "LK12"]);
            let pages = follow(&app, "/v2/areas?q=kandy").await;
            assert_eq!(codes(&pages), ["LK21"]);
            let pages = follow(&app, "/v2/units?level=1&q=LK2").await;
            assert_eq!(codes(&pages), ["LK2"]);
            // specific codes
            let (s, _, b) = get(&app, "/v2/areas?parent=LK9").await;
            assert_eq!(
                (s, json(&b)["code"].as_str()),
                (StatusCode::NOT_FOUND, Some("unknown_area"))
            );
            let (s, _, b) = get(&app, "/v2/areas/LK99/geometry").await;
            assert_eq!(
                (s, json(&b)["code"].as_str()),
                (StatusCode::NOT_FOUND, Some("unknown_area"))
            );
            // the geometry alias, enveloped and bare
            let (s, _, b) = get(&app, "/v2/areas/LK11/geometry").await;
            assert_eq!(s, StatusCode::OK);
            let v = json(&b);
            assert_eq!(v["data"]["type"], "Feature");
            assert_eq!(v["data"]["id"], "LK11");
            let (s, h, b) = get(&app, "/v2/areas/LK11/geometry?format=geojson").await;
            assert_eq!(s, StatusCode::OK);
            assert_eq!(h["content-type"], "application/geo+json");
            assert!(
                h["link"]
                    .to_str()
                    .is_ok_and(|l| l.contains("rel=\"describedby\""))
            );
            assert_eq!(json(&b)["type"], "Feature");
            let (_, _, b2) = get(&app, "/v2/units/LK11/geometry?format=geojson").await;
            assert_eq!(json(&b2), json(&b));
        })
        .await;
    }
}
