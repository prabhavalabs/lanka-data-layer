// The series the Ask page reasons with, each group of them read in one request from GET /v2/indicators/{id}/series, and the
// inflation forecasts of the IMF and the World Bank. No mock fallbacks.
import { queryOptions } from '@tanstack/react-query'
import { readBy, type ByDim } from '@/api/economy'
import type { Measure, Source } from '@/features/ask/questions'

const HOUR = 60 * 60 * 1000
const FROM = '2019-01'
const WHERE: Record<Source, { indicator: string; dim: string; dims?: string; geo?: string; prefix?: string }> = {
  cpi: { indicator: 'econ.cpi.ccpi_index', dim: 'coicop_group' },
  food: { indicator: 'price.wfp_median', dim: 'commodity', dims: 'pricetype:retail', prefix: 'wfp_' },
  rate: { indicator: 'mon.interest_rate', dim: 'interest_rate' },
  fx: { indicator: 'fx.rate_monthly_avg', dim: 'currency' },
  home: { indicator: 're.asking_price_index', dim: 'property_type', geo: 'LK11' },
  export: { indicator: 'trade.exports_usd', dim: 'category' },
  import: { indicator: 'trade.imports_usd', dim: 'category' },
  // arrivals are by country of origin: two hundred lines when not asked for the total
  visit: { indicator: 'tour.arrivals', dim: 'source_country', dims: 'source_country:total' },
  earn: { indicator: 'tour.earnings_usd', dim: 'all' },
  remit: { indicator: 'econ.remittances_usd', dim: 'all' },
}
export const sourceQuery = (s: Source) => {
  const w = WHERE[s]
  return queryOptions({ queryKey: ['ask', s], queryFn: () => readBy(w.indicator, w.dim, w.dims, w.geo, FROM), staleTime: HOUR, retry: 1 })
}
export const sourceOf = (m: Measure) => m.slice(0, m.indexOf('.')) as Source
/** The line of a measure in the answer of its source. */
export const lineOf = (m: Measure, data: ByDim | undefined) => data?.lines.get((WHERE[sourceOf(m)].prefix ?? '') + m.slice(m.indexOf('.') + 1))

/** The newest edition of a forecast. */
export const newestEdition = (data: ByDim | undefined) => [...(data?.lines ?? [])].sort(([a], [b]) => (a < b ? -1 : 1)).at(-1)

const one = (key: string, indicator: string, dim: string, dims: string) => queryOptions({ queryKey: ['ask', key], queryFn: () => readBy(indicator, dim, dims), staleTime: HOUR, retry: 1 })
/** Average inflation of each year, per cent, past years and the forecast, by the month the IMF published it. */
export const imfQuery = one('imf', 'imf.weo_value', 'vintage', 'series:PCPIPCH')
/** The same by the edition of the World Bank's outlook it is from. */
export const worldBankQuery = one('wb', 'wbsldu.macro', 'edition', 'metric:inflation')
