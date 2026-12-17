// One column per year, split into parts that add up to the total. Parts below zero (an arrears payment, say) hang
// under the axis rather than being hidden or netted away. `share` re-scales every column to its own total.
import { scaleBand, scaleLinear } from 'd3-scale'
import { useMemo } from 'react'
import { useTranslation } from 'react-i18next'
import { AXIS_TEXT, ChartTip, Swatch, TipRow, TipTitle, useMeasure } from '@/components/charts/chartKit'
import { fmtPct } from '@/lib/format'
import { cn } from '@/lib/utils'
import { useCursor, yearTicks } from './cursor'

export type Part = { id: string; label: string; color: string; values: (number | null)[] }

const M = { l: 54, r: 14, t: 12, b: 24 }

export function StackedColumns({
  years,
  parts,
  totals,
  share,
  fmt,
  fmtTick,
  provisionalFrom,
  ariaLabel,
  emphasis,
  gapLabel,
  height = 300,
}: {
  years: number[]
  /** in stacking order, first at the bottom */
  parts: Part[]
  /** each year's total, the denominator of the share view */
  totals: (number | null)[]
  share: boolean
  fmt: (v: number) => string
  fmtTick: (v: number) => string
  provisionalFrom?: number | null
  ariaLabel: string
  /** the part the page is talking about: the others are drawn quieter */
  emphasis?: string
  /** the words for a year with no figures at all (the source skips it): drawn as a dashed gap */
  gapLabel?: string
  height?: number
}) {
  const { t } = useTranslation('finances')
  const [ref, w] = useMeasure<HTMLDivElement>()
  const n = years.length
  const sx = useMemo(() => scaleBand<number>(years, [M.l, w - M.r]), [years, w])
  const step = sx.step()
  const cur = useCursor(n, M.l, step)
  const provIdx = provisionalFrom == null ? n : Math.max(0, years.indexOf(provisionalFrom))
  const val = (p: Part, k: number) => {
    const v = p.values[k]
    if (v === null || v === undefined) return 0
    if (!share) return v
    const tot = totals[k]
    return tot ? (v / tot) * 100 : 0
  }
  // cumulative extents per column: positives stack up from zero, negatives down from zero
  const cols = years.map((_, k) => {
    let up = 0
    let down = 0
    return parts.map((p) => {
      const v = val(p, k)
      if (v >= 0) {
        const seg = { y0: up, y1: up + v }
        up += v
        return seg
      }
      const seg = { y0: down, y1: down + v }
      down += v
      return seg
    })
  })
  const top = Math.max(0, ...cols.map((c) => Math.max(0, ...c.map((s) => Math.max(s.y0, s.y1)))))
  const bottom = Math.min(0, ...cols.map((c) => Math.min(0, ...c.map((s) => Math.min(s.y0, s.y1)))))
  const flat = share && bottom >= 0 && top <= 101 // a share chart that never leaves 0-100 ends at 100
  const sy = flat ? scaleLinear([0, 100], [height - M.b, M.t]) : scaleLinear([bottom, top || 1], [height - M.b, M.t]).nice(5)
  const yt = flat ? [0, 25, 50, 75, 100] : sy.ticks(5)
  const tick = (v: number) => (share ? fmtPct(v, 0) : fmtTick(v))
  const bw = Math.max(2, step * 0.72)
  const ticks = yearTicks(years, w)
  const i = cur.idx
  const px = (k: number) => (sx(years[k]) ?? 0) + step / 2
  return (
    <div ref={ref} className="relative" data-chart>
      <div role="group" tabIndex={0} aria-label={`${ariaLabel}. ${t('chart.keys')}`} className="rounded-md outline-offset-2" onPointerMove={cur.at} onPointerLeave={cur.clear} onKeyDown={cur.key} onBlur={cur.clear}>
        <svg width={w} height={height} viewBox={`0 0 ${w} ${height}`} className="block touch-pan-y select-none" aria-hidden>
          {yt.map((v) => (
            <g key={v}>
              <line x1={M.l} x2={w - M.r} y1={sy(v)} y2={sy(v)} stroke={v === 0 ? 'var(--chart-axis)' : 'var(--chart-grid)'} strokeWidth={1} />
              <text x={M.l - 8} y={sy(v)} dy="0.32em" textAnchor="end" {...AXIS_TEXT}>
                {tick(v)}
              </text>
            </g>
          ))}
          {years.map((_, k) =>
            totals[k] === null && parts.every((p) => p.values[k] === null) ? (
              <g key={k}>
                <line x1={px(k)} x2={px(k)} y1={M.t} y2={height - M.b} stroke="var(--ink3)" strokeDasharray="2 4" />
                {gapLabel && (
                  <text transform={`translate(${px(k) - 5} ${(M.t + height - M.b) / 2}) rotate(-90)`} textAnchor="middle" {...AXIS_TEXT}>
                    {gapLabel}
                  </text>
                )}
              </g>
            ) : (
            <g key={k} opacity={k === i || i === null ? 1 : 0.55} className="transition-opacity duration-100">
              {parts.map((p, j) => {
                const s = cols[k][j]
                const h = Math.abs(sy(s.y0) - sy(s.y1))
                if (h < 0.4) return null
                const dim = emphasis && emphasis !== p.id
                return (
                  <rect
                    key={p.id}
                    x={px(k) - bw / 2}
                    y={Math.min(sy(s.y0), sy(s.y1))}
                    width={bw}
                    height={h}
                    fill={p.color}
                    fillOpacity={(k >= provIdx ? 0.55 : 1) * (dim ? 0.78 : 1)}
                    stroke="var(--bg2)"
                    strokeWidth={h > 2.5 ? 0.6 : 0}
                  />
                )
              })}
            </g>
            ),
          )}
          {ticks.map((y) => (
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
                <TipTitle>
                  {years[i]}
                  {i >= provIdx && <span className="ml-1.5 font-normal text-ink3">{t('provisional')}</span>}
                </TipTitle>
                {[...parts].reverse().map((p) => {
                  const v = p.values[i]
                  const tot = totals[i]
                  return <TipRow key={p.id} color={p.color} label={p.label} value={v === null ? '–' : `${fmt(v)}${tot ? ` · ${fmtPct((v / tot) * 100, 1)}` : ''}`} />
                })}
                {totals[i] !== null && <TipRow mark="none" label={t('composition.total')} value={fmt(totals[i] as number)} />}
              </>
            ),
          }}
        />
      )}
      <ul className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-1.5 text-[12px] text-ink2">
        {[...parts].reverse().map((p) => (
          <li key={p.id} className={cn('inline-flex items-center gap-1.5', emphasis && emphasis === p.id && 'font-medium text-ink')}>
            <Swatch color={p.color} />
            {p.label}
          </li>
        ))}
      </ul>
    </div>
  )
}
