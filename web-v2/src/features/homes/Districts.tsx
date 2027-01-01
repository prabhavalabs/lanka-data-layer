import { useQuery } from '@tanstack/react-query'
import { geoMercator, geoPath } from 'd3-geo'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { basicsQuery, payQuery } from '@/api/homes'
import { Button } from '@/components/ui/button'
import { ChartSkeleton, ErrorBox, Section, Seg } from '@/features/finances/parts'
import { fmtDate, fmtPct } from '@/lib/format'
import { geo } from '@/lib/geo'
import { useTheme } from '@/lib/hooks'
import { ramp } from '@/lib/palettes'
import { cn } from '@/lib/utils'
import { classIn, homeInReach, newest, yearMean, type Plan } from './model'
import { Dial, useDistrictName, useMoney } from './shared'

const MEASURES = ['home', 'pay', 'cover', 'basics'] as const
type Measure = (typeof MEASURES)[number]
const W = 320
const H = 480
const CLASSES = 7

/** What pay buys in each district: a home, or a household's basic needs. The map and the list show the same measure. */
export function Districts({ plan }: { plan: Plan }) {
  const { t } = useTranslation('homes')
  const [theme] = useTheme()
  const money = useMoney()
  const name = useDistrictName()
  const pay = useQuery(payQuery)
  const basics = useQuery(basicsQuery)
  const shapes = useQuery({ queryKey: ['geo', 'adm2'], queryFn: geo.adm2, staleTime: Infinity })
  const [measure, setMeasure] = useState<Measure>('home')
  const [people, setPeople] = useState(4)
  const [picked, setPicked] = useState<string>()
  const drawn = useMemo(() => {
    if (!shapes.data) return []
    const path = geoPath(geoMercator().fitExtent([[6, 6], [W - 6, H - 6]], shapes.data))
    return shapes.data.features.map((f) => ({ code: f.properties.pcode, d: path(f) ?? '' }))
  }, [shapes.data])

  const year = pay.data?.periods.at(-1) ?? ''
  const month = newest(basics.data?.lines.get('LK'))?.period ?? ''
  const valueOf = (code: string): number | null => {
    const salary = pay.data?.lines.get(code)?.get(year)
    const line = basics.data?.lines.get(code)
    if (measure === 'basics') return line?.has(month) ? (line.get(month) as number) * people : null
    if (salary === undefined) return null
    if (measure === 'pay') return salary
    if (measure === 'home') return homeInReach(salary, plan)
    // pay of a year against the mean cost of the same year
    const cost = yearMean(line, year)
    return cost === null ? null : (salary / (cost * people)) * 100
  }
  const rows = [...(pay.data?.lines.keys() ?? [])]
    .filter((c) => c !== 'LK')
    .flatMap((code) => {
      const value = valueOf(code)
      return value === null ? [] : [{ code, value }]
    })
    .sort((a, b) => b.value - a.value)
  const country = valueOf('LK')
  const show = (v: number) => (measure === 'cover' ? fmtPct(v, 0) : money(v))
  const hi = rows[0]?.value ?? 1
  const lo = rows.at(-1)?.value ?? 0
  const colors = ramp('access', theme)
  const colorOf = (v: number) => colors[classIn(v, lo, hi, CLASSES)]
  const error = pay.error ?? basics.error
  const loading = !rows.length
  const at = rows.find((r) => r.code === picked)
  const needed = plan.price
  const reached = rows.filter((r) => r.value >= needed).length
  const vars = { year, month: month ? fmtDate(`${month}-01`, 'monthYear') : '', count: measure === 'home' ? plan.earners : people }
  return (
    <Section
      id="districts"
      title={t('districts.title')}
      lead={t('districts.lead')}
      controls={<Seg value={measure} onChange={setMeasure} label={t('districts.pick')} options={MEASURES.map((m) => ({ value: m, label: t(`districts.measure.${m}`) }))} />}
      credits={pay.data ? [pay.data.credit, basics.data?.credit ?? null] : undefined}
    >
      {error ? (
        <ErrorBox error={error} retry={() => { void pay.refetch(); void basics.refetch() }} />
      ) : loading ? (
        <ChartSkeleton h="h-[820px]" />
      ) : (
        <>
          <div className="surface mb-3 flex flex-wrap items-center justify-between gap-x-10 gap-y-4 p-4 sm:p-5">
            <p className="max-w-[72ch] min-w-0 flex-1 basis-[320px] text-[13.5px] leading-relaxed text-ink2">
              {t(`districts.what.${measure}`, vars)}
              {measure === 'home' && <> {t('districts.reached', { n: reached, total: rows.length, price: money(needed) })}</>}
            </p>
            {(measure === 'cover' || measure === 'basics') && (
              <div className="w-full sm:w-[260px]">
                <Dial label={t('districts.people')} value={people} shown={String(people)} min={1} max={8} step={1} onChange={setPeople} />
              </div>
            )}
          </div>
          <div className="grid grid-cols-1 gap-3 lg:grid-cols-[minmax(300px,0.72fr)_minmax(0,1fr)]">
            <div className="surface flex h-full flex-col justify-between gap-4 p-4 sm:p-5">
              <svg viewBox={`0 0 ${W} ${H}`} className="mx-auto h-auto w-full max-w-[400px]" role="img" aria-label={t('districts.map', { measure: t(`districts.measure.${measure}`) })}>
                {drawn.map(({ code, d }) => {
                  const row = rows.find((r) => r.code === code)
                  const on = code === picked
                  return (
                    <path
                      key={code}
                      d={d}
                      fill={row ? colorOf(row.value) : 'var(--bg4)'}
                      stroke={on ? 'var(--ink)' : 'var(--bg2)'}
                      strokeWidth={on ? 2 : 0.8}
                      strokeLinejoin="round"
                      className="cursor-pointer"
                      onPointerEnter={() => setPicked(code)}
                      onClick={() => setPicked(code)}
                    >
                      <title>{row ? `${name(code)}: ${show(row.value)}` : name(code)}</title>
                    </path>
                  )
                })}
              </svg>
              <div>
                <p className="min-h-[2.6em] text-[13px] leading-snug text-ink2" aria-live="polite">
                  {at ? (
                    <>
                      <span className="font-medium text-ink">{name(at.code)}</span>: <span className="t-num font-medium text-ink">{show(at.value)}</span>
                      {country !== null && <> · {t('districts.country', { value: show(country) })}</>}
                    </>
                  ) : (
                    t('districts.touch')
                  )}
                </p>
                <div className="mt-2 flex h-2.5 overflow-hidden rounded-[3px]" aria-hidden>
                  {colors.map((c) => <span key={c} className="flex-1" style={{ background: c }} />)}
                </div>
                <div className="t-num mt-1 flex justify-between text-[11.5px] text-ink3">
                  <span>{show(lo)}</span>
                  <span>{show(hi)}</span>
                </div>
              </div>
            </div>
            <ol className="surface flex h-full flex-col justify-between p-3 sm:p-4" aria-label={t(`districts.measure.${measure}`)}>
              {rows.map((r, k) => (
                <li key={r.code}>
                  <Button
                    variant="inline"
                    aria-pressed={r.code === picked}
                    onClick={() => setPicked(r.code)}
                    onPointerEnter={() => setPicked(r.code)}
                    className={cn('grid w-full grid-cols-[20px_minmax(84px,0.5fr)_minmax(0,1fr)_auto] items-center gap-x-3 rounded-md px-2 py-[5px] text-left', r.code === picked && 'bg-bg3')}
                  >
                    <span className="t-num text-[11.5px] text-ink3">{k + 1}</span>
                    <span className="min-w-0 truncate text-[13px] text-ink">{name(r.code)}</span>
                    <span className="h-2.5" aria-hidden>
                      <span className="block h-full rounded-[2px]" style={{ width: `${Math.max(1, (r.value / hi) * 100)}%`, background: colorOf(r.value) }} />
                    </span>
                    <span className="t-num text-right text-[13px] font-medium whitespace-nowrap text-ink">{show(r.value)}</span>
                  </Button>
                </li>
              ))}
            </ol>
          </div>
        </>
      )}
    </Section>
  )
}
