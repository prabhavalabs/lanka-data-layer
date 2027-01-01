import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { growthQuery } from '@/api/economy'
import { creditOf } from '@/api/finance'
import { Sparkline } from '@/components/charts/Sparkline'
import { ChartData, ChartSkeleton, ErrorBox, Section, Seg, Stat } from '@/features/finances/parts'
import { fmtSigned } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { useQuarterName } from './labels'
import { SECTORS, yearBefore } from './model'
import { QuarterChart } from './QuarterChart'

const LINES = ['gdp', ...SECTORS] as const
type Line = (typeof LINES)[number]

const pct = (v: number | undefined) => (v === undefined ? '–' : `${fmtSigned(v)}%`)

/** The newest quarter in four numbers, then every quarter since 2016. */
export function Growth() {
  const { t } = useTranslation('economy')
  const [theme] = useTheme()
  const name = useQuarterName()
  const q = useQuery(growthQuery)
  const [line, setLine] = useState<Line>('gdp')
  const col = categorical(theme)
  const gdp = q.data?.lines.get('gdp')
  const quarters = gdp ? [...gdp.keys()].sort() : []
  const latest = quarters.at(-1)
  const picked = q.data?.lines.get(line)
  const shown = quarters.filter((k) => picked?.has(k))
  const values = shown.map((k) => picked?.get(k) as number)
  const credits = q.data ? [creditOf(q.data.credit)] : undefined
  if (q.error) return <ErrorBox error={q.error} retry={() => void q.refetch()} />
  return (
    <>
      <Section id="now" title={t('now.title')} lead={latest ? t('now.lead', { quarter: name(latest) }) : t('now.leadWaiting')}>
        {!latest ? (
          <ChartSkeleton h="h-40" />
        ) : (
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
            {LINES.map((id, k) => {
              const s = q.data?.lines.get(id)
              const v = s?.get(latest)
              return (
                <Stat key={id} label={t(`line.${id}`)} value={pct(v)} tone={v !== undefined && v < 0 ? 'bad' : 'ok'} sub={t('now.yearBefore', { value: pct(s?.get(yearBefore(latest))) })}>
                  <Sparkline data={quarters.slice(-12).flatMap((p) => s?.get(p) ?? [])} color={col[k]} width={150} height={28} />
                </Stat>
              )
            })}
          </div>
        )}
      </Section>
      <Section
        id="growth"
        title={t('growth.title')}
        lead={t('growth.lead')}
        controls={<Seg value={line} onChange={setLine} label={t('growth.pick')} options={LINES.map((id) => ({ value: id, label: t(`line.${id}`) }))} />}
        credits={credits}
      >
        {!latest ? (
          <ChartSkeleton h="h-[320px]" />
        ) : (
          <div className="surface p-4 sm:p-5">
            <QuarterChart quarters={shown} values={values} up={col[1]} down="var(--bad)" label={t(`line.${line}`)} />
            <ChartData caption={t('growth.title')} columns={[t('growth.quarter'), ...LINES.map((id) => t(`line.${id}`))]} rows={[...quarters].reverse().map((k) => [name(k), ...LINES.map((id) => pct(q.data?.lines.get(id)?.get(k)))])} />
          </div>
        )}
      </Section>
    </>
  )
}
