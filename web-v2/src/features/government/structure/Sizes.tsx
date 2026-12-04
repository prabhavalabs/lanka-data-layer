// Ministries sized by how many institutions they hold. Desktop: a treemap (ministry tiles cut into kind blocks) with the same numbers as a list
// underneath on request. Phone, or a single ministry: ranked bars.
import { ChevronDown } from 'lucide-react'
import { useLayoutEffect, useMemo, useRef, useState } from 'react'
import { Button } from '@/components/ui/button'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { useMediaQuery, useTheme } from '@/lib/hooks'
import { cn } from '@/lib/utils'
import { KIND_PLAIN, kindColor, KindDot, Question } from '../shared'
import { KINDS } from '@/api/civic'
import { SizeBars } from './SizeBars'
import { computeLayout, type Tile } from './orgchart/treemap'
import type { LayoutProps } from './types'
import type { EntityKind } from '@/api/civic'

const CAPTION = 'Bigger means more institutions listed, not more money or power.'

function SizeBy() {
  return (
    <Select value="count">
      <SelectTrigger aria-label="Size by" className="h-9 w-full sm:w-[240px]">
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        <SelectItem value="count">Size by: Number of institutions</SelectItem>
        <SelectItem value="budget" disabled>
          Budget (coming)
        </SelectItem>
      </SelectContent>
    </Select>
  )
}

const tileLabel = (t: Tile) => `${t.name}: ${t.count} ${t.count === 1 ? 'institution' : 'institutions'}`

export function Sizes({ portfolios, all, kinds, onMinistry }: LayoutProps) {
  const wide = useMediaQuery('(min-width: 640px)')
  const heading = <Question title="Which ministries have the most under them?" note={CAPTION} action={<SizeBy />} />
  if (!wide || portfolios.length < 2) {
    return (
      <section className="min-w-0">
        {heading}
        <div className="mt-6">
          <SizeBars portfolios={portfolios} onMinistry={onMinistry} />
        </div>
      </section>
    )
  }
  return <TreemapView heading={heading} portfolios={portfolios} all={all} kinds={kinds} onMinistry={onMinistry} />
}

function TreemapView({ heading, portfolios, all, kinds, onMinistry }: Pick<LayoutProps, 'portfolios' | 'all' | 'kinds' | 'onMinistry'> & { heading: React.ReactNode }) {
  const [theme] = useTheme()
  const lg = useMediaQuery('(min-width: 1024px)')
  const box = useRef<HTMLDivElement>(null)
  const [size, setSize] = useState({ w: 0, h: 0 })
  const [resizing, setResizing] = useState(false)
  const [list, setList] = useState(false)
  // a ministry is sized by every institution it has, so a kind filter fades blocks instead of resizing the tiles
  const sources = useMemo(() => {
    const full = new Map(all.map((p) => [p.portfolio_key, p]))
    return portfolios.map((p) => full.get(p.portfolio_key) ?? p)
  }, [portfolios, all])

  useLayoutEffect(() => {
    const el = box.current
    if (!el) return
    let timer = 0
    let first = true
    const ro = new ResizeObserver(([e]) => {
      const { width, height } = e.contentRect
      setSize((s) => (Math.abs(s.w - width) < 0.5 && Math.abs(s.h - height) < 0.5 ? s : { w: width, h: height }))
      if (first) return void (first = false)
      // tiles snap while the window is being resized and animate only for a change of date
      setResizing(true)
      window.clearTimeout(timer)
      timer = window.setTimeout(() => setResizing(false), 200)
    })
    ro.observe(el)
    return () => {
      ro.disconnect()
      window.clearTimeout(timer)
    }
  }, [])

  const layout = useMemo(() => computeLayout(sources, size.w, size.h), [sources, size])
  const shade = (k: EntityKind) => (k === 'other' ? 'var(--bg3)' : kindColor(k, theme))
  // the key: only the kinds that are in these tiles
  const present = useMemo(() => KINDS.filter((k) => sources.some((p) => p.institutions.some((i) => i.kind === k))), [sources])

  return (
    <section className="min-w-0">
      {heading}
      <div
        ref={box}
        data-layout-ms={layout.ms.toFixed(2)}
        data-rects={layout.rects}
        role="group"
        aria-label="Ministries sized by number of institutions"
        className={cn('relative mt-6 w-full overflow-hidden', lg ? 'aspect-[16/8]' : 'aspect-[4/3]')}
      >
        {layout.tiles.map((t) => (
          <Tooltip key={t.key}>
            <TooltipTrigger asChild>
              <button
                type="button"
                aria-label={tileLabel(t)}
                onClick={() => onMinistry(t.key)}
                style={{ left: t.x, top: t.y, width: t.w, height: t.h }}
                className={cn(
                  'absolute overflow-hidden rounded-lg border border-line bg-bg2 text-left outline-offset-2 hover:border-line2',
                  !resizing && 'transition-[left,top,width,height] duration-[240ms] ease-[var(--ease-out)] motion-reduce:transition-none',
                )}
              >
                {t.label === 'full' && (
                  <span className="absolute inset-x-0 top-0 flex h-[38px] items-start justify-between gap-2 px-2 pt-1.5">
                    <span className="line-clamp-2 min-w-0 text-[13px] leading-tight font-medium text-ink">{t.name}</span>
                    <span className="t-num shrink-0 text-[13px] font-semibold text-ink">{t.count}</span>
                  </span>
                )}
                {t.label === 'compact' && (
                  <span className="absolute inset-x-0 top-0 flex h-5 items-center justify-between gap-1.5 px-1.5">
                    <span className="min-w-0 truncate text-[11px] leading-none font-medium text-ink">{t.name}</span>
                    <span className="t-num shrink-0 text-[11px] leading-none font-semibold text-ink">{t.count}</span>
                  </span>
                )}
                {t.blocks.map((b) => (
                  <span
                    key={b.kind}
                    aria-hidden
                    style={{ left: b.x, top: b.y, width: b.w, height: b.h, background: shade(b.kind), boxShadow: b.kind === 'other' ? 'inset 0 0 0 1px var(--line2)' : undefined, opacity: kinds.length && !kinds.includes(b.kind) ? 0.15 : 1 }}
                    className={cn('absolute rounded-[3px]', !resizing && 'transition-[left,top,width,height,opacity] duration-[240ms] ease-[var(--ease-out)] motion-reduce:transition-none')}
                  />
                ))}
              </button>
            </TooltipTrigger>
            <TooltipContent>
              <p className="font-medium">{t.name}</p>
              <p>{tileLabel(t).split(': ')[1]}</p>
              <p className="mt-1 opacity-80">{t.kinds.map(([k, n]) => `${n} ${KIND_PLAIN[k].toLowerCase()}`).join(', ')}</p>
            </TooltipContent>
          </Tooltip>
        ))}
      </div>
      <p className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-ink2">
        <span>Colours show the kind of institution:</span>
        {present.map((k) => (
          <span key={k} className="inline-flex items-center gap-1.5">
            <span aria-hidden className="flex">
              <KindDot kind={k} theme={theme} />
            </span>
            {KIND_PLAIN[k]}
          </span>
        ))}
      </p>
      <Collapsible open={list} onOpenChange={setList} className="mt-3">
        <CollapsibleTrigger asChild>
          <Button type="button" variant="ghost" size="sm">
            {list ? 'Hide the list' : 'Show as a list'} <ChevronDown aria-hidden className={cn('transition-transform duration-[180ms] motion-reduce:transition-none', list && 'rotate-180')} />
          </Button>
        </CollapsibleTrigger>
        <CollapsibleContent className="mt-2">
          <SizeBars portfolios={sources} onMinistry={onMinistry} />
        </CollapsibleContent>
      </Collapsible>
    </section>
  )
}
