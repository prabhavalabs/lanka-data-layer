//! The MCP protocol surface over the real Streamable HTTP router: version
//! negotiation, `tools/list`, tool annotations, result rules, error hints.
//! No database needed: tools that read only the catalogue run for real; the
//! rest fail at validation, before any query.

mod common;

use axum::http::StatusCode;
use common::{Client, context, text_of};
use lanka_mcp::PROTOCOL_VERSIONS;
use serde_json::{Value, json};

#[test]
fn the_protocol_version_list_is_the_sdks() {
    let v: Vec<&str> = PROTOCOL_VERSIONS.iter().map(|p| p.as_str()).collect();
    assert_eq!(
        v,
        [
            "2024-11-05",
            "2025-03-26",
            "2025-06-18",
            "2025-11-25",
            "2026-07-28"
        ]
    );
}

#[tokio::test]
async fn initialize_answers_with_the_clients_version_when_supported() {
    let mut c = Client::new(context());
    for version in ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"] {
        let v = c.initialize(version).await;
        assert_eq!(v["result"]["protocolVersion"], version, "{v}");
        assert_eq!(v["result"]["serverInfo"]["name"], "lanka-data-layer");
        assert_eq!(
            v["result"]["serverInfo"]["version"],
            env!("CARGO_PKG_VERSION")
        );
        assert!(v["result"]["capabilities"]["tools"].is_object());
        assert!(
            v["result"]["instructions"]
                .as_str()
                .is_some_and(|s| s.contains("p-codes"))
        );
    }
}

#[tokio::test]
async fn initialize_falls_back_to_the_newest_handshake_version() {
    let mut c = Client::new(context());
    // an unsupported version, one from the future, and 2026-07-28 (which has no handshake)
    for asked in ["1999-01-01", "2030-12-31", "2026-07-28"] {
        let v = c.initialize(asked).await;
        assert_eq!(
            v["result"]["protocolVersion"], "2025-11-25",
            "asked {asked}: {v}"
        );
    }
}

#[tokio::test]
async fn server_discover_lists_every_supported_version() {
    let c = Client::new(context());
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": { "name": "test-client", "version": "1.0.0" },
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    let (status, v) = c
        .post(
            json!({ "jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": { "_meta": meta } }),
            Some("2026-07-28"),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let listed: Vec<&str> = v["result"]["supportedVersions"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let want: Vec<&str> = PROTOCOL_VERSIONS.iter().map(|p| p.as_str()).collect();
    assert_eq!(listed, want, "{v}");
}

#[tokio::test]
async fn an_unsupported_header_version_is_refused() {
    let c = Client::new(context());
    let (status, _) = c
        .post(
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            Some("1999-01-01"),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn tools_list_is_the_registered_set_and_read_only() {
    let mut c = Client::new(context());
    let v = c.rpc("tools/list", json!({})).await;
    let tools = v["result"]["tools"].as_array().expect("tools");
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(
        names,
        [
            "search_catalog",
            "describe_dataset",
            "describe_indicator",
            "resolve_place",
            "get_area_profile",
            "analyze_point",
            "query_indicator",
            "rank_areas",
            "compare_areas",
            "compare_series",
            "related_series",
            "answer_guide",
            "find_features",
            "get_provenance",
            "get_download",
            "list_releases",
            "get_changelog",
            "list_analysis_methods",
        ],
        "no analysis engine and no app plane in this context"
    );
    for t in tools {
        let a = &t["annotations"];
        assert_eq!(a["readOnlyHint"], true, "{}", t["name"]);
        assert_eq!(a["destructiveHint"], false, "{}", t["name"]);
        assert_eq!(a["idempotentHint"], true, "{}", t["name"]);
        assert_eq!(a["openWorldHint"], false, "{}", t["name"]);
        assert_eq!(t["inputSchema"]["type"], "object", "{}", t["name"]);
        assert!(
            t["description"].as_str().is_some_and(|d| d.len() > 30),
            "{}",
            t["name"]
        );
        assert!(t["title"].as_str().is_some(), "{}", t["name"]);
    }
}

/// ADR 0030 §3 over MCP: `{data, meta, links}` with REST's meta members.
fn assert_envelope(result: &Value) {
    let s = &result["structuredContent"];
    assert!(!s["data"].is_null(), "{s}");
    let m = &s["meta"];
    assert_eq!(m["contract_version"], 3, "{s}");
    assert!(
        m["request_id"].as_str().is_some_and(|r| r.len() >= 8),
        "{s}"
    );
    assert!(m["data_version"].is_string(), "{s}");
    for k in ["dataset_versions", "sources", "licences", "notices"] {
        assert!(m[k].is_array(), "meta.{k} missing in {s}");
    }
    assert!(s["links"]["related"].is_array(), "{s}");
    assert!(s["links"]["self"]["tool"].is_string(), "{s}");
}

/// ADR 0030 §4 over MCP: `isError` and the problem document.
fn assert_problem(result: &Value, code: &str) {
    assert_eq!(result["isError"], true, "{result}");
    let p = &result["structuredContent"];
    assert_eq!(p["code"], code, "{p}");
    for k in [
        "type",
        "title",
        "status",
        "detail",
        "instance",
        "request_id",
    ] {
        assert!(!p[k].is_null(), "{k} missing in {p}");
    }
    assert!(
        p["type"]
            .as_str()
            .is_some_and(|t| t.ends_with(&format!("/developers/errors#{code}"))),
        "{p}"
    );
    assert!(
        text_of(result).starts_with(&format!("ERROR {code}")),
        "{}",
        text_of(result)
    );
}

#[tokio::test]
async fn search_catalog_finds_datasets_and_indicators() {
    let mut c = Client::new(context());
    let r = c
        .call("search_catalog", json!({ "query": "population" }))
        .await;
    assert_eq!(r["isError"], false, "{r}");
    assert_envelope(&r);
    let s = &r["structuredContent"];
    assert_eq!(s["meta"]["data_version"], "20261122.3");
    let ind: Vec<&str> = s["data"]["indicators"]
        .as_array()
        .map(|a| a.iter().filter_map(|i| i["id"].as_str()).collect())
        .unwrap_or_default();
    assert!(ind.contains(&"census.pop_total"), "{ind:?}");
    assert!(ind.contains(&"exp.flood_pop_share"), "{ind:?}");
    // attribution and licences of what was returned
    let attribution: Vec<&str> = s["meta"]["sources"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x["attribution"].as_str()).collect())
        .unwrap_or_default();
    assert!(attribution.contains(&"DCS, Census 2024"), "{attribution:?}");
    assert!(
        s["meta"]["licences"]
            .as_array()
            .is_some_and(|l| l.iter().any(|x| x["status"] == "permission_unclear"))
    );
    // ready-to-send next calls
    let next = s["links"]["related"].as_array().expect("related");
    assert!(
        next.iter()
            .any(|n| n["tool"] == "describe_dataset" && n["arguments"]["dataset_id"].is_string()),
        "{next:?}"
    );
    // a modelled indicator is in the list: the estimate notice leads the text
    assert!(s["meta"]["estimate_notice"].is_string(), "{s}");
    let text = text_of(&r);
    assert!(text.starts_with("ESTIMATE:"), "{text}");
    assert!(
        text.contains("census.pop_total") && text.contains("data_version: 20261122.3"),
        "{text}"
    );
    assert!(
        text.contains("permission_unclear"),
        "licence status in the footer: {text}"
    );
}

#[tokio::test]
async fn search_catalog_filters_and_names_unknown_words() {
    let mut c = Client::new(context());
    let r = c
        .call(
            "search_catalog",
            json!({ "query": "population", "class": "official" }),
        )
        .await;
    let ids: Vec<&str> = r["structuredContent"]["data"]["indicators"]
        .as_array()
        .map(|a| a.iter().filter_map(|i| i["id"].as_str()).collect())
        .unwrap_or_default();
    assert_eq!(ids, ["census.pop_total"]);
    assert!(
        r["structuredContent"]["meta"]["estimate_notice"].is_null(),
        "official only: no notice"
    );
    assert!(!text_of(&r).starts_with("ESTIMATE:"));
    let none = c
        .call("search_catalog", json!({ "query": "population zzz" }))
        .await;
    // the nearest matches, and the word nothing is held on
    let d = &none["structuredContent"]["data"];
    assert_eq!(d["exact"], false, "{d}");
    assert_eq!(d["not_found"], json!(["zzz"]), "{d}");
    assert_eq!(d["totals"]["indicators"], 2, "{d}");
    assert!(text_of(&none).contains("NO DATA on: zzz"));
    let none = c.call("search_catalog", json!({ "query": "zzz" })).await;
    assert_eq!(none["structuredContent"]["data"]["totals"]["indicators"], 0);
    let bad = c
        .call(
            "search_catalog",
            json!({ "query": "x", "class": "nonsense" }),
        )
        .await;
    assert_problem(&bad, "invalid_parameter");
    assert!(
        bad["structuredContent"]["errors"][0]["valid"].is_array(),
        "{bad}"
    );
}

#[tokio::test]
async fn describe_indicator_gives_the_definition_and_next_calls() {
    let mut c = Client::new(context());
    let r = c
        .call(
            "describe_indicator",
            json!({ "indicator_id": "census.pop_total" }),
        )
        .await;
    assert_eq!(r["isError"], false, "{r}");
    assert_envelope(&r);
    let text = text_of(&r);
    assert!(
        text.contains("INDICATOR census.pop_total") && text.contains("Census reference night 2024"),
        "{text}"
    );
    let missing = c
        .call(
            "describe_indicator",
            json!({ "indicator_id": "census.nope" }),
        )
        .await;
    assert_problem(&missing, "unknown_indicator");
    assert_eq!(missing["structuredContent"]["status"], 404);
    assert!(
        missing["structuredContent"]["related"][0]["tool"] == "search_catalog",
        "{missing}"
    );
}

#[tokio::test]
async fn resolve_place_validates_before_the_database() {
    let mut c = Client::new(context());
    // neither a name nor a point
    let r = c.call("resolve_place", json!({})).await;
    assert_problem(&r, "invalid_parameter");
    assert_eq!(r["structuredContent"]["tool"], "resolve_place");
    assert_eq!(r["structuredContent"]["data_version"], "20261122.3");
    // both
    let r = c
        .call(
            "resolve_place",
            json!({ "query": "Kandy", "lat": 7.29, "lon": 80.63 }),
        )
        .await;
    assert_eq!(r["isError"], true);
    // a point outside the grid: answered from the profile alone, with REST's hint
    let r = c
        .call("resolve_place", json!({ "lat": 0.0, "lon": 0.0 }))
        .await;
    assert_problem(&r, "not_in_coverage");
    assert!(
        r["structuredContent"]["errors"][0]["message"]
            .as_str()
            .is_some_and(|m| m.contains("Sri Lanka")),
        "{r}"
    );
    // a lone coordinate
    let r = c.call("resolve_place", json!({ "lat": 7.29 })).await;
    assert_eq!(r["isError"], true);
}

#[tokio::test]
async fn data_tools_reject_bad_arguments_with_hints() {
    let mut c = Client::new(context());
    for args in [
        json!({"indicator_id":"budget.actual","geo":"LK","limit":501}),
        json!({"indicator_id":"budget.actual","geo":"LK","limit":0}),
        json!({"indicator_id":"budget.actual","geo":"LK","include":"anything"}),
    ] {
        let r = c.call("query_indicator", args).await;
        assert_eq!(r["isError"], true);
    }
    let r = c
        .call(
            "query_indicator",
            json!({ "indicator_id": "census.pop_total" }),
        )
        .await;
    assert_eq!(r["isError"], true, "needs geo or level");
    let r = c
        .call(
            "query_indicator",
            json!({ "indicator_id": "census.pop_total", "level": 9 }),
        )
        .await;
    assert_problem(&r, "invalid_parameter");
    assert!(
        r["structuredContent"]["errors"][0]["valid"].is_array(),
        "{r}"
    );
    let r = c
        .call(
            "rank_areas",
            json!({ "indicator_id": "census.pop_total", "level": 2, "order": "sideways" }),
        )
        .await;
    assert_problem(&r, "invalid_parameter");
    assert_eq!(
        r["structuredContent"]["errors"][0]["valid"],
        json!(["desc", "asc"])
    );
    let r = c
        .call(
            "compare_areas",
            json!({ "geo": ["LK11"], "indicator_ids": ["census.pop_total"] }),
        )
        .await;
    assert_eq!(r["isError"], true, "two areas at least");
    let r = c.call("get_area_profile", json!({ "geo": "XX1" })).await;
    assert_eq!(r["isError"], true);
    assert_eq!(
        r["structuredContent"]["related"][0]["tool"],
        "resolve_place"
    );
    let r = c
        .call("find_features", json!({ "dataset": "hospitals-demo", "near": { "lat": 7.0, "lon": 80.0 }, "within": "LK11" }))
        .await;
    assert_eq!(r["isError"], true);
}

#[tokio::test]
async fn list_analysis_methods_runs_without_an_engine() {
    let mut c = Client::new(context());
    let r = c.call("list_analysis_methods", json!({ "tier": 1 })).await;
    assert_eq!(r["isError"], false, "{r}");
    let methods = r["structuredContent"]["data"]["methods"]
        .as_array()
        .expect("methods");
    assert!(methods.iter().any(|m| m["id"] == "relate"));
    assert!(
        methods.iter().all(|m| m["runnable_by_mcp"] == false),
        "no engine here: nothing is runnable"
    );
    assert_eq!(r["structuredContent"]["data"]["runnable"], false);
    assert!(
        !text_of(&r).contains("analyze_relationship("),
        "no follow-up to an unregistered tool"
    );
    assert!(methods.iter().all(|m| m["tier"] == 1));
    assert!(
        r["structuredContent"]["data"]["guards"]
            .as_array()
            .is_some_and(|g| g.len() >= 20)
    );
    assert!(text_of(&r).contains("never causal"));
}

#[tokio::test]
async fn an_unknown_tool_is_a_protocol_error_and_unregistered_tools_are_unknown() {
    let mut c = Client::new(context());
    for name in [
        "nope",
        "analyze_relationship",
        "get_analysis",
        "create_map_link",
    ] {
        let v = c
            .rpc("tools/call", json!({ "name": name, "arguments": {} }))
            .await;
        assert!(v["error"].is_object(), "{name}: {v}");
        assert!(v["error"]["data"]["tools"].is_array());
    }
}

#[tokio::test]
async fn results_stay_inside_the_limits() {
    use lanka_mcp::out::{Call, Out, finish};
    let cat = common::catalog();
    let rows: Vec<Value> = (0..2000)
        .map(|i| json!({ "geo": format!("LK{i}"), "note": "x".repeat(600) }))
        .collect();
    let r = finish(
        &cat,
        &Call::new("query_indicator", json!({})),
        Out::new(json!({ "rows": rows }), "many rows".into()).datasets(["census-demo"]),
    );
    let structured = r.structured_content.expect("structured");
    let size = serde_json::to_vec(&structured).map_or(0, |b| b.len())
        + r.content
            .iter()
            .filter_map(|c| c.as_text())
            .map(|t| t.text.len())
            .sum::<usize>();
    assert!(size <= lanka_mcp::MAX_RESULT_BYTES, "{size} bytes");
    let t = &structured["meta"]["truncated"];
    assert_eq!(t["at"], "rows", "{t}");
    assert_eq!(t["of"], 2000, "{t}");
    assert!(t["kept"].as_u64().is_some_and(|k| k > 0 && k < 2000), "{t}");
}

#[tokio::test]
async fn guides_are_a_tool_and_prompts() {
    let mut c = Client::new(context());
    let r = c.call("answer_guide", json!({})).await;
    assert_envelope(&r);
    let list = r["structuredContent"]["data"]["guides"].as_array().cloned();
    let ids: Vec<String> = list
        .unwrap_or_default()
        .iter()
        .filter_map(|g| g["id"].as_str().map(str::to_owned))
        .collect();
    assert!(ids.iter().any(|i| i == "buy-or-rent"), "{ids:?}");
    for id in &ids {
        let g = c.call("answer_guide", json!({ "topic": id })).await;
        assert_eq!(g["isError"], false, "{g}");
        assert!(text_of(&g).contains("THE DATA CANNOT TELL"), "{id}");
    }
    let bad = c.call("answer_guide", json!({ "topic": "lottery" })).await;
    assert_problem(&bad, "invalid_parameter");

    let p = c.rpc("prompts/list", json!({})).await;
    let names: Vec<&str> = p["result"]["prompts"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x["name"].as_str()).collect())
        .unwrap_or_default();
    assert_eq!(names, ids, "{p}");
    let one = c
        .rpc(
            "prompts/get",
            json!({ "name": "buy-or-rent", "arguments": { "details": "a flat in Dehiwala" } }),
        )
        .await;
    let text = one["result"]["messages"][0]["content"]["text"].as_str();
    assert!(
        text.is_some_and(|t| t.contains("a flat in Dehiwala") && t.contains("RULES")),
        "{one}"
    );
    let none = c.rpc("prompts/get", json!({ "name": "lottery" })).await;
    assert_eq!(none["error"]["code"], -32602, "{none}");
}

#[tokio::test]
async fn series_names_are_checked_before_the_database() {
    let mut c = Client::new(context());
    let r = c
        .call(
            "compare_series",
            json!({ "a": "nope.x", "b": "census.pop_total" }),
        )
        .await;
    assert_problem(&r, "unknown_indicator");
    assert_eq!(
        r["structuredContent"]["related"][0]["tool"],
        "search_catalog"
    );
    let r = c.call("related_series", json!({ "series": "x/y" })).await;
    assert_problem(&r, "invalid_parameter");
}

#[tokio::test]
async fn an_unknown_argument_is_a_problem_with_a_suggestion() {
    let mut c = Client::new(context());
    let r = c
        .call(
            "describe_indicator",
            json!({ "indicator_id": "census.pop_total", "indicatorid": 1 }),
        )
        .await;
    assert_problem(&r, "unknown_parameter");
    let item = &r["structuredContent"]["errors"][0];
    assert_eq!(item["parameter"], "indicatorid", "{item}");
    assert_eq!(item["did_you_mean"], "indicator_id", "{item}");
}

#[tokio::test]
async fn success_results_carry_the_request_id_of_the_http_request() {
    let mut c = Client::new(context());
    let args = json!({ "indicator_id": "census.pop_total" });
    let a = c.call("describe_indicator", args.clone()).await;
    let b = c.call("describe_indicator", args).await;
    assert_envelope(&a);
    // one call per request: each gets its own id
    assert_ne!(
        a["structuredContent"]["meta"]["request_id"],
        b["structuredContent"]["meta"]["request_id"]
    );
    assert_eq!(
        a["structuredContent"]["links"]["self"]["arguments"]["indicator_id"],
        "census.pop_total"
    );
}

#[tokio::test]
async fn behind_the_contract_layer_the_call_cites_the_http_request_id() {
    use axum::body::Body;
    use axum::http::{Request, header};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let router = lanka_core::http::contract_layer(
        lanka_mcp::router(context()),
        lanka_core::http::Contract::new(|| lanka_core::http::ContractInfo {
            data_version: Some("20261122.3".into()),
            site: "https://example.org".into(),
        }),
    );
    let call = |args: Value| {
        Request::post("/mcp")
            .header(header::HOST, "mcp.example.org")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header("mcp-method", "tools/call")
            .header("x-request-id", "req-mcp-0001")
            .body(Body::from(
                json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                        "params": { "name": "describe_indicator", "arguments": args } })
                .to_string(),
            ))
            .expect("request")
    };
    for (args, ok) in [
        (json!({ "indicator_id": "census.pop_total" }), true),
        (json!({ "indicator_id": "census.nope" }), false),
    ] {
        let res = router.clone().oneshot(call(args)).await.expect("response");
        assert_eq!(res.headers()["x-request-id"], "req-mcp-0001");
        let bytes = res.into_body().collect().await.expect("body").to_bytes();
        let v: Value = serde_json::from_slice(&bytes).expect("json");
        let s = &v["result"]["structuredContent"];
        if ok {
            assert_eq!(s["meta"]["request_id"], "req-mcp-0001", "{v}");
        } else {
            assert_eq!(s["request_id"], "req-mcp-0001", "{v}");
            assert_eq!(
                s["type"],
                "https://example.org/developers/errors#unknown_indicator"
            );
        }
    }
}

// ───────────────────────────── new tools (no database) ─────────────────────

fn store_with_manifest() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lanka-mcp-test-store-{}-{}",
        std::process::id(),
        lanka_core::request::new_request_id()
    ));
    let rel = dir.join("releases/20261122.3");
    std::fs::create_dir_all(&rel).expect("mkdir");
    let file = |name: &str, bytes: u64, media: &str, gz: bool| {
        json!({
            "name": name, "url": format!("/dl/datasets/census-demo/dsv_0000000000000001/{name}"),
            "bytes": bytes, "sha256": "ab".repeat(32), "media_type": media,
            "compression": if gz { json!("gzip") } else { Value::Null },
        })
    };
    let manifest = json!({
        "manifest_version": 1, "release": "20261122.3", "created_at": "2026-11-22T10:00:00Z",
        "previous_release": "20261122.2", "notes": null, "files": [],
        "datasets": [
            {
                "id": "census-demo", "title": "census-demo title", "kind": "indicators",
                "dsv": "dsv_0000000000000001", "vintage": null, "first_release": "20261122.1",
                "rows": 10, "redistribution": "api", "in_aggregate": false,
                "licences": [{ "id": "lk-gov-unstated", "spdx": null, "status": "permission_unclear", "url": null, "redistribution": "api" }],
                "sources": [{ "id": "dcs", "publisher": "Department of Census and Statistics", "title": "dcs source", "homepage": "https://example.org", "licence": "lk-gov-unstated", "attribution": "DCS, Census 2024" }],
                "attribution": ["DCS, Census 2024"],
                "path": "/dl/datasets/census-demo/dsv_0000000000000001/",
                "files": [
                    file("data.parquet", 2048, "application/vnd.apache.parquet", false),
                    file("data.csv.gz", 1024, "text/csv", true),
                    file("README.md", 300, "text/markdown", false),
                ]
            },
            {
                "id": "hospitals-demo", "title": "hospitals-demo title", "kind": "features",
                "dsv": "dsv_0000000000000003", "vintage": null, "first_release": "20261122.1",
                "rows": 0, "redistribution": "link", "in_aggregate": false,
                "licences": [], "sources": [], "attribution": [], "path": null, "files": [],
                "note": "the licence permits linking to the source only: no files; see sources"
            }
        ]
    });
    std::fs::write(
        rel.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).expect("json"),
    )
    .expect("write manifest");
    dir
}

#[tokio::test]
async fn get_download_lists_the_manifest_files() {
    let store = store_with_manifest();
    let mut ctx = context();
    ctx.store_dir = Some(store.clone());
    let mut c = Client::new(ctx);
    let r = c
        .call("get_download", json!({ "dataset_id": "census-demo" }))
        .await;
    assert_eq!(r["isError"], false, "{r}");
    assert_envelope(&r);
    let d = &r["structuredContent"]["data"];
    assert_eq!(d["from_manifest"], true);
    assert_eq!(d["redistribution"], "api");
    assert_eq!(d["dsv"], "dsv_0000000000000001");
    let files = d["files"].as_array().expect("files");
    assert_eq!(files.len(), 3);
    assert_eq!(files[0]["sha256"], "ab".repeat(32));
    assert_eq!(files[1]["bytes"], 1024);
    assert_eq!(d["manifest"], "/dl/releases/20261122.3/manifest.json");
    assert!(text_of(&r).contains("data.csv.gz"), "{}", text_of(&r));
    // format filter: the data file of that format plus the documentation
    let r = c
        .call(
            "get_download",
            json!({ "dataset_id": "census-demo", "format": "csv" }),
        )
        .await;
    let names: Vec<&str> = r["structuredContent"]["data"]["files"]
        .as_array()
        .map(|a| a.iter().filter_map(|f| f["name"].as_str()).collect())
        .unwrap_or_default();
    assert_eq!(names, ["data.csv.gz", "README.md"]);
    // a link-tier dataset says why there are no files
    let r = c
        .call("get_download", json!({ "dataset_id": "hospitals-demo" }))
        .await;
    assert_eq!(r["isError"], false, "{r}");
    let d = &r["structuredContent"]["data"];
    assert!(d["files"].as_array().is_some_and(Vec::is_empty));
    assert!(
        d["note"].as_str().is_some_and(|n| n.contains("linking")),
        "{d}"
    );
    // unknown dataset → unknown_dataset with a suggestion
    let r = c
        .call("get_download", json!({ "dataset_id": "census-dem" }))
        .await;
    assert_problem(&r, "unknown_dataset");
    assert_eq!(
        r["structuredContent"]["errors"][0]["did_you_mean"],
        "census-demo"
    );
    let r = c
        .call(
            "get_download",
            json!({ "dataset_id": "census-demo", "format": "xlsx" }),
        )
        .await;
    assert_problem(&r, "invalid_parameter");
    let _ = std::fs::remove_dir_all(store);
}

#[tokio::test]
async fn get_download_without_a_manifest_says_where_the_files_are() {
    let mut c = Client::new(context());
    let r = c
        .call("get_download", json!({ "dataset_id": "census-demo" }))
        .await;
    assert_eq!(r["isError"], false, "{r}");
    let d = &r["structuredContent"]["data"];
    assert_eq!(d["from_manifest"], false);
    assert_eq!(d["redistribution"], "bulk", "the fixture licences are bulk");
    assert_eq!(d["path"], "/dl/datasets/census-demo/dsv_0000000000000001/");
    assert!(
        d["note"].as_str().is_some_and(|n| n.contains("manifest")),
        "{d}"
    );
}

fn point_context() -> lanka_mcp::McpContext {
    use lanka_core::query::{AreaRef, ReverseResult};
    let mut ctx = context();
    let area = |pcode: &str, level: i16, name: &str| AreaRef {
        pcode: pcode.into(),
        level,
        name_en: name.into(),
        name_si: None,
        name_ta: None,
    };
    ctx.reverse = Some(std::sync::Arc::new(move |lat, lon| {
        Some(ReverseResult {
            lat,
            lon,
            cell_id: 42,
            unit: area("LK1103005", 4, "Kollupitiya"),
            ancestors: vec![
                area("LK1", 1, "Western"),
                area("LK", 0, "Sri Lanka"),
                area("LK11", 2, "Colombo"),
                area("LK1103", 3, "Colombo DS"),
            ],
            match_kind: "contains".into(),
            distance_m: None,
        })
    }));
    ctx.grids = Some(std::sync::Arc::new(|_lat, _lon, km| {
        Some(lanka_mcp::GridProbe {
            cell_id: 42,
            values: vec![lanka_mcp::GridValue {
                layer: "terrain.elevation".into(),
                period: "2015".into(),
                dataset: "derived-flood".into(),
                indicator: None,
                dims: String::new(),
                unit: "m".into(),
                value: Some(4.0),
            }],
            population: Some(lanka_mcp::GridRadius {
                layer: "worldpop.population".into(),
                period: "2025".into(),
                dataset: "derived-flood".into(),
                unit: "{person}".into(),
                km,
                stat: "sum".into(),
                value: Some(123_456.0),
                cells: 100,
                cells_with_data: 90,
                area_km2: 1.2,
            }),
        })
    }));
    ctx
}

#[tokio::test]
async fn analyze_point_combines_units_grids_and_population() {
    let mut c = Client::new(point_context());
    let r = c
        .call(
            "analyze_point",
            json!({ "lat": 6.91, "lon": 79.85, "radius_km": 2 }),
        )
        .await;
    assert_eq!(r["isError"], false, "{r}");
    assert_envelope(&r);
    let d = &r["structuredContent"]["data"];
    let levels: Vec<i64> = d["units"]
        .as_array()
        .map(|a| a.iter().filter_map(|u| u["level"].as_i64()).collect())
        .unwrap_or_default();
    assert_eq!(levels, [0, 1, 2, 3, 4], "country first: {d}");
    assert_eq!(d["grid"]["population"]["km"], 2.0);
    assert_eq!(d["grid"]["population"]["value"], 123_456.0);
    assert_eq!(d["grid"]["values"][0]["layer"], "terrain.elevation");
    assert!(
        d["nearest"]
            .as_object()
            .is_some_and(serde_json::Map::is_empty),
        "no facility dataset in the fixture catalogue"
    );
    // modelled values: the estimate notice leads
    assert!(text_of(&r).starts_with("ESTIMATE:"), "{}", text_of(&r));
    assert!(text_of(&r).contains("population within 2 km: 123456"));
    let related = r["structuredContent"]["links"]["related"]
        .as_array()
        .expect("related");
    assert!(
        related
            .iter()
            .any(|n| n["tool"] == "get_area_profile" && n["arguments"]["geo"] == "LK1103005")
    );
    // over the radius limit
    let r = c
        .call(
            "analyze_point",
            json!({ "lat": 6.91, "lon": 79.85, "radius_km": 80 }),
        )
        .await;
    assert_problem(&r, "limit_exceeded");
    assert_eq!(
        r["structuredContent"]["errors"][0]["parameter"],
        "radius_km"
    );
}

#[tokio::test]
async fn analyze_point_without_grids_says_so() {
    let mut ctx = point_context();
    ctx.grids = None;
    let mut c = Client::new(ctx);
    let r = c
        .call("analyze_point", json!({ "lat": 6.91, "lon": 79.85 }))
        .await;
    assert_eq!(r["isError"], false, "{r}");
    let s = &r["structuredContent"];
    assert!(s["data"]["grid"].is_null());
    assert_eq!(s["data"]["radius_km"], 5.0);
    assert!(
        s["meta"]["notices"][0]
            .as_str()
            .is_some_and(|n| n.contains("grid values are not available")),
        "{s}"
    );
}

#[tokio::test]
async fn provenance_and_changelog_validate_before_the_database() {
    let mut c = Client::new(context());
    let r = c.call("get_provenance", json!({ "obs_id": "abc" })).await;
    assert_problem(&r, "invalid_parameter");
    let r = c.call("get_provenance", json!({ "obs_id": -4 })).await;
    assert_problem(&r, "invalid_parameter");
    let r = c
        .call("get_changelog", json!({ "data_version": "latest" }))
        .await;
    assert_problem(&r, "invalid_parameter");
    assert_eq!(
        r["structuredContent"]["errors"][0]["parameter"],
        "data_version"
    );
    // the database is unreachable here: a 503 problem, never the driver's message
    let r = c.call("get_provenance", json!({ "obs_id": 7 })).await;
    assert_eq!(r["isError"], true, "{r}");
    let code = r["structuredContent"]["code"].as_str().unwrap_or_default();
    assert!(
        matches!(code, "unavailable" | "internal_error" | "not_found"),
        "{r}"
    );
}

#[tokio::test]
async fn public_reads_are_bounded_and_keep_the_rest_metadata() {
    use axum::{Json, Router, routing::get};
    let mut ctx = context();
    ctx.public=Some(Router::new().route("/v2/gazettes",get(||async{
        Json(json!({"data":{"items":(0..550).collect::<Vec<_>>()},"meta":{"sources":[],"dataset_versions":[]},"links":{"self":"/v2/gazettes","related":[]}}))
    })));
    let mut client = Client::new(ctx);
    let response = client
        .call(
            "read_public_data",
            json!({"resource":"gazettes","params":{"q":"2412/08 & election"},"select":"/items"}),
        )
        .await;
    let page = &response["structuredContent"]["data"];
    assert_eq!(page["links"]["self"], "/v2/gazettes");
    assert_eq!(page["next_offset"], 500);
    assert_eq!(page["href"], "/v2/gazettes?q=2412%2F08%20%26%20election");
    let last = client
        .call(
            "read_public_data",
            json!({"resource":"gazettes","select":"/items","offset":500}),
        )
        .await;
    assert_eq!(last["structuredContent"]["data"]["value"][49], 549);
    for args in [
        json!({"resource":"../app"}),
        json!({"resource":"gazettes","params":{"unknown":"1"}}),
        json!({"resource":"gazettes/{doc_id}"}),
        json!({"resource":"gazettes","select":"/meta"}),
    ] {
        assert_eq!(client.call("read_public_data", args).await["isError"], true);
    }
}
