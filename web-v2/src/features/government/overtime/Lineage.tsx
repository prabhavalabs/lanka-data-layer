// "Where did a ministry come from?": one column per full list, ribbons for the institutions that carried over (design spec 8.3).
import { Popover as PopoverPrimitive } from 'radix-ui'
import { useLayoutEffect, useMemo, useRef, useState } from 'react'
import { Trans, useTranslation } from 'react-i18next'
import type { Lineage as LineageData, LineageRelation } from '@/api/civic'
import { SampleMark } from '@/components/common/bits'
import { Button } from '@/components/ui/button'
import { Combobox, type ComboGroup } from '@/components/ui/combobox'
import { PanArea } from '@/components/ui/pan-area'
import { PopoverContent } from '@/components/ui/popover'
import { L } from '@/i18n/localized'
import { fmtInt } from '@/lib/format'
import { useMediaQuery, useTheme } from '@/lib/hooks'
import { cn } from '@/lib/utils'
import { PresidentAvatar } from '../PresidentAvatar'
import { joinNodes } from '../compare/joinNodes'
import { fmtDay, GazetteStamp, presidentAt, Question, StateBox, type MergedTerm } from '../shared'
import { COL_W, layoutLineage, NODE_W, trace, type LRibbon } from './lineageLayout'
import { MinistryPath } from './MinistryPath'

const HEAD_H = 64
const PAD_B = 16
// i18n-used: govdetail:lineage.relation.
const RELATIONS: readonly LineageRelation[] = ['same', 'renamed', 'successor', 'moved']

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
  const { t } = useTranslation('govdetail')
  const phone = useMediaQuery('(max-width: 639.98px)')
  const [theme] = useTheme()
  const dark = theme === 'dark'
  // a whole number of columns fits the box: measure the scroller and share its width out
  const [viewW, setViewW] = useState(0)
  const colW = viewW > 0 ? viewW / Math.max(2, Math.floor(viewW / COL_W)) : COL_W
  const layout = useMemo(() => (lineage && lineage.columns.length ? layoutLineage(lineage, undefined, colW) : null), [lineage, colW])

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

  const hasLayout = !!layout
  useLayoutEffect(() => {
    const el = scroller.current
    if (!el || phone) return
    const measure = () => setViewW(Math.round(el.clientWidth))
    measure()
    const ro = new ResizeObserver(measure)
    ro.observe(el)
    return () => ro.disconnect()
  }, [hasLayout, phone])

  const activeId = hover ?? focus ?? followed
  const lit = useMemo(() => (layout && activeId ? trace(layout, activeId) : null), [layout, activeId])
  const line = useMemo(() => (layout && followed ? trace(layout, followed) : null), [layout, followed])

  // which bars get a name: the followed line first, then the bands beside it, then the rest; a name that would sit on top of one already drawn in its column is skipped
  const labelled = useMemo(() => {
    const out = new Set<string>()
    if (!layout) return out
    const rank = (id: string) => (lit?.nodes.has(id) ? 0 : lit?.sideNodes.has(id) ? 1 : 2)
    const drawn = new Map<number, number[]>()
    const order = [...layout.nodes].filter((n) => n.h >= 14 || rank(n.id) < 2).sort((a, b) => rank(a.id) - rank(b.id) || a.y - b.y)
    for (const n of order) {
      const top = n.y + Math.max(0, n.h / 2 - 7)
      const tops = drawn.get(n.col) ?? []
      if (tops.some((t) => Math.abs(t - top) < 14)) continue
      tops.push(top)
      drawn.set(n.col, tops)
      out.add(n.id)
    }
    return out
  }, [layout, lit])

  const groups: ComboGroup<{ id: string }>[] = useMemo(
    () =>
      layout
        ? [...layout.columns].reverse().map((c) => ({
            key: c.doc_id,
            heading: t('lineage.groupHeading', { date: fmtDay(c.effective_from), number: c.number }),
            items: [...c.portfolios]
              .sort((a, b) => a.short_title.localeCompare(b.short_title))
              .map((p) => ({ value: `${c.doc_id}|${p.portfolio_key}`, keywords: [p.short_title, c.number, fmtDay(c.effective_from), c.effective_from.slice(0, 4)], data: { id: `${c.doc_id}|${p.portfolio_key}` } })),
          }))
        : [],
    [layout, t],
  )

  const title = t('lineage.title')
  const note = (
    <>
      {phone ? t('lineage.notePhone') : t('lineage.noteWide')}{' '}
      {sample && <SampleMark title={t('lineage.sample')} />}
    </>
  )

  if (!layout) {
    return (
      <section aria-labelledby="lineage-h" className="flex flex-col gap-4">
        <Question id="lineage-h" title={title} note={note} />
        {loading ? (
          <div className="h-[560px] animate-pulse rounded-2xl bg-bg3" aria-busy aria-label={t('lineage.loading')} />
        ) : (
          <StateBox title={t('lineage.buildingTitle')}>{t('lineage.buildingBody')}</StateBox>
        )}
      </section>
    )
  }

  const nodeOf = (id: string | null) => (id ? layout.byId.get(id) : undefined)
  const followedNode = nodeOf(followed)
  const colDate = (doc: string) => layout.columns.find((c) => c.doc_id === doc)?.effective_from ?? ''
  const yearOf = (doc: string) => colDate(doc).slice(0, 4)
  const baseOpacity = dark ? 0.2 : 0.12
  const weight = (id: string) => (lit?.ribbons.has(id) ? 2 : lit?.sideRibbons.has(id) ? 1 : 0)

  const picker = (
    <div className="flex w-full items-center gap-2 sm:w-auto">
      <Combobox
        label={t('lineage.follow')}
        description={t('lineage.followHelp')}
        value={followed}
        onChange={(it) => setFollowed(it.data.id)}
        groups={groups}
        placeholder={t('lineage.search')}
        emptyText={t('lineage.empty')}
        className="min-w-0 flex-1 sm:w-[340px] sm:flex-none"
        renderItem={(it) => {
          const n = layout.byId.get(it.data.id)
          return (
            <span className="flex min-w-0 items-baseline justify-between gap-3">
              <span className="truncate">
                <L v={n?.title} marker={false} />
              </span>
              <span className="t-num shrink-0 text-xs text-ink3">{n ? fmtInt(n.institutions) : ''}</span>
            </span>
          )
        }}
        renderValue={() => (followedNode ? <span className="truncate"><L v={followedNode.title} marker={false} /> <span className="text-ink3">· {yearOf(followedNode.doc_id)}</span></span> : <span className="text-ink2">{t('lineage.follow')}</span>)}
      />
      {followed && (
        <Button variant="ghost" size="sm" onClick={() => setFollowed(null)}>
          {t('lineage.clear')}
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

  // full lists that another full list replaced within 30 days are not columns: say so, so the missing list is not a surprise
  const interim = lineage?.interim ?? []
  const days = (n: number) => t('count.days', { count: n, n: fmtInt(n) })
  const interimNote = interim.length ? (
    <p className="text-xs text-ink2">
      {t('lineage.interimLead')}{' '}
      {joinNodes(
        interim.map((x) => (
          <span key={x.doc_id}>
            <GazetteStamp docId={x.doc_id} number={x.number} variant="inline" label={x.number} className="t-num font-medium" />
            {interim.length > 1 && t('lineage.interimItem', { days: days(x.days_in_force) })}
          </span>
        )),
      )}
      {interim.length === 1 ? t('lineage.interimOne', { days: days(interim[0].days_in_force) }) : t('lineage.interimEnd')}
    </p>
  ) : null

  const openRibbon = (r: LRibbon, x: number, y: number) => setPop({ r, x, y })

  return (
    <section aria-labelledby="lineage-h" className="flex flex-col gap-4">
      <Question id="lineage-h" title={title} note={note} action={phone ? undefined : picker} />
      {phone ? (
        lineage && (
          <>
            <MinistryPath lineage={lineage} onAt={onAt} />
            {interimNote}
          </>
        )
      ) : (
        <div className="surface min-w-0 overflow-hidden rounded-2xl">
          <div className="flex min-h-11 flex-wrap items-center gap-x-3 gap-y-1 border-b border-line px-4 py-2 text-xs text-ink2" aria-live="polite">
            {followedNode && line ? (
              <span>
                {line.firstId === followedNode.id ? (
                  <Trans
                    t={t}
                    i18nKey="lineage.following"
                    values={{ name: followedNode.title, year: yearOf(followedNode.doc_id) }}
                    components={{ 0: <strong className="font-semibold text-ink" /> }}
                  />
                ) : (
                  <Trans
                    t={t}
                    i18nKey="lineage.followingBack"
                    values={{ name: followedNode.title, first: nodeOf(line.firstId)?.title ?? '', date: fmtDay(colDate(line.firstDoc)) }}
                    components={{ 0: <strong className="font-semibold text-ink" /> }}
                  />
                )}
                {line.firstDoc !== layout.columns[0]?.doc_id && ` ${t('lineage.noFurther')}`}
              </span>
            ) : (
              <span className="rounded-full bg-bg3 px-2.5 py-1">{t('lineage.pickPrompt')}</span>
            )}
          </div>
          <PanArea label={t('lineage.pan')} viewportRef={scroller} step={layout.colW} fadeSize={12}>
            <div ref={stage} className="relative" style={{ width: layout.width, height: HEAD_H + layout.height + PAD_B }}>
              {layout.columns.map((c, ci) => {
                const t = (c.head_of_state_key && terms.find((x) => x.person_key === c.head_of_state_key)) || presidentAt(terms, c.effective_from)
                return (
                  <div key={c.doc_id} className="absolute top-0 flex flex-col justify-center gap-1 pl-3" style={{ left: ci * layout.colW, width: layout.colW, height: HEAD_H }}>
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
                  .sort((a, b) => weight(a.id) - weight(b.id))
                  .map((r) => {
                    const on = !!lit?.ribbons.has(r.id)
                    const side = !on && !!lit?.sideRibbons.has(r.id)
                    const hot = hoverRibbon === r.id || pop?.r.id === r.id
                    return (
                      <path
                        key={r.id}
                        d={r.d}
                        className="cursor-pointer outline-none transition-[fill-opacity,fill] duration-[180ms] focus-visible:stroke-brand focus-visible:stroke-2"
                        style={{ fill: on || side || hot ? 'var(--brand)' : 'var(--ink)', fillOpacity: hot ? 0.55 : on ? 0.45 : side ? 0.18 : lit ? baseOpacity * 0.4 : baseOpacity }}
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
                              'aria-label': t('lineage.ribbonLabel', { items: t('count.institutions', { count: r.n, n: fmtInt(r.n) }), from: r.from.title, fromYear: yearOf(r.from.doc_id), to: r.to.title, toYear: yearOf(r.to.doc_id) }),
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
                const side = !on && !!lit?.sideNodes.has(n.id)
                const dim = !!lit && !on && !side
                const named = labelled.has(n.id)
                const sel = n.id === followed
                return (
                  <div key={n.id}>
                    <button
                      type="button"
                      data-node={n.id}
                      tabIndex={n.id === roveId ? 0 : -1}
                      title={n.title}
                      aria-pressed={sel}
                      aria-label={t('lineage.nodeLabel', { name: n.title, items: t('count.institutions', { count: n.institutions, n: fmtInt(n.institutions) }), date: fmtDay(colDate(n.doc_id)) })}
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
                        style={{ left: n.x + NODE_W + 6, top: HEAD_H + n.y + Math.max(0, n.h / 2 - 7), width: layout.colW - NODE_W - 32 }}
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
                      <Trans
                        t={t}
                        i18nKey="lineage.carried"
                        count={pop.r.n}
                        values={{ n: fmtInt(pop.r.n), from: pop.r.from.title, fromYear: yearOf(pop.r.from.doc_id), to: pop.r.to.title, toYear: yearOf(pop.r.to.doc_id) }}
                        components={{ 0: <span className="t-num font-semibold" />, 1: <strong className="font-semibold" /> }}
                      />
                    </p>
                    <p className="mt-1.5 text-xs text-ink2">{RELATIONS.includes(pop.r.link.relation) ? t(`lineage.relation.${pop.r.link.relation}`) : pop.r.link.relation}</p>
                    <Button
                      variant="outline"
                      size="sm"
                      className="mt-3"
                      onClick={() => {
                        onCompare(colDate(pop.r.from.doc_id), colDate(pop.r.to.doc_id))
                        setPop(null)
                      }}
                    >
                      {t('lineage.seeChanged')}
                    </Button>
                  </PopoverContent>
                )}
              </PopoverPrimitive.Root>
            </div>
          </PanArea>
          {interimNote && <div className="border-t border-line px-4 py-2">{interimNote}</div>}
        </div>
      )}
    </section>
  )
}
