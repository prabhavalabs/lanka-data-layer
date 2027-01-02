// Example calls shown on the landing page and /developers. Shapes follow the API's response contract (ADR 0030) and
// the commands and tools that exist; the values are from the census 2024 data for Colombo District, abridged with "…".
// The REST endpoint list is not here: it is generated from the OpenAPI document (src/data/api-reference.generated.ts).
import { absoluteApiUrl } from '@/api/http'
import { DOWNLOADS, SITE } from './site'

/** The API and MCP addresses this page talks to (the public site's, or a local engine's in development). */
export const REST_BASE = absoluteApiUrl('/v2')
export const MCP_ENDPOINT = absoluteApiUrl('/mcp')
export const REST_REQUEST = `curl "${REST_BASE}/areas/LK11"`

export const REST_RESPONSE = `{
  "data": {
    "pcode": "LK11",
    "level": 2,
    "name_en": "Colombo District",
    "name_si": "කොළඹ දිස්ත්‍රික්ක",
    "name_ta": "கொழும்பு மாவட்டம்",
    "ancestors": [
      { "pcode": "LK", "level": 0, "name_en": "Sri Lanka" },
      { "pcode": "LK1", "level": 1, "name_en": "Western Province" }
    ],
    "indicators": [{
      "indicator_id": "census24.pop_total",
      "label": "Enumerated population",
      "dataset_id": "dcs-census-2024-population",
      "class": "official",
      "period": "2024",
      "values": [{ "dims": { "sex": "total" }, "value": 2375415,
        "basis": "reported", "status": "normal", "obs_id": 86861418594313 }, …]
    }, …]
  },
  "meta": {
    "request_id": "01JEX3…",
    "contract_version": 3,
    "data_version": "20261123.2",
    "dataset_versions": [{ "dataset": "dcs-census-2024-population", "dsv": "dsv_…" }, …],
    "sources": [{ "id": "dcs-census-2024",
      "publisher": "Department of Census and Statistics", … }],
    "licences": [{ "id": "lk-gov-unstated", "status": "permission_unclear", … }]
  },
  "links": {
    "self": "/v2/areas/LK11",
    "related": [{ "rel": "series",
      "href": "/v2/indicators/census24.pop_total/series?geo=LK11" }, …]
  }
}`

export const MCP_CALL = `{
  "method": "tools/call",
  "params": {
    "name": "get_provenance",
    "arguments": { "obs_id": 86861418594324 }
  }
}`

/** The `structuredContent` of the call above, trimmed (the text block a model reads first is left out). */
export const MCP_RESULT = `{
  "data": {
    "obs_id": 86861418594324,
    "dataset_id": "dcs-census-2024-population",
    "indicator_id": "census24.pop_age_sex",
    "geo_code": "LK1103",
    "period": "2024",
    "dims": { "age_group": "0-14", "sex": "total" },
    "value": 60723,
    "verbatim": "60723",
    "locator": { "sheet": "A5", "cell": "F12" },
    "method": "sheet_cell",
    "review": "approved"
  },
  "meta": { "contract_version": 3, "data_version": "20261123.2",
    "dataset_versions": […], "sources": […], "licences": […], … },
  "links": {
    "self": { "tool": "get_provenance", "arguments": { "obs_id": 86861418594324 } },
    "related": [{
      "tool": "query_indicator",
      "arguments": { "indicator_id": "census24.pop_age_sex", "geo": ["LK1103"] },
      "why": "the whole series this value belongs to",
      "href": "/v2/indicators/census24.pop_age_sex/series?geo=LK1103"
    }]
  }
}`

export const CLI_SESSION = `# find data by everyday words
$ lanka search potato price

# do two things move together over time?
$ lanka compare fx.rate_monthly_avg/currency:USD econ.cpi.ccpi_index/coicop_group:food

# a place name, postal code, p-code or "lat,lon"
$ lanka lookup nugegoda

# an area profile as Markdown, or the JSON document
$ lanka area LK11 --md

# official p-codes for every row of a spreadsheet
$ lanka geocode-csv clinics.csv --lat lat --lon lon -o clinics.pcoded.csv

# a dataset's files, checked against the release manifest
$ lanka pull --dataset wdi-lka`

export const CLI_INSTALL = `$ curl -fsSL ${SITE}/install.sh | sh`

/** From a question to an answer at the terminal: the Answers page. */
export const CLI_QUESTION = `$ lanka search potato price
$ lanka series fx.rate_monthly_avg/currency:USD
$ lanka compare fx.rate_monthly_avg/currency:USD econ.cpi.ccpi_index/coicop_group:food
$ lanka guide buy-or-rent`

/** A published dataset with an open licence, and the columns its data.parquet has. */
export const DUCKDB = `select period, value, unit
from read_parquet('${DOWNLOADS}/datasets/wdi-lka/latest/data.parquet')
where indicator = 'wdi.sp_dyn_le00_in' and geo = 'LK'
order by period desc
limit 10;`

export const DATA_COLUMNS = ['dataset', 'indicator', 'geo', 'geo_level', 'period', 'time_start', 'dim_<id>…', 'value', 'unit', 'unit_mult', 'lo', 'hi', 'basis', 'status', 'flags', 'obs_id']

export const BULK_LAYOUT = `/dl/datasets/<id>/<dsv>/data.parquet
/dl/datasets/<id>/<dsv>/data.csv.gz
/dl/datasets/<id>/<dsv>/features.geojson.gz   (features)
/dl/datasets/<id>/<dsv>/README.md
/dl/datasets/<id>/<dsv>/LICENSE.txt
/dl/datasets/<id>/<dsv>/datapackage.json
/dl/datasets/<id>/latest/…
/dl/releases/<v>/manifest.json                 (sha256 of every file)
/dl/releases/<v>/CHANGELOG.md
/dl/releases/latest.json
/dl/releases/current/…`

/** The user commands of `lanka`, in the order of the `cli.what` strings of the developers namespace. */
export const CLI_COMMANDS = [
  ['lookup', 'lanka lookup "nugegoda" | 10250 | LK1103 | "6.9,79.86"'],
  ['reverse', 'lanka reverse 6.9271 79.8612'],
  ['area', 'lanka area LK11 --json | --md'],
  ['series', 'lanka series census24.pop_total --geo LK11,LK21'],
  ['search', 'lanka search potato price'],
  ['compare', 'lanka compare <series> <series>'],
  ['related', 'lanka related <series>'],
  ['guide', 'lanka guide buy-or-rent'],
  ['dataset', 'lanka dataset wdi-lka'],
  ['prov', 'lanka prov <obs_id>'],
  ['geocode', 'lanka geocode-csv in.csv --lat lat --lon lon'],
  ['pull', 'lanka pull --dataset <id>'],
  ['connect', 'lanka connect claude-code'],
  ['mcp', 'lanka mcp'],
] as const
