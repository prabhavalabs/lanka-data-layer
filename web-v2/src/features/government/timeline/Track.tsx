import { Button } from '@/components/ui/button'
// The strip itself: left gutter with the lane names, then a pannable region holding bands, axis, marks and handles.
import { useEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent, type RefObject } from 'react'
import { useTranslation } from 'react-i18next'
import type { Instrument } from '@/api/civic'
import { PanArea } from '@/components/ui/pan-area'
import { cn } from '@/lib/utils'
import type { MarkState, MergedTerm } from '../shared'
import type { View, Zoom } from '../state'
import { EraBands } from './EraBands'
import { Handle } from './Handles'
import { Marks, type Pin } from './Marks'
import { axisTicks, START_ISO, type Geo, type Quarter, type Scale } from './scale'

export type TrackProps = {
  instruments: Instrument[]
  terms: MergedTerm[]
  scale: Scale
  geo: Geo
  mode: View
  /** the zoom the pixels add up to (which can differ from the URL's while a comparison is fitted) */
  viewZoom: Zoom
  viewportRef: RefObject<HTMLDivElement | null>
  /** the mark kind everything else dims for */
  dimTo: MarkState | null
  at: string
  from?: string
  to?: string
  roving: string | null
  onRoving(id: string): void
  onSelect(iso: string): void
  onQuarter(q: Quarter, viaKeyboard: boolean): void
  presidentOf(i: Instrument): string | null
  hint: string
  /** a click on empty strip: x in pixels from the strip's left edge */
  onBackground(x: number): void
  snapCompare(iso: string): string
  onCommitDate(iso: string): void
  onCommitA(iso: string): void
  onCommitB(iso: string): void
  nextForDate(e: Pick<KeyboardEvent, 'key' | 'shiftKey'>, iso: string): string | null
  nextForCompare(e: Pick<KeyboardEvent, 'key' | 'shiftKey'>, iso: string): string | null
  onPresident(personKey: string): void
  onShowTerm(term: MergedTerm): void
  onCompareTerm(term: MergedTerm): void
  onReveal(iso: string): void
  onTouch(): void
}

function Axis({ scale, geo, zoom }: { scale: Scale; geo: Geo; zoom: Zoom }) {
  const ticks = axisTicks(zoom, scale.endIso)
  return (
    <svg aria-hidden className="pointer-events-none absolute top-0 left-0 block" width={scale.width} height={geo.height}>
      <line x1={0} x2={scale.width} y1={geo.axis} y2={geo.axis} className="stroke-line2" />
      {ticks.map((t) => {
        const x = scale.x(t.iso)
        return (
          <g key={t.iso}>
            <line x1={x} x2={x} y1={geo.axis} y2={geo.axis + (t.major ? 6 : 3)} className="stroke-line2" />
            {t.label && (
              <text x={x} y={geo.axis + 21} textAnchor="middle" className="fill-ink3 font-mono text-[10.5px]">
                {t.label}
              </text>
            )}
          </g>
        )
      })}
    </svg>
  )
}

export function Track(p: TrackProps) {
  const { t } = useTranslation('government')
  const { scale, geo, mode, viewportRef } = p
  const content = useRef<HTMLDivElement | null>(null)
  const click = (e: MouseEvent<HTMLDivElement>) => {
    if ((e.target as Element).closest('button, [role="slider"], a')) return
    const r = e.currentTarget.getBoundingClientRect()
    p.onBackground(e.clientX - r.left)
  }
  const xa = p.from ? scale.x(p.from) : 0
  const xb = p.to ? scale.x(p.to) : 0
  const pins: Pin[] = useMemo(() => (mode === 'date' ? [{ iso: p.at, side: 'l' }] : mode === 'compare' && p.from && p.to ? [{ iso: p.from, side: 'l' }, { iso: p.to, side: 'r' }] : []), [mode, p.at, p.from, p.to])

  // the list in force on the shown day: when its mark is scrolled off, a chip on the nearer edge says so and brings it back
  const current = useMemo(() => (mode === 'date' ? ([...p.instruments].filter((i) => i.kind === 'baseline' && i.portfolios > 0 && i.effective_from <= p.at).sort((a, b) => b.effective_from.localeCompare(a.effective_from))[0] ?? null) : null), [mode, p.instruments, p.at])
  const [away, setAway] = useState<'l' | 'r' | null>(null)
  const currentId = current?.doc_id
  const currentIso = current?.effective_from
  useEffect(() => {
    const vp = viewportRef.current
    const btn = currentId ? content.current?.querySelector<HTMLElement>(`[data-mark-id="${CSS.escape(currentId)}"]`) : null
    if (!vp || !btn || !currentIso) {
      setAway(null)
      return
    }
    const io = new IntersectionObserver(([e]) => setAway(e.isIntersecting ? null : scale.x(currentIso) < vp.scrollLeft + vp.clientWidth / 2 ? 'l' : 'r'), { root: vp })
    io.observe(btn)
    return () => io.disconnect()
  }, [currentId, currentIso, scale, viewportRef])

  const lane = (top: number, h: number, text: string) => (
    <p className="t-label absolute inset-x-0 flex items-center px-3 leading-tight" style={{ top, height: h }}>
      {text}
    </p>
  )

  return (
    <div className="surface flex overflow-hidden" style={{ height: geo.height + 2 }}>
      <div aria-hidden className="relative hidden w-[96px] shrink-0 border-r border-line bg-bg2 sm:block">
        {lane(geo.faces, geo.full, t('timeline.lanes.full'))}
        {lane(geo.faces + geo.full, geo.chg, t('timeline.lanes.changes'))}
      </div>
      <PanArea label={t('timeline.pan')} className="min-w-0 flex-1" viewportRef={viewportRef}>
        <div
          ref={content}
          role="group"
          aria-label={t('timeline.label')}
          className="relative select-none"
          style={{ width: scale.width, height: geo.height }}
          onClick={click}
        >
          <EraBands terms={p.terms} instruments={p.instruments} scale={scale} geo={geo} mode={mode} onPresident={p.onPresident} onShowTerm={p.onShowTerm} onCompareTerm={p.onCompareTerm} />
          {mode === 'compare' && p.from && p.to && (
            <span aria-hidden className="absolute bg-brand-soft" style={{ left: Math.min(xa, xb), width: Math.abs(xb - xa), top: geo.faces, height: geo.axis - geo.faces }} />
          )}
          <Axis scale={scale} geo={geo} zoom={p.viewZoom} />
          <Marks
            instruments={p.instruments}
            scale={scale}
            geo={geo}
            zoom={p.viewZoom}
            only={p.dimTo}
            shown={mode === 'date' ? p.at : ''}
            pins={pins}
            roving={p.roving}
            onRoving={p.onRoving}
            onSelect={p.onSelect}
            onQuarter={p.onQuarter}
            presidentOf={p.presidentOf}
            hint={p.hint}
          />
          {current && away && (
            <div className="pointer-events-none absolute inset-x-0 z-[3] flex" style={{ top: geo.faces + 8 }}>
              <Button variant="inline"
                type="button"
                aria-label={t('timeline.showCurrent', { number: current.number })}
                onClick={() => p.onReveal(current.effective_from)}
                className={cn('pointer-events-auto sticky h-6 rounded-md border border-line bg-bg2 px-1.5 font-mono text-[11px] whitespace-nowrap text-ink2 hover:border-line2 hover:text-brand-ink', away === 'r' && 'ml-auto')}
                style={away === 'l' ? { left: 'calc(var(--fade-l, 0px) + 8px)' } : { right: 'calc(var(--fade-r, 0px) + 8px)' }}
              >
                {away === 'l' ? `‹ ${current.number}` : `${current.number} ›`}
              </Button>
            </div>
          )}
          {mode === 'date' && p.at >= START_ISO && (
            <Handle
              iso={p.at}
              scale={scale}
              geo={geo}
              ariaLabel={t('timeline.handles.date')}
              side={scale.x(p.at) > scale.width - 90 ? 'left' : 'right'}
              viewport={viewportRef}
              content={content}
              onCommit={p.onCommitDate}
              nextFor={p.nextForDate}
              onTouch={p.onTouch}
            />
          )}
          {mode === 'compare' && p.from && p.to && (
            <>
              <Handle
                iso={p.from}
                scale={scale}
                geo={geo}
                letter="A"
                ariaLabel={t('timeline.handles.from')}
                side={xa <= xb ? 'left' : 'right'}
                viewport={viewportRef}
                content={content}
                snapLive={p.snapCompare}
                onCommit={p.onCommitA}
                nextFor={p.nextForCompare}
                onTouch={p.onTouch}
              />
              <Handle
                iso={p.to}
                scale={scale}
                geo={geo}
                letter="B"
                ariaLabel={t('timeline.handles.to')}
                side={xa <= xb ? 'right' : 'left'}
                viewport={viewportRef}
                content={content}
                snapLive={p.snapCompare}
                onCommit={p.onCommitB}
                nextFor={p.nextForCompare}
                onTouch={p.onTouch}
              />
            </>
          )}
        </div>
      </PanArea>
    </div>
  )
}
