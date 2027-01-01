import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { creditOf } from '@/api/finance'
import { ratesQuery } from '@/api/homes'
import { Legend } from '@/components/charts/chartKit'
import { MultiLine, type LineSeries } from '@/components/charts/MultiLine'
import { ChartData, ChartSkeleton, ErrorBox, Section, Seg, Stat } from '@/features/finances/parts'
import { fmtDate, fmtNum, fmtPct } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { newest } from './model'

const LINES = ['awnlr', 'awpr', 'awnfdr', 'tbill_3m'] as const

/** What banks charge and pay, month by month. */
export function Rates() {
  const { t } = useTranslation('homes')
  const [theme] = useTheme()
  const q = useQuery(ratesQuery)
  const [span, setSpan] = useState<'5' | 'all'>('5')
  const col = categorical(theme)
  const month = (p: string) => fmtDate(`${p}-01`, 'monthYear')
  const last = newest(q.data?.lines.get('awnlr'))
  const from = last && span === '5' ? `${Number(last.period.slice(0, 4)) - 5}${last.period.slice(4)}` : ''
  const series: LineSeries[] = LINES.map((id, k) => ({
    id,
    label: t(`rates.${id}`),
    color: col[k],
    points: [...(q.data?.lines.get(id) ?? [])].filter(([p]) => p >= from).sort(([a], [b]) => (a < b ? -1 : 1)).map(([period, y]) => ({ t: new Date(`${period}-01T00:00:00`), period, y })),
  }))
  const periods = [...new Set(series.flatMap((s) => s.points.map((p) => p.period)))].sort().reverse()
  return (
    <Section
      id="rates"
      title={t('rates.title')}
      lead={last ? t('rates.lead', { month: month(last.period) }) : undefined}
      controls={<Seg value={span} onChange={setSpan} label={t('rates.pick')} options={[{ value: '5', label: t('rates.five') }, { value: 'all', label: t('rates.all') }]} />}
      credits={q.data ? [creditOf(q.data.credit)] : undefined}
    >
      {q.error ? (
        <ErrorBox error={q.error} retry={() => void q.refetch()} />
      ) : !last ? (
        <ChartSkeleton h="h-[460px]" />
      ) : (
        <>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
            {LINES.map((id) => {
              const n = newest(q.data?.lines.get(id))
              return <Stat key={id} label={t(`rates.${id}`)} value={n ? fmtPct(n.value, 2) : '–'} sub={n?.before !== undefined ? t('rates.yearBefore', { value: fmtPct(n.before, 2) }) : undefined} />
            })}
          </div>
          <div className="surface mt-3 p-4 sm:p-5">
            <MultiLine series={series} unit={t('rates.unit')} yFmt={(v) => fmtNum(v)} xLabel={month} height={280} zero ariaLabel={t('rates.title')} />
            <Legend className="mt-3" items={series.map((s) => ({ label: s.label, color: s.color, kind: 'line' }))} />
            <ChartData
              caption={t('rates.title')}
              columns={[t('prices.month'), ...series.map((s) => s.label)]}
              rows={periods.map((p) => [month(p), ...series.map((s) => { const y = s.points.find((x) => x.period === p)?.y; return y == null ? '–' : fmtPct(y, 2) })])}
            />
          </div>
        </>
      )}
    </Section>
  )
}
