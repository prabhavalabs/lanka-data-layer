// What one unit of a foreign currency cost in rupees, averaged over a month (Central Bank), from GET /v2/indicators/{id}/series.
import { queryOptions } from '@tanstack/react-query'
import type { Credit } from '@/api/finance'
import { getEnvelope } from '@/api/http'

type RawSeries = { indicator: { dataset_id: string }; series: { dims: Record<string, string>; points: { period: string; value: number | null }[] }[] }
/** Currency code → rupees for one unit, all for the same newest month. */
export type Fx = { month: string; rates: Map<string, number>; credit: Credit | null }

export const fxQuery = queryOptions({
  queryKey: ['fx', 'monthly'],
  staleTime: 60 * 60 * 1000,
  retry: 1,
  queryFn: async (): Promise<Fx> => {
    // the newest month is enough; the source publishes it up to a few weeks late
    const from = new Date()
    from.setUTCMonth(from.getUTCMonth() - 6, 1)
    const { data, meta } = await getEnvelope<RawSeries>('/v2/indicators/fx.rate_monthly_avg/series', { geo: 'LK', from: from.toISOString().slice(0, 7) })
    const points = data.series.flatMap((s) => s.points.flatMap((p) => (p.value === null ? [] : [{ currency: s.dims.currency, period: p.period, value: p.value }])))
    const month = points.map((p) => p.period).sort().at(-1)
    if (!month) throw new Error('no exchange rates')
    const s = meta?.sources?.[0]
    return {
      month,
      rates: new Map(points.filter((p) => p.period === month).map((p) => [p.currency, p.value])),
      credit: s ? { publisher: s.publisher, title: s.title, url: s.url, licence: s.licence ?? null, attribution: s.attribution ?? null, version: meta?.data_version ?? null, dataset: data.indicator.dataset_id } : null,
    }
  },
})
