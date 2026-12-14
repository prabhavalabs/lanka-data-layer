import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { creditOf, isFinal, lineOf } from '@/api/finance'
import { categorical } from '@/lib/palettes'
import { useTheme } from '@/lib/hooks'
import { fmtPct } from '@/lib/format'
import { fmtAxis, fmtRs } from './money'
import { ChartData, ChartSkeleton, ErrorBox, Note, Section, Seg, Stat } from './parts'
import { StackedColumns, type Part } from './StackedColumns'
import { useFiscal } from './useFiscal'

const PARTS = ['salaries_wages', 'other_goods_services', 'interest', 'transfers_subsidies', 'public_investment', 'capital_transfers'] as const
type View = 'amount' | 'share'

/** 3. What the money buys: the kind of cost, by year, and how much of it is interest. */
export function Composition() {
  const { t } = useTranslation('finances')
  const [theme] = useTheme()
  const [view, setView] = useState<View>('share')
  const f = useFiscal()
  const d = f.data
  const col = categorical(theme)
  // pay, goods and services, interest and transfers are the recurrent side; investment and capital transfers the capital side
  const colour: Record<string, string> = { salaries_wages: col[0], other_goods_services: col[1], interest: col[4], transfers_subsidies: col[3], public_investment: col[5], capital_transfers: col[2], other: col[7] }
  const m = useMemo(() => {
    if (!d) return null
    const exp = d.fin['fisc.expenditure']
    const lines = Object.fromEntries(PARTS.map((p) => [p, lineOf(exp, { expenditure_type: p })]))
    const years = d.years.filter((y) => d.expenditure.pts.has(y))
    const total = years.map((y) => d.expenditure.pts.get(y)?.value ?? null)
    const parts: Part[] = PARTS.map((p) => ({ id: p, label: t(`composition.part.${p}`), color: colour[p], values: years.map((y) => lines[p]?.pts.get(y)?.value ?? null) }))
    // what is left of the total once the six parts are taken out: net lending and the swings in arrears, which can be negative
    parts.push({
      id: 'other',
      label: t('composition.part.other'),
      color: colour.other,
      values: years.map((y, k) => (total[k] === null ? null : (total[k] as number) - PARTS.reduce((s, p) => s + (lines[p]?.pts.get(y)?.value ?? 0), 0))),
    })
    return { years, total, parts, firstProv: years.find((y) => !isFinal(d.expenditure.pts.get(y))) ?? null, interest: lines.interest, invest: lines.public_investment }
  }, [d, t, theme])
  const y = d?.latest ?? 0
  const share = (num: number | undefined, den: number | undefined) => (num === undefined || !den ? undefined : (num / den) * 100)
  const spend = (yy: number) => d?.expenditure.pts.get(yy)?.value
  const intNow = share(m?.interest?.pts.get(y)?.value, spend(y))
  const intThen = share(m?.interest?.pts.get(y - 10)?.value, spend(y - 10))
  const intRev = share(m?.interest?.pts.get(y)?.value, d?.revenue.pts.get(y)?.value)
  const invNow = share(m?.invest?.pts.get(y)?.value, spend(y))
  const invThen = share(m?.invest?.pts.get(y - 10)?.value, spend(y - 10))
  const pct = (v: number | undefined) => (v === undefined ? '–' : fmtPct(v, 1))
  const share100 = view === 'share'
  return (
    <Section
      id="spending"
      title={t('composition.title')}
      lead={t('composition.lead')}
      controls={<Seg value={view} onChange={setView} label={t('composition.view')} options={[{ value: 'share', label: t('composition.share') }, { value: 'amount', label: t('composition.amount') }]} />}
      credits={d ? [creditOf(d.fin['fisc.expenditure'])] : undefined}
    >
      {f.error ? (
        <ErrorBox error={f.error} retry={f.retry} />
      ) : !d || !m ? (
        <ChartSkeleton h="h-[28rem]" />
      ) : (
        <div className="flex flex-col gap-4">
          <div className="grid grid-cols-1 gap-3 md:grid-cols-3">
            <Stat label={t('composition.interestShare')} value={pct(intNow)} sub={t('composition.interestShareSub', { year: y, then: pct(intThen), thenYear: y - 10 })} />
            <Stat label={t('composition.interestRevenue')} value={pct(intRev)} sub={t('composition.interestRevenueSub', { year: y })} />
            <Stat label={t('composition.investShare')} value={pct(invNow)} sub={t('composition.investShareSub', { year: y, then: pct(invThen), thenYear: y - 10 })} />
          </div>
          <div className="surface p-4 sm:p-5">
            <StackedColumns
              years={m.years}
              parts={m.parts}
              totals={m.total}
              share={share100}
              fmt={fmtRs}
              fmtTick={fmtAxis}
              provisionalFrom={m.firstProv}
              emphasis="interest"
              ariaLabel={t('composition.aria', { from: m.years[0], to: m.years[m.years.length - 1] })}
            />
            <ChartData
              caption={t('composition.aria', { from: m.years[0], to: m.years[m.years.length - 1] })}
              columns={[t('chart.year'), ...m.parts.map((p) => p.label), t('composition.total')]}
              rows={[...m.years].reverse().map((yy) => {
                const k = m.years.indexOf(yy)
                const tot = m.total[k]
                return [yy, ...m.parts.map((p) => (p.values[k] === null ? '–' : share100 && tot ? fmtPct(((p.values[k] as number) / tot) * 100, 1) : fmtRs(p.values[k] as number))), tot === null ? '–' : fmtRs(tot)]
              })}
            />
          </div>
        </div>
      )}
      <Note>{t('composition.note')}</Note>
    </Section>
  )
}
