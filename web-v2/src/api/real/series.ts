// Observations of one indicator, for the dataset chart: dataset detail (indicators, sources, version),
// the dimension values an indicator takes, the periods it has, a frame (one value per unit) and series
// (one line per unit). Everything is read from the live engine; there are no mock fallbacks, because a
// chart of invented numbers would be worse than no chart.
//
//   GET /v2/datasets/{id}                     indicators with dims, levels, unit; sources; current dsv
//   GET /v2/frame?indicators&level&dims&periods
//   GET /v2/indicators/{id}/series?geo&dims&from&to
import { queryOptions } from '@tanstack/react-query'
import { ApiProblem, getEnvelope, type Doc } from '@/api/http'
import type { Counted } from './geometry'
import { units, type Unit } from './names'

const HOUR = 60 * 60 * 1000
export const NATIONAL = 'LK'

export type RawIndicator = {
  id: string
  dataset_id: string
  label: string
  unit: string
  unit_label: string
  unit_mult: number
  dims: string[]
  geo_levels: string[]
  period_type: string
  freq: string
  measure_type: string
  aggregation: string
  class: string
}
export type ChartSource = { id: string; publisher: string; title: string; homepage: string | null; licence_id: string | null; attribution?: string | null }
export type DatasetMeta = {
  id: string
  kind: 'indicators' | 'features' | 'boundaries'
  title: string
  description?: string
  current: { dsv: string; vintage: string | null; published_at: string | null; row_count: number | null } | null
  sources: ChartSource[]
  licences: { id: string; status: string }[]
  indicators: RawIndicator[]
  dataVersion: string | null
} & Counted

const records = new Map<string, Promise<Doc<unknown>>>()
/**
 * `GET /v2/datasets/{id}`, once per page: the dataset page, its chart, its map preview and Explore all read the
 * same record. A refusal (404 unknown, 410 withdrawn) is kept, since asking again cannot change it; a failure is not.
 */
export function datasetRecord<T>(id: string): Promise<Doc<T>> {
  let p = records.get(id)
  if (!p) {
    p = getEnvelope<unknown>(`/v2/datasets/${encodeURIComponent(id)}`)
    records.set(id, p)
    p.catch((e) => !(e instanceof ApiProblem && (e.status === 404 || e.status === 410)) && records.delete(id))
  }
  return p as Promise<Doc<T>>
}
export async function datasetMeta(id: string): Promise<DatasetMeta> {
  const { data: payload, meta } = await datasetRecord<Omit<DatasetMeta, 'dataVersion'>>(id)
  return { ...payload, indicators: payload.indicators ?? [], sources: payload.sources ?? [], licences: payload.licences ?? [], dataVersion: meta?.data_version ?? null }
}
/** The engine's reason, when the dataset was withdrawn (410 Gone); null for anything else. */
export const withdrawnReason = (e: unknown): string | null => (e instanceof ApiProblem && e.code === 'withdrawn' ? e.detail.replace(/^gone:\s*/i, '') : null)

export const datasetMetaQuery = (id: string) =>
  queryOptions({
    queryKey: ['chart', 'dataset', id],
    queryFn: () => datasetMeta(id),
    staleTime: HOUR,
    retry: false,
  })

/** The admin levels an indicator has values on (`national` is 0). Raster and point levels are not units of a table. */
export function levelsOf(ind: RawIndicator): number[] {
  const out = new Set<number>()
  for (const g of ind.geo_levels) {
    if (g === 'national') out.add(0)
    else if (/^adm[1-4]$/.test(g)) out.add(Number(g.slice(3)))
  }
  return [...out].sort((a, b) => a - b)
}

/* ------------------------------ units ------------------------------ */
export const unitsQuery = (level: number) => queryOptions({ queryKey: ['chart', 'units', level], queryFn: (): Promise<Unit[]> => units(level), staleTime: HOUR })

/* ------------------------------ dims ------------------------------ */
export type DimCombos = { values: Record<string, string[]>; combos: Record<string, string>[] }
/** "a=x;b=y" in the canonical (sorted) order the engine uses. */
export const dimsKey = (d: Record<string, string>) =>
  Object.keys(d)
    .sort()
    .map((k) => `${k}=${d[k]}`)
    .join(';')
/** A dims string, the canonical `a=x;b=y` the engine returns or the request form `a:x,b:y`, as an object. */
const parseDims = (s: string): Record<string, string> =>
  Object.fromEntries(
    s
      .split(s.includes(';') || !s.includes(':') ? ';' : ',')
      .filter(Boolean)
      .map((p) => {
        const i = p.search(/[=:]/)
        return [p.slice(0, i), p.slice(i + 1)]
      }),
  )
/** Dimension codes as requests send them (ADR 0030 §6): `a:x,b:y`, from an object or a canonical `a=x;b=y` key; undefined for none. */
export const dimsParam = (d: Record<string, string> | string | null | undefined): string | undefined => {
  const o = typeof d === 'string' ? parseDims(d) : (d ?? {})
  const keys = Object.keys(o).sort()
  return keys.length ? keys.map((k) => `${k}:${o[k]}`).join(',') : undefined
}

export function dimensionChoices(periods: Record<string, string[]>): DimCombos {
  const combos = Object.keys(periods).map(parseDims)
  const sets = new Map<string, Set<string>>()
  for (const combo of combos) {
    for (const [k,v] of Object.entries(combo)) {
      if (!sets.has(k)) sets.set(k, new Set())
      sets.get(k)!.add(v)
    }
  }
  return { values: Object.fromEntries([...sets].map(([k, values]) => [k, [...values]])), combos }
}



/* ------------------------------ series ------------------------------ */
export type SeriesPoint = { period: string; value: number | null; basis: string; status: string }
export type RawSeries = { geo: string; name: string; dims: Record<string, string>; points: SeriesPoint[] }

export const seriesQuery = (indicator: string, geos: string[], dims: string, enabled = true) =>
  queryOptions({
    queryKey: ['chart', 'series', indicator, geos.join(','), dims],
    queryFn: async () => {
      const { data: payload } = await getEnvelope<{ series: RawSeries[] }>(`/v2/indicators/${indicator}/series`, { geo: geos.join(','), dims: dimsParam(dims) })
      return payload.series
    },
    staleTime: HOUR,
    enabled: enabled && geos.length > 0,
    retry: false,
  })

/* ------------------------------ frame ------------------------------ */
export type FrameColumn = { indicator: string; dims: Record<string, string> | null; period: string; unit: string; unit_mult: number; basis: string; status: string; class: string; values: (number | null)[] }
export type Frame = { codes: string[]; columns: FrameColumn[]; sources: { id: string; publisher: string; title: string; url: string }[]; dsvs: { dataset: string; dsv: string; vintage?: string | null }[]; dataVersion: string | null }

export const frameQuery = (indicator: string, level: number, dims: string, period: string | undefined, enabled = true) =>
  queryOptions({
    queryKey: ['chart', 'frame', indicator, level, dims, period],
    queryFn: async (): Promise<Frame> => {
      const { data: payload, meta } = await getEnvelope<{ codes: string[]; columns: FrameColumn[] }>('/v2/frame', { indicators: indicator, level, dims: dimsParam(dims), periods: period })
      return { codes: payload.codes, columns: payload.columns, sources: meta?.sources ?? [], dsvs: meta?.dataset_versions ?? [], dataVersion: meta?.data_version ?? null }
    },
    staleTime: HOUR,
    enabled: enabled && !!period,
    retry: false,
  })
