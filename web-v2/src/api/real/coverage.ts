// Where an indicator actually has values. An indicator's `geo_levels` say where it is meant to have values;
// a release can hold fewer (or none), and a chart that opens on a level with nothing on it is a dead end. The
// engine has no coverage endpoint, so each declared admin level is probed with the frame the chart would
// read anyway (`GET /v2/frame?indicators&level&periods=latest`): 404 "has no data at level" means none.
import { queryOptions } from '@tanstack/react-query'
import { ApiError, getEnvelope } from '@/api/http'
import { tilesets } from './layers'
import { levelsOf, type DatasetMeta, type FrameColumn, type RawIndicator } from './series'

/** One level's values: how many units have one, and the latest period held there. */
export type LevelCoverage = { units: number; period: string | null }
/** By level: the values there, `null` when the engine has none, `undefined` when it could not be told. */
export type IndicatorCoverage = Record<number, LevelCoverage | null | undefined>
export type DatasetCoverage = {
  /** the indicators probed, in the dataset's order; an indicator not probed is absent */
  byIndicator: Record<string, IndicatorCoverage>
  /** the first indicator with values somewhere, the one the chart opens on */
  first: string | undefined
}

/** At most this many indicators are probed for the one to open on: an indicator past it is not ruled out. */
const MAX_PROBED = 8

async function probe(ind: RawIndicator, level: number, parent?: string): Promise<LevelCoverage | null | undefined> {
  try {
    const { payload } = await getEnvelope<{ codes: string[]; columns: FrameColumn[] }>('/v2/frame', { indicators: ind.id, level, periods: 'latest', ...(parent ? { parent } : {}) })
    const units = payload.codes.filter((_, i) => payload.columns.some((c) => c.values[i] !== null && c.values[i] !== undefined)).length
    const period = payload.columns.reduce<string | null>((p, c) => (c.period && (!p || c.period > p) ? c.period : p), null)
    return units > 0 ? { units, period } : null
  } catch (e) {
    return e instanceof ApiError && e.status === 404 ? null : undefined
  }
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
async function probeIndicator(ind: RawIndicator): Promise<IndicatorCoverage> {
  const declared = levelsOf(ind)
  const out: IndicatorCoverage = {}
  const coarse = declared.filter((l) => l < 4)
  const got = await Promise.all(coarse.map((l) => probe(ind, l)))
  coarse.forEach((l, i) => (out[l] = got[i]))
  if (declared.includes(4)) {
    // GN divisions are 14,000 units: when a coarser level has values, one district's GN divisions are asked
    // for. A hit proves the level has values; a miss proves nothing, so it stays "could not be told".
    if (Object.values(out).some(Boolean)) {
      const parent = await parentWithValues(ind, out)
      const hit = parent ? await probe(ind, 4, parent) : undefined
      out[4] = hit ? { units: hit.units, period: hit.period } : undefined
    } else out[4] = await probe(ind, 4)
  }
  return out
}

/** A district (else a province) where the indicator has a value: the place to look for its GN divisions. */
async function parentWithValues(ind: RawIndicator, cov: IndicatorCoverage): Promise<string | undefined> {
  for (const level of [2, 3, 1]) {
    if (!cov[level]) continue
    try {
      const { payload } = await getEnvelope<{ codes: string[]; columns: FrameColumn[] }>('/v2/frame', { indicators: ind.id, level, periods: 'latest' })
      const i = payload.codes.findIndex((_, k) => payload.columns.some((c) => c.values[k] !== null && c.values[k] !== undefined))
      // an adm3 p-code starts with its district's (LK1103 is in LK11)
      if (i >= 0) return level === 3 ? payload.codes[i].slice(0, 4) : payload.codes[i]
    } catch {
      /* the next level */
    }
  }
  return undefined
}

/** The indicators the chart can show, probed in order until one has values. */
export async function datasetCoverage(meta: DatasetMeta): Promise<DatasetCoverage> {
  const inds = meta.indicators.filter((i) => levelsOf(i).length > 0)
  const byIndicator: Record<string, IndicatorCoverage> = {}
  let first: string | undefined
  for (const ind of inds.slice(0, MAX_PROBED)) {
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
