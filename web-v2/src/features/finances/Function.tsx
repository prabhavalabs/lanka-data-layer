import { useQuery } from '@tanstack/react-query'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { creditOf, finQuery, lineOf } from '@/api/finance'
import { categorical } from '@/lib/palettes'
import { useTheme } from '@/lib/hooks'
import { fmtPct } from '@/lib/format'
import { fmtAxis, fmtRs } from './money'
import { ChartData, ChartSkeleton, ErrorBox, Note, Section, Seg } from './parts'
import { StackedColumns, type Part } from './StackedColumns'
import { useFiscal } from './useFiscal'

const FUNCS = ['general_public_services', 'social_services', 'economic_services', 'other'] as const

/** 4. The four groups the Central Bank sorts spending into, to 2023. */
export function FunctionSplit() {
  const { t } = useTranslation('finances')
  const [theme] = useTheme()
  const [view, setView] = useState<'share' | 'amount'>('share')
  const q = useQuery(finQuery('fisc.expenditure_function'))
  const fiscal = useFiscal().data
  const col = categorical(theme)
  const colour: Record<string, string> = { general_public_services: col[0], social_services: col[1], economic_services: col[3], other: col[7] }
  const m = useMemo(() => {
    if (!q.data) return null
    const sum = (f: string, y: number) => {
      const r = lineOf(q.data, { expenditure_function: f, expenditure_type: 'recurrent' })?.pts.get(y)?.value
      const c = lineOf(q.data, { expenditure_function: f, expenditure_type: 'capital' })?.pts.get(y)?.value
      return r === undefined && c === undefined ? null : (r ?? 0) + (c ?? 0)
    }
    const all = lineOf(q.data, { expenditure_function: 'total', expenditure_type: 'total' })
    const ys = [...(all?.pts.keys() ?? [])].sort((a, b) => a - b)
    // the source skips a year (2020): keep it on the axis as a gap instead of joining its neighbours
    const years = ys.length ? Array.from({ length: ys[ys.length - 1] - ys[0] + 1 }, (_, k) => ys[0] + k) : []
    const total = years.map((y) => all?.pts.get(y)?.value ?? null)
    const parts: Part[] = FUNCS.map((f) => ({ id: f, label: t(`function.part.${f}`), color: colour[f], values: years.map((y) => (total[years.indexOf(y)] === null ? null : sum(f, y))) }))
    return { years, total, parts, missing: years.filter((_, k) => total[k] === null) }
  }, [q.data, t, theme]) // eslint-disable-line
  const last = m?.years[m.years.length - 1]
  const interest = fiscal && last ? lineOf(fiscal.fin['fisc.expenditure'], { expenditure_type: 'interest' })?.pts.get(last)?.value : undefined
  const other = m && last ? m.parts[3].values[m.years.indexOf(last)] : null
  const share = view === 'share'
  return (
    <Section
      id="function"
      title={t('function.title')}
      lead={t('function.lead')}
      controls={<Seg value={view} onChange={setView} label={t('composition.view')} options={[{ value: 'share', label: t('composition.share') }, { value: 'amount', label: t('composition.amount') }]} />}
      credits={q.data ? [creditOf(q.data)] : undefined}
    >
      {q.isError ? (
        <ErrorBox error={q.error} retry={() => q.refetch()} />
      ) : !m ? (
        <ChartSkeleton h="h-[26rem]" />
      ) : m.years.length === 0 ? (
        <p className="surface p-6 text-center text-[14px] text-ink2">{t('function.empty')}</p>
      ) : (
        <div className="surface p-4 sm:p-5">
          <StackedColumns
            years={m.years}
            parts={m.parts}
            totals={m.total}
            share={share}
            fmt={fmtRs}
            fmtTick={fmtAxis}
            gapLabel={t('function.noData')}
            ariaLabel={t('function.aria', { from: m.years[0], to: m.years[m.years.length - 1] })}
          />
          <ChartData
            caption={t('function.aria', { from: m.years[0], to: m.years[m.years.length - 1] })}
            columns={[t('chart.year'), ...m.parts.map((p) => p.label), t('composition.total')]}
            rows={[...m.years].reverse().map((yy) => {
              const k = m.years.indexOf(yy)
              const tot = m.total[k]
              return [yy, ...m.parts.map((p) => (p.values[k] === null ? '–' : share && tot ? fmtPct(((p.values[k] as number) / tot) * 100, 1) : fmtRs(p.values[k] as number))), tot === null ? '–' : fmtRs(tot)]
            })}
          />
        </div>
      )}
      {m && (
        <div className="flex max-w-[80ch] flex-col">
          <Note>{t('function.noteSplit', { last: last ?? '' })}</Note>
          {interest !== undefined && other !== null && last && <Note>{t('function.noteOther', { year: last, other: fmtRs(other), interest: fmtRs(interest) })}</Note>}
          {m.missing.length > 0 && <Note>{t('function.noteMissing', { years: m.missing.join(', ') })}</Note>}
        </div>
      )}
    </Section>
  )
}
