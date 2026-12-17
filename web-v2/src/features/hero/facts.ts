// What the API says about the place a hero landmark stands in: the divisional secretariat at its coordinates
// (`GET /v2/reverse`), then the latest headline values of that division (`GET /v2/areas/{pcode}`). Read when a
// card opens, once per landmark per session; nothing (rather than invented figures) when the API is not reachable.
import { queryOptions } from '@tanstack/react-query'
import { apiAvailable, getJson } from '@/api/http'
import { fmtSig } from '@/lib/format'
import type { Landmark } from './sites'

type AreaRef = { pcode: string; level: number; name_en: string }
type Reverse = { unit: AreaRef; ancestors: AreaRef[] }
type AreaIndicator = { indicator_id: string; label: string; period: string; unit?: string | null; unit_mult: number; values: { dims: Record<string, string>; value?: number | null }[] }
type AreaProfile = { pcode: string; name_en: string; indicators: AreaIndicator[] }

export type LandmarkFact = { id: string; label: string; value: string; period: string }
export type LandmarkFacts = { pcode: string; district: string | null; facts: LandmarkFact[] }

const fmt = (ind: AreaIndicator, v: number) => {
  const n = v * 10 ** (ind.unit_mult || 0)
  return ind.unit === '%' ? `${fmtSig(n, 3)}%` : fmtSig(n, 4)
}

export const landmarkFactsQuery = (lm: Landmark) =>
  queryOptions({
    queryKey: ['landmark-facts', lm.id],
    queryFn: async (): Promise<LandmarkFacts | null> => {
      if (!(await apiAvailable())) return null
      const r = await getJson<Reverse>('/v2/reverse', { lat: lm.lat, lon: lm.lon })
      const chain = [...r.ancestors, r.unit]
      const ds = chain.filter((u) => u.level <= 3).pop() ?? r.unit
      const district = chain.find((u) => u.level === 2)?.name_en ?? null
      const area = await getJson<AreaProfile>(`/v2/areas/${encodeURIComponent(ds.pcode)}`)
      const facts = area.indicators.flatMap((ind): LandmarkFact[] => {
        const v = ind.values.find((x) => Object.keys(x.dims).length === 0 && typeof x.value === 'number')?.value
        return typeof v === 'number' ? [{ id: ind.indicator_id, label: ind.label, value: fmt(ind, v), period: ind.period }] : []
      })
      return { pcode: ds.pcode, district, facts: facts.slice(0, 3) }
    },
    staleTime: 60 * 60 * 1000,
    retry: false,
  })
