// A small map of one dataset for its page: the document "View on the map" opens (its layers, styles and
// extent), drawn by the workspace's own engine on the app's basemap. It is a picture, not a tool: it takes no
// pointer or keyboard input, and the link beside it opens the real map. Loaded on demand with MapLibre.
import { useQuery } from '@tanstack/react-query'
import type { PaddingOptions } from 'maplibre-gl'
import { useEffect, useMemo, useRef } from 'react'
import { previewTiles } from '@/api/real/layers'
import { catalogueQuery, datasetMapQuery } from '@/api/workspace'
import { MapCanvas } from '@/features/workspace/MapCanvas'
import { useBasemap, useLayerData } from '@/features/workspace/context'
import type { MapEngine } from '@/features/workspace/engine/MapEngine'
import { useTheme } from '@/lib/hooks'
import { isGroup, type LayerNode, type MapDocument } from '@/lib/map-spec'
import { previewView } from './previewView'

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

export default function DatasetMapPreview({ id, boundaryLevel }: { id: string; boundaryLevel?: number }) {
  const [theme] = useTheme()
  const catalogue = useQuery(catalogueQuery(theme))
  const { data: base } = useQuery(datasetMapQuery(id, theme, catalogue.data))
  // where the dataset's tiles start: a preview opens no further out (a failure opens it as the map would)
  const tiles = useQuery({ queryKey: ['preview-tiles', id], queryFn: () => previewTiles(id), enabled: boundaryLevel === undefined, staleTime: Infinity })
  const settled = boundaryLevel !== undefined || !tiles.isPending
  const doc = useMemo(() => (!base || !settled ? null : boundaryLevel !== undefined ? atLevel(base, boundaryLevel) : previewView(base, tiles.data)), [base, boundaryLevel, settled, tiles.data])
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
