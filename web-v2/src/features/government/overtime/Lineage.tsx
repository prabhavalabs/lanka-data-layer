// "Where did a ministry come from?": one column per full list, ribbons for the institutions that carried over (design spec 8.3).
import { Popover as PopoverPrimitive } from 'radix-ui'
import { useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { Lineage as LineageData, LineageRelation } from '@/api/civic'
import { SampleMark } from '@/components/common/bits'
import { Button } from '@/components/ui/button'
import { Combobox, type ComboGroup } from '@/components/ui/combobox'
import { PanArea } from '@/components/ui/pan-area'
import { PopoverContent } from '@/components/ui/popover'
import { useMediaQuery, useTheme } from '@/lib/hooks'
import { cn } from '@/lib/utils'
import { PresidentAvatar } from '../PresidentAvatar'
import { fmtDay, GazetteStamp, presidentAt, Question, StateBox, type MergedTerm } from '../shared'
import { COL_W, layoutLineage, NODE_W, trace, type LRibbon } from './lineageLayout'
import { MinistryPath } from './MinistryPath'

const HEAD_H = 64
const PAD_B = 20
const RELATION: Record<LineageRelation, string> = { same: 'Same ministry', renamed: 'Renamed', successor: 'Successor', moved: 'Institutions moved' }

type Props = {
  lineage: LineageData | undefined
  /** true when the numbers are the bundled sample */
  sample: boolean
  loading: boolean
  terms: MergedTerm[]
  onAt(iso: string): void
  onCompare(from: string, to: string): void
}

export function LineageBlock({ lineage, sample, loading, terms, onAt, onCompare }: Props) {
  const phone = useMediaQuery('(max-width: 639.98px)')
  const [theme] = useTheme()
  const dark = theme === 'dark'
  const layout = useMemo(() => (lineage && lineage.columns.length ? layoutLineage(lineage) : null), [lineage])

  const [followed, setFollowed] = useState<string | null>(null)
  const [hover, setHover] = useState<string | null>(null)
  const [focus, setFocus] = useState<string | null>(null)
  const [rove, setRove] = useState<string | null>(null)
  const [hoverRibbon, setHoverRibbon] = useState<string | null>(null)
  const [pop, setPop] = useState<{ r: LRibbon; x: number; y: number } | null>(null)
  const scroller = useRef<HTMLDivElement | null>(null)
  const stage = useRef<HTMLDivElement | null>(null)
  const opened = useRef(false)

  // open on the newest column
  useLayoutEffect(() => {
    const el = scroller.current
    if (!el || !layout || opened.current) return
    opened.current = true
    const id = requestAnimationFrame(() => el.scrollTo({ left: el.scrollWidth, behavior: 'auto' }))
    return () => {
      cancelAnimationFrame(id)
      opened.current = false
    }
  }, [layout, phone])

  const activeId = hover ?? focus ?? followed
  const lit = useMemo(() => (layout && activeId ? trace(layout, activeId) : null), [layout, activeId])

  const groups: ComboGroup<{ id: string }>[] = useMemo(
    () =>
      layout
        ? [...layout.columns].reverse().map((c) => ({
            key: c.doc_id,
            heading: `${fmtDay(c.effective_from)} · Gazette ${c.number}`,
            items: [...c.portfolios]
              .sort((a, b) => a.short_title.localeCompare(b.short_title))
              .map((p) => ({ value: `${c.doc_id}|${p.portfolio_key}`, keywords: [p.short_title, c.number, fmtDay(c.effective_from), c.effective_from.slice(0, 4)], data: { id: `${c.doc_id}|${p.portfolio_key}` } })),
          }))
        : [],
    [layout],
  )

  const title = 'Where did a ministry come from?'
  const note = (
    <>
      One column per full list. Follow a band to see a ministry keep, lose or gain institutions.{' '}
      {sample && <SampleMark title="The live record does not serve the family tree yet: these are bundled sample values, based on the real gazettes" />}
    </>
  )

  if (!layout) {
    return (
      <section aria-labelledby="lineage-h" className="flex flex-col gap-4">
        <Question id="lineage-h" title={title} note={note} />
        {loading ? (
          <div className="h-[560px] animate-pulse rounded-2xl bg-bg3" aria-busy aria-label="Loading the ministry family tree" />
        ) : (
          <StateBox title="The ministry family tree is being built">It will show how each ministry was renamed, merged and split from one full list to the next.</StateBox>
        )}
      </section>
    )
  }

  const nodeOf = (id: string | null) => (id ? layout.byId.get(id) : undefined)
  const followedNode = nodeOf(followed)
  const colDate = (doc: string) => layout.columns.find((c) => c.doc_id === doc)?.effective_from ?? ''
  const yearOf = (doc: string) => colDate(doc).slice(0, 4)
  const baseOpacity = dark ? 0.2 : 0.12

  const picker = (
    <div className="flex w-full items-center gap-2 sm:w-auto">
      <Combobox
        label="Follow a ministry"
        description="Choose a ministry in any full list to follow where it came from and what it became."
        value={followed}
        onChange={(it) => setFollowed(it.data.id)}
        groups={groups}
        placeholder="Search ministries"
        emptyText="No ministry matches."
        className="min-w-0 flex-1 sm:w-[340px] sm:flex-none"
        renderItem={(it) => {
          const n = layout.byId.get(it.data.id)
          return (
            <span className="flex min-w-0 items-baseline justify-between gap-3">
              <span className="truncate">{n?.title}</span>
              <span className="t-num shrink-0 text-xs text-ink3">{n?.institutions}</span>
            </span>
          )
        }}
        renderValue={() => (followedNode ? <span className="truncate">{followedNode.title} <span className="text-ink3">· {yearOf(followedNode.doc_id)}</span></span> : <span className="text-ink2">Follow a ministry</span>)}
      />
      {followed && (
        <Button variant="ghost" size="sm" onClick={() => setFollowed(null)}>
          Clear
        </Button>
      )}
    </div>
  )

  // keyboard: one tab stop; up and down inside a column, left and right along the biggest band
  const first = [...layout.nodes].filter((n) => n.col === layout.columns.length - 1).sort((a, b) => a.y - b.y)[0]
  const roveId = rove && layout.byId.has(rove) ? rove : (followed ?? first?.id)
  const moveFocus = (id: string) => {
    setRove(id)
    stage.current?.querySelector<HTMLElement>(`[data-node="${CSS.escape(id)}"]`)?.focus()
  }
  const onNodeKey = (e: React.KeyboardEvent, id: string) => {
    const n = layout.byId.get(id)
    if (!n) return
    const col = layout.nodes.filter((x) => x.col === n.col).sort((a, b) => a.y - b.y)
    const i = col.findIndex((x) => x.id === id)
    let next: string | undefined
    if (e.key === 'ArrowDown') next = col[i + 1]?.id
    else if (e.key === 'ArrowUp') next = col[i - 1]?.id
    else if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
      const fwd = e.key === 'ArrowRight'
      const best = layout.ribbons.filter((r) => (fwd ? r.from.id === id : r.to.id === id)).sort((a, b) => b.n - a.n)[0]
      next = best ? (fwd ? best.to.id : best.from.id) : undefined
    } else return
    e.preventDefault()
    if (next) moveFocus(next)
  }

  const openRibbon = (r: LRibbon, x: number, y: number) => setPop({ r, x, y })

  return (
    <section aria-labelledby="lineage-h" className="flex flex-col gap-4">
      <Question id="lineage-h" title={title} note={note} action={picker} />
      {phone ? (
        lineage && <MinistryPath lineage={lineage} onAt={onAt} />
      ) : (
        <div className="surface min-w-0 overflow-hidden rounded-2xl">
          <div className="flex min-h-11 flex-wrap items-center gap-x-3 gap-y-1 border-b border-line px-4 py-2 text-xs text-ink2" aria-live="polite">
            {followedNode ? (
              <span>
                Following <strong className="font-semibold text-ink">{followedNode.title}</strong> ({yearOf(followedNode.doc_id)}), back and forward through every list.
              </span>
            ) : (
              <span className="rounded-full bg-bg3 px-2.5 py-1">Pick a ministry to follow it across the years.</span>
            )}
          </div>
          <PanArea label="Ministry family tree, one column per full list" viewportRef={scroller}>
            <div ref={stage} className="relative" style={{ width: layout.width + 8, height: HEAD_H + layout.height + PAD_B }}>
              {layout.columns.map((c, ci) => {
                const t = (c.head_of_state_key && terms.find((x) => x.person_key === c.head_of_state_key)) || presidentAt(terms, c.effective_from)
                return (
                  <div key={c.doc_id} className="absolute top-0 flex flex-col justify-center gap-1 pl-3" style={{ left: ci * COL_W, width: COL_W, height: HEAD_H }}>
                    <div className="flex items-center gap-1.5">
                      {t && <PresidentAvatar person={t} size={20} />}
                      <span className="t-num text-xs font-semibold text-ink">{fmtDay(c.effective_from)}</span>
                    </div>
                    <GazetteStamp docId={c.doc_id} number={c.number} className="w-fit" />
                  </div>
                )
              })}
              <svg className="absolute left-0" style={{ top: HEAD_H }} width={layout.width} height={layout.height + PAD_B} aria-hidden>
                {[...layout.ribbons]
                  .sort((a, b) => Number(lit?.ribbons.has(a.id) ?? 0) - Number(lit?.ribbons.has(b.id) ?? 0))
                  .map((r) => {
                    const on = !!lit?.ribbons.has(r.id)
                    const hot = hoverRibbon === r.id || pop?.r.id === r.id
                    return (
                      <path
                        key={r.id}
                        d={r.d}
                        className="cursor-pointer outline-none transition-[fill-opacity,fill] duration-[180ms] focus-visible:stroke-brand focus-visible:stroke-2"
                        style={{ fill: on || hot ? 'var(--brand)' : 'var(--ink)', fillOpacity: hot ? 0.55 : on ? 0.45 : lit ? baseOpacity * 0.4 : baseOpacity }}
                        onMouseEnter={() => setHoverRibbon(r.id)}
                        onMouseLeave={() => setHoverRibbon(null)}
                        onClick={(e) => {
                          const box = stage.current?.getBoundingClientRect()
                          if (box) openRibbon(r, e.clientX - box.left, e.clientY - box.top)
                        }}
                        {...(on
                          ? {
                              tabIndex: 0,
                              role: 'button',
                              'aria-label': `${r.n} institutions carried from ${r.from.title} (${yearOf(r.from.doc_id)}) to ${r.to.title} (${yearOf(r.to.doc_id)}). Press Enter for details.`,
                              onKeyDown: (e: React.KeyboardEvent) => {
                                if (e.key === 'Enter' || e.key === ' ') {
                                  e.preventDefault()
                                  openRibbon(r, r.x1 - 20, HEAD_H + (r.y1 + r.t / 2))
                                }
                              },
                            }
                          : {})}
                      />
                    )
                  })}
              </svg>
              {layout.nodes.map((n) => {
                const on = !!lit?.nodes.has(n.id)
                const dim = !!lit && !on
                const named = n.h >= 14 || on
                const sel = n.id === followed
                return (
                  <div key={n.id}>
                    <button
                      type="button"
                      data-node={n.id}
                      tabIndex={n.id === roveId ? 0 : -1}
                      title={n.title}
                      aria-pressed={sel}
                      aria-label={`${n.title}, ${n.institutions} institutions, ${fmtDay(colDate(n.doc_id))}. Press Enter to follow it.`}
                      className="group/node absolute z-10 cursor-pointer rounded-[2px] outline-none focus-visible:ring-2 focus-visible:ring-brand focus-visible:ring-offset-1 focus-visible:ring-offset-bg2"
                      style={{ left: n.x, top: HEAD_H + n.y, width: NODE_W + 6, height: n.h }}
                      onMouseEnter={() => setHover(n.id)}
                      onMouseLeave={() => setHover(null)}
                      onFocus={() => (setFocus(n.id), setRove(n.id))}
                      onBlur={() => setFocus(null)}
                      onKeyDown={(e) => onNodeKey(e, n.id)}
                      onClick={() => setFollowed(sel ? null : n.id)}
                    >
                      <span className={cn('block h-full rounded-[2px] transition-[background-color,opacity] duration-[180ms]', on ? 'bg-brand' : 'bg-ink2', dim && 'opacity-40')} style={{ width: NODE_W }} />
                    </button>
                    {named && (
                      <span
                        className={cn('pointer-events-none absolute truncate text-[11px] leading-[14px]', on ? 'font-semibold text-ink' : 'text-ink2', dim && 'opacity-40')}
                        style={{ left: n.x + NODE_W + 6, top: HEAD_H + n.y + Math.max(0, n.h / 2 - 7), width: COL_W - NODE_W - 32 }}
                        aria-hidden
                      >
                        {n.title}
                      </span>
                    )}
                  </div>
                )
              })}
              <PopoverPrimitive.Root open={!!pop} onOpenChange={(o) => !o && setPop(null)}>
                <PopoverPrimitive.Anchor asChild>
                  <span className="pointer-events-none absolute size-px" style={{ left: pop?.x ?? 0, top: pop?.y ?? 0 }} />
                </PopoverPrimitive.Anchor>
                {pop && (
                  <PopoverContent className="w-72 max-w-[calc(100vw-24px)]">
                    <p className="text-sm text-ink">
                      <span className="t-num font-semibold">{pop.r.n}</span> {pop.r.n === 1 ? 'institution' : 'institutions'} carried from <strong className="font-semibold">{pop.r.from.title}</strong> ({yearOf(pop.r.from.doc_id)}) to{' '}
                      <strong className="font-semibold">{pop.r.to.title}</strong> ({yearOf(pop.r.to.doc_id)})
                    </p>
                    <p className="mt-1.5 text-xs text-ink2">{RELATION[pop.r.link.relation]}</p>
                    <Button
                      variant="outline"
                      size="sm"
                      className="mt-3"
                      onClick={() => {
                        onCompare(colDate(pop.r.from.doc_id), colDate(pop.r.to.doc_id))
                        setPop(null)
                      }}
                    >
                      See what changed
                    </Button>
                  </PopoverContent>
                )}
              </PopoverPrimitive.Root>
            </div>
          </PanArea>
        </div>
      )}
    </section>
  )
}
