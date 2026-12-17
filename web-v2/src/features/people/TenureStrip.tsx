import { Button } from '@/components/ui/button'
// Appointments as bars on a time axis, one lane per kind of office. Used by the person page and by "Ministers over time".
// Bars are neutral grey: acting is hatched, contested has a dashed warm outline, needs review is dashed and empty. Never a party colour.
// The strip is an extra: the same facts are always in a list beside it, so nothing depends on seeing it.
import { useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { PanArea } from '@/components/ui/pan-area'
import { cn } from '@/lib/utils'

export type StripTone = 'plain' | 'acting' | 'contested' | 'review'
export type StripBar = {
  id: string
  from: string
  /** null: still going (drawn to the end of the axis) */
  to: string | null
  /** shown inside the bar when it is wide enough */
  label: string
  /** the full words: tooltip and accessible name */
  tip: string
  tone?: StripTone
  /** a label, not a button (the era band and the printed titles) */
  fixed?: boolean
}
export type StripLane = {
  id: string
  label: string
  bars: StripBar[]
  /** stretches with nobody in the office, drawn as hatched cells under the bars */
  gaps?: { from: string; to: string; tip: string }[]
}

const ROW = 28
const GAP = 4
const PAD = 4
const AXIS = 24
const laneHeight = (rows: number) => PAD * 2 + rows * ROW + (rows - 1) * GAP

const day = (iso: string) => Date.parse(`${iso.slice(0, 10)}T00:00:00Z`) / 86_400_000
const HATCH: CSSProperties = { backgroundImage: 'repeating-linear-gradient(45deg, var(--ink3) 0 1px, transparent 1px 6px)' }

const TONE: Record<StripTone, string> = {
  plain: 'bg-ink/12 dark:bg-ink/20 text-ink',
  acting: 'bg-ink/8 dark:bg-ink/14 text-ink',
  contested: 'bg-ink/12 dark:bg-ink/20 border border-dashed border-warn text-ink',
  review: 'border border-dashed border-line2 bg-transparent text-ink2',
}

/** Rows so that bars in one lane never overlap: the first row with room. */
function pack(bars: StripBar[], end: string): Map<string, number> {
  const rows: number[] = []
  const at = new Map<string, number>()
  for (const b of [...bars].sort((x, y) => x.from.localeCompare(y.from))) {
    const s = day(b.from)
    const e = day(b.to ?? end)
    let r = rows.findIndex((last) => last <= s)
    if (r < 0) r = rows.length
    rows[r] = Math.max(e, s + 1)
    at.set(b.id, r)
  }
  return at
}

export type TenureStripProps = {
  lanes: StripLane[]
  from: string
  to: string
  /** names the scrolling region (it is one tab stop; arrow keys pan it) */
  label: string
  selected?: string | null
  onSelect?(id: string | null): void
  /** a card that opens from the selected bar (a Popover); without it a click only selects */
  popover?: (bar: StripBar) => ReactNode
  /** the axis is at least this wide, in px (default 720), and 64px per year beyond that */
  minWidth?: number
  className?: string
}

export function TenureStrip({ lanes, from, to, label, selected = null, onSelect, popover, minWidth = 720, className }: TenureStripProps) {
  const { t } = useTranslation('people')
  const root = useRef<HTMLDivElement>(null)
  const d0 = day(from)
  const d1 = Math.max(day(to), d0 + 1)
  const years = (d1 - d0) / 365.25
  const width = Math.max(minWidth, Math.round(years * 64))
  const x = (iso: string) => ((day(iso) - d0) / (d1 - d0)) * width

  const laid = useMemo(
    () =>
      lanes.map((l) => {
        const rows = pack(l.bars, to)
        const n = Math.max(1, ...[...rows.values()].map((r) => r + 1))
        return { lane: l, rows, height: laneHeight(n) }
      }),
    [lanes, to],
  )

  // the axis: a tick on each January 1st, every 1, 2 or 5 years so the labels do not touch
  const step = years <= 8 ? 1 : years <= 20 ? 2 : 5
  const firstYear = Number(from.slice(0, 4))
  const lastYear = Number(to.slice(0, 4))
  const ticks: number[] = []
  for (let y = Math.ceil(firstYear / step) * step; y <= lastYear; y += step) if (day(`${y}-01-01`) >= d0 - 1) ticks.push(y)

  // one tab stop for all bars (the roving one); Left and Right move along a lane, Up and Down between lanes
  const buttons = laid.map(({ lane }) => lane.bars.filter((b) => !b.fixed).sort((a, b) => a.from.localeCompare(b.from)))
  const first = buttons.flat()[0]?.id ?? null
  const [active, setActive] = useState<string | null>(null)
  const tab = active && buttons.flat().some((b) => b.id === active) ? active : first

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const el = (e.target as HTMLElement).closest<HTMLElement>('[data-bar]')
    const id = el?.dataset.bar
    if (!id) return
    const li = buttons.findIndex((l) => l.some((b) => b.id === id))
    if (li < 0) return
    const i = buttons[li].findIndex((b) => b.id === id)
    let next: StripBar | undefined
    if (e.key === 'ArrowRight') next = buttons[li][i + 1]
    else if (e.key === 'ArrowLeft') next = buttons[li][i - 1]
    else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      const dir = e.key === 'ArrowDown' ? 1 : -1
      for (let k = li + dir; k >= 0 && k < buttons.length && !next; k += dir) {
        const here = buttons[li][i]
        next = [...buttons[k]].sort((a, b) => Math.abs(day(a.from) - day(here.from)) - Math.abs(day(b.from) - day(here.from)))[0]
      }
    } else if (e.key === 'Home') next = buttons[li][0]
    else if (e.key === 'End') next = buttons[li][buttons[li].length - 1]
    if (!next) return
    e.preventDefault()
    setActive(next.id)
    root.current?.querySelector<HTMLElement>(`[data-bar="${CSS.escape(next.id)}"]`)?.focus()
  }

  const used = new Set(lanes.flatMap((l) => l.bars.map((b) => b.tone ?? 'plain')))
  const hasGaps = lanes.some((l) => l.gaps?.length)

  return (
    <div className={cn('flex min-w-0 flex-col gap-3', className)}>
      <div ref={root} className="flex min-w-0 rounded-xl border border-line bg-bg2">
        <div className="w-24 shrink-0 sm:w-36">
          <div style={{ height: AXIS }} aria-hidden />
          {laid.map(({ lane, height }) => (
            <div key={lane.id} style={{ height }} className="flex items-center border-t border-line px-3 text-xs leading-tight font-medium text-ink2">
              <span className="line-clamp-3" title={lane.label}>
                {lane.label}
              </span>
            </div>
          ))}
        </div>
        <PanArea label={label} className="min-w-0 flex-1 border-l border-line" step={96}>
          <div style={{ width }} className="relative" onKeyDown={onKeyDown}>
            <div style={{ height: AXIS }} className="relative" aria-hidden>
              {ticks.map((y) => (
                <span key={y} style={{ left: x(`${y}-01-01`) }} className="absolute top-1 -translate-x-1/2 font-mono text-[11px] text-ink3">
                  {y}
                </span>
              ))}
            </div>
            {laid.map(({ lane, rows, height }) => (
              <div key={lane.id} style={{ height }} className="relative border-t border-line">
                {ticks.map((y) => (
                  <span key={y} aria-hidden style={{ left: x(`${y}-01-01`) }} className="absolute inset-y-0 w-px bg-line/60" />
                ))}
                {lane.gaps?.map((g) => (
                  <span key={`${g.from}-${g.to}`} title={g.tip} style={{ ...HATCH, left: x(g.from), width: Math.max(4, x(g.to) - x(g.from)), top: PAD, bottom: PAD }} className="absolute rounded-sm border border-line2/60 opacity-60" />
                ))}
                {lane.bars.map((b) => {
                  const left = x(b.from)
                  const w = Math.max(6, x(b.to ?? to) - left)
                  const style: CSSProperties = { left, width: w, top: PAD + (rows.get(b.id) ?? 0) * (ROW + GAP), height: ROW, ...(b.tone === 'acting' ? HATCH : null) }
                  const inner = w >= 28 ? <span lang="en" className="min-w-0 truncate px-2 text-[11px] leading-none font-medium">{b.label}</span> : null
                  if (b.fixed)
                    return (
                      <span key={b.id} title={b.tip} style={style} className={cn('absolute flex items-center overflow-hidden rounded-sm text-ink3', b.tone === 'plain' || !b.tone ? 'bg-bg3 text-ink2' : TONE[b.tone])}>
                        {inner}
                      </span>
                    )
                  const button = (
                    <Button variant="inline"
                      type="button"
                      data-bar={b.id}
                      title={b.tip}
                      aria-label={b.tip}
                      tabIndex={tab === b.id ? 0 : -1}
                      onFocus={() => setActive(b.id)}
                      onClick={() => !popover && onSelect?.(selected === b.id ? null : b.id)}
                      style={style}
                      className={cn(
                        'pressable absolute flex items-center overflow-hidden rounded-sm text-left outline-offset-2 hover:brightness-95 dark:hover:brightness-125',
                        TONE[b.tone ?? 'plain'],
                        selected === b.id && 'outline-2 outline-brand',
                      )}
                    >
                      {inner}
                    </Button>
                  )
                  if (!popover) return <span key={b.id}>{button}</span>
                  return (
                    <Popover key={b.id} open={selected === b.id} onOpenChange={(o) => onSelect?.(o ? b.id : null)}>
                      <PopoverTrigger asChild>{button}</PopoverTrigger>
                      <PopoverContent className="w-80" align="start">
                        {popover(b)}
                      </PopoverContent>
                    </Popover>
                  )
                })}
              </div>
            ))}
          </div>
        </PanArea>
      </div>
      {(used.has('acting') || used.has('contested') || used.has('review') || hasGaps) && (
        <ul className="flex flex-wrap gap-x-5 gap-y-1.5 text-xs text-ink2" aria-label={t('strip.legend.label')}>
          {used.has('acting') && (
            <li className="flex items-center gap-1.5">
              <span aria-hidden style={HATCH} className="inline-block h-3 w-5 rounded-sm bg-ink/8" /> {t('strip.legend.acting')}
            </li>
          )}
          {used.has('contested') && (
            <li className="flex items-center gap-1.5">
              <span aria-hidden className="inline-block h-3 w-5 rounded-sm border border-dashed border-warn bg-ink/12" /> {t('strip.legend.contested')}
            </li>
          )}
          {used.has('review') && (
            <li className="flex items-center gap-1.5">
              <span aria-hidden className="inline-block h-3 w-5 rounded-sm border border-dashed border-line2" /> {t('strip.legend.review')}
            </li>
          )}
          {hasGaps && (
            <li className="flex items-center gap-1.5">
              <span aria-hidden style={HATCH} className="inline-block h-3 w-5 rounded-sm border border-line2/60 opacity-60" /> {t('strip.legend.gap')}
            </li>
          )}
        </ul>
      )}
    </div>
  )
}
