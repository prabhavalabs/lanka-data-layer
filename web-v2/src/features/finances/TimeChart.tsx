// Lines on a yearly axis, with an optional panel of bars under them that shares the axis (the balance under revenue
// and spending). The last years can be marked provisional: dashed, with hollow markers.
import { scaleBand, scaleLinear } from 'd3-scale'
import { useMemo } from 'react'
import { useTranslation } from 'react-i18next'
import { AXIS_TEXT, ChartTip, Swatch, TipRow, TipTitle, useMeasure } from '@/components/charts/chartKit'
import { useCursor, yearTicks } from './cursor'

export type TLine = { id: string; label: string; color: string; values: (number | null)[]; dashed?: boolean; provisionalFrom?: number | null }
export type TBars = { label: string; values: (number | null)[]; positive: string; negative: string; positiveLabel: string; negativeLabel: string }

const M = { l: 54, r: 14, t: 12, b: 24 }

export function TimeChart({
  years,
  lines,
  bars,
  fmt,
  fmtTick,
  provisionalFrom,
  ariaLabel,
  height = 232,
  barsHeight = 104,
}: {
  years: number[]
  lines: TLine[]
  bars?: TBars
  fmt: (v: number) => string
  fmtTick: (v: number) => string
  /** the first year whose figures are not final */
  provisionalFrom?: number | null
  ariaLabel: string
  height?: number
  barsHeight?: number
}) {
  const { t } = useTranslation('finances')
  const [ref, w] = useMeasure<HTMLDivElement>()
  const n = years.length
  const inner = w - M.l - M.r
  const sx = useMemo(() => scaleBand<number>(years, [M.l, w - M.r]).paddingInner(0).paddingOuter(0), [years, w])
  const step = sx.step()
  const cur = useCursor(n, M.l, step)
  const px = (i: number) => (sx(years[i]) ?? 0) + step / 2
  const start = (year?: number | null) => year == null ? n : years.filter(y => y < year).length
  const provIdx = start(provisionalFrom)

  const vals = lines.flatMap((l) => l.values.filter((v): v is number => v !== null))
  const hi = Math.max(0, ...vals)
  const lo = Math.min(0, ...vals)
  const lineBottom = bars ? height - 6 : height - M.b
  const sy = scaleLinear([lo, hi || 1], [lineBottom, M.t]).nice(4)
  const yt = sy.ticks(4)

  const bv = bars?.values.filter((v): v is number => v !== null) ?? []
  const by = scaleLinear([Math.min(0, ...bv), Math.max(0, ...bv, 1e-9)], [barsHeight - 10, 6]).nice(2)
  const barsTop = height + 14
  const total = bars ? barsTop + barsHeight + M.b - 4 : height
  const ticks = yearTicks(years, w)

  const path = (vs: (number | null)[], from: number, to: number) => {
    let d = ''
    let pen = false
    for (let i = from; i <= to && i < n; i++) {
      const v = vs[i]
      if (v === null) {
        pen = false
        continue
      }
      d += `${pen ? 'L' : 'M'}${px(i).toFixed(1)} ${sy(v).toFixed(1)}`
      pen = true
    }
    return d
  }

  const i = cur.idx
  return (
    <div ref={ref} className="relative" data-chart>
      <div
        role="group"
        tabIndex={0}
        aria-label={`${ariaLabel}. ${t('chart.keys')}`}
        className="rounded-md outline-offset-2"
        onPointerMove={cur.at}
        onPointerLeave={cur.clear}
        onKeyDown={cur.key}
        onBlur={cur.clear}
      >
        <svg width={w} height={total} viewBox={`0 0 ${w} ${total}`} className="block touch-pan-y select-none" aria-hidden>
          {yt.map((v) => (
            <g key={v}>
              <line x1={M.l} x2={w - M.r} y1={sy(v)} y2={sy(v)} stroke={v === 0 ? 'var(--chart-axis)' : 'var(--chart-grid)'} strokeWidth={1} />
              <text x={M.l - 8} y={sy(v)} dy="0.32em" textAnchor="end" {...AXIS_TEXT}>
                {fmtTick(v)}
              </text>
            </g>
          ))}
          {i !== null && <line x1={px(i)} x2={px(i)} y1={M.t} y2={bars ? barsTop + barsHeight - 10 : lineBottom} stroke="var(--ink3)" strokeWidth={1} strokeDasharray="3 3" />}
          {lines.map((l) => {
            const from = l.provisionalFrom === undefined ? provIdx : start(l.provisionalFrom)
            return (
              <g key={l.id}>
                <path d={path(l.values, 0, Math.max(0, from - 1))} fill="none" stroke={l.color} strokeWidth={2} strokeLinejoin="round" strokeLinecap="round" strokeDasharray={l.dashed ? '5 4' : undefined} />
                {from < n && <path d={path(l.values, Math.max(0, from - 1), n - 1)} fill="none" stroke={l.color} strokeWidth={2} strokeDasharray="2 4" strokeLinecap="round" />}
                {l.values.map((v, k) => {
                  if (v === null) return null
                  const last = l.values[k + 1] == null
                  const isCur = k === i
                  if (!last && !isCur) return null
                  const prov = k >= from
                  return <circle key={k} cx={px(k)} cy={sy(v)} r={isCur ? 4 : 3.5} fill={prov ? 'var(--bg2)' : l.color} stroke={l.color} strokeWidth={2} />
                })}
              </g>
            )
          })}
          {bars && (
            <g transform={`translate(0 ${barsTop})`}>
              <text x={M.l} y={0} dy="-0.2em" {...AXIS_TEXT} textAnchor="start" fontWeight={500}>
                {bars.label}
              </text>
              {by.ticks(2).map((v) => (
                <g key={v}>
                  <line x1={M.l} x2={w - M.r} y1={by(v)} y2={by(v)} stroke={v === 0 ? 'var(--chart-axis)' : 'var(--chart-grid)'} strokeWidth={1} />
                  <text x={M.l - 8} y={by(v)} dy="0.32em" textAnchor="end" {...AXIS_TEXT}>
                    {fmtTick(v)}
                  </text>
                </g>
              ))}
              {bars.values.map((v, k) => {
                if (v === null) return null
                const bw = Math.max(1.5, step * 0.64)
                const y0 = by(0)
                const y1 = by(v)
                const prov = k >= provIdx
                return (
                  <rect
                    key={k}
                    x={px(k) - bw / 2}
                    y={Math.min(y0, y1)}
                    width={bw}
                    height={Math.abs(y1 - y0)}
                    fill={v >= 0 ? bars.positive : bars.negative}
                    fillOpacity={prov ? 0.45 : k === i ? 1 : 0.85}
                    stroke={prov ? (v >= 0 ? bars.positive : bars.negative) : undefined}
                    strokeDasharray={prov ? '2 2' : undefined}
                  />
                )
              })}
            </g>
          )}
          {ticks.map((y) => {
            const k = years.indexOf(y)
            return (
              <text key={y} x={px(k)} y={total - 6} textAnchor="middle" {...AXIS_TEXT}>
                {y}
              </text>
            )
          })}
        </svg>
      </div>
      {i !== null && inner > 0 && (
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
                {lines.map((l) => (
                  <TipRow key={l.id} color={l.color} mark="line" label={i >= start(l.provisionalFrom) ? `${l.label} · ${t('provisional')}` : l.label} value={l.values[i] === null ? '–' : fmt(l.values[i] as number)} />
                ))}
                {bars && bars.values[i] !== null && (
                  <TipRow color={(bars.values[i] as number) >= 0 ? bars.positive : bars.negative} label={(bars.values[i] as number) >= 0 ? bars.positiveLabel : bars.negativeLabel} value={fmt(bars.values[i] as number)} />
                )}
              </>
            ),
          }}
        />
      )}
      <ul className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-1.5 text-[12px] text-ink2">
        {lines.map((l) => (
          <li key={l.id} className="inline-flex items-center gap-1.5">
            <Swatch color={l.color} kind={l.dashed ? 'dashed' : 'line'} />
            {l.label}
          </li>
        ))}
        {bars && (
          <>
            <li className="inline-flex items-center gap-1.5">
              <Swatch color={bars.positive} />
              {bars.positiveLabel}
            </li>
            <li className="inline-flex items-center gap-1.5">
              <Swatch color={bars.negative} />
              {bars.negativeLabel}
            </li>
          </>
        )}
        {lines.some(l => l.provisionalFrom != null) && (
          <li className="inline-flex items-center gap-1.5 text-ink3">
            <Swatch color="var(--ink3)" kind="ring" />
            {t('provisional')}
          </li>
        )}
        {provisionalFrom != null && provIdx < n && (
          <li className="inline-flex items-center gap-1.5 text-ink3">
            <Swatch color="var(--ink3)" kind="ring" />
            {t('provisionalSince', { year: provisionalFrom })}
          </li>
        )}
      </ul>
    </div>
  )
}
