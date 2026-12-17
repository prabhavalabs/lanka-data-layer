// Ministries that lost institutions on the left, ministries that gained them on the right, and one ribbon per
// (from, to) pair of two or more moved institutions, as wide as the count. d3-shape draws the curves; the labels are HTML
// so they wrap to three lines (the full name is in a Tooltip). Ribbons are neutral and the selected one is rose.
// Every ribbon and every ministry is a button in the tab order, largest first, with a sentence label. Enter selects, Esc clears.
import { linkHorizontal } from 'd3-shape'
import { X } from 'lucide-react'
import { useMemo } from 'react'
import { useTranslation } from 'react-i18next'
import { shortOf, type Moved } from '@/api/civic'
import { useMeasure } from '@/components/charts/chartKit'
import { Button } from '@/components/ui/button'
import { PanArea } from '@/components/ui/pan-area'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { i18n } from '@/i18n'
import { L } from '@/i18n/localized'
import { cn } from '@/lib/utils'

export type Pair = { id: string; from: { key: string; title: string }; to: { key: string; title: string }; items: Moved[] }

export function pairsOf(moved: Moved[]): Pair[] {
  const m = new Map<string, Pair>()
  for (const x of moved) {
    const id = `${x.from.portfolio_key}>${x.to.portfolio_key}`
    const p = m.get(id) ?? { id, from: { key: x.from.portfolio_key, title: shortOf(x.from) }, to: { key: x.to.portfolio_key, title: shortOf(x.to) }, items: [] }
    p.items.push(x)
    m.set(id, p)
  }
  return [...m.values()]
}

const MAX_UNIT = 15
const MIN_UNIT = 2
/** the tallest column is scaled to about this many pixels, so 170 moves and 8 moves both fit a screen */
const TARGET = 420
const LINE = 16
const GAP = 6
const NODE_W = 12
/** below this the chart pans sideways inside its PanArea instead of squeezing */
const MIN_W = 640
const PAD = 8
const BOX_PAD = 32
const LABEL_SHARE = 0.32
/** a pair needs at least this many institutions to get a ribbon */
const RIBBON_MIN = 2

/** Selection: a ribbon (its pair id) or a whole ministry (`L:key` for the left, `R:key` for the right). */
export const nodeSel = (side: 'L' | 'R', key: string) => `${side}:${key}`
export const matchesSel = (p: Pair, sel: string | null) => !!sel && (sel === p.id || sel === nodeSel('L', p.from.key) || sel === nodeSel('R', p.to.key))

const inst = (n: number) => i18n.t('government:count.institutions', { count: n })
const describePair = (p: Pair) => i18n.t('government:flow.pair', { institutions: inst(p.items.length), from: p.from.title, to: p.to.title })

/** One sentence for the picked ribbon or ministry (also the live caption under the chart). */
export function describeSel(pairs: Pair[], sel: string | null): string | null {
  if (!sel) return null
  const picked = pairs.filter((p) => matchesSel(p, sel))
  if (!picked.length) return null
  if (sel.includes(':')) {
    const out = sel.startsWith('L:')
    const n = picked.reduce((s, p) => s + p.items.length, 0)
    return i18n.t(out ? 'government:flow.outOf' : 'government:flow.into', { institutions: inst(n), ministry: out ? picked[0].from.title : picked[0].to.title })
  }
  return describePair(picked[0])
}

type Node = { key: string; title: string; count: number; y: number; h: number; slotY: number; slotH: number }

export function FlowDiagram({ pairs, selected, onSelect }: { pairs: Pair[]; selected: string | null; onSelect: (id: string | null) => void }) {
  const { t } = useTranslation('government')
  const [ref, boxW] = useMeasure<HTMLDivElement>(MIN_W + BOX_PAD)
  const w = Math.max(boxW - BOX_PAD, MIN_W)
  const labelW = Math.round(w * LABEL_SHARE)
  const drawn = useMemo(() => pairs.filter((p) => p.items.length >= RIBBON_MIN), [pairs])
  const singles = pairs.length - drawn.length

  const layout = useMemo(() => {
    // a title of this many characters needs this many lines at 12px in a column labelW wide (about 6.2px a character)
    const cpl = Math.max(8, Math.floor((labelW - 16) / 6.2))
    const slotMin = (title: string, count: number) => Math.min(3, Math.ceil((title.length + String(count).length + 1) / cpl)) * LINE + 8
    const total = (pick: (p: Pair) => string) => {
      const m = new Map<string, number>()
      for (const p of drawn) m.set(pick(p), (m.get(pick(p)) ?? 0) + p.items.length)
      return [...m.values()].reduce((a, b) => a + b, 0)
    }
    const widest = Math.max(total((p) => p.from.key), total((p) => p.to.key), 1)
    const UNIT = Math.min(MAX_UNIT, Math.max(MIN_UNIT, TARGET / widest))
    const stack = (nodes: { key: string; title: string; count: number }[]): Node[] => {
      let y = PAD
      return nodes.map((n) => {
        const h = n.count * UNIT
        const slotH = Math.max(h, slotMin(n.title, n.count))
        const out = { ...n, y: y + (slotH - h) / 2, h, slotY: y, slotH }
        y += slotH + GAP
        return out
      })
    }
    const tally = (pick: (p: Pair) => { key: string; title: string }) => {
      const m = new Map<string, { key: string; title: string; count: number }>()
      for (const p of drawn) {
        const n = pick(p)
        const cur = m.get(n.key) ?? { ...n, count: 0 }
        cur.count += p.items.length
        m.set(n.key, cur)
      }
      return [...m.values()]
    }
    const left = stack(tally((p) => p.from).sort((a, b) => b.count - a.count))
    const leftCenter = new Map(left.map((n) => [n.key, n.y + n.h / 2]))
    const rightRaw = tally((p) => p.to)
    const bary = (key: string) => {
      const ps = drawn.filter((p) => p.to.key === key)
      return ps.reduce((s, p) => s + (leftCenter.get(p.from.key) ?? 0) * p.items.length, 0) / (ps.reduce((s, p) => s + p.items.length, 0) || 1)
    }
    const right = stack(rightRaw.sort((a, b) => bary(a.key) - bary(b.key)))
    const li = new Map(left.map((n, i) => [n.key, i]))
    const ri = new Map(right.map((n, i) => [n.key, i]))
    const lOff = new Map<string, number>()
    const rOff = new Map<string, number>()
    const ribbons = [...drawn]
      .sort((a, b) => li.get(a.from.key)! - li.get(b.from.key)! || ri.get(a.to.key)! - ri.get(b.to.key)!)
      .map((p) => ({ p, ly: 0, ry: 0, wd: p.items.length * UNIT }))
    for (const r of ribbons) {
      const ln = left[li.get(r.p.from.key)!]
      r.ly = ln.y + (lOff.get(ln.key) ?? 0) + r.wd / 2
      lOff.set(ln.key, (lOff.get(ln.key) ?? 0) + r.wd)
    }
    for (const r of [...ribbons].sort((a, b) => ri.get(a.p.to.key)! - ri.get(b.p.to.key)! || li.get(a.p.from.key)! - li.get(b.p.from.key)!)) {
      const rn = right[ri.get(r.p.to.key)!]
      r.ry = rn.y + (rOff.get(rn.key) ?? 0) + r.wd / 2
      rOff.set(rn.key, (rOff.get(rn.key) ?? 0) + r.wd)
    }
    const end = (ns: Node[]) => (ns.length ? ns[ns.length - 1].slotY + ns[ns.length - 1].slotH : 0)
    const height = Math.max(end(left), end(right)) + PAD
    // the tab order is largest first, whatever the drawing order is
    const bySize = <T,>(xs: T[], n: (x: T) => number) => [...xs].sort((a, b) => n(b) - n(a))
    return { left, right, ribbons, height, tabRibbons: bySize(ribbons, (r) => r.p.items.length), tabLeft: bySize(left, (n) => n.count), tabRight: bySize(right, (n) => n.count) }
  }, [drawn, labelW])

  const xl = labelW
  const xr = w - labelW - NODE_W
  const link = linkHorizontal<{ s: [number, number]; t: [number, number] }, [number, number]>().source((d) => d.s).target((d) => d.t)
  const nodeOn = (side: 'L' | 'R', key: string) => !!selected && drawn.some((p) => matchesSel(p, selected) && (side === 'L' ? p.from.key === key : p.to.key === key))
  const caption = describeSel(drawn, selected)

  const label = (n: Node, side: 'L' | 'R') => {
    const on = selected === nodeSel(side, n.key)
    const sentence = t(side === 'L' ? 'flow.outOf' : 'flow.into', { institutions: inst(n.count), ministry: n.title })
    return (
      <Tooltip key={`${side}${n.key}`} delayDuration={150}>
        <TooltipTrigger asChild>
          <Button variant="inline"
            type="button"
            aria-pressed={on}
            aria-label={t('flow.select', { sentence })}
            onClick={() => onSelect(on ? null : nodeSel(side, n.key))}
            className={cn('absolute flex items-center rounded-md px-2 hover:bg-bg3', side === 'L' ? 'justify-end text-right' : 'text-left', on && 'bg-brand-soft hover:bg-brand-soft')}
            style={{ left: side === 'L' ? 0 : xr + NODE_W, width: labelW, top: n.slotY, height: n.slotH }}
          >
            <span className="line-clamp-3 text-xs leading-tight font-medium text-ink">
              <L v={n.title} marker={false} /> <span className="t-num font-normal text-ink3">{n.count}</span>
            </span>
          </Button>
        </TooltipTrigger>
        <TooltipContent side={side === 'L' ? 'right' : 'left'} className="max-w-xs">
          <span className="font-medium"><L v={n.title} marker={false} /></span>
          <span className="block text-ink2">{sentence}</span>
        </TooltipContent>
      </Tooltip>
    )
  }

  return (
    <div
      ref={ref}
      className="rounded-2xl border border-line bg-bg2 p-3 sm:p-4"
      onKeyDown={(e) => {
        if (e.key === 'Escape' && selected) (e.stopPropagation(), onSelect(null))
      }}
    >
      {drawn.length > 0 && (
        <PanArea label={t('flow.pan')}>
          <div style={{ width: w }} className="relative" onClick={(e) => e.target === e.currentTarget && onSelect(null)}>
            <svg width={w} height={layout.height} viewBox={`0 0 ${w} ${layout.height}`} className="block" role="group" aria-label={t('flow.group')} onClick={(e) => e.target === e.currentTarget && onSelect(null)}>
              {layout.left.map((n) => (
                <rect key={n.key} x={xl} y={n.y} width={NODE_W} height={n.h} rx={3} className={cn('transition-[fill] duration-180', nodeOn('L', n.key) ? 'fill-brand' : 'fill-ink2')} />
              ))}
              {layout.right.map((n) => (
                <rect key={n.key} x={xr} y={n.y} width={NODE_W} height={n.h} rx={3} className={cn('transition-[fill] duration-180', nodeOn('R', n.key) ? 'fill-brand' : 'fill-ink2')} />
              ))}
              {layout.tabRibbons.map(({ p, ly, ry, wd }) => {
                const on = matchesSel(p, selected)
                const dim = !!selected && !on
                const d = link({ s: [xl + NODE_W, ly], t: [xr, ry] }) ?? ''
                const names = p.items.slice(0, 4).map((i) => i.name)
                return (
                  <Tooltip key={p.id} delayDuration={150}>
                    <TooltipTrigger asChild>
                      <g
                        role="button"
                        tabIndex={0}
                        aria-pressed={selected === p.id}
                        aria-label={t('flow.select', { sentence: describePair(p) })}
                        className={cn('group/rib cursor-pointer outline-none transition-opacity duration-180', dim && 'opacity-50')}
                        onClick={(e) => (e.stopPropagation(), onSelect(selected === p.id ? null : p.id))}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter' || e.key === ' ') (e.preventDefault(), onSelect(selected === p.id ? null : p.id))
                        }}
                      >
                        {/* focus ring: a slightly wider band behind the ribbon, drawn only on keyboard focus */}
                        <path d={d} fill="none" strokeWidth={Math.max(wd, 1.5) + 6} className="stroke-transparent group-focus-visible/rib:stroke-brand" pointerEvents="none" />
                        <path d={d} fill="none" stroke="transparent" strokeWidth={Math.max(wd, 10)} pointerEvents="stroke" />
                        <path
                          d={d}
                          fill="none"
                          strokeWidth={Math.max(wd, 1.5)}
                          pointerEvents="none"
                          className={cn('transition-[stroke] duration-180', on ? 'stroke-brand/45' : 'stroke-ink/12 group-hover/rib:stroke-ink/25 dark:stroke-ink/20 dark:group-hover/rib:stroke-ink/35')}
                        />
                        {wd >= 12 && (
                          <text x={xl + NODE_W + 12} y={ly + 4} textAnchor="start" fontSize={12} fontWeight={600} className="t-num fill-ink" pointerEvents="none" style={{ paintOrder: 'stroke', stroke: 'var(--bg2)', strokeWidth: 3 }}>
                            {p.items.length}
                          </text>
                        )}
                      </g>
                    </TooltipTrigger>
                    <TooltipContent className="max-w-xs">
                      <span className="font-medium">
                        {p.from.title} → {p.to.title}
                      </span>
                      <span className="block text-ink2">
                        {p.items.length > names.length ? t('flow.more', { names: names.join(', '), n: p.items.length - names.length }) : names.join(', ')}
                      </span>
                    </TooltipContent>
                  </Tooltip>
                )
              })}
            </svg>
            {layout.tabLeft.map((n) => label(n, 'L'))}
            {layout.tabRight.map((n) => label(n, 'R'))}
          </div>
        </PanArea>
      )}
      <div className={cn('flex flex-wrap items-center justify-between gap-x-4 gap-y-1 text-xs text-ink2', drawn.length > 0 && 'mt-3')} aria-live="polite">
        <p>
          {drawn.length === 0
            ? t('flow.noBands')
            : singles > 0
              ? t('flow.singles', { count: singles })
              : null}
        </p>
        {caption && (
          <p className="flex items-center gap-1 text-ink">
            <span className="font-medium">{caption}.</span> <span className="text-ink2">{t('flow.listed')}</span>
            <Button type="button" variant="ghost" size="icon-sm" onClick={() => onSelect(null)} aria-label={t('flow.clear')} className="size-6 text-ink3">
              <X className="size-3.5" />
            </Button>
          </p>
        )}
      </div>
    </div>
  )
}
