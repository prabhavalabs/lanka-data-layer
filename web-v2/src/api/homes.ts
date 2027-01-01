// The Homes page: pay, the cost of basic needs, household income and tenure by district (GET /v2/frame, the country from
// level 0), and prices, interest rates and building materials over time (GET /v2/indicators/{id}/series). No mock fallbacks.
import { queryOptions } from '@tanstack/react-query'
import { readBy } from '@/api/economy'
import type { Credit } from '@/api/finance'
import { getEnvelope } from '@/api/http'

const HOUR = 60 * 60 * 1000

type RawFrame = { codes: string[]; columns: { dims: Record<string, string> | null; period: string; values: (number | null)[] }[] }
/** Area code → period → value; `LK` is the country. With a dimension, the period is followed by its code ("2024 owned"). */
export type Areas = { lines: Map<string, Map<string, number>>; periods: string[]; credit: Credit | null }

async function readAreas(indicator: string, dataset: string, p: { from?: string; dims?: string; by?: string }): Promise<Areas> {
  const levels = await Promise.all(
    [0, 2].map((level) => getEnvelope<RawFrame>('/v2/frame', { indicators: indicator, level, dims: p.dims, ...(p.from ? { from: p.from } : { periods: 'latest' }) })),
  )
  const lines = new Map<string, Map<string, number>>()
  const periods = new Set<string>()
  for (const { data } of levels) {
    for (const c of data.columns) {
      periods.add(c.period)
      data.codes.forEach((code, i) => {
        const v = c.values[i]
        if (v === null) return
        if (!lines.has(code)) lines.set(code, new Map())
        lines.get(code)!.set(p.by ? `${c.period} ${c.dims?.[p.by]}` : c.period, v)
      })
    }
  }
  // the frame also names where its boundaries come from; the figures have one source
  const { meta } = levels[1]
  const s = meta?.sources?.find((x) => !/boundaries|cod-ab/.test(x.id))
  return {
    lines,
    periods: [...periods].sort(),
    credit: s ? { publisher: s.publisher, title: s.title, url: s.url, licence: s.licence ?? null, attribution: s.attribution ?? null, version: meta?.data_version ?? null, dataset } : null,
  }
}

const areas = (indicator: string, dataset: string, p: { from?: string; dims?: string; by?: string } = {}) =>
  queryOptions({ queryKey: ['homes', indicator], queryFn: () => readAreas(indicator, dataset, p), staleTime: HOUR, retry: 1 })
const series = (indicator: string, dim: string, geo: string, dims?: string) =>
  queryOptions({ queryKey: ['homes', indicator, geo], queryFn: () => readBy(indicator, dim, dims, geo), staleTime: HOUR, retry: 1 })

/** Median gross monthly pay of employees paid by the month. */
export const payQuery = areas('lab.monthly_pay_median', 'dcs-lfs-district-pay', { from: '2023' })
/** The least one person needs in a month for basic needs, by month. */
export const basicsQuery = areas('pov.official_line', 'dcs-poverty-lines', { from: '2025-01' })
/** Median monthly household income in the survey years. */
export const householdQuery = areas('hies.income_median', 'dcs-hies-district', { from: '2016', dims: 'sector:total' })
/** Who owns and who rents, per cent of occupied homes, Census 2024. */
export const tenureQuery = areas('census24.tenure_share', 'dcs-census-2024-housing-tenure', { dims: 'sector:total', by: 'tenure' })

/** Asking prices of land, houses and apartments in Colombo district (2019 = 100), by month. */
export const askingQuery = series('re.asking_price_index', 'property_type', 'LK11')
/** Land values in Colombo district by the Government Valuation Department (first half of 2017 = 100). */
export const landQuery = series('re.lvi', 'land_use', 'LK11')
/** Consumer prices of the whole country, by month. */
export const pricesQuery = series('econ.cpi.ncpi_index', 'group', 'LK', 'group=total')
export const ratesQuery = series('mon.interest_rate', 'interest_rate', 'LK')
export const materialsQuery = series('econ.building_material_price', 'material', 'LK')
