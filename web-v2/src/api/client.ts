// Transport for the page-level data reads (home stats, catalogue, dataset, area profile, provenance).
//
// `get()` answers the live v2 API's reads through the adapters in ./real/pages, which read the ADR 0030 envelope
// (`{data, meta, links}`) and follow `links.next` where a page needs a whole collection; a failure is the API's
// problem document (`ApiProblem`). The other paths are the bundled reference data the pages group and label
// by (themes, landmarks, the boundary list) and the sample indicators of the sample map layers.
import * as db from '@/mocks/db'
import * as real from './real/pages'

type Params = Record<string, string | number | undefined>
type Handler = (m: RegExpMatchArray, q: Params) => unknown | Promise<unknown>

const realRoutes: [RegExp, Handler][] = [
  [/^\/v2\/status$/, () => real.stats()],
  [/^\/v2\/datasets$/, () => real.datasets()],
  [/^\/v2\/datasets\/([\w.-]+)$/, (m) => real.dataset(m[1])],
  [/^\/v2\/areas\/([A-Za-z0-9]+)$/, (m) => real.areaProfile(m[1])],
  [/^\/v2\/observations\/(\d+)\/provenance$/, (m) => real.provenance(m[1])],
]
const routes: [RegExp, Handler][] = [
  ...realRoutes,
  [/^\/v2\/themes$/, () => db.THEMES],
  [/^\/v2\/landmarks$/, () => db.LANDMARKS],
  [/^\/v2\/areas$/, async (_, q) => (await db.loadAreas()).list.filter((a) => q.level === undefined || a.level === Number(q.level))],
  [/^\/v2\/indicators$/, () => db.INDICATORS],
  [/^\/v2\/indicators\/([\w.]+)\/map$/, (m, q) => db.indicatorMap(m[1], (Number(q.level) || 2) as 1 | 2, Number(q.period) || 2024)],
  [/^\/v2\/indicators\/([\w.]+)\/series$/, (m, q) => {
    const ind = db.INDICATORS.find((i) => i.id === m[1]) ?? db.INDICATORS[0]
    return String(q.geo ?? 'LK').split(',').map((pcode) => ({ pcode, points: ind.years.map((year) => ({ year, value: db.valueFor(ind.id, pcode, year) })) }))
  }],
]

export async function get<T>(path: string, params: Params = {}): Promise<T> {
  for (const [re, handler] of routes) {
    const m = path.match(re)
    if (m) return await handler(m, params) as T
  }
  throw new Error(`404 ${path}`)
}
