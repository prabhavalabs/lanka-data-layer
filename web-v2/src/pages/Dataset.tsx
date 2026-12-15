import { Skeleton } from '@/components/ui/skeleton'
import { ScrollArea } from '@/components/ui/scroll-area'
import { Table, TableHeader, TableBody, TableRow, TableHead, TableCell } from '@/components/ui/table'
import { useQueries, useQuery } from '@tanstack/react-query'
import { ArrowUpRight, Check, ChevronRight, CircleHelp, Copy, Download, Minus, Plus, TriangleAlert } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useParams, useSearchParams } from 'react-router'
import { datasetQuery, themesQuery } from '@/api/queries'
import { indicatorCoverageQuery } from '@/api/real/coverage'
import { choroplethCandidates, drawable, planOf, previewLook, registryHas, tilesQuery, type MapPlan } from '@/api/real/mappable'
import { datasetMetaQuery, levelsOf, withdrawnReason } from '@/api/real/series'
import { isSample, type DatasetDetail, type ThemeId } from '@/api/types'
import { FreshnessDot, LicenceLight, SampleMark, SwapLabel } from '@/components/common/bits'
import { CodeBlock } from '@/components/common/CodeBlock'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Tabs, TabsContent, TabsList, TabsPanels, TabsTrigger } from '@/components/ui/tabs'
import { DatasetChart } from '@/features/dataset-chart/DatasetChart'
import { fmtDay, levelShort } from '@/features/dataset-chart/format'
import { MapPreview } from '@/features/dataset-map/MapPreview'
import { Seg } from '@/features/workspace/inspector/controls'
import { fmtInt, fmtNum } from '@/lib/format'
import { useCopy } from '@/lib/hooks'
import { API, DOWNLOADS } from '@/lib/site'
import { cn } from '@/lib/utils'

function Block({ id, title, kicker, children, className }: { id: string; title: string; kicker?: string; children: ReactNode; className?: string }) {
  return (
    <section id={id} className={cn('scroll-mt-28 border-t border-line pt-8', className)}>
      <div className="flex items-baseline justify-between gap-4">
        <h2 className="t-h3">{title}</h2>
        {kicker && <span className="t-label">{kicker}</span>}
      </div>
      <div className="mt-5">{children}</div>
    </section>
  )
}

function snippets(d: DatasetDetail) {
  return {
    api: `$ curl "${API}/datasets/${d.id}"\n$ curl "${API}/query" \\\n    -d '{"dataset":"${d.id}","filter":{"level":2},"limit":25}'`,
    mcp: `{\n  "method": "tools/call",\n  "params": {\n    "name": "describe_dataset",\n    "arguments": { "dataset_id": "${d.id}" }\n  }\n}`,
    cli: `$ lanka pull core\n$ lanka export ${d.id} --format parquet --where "level = 2"\n$ lanka diff ${(d.versions[1] ?? d.versions[0])?.dsv ?? ''} ${d.versions[0]?.dsv ?? ''} --dataset ${d.id}`,
    sql: `select *\nfrom '${DOWNLOADS}/${d.id}.parquet'\nlimit 10;`,
  }
}

function Cite({ text }: { text: string }) {
  const { t } = useTranslation('dataset')
  const [copied, copy] = useCopy()
  return (
    <div className="surface p-4">
      <div className="flex items-center justify-between">
        <span className="t-label">{t('page.citeAs')}</span>
        <Button variant="inline" type="button" onClick={() => copy(text)} className="pressable inline-flex items-center gap-1.5 rounded-md px-1.5 py-1 text-[12px] text-ink2 hover:bg-bg3 hover:text-ink">
          {copied ? <Check className="size-3.5 text-ok" /> : <Copy className="size-3.5" />}
          <SwapLabel on={copied} off={t('actions.copy')} onLabel={t('actions.copied')} />
        </Button>
      </div>
      <p lang="en" className="mt-2 text-[13px] leading-relaxed text-ink2">
        {text}
      </p>
    </div>
  )
}

/**
 * How the dataset reaches the map, from the engine: its record (kind, released rows, indicator levels, or 410
 * withdrawn) and the tiles catalogue. Both are cached and read in parallel; undefined until they answer.
 */
function useMapPlan(id: string): MapPlan | undefined {
  const meta = useQuery(datasetMetaQuery(id))
  const tiles = useQuery(tilesQuery())
  // indicators: where they actually have values, so a map is never offered for levels the release left empty
  const candidates = registryHas(id) ? [] : choroplethCandidates(meta.data)
  const covs = useQueries({ queries: candidates.map((i) => indicatorCoverageQuery(i)) })
  const settled = covs.every((q) => !q.isPending)
  const byId = settled ? Object.fromEntries(candidates.map((i, k) => [i.id, covs[k].data])) : undefined
  return planOf(id, meta.data, meta.error, tiles.data ?? (tiles.isError ? [] : undefined), true, byId)
}

/**
 * "The data at a glance": a map of the dataset whenever it has anything to draw, and that map is the view the
 * block opens on; the chart and the table of its indicators are one click away. The plan is known before the
 * page paints (the page waits for the record and the tiles catalogue), so the block never swaps chart for map.
 */
function ChartBlock({ id, title, plan, mapHref, sample }: { id: string; title: string; plan: MapPlan | undefined; mapHref?: string; sample: boolean }) {
  const { t } = useTranslation('dataset')
  const { data, isError } = useQuery(datasetMetaQuery(id))
  const [params] = useSearchParams()
  const indicator = params.get('indicator') ?? undefined
  const look = previewLook(plan)
  if (plan?.mode === 'none' && plan.reason === 'withdrawn') return null
  if (!look && (isError || (data && !data.indicators.some((i) => levelsOf(i).length > 0)))) return null
  const levels = plan?.mode === 'boundaries' ? plan.levels : look === 'boundaries' ? [1, 2, 3, 4] : null
  return (
    <Block id="chart" title={t('page.chartTitle')} kicker={t('page.chartKicker')}>
      <DatasetChart key={id + indicator} indicator={indicator} datasetId={id} mapHref={mapHref} sample={sample} look={look ?? undefined} preview={look ? levels ? <BoundaryPreview id={id} title={title} levels={levels} /> : <MapPreview id={id} title={title} /> : undefined} />
    </Block>
  )
}

/** Boundaries, one level at a time: districts first, with a switch to provinces, DS and GN divisions. */
function BoundaryPreview({ id, title, levels }: { id: string; title: string; levels: number[] }) {
  const { t } = useTranslation('dataset')
  const shown = levels.filter((l) => l > 0)
  const [level, setLevel] = useState(shown.includes(2) ? 2 : (shown[0] ?? 1))
  return (
    <div className="space-y-3">
      <Seg value={String(level)} onChange={(v) => setLevel(Number(v))} label={t('chart.field.adminLevel')} className="sm:w-auto sm:min-w-[360px]" options={shown.map((l) => ({ value: String(l), label: levelShort(l) }))} />
      <MapPreview id={id} title={title} boundaryLevel={level} />
      {/* always one line, so switching level moves nothing below */}
      <p className="text-[12px] text-ink3">{t(level === 4 ? 'chart.preview.gnNote' : 'chart.preview.levelNote')}</p>
    </div>
  )
}

/** Why a dataset has no map, said on its "View on the map" button. */
function NoMapButton({ plan }: { plan: Extract<MapPlan, { mode: 'none' }> }) {
  const { t } = useTranslation('dataset')
  return (
    <Button size="lg" variant="outline" disabled title={plan.reason === 'withdrawn' && plan.detail ? plan.detail : t(`page.noMapWhy.${plan.reason}.title`)}>
      {t(`page.noMapWhy.${plan.reason}.label`)}
    </Button>
  )
}

/** A dataset the engine withdrew (410 Gone): said plainly, with the engine's reason, and nothing drawn. */
function Withdrawn({ id, reason }: { id: string; reason: string }) {
  const { t } = useTranslation('dataset')
  return (
    <article className="mx-auto max-w-[1240px] px-5 pt-28 pb-24 sm:px-8 sm:pt-32">
      <nav aria-label={t('page.breadcrumb')} className="flex flex-wrap items-center gap-1.5 font-mono text-[12px] text-ink3">
        <Link to="/data" className="hover:text-ink">
          {t('page.data')}
        </Link>
        <ChevronRight className="size-3" />
        <span className="text-ink2">{id}</span>
      </nav>
      <div className="surface mt-8 p-6 sm:p-8">
        <span className="t-label inline-flex items-center gap-2 text-warn">
          <TriangleAlert className="size-4" /> {t('page.withdrawn.kicker')}
        </span>
        <h1 className="t-h2 mt-3">{t('page.withdrawn.title')}</h1>
        <p lang="en" className="mt-4 max-w-[72ch] text-[14.5px] leading-relaxed text-ink2">
          {reason}
        </p>
        <p className="mt-3 max-w-[72ch] text-[14px] leading-relaxed text-ink3">{t('page.withdrawn.body')}</p>
        <Button className="mt-6" variant="outline" asChild>
          <Link to="/data">{t('page.withdrawn.back')}</Link>
        </Button>
      </div>
    </article>
  )
}

export default function DatasetPage() {
  const { t: common } = useTranslation('common')
  const { t } = useTranslation('dataset')
  const { id = '' } = useParams()
  const { data: d, isPending, error, refetch } = useQuery(datasetQuery(id))
  const plan = useMapPlan(id)
  // the record and the tiles catalogue decide map or chart; the page waits for both so nothing swaps after paint
  const metaSettled = !useQuery(datasetMetaQuery(id)).isPending
  const tilesSettled = !useQuery(tilesQuery()).isPending
  const mapHref = drawable(plan) ? `/explore?dataset=${encodeURIComponent(id)}` : undefined
  const { data: themes = [] } = useQuery(themesQuery())

  const gone = withdrawnReason(error)
  if (gone) return <Withdrawn id={id} reason={gone} />
  if (error) return (
    <div role="alert" className="mx-auto max-w-lg px-5 py-32 text-center">
      <h1 className="t-h3">{common('error.generic')}</h1>
      <Button variant="outline" className="mt-4" onClick={() => void refetch()}>{common('retry')}</Button>
    </div>
  )
  if (isPending || !d || !metaSettled || !tilesSettled || (!plan && !error))
    return (
      <div className="mx-auto max-w-[1240px] px-5 pt-32 pb-24 sm:px-8">
        <Skeleton className="h-4 w-40" />
        <Skeleton className="mt-6 h-11 w-[min(560px,90%)]" />
        <Skeleton className="mt-4 h-5 w-[min(680px,95%)]" />
        <Skeleton className="mt-10 h-24 w-full" />
        <Skeleton className="mt-8 h-80 w-full" />
        <Skeleton className="mt-8 h-48 w-full" />
      </div>
    )

  const s = snippets(d)
  const stats: [string, ReactNode][] = [
    [t('page.stats.rows'), fmtInt(d.rows)],
    [t('page.stats.indicators'), d.indicators ? fmtInt(d.indicators) : t('page.stats.none')],
    [t('page.stats.vintage'), d.vintage],
    [t('page.stats.refresh'), d.cadence],
    [t('page.stats.updated'), fmtDay(d.updated) || '—'],
    [t('page.stats.size'), <span key="size" className="inline-flex flex-wrap items-center gap-x-2 gap-y-1">{`${fmtNum(d.sizeMb, 1, 1)} MB`}{isSample(d.sample, 'sizeMb') && <SampleMark />}</span>],
  ]

  return (
    <article className="mx-auto max-w-[1240px] px-5 pt-28 pb-24 sm:px-8 sm:pt-32">
      <nav aria-label={t('page.breadcrumb')} className="flex flex-wrap items-center gap-1.5 font-mono text-[12px] text-ink3">
        <Link to="/data" className="hover:text-ink">
          {t('page.data')}
        </Link>
        <ChevronRight className="size-3" />
        <Link to={`/data?theme=${d.theme}`} className="hover:text-ink">
          {t(`theme.${d.theme as ThemeId}`, { defaultValue: themes.find((x) => x.id === d.theme)?.label ?? d.theme })}
        </Link>
        <ChevronRight className="size-3" />
        <span className="text-ink2">{d.id}</span>
      </nav>

      <header className="mt-6 grid grid-cols-1 gap-8 lg:grid-cols-[1fr_auto] lg:items-end">
        <div>
          <h1 lang="en" className="t-h1 max-w-[20ch]">
            {d.title}
          </h1>
          <p lang="en" className="t-lead mt-5 max-w-[62ch]">
            {d.summary}
          </p>
          <div className="mt-5 flex flex-wrap items-center gap-x-3 gap-y-2 text-[13px] text-ink2">
            <LicenceLight status={d.licence.status} label={d.licence.label} />
            <FreshnessDot state={d.freshness} />
            <span className="text-line2">·</span>
            <span lang="en">{d.publisher}</span>
            {isSample(d.sample, '*') && <SampleMark title={t('page.sampleAll')} />}
          </div>
        </div>
        <div className="flex flex-wrap gap-2.5">
          <Button size="lg" asChild>
            <a href="#downloads">
              <Download /> {t('page.download')}
            </a>
          </Button>
          {mapHref ? (
            <Button size="lg" variant="outline" asChild>
              {/* a new tab, so the page stays where it was; the map opens with this dataset's layers in it */}
              <a href={mapHref} target="_blank" rel="noopener">
                {t('page.viewMap')} <ArrowUpRight />
              </a>
            </Button>
          ) : plan?.mode === 'none' ? (
            <NoMapButton plan={plan} />
          ) : (
            // still deciding: the button holds its place and its words, and does nothing yet
            <Button size="lg" variant="outline" disabled aria-busy>
              {t('page.viewMap')} <ArrowUpRight />
            </Button>
          )}
        </div>
      </header>

      <dl className="mt-10 grid grid-cols-2 gap-px overflow-hidden rounded-2xl border border-line bg-line sm:grid-cols-3 lg:grid-cols-6">
        {stats.map(([k, v]) => (
          <div key={k} className="bg-bg2 px-4 py-4">
            <dt className="text-[12px] text-ink3">{k}</dt>
            <dd className="t-num mt-1.5 text-[17px] leading-tight font-semibold tracking-[-0.02em] text-ink">{v}</dd>
          </div>
        ))}
      </dl>

      <div className="mt-12 grid grid-cols-1 gap-12 lg:grid-cols-[minmax(0,1fr)_340px] lg:gap-14">
        <div className="min-w-0 space-y-12">
          <ChartBlock key={d.id} id={d.id} title={d.title} plan={plan} mapHref={mapHref} sample={isSample(d.sample, '*')} />

          <section id="preview" className="scroll-mt-28">
            <Tabs defaultValue="preview">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <TabsList>
                  <TabsTrigger value="preview">{t('page.tabPreview')}</TabsTrigger>
                  <TabsTrigger value="schema">{t('page.tabColumns')}</TabsTrigger>
                </TabsList>
                <span className="t-label inline-flex flex-wrap items-center gap-2">
                  {d.previewNote ?? t('page.previewNote', { rows: fmtInt(d.rows) })}
                  {isSample(d.sample, 'preview') && <SampleMark />}
                </span>
              </div>
              <TabsContent value="preview">
                {d.preview.length === 0 ? (
                  <p className="rounded-xl border border-dashed border-line2 px-5 py-8 text-center text-[13.5px] text-ink2">{t('page.noPreviewRows')}</p>
                ) : (
                <ScrollArea axis="horizontal" className="rounded-xl border border-line bg-bg2">
                  <Table className="w-full min-w-[720px] border-collapse text-[12.5px]">
                    <TableHeader>
                      <TableRow className="border-b border-line">
                        {(d.previewColumns ?? d.columns.map((c) => c.name)).map((name) => (
                          <TableHead key={name} className="px-3.5 py-2.5 text-left font-mono text-[11px] font-normal whitespace-nowrap text-ink3">
                            {name}
                          </TableHead>
                        ))}
                      </TableRow>
                    </TableHeader>
                    <TableBody>
                      {d.preview.map((r, i) => (
                        <TableRow key={i} className="border-b border-line last:border-0 hover:bg-bg3/50">
                          {r.map((cell, j) => (
                            <TableCell key={j} className={cn('t-num px-3.5 py-2 whitespace-nowrap', typeof cell === 'number' ? 'text-right text-ink' : 'font-mono text-[12px] text-ink2')}>
                              {typeof cell === 'number' ? fmtNum(cell, 3) : cell}
                            </TableCell>
                          ))}
                        </TableRow>
                      ))}
                    </TableBody>
                  </Table>
                </ScrollArea>
                )}
              </TabsContent>
              <TabsContent value="schema">
                {d.columns.length === 0 ? (
                  <p className="rounded-xl border border-dashed border-line2 px-5 py-8 text-center text-[13.5px] text-ink2">{t('page.noColumns')}</p>
                ) : (
                <div className="overflow-hidden rounded-xl border border-line bg-bg2">
                  {d.columns.map((c) => (
                    <div key={c.name} className="grid grid-cols-1 sm:grid-cols-[150px_70px_minmax(0,1fr)] gap-3 border-b border-line px-4 py-2.5 text-[13px] last:border-0">
                      <code className="text-[12.5px] text-ink">{c.name}</code>
                      <span className="font-mono text-[11.5px] text-ink3">{c.type}</span>
                      <span className="text-ink2">{c.note || '—'}</span>
                    </div>
                  ))}
                </div>
                )}
              </TabsContent>
            </Tabs>
          </section>

          <Block id="contains" title={t('page.contains')}>
            <p lang="en" className="max-w-[68ch] text-[15px] leading-relaxed text-ink2">
              {d.description}
            </p>
            <ul className="mt-5 grid grid-cols-1 gap-x-8 gap-y-2.5 sm:grid-cols-2">
              {d.contains.map((c) => (
                <li key={c} lang="en" className="grid grid-cols-[14px_1fr] gap-2.5 text-[14px] text-ink2">
                  <span className="mt-[9px] h-px w-3.5 bg-ink3" />
                  {c}
                </li>
              ))}
            </ul>
          </Block>

          <Block id="method" title={t('page.method')}>
            <ol className="grid grid-cols-1 gap-px overflow-hidden rounded-xl border border-line bg-line sm:grid-cols-2 sm:grid-fill-2">
              {d.method.map((m, i) => (
                <li key={m} lang="en" className="grid grid-cols-[26px_1fr] gap-2 bg-bg2 p-4 text-[14px] leading-relaxed text-ink2">
                  <span className="t-num font-mono text-[11.5px] text-ink3">0{i + 1}</span>
                  {m}
                </li>
              ))}
            </ol>
          </Block>

          <Block id="limits" title={t('page.limits')}>
            <div className="rounded-xl border border-[color-mix(in_oklab,var(--warn)_35%,var(--line))] bg-warn-soft p-5">
              <div className="flex items-center gap-2 text-[13px] font-medium text-warn">
                <TriangleAlert className="size-4" /> {t('page.readFirst')}
              </div>
              <ul className="mt-3.5 space-y-3">
                {d.limits.map((l) => (
                  <li key={l} lang="en" className="grid grid-cols-[14px_1fr] gap-2.5 text-[14.5px] leading-relaxed text-ink">
                    <span className="mt-[10px] h-px w-3.5 bg-warn" />
                    {l}
                  </li>
                ))}
              </ul>
            </div>
          </Block>

          <Block id="sources" title={t('page.sources')} kicker={t('page.sourcesKicker', { count: d.sources.length, n: fmtInt(d.sources.length) })}>
            <ol className="space-y-3">
              {d.sources.map((src) => (
                <li key={src.n} className="surface grid grid-cols-[28px_1fr] gap-x-3 p-4">
                  <span className="t-num grid size-6 place-items-center rounded-md border border-line2 font-mono text-[11px] text-ink2">{src.n}</span>
                  <div className="min-w-0">
                    <a href={src.url} target="_blank" rel="noreferrer" className="inline-flex items-start gap-1 text-[14.5px] font-medium text-ink hover:text-brand-ink">
                      {src.title} <ArrowUpRight className="mt-0.5 size-3.5 shrink-0" />
                    </a>
                    <div className="mt-1.5 flex flex-wrap items-center gap-x-3 gap-y-1.5 text-[12.5px] text-ink2">
                      <span>{src.publisher}</span>
                      <LicenceLight status={src.status} label={src.licence} />
                      {src.retrieved && <span className="text-ink3">{t('page.retrieved', { date: fmtDay(src.retrieved) })}</span>}
                    </div>
                    {src.sha256 && <div className="mt-2 truncate font-mono text-[11px] text-ink3">sha256 {src.sha256}</div>}
                  </div>
                </li>
              ))}
            </ol>
            {d.licence.status === 'unclear' ? (
              <div className="mt-4 flex gap-2.5 rounded-xl border border-[color-mix(in_oklab,var(--warn)_35%,var(--line))] bg-warn-soft px-4 py-3 text-[13px] leading-relaxed text-ink">
                <CircleHelp className="mt-0.5 size-4 shrink-0 text-warn" />
                <p>
                  {t('page.unclearNote')}{' '}
                  <Link to="/terms#takedown" className="font-medium text-warn hover:underline">
                    {t('page.requestRemoval')}
                  </Link>
                </p>
              </div>
            ) : (
              <p className="mt-3 text-xs text-ink3">
                {t('page.reuseNote')}{' '}
                <Link to="/terms#licensing" className="link-draw text-ink2 hover:text-ink">
                  {t('page.licensingLink')}
                </Link>
              </p>
            )}
          </Block>

          <Block id="versions" title={t('page.versions')} kicker={t('page.versionsKicker')}>
            <div className="overflow-hidden rounded-xl border border-line bg-bg2">
              {d.versions.map((v, i) => (
                // id and pill, then the date; the note and the counts on a second line until there is room for all four
                <div key={v.dsv} className="grid grid-cols-1 sm:grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 gap-y-1 border-b border-line px-4 py-3 last:border-0 xl:grid-cols-[232px_92px_minmax(0,1fr)_auto]">
                  <code className="flex min-w-0 items-center gap-2 text-[12.5px] text-ink">
                    <span className="truncate">{v.dsv}</span>
                    {i === 0 && <Badge variant="brand">{t('page.currentBadge')}</Badge>}
                  </code>
                  <span className="t-num text-[12.5px] whitespace-nowrap text-ink3 sm:text-right xl:text-left">{fmtDay(v.date)}</span>
                  <span lang="en" className="min-w-0 text-[13.5px] text-ink2">
                    {v.note}
                  </span>
                  <span className="t-num flex sm:justify-end gap-3 font-mono text-[11.5px] xl:justify-start">
                    <span className="inline-flex items-center gap-0.5 text-ok">
                      <Plus className="size-3" />
                      {fmtInt(v.added)}
                    </span>
                    <span className="text-ink2">~{fmtInt(v.changed)}</span>
                    <span className="inline-flex items-center gap-0.5 text-bad">
                      <Minus className="size-3" />
                      {fmtInt(v.removed)}
                    </span>
                  </span>
                </div>
              ))}
            </div>
            <p className="mt-2.5 text-xs text-ink3">{t('page.versionsNote')}</p>
          </Block>
        </div>

        <aside className="space-y-6 lg:sticky lg:top-24 lg:self-start">
          <div id="downloads" className="surface scroll-mt-28 overflow-hidden">
            <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1.5 border-b border-line px-4 py-3">
              <h2 className="text-[14px] font-semibold">{t('page.downloads')}</h2>
              <span className="t-label inline-flex items-center gap-2">
                {isSample(d.sample, 'downloads') && <SampleMark title={t('page.downloadsSampleTitle')} />}
                {t('page.release', { version: d.dataVersion ?? '20261118.1' })}
              </span>
            </div>
            <ul>
              {d.downloads.map((f) => (
                <li key={f.format} className="border-b border-line last:border-0">
                  <a href={f.href} className="group flex items-center gap-3 px-4 py-2.5 transition-colors duration-150 hover:bg-bg3/60">
                    <span className="w-[86px] shrink-0 text-[13px] font-medium text-ink">{f.format}</span>
                    <span className="min-w-0 flex-1 truncate font-mono text-[11.5px] text-ink3">{f.label}</span>
                    <span className="t-num text-[12px] text-ink2">{f.size}</span>
                    <Download className="size-3.5 text-ink3 transition-transform duration-200 ease-[var(--ease-out)] group-hover:translate-y-0.5 group-hover:text-ink" />
                  </a>
                </li>
              ))}
            </ul>
            <p className="border-t border-line px-4 py-2.5 text-[11.5px] leading-relaxed text-ink3">{t('page.checksummed')} {d.licence.status === 'unclear' ? t('page.notInBundle') : t('page.inBundle')}</p>
          </div>

          <Tabs defaultValue="api">
            <TabsList className="w-full [&>button]:flex-1 [&>button]:px-1.5">
              <TabsTrigger value="api">API</TabsTrigger>
              <TabsTrigger value="mcp">MCP</TabsTrigger>
              <TabsTrigger value="cli">CLI</TabsTrigger>
              <TabsTrigger value="sql">DuckDB</TabsTrigger>
            </TabsList>
            <TabsPanels>
              <TabsContent value="api" forceMount>
                <CodeBlock code={s.api} className="h-full" />
              </TabsContent>
              <TabsContent value="mcp" forceMount>
                <CodeBlock code={s.mcp} lang="json" className="h-full" />
              </TabsContent>
              <TabsContent value="cli" forceMount>
                <CodeBlock code={s.cli} className="h-full" />
              </TabsContent>
              <TabsContent value="sql" forceMount>
                <CodeBlock code={s.sql} lang="sql" className="h-full" />
              </TabsContent>
            </TabsPanels>
          </Tabs>

          <Cite text={d.citation} />

          <div>
            <div className="t-label mb-2.5">{t('page.usedIn')}</div>
            <ul className="space-y-1.5">
              {d.usedIn.map((u) => (
                <li key={u.href}>
                  <Link to={u.href} className="link-draw inline-flex items-center gap-1 text-[13.5px] text-ink2 hover:text-ink">
                    {u.label}
                  </Link>
                </li>
              ))}
            </ul>
          </div>
        </aside>
      </div>
    </article>
  )
}
