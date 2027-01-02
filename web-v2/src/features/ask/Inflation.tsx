import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { imfQuery, lineOf, newestEdition, sourceQuery, worldBankQuery } from '@/api/ask'
import { creditOf } from '@/api/finance'
import { Legend } from '@/components/charts/chartKit'
import { MultiLine, type LineSeries } from '@/components/charts/MultiLine'
import { ErrorBox, Note, Section, Stat } from '@/features/finances/parts'
import { Dial } from '@/features/homes/shared'
import { fmtDate, fmtNum, fmtPct, fmtSigned } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { carryOn, onYear, paceFor, paceNow, relate, yearOf, type Line } from './model'
import { Sides, Verdict, Waiting, type Reason } from './parts'

const YEAR = '2027'
const month = (p: string) => fmtDate(`${p}-01`, 'monthYear')
/** The agreement of 1 October 2026 between the Minister of Finance and the Central Bank. */
const TARGET = { middle: 5, margin: 2, ref: '2508/28', href: '/v2/documents/gze-2508-28/en.pdf' }

/** What the forecasts say about inflation in 2027, and what prices would have to do for them to be right. */
export function Inflation() {
  const { t } = useTranslation('ask')
  const [theme] = useTheme()
  const col = categorical(theme)
  const cpi = useQuery(sourceQuery('cpi'))
  const imf = useQuery(imfQuery)
  const bank = useQuery(worldBankQuery)
  const fx = useQuery(sourceQuery('fx'))
  const rate = useQuery(sourceQuery('rate'))
  const [typed, setPace] = useState<number | null>(null)
  const index = lineOf('cpi.total', cpi.data)
  const error = cpi.error ?? imf.error ?? bank.error
  if (error) return <div className="mt-8"><ErrorBox error={error} retry={() => { void cpi.refetch(); void imf.refetch(); void bank.refetch() }} /></div>
  const fund = newestEdition(imf.data)
  const edition = newestEdition(bank.data)
  const forecast = fund?.[1].get(YEAR)
  const world = edition?.[1].get(YEAR)
  if (!index || !fund || !edition || forecast === undefined || world === undefined) return <Waiting />
  const past = onYear(index)
  const last = [...past.keys()].sort().at(-1)!
  const now = past.get(last)!
  const before = String(Number(YEAR) - 1)
  const current = paceNow(index)
  const needed = paceFor(index, YEAR, forecast)
  const pace = typed ?? Math.round(needed * 20) / 20
  const ahead = (p: number): Line => onYear(carryOn(index, p, 12 - (last.startsWith(YEAR) ? Number(last.slice(5)) : 0)))
  const path = ahead(pace)
  const mean = yearOf(path, YEAR)
  const same = yearOf(ahead(current), YEAR)
  const pts = (l: Line, from: string) => [...l].filter(([p]) => p >= from).sort(([x], [y]) => (x < y ? -1 : 1)).map(([period, y]) => ({ t: new Date(`${period}-01T00:00:00`), period, y }))
  const flat = (v: number) => pts(path, '2024-01').map((p) => ({ ...p, y: v }))
  const series: LineSeries[] = [
    { id: 'past', label: t('inflation.past'), color: col[0], points: pts(past, '2024-01') },
    { id: 'path', label: t('inflation.path', { pace: fmtPct(pace, 2) }), color: col[1], dashed: true, points: pts(path, last) },
    { id: 'hi', label: t('inflation.band', { lo: fmtPct(TARGET.middle - TARGET.margin, 0), hi: fmtPct(TARGET.middle + TARGET.margin, 0) }), color: 'var(--ink3)', dashed: true, points: flat(TARGET.middle + TARGET.margin) },
    { id: 'lo', label: '', color: 'var(--ink3)', dashed: true, points: flat(TARGET.middle - TARGET.margin) },
  ]
  const done = yearOf(past, before)
  // only a forecast made while the year was still running says how far forecasts miss
  const guessImf = fund[0].startsWith(before) ? fund[1].get(before) : undefined
  const usd = fx.data && onYear(lineOf('fx.USD', fx.data) ?? new Map())
  const usdLast = usd && [...usd.keys()].sort().at(-1)
  const food = lineOf('cpi.food', cpi.data)
  const link = usd && food && relate(onYear(food), usd)
  const loans = lineOf('rate.awnlr', rate.data)
  const loanChange = loans && onYear(loans, true)
  const loanLast = loanChange && [...loanChange.keys()].sort().at(-1)
  const up: Reason[] = [
    ...(now > TARGET.middle + TARGET.margin ? [{ id: 'now', figure: fmtPct(now), text: t('inflation.up.now', { month: month(last), hi: fmtPct(TARGET.middle + TARGET.margin, 0) }) }] : []),
    { id: 'pace', figure: fmtPct(current, 2), text: t('inflation.up.pace', { needed: fmtPct(needed, 2) }) },
    ...(usd && usdLast && link && link.strength !== 'none' && usd.get(usdLast)! > 0 ? [{ id: 'usd', figure: `${fmtSigned(usd.get(usdLast)!)}%`, text: t('inflation.up.usd', { month: month(usdLast), r: fmtNum(link.r, 2, 2) }) }] : []),
    ...(done !== null && guessImf !== undefined && done > guessImf ? [{ id: 'missed', figure: fmtPct(done), text: t('inflation.up.missed', { year: before, month: month(fund[0]), imf: fmtPct(guessImf) }) }] : []),
  ]
  const down: Reason[] = [
    { id: 'imf', figure: fmtPct(forecast), text: t('inflation.down.imf', { year: YEAR, month: month(fund[0]) }) },
    { id: 'wb', figure: fmtPct(world), text: t('inflation.down.wb', { year: YEAR, month: month(edition[0]) }) },
    ...(loanChange && loanLast && loanChange.get(loanLast)! > 0 ? [{ id: 'loans', figure: t('points', { n: fmtSigned(loanChange.get(loanLast)!) }), text: t('inflation.down.loans', { month: month(loanLast) }) }] : []),
    {
      id: 'target', figure: fmtPct(TARGET.middle, 0),
      text: <>{t('inflation.down.target', { margin: TARGET.margin })} <a href={TARGET.href} target="_blank" rel="noreferrer noopener" className="link-draw text-ink">{t('inflation.gazette', { ref: TARGET.ref })}</a></>,
    },
  ]
  return (
    <>
      <Verdict label={t('answer')} more={t('inflation.more', { current: fmtPct(current, 2), before, needed: fmtPct(needed, 2), same: fmtPct(same ?? 0) })}>
        {t('inflation.verdict', { year: YEAR, lo: fmtPct(Math.min(forecast, world)), hi: fmtPct(Math.max(forecast, world)), now: fmtPct(now), month: month(last) })}
      </Verdict>
      <Section id="try" title={t('inflation.tryTitle')} lead={t('inflation.tryLead')} credits={[creditOf(cpi.data?.credit), creditOf(imf.data?.credit), creditOf(bank.data?.credit)]}>
        <div className="grid grid-cols-1 gap-3 lg:grid-cols-[minmax(0,1.9fr)_minmax(260px,1fr)]">
          <div className="surface h-full p-4 sm:p-5">
            <MultiLine series={series} unit={t('inflation.unit')} yFmt={(v) => fmtNum(v)} xLabel={month} height={330} ariaLabel={t('inflation.tryTitle')} />
            <Legend className="mt-3" items={series.filter((s) => s.label).map((s) => ({ label: s.label, color: s.color, kind: s.dashed ? 'dashed' : 'line' }))} />
          </div>
          <div className="grid h-full grid-cols-1 gap-3">
            <div className="surface flex flex-col justify-center p-4 sm:p-5">
              <Dial label={t('inflation.pace')} value={pace} shown={fmtPct(pace, 2)} min={-0.5} max={2} step={0.05} onChange={setPace} hint={t('inflation.paceHint', { current: fmtPct(current, 2), before })} />
            </div>
            <Stat label={t('inflation.average', { year: YEAR })} value={fmtPct(mean ?? 0)} sub={t('inflation.averageSub')} />
            <Stat label={month(`${YEAR}-12`)} value={fmtPct(path.get(`${YEAR}-12`) ?? 0)} sub={t('inflation.endSub')} />
          </div>
        </div>
      </Section>
      <Section id="reasons" title={t('inflation.reasons')} lead={t('reasonsLead')} credits={[creditOf(fx.data?.credit), creditOf(rate.data?.credit)]}>
        <Sides forTitle={t('inflation.downTitle')} againstTitle={t('inflation.upTitle')} good={down} bad={up} />
        <Note>{t('inflation.note')}</Note>
      </Section>
    </>
  )
}
