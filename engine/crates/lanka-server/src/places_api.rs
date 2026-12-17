//! Government linked to places (13 §2.5).
//!
//! | Route | Payload |
//! |---|---|
//! | `GET /v2/places/{pcode}/government` | a province, district or divisional secretariat: the holders of its gazetted offices today and over time, the gazettes about it by kind and year, and the bodies that issue them |
//! | `GET /v2/civic/portfolio-families/{family_key}/places` | the reverse: the provinces and districts a ministry's gazettes name |
//!
//! A person's place offices are part of `GET /v2/civic/persons/{key}`
//! (`place_offices`). Gazettes are served by title, number, date and kind
//! only (never body text), so the privacy rule of §1.5 cannot be broken
//! here. The ETag is a hash of the payload, like the other civic routes.

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Uri};
use axum::routing::get;
use lanka_core::civic_places::{self, FamilyPlaces, PlaceGovernment};
use lanka_core::envelope::Link;
use lanka_core::{CoreError, Envelope, Meta, ProblemCode, ProblemItem};
use utoipa::OpenApi;

use crate::openapi::{BadRequest, InternalError, MethodNotAllowed, NotFound, Unavailable};
use crate::{ApiError, ApiResult, AppState, CACHE_FLOATING, NoParams, StrictQuery};

#[derive(OpenApi)]
#[openapi(
    paths(place_government, family_places),
    tags((name = "places", description = "Government linked to places: office holders, gazettes and issuing bodies of a province, district or division"))
)]
pub struct PlacesDoc;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/places/{pcode}/government", get(place_government))
        .route(
            "/v2/civic/portfolio-families/{family_key}/places",
            get(family_places),
        )
}

/// A core error as a problem: a unit outside levels 1–3 is `not_in_coverage`.
fn fail(st: &AppState, e: CoreError) -> ApiError {
    let dv = st.catalog().data_version.clone();
    match e {
        CoreError::NotFound(m) if m.starts_with("government is linked") => {
            ApiError::code(ProblemCode::NotInCoverage, format!("{}.", capitalise(&m)))
                .with_item(ProblemItem::new("pcode", "not a level 1–3 unit"))
                .with_version(dv)
        }
        e => ApiError::from(e).with_version(dv),
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

fn meta(st: &AppState, next: Vec<Link>) -> Meta {
    let mut m = Meta::bare(st.catalog().data_version.clone());
    lanka_core::civic::gazette_meta(&mut m);
    m.next = next;
    m
}

/// Who governs a place
///
/// Who governs a place and what the government has said about it: the
/// Provincial Governor and Chief Secretary (today and over time, each term
/// with the gazette that prints it), the gazettes whose title names the place
/// (by kind and by year, the newest of each kind), and the bodies that issued
/// them. `pcode` is a province, district or divisional secretariat (levels 1
/// to 3). District and divisional secretaries are not appointed by gazette:
/// they are listed in `not_gazetted`, with no holder. 400 `invalid_parameter`
/// for a malformed p-code, 404 `unknown_area` for no such unit,
/// `not_in_coverage` for a unit of another level. The ETag is a hash of the
/// body (the record changes with the civic build, not with a data release).
#[utoipa::path(get, path = "/v2/places/{pcode}/government", tag = "places", operation_id = "place_government",
    params(("pcode" = String, Path, description = "Admin p-code of level 1 to 3.", example = "LK32"), NoParams),
    responses((status = 200, description = "The place's government", body = Envelope<PlaceGovernment>),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn place_government(
    State(st): State<AppState>,
    Path(pcode): Path<String>,
    StrictQuery(_none): StrictQuery<NoParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let Some(code) = civic_places::normalise_pcode(&pcode) else {
        return Err(ApiError::invalid_param(
            "pcode",
            format!("pcode: expected an admin p-code such as LK32, got {pcode:?}"),
        )
        .with_version(st.catalog().data_version.clone()));
    };
    let g = civic_places::place_government(&st.pool, &code)
        .await
        .map_err(|e| fail(&st, e))?;
    let next = vec![
        Link::new("gazettes", format!("/v2/gazettes?place={code}")),
        Link::new("area", format!("/v2/areas/{code}")),
    ];
    crate::collection::hashed(
        &headers,
        &uri,
        g,
        meta(&st, next),
        None,
        "places",
        CACHE_FLOATING,
    )
}

/// Places a ministry's gazettes name
///
/// The reverse of `/v2/places/{pcode}/government`: the provinces and districts
/// the gazettes of one ministry name (a ministry over its renames, `family_key`
/// of `/v2/civic/portfolio-families`), with counts. A gazette about a division
/// counts for its district and its province. 404 `not_found` for an unknown
/// family.
#[utoipa::path(get, path = "/v2/civic/portfolio-families/{family_key}/places", tag = "places", operation_id = "family_places",
    params(("family_key" = String, Path, description = "A ministry family key.", example = "lands"), NoParams),
    responses((status = 200, description = "The places and counts", body = Envelope<FamilyPlaces>),
              (status = 304, description = "Not modified (`If-None-Match`)"),
              (status = 400, response = BadRequest), (status = 404, response = NotFound),
              (status = 405, response = MethodNotAllowed), (status = 500, response = InternalError),
              (status = 503, response = Unavailable)))]
async fn family_places(
    State(st): State<AppState>,
    Path(family): Path<String>,
    StrictQuery(_none): StrictQuery<NoParams>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult {
    let f = civic_places::family_places(&st.pool, &family)
        .await
        .map_err(|e| fail(&st, e))?;
    crate::collection::hashed(
        &headers,
        &uri,
        f,
        meta(&st, Vec::new()),
        None,
        "places",
        CACHE_FLOATING,
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, RwLock};

    use axum::body::Body;
    use axum::http::StatusCode;
    use http_body_util::BodyExt;
    use lanka_core::Catalog;
    use sqlx::{Connection, Executor, PgConnection};
    use tower::ServiceExt;

    use super::*;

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
    ) -> (StatusCode, HeaderMap, serde_json::Value) {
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
        let json = serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
        (status, h, json)
    }

    #[tokio::test]
    async fn a_bad_pcode_is_refused_before_any_query_and_the_routes_are_documented() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(300))
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .expect("lazy pool");
        let app = crate::router(state(pool));
        let (status, _, body) = get(&app, "/v2/places/Matara/government", &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body["code"].is_string());
        let (status, _, body) = get(&app, "/v2/openapi.json", &[]).await;
        assert_eq!(status, StatusCode::OK);
        for p in [
            "/v2/places/{pcode}/government",
            "/v2/civic/portfolio-families/{family_key}/places",
        ] {
            assert!(
                body["paths"].get(p).is_some(),
                "{p} missing from the OpenAPI document"
            );
        }
    }

    /// The routes over a small database (gated like the other database tests).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_place_answers_who_governs_it_and_what_was_said_about_it() {
        let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
            eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
            return;
        };
        let db = format!("lanka_it_places_{}", std::process::id());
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
        let result = tokio::spawn(run_places(format!("{base}/{db}"))).await;
        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop)))
            .await
            .expect("drop");
        if let Err(e) = result {
            std::panic::resume_unwind(e.into_panic());
        }
    }

    type Doc = (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        bool,
        &'static [&'static str],
    );

    async fn run_places(url: String) {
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
            ("LK3221", 3, "Weligama", "වැලිගම", "LK32"),
            ("LK322105", 4, "Mirissa South", "මිරිස්ස දකුණ", "LK3221"),
            ("LK2", 1, "Central Province", "මධ්‍යම පළාත", "LK"),
        ] {
            q("INSERT INTO geo.units (code, scheme_id, level, name_en, name_si, parent_key, anc_keys)
               SELECT $1, 'admin', $2, $3, $4, p.key, p.anc_keys || p.key FROM geo.units p WHERE p.code = $5")
                .bind(code).bind(level).bind(en).bind(si).bind(parent)
                .execute(&pool).await.expect("unit");
        }
        // (id, date, title, kind, body_searchable, place codes)
        let docs: [Doc; 7] = [
            (
                "gze-2382-21",
                "2024-05-02",
                "Presidential Secretariat - Appointed Hon. Provincial Governors",
                "appointments",
                true,
                &[],
            ),
            (
                "gze-2403-05",
                "2024-09-23",
                "Presidential Secretariat - Hon. Governors have resigned",
                "appointments",
                true,
                &[],
            ),
            (
                "gze-2477-39",
                "2026-02-26",
                "Presidential Secretariat - Appointed the Governor of the Southern Province",
                "appointments",
                true,
                &["LK3"],
            ),
            (
                "gze-2500-01",
                "2026-07-01",
                "Land Acquisition - Mirissa, Weligama D/S Division, Matara District",
                "land_acquisition",
                false,
                &["LK3", "LK32", "LK3221"],
            ),
            (
                "gze-2300-05",
                "2023-03-01",
                "Land Title Settlement Department - Notice, Matara District",
                "land_title_settlement",
                false,
                &["LK3", "LK32"],
            ),
            (
                "gze-2100-07",
                "2019-01-10",
                "Ministry of Lands - Vesting Order, Weligama D/S Division",
                "other",
                true,
                &["LK3", "LK32", "LK3221"],
            ),
            (
                "gze-2450-02",
                "2025-08-01",
                "Ministry of Land and Irrigation - Vesting Order, Matara District",
                "other",
                true,
                &["LK3", "LK32"],
            ),
        ];
        for (id, date, title, kind, searchable, codes) in docs {
            let (number, sub) = id.trim_start_matches("gze-").split_once('-').expect("id");
            q("INSERT INTO docs.documents (doc_id, collection, number, sub_number, issued_on, title, upstream_id, meta_hash,
                                           kind, body_searchable, place_codes, places)
               VALUES ($1, 'lk-gazette-extraordinary', $2, $3, $4::date, jsonb_build_object('en', $5::text, 'si', $5::text, 'ta', $5::text),
                       $1, 'h', $6, $7, $8, '[]'::jsonb)")
                .bind(id).bind(number).bind(sub).bind(date).bind(title).bind(kind).bind(searchable)
                .bind(codes.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>())
                .execute(&pool).await.expect("document");
        }
        // a body text that must never be served from here
        q("INSERT INTO docs.files (doc_id, lang, upstream_path, status, text_status, search_excerpt)
           VALUES ('gze-2100-07', 'en', 'p/x.pdf', 'ok', 'text', 'the land of Mr Perera of Mirissa')")
            .execute(&pool).await.expect("file");
        // the ministry of lands under two names is one family
        q("INSERT INTO civic.portfolio_families (portfolio_key, family_key, label, first_seen, last_seen) VALUES
             ('lands', 'lands', 'Lands', '2015-09-21', '2024-11-24'),
             ('land-and-irrigation', 'lands', 'Land and Irrigation', '2024-11-25', NULL)")
            .execute(&pool).await.expect("families");
        q("INSERT INTO civic.gazette_issuers (doc_id, title_hash, issuer, issuer_key, body_kind, portfolio_key, family_key, entity_key) VALUES
             ('gze-2382-21', 'h', 'Presidential Secretariat', 'presidential-secretariat', 'presidential_secretariat', NULL, NULL, NULL),
             ('gze-2477-39', 'h', 'Presidential Secretariat', 'presidential-secretariat', 'presidential_secretariat', NULL, NULL, NULL),
             ('gze-2500-01', 'h', NULL, NULL, NULL, NULL, NULL, NULL),
             ('gze-2300-05', 'h', 'Land Title Settlement Department', 'land-title-settlement-department', 'department', NULL, NULL, 'department-of-land-title-settlement'),
             ('gze-2100-07', 'h', 'Ministry of Lands', 'ministry-of-lands', 'ministry', 'lands', 'lands', NULL),
             ('gze-2450-02', 'h', 'Ministry of Land and Irrigation', 'ministry-of-land-and-irrigation', 'ministry', 'land-and-irrigation', 'lands', NULL)")
            .execute(&pool).await.expect("issuers");
        q("INSERT INTO civic.persons (person_key, name, short_name) VALUES ('lakshman-yapa-abeywardena', 'Lakshman Yapa Abeywardena', 'L. Abeywardena')")
            .execute(&pool).await.expect("person");
        q("INSERT INTO civic.place_tenures (office_kind, pcode, seq, name, person_key, valid_from, valid_to, end_known, ended_by,
                                           evidence_doc, evidence_page, evidence_quote, end_evidence_doc, end_evidence_page) VALUES
             ('governor', 'LK3', 1, 'William Wijesinghe Gamage', NULL, NULL, '2024-05-02', true, 'resigned', NULL, NULL, NULL, 'gze-2382-21', 1),
             ('governor', 'LK3', 2, 'Lakshman Yapa Abeywardana', 'lakshman-yapa-abeywardena', '2024-05-02', '2024-09-22', true, 'resigned',
                'gze-2382-21', 1, 'has appointed following persons as Hon. Provincial Governors', 'gze-2403-05', 1),
             ('governor', 'LK3', 3, 'Susiripala Manawadu', NULL, '2026-02-24', NULL, true, NULL, 'gze-2477-39', 1, 'has appointed Mr. Susiripala Manawadu', NULL, NULL),
             ('chief_secretary', 'LK3', 1, 'Chandima C. Muhandiramge', NULL, '2025-12-19', NULL, true, NULL, 'gze-2477-39', 1, NULL, NULL, NULL),
             ('governor', 'LK2', 1, 'Somebody Else', NULL, '2024-09-25', NULL, true, NULL, 'gze-2403-05', 1, NULL, NULL, NULL)")
            .execute(&pool).await.expect("tenures");

        let app = crate::router(state(pool.clone()));

        // a district: the offices are its province's
        let (status, headers, body) = get(&app, "/v2/places/lk32/government", &[]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(headers.get("etag").is_some() && headers.get("cache-control").is_some());
        let p = &body["data"];
        assert_eq!(p["place"]["pcode"], "LK32");
        assert_eq!(p["place"]["name_si"], "මාතර දිස්ත්‍රික්කය");
        assert_eq!(p["ancestors"][0]["pcode"], "LK3");
        assert_eq!(p["not_gazetted"], serde_json::json!(["district_secretary"]));
        let offices = p["offices"].as_array().expect("offices");
        assert_eq!(offices.len(), 2);
        assert_eq!(offices[0]["office_kind"], "governor");
        assert_eq!(offices[0]["scope"], "ancestor");
        assert_eq!(offices[0]["place"]["pcode"], "LK3");
        assert_eq!(offices[0]["holder"]["name"], "Susiripala Manawadu");
        assert_eq!(offices[0]["holder"]["evidence"]["number"], "2477/39");
        let terms = offices[0]["terms"].as_array().expect("terms");
        assert_eq!(terms.len(), 3);
        assert_eq!(terms[1]["person_key"], "lakshman-yapa-abeywardena");
        assert_eq!(terms[1]["ended_by"], "resigned");
        assert_eq!(terms[1]["end_evidence"]["doc_id"], "gze-2403-05");
        // the start that is not in the archive stays unknown
        assert_eq!(terms[2]["from"], serde_json::Value::Null);
        assert_eq!(terms[2]["to"], "2024-05-02");
        assert_eq!(offices[1]["office_kind"], "chief_secretary");

        // gazettes: by kind, by year with the gaps, the newest of each kind
        let g = &p["gazettes"];
        assert_eq!(g["total"], 4);
        assert_eq!(g["restricted"], 2);
        assert_eq!(g["search"], "/v2/gazettes?place=LK32");
        let kinds: Vec<(String, i64, bool)> = g["by_kind"]
            .as_array()
            .expect("kinds")
            .iter()
            .map(|k| {
                (
                    k["kind"].as_str().unwrap_or_default().to_owned(),
                    k["count"].as_i64().unwrap_or(0),
                    k["restricted"].as_bool().unwrap_or(false),
                )
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("other".to_owned(), 2, false),
                ("land_acquisition".to_owned(), 1, true),
                ("land_title_settlement".to_owned(), 1, true),
            ]
        );
        let years: Vec<(i64, i64)> = g["by_year"]
            .as_array()
            .expect("years")
            .iter()
            .map(|y| {
                (
                    y["year"].as_i64().unwrap_or(0),
                    y["count"].as_i64().unwrap_or(0),
                )
            })
            .collect();
        assert_eq!(
            years,
            vec![
                (2019, 1),
                (2020, 0),
                (2021, 0),
                (2022, 0),
                (2023, 1),
                (2024, 0),
                (2025, 1),
                (2026, 1)
            ]
        );
        assert_eq!(g["recent"][0]["doc_id"], "gze-2500-01");
        assert_eq!(g["recent"][0]["restricted"], true);
        // the publisher's copy of the English title is not a Sinhala title
        assert_eq!(g["recent"][0]["title_si"], serde_json::Value::Null);
        // title, number, date and kind only: no body text anywhere
        assert!(!body.to_string().contains("Perera"));

        // the bodies: the ministry under two names is one, with its newest heading
        let i = &p["issuers"];
        assert_eq!(i["named"], 3);
        assert_eq!(i["items"][0]["key"], "family:lands");
        assert_eq!(i["items"][0]["count"], 2);
        assert_eq!(i["items"][0]["label"], "Ministry of Land and Irrigation");
        assert_eq!(i["items"][0]["portfolio_key"], "land-and-irrigation");
        assert_eq!(i["items"][0]["at"], "2025-08-01");
        assert_eq!(
            i["items"][1]["key"],
            "entity:department-of-land-title-settlement"
        );
        assert_eq!(
            i["items"][1]["entity_key"],
            "department-of-land-title-settlement"
        );

        // a province holds the offices itself; a division names two offices that are not gazetted
        let (_, _, body) = get(&app, "/v2/places/LK3/government", &[]).await;
        assert_eq!(body["data"]["offices"][0]["scope"], "self");
        assert_eq!(body["data"]["not_gazetted"], serde_json::json!([]));
        assert_eq!(body["data"]["gazettes"]["total"], 5);
        let (_, _, body) = get(&app, "/v2/places/LK3221/government", &[]).await;
        assert_eq!(body["data"]["offices"][0]["place"]["pcode"], "LK3");
        assert_eq!(
            body["data"]["not_gazetted"],
            serde_json::json!(["divisional_secretary", "district_secretary"])
        );
        assert_eq!(body["data"]["gazettes"]["total"], 2);

        // unknown units and levels without links are 404 with their own
        // codes; a conditional request is a 304
        for (uri, want, code) in [
            (
                "/v2/places/LK99/government",
                StatusCode::NOT_FOUND,
                "unknown_area",
            ),
            (
                "/v2/places/LK322105/government",
                StatusCode::NOT_FOUND,
                "not_in_coverage",
            ),
            (
                "/v2/places/LK/government",
                StatusCode::BAD_REQUEST,
                "invalid_parameter",
            ),
            (
                "/v2/places/LK32/government?at=2024-01-01",
                StatusCode::BAD_REQUEST,
                "unknown_parameter",
            ),
            (
                "/v2/civic/portfolio-families/nope/places",
                StatusCode::NOT_FOUND,
                "not_found",
            ),
        ] {
            let (status, _, body) = get(&app, uri, &[]).await;
            assert_eq!(status, want, "{uri}");
            assert_eq!(body["code"], code, "{uri}: {body}");
        }
        let etag = headers
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .expect("etag")
            .to_owned();
        // (the same URL: `links.self` is part of the body)
        let (status, _, _) = get(
            &app,
            "/v2/places/lk32/government",
            &[("if-none-match", &etag)],
        )
        .await;
        assert_eq!(status, StatusCode::NOT_MODIFIED);

        // the reverse: where a ministry acts
        let (status, _, body) = get(&app, "/v2/civic/portfolio-families/lands/places", &[]).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let f = &body["data"];
        assert_eq!(
            (f["gazettes"].as_i64(), f["placed"].as_i64()),
            (Some(2), Some(2))
        );
        assert_eq!(
            (f["first_year"].as_i64(), f["last_year"].as_i64()),
            (Some(2019), Some(2025))
        );
        let places: Vec<(&str, i64)> = f["places"]
            .as_array()
            .expect("places")
            .iter()
            .map(|x| {
                (
                    x["pcode"].as_str().unwrap_or_default(),
                    x["count"].as_i64().unwrap_or(0),
                )
            })
            .collect();
        assert_eq!(places, vec![("LK32", 2), ("LK3", 2)]);
        let (status, _, _) = get(&app, "/v2/civic/portfolio-families/nothing/places", &[]).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // the reverse: a person's place offices
        let offices = lanka_core::civic_places::person_places(&pool, "lakshman-yapa-abeywardena")
            .await
            .expect("person places");
        assert_eq!(offices.len(), 1);
        assert_eq!(offices[0].place.pcode, "LK3");
        assert_eq!(offices[0].office_kind, "governor");
    }
}
