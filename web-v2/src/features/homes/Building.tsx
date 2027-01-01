import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { creditOf } from '@/api/finance'
import { materialsQuery } from '@/api/homes'
import { ChartSkeleton, ErrorBox, Section } from '@/features/finances/parts'
import { fmtSigned } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { change } from './model'
import { useMoney } from './shared'

const ITEMS = ['cement', 'bricks', 'sand', 'roofing_tiles', 'asbestos_corrugated', 'ceiling_sheet', 'paint_emulsion', 'paint_enamel'] as const

/** The price of building materials, first and latest year on record. */
export function Building() {
  const { t } = useTranslation('homes')
  const [theme] = useTheme()
  const money = useMoney()
  const q = useQuery(materialsQuery)
  const rows = ITEMS.flatMap((id) => {
    const line = q.data?.lines.get(id)
    const years = [...(line?.keys() ?? [])].sort()
    const [a, b] = [years[0], years.at(-1)]
    if (!line || !a || !b || a === b) return []
    return [{ id, a, b, now: line.get(b) as number, then: line.get(a) as number, by: change(line.get(b) as number, line.get(a)) as number }]
  }).sort((x, y) => y.by - x.by)
  const max = Math.max(1, ...rows.map((r) => Math.abs(r.by)))
  const color = categorical(theme)[1]
  return (
    <Section id="building" title={t('building.title')} lead={rows.length ? t('building.lead', { from: rows[0].a }) : undefined} credits={q.data ? [creditOf(q.data.credit)] : undefined}>
      {q.error ? (
        <ErrorBox error={q.error} retry={() => void q.refetch()} />
      ) : !rows.length ? (
        <ChartSkeleton h="h-[360px]" />
      ) : (
        <ul className="surface p-4 sm:p-5">
          {rows.map((r) => (
            <li key={r.id} className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 gap-y-1.5 border-t border-line py-2.5 first:border-t-0 sm:grid-cols-[minmax(0,1.1fr)_minmax(0,1fr)_84px]">
              <span className="min-w-0 text-[13px] leading-snug text-ink">
                {t(`building.${r.id}`)}
                <span className="t-num ml-1.5 text-[11.5px] text-ink3">{t('building.fromTo', { then: money(r.then), from: r.a, now: money(r.now), to: r.b })}</span>
              </span>
              <span className={`t-num text-right text-[13px] font-medium sm:order-3 ${r.by < 0 ? 'text-bad' : 'text-ink'}`}>{fmtSigned(r.by, 0)}%</span>
              <span className="col-span-2 h-2.5 sm:order-2 sm:col-span-1" aria-hidden>
                <span className="block h-full rounded-[2px]" style={{ width: `${(Math.abs(r.by) / max) * 100}%`, background: r.by < 0 ? 'var(--bad)' : color }} />
              </span>
            </li>
          ))}
        </ul>
      )}
    </Section>
  )
}
