// Where a dataset page's preview opens. Pure (type imports only), so `scripts/check-geometry.mjs` runs it without a
// browser.
import type { LayerNode, MapDocument } from '@/lib/map-spec'

/** Where a close view opens when the data covers the island and its tiles name no centre: the densest city. */
export const COLOMBO: [number, number] = [79.87, 6.92]
/** How far past the zoom the data starts the preview opens, so the first tiles are not at their sparsest. */
export const PAST_START = 0.5

/** An extent smaller than the island's: the dataset map frames it instead of opening on the island view. */
export const isLocal = (b: [number, number, number, number]): boolean => b[2] - b[0] < 1.6 && b[3] - b[1] < 2.6
/** About the zoom a view fitted to these bounds opens at, in a preview some 500 px across. */
export const fitZoom = (b: [number, number, number, number]): number => Math.log2(720 / Math.max(b[2] - b[0], b[3] - b[1], 1e-6))

/**
 * Where the dataset's tiles start (`minzoom`, the lowest of its layers) and, from their TileJSON, the centre of
 * their densest tile. Only for a dataset drawn from its tiles or with its tiles' minzoom (a light point set loaded
 * whole hides below it too); a small dataset that comes whole as GeoJSON draws at every zoom and passes none.
 */
export type PreviewTiles = { minzoom: number; center?: [number, number] }

/**
 * The preview's document. Two things can leave the opening view empty, and both open it closer:
 * - a dense point set's zoomed-out view is a cluster (or heatmap) of every point that hands over to the tiles' own
 *   points at some zoom (`zoom: [0, z]`). It would load every point, megabytes, for a picture: the preview leaves it
 *   off and opens where the tiles' points start;
 * - the dataset's tiles start above the zoom the view opens at (parks and green space from zoom 9 on an island view
 *   at 7): the preview opens where they start.
 * Either way it opens a little past that zoom, on the data's own extent when it is local, else on the tiles' densest
 * tile, else on Colombo. The map ("View on the map") keeps its own view and layers.
 */
export function previewView(doc: MapDocument, tiles?: PreviewTiles | null): MapDocument {
  let handOver = 0
  const walk = (nodes: LayerNode[]): LayerNode[] =>
    nodes.map((n) => {
      if (n.type === 'group') return { ...n, children: walk(n.children) }
      if (!n.visible || (n.type !== 'cluster' && n.type !== 'heatmap') || !n.zoom || n.zoom[1] >= 22) return n
      handOver = Math.max(handOver, n.zoom[1])
      return { ...n, visible: false }
    })
  const layers = walk(doc.layers)
  const b = doc.view.bounds
  const local = !!b && isLocal(b)
  const opens = local ? fitZoom(b) : doc.view.zoom
  const tilesFrom = tiles && tiles.minzoom > opens ? tiles.minzoom : 0
  const from = Math.max(handOver, tilesFrom)
  if (!from) return doc
  const center: [number, number] = local ? [(b[0] + b[2]) / 2, (b[1] + b[3]) / 2] : (tiles?.center ?? COLOMBO)
  return { ...doc, layers: handOver ? layers : doc.layers, view: { center, zoom: from + PAST_START } }
}
