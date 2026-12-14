// One column per year against a reference line (100 % of the plan): how much of the budget was spent.
import { scaleBand, scaleLinear } from 'd3-scale'
import { useMemo } from 'react'
import { useTranslation } from 'react-i18next'
import { AXIS_TEXT, ChartTip, TipRow, TipTitle, useMeasure } from '@/components/charts/chartKit'
import { fmtPct } from '@/lib/format'
import { useCursor, yearTicks } from './cursor'

const M = { l: 54, r: 14, t: 12, b: 24 }

export function ColumnChart({
  years,
  values,
  reference,
  referenceLabel,
  colorOf,
  tip,
  ariaLabel,
  height = 168,
}: {
  years: number[]
  values: (number | null)[]
  reference: number
  referenceLabel: string
  colorOf: (v: number) => string
  /** the extra rows of the tooltip for a year */
  tip?: (k: number) => { label: string; value: string }[]
  ariaLabel: string
  height?: number
}) {
  const { t } = useTranslation('finances')
  const [ref, w] = useMeasure<HTMLDivElement>()
  const n = years.length
  const sx = useMemo(() => scaleBand<number>(years, [M.l, w - M.r]), [years, w])
  const step = sx.step()
  const cur = useCursor(n, M.l, step)
  const have = values.filter((v): v is number => v !== null)
  const sy = scaleLinear([0, Math.max(reference * 1.2, ...have)], [height - M.b, M.t]).nice(4)
  const bw = Math.max(3, step * 0.62)
  const px = (k: number) => (sx(years[k]) ?? 0) + step / 2
  const i = cur.idx
  return (
    <div ref={ref} className="relative" data-chart>
      <div role="group" tabIndex={0} aria-label={`${ariaLabel}. ${t('chart.keys')}`} className="rounded-md outline-offset-2" onPointerMove={cur.at} onPointerLeave={cur.clear} onKeyDown={cur.key} onBlur={cur.clear}>
        <svg width={w} height={height} viewBox={`0 0 ${w} ${height}`} className="block touch-pan-y select-none" aria-hidden>
          {sy.ticks(4).map((v) => (
            <g key={v}>
              <line x1={M.l} x2={w - M.r} y1={sy(v)} y2={sy(v)} stroke={v === 0 ? 'var(--chart-axis)' : 'var(--chart-grid)'} />
              <text x={M.l - 8} y={sy(v)} dy="0.32em" textAnchor="end" {...AXIS_TEXT}>
                {fmtPct(v, 0)}
              </text>
            </g>
          ))}
          {values.map((v, k) =>
            v === null ? (
              <text key={k} x={px(k)} y={sy(0) - 6} textAnchor="middle" {...AXIS_TEXT}>
                –
              </text>
            ) : (
              <rect key={k} x={px(k) - bw / 2} y={sy(v)} width={bw} height={Math.max(1, sy(0) - sy(v))} rx={Math.min(3, bw / 3)} fill={colorOf(v)} fillOpacity={i === null || i === k ? 1 : 0.55} />
            ),
          )}
          <line x1={M.l} x2={w - M.r} y1={sy(reference)} y2={sy(reference)} stroke="var(--ink)" strokeWidth={1.25} strokeDasharray="5 3" />
          <text x={w - M.r} y={sy(reference) - 5} textAnchor="end" {...AXIS_TEXT} fill="var(--ink2)">
            {referenceLabel}
          </text>
          {yearTicks(years, w).map((y) => (
            <text key={y} x={px(years.indexOf(y))} y={height - 6} textAnchor="middle" {...AXIS_TEXT}>
              {y}
            </text>
          ))}
        </svg>
      </div>
      {i !== null && (
        <ChartTip
          width={w}
          tip={{
            x: px(i),
            y: M.t + 8,
            body: (
              <>
                <TipTitle>{years[i]}</TipTitle>
                <TipRow mark="none" label={t('performance.executionRate')} value={values[i] === null ? '–' : fmtPct(values[i] as number, 1)} />
                {tip?.(i).map((r) => <TipRow key={r.label} mark="none" label={r.label} value={r.value} />)}
              </>
            ),
          }}
        />
      )}
    </div>
  )
}
