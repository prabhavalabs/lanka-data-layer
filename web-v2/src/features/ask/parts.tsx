import { extent } from 'd3-array'
import { scaleLinear } from 'd3-scale'
import { Minus, Plus } from 'lucide-react'
import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { AXIS_TEXT, useMeasure } from '@/components/charts/chartKit'
import { Skeleton } from '@/components/ui/skeleton'
import { cn } from '@/lib/utils'

/** The answer in a sentence or two, before any chart. */
export function Verdict({ label, children, more }: { label: string; children: ReactNode; more?: ReactNode }) {
  return (
    <div className="surface mt-8 border-l-[3px] border-l-brand p-5 sm:p-6" aria-live="polite">
      <p className="text-[12.5px] font-medium text-ink2">{label}</p>
      <p className="mt-1.5 max-w-[60ch] text-[clamp(1.15rem,1rem+0.7vw,1.5rem)] leading-snug font-semibold tracking-tight text-ink">{children}</p>
      {more && <p className="mt-2.5 max-w-[72ch] text-[14.5px] leading-relaxed text-ink2">{more}</p>}
    </div>
  )
}

export type Reason = { id: string; figure: string; text: ReactNode }
function Side({ title, reasons, good }: { title: string; reasons: Reason[]; good: boolean }) {
  const { t } = useTranslation('ask')
  const Icon = good ? Plus : Minus
  return (
    <section className="surface flex h-full flex-col p-4 sm:p-5">
      <h3 className="flex items-center gap-2 text-[15px] font-semibold text-ink">
        <span className={cn('grid size-5 place-items-center rounded-full', good ? 'bg-ok-soft text-ok' : 'bg-bad-soft text-bad')}>
          <Icon className="size-3.5" aria-hidden />
        </span>
        {title}
      </h3>
      {reasons.length ? (
        <ul className="mt-2 flex flex-1 flex-col divide-y divide-line">
          {reasons.map((r) => (
            <li key={r.id} className="grid flex-1 grid-cols-[minmax(84px,auto)_1fr] items-center gap-4 py-3">
              <span className="t-num text-[19px] font-semibold tracking-tight whitespace-nowrap text-ink">{r.figure}</span>
              <span className="text-[13.5px] leading-relaxed text-ink2">{r.text}</span>
            </li>
          ))}
        </ul>
      ) : (
        <p className="my-auto py-6 text-[13.5px] text-ink2">{t('noReason')}</p>
      )}
    </section>
  )
}
/** What the data says for and against, side by side. */
export function Sides({ forTitle, againstTitle, good, bad }: { forTitle: string; againstTitle: string; good: Reason[]; bad: Reason[] }) {
  return (
    <div className="mt-3 grid grid-cols-1 gap-3 lg:grid-cols-2">
      <Side title={forTitle} reasons={good} good />
      <Side title={againstTitle} reasons={bad} good={false} />
    </div>
  )
}

export function Waiting() {
  return <Skeleton className="mt-8 h-[420px] w-full rounded-xl" aria-busy />
}

/** One dot for each month: how much the one thing changed, and the other. */
export function Scatter({ points, xName, yName, fmt, label }: { points: { period: string; a: number; b: number }[]; xName: string; yName: string; fmt: (v: number) => string; label: string }) {
  const [ref, w] = useMeasure<HTMLDivElement>()
  const h = 300
  const m = { l: 46, r: 14, t: 24, b: 40 }
  const [x0, x1] = extent(points, (p) => p.a) as [number, number]
  const [y0, y1] = extent(points, (p) => p.b) as [number, number]
  const sx = scaleLinear([Math.min(0, x0), Math.max(0, x1)], [m.l, w - m.r]).nice(5)
  const sy = scaleLinear([Math.min(0, y0), Math.max(0, y1)], [h - m.b, m.t]).nice(4)
  return (
    <div ref={ref}>
      <svg viewBox={`0 0 ${w} ${h}`} width="100%" height={h} role="img" aria-label={label} className="block">
        {sy.ticks(4).map((v) => (
          <g key={v}>
            <line x1={m.l} x2={w - m.r} y1={sy(v)} y2={sy(v)} stroke={v ? 'var(--chart-grid)' : 'var(--chart-axis)'} />
            <text x={m.l - 8} y={sy(v)} dy="0.32em" textAnchor="end" {...AXIS_TEXT}>{fmt(v)}</text>
          </g>
        ))}
        {sx.ticks(Math.max(3, Math.floor(w / 110))).map((v) => (
          <g key={v}>
            <line x1={sx(v)} x2={sx(v)} y1={m.t} y2={h - m.b} stroke={v ? 'var(--chart-grid)' : 'var(--chart-axis)'} />
            <text x={sx(v)} y={h - m.b + 15} textAnchor="middle" {...AXIS_TEXT}>{fmt(v)}</text>
          </g>
        ))}
        <text x={w - m.r} y={h - 6} textAnchor="end" {...AXIS_TEXT}>{xName}</text>
        <text x={4} y={12} {...AXIS_TEXT}>{yName}</text>
        {points.map((p) => <circle key={p.period} cx={sx(p.a)} cy={sy(p.b)} r={4.5} fill="var(--brand)" fillOpacity={0.62} stroke="var(--bg2)" />)}
      </svg>
    </div>
  )
}
