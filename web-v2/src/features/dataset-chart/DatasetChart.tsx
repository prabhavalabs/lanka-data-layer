import { Skeleton } from '@/components/ui/skeleton'
import { Button } from '@/components/ui/button'
// A chart for a statistical dataset: the right chart for the data (ranking, trend, spread, makeup), a plain
// sentence about it, the numbers as a table, and where they come from. Data comes from `useDatasetSeries`.
import { ArrowUpRight, CircleAlert, RotateCcw, X } from 'lucide-react'
import { useMemo, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { DataSummary } from './DataSummary'
import { MAX_COMPARE, useDatasetSeries, type ChartView } from './useDatasetSeries'
import { dimLabel, valueLabel, levelPlural, levelShort, levelSingular, periodDate, periodLabel, rankingReadout, td, trendReadout, valueFormat } from './format'
import { SampleMark } from '@/components/common/bits'
import { Distribution } from '@/components/charts/Distribution'
import { MultiLine, type LineSeries } from '@/components/charts/MultiLine'
import { RankBars } from '@/components/charts/RankBars'
import { StackBar } from '@/components/charts/StackBar'
import { Legend } from '@/components/charts/chartKit'
import { Badge } from '@/components/ui/badge'
import { Picker, Seg } from '@/features/workspace/inspector/controls'
import { MiniTable, ViewToggle, type View } from '@/features/area/SectionCard'
import type { PreviewLook } from '@/api/real/mappable'
import { NATIONAL } from '@/api/real/series'
import { ApiProblem, type ProblemCode } from '@/api/http'
import { useLang } from '@/i18n'
import { fmtInt, fmtList, fmtPct } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { cn } from '@/lib/utils'

/** Problems that mean the engine will not draw this request as asked: a retry gets the same answer. */
const WONT_DRAW: ReadonlySet<ProblemCode> = new Set<ProblemCode>(['invalid_parameter', 'invalid_query', 'limit_exceeded', 'result_too_large', 'not_in_coverage'])

function Field({ label, children, className }: { label: string; children: ReactNode; className?: string }) {
  return (
    <div className={cn('min-w-0', className)}>
      <div className="t-label mb-1">{label}</div>
      {children}
    </div>
  )
}

/** Compare colours: the categorical set without its blue, which the plain bars use. */
function palette(theme: 'dark' | 'light') {
  const c = categorical(theme)
  return { base: c[3], compare: [c[0], c[1], c[2], c[4], c[5], c[6], c[7]] }
}

function Message({ icon, title, children, action }: { icon?: ReactNode; title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className="flex min-h-[200px] flex-col items-center justify-center gap-2 rounded-xl border border-dashed border-line2 px-5 py-8 text-center">
      {icon}
      <p className="text-[14px] font-medium text-ink">{title}</p>
      {children && <p className="max-w-[52ch] text-[13px] leading-relaxed text-ink2">{children}</p>}
      {action}
    </div>
  )
}

function ChartSkeleton() {
  const { t } = useTranslation('dataset')
  return (
    <div aria-busy="true" aria-label={t('chart.skeleton')} className="space-y-3">
      <Skeleton className="h-4 w-3/4" />
      {Array.from({ length: 8 }, (_, i) => (
        <div key={i} className="grid grid-cols-[110px_1fr] gap-3">
          <Skeleton className="h-4" />
          <Skeleton className="h-4" style={{ width: `${88 - i * 9}%` }} />
        </div>
      ))}
    </div>
  )
}

export function DatasetChart({
  datasetId,
  mapHref,
  sample = false,
  indicator,
  preview,
  look = 'features',
  className,
}: {
  datasetId: string
  /** "Open on the map": the explore link for this dataset, left out when it has no map layer */
  mapHref?: string
  /** the values still come from bundled samples, not the engine */
  sample?: boolean
  /** start on this indicator */
  indicator?: string
  /** a map of the dataset: whenever it has anything to draw, shown first, beside Chart and Table */
  preview?: ReactNode
  /** what the map shows first, for its caption */
  look?: PreviewLook
  className?: string
}) {
  const s = useDatasetSeries(datasetId, { indicator })
  const { t } = useTranslation('dataset')
  const lang = useLang()
  const [theme] = useTheme()
  const col = palette(theme)
  const [chosen, setTable] = useState<View | 'map' | null>(null)
  // a dataset with anything to draw opens on its map; its chart and table are one click away
  const table = chosen ?? (preview && !indicator ? 'map' : 'chart')
  const [all, setAll] = useState<{ key: string; on: boolean }>({ key: '', on: false })
  const { ind } = s
  // eslint-disable-next-line react-hooks/exhaustive-deps -- `lang` is in the list so the unit words follow a language switch
  const f = useMemo(() => (ind ? valueFormat(ind) : null), [ind, lang])

  if (preview && table === 'map') {
    // the chart's controls do not apply to the map; Chart and Table stay offered while there is a chart to show
    const charted = s.meta ? !!ind : !s.metaError
    const publishers = [...new Set((s.meta?.sources ?? []).map((x) => x.publisher))]
    return (
      <div className={cn('surface overflow-hidden', className)} data-dataset-chart>
        <div className="flex flex-wrap items-center justify-between gap-3 border-b border-line p-4 sm:p-5">
          <span className="t-label">{t(`chart.preview.hint.${look}`)}</span>
          {charted && <ViewToggle map value={table} onChange={setTable} label={ind?.label ?? s.meta?.title ?? datasetId} />}
        </div>
        <div className="p-4 sm:p-5">{preview}</div>
        <footer className="flex flex-wrap items-center justify-between gap-x-6 gap-y-2.5 border-t border-line bg-bg3/45 px-4 py-3 sm:px-5">
          <p className="t-label min-w-0 leading-relaxed break-words">
            {[t('chart.footer.source', { publishers: publishers.join('; ') || t('chart.footer.sourceNone') }), s.meta?.current ? t('chart.footer.version', { dsv: s.meta.current.dsv }) : ''].filter(Boolean).join(' · ')}
          </p>
          {mapHref && (
            <Button asChild variant="inline">
              <a href={mapHref} target="_blank" rel="noopener" className="group pressable inline-flex min-h-9 items-center gap-1 text-[13px] font-medium text-brand-ink max-md:min-h-10">
                <span className="link-draw">{t('chart.footer.openMap')}</span>
                <ArrowUpRight className="size-3.5" />
              </a>
            </Button>
          )}
        </footer>
      </div>
    )
  }
  if (s.metaError) return <Message title={t('chart.noStatsLive')}>{sample ? <SampleMark /> : t('chart.noStatsLiveHint')}</Message>
  if (!s.loading && !ind) return <Message title={t('chart.noStats')}>{t('chart.noStatsHint')}</Message>
  if (!ind || !f || (s.loading && !s.view)) return <ChartSkeleton />

  const view = s.view
  const key = `${ind.id}|${s.level}|${s.period}`
  const expanded = all.key === key && all.on
  const label = ind.label
  const lvlName = levelSingular(s.level)
  const lvlPlural = levelPlural(s.level)
  const periodTxt = s.period ? periodLabel(s.period) : ''
  const noData = t('chart.table.noData')
  const marks: Record<string, string> = Object.fromEntries(s.selected.map((id, i) => [id, col.compare[i % col.compare.length]]))
  const rankRows = s.sorted.map((r) => ({ id: r.pcode, label: r.name, value: r.value, href: s.level > 0 ? `/area/${r.pcode}` : undefined }))
  const reference = s.national !== null && s.level > 0 && s.values.length > 0 && s.national <= 1.6 * Math.max(...s.values) && s.national >= Math.min(...s.values) / 1.6 ? { value: s.national, label: t('chart.sriLanka') } : null
  const canCompare = s.views.includes('trend') || s.views.includes('makeup')

  /* ---------------- the body, its sentence, its table, its summary ---------------- */
  let sentence = ''
  let summary = `${label}`
  let tableHead: string[] = []
  let tableRows: (string | number)[][] = []
  let body: ReactNode = null
  let empty: string | null = null
  // a request the engine refused as one it will not draw (too many columns, a combination it does not hold) fails the
  // same way on a reload, so the reader gets its reason and the summary's ways to something that draws, not a retry
  // button; any other problem (an unknown or withdrawn dataset or release, a negotiation failure) keeps the error state
  const refused = s.error instanceof ApiProblem && !s.error.bare && WONT_DRAW.has(s.error.code)
  const error = refused ? null : s.error

  if (refused) {
    empty = s.error instanceof Error ? s.error.message : t('chart.error.noAnswer')
  } else if (s.noValues) {
    // the indicator is declared at admin levels but this release holds no value for it at any of them
    empty = t('chart.empty.noValues', { label })
  } else if (view === 'ranking' || view === 'spread') {
    const have = s.values.length
    if (!s.rows.length || have === 0) empty = s.period ? t('chart.empty.rankingPeriod', { level: lvlPlural, label, period: periodTxt }) : t('chart.empty.ranking', { level: lvlPlural, label })
    sentence = rankingReadout(s.rows, f, label, s.level, s.national, s.period ?? '')
    summary = s.period ? t('chart.summary.ranking', { label, level: lvlName, period: periodTxt, sentence }) : t('chart.summary.rankingNoPeriod', { label, level: lvlName, sentence })
    tableHead = [t('chart.table.rank'), capitalise(lvlName), t('chart.table.code'), t('chart.table.valueUnit', { label, unit: f.unit })]
    tableRows = s.sorted.slice(0, 2000).map((r, i) => [r.value === null ? '' : fmtInt(i + 1), r.name, r.pcode, r.value === null ? noData : f.full(r.value)])
    if (!empty && view === 'ranking')
      body = (
        <RankBars
          rows={rankRows}
          short={f.short}
          color={col.base}
          marks={marks}
          reference={reference}
          onToggle={canCompare ? s.toggle : undefined}
          expanded={expanded}
          onExpand={() => setAll({ key, on: true })}
          unit={f.unit}
        />
      )
    const hint = canCompare && view === 'ranking' ? t('chart.rankHint', { views: fmtList([s.views.includes('trend') && t('chart.view.trend'), s.views.includes('makeup') && t('chart.view.makeup')].filter((x): x is string => !!x)) }) : ''
    if (hint && body) body = <>{body}<p className="mt-2 text-[12px] text-ink3">{hint}</p></>
    if (!empty && view === 'spread' && s.median !== null)
      body = (
        <Distribution values={s.values} median={s.median} reference={reference} fmt={f.short} color={col.base} unit={f.unit} noun={lvlPlural} ariaLabel={t('chart.summary.spread', { label, count: s.values.length, level: lvlPlural, min: f.short(Math.min(...s.values)), median: f.short(s.median), max: f.short(Math.max(...s.values)) })} />
      )
  } else if (view === 'number') {
    const v = s.rows[0]?.value ?? null
    if (v === null) empty = s.period ? t('chart.empty.numberPeriod', { label, period: periodTxt }) : t('chart.empty.number', { label })
    else {
      sentence = s.period ? t('chart.number.sentencePeriod', { label, period: periodTxt, value: f.say(v) }) : t('chart.number.sentence', { label, value: f.say(v) })
      summary = sentence
      tableHead = [t('chart.table.period'), t('chart.table.valueUnit', { label, unit: f.unit })]
      tableRows = [[periodTxt, f.full(v)]]
      body = (
        <div className="py-6">
          <p className="t-num text-[clamp(2.4rem,8vw,4rem)] leading-none font-semibold tracking-[-0.04em] text-ink">{f.short(v)}</p>
          <p className="mt-2 text-[14px] text-ink2">
            {[f.isPct ? '' : f.unit, t('chart.sriLanka'), periodTxt].filter(Boolean).join(', ')}
          </p>
          {s.periods.length > 1 && <p className="mt-1 text-[12.5px] text-ink3">{t('chart.number.periods', { count: s.periods.length, n: fmtInt(s.periods.length) })}</p>}
        </div>
      )
    }
  } else if (view === 'trend') {
    const { axis, series } = s.trend
    const lines: LineSeries[] = series.map((sr, i) => {
      const nat = sr.geo === NATIONAL
      const idx = s.selected.indexOf(sr.geo)
      return {
        id: sr.geo,
        label: sr.name,
        color: nat ? 'var(--ink2)' : idx >= 0 ? col.compare[idx % col.compare.length] : col.compare[i % col.compare.length],
        dashed: nat && series.length > 1,
        points: own(axis, sr.byPeriod).map((p) => ({ t: periodDate(p) ?? new Date(0), period: p, y: sr.byPeriod.get(p)?.value ?? null })),
      }
    })
    if (!lines.length || axis.length < 2 || lines.every((l) => l.points.length === 0)) empty = t('chart.empty.trend', { label })
    else {
      const first = series[0]
      sentence = [trendReadout(first.name, own(axis, first.byPeriod).map((p) => ({ period: p, value: first.byPeriod.get(p)?.value ?? null })), f, label)]
        .concat(series.slice(1, 2).map((x) => trendReadout(x.name, own(axis, x.byPeriod).map((p) => ({ period: p, value: x.byPeriod.get(p)?.value ?? null })), f, label)))
        .filter(Boolean)
        .join(' ')
      summary = t('chart.summary.trend', { label, from: periodLabel(axis[0]), to: periodLabel(axis[axis.length - 1]), names: fmtList(series.map((x) => x.name)), sentence })
      tableHead = [t('chart.table.period'), ...lines.map((l) => l.label)]
      const rows = [...axis].reverse().map((p) => [periodLabel(p), ...series.map((x) => { const v = x.byPeriod.get(p)?.value; return v === null || v === undefined ? noData : f.full(v) })])
      tableRows = rows.slice(0, 600)
      body = (
        <>
          <MultiLine series={lines} unit={f.unit} yFmt={f.short} xLabel={periodLabel} zero={ind.measure_type === 'count' || ind.measure_type === 'sum'} ariaLabel={summary} />
          <Legend className="mt-3" items={lines.map((l) => ({ label: l.label, color: l.color, kind: l.dashed ? 'dashed' : 'line' }))} />
          {s.level > 0 && (
            <div className="mt-3 flex flex-wrap items-center gap-2">
              {s.selected.map((id, i) => (
                <Button variant="inline" key={id} type="button" onClick={() => s.toggle(id)} className="pressable inline-flex min-h-8 items-center gap-1.5 rounded-full border border-line2 bg-bg3 px-2.5 text-[12.5px] text-ink max-md:min-h-10" aria-label={t('chart.trendUi.remove', { name: s.names.get(id) ?? id })}>
                  <span className="size-2 rounded-full" style={{ background: col.compare[i % col.compare.length] }} />
                  {s.names.get(id) ?? id}
                  <X className="size-3 text-ink3" />
                </Button>
              ))}
              <span className="text-[12px] text-ink3">{s.selected.length === 0 ? t('chart.trendUi.pickUnits', { max: MAX_COMPARE, level: lvlPlural }) : s.selected.length >= MAX_COMPARE ? t('chart.trendUi.maxUnits', { max: MAX_COMPARE }) : ''}</span>
            </div>
          )}
        </>
      )
    }
  } else if (view === 'makeup') {
    const sd = s.splitDim ?? ''
    const dimName = dimLabel(sd).toLowerCase()
    const mk = s.makeup
    const sums = mk[0]?.segments.some((x) => x.value !== null)
    const additive = ind.measure_type !== 'share' || mk.every((m) => m.total > 95 && m.total < 105)
    if (!mk.length || !sums) empty = s.period ? t('chart.empty.makeupPeriod', { dim: dimName, label, period: periodTxt }) : t('chart.empty.makeup', { dim: dimName, label })
    else if (!additive) empty = t('chart.empty.notAdditive', { label, dim: dimName })
    const cats = mk[0]?.segments.map((x) => x.id) ?? []
    const colorOf = (id: string) => col.compare[cats.indexOf(id) % col.compare.length]
    tableHead = [dimLabel(sd), ...mk.map((m) => m.name)]
    tableRows = cats.map((c) => [valueLabel(c), ...mk.map((m) => { const v = m.segments.find((x) => x.id === c)?.value; return v === null || v === undefined ? noData : `${f.full(v)}${m.total > 0 && v !== null ? ` (${fmtPct((v / m.total) * 100, 1)})` : ''}` })])
    if (mk[0]) {
      const top = [...mk[0].segments].filter((x) => x.value !== null).sort((a, b) => (b.value as number) - (a.value as number))
      if (top.length >= 2 && mk[0].total > 0)
        sentence = t(s.period ? 'chart.makeupUi.sentencePeriod' : 'chart.makeupUi.sentence', {
          name: mk[0].name,
          period: periodTxt,
          top: valueLabel(top[0].label),
          dim: dimName,
          topPct: fmtPct(((top[0].value as number) / mk[0].total) * 100, 0),
          value: f.say(top[0].value as number),
          second: valueLabel(top[1].label),
          secondPct: fmtPct(((top[1].value as number) / mk[0].total) * 100, 0),
        })
      summary = t('chart.summary.makeup', { label, dim: dimName, sentence })
    }
    if (!empty)
      body = (
        <div className="space-y-5">
          {mk.map((m, i) => (
            <div key={m.id}>
              <div className="mb-1.5 flex flex-wrap items-baseline justify-between gap-x-3 text-[13px]">
                <span className="font-medium text-ink">{m.name}</span>
                <span className="t-num text-ink3">
                  {t('chart.makeupUi.total', { value: f.short(m.total) })}
                </span>
              </div>
              <StackBar
                segments={m.segments.filter((x) => x.value !== null && x.value > 0).map((x) => ({ id: x.id, label: valueLabel(x.label), share: x.value as number, color: colorOf(x.id) }))}
                axisLabel={null}
                showLabels={i === 0}
                labelMin={9}
                ariaLabel={t('chart.summary.makeupBar', { name: m.name, segments: m.segments.map((x) => `${valueLabel(x.label)} ${x.value === null ? noData : m.total ? fmtPct((x.value / m.total) * 100, 1) : ''}`).join(', ') })}
              />
            </div>
          ))}
          <Legend items={cats.map((c) => ({ label: valueLabel(c), color: colorOf(c) }))} />
          {mk[0].segments.some((x) => x.value === null) && <p className="text-[12px] text-ink3">{t('chart.makeupUi.gapNote')}</p>}
          {s.level > 0 && <p className="text-[12px] text-ink3">{s.selected.length ? '' : t('chart.makeupUi.pickUnits')}</p>}
        </div>
      )
  }

  /* ---------------- controls ---------------- */
  const shownDims = ind.dims.filter((d) => (s.dimValues[d]?.length ?? 0) > 1 && !(view === 'makeup' && d === s.splitDim))
  const periodOpts = [...s.periods].reverse().slice(0, 400).map((p) => ({ value: p, label: periodLabel(p) }))
  const showPeriod = s.periods.length > 1 && view !== 'trend'
  const caption = t('chart.table.caption', { label, level: lvlName })
  const marker = s.basis && s.basis !== 'reported' ? s.basis : null
  const m = s.meta
  const publishers = [...new Set((m?.sources ?? []).map((x) => x.publisher))]

  return (
    <div className={cn('surface overflow-hidden', className)} data-dataset-chart>
      <div className="space-y-3 border-b border-line p-4 sm:p-5">
        {s.indicators.length > 1 && (
          <Field label={t('chart.field.indicator')}>
            <Picker value={ind.id} onChange={s.setIndicator} label={t('chart.field.indicator')} options={s.indicators.map((i) => ({ value: i.id, label: i.label }))} className="w-full" />
          </Field>
        )}
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-[minmax(0,1.4fr)_repeat(2,minmax(0,1fr))]">
          {s.levels.length > 1 && (
            <Field label={t('chart.field.showBy')} className={s.levels.length > 3 ? 'sm:col-span-2 lg:col-span-1' : ''}>
              <Seg value={String(s.level)} onChange={(v) => s.setLevel(Number(v))} label={t('chart.field.adminLevel')} className="max-md:h-12" options={s.levelStates.map(({ level: l, has }) => ({ value: String(l), label: levelShort(l), disabled: has === false, hint: has === false ? t('chart.levelNoData', { level: levelPlural(l), label }) : undefined }))} />
            </Field>
          )}
          {shownDims.map((d) => (
            <Field key={d} label={dimLabel(d)}>
              <Picker value={s.dims[d]} onChange={(v) => s.setDim(d, v)} label={dimLabel(d)} options={(s.dimValues[d] ?? []).map((v) => ({ value: v, label: valueLabel(v) }))} className="w-full" />
            </Field>
          ))}
          {showPeriod && (
            <Field label={t('chart.field.period')}>
              <Picker value={s.period} onChange={s.setPeriod} label={t('chart.field.period')} options={periodOpts} className="w-full" />
            </Field>
          )}
          {view === 'makeup' && s.splitCandidates.length > 1 && (
            <Field label={t('chart.field.splitBy')}>
              <Picker value={s.splitDim} onChange={s.setSplit} label={t('chart.field.splitBy')} options={s.splitCandidates.map((d) => ({ value: d, label: dimLabel(d) }))} className="w-full" />
            </Field>
          )}
        </div>
        <div className="flex flex-wrap items-center justify-between gap-3">
          {s.views.length > 1 ? (
            <Seg value={view ?? 'ranking'} onChange={(v) => s.setView(v as ChartView)} label={t('chart.field.kind')} className="w-full max-md:h-12 sm:w-auto sm:min-w-[320px]" options={s.views.map((v) => ({ value: v, label: td(`chart.view.${v}`), hint: undefined }))} />
          ) : (
            <span className="t-label">{view ? td(`chart.viewHint.${view}`) : ''}</span>
          )}
          <ViewToggle map={!!preview} value={table} onChange={setTable} label={label} />
        </div>
      </div>

      <div className="p-4 sm:p-5">
        {/* an empty chart says so in its own message; the sentence above it would only repeat it */}
        {sentence && !empty && (
          <p className="mb-4 max-w-[70ch] text-[14.5px] leading-relaxed text-ink" aria-live="polite">
            {sentence}
          </p>
        )}
        <div className={cn('transition-opacity duration-150', s.fetching && 'opacity-60')}>
          {error ? (
            <Message icon={<CircleAlert className="size-5 text-bad" />} title={t('chart.error.title')} action={<Button variant="inline" type="button" onClick={() => window.location.reload()} className="pressable inline-flex min-h-9 items-center gap-1.5 rounded-lg border border-line2 px-3 text-[13px] text-ink hover:bg-bg3 max-md:min-h-10"><RotateCcw className="size-3.5" />{t('chart.error.retry')}</Button>}>
              {error instanceof Error ? error.message : t('chart.error.noAnswer')}
            </Message>
          ) : s.loading && !body && !empty ? (
            <ChartSkeleton />
          ) : empty ? (
            <DataSummary
              datasetId={datasetId}
              reason={empty}
              levels={s.levelStates}
              level={s.level}
              onLevel={s.setLevel}
              others={s.others}
              onIndicator={s.setIndicator}
              period={s.coverage ? (Object.values(s.coverage).reduce<string | null>((p, c) => (c?.period && (!p || c.period > p) ? c.period : p), null)) : null}
              onMap={preview ? () => setTable('map') : undefined}
            />
          ) : table === 'table' ? (
            <MiniTable head={tableHead} rows={tableRows} caption={caption} />
          ) : (
            <div role="group" aria-label={summary}>
              {body}
            </div>
          )}
        </div>
        {table === 'table' && tableRows.length >= 600 && <p className="mt-2 text-[12px] text-ink3">{t('chart.table.truncated', { n: fmtInt(tableRows.length) })}</p>}
      </div>

      <footer className="flex flex-wrap items-center justify-between gap-x-6 gap-y-2.5 border-t border-line bg-bg3/45 px-4 py-3 sm:px-5">
        <div className="min-w-0 space-y-1.5">
          <p className="t-label leading-relaxed break-words">
            {[
              t('chart.footer.source', { publishers: publishers.join('; ') || t('chart.footer.sourceNone') }),
              m?.current ? (m.current.vintage ? t('chart.footer.versionVintage', { dsv: m.current.dsv, vintage: m.current.vintage }) : t('chart.footer.version', { dsv: m.current.dsv })) : '',
              s.dataVersion ? t('chart.footer.release', { version: s.dataVersion }) : '',
            ]
              .filter(Boolean)
              .join(' · ')}
          </p>
          <div className="flex flex-wrap items-center gap-1.5">
            {sample && <SampleMark />}
            {marker && (
              <Badge variant="warn" title={t('chart.footer.basisTitle')}>
                {/^[a-z_]+$/.test(marker) ? td(`chart.basis.${marker}`, { defaultValue: marker }) : marker}
              </Badge>
            )}
            {s.provisional && <Badge variant="warn">{t('chart.footer.provisional')}</Badge>}
            {ind.class === 'derived' && <Badge variant="neutral">{t('chart.footer.derived')}</Badge>}
            {ind.class === 'third_party' && <Badge variant="outline">{t('chart.footer.thirdParty')}</Badge>}
            <span className="t-label">{ind.id}</span>
          </div>
        </div>
        {mapHref && (
          <Button asChild variant="inline">
            <a href={mapHref} target="_blank" rel="noopener" className="group pressable inline-flex min-h-9 items-center gap-1 text-[13px] font-medium text-brand-ink max-md:min-h-10">
              <span className="link-draw">{t('chart.footer.openMap')}</span>
              <ArrowUpRight className="size-3.5" />
            </a>
          </Button>
        )}
      </footer>
    </div>
  )
}

/** The periods from a series' first value to its last: before and after are not gaps, the series just does not cover them. */
function own(axis: string[], by: Map<string, { value: number | null }>): string[] {
  const has = axis.map((p) => by.get(p)?.value != null)
  const a = has.indexOf(true)
  const b = has.lastIndexOf(true)
  return a < 0 ? [] : axis.slice(a, b + 1)
}

const capitalise = (s: string) => s.charAt(0).toUpperCase() + s.slice(1)
