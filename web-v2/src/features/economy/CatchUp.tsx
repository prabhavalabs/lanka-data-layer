import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { incomeQuery } from '@/api/economy'
import { creditOf } from '@/api/finance'
import { Slider } from '@/components/ui/slider'
import { ChartSkeleton, ErrorBox, Section } from '@/features/finances/parts'
import { intlLocale } from '@/i18n'
import { fmtInt, fmtPct } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { yearsToReach } from './model'

/** How many years of steady growth separate Sri Lanka's income per person from what other countries have today. */
export function CatchUp() {
  const { t, i18n } = useTranslation('economy')
  const [theme] = useTheme()
  const q = useQuery(incomeQuery)
  const [rate, setRate] = useState(4)
  const year = q.data?.forecastFrom ?? null
  const here = year ? q.data?.lines.get('LK')?.get(year) : undefined
  const names = new Intl.DisplayNames([intlLocale(i18n.language as 'en'), 'en'], { type: 'region' })
  const rows =
    here === undefined || !year
      ? []
      : [...(q.data?.lines ?? [])]
          .flatMap(([code, line]) => {
            const income = line.get(year)
            return income !== undefined && income > here ? [{ code, income, years: yearsToReach(here, income, rate) ?? 0 }] : []
          })
          .sort((a, b) => a.income - b.income)
  const most = Math.max(1, ...rows.map((r) => r.years))
  const color = categorical(theme)[0]
  return (
    <Section
      id="catchup"
      title={t('catchup.title')}
      lead={here !== undefined && year ? t('catchup.lead', { year, income: fmtInt(here) }) : undefined}
      credits={q.data ? [creditOf(q.data.credit)] : undefined}
    >
      {q.error ? (
        <ErrorBox error={q.error} retry={() => void q.refetch()} />
      ) : !rows.length ? (
        <ChartSkeleton h="h-[560px]" />
      ) : (
        <div className="surface p-4 sm:p-5">
          <div className="flex flex-wrap items-center gap-x-5 gap-y-3 pb-4">
            <span className="text-[13px] text-ink2">{t('catchup.rate')}</span>
            <Slider className="max-w-[320px] min-w-[180px] flex-1" min={1} max={10} step={0.1} value={[rate]} onValueChange={([v]) => setRate(v)} aria-label={t('catchup.rate')} />
            <output className="t-num w-14 text-[17px] font-semibold text-ink">{fmtPct(rate, 1)}</output>
          </div>
          <ul>
            {rows.map((r) => (
              <li key={r.code} className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 gap-y-1.5 border-t border-line py-2.5 sm:grid-cols-[minmax(0,0.8fr)_minmax(0,2fr)_90px]">
                <span className="min-w-0 text-[13px] text-ink">
                  {names.of(r.code)}
                  <span className="t-num ml-1.5 text-[11.5px] whitespace-nowrap text-ink3">{t('catchup.income', { n: fmtInt(r.income) })}</span>
                </span>
                <span className="t-num text-right text-[13px] font-medium text-ink sm:order-3">{t('catchup.years', { count: r.years })}</span>
                <span className="col-span-2 h-2.5 sm:order-2 sm:col-span-1" aria-hidden>
                  <span className="block h-full rounded-[2px]" style={{ width: `${(r.years / most) * 100}%`, background: color }} />
                </span>
              </li>
            ))}
          </ul>
          <p className="mt-3 border-t border-line pt-3 text-[12.5px] leading-relaxed text-ink2">{t('catchup.note')}</p>
        </div>
      )}
    </Section>
  )
}
