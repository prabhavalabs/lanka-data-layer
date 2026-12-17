import { Table, TableHeader, TableBody, TableRow, TableHead, TableCell, TableCaption } from '@/components/ui/table'
// "Has the government grown or shrunk?": two small step charts, each from zero, on one time axis with the presidents behind them (design spec 8.1).
import { useLayoutEffect, useMemo, useRef, useState } from 'react'
import { Trans, useTranslation } from 'react-i18next'
import type { Instrument } from '@/api/civic'
import { Button } from '@/components/ui/button'
import { PanArea } from '@/components/ui/pan-area'
import { fmtInt } from '@/lib/format'
import { useMediaQuery } from '@/lib/hooks'
import { PresidentAvatar } from '../PresidentAvatar'
import { PresidentCard } from '../PresidentCard'
import { fmtDay, parseDay, Question, StateBox, termLanding, type MergedTerm } from '../shared'
import { sizePoints, termCompare, type SizePoint } from './stats'

const DOMAIN_START = '2010-01-01'
const ML = 34
const MR = 34
const CHIPS_H = 44
const LABEL_H = 22
const AXIS_H = 26

type Props = {
  instruments: Instrument[]
  terms: MergedTerm[]
  today: string
  onAt(iso: string): void
  onCompare(from: string, to: string): void
}

type Metric = { key: 'ministries' | 'institutions'; max: number }

const niceMax = (v: number, step: number) => Math.max(step, Math.ceil((v * 1.04) / step) * step)

export function SizeSteps({ instruments, terms, today, onAt, onCompare }: Props) {
  const { t } = useTranslation('govdetail')
  const phone = useMediaQuery('(max-width: 639.98px)')
  const holder = useRef<HTMLDivElement | null>(null)
  const scroller = useRef<HTMLDivElement | null>(null)
  const [cw, setCw] = useState(0)
  const [active, setActive] = useState<number | null>(null)
  const [pinned, setPinned] = useState(false)

  const pts = useMemo(() => sizePoints(instruments), [instruments])
  const line = useMemo(() => pts.filter((p) => !p.interim), [pts])

  useLayoutEffect(() => {
    const el = holder.current
    if (!el) return
    setCw(el.clientWidth)
    const ro = new ResizeObserver(() => setCw(el.clientWidth))
    ro.observe(el)
    return () => ro.disconnect()
  }, [])

  const t0 = parseDay(DOMAIN_START).getTime()
  const t1 = parseDay(today).getTime()
  // the phone draws the whole range in the width it has: no panning, so the fall from 45 ministries to 24 is on screen
  const W = cw
  const PH = phone ? 88 : 112
  const CH = PH + 16
  const xOf = (iso: string) => ML + ((Math.min(Math.max(parseDay(iso).getTime(), t0), t1) - t0) / (t1 - t0)) * (W - ML - MR)
  const xEnd = W - MR

  const metrics: Metric[] = useMemo(
    () => [
      { key: 'ministries', max: niceMax(Math.max(...pts.map((p) => p.ministries), 1), 10) },
      { key: 'institutions', max: niceMax(Math.max(...pts.map((p) => p.institutions), 1), 100) },
    ],
    [pts],
  )

  if (!pts.length) return <StateBox title={t('steps.emptyTitle')}>{t('steps.emptyBody')}</StateBox>

  const first = line[0]
  const last = line[line.length - 1]
  const note = t('steps.note', { ministries1: fmtInt(first.ministries), ministries2: fmtInt(last.ministries), institutions1: fmtInt(first.institutions), institutions2: fmtInt(last.institutions), year1: first.date.slice(0, 4) })

  // president bands, clipped to the chart's years
  const bands = terms
    .filter((x) => (x.to ?? today) > DOMAIN_START)
    .map((x) => {
      const l = xOf(x.from < DOMAIN_START ? DOMAIN_START : x.from)
      const r = x.to === null || x.to > today ? xEnd : xOf(x.to)
      return { t: x, l, w: r - l }
    })

  const go = (p: SizePoint) => onAt(p.date)
  const nearest = (clientX: number, box: DOMRect) => {
    const x = clientX - box.left
    let best = 0
    let d = Infinity
    pts.forEach((p, i) => {
      const dx = Math.abs(xOf(p.date) - x)
      if (dx < d) (d = dx), (best = i)
    })
    return best
  }

  const onKey = (e: React.KeyboardEvent) => {
    const i = active ?? pts.length - 1
    const to = e.key === 'ArrowRight' ? Math.min(i + 1, pts.length - 1) : e.key === 'ArrowLeft' ? Math.max(i - 1, 0) : e.key === 'Home' ? 0 : e.key === 'End' ? pts.length - 1 : null
    if (to !== null) {
      e.preventDefault()
      setActive(to)
    } else if ((e.key === 'Enter' || e.key === ' ') && active !== null) {
      e.preventDefault()
      go(pts[active])
    } else if (e.key === 'Escape') setActive(null)
  }

  const yearTicks: number[] = []
  for (let y = 2010; y <= parseDay(today).getFullYear(); y++) yearTicks.push(y)

  const ap = active !== null ? pts[active] : null
  const ax = ap ? xOf(ap.date) : 0
  const tipLeft = Math.min(Math.max(ax, 118), Math.max(W - 118, 118))

  return (
    <section aria-labelledby="size-h" className="flex flex-col gap-4">
      <Question id="size-h" title={t('steps.title')} note={note} />
      <div ref={holder} className="surface min-w-0 overflow-hidden rounded-2xl">
        <PanArea label={t('steps.pan')} viewportRef={scroller} fades={false} drag={false}>
          <div className="relative" style={{ width: W || '100%' }}>
            {cw > 0 && (
              <>
                {/* president bands run behind everything */}
                <div className="pointer-events-none absolute inset-0" aria-hidden>
                  {bands.map((b, i) => (
                    <div key={b.t.person_key + b.t.from} className={i % 2 ? 'absolute inset-y-0 bg-bg4/40' : 'absolute inset-y-0 bg-bg3/55'} style={{ left: b.l, width: b.w }} />
                  ))}
                </div>
                <div className="relative" style={{ height: CHIPS_H }}>
                  {bands.map((b) => {
                    // a phone's bands are narrow: a face of 20px where it fits, no names
                    const chip = phone ? (b.w >= 24 ? 'face' : 'rule') : b.w >= 150 ? 'full' : b.w >= 90 ? 'short' : b.w >= 36 ? 'face' : 'rule'
                    return (
                      <div key={b.t.person_key + b.t.from} className="absolute inset-y-0" style={{ left: b.l, width: b.w }}>
                        {chip === 'rule' ? (
                          <div className="h-0.5 bg-line2" />
                        ) : (
                          <div className="sticky left-1 z-10 flex h-full w-fit max-w-full items-center">
                            <PresidentCard term={b.t} instruments={instruments} onShowTerm={(x) => onAt(termLanding(x, instruments, DOMAIN_START))} onCompareTerm={(x) => { const c = termCompare(x, instruments); if (c) onCompare(c[0], c[1]) }}>
                              <Button variant="inline" type="button" aria-label={b.t.name} className="pressable flex max-w-full items-center gap-1.5 rounded-full py-1 pr-2 pl-1 hover:bg-bg2/70">
                                <PresidentAvatar person={b.t} size={phone ? 20 : 28} />
                                {chip !== 'face' && <span className="truncate text-xs font-semibold text-ink">{chip === 'full' ? b.t.name : b.t.short_name}</span>}
                              </Button>
                            </PresidentCard>
                          </div>
                        )}
                      </div>
                    )
                  })}
                </div>

                <div
                  className="relative cursor-crosshair outline-offset-[-2px] focus-visible:outline-2 focus-visible:outline-brand"
                  role="group"
                  tabIndex={0}
                  aria-label={t('steps.chart')}
                  onKeyDown={onKey}
                  onFocus={() => setActive((a) => a ?? pts.length - 1)}
                  onBlur={() => !pinned && setActive(null)}
                  onPointerMove={(e) => {
                    if (e.pointerType === 'touch') return
                    setPinned(false)
                    setActive(nearest(e.clientX, e.currentTarget.getBoundingClientRect()))
                  }}
                  onPointerLeave={(e) => e.pointerType !== 'touch' && setActive(null)}
                  onClick={(e) => {
                    const i = nearest(e.clientX, e.currentTarget.getBoundingClientRect())
                    const touch = (e.nativeEvent as PointerEvent).pointerType === 'touch'
                    // on touch the first tap shows the numbers and the second goes there
                    if (touch && !(pinned && active === i)) {
                      setActive(i)
                      setPinned(true)
                    } else go(pts[i])
                  }}
                >
                  {metrics.map((m) => {
                    const yOf = (v: number) => 8 + PH * (1 - v / m.max)
                    const val = (p: SizePoint) => p[m.key]
                    const solid: string[] = []
                    const dashed: string[] = []
                    const area: string[] = []
                    line.forEach((p, i) => {
                      const x = xOf(p.date)
                      const nx = i < line.length - 1 ? xOf(line[i + 1].date) : xEnd
                      const y = yOf(val(p))
                      ;(p.partial ? dashed : solid).push(`M${x},${y}H${nx}`)
                      area.push(i === 0 ? `M${x},${yOf(0)}V${y}H${nx}` : `V${y}H${nx}`)
                      if (i < line.length - 1) {
                        const ny = yOf(val(line[i + 1]))
                        ;(line[i + 1].partial ? dashed : solid).push(`M${nx},${y}V${ny}`)
                        area.push(`V${ny}`)
                      }
                    })
                    area.push(`V${yOf(0)}Z`)
                    const lastP = line[line.length - 1]
                    const ticks = [0, m.max / 2, m.max]
                    return (
                      <div key={m.key}>
                        <div className="sticky left-3 z-10 w-fit px-0 pt-1.5 pb-0.5" style={{ height: LABEL_H }}>
                          <span className="t-label">{t(`steps.${m.key}`)}</span>
                        </div>
                        <div className="relative">
                          {/* y labels stay at the left edge while a phone chart scrolls */}
                          <div className="sticky left-0 z-10 h-0 w-0" aria-hidden>
                            {ticks.map((v) => (
                              <span key={v} className="t-num absolute left-1 -translate-y-1/2 font-mono text-[10px] text-ink3" style={{ top: yOf(v) }}>
                                {v}
                              </span>
                            ))}
                          </div>
                          <svg width={W} height={CH} className="block" aria-hidden>
                            {ticks.map((v) => (
                              <line key={v} x1={ML} x2={xEnd} y1={yOf(v)} y2={yOf(v)} className={v === 0 ? 'stroke-line2' : 'stroke-line'} strokeWidth={1} strokeDasharray={v === 0 ? undefined : '2 3'} />
                            ))}
                            {yearTicks.map((y) => (
                              <line key={y} x1={xOf(`${y}-01-01`)} x2={xOf(`${y}-01-01`)} y1={8} y2={yOf(0)} className="stroke-line" strokeWidth={1} opacity={0.5} />
                            ))}
                            <path d={area.join('')} className="fill-ink/6" />
                            <path d={solid.join('')} className="fill-none stroke-ink" strokeWidth={2} strokeLinecap="butt" />
                            <path d={dashed.join('')} className="fill-none stroke-ink" strokeWidth={2} strokeDasharray="5 4" />
                            {pts
                              .filter((p) => p.interim)
                              .map((p) => (
                                <circle key={p.doc_id} cx={xOf(p.date)} cy={yOf(val(p))} r={3} className="fill-bg2 stroke-ink" strokeWidth={1.5} />
                              ))}
                            <text x={xEnd + 6} y={yOf(val(lastP)) + 4} className="t-num fill-ink text-[12px] font-semibold">
                              {val(lastP)}
                            </text>
                            {ap && (
                              <>
                                <line x1={ax} x2={ax} y1={8} y2={yOf(0)} className="stroke-ink2" strokeWidth={1} />
                                <circle cx={ax} cy={yOf(val(ap))} r={4.5} className="fill-ink stroke-bg2" strokeWidth={2} />
                              </>
                            )}
                          </svg>
                        </div>
                      </div>
                    )
                  })}
                  <svg width={W} height={AXIS_H} className="block" aria-hidden>
                    {yearTicks.map((y) => {
                      const show = phone ? y % 4 === 0 : y % 2 === 0
                      return (
                        <g key={y}>
                          <line x1={xOf(`${y}-01-01`)} x2={xOf(`${y}-01-01`)} y1={0} y2={5} className="stroke-line2" />
                          {show && (
                            <text x={xOf(`${y}-01-01`)} y={19} textAnchor="middle" className="fill-ink3 font-mono text-[10.5px]">
                              {y}
                            </text>
                          )}
                        </g>
                      )
                    })}
                  </svg>

                  {ap && (
                    <div
                      className="absolute top-1 z-20 w-[236px] -translate-x-1/2 rounded-lg border border-line2 bg-bg2 px-3 py-2 text-xs shadow-lift motion-safe:animate-[pop-in_170ms_var(--ease-out)]"
                      style={{ left: tipLeft, pointerEvents: pinned ? 'auto' : 'none' }}
                      role="status"
                      onClick={(e) => e.stopPropagation()}
                    >
                      <p className="font-medium text-ink">
                        <span className="t-num">{fmtDay(ap.date)}</span> <span className="font-mono text-ink2">· {t('gazette', { number: ap.number })}</span>
                      </p>
                      <p className="mt-1 text-ink">
                        <Trans
                          t={t}
                          i18nKey="steps.tipCounts"
                          values={{ ministries: fmtInt(ap.ministries), institutions: fmtInt(ap.institutions) }}
                          components={{ 0: <span className="t-num font-semibold" /> }}
                        />
                      </p>
                      {ap.interim && <p className="mt-1 text-ink2">{t('steps.interimTip', { days: t('count.days', { count: ap.inForce ?? 0, n: fmtInt(ap.inForce ?? 0) }) })}</p>}
                      {ap.partial && <p className="mt-1 text-ink2">{t('steps.partialTip')}</p>}
                      {pinned ? (
                        <Button size="sm" variant="outline" className="mt-2 h-8 w-full" onClick={() => go(ap)}>
                          {t('steps.seeDay')}
                        </Button>
                      ) : (
                        <p className="mt-1 text-ink3">{t('steps.clickSee')}</p>
                      )}
                    </div>
                  )}
                </div>
              </>
            )}
            {!cw && <div style={{ height: CHIPS_H + 2 * (LABEL_H + CH) + AXIS_H }} />}
          </div>
        </PanArea>
      </div>
      <div className="flex flex-wrap items-center gap-x-5 gap-y-1 text-xs text-ink2" aria-hidden>
        <span className="inline-flex items-center gap-1.5">
          <svg width="22" height="8">
            <line x1="0" x2="22" y1="4" y2="4" className="stroke-ink" strokeWidth={2} strokeDasharray="5 4" />
          </svg>
          {t('steps.legendPartial')}
        </span>
        <span className="inline-flex items-center gap-1.5">
          <svg width="10" height="10">
            <circle cx="5" cy="5" r="3" className="fill-bg2 stroke-ink" strokeWidth={1.5} />
          </svg>
          {t('steps.legendInterim')}
        </span>
      </div>
      <div className="sr-only">
      <Table>
        <TableCaption>{t('steps.caption')}</TableCaption>
        <TableHeader>
          <TableRow>
            <TableHead>{t('steps.colDate')}</TableHead>
            <TableHead>{t('steps.colGazette')}</TableHead>
            <TableHead>{t('steps.colMinistries')}</TableHead>
            <TableHead>{t('steps.colInstitutions')}</TableHead>
            <TableHead>{t('steps.colNote')}</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {pts.map((p) => (
            <TableRow key={p.doc_id}>
              <TableCell>{fmtDay(p.date)}</TableCell>
              <TableCell>{p.number}</TableCell>
              <TableCell>{fmtInt(p.ministries)}</TableCell>
              <TableCell>{fmtInt(p.institutions)}</TableCell>
              <TableCell>{p.interim ? t('steps.interimTip', { days: t('count.days', { count: p.inForce ?? 0, n: fmtInt(p.inForce ?? 0) }) }) : p.partial ? t('steps.partialTip') : ''}</TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
      </div>
    </section>
  )
}
