// A small map of one dataset for its page: the document "View on the map" opens (its layers, styles and
// extent), drawn by the workspace's own engine on the app's basemap. It is a picture, not a tool: it takes no
// pointer or keyboard input, and the link beside it opens the real map. Loaded on demand with MapLibre.
import { useQuery } from '@tanstack/react-query'
import type { PaddingOptions } from 'maplibre-gl'
import { useEffect, useMemo, useRef } from 'react'
import { catalogueQuery, datasetMapQuery } from '@/api/workspace'
import { MapCanvas } from '@/features/workspace/MapCanvas'
import { useBasemap, useLayerData } from '@/features/workspace/context'
import type { MapEngine } from '@/features/workspace/engine/MapEngine'
import { useTheme } from '@/lib/hooks'
import { isGroup, type LayerNode, type MapDocument } from '@/lib/map-spec'

const NO_PADDING: PaddingOptions = { top: 0, right: 0, bottom: 0, left: 0 }
const noop = () => {}

/** GN divisions are drawn from zoom 9: at the island's scale there is nothing to see, so they open on Colombo. */
const GN_VIEW: MapDocument['view'] = { center: [79.9, 6.92], zoom: 11.2 }

/**
 * A boundaries document with one admin level drawn: the dataset's own outline and name layers at that level
 * on, the others off. The document's base province outline stays, as on every preview.
 */
function atLevel(doc: MapDocument, level: number): MapDocument {
  const levelOf = (n: LayerNode): number | null => {
    if (isGroup(n)) return null
    const s = doc.sources[n.source]
    return s?.kind === 'boundaries' ? s.level : null
  }
  const walk = (nodes: LayerNode[], inGroup: boolean): LayerNode[] =>
    nodes.map((n) => (isGroup(n) ? { ...n, visible: true, children: walk(n.children, true) } : inGroup && levelOf(n) !== null ? { ...n, visible: levelOf(n) === level } : n))
  return { ...doc, layers: walk(doc.layers, false), view: level === 4 ? GN_VIEW : doc.view }
}

/** Where a close view of a dense dataset opens when its data covers the island: the densest city. */
const COLOMBO: [number, number] = [79.87, 6.92]
/**
 * A dense point set's zoomed-out view is a cluster (or heatmap) of every point that hands over to the tiles' own
 * points at some zoom (`zoom: [0, z]`). It would load every point, megabytes, for a picture: the preview leaves
 * it off and opens where the tiles' points start instead, on the data's own extent when it is local, else on
 * Colombo. The map ("View on the map") keeps it on.
 */
function closeUp(doc: MapDocument): MapDocument {
  let from = 0
  const walk = (nodes: LayerNode[]): LayerNode[] =>
    nodes.map((n) => {
      if (isGroup(n)) return { ...n, children: walk(n.children) }
      if (!n.visible || (n.type !== 'cluster' && n.type !== 'heatmap') || !n.zoom || n.zoom[1] >= 22) return n
      from = Math.max(from, n.zoom[1])
      return { ...n, visible: false }
    })
  const layers = walk(doc.layers)
  if (!from) return doc
  const b = doc.view.bounds
  const local = b && b[2] - b[0] < 1.6 && b[3] - b[1] < 2.6
  return { ...doc, layers, view: { center: local ? [(b[0] + b[2]) / 2, (b[1] + b[3]) / 2] : COLOMBO, zoom: from + 0.5 } }
}

export default function DatasetMapPreview({ id, boundaryLevel }: { id: string; boundaryLevel?: number }) {
  const [theme] = useTheme()
  const catalogue = useQuery(catalogueQuery(theme))
  const { data: base } = useQuery(datasetMapQuery(id, theme, catalogue.data))
  const doc = useMemo(() => (base && boundaryLevel !== undefined ? atLevel(base, boundaryLevel) : base && closeUp(base)), [base, boundaryLevel])
  // the frame keeps its size while the document loads; the parent's skeleton shows through until then.
  // GN divisions open on another view, which a mounted map does not take: the canvas starts again for it
  return doc ? <Canvas key={boundaryLevel === 4 ? 'gn' : 'island'} doc={doc} /> : null
}

function Canvas({ doc }: { doc: MapDocument }) {
  const [theme] = useTheme()
  const engine = useRef<MapEngine | null>(null)
  const tooltip = useRef<HTMLDivElement | null>(null)
  const { scheme, style } = useBasemap(doc, theme)
  const { data, relief } = useLayerData(doc, null, null)
  // the canvas leaves the tab order and the map its keyboard: only the attribution stays reachable
  useEffect(() => {
    const map = engine.current?.map
    if (!map) return
    map.keyboard.disable()
    map.getCanvas().tabIndex = -1
  }, [])
  return (
    <div className="pointer-events-none absolute inset-0 [&_.maplibregl-ctrl-attrib]:pointer-events-auto">
      <MapCanvas
        doc={doc}
        data={data}
        relief={relief}
        scheme={scheme}
        basemap={style}
        solo={null}
        padding={NO_PADDING}
        reducedMotion
        engine={engine}
        tooltipRef={tooltip}
        onHover={noop}
        onClick={noop}
        onView={noop}
        onCompiled={noop}
        initialView={doc.view}
      />
    </div>
  )
}
