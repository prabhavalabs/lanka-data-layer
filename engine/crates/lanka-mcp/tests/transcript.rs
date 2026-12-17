//! The roadmap's acceptance transcript against a loaded database:
//! `resolve_place` → `get_area_profile` → `query_indicator`, and the numbers
//! equal what the shared query core (and therefore REST) returns.
//!
//! Gated: runs only when `LANKA_MCP_TEST_DATABASE_URL` points at a database
//! with a release loaded (read-only use), e.g.
//!
//!   LANKA_MCP_TEST_DATABASE_URL=postgres://lanka:lanka-local-dev@127.0.0.1:55432/lanka \
//!     cargo test -p lanka-mcp --test transcript

mod common;

use std::sync::Arc;

use common::{Client, text_of};
use lanka_core::Catalog;
use lanka_core::db::{self, PoolRole};
use lanka_core::query::{self, SeriesQuery};
use lanka_mcp::McpContext;
use serde_json::{Value, json};

async fn live() -> Option<(McpContext, Arc<Catalog>)> {
    let url = std::env::var("LANKA_MCP_TEST_DATABASE_URL").ok()?;
    let pool = db::connect(&url, PoolRole::Api).await.expect("connect");
    let cat = Arc::new(Catalog::load(&pool).await.expect("catalogue"));
    let shared = Arc::clone(&cat);
    Some((
        McpContext {
            pool,
            catalog: Arc::new(move || Arc::clone(&shared)),
            analysis: None,
            app: None,
            public: None,
            reverse: None,
            grids: None,
            store_dir: None,
        },
        cat,
    ))
}

#[tokio::test(flavor = "multi_thread")]
async fn resolve_place_then_profile_then_series_agree_with_the_core() {
    let Some((ctx, cat)) = live().await else {
        eprintln!("skipping: LANKA_MCP_TEST_DATABASE_URL not set");
        return;
    };
    let pool = ctx.pool.clone();
    let mut c = Client::new(ctx);

    // 1. a name → candidates with p-codes, level, parent chain, confidence
    let r = c.call("resolve_place", json!({ "query": "Colombo" })).await;
    assert_eq!(r["isError"], false, "{r}");
    let cands = r["structuredContent"]["data"]["candidates"]
        .as_array()
        .expect("candidates");
    assert!(!cands.is_empty());
    let best = &cands[0];
    assert_eq!(best["name_en"], "Colombo", "{best}");
    assert_eq!(best["confidence"], 1.0);
    let pcode = best["pcode"].as_str().expect("pcode").to_owned();
    assert!(
        best["ancestors"].as_array().is_some_and(|a| !a.is_empty()),
        "parent chain: {best}"
    );
    assert!(r["structuredContent"]["meta"]["data_version"].is_string());
    assert_eq!(r["structuredContent"]["meta"]["contract_version"], 3);
    assert!(
        r["structuredContent"]["links"]["related"]
            .as_array()
            .is_some_and(|n| n.iter().any(|x| x["tool"] == "get_area_profile"))
    );

    // a point → the same family of answers
    let p = c
        .call("resolve_place", json!({ "lat": 6.9271, "lon": 79.8612 }))
        .await;
    assert_eq!(p["isError"], false, "{p}");
    assert_eq!(
        p["structuredContent"]["data"]["candidates"][0]["match"],
        "contains"
    );

    // 2. the profile of that p-code equals the core's
    let prof = c.call("get_area_profile", json!({ "geo": pcode })).await;
    assert_eq!(prof["isError"], false, "{prof}");
    let (core_profile, _) = query::area_profile(
        &pool,
        &cat,
        &query::parse_pcode(&cat, &pcode).expect("pcode"),
    )
    .await
    .expect("core profile");
    let groups = &prof["structuredContent"]["data"]["groups"];
    let mut seen = 0usize;
    for (_, rows) in groups.as_object().expect("groups") {
        for i in rows.as_array().expect("rows") {
            let id = i["indicator_id"].as_str().expect("id");
            let core = core_profile
                .indicators
                .iter()
                .find(|x| x.indicator_id == id)
                .expect("in core");
            assert_eq!(i["period"], core.period);
            assert_eq!(
                i["values"].as_array().map(Vec::len),
                Some(core.values.len()),
                "{id}"
            );
            for (a, b) in i["values"]
                .as_array()
                .unwrap_or(&Vec::new())
                .iter()
                .zip(&core.values)
            {
                assert_eq!(a["value"].as_f64(), b.value, "{id}");
                assert_eq!(a["basis"], b.basis.as_str());
            }
            seen += 1;
        }
    }
    assert!(seen > 0, "an area profile with values");
    assert!(text_of(&prof).contains("AREA "), "{}", text_of(&prof));

    // 3. a series for the first indicator of the profile: same points as the core
    let first = core_profile
        .indicators
        .iter()
        .find(|i| i.class == "official")
        .unwrap_or(&core_profile.indicators[0]);
    let q = c
        .call(
            "query_indicator",
            json!({ "indicator_id": first.indicator_id, "geo": [pcode] }),
        )
        .await;
    assert_eq!(q["isError"], false, "{q}");
    let core = query::series(
        &pool,
        &cat,
        &first.indicator_id,
        &SeriesQuery {
            geos: vec![pcode.clone()],
            ..SeriesQuery::default()
        },
    )
    .await
    .expect("core series");
    let want: Vec<(String, Option<f64>)> = core
        .series
        .iter()
        .flat_map(|l| l.points.iter().map(|p| (p.period.clone(), p.value)))
        .collect();
    let rows = q["structuredContent"]["data"]["rows"]
        .as_array()
        .expect("rows");
    let got: Vec<(String, Option<f64>)> = rows
        .iter()
        .map(|r| {
            (
                r["period"].as_str().unwrap_or("").to_owned(),
                r["value"].as_f64(),
            )
        })
        .collect();
    assert_eq!(got, want);
    assert!(
        rows.iter()
            .all(|r| r["basis"].is_string() && r["status"].is_string()),
        "basis and status on every row"
    );
    let s = &q["structuredContent"];
    assert!(
        s["meta"]["sources"]
            .as_array()
            .is_some_and(|a| !a.is_empty()),
        "{s}"
    );
    assert!(
        s["meta"]["licences"]
            .as_array()
            .is_some_and(|a| !a.is_empty()),
        "{s}"
    );
    assert!(
        s["meta"]["dataset_versions"]
            .as_array()
            .is_some_and(|a| !a.is_empty()),
        "{s}"
    );

    // rank_areas at the level of the profile's children: 1 = highest, values equal the core's map
    let level = (core_profile.level + 1).min(2);
    let rk = c
        .call(
            "rank_areas",
            json!({ "indicator_id": first.indicator_id, "level": level, "limit": 5 }),
        )
        .await;
    if rk["isError"] == false {
        let rows = rk["structuredContent"]["data"]["rows"]
            .as_array()
            .expect("rank rows");
        assert!(
            rows.windows(2)
                .all(|w| w[0]["value"].as_f64() >= w[1]["value"].as_f64()),
            "{rows:?}"
        );
        assert_eq!(rows[0]["rank"], 1);
    }

    // the catalogue search works on the real catalogue and cites sources
    let s = c
        .call("search_catalog", json!({ "query": "population" }))
        .await;
    assert_eq!(s["isError"], false, "{s}");
    assert!(
        s["structuredContent"]["data"]["datasets"]
            .as_array()
            .is_some_and(|d| !d.is_empty())
    );
    let _: Value = s;

    // get_provenance: the value of the first series row, traced; equal to the core
    let obs = rows
        .iter()
        .find_map(|r| r["obs_id"].as_i64())
        .expect("an obs_id on the series rows");
    let pv = c.call("get_provenance", json!({ "obs_id": obs })).await;
    assert_eq!(pv["isError"], false, "{pv}");
    let core = query::provenance(&pool, &cat, obs)
        .await
        .expect("core provenance");
    let d = &pv["structuredContent"]["data"];
    assert_eq!(d["obs_id"], obs);
    assert_eq!(d["dataset_id"], core.dataset_id);
    assert_eq!(d["dsv"], core.dsv);
    assert_eq!(d["value"].as_f64(), core.value);
    assert_eq!(d["geo_code"], pcode.as_str());
    assert_eq!(
        pv["structuredContent"]["meta"]["dataset_versions"][0]["dataset"],
        core.dataset_id
    );
    eprintln!(
        "get_provenance structuredContent:\n{}",
        serde_json::to_string_pretty(&pv["structuredContent"]).unwrap_or_default()
    );

    // get_changelog: the current release, against the previous one
    let ch = c.call("get_changelog", json!({})).await;
    assert_eq!(ch["isError"], false, "{ch}");
    let d = &ch["structuredContent"]["data"];
    assert_eq!(d["data_version"].as_str(), cat.data_version.as_deref());
    assert_eq!(d["is_current"], true);
    for k in ["added", "changed", "removed"] {
        assert!(d[k].is_array(), "{k}: {d}");
    }
    if let Some(prev) = d["previous_data_version"].as_str() {
        let older = c
            .call("get_changelog", json!({ "data_version": prev }))
            .await;
        assert_eq!(older["isError"], false, "{older}");
        assert_eq!(older["structuredContent"]["data"]["is_current"], false);
    }
    let missing = c
        .call("get_changelog", json!({ "data_version": "19990101.1" }))
        .await;
    assert_eq!(missing["isError"], true);
    assert_eq!(missing["structuredContent"]["code"], "unknown_release");
    assert_eq!(missing["structuredContent"]["status"], 404);

    // analyze_point in Colombo: the unit chain down to the GN division, and
    // (without mapped grids in this context) a notice instead of grid values
    let ap = c
        .call(
            "analyze_point",
            json!({ "lat": 6.9271, "lon": 79.8612, "radius_km": 3 }),
        )
        .await;
    assert_eq!(ap["isError"], false, "{ap}");
    let d = &ap["structuredContent"]["data"];
    let units = d["units"].as_array().expect("units");
    assert_eq!(units[0]["pcode"], "LK");
    assert_eq!(
        units.last().map(|u| &u["pcode"]),
        p["structuredContent"]["data"]["candidates"][0].get("pcode")
    );
    assert!(d["grid"].is_null());
    if cat.datasets.contains_key("osm-hospitals") {
        let h = d["nearest"]["osm-hospitals"].as_array().expect("hospitals");
        assert!(
            h.windows(2)
                .all(|w| w[0]["distance_m"].as_f64() <= w[1]["distance_m"].as_f64()),
            "{h:?}"
        );
    }

    // get_download: without the store's manifest here, the directory and tier from the catalogue
    let dl = c
        .call("get_download", json!({ "dataset_id": core.dataset_id }))
        .await;
    assert_eq!(dl["isError"], false, "{dl}");
    let d = &dl["structuredContent"]["data"];
    assert_eq!(d["from_manifest"], false);
    assert!(d["redistribution"].is_string());
    assert_eq!(
        d["manifest"],
        format!(
            "/dl/releases/{}/manifest.json",
            cat.data_version.as_deref().unwrap_or("")
        )
    );

    // an error path against the real catalogue: isError + the REST problem code
    let bad = c
        .call(
            "rank_areas",
            json!({ "indicator_id": "nope.not_an_indicator", "level": 1 }),
        )
        .await;
    assert_eq!(bad["isError"], true, "{bad}");
    assert_eq!(
        bad["structuredContent"]["code"], "unknown_indicator",
        "{bad}"
    );
    assert_eq!(bad["structuredContent"]["status"], 404);
    assert!(
        bad["structuredContent"]["data_version"].is_string(),
        "{bad}"
    );
}

#[tokio::test]
async fn published_finance_series_resume_without_loss() {
    let Some((ctx, cat)) = live().await else {
        return;
    };
    let pool = ctx.pool.clone();
    let mut client = Client::new(ctx);
    for dataset in [
        "budget-estimates-heads",
        "derived-budget-sector-totals",
        "cbsl-fiscal-operations",
    ] {
        let Some(card) = cat
            .datasets
            .get(dataset)
            .filter(|card| card.current.is_some())
        else {
            continue;
        };
        assert!(!card.indicator_ids.is_empty(), "{dataset}");
        for id in &card.indicator_ids {
            let series = query::series(
                &pool,
                &cat,
                id,
                &SeriesQuery {
                    geos: vec!["LK".to_owned()],
                    labels: true,
                    ..SeriesQuery::default()
                },
            )
            .await
            .expect("series");
            let coverage = query::indicator_coverage(&pool, &cat, id)
                .await
                .expect("coverage");
            let national = coverage
                .iter()
                .find(|c| c.level == 0)
                .expect("national coverage");
            for line in &series.series {
                let dates: Vec<_> = line
                    .points
                    .iter()
                    .filter(|p| p.value.is_some())
                    .map(|p| p.period.clone())
                    .collect();
                let held = national
                    .combinations
                    .iter()
                    .find(|c| c.dims == line.dims)
                    .map(|c| &c.periods);
                assert_eq!(held, Some(&dates), "{id}");
            }
            let expected: Vec<_> = series
                .series
                .iter()
                .flat_map(|line| {
                    line.points.iter().map(move |p| {
                        let mut row = json!(p);
                        row["geo"] = json!(line.geo);
                        row["name"] = json!(line.name);
                        row["dims"] = json!(line.dims);
                        row
                    })
                })
                .collect();
            assert!(!expected.is_empty(), "empty series {id}");
            let mut args =
                json!({"indicator_id":id, "geo":"LK", "limit":400, "include":"printed_label"});
            let mut offset = 0;
            loop {
                let response = client.call("query_indicator", args.clone()).await;
                assert_eq!(response["isError"], false, "{id} at {offset}");
                let content = &response["structuredContent"];
                let result = &content["result"];
                assert_eq!(result["row_count"], expected.len());
                assert_eq!(result["offset"], offset);
                let page = result["rows"].as_array().expect("rows");
                assert!((1..=400).contains(&page.len()));
                for row in page {
                    assert_eq!(*row, expected[offset], "{id} at {offset}");
                    offset += 1;
                }
                if offset == expected.len() {
                    assert!(result["next_offset"].is_null());
                    break;
                }
                assert_eq!(result["next_offset"], offset);
                args["offset"] = json!(offset);
                assert!(
                    content["next"]
                        .as_array()
                        .expect("next")
                        .iter()
                        .any(|next| next["tool"] == "query_indicator" && next["arguments"] == args),
                    "{id} missing continuation at {offset}"
                );
            }
        }
    }
}
