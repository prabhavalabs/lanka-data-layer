// The strip itself: left gutter with the lane names, then a pannable region holding bands, axis, marks and handles.
import { useRef, type KeyboardEvent, type MouseEvent, type RefObject } from 'react'
import type { Instrument } from '@/api/civic'
import { PanArea } from '@/components/ui/pan-area'
import type { MarkState, MergedTerm } from '../shared'
import type { View, Zoom } from '../state'
import { EraBands } from './EraBands'
import { Handle } from './Handles'
import { Marks } from './Marks'
import { axisTicks, type Geo, type Quarter, type Scale } from './scale'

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
  const { scale, geo, mode, viewportRef } = p
  const content = useRef<HTMLDivElement | null>(null)
  const click = (e: MouseEvent<HTMLDivElement>) => {
    if ((e.target as Element).closest('button, [role="slider"], a')) return
    const r = e.currentTarget.getBoundingClientRect()
    p.onBackground(e.clientX - r.left)
  }
  const xa = p.from ? scale.x(p.from) : 0
  const xb = p.to ? scale.x(p.to) : 0
  const lane = (top: number, h: number, text: string) => (
    <p className="t-label absolute inset-x-0 flex items-center px-3 leading-tight" style={{ top, height: h }}>
      {text}
    </p>
  )

  return (
    <div className="surface flex overflow-hidden" style={{ height: geo.height + 2 }}>
      <div aria-hidden className="relative hidden w-[76px] shrink-0 border-r border-line bg-bg2 sm:block">
        {lane(geo.faces, geo.full, 'Full lists')}
        {lane(geo.faces + geo.full, geo.chg, 'Changes')}
      </div>
      <PanArea label="Timeline of gazettes, 2010 to today. Drag sideways to see more." className="min-w-0 flex-1" viewportRef={viewportRef}>
        <div
          ref={content}
          role="group"
          aria-label="Timeline of gazettes from 2010 to today. Choose a mark, or move the date handle."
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
            roving={p.roving}
            onRoving={p.onRoving}
            onSelect={p.onSelect}
            onQuarter={p.onQuarter}
            presidentOf={p.presidentOf}
            hint={p.hint}
          />
          {mode === 'date' && (
            <Handle
              iso={p.at}
              scale={scale}
              geo={geo}
              ariaLabel="Date shown below"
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
                ariaLabel="Compare from"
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
                ariaLabel="Compare to"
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
