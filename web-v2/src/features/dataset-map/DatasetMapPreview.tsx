// A small map of one dataset for its page: the document "View on the map" opens (its layers, styles and
// extent), drawn by the workspace's own engine on the app's basemap. It is a picture, not a tool: it takes no
// pointer or keyboard input, and the link beside it opens the real map. Loaded on demand with MapLibre.
import { useQuery } from '@tanstack/react-query'
import type { PaddingOptions } from 'maplibre-gl'
import { useEffect, useRef } from 'react'
import { catalogueQuery, datasetMapQuery } from '@/api/workspace'
import { MapCanvas } from '@/features/workspace/MapCanvas'
import { useBasemap, useLayerData } from '@/features/workspace/context'
import type { MapEngine } from '@/features/workspace/engine/MapEngine'
import { useTheme } from '@/lib/hooks'
import type { MapDocument } from '@/lib/map-spec'

const NO_PADDING: PaddingOptions = { top: 0, right: 0, bottom: 0, left: 0 }
const noop = () => {}

export default function DatasetMapPreview({ id }: { id: string }) {
  const [theme] = useTheme()
  const catalogue = useQuery(catalogueQuery(theme))
  const { data: doc } = useQuery(datasetMapQuery(id, theme, catalogue.data))
  // the frame keeps its size while the document loads; the parent's skeleton shows through until then
  return doc ? <Canvas doc={doc} /> : null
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
