import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { realGdpQuery } from '@/api/economy'
import { creditOf } from '@/api/finance'
import { ChartSkeleton, ErrorBox, Section, Stat } from '@/features/finances/parts'
import { fmtPct, fmtSigned } from '@/lib/format'
import { yearSoFar } from './model'

const TARGETS = [3.5, 4, 4.5, 5]

/** What the rest of the year has to do for the whole year to reach a rate. Nothing to show once the year is complete. */
export function YearTarget() {
  const { t } = useTranslation('economy')
  const q = useQuery(realGdpQuery)
  const gdp = q.data?.lines.get('gdp')
  const y = gdp ? yearSoFar(gdp) : null
  if (q.data && (!y || y.done === 4)) return null
  return (
    <Section
      id="year"
      title={y ? t('year.title', { year: y.year }) : t('year.titleWaiting')}
      lead={y && t('year.lead', { year: y.year, done: t(`year.done.d${y.done as 1 | 2 | 3}`), growth: fmtPct(y.growth, 2), before: y.year - 1, last: fmtPct(y.lastYear, 1) })}
      credits={q.data ? [creditOf(q.data.credit)] : undefined}
    >
      {q.error ? (
        <ErrorBox error={q.error} retry={() => void q.refetch()} />
      ) : !y ? (
        <ChartSkeleton h="h-32" />
      ) : (
        <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
          {TARGETS.map((target) => {
            const need = y.need(target)
            return <Stat key={target} label={t('year.target', { pct: fmtPct(target, 1) })} value={need === null ? '–' : `${fmtSigned(need)}%`} sub={t(`year.rest.d${y.done as 1 | 2 | 3}`)} />
          })}
        </div>
      )}
    </Section>
  )
}
