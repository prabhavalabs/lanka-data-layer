import { useQuery } from '@tanstack/react-query'
import { Check, TriangleAlert } from 'lucide-react'
import { useMemo } from 'react'
import { useTranslation } from 'react-i18next'
import { budgetYearQuery, creditOf, EXP_TYPES, isFinal, type ExpType } from '@/api/finance'
import { Combobox, type ComboItem } from '@/components/ui/combobox'
import { fmtPct } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { ColumnChart } from './ColumnChart'
import { fmtAxis, fmtRs } from './money'
import { ChartData, ChartSkeleton, ErrorBox, Note, Section, Seg } from './parts'
import { bandOf, buildTable, nameOf, namesDiffer, OVER, rateOf, UNDER } from './rows'
import { TimeChart } from './TimeChart'
import { useBudgetOverTime, useBudgetYear } from './useBudget'

type Opt = { head: string; name: string }

/** 7. Plan against outcome, year after year, for all heads together or for one. */
export function Performance() {
  const { t } = useTranslation('finances')
  const [theme] = useTheme()
  const { type, head, set, year } = useBudgetYear()
  const series = useBudgetOverTime(head, type)
  // the heads to choose from are those of the year looked at above
  const est = useQuery(budgetYearQuery('estimate', year, year > 0))
  const rev = useQuery(budgetYearQuery('revised', year, year > 0))
  const act = useQuery(budgetYearQuery('actual', year, year > 0))
  const col = categorical(theme)

  const options = useMemo<Opt[]>(() => {
    const table = buildTable({ estimate: est.data, revised: rev.data, actual: act.data }, year, type)
    return [{ head: 'total', name: t('performance.allHeads') }, ...table.rows.sort((a, b) => a.head.localeCompare(b.head)).map((r) => ({ head: r.head, name: r.name }))]
  }, [est.data, rev.data, act.data, year, type, t])

  const m = useMemo(() => {
    const { estimate, revised, actual } = series.lines
    const years = series.years
    if (!years.length) return null
    const val = (l: typeof estimate, y: number) => l?.pts.get(y)?.value ?? null
    const rate = years.map((y) => rateOf(actual?.pts.get(y)?.value, estimate?.pts.get(y)?.value) ?? null)
    const rateYears = years.filter((_, k) => rate[k] !== null)
    // the name each year's own book prints for the head, in runs of years that share it
    const names = years.map((y) => ({ year: y, name: estimate?.pts.get(y)?.label ?? revised?.pts.get(y)?.label ?? actual?.pts.get(y)?.label }))
    const runs: { from: number; to: number; name: string }[] = []
    for (const n of names) {
      const nm = nameOf(n.name)
      if (!nm) continue
      const last = runs[runs.length - 1]
      if (last && !namesDiffer({ estimate: last.name, revised: nm })) last.to = n.year
      else runs.push({ from: n.year, to: n.year, name: nm })
    }
    const firstProvisional = (line: typeof estimate) => years.find(y => line?.pts.has(y) && !isFinal(line.pts.get(y))) ?? null
    return {
      years,
      est: years.map((y) => val(estimate, y)),
      rev: years.map((y) => val(revised, y)),
      act: years.map((y) => val(actual, y)),
      rate,
      rateYears,
      runs,
      provisional: { estimate: firstProvisional(estimate), revised: firstProvisional(revised), actual: firstProvisional(actual) },
    }
  }, [series.lines, series.years])

  const items: ComboItem<Opt>[] = options.map((o) => ({ value: o.head, keywords: [o.name], data: o }))
  const current = options.find((o) => o.head === head)
  const credit = creditOf(series.fin.estimate)
  const rates = m?.rate.filter((v): v is number => v !== null) ?? []
  const avg = rates.length ? rates.reduce((s, v) => s + v, 0) / rates.length : null
  const colorOf = (v: number) => (bandOf(v) === 'under' ? col[2] : bandOf(v) === 'over' ? col[4] : col[3])

  return (
    <Section
      id="performance"
      title={t('performance.title')}
      lead={t('performance.lead')}
      controls={
        <>
          <Combobox<Opt>
            value={head}
            onChange={(it) => set({ head: it.data.head })}
            groups={[{ key: 'heads', items }]}
            label={t('performance.chooseHead')}
            placeholder={t('performance.searchHeads')}
            emptyText={t('performance.noHead')}
            triggerClassName="h-9 max-w-[19rem] min-w-[12rem] justify-between text-[13px]"
            renderValue={() => (
              <span className="flex min-w-0 items-center gap-2">
                <span className="truncate">{head === 'total' ? t('performance.allHeads') : `${head} ${current?.name ?? ''}`}</span>
              </span>
            )}
            renderItem={(it, { selected }) => (
              <span className="flex w-full items-center gap-2">
                {it.data.head !== 'total' && <span className="t-num font-mono text-[11px] text-ink3">{it.data.head}</span>}
                <span className="min-w-0 flex-1 truncate">{it.data.name}</span>
                {selected && <Check className="size-3.5" aria-hidden />}
              </span>
            )}
          />
          <Seg value={type} onChange={(v: ExpType) => set({ type: v })} label={t('ministry.type')} options={EXP_TYPES.map((v) => ({ value: v, label: t(`ministry.types.${v}`) }))} />
        </>
      }
      credits={credit ? [credit] : undefined}
    >
      {series.error ? (
        <ErrorBox error={series.error} retry={series.retry} />
      ) : series.loading ? (
        <ChartSkeleton h="h-[30rem]" />
      ) : !m ? (
        <p className="surface p-8 text-center text-[14px] text-ink2">{t('performance.empty', { head: head === 'total' ? t('performance.allHeads') : head, type: t(`ministry.types.${type}`) })}</p>
      ) : (
        <div className="flex flex-col gap-4">
          {head !== 'total' && (
            <div className="flex items-start gap-2 rounded-lg border border-warn/35 bg-warn-soft px-3.5 py-2.5 text-[13px] text-ink">
              <TriangleAlert className="mt-0.5 size-4 shrink-0 text-warn" aria-hidden />
              <div>
                <p>{t('performance.headWarning', { head })}</p>
                {m.runs.length > 0 && (
                  <ul className="mt-1.5 flex flex-col gap-0.5 text-ink2">
                    {m.runs.map((r) => (
                      <li key={r.from}>
                        <span className="t-num font-medium text-ink">{r.from === r.to ? r.from : `${r.from}–${r.to}`}</span> · {r.name}
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            </div>
          )}
          <div className="surface p-4 sm:p-5">
            <h3 className="mb-3 text-[15px] font-semibold text-ink">{t('performance.planVsActual', { type: t(`ministry.types.${type}`) })}</h3>
            <TimeChart
              years={m.years}
              lines={[
                { id: 'estimate', provisionalFrom: m.provisional.estimate, label: t('ministry.col.estimate'), color: col[3], values: m.est },
                { id: 'revised', provisionalFrom: m.provisional.revised, label: t('ministry.col.revised'), color: col[2], values: m.rev, dashed: true },
                { id: 'actual', provisionalFrom: m.provisional.actual, label: t('ministry.col.actual'), color: col[1], values: m.act },
              ]}
              fmt={fmtRs}
              fmtTick={fmtAxis}
              ariaLabel={t('performance.aria', { from: m.years[0], to: m.years[m.years.length - 1] })}
              height={260}
            />
          </div>
          <div className="surface p-4 sm:p-5">
            <div className="mb-3 flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1">
              <h3 className="text-[15px] font-semibold text-ink">{t('performance.rateTitle')}</h3>
              {avg !== null && <p className="t-num text-[12.5px] text-ink2">{t('performance.rateAverage', { pct: fmtPct(avg, 0), n: m.rateYears.length })}</p>}
            </div>
            <ColumnChart
              years={m.years}
              values={m.rate}
              reference={100}
              referenceLabel={t('performance.fullPlan')}
              colorOf={colorOf}
              ariaLabel={t('performance.rateAria')}
              tip={(k) => [
                { label: t('ministry.col.estimate'), value: m.est[k] === null ? '–' : fmtRs(m.est[k] as number) },
                { label: t('ministry.col.actual'), value: m.act[k] === null ? '–' : fmtRs(m.act[k] as number) },
              ]}
            />
            <ul className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-1.5 text-[12px] text-ink2">
              <li className="inline-flex items-center gap-1.5"><span className="size-2.5 rounded-[2px]" style={{ background: col[2] }} />{t('performance.under', { pct: UNDER })}</li>
              <li className="inline-flex items-center gap-1.5"><span className="size-2.5 rounded-[2px]" style={{ background: col[3] }} />{t('performance.within')}</li>
              <li className="inline-flex items-center gap-1.5"><span className="size-2.5 rounded-[2px]" style={{ background: col[4] }} />{t('performance.over', { pct: OVER })}</li>
            </ul>
            <ChartData
              caption={t('performance.aria', { from: m.years[0], to: m.years[m.years.length - 1] })}
              columns={[t('chart.year'), t('ministry.col.estimate'), t('ministry.col.revised'), t('ministry.col.actual'), t('ministry.col.rate')]}
              rows={[...m.years].reverse().map((y) => {
                const k = m.years.indexOf(y)
                const f = (v: number | null) => (v === null ? '–' : fmtRs(v))
                return [y, f(m.est[k]), f(m.rev[k]), f(m.act[k]), m.rate[k] === null ? '–' : fmtPct(m.rate[k] as number, 1)]
              })}
            />
          </div>
        </div>
      )}
      <Note>{t('performance.note')}</Note>
    </Section>
  )
}
