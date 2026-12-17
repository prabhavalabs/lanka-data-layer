import { queryOptions } from '@tanstack/react-query'
import { getJson } from '@/api/http'
import { tilesets } from './layers'
import { dimsKey, levelsOf, type DatasetMeta, type RawIndicator } from './series'

/** One level's values: how many units have one, the latest period held there, and the periods of each combination (keyed `a=x;b=y`). */
export type LevelCoverage = { units: number; period: string | null; periods: Record<string, string[]> }
/** By level: the values there, `null` when the engine has none, `undefined` when it could not be told. */
export type IndicatorCoverage = Record<number, LevelCoverage | null | undefined>
export type DatasetCoverage = {
  /** the indicators probed, in the dataset's order; an indicator not probed is absent */
  byIndicator: Record<string, IndicatorCoverage>
  /** the first indicator with values somewhere, the one the chart opens on */
  first: string | undefined
}

const probed = new Map<string, Promise<IndicatorCoverage>>()
/**
 * Which of an indicator's declared admin levels hold values in this release. Read once per page: the map plan,
 * the preview map and the chart all ask.
 */
export function indicatorCoverage(ind: RawIndicator): Promise<IndicatorCoverage> {
  let p = probed.get(ind.id)
  if (!p) {
    p = probeIndicator(ind)
    probed.set(ind.id, p)
    p.catch(() => probed.delete(ind.id))
  }
  return p
}
/** One level of `GET /v2/indicators/{id}/coverage`: the periods of each dimension combination, `dims` an object. */
type RawLevel = { level: number; units: number; period: string | null; combinations: { dims: Record<string, string>; periods: string[] }[] }
async function probeIndicator(ind: RawIndicator): Promise<IndicatorCoverage> {
  // a collection of at most five levels: one page
  const rows = await getJson<RawLevel[]>(`/v2/indicators/${encodeURIComponent(ind.id)}/coverage`)
  const out: IndicatorCoverage = Object.fromEntries(levelsOf(ind).map(level => [level, null]))
  for (const row of rows) out[row.level] = { units: row.units, period: row.period, periods: Object.fromEntries(row.combinations.map((c) => [dimsKey(c.dims), c.periods])) }
  return out
}

/** The indicators the chart can show, probed in order until one has values. */
export async function datasetCoverage(meta: DatasetMeta): Promise<DatasetCoverage> {
  const inds = meta.indicators.filter((i) => levelsOf(i).length > 0)
  const byIndicator: Record<string, IndicatorCoverage> = {}
  let first: string | undefined
  for (const ind of inds) {
    const c = await indicatorCoverage(ind)
    byIndicator[ind.id] = c
    if (Object.values(c).some(Boolean)) {
      first = ind.id
      break
    }
  }
  return { byIndicator, first }
}

export const coverageQuery = (meta: DatasetMeta | undefined) =>
  queryOptions({
    queryKey: ['chart', 'coverage', meta?.id, meta?.dataVersion],
    queryFn: () => datasetCoverage(meta!),
    enabled: !!meta,
    staleTime: Infinity,
    retry: false,
  })
export const indicatorCoverageQuery = (ind: RawIndicator | undefined, enabled = true) =>
  queryOptions({ queryKey: ['chart', 'coverage-ind', ind?.id], queryFn: () => indicatorCoverage(ind!), enabled: !!ind && enabled, staleTime: Infinity, retry: false })

/** An indicator's admin levels (1–4) that may hold values: those with values, and those the engine could not say about. */
export const mappedLevels = (ind: RawIndicator, cov: IndicatorCoverage | undefined) => levelsOf(ind).filter((l) => l > 0 && (!cov || cov[l] !== null))

/** Units per admin level in the boundary set, from the admin tileset (for "full coverage"). */
export async function unitCounts(): Promise<Record<number, number>> {
  const admin = (await tilesets().catch(() => [])).find((t) => t.id === 'admin')
  const out: Record<number, number> = { 0: 1 }
  for (const l of admin?.layers ?? []) {
    const m = /^adm([1-4])$/.exec(l.id)
    if (m && l.features) out[Number(m[1])] = l.features
  }
  return out
}

/**
 * The level a chart opens on: the finest readable level with values in (nearly) every unit, districts first,
 * then provinces, then DS divisions; else the level with values at all, in the same order; else national.
 */
export function defaultLevel(cov: IndicatorCoverage | undefined, declared: number[], counts: Record<number, number> = {}): number {
  const order = [2, 1, 3, 0, 4].filter((l) => declared.includes(l))
  if (!cov) return order[0] ?? declared[0] ?? 0
  const has = order.filter((l) => cov[l])
  const full = has.find((l) => !counts[l] || (cov[l]?.units ?? 0) >= 0.8 * counts[l])
  return full ?? has[0] ?? order.find((l) => cov[l] === undefined) ?? order[0] ?? 0
}
