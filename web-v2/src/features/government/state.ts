// The Government page's URL state, in one hook. Nothing else reads `useSearchParams` for this page.
import { useCallback } from 'react'
import { useSearchParams } from 'react-router'
import { useMediaQuery } from '@/lib/hooks'
import { isDay, isoDay } from './shared'

export type View = 'date' | 'compare' | 'time'
export type Layout = 'cards' | 'tree' | 'sizes'
export type Zoom = 'all' | 'era' | 'close'
export type GovKey = 'at' | 'view' | 'layout' | 'z' | 'from' | 'to' | 'm' | 'e' | 'am' | 'who'
export type GovPatch = Partial<Record<GovKey, string | null>>

export const TODAY = isoDay(new Date())
const ZOOMS: Zoom[] = ['all', 'era', 'close']

export function useGovState() {
  const [params, setParams] = useSearchParams()
  const wide = useMediaQuery('(min-width: 640px)')
  const today = TODAY
  const rawAt = params.get('at')
  const at = isDay(rawAt) ? (rawAt > today ? today : rawAt) : today
  const v = params.get('view')
  const view: View = v === 'compare' ? 'compare' : v === 'time' ? 'time' : 'date'
  const l = params.get('layout')
  const layout: Layout = l === 'tree' || l === 'sizes' ? l : 'cards'
  const z = params.get('z')
  const explicit = ZOOMS.find((x) => x === z)
  const zoom: Zoom = explicit ?? (wide ? 'all' : 'era')
  const rawFrom = params.get('from')
  const rawTo = params.get('to')
  const set = useCallback(
    (patch: GovPatch) =>
      setParams(
        (prev) => {
          const next = new URLSearchParams(prev)
          for (const [k, val] of Object.entries(patch)) {
            if (val === null || val === undefined) next.delete(k)
            else next.set(k, val)
          }
          return next
        },
        { replace: true },
      ),
    [setParams],
  )
  return {
    at,
    today,
    view,
    layout,
    /** the zoom in use: the URL's `z`, else the default for the width ('all' from 640px, 'era' below) */
    zoom,
    /** false while `z` is absent from the URL */
    zoomInUrl: !!explicit,
    /** a valid ISO day or null; the page falls back to the defaults for the comparison */
    from: isDay(rawFrom) ? rawFrom : null,
    to: isDay(rawTo) ? rawTo : null,
    /** ministry sheet: portfolio_key */
    m: params.get('m'),
    /** history drawer: entity_key */
    e: params.get('e'),
    /** amendment drawer: doc_id */
    am: params.get('am'),
    /** "Ministers over time": the portfolio family (family_key) */
    who: params.get('who'),
    set,
  }
}
export type GovState = ReturnType<typeof useGovState>
