import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { creditOf } from '@/api/finance'
import { askingQuery, landQuery, pricesQuery } from '@/api/homes'
import { Legend } from '@/components/charts/chartKit'
import { MultiLine, type LineSeries } from '@/components/charts/MultiLine'
import { ChartData, ChartSkeleton, ErrorBox, Section, Stat } from '@/features/finances/parts'
import { fmtDate, fmtNum, fmtSigned } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { change, commonStart, newest, rebase } from './model'

const TYPES = ['lands', 'houses', 'condominiums'] as const
const pct = (v: number | null) => (v === null ? '–' : `${fmtSigned(v)}%`)

/** What sellers ask in Colombo district, beside the price of everything else. */
export function Prices() {
  const { t } = useTranslation('homes')
  const [theme] = useTheme()
  const asking = useQuery(askingQuery)
  const cpi = useQuery(pricesQuery)
  const land = useQuery(landQuery)
  const col = categorical(theme)
  const error = asking.error ?? cpi.error
  const all = cpi.data?.lines.get('total')
  const named = [...TYPES.map((id) => ({ id, line: asking.data?.lines.get(id) })), { id: 'everything' as const, line: all }]
  const start = commonStart(named.map((n) => n.line))
  const month = (p: string) => fmtDate(`${p}-01`, 'monthYear')
  const series: LineSeries[] = start
    ? named.map(({ id, line }, k) => ({
        id,
        label: t(`prices.type.${id}`),
        color: id === 'everything' ? 'var(--ink3)' : col[k],
        dashed: id === 'everything',
        points: rebase(line!, start).map(([period, y]) => ({ t: new Date(`${period}-01T00:00:00`), period, y })),
      }))
    : []
  const last = newest(asking.data?.lines.get('houses'))
  const gov = newest(land.data?.lines.get('residential'))
  const sinceStart = (line?: Map<string, number>) => (line && start && last ? change(line.get(last.period) ?? NaN, line.get(start)) : null)
  const periods = [...new Set(series.flatMap((s) => s.points.map((p) => p.period)))].sort().reverse()
  return (
    <Section
      id="prices"
      title={t('prices.title')}
      lead={last && start ? t('prices.lead', { month: month(last.period), start: month(start), houses: pct(sinceStart(asking.data?.lines.get('houses'))), everything: pct(sinceStart(all)) }) : undefined}
      credits={asking.data ? [creditOf(asking.data.credit), creditOf(cpi.data?.credit), creditOf(land.data?.credit)] : undefined}
    >
      {error ? (
        <ErrorBox error={error} retry={() => { void asking.refetch(); void cpi.refetch() }} />
      ) : !last || !series.length ? (
        <ChartSkeleton h="h-[460px]" />
      ) : (
        <>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
            {TYPES.map((id) => {
              const n = newest(asking.data?.lines.get(id))
              return <Stat key={id} label={t(`prices.type.${id}`)} value={pct(n && change(n.value, n.before))} sub={n ? t('prices.onYear', { month: month(n.period) }) : undefined} />
            })}
            <Stat
              label={t('prices.government')}
              value={pct(gov && change(gov.value, gov.before))}
              sub={gov ? t(gov.period.endsWith('H1') ? 'prices.firstHalf' : 'prices.secondHalf', { year: gov.period.slice(0, 4) }) : undefined}
            />
          </div>
          <div className="surface mt-3 p-4 sm:p-5">
            <MultiLine series={series} unit={t('prices.unit', { start: month(start!) })} yFmt={(v) => fmtNum(v)} xLabel={month} height={280} ariaLabel={t('prices.title')} />
            <Legend className="mt-3" items={series.map((s) => ({ label: s.label, color: s.color, kind: s.dashed ? 'dashed' : 'line' }))} />
            <p className="mt-3 border-t border-line pt-3 text-[12.5px] leading-relaxed text-ink2">{t('prices.note')}</p>
            <ChartData
              caption={t('prices.title')}
              columns={[t('prices.month'), ...series.map((s) => s.label)]}
              rows={periods.map((p) => [month(p), ...series.map((s) => { const y = s.points.find((x) => x.period === p)?.y; return y == null ? '–' : fmtNum(y, 1, 1) })])}
            />
          </div>
        </>
      )}
      {land.error && !error && <p className="mt-2 text-[12.5px] text-ink3">{t('partial')}</p>}
    </Section>
  )
}
