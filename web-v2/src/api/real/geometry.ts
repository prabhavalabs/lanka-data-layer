// Which geometries a feature dataset holds, and how many of each, from the engine's exact counts: the tiles
// catalogue's layers and the dataset record both carry `geometry_types` (features by point, line and polygon,
// `Multi*` folded into its base type) and `geometry_types_by_kind` (the same by `kind`). Pure: no requests, so
// scripts/check-geometry.mjs exercises it without a browser or an engine.
import type { Geom } from '@/mocks/layers'

/** Features by geometry type. */
export type GeomCounts = { point: number; line: number; polygon: number }
/** A dataset's exact counts, in all and by kind. */
export type ExactGeometry = { all: GeomCounts; byKind: Record<string, GeomCounts> }
/** What carries the counts: a layer of `GET /v2/tiles`, or the record of `GET /v2/datasets/{id}` (null there for a dataset with no features). */
export type Counted = { geometry_types?: GeomCounts | null; geometry_types_by_kind?: Record<string, GeomCounts> | null }

/** Areas under lines under points (the order of `GEOMS`, kept here so this module has no runtime imports). */
const ORDER: Geom[] = ['polygon', 'line', 'point']
const ZERO: GeomCounts = { point: 0, line: 0, polygon: 0 }
const plus = (a: GeomCounts, b: Partial<GeomCounts>): GeomCounts => ({ point: a.point + (b.point ?? 0), line: a.line + (b.line ?? 0), polygon: a.polygon + (b.polygon ?? 0) })

/** The engine's own threshold (lanka-mapdoc `GEOJSON_MAX`): a query this small comes whole as GeoJSON. */
export const GEOJSON_MAX = 2000
/** The most rows the columnar points serve in one response (lanka-server `MAX_POINTS`; more is 413). */
export const POINTS_MAX = 250_000

export const totalOf = (c: GeomCounts): number => c.point + c.line + c.polygon
/** The geometries present, areas first. */
export const geomsIn = (c: GeomCounts): Geom[] => ORDER.filter((g) => c[g] > 0)
/** Points and nothing else. */
export const pointsOnly = (c: GeomCounts): boolean => c.point > 0 && c.line === 0 && c.polygon === 0

/**
 * The counts of some parts summed: the layers of a tileset that carry one dataset, or a dataset record alone.
 * Null when there is none, or one lacks the counts (a tileset built before the engine recorded them, an engine
 * that predates them): the caller then falls back on a sample of the features.
 */
export function exactOf(parts: (Counted | null | undefined)[]): ExactGeometry | null {
  if (!parts.length || parts.some((p) => !p?.geometry_types)) return null
  let all = ZERO
  const byKind: Record<string, GeomCounts> = {}
  for (const p of parts as Counted[]) {
    all = plus(all, p.geometry_types!)
    for (const [k, c] of Object.entries(p.geometry_types_by_kind ?? {})) byKind[k] = plus(byKind[k] ?? ZERO, c)
  }
  return { all, byKind }
}

/** The kinds a source names (`featureKind` may list several, comma-separated). */
const kindList = (featureKind: string | undefined): string[] => [...new Set((featureKind ?? '').split(',').map((k) => k.trim()).filter(Boolean))]

/** The counts of the kinds a source asks for, or of the whole dataset. A kind the dataset does not hold counts nothing: the counts are exact. */
export function countsFor(g: ExactGeometry, featureKind?: string): GeomCounts {
  const kinds = kindList(featureKind)
  return kinds.length ? kinds.reduce((s, k) => plus(s, g.byKind[k] ?? ZERO), ZERO) : g.all
}

/** The counts as the geometry sets the loaders and the compiler take: every geometry, and each kind's. */
export function geometrySetOf(g: ExactGeometry): { geometries: Geom[]; byKind: Record<string, Geom[]> } {
  const byKind: Record<string, Geom[]> = {}
  for (const [k, c] of Object.entries(g.byKind)) {
    const gs = geomsIn(c)
    if (gs.length) byKind[k] = gs
  }
  return { geometries: geomsIn(g.all), byKind }
}

/**
 * The most points a tiled dataset loads whole when no layer needs it whole: past this, or when its tiles start
 * zoomed in (`EAGER_MINZOOM`), its points come from the tiles and only a cluster or heatmap layer loads them all.
 */
export const POINTS_EAGER_MAX = 25_000
/** The deepest tile minzoom at which a tiled point set still loads whole unasked: its tiles show it at the island's zoom. */
export const EAGER_MINZOOM = 8

/** How the public plane serves a feature query it has exact counts for. */
export type FeatureRoute = 'geojson' | 'points' | 'tiles' | 'none'
/** What else decides a route: whether a layer draws the source whole (a cluster, a heatmap), and the zoom its tiles start at. */
export type RouteOptions = { whole?: boolean; minzoom?: number }
/**
 * Whole as GeoJSON when it is small; as columnar points when it is points only and within what one response
 * serves; else from the dataset's tileset, or not at all while it has none (lines and polygons need tiles).
 *
 * A points-only dataset that has a tileset loads whole only when a cluster or heatmap layer draws it (they need
 * every point, zoomed out too) or when it is light: no more than `POINTS_EAGER_MAX` points whose tiles start by
 * `EAGER_MINZOOM`. Otherwise its points come from the tiles, so a dataset page or a plain point layer never pulls
 * megabytes of points it would hide below the tiles' minzoom. This differs from the engine's resolver
 * (lanka-mapdoc `feature_shape`, which serves points before tiles and does not see the layers): the public plane is
 * what production runs, with the app plane off.
 *
 * The counts may be an upper bound (a source within one unit): every route stays safe.
 */
export function routeOf(c: GeomCounts, tiled: boolean, opts: RouteOptions = {}): FeatureRoute {
  const n = totalOf(c)
  if (n <= GEOJSON_MAX) return 'geojson'
  if (pointsOnly(c) && n <= POINTS_MAX && (!tiled || opts.whole || (n <= POINTS_EAGER_MAX && (opts.minzoom ?? 0) <= EAGER_MINZOOM))) return 'points'
  return tiled ? 'tiles' : 'none'
}
