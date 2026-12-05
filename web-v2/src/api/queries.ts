// TanStack Query option factories — the only place components get data from.
import { keepPreviousData, queryOptions } from '@tanstack/react-query'
import * as db from '@/mocks/db'
import { get, wait } from './client'
import { apiAvailable } from './http'
import * as real from './real/pages'
import type { Area, AreaProfile, Dataset, DatasetDetail, IndicatorMap, Provenance, SearchHit, Stats, ThemeInfo } from './types'

const HOUR = 60 * 60 * 1000
/** A read of the bundled sample data, with the latency of a network call. */
const sample = async <T>(v: T | Promise<T>): Promise<T> => (await Promise.all([v, wait(140 + Math.random() * 260)]))[0]

export const statsQuery = () => queryOptions({ queryKey: ['status'], queryFn: () => get<Stats>('/v2/status'), staleTime: HOUR })
/** The site's themes (a grouping of its own, with its own colours and words), counted over the live catalogue (`/v2/datasets`). */
export const themesQuery = () =>
  queryOptions({
    queryKey: ['themes'],
    queryFn: async (): Promise<ThemeInfo[]> => ((await apiAvailable()) ? real.themes().catch(() => sample(db.THEMES)) : sample(db.THEMES)),
    staleTime: HOUR,
  })
export const areasQuery = (level?: number) => queryOptions({ queryKey: ['areas', level ?? 'all'], queryFn: () => get<Area[]>('/v2/areas', { level }), staleTime: HOUR })
export const areaProfileQuery = (pcode: string) => queryOptions({ queryKey: ['area', pcode], queryFn: () => get<AreaProfile>(`/v2/areas/${pcode}`), staleTime: HOUR })
/**
 * The bundled sample indicators behind the sample choropleth layers (the area drawer reads them for those layers
 * only). They are not the API's: live indicators come with their dataset (`/v2/datasets/{id}`) and are read
 * through ./real/series.
 */
export const indicatorsQuery = () => queryOptions({ queryKey: ['sample', 'indicators'], queryFn: () => sample(db.INDICATORS), staleTime: HOUR })
export const indicatorMapQuery = (id: string, level: 1 | 2, period: number) =>
  queryOptions({
    queryKey: ['sample', 'indicator-map', id, level, period],
    queryFn: (): Promise<IndicatorMap> => sample(db.indicatorMap(id, level, period)),
    staleTime: HOUR,
    placeholderData: keepPreviousData,
  })
export const indicatorSeriesQuery = (id: string, geo: string[]) =>
  queryOptions({
    queryKey: ['sample', 'indicator-series', id, geo.join(',')],
    queryFn: () => {
      const ind = db.INDICATORS.find((i) => i.id === id) ?? db.INDICATORS[0]
      return sample(geo.map((pcode) => ({ pcode, points: ind.years.map((year) => ({ year, value: db.valueFor(ind.id, pcode, year) })) })))
    },
    staleTime: HOUR,
    enabled: geo.length > 0,
  })
export const datasetsQuery = () => queryOptions({ queryKey: ['datasets'], queryFn: () => get<Dataset[]>('/v2/datasets'), staleTime: HOUR })
export const datasetQuery = (id: string) => queryOptions({ queryKey: ['dataset', id], queryFn: () => get<DatasetDetail>(`/v2/datasets/${id}`), staleTime: HOUR })
export const searchQuery = (q: string) => queryOptions({ queryKey: ['search', q], queryFn: () => get<SearchHit[]>('/v2/lookup', { q }), staleTime: HOUR, placeholderData: keepPreviousData })
export const provenanceQuery = (observationId: string | null) =>
  queryOptions({ queryKey: ['provenance', observationId], queryFn: () => get<Provenance>(`/v2/observations/${observationId}/provenance`), staleTime: HOUR, enabled: !!observationId })
