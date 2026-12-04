// Every gazette on one axis, 2010 to today: full lists in one lane, changes in another, president bands with faces above.
// One reading line (On this date), two handles A and B (What changed) or none (Over time). The strip pans by drag and zooms in three steps.
import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react'
import { useTranslation } from 'react-i18next'
import type { Instrument } from '@/api/civic'
import { useMediaQuery } from '@/lib/hooks'
import { scrollBehavior } from '@/lib/usePan'
import { presidentAt, termLanding, type MarkState, type MergedTerm } from '../shared'
import type { View, Zoom } from '../state'
import { Legend } from './Legend'
import { addDays, dayIndex, geoFor, START_ISO, ZOOMS, type Quarter } from './scale'
import { Toolbar } from './Toolbar'
import { Track } from './Track'
import { useTimelineView } from './useTimelineView'

/** The contract the Government page builds against. */
export type TimelineProps = {
  instruments: Instrument[]
  /** presidents with back-to-back terms merged, oldest first; empty while they load or if they failed */
  terms: MergedTerm[]
  at: string
  today: string
  /** 'date' one reading line; 'compare' handles A and B; 'time' no handle */
  mode: View
  from?: string
  to?: string
  /** the gazettes a comparison can start or end on, newest first */
  comparable: Instrument[]
  zoom: Zoom
  onAt(iso: string): void
  onRange(from: string, to: string): void
  onZoom(zoom: Zoom): void
  /** a face was chosen: scroll to that president's era card (Over time) */
  onPresident(personKey: string): void
  /** "What changed in this term" on a president card. */
  onCompareTerm?(term: MergedTerm): void
  /** the presidents could not be loaded, so the strip says why it has no faces */
  presidentsFailed?: boolean
}

const HINT_KEY = 'ldl-gov-hint'
const readHint = () => {
  try {
    return localStorage.getItem(HINT_KEY) !== '1'
  } catch {
    return true
  }
}
const SNAP_PX = 5

export function Timeline({ instruments, terms, at, today, mode, from, to, comparable, zoom, onAt, onRange, onZoom, onPresident, onCompareTerm, presidentsFailed }: TimelineProps) {
  const { t } = useTranslation('government')
  const root = useRef<HTMLDivElement | null>(null)
  const compact = !useMediaQuery('(min-width: 640px)')
  const geo = useMemo(() => geoFor(compact), [compact])
  const [only, setOnly] = useState<MarkState | null>(null)
  const [preview, setPreview] = useState<MarkState | null>(null)
  const [roving, setRoving] = useState<string | null>(null)
  const [manualFor, setManualFor] = useState<View | null>(null)
  const [hintOn, setHintOn] = useState(readHint)
  useEffect(() => setManualFor(null), [mode])

  const sorted = useMemo(() => [...instruments].sort((a, b) => a.effective_from.localeCompare(b.effective_from)), [instruments])
  const cmp = useMemo(() => [...new Set(comparable.map((i) => i.effective_from))].sort(), [comparable])
  const fit = useMemo(() => (mode === 'compare' && from && to && manualFor !== 'compare' ? { a: from, b: to } : null), [mode, from, to, manualFor])
  const focusIso = mode === 'compare' && from && to ? addDays(START_ISO, Math.round((dayIndex(from) + dayIndex(to)) / 2)) : at
  const view = useTimelineView({ endIso: today, zoom, fit, focusIso })
  const { scale, viewportRef, setAnchor, afterZoom, reveal, fitted } = view
  // the pixels decide what to draw, so a fitted comparison gets year and month labels too
  const perYear = scale.ppd * 365.25
  const viewZoom: Zoom = perYear >= 300 ? 'close' : perYear >= 100 ? 'era' : 'all'

  const dismissHint = useCallback(() => {
    setHintOn(false)
    try {
      localStorage.setItem(HINT_KEY, '1')
    } catch {
      /* private window: the hint just shows again next time */
    }
  }, [])

  // ---- choosing dates -------------------------------------------------------------------------------------------------------------
  const clamp = (iso: string) => (iso < START_ISO ? START_ISO : iso > today ? today : iso)
  const gazetteBy = (iso: string, dir: 1 | -1) => (dir > 0 ? sorted.find((i) => i.effective_from > iso) : [...sorted].reverse().find((i) => i.effective_from < iso))?.effective_from
  const step = (dir: 1 | -1) => {
    const t = gazetteBy(at, dir)
    if (t) onAt(t)
  }
  const nearest = (iso: string, list: string[]) => list.reduce<string | undefined>((best, d) => (best === undefined || Math.abs(dayIndex(d) - dayIndex(iso)) < Math.abs(dayIndex(best) - dayIndex(iso)) ? d : best), undefined)
  const snapCompare = (iso: string) => nearest(iso, cmp) ?? iso
  const placeCompare = (iso: string) => {
    if (!from || !to) return
    const s = snapCompare(iso)
    if (Math.abs(dayIndex(s) - dayIndex(from)) <= Math.abs(dayIndex(s) - dayIndex(to))) onRange(s, to)
    else onRange(from, s)
  }
  const select = (iso: string) => {
    dismissHint()
    if (mode === 'compare') placeCompare(iso)
    else onAt(iso)
  }
  const onBackground = (x: number) => {
    dismissHint()
    if (mode === 'time') return
    const raw = scale.iso(x)
    // a click within a few pixels of a gazette lands exactly on it
    const near = nearest(raw, sorted.map((i) => i.effective_from).filter((d) => Math.abs(scale.x(d) - x) <= SNAP_PX))
    if (mode === 'compare') placeCompare(near ?? raw)
    else onAt(near ?? raw)
  }
  const nextForDate = (e: Pick<KeyboardEvent, 'key' | 'shiftKey'>, iso: string) => {
    const days = e.shiftKey ? 30 : 1
    switch (e.key) {
      case 'ArrowLeft':
        return clamp(addDays(iso, -days))
      case 'ArrowRight':
        return clamp(addDays(iso, days))
      case 'PageUp':
      case 'ArrowDown':
        return gazetteBy(iso, -1) ?? iso
      case 'PageDown':
      case 'ArrowUp':
        return gazetteBy(iso, 1) ?? iso
      case 'Home':
        return START_ISO
      case 'End':
        return today
      default:
        return null
    }
  }
  const nextForCompare = (e: Pick<KeyboardEvent, 'key' | 'shiftKey'>, iso: string) => {
    if (!cmp.length) return null
    const at0 = cmp.indexOf(snapCompare(iso))
    switch (e.key) {
      case 'ArrowLeft':
      case 'PageUp':
      case 'ArrowDown':
        return cmp[Math.max(0, at0 - 1)]
      case 'ArrowRight':
      case 'PageDown':
      case 'ArrowUp':
        return cmp[Math.min(cmp.length - 1, at0 + 1)]
      case 'Home':
        return cmp[0]
      case 'End':
        return cmp[cmp.length - 1]
      default:
        return null
    }
  }

  // ---- zoom -----------------------------------------------------------------------------------------------------------------------
  const userZoom = (z: Zoom) => {
    if (mode === 'compare') setManualFor('compare')
    onZoom(z)
  }
  const zoomBy = (dir: 1 | -1) => {
    const next = fitted ? (dir > 0 ? 'close' : 'all') : ZOOMS[Math.min(ZOOMS.length - 1, Math.max(0, ZOOMS.indexOf(zoom) + dir))]
    if (next !== zoom || fitted) userZoom(next)
  }
  /** zoom one step around a point on screen (Ctrl or Cmd with the wheel, a trackpad pinch) */
  const zoomAt = (dir: 1 | -1, clientX: number) => {
    const vp = viewportRef.current
    if (!vp) return
    const next = ZOOMS[Math.min(ZOOMS.length - 1, Math.max(0, ZOOMS.indexOf(zoom) + dir))]
    if (next === zoom && !fitted) return
    const r = vp.getBoundingClientRect()
    const screen = clientX - r.left
    setAnchor(scale.iso(vp.scrollLeft + screen), screen)
    userZoom(next)
  }
  const wheel = useRef(zoomAt)
  useEffect(() => {
    wheel.current = zoomAt
  })
  useEffect(() => {
    const el = viewportRef.current
    if (!el) return
    let last = 0
    const on = (e: WheelEvent) => {
      if (!e.ctrlKey && !e.metaKey) return
      e.preventDefault()
      const now = Date.now()
      if (now - last < 260) return
      last = now
      wheel.current(e.deltaY < 0 ? 1 : -1, e.clientX)
    }
    el.addEventListener('wheel', on, { passive: false })
    return () => el.removeEventListener('wheel', on)
  }, [viewportRef])

  const showTerm = (term: MergedTerm) => {
    const start = term.from < START_ISO ? START_ISO : term.from
    if (zoom === 'era' && !fitted) reveal(start, 'start')
    else {
      setAnchor(start, 12)
      userZoom('era')
    }
    // with one date to move, it moves to the first full list the term issued; What changed and Over time only zoom and pan
    if (mode === 'date') onAt(termLanding(term, instruments, START_ISO))
  }
  const compareTerm = (term: MergedTerm) => {
    if (onCompareTerm) return onCompareTerm(term)
    const inTerm = cmp.filter((d) => d >= term.from && (term.to === null || d < term.to))
    if (inTerm.length > 1) onRange(inTerm[0], inTerm[inTerm.length - 1])
  }
  const zoomToQuarter = (q: Quarter, viaKeyboard: boolean) => {
    dismissHint()
    const mid = scale.iso((scale.x(q.from) + scale.x(q.to)) / 2)
    const first = sorted.filter((i) => q.ids.includes(i.doc_id))[0]
    setAnchor(mid, view.vw / 2)
    if (first) setRoving(first.doc_id)
    // from the keyboard, focus follows the zoom to the first change in the quarter
    if (viaKeyboard && first) afterZoom(() => root.current?.querySelector<HTMLElement>(`[data-mark-id="${CSS.escape(first.doc_id)}"]`)?.focus())
    userZoom('era')
  }
  const onRegionKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.target !== viewportRef.current || e.ctrlKey || e.metaKey || e.altKey) return
    if (e.key === '+' || e.key === '=') zoomBy(1)
    else if (e.key === '-' || e.key === '_') zoomBy(-1)
    else return
    e.preventDefault()
  }

  // ---- keep the line on screen when the date changes from outside (a mark, the stepper, the URL) ---------------------------------------
  const lastAt = useRef(at)
  useEffect(() => {
    if (lastAt.current === at) return
    lastAt.current = at
    const vp = viewportRef.current
    if (!vp || mode !== 'date') return
    const x = scale.x(at)
    if (x < vp.scrollLeft + 24 || x > vp.scrollLeft + vp.clientWidth - 24) vp.scrollTo({ left: Math.max(0, x - vp.clientWidth / 2), behavior: scrollBehavior() })
  }, [at, mode, scale, viewportRef])

  const presidentOf = (i: Instrument) => {
    const term = (i.head_of_state_key && terms.find((t) => t.person_key === i.head_of_state_key && i.effective_from >= t.from && (t.to === null || i.effective_from < t.to))) || presidentAt(terms, i.effective_from)
    return term ? t('timeline.president', { name: term.name }) : i.head_of_state ? t('timeline.president', { name: i.head_of_state }) : null
  }
  const hint = mode === 'compare' ? t('timeline.hintCompare') : t('timeline.hintDate')
  const goLatest = (iso: string) => {
    dismissHint()
    select(iso)
    if (mode !== 'compare') {
      const vp = viewportRef.current
      const x = scale.x(iso)
      if (vp && (x < vp.scrollLeft + 24 || x > vp.scrollLeft + vp.clientWidth - 24)) reveal(iso)
    }
  }

  return (
    <div ref={root} onPointerDownCapture={hintOn ? dismissHint : undefined} onKeyDown={onRegionKey}>
      <a
        href="#gov-after-timeline"
        className="sr-only mb-2 rounded-md bg-bg2 px-3 py-1.5 text-sm font-medium text-brand-ink focus-visible:not-sr-only focus-visible:inline-block"
        onClick={(e) => {
          e.preventDefault()
          const el = document.getElementById('gov-after-timeline')
          el?.focus()
          el?.scrollIntoView({ block: 'nearest' })
        }}
      >
        {t('timeline.skip')}
      </a>
      <Track
        instruments={instruments}
        terms={terms}
        scale={scale}
        geo={geo}
        mode={mode}
        viewZoom={viewZoom}
        viewportRef={viewportRef}
        dimTo={preview ?? only}
        at={at}
        from={from}
        to={to}
        roving={roving}
        onRoving={setRoving}
        onSelect={select}
        onQuarter={zoomToQuarter}
        presidentOf={presidentOf}
        hint={hint}
        onBackground={onBackground}
        snapCompare={snapCompare}
        onCommitDate={(iso) => onAt(snapNear(iso))}
        onCommitA={(iso) => to && onRange(snapCompare(iso), to)}
        onCommitB={(iso) => from && onRange(from, snapCompare(iso))}
        nextForDate={nextForDate}
        nextForCompare={nextForCompare}
        onPresident={onPresident}
        onShowTerm={showTerm}
        onCompareTerm={compareTerm}
        onReveal={(iso) => reveal(iso, 'center')}
        onTouch={dismissHint}
      />
      <Toolbar
        mode={mode}
        shown={at}
        from={from}
        to={to}
        today={today}
        zoom={zoom}
        fitted={fitted}
        terms={terms}
        compact={compact}
        onStep={step}
        onToday={() => onAt(today)}
        onZoomBy={zoomBy}
        onZoomTo={userZoom}
        onTerm={showTerm}
      />
      <Legend instruments={instruments} only={only} onOnly={setOnly} onPreview={setPreview} onGo={goLatest} compact={compact} />
      {presidentsFailed && terms.length === 0 && <p className="mt-2 text-xs text-ink3">{t('timeline.noPresidents')}</p>}
      {hintOn && mode === 'date' && <p className="mt-2 text-xs text-ink3">{t('timeline.hintDrag')}</p>}
      <div id="gov-after-timeline" tabIndex={-1} className="outline-none" />
    </div>
  )

  /** a release within a few pixels of a gazette lands exactly on it */
  function snapNear(iso: string) {
    const x = scale.x(iso)
    return nearest(iso, sorted.map((i) => i.effective_from).filter((d) => Math.abs(scale.x(d) - x) <= SNAP_PX)) ?? iso
  }
}

