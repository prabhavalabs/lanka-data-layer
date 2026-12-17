// Every sector's allocation (columns) and actual spending (line), one small chart each, over all the years.
import { scaleBand, scaleLinear } from 'd3-scale'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { isFinal, lineOf, type BudgetKind, type ExpType, type Fin } from '@/api/finance'
import { AXIS_TEXT, ChartTip, Swatch, TipRow, TipTitle, useMeasure } from '@/components/charts/chartKit'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { useCursor } from './cursor'
import { fmtFull, fmtRs } from './money'
import { Seg } from './parts'
import { SECTORS, type Sector } from './sectorModel'

type Series = { sector: Sector; estimate: (number | null)[]; actual: (number | null)[]; provisional: boolean[]; draft: boolean[] }

const H = 104
const M = { l: 2, r: 2, t: 6, b: 16 }

export function SectorMultiples({ full, fins, type, years }: { full: boolean; fins: Record<BudgetKind, Fin | undefined>; type: ExpType; years: number[] }) {
  const { t } = useTranslation('finances')
  const [theme] = useTheme()
  const color = categorical(theme)[3]
  const [scale, setScale] = useState<'own' | 'same'>('own')
  const series: Series[] = SECTORS.map((sector) => {
    const est = lineOf(fins.estimate, { budget_sector: sector, expenditure_type: type })
    const act = lineOf(fins.actual, { budget_sector: sector, expenditure_type: type })
    return {
      sector,
      estimate: years.map((y) => est?.pts.get(y)?.value ?? null),
      actual: years.map((y) => act?.pts.get(y)?.value ?? null),
      provisional: years.map(y => !!act?.pts.get(y) && !isFinal(act.pts.get(y))),
      draft: years.map((y) => !!est?.pts.get(y) && !isFinal(est.pts.get(y))),
    }
  }).filter((s) => [...s.estimate, ...s.actual].some((v) => !!v))
  const max = (s: Series) => Math.max(1, ...[...s.estimate, ...s.actual].map((v) => v ?? 0))
  const shared = Math.max(1, ...series.map(max))
  if (!series.length) return null
  return (
    <div className="surface p-4 sm:p-5">
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
        <div>
          <h3 className="text-[15px] font-semibold text-ink">{t('sector.timeTitle', { from: years[0], to: years[years.length - 1] })}</h3>
          <ul className="mt-1 flex flex-wrap items-center gap-x-4 gap-y-1 text-[12px] text-ink2">
            <li className="inline-flex items-center gap-1.5">
              <span className="inline-block size-2.5 rounded-[2px]" style={{ background: `${color}66` }} />
              {t('ministry.col.estimate')}
            </li>
            <li className="inline-flex items-center gap-1.5">
              <Swatch color="var(--ink)" kind="line" />
              {t('ministry.col.actual')}
            </li>
          </ul>
        </div>
        <Seg
          value={scale}
          onChange={setScale}
          label={t('sector.scale')}
          options={[
            { value: 'own', label: t('sector.scaleOwn') },
            { value: 'same', label: t('sector.scaleSame') },
          ]}
        />
      </div>
      {/* flex, not a grid: the last row's charts grow to fill it, so no cell is ever left empty */}
      <ul className="mt-4 flex flex-wrap gap-x-4 gap-y-5">
        {series.map((s) => (
          <li key={s.sector} className="min-w-0 flex-[1_1_15rem]">
            <Mini amount={full ? fmtFull : fmtRs} s={s} years={years} max={scale === 'own' ? max(s) : shared} color={color} />
          </li>
        ))}
      </ul>
    </div>
  )
}

function Mini({ amount, s, years, max, color }: { amount: typeof fmtRs; s: Series; years: number[]; max: number; color: string }) {
  const { t } = useTranslation('finances')
  const [ref, w] = useMeasure<HTMLDivElement>()
  const n = years.length
  const sx = scaleBand<number>(years, [M.l, w - M.r])
  const step = sx.step()
  const cur = useCursor(n, M.l, step)
  const sy = scaleLinear([0, max], [H - M.b, M.t])
  const px = (k: number) => (sx(years[k]) ?? 0) + step / 2
  const bw = Math.max(1.5, step * 0.7)
  let path = ''
  let pen = false
  s.actual.forEach((v, k) => {
    if (v === null) {
      pen = false
      return
    }
    path += `${pen ? 'L' : 'M'}${px(k).toFixed(1)} ${sy(v).toFixed(1)}`
    pen = true
  })
  const last = s.estimate.reduce<number>((at, v, k) => (v === null ? at : k), -1)
  const name = t(`sector.name.${s.sector}`)
  const i = cur.idx
  return (
    <>
      <p className="text-[12.5px] leading-snug font-medium text-ink">{name}</p>
      <p className="t-num text-[12px] text-ink3">{last < 0 ? '–' : `${years[last]}: ${amount(s.estimate[last] as number)}`}</p>
      <div ref={ref} className="relative mt-1" data-chart>
        <div role="group" tabIndex={0} aria-label={`${t('sector.miniAria', { sector: name, from: years[0], to: years[n - 1] })}. ${t('chart.keys')}`} className="rounded-md outline-offset-2" onPointerMove={cur.at} onPointerLeave={cur.clear} onKeyDown={cur.key} onBlur={cur.clear}>
          <svg width={w} height={H} viewBox={`0 0 ${w} ${H}`} className="block touch-pan-y select-none" aria-hidden>
            <line x1={M.l} x2={w - M.r} y1={sy(0)} y2={sy(0)} stroke="var(--chart-axis)" strokeWidth={1} />
            {s.estimate.map((v, k) =>
              v === null ? null : <rect key={k} x={px(k) - bw / 2} y={sy(v)} width={bw} height={Math.max(0, sy(0) - sy(v))} fill={color} fillOpacity={s.draft[k] ? 0.22 : i === k ? 0.65 : 0.4} />,
            )}
            <path d={path} fill="none" stroke="var(--ink)" strokeWidth={1.5} strokeLinejoin="round" strokeLinecap="round" />
            {s.actual.map((v, k) => (v === null || (i !== k && k !== n - 1) ? null : <circle key={k} cx={px(k)} cy={sy(v)} r={3} fill="var(--ink)" />))}
            <text x={M.l} y={H - 3} textAnchor="start" {...AXIS_TEXT}>
              {years[0]}
            </text>
            <text x={w - M.r} y={H - 3} textAnchor="end" {...AXIS_TEXT}>
              {years[n - 1]}
            </text>
          </svg>
        </div>
        {i !== null && (
          <ChartTip
            width={w}
            tip={{
              x: px(i),
              y: 0,
              body: (
                <>
                  <TipTitle>
                    {years[i]}
                    {s.draft[i] && <span className="ml-1.5 font-normal text-ink3">{t('provisional')}</span>}
                  </TipTitle>
                  <TipRow color={color} label={t('ministry.col.estimate')} value={s.estimate[i] === null ? '–' : amount(s.estimate[i] as number)} />
                  <TipRow color="var(--ink)" mark="line" label={s.provisional[i] ? `${t('ministry.col.actual')} · ${t('provisional')}` : t('ministry.col.actual')} value={s.actual[i] === null ? '–' : amount(s.actual[i] as number)} />
                </>
              ),
            }}
          />
        )}
      </div>
    </>
  )
}
