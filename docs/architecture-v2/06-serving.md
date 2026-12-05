# 06 — Serving

## 1. One query core, two backends

```
                 ┌──────────── transports (thin: parse → call → envelope) ────────────┐
   REST /v2   OGC /v2/ogc   tiles /v2/tiles   MCP /mcp + stdio   CLI `lanka …`   exports (lanka-export)
                 └───────────────────────────────┬────────────────────────────────────┘
                                                 ▼
                          lanka-query  (engine/crates/lanka-query)
     request types · validation · id resolution · period maths · roll-up semantics · breaks · paging
     envelope + meta (attribution, licences, versions, estimate notice) · `next` links · repair hints
                                                 │  trait Backend
                         ┌───────────────────────┴───────────────────────┐
                         ▼                                               ▼
                 PgBackend (server)                             PackBackend (offline)
        Postgres + mmap grids + PMTiles                 SQLite pack + grid arrays from a release
```

```rust
// engine/crates/lanka-query/src/backend.rs
#[async_trait]
pub trait Backend: Send + Sync {
    fn catalog(&self) -> Arc<Catalog>;                       // snapshot: datasets, indicators, units, codelists, versions
    async fn series(&self, q: &SeriesPlan) -> Result<Vec<ObsRow>>;
    async fn map(&self, q: &MapPlan) -> Result<Vec<ObsRow>>;
    async fn area_latest(&self, geo_key: i32, filter: &IndicatorFilter) -> Result<Vec<ObsRow>>;
    async fn obs_by_id(&self, obs_id: i64) -> Result<Option<ObsRow>>;
    async fn provenance(&self, obs_id: i64) -> Result<Option<ProvRow>>;
    async fn derivation(&self, version_id: i64) -> Result<Option<Derivation>>;
    async fn units_at(&self, lon: f64, lat: f64) -> Result<UnitHit>;            // grid first, polygon fallback
    async fn features(&self, q: &FeaturePlan) -> Result<FeaturePage>;
    async fn search(&self, q: &SearchPlan) -> Result<Vec<SearchHit>>;
    fn grid(&self, layer: &str, period: &str) -> Result<Option<GridView<'_>>>;
    async fn status(&self) -> Result<StatusSnapshot>;       // PackBackend returns the release manifest's static view
}
```

Everything with semantics lives above the trait and is written once. The backends contain SQL only: ~12 statements each, in two dialects. A **conformance corpus** (`engine/tests/corpus/*.json`: request → expected payload) runs against both backends in CI; a query that returns different JSON from Postgres and from a pack built from the same release fails the build. This is how "one implementation of every number" survives having an offline mode.

`lanka-core::query` (973 lines today) is split: plans + semantics → `lanka-query`; SQL → `lanka-query::pg`.

## 2. REST v2

Base path `/v2`. JSON. Every response follows the response contract of [ADR 0030](adr/0030-api-response-contract.md) (contract 3): `{data, meta, links}` on success, an RFC 9457 problem document on failure, the same in every API version. **Implemented** in the engine (`lanka_core::envelope`, `lanka_core::http`):

```jsonc
{
  "data": { … },
  "meta": {
    "request_id": "01JEX3…", "contract_version": 3, "data_version": "20261204.1",
    "dataset_versions": [{ "dataset": "dcs-census-2024-population", "dsv": "dsv_9c1e…", "vintage": "CPH 2024 final" }],
    "sources": [{ "id": "dcs-census-2024", "publisher": "Department of Census and Statistics", "title": "…",
                  "url": "…", "licence": "lk-gov-unstated", "attribution": "…" }],
    "licences": [{ "id": "lk-gov-unstated", "status": "permission_unclear", "url": null, "attribution": "…" }]
  },
  "links": { "self": "/v2/areas/LK11", "related": [{ "rel": "series", "href": "/v2/indicators/census24.pop_total/series?geo=LK11" }] }
}
```

Collections add `meta.page` and `links.first` / `links.next` (ADR 0030 §5). The planned `meta` members `attribution[]`, `contains`, `estimate_notice` and `live` are additive and not yet emitted.

Attribution is **per source, never per licence**: a source's text is its registry `licence.attribution`, else its publisher. Until `meta.attribution[]` ships, `meta.sources[]` carries `licence` and `attribution` per source and `meta.licences[].attribution` is the `; `-joined texts of the response's sources under that licence. Tileset attribution (TileJSON, PMTiles metadata) is built the same way: `<source text> (<SPDX or licence id>)` for each input dataset's sources. `catalog.licences.attribution` is not used (registry sync writes NULL).

### 2.0 Public URLs

Every absolute link the engine emits — TileJSON `tiles`/`pmtiles`, analysis citation permalinks, snapshot `url`/`embed`, package and oEmbed links — is built on **one public base**, resolved in this order:

1. `LANKA_PUBLIC_BASE_URL` when set. **Empty means relative**: links are bare paths (`/v2/tiles/admin/{z}/{x}/{y}.mvt`, `/m/{id}`), resolved by the client against the API origin it called (a dev proxy, a same-origin front-end). `LANKA_PUBLIC_URL` is a deprecated alias (non-empty only).
2. `X-Forwarded-Proto` + `X-Forwarded-Host` of the request, **only** when the TCP peer is listed in `LANKA_TRUSTED_PROXIES` (comma-separated IPs; empty by default). `Host` alone is never trusted (TileJSON in relative mode is the exception below).
3. The country profile's `site.base_url`.

TileJSON is the one document that stays absolute in relative mode (MapLibre does not resolve relative `tiles` URLs; its workers have no base URL): its links use the request's own origin — trusted forwarded headers, else `Host` — so they point back where the client fetched the TileJSON. Behind a dev proxy that rewrites `Host` (`changeOrigin`), let it send `X-Forwarded-Host` (`xfwd: true`) and list the proxy in `LANKA_TRUSTED_PROXIES`, or load tiles from the resolver's relative `tiles` template instead of the TileJSON.

Links that stay inside the API are relative whatever the base: `links` (`self`, `next`, `related[].href`), analysis `outputs[].href` (`/v2/analyses/{id}/outputs/{output}`; stored results are re-linked when served), resolver data URLs.

### 2.1 Resources

| Resource | Endpoint | Notes |
|---|---|---|
| **Catalogue** | `GET /v2/datasets?q=&theme=&level=&class=&licence_status=&kind=&cursor=` | replaces `/v2/catalog` (kept as an alias) |
| | `GET /v2/datasets/{id}` | card: description, method, **limits**, sources, licence, indicators, coverage, current version, freshness, quality summary, distributions |
| | `GET /v2/datasets/{id}/versions`, `/versions/{dsv}`, `/versions/{dsv}/diff?against={dsv}` | version list, validation report, row-level diff (paged) |
| | `GET /v2/datasets/{id}/quality` | expectations, cross-source checks, validation scores |
| | `GET /v2/datasets/{id}/attribution?format=text\|html\|json` | ready-made credit line |
| | `GET /v2/indicators?q=&dataset=&level=&class=&sdg=` · `GET /v2/indicators/{id}` | definition, unit, dims with codelists, aggregation rule, coverage per level, related (`estimates_of`) |
| | `GET /v2/codelists/{id}` · `GET /v2/units-of-measure` · `GET /v2/sources/{id}` · `GET /v2/methods/{id}` · `GET /v2/recipes/{id}` | reference data |
| | `GET /v2/catalog.jsonld` | DCAT-AP 3 |
| **Data** | `GET /v2/indicators/{id}/series?geo=LK11,LK12&from=&to=&dims=sex:female&format=json\|csv&as_of=` (**implemented**) | ≤ 25 geographies; `dims` = the exact combination (`key:code,…`, or the canonical `key=code;…`), omitted = every combination; `format=csv` = the long-form rows of `/v2/data`. `basis=` is planned |
| | `GET /v2/indicators/{id}/map?level=3&parent=LK1&period=&dims=&format=json\|csv&as_of=` (**implemented**) | columnar `{pcodes[], values[], lo[], hi[], basis[], status[], breaks[], available_dims[]}`; no geometry; `period` default = the latest at the level; `format=csv` = one long-form row per unit (`obs_id` empty) |
| | `GET /v2/data?indicators=a,b\|dataset=&geo=\|level=&parent=&from=&to=&dims=&fields=&sort=&limit=&cursor=&format=json\|csv\|parquet&as_of=&lang=` (**implemented**) | the general tabular slice: ≤ 8 indicators (or every indicator of one dataset), ≤ 25 geographies or one level (under `parent`); rows `{indicator, geo, geo_name, geo_level, period, dims{…}, value, unit, unit_mult, lo, hi, basis, status, obs_id}` (values rounded, nulls kept); `dims=key:code,…` keeps those codes and the total code of the indicator's other dimensions (omitted = every combination); `fields=` any of those columns; `sort=` `indicator`, `geo`, `period`, `value` (`-` descending; default `indicator,geo,period`; ties by dims, `obs_id`; nulls last); keyset cursor pages (`limit` 1–10,000, default 1,000; `meta.page.total` up to 1,000,000); `links.related` names the bulk Parquet of each dataset read. `sdmx-csv` is planned |
| | `POST /v2/query` (**implemented**) | the `/v2/data` request as a JSON body (`application/json`, else 415): `{indicators\|dataset, geo[]\|level, parent, from, to, dims{key: code}, fields[], sort[], format, lang}`, ≤ 1,000 geographies; the whole result in one page, ≤ 5,000 rows (more → 400 `limit_exceeded`); unknown members → 400 `invalid_body`; not cached |
| | `GET /v2/aggregate?indicator=&level=&parent=&group_by=&fn=sum\|mean\|min\|max\|count&from=&to=&dims=&limit=&cursor=` (**implemented**) | one indicator's units of `level` rolled up to `adm<N>` ancestors and/or grouped by dimension ids and `period`; items `{indicator, geo, geo_name, geo_level, period, dims{…}, fn, value, n, missing, unit, unit_mult}`; ungrouped, unfiltered dimensions use their total code; without `period` grouped, the latest period in `from`/`to`; `sum` only for `measure_type` count/sum (a rate, share, ratio, mean, index, score, rank or category → 400 `invalid_query`); `mean` unweighted; paged (`limit` 1–10,000, default 1,000) |
| | `GET /v2/observations/{obs_id}` · `/provenance?depth=` · `/history` | one value; where it came from; every value that key ever had |
| | `GET /v2/live/{indicator}/series?geo=&from=&to=&step=` | `obs_hf`, optional downsampling (`step=PT1H`, mean/max) |
| **Places** | `GET /v2/areas/{code}` | unit, hierarchy, children, area, bbox, xrefs, values grouped `official / third_party / derived / estimated` from `serve.area_latest` |
| | `GET /v2/areas/{code}/geometry?simplified=1` · `/children?level=` · `/neighbours` · `/history` | geometry (GeoJSON, 6 dp); vintage history + successors |
| | `GET /v2/areas?scheme=&level=&parent=&q=` · `GET /v2/schemes` · `GET /v2/crosswalks?from_set=&to_set=&code=` | |
| | `GET /v2/units?level=&parent=&cursor=&limit=` (**implemented**) | every unit of one level, optionally below any ancestor `parent`: `pcode`, `level`, `parent`, `name_en/si/ta`, `centroid` `[lon, lat]` (point on surface, 6 dp), `area_km2`; ordered by code, keyset pages (`cursor` = last code, `limit` 1–20,000, default 2,000; `total` and `next_cursor` in the payload, `meta.next` rel `next`); reference boundary set; `meta` cites the boundary dataset, so the ETag follows the release and the boundary dsv. The bulk form of `/v2/areas?level=&parent=` above |
| | `GET /v2/units/{code}/geometry?simplify=full\|display\|coarse\|<degrees>&format=json\|geojson` (**implemented**) | one GeoJSON Feature (`id` = code, `bbox`, properties `pcode`, `level`, `parent`, names, `boundary_set`, `area_km2`, `simplify_tolerance`), coordinates ≤ 6 dp; `display` = the stored 0.0005° simplification, `coarse` = 0.005°, a number = `ST_SimplifyPreserveTopology` tolerance (0 < t ≤ 0.1); `format=geojson` returns the bare Feature as `application/geo+json`. Same resource as the planned `/v2/areas/{code}/geometry` |
| | `GET /v2/reverse?lat=&lon=&schemes=admin,ed,la,moh` | deepest unit per scheme + chain + cell; `match: contains\|nearest` (kept) |
| | `GET /v2/lookup?q=&limit=&suggest=1&lang=` (**implemented**) | universal lookup (v1 semantics), `lanka_core::lookup` (the CLI's `lanka lookup` runs the same): `lat,lon` → reverse (404 `not_in_coverage` outside), 5 digits → the `geonames-postal-codes` points with that code, p-code → the unit (404 `unknown_area`), else fuzzy admin-unit names (en/si/ta) over `geo.units`; `data` = candidates `{kind: coordinate\|postal\|pcode\|name, pcode, level, name_en/si/ta, label, sublabel, ancestors[], score, match_kind, postal_code, place, lat, lon, cell_id, distance_m}` (null where it does not apply), one page (`limit` 1–25, default 8); `suggest=1`: ≤ 10, no ancestors. Over `serve.search` (places, features) is planned |
| | `GET /v2/compare?geo=LK11,LK12,LK13&indicators=&period=&dims=` (**implemented**) | 2–25 areas × 1–8 indicators (else 400 `limit_exceeded`); `data = {geos[], indicators[], rows[{indicator, dims{…}, geo, geo_name, period, value, lo, hi, basis, status, obs_id, rank, of}], notes[], rank_basis}`; latest value per area (or `period`), rank 1 = highest among every unit of the level in that period, null across levels; ≤ 6 dims combinations per indicator; MCP `compare_areas` runs the same `lanka_core::compare` |
| **Grid** | `GET /v2/point?lat=&lon=&layers=` | values of grid layers at a point + units |
| | `GET /v2/radius?lat=&lon=&km=&layer=` | sums/means within a radius (≤ 50 km) |
| | `GET /v2/grids` · `/v2/grids/{id}` · `/v2/grids/{id}/tiles/{z}/{x}/{y}.png?period=` | layer index, PNG tiles |
| **Features** | `GET /v2/features/{dataset}?bbox=&within={code}&kind=&q=&cursor=` · `/v2/features/{dataset}/{key}` | GeoJSON FeatureCollection in `data`; also via OGC |
| | `GET /v2/nearest?lat=&lon=&dataset=&kind=&limit=` | KNN, ≤ 50 |
| | `GET /v2/tiles` · `/v2/tiles/{tileset}.json` (TileJSON 3) · `/v2/tiles/{tileset}/{z}/{x}/{y}.mvt` | |
| **Releases** | `GET /v2/releases` · `/v2/releases/{data_version}` · `/v2/releases/{data_version}/changelog` | manifest and changelog |
| **Ops** | `GET /v2/health` · `/v2/status` · `/v2/status/sources` · `/v2/status/datasets` · `/v2/status/runs` · `/v2/status/events` | [07 §4](07-operations.md#4-health-and-status-apis) |
| **Meta** | `GET /v2/openapi.json` · `/v2/docs` · `/llms.txt` · `/v2/conformance` | |

*Naming note (2026-11-22):* `/v2/units` names **geographic units** (`geo.units`); the units-of-measure reference list planned under that path earlier is `GET /v2/units-of-measure`.

### 2.2 Conventions

- **Versioned URLs.** A data endpoint exists under `/v2/r/{data_version}/…` with identical semantics pinned to that release (cached a day: `max-age=86400`; `immutable` once boundaries are release-pinned). **Implemented** for `/v2/r/{v}/indicators/{id}/series`, `/v2/r/{v}/indicators/{id}/map`, `/v2/r/{v}/data` and `/v2/r/{v}/frame` (reads `vfrom <= seq AND vto >= seq` at the release's dataset versions, `lanka_core::pin`); an unknown release is 404 `unknown_release`. Their unversioned paths mean "current release" and include `Link: </v2/r/20261204.1/…>; rel="permalink"` (without `cursor`) so a client or a citation can pin what it saw. `?as_of=YYYY-MM-DD` on those unversioned paths resolves to the last release whose id date is on or before that date and redirects (302) to the pinned URL (404 `unknown_release` when there is none; 400 `invalid_query` on a pinned URL). The other data endpoints under `/v2/r/…` are planned.
- **Formats.** `?format=` or `Accept`: `json` (default), `csv` (**implemented** for `/v2/data`, `POST /v2/query`, series, map and frame: RFC 4180, CRLF, one header row of the long-form columns of `/v2/data`; no comment preamble — provenance and licence travel in `Link: </v2/datasets/{id}>; rel="describedby"`, paging in `Link: rel="next"` and `X-Total-Count`), `parquet` (**implemented** for `/v2/data`, `POST /v2/query` and `/v2/frame`: zstd, `ldl:meta` in the schema metadata), `geojson` (features/areas), `arrow` (frame); `sdmx-csv` and `ld+json` are planned. An unsupported format is 406 `not_acceptable`.
- **Dimensions.** `dims=key:code,key:code` everywhere (series, map, frame, data, aggregate, compare); the canonical `key=code;key=code` is accepted too (codes never contain `,` `;` `:` `=`, so both are unambiguous).
- **Language.** `?lang=en|si|ta` (kept).
- **Pagination.** Opaque cursors only: `limit` + `cursor` in, `meta.page` + `links.next` (and `Link: <…>; rel="next"`, `X-Total-Count`) out; a cursor reused with other filters is 400 `invalid_cursor`; `limit` above the maximum is 400, never clamped ([ADR 0030 §5](adr/0030-api-response-contract.md#5-paging)).
- **Parameters.** Unknown query parameters are 400 `unknown_parameter` with the valid names; `lang` is accepted everywhere ([ADR 0030 §6](adr/0030-api-response-contract.md#6-requests)).
- **Errors.** `application/problem+json` with a stable `code`, `errors[]` for bad inputs (repair hints such as `valid`, `did_you_mean`, `nearest_available_period`, `available_levels`) and `request_id`; the codes and statuses are those of [ADR 0030 §4.1](adr/0030-api-response-contract.md#41-codes), 5xx details are masked. Every response carries `X-Request-Id`, `X-Contract-Version` and `X-Data-Version` ([§7](adr/0030-api-response-contract.md#7-headers)).
- **Limits.** 25 geographies per series, 10,000 rows per page, 50 km radius, 2,000 features per page, 5 s statement timeout; exceeding a limit returns 400 `limit_exceeded` with the bulk-download alternative in `errors[]`.
- **CORS.** `Access-Control-Allow-Origin: *`, GET/HEAD/OPTIONS only. There is no authenticated surface under `/v2` (analysis requests on public inputs are the one `POST`, [11 §11.1](11-analysis-engine.md#111-rest)); accounts, saved maps and private data live in the separate app plane `/app/v1` ([12 §2](12-enterprise-and-byod.md#2-two-planes), [ADR 0023](adr/0023-app-plane-optional-accounts.md)).
- **OpenAPI 3.1** generated by `utoipa` (kept); the generated document is diffed in CI against `spec/openapi/v2.json` (regenerate with `UPDATE_OPENAPI=1 cargo test -p lanka-server openapi_snapshot`), and tests fail when a routed operation is undocumented or the reverse ([ADR 0030 §10](adr/0030-api-response-contract.md#10-openapi-is-the-source-of-truth)).

## 3. OGC API alignment

Mounted at `/v2/ogc` from the same handlers (`lanka-server/src/ogc.rs`); nothing is implemented twice.

| OGC resource | Ours |
|---|---|
| `/v2/ogc/` landing, `/conformance`, `/api` | static + OpenAPI 3.0 view of the OGC subset |
| `/collections` | one collection per `features` dataset, per boundary scheme × level (`admin-adm2`, …), plus `areas` |
| `/collections/{id}` | extent (bbox, temporal), CRS list (`CRS84`), links to tiles and to the dataset card |
| `/collections/{id}/items?bbox=&datetime=&limit=&{property}=&filter=&filter-lang=cql2-text` | GeoJSON; `next` links carry our cursor; `numberMatched` omitted (allowed) for large collections |
| `/collections/{id}/items/{featureId}` | `featureId` = feature key or unit code |
| `/collections/{id}/tiles`, `/tiles/WebMercatorQuad/{z}/{y}/{x}` | MVT from PMTiles (note OGC's row/col order) |
| `/collections/{id}/items?indicator=&period=` (extension) | unit collections can join one indicator's values as feature properties — a ready choropleth layer for QGIS |

Conformance classes declared: Features Core, GeoJSON, OpenAPI 3.0, Filter (partial: `cql2-text` basic), Tiles Core + Tileset + TileSets list. Not implemented: transactions, CRS other than CRS84, Records, Processes, Coverages (rasters are offered through STAC + COG instead).

QGIS is the acceptance client: "Add WFS / OGC API – Features layer" against `/v2/ogc` must list collections and draw `admin-adm3` with an indicator joined.

## 4. MCP server

Anonymous, read-only. Streamable HTTP at `/mcp` (same process as REST) and stdio via `lanka mcp` (PgBackend with `DATABASE_URL`, PackBackend with `--pack`). Crate `lanka-mcp` on the official Rust MCP SDK (`rmcp`) **[A: pin the SDK and protocol revision at WP-14]**. All tools are annotated `readOnlyHint: true`, `destructiveHint: false`, `idempotentHint: true`, `openWorldHint: false`.

| Tool | Arguments | Returns |
|---|---|---|
| `search_catalog` | `query, theme?, level?, class?` | datasets + indicators with coverage, licence status, `next` |
| `describe_dataset` | `dataset_id` | card: limits first, then indicators, dims, levels, periods, freshness, preset calls |
| `describe_indicator` | `indicator_id` | definition, unit, dims/codes, coverage per level, related estimates |
| `resolve_place` | `query` or `lat, lon` | candidate units with codes, level, parent chain, confidence |
| `get_area_profile` | `geo, themes?, classes?` | grouped latest values with `basis`, period, source |
| `query_indicator` | `indicator_id, geo[] \| (level, parent), from?, to?, dims?` | rows (≤ 500) with `basis`, `status`, `lo/hi`; overflow → download URL |
| `compare_areas` | `geo[], indicator_ids[]` | table + ranks within level |
| `rank_areas` | `indicator_id, level, parent?, period?, order, limit` | top/bottom units |
| `analyze_point` | `lat, lon, radius_km?` | units, grid values, nearest facilities, exposure summaries |
| `find_features` | `dataset, within? \| near?, kind?, limit` | features with codes |
| `get_provenance` | `obs_id, depth?` | document locator or derivation tree |
| `get_method` | `method_id \| dataset_id` | method page text, limits, validation score |
| `list_releases` / `get_changelog` | `since?` / `data_version` | what changed |
| `get_download` | `dataset_id, format?` | URLs, sizes, checksums, licence |
| `travel_reach` (after WP-18) | `lat, lon, mode, minutes` | population and facilities reachable (precomputed surfaces only) |

Result rules: structured content plus a compact text rendering; every result carries `data_version`, `attribution[]`, `licences[]`, `next[]` (ready-to-send follow-up calls) and — when relevant — the estimate notice in the **text** block ([04 §8](04-enrichment.md#8-labelling)). Errors carry the same `hints` as REST. Resources: `lanka://dataset/{id}`, `lanka://area/{code}`, `lanka://method/{id}` (dataset cards and method pages as Markdown). Prompts: none in v1.

Limits: 60 calls/min per IP (nginx zone), 500 rows per result, 256 KB per result. No tool writes, fetches arbitrary URLs, or accepts SQL.

## 5. CLI

One binary, `lanka`. Operator commands need `DATABASE_URL`. User commands read the REST API (`--api https://…`; default `LANKA_API`, else the public deployment) and need no database; when `DATABASE_URL` is set and `--api` is not given they read Postgres through the same query core as the server. The offline pack (`--pack <dir>` / `LANKA_PACK`, auto-detected at `~/.local/share/lanka/pack`) is **planned**: until the PackBackend exists there is no offline mode.

The API client follows the response contract of [ADR 0030](adr/0030-api-response-contract.md): `data` is the resource, collections are read by following `links.next` until it is `null`, an error prints its problem as `code: detail` (one line per `errors[]` entry) and exits non-zero, a `429` waits for `Retry-After`. It still reads the contract-2 envelope while deployments move over. Text output is rendered from `data`, so both modes print the same; `--json` prints the document (`{data, meta, links}`; `{data, meta}` from the database).

| Command | Status | Reads (API · database) |
|---|---|---|
| `lanka lookup <text\|postal code\|p-code\|"lat,lon"> [--limit n] [--json]` | **implemented** | `/v2/lookup?q=` · classifier (coordinates → reverse, 5 digits → postal points of `geonames-postal-codes`, `LK…` → unit, else name search over `geo.units`) |
| `lanka reverse <lat> <lon> [--json]` | **implemented** | `/v2/reverse` · `query::reverse` |
| `lanka area <code> [--json\|--md]` | **implemented** | `/v2/areas/{code}` · `query::area_profile`; JSON by default, `--md` a Markdown profile |
| `lanka series <indicator> --geo LK11,LK12 [--from --to --dims]` | **implemented** | `/v2/indicators/{id}/series` · `query::series` |
| `lanka search <text> [--theme T]` | **implemented** | `/v2/catalog?q=` (all pages) · `query::catalog_list` |
| `lanka dataset <id>` | **implemented** (`--versions` planned) | `/v2/datasets/{id}` · `query::dataset_card` |
| `lanka prov <obs_id>` (alias `provenance`) | **implemented** (`--depth` planned) | `/v2/observations/{id}/provenance` · `query::provenance` |
| `lanka geocode-csv <in.csv> --lat <col> --lon <col> [--levels 1,2,3,4] [--lang en\|si\|ta] [-o out.csv]` | **implemented** (`--schemes` planned) | database + grid files (below); API fallback `/v2/reverse` at ≤ 10 req/s |
| `lanka mcp` | **implemented** (database only; `--pack` planned) | MCP over stdio, [§4](#4-mcp-server) |
| `lanka pull [--dataset <id>…] [--release <v>] [--dir <path>] [--base <url>]` | **implemented** (no database; packs `core\|geocoder` planned) | `/dl/releases/latest.json` → manifest → files, sha256-verified ([§6](#6-bulk-downloads)) |
| `lanka map <indicator> --level 3 [--parent]` · `lanka export <dataset> --format …` (user) | planned (operator `lanka export build` is implemented, below) | |
| `lanka join-csv <in.csv> --pcode <col> --indicators a,b [--period latest]` | planned | append indicator columns by p-code |
| `lanka zonal` · `lanka sql` · `lanka diff` · `lanka conformance <base-url>` | planned | |

```
# operator
lanka db migrate | registry validate|sync | connector test <source> | ingest run|backfill|restandardise|status
lanka extract propose | template propose | review list|open|approve|reject
lanka recipe check|run|explain | release cut|list|diff | export build [--release <v>] [--dataset <id>…] [--verify] [--force] | tiles build
lanka worker | serve | serve rebuild | rebuild --release <v> --dataset <id> --verify | maintenance [--apply] | takedown <dataset>
```

Bulk-download commands, as built (WP-09, 2026-12-05):

| Command | Status | What it does |
|---|---|---|
| `lanka export build` | implemented (operator; `DATABASE_URL`, `LANKA_STORE_DIR`) | builds the §6 files of the current release (or `--release`), keeps dataset versions already exported, writes the manifest, changelog and pointers; exits 1 when a dataset failed (the others are still written) |
| `lanka release cut` | hook implemented | after a cut that released something, runs `export build` for the current release; a failure is a warning, never a failed cut |
| `lanka worker` (batch lane) | hook implemented | builds the current release's downloads at start, on every `NOTIFY lanka_release` carrying a `data_version`, and hourly (retries failed datasets); `LANKA_EXPORT_ON_RELEASE=0` turns both hooks off |
| `lanka pull` | implemented (user; no database) | fetches `/dl/releases/latest.json` (or `--release`), the manifest, then the files into `<dir>/<release>/datasets/<id>/<dsv>/` (default `~/.local/share/lanka`, `$XDG_DATA_HOME/lanka`, `LANKA_DATA_HOME`), sha256-verified; keeps verified files (re-runs resume). Without `--dataset` only `bulk` datasets; `api` datasets only when named. `--base` defaults to the public site; `file:///…` reads a store directory |
| `lanka pull core\|geocoder`, `--into-db` | planned | need the packs (WP-13/WP-15) |
| `lanka export <dataset> --format …` (user) | planned | |


`geocode-csv` streams the CSV in and out (any field count per row, quoting preserved, UTF-8 BOM tolerated) and appends `adm<L>_pcode` and `adm<L>_name_<lang>` for the requested levels, `postal_code` and `match` (`contains | nearest | outside | invalid`). In the database mode it answers exactly like `/v2/reverse` because it runs the server's code: the grid path (`cell_id` from the canonical formula → `grid.gnd_idx` where `grid.land_mask` says the cell lies wholly inside one unit; memoised per cell) and the PostGIS polygon path for the remaining boundary and near-shore cells (`--concurrency` queries in flight; cells more than 2 km offshore run only its containment test). It needs `DATABASE_URL` and the grid files of the store (`LANKA_STORE_DIR`, mapped as `lanka serve` maps them); without the grid files every row takes the polygon path. `postal_code` is the nearest GeoNames postal point inside the row's district (v1's rule), approximate. Measured on 200,000 random land points: ≈ 11 k rows/s (82 % grid, 18 % PostGIS; [engine/README.md](../../engine/README.md#user-commands-of-the-lanka-cli)), far from the offline target. The **planned** offline form reads the `geocoder` pack: the same two array reads (throughput target ≥ 1 M rows/s on a laptop core **[A]**), with the boundary cells resolved from the polygon set shipped in the pack, so offline results equal `/v2/reverse` exactly — this equality is a corpus test.

Install: `curl -fsSL https://lanka-data-layer.prabhavalabs.com/install.sh | sh` (`web-v2/public/install.sh`) installs the newest `cli-v*` GitHub release built by `.github/workflows/cli-release.yml` (macOS arm64/x86_64, Linux x86_64/arm64 glibc 2.35+, OpenSSL linked statically) after checking its SHA-256.

## 6. Bulk downloads

Served by nginx from the store under `/dl/` (`location ~ ^/dl/((datasets|releases|tiles)/.+)$` → `/srv/lanka/store/$1`). Everything has a sha256 in the release manifest. **Implemented** (WP-09, 2026-12-05, `lanka-export::datasets`) is marked ✔; the rest is planned.

```
/dl/releases/latest.json                          ✔ pointer: {release, created_at, manifest, manifest_sha256, manifest_bytes, changelog}
/dl/releases/current/…                            ✔ symlink to the current release directory (served as files, not a 302)
/dl/releases/<data_version>/
    manifest.json            ✔ machine index: datasets, dsvs, files, bytes, sha256, media types, licences, attribution, redistribution tier
    CHANGELOG.md             ✔ datasets added / changed (old dsv → new dsv, row counts) / removed vs the previous release
    catalog.jsonld           DCAT-AP 3                                                   (planned)
    datapackage.json         Frictionless package of packages                            (planned; each dataset has its own, below)
    stac/catalog.json …      STAC for grid datasets                                      (planned)
    packs/lanka-core.pack.zst         offline pack: SQLite (catalogue, units, geoms simplified, bulk-tier observations at ADM0–ADM3,
                                      serve.* equivalents) — target ≤ 400 MB compressed [A]    (planned)
    packs/lanka-geocoder.pack.zst     gnd_idx + postal_idx + land mask + units + boundary-cell polygons — target ≤ 40 MB [A]   (planned)
    packs/lanka-full.pack.zst         core + ADM4 observations + feature tables (bulk tier only)   (planned)
/dl/datasets/<dataset_id>/<dsv>/
    data.parquet             ✔ observations, long form (columns below), zstd, row groups of 131,072 sorted by (indicator, geo, period, dims)
    data.csv.gz              ✔ same rows: RFC 4180 (CRLF, header row), UTF-8, gzip
    features.geojson.gz      ✔ `features` datasets (geo.features of the version) and `boundaries` datasets (the units of the dataset's `boundary_set`,
                               else of the reference set for the profile's boundary dataset):
                               one FeatureCollection, WGS 84, 6 decimals; properties flattened (attrs, key, kind, names, pcode, flags)
    README.md                ✔ title, description, method, limits, licence + status + credit table, how to cite, files, columns
    LICENSE.txt              ✔ licence notice (ids, statuses, URLs, credits; the registry holds no licence texts)
    datapackage.json         ✔ Frictionless Data Package v1 (resources with bytes, sha256, CSV dialect and table schema)
    files.json               ✔ sizes + sha256 of the files above; written last, so its presence marks a complete directory
    data.sdmx.csv.gz         SDMX-CSV 2.0                                               (planned)
    features.parquet         GeoParquet 1.1   features.fgb (FlatGeobuf)                 (planned)
    <layer>_<period>.tif     COG (grid datasets)                                        (planned)
    codelists/*.csv          the codelists the data references                          (planned)
    provenance.parquet       obs_id → artifact sha256, URL, locator, verbatim, method, review (planned)
    prov.jsonld              PROV-O for the version                                     (planned)
    CITATION.cff                                                                        (planned; the citation is in README.md and datapackage.json)
/dl/datasets/<dataset_id>/latest/…                ✔ symlink to the dsv in the current release (not a 302)
/dl/tiles/<tileset>/<sha16>.pmtiles               ✔ (WP-04)
```

Observation columns (`data.parquet` and `data.csv.gz`, same order): `dataset`, `indicator`, `geo` (p-code or `scheme:code`), `geo_level` (int16), `period` (the model's period code), `time_start` (date), one `dim_<id>` string column per dimension the version uses (sorted; empty when a row does not carry it), `value` (float64, in `unit` × 10^`unit_mult`), `unit` (UCUM), `unit_mult` (int16), `lo`, `hi`, `basis`, `status`, `flags` (`;`-joined names), `obs_id` (int64). Dimensions are columns rather than a map because pandas, DuckDB, R and spreadsheets read them as they are. Values are rounded as in ADR 0030: to the indicator's declared `decimals`, else 6 decimal places (6 significant digits below 1). The Parquet footer carries `ldl:dataset`, `ldl:dsv`, `ldl:first_release`, `ldl:redistribution`, `ldl:attribution` and `ldl:citation`. Grid, crosswalk and codelist datasets without observations get no directory yet (manifest note "no bulk files for a … dataset yet").

Rules:

- **Redistribution tier decides presence** ([02 §8](02-standard-model.md#8-licences-attribution-redistribution)); the tier of a dataset version is the strictest of its sources' licences, walking `data.version_inputs` for derived versions; a source with no licence row counts as `link`. As built:
  - `bulk`: every file above; `in_aggregate: true` in the manifest.
  - `api`: the same per-dataset files, with the licence notice as the first block of `README.md` and `LICENSE.txt`; `in_aggregate: false`, so packs and an unfiltered `lanka pull` skip it (it is fetched only when named). No raw artifacts are ever copied (no tier gets them yet). Reading of §8 "per-dataset download only": per-dataset files are allowed, aggregation is not.
  - `link`: listed in the manifest with sources, licences and a note; no directory.
  - `internal`: not listed at all.
  - When a tier changes, the directory follows (its `files.json` records the tier): `bulk` → `api` rebuilds it with the notice, → `link`/`internal` deletes it.
- The legacy v1 artifact `lanka.sqlite` keeps being produced (by `lanka-export`, from v2 data) until `/v1` is retired, so v1 consumers and the npm packages do not break.
- Parquet is written with the Rust `parquet`/`arrow` crates; GeoParquet metadata by hand (small, planned); FlatGeobuf and COG through GDAL in the sandbox (planned).
- Exports are built per dsv, once. A release that changes three datasets writes three directories and one manifest; a directory whose `files.json` matches its files (sizes; sha256 with `--verify`) is kept. Builds hold the advisory lock `lanka-export`, write into `<store>/tmp/.export-*` and rename into place. The manifest is deterministic (no build timestamp) and rewritten only when it changes; `latest.json`, `releases/current` and `datasets/<id>/latest` move only when the built release is the current one.
- When it runs: at the end of `lanka release cut`, and in the batch-lane worker (start, every release notification, hourly). A failed export never fails or rolls back a release: it is logged, the dataset is listed with "export pending", and the next run retries it.

## 7. Embeds and discoverability

The web app is a separate track; the data layer provides what it needs:

- Composed maps are embedded from their resolved map document ([10 §6](10-map-composition.md#6-permalinks-embeds-forks-export)); the `type=map` spec below remains for the single-indicator case.
- `GET /v2/embed/spec?type=map|series|profile&…` returns a self-contained JSON spec (the pinned data URLs, labels, breaks, attribution) that the web track's `/embed/…` route renders. nginx sends `Content-Security-Policy: frame-ancestors *` for `/embed/` only.
- oEmbed: `GET /v2/oembed?url=` for dataset, indicator and area URLs (type `rich`, iframe to `/embed/…`).
- Every embed shows attribution and, when applicable, the estimate notice; both come from the spec, so an embed cannot drop them.
- `/llms.txt` and `/v2/docs` describe the API for agents and people; dataset and indicator pages carry schema.org JSON-LD generated by the API (`Accept: application/ld+json`), so the SPA can inline it without re-deriving anything.
- `sitemap.xml` data (datasets, indicators, areas ADM0–ADM3) is produced by `lanka-export` at each release as `/dl/releases/<v>/sitemap-data.json` for the web build.

## 8. `/v1` compatibility

`/v1` stays on Hono + `lanka.sqlite` until WP-20, which re-implements the v1 routes in `lanka-server` on `lanka-query`, validated against a recorded response corpus (every documented v1 endpoint × a fixed parameter set, byte-compared after key sorting). Once the corpus passes, nginx routes `/v1` to the Rust server and the Hono container is removed. `/v1` then keeps being served by the Rust server, with `Deprecation` and `Sunset` headers (RFC 9745 / RFC 8594), for at least 12 months after `/v2` is declared stable ([08 §5](08-openness-and-governance.md#5-versioning-and-deprecation)).
