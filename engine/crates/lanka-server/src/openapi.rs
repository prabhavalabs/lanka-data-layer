//! OpenAPI 3.1 document, generated from the handler annotations (utoipa);
//! the source of truth of ADR 0030 §10. [`document`] assembles the parts,
//! adds `servers`, the shared `Limit` / `Cursor` parameters and the shared
//! problem responses. The committed copy is `spec/openapi/v2.json`.

use lanka_core::http::PROBLEM_JSON;
use utoipa::OpenApi;
use utoipa::openapi::path::{Parameter, ParameterBuilder, ParameterIn};
use utoipa::openapi::schema::{ObjectBuilder, Type};
use utoipa::openapi::{Content, Ref, RefOr, Required, Response, ResponseBuilder};

/// `info.version`: `<contract_version>.<minor>.<patch>` (ADR 0030 §10).
pub const API_VERSION: &str = "3.0.0";

macro_rules! problem_response {
    ($name:ident, $desc:literal) => {
        #[doc = $desc]
        pub struct $name;

        impl<'r> utoipa::ToResponse<'r> for $name {
            fn response() -> (&'r str, RefOr<Response>) {
                (
                    stringify!($name),
                    ResponseBuilder::new()
                        .description($desc)
                        .content(
                            PROBLEM_JSON,
                            Content::new(Some(Ref::from_schema_name("Problem"))),
                        )
                        .build()
                        .into(),
                )
            }
        }
    };
}

problem_response!(
    BadRequest,
    "A parameter is wrong, missing or unknown, the cursor is not this endpoint's, or a limit was exceeded: `invalid_parameter`, `missing_parameter`, `unknown_parameter`, `invalid_cursor`, `invalid_body`, `limit_exceeded`, `invalid_query`."
);
problem_response!(
    NotFound,
    "No such resource: `not_found`, `unknown_dataset`, `unknown_indicator`, `unknown_area`, `unknown_release`, `unknown_feature`, `not_in_coverage`."
);
problem_response!(
    MethodNotAllowed,
    "`method_not_allowed`, with an `Allow` header."
);
problem_response!(
    NotAcceptable,
    "`not_acceptable`: the requested `format` / `Accept` is not offered by this endpoint."
);
problem_response!(
    Gone,
    "`withdrawn`: the dataset (or what belongs to it) was withdrawn; `detail` says when and why."
);
problem_response!(RateLimited, "`rate_limited`, with `Retry-After` (seconds).");
problem_response!(
    InternalError,
    "`internal_error`: quote the `request_id` when reporting it."
);
problem_response!(
    Unavailable,
    "`unavailable`: starting, database unreachable, or the dataset is temporarily unavailable; `Retry-After` when known. Also `timeout` (504) when the statement timeout was hit."
);

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Lanka Data Layer API v2",
        version = "3.0.0",
        description = "Open, p-code keyed data for Sri Lanka with row-level provenance.\n\n\
                       Every JSON response follows ADR 0030: `{data, meta, links}` on success \
                       (`meta` cites the request id, the release (`data_version`), exact dataset \
                       versions, sources and licences; collections add `meta.page` and \
                       `links.first` / `links.next`), and an RFC 9457 problem document \
                       (`application/problem+json`) with a stable `code` on failure. Unknown \
                       query parameters are rejected. Every response carries `X-Request-Id`, \
                       `X-Contract-Version` and `X-Data-Version`.",
        license(name = "Code: MIT; data: per-dataset licences in meta.licences"),
    ),
    paths(
        super::health,
        super::status_summary,
        super::status_sources,
        super::status_datasets,
        super::status_runs,
        super::status_events,
        super::status_incidents,
        super::status_outages,
        super::area,
        super::indicator_coverage,
        super::series,
        super::indicator_map,
        super::frame,
        super::frame_release,
        super::provenance,
        super::reverse,
        super::oembed,
        super::mcp_discovery,
        super::openapi_json,
        super::grids::point,
        super::grids::radius_handler,
        super::grids::list,
        super::grids::detail,
        super::grids::tile,
        super::grids::values_tile,
    ),
    components(
        schemas(
            lanka_core::Dims,
            lanka_core::Problem,
            lanka_core::ProblemCode,
            lanka_core::ProblemItem,
            lanka_core::PageMeta,
            lanka_core::Links,
            lanka_core::Meta,
        ),
        responses(BadRequest, NotFound, MethodNotAllowed, NotAcceptable, Gone, RateLimited, InternalError, Unavailable),
    ),
    tags(
        (name = "ops", description = "Health and status: emitted for external monitoring (no alert delivery)"),
        (name = "catalog", description = "Datasets, sources, licences, freshness"),
        (name = "areas", description = "Admin units by p-code; reverse geocoding"),
        (name = "indicators", description = "Series, choropleth data and frames"),
        (name = "provenance", description = "Row-level lineage of every value"),
        (name = "embeds", description = "oEmbed for map URLs"),
        (name = "mcp", description = "MCP server discovery: the server is POST /mcp (Streamable HTTP) and `lanka mcp` (stdio)"),
        (name = "grids", description = "Canonical 0.001° grid layers: point values, radius statistics, PNG tiles"),
        (name = "meta", description = "This document"),
    )
)]
pub struct ApiDoc;

/// The shared `Cursor` parameter (opaque; from `links.next`).
fn cursor_param() -> Parameter {
    ParameterBuilder::new()
        .name("cursor")
        .parameter_in(ParameterIn::Query)
        .required(Required::False)
        .description(Some(
            "Opaque cursor from `links.next` of the previous page; only valid with the same \
             filters (else 400 `invalid_cursor`). Clients never build cursors.",
        ))
        .schema(Some(ObjectBuilder::new().schema_type(Type::String)))
        .example(Some(serde_json::json!("AAAAAAAAAAAiNDIi")))
        .build()
}

/// The shared `Limit` parameter (each operation documents its own default and maximum).
fn limit_param() -> Parameter {
    ParameterBuilder::new()
        .name("limit")
        .parameter_in(ParameterIn::Query)
        .required(Required::False)
        .description(Some(
            "Page size. Each collection documents its default and maximum; above the maximum \
             is 400 `invalid_parameter` (never silently clamped).",
        ))
        .schema(Some(
            ObjectBuilder::new()
                .schema_type(Type::Integer)
                .minimum(Some(1)),
        ))
        .example(Some(serde_json::json!(100)))
        .build()
}

/// The `/v2` document with `servers` = `origin` (`""` = relative: `/`).
#[must_use]
pub fn document(origin: &str) -> serde_json::Value {
    let mut doc = ApiDoc::openapi();
    doc.merge(super::catalog_api::doc());
    doc.merge(super::features_api::FeaturesDoc::openapi());
    doc.merge(super::units_api::UnitsDoc::openapi());
    doc.merge(super::civic_api::CivicDoc::openapi());
    doc.merge(super::docs_api::GazettesDoc::openapi());
    doc.merge(super::places_api::PlacesDoc::openapi());
    doc.merge(super::analysis_api::AnalysisDoc::openapi());
    doc.merge(super::data_api::DataDoc::openapi());
    doc.merge(super::search_api::SearchDoc::openapi());
    doc.info.version = API_VERSION.to_owned();
    let url = if origin.is_empty() { "/" } else { origin };
    doc.servers = Some(vec![utoipa::openapi::Server::new(url)]);
    if let Some(c) = doc.components.as_mut() {
        c.parameters
            .insert("Cursor".to_owned(), RefOr::T(cursor_param()));
        c.parameters
            .insert("Limit".to_owned(), RefOr::T(limit_param()));
    }
    let mut v = serde_json::to_value(&doc).unwrap_or_default();
    // Collections reference the shared Cursor parameter (identical
    // everywhere); `limit` stays inline because each endpoint has its own
    // default and maximum.
    if let Some(paths) = v
        .get_mut("paths")
        .and_then(serde_json::Value::as_object_mut)
    {
        for item in paths.values_mut() {
            let Some(ops) = item.as_object_mut() else {
                continue;
            };
            for op in ops.values_mut() {
                if let Some(params) = op
                    .get_mut("parameters")
                    .and_then(serde_json::Value::as_array_mut)
                {
                    for p in params.iter_mut() {
                        if p["name"] == "cursor" && p["in"] == "query" {
                            *p = serde_json::json!({"$ref": "#/components/parameters/Cursor"});
                        }
                    }
                }
            }
        }
    }
    v
}
