// The Economy page: quarterly GDP by activity (Department of Census and Statistics), its growth on the year before, and
// income per person in comparison countries (IMF). Read from GET /v2/indicators/{id}/series; no mock fallbacks.
import { queryOptions } from '@tanstack/react-query'
import type { Fin } from '@/api/finance'
import { getEnvelope } from '@/api/http'

const HOUR = 60 * 60 * 1000

type RawSeries = {
  indicator: { dataset_id: string }
  series: { dims: Record<string, string>; points: { period: string; value: number | null; basis: string }[] }[]
}

/** The values of an indicator by one dimension and period. `forecastFrom` is the first period that is a projection. */
export type ByDim = { lines: Map<string, Map<string, number>>; forecastFrom: string | null; credit: Fin }

/** `from` leaves out what is older. An indicator without the dimension gives one line, `all`. */
export async function readBy(indicator: string, dim: string, dims?: string, geo = 'LK', from?: string): Promise<ByDim> {
  const { data, meta } = await getEnvelope<RawSeries>(`/v2/indicators/${indicator}/series`, { geo, dims, from })
  const lines = new Map<string, Map<string, number>>()
  let forecastFrom: string | null = null
  for (const s of data.series) {
    const line = new Map<string, number>()
    for (const p of s.points) {
      if (p.value === null) continue
      line.set(p.period, p.value)
      if (p.basis === 'forecast' && (forecastFrom === null || p.period < forecastFrom)) forecastFrom = p.period
    }
    lines.set(s.dims[dim] ?? 'all', line)
  }
  return { lines, forecastFrom, credit: { indicator, dataset: data.indicator.dataset_id, lines: [], meta } }
}

const query = (indicator: string, dim: string, dims?: string) =>
  queryOptions({ queryKey: ['economy', indicator, dims ?? null], queryFn: () => readBy(indicator, dim, dims), staleTime: HOUR, retry: 1 })

/** Real growth of every activity on the same quarter of the year before, in per cent. */
export const growthQuery = query('econ.gva_activity_growth', 'activity')
/** Value added of every activity at the prices of the quarter, Rs million: what share of GDP each one is. */
export const currentQuery = query('econ.gva_activity_quarterly', 'activity', 'price_basis=current')
/** GDP at constant prices, Rs million: what the whole year's growth is worked out from. */
export const realGdpQuery = query('econ.gva_activity_quarterly', 'activity', 'activity=gdp;price_basis=constant_2015')
/** GDP per person at purchasing power parity, by country and year. */
export const incomeQuery = query('imf.gdp_per_person_ppp', 'country')
