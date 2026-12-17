import { Button } from '@/components/ui/button'
// The gazettes themselves: full lists in the upper lane; changes in the lower lane (a count per quarter at "All years", one tick each otherwise).
// Every mark is a real button with a tooltip; together they are one tab stop (roving tabindex).
import { useMemo, useRef, useState, type KeyboardEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { gazetteNumber, type Instrument } from '@/api/civic'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { i18n, useLang } from '@/i18n'
import { cn } from '@/lib/utils'
import { fmtDay, markState, MARK_LABEL, type MarkState } from '../shared'
import type { Zoom } from '../state'
import { quarterOf, type Geo, type Quarter, type Scale } from './scale'

const MIN_LABEL_GAP = 56
const NOTCH = 2
const UNIT = 5

type Item = { id: string; x: number; lane: 'full' | 'chg'; inst?: Instrument; state?: MarkState; q?: Quarter; w: number; anchor?: 'l' | 'r' }

/** a line drawn over the strip (the reading line, or handle A or B): a label that would sit on it moves to this side of it */
export type Pin = { iso: string; side: 'l' | 'r' }

export type MarksProps = {
  instruments: Instrument[]
  scale: Scale
  geo: Geo
  zoom: Zoom
  /** "Show only these": everything else drops to 20% */
  only: MarkState | null
  shown: string
  /** the lines that cross the strip, so no number is printed under one */
  pins: Pin[]
  /** the one mark that is a tab stop */
  roving: string | null
  onRoving(id: string): void
  onSelect(iso: string): void
  onQuarter(q: Quarter, viaKeyboard: boolean): void
  /** "President X", or null when unknown */
  presidentOf(i: Instrument): string | null
  /** last line of every tooltip */
  hint: string
}

const countOf = (key: 'ministries' | 'institutions' | 'changes', n: number) => i18n.t(`government:count.${key}`, { count: n })

/** Quarters with at least one change, with the ids of the changes that fall in each. */
export function quartersOf(instruments: Instrument[]): Quarter[] {
  const map = new Map<string, Quarter>()
  for (const i of instruments) {
    if (i.kind !== 'amendment') continue
    const q = quarterOf(i.effective_from)
    const e = map.get(q.key) ?? { ...q, ids: [], applied: [], pending: [] }
    e.ids.push(i.doc_id)
    ;(markState(i) === 'applied' ? e.applied : e.pending).push(i.doc_id)
    map.set(q.key, e)
  }
  return [...map.values()].sort((a, b) => a.from.localeCompare(b.from))
}

/** the order the arrow keys walk the marks in, shared with Timeline so it can focus one after a zoom */
export const markIds = (instruments: Instrument[], zoom: Zoom) => (zoom === 'all' ? [...instruments.filter((i) => i.kind !== 'amendment').map((i) => i.doc_id), ...quartersOf(instruments).map((q) => `q:${q.key}`)] : instruments.map((i) => i.doc_id))

export function Marks({ instruments, scale, geo, zoom, only, shown, roving, onRoving, onSelect, onQuarter, presidentOf, hint, pins }: MarksProps) {
  const { t } = useTranslation('government')
  const lang = useLang()
  const host = useRef<HTMLDivElement | null>(null)
  /** the mark under the pointer or focus: its neighbours' numbers step aside so two never overprint */
  const [hot, setHot] = useState<string | null>(null)
  const wide = zoom !== 'all'

  const { items, drawn, current } = useMemo(() => {
    const full: Item[] = []
    const chg: Item[] = []
    const sorted = [...instruments].sort((a, b) => a.effective_from.localeCompare(b.effective_from) || a.doc_id.localeCompare(b.doc_id))
    for (const i of sorted) {
      const state = markState(i)
      if (i.kind === 'amendment') {
        if (wide) chg.push({ id: i.doc_id, x: scale.x(i.effective_from), lane: 'chg', inst: i, state, w: 24 })
      } else full.push({ id: i.doc_id, x: scale.x(i.effective_from), lane: 'full', inst: i, state, w: 24 })
    }
    // a mark's click target: 24px wide when zoomed in, else the gap to its neighbours (3 to 14px) so crowded marks stay reachable
    full.forEach((m, k) => {
      if (wide) return
      const gaps = [full[k - 1], full[k + 1]].filter(Boolean).map((o) => Math.abs(o.x - m.x))
      m.w = Math.max(4, Math.min(14, ...gaps, 14))
    })
    if (!wide) {
      for (const q of quartersOf(instruments)) {
        const x0 = scale.x(q.from)
        const x1 = scale.x(q.to)
        chg.push({ id: `q:${q.key}`, x: (x0 + x1) / 2, lane: 'chg', q, w: Math.max(6, x1 - x0 - 3) })
      }
    }
    // gazette numbers: full lists first, then the rest, each only if it clears every number already drawn by 56px
    const drawn = new Set<string>()
    // the list in force on the shown day always has its number (and wins the gap rule), as do the marks the lines sit on
    const baselines = full.filter((m) => m.state === 'baseline' && shown && m.inst!.effective_from <= shown)
    const current = baselines.length ? baselines[baselines.length - 1].id : null
    const pinned = (m: Item) => pins.some((p) => p.iso === m.inst?.effective_from)
    // a number within 4px of a line moves beside it (about 26px to that side)
    for (const m of full) {
      const pin = pins.find((p) => Math.abs(scale.x(p.iso) - m.x) <= 4)
      if (pin) m.anchor = pin.side
    }
    const lx = (m: Item) => m.x + (m.anchor === 'l' ? -26 : m.anchor === 'r' ? 26 : 0)
    const seeds = full.filter((m) => m.inst?.effective_from === shown || m.id === current || pinned(m))
    const xs: number[] = seeds.map(lx)
    for (const m of seeds) drawn.add(m.id)
    const rank = (m: Item) => (m.state === 'baseline' ? 0 : m.state === 'unread' ? 1 : 2)
    for (const m of [...full].sort((a, b) => rank(a) - rank(b) || a.x - b.x)) {
      if (drawn.has(m.id)) continue
      if (xs.every((x) => Math.abs(x - lx(m)) >= MIN_LABEL_GAP)) {
        drawn.add(m.id)
        xs.push(lx(m))
      }
    }
    return { items: [...full, ...chg].sort((a, b) => a.x - b.x || (a.lane === 'full' ? -1 : 1)), drawn, current }
  }, [instruments, scale, wide, shown, pins, lang])

  const hotX = items.find((m) => m.id === hot)?.x
  const active = items.find((m) => m.id === roving) ?? items.find((m) => m.inst?.effective_from === shown) ?? items[0]

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const k = e.key
    if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(k)) return
    const at = items.findIndex((m) => m.id === (e.target as HTMLElement).dataset.markId)
    if (at < 0) return
    const to = k === 'Home' ? 0 : k === 'End' ? items.length - 1 : Math.min(items.length - 1, Math.max(0, at + (k === 'ArrowRight' ? 1 : -1)))
    e.preventDefault()
    onRoving(items[to].id)
    host.current?.querySelector<HTMLElement>(`[data-mark-id="${CSS.escape(items[to].id)}"]`)?.focus()
  }

  const laneTop = geo.faces
  const chgTop = geo.faces + geo.full

  return (
    <div ref={host} className="absolute inset-x-0 top-0" style={{ height: geo.axis }} onKeyDown={onKeyDown}>
      {items.map((m) => {
        const common = {
          'data-mark-id': m.id,
          tabIndex: m.id === active?.id ? 0 : -1,
          onFocus: () => (onRoving(m.id), setHot(m.id)),
          onBlur: () => setHot((h) => (h === m.id ? null : h)),
          onMouseEnter: () => setHot(m.id),
          onMouseLeave: () => setHot((h) => (h === m.id ? null : h)),
        }
        if (m.q) {
          const q = m.q
          const total = q.ids.length
          const label = t('timeline.quarterAria', { label: q.label, changes: countOf('changes', total), applied: q.applied.length })
          const cap = geo.chg - 6
          const k = Math.min(UNIT, cap / total)
          const hA = q.applied.length * k
          const hP = q.pending.length * k
          const dim = only !== null && only !== 'applied' && only !== 'pending'
          return (
            <Tooltip key={m.id} delayDuration={150}>
              <TooltipTrigger asChild>
                <Button variant="inline"
                  type="button"
                  data-mark
                  {...common}
                  aria-label={label}
                  onClick={(e) => onQuarter(q, e.detail === 0)}
                  className="group absolute flex cursor-pointer items-end justify-center pb-0.5 outline-none"
                  style={{ left: m.x - m.w / 2 - 1, width: m.w + 2, top: chgTop, height: geo.chg }}
                >
                  <span className={cn('flex w-full flex-col justify-end rounded-[2px] outline-offset-2 transition-opacity duration-150 group-focus-visible:outline-2 group-focus-visible:outline-brand', dim && 'opacity-20')} style={{ height: hA + hP + (total * UNIT > cap ? NOTCH : 0) }}>
                    {total * UNIT > cap && <span aria-hidden className="h-[2px] w-full shrink-0 bg-ink3" />}
                    {hP > 0 && <span aria-hidden className={cn('w-full border border-dashed border-ink3 bg-bg4 transition-opacity', only === 'applied' && 'opacity-20')} style={{ height: hP }} />}
                    {hA > 0 && <span aria-hidden className={cn('w-full bg-ink2 transition-opacity', only === 'pending' && 'opacity-20')} style={{ height: hA }} />}
                  </span>
                </Button>
              </TooltipTrigger>
              <TooltipContent>
                <p className="font-semibold">{q.label}</p>
                <p>{t('timeline.changesApplied', { changes: countOf('changes', total), applied: q.applied.length })}</p>
                <p className="text-ink3">{t('timeline.zoomInHint')}</p>
              </TooltipContent>
            </Tooltip>
          )
        }
        const i = m.inst!
        const state = m.state!
        const label = i.head_of_state
          ? t('timeline.markLabelPresident', { number: i.number, state: MARK_LABEL[state], date: fmtDay(i.effective_from), name: i.head_of_state })
          : t('timeline.markLabel', { number: i.number, state: MARK_LABEL[state], date: fmtDay(i.effective_from) })
        const isFull = m.lane === 'full'
        const dim = only !== null && only !== state
        const selected = i.effective_from === shown
        const bar =
          state === 'baseline'
            ? 'w-1.5 bg-ink'
            : state === 'supplement'
              ? 'w-[5px] bg-ink2'
              : state === 'applied'
                ? 'w-1 bg-ink2'
                : state === 'pending'
                  ? 'w-1 border-[1.25px] border-dashed border-ink2 bg-bg2'
                  : 'w-1.5 border-[1.25px] border-dashed border-ink bg-bg2'
        const h = state === 'supplement' ? Math.round(geo.mark * 0.7) : isFull ? geo.mark : geo.tick
        const top = isFull ? laneTop : chgTop
        const height = isFull ? geo.full : geo.chg
        const amends = i.amends ? gazetteNumber(i.amends) : null
        const pres = presidentOf(i)
        const visible = drawn.has(m.id)
        const stepAside = hot !== null && hot !== m.id && hotX !== undefined && Math.abs(m.x - hotX) < MIN_LABEL_GAP
        return (
          <Tooltip key={m.id} delayDuration={150}>
            <TooltipTrigger asChild>
              <Button variant="inline"
                type="button"
                data-mark
                {...common}
                aria-label={label}
                aria-current={selected ? 'date' : undefined}
                onClick={() => onSelect(i.effective_from)}
                className={cn('group absolute flex cursor-pointer items-end justify-center pb-0.5 outline-none', selected && 'z-[1]')}
                style={{ left: m.x - m.w / 2, width: m.w, top, height }}
              >
                {isFull && (
                  <span
                    className={cn(
                      'pointer-events-none absolute top-0 rounded-xs font-mono text-[10px] leading-none whitespace-nowrap transition-opacity duration-150',
                      m.anchor === 'l' ? 'right-1/2 mr-1.5' : m.anchor === 'r' ? 'left-1/2 ml-1.5' : 'left-1/2 -translate-x-1/2',
                      m.id === current ? 'font-medium text-ink' : 'text-ink3',
                      // a hidden number never takes the dim class: it would show at 20% and smear into its neighbours
                      visible ? (stepAside ? 'opacity-0' : dim ? 'opacity-20' : 'opacity-100') : 'bg-bg2 px-0.5 opacity-0 group-hover:z-[2] group-hover:opacity-100 group-focus-visible:z-[2] group-focus-visible:opacity-100',
                    )}
                  >
                    {i.number}
                  </span>
                )}
                <span aria-hidden className={cn('rounded-[1.5px] outline-offset-2 transition-opacity duration-150 group-focus-visible:outline-2 group-focus-visible:outline-brand', bar, dim && 'opacity-20')} style={{ height: h }} />
              </Button>
            </TooltipTrigger>
            <TooltipContent>
              <p className="font-semibold">{t('timeline.markTitle', { number: i.number, state: MARK_LABEL[state] })}</p>
              <p className="text-ink2">
                {amends && i.kind === 'amendment'
                  ? t('timeline.markAmends', { date: fmtDay(i.effective_from), amended: amends })
                  : pres
                    ? t('timeline.markPres', { date: fmtDay(i.effective_from), president: pres })
                    : fmtDay(i.effective_from)}
              </p>
              {i.kind === 'amendment' && pres && <p className="text-ink2">{pres}</p>}
              {i.kind !== 'amendment' && state !== 'unread' && (
                <p>{t('countPair', { ministries: countOf('ministries', i.portfolios), institutions: countOf('institutions', i.institutions) })}</p>
              )}
              {i.kind === 'amendment' && typeof i.changes === 'number' && (
                <p>
                  {state === 'applied'
                    ? t('timeline.changesApplied', { changes: countOf('changes', i.changes), applied: i.changes_applied ?? i.changes })
                    : t('timeline.changesRead', { changes: countOf('changes', i.changes), applied: i.changes_applied ?? 0 })}
                </p>
              )}
              <p className="text-ink3">{hint}</p>
            </TooltipContent>
          </Tooltip>
        )
      })}
    </div>
  )
}
