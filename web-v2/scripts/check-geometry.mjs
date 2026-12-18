import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import ts from 'typescript'

// Exercise how the map reads the engine's exact geometry counts (`geometry_types`, `geometry_types_by_kind` on
// the tiles catalogue's layers and the dataset record) and routes a feature query by them, without a browser or
// an engine.
const file = new URL('../src/api/real/geometry.ts', import.meta.url)
const js = ts.transpileModule(readFileSync(file, 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
}).outputText
const g = await import('data:text/javascript;base64,' + Buffer.from(js).toString('base64'))
// the other pure modules: type imports only, so they transpile and load alone
const load = async (path) => {
  const src = readFileSync(new URL(path, import.meta.url), 'utf8')
  const out = ts.transpileModule(src, { compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 } }).outputText
  return import('data:text/javascript;base64,' + Buffer.from(out).toString('base64'))
}
const registry = await load('../src/api/real/registry.ts')
const preview = await load('../src/features/dataset-map/previewView.ts')

const c = (point, line, polygon) => ({ point, line, polygon })
// the waterways: rivers, streams and canals are lines; tanks, lakes and lagoons are areas; split over two layers
const lines = { geometry_types: c(0, 13674, 0), geometry_types_by_kind: { river: c(0, 1849, 0), stream: c(0, 5380, 0), canal: c(0, 6445, 0) } }
const areas = { geometry_types: c(0, 0, 1937), geometry_types_by_kind: { reservoir: c(0, 0, 748), lake: c(0, 0, 885), lagoon: c(0, 0, 177), river_area: c(0, 0, 127) } }
const water = g.exactOf([lines, areas])
assert.deepEqual(water.all, c(0, 13674, 1937))
assert.deepEqual(g.geomsIn(water.all), ['polygon', 'line'])
assert.deepEqual(g.countsFor(water, 'reservoir'), c(0, 0, 748))
assert.deepEqual(g.countsFor(water, 'reservoir, river'), c(0, 1849, 748))
// exact: a kind the dataset does not hold counts nothing, so the query is small
assert.deepEqual(g.countsFor(water, 'glacier'), c(0, 0, 0))
assert.equal(g.routeOf(g.countsFor(water, 'glacier'), true), 'geojson')
assert.deepEqual(g.geometrySetOf(water), { geometries: ['polygon', 'line'], byKind: { river: ['line'], stream: ['line'], canal: ['line'], reservoir: ['polygon'], lake: ['polygon'], lagoon: ['polygon'], river_area: ['polygon'] } })

// absent counts (a tileset built before they were recorded, an older engine): no answer, the sample stands in
assert.equal(g.exactOf([]), null)
assert.equal(g.exactOf([null]), null)
assert.equal(g.exactOf([lines, { geometry_types: null }]), null)
assert.equal(g.exactOf([{}]), null)

// routing: small → GeoJSON; points only up to one response of columnar points; else tiles, or nothing untiled
const rail = g.exactOf([{ geometry_types: c(293, 1308, 0), geometry_types_by_kind: { rail: c(0, 1308, 0), station: c(261, 0, 0), halt: c(32, 0, 0) } }])
assert.equal(g.routeOf(rail.all, true), 'geojson')
assert.equal(g.routeOf(g.countsFor(rail, 'station,halt'), true), 'geojson')
// a large tiled point set (the Overture places: 89,124 points, tiles from zoom 10) draws from its tiles unless a
// cluster or heatmap needs every point; untiled, the columnar points are the only way to draw it
assert.equal(g.routeOf(c(89_124, 0, 0), true, { minzoom: 10 }), 'tiles')
assert.equal(g.routeOf(c(89_124, 0, 0), true), 'tiles')
assert.equal(g.routeOf(c(89_124, 0, 0), true, { whole: true, minzoom: 10 }), 'points')
assert.equal(g.routeOf(c(89_124, 0, 0), false), 'points')
assert.equal(g.routeOf(c(g.POINTS_MAX, 0, 0), false), 'points')
// a light one loads whole when its tiles show it at the island's zoom, not when they start zoomed in
assert.equal(g.routeOf(c(5484, 0, 0), true, { minzoom: 6 }), 'points')
assert.equal(g.routeOf(c(g.POINTS_EAGER_MAX, 0, 0), true, { minzoom: g.EAGER_MINZOOM }), 'points')
assert.equal(g.routeOf(c(g.POINTS_EAGER_MAX + 1, 0, 0), true, { minzoom: 6 }), 'tiles')
assert.equal(g.routeOf(c(4847, 0, 0), true, { minzoom: 9 }), 'tiles')
assert.equal(g.routeOf(c(4847, 0, 0), true, { whole: true, minzoom: 9 }), 'points')
// past one response of points, or with lines or areas, a cluster cannot have them whole either
assert.equal(g.routeOf(c(g.POINTS_MAX + 1, 0, 0), true, { whole: true }), 'tiles')
assert.equal(g.routeOf(c(3000, 1, 0), true, { whole: true }), 'tiles')
assert.equal(g.routeOf(c(g.POINTS_MAX + 1, 0, 0), true), 'tiles')
assert.equal(g.routeOf(c(g.POINTS_MAX + 1, 0, 0), false), 'none')
assert.equal(g.routeOf(c(3000, 1, 0), true), 'tiles')
assert.equal(g.routeOf(c(3000, 1, 0), false), 'none')
assert.equal(g.routeOf(c(0, 237_000, 0), true), 'tiles')
assert.equal(g.routeOf(c(g.GEOJSON_MAX, 0, 0), false), 'geojson')
assert.equal(g.routeOf(c(0, g.GEOJSON_MAX + 1, 0), false), 'none')
assert.equal(g.pointsOnly(c(0, 0, 0)), false)

// a hand-over cluster (`zoom: [0, z]`) stops where its dataset's plain points start: with no tileset (none built, or
// `/v2/tiles` unreachable) both load every point, and only the layers' own zooms keep them from drawing twice
// every preset that takes no argument but the theme (the others are boundary and indicator presets, not features)
const presets = Object.values(registry.REAL_PRESET).flatMap((make) => {
  try {
    return [make()]
  } catch {
    return []
  }
})
const handOvers = presets.filter((p) => p.type === 'cluster' && p.zoom && p.zoom[1] < 22)
assert.ok(handOvers.length >= 2, 'the Overture places and workplaces hand over')
for (const cl of handOvers) {
  const same = (p) => p.source.kind === 'features' && p.source.dataset === cl.source.dataset && p.source.featureKind === cl.source.featureKind
  const plain = presets.filter((p) => p.type === 'point' && same(p))
  assert.ok(plain.length, `${cl.id}: a plain point layer takes over`)
  for (const p of plain) assert.deepEqual(p.zoom, [cl.zoom[1], 22], `${p.id} starts where ${cl.id} stops`)
}

// the dataset page's preview: it opens where the data starts, never on an empty view
const island = { center: [80.72, 7.87], zoom: 6.7, bounds: [79.35, 5.75, 82.15, 10.0] }
const layer = (id, type, extra = {}) => ({ id, type, name: id, source: 's', visible: true, style: {}, ...extra })
const docOf = (layers, view = island) => ({ spec: 'ldl-map/1', title: 't', view, sources: {}, layers })
const close = (z, ll) => (v) => Math.abs(v.zoom - z) < 1e-9 && (!ll || (v.center[0] === ll[0] && v.center[1] === ll[1]))
// tiles from the island's zoom or lower (roads from 5, schools from 6), or none: the view stays as it is
const roads = docOf([layer('l', 'line')])
assert.equal(preview.previewView(roads, { minzoom: 5 }), roads)
assert.equal(preview.previewView(roads, null), roads)
assert.equal(preview.previewView(roads, { minzoom: 6.7 }), roads)
// parks and green space, areas from zoom 9 across the island: on their densest tile, a little past 9
const parks = preview.previewView(docOf([layer('l', 'polygon')]), { minzoom: 9, center: [79.837646, 6.937333] })
assert.ok(close(9 + preview.PAST_START, [79.837646, 6.937333])(parks.view))
assert.equal(parks.view.bounds, undefined)
// no centre from the TileJSON: Colombo
assert.ok(close(9.5, preview.COLOMBO)(preview.previewView(docOf([layer('l', 'polygon')]), { minzoom: 9 }).view))
// a local extent framed closer than the tiles start (the metro lines, tiles from 7): left as it is
const metro = docOf([layer('l', 'line')], { ...island, bounds: [79.846923, 6.712456, 79.999458, 7.101316] })
assert.ok(preview.fitZoom(metro.view.bounds) > 7)
assert.equal(preview.previewView(metro, { minzoom: 7 }), metro)
// a local extent framed further out than the tiles start: on the extent's centre
const town = docOf([layer('l', 'polygon')], { ...island, bounds: [80, 7, 81, 8] })
assert.ok(close(11.5, [80.5, 7.5])(preview.previewView(town, { minzoom: 11 }).view))
// the Overture places: the hand-over cluster is left off (no download of every point), the view opens at the
// tiles' points; a cluster with no hand-over (all zooms) stays as it is
const places = docOf([layer('pts', 'point', { zoom: [10, 22] }), layer('cl', 'cluster', { zoom: [0, 10] })])
const opened = preview.previewView(places, { minzoom: 10, center: [79.859619, 6.91552] })
assert.ok(close(10.5, [79.859619, 6.91552])(opened.view))
assert.deepEqual(opened.layers.map((l) => l.visible), [true, false])
assert.ok(close(10.5, preview.COLOMBO)(preview.previewView(places, null).view), 'no tileset: the hand-over alone opens it closer')
const always = docOf([layer('cl', 'cluster')])
assert.equal(preview.previewView(always, null), always)
// hand-over and tiles disagree: the later of the two
assert.ok(close(11.5)(preview.previewView(places, { minzoom: 11 }).view))
// inside a group too
const grouped = preview.previewView(docOf([{ id: 'g', type: 'group', name: 'g', visible: true, opacity: 1, collapsed: false, children: places.layers }]), null)
assert.equal(grouped.layers[0].children[1].visible, false)

console.log('check-geometry: ok')
