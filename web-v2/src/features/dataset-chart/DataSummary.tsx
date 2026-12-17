import { Button } from '@/components/ui/button'
// What a chart or table shows when the current selection has nothing to draw: the dataset in figures (its
// features, extent, release, the levels and the latest period that do have values), its features by kind,
// and one-click ways to something that does draw. Every number comes from the engine; nothing is estimated.
import { useQuery } from '@tanstack/react-query'
import { CircleAlert, Map as MapIcon } from 'lucide-react'
import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { getJson } from '@/api/http'
import { exactOf, totalOf, type ExactGeometry } from '@/api/real/geometry'
import { GEOJSON_MAX } from '@/api/real/layers'
import { tilesQuery } from '@/api/real/mappable'
import { datasetMetaQuery } from '@/api/real/series'
import { RankBars } from '@/components/charts/RankBars'
import { fmtInt, fmtList, fmtNum } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { fmtDay, levelPlural, periodLabel } from './format'
import type { LevelState } from './useDatasetSeries'

const HOUR = 60 * 60 * 1000
const humanize = (k: string) => k.replace(/_/g, ' ')

/**
 * Features by kind: the record's exact counts; without them (an older engine) counted whole for a small dataset,
 * else the kinds seen in a sample (no counts).
 */
type Kinds = { counted: true; rows: { kind: string; n: number }[] } | { counted: false; kinds: string[]; sample: number }
const kindsQuery = (id: string, rows: number, enabled: boolean, exact: ExactGeometry | null) => ({
  queryKey: ['summary', 'kinds', id, rows, !!exact],
  queryFn: async (): Promise<Kinds> => {
    if (exact) {
      const counted = Object.entries(exact.byKind).map(([kind, c]) => ({ kind, n: totalOf(c) }))
      // features with no kind (an empty `kind`) have no bar to name, as below
      return { counted: true, rows: counted.filter((r) => r.kind && r.n > 0).sort((a, b) => b.n - a.n) }
    }
    if (rows <= GEOJSON_MAX) {
      const p = await getJson<{ fields: { kind?: (string | null)[] } }>(`/v2/features/${encodeURIComponent(id)}/points`, { format: 'json', fields: 'kind' })
      const by = new Map<string, number>()
      for (const k of p.fields.kind ?? []) by.set(k ?? '', (by.get(k ?? '') ?? 0) + 1)
      return { counted: true, rows: [...by].filter(([k]) => k).map(([kind, n]) => ({ kind, n })).sort((a, b) => b.n - a.n) }
    }
    const fc = await getJson<{ features: { properties: { kind?: string | null } }[] }>(`/v2/features/${encodeURIComponent(id)}`, { limit: 500 })
    return { counted: false, kinds: [...new Set(fc.features.map((f) => f.properties.kind).filter((k): k is string => !!k))].sort(), sample: fc.features.length }
  },
  staleTime: HOUR,
  retry: false,
  enabled,
})

const ACTION = 'pressable inline-flex min-h-9 items-center gap-1.5 rounded-lg border border-line2 px-3 text-[13px] text-ink hover:bg-bg3 max-md:min-h-10'

export function DataSummary({
  datasetId,
  reason,
  levels = [],
  level,
  onLevel,
  others = [],
  onIndicator,
  period,
  onMap,
}: {
  datasetId: string
  /** why the chart has nothing to draw, in one sentence */
  reason: string
  /** the current indicator's levels and whether each has values */
  levels?: LevelState[]
  level?: number
  onLevel?: (level: number) => void
  /** other indicators of the dataset known to have values */
  others?: { id: string; label: string }[]
  onIndicator?: (id: string) => void
  /** the latest period held, where the indicator has values */
  period?: string | null
  /** switch the block to its map */
  onMap?: () => void
}) {
  const { t } = useTranslation('dataset')
  const [theme] = useTheme()
  const { data: meta } = useQuery(datasetMetaQuery(datasetId))
  const { data: tiles } = useQuery(tilesQuery())
  const rows = meta?.current?.row_count ?? 0
  const features = meta?.kind === 'features'
  const kinds = useQuery(kindsQuery(datasetId, rows, features && rows > 0, exactOf([meta])))
  const layers = (tiles ?? []).flatMap((ts) => ts.layers.filter((l) => (l.dataset ?? ts.id) === datasetId).map((l) => ({ l, bounds: ts.bounds })))
  const bounds = layers[0]?.bounds
  const withValues = levels.filter((l) => l.has)

  const facts: [string, ReactNode][] = []
  if (meta?.current) facts.push([features ? t('chart.fallback.features') : meta.kind === 'boundaries' ? t('chart.fallback.units') : t('chart.fallback.rows'), fmtInt(rows)])
  if (bounds) facts.push([t('chart.fallback.extent'), t('chart.fallback.extentValue', { w: fmtNum(bounds[0], 2), e: fmtNum(bounds[2], 2), s: fmtNum(bounds[1], 2), n: fmtNum(bounds[3], 2) })])
  if (meta?.current) facts.push([t('chart.fallback.released'), [fmtDay(meta.current.published_at?.slice(0, 10)), meta.current.vintage].filter(Boolean).join(' · ') || meta.current.dsv])
  if (levels.length) facts.push([t('chart.fallback.levels'), withValues.length ? fmtList(withValues.map((l) => levelPlural(l.level))) : t('chart.fallback.levelsNone')])
  if (period) facts.push([t('chart.fallback.period'), periodLabel(period)])

  const k = kinds.data
  const bars = k?.counted ? k.rows.slice(0, 12).map((r) => ({ id: r.kind, label: humanize(r.kind), value: r.n })) : []

  return (
    <div className="min-h-[200px] rounded-xl border border-dashed border-line2 p-4 sm:p-5" data-summary>
      <p className="flex items-start gap-2 text-[14px] font-medium text-ink">
        <CircleAlert className="mt-0.5 size-4 shrink-0 text-ink3" />
        <span>{reason}</span>
      </p>
      {facts.length > 0 && (
        <dl className="mt-4 grid grid-cols-1 gap-px overflow-hidden rounded-lg border border-line bg-line sm:grid-cols-2">
          {facts.map(([label, value]) => (
            <div key={label} className="bg-bg2 px-3.5 py-2.5 sm:last:odd:col-span-2">
              <dt className="text-[12px] text-ink3">{label}</dt>
              <dd className="t-num mt-0.5 text-[13.5px] text-ink">{value}</dd>
            </div>
          ))}
        </dl>
      )}
      {bars.length > 1 && (
        <div className="mt-4">
          <p className="t-label mb-2">{t('chart.fallback.byKind')}</p>
          <RankBars rows={bars} short={fmtInt} color={categorical(theme)[3]} expanded onExpand={() => {}} head={12} tail={0} unit={t('chart.fallback.featuresUnit')} />
        </div>
      )}
      {k && !k.counted && k.kinds.length > 0 && (
        <p className="mt-4 text-[13px] leading-relaxed text-ink2">
          <span className="t-label mr-1.5">{t('chart.fallback.kindsSample', { n: fmtInt(k.sample) })}</span>
          {fmtList(k.kinds.slice(0, 12).map(humanize))}
          {k.kinds.length > 12 ? '…' : ''}
        </p>
      )}
      {(onMap || (onLevel && withValues.some((l) => l.level !== level)) || (onIndicator && others.length > 0)) && (
        <div className="mt-4 flex flex-wrap gap-2">
          {onMap && (
            <Button variant="inline" type="button" onClick={onMap} className={ACTION}>
              <MapIcon className="size-3.5" />
              {t('chart.preview.showMap')}
            </Button>
          )}
          {onLevel &&
            withValues
              .filter((l) => l.level !== level)
              .map((l) => (
                <Button variant="inline" key={l.level} type="button" onClick={() => onLevel(l.level)} className={ACTION}>
                  {t('chart.fallback.showLevel', { level: levelPlural(l.level) })}
                </Button>
              ))}
          {onIndicator &&
            others.slice(0, 3).map((o) => (
              <Button variant="inline" key={o.id} type="button" onClick={() => onIndicator(o.id)} className={ACTION}>
                {t('chart.fallback.showIndicator', { label: o.label })}
              </Button>
            ))}
        </div>
      )}
    </div>
  )
}
