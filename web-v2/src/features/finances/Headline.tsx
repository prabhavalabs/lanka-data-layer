import { useState } from 'react'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Precision } from './BudgetComparison'
import { Skeleton } from '@/components/ui/skeleton'
import { useTranslation } from 'react-i18next'
import { creditOf, isFinal } from '@/api/finance'
import { Sparkline } from '@/components/charts/Sparkline'
import { categorical } from '@/lib/palettes'
import { useTheme } from '@/lib/hooks'
import { fmtPct } from '@/lib/format'
import { fmtFull, fmtRs, fmtShareSigned } from './money'
import { ChartSkeleton, ErrorBox, Section, Stat } from './parts'
import { useFiscal } from './useFiscal'

/** 1. A Central Bank reporting year in four numbers. */
export function Headline() {
  const { t } = useTranslation('finances')
  const [theme] = useTheme()
  const f = useFiscal()
  const d = f.data
  const [selected, setSelected] = useState<number>()
  const [full, setFull] = useState(false)
  const amount = full ? fmtFull : fmtRs
  const y = selected ?? d?.latest ?? 0
  const prov = d && [d.expenditure, d.revenue, d.balance, d.debt].some(l => l.pts.has(y) && !isFinal(l.pts.get(y)))
  const trail = (line: { pts: Map<number, { value: number }> } | undefined, from: number) => (d ? d.years.filter((x) => x >= from && x <= y).map((x) => line?.pts.get(x)?.value).filter((v): v is number => v !== undefined) : [])
  const col = categorical(theme)
  const rev = d?.revenue.pts.get(y)?.value
  const exp = d?.expenditure.pts.get(y)?.value
  const bal = d?.balance.pts.get(y)?.value
  const revG = d?.revenueGdp.pts.get(y)?.value
  const expG = d?.expenditureGdp.pts.get(y)?.value
  const balG = d?.balanceGdp.pts.get(y)?.value
  const debt = d?.debt.pts.get(y)?.value
  const debtG = d?.debtGdp.pts.get(y)?.value
  return (
    <Section
      id="now"
      title={t('headline.title')}
      lead={d ? t('headline.lead', { year: y }) : !f.error && <Skeleton as="span" className="inline-block h-[1lh] w-[min(25rem,100%)] align-top" />}
      controls={
        !d && !f.error ? <Skeleton className="h-5 w-28" /> : d && (
          <div className="inline-flex max-w-full flex-wrap items-center gap-2 text-[12.5px] text-ink2">
            <Select value={String(y)} onValueChange={v => setSelected(Number(v))}>
              <SelectTrigger aria-label={t('chart.year')} className="w-auto"><SelectValue /></SelectTrigger>
              <SelectContent>
                {[...d.years].reverse().map(year => <SelectItem key={year} value={String(year)}>{year}</SelectItem>)}
              </SelectContent>
            </Select>
            <Precision full={full} setFull={setFull} />
            {prov && <span className="rounded-full border border-dashed border-line2 px-2 py-0.5 font-mono text-[10.5px] text-ink3">{t('provisional')}</span>}
          </div>
        )
      }
      credits={d ? [creditOf(d.fin['fisc.revenue'])] : undefined}
    >
      {f.error ? (
        <ErrorBox error={f.error} retry={f.retry} />
      ) : !d ? (
        <ChartSkeleton h="h-40" />
      ) : (
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
          <Stat full={full} label={t('headline.revenue')} value={rev === undefined ? '–' : amount(rev)} sub={revG === undefined ? undefined : t('headline.ofGdp', { pct: fmtPct(revG, 1) })}>
            <Sparkline data={trail(d.revenue, y - 14)} color={col[1]} width={150} height={28} />
          </Stat>
          <Stat full={full} label={t('headline.spending')} value={exp === undefined ? '–' : amount(exp)} sub={expG === undefined ? undefined : t('headline.ofGdp', { pct: fmtPct(expG, 1) })}>
            <Sparkline data={trail(d.expenditure, y - 14)} color={col[0]} width={150} height={28} />
          </Stat>
          <Stat
            full={full}
            label={t('headline.balance')}
            value={bal === undefined ? '–' : amount(bal)}
            tone={bal !== undefined && bal < 0 ? 'bad' : 'ok'}
            sub={
              <>
                {bal !== undefined && <span className="font-medium">{bal < 0 ? t('headline.deficit') : t('headline.surplus')}</span>}
                {balG !== undefined && <> · {t('headline.ofGdp', { pct: fmtShareSigned(balG, 1) })}</>}
              </>
            }
          >
            <Sparkline data={trail(d.balance, y - 14)} color={col[4]} width={150} height={28} />
          </Stat>
          <Stat full={full} label={t('headline.debt')} value={debtG === undefined ? '–' : t('headline.ofGdpShort', { pct: fmtPct(debtG, 1) })} sub={debt === undefined ? undefined : t('headline.debtAmount', { amount: amount(debt) })}>
            <Sparkline data={trail(d.debtGdp, y - 14)} color={col[3]} width={150} height={28} />
          </Stat>
        </div>
      )}
    </Section>
  )
}
