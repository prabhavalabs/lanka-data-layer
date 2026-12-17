import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { creditOf, isFinal } from '@/api/finance'
import { categorical, diverging } from '@/lib/palettes'
import { useTheme } from '@/lib/hooks'
import { fmtPct } from '@/lib/format'
import { fmtAxis, fmtRs, fmtShareSigned } from './money'
import { ChartData, ChartSkeleton, ErrorBox, Note, Section, Seg } from './parts'
import { TimeChart } from './TimeChart'
import { useFiscal } from './useFiscal'

type Unit = 'rs' | 'gdp'

/** 2. Revenue against spending, and the gap, from 1990. */
export function Overview() {
  const { t } = useTranslation('finances')
  const [theme] = useTheme()
  const [unit, setUnit] = useState<Unit>('rs')
  const f = useFiscal()
  const d = f.data
  const col = categorical(theme)
  const div = diverging(theme)
  const gdp = unit === 'gdp'
  const view = useMemo(() => {
    if (!d) return null
    const r = gdp ? d.revenueGdp : d.revenue
    const e = gdp ? d.expenditureGdp : d.expenditure
    const b = gdp ? d.balanceGdp : d.balance
    const years = d.years.filter((y) => r.pts.has(y) || e.pts.has(y))
    const get = (l: typeof r) => years.map((y) => l.pts.get(y)?.value ?? null)
    const firstProv = years.find((y) => !isFinal(e.pts.get(y)) || !isFinal(r.pts.get(y))) ?? null
    return { years, rev: get(r), exp: get(e), bal: get(b), firstProv }
  }, [d, gdp])
  const fmt = gdp ? (v: number) => fmtPct(v, 1) : fmtRs
  const tick = gdp ? (v: number) => fmtPct(v, 0) : fmtAxis
  return (
    <Section
      id="balance"
      title={t('overview.title')}
      lead={t('overview.lead')}
      controls={<Seg value={unit} onChange={setUnit} label={t('overview.unit')} options={[{ value: 'rs', label: t('overview.rs') }, { value: 'gdp', label: t('overview.gdp') }]} />}
      credits={d ? [creditOf(d.fin['fisc.revenue'])] : undefined}
    >
      <div className="surface p-4 sm:p-5">
        {f.error ? (
          <ErrorBox error={f.error} retry={f.retry} />
        ) : !view ? (
          <ChartSkeleton h="h-[26rem]" />
        ) : (
          <>
            <TimeChart
              years={view.years}
              lines={[
                { id: 'rev', label: t('overview.revenue'), color: col[1], values: view.rev },
                { id: 'exp', label: t('overview.spending'), color: col[0], values: view.exp },
              ]}
              bars={{ label: t('overview.balance'), values: view.bal, positive: div[0], negative: div[6], positiveLabel: t('headline.surplus'), negativeLabel: t('headline.deficit') }}
              fmt={fmt}
              fmtTick={tick}
              provisionalFrom={view.firstProv}
              ariaLabel={t('overview.aria', { from: view.years[0], to: view.years[view.years.length - 1] })}
            />
            <ChartData
              caption={t('overview.aria', { from: view.years[0], to: view.years[view.years.length - 1] })}
              columns={[t('chart.year'), t('overview.revenue'), t('overview.spending'), t('overview.balance')]}
              rows={[...view.years].reverse().map((y) => {
                const k = view.years.indexOf(y)
                const c = (v: number | null) => (v === null ? '–' : gdp ? (v < 0 ? fmtShareSigned(v, 1) : fmtPct(v, 1)) : fmtRs(v))
                return [y, c(view.rev[k]), c(view.exp[k]), c(view.bal[k])]
              })}
            />
          </>
        )}
      </div>
      <Note>{t('overview.note')}</Note>
    </Section>
  )
}
