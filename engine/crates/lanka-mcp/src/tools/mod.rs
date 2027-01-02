//! The tool registry and dispatch. One [`ToolDef`] per tool: the schema, the
//! description and the handler live together, so `tools/list` and
//! `GET /v2/mcp` are generated from the same list.

use std::net::{IpAddr, SocketAddr};

use lanka_core::Catalog;
use rmcp::model::{CallToolResult, Extensions};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::McpContext;
use crate::out::{self, Out, ToolError};

pub mod analysis;
pub mod answers;
pub mod catalog;
pub mod data;
pub mod features;
pub mod maplink;
pub mod places;
pub mod point;
pub mod provenance;
mod public;
pub mod release;

/// What a tool needs beyond the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    Nothing,
    Public,
    /// The analysis engine (`lanka_analysis` pool).
    Analysis,
    /// The app plane (`LANKA_APP_PLANE=on`).
    AppPlane,
}

/// Who is calling: the address behind a Streamable HTTP request (for the
/// snapshot rate limit) and the HTTP request context (its `X-Request-Id`
/// and the public site); nothing over stdio.
#[derive(Debug, Clone, Default)]
pub struct Caller {
    pub ip: Option<IpAddr>,
    /// The REST contract layer's request context, when the call came over HTTP.
    pub request: Option<lanka_core::request::RequestContext>,
}

impl Caller {
    pub(crate) fn from_extensions(ext: &Extensions) -> Self {
        let Some(parts) = ext.get::<axum::http::request::Parts>() else {
            return Self::default();
        };
        let peer = parts
            .extensions
            .get::<axum::extract::ConnectInfo<SocketAddr>>()
            .map(|c| c.0);
        Self {
            ip: lanka_app::rate::client_ip(&parts.headers, peer),
            request: parts
                .extensions
                .get::<lanka_core::request::RequestContext>()
                .cloned(),
        }
    }

    /// What the envelope and the problem cite for a call of `tool`: one
    /// Streamable HTTP POST answers one call, so its request id is the
    /// call's; over stdio every call gets a fresh ULID.
    fn call(&self, ctx: &McpContext, tool: &str, arguments: Value) -> out::Call {
        let mut c = out::Call::new(tool, arguments);
        match &self.request {
            Some(r) => {
                c.request_id.clone_from(&r.request_id);
                c.site.clone_from(&r.site);
            }
            None => c.site = ctx.public_base(),
        }
        c
    }
}

type Handler = for<'a> fn(
    &'a McpContext,
    &'a Catalog,
    Value,
    &'a Caller,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Out, ToolError>> + Send + 'a>,
>;

/// One registered tool.
pub struct ToolDef {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    /// JSON Schema of the arguments.
    pub schema: fn() -> Value,
    /// `false` only for `create_map_link`.
    pub read_only: bool,
    pub needs: Needs,
    handler: Handler,
}

/// Boxes an async tool function into a [`Handler`].
macro_rules! handler {
    ($f:path) => {{
        fn h<'a>(
            ctx: &'a McpContext,
            cat: &'a Catalog,
            args: Value,
            caller: &'a Caller,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<Out, ToolError>> + Send + 'a>,
        > {
            Box::pin($f(ctx, cat, args, caller))
        }
        h as Handler
    }};
}

fn all() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "search_catalog",
            title: "Search the data catalogue",
            description: "Find data by everyday words, e.g. \"potato price\" or \"dollar exchange rate\": single series (ready for compare_series and query_indicator), indicators and datasets, optionally by theme, admin level or class. Says which words the catalogue does not know at all. Start here when you do not know an indicator id.",
            schema: catalog::search_schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(catalog::search_catalog),
        },
        ToolDef {
            name: "describe_dataset",
            title: "Describe a dataset",
            description: "The dataset card: its limits first (what it cannot tell you), then description, sources and licences, indicators, levels, periods, freshness and ready-made example calls.",
            schema: catalog::describe_dataset_schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(catalog::describe_dataset),
        },
        ToolDef {
            name: "describe_indicator",
            title: "Describe an indicator",
            description: "Definition, unit, dimensions and their codes, admin levels, period type, class (official, third_party, derived, estimated), the dataset's limits and the roll-ups that complete it.",
            schema: catalog::describe_indicator_schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(catalog::describe_indicator),
        },
        ToolDef {
            name: "resolve_place",
            title: "Resolve a place name or point to p-codes",
            description: "Turn a place name (English, Sinhala or Tamil) or a latitude/longitude into candidate admin units with p-code, level, parent chain and confidence. p-codes are the only join keys: never pass a name to the data tools.",
            schema: places::resolve_schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(places::resolve_place),
        },
        ToolDef {
            name: "get_area_profile",
            title: "Profile of an area",
            description: "The latest value of every indicator held for one admin unit (country, province, district, DS division, GN division), grouped by class (official, third_party, derived, estimated) with period, basis and source, plus its parent chain and children.",
            schema: places::profile_schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(places::get_area_profile),
        },
        ToolDef {
            name: "analyze_point",
            title: "What is at a point",
            description: "Everything known about one location: the admin units containing it (country to GN division), the value of every served grid layer in its cell (climate, terrain, flood depth, land cover, population; only where the server maps the grids), the modelled population within radius_km (default 5, at most 50), and the nearest hospitals and schools.",
            schema: point::schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(point::analyze_point),
        },
        ToolDef {
            name: "query_indicator",
            title: "Query an indicator",
            description: "Values of one indicator: a time series for up to 25 p-codes (geo), or every unit of one admin level (level, optional parent) for one period. Rows carry basis, status and lo/hi intervals; up to 500 rows per page. Follow next_offset for more. Use include=printed_label with geo for printed names.",
            schema: data::query_schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(data::query_indicator),
        },
        ToolDef {
            name: "rank_areas",
            title: "Rank areas by an indicator",
            description: "The top or bottom units of one admin level (optionally below a parent) for one indicator and period.",
            schema: data::rank_schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(data::rank_areas),
        },
        ToolDef {
            name: "compare_areas",
            title: "Compare areas",
            description: "A table of the latest values of 1–8 indicators for 2–25 p-codes, with each area's rank among all units of its level.",
            schema: data::compare_schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(data::compare_areas),
        },
        ToolDef {
            name: "compare_series",
            title: "Do two series move together?",
            description: "Compare two monthly, quarterly or yearly series over time, e.g. potato prices and inflation: correlation of their changes on the year before, its 95 % range counted with the independent observations they are worth, a plain verdict (none, weak, moderate, strong) and the points. Never causal. Take the series names from search_catalog.",
            schema: answers::compare_schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(answers::compare_series),
        },
        ToolDef {
            name: "related_series",
            title: "What moves with a series",
            description: "The prices, interest rates, exchange rates, trade and tourism series whose yearly changes move with a monthly series, closest first. Use it when compare_series finds no link, to see what the series does follow. An empty list is a finding too.",
            schema: answers::related_schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(answers::related_series),
        },
        ToolDef {
            name: "answer_guide",
            title: "How to answer a common question",
            description: "For questions such as buying or renting a home, inflation next year, business ideas, links between two things, or comparing places: which series to read and why, how to work out the answer, and what the data cannot tell. Without topic it lists the guides and the rules every answer keeps to. Read it before answering a broad question.",
            schema: answers::guide_schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(answers::answer_guide),
        },
        ToolDef {
            name: "find_features",
            title: "Find features",
            description: "Points, lines and polygons of a features dataset (hospitals, schools, roads, …): inside an admin unit or bounding box, or the nearest to a point; filter by kind or name. Returns keys, kinds, names, p-codes and representative points (no geometry).",
            schema: features::find_schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(features::find_features),
        },
        ToolDef {
            name: "get_provenance",
            title: "Provenance of one value",
            description: "Where one value came from: the dataset version that introduced it, the token exactly as published upstream, its locator in the archived source file (sheet/cell, page, URL path), the method, review state and the archived artifact's sha256. Pass an obs_id from query_indicator or get_area_profile.",
            schema: provenance::schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(provenance::get_provenance),
        },
        ToolDef {
            name: "get_download",
            title: "Bulk download files of a dataset",
            description: "The bulk files of a dataset in the current release (Parquet, gzipped CSV or GeoJSON, README, licence, datapackage.json) with URLs, sizes, sha256 checksums, the licence and the redistribution tier. Use it instead of paging through query results; a dataset without files says why.",
            schema: release::download_schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(release::get_download),
        },
        ToolDef {
            name: "read_public_data",
            title: "Read a public record or data layer",
            description: "Search gazettes, inspect government structures, officeholders, people and source documents, or read observation provenance, service status, boundaries, features and grid data. Choose a resource template and supply its path and query parameters in params. Dates use YYYY-MM-DD. For large responses read select_item or each select_fields path using select and offset 0. Continue each level using next_offset until null.",
            schema: public::read_schema,
            read_only: true,
            needs: Needs::Public,
            handler: handler!(public::read),
        },
        ToolDef {
            name: "list_releases",
            title: "List releases",
            description: "Data releases, newest first (data_version, time, notes). Every result's data_version is one of these.",
            schema: catalog::releases_schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(catalog::list_releases),
        },
        ToolDef {
            name: "get_changelog",
            title: "What changed in a release",
            description: "The datasets added, changed (new dataset version, with the row counts of the change) and removed in a release compared with the release before it. Default: the current release; list_releases gives the ids.",
            schema: release::changelog_schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(release::get_changelog),
        },
        ToolDef {
            name: "list_analysis_methods",
            title: "List analysis methods",
            description: "Reference: the statistical methods of the analysis engine, with roles, supports, minimum n, guards and when to use each. It runs nothing itself; `runnable` says whether this server can run any of them.",
            schema: analysis::methods_schema,
            read_only: true,
            needs: Needs::Nothing,
            handler: handler!(analysis::list_analysis_methods),
        },
        ToolDef {
            name: "analyze_relationship",
            title: "Analyse the relationship between two layers",
            description: "How two indicators relate across areas: correlations with intervals, spatially adjusted significance, OLS and robust fits, optional controls. The result is NEVER causal; the text leads with NOT_CAUSAL and every warning guard before the numbers.",
            schema: analysis::relationship_schema,
            read_only: true,
            needs: Needs::Analysis,
            handler: handler!(analysis::analyze_relationship),
        },
        ToolDef {
            name: "get_analysis",
            title: "Fetch a stored analysis",
            description: "A stored analysis result by id (`an_…`), rendered like analyze_relationship. A queued result says so: repeat the call.",
            schema: analysis::get_schema,
            read_only: true,
            needs: Needs::Analysis,
            handler: handler!(analysis::get_analysis),
        },
        ToolDef {
            name: "create_map_link",
            title: "Create a map permalink",
            description: "Store a map of the given layers (indicators by admin level, admin boundaries, features datasets) as an immutable, content-addressed snapshot and return its link `/m/{id}`. The only tool that stores anything; calling it again with the same layers returns the same link.",
            schema: maplink::schema,
            read_only: false,
            needs: Needs::AppPlane,
            handler: handler!(maplink::create_map_link),
        },
    ]
}

/// The tools this server instance serves (those whose backing exists).
#[must_use]
pub fn registered(ctx: &McpContext) -> Vec<ToolDef> {
    all()
        .into_iter()
        .filter(|t| match t.needs {
            Needs::Nothing => true,
            Needs::Public => ctx.public.is_some(),
            Needs::Analysis => ctx.analysis.is_some(),
            Needs::AppPlane => ctx.app.is_some(),
        })
        .collect()
}

/// Runs a tool. `None` = no such tool.
pub async fn call(
    ctx: &McpContext,
    name: &str,
    args: Value,
    caller: &Caller,
) -> Option<CallToolResult> {
    let def = registered(ctx).into_iter().find(|t| t.name == name)?;
    let cat = ctx.catalog();
    let call = caller.call(ctx, name, args.clone());
    let started = std::time::Instant::now();
    let outcome = match unknown_arguments(&(def.schema)(), &args) {
        Some(e) => Err(e),
        None => (def.handler)(ctx, &cat, args, caller).await,
    };
    let res = match outcome {
        Ok(o) => out::finish(&cat, &call, o),
        Err(e) => out::fail(Some(&cat), &call, e),
    };
    tracing::debug!(
        tool = name,
        request_id = %call.request_id,
        ms = started.elapsed().as_millis() as u64,
        error = res.is_error.unwrap_or(false),
        "mcp tool call"
    );
    Some(res)
}

/// ADR 0030 §6: an argument the tool does not take is refused
/// (`unknown_parameter`, listing the valid ones), never silently ignored.
fn unknown_arguments(schema: &Value, args: &Value) -> Option<ToolError> {
    let props = schema["properties"].as_object()?;
    let given = args.as_object()?;
    let valid: Vec<String> = props.keys().cloned().collect();
    let mut e: Option<ToolError> = None;
    for k in given.keys().filter(|k| !props.contains_key(*k)) {
        let item = lanka_core::problem::ProblemItem::new(k.clone(), "not an argument of this tool")
            .suggest(k, valid.clone());
        e = Some(
            e.unwrap_or_else(|| {
                ToolError::coded(
                    lanka_core::problem::ProblemCode::UnknownParameter,
                    format!("This tool does not take `{k}`."),
                )
            })
            .item(item),
        );
    }
    e
}

// ───────────────────────────── argument helpers ────────────────────────────

/// Parses a tool's arguments; a failure is a tool error the model can fix.
pub(crate) fn parse<T: DeserializeOwned>(tool: &str, args: Value) -> Result<T, ToolError> {
    serde_json::from_value(args)
        .map_err(|e| ToolError::bad(format!("{tool}: invalid arguments: {e}")))
}

/// A string or a list of strings (comma-separated text is split).
#[derive(Debug, Clone, Default)]
pub struct StringList(pub Vec<String>);

impl<'de> Deserialize<'de> for StringList {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum One {
            Many(Vec<String>),
            One(String),
        }
        let items = match One::deserialize(d)? {
            One::Many(v) => v,
            One::One(s) => s.split(',').map(str::to_owned).collect(),
        };
        Ok(Self(
            items
                .into_iter()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect(),
        ))
    }
}

/// An admin level: `0`..`4`, `"2"`, `"adm2"`, `"district"`-style words are not guessed.
#[derive(Debug, Clone, Copy)]
pub struct Level(pub i16);

impl<'de> Deserialize<'de> for Level {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum L {
            N(i64),
            S(String),
        }
        let n = match L::deserialize(d)? {
            L::N(n) => n,
            L::S(s) => {
                let t = s.trim().to_lowercase();
                if t == "national" {
                    0
                } else {
                    t.trim_start_matches("adm").parse::<i64>().map_err(|_| {
                        serde::de::Error::custom(format!("level {s:?}: expected 0–4"))
                    })?
                }
            }
        };
        i16::try_from(n)
            .ok()
            .filter(|l| (0..=9).contains(l))
            .map(Self)
            .ok_or_else(|| serde::de::Error::custom(format!("level {n}: expected 0–4")))
    }
}

/// Checks a level against the profile and returns the "available levels" hint.
pub(crate) fn check_level(cat: &Catalog, level: i16) -> Result<(), ToolError> {
    let max = i16::from(cat.profile()?.admin.max_level());
    if (0..=max).contains(&level) {
        Ok(())
    } else {
        Err(ToolError::bad(format!("level {level}: expected 0–{max}"))
            .hints(json!({ "valid": (0..=max).collect::<Vec<_>>(), "levels": level_names(max) })))
    }
}

fn level_names(max: i16) -> Vec<String> {
    (0..=max)
        .map(|l| format!("{l} = {}", out::level_word(i64::from(l))))
        .collect()
}

/// Builds a JSON Schema object.
pub(crate) fn schema(props: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": props,
        "required": required,
        "additionalProperties": false,
    })
}

/// Common dataset-or-indicator not-found follow-up.
pub(crate) fn search_hint(text: &str) -> out::Next {
    out::Next::new(
        "search_catalog",
        json!({ "query": text }),
        "find the right id",
    )
}

/// `path?k=v&…` with the present values percent-encoded (RFC 3986
/// unreserved characters and `,` `:` kept): the REST equivalent of a call.
pub(crate) fn query_string(path: &str, pairs: &[(&str, Option<&str>)]) -> String {
    fn enc(s: &str) -> String {
        let mut o = String::with_capacity(s.len());
        for b in s.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b',' | b':') {
                o.push(char::from(b));
            } else {
                o.push_str(&format!("%{b:02X}"));
            }
        }
        o
    }
    let q: Vec<String> = pairs
        .iter()
        .filter_map(|(k, v)| {
            v.filter(|v| !v.trim().is_empty())
                .map(|v| format!("{k}={}", enc(v)))
        })
        .collect();
    if q.is_empty() {
        path.to_owned()
    } else {
        format!("{path}?{}", q.join("&"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_strings_encode_values() {
        assert_eq!(
            query_string(
                "/v2/data",
                &[
                    ("indicators", Some("a.b")),
                    ("dims", Some("sex=female,age=15-24")),
                    ("to", None)
                ]
            ),
            "/v2/data?indicators=a.b&dims=sex%3Dfemale,age%3D15-24"
        );
        assert_eq!(query_string("/v2/data", &[("geo", Some(" "))]), "/v2/data");
    }

    #[test]
    fn unknown_arguments_are_refused_with_suggestions() {
        let s = schema(json!({ "level": {}, "parent": {} }), &[]);
        assert!(unknown_arguments(&s, &json!({ "level": 2 })).is_none());
        let e = unknown_arguments(&s, &json!({ "levle": 2 })).expect("refused");
        assert_eq!(e.code, lanka_core::ProblemCode::UnknownParameter);
        assert_eq!(e.extra.errors[0].did_you_mean.as_deref(), Some("level"));
    }
}
