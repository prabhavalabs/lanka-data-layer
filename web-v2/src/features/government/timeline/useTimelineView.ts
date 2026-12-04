// The timeline's viewport: its measured width, the pixels-per-day (tweened between zoom levels), and an "anchor" that keeps
// one date fixed on screen while the strip grows or shrinks around it.
import { useCallback, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { prefersReducedMotion, scrollBehavior } from '@/lib/usePan'
import type { Zoom } from '../state'
import { addDays, dayIndex, makeScale, ppdFor, PX_PER_YEAR, START_ISO, type Scale } from './scale'

const FIT_MIN_PX = 48
const FIT_PAD = 1.4
const TWEEN_MS = 240
const easeOut = (t: number) => 1 - Math.pow(1 - t, 4)
type Anchor = { iso: string; screen: number }

export type ViewArgs = {
  endIso: string
  zoom: Zoom
  /** compare mode: two dates that should stay readable; when they sit under 48px apart the strip zooms to fit them */
  fit: { a: string; b: string } | null
  /** the date to keep still when nothing asked for another (the reading line) */
  focusIso: string
}

export function useTimelineView({ endIso, zoom, fit, focusIso }: ViewArgs) {
  const viewportRef = useRef<HTMLDivElement | null>(null)
  const [vw, setVw] = useState(960)
  const [measured, setMeasured] = useState(false)
  const days = dayIndex(endIso)

  // the target pixels-per-day: the zoom level's, or enough to read a short comparison span
  const { target, fitted, fitMid } = useMemo(() => {
    const base = ppdFor(zoom, vw, days)
    if (fit) {
      const span = Math.abs(dayIndex(fit.a) - dayIndex(fit.b))
      // a span that is too narrow to read, or too wide to see both ends, is fitted to the box
      const tooNarrow = span * base < FIT_MIN_PX
      const tooWide = span * base > vw - 96
      if (span > 0 && (tooNarrow || tooWide)) {
        const want = vw / (span * FIT_PAD)
        const ppd = tooNarrow ? Math.min(PX_PER_YEAR.close / 365.25, Math.max(base, want)) : Math.max(ppdFor('all', vw, days), want)
        if (Math.abs(ppd - base) > 1e-9) return { target: ppd, fitted: true, fitMid: addDays(START_ISO, Math.round((dayIndex(fit.a) + dayIndex(fit.b)) / 2)) }
      }
    }
    return { target: base, fitted: false, fitMid: '' }
  }, [zoom, vw, days, fit])

  const [ppd, setPpd] = useState(target)
  const ppdRef = useRef(ppd)
  const tweening = useRef(false)
  const raf = useRef(0)
  const anchor = useRef<Anchor | null>(null)
  const after = useRef<(() => void) | null>(null)
  const lastKey = useRef(`${zoom}|${fitted}`)
  const scale: Scale = useMemo(() => makeScale(ppd, endIso, vw), [ppd, endIso, vw])
  const scaleRef = useRef(scale)
  const focusRef = useRef(focusIso)

  useLayoutEffect(() => {
    ppdRef.current = ppd
    scaleRef.current = scale
    focusRef.current = focusIso
  })

  // measure the box
  useLayoutEffect(() => {
    const el = viewportRef.current
    if (!el) return
    const set = () => (setVw(Math.max(220, el.clientWidth)), setMeasured(true))
    set()
    const ro = new ResizeObserver(set)
    ro.observe(el)
    return () => ro.disconnect()
  }, [])

  const finish = useCallback(() => {
    anchor.current = null
    const f = after.current
    after.current = null
    f?.()
  }, [])

  // a new zoom level or fit: capture the anchor, then tween (or jump, under reduced motion); otherwise follow the target at once
  const key = `${zoom}|${fitted}`
  useLayoutEffect(() => {
    cancelAnimationFrame(raf.current)
    tweening.current = false
    const el = viewportRef.current
    if (key === lastKey.current) {
      setPpd(target)
      return
    }
    lastKey.current = key
    if (el) {
      const cur = scaleRef.current
      if (fitted) anchor.current = { iso: fitMid, screen: el.clientWidth / 2 }
      else if (!anchor.current) {
        // keep the reading line still when it is on screen, else whatever is in the middle
        const fx = cur.x(focusRef.current) - el.scrollLeft
        anchor.current = fx > 24 && fx < el.clientWidth - 24 ? { iso: focusRef.current, screen: fx } : { iso: cur.iso(el.scrollLeft + el.clientWidth / 2), screen: el.clientWidth / 2 }
      }
    }
    const from = ppdRef.current
    if (Math.abs(from - target) < 1e-9) {
      finish()
      return
    }
    if (prefersReducedMotion()) {
      setPpd(target)
      return
    }
    tweening.current = true
    const t0 = performance.now()
    const tick = (now: number) => {
      const t = Math.min(1, (now - t0) / TWEEN_MS)
      if (t >= 1) tweening.current = false
      setPpd(t >= 1 ? target : from + (target - from) * easeOut(t))
      if (t < 1) raf.current = requestAnimationFrame(tick)
    }
    raf.current = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(raf.current)
    // `fitted` and `fitMid` ride along with `key` and `target`
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, target])

  // hold the anchor while the width changes, and let go when it stops
  useLayoutEffect(() => {
    const el = viewportRef.current
    const a = anchor.current
    if (!el || !a) return
    el.scrollLeft = scale.x(a.iso) - a.screen
    if (!tweening.current) finish()
  }, [scale, finish])

  // open scrolled to the selected date (the phone opens at "By term"; a wide box has nothing to scroll)
  const inited = useRef(false)
  useLayoutEffect(() => {
    const el = viewportRef.current
    // wait for the real width and the pixels-per-day that go with it, or the scroll is worked out on the 960px guess
    if (!el || inited.current || !measured || Math.abs(ppd - target) > 1e-9) return
    inited.current = true
    el.scrollLeft = scale.x(focusIso) - el.clientWidth / 2
  }, [scale, focusIso, measured, ppd, target])

  /** keep `iso` at `screen` px from the viewport's left edge while the next zoom change plays */
  const setAnchor = useCallback((iso: string, screen: number) => {
    anchor.current = { iso, screen }
  }, [])
  /** run once the next zoom change has settled */
  const afterZoom = useCallback((fn: () => void) => {
    after.current = fn
  }, [])
  /** scroll so `iso` sits at the start or centre of the viewport */
  const reveal = useCallback((iso: string, at: 'start' | 'center' = 'center', smooth = true) => {
    const el = viewportRef.current
    if (!el) return
    const x = scaleRef.current.x(iso)
    el.scrollTo({ left: at === 'center' ? x - el.clientWidth / 2 : x - 12, behavior: smooth ? scrollBehavior() : 'auto' })
  }, [])

  return { viewportRef, vw, scale, fitted, setAnchor, afterZoom, reveal }
}
