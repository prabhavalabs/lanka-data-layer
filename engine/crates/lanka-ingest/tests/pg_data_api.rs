//! The data and query endpoints of REST v2 over a real PostGIS (06 §2.1):
//! `/v2/compare`, `/v2/data` (filters, paging to the end, CSV and Parquet),
//! `POST /v2/query`, `/v2/aggregate`, `/v2/lookup` (every kind), pinned
//! releases (`/v2/r/{data_version}/…`), `Link: rel="permalink"` and `as_of`.
//!
//! The fixture is published through the real pipeline (registry sync, admin
//! units, observations, features, release trains) into a throwaway database.
//! Gated like `pg_integration.rs`:
//!   LANKA_TEST_DATABASE_URL=postgres://lanka:…@127.0.0.1:55432/postgres cargo test -p lanka-ingest --test pg_data_api

use std::path::PathBuf;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
use bytes::Bytes;
use lanka_core::{Basis, Flags, Method, Profile, Status};
use lanka_ingest::Registry;
use lanka_ingest::connector::{AdminUnitIn, BoundarySet, FeatureIn, ObsRow};
use lanka_ingest::features::{FeatureStageInput, load_coverage, publish_features};
use lanka_ingest::geo_load::publish_admin_units;
use lanka_ingest::publish::{self, PublishResult, StageInput, publish_observations};
use lanka_ingest::run::RunTracker;
use lanka_ingest::train::run_train;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use serde_json::{Value, json};
use sqlx::{Connection, Executor, PgConnection, PgPool};
use tower::ServiceExt;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

const PROFILE: &str = r#"
id: zz
name: { en: Testland }
iso3166: { alpha2: ZZ, alpha3: ZZZ }
site: { base_url: https://example.org }
languages: [en]
timezone: UTC
currency: XXX
grid: { lat_max: 10.0, lon_min: 79.4, step_deg: 0.001, rows: 4200, cols: 2700 }
admin:
  scheme: admin
  pcode_pattern: "^ZZ[0-9]*$"
  root_code: ZZ
  levels:
    - { level: 0, digits: 0, name: { en: Country } }
    - { level: 1, digits: 1, name: { en: Region } }
    - { level: 2, digits: 2, name: { en: District } }
  reference_boundary_set: da-set
  boundary_dataset: da-geo
metric_crs: EPSG:4326
calendars: { fiscal: { start_month: 1 }, agri: { start_month: 1 } }
schemes: []
"#;

fn fixture() -> (PathBuf, Profile) {
    let dir = std::env::temp_dir().join(format!("lanka-da-registry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for d in ["schema", "sources", "datasets", "codelists"] {
        std::fs::create_dir_all(dir.join(d)).expect("mkdir");
    }
    for f in [
        "source.schema.json",
        "dataset.schema.json",
        "codelist.schema.json",
        "units.schema.json",
        "profile.schema.json",
    ] {
        std::fs::copy(
            repo_root().join("registry/schema").join(f),
            dir.join("schema").join(f),
        )
        .expect("copy schema");
    }
    std::fs::write(
        dir.join("units.yaml"),
        "units:\n  - { code: '{thing}', label: things, kind: count }\n  - { code: '%', label: percent, kind: ratio }\n",
    )
    .expect("units");
    std::fs::copy(
        repo_root().join("registry/codelists/sex.yaml"),
        dir.join("codelists/sex.yaml"),
    )
    .expect("codelist");
    std::fs::write(
        dir.join("sources/da-src.yaml"),
        "id: da-src\npublisher: Test\ntitle: Data source\nhomepage: https://example.org\n\
         access: {method: api, endpoint: https://example.org, auth: none}\n\
         licence: {id: cc-by-4.0, status: open}\ncadence: {frequency: annual}\n\
         geo: {levels: [national, adm2], join: pcode}\nthemes: [ECON]\n\
         datasets: [da-a, da-geo, da-day, da-month, geonames-postal-codes]\n\
         priority: P3\neffort: S\nstatus: active\n",
    )
    .expect("source");
    std::fs::write(
        dir.join("datasets/da-a.yaml"),
        "id: da-a\ntitle: Data fixture\ndescription: Counts and a rate.\nsource_ids: [da-src]\n\
         indicators:\n\
         \x20 - {id: da.count, label: Count, unit: '{thing}', measure_type: count, aggregation: sum,\n\
         \x20     class: official, dims: [sex], geo_levels: [national, adm2], period_type: year}\n\
         \x20 - {id: da.rate, label: Rate, unit: '%', measure_type: rate, aggregation: none,\n\
         \x20     class: official, dims: [sex], geo_levels: [adm2], period_type: year}\n\
         time_coverage: {from: 2020}\nmethod: Fixture.\nlimits: [Not real data.]\npublication_class: A\n",
    )
    .expect("dataset");
    std::fs::write(
        dir.join("datasets/da-day.yaml"),
        "id: da-day\ntitle: Daily fixture\ndescription: Many rows.\nsource_ids: [da-src]\n\
         indicators:\n\
         \x20 - {id: da.daily, label: Daily, unit: '{thing}', measure_type: count, aggregation: sum,\n\
         \x20     class: official, dims: [], geo_levels: [adm2], period_type: day}\n\
         time_coverage: {from: 2020}\nmethod: Fixture.\nlimits: [Not real data.]\npublication_class: A\n",
    )
    .expect("daily");
    std::fs::write(
        dir.join("datasets/da-month.yaml"),
        "id: da-month\ntitle: Monthly fixture\ndescription: Two that follow each other and one that does not.\nsource_ids: [da-src]\n\
         indicators:\n\
         \x20 - {id: da.price, label: Market price, unit: '{thing}', measure_type: mean, aggregation: none,\n\
         \x20     class: official, dims: [sex], geo_levels: [national], period_type: month}\n\
         \x20 - {id: da.two, label: Two dimensions, unit: '{thing}', measure_type: count, aggregation: none,\n\
         \x20     class: official, dims: [sex, {id: who, codelist: sex}], geo_levels: [national], period_type: year}\n\
         time_coverage: {from: 2019}\nmethod: Fixture.\nlimits: [Not real prices.]\npublication_class: A\n",
    )
    .expect("monthly");
    std::fs::write(
        dir.join("datasets/da-geo.yaml"),
        "id: da-geo\ntitle: Fixture boundaries\ndescription: Fixture admin units.\nsource_ids: [da-src]\n\
         indicators: []\ntime_coverage: {}\nmethod: Fixture.\nlimits: [Squares.]\npublication_class: A\n\
         kind: boundaries\n",
    )
    .expect("geo");
    std::fs::write(
        dir.join("datasets/geonames-postal-codes.yaml"),
        "id: geonames-postal-codes\ntitle: Postal codes\ndescription: Fixture postal points.\nsource_ids: [da-src]\n\
         indicators: []\ntime_coverage: {}\nmethod: Fixture.\nlimits: [Not real.]\npublication_class: A\n\
         kind: features\nfields:\n- {name: postal_code, type: string}\n",
    )
    .expect("postal");
    let p = dir.join("profile.yaml");
    std::fs::write(&p, PROFILE).expect("profile");
    let profile = Profile::load(&p).expect("profile");
    (dir, profile)
}

fn square(x0: f64, y0: f64, d: f64) -> Box<serde_json::value::RawValue> {
    serde_json::value::to_raw_value(&json!({"type": "Polygon",
        "coordinates": [[[x0, y0], [x0 + d, y0], [x0 + d, y0 + d], [x0, y0 + d], [x0, y0]]]}))
    .expect("raw")
}

fn unit(
    code: &str,
    level: i16,
    parent: Option<&str>,
    g: Box<serde_json::value::RawValue>,
) -> AdminUnitIn {
    AdminUnitIn {
        pcode: code.into(),
        level,
        name_en: format!("Unit {code}"),
        name_si: Some(format!("ඒකකය {code}")),
        name_ta: None,
        parent_pcode: parent.map(Into::into),
        geometry: g,
        artifact: 0,
    }
}

fn obs(ind: &str, geo: &str, period: &str, dims: &str, v: f64) -> ObsRow {
    ObsRow {
        indicator_id: ind.into(),
        geo_code: geo.into(),
        period: period.into(),
        dims: dims.into(),
        value: Some(v),
        lo: None,
        hi: None,
        basis: Basis::Reported,
        status: Status::Normal,
        flags: Flags::EMPTY,
        artifact: 0,
        prov: None,
        locator: json!({"sheet": "T1"}),
        verbatim: Some(format!("{v}")),
        method: Method::SheetCell,
        confidence: Some(1.0),
    }
}

fn postal(code: &str, place: &str, lon: f64, lat: f64) -> FeatureIn {
    let mut attrs = serde_json::Map::new();
    attrs.insert("postal_code".into(), json!(code));
    FeatureIn {
        key: format!("postal/{code}/{place}"),
        kind: "postal_code".into(),
        name_en: Some(place.into()),
        name_si: None,
        name_ta: None,
        geometry: format!(r#"{{"type":"Point","coordinates":[{lon:.6},{lat:.6}]}}"#),
        rep: [lon, lat],
        attrs,
        flags: Flags::EMPTY,
        entity_id: None,
        artifact: 0,
        prov: None,
    }
}

async fn release(pool: &PgPool, mut r: PublishResult) -> PublishResult {
    if r.outcome == "in_review" {
        r = publish::approve(pool, &r.dsv, "it", None)
            .await
            .expect("approve");
    }
    if r.outcome == "approved" {
        let t = run_train(pool, "test", None, None).await.expect("train");
        assert_eq!(t.outcome, "released");
        r.outcome = "published";
        r.data_version = t.data_version;
    }
    assert_eq!(r.outcome, "published");
    r
}

async fn stage(
    pool: &PgPool,
    reg: &Registry,
    profile: &Profile,
    run_id: i64,
    ds: &str,
    rows: &[ObsRow],
) -> PublishResult {
    let r = publish_observations(
        pool,
        reg,
        profile,
        StageInput {
            run_id,
            dataset_id: ds,
            vintage: None,
            rows,
            artifact_ids: &[],
            extract_ids: &[],
        },
    )
    .await
    .expect("stage");
    release(pool, r).await
}

async fn with_database<F, Fut>(tag: &str, f: F)
where
    F: FnOnce(String) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
        eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
        return;
    };
    let db = format!("lanka_it_{tag}_{}", std::process::id());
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
    let result = tokio::spawn(f(format!("{base}/{db}"))).await;
    admin
        .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop)))
        .await
        .expect("drop test database");
    if let Err(e) = result {
        std::panic::resume_unwind(e.into_panic());
    }
}

/// A response: status, headers, raw body.
struct Res {
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
}

impl Res {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
    fn header(&self, h: &str) -> String {
        self.headers
            .get_all(h)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

async fn send(app: &axum::Router, req: Request<Body>) -> Res {
    let res = app.clone().oneshot(req).await.expect("response");
    let (status, headers) = (res.status(), res.headers().clone());
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .expect("body");
    Res {
        status,
        headers,
        body,
    }
}

async fn get(app: &axum::Router, uri: &str) -> Res {
    send(app, Request::get(uri).body(Body::empty()).expect("req")).await
}

async fn post(app: &axum::Router, uri: &str, ctype: &str, body: String) -> Res {
    send(
        app,
        Request::post(uri)
            .header(header::CONTENT_TYPE, ctype)
            .body(Body::from(body))
            .expect("req"),
    )
    .await
}

fn code(r: &Res) -> String {
    r.json()["code"].as_str().unwrap_or_default().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn data_endpoints_against_postgis() {
    with_database("data_api", run).await;
}

#[allow(clippy::too_many_lines)]
async fn run(url: String) {
    let pool = lanka_core::db::connect(&url, lanka_core::db::PoolRole::Ingest)
        .await
        .expect("pool");
    lanka_core::db::migrate(&pool).await.expect("migrate");
    let (dir, profile) = fixture();
    let reg = Registry::load(&dir).expect("registry");
    reg.sync(&pool, &profile).await.expect("sync");

    // units: ZZ > ZZ1 (ZZ11, ZZ12), ZZ2 (ZZ21)
    let units = vec![
        unit("ZZ", 0, None, square(80.0, 7.0, 1.0)),
        unit("ZZ1", 1, Some("ZZ"), square(80.0, 7.0, 0.5)),
        unit("ZZ11", 2, Some("ZZ1"), square(80.0, 7.0, 0.25)),
        unit("ZZ12", 2, Some("ZZ1"), square(80.25, 7.0, 0.25)),
        unit("ZZ2", 1, Some("ZZ"), square(80.5, 7.0, 0.5)),
        unit("ZZ21", 2, Some("ZZ2"), square(80.5, 7.0, 0.25)),
    ];
    let set = BoundarySet {
        id: "da-set".into(),
        title: "Fixture".into(),
        vintage: None,
        notes: None,
    };
    let run = RunTracker::start(&pool, "da-src", "test")
        .await
        .expect("run");
    let r = publish_admin_units(
        &pool,
        &profile,
        run.run_id,
        "da-geo",
        &set,
        &units,
        &[],
        &[],
    )
    .await
    .expect("units");
    release(&pool, r).await;

    // postal points: 10350 in ZZ11 (two places), 20000 in ZZ21
    let cov = load_coverage(&pool, &profile).await.expect("coverage");
    let points = vec![
        postal("10350", "Alpha", 80.1, 7.1),
        postal("10350", "Beta", 80.12, 7.12),
        postal("20000", "Gamma", 80.6, 7.1),
    ];
    let r = publish_features(
        &pool,
        &reg,
        &profile,
        FeatureStageInput {
            run_id: run.run_id,
            dataset_id: "geonames-postal-codes",
            vintage: None,
            rows: &points,
            artifact_ids: &[],
            extract_ids: &[],
            coverage: cov.as_deref(),
            grid_units: None,
        },
    )
    .await
    .expect("postal");
    release(&pool, r).await;

    // observations: da.count and da.rate, 3 districts + the country, 2020–2022, sex total/female/male
    let mut rows = Vec::new();
    for (g, base) in [
        ("ZZ11", 100.0),
        ("ZZ12", 150.0),
        ("ZZ21", 200.0),
        ("ZZ", 1000.0),
    ] {
        for (k, y) in ["2020", "2021", "2022"].into_iter().enumerate() {
            for (j, s) in ["total", "female", "male"].into_iter().enumerate() {
                #[allow(clippy::cast_precision_loss)]
                let v = base + k as f64 * 10.0 + j as f64 + 0.25;
                rows.push(obs("da.count", g, y, &format!("sex={s}"), v));
                if g != "ZZ" {
                    #[allow(clippy::cast_precision_loss)]
                    rows.push(obs(
                        "da.rate",
                        g,
                        y,
                        &format!("sex={s}"),
                        base / 10.0 + j as f64 + 0.1 + 0.2,
                    ));
                }
            }
        }
    }
    let v1 = stage(&pool, &reg, &profile, run.run_id, "da-a", &rows).await;
    let dv1 = v1.data_version.clone().expect("release 1");
    // 6,000 daily rows (POST /v2/query cap)
    let start = chrono::NaiveDate::from_ymd_opt(2020, 1, 1).expect("date");
    let mut daily = Vec::new();
    for g in ["ZZ11", "ZZ12", "ZZ21"] {
        for d in 0..2000 {
            let day = start + chrono::Days::new(d);
            daily.push(obs(
                "da.daily",
                g,
                &day.format("%Y-%m-%d").to_string(),
                "",
                f64::from(u32::try_from(d).unwrap_or(0)),
            ));
        }
    }
    stage(&pool, &reg, &profile, run.run_id, "da-day", &daily).await;
    // 72 months: male prices follow female ones, the total does not
    let noise = |k: u32| {
        let x = (k + 1).wrapping_mul(2_654_435_761);
        let x = (x ^ (x >> 15)).wrapping_mul(2_246_822_519);
        f64::from((x ^ (x >> 13)) % 1000) / 1000.0 - 0.5
    };
    let mut monthly = Vec::new();
    for k in 0..72 {
        let period = format!("{}-{:02}", 2019 + k / 12, k % 12 + 1);
        let female = 100.0 + 30.0 * noise(k);
        for (s, v) in [
            ("female", female),
            ("male", 2.0 * female + 6.0 * noise(k + 400)),
            ("total", 100.0 + 30.0 * noise(3 * k + 1000)),
        ] {
            monthly.push(obs("da.price", "ZZ", &period, &format!("sex={s}"), v));
        }
    }
    for who in ["female", "male"] {
        monthly.push(obs(
            "da.two",
            "ZZ",
            "2022",
            &format!("sex=total;who={who}"),
            1.0,
        ));
    }
    stage(&pool, &reg, &profile, run.run_id, "da-month", &monthly).await;
    // v2 of da-a: ZZ11 2020 female changes
    let mut rows2 = rows.clone();
    let i = rows2
        .iter()
        .position(|r| {
            r.indicator_id == "da.count"
                && r.geo_code == "ZZ11"
                && r.period == "2020"
                && r.dims == "sex=female"
        })
        .expect("row");
    rows2[i].value = Some(999.0);
    rows2[i].verbatim = Some("999".into());
    let v2 = stage(&pool, &reg, &profile, run.run_id, "da-a", &rows2).await;
    let dv2 = v2.data_version.clone().expect("release 2");
    assert_ne!(dv1, dv2);

    let app = lanka_server::router(
        lanka_server::AppState::new(pool.clone())
            .await
            .expect("state"),
    );

    // ── /v2/compare ──
    let r = get(
        &app,
        "/v2/compare?geo=ZZ11,ZZ21&indicators=da.count&dims=sex=total",
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    let v = r.json();
    let crow = v["data"]["rows"].as_array().expect("rows").clone();
    assert_eq!(crow.len(), 2, "{v}");
    assert_eq!(
        (crow[0]["geo"].as_str(), crow[0]["period"].as_str()),
        (Some("ZZ11"), Some("2022"))
    );
    assert_eq!(
        (crow[0]["rank"].as_i64(), crow[0]["of"].as_i64()),
        (Some(3), Some(3))
    );
    assert_eq!(
        (crow[1]["geo"].as_str(), crow[1]["rank"].as_i64()),
        (Some("ZZ21"), Some(1))
    );
    assert_eq!(crow[1]["value"], 220.25);
    assert_eq!(crow[0]["dims"]["sex"], "total");
    assert_eq!(v["data"]["geos"][1]["name"], "Unit ZZ21");
    assert!(
        v["meta"]["dataset_versions"]
            .as_array()
            .is_some_and(|a| a.iter().any(|d| d["dataset"] == "da-a"))
    );
    // mixed levels: no ranks
    let v = get(
        &app,
        "/v2/compare?geo=ZZ,ZZ21&indicators=da.count&dims=sex=total",
    )
    .await
    .json();
    assert!(v["data"]["rows"][0]["rank"].is_null(), "{v}");
    assert!(v["data"]["notes"].to_string().contains("different levels"));
    // limits
    for uri in [
        "/v2/compare?geo=ZZ11&indicators=da.count".to_owned(),
        format!(
            "/v2/compare?geo={}&indicators=da.count",
            (0..26).map(|_| "ZZ11").collect::<Vec<_>>().join(",")
        ),
        format!(
            "/v2/compare?geo=ZZ11,ZZ12&indicators={}",
            (0..9)
                .map(|n| format!("x.{n}"))
                .collect::<Vec<_>>()
                .join(",")
        ),
    ] {
        let r = get(&app, &uri).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (StatusCode::BAD_REQUEST, "limit_exceeded"),
            "{uri}"
        );
    }
    let r = get(&app, "/v2/compare?geo=ZZ11,ZZ19&indicators=da.count").await;
    assert_eq!(code(&r), "unknown_area");

    // MCP compare_areas runs the same core
    let rpc = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "compare_areas",
        "arguments": {"geo": ["ZZ11", "ZZ21"], "indicator_ids": ["da.count"], "dims": "sex=total"}}});
    let r = send(
        &app,
        Request::post("/mcp")
            .header(header::HOST, "mcp.example.org")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header("mcp-method", "tools/call")
            .body(Body::from(rpc.to_string()))
            .expect("req"),
    )
    .await;
    let v = r.json();
    assert_eq!(v["result"]["isError"], false, "{v}");
    let mrows = &v["result"]["structuredContent"]["data"]["rows"];
    assert_eq!(
        (
            mrows[1]["geo"].as_str(),
            mrows[1]["rank"].as_i64(),
            mrows[1]["of"].as_i64()
        ),
        (Some("ZZ21"), Some(1), Some(3)),
        "{v}"
    );
    assert_eq!(mrows[0]["dims"], "sex=total");

    // some of an indicator's dimensions, which are all of another's (da.count holds `sex=total`)
    let r = get(&app, "/v2/indicators/da.two/series?geo=ZZ&dims=sex:total").await;
    let lines = r.json()["data"]["series"].as_array().map(Vec::len);
    assert_eq!(lines, Some(2), "{}", r.json());

    // ── /v2/search: a word that only a code's name has, and one that nothing has ──
    let r = get(&app, "/v2/search?q=female%20market%20prices%20unicorn").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    let v = r.json();
    assert_eq!(v["data"]["series"][0]["series"], "da.price/sex:female@ZZ");
    assert_eq!(v["data"]["series"][0]["last_period"], "2024-12");
    assert_eq!(v["data"]["exact"], false);
    assert_eq!(v["data"]["not_found"], json!(["unicorn"]));
    let r = get(&app, "/v2/search?q=female%20market%20price").await;
    assert_eq!(r.json()["data"]["exact"], true);
    assert_eq!(r.json()["data"]["totals"]["series"], 1);
    for bad in ["/v2/search", "/v2/search?q=x&limit=51"] {
        assert_eq!(code(&get(&app, bad).await), "invalid_parameter", "{bad}");
    }

    // ── /v2/series/compare ──
    let r = get(
        &app,
        "/v2/series/compare?a=da.price/sex:female&b=da.price/sex:male",
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    let v = r.json();
    assert_eq!(v["data"]["link"]["strength"], "strong", "{v}");
    assert_eq!(v["data"]["link"]["direction"], "same");
    assert_eq!(
        v["data"]["link"]["periods"], 60,
        "the first year has no year before"
    );
    assert_eq!(v["data"]["pairs"][0]["period"], "2020-01");
    assert_eq!(v["data"]["a"]["limits"][0], "Not real prices.");
    let r = get(
        &app,
        "/v2/series/compare?a=da.price/sex:female@ZZ&b=da.price/sex:total&from=2021-01",
    )
    .await;
    let v = r.json();
    assert_eq!(v["data"]["link"]["strength"], "none", "{v}");
    assert_eq!(v["data"]["pairs"][0]["period"], "2021-01");
    // a name that fits several series lists them
    let r = get(&app, "/v2/series/compare?a=da.price&b=da.price/sex:total").await;
    assert_eq!(code(&r), "invalid_parameter");
    let valid = r.json()["errors"][0]["valid"].as_array().map(Vec::len);
    assert_eq!(valid, Some(3), "{}", r.json());
    // days are not compared, three years are too few
    for (a, b, want) in [
        ("da.daily@ZZ11", "da.price/sex:total", "invalid_parameter"),
        (
            "da.count/sex:total@ZZ",
            "da.price/sex:total",
            "not_in_coverage",
        ),
        ("da.nope", "da.price/sex:total", "unknown_indicator"),
        (
            "da.price/sex:total",
            "da.price/sex:total",
            "invalid_parameter",
        ),
    ] {
        let r = get(&app, &format!("/v2/series/compare?a={a}&b={b}")).await;
        assert_eq!(code(&r), want, "{a}: {}", r.json());
    }
    // none of the usual series is in this fixture: nothing related, and it says so
    let r = get(&app, "/v2/series/related?series=da.price/sex:male").await;
    assert_eq!(r.json()["data"]["compared_with"], 0, "{}", r.json());
    assert_eq!(r.json()["data"]["related"], json!([]));
    let r = get(&app, "/v2/guides").await;
    assert!(
        r.json()["data"]["guides"]
            .as_array()
            .is_some_and(|g| g.len() >= 5)
    );
    // the names of an indicator's codes
    let r = get(&app, "/v2/indicators/da.price").await;
    assert_eq!(
        r.json()["data"]["dimensions"][0]["labels"]["female"],
        "Female",
        "{}",
        r.json()
    );

    // ── /v2/data: filters ──
    let r = get(
        &app,
        "/v2/data?indicators=da.count&geo=ZZ11,ZZ21&dims=sex:total",
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    let v = r.json();
    let d = v["data"].as_array().expect("rows");
    assert_eq!(d.len(), 6);
    assert_eq!(v["meta"]["page"]["total"], 6);
    assert!(v["links"]["next"].is_null());
    let first = &d[0];
    for k in [
        "indicator",
        "geo",
        "geo_name",
        "geo_level",
        "period",
        "dims",
        "value",
        "unit",
        "unit_mult",
        "lo",
        "hi",
        "basis",
        "status",
        "obs_id",
    ] {
        assert!(first.get(k).is_some(), "{k} in {first}");
    }
    assert_eq!(
        (
            first["geo"].as_str(),
            first["period"].as_str(),
            first["value"].as_f64()
        ),
        (Some("ZZ11"), Some("2020"), Some(100.25))
    );
    assert_eq!(
        (first["geo_level"].as_i64(), first["unit"].as_str()),
        (Some(2), Some("{thing}"))
    );
    assert_eq!(d[3]["geo"], "ZZ21");
    assert!(
        r.header("link").contains(&format!(
            "</v2/r/{dv2}/data?indicators=da.count&geo=ZZ11,ZZ21&dims=sex:total>; rel=\"permalink\""
        )),
        "{}",
        r.header("link")
    );
    // from / level + parent / dims female / fields / lang
    let v = get(
        &app,
        "/v2/data?indicators=da.count&geo=ZZ11&dims=sex:total&from=2021",
    )
    .await
    .json();
    assert_eq!(v["data"].as_array().map(Vec::len), Some(2));
    let v = get(
        &app,
        "/v2/data?indicators=da.count&level=2&parent=ZZ1&dims=sex:female&to=2020",
    )
    .await
    .json();
    let geos: Vec<&str> = v["data"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|r| r["geo"].as_str())
        .collect();
    assert_eq!(geos, ["ZZ11", "ZZ12"], "{v}");
    assert_eq!(v["data"][0]["value"], 999.0, "current release has v2");
    let v = get(
        &app,
        "/v2/data?indicators=da.count&geo=ZZ11&dims=sex:total&fields=geo,value&lang=si",
    )
    .await
    .json();
    let keys: Vec<&String> = v["data"][0].as_object().expect("row").keys().collect();
    assert_eq!(keys, ["geo", "value"]);
    let v = get(
        &app,
        "/v2/data?indicators=da.count&geo=ZZ11&dims=sex:total&lang=si",
    )
    .await
    .json();
    assert_eq!(v["data"][0]["geo_name"], "ඒකකය ZZ11");
    let v = get(
        &app,
        "/v2/data?dataset=da-a&geo=ZZ11&from=2022&dims=sex:total",
    )
    .await
    .json();
    let inds: Vec<&str> = v["data"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|r| r["indicator"].as_str())
        .collect();
    assert_eq!(inds, ["da.count", "da.rate"]);
    assert_eq!(v["data"][1]["value"], 10.3, "rounded: no float noise");
    // no geography: every geography (the dataset link of the catalogue)
    let v = get(&app, "/v2/data?dataset=da-a").await.json();
    assert_eq!(v["meta"]["page"]["total"], 63, "36 counts + 27 rates: {v}");
    // ── /v2/data: paging to the end ──
    let mut uri = "/v2/data?indicators=da.count&level=2&limit=4".to_owned();
    let mut ids: Vec<i64> = Vec::new();
    let mut keys_seen: Vec<(String, String)> = Vec::new();
    let mut pages = 0;
    loop {
        let r = get(&app, &uri).await;
        assert_eq!(r.status, StatusCode::OK, "{uri}: {}", r.json());
        let v = r.json();
        pages += 1;
        assert_eq!(v["meta"]["page"]["total"], 27);
        assert_eq!(r.header("x-total-count"), "27");
        for row in v["data"].as_array().expect("rows") {
            ids.push(row["obs_id"].as_i64().expect("obs_id"));
            keys_seen.push((
                row["geo"].as_str().unwrap_or_default().to_owned(),
                row["period"].as_str().unwrap_or_default().to_owned(),
            ));
        }
        match v["links"]["next"].as_str() {
            Some(n) => {
                assert!(r.header("link").contains("rel=\"next\""));
                uri = n.to_owned();
            }
            None => break,
        }
        assert!(pages < 20, "paging does not end");
    }
    assert_eq!(pages, 7);
    let mut uniq = ids.clone();
    uniq.sort_unstable();
    uniq.dedup();
    assert_eq!((ids.len(), uniq.len()), (27, 27));
    assert!(
        keys_seen.windows(2).all(|w| w[0] <= w[1]),
        "ordered by geo, period"
    );
    // sort=-value across pages
    let mut uri = "/v2/data?indicators=da.count&level=2&sort=-value&limit=5".to_owned();
    let mut values: Vec<f64> = Vec::new();
    loop {
        let v = get(&app, &uri).await.json();
        values.extend(
            v["data"]
                .as_array()
                .expect("rows")
                .iter()
                .filter_map(|r| r["value"].as_f64()),
        );
        match v["links"]["next"].as_str() {
            Some(n) => uri = n.to_owned(),
            None => break,
        }
    }
    assert_eq!(values.len(), 27);
    assert!(values.windows(2).all(|w| w[0] >= w[1]), "{values:?}");
    assert_eq!(values[0], 999.0);
    // a cursor with other filters is refused
    let v = get(&app, "/v2/data?indicators=da.count&level=2&limit=4")
        .await
        .json();
    let next = v["links"]["next"]
        .as_str()
        .expect("next")
        .replace("level=2", "level=2&from=2021");
    assert_eq!(code(&get(&app, &next).await), "invalid_cursor");
    // ── /v2/data: CSV and Parquet ──
    let r = get(
        &app,
        "/v2/data?indicators=da.count&level=2&dims=sex:total&format=csv&limit=5",
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.header("content-type").starts_with("text/csv"),
        "{}",
        r.header("content-type")
    );
    let text = String::from_utf8(r.body.to_vec()).expect("utf-8");
    let lines: Vec<&str> = text.split("\r\n").collect();
    assert_eq!(lines[0], lanka_core::rows::FIELDS.join(","));
    assert_eq!(lines.len(), 7, "header + 5 rows + final CRLF: {text}");
    assert!(
        lines[1].starts_with("da.count,ZZ11,Unit ZZ11,2,2020,sex=total,100.25,"),
        "{}",
        lines[1]
    );
    assert_eq!(r.header("x-total-count"), "9");
    let link = r.header("link");
    assert!(
        link.contains("rel=\"next\"")
            && link.contains("</v2/datasets/da-a>; rel=\"describedby\"")
            && link.contains("rel=\"permalink\""),
        "{link}"
    );
    let r = get(
        &app,
        "/v2/data?indicators=da.count&geo=ZZ11,ZZ12&format=parquet&fields=geo,period,dims,value",
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.header("content-type"), "application/vnd.apache.parquet");
    let reader = ParquetRecordBatchReaderBuilder::try_new(r.body.clone()).expect("parquet");
    let schema = reader.schema().clone();
    let names: Vec<&str> = schema.fields().iter().map(|f| f.name().as_str()).collect();
    assert_eq!(names, ["geo", "period", "dims", "value"]);
    assert!(schema.metadata().contains_key("ldl:meta"));
    let n: usize = reader
        .build()
        .expect("reader")
        .map(|b| b.expect("batch").num_rows())
        .sum();
    assert_eq!(n, 18);
    let r = get(&app, "/v2/data?indicators=da.count&geo=ZZ11&format=xml").await;
    assert_eq!(
        (r.status, code(&r).as_str()),
        (StatusCode::NOT_ACCEPTABLE, "not_acceptable")
    );
    // ── /v2/data: errors ──
    for (uri, status, want) in [
        (
            "/v2/data?indicators=da.count&geo=ZZ11&bogus=1",
            StatusCode::BAD_REQUEST,
            "unknown_parameter",
        ),
        (
            "/v2/data?indicators=da.count&geo=ZZ11&limit=10001",
            StatusCode::BAD_REQUEST,
            "invalid_parameter",
        ),
        (
            "/v2/data?indicators=a,b,c,d,e,f,g,h,i&geo=ZZ11",
            StatusCode::BAD_REQUEST,
            "limit_exceeded",
        ),
        (
            "/v2/data?indicators=da.count&geo=ZZ11&level=2",
            StatusCode::BAD_REQUEST,
            "invalid_query",
        ),
        (
            "/v2/data?indicators=da.count&parent=ZZ1",
            StatusCode::BAD_REQUEST,
            "invalid_query",
        ),
        (
            "/v2/data?geo=ZZ11",
            StatusCode::BAD_REQUEST,
            "missing_parameter",
        ),
        (
            "/v2/data?indicators=da.count&geo=ZZ11&dims=age:x",
            StatusCode::BAD_REQUEST,
            "invalid_parameter",
        ),
        (
            "/v2/data?indicators=da.count&geo=ZZ11&sort=size",
            StatusCode::BAD_REQUEST,
            "invalid_parameter",
        ),
        (
            "/v2/data?indicators=da.count&geo=ZZ19",
            StatusCode::NOT_FOUND,
            "unknown_area",
        ),
        (
            "/v2/data?indicators=da.nope&geo=ZZ11",
            StatusCode::NOT_FOUND,
            "unknown_indicator",
        ),
        (
            "/v2/data?dataset=nope&geo=ZZ11",
            StatusCode::NOT_FOUND,
            "unknown_dataset",
        ),
    ] {
        let r = get(&app, uri).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (status, want),
            "{uri}: {}",
            r.json()
        );
    }
    let many: Vec<String> = (0..26).map(|n| format!("ZZ{}", 10 + n)).collect();
    let r = get(
        &app,
        &format!("/v2/data?indicators=da.count&geo={}", many.join(",")),
    )
    .await;
    assert_eq!(code(&r), "limit_exceeded");

    // ── POST /v2/query ──
    let r = post(&app, "/v2/query", "text/plain", "{}".into()).await;
    assert_eq!(
        (r.status, code(&r).as_str()),
        (StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_media_type")
    );
    let r = post(&app, "/v2/query", "application/json", "{not json".into()).await;
    assert_eq!(
        (r.status, code(&r).as_str()),
        (StatusCode::BAD_REQUEST, "invalid_body")
    );
    let r = post(
        &app,
        "/v2/query",
        "application/json",
        r#"{"indicators": ["da.count"], "geos": ["ZZ11"]}"#.into(),
    )
    .await;
    assert_eq!(code(&r), "invalid_body", "unknown member");
    let body = json!({"indicators": ["da.count"], "geo": ["ZZ11", "ZZ12", "ZZ21"], "dims": {"sex": "total"}, "sort": ["-value"]});
    let r = post(&app, "/v2/query", "application/json", body.to_string()).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    let v = r.json();
    assert_eq!(v["data"].as_array().map(Vec::len), Some(9));
    assert_eq!(v["data"][0]["value"], 220.25);
    assert!(v["meta"]["page"]["next_cursor"].is_null());
    assert_eq!(r.header("cache-control"), "no-store");
    let body = json!({"indicators": ["da.count"], "geo": ["ZZ11"], "dims": {"sex": "total"}, "format": "csv"});
    let r = post(
        &app,
        "/v2/query",
        "application/json; charset=utf-8",
        body.to_string(),
    )
    .await;
    assert!(r.header("content-type").starts_with("text/csv"));
    let r = post(
        &app,
        "/v2/query",
        "application/json",
        json!({"indicators": ["da.daily"], "level": 2}).to_string(),
    )
    .await;
    assert_eq!(
        (r.status, code(&r).as_str()),
        (StatusCode::BAD_REQUEST, "limit_exceeded"),
        "{}",
        r.json()
    );
    assert!(
        r.json()["detail"]
            .as_str()
            .is_some_and(|d| d.contains("6000")),
        "{}",
        r.json()
    );

    // ── /v2/aggregate ──
    let r = get(
        &app,
        "/v2/aggregate?indicator=da.count&level=2&group_by=adm1&fn=sum",
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    let v = r.json();
    let g = v["data"].as_array().expect("groups");
    assert_eq!(g.len(), 2, "{v}");
    assert_eq!(
        (
            g[0]["geo"].as_str(),
            g[0]["value"].as_f64(),
            g[0]["n"].as_u64()
        ),
        (Some("ZZ1"), Some(290.5), Some(2))
    );
    assert_eq!(
        (g[1]["geo"].as_str(), g[1]["value"].as_f64()),
        (Some("ZZ2"), Some(220.25))
    );
    assert_eq!(
        (
            g[0]["period"].as_str(),
            g[0]["dims"]["sex"].as_str(),
            g[0]["fn"].as_str()
        ),
        (Some("2022"), Some("total"), Some("sum"))
    );
    assert_eq!(v["meta"]["page"]["total"], 2);
    let v = get(
        &app,
        "/v2/aggregate?indicator=da.count&level=2&group_by=sex,period&fn=max&limit=4",
    )
    .await
    .json();
    assert_eq!(v["meta"]["page"]["total"], 9, "3 sexes × 3 periods: {v}");
    assert!(v["links"]["next"].is_string());
    let r = get(&app, "/v2/aggregate?indicator=da.rate&level=2&fn=sum").await;
    assert_eq!(
        (r.status, code(&r).as_str()),
        (StatusCode::BAD_REQUEST, "invalid_query")
    );
    assert!(
        r.json()["detail"]
            .as_str()
            .is_some_and(|d| d.contains("rate"))
    );
    let r = get(
        &app,
        "/v2/aggregate?indicator=da.rate&level=2&group_by=adm0&fn=mean",
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    assert_eq!(
        r.json()["data"][0]["value"],
        15.3,
        "(10.3 + 15.3 + 20.3) / 3"
    );
    let r = get(
        &app,
        "/v2/aggregate?indicator=da.count&level=1&group_by=adm2&fn=sum",
    )
    .await;
    assert_eq!(code(&r), "invalid_query");
    let r = get(&app, "/v2/aggregate?indicator=da.count&level=2&fn=median").await;
    assert_eq!(code(&r), "invalid_parameter");

    // ── /v2/lookup ──
    let v = get(&app, "/v2/lookup?q=zz11").await.json();
    assert_eq!(
        (
            v["data"][0]["kind"].as_str(),
            v["data"][0]["pcode"].as_str()
        ),
        (Some("pcode"), Some("ZZ11")),
        "{v}"
    );
    assert_eq!(v["data"][0]["ancestors"][1]["pcode"], "ZZ1");
    assert!(v["data"][0]["lat"].is_number());
    let r = get(&app, "/v2/lookup?q=ZZ19").await;
    assert_eq!(
        (r.status, code(&r).as_str()),
        (StatusCode::NOT_FOUND, "unknown_area")
    );
    let v = get(&app, "/v2/lookup?q=Unit%20ZZ2").await.json();
    assert_eq!(v["data"][0]["kind"], "name");
    assert_eq!(v["data"][0]["pcode"], "ZZ2", "{v}");
    assert!(v["data"][0]["score"].as_f64().is_some_and(|s| s > 0.9));
    let v = get(&app, "/v2/lookup?q=7.1,80.1").await.json();
    assert_eq!(
        (
            v["data"][0]["kind"].as_str(),
            v["data"][0]["pcode"].as_str()
        ),
        (Some("coordinate"), Some("ZZ11")),
        "{v}"
    );
    assert_eq!(v["data"][0]["level"], 2);
    let r = get(&app, "/v2/lookup?q=1.0,1.0").await;
    assert_eq!(code(&r), "not_in_coverage");
    let v = get(&app, "/v2/lookup?q=10350").await.json();
    assert_eq!(v["data"][0]["kind"], "postal", "{v}");
    let res = v["data"].as_array().expect("results");
    assert_eq!(res.len(), 2);
    assert_eq!(
        (
            res[0]["postal_code"].as_str(),
            res[0]["place"].as_str(),
            res[0]["pcode"].as_str()
        ),
        (Some("10350"), Some("Alpha"), Some("ZZ11"))
    );
    assert!(
        v["meta"]["dataset_versions"]
            .to_string()
            .contains("geonames-postal-codes")
    );
    let v = get(&app, "/v2/lookup?q=99999").await.json();
    assert_eq!(v["data"].as_array().map(Vec::len), Some(0));
    assert_eq!(
        (
            v["meta"]["page"]["total"].as_u64(),
            v["links"]["next"].is_null()
        ),
        (Some(0), true)
    );
    // dims in both forms: `key:code,…` and the canonical `key=code;…`; responses return objects
    let mut female_obs_id = 0i64;
    for d in ["sex:female", "sex=female"] {
        let v = get(
            &app,
            &format!("/v2/indicators/da.count/series?geo=ZZ12&dims={d}"),
        )
        .await
        .json();
        assert_eq!(
            v["data"]["series"][0]["dims"],
            json!({"sex": "female"}),
            "{d}: {v}"
        );
        female_obs_id = v["data"]["series"][0]["points"][0]["obs_id"]
            .as_i64()
            .expect("obs_id");
        let v = get(
            &app,
            &format!("/v2/indicators/da.count/map?level=2&dims={d}"),
        )
        .await
        .json();
        assert_eq!(v["data"]["dims"], json!({"sex": "female"}), "{d}: {v}");
        assert_eq!(
            v["data"]["available_dims"],
            json!([{"sex": "female"}, {"sex": "male"}, {"sex": "total"}]),
            "{d}: {v}"
        );
        let v = get(
            &app,
            &format!("/v2/data?indicators=da.count&geo=ZZ12&dims={d}"),
        )
        .await
        .json();
        assert_eq!(v["data"].as_array().map(Vec::len), Some(3), "{d}: {v}");
    }
    // undimensioned series, map, area profile and provenance return `{}` (and `[{}]` for available_dims)
    let v = get(
        &app,
        "/v2/indicators/da.daily/series?geo=ZZ11&from=2020-01-01&to=2020-01-01",
    )
    .await
    .json();
    assert_eq!(v["data"]["series"][0]["dims"], json!({}), "{v}");
    let daily_obs_id = v["data"]["series"][0]["points"][0]["obs_id"]
        .as_i64()
        .expect("daily obs_id");
    let v = get(
        &app,
        "/v2/indicators/da.daily/map?level=2&period=2020-01-01",
    )
    .await
    .json();
    assert_eq!(v["data"]["dims"], json!({}), "{v}");
    assert_eq!(v["data"]["available_dims"], json!([{}]), "{v}");
    let v = get(&app, "/v2/areas/ZZ11").await.json();
    let area_inds = v["data"]["indicators"].as_array().expect("indicators");
    let count_ind = area_inds
        .iter()
        .find(|i| i["indicator_id"] == "da.count")
        .expect("da.count in area profile");
    let count_dims: Vec<&serde_json::Value> = count_ind["values"]
        .as_array()
        .expect("values")
        .iter()
        .map(|val| &val["dims"])
        .collect();
    assert_eq!(
        count_dims,
        vec![
            &json!({"sex": "female"}),
            &json!({"sex": "male"}),
            &json!({"sex": "total"}),
        ],
        "{v}"
    );
    let daily_ind = area_inds
        .iter()
        .find(|i| i["indicator_id"] == "da.daily")
        .expect("da.daily in area profile");
    assert_eq!(daily_ind["values"][0]["dims"], json!({}), "{v}");
    let v = get(
        &app,
        &format!("/v2/observations/{female_obs_id}/provenance"),
    )
    .await
    .json();
    assert_eq!(v["data"]["dims"], json!({"sex": "female"}), "{v}");
    let v = get(&app, &format!("/v2/observations/{daily_obs_id}/provenance"))
        .await
        .json();
    assert_eq!(v["data"]["dims"], json!({}), "{v}");
    // MCP: structured results carry dims objects; text output keeps canonical `[sex=female]` style
    let mcp_call = |name: &str, arguments: serde_json::Value| {
        let rpc = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
        Request::post("/mcp")
            .header(header::HOST, "mcp.example.org")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header("mcp-method", "tools/call")
            .body(Body::from(rpc.to_string()))
            .expect("req")
    };
    let v = send(
        &app,
        mcp_call(
            "query_indicator",
            json!({"indicator_id": "da.count", "geo": ["ZZ12"], "dims": "sex=female"}),
        ),
    )
    .await
    .json();
    assert_eq!(v["result"]["isError"], false, "{v}");
    assert_eq!(
        v["result"]["structuredContent"]["data"]["rows"][0]["dims"],
        json!({"sex": "female"}),
        "{v}"
    );
    assert!(
        v["result"]["content"][0]["text"]
            .as_str()
            .is_some_and(|t| t.contains("[sex=female]")),
        "{v}"
    );
    let v = send(
        &app,
        mcp_call(
            "query_indicator",
            json!({"indicator_id": "da.count", "level": 2, "dims": "sex=female"}),
        ),
    )
    .await
    .json();
    assert_eq!(v["result"]["isError"], false, "{v}");
    assert_eq!(
        v["result"]["structuredContent"]["data"]["dims"],
        json!({"sex": "female"}),
        "{v}"
    );
    assert_eq!(
        v["result"]["structuredContent"]["data"]["available_dims"],
        json!([{"sex": "female"}, {"sex": "male"}, {"sex": "total"}]),
        "{v}"
    );
    assert!(
        v["result"]["content"][0]["text"]
            .as_str()
            .is_some_and(|t| t.contains(", dims sex=female")),
        "{v}"
    );
    let v = send(
        &app,
        mcp_call("get_provenance", json!({"obs_id": female_obs_id})),
    )
    .await
    .json();
    assert_eq!(v["result"]["isError"], false, "{v}");
    assert_eq!(
        v["result"]["structuredContent"]["data"]["dims"],
        json!({"sex": "female"}),
        "{v}"
    );
    assert!(
        v["result"]["content"][0]["text"]
            .as_str()
            .is_some_and(|t| t.contains("[sex=female]")),
        "{v}"
    );
    let v = get(&app, "/v2/lookup?q=Unit&suggest=1").await.json();
    let res = v["data"].as_array().expect("results");
    assert!(
        !res.is_empty()
            && res.len() <= 10
            && res
                .iter()
                .all(|r| r["ancestors"].as_array().is_some_and(Vec::is_empty))
    );
    let r = get(&app, "/v2/lookup?q=Unit&suggest=1&limit=11").await;
    assert_eq!(code(&r), "invalid_parameter");
    let r = get(&app, "/v2/lookup").await;
    assert_eq!(code(&r), "missing_parameter");

    // ── pinned releases, permalink, as_of ──
    let r = get(
        &app,
        "/v2/indicators/da.count/series?geo=ZZ11&dims=sex=female",
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["data"]["series"][0]["points"][0]["value"], 999.0);
    assert!(
        r.header("link").contains(&format!(
            "</v2/r/{dv2}/indicators/da.count/series?geo=ZZ11&dims=sex=female>; rel=\"permalink\""
        )),
        "{}",
        r.header("link")
    );
    let r = get(
        &app,
        &format!("/v2/r/{dv1}/indicators/da.count/series?geo=ZZ11&dims=sex=female"),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    let v = r.json();
    assert_eq!(
        v["data"]["series"][0]["points"][0]["value"], 101.25,
        "release 1 value"
    );
    assert_eq!(v["meta"]["data_version"], dv1.as_str());
    assert_eq!(v["meta"]["dataset_versions"][0]["dsv"], v1.dsv.as_str());
    assert!(r.header("cache-control").contains("max-age=86400"));
    assert!(!r.header("link").contains("permalink"));
    let r = get(
        &app,
        &format!("/v2/r/{dv1}/indicators/da.count/map?level=2&period=2020&dims=sex=female"),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    assert_eq!(r.json()["data"]["values"][0], 101.25);
    let v = get(
        &app,
        "/v2/indicators/da.count/map?level=2&period=2020&dims=sex=female",
    )
    .await
    .json();
    assert_eq!(v["data"]["values"][0], 999.0);
    let v = get(
        &app,
        &format!("/v2/r/{dv1}/data?indicators=da.count&geo=ZZ11&dims=sex:female&to=2020"),
    )
    .await
    .json();
    assert_eq!(v["data"][0]["value"], 101.25, "{v}");
    assert_eq!(v["meta"]["data_version"], dv1.as_str());
    let r = get(&app, "/v2/r/19990101.1/data?indicators=da.count&geo=ZZ11").await;
    assert_eq!(
        (r.status, code(&r).as_str()),
        (StatusCode::NOT_FOUND, "unknown_release")
    );
    let r = get(&app, "/v2/r/1999/data?indicators=da.count&geo=ZZ11").await;
    assert_eq!(code(&r), "invalid_parameter");
    let day = format!("{}-{}-{}", &dv2[0..4], &dv2[4..6], &dv2[6..8]);
    for path in [
        "data?indicators=da.count&geo=ZZ11",
        "indicators/da.count/series?geo=ZZ11",
        "indicators/da.count/map?level=2",
        "frame?indicators=da.count&level=2",
    ] {
        let sep = if path.contains('?') { '&' } else { '?' };
        let r = get(&app, &format!("/v2/{path}{sep}as_of={day}")).await;
        assert_eq!(r.status, StatusCode::FOUND, "{path}: {}", r.json());
        assert_eq!(r.header("location"), format!("/v2/r/{dv2}/{path}"));
    }
    let r = get(
        &app,
        "/v2/data?indicators=da.count&geo=ZZ11&as_of=1999-01-01",
    )
    .await;
    assert_eq!(
        (r.status, code(&r).as_str()),
        (StatusCode::NOT_FOUND, "unknown_release")
    );
    let r = get(
        &app,
        &format!("/v2/r/{dv1}/data?indicators=da.count&geo=ZZ11&as_of={day}"),
    )
    .await;
    assert_eq!(code(&r), "invalid_query");
    // CSV of series and map; Parquet frame with a permalink
    let r = get(
        &app,
        "/v2/indicators/da.count/series?geo=ZZ11,ZZ21&dims=sex=total&format=csv",
    )
    .await;
    let text = String::from_utf8(r.body.to_vec()).expect("utf-8");
    assert!(text.starts_with("indicator,geo,geo_name,"), "{text}");
    assert!(
        text.contains("\r\nda.count,ZZ11,Unit ZZ11,2,2020,sex=total,100.25,"),
        "{text}"
    );
    assert_eq!(text.split("\r\n").filter(|l| !l.is_empty()).count(), 7);
    let r = get(
        &app,
        "/v2/indicators/da.count/map?level=2&dims=sex=total&format=csv",
    )
    .await;
    let text = String::from_utf8(r.body.to_vec()).expect("utf-8");
    assert!(
        text.contains("\r\nda.count,ZZ21,Unit ZZ21,2,2022,sex=total,220.25,"),
        "{text}"
    );
    let r = get(
        &app,
        "/v2/frame?indicators=da.count&level=2&dims=sex=total&format=parquet",
    )
    .await;
    assert_eq!(
        r.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&r.body)
    );
    assert_eq!(r.header("content-type"), "application/vnd.apache.parquet");
    assert!(r.header("link").contains("rel=\"permalink\""));
    let reader = ParquetRecordBatchReaderBuilder::try_new(r.body.clone()).expect("parquet frame");
    let rows: usize = reader
        .build()
        .expect("reader")
        .map(|b| b.expect("batch").num_rows())
        .sum();
    assert_eq!(rows, 3, "one row per code");
    let r = get(
        &app,
        &format!("/v2/r/{dv1}/frame?indicators=da.count&level=2&dims=sex=female&format=parquet"),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);

    run.finish(lanka_ingest::run::RunStatus::Succeeded, "ok")
        .await
        .expect("finish");
    pool.close().await;
}
