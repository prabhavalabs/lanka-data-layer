import { useTranslation } from 'react-i18next'
import type { BudgetKind } from '@/api/finance'
import { Swatch } from '@/components/charts/chartKit'
import { fmtPct } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { fmtFull, fmtRs } from './money'
import { Seg } from './parts'
import { KINDS, type Totals } from './rows'
import type { BudgetSeries } from './useBudget'

export function Precision({ full, setFull }: { full: boolean; setFull: (full: boolean) => void }) {
  const { t } = useTranslation('finances')
  return (
    <Seg
      value={full ? 'full' : 'short'}
      onChange={v => setFull(v === 'full')}
      label={t('fmt.precision')}
      options={[{ value: 'short', label: t('fmt.compact') }, { value: 'full', label: t('fmt.full') }]}
    />
  )
}

// Only compare stages in the published books. A revision is never an outturn.
export function useComparison(rows: Totals[], lines: BudgetSeries, year: number, full: boolean) {
  const { t } = useTranslation('finances')
  const [theme] = useTheme()
  const palette = categorical(theme)
  const colors = { estimate: palette[3], revised: palette[2], actual: palette[1] }
  const stages = KINDS.filter(k => rows.some(r => r[k] !== undefined))
  const max = Math.max(1, ...rows.flatMap(r => stages.map(k => r[k] ?? 0)))
  const label = (k: BudgetKind) => {
    const status = lines[k]?.pts.get(year)?.status
    const flag = status && status !== 'normal' ? (k === 'estimate' ? t('ministry.draftTag') : t('provisional')) : ''
    return [t(`ministry.col.${k}`), flag].filter(Boolean).join(' · ')
  }
  const money = (v?: number) => v === undefined ? '–' : (full ? fmtFull(v) : fmtRs(v))
  return { stages, colors, max, label, money, full, rate: stages.includes('estimate') && stages.includes('actual') }
}

type Comparison = ReturnType<typeof useComparison>

export function Legend({ view }: { view: Comparison }) {
  return (
    <ul className="flex flex-wrap gap-x-4 gap-y-1 text-[12px] text-ink2">
      {view.stages.map(k => (
        <li key={k} className="inline-flex items-center gap-1.5">
          <Swatch color={view.colors[k]} />
          {view.label(k)}
        </li>
      ))}
    </ul>
  )
}

/** Shared zero baseline and scale across the visible ranking. Values remain readable without colour or hover. */
export function ComparisonBars({ row, view }: { row: Totals; view: Comparison }) {
  return (
    <span className={`mt-1 grid items-center gap-x-3 text-[12px] leading-4 ${view.full ? 'grid-cols-[minmax(0,1fr)_9rem]' : 'grid-cols-[minmax(0,1fr)_7rem]'}`}>
      {view.stages.map(k => (
        <span key={k} className="contents">
          <span className="block h-1.5 overflow-hidden rounded-sm bg-bg3" aria-hidden>
            <span className="block h-full rounded-sm" style={{ background: view.colors[k], width: `${Math.max(0, row[k] ?? 0) * 100 / view.max}%` }} />
          </span>
          <span className="t-num text-right text-ink2">
            <span className="sr-only">{view.label(k)} </span>
            {view.money(row[k])}
          </span>
        </span>
      ))}
    </span>
  )
}

export function BudgetSummary({ view, total }: { view: Comparison; total: Totals }) {
  const { t } = useTranslation('finances')
  return (
    <dl className="grid gap-3 [grid-template-columns:repeat(auto-fit,minmax(min(100%,15rem),1fr))]">
      {view.stages.map(k => (
        <div key={k} className="surface min-w-0 px-4 py-3">
          <dt className="flex items-center gap-2 text-[12.5px] font-medium text-ink2">
            <Swatch color={view.colors[k]} />{view.label(k)}
          </dt>
          <dd className="t-num mt-1 text-lg font-semibold tracking-tight text-ink [overflow-wrap:anywhere]">{view.money(total[k])}</dd>
        </div>
      ))}
      {total.rate !== undefined && (
        <div className="surface px-4 py-3">
          <dt className="text-[12.5px] font-medium text-ink2">{t('ministry.col.rate')}</dt>
          <dd className="t-num mt-1 text-lg font-semibold text-ink">{fmtPct(total.rate, 1)}</dd>
        </div>
      )}
    </dl>
  )
}

/** Compare the whole edition with the sum of detail lines before any search or head filter. */
export function Reconciliation({ view, rows, printed }: { view: Comparison; rows: Totals[]; printed: Totals }) {
  const { t } = useTranslation('finances')
  if (!view.full) return null
  return view.stages.map(k => {
    const source = printed[k]
    if (source === undefined) return null
    const sum = rows.reduce((acc, r) => acc + (r[k] ?? 0), 0)
    if (Math.round(sum * 1e6) === Math.round(source * 1e6)) return null
    return (
      <p key={k} className="text-[12.5px] leading-relaxed text-ink2">
        <strong className="font-medium">{view.label(k)}</strong>
        {' · '}{t('ministry.reconciliation', { sum: fmtFull(sum), printed: fmtFull(source), difference: fmtFull(Math.abs(sum - source)) })}
      </p>
    )
  })
}
