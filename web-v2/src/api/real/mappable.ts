// Whether, and how, a dataset is drawn on a map: decided from the engine, never from a list kept in the client.
//
// Every dataset that has geometry is visualised (docs/architecture-v2/10-map-composition.md §8). The inputs are
// the dataset's record (`GET /v2/datasets/{id}`: its kind, its released row count, its indicators' `geo_levels`,
// or 410 when it was withdrawn) and the tiles catalogue (`GET /v2/tiles`, a few kilobytes, read once per page).
// The registry's hand-tuned presets win where they exist; every other dataset gets a default style built here
// from its geometry, its `kind` values and its `name`.
import type { Feature, FeatureCollection } from 'geojson'
import { queryOptions } from '@tanstack/react-query'
import type { FieldBinding, Source } from '@/lib/map-spec'
import type { RampName } from '@/lib/palettes'
import { describeFeatureSet, describeIndicator, GEOMS, geomOf as geomOfType, type CatalogueItem, type Geom, type Preset } from '@/mocks/layers'
import { exactOf, geomsIn, pointsOnly, POINTS_MAX, routeOf, totalOf, type ExactGeometry } from './geometry'
import { featureSample, GEOJSON_MAX, tilesetOf, tilesets, type TilesetInfo } from './layers'
import { POINT_KINDS, REAL_PRESET, realCatalogue, realChoropleth, REAL_INDICATORS } from './registry'
import { indicatorCoverage, mappedLevels, type IndicatorCoverage } from './coverage'
import { datasetMeta, dimensionChoices, levelsOf, withdrawnReason, type DatasetMeta, type RawIndicator } from './series'

/** What a dataset's map preview first shows, which words its caption uses. */
export type PreviewLook = 'features' | 'boundaries' | 'choropleth' | 'grid'
/** How a dataset reaches the map, or why it does not. */
export type MapPlan =
  /** the registry's hand-tuned presets */
  | { mode: 'presets'; features: boolean; look: PreviewLook }
  /** admin boundaries from the boundary tiles, at the levels the tileset holds */
  | { mode: 'boundaries'; levels: number[] }
  /** features from the dataset's tileset */
  | { mode: 'tiles'; count: number }
  /** features whole as GeoJSON: no tileset, and no more than `GEOJSON_MAX` of them */
  | { mode: 'geojson'; count: number }
  /** columnar points: no tileset, more than `GEOJSON_MAX`, points only (by the record's exact counts) and no more than one response serves */
  | { mode: 'points'; count: number }
  /** indicator values joined to the admin boundaries */
  | { mode: 'choropleth'; indicators: RawIndicator[] }
  | { mode: 'none'; reason: NoMapReason; detail?: string }
export type NoMapReason = 'withdrawn' | 'unreleased' | 'needs-tiles' | 'no-geometry' | 'no-values' | 'unavailable'

/** Datasets the registry has hand-tuned presets for. */
const PRESET_DATASETS = new Set(realCatalogue('light').map((c) => c.dataset ?? c.id))
const PRESET_FEATURES = new Set(realCatalogue('light').filter((c) => c.presets.some((p) => p.source.kind === 'features')).map((c) => c.dataset ?? c.id))
const LOOK: Record<string, PreviewLook> = { features: 'features', boundaries: 'boundaries', indicator: 'choropleth', grid: 'grid' }
/** The look of a registry dataset's preview: that of its first preset, the one its map opens on. */
const PRESET_LOOK = new Map(realCatalogue('light').map((c) => [c.dataset ?? c.id, LOOK[c.presets[0]?.source.kind ?? ''] ?? 'features']))
/** The registry has hand-tuned presets for this dataset. */
export const registryHas = (id: string) => PRESET_DATASETS.has(id)
const presetPlan = (id: string): MapPlan => ({ mode: 'presets', features: PRESET_FEATURES.has(id), look: PRESET_LOOK.get(id) ?? 'features' })

/** The tiles catalogue as a query: small, read once, shared by the dataset page and the map. */
export const tilesQuery = () => queryOptions({ queryKey: ['tiles-catalogue'], queryFn: () => tilesets(), staleTime: Infinity, retry: 1 })

/** The indicators a choropleth is drawn from: those with admin levels, the ones without dimensions first, six at most. */
export const choroplethCandidates = (meta: DatasetMeta | undefined): RawIndicator[] =>
  meta?.kind === 'indicators' ? [...meta.indicators.filter((i) => levelsOf(i).some((l) => l > 0))].sort((a, b) => a.dims.length - b.dims.length).slice(0, 6) : []

/**
 * The plan for one dataset from its record (or the error reading it), the tiles catalogue and, for indicators,
 * where they actually have values (`covs`, by indicator: a level the release holds nothing on is not drawn).
 * Undefined while an input it needs is still loading.
 */
export function planOf(id: string, meta: DatasetMeta | undefined, error: unknown, tiles: TilesetInfo[] | undefined, registry = true, covs?: Record<string, IndicatorCoverage | undefined>): MapPlan | undefined {
  const gone = withdrawnReason(error)
  if (gone) return { mode: 'none', reason: 'withdrawn', detail: gone }
  if (!meta) {
    if (!error) return undefined
    // the engine is unreachable: the bundled sample map still has the registry's datasets
    return registry && PRESET_DATASETS.has(id) ? presetPlan(id) : { mode: 'none', reason: 'unavailable' }
  }
  if (registry && PRESET_DATASETS.has(id)) return presetPlan(id)
  if (meta.kind === 'boundaries') {
    if (!meta.current) return { mode: 'none', reason: 'unreleased' }
    if (!tiles) return undefined
    // the boundary tiles name the dataset each level layer comes from (adm1 … adm4)
    const levels = tiles.flatMap((t) => t.layers.filter((l) => (l.dataset ?? t.id) === id).map((l) => /^adm([0-4])$/.exec(l.id)?.[1])).filter((x): x is string => !!x).map(Number)
    return levels.length ? { mode: 'boundaries', levels: [...new Set(levels)].sort() } : { mode: 'none', reason: 'needs-tiles' }
  }
  if (meta.kind === 'features') {
    const n = meta.current?.row_count ?? 0
    if (!meta.current || n <= 0) return { mode: 'none', reason: 'unreleased' }
    if (!tiles) return undefined
    const layers = tiles.flatMap((t) => t.layers.filter((l) => (l.dataset ?? t.id) === id))
    if (layers.length) return { mode: 'tiles', count: layers.reduce((s, l) => s + (l.features ?? 0), 0) || n }
    if (n <= GEOJSON_MAX) return { mode: 'geojson', count: n }
    // a large dataset with no tileset: drawable as columnar points when its exact counts say it is points only
    const exact = exactOf([meta])
    return exact && routeOf(exact.all, false) === 'points' ? { mode: 'points', count: totalOf(exact.all) } : { mode: 'none', reason: 'needs-tiles' }
  }
  if (meta.kind === 'indicators') {
    const candidates = choroplethCandidates(meta)
    if (!candidates.length) return { mode: 'none', reason: meta.current ? 'no-geometry' : 'unreleased' }
    if (!covs) return undefined
    // declared levels the release holds nothing on draw an empty map: those indicators are left out
    const mapped = candidates.filter((i) => mappedLevels(i, covs[i.id]).length > 0)
    if (mapped.length) return { mode: 'choropleth', indicators: mapped }
    return { mode: 'none', reason: meta.current ? 'no-values' : 'unreleased' }
  }
  return { mode: 'none', reason: 'no-geometry' }
}

/** The plan, read from the engine (for code outside React). */
export async function mapPlan(id: string, registry = true): Promise<MapPlan> {
  const [m, tiles] = await Promise.all([datasetMeta(id).then((v) => ({ v, e: null }), (e: unknown) => ({ v: undefined, e })), tilesets().catch(() => [] as TilesetInfo[])])
  const inds = registry && PRESET_DATASETS.has(id) ? [] : choroplethCandidates(m.v)
  const covs = Object.fromEntries(await Promise.all(inds.map(async (i) => [i.id, await indicatorCoverage(i).catch(() => undefined)] as const)))
  return planOf(id, m.v, m.e, tiles, registry, covs) ?? { mode: 'none', reason: 'unavailable' }
}
export const drawable = (p: MapPlan | undefined) => !!p && p.mode !== 'none'
/**
 * What the dataset page's preview map first shows, or null when there is nothing to draw. Every drawable
 * dataset gets one, and it is the view the page opens on (10-map-composition.md §8).
 */
export function previewLook(p: MapPlan | undefined): PreviewLook | null {
  if (!p || p.mode === 'none') return null
  if (p.mode === 'presets') return p.look
  if (p.mode === 'boundaries') return 'boundaries'
  if (p.mode === 'choropleth') return 'choropleth'
  return 'features'
}

/* ---------------- default styles: features ---------------- */
const geomOf = (f: Feature): Geom | null => geomOfType(f.geometry?.type)
const RANK: Record<Geom, number> = { polygon: 0, line: 1, point: 2 }
/** One colour per layer when a dataset is split by kind, so the pieces read apart. */
const TONES = ['ldl.tone.orange', 'ldl.tone.blue', 'ldl.tone.violet', 'ldl.tone.teal', 'ldl.tone.green', 'ldl.tone.grey']
const DEFAULT_TONE: Record<Geom, string> = { point: 'ldl.tone.orange', line: 'ldl.tone.blue', polygon: 'ldl.tone.violet' }
const HEX = /^#[0-9a-f]{6}$/i
const plural = (n: number, one: string, many = `${one}s`) => `${n.toLocaleString('en')} ${n === 1 ? one : many}`
const humanize = (k: string) => k.replace(/_/g, ' ')

/**
 * The colour of a group of features: their own `color` when the data carries one per feature (a route's
 * livery), else one colour per `kind` when there are a few, else one tone.
 */
function colourOf(features: Feature[], kinds: string[], tone: string): string | FieldBinding {
  const own = new Map<string, string>()
  for (const f of features) {
    const c = f.properties?.color ?? f.properties?.colour
    const k = f.properties?.key
    if (typeof c === 'string' && HEX.test(c) && typeof k === 'string') own.set(k, c)
  }
  if (own.size > 1 && own.size <= 24 && own.size === features.length) return { field: 'key', scale: { type: 'categorical', mapping: Object.fromEntries(own) } }
  if (kinds.length > 1 && kinds.length <= 10) return { field: 'kind', scale: { type: 'categorical', ramp: 'ldl.cat.default' } }
  return tone
}

function featurePreset(id: string, title: string, g: Geom, features: Feature[], kinds: string[], opts: { split: boolean; tone: string; count: number; minzoom?: number }): Preset[] {
  const source: Source = { kind: 'features', dataset: id, ...(opts.split && kinds.length === 1 ? { featureKind: kinds[0] } : {}) }
  const colour = colourOf(features, opts.split ? [] : kinds, opts.tone)
  const name = opts.split ? `${title}: ${humanize(kinds[0])}` : title
  const base = { id: `auto:${id}:${g}${opts.split ? `:${kinds[0]}` : ''}`, label: opts.split ? humanize(kinds[0]) : { point: 'Points', line: 'Lines', polygon: 'Areas' }[g], name, source }
  const n = opts.count
  if (g === 'point') {
    const size = n > 20_000 ? 1.8 : n > 2_000 ? 2.4 : n > 300 ? 3 : 4
    const out: Preset[] = [{ ...base, hint: `${plural(n, 'point')}${opts.minzoom ? ` from zoom ${opts.minzoom}` : ''}${typeof colour === 'string' ? '' : ', coloured by kind'}`, type: 'point', style: { size, fill: colour, stroke: { color: 'ldl.tone.paper', width: n > 2_000 ? 0.5 : 1 } }, opacity: 0.95, ...(opts.minzoom ? { zoom: [opts.minzoom, 22] as [number, number] } : {}) }]
    // a few hundred named points read better named: from the zoom they stop crowding each other
    if (n <= 400 && features.some((f) => typeof f.properties?.name === 'string'))
      out.push({ ...base, id: `${base.id}:label`, label: 'Names', hint: 'Names, as you zoom in', type: 'label', name: `${name} (names)`, style: { label: { text: '{name}', size: 11 } }, zoom: [n <= 60 ? 7.5 : 10, 22] })
    return out
  }
  if (g === 'line') return [{ ...base, hint: `${plural(n, 'line')}${typeof colour === 'string' ? '' : ', coloured by kind'}`, type: 'line', style: { stroke: { color: colour, width: n > 20_000 ? 0.8 : n > 2_000 ? 1.2 : 2, 'x-casing': n <= 2_000 } }, opacity: 0.92 }]
  return [{ ...base, hint: `${plural(n, 'area')}${typeof colour === 'string' ? '' : ', filled by kind'}`, type: 'polygon', style: { fill: colour, stroke: { color: typeof colour === 'string' ? colour : 'ldl.tone.ink', width: 0.8 } }, opacity: 0.5 }]
}

/** The extent of a collection, for framing. */
function boundsOf(features: Feature[]): [number, number, number, number] | null {
  let w = Infinity, s = Infinity, e = -Infinity, n = -Infinity
  const walk = (c: unknown): void => {
    if (!Array.isArray(c)) return
    if (typeof c[0] === 'number') {
      const [x, y] = c as number[]
      if (x < w) w = x
      if (x > e) e = x
      if (y < s) s = y
      if (y > n) n = y
    } else for (const d of c) walk(d)
  }
  for (const f of features) if (f.geometry && 'coordinates' in f.geometry) walk(f.geometry.coordinates)
  return Number.isFinite(w) ? [w, s, e, n] : null
}

/**
 * Default presets for a feature dataset the registry does not describe: one layer per geometry (points over lines
 * over areas), split by `kind` where a dataset mixes geometries (stops and routes), coloured by kind or by the
 * features' own colour, points named when there are few. The engine's exact counts (`exact`) decide the
 * geometries, the kinds and each layer's count; a sample of the features gives the colours and names, and stands in
 * for the counts when an engine or a tileset build does not publish them.
 */
export async function featurePresets(id: string, title: string, count: number, tileset: TilesetInfo | null, exact: ExactGeometry | null = null): Promise<{ presets: Preset[]; bounds: [number, number, number, number] | null }> {
  // a dataset with no tileset and no more than GEOJSON_MAX features comes whole; otherwise a sample
  const whole = !tileset && count <= GEOJSON_MAX
  const fc: FeatureCollection = await featureSample(id, whole ? GEOJSON_MAX : 500).catch((e: unknown) => {
    // with exact counts the layers are known without it: only the colours and names are lost
    if (exact) return { type: 'FeatureCollection', features: [] }
    throw e
  })
  const features = fc.features ?? []
  // the sample's features by kind and geometry
  const seen = new Map<string, Feature[]>()
  const at = (k: string, g: Geom) => `${g}\u0000${k}`
  for (const f of features) {
    const g = geomOf(f)
    if (!g) continue
    const k = at(String(f.properties?.kind ?? ''), g)
    ;(seen.get(k) ?? seen.set(k, []).get(k)!).push(f)
  }
  // one group per kind and geometry it holds (a kind can hold two: a protected area drawn as a point and as areas)
  type Group = { k: string; g: Geom; n: number; features: Feature[] }
  const scale = (n: number) => (features.length ? Math.round((n / features.length) * count) : n)
  const groups: Group[] = exact
    ? Object.entries(exact.byKind).flatMap(([k, c]) => GEOMS.filter((g) => c[g] > 0).map((g) => ({ k, g, n: c[g], features: seen.get(at(k, g)) ?? [] })))
    : [...seen].map(([key, fs]) => {
        const [g, k] = key.split('\u0000') as [Geom, string]
        return { k, g, n: scale(fs.length), features: fs }
      })
  const geoms = (exact ? geomsIn(exact.all) : [...new Set(groups.map((v) => v.g))]).sort((a, b) => RANK[a] - RANK[b])
  const split = geoms.length > 1
  // the loaders' fallback when the engine's features cannot be read: a stop is a point even in a dataset of routes
  if (split) for (const v of groups) if (v.k && groups.every((w) => w.k !== v.k || w.g === 'point')) POINT_KINDS.add(v.k)
  const kinds = [...new Set(groups.map((v) => v.k))].filter(Boolean).sort()
  describeFeatureSet({ id, label: title, geometries: geoms, title: 'name', class: 'official', real: true, fields: [{ id: 'kind', label: 'Kind', kind: 'category', categories: kinds }] })
  const presets: Preset[] = []
  if (split) {
    // one layer per kind, each its own source, so each loads as the geometry it is
    const pieces = groups.filter((v) => v.k).sort((x, y) => RANK[x.g] - RANK[y.g] || x.k.localeCompare(y.k)).slice(0, 8)
    // stops beside their routes read as ink dots; the other pieces take a colour each
    pieces.forEach((v, i) => presets.push(...featurePreset(id, title, v.g, v.features, [v.k], { split: true, tone: v.g === 'point' && geoms.includes('line') ? 'ldl.tone.ink' : TONES[i % TONES.length], count: v.n })))
  }
  // a large point set whose plain layer draws from its tiles (`routeOf`) shows nothing below the tiles' minzoom:
  // there a cluster layer of all its points stands in, and hands over to the tiles' points at that zoom
  const n = exact ? totalOf(exact.all) : 0
  const clusters = !!exact && pointsOnly(exact.all) && n > 400 && n <= POINTS_MAX
  const minzoom = tileset ? Math.min(...tileset.layers.filter((l) => (l.dataset ?? tileset.id) === id).map((l) => l.minzoom ?? tileset.minzoom)) : 0
  const handOver = clusters && !!tileset && routeOf(exact!.all, true, { minzoom }) === 'tiles' ? minzoom : 0
  if (!split && geoms[0]) presets.push(...featurePreset(id, title, geoms[0], features, kinds, { split: false, tone: DEFAULT_TONE[geoms[0]], count: exact ? totalOf(exact.all) : count, minzoom: handOver || undefined }))
  const out = presets.map((p) => ({ ...p, visible: true }))
  if (handOver)
    // on at first: the zoomed-out view of a dense set (a dataset page's preview leaves it off; see DatasetMapPreview)
    out.push({ id: `auto:${id}:cluster`, label: 'Clustered', hint: `${plural(n, 'point')} in counts that split as you zoom, until zoom ${handOver}`, type: 'cluster', name: `${title} (clustered)`, source: { kind: 'features', dataset: id }, style: { radius: 44, fill: DEFAULT_TONE.point, aggregate: 'count' }, opacity: 0.95, zoom: [0, handOver], visible: true })
  else if (clusters)
    // a point set loaded whole anyway also clusters: one click away, off at first
    out.push({ id: `auto:${id}:cluster`, label: 'Clustered', hint: `${plural(n, 'point')}, counted as you zoom`, type: 'cluster', name: `${title} (clustered)`, source: { kind: 'features', dataset: id }, style: { radius: 44, fill: DEFAULT_TONE.point, aggregate: 'count' }, opacity: 0.95, visible: false })
  // framed on the tileset's extent, else on the features when they are all of them
  return { presets: out, bounds: tileset?.bounds ?? (whole ? boundsOf(features) : null) }
}

/* ---------------- default styles: indicators ---------------- */
const LEVEL = ['', 'province', 'district', 'DS division', 'GN division']
const LEVEL_CODE = ['ADM0', 'ADM1', 'ADM2', 'ADM3', 'ADM4']
/** A sequential ramp that suits the measure: shares blue, people violet, money orange, the rest teal. */
function rampFor(ind: RawIndicator): RampName {
  const u = `${ind.unit} ${ind.unit_label}`.toLowerCase()
  if (/%|percent|share/.test(u) || ind.measure_type === 'share') return 'ldl.seq.blue'
  if (/person|people|population/.test(u)) return 'ldl.seq.violet'
  if (/lkr|usd|rupee|price|currency/.test(u)) return 'ldl.seq.orange'
  return 'ldl.seq.teal'
}
/** The level a choropleth opens at: DS divisions where there are values, else the finest level up to them. */
const levelFor = (ind: RawIndicator, cov?: IndicatorCoverage) => {
  const l = mappedLevels(ind, cov)
  return l.includes(3) ? 3 : l.includes(2) ? 2 : l.includes(1) ? 1 : Math.max(...l)
}
/** One series of an indicator with dimensions: each dimension at its total, else at its first value. */
async function totalDims(ind: RawIndicator, level: number): Promise<Record<string, string> | undefined> {
  if (!ind.dims.length) return undefined
  const { combos } = dimensionChoices((await indicatorCoverage(ind))[level]?.periods ?? {})
  if (!combos.length) return undefined
  return combos.find((c) => Object.values(c).every((v) => /^(total|all|_t|_z)$/i.test(v))) ?? combos.find((c) => Object.values(c).some((v) => /^(total|all)$/i.test(v))) ?? combos[0]
}
async function indicatorPreset(ind: RawIndicator): Promise<Preset> {
  const level = levelFor(ind, await indicatorCoverage(ind).catch(() => undefined))
  const own = REAL_INDICATORS.find((m) => m.indicator === ind.id && m.levels.includes(level))
  if (own) return realChoropleth(own.id, level)
  const dims = await totalDims(ind, level).catch(() => undefined)
  const label = dims ? `${ind.label} (${Object.values(dims).map(humanize).join(', ')})` : ind.label
  const ramp = rampFor(ind)
  describeIndicator({ id: ind.id, indicator: ind.id, ...(dims ? { dims } : {}), label, short: label, unit: ind.unit_label === 'count' ? '' : ind.unit_label, ramp, periods: [], levels: levelsOf(ind).filter((l) => l > 0), description: '', dataset: ind.dataset_id, class: ind.class === 'official' ? 'official' : 'estimated', real: true })
  return {
    id: `auto:${ind.id}:${level}`,
    label: `By ${LEVEL[level]}`,
    hint: `${LEVEL_CODE[level]} choropleth`,
    type: 'choropleth',
    name: label,
    source: { kind: 'indicator', indicator: ind.id, ...(dims ? { dims } : {}), level, period: 'latest' },
    style: { fill: { field: 'value', scale: { type: 'quantile', classes: 5, ramp } }, stroke: level >= 4 ? { color: 'ldl.tone.paper', width: 0 } : { color: 'ldl.tone.paper', width: 0.3 }, uncertainty: 'off' },
    opacity: 0.9,
  }
}

/**
 * What "View on the map" opens for a dataset: its registry presets when the catalogue has them, else the
 * default presets its plan calls for. Null when it has nothing to draw.
 */
export async function datasetMapItem(id: string, catalogue: CatalogueItem[]): Promise<{ item: { title: string; summary: string; presets: Preset[] }; bounds: [number, number, number, number] | null } | null> {
  const item = catalogue.find((c) => (c.dataset ?? c.id) === id)
  // a registry dataset the map catalogue does not list (not published there) is drawn like any other
  const plan = await mapPlan(id, !!item)
  if (plan.mode === 'none') return null
  const hit = await tilesetOf(id)
  if (item) return { item, bounds: hit?.tileset.bounds ?? null }
  const meta = await datasetMeta(id)
  const head = { title: meta.title ?? id, summary: meta.description ?? '' }
  if (plan.mode === 'tiles' || plan.mode === 'geojson' || plan.mode === 'points') {
    // the exact counts: what the tiles hold, else the record's
    const exact = (hit ? exactOf(hit.layers) : null) ?? exactOf([meta])
    const { presets, bounds } = await featurePresets(id, head.title, plan.count, hit?.tileset ?? null, exact)
    return presets.length ? { item: { ...head, presets }, bounds } : null
  }
  if (plan.mode === 'boundaries') {
    // districts outlined and named first; the other levels are there to switch on
    const first = plan.levels.includes(2) ? 2 : plan.levels[0]
    const rest = plan.levels.filter((l) => l !== first && l > 0)
    const presets = [REAL_PRESET.boundaryLines(first), ...rest.map((l) => REAL_PRESET.boundaryLines(l)), ...[first, ...rest].filter((l) => l > 0 && l < 4).map((l) => REAL_PRESET.boundaryLabels(l))]
    return { item: { ...head, presets }, bounds: hit?.tileset.bounds ?? null }
  }
  if (plan.mode === 'choropleth') {
    // the indicators with no dimensions first: they draw as they are (the plan keeps that order)
    return { item: { ...head, presets: await Promise.all(plan.indicators.map(indicatorPreset)) }, bounds: null }
  }
  return null
}
