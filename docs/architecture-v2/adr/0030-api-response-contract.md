# ADR 0030: One response contract for every API version

- Status: accepted, 2026-12-05
- Supersedes: the `{success, message, payload, meta}` envelope of [06 §2](../06-serving.md#2-rest-v2) and its error shape in §2.2
- Applies to: `/v2` and every later major version, the app plane (`/app/v1`), and anything else the engine serves as JSON. `/v1` is frozen (see §9).

## 1. Context

`/v1` and `/v2` share an envelope `{success, message, payload, meta}`. It is not a recognised standard, errors put a machine code inside a sentence (`"not_found: no dataset \"nope\""`), paging differs between endpoints (cursor, page, none), unknown query parameters are silently ignored, and the public developer documentation was written by hand and drifted from the routes (three advertised endpoints returned 404). Clients and AI agents need one shape they can rely on in every version.

## 2. Decision

Every JSON response uses the same three-part document on success and an RFC 9457 problem document on failure. The shapes, the paging rules, the error codes, the status codes and the headers below do not change between API versions. A new major version may change what is *inside* `data` for a resource; it may not change the envelope, the paging, the errors or the headers.

`meta.contract_version` is **3** from this ADR (2 was the old envelope). It only increases on a breaking change to this contract, which needs a new ADR.

## 3. Success: `{data, meta, links}`

```jsonc
// 200 OK, Content-Type: application/json
{
  "data": { … } | [ … ],            // the resource, or the list of items for a collection
  "meta": {
    "request_id": "01JEX3…",         // same value as the X-Request-Id header
    "contract_version": 3,
    "data_version": "20261204.1",    // release id, null before the first release
    "dataset_versions": [{ "dataset": "…", "dsv": "dsv_…", "vintage": "…" | null }],
    "sources":  [{ "id", "publisher", "title", "url", "licence", "attribution" }],
    "licences": [{ "id", "status", "url", "attribution" }],
    "page": { "limit": 100, "returned": 100, "total": 277 | null, "next_cursor": "…" | null }   // collections only
  },
  "links": {
    "self": "/v2/datasets?limit=100",
    "first": "/v2/datasets?limit=100",             // collections only
    "next":  "/v2/datasets?limit=100&cursor=…",    // collections only; null on the last page
    "related": [{ "rel": "series", "href": "/v2/indicators/x/series?geo=LK11", "title": "…" }]
  }
}
```

Rules:

- `data`, `meta`, `links` are always present. `data` is an array exactly when the operation is a collection (paged). A single resource is an object. Never `null` on success.
- `meta.request_id`, `meta.contract_version`, `meta.data_version`, `meta.dataset_versions`, `meta.sources`, `meta.licences` are always present (empty arrays when nothing was touched). The old `meta.source` is renamed `meta.sources`; the old `meta.next` (suggested follow-up calls) moves to `links.related`.
- `meta.page` and `links.first` / `links.next` are present on, and only on, collections.
- Every link is a root-relative path (`/v2/…`) resolved against the origin the client called ([06 §2.0](../06-serving.md#20-public-urls)); TileJSON stays absolute as before.
- Numbers are JSON numbers rounded to the precision the indicator declares (default 6 significant decimals); no float noise such as `76.33598888888886`.
- Missing values are `null`, never omitted, inside rows.
- Field names are `snake_case`. Dates are ISO 8601 (`YYYY-MM-DD`, timestamps in UTC with `Z`). Periods use the model's period syntax (`2024`, `2024-03`, `2024-Q1`).
- In responses `dims` is always an object; `{}` means no dimensions. The canonical text appears only in CSV.

GeoJSON: a features collection keeps the envelope, with `data` being a GeoJSON `FeatureCollection` object (`{type, features}`) and paging in `meta.page` / `links`. With `?format=geojson` (or `Accept: application/geo+json`) the bare `FeatureCollection` is returned as `application/geo+json`, with the paging and provenance headers of §7.

## 4. Errors: RFC 9457 problem details

Every error, from every layer (handler, extractor, router fallback, nginx rate limiter), is:

```jsonc
// 4xx/5xx, Content-Type: application/problem+json, Cache-Control: no-store
{
  "type": "https://lanka-data-layer.prabhavalabs.com/developers/errors#unknown_parameter",
  "title": "Unknown query parameter",
  "status": 400,
  "detail": "This endpoint does not take `foo`.",
  "instance": "/v2/datasets?foo=bar",
  "code": "unknown_parameter",
  "request_id": "01JEX3…",
  "data_version": "20261204.1",       // null when unknown
  "errors": [                          // optional, for 400s: one entry per bad input
    { "parameter": "foo", "message": "not a parameter of this endpoint",
      "valid": ["q", "theme", "limit", "cursor"], "did_you_mean": null }
  ]
}
```

- `code` is stable and is what clients branch on. `title` is fixed per code. `detail` is human text and may change.
- `type` is `<site>/developers/errors#<code>`; that page documents every code.
- Hints that used to live in `payload.problem` (`valid`, `did_you_mean`, `nearest_available_period`, `available_levels`, bulk-download alternatives) go in `errors[]` entries or as extension members named in the code's documentation.
- 5xx `detail` never includes internal messages; the `request_id` is logged with the cause.

### 4.1 Codes

| Status | `code` | When |
|---|---|---|
| 400 | `invalid_parameter` | a parameter has a wrong type, format or value |
| 400 | `missing_parameter` | a required parameter is absent |
| 400 | `unknown_parameter` | the endpoint does not take a parameter that was sent |
| 400 | `invalid_cursor` | `cursor` is not one this endpoint issued |
| 400 | `invalid_body` | a POST body is not valid JSON or fails its schema |
| 400 | `limit_exceeded` | a documented limit was exceeded (geographies, indicators, radius, filters); `errors[]` names the limit and the bulk alternative |
| 400 | `invalid_query` | the combination is not valid for this resource (e.g. summing a rate) |
| 404 | `not_found` | no such route or resource |
| 404 | `unknown_dataset` · `unknown_indicator` · `unknown_area` · `unknown_release` · `unknown_feature` | the named thing does not exist |
| 404 | `not_in_coverage` | valid request, but there is no data for it (point outside the country, area outside the indicator's levels) |
| 405 | `method_not_allowed` | with an `Allow` header |
| 406 | `not_acceptable` | the requested `format` / `Accept` is not offered by this endpoint |
| 410 | `withdrawn` | the resource existed and was withdrawn (takedown, retracted version) |
| 413 | `result_too_large` | the result cannot be paged through; use the bulk file in `errors[]` |
| 415 | `unsupported_media_type` | POST without `Content-Type: application/json` |
| 429 | `rate_limited` | with `Retry-After` (seconds) |
| 500 | `internal_error` | a bug or an unexpected failure |
| 503 | `unavailable` | the server is starting, the database is unreachable, or a dataset is temporarily unavailable; with `Retry-After` when known |
| 504 | `timeout` | the statement timeout was hit |

New codes may be added (additive). A code is never renamed or reused.

## 5. Paging

- One style everywhere: **opaque cursors**. Request: `limit` and `cursor`. Response: `meta.page` and `links.next`. Clients follow `links.next` until it is `null`; they never build cursors.
- `limit` has a documented default and maximum per endpoint (in OpenAPI). Above the maximum → 400 `invalid_parameter` (not silently clamped).
- `cursor` is base64url, opaque, and only valid with the same filters; a foreign or stale cursor → 400 `invalid_cursor`.
- `meta.page.total` is the full count when it is cheap; otherwise `null` (documented per endpoint).
- `page=` and `offset=` are not supported anywhere.
- Every endpoint that can return more than one page is a collection and is paged; no unbounded lists (the catalogue included).

## 6. Requests

- Query parameter names are `snake_case`. Lists are comma-separated (`geo=LK11,LK12`). Dimension filters are `dims=key:code,key:code`. Period ranges are `from` / `to` (inclusive). Field selection is `fields=a,b`. Sorting is `sort=a,-b` (leading `-` descending).
- **Unknown parameters are rejected** with 400 `unknown_parameter`, listing the valid ones. The only parameters accepted everywhere are `lang` (`en|si|ta`) and, where the endpoint documents it, `format`.
- `format=` and `Accept` select the representation: `json` (default), `csv`, `geojson`, `arrow`, … per endpoint. An unsupported one → 406 `not_acceptable`.
- POST bodies are `application/json` and validated against the schema in OpenAPI.

## 7. Headers

On every response (success, error, 304, non-JSON):

| Header | Value |
|---|---|
| `X-Request-Id` | a ULID; an incoming `X-Request-Id` of 8–64 `[A-Za-z0-9._-]` is echoed instead |
| `X-Contract-Version` | `3` |
| `X-Data-Version` | the release id, when known |

On cacheable GETs: `ETag` and `Cache-Control` as today; `If-None-Match` → 304. On collections and non-JSON pages: `Link: <…>; rel="next"` (RFC 8288) and `X-Total-Count` when the total is known. On non-JSON data (CSV, Arrow, GeoJSON): `Link: </v2/datasets/{id}>; rel="describedby"` for provenance and licence. CORS exposes `X-Request-Id, X-Contract-Version, X-Data-Version, X-Total-Count, Link, ETag, Retry-After`.

Non-JSON success bodies (CSV, Arrow, PNG, MVT, PDF, Atom, Markdown) are not wrapped; their metadata travels in these headers.

Request ids: nginx gives every request an id (`$request_id`, 32 hex) and passes it to the engine as `X-Request-Id`, which the engine echoes, so the proxy log and the engine log share one id. A response served from the proxy cache is a stored copy and carries the `request_id` of the request that produced it; the ETag never depends on it. Answers nginx gives itself (429 over the rate limit, 503 when the engine is unreachable) are problem documents of §4 too.

## 8. Status codes

`200` success · `201` a POST that created a stored resource (with `Location`) · `202` accepted, result later (with `Location`) · `304` not modified · the 4xx/5xx of §4.1. Nothing else. A successful response is never sent with an error code, and an error never with `200`.

## 9. Versions

- The path carries the major version (`/v2`). Within a major version only additive changes are allowed: new endpoints, new optional parameters, new members in `data`, new error codes.
- **`/v1` is frozen.** It keeps its old envelope and behaviour unchanged for its existing clients, and from this ADR sends `Deprecation: @1796428800` (RFC 9745; 2026-12-05), `Sunset: Fri, 31 Dec 2027 23:59:59 GMT` (RFC 8594) and `Link: </v2>; rel="successor-version", <https://lanka-data-layer.prabhavalabs.com/developers>; rel="deprecation"`. No new endpoints are added to `/v1`.
- `/v3`, when it comes, uses this contract from its first day.

## 10. OpenAPI is the source of truth

- OpenAPI 3.1, generated by `utoipa` from the handlers, served at `/v2/openapi.json`, committed at `spec/openapi/v2.json`.
- Every operation has an `operationId`, a `summary`, a `description`, `tags`, every parameter (with type, default, maximum and an example), a typed `200` schema (the envelope with its concrete `data` type), and references to the shared problem responses. Collections reference the shared `Limit` and `Cursor` parameters and the `PageMeta` schema.
- `servers` names the public origin; `info.version` is `<contract_version>.<minor>.<patch>`.
- Tests fail the build when: a route in the router is missing from the document or vice versa (method and path); the committed `spec/openapi/v2.json` differs from the generated one; a documented response shape does not match a recorded response.
- The public developer reference (`/developers`, `/developers/errors`), `/llms.txt` and `/v2/llms.txt` are generated from the document and the live catalogue, never written by hand. Anything described there exists.

## 11. Consequences

- Breaking for `/v2` clients: the web app, the MCP server's HTTP use, and the CLI move in the same change. External `/v2` users see the new shape at once; `/v2` was not yet declared stable ([08 §5](../08-openness-and-governance.md#5-versioning-and-deprecation)).
- `/v1` clients are unaffected apart from the new headers.
- Architecture documents describe planned resources too; each table marks what is **implemented**. The public reference only lists what is implemented.
