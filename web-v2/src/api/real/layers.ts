// Layer data from the engine: the renderer never builds a data URL (ui-contract §4). It asks the app plane
// to resolve the document's sources (`POST /app/v1/maps/resolve`) and loads what each one resolved to:
// a frame joined to the admin tileset, value tiles, a raster-dem, GeoJSON, columnar points or vector tiles.
// Unavailable or denied live sources remain unavailable in the workspace.
import type { Feature, FeatureCollection } from 'geojson'
import { absoluteApiUrl, ApiProblem, apiAvailable, getAll, getAllFeatures, getBytes, getEnvelope, postJson, type Attribution } from '@/api/http'
import { featureMeta, GEOMS, geometriesOf, gridMeta, indicatorMeta, type AdminTiles, type DataClass, type FeaturesPayload, type Geom, type FieldMeta, type FrameColumn, type FramePayload, type LayerData } from '@/mocks/layers'
import { allLayers, LK_VIEW, type LayerNode, type MapDocument, type Source } from '@/lib/map-spec'
import { countsFor, exactOf, GEOJSON_MAX, geometrySetOf, geomsIn, routeOf, totalOf, type Counted, type ExactGeometry } from './geometry'
import { POINT_KINDS, REAL_GRIDS } from './registry'
import { datasetMeta, withdrawnReason, type DatasetMeta } from './series'
import { overviewSample } from './valueTiles'

export type FieldInfo = { id: string; label: string | { en: string }; type: 'number' | 'category' | 'string' | 'date'; unit?: string; measure_type?: string }
/** One source of a resolved document (ui-contract §4, with the WP-27/28 additions). */
export type ResolvedSource = {
  access: 'public' | 'granted' | 'denied'
  shape: 'frame' | 'boundaries' | 'values' | 'dem' | 'points' | 'tiles' | 'geojson' | 'inline' | 'external' | 'unavailable'
  class?: string
  dsv?: string
  versions?: { dataset: string; dsv: string }[]
  // frame / boundaries
  frame?: string
  by_zoom?: { frame: string; level: number; source_layer: string; zoom: number }[]
  tiles?: string
  tilejson?: string
  source_layer?: string
  centroids_layer?: string
  minzoom?: number
  maxzoom?: number
  // values
  values?: string
  layer?: string
  period?: string
  scale?: number
  offset?: number
  nodata?: number
  unit?: string
  reducer?: string
  stats?: { min: number; max: number; mean: number; n: number }
  categories?: Record<string, string>
  encoding?: string
  // features
  url?: string
  points?: string
  count?: number
  source_layers?: string[]
  fields?: FieldInfo[]
  /** (client) why the engine could not resolve this source, from the resolved document's `problems` */
  problem?: string
}
export type Notice = { code: string; text: string }
export type ResolveProblem = { path: string; code: string; hint?: Record<string, unknown> }
export type Resolved = { data_version: string | null; sources: Record<string, ResolvedSource>; attribution: Attribution[]; notices: Notice[]; problems: ResolveProblem[] }

/** Is this a source the engine serves (as opposed to the bundled sample data)? Its problems are then the user's to fix. */
export function engineSource(s: Source): boolean {
  // an indicator or a feature dataset the bundled samples do not name is the engine's, whether or not the
  // client has a hand-written description of it: every dataset the engine publishes can be drawn
  if (s.kind === 'indicator') {
    const m = indicatorMeta(s.indicator, s.dims)
    return !m || !!m.real
  }
  if (s.kind === 'grid') return s.grid === 'dem' || REAL_GRIDS.some((m) => m.id === s.grid)
  if (s.kind === 'features') {
    const m = featureMeta(s.dataset)
    return !m || !!m.real
  }
  return s.kind === 'boundaries'
}
/** Does this resolved source carry data the client can draw? */
export const servable = (r: ResolvedSource | undefined): r is ResolvedSource => !!r && r.access !== 'denied' && r.shape !== 'unavailable' && r.shape !== 'inline' && r.shape !== 'external'

/* ---------------- resolve ---------------- */
const LAYER_FOR: Record<string, string> = { indicator: 'choropleth', boundaries: 'line', features: 'point', grid: 'raster' }
/** The part of a document the resolver needs: its data sources, each with a layer of a kind it accepts. */
function resolvable(sources: Record<string, Source>, pin: MapDocument['pin']) {
  const keep = Object.entries(sources).filter(([, s]) => s.kind !== 'analysis')
  const doc = {
    spec: 'ldl-map/1',
    title: 'resolve',
    pin,
    view: { center: [80.7, 7.8], zoom: 7 },
    basemap: { style: 'ldl-auto' },
    sources: Object.fromEntries(keep),
    layers: keep.map(([id, s]) => ({ id: `r_${id}`, type: s.kind === 'grid' && s.grid === 'dem' ? 'hillshade' : LAYER_FOR[s.kind], name: id, source: id, visible: true, style: {} })),
  }
  return { doc, ids: keep.map(([id]) => id) }
}
const EMPTY_RESOLVED: Resolved = { data_version: null, sources: {}, attribution: [], notices: [], problems: [] }
/** A problem in words: the engine's reason, and the values it would have taken. */
function problemText(p: ResolveProblem): string {
  const h = (p.hint ?? {}) as { reason?: string; valid?: unknown }
  const valid = Array.isArray(h.valid) ? h.valid.join(', ') : ''
  return `${h.reason ?? p.code.toLowerCase().replace(/_/g, ' ')}${valid ? `; valid: ${valid}` : ''}`
}
async function post(doc: unknown): Promise<Resolved> {
  const { data: payload } = await postJson<{ resolved: Resolved }>('/app/v1/maps/resolve', doc)
  const r = payload.resolved
  // `/sources/{id}/…` names the source a problem belongs to
  for (const p of r.problems) {
    const id = /^\/sources\/([^/]+)/.exec(p.path)?.[1]
    if (id && r.sources[id]) r.sources[id] = { ...r.sources[id], problem: r.sources[id].problem ?? problemText(p) }
  }
  return r
}
/* ---------------- resolve on the public plane ---------------- */
/** One tileset of `GET /v2/tiles`: its layers and the dataset each carries. */
export type TilesetInfo = {
  id: string
  minzoom: number
  maxzoom: number
  bounds?: [number, number, number, number]
  /** each layer with the dataset it draws and its features counted exactly by geometry type (`Counted`), when the build recorded them */
  layers: ({ id: string; dataset?: string; features?: number; fields?: Record<string, string>; minzoom?: number; maxzoom?: number } & Counted)[]
}
let tilesetList: Promise<TilesetInfo[]> | null = null
/** `GET /v2/tiles` (every page of the collection), once per page load. */
export function tilesets(): Promise<TilesetInfo[]> {
  tilesetList ??= getAll<TilesetInfo>('/v2/tiles').then((r) => r.items)
  tilesetList.catch(() => (tilesetList = null))
  return tilesetList
}
/** The tileset that carries a dataset's features, and the layers that hold them. */
export async function tilesetOf(dataset: string): Promise<{ tileset: TilesetInfo; layers: TilesetInfo['layers'] } | null> {
  const list = await tilesets().catch(() => [])
  for (const t of list) {
    const layers = t.layers.filter((l) => (l.dataset ?? t.id) === dataset)
    if (layers.length) return { tileset: t, layers }
  }
  return null
}
/**
 * Where a dataset's tiles start, for its page's preview (`previewView`): the lowest minzoom of its layers and, when
 * that is past the island view, the centre of the densest tile from the TileJSON. Null for a dataset with no
 * tileset or one small enough to come whole as GeoJSON, which draws at every zoom.
 */
export async function previewTiles(dataset: string): Promise<{ minzoom: number; center?: [number, number] } | null> {
  const hit = await tilesetOf(dataset)
  if (!hit) return null
  const count = hit.layers.reduce((n, l) => n + (l.features ?? 0), 0)
  if (count && count <= GEOJSON_MAX) return null
  const minzoom = Math.min(...hit.layers.map((l) => l.minzoom ?? hit.tileset.minzoom))
  // tiles that start by the island view (`LK_VIEW`, where a dataset map opens) need no closer look, nor a centre
  if (minzoom <= LK_VIEW.zoom) return { minzoom }
  const tj = await getBytes(`/v2/tiles/${encodeURIComponent(hit.tileset.id)}.json`)
    .then((r) => r.json() as Promise<{ center?: number[] }>)
    .catch(() => null)
  const c = tj?.center
  return c && c.length >= 2 && Number.isFinite(c[0]) && Number.isFinite(c[1]) ? { minzoom, center: [c[0], c[1]] } : { minzoom }
}
/* ---------------- what geometries a dataset holds ---------------- */
/**
 * A dataset's exact geometry counts: from the layers of its tileset (what its tiles hold), else from its record
 * (the current version's features). Null when neither carries them; the sample below then stands in.
 */
export async function exactGeometry(dataset: string): Promise<ExactGeometry | null> {
  const hit = await tilesetOf(dataset)
  const tiled = hit ? exactOf(hit.layers) : null
  if (tiled) return tiled
  return exactOf([await datasetMeta(dataset).catch(() => null)])
}
/** The exact counts for routing a query: the record's (the current version, which `/features` and `/points` serve), else the tiles'. */
const routingCounts = (record: DatasetMeta | null, layers: TilesetInfo['layers']): ExactGeometry | null => exactOf([record]) ?? exactOf(layers)

const pages = new Map<string, Promise<FeatureCollection>>()
/** One page of `/v2/features` as GeoJSON, read once per page (by its URL): a failed read is tried again next time. */
function featurePage(url: string): Promise<FeatureCollection> {
  let p = pages.get(url)
  if (!p) {
    p = getBytes(url).then((r) => r.json() as Promise<FeatureCollection>)
    p.catch(() => pages.delete(url))
    pages.set(url, p)
  }
  return p
}
const featuresUrl = (dataset: string, q: string[]) => `/v2/features/${encodeURIComponent(dataset)}?${[...q, 'format=geojson'].join('&')}`
/**
 * The first features of a dataset (`/v2/features/{id}?limit=…&format=geojson`): what default styles read colours
 * and names from. The engine pages them by feature id, that is in the order they were loaded, so which kinds and
 * geometries they show depends on that order; the exact counts (`exactGeometry`) decide those, and the sample
 * does only where an engine or a tileset build does not carry them.
 */
export const featureSample = (dataset: string, limit = 500): Promise<FeatureCollection> => featurePage(featuresUrl(dataset, [`limit=${limit}`]))
export type GeometrySet = { geometries: Geom[]; byKind: Record<string, Geom[]> }
/**
 * The fallback when no exact counts are published: what geometries a dataset holds, in all and by `kind`, read
 * from a sample of its features. `kinds` the caller needs to know about: each one the sample does not show is
 * read on its own (one feature of it), so a filter on a rare kind is checked against that kind's own geometry.
 * Null when the features cannot be read (the registry's declaration stands in).
 */
export async function geometryProbe(dataset: string, kinds: string[] = []): Promise<GeometrySet | null> {
  const fc = await featureSample(dataset).catch(() => null)
  if (!fc) return null
  const g = geometriesOf(fc.features ?? [])
  if (!g.geometries.length) return null
  const missing = [...new Set(kinds)].filter((k) => k && !g.byKind[k])
  const more = await Promise.all(missing.map((k) => featurePage(featuresUrl(dataset, [`kind=${encodeURIComponent(k)}`, 'limit=1'])).catch(() => null)))
  const found = geometriesOf(more.flatMap((m) => m?.features ?? []))
  if (!found.geometries.length) return g
  return { geometries: GEOMS.filter((x) => g.geometries.includes(x) || found.geometries.includes(x)), byKind: { ...g.byKind, ...found.byKind } }
}
/** The kinds a source names (`featureKind` may list several). */
export const kindsOf = (featureKind: string | undefined): string[] => (featureKind ? featureKind.split(',').map((x) => x.trim()).filter(Boolean) : [])
/** The geometries of some kinds of a probed dataset; undefined when one of them is unknown. */
export function kindGeometries(set: GeometrySet, featureKind: string | undefined): Geom[] | undefined {
  const kinds = kindsOf(featureKind)
  if (!kinds.length) return set.geometries
  const out = new Set<Geom>()
  for (const k of kinds) {
    const g = set.byKind[k]
    if (!g) return undefined
    g.forEach((x) => out.add(x))
  }
  return GEOMS.filter((g) => out.has(g))
}

export { GEOJSON_MAX }
const enc = encodeURIComponent
const sizes = new Map<string, Promise<boolean>>()
/**
 * Whether a query of a dataset's features (the kinds a source asks for, within its unit) matches no more than
 * `GEOJSON_MAX`: the engine counts the kind, not the dataset. The columnar points answer it in JSON with their
 * `count` up to 2,000 rows (the rows come too: no cheaper request counts) and with 413 above. Read once per page;
 * a 413 is remembered as large, any other failure (5xx, 429, the network) answers large this time only.
 */
function smallQuery(dataset: string, q: string[]): Promise<boolean> {
  const url = `/v2/features/${enc(dataset)}/points?${[...q, 'format=json'].join('&')}`
  let p = sizes.get(url)
  if (!p) {
    p = getEnvelope<{ count?: number; lon?: unknown[] }>(url).then(
      (r) => (r.data.count ?? r.data.lon?.length ?? Infinity) <= GEOJSON_MAX,
      (e: unknown) => {
        if (!(e instanceof ApiProblem && e.status === 413)) sizes.delete(url)
        return false
      },
    )
    sizes.set(url, p)
  }
  return p
}
/**
 * The resolver's answer built from the public `/v2` plane, for an engine whose app plane (`/app/v1`, behind
 * `LANKA_APP_PLANE`) is off. It covers what `/v2` describes on its own: boundaries, indicator frames and
 * feature datasets, written as the app plane would write them. A feature source is routed by the engine's exact
 * counts of what it asks for (the dataset, or the kinds it names: the hospitals of a dataset of 24,888 amenities):
 * whole as GeoJSON when small, as columnar points when it is points only and within one response of them,
 * otherwise from the dataset's tileset, or not at all while it has none. A points-only dataset with a tileset loads
 * whole only for the sources in `whole` (drawn by a cluster or heatmap layer) or when it is light (`routeOf`); else
 * its points come from the tiles. Without the counts (an older engine) the
 * size decides alone and only tiles serve a large dataset. A withdrawn dataset resolves to `unavailable` with
 * the engine's reason. A source it cannot describe (a grid, a large dataset with no tileset), or whose description fails,
 * has no entry, and only that source falls back to the sample data.
 */
async function resolvePublic(sources: Record<string, Source>, whole: ReadonlySet<string>): Promise<Resolved> {
  const list = await tilesets().catch(() => [] as TilesetInfo[])
  const admin = list.find((t) => t.id === 'admin')
  const adminLayer = (level: number) => admin?.layers.find((l) => l.id === `adm${level}`)
  // each source on its own, all at once: a feature source may read its record, its tileset and a sample of its kind
  const one = async (id: string, s: Source): Promise<ResolvedSource | undefined> => {
    if (s.kind === 'boundaries' && admin && adminLayer(s.level)) {
      return { access: 'public', shape: 'boundaries', class: 'official', tiles: '/v2/tiles/admin/{z}/{x}/{y}.mvt', tilejson: '/v2/tiles/admin.json', source_layer: `adm${s.level}`, minzoom: adminLayer(s.level)?.minzoom ?? admin.minzoom, maxzoom: admin.maxzoom }
    } else if (s.kind === 'indicator' && admin && adminLayer(s.level) && engineSource(s)) {
      const ids = s.indicators?.length ? s.indicators : [s.indicator]
      const q = [`indicators=${enc(ids.join(','))}`, `level=${s.level}`]
      if (s.parent) q.push(`parent=${enc(s.parent)}`)
      if (typeof s.period === 'string' && s.period !== 'latest') q.push(`periods=${enc(s.period)}`)
      const dims = Object.entries(s.dims ?? {})
      if (dims.length) q.push(`dims=${enc(dims.map(([k, v]) => `${k}=${v}`).join(';'))}`)
      return { access: 'public', shape: 'frame', frame: `/v2/frame?${q.join('&')}`, tiles: '/v2/tiles/admin/{z}/{x}/{y}.mvt', tilejson: '/v2/tiles/admin.json', source_layer: `adm${s.level}`, centroids_layer: 'centroids', minzoom: adminLayer(s.level)?.minzoom ?? admin.minzoom, maxzoom: admin.maxzoom }
    } else if (s.kind === 'features') {
      if (!engineSource(s)) return undefined
      // the record says whether the dataset is withdrawn and how many features it has; both requests are cached
      const [hit, record] = await Promise.all([list.length ? tilesetOf(s.dataset) : null, datasetMeta(s.dataset).then((m) => ({ m, e: null }), (e: unknown) => ({ m: null, e }))])
      const gone = withdrawnReason(record.e)
      if (gone) {
        return { access: 'public', shape: 'unavailable', problem: gone }
      }
      const q: string[] = []
      if (s.featureKind) q.push(`kind=${enc(s.featureKind)}`)
      if (s.within) q.push(`within=${enc(s.within)}`)
      const asGeojson = (fields?: FieldInfo[], count?: number): ResolvedSource => ({ access: 'public', shape: 'geojson', url: `/v2/features/${enc(s.dataset)}?${[...q, `limit=${GEOJSON_MAX}`, 'format=geojson'].join('&')}`, ...(count !== undefined ? { count } : {}), ...(fields ? { fields } : {}) })
      // `kind` and `name` always; the declared fields the tiles carry (the points refuse any other)
      // `minzoom`: where the dataset's tiles start, so a plain point layer hides below it as the tiles would
      const asPoints = (fields: FieldInfo[], count: number, minzoom?: number): ResolvedSource => ({ access: 'public', shape: 'points', points: `/v2/features/${enc(s.dataset)}/points?${[`fields=${enc(['kind', 'name', ...fields.map((f) => f.id)].join(','))}`, ...q, 'format=arrow'].join('&')}`, ...(s.within ? {} : { count }), ...(minzoom ? { minzoom } : {}), fields })
      const exact = routingCounts(record.m, hit?.layers ?? [])
      const want = exact ? countsFor(exact, s.featureKind) : null
      if (!hit) {
        const n = record.m?.current?.row_count ?? 0
        if (want && n > 0) {
          // exact counts: small → GeoJSON, points only → columnar points, lines or polygons wait for tiles
          const route = routeOf(want, false, { whole: whole.has(id) })
          // within one unit the counts are an upper bound: the unit's own query may still be small
          if (route === 'none' && s.featureKind && s.within) return (await smallQuery(s.dataset, q)) ? asGeojson() : undefined
          return route === 'geojson' ? asGeojson(undefined, s.featureKind || s.within ? undefined : n) : route === 'points' ? asPoints([], totalOf(want)) : undefined
        }
        // no tileset: a small dataset still comes whole as GeoJSON; a large one waits for its tiles to be built
        const small = n > 0 && (n <= GEOJSON_MAX || (!!s.featureKind && (await smallQuery(s.dataset, q))))
        return small ? asGeojson(undefined, s.featureKind ? undefined : n) : undefined
      }
      const { tileset: t, layers } = hit
      const count = layers.reduce((n, l) => n + (l.features ?? 0), 0)
      const types = Object.assign({}, ...layers.map((l) => l.fields ?? {})) as Record<string, string>
      const fields: FieldInfo[] = Object.entries(types)
        .filter(([f]) => !['key', 'kind', 'name', 'feed'].includes(f) && (!s.fields || s.fields.includes(f)))
        .map(([f, type]) => ({ id: f, label: featureMeta(s.dataset)?.fields.find((x) => x.id === f)?.label ?? f.replace(/_/g, ' '), type: type === 'Number' ? 'number' : 'string' }))
      const tiles: ResolvedSource = { access: 'public', shape: 'tiles', tiles: `/v2/tiles/${t.id}/{z}/{x}/{y}.mvt`, tilejson: `/v2/tiles/${t.id}.json`, source_layers: layers.map((l) => l.id), minzoom: t.minzoom, maxzoom: t.maxzoom, count: s.featureKind ? undefined : count, fields }
      if (want) {
        // exact counts: small → GeoJSON (its own categories, nothing waits on a zoom level); points only →
        // columnar points, which cluster and filter whole, when a cluster or heatmap draws this source or when they
        // are light and their tiles start by the island's zoom (`routeOf`); else the tiles, loading nothing whole
        const minzoom = Math.min(...layers.map((l) => l.minzoom ?? t.minzoom))
        const drawnWhole = whole.has(id)
        const route = routeOf(want, true, { whole: drawnWhole, minzoom })
        if (route === 'geojson') return asGeojson(fields)
        // within one unit the counts are an upper bound: a kind's query there may still be small
        if (route === 'tiles' && s.featureKind && s.within && (await smallQuery(s.dataset, q))) return asGeojson(fields)
        // a cluster or a heatmap is the zoomed-out view: it keeps every point at every zoom
        return route === 'points' ? asPoints(fields.filter((f) => !STANDARD.has(f.id)), totalOf(want), drawnWhole ? undefined : minzoom) : tiles
      }
      // small enough to come whole: its own count, its own categories, and nothing waits on a zoom level
      if (count && count <= GEOJSON_MAX) return asGeojson(fields)
      // a kind of a large dataset (its hospitals) comes whole too when it is small, as the engine decides by the kind's own count
      if (s.featureKind && (await smallQuery(s.dataset, q))) return asGeojson(fields)
      return tiles
    }
    return undefined
  }
  const entries = Object.entries(sources)
  // one source that cannot be described has no entry: the others are not lost with it
  const resolved = await Promise.all(entries.map(([id, s]) => one(id, s).catch(() => undefined)))
  const out: Record<string, ResolvedSource> = {}
  entries.forEach(([id], i) => {
    if (resolved[i]) out[id] = resolved[i]
  })
  return { ...EMPTY_RESOLVED, sources: out }
}
/**
 * The sources a cluster or heatmap layer draws: they need every point, zoomed out too, so on the public plane a
 * large tiled point set loads whole for them and from its tiles for any other layer. Sorted, for the resolve key.
 */
export function wholeSources(layers: LayerNode[] | undefined): string[] {
  return [...new Set(allLayers(layers ?? []).filter((l) => l.type === 'cluster' || l.type === 'heatmap').map((l) => l.source))].sort()
}
/** Set once the engine has answered that it has no app plane: later documents go straight to `/v2`. */
let publicOnly = false

/**
 * Resolves the document's sources; null when the engine is unreachable.
 * One bad source must not cost the others: when the whole document is refused, each source is resolved alone.
 * An engine without the app plane answers 404, and the sources are resolved from `/v2` instead; `whole` names the
 * sources a cluster or heatmap draws (`wholeSources`), which only that public-plane resolution uses.
 */
export async function resolveSources(sources: Record<string, Source>, pin: MapDocument['pin'], whole: string[] = []): Promise<Resolved | null> {
  if (!(await apiAvailable())) return null
  const { doc, ids } = resolvable(sources, pin)
  if (!ids.length) return EMPTY_RESOLVED
  if (publicOnly) return resolvePublic(sources, new Set(whole))
  try {
    return await post(doc)
  } catch (e) {
    if (e instanceof ApiProblem && e.status === 404) {
      publicOnly = true
      return resolvePublic(sources, new Set(whole))
    }
    if (!(e instanceof ApiProblem) || e.status >= 500) return null
    const parts = await Promise.all(ids.map((id) => post(resolvable({ [id]: sources[id] }, pin).doc).catch(() => null)))
    const out: Resolved = { ...EMPTY_RESOLVED, sources: {}, attribution: [], notices: [], problems: [] }
    for (const p of parts) {
      if (!p) continue
      out.data_version ??= p.data_version
      Object.assign(out.sources, p.sources)
      for (const a of p.attribution) if (!out.attribution.some((b) => b.source_id === a.source_id)) out.attribution.push(a)
      for (const n of p.notices) if (!out.notices.some((m) => m.code === n.code)) out.notices.push(n)
      out.problems.push(...p.problems)
    }
    return out
  }
}
/** A stable key for the sources that resolution depends on, and which of them a cluster or heatmap draws whole. */
export const resolveKey = (sources: Record<string, Source>, pin: MapDocument['pin'], whole: string[] = []) =>
  JSON.stringify([pin, Object.entries(sources).filter(([, s]) => s.kind !== 'analysis').sort(([a], [b]) => a.localeCompare(b)), whole.filter((id) => sources[id]?.kind === 'features')])

/* ---------------- loaders ---------------- */
const EMPTY: FeatureCollection = { type: 'FeatureCollection', features: [] }
const classOf = (c: string | undefined, fallback: DataClass): DataClass => (c === 'official' ? 'official' : c === 'estimated' || c === 'derived' || c === 'third_party' ? (fallback === 'official' ? 'official' : 'estimated') : fallback)
type ServerColumn = { id: string; indicator: string; dims: Record<string, string>; period: string; unit: string; class: string; values: (number | null)[]; basis: string | number[] }
type ServerFrame = { support: { level: number; parent: string | null; n: number }; codes: string[]; columns: ServerColumn[] }

/**
 * Keeps one series per period. The frame URL carries the source's dims and the engine matches them (a
 * mismatch is a 400 naming the valid values), so what is left per period differs only in the dims the
 * source leaves open: the "total" one, else the first.
 */
function pickSeries(columns: ServerColumn[]): ServerColumn[] {
  const byPeriod = new Map<string, ServerColumn[]>()
  for (const c of columns) (byPeriod.get(c.period) ?? byPeriod.set(c.period, []).get(c.period)!).push(c)
  const out: ServerColumn[] = []
  for (const cols of byPeriod.values()) out.push(cols.find((c) => Object.values(c.dims ?? {}).some((v) => /^(total|all)$/i.test(v))) ?? cols[0])
  return out.sort((a, b) => a.period.localeCompare(b.period))
}

/** The admin tileset, from its TileJSON: the template and the zoom each `adm{n}` layer starts at. */
type TileJson = { tiles: string[]; minzoom: number; maxzoom: number; vector_layers: { id: string; minzoom?: number; maxzoom?: number }[] }
let tilejson: Promise<TileJson> | null = null
export async function adminTiles(level: number, parent?: string): Promise<AdminTiles> {
  tilejson ??= getBytes('/v2/tiles/admin.json').then((r) => r.json() as Promise<TileJson>)
  tilejson.catch(() => (tilejson = null))
  const t = await tilejson
  const layer = t.vector_layers.find((l) => l.id === `adm${level}`)
  return { tiles: [absoluteApiUrl(t.tiles[0])], minzoom: layer?.minzoom ?? t.minzoom, maxzoom: layer?.maxzoom ?? t.maxzoom, sourceLayer: `adm${level}`, centroidsLayer: 'centroids', level, parent }
}

/** The admin levels the tileset carries, and the zoom each starts at: `{ 1: 0, 2: 0, 3: 5, 4: 9 }`. */
export async function adminLevels(): Promise<Record<number, number>> {
  tilejson ??= getBytes('/v2/tiles/admin.json').then((r) => r.json() as Promise<TileJson>)
  tilejson.catch(() => (tilejson = null))
  const t = await tilejson
  const out: Record<number, number> = {}
  for (const l of t.vector_layers) {
    const m = /^adm(\d)$/.exec(l.id)
    if (m) out[Number(m[1])] = l.minzoom ?? t.minzoom
  }
  return out
}

async function frame(source: Extract<Source, { kind: 'indicator' }>, r: ResolvedSource): Promise<FramePayload> {
  const { data: f } = await getEnvelope<ServerFrame>(r.frame!)
  const ids = source.indicators?.length ? source.indicators : [source.indicator]
  const metas = ids.map((id) => indicatorMeta(id, source.dims))
  const columns: FrameColumn[] = []
  ids.forEach((id, k) => {
    const m = metas[k]
    for (const c of pickSeries(f.columns.filter((c) => c.indicator === id))) {
      const estimated = c.basis === 'estimated' || c.basis === 'forecast'
      columns.push({ id: c.id, indicator: id, period: c.period, unit: m?.unit ?? c.unit, label: m?.label ?? id, class: classOf(c.class, m?.class ?? 'official'), values: c.values, ...(estimated ? { basis: c.values.map(() => 'estimated' as const) } : {}) })
    }
  })
  const level = f.support.level
  return {
    kind: 'frame',
    origin: 'api',
    support: { scheme: 'admin', level, parent: f.support.parent ?? undefined, n: f.codes.length },
    codes: f.codes,
    // names come with the boundary tiles (`name_en`); the analysis panel looks them up when it needs them
    names: [],
    columns,
    geometry: EMPTY,
    centroids: [],
    fields: metas.length === 1 ? [{ id: 'value', label: metas[0]?.label ?? ids[0], kind: 'number', unit: metas[0]?.unit }] : ids.map((id, k) => ({ id, label: metas[k]?.label ?? id, kind: 'number' as const, unit: metas[k]?.unit })),
    // the tileset carries a level from its own zoom (the resolver's `minzoom`: `adm3` from z5, `adm4` from z9): nothing is drawn, or fetched, below it
    tiles: { tiles: [absoluteApiUrl(r.tiles!)], minzoom: r.minzoom ?? 0, maxzoom: r.maxzoom ?? 12, sourceLayer: r.source_layer ?? `adm${level}`, centroidsLayer: r.centroids_layer ?? 'centroids', level, parent: source.parent },
  }
}

/** What the registry declares a dataset (or one of its kinds) to hold: the fallback when the engine's features cannot be read. */
const declared = (dataset: string, kind: string | undefined): Geom[] => (kind && kind.split(',').every((k) => POINT_KINDS.has(k.trim())) ? ['point'] : (featureMeta(dataset)?.geometries ?? GEOMS))
/** The geometries of a loaded collection: exactly what it holds, by kind too. */
function geometriesIn(source: Extract<Source, { kind: 'features' }>, collection: FeatureCollection): Pick<FeaturesPayload, 'geometries' | 'byKind'> {
  const g = geometriesOf(collection.features)
  return g.geometries.length ? g : { geometries: declared(source.dataset, source.featureKind) }
}
/**
 * The geometries of a tiled source, which has no collection to read them from: the engine's exact counts (those of
 * the kinds the source asks for, and each kind's for the filters of its layers), else a sample of the dataset.
 */
async function geometriesTiled(source: Extract<Source, { kind: 'features' }>): Promise<Pick<FeaturesPayload, 'geometries' | 'byKind'>> {
  const exact = await exactGeometry(source.dataset)
  if (exact) {
    const own = geomsIn(countsFor(exact, source.featureKind))
    return { geometries: own.length ? own : declared(source.dataset, source.featureKind), byKind: geometrySetOf(exact).byKind }
  }
  // no counts published: the kinds its filters can name, those the registry declares and those the source asks for
  const declaredKinds = featureMeta(source.dataset)?.fields.find((f) => f.id === 'kind')?.categories ?? []
  const probe = await geometryProbe(source.dataset, [...declaredKinds, ...kindsOf(source.featureKind)])
  const own = probe ? kindGeometries(probe, source.featureKind) : undefined
  return { geometries: own?.length ? own : declared(source.dataset, source.featureKind), ...(probe ? { byKind: probe.byKind } : {}) }
}
function fieldsOf(dataset: string, info: FieldInfo[] | undefined, collection?: FeatureCollection): FieldMeta[] {
  const meta = featureMeta(dataset)
  const out: FieldMeta[] = []
  const kind = meta?.fields.find((f) => f.id === 'kind')
  const seen = collection ? [...new Set(collection.features.map((f) => String(f.properties?.kind ?? '')).filter(Boolean))].sort() : null
  out.push({ id: 'kind', label: 'Kind', kind: 'category', categories: seen?.length ? (kind?.categories?.filter((c) => seen.includes(c)).concat(seen.filter((c) => !kind?.categories?.includes(c))) ?? seen) : kind?.categories })
  for (const f of info ?? []) {
    if (f.id === 'kind' || f.id === 'name') continue
    const label = typeof f.label === 'string' ? f.label : f.label.en
    if (f.type === 'number') {
      const vals = collection?.features.map((x) => Number(x.properties?.[f.id])).filter(Number.isFinite) ?? []
      if (collection && !vals.length) continue
      out.push({ id: f.id, label: label.replace(/^./, (c) => c.toUpperCase()), kind: 'number', unit: f.unit && !f.unit.startsWith('{') ? f.unit : undefined, domain: vals.length ? [Math.min(...vals), Math.max(...vals)] : undefined })
    } else if ((f.type === 'category' || f.type === 'string') && collection) {
      // a text field with a handful of values (a route, a direction, a zone type) is a category: it can colour, filter and split a layer
      const c = [...new Set(collection.features.map((x) => x.properties?.[f.id]).filter((v): v is string => typeof v === 'string' && v !== ''))].sort()
      if (c.length > 1 && c.length <= 24) out.push({ id: f.id, label: label.replace(/^./, (x) => x.toUpperCase()), kind: 'category', categories: c })
    }
  }
  // from tiles there is no collection to count: the categories the registry declares stand in
  for (const f of meta?.fields ?? []) if (f.kind === 'category' && f.id !== 'kind' && !out.some((o) => o.id === f.id) && !collection) out.push(f)
  return out
}

/** The text fields of a source that are not fields of the layer (too many values to colour or split by): shown on hover only. */
function detailsOf(info: FieldInfo[] | undefined, fields: FieldMeta[]): FeaturesPayload['details'] {
  const out = (info ?? [])
    .filter((f) => (f.type === 'string' || f.type === 'category') && !STANDARD.has(f.id) && !fields.some((x) => x.id === f.id))
    .map((f) => ({ id: f.id, label: (typeof f.label === 'string' ? f.label : f.label.en).replace(/^./, (c) => c.toUpperCase()) }))
  return out.length ? out : undefined
}

/** Properties every feature carries (identity, names, the containing unit): not fields of the data. */
const STANDARD = new Set(['key', 'kind', 'name', 'name_si', 'name_ta', 'unit', 'unit_match', 'cell_id', 'rep', 'flags', 'feed', 'color', 'colour'])
/** The fields of a collection with no tileset to describe them: each property, typed by its values. */
function fieldsFromCollection(fc: FeatureCollection): FieldInfo[] {
  const types = new Map<string, FieldInfo['type']>()
  for (const f of fc.features.slice(0, 500))
    for (const [k, v] of Object.entries(f.properties ?? {})) {
      if (STANDARD.has(k) || v === null || v === undefined || typeof v === 'object') continue
      if (!types.has(k) || types.get(k) === 'number') types.set(k, typeof v === 'number' ? 'number' : 'string')
    }
  return [...types].map(([id, type]) => ({ id, label: id.replace(/_/g, ' '), type }))
}

async function geojson(source: Extract<Source, { kind: 'features' }>, r: ResolvedSource): Promise<FeaturesPayload> {
  // `format=geojson` is a bare FeatureCollection, not an envelope; its properties are flat (`key, kind, name, …fields`)
  const features = await getAllFeatures<FeatureCollection['features'][number]>(r.url!)
  const collection: FeatureCollection = { type: 'FeatureCollection', features: features.map((f) => ({ ...f, id: (f.properties?.key as string | undefined) ?? f.id })) }
  const meta = featureMeta(source.dataset)
  const info = r.fields ?? fieldsFromCollection(collection)
  const fields = fieldsOf(source.dataset, info, collection)
  return { kind: 'features', origin: 'api', ...geometriesIn(source, collection), collection, fields, details: detailsOf(info, fields), title: 'name', class: meta?.class ?? 'official', count: r.count ?? collection.features.length }
}

/** `…/points?format=arrow` as features: lon/lat Float32, key Utf8, then the fields. Apache Arrow loads with the first such layer. */
async function pointCollection(url: string): Promise<FeatureCollection> {
  const [{ tableFromIPC }, res] = await Promise.all([import('apache-arrow'), getBytes(url)])
  const table = tableFromIPC(new Uint8Array(await res.arrayBuffer()))
  const lon = table.getChild('lon')!.toArray() as Float32Array
  const lat = table.getChild('lat')!.toArray() as Float32Array
  const key = table.getChild('key')!
  const names = table.schema.fields.map((f) => f.name).filter((n) => n !== 'lon' && n !== 'lat' && n !== 'key')
  const cols = names.map((n) => [n, table.getChild(n)!] as const)
  const at6 = (x: number) => Math.round(x * 1e6) / 1e6
  const features: Feature[] = new Array(table.numRows)
  for (let i = 0; i < table.numRows; i++) {
    const properties: Record<string, unknown> = { key: key.get(i) }
    for (const [n, c] of cols) properties[n] = c.get(i)
    features[i] = { type: 'Feature', id: String(properties.key), properties, geometry: { type: 'Point', coordinates: [at6(lon[i]), at6(lat[i])] } }
  }
  return { type: 'FeatureCollection', features }
}
/**
 * The points of a URL, read and built once: a plain point layer (which hides below the tiles' minzoom) and a
 * cluster of the same query load as two layer-data entries but share one fetch and one collection. The last four
 * URLs read are kept, first in first out, whether or not a layer still draws them: an entry is dropped only when a
 * fifth URL is read, so up to four sets of points (the largest about 89,000) stay in memory. A failure is read again
 * next time.
 */
const pointSets = new Map<string, Promise<FeatureCollection>>()
function pointsOnce(url: string): Promise<FeatureCollection> {
  let p = pointSets.get(url)
  if (!p) {
    p = pointCollection(url)
    p.catch(() => pointSets.delete(url))
    pointSets.set(url, p)
    while (pointSets.size > 4) pointSets.delete(pointSets.keys().next().value!)
  }
  return p
}
async function points(source: Extract<Source, { kind: 'features' }>, r: ResolvedSource): Promise<FeaturesPayload> {
  const collection = await pointsOnce(r.points!)
  const features = collection.features
  const meta = featureMeta(source.dataset)
  const fields = fieldsOf(source.dataset, r.fields, collection)
  return { kind: 'features', origin: 'api', geometries: ['point'], collection, fields, details: detailsOf(r.fields, fields), title: 'name', class: meta?.class ?? 'official', count: r.count ?? features.length, ...(r.minzoom ? { minzoom: r.minzoom } : {}) }
}

async function vectorTiles(source: Extract<Source, { kind: 'features' }>, r: ResolvedSource): Promise<FeaturesPayload> {
  const meta = featureMeta(source.dataset)
  const fields = fieldsOf(source.dataset, r.fields)
  return {
    kind: 'features',
    origin: 'api',
    ...(await geometriesTiled(source)),
    collection: EMPTY,
    fields,
    details: detailsOf(r.fields, fields),
    title: 'name',
    class: meta?.class ?? 'official',
    count: r.count,
    tiles: { tiles: [absoluteApiUrl(r.tiles!)], minzoom: r.minzoom ?? 0, maxzoom: r.maxzoom ?? 14, sourceLayer: r.source_layers?.[0] ?? source.dataset, ...(source.featureKind ? { filter: ['in', ['get', 'kind'], ['literal', kindsOf(source.featureKind)]] } : {}) },
  }
}

/** Loads what a source resolved to, in the payload shape the compiler takes. */
export async function loadResolved(source: Source, r: ResolvedSource): Promise<LayerData> {
  switch (r.shape) {
    case 'frame':
      if (source.kind !== 'indicator') break
      return frame(source, r.frame ? r : { ...r, frame: r.by_zoom?.[r.by_zoom.length - 1]?.frame, source_layer: r.by_zoom?.[r.by_zoom.length - 1]?.source_layer })
    case 'boundaries':
      if (source.kind !== 'boundaries') break
      return { kind: 'boundaries', origin: 'api', level: source.level, collection: EMPTY, centroids: { type: 'FeatureCollection', features: [] }, tiles: { tiles: [absoluteApiUrl(r.tiles!)], minzoom: r.minzoom ?? 0, maxzoom: r.maxzoom ?? 12, sourceLayer: r.source_layer ?? `adm${source.level}`, centroidsLayer: 'centroids', level: source.level, parent: source.parent } }
    case 'values': {
      if (source.kind !== 'grid') break
      const codec = { scale: r.scale ?? 1, offset: r.offset ?? 0, nodata: r.nodata ?? 65535 }
      const template = absoluteApiUrl(r.values!)
      const sample = await overviewSample(template, codec)
      const meta = gridMeta(source.grid) ?? gridMeta(r.layer ?? '')
      let lo = Infinity, hi = -Infinity
      for (const v of sample) {
        if (v < lo) lo = v
        if (v > hi) hi = v
      }
      return {
        kind: 'values',
        origin: 'api',
        id: r.layer ?? source.grid,
        unit: meta?.unit ?? r.unit ?? '',
        label: meta?.label ?? r.layer ?? source.grid,
        period: r.period ?? 'latest',
        domain: Number.isFinite(lo) ? [lo, hi] : [r.stats?.min ?? 0, r.stats?.max ?? 1],
        class: meta?.class ?? 'estimated',
        values: { template, ...codec, minzoom: r.minzoom ?? 5, maxzoom: r.maxzoom ?? 11, reducer: r.reducer, categories: r.categories },
        sample,
      }
    }
    case 'dem':
      return { kind: 'dem', origin: 'api', tiles: [absoluteApiUrl(r.tiles!)], minzoom: r.minzoom ?? 5, maxzoom: r.maxzoom ?? 11, encoding: r.encoding === 'mapbox' ? 'mapbox' : 'terrarium' }
    case 'geojson':
      if (source.kind === 'features') return geojson(source, r)
      break
    case 'points':
      if (source.kind === 'features') return points(source, r)
      break
    case 'tiles':
      if (source.kind === 'features') return vectorTiles(source, r)
      break
  }
  throw new Error(`Cannot draw a ${r.shape} source of kind ${source.kind}`)
}
/** What identifies the bytes of a resolved source: its URLs, not its style. */
export const resolvedKey = (r: ResolvedSource) => [r.shape, r.frame ?? r.values ?? r.points ?? r.url ?? r.tiles ?? '', r.source_layer ?? r.source_layers?.join() ?? '', r.dsv ?? '', ...(r.shape === 'points' ? [r.minzoom ?? 0] : [])]
