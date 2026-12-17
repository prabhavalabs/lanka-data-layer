import { absoluteApiUrl } from '@/api/http'

export const REST_BASE = absoluteApiUrl('/v2')
export const MCP_ENDPOINT = absoluteApiUrl('/mcp')
export const REST_REQUEST = `curl "${REST_BASE}/indicators/census24.pop_total/series?geo=LK11&dims=sex%3Dtotal"`

// Selected fields from release 20261214.2, CPH 2024 Table A1, Colombo District.
const point = { period: '2024', value: 2375415, basis: 'reported', status: 'normal', obs_id: 86861418594313 }
const area = { geo: 'LK11', name: 'Colombo District', dims: 'sex=total' }
export const REST_RESPONSE = JSON.stringify({ ...area, points: [point] }, null, 2)
export const MCP_CALL = JSON.stringify({
  jsonrpc: '2.0', id: 1, method: 'tools/call',
  params: { name: 'query_indicator', arguments: { indicator_id: 'census24.pop_total', geo: 'LK11', dims: 'sex=total', limit: 1 } },
}, null, 2)
export const MCP_RESULT = JSON.stringify({ ...area, ...point }, null, 2)

export const CLI_SESSION = `lanka area LK11
lanka reverse 6.9271 79.8612 --json`
export const CLI_INSTALL = `cd engine
cargo build --locked --release -p lanka-cli
export PATH="$PWD/target/release:$PATH"`

export const REST_ENDPOINTS = {
  catalog: '/v2/catalog',
  area: '/v2/areas/{pcode}',
  series: '/v2/indicators/{id}/series?geo=LK11',
  coverage: '/v2/indicators/{id}/coverage',
  map: '/v2/frame?indicators=census24.pop_total&level=2&dims=sex%3Dtotal',
  gazettes: '/v2/gazettes?q=election',
  civic: '/v2/civic/structure',
  provenance: '/v2/observations/{id}/provenance',
  status: '/v2/status',
} as const

export const CLI_COMMANDS = { area: 'lanka area LK11', reverse: 'lanka reverse 6.9271 79.8612 --json', mcp: 'lanka mcp' } as const
