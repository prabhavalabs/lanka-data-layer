// One column per quarter above or below zero: growth on the same quarter of the year before.
import { scaleBand, scaleLinear } from 'd3-scale'
import { useMemo } from 'react'
import { useTranslation } from 'react-i18next'
import { AXIS_TEXT, ChartTip, TipRow, TipTitle, useMeasure } from '@/components/charts/chartKit'
import { useCursor } from '@/features/finances/cursor'
import { fmtNum, fmtSigned } from '@/lib/format'
import { quarterParts } from './model'
import { useQuarterName } from './labels'

const M = { l: 44, r: 8, t: 12, b: 24 }

export function QuarterChart({ quarters, values, up, down, label, height = 260 }: { quarters: string[]; values: number[]; up: string; down: string; label: string; height?: number }) {
  const { t } = useTranslation('economy')
  const name = useQuarterName()
  const [ref, w] = useMeasure<HTMLDivElement>()
  const sx = useMemo(() => scaleBand<string>(quarters, [M.l, w - M.r]), [quarters, w])
  const step = sx.step()
  const cur = useCursor(quarters.length, M.l, step)
  const sy = scaleLinear([Math.min(0, ...values), Math.max(0, ...values)], [height - M.b, M.t]).nice(5)
  const bw = Math.max(2, step * 0.7)
  const px = (k: number) => (sx(quarters[k]) ?? 0) + step / 2
  const i = cur.idx
  return (
    <div ref={ref} className="relative" data-chart>
      <div role="group" tabIndex={0} aria-label={`${label}. ${t('growth.keys')}`} className="rounded-md outline-offset-2" onPointerMove={cur.at} onPointerLeave={cur.clear} onKeyDown={cur.key} onBlur={cur.clear}>
        <svg width={w} height={height} viewBox={`0 0 ${w} ${height}`} className="block touch-pan-y select-none" aria-hidden>
          {sy.ticks(5).map((v) => (
            <g key={v}>
              <line x1={M.l} x2={w - M.r} y1={sy(v)} y2={sy(v)} stroke={v === 0 ? 'var(--chart-axis)' : 'var(--chart-grid)'} />
              <text x={M.l - 8} y={sy(v)} dy="0.32em" textAnchor="end" {...AXIS_TEXT}>
                {fmtNum(v)}%
              </text>
            </g>
          ))}
          {values.map((v, k) => (
            <rect key={quarters[k]} x={px(k) - bw / 2} y={Math.min(sy(v), sy(0))} width={bw} height={Math.max(1, Math.abs(sy(0) - sy(v)))} rx={Math.min(2, bw / 3)} fill={v < 0 ? down : up} fillOpacity={i === null || i === k ? 1 : 0.5} />
          ))}
          {quarters.map((q, k) => {
            const { year, quarter } = quarterParts(q)
            // a year label needs about 34 px; every other year below that
            if (quarter !== 1 || (step * 4 < 34 && year % 2)) return null
            return (
              <text key={q} x={px(k) - step / 2 + step * 2} y={height - 6} textAnchor="middle" {...AXIS_TEXT}>
                {step * (quarters.length - k) < 30 ? '' : year}
              </text>
            )
          })}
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
                <TipTitle>{name(quarters[i])}</TipTitle>
                <TipRow color={values[i] < 0 ? down : up} label={label} value={`${fmtSigned(values[i])}%`} />
              </>
            ),
          }}
        />
      )}
    </div>
  )
}
