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

console.log('check-geometry: ok')
