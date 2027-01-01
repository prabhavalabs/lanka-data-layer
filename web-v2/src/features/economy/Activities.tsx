import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { currentQuery, growthQuery } from '@/api/economy'
import { creditOf } from '@/api/finance'
import { Button } from '@/components/ui/button'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { ChartSkeleton, ErrorBox, Section, Seg } from '@/features/finances/parts'
import { fmtPct, fmtSigned } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { useQuarterName } from './labels'
import { activityRows, SECTORS, type ActivityRow, type Sector } from './model'

const ENDS = 8

/** Bars from a shared zero line, on one scale for the whole section. Very large rates are cut at the edge and say so in their number. */
function Rows({ rows, max, up }: { rows: ActivityRow[]; max: number; up: string }) {
  const { t } = useTranslation('economy')
  return (
    <ul className="flex flex-col">
      {rows.map((r) => {
        const width = (Math.min(Math.abs(r.growth), max) / max) * 50
        return (
          <li key={r.id} className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 gap-y-1.5 border-t border-line py-2.5 first:border-t-0 sm:grid-cols-[minmax(0,1.15fr)_minmax(0,1fr)_72px]">
            <span className="min-w-0 text-[13px] leading-snug text-ink">
              {t(`activity.${r.id}` as 'activity.rice')}
              {r.share !== undefined && <span className="ml-1.5 text-[11.5px] whitespace-nowrap text-ink3">{t('activities.share', { pct: fmtPct(r.share, 1) })}</span>}
            </span>
            <span className={`t-num text-right text-[13px] font-medium sm:order-3 ${r.growth < 0 ? 'text-bad' : 'text-ink'}`}>{fmtSigned(r.growth)}%</span>
            <span className="relative col-span-2 h-2.5 sm:order-2 sm:col-span-1" aria-hidden>
              <span className="absolute inset-y-[-3px] left-1/2 w-px bg-line2" />
              <span className="absolute inset-y-0 rounded-[2px]" style={{ width: `${width}%`, [r.growth < 0 ? 'right' : 'left']: '50%', background: r.growth < 0 ? 'var(--bad)' : up }} />
            </span>
          </li>
        )
      })}
    </ul>
  )
}

/** Which of the 49 activities grew and which shrank, in any quarter. */
export function Activities() {
  const { t } = useTranslation('economy')
  const [theme] = useTheme()
  const name = useQuarterName()
  const growth = useQuery(growthQuery)
  const current = useQuery(currentQuery)
  const [picked, setPicked] = useState<string>()
  const [sector, setSector] = useState<Sector | 'all'>('all')
  const [full, setFull] = useState(false)
  const quarters = [...(growth.data?.lines.get('gdp')?.keys() ?? [])].sort().reverse()
  const quarter = picked ?? quarters[0]
  const rows = growth.data && quarter ? activityRows(growth.data.lines, current.data?.lines ?? new Map(), quarter, sector) : []
  const grew = rows.filter((r) => r.growth > 0).length
  const shrank = rows.filter((r) => r.growth < 0).length
  // the scale ends at the ninth tenth, so that one activity growing 300 % does not flatten the others
  const sizes = rows.map((r) => Math.abs(r.growth)).sort((a, b) => a - b)
  const max = Math.max(5, sizes[Math.floor(sizes.length * 0.9)] ?? 0)
  const ends = Math.min(ENDS, Math.floor(rows.length / 2))
  const up = categorical(theme)[1]
  const error = growth.error
  return (
    <Section
      id="activities"
      title={t('activities.title')}
      lead={rows.length > 0 ? t('activities.lead', { quarter: name(quarter), total: rows.length, grew, shrank }) : t('activities.leadWaiting')}
      controls={
        quarters.length > 0 && (
          <>
            <Seg value={sector} onChange={setSector} label={t('activities.pick')} options={(['all', ...SECTORS] as const).map((s) => ({ value: s, label: t(`line.${s}`) }))} />
            <Select value={quarter} onValueChange={setPicked}>
              <SelectTrigger aria-label={t('growth.quarter')} className="w-auto">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {quarters.map((q) => (
                  <SelectItem key={q} value={q}>
                    {name(q)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </>
        )
      }
      credits={growth.data ? [creditOf(growth.data.credit)] : undefined}
    >
      {error ? (
        <ErrorBox error={error} retry={() => void growth.refetch()} />
      ) : !rows.length ? (
        <ChartSkeleton h="h-[420px]" />
      ) : (
        <>
          {full ? (
            <div className="surface p-4 sm:p-5">
              <Rows rows={rows} max={max} up={up} />
            </div>
          ) : (
            <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
              <div className="surface p-4 sm:p-5">
                <h3 className="mb-2 text-[14px] font-medium text-ink">{t('activities.fastest')}</h3>
                <Rows rows={rows.slice(0, ends)} max={max} up={up} />
              </div>
              <div className="surface p-4 sm:p-5">
                <h3 className="mb-2 text-[14px] font-medium text-ink">{t('activities.slowest')}</h3>
                <Rows rows={rows.slice(-ends).reverse()} max={max} up={up} />
              </div>
            </div>
          )}
          <Button variant="outline" size="sm" className="mt-3" aria-pressed={full} onClick={() => setFull(!full)}>
            {full ? t('activities.showEnds') : t('activities.showAll', { total: rows.length })}
          </Button>
        </>
      )}
    </Section>
  )
}
