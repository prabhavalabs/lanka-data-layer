import { Label } from '@/components/ui/label'
import { Skeleton } from '@/components/ui/skeleton'
import { ScrollArea } from '@/components/ui/scroll-area'
import { SearchField } from '@/components/common/SearchField'
import { useQuery } from '@tanstack/react-query'
import { ArrowUpRight, LayoutGrid, List, SlidersHorizontal, X } from 'lucide-react'
import { useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useSearchParams } from 'react-router'
import { datasetsQuery, themesQuery } from '@/api/queries'
import { isSample, type Dataset, type LicenceStatus, type ThemeId } from '@/api/types'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { Pager } from '@/components/common/Pager'
import { Sparkline } from '@/components/charts/Sparkline'
import { Eyebrow, FreshnessDot, LicenceLight, SampleMark } from '@/components/common/bits'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { DetailModal } from '@/components/ui/dialog'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { fmtCompact, fmtDate, fmtInt } from '@/lib/format'
import { useIsDesktop } from '@/lib/hooks'
import { cn } from '@/lib/utils'

type FacetKey = 'theme' | 'licence' | 'level' | 'publisher' | 'format'
type Filters = Record<FacetKey, string[]>
const EMPTY: Filters = { theme: [], licence: [], level: [], publisher: [], format: [] }

const PUBLISHER_TYPES: Dataset['publisherType'][] = ['government', 'multilateral', 'community', 'research', 'derived']
const LEVELS = ['ADM0', 'ADM1', 'ADM2', 'ADM3', 'ADM4', 'Grid', 'Point', 'Line', 'Polygon']

/** 'ADM1–ADM3' covers ADM1, ADM2 and ADM3; 'Grid 100 m' covers Grid. */
const covers = (x: string, l: string) => {
  const r = /^ADM(\d)–ADM(\d)$/.exec(x)
  const n = /^ADM(\d)$/.exec(l)
  return r && n ? Number(n[1]) >= Number(r[1]) && Number(n[1]) <= Number(r[2]) : x.startsWith(l)
}
const GEO_LEVELS = ['Grid', 'Point', 'Line', 'Polygon'] as const
const levelsOf = (d: Dataset) => LEVELS.filter((l) => d.levels.some((x) => covers(x, l)))
const facetValues = (d: Dataset): Filters => ({ theme: [d.theme], licence: [d.licence.status], level: levelsOf(d), publisher: [d.publisherType], format: d.formats })
const matches = (d: Dataset, f: Filters, skip?: FacetKey) => {
  const v = facetValues(d)
  return (Object.keys(f) as FacetKey[]).every((k) => k === skip || f[k].length === 0 || f[k].some((x) => v[k].includes(x)))
}

type Labels = { theme: (id: string) => string; level: (v: string) => string; publisher: (v: string) => string; licence: (v: string) => string }

function Facets({ data, filters, toggle, labels }: { data: Dataset[]; filters: Filters; toggle: (k: FacetKey, v: string) => void; labels: Labels }) {
  const { t } = useTranslation('catalogue')
  const groups: { key: FacetKey; title: string; options: string[]; label: (v: string) => React.ReactNode }[] = [
    { key: 'theme', title: t('facets.theme'), options: [...new Set(data.map((d) => d.theme))], label: labels.theme },
    { key: 'licence', title: t('facets.licence'), options: ['open', 'attribution', 'unclear'], label: (v) => <LicenceLight status={v as LicenceStatus} className="bg-transparent p-0" /> },
    { key: 'level', title: t('facets.level'), options: LEVELS, label: labels.level },
    { key: 'publisher', title: t('facets.publisher'), options: PUBLISHER_TYPES, label: labels.publisher },
    { key: 'format', title: t('facets.format'), options: [...new Set(data.flatMap((d) => d.formats))].sort(), label: (v) => <span className="font-mono text-[12.5px]">{v}</span> },
  ]
  return (
    <div className="divide-y divide-line">
      {groups.map((g) => (
        <div key={g.key} role="group" aria-labelledby={`fg-${g.key}`} className="pt-5 pb-4 first:pt-0">
          <h3 id={`fg-${g.key}`} className="t-label mb-1.5 px-1.5">
            {g.title}
          </h3>
          <ul className="space-y-0.5">
            {g.options.map((o) => {
              // counts respect every other facet, so a choice never leads to an empty list by surprise
              const count = data.filter((d) => matches(d, filters, g.key) && facetValues(d)[g.key].includes(o)).length
              const id = `f-${g.key}-${o}`
              return (
                <li key={o}>
                  <Label htmlFor={id} className={cn('flex min-h-8 cursor-pointer items-center gap-2.5 rounded-md px-1.5 text-[13.5px] text-ink2 hover:bg-bg3 hover:text-ink', count === 0 && 'opacity-45')}>
                    <Checkbox id={id} checked={filters[g.key].includes(o)} onCheckedChange={() => toggle(g.key, o)} />
                    <span className="flex-1 truncate">{g.label(o)}</span>
                    <span className="t-num font-mono text-[11px] text-ink3">{count}</span>
                  </Label>
                </li>
              )
            })}
          </ul>
        </div>
      ))}
    </div>
  )
}

type View = 'list' | 'grid'

function DatasetLink({ d, className, children }: { d: Dataset; className: string; children: React.ReactNode }) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Link to={`/data/${d.id}`} className={className}>{children}</Link>
      </TooltipTrigger>
      <TooltipContent lang="en" className="max-w-[min(90vw,26rem)] text-pretty">{d.title}</TooltipContent>
    </Tooltip>
  )
}

function ListRow({ d, themeLabel }: { d: Dataset; themeLabel: (id: string) => string }) {
  const { t } = useTranslation('catalogue')
  return (
    <li className="border-b border-line last:border-0">
      <DatasetLink d={d} className="group grid grid-cols-1 gap-x-6 gap-y-3 p-5 transition-colors duration-150 hover:bg-bg3/50 md:grid-cols-[minmax(0,1fr)_210px]">
        <div className="min-w-0">
          <div className="flex items-start gap-2">
            <h2 lang="en" className="line-clamp-2 min-h-[2lh] min-w-0 text-base md:block md:min-h-0 md:truncate font-semibold tracking-[-0.015em] text-ink">
              {d.title}
            </h2>
            <ArrowUpRight className="mt-1 size-4 shrink-0 text-ink3 transition-transform duration-200 ease-[var(--ease-out)] group-hover:translate-x-0.5 group-hover:-translate-y-0.5 group-hover:text-ink" />
          </div>
          <p lang="en" className="mt-1.5 line-clamp-2 min-h-[2lh] text-[14px] leading-relaxed text-ink2">
            {d.summary}
          </p>
          <div className="mt-3 flex min-w-0 flex-col items-start gap-x-3 gap-y-1 sm:flex-row sm:items-center text-[12.5px] text-ink3">
            <LicenceLight status={d.licence.status} label={d.licence.label} />
            <span lang="en" className="min-w-0 max-w-full truncate">{[d.publisher, d.vintage].filter(Boolean).join(' · ')}</span>
          </div>
          <div className="mt-3 flex flex-wrap gap-1.5">
            <Badge variant="outline">{themeLabel(d.theme)}</Badge>
            {d.levels.map((l) => (
              <Badge key={l} variant="mono">
                {l}
              </Badge>
            ))}
          </div>
        </div>
        <dl className="grid grid-cols-2 content-start gap-x-4 gap-y-2.5 border-t border-line pt-3 text-[12.5px] md:border-t-0 md:border-l md:pt-0 md:pl-6">
          <div>
            <dt className="text-ink3">{t('row.rows')}</dt>
            <dd className="t-num mt-0.5 text-[14px] font-medium text-ink">{fmtCompact(d.rows)}</dd>
          </div>
          <div>
            <dt className="text-ink3">{t('row.updated')}</dt>
            <dd className="t-num mt-0.5 text-[13px] text-ink">{d.updated ? fmtDate(d.updated, 'medium') : '—'}</dd>
          </div>
          <div className="col-span-2 flex items-center justify-between">
            <FreshnessDot state={d.freshness} />
            <Sparkline data={d.spark} width={76} height={20} dot={false} color="var(--ink3)" />
          </div>
          <div className="col-span-2 truncate font-mono text-[11px] text-ink3">{d.formats.join(' · ')}</div>
        </dl>
      </DatasetLink>
    </li>
  )
}

/** A card: the same facts as a row, with the tags up front, for scanning many at once. */
function GridCard({ d, themeLabel }: { d: Dataset; themeLabel: (id: string) => string }) {
  const { t } = useTranslation('catalogue')
  const levels = d.levels.slice(0, 3)
  return (
    <li className="min-w-0">
      <DatasetLink d={d} className="group flex h-full flex-col rounded-2xl border border-line bg-bg2 p-4 transition-[border-color,background-color] duration-150 hover:border-line2 hover:bg-bg3/40">
        <div className="flex flex-wrap items-center gap-1.5">
          <Badge variant="outline">{themeLabel(d.theme)}</Badge>
          {levels.map((l) => (
            <Badge key={l} variant="mono">
              {l}
            </Badge>
          ))}
          {d.levels.length > levels.length && <Badge variant="mono">+{d.levels.length - levels.length}</Badge>}
        </div>
        <h2 className="mt-3 flex items-start gap-1.5 text-[15px] leading-snug font-semibold tracking-[-0.015em] text-ink">
          <span lang="en" className="line-clamp-2 min-h-[2lh] min-w-0 flex-1">
            {d.title}
          </span>
          <ArrowUpRight className="mt-0.5 size-4 shrink-0 text-ink3 transition-transform duration-200 ease-[var(--ease-out)] group-hover:translate-x-0.5 group-hover:-translate-y-0.5 group-hover:text-ink" />
        </h2>
        <p lang="en" className="mt-1.5 line-clamp-3 min-h-[3lh] text-[13px] leading-relaxed text-ink2">
          {d.summary}
        </p>
        <div className="mt-auto pt-4">
          <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1.5 text-[12px] text-ink3">
            <LicenceLight status={d.licence.status} label={d.licence.label} />
            <FreshnessDot state={d.freshness} />
          </div>
          <div className="mt-3 flex items-center justify-between gap-3 border-t border-line pt-3 text-[12px]">
            <span lang="en" className="min-w-0 truncate text-ink3">
              {d.publisher}
            </span>
            <span className="t-num shrink-0 font-medium text-ink">{t('card.rows', { count: d.rows, n: fmtCompact(d.rows) })}</span>
          </div>
        </div>
      </DatasetLink>
    </li>
  )
}

export default function Catalogue() {
  const { t: common } = useTranslation('common')
  const { t } = useTranslation('catalogue')
  const { t: td } = useTranslation('dataset')
  const { data = [], isPending, error, refetch } = useQuery(datasetsQuery())
  const { data: themes = [] } = useQuery(themesQuery())
  const [params, setParams] = useSearchParams()
  const filters = useMemo(() => {
    const result = { ...EMPTY }
    for (const key of Object.keys(EMPTY) as FacetKey[]) {
      if (!params.has(key)) continue
      const available = new Set(data.flatMap(d => facetValues(d)[key]))
      result[key] = [...new Set(params.getAll(key))].filter(value => available.has(value))
    }
    return result
  }, [params, data])
  const q = params.get('q') ?? ''
  const order = params.get('sort')
  const sort = order === 'rows' || order === 'title' ? order : 'updated'
  const view: View = params.get('view') === 'grid' ? 'grid' : 'list'
  const size = view === 'grid' ? 24 : 20
  const top = useRef<HTMLDivElement>(null)
  function refine(changes: Record<string, string | string[]>) {
    const next = new URLSearchParams(params)
    next.delete('page')
    for (const [key, values] of Object.entries(changes)) {
      next.delete(key)
      for (const value of Array.isArray(values) ? values : [values]) if (value) next.append(key, value)
    }
    setParams(next, { replace: true })
  }

  // themes are named by id; a theme we have no words for keeps the label the API gives it
  const themeLabel = (id: string) => td(`theme.${id as ThemeId}`, { defaultValue: themes.find((x) => x.id === id)?.label ?? id })
  const labels: Labels = {
    theme: themeLabel,
    level: (v) => ((GEO_LEVELS as readonly string[]).includes(v) ? t(`levels.${v as (typeof GEO_LEVELS)[number]}`) : v),
    publisher: (v) => t(`publishers.${v as Dataset['publisherType']}`),
    licence: (v) => td(`licence.${v as LicenceStatus}`),
  }
  const toggle = (k: FacetKey, v: string) => {
    refine({ [k]: filters[k].includes(v) ? filters[k].filter(x => x !== v) : [...filters[k], v] })
  }
  const active = (Object.keys(filters) as FacetKey[]).flatMap((k) => filters[k].map((v) => [k, v] as const))

  const rows = useMemo(() => {
    const needle = q.trim().toLowerCase()
    const out = data.filter((d) => matches(d, filters) && (!needle || `${d.title} ${d.summary} ${d.publisher} ${d.id}`.toLowerCase().includes(needle)))
    const by: Record<string, (a: Dataset, b: Dataset) => number> = {
      updated: (a, b) => b.updated.localeCompare(a.updated),
      title: (a, b) => a.title.localeCompare(b.title),
      rows: (a, b) => b.rows - a.rows,
    }
    return out.sort(by[sort])
  }, [data, filters, q, sort])
  const pages = Math.max(1, Math.ceil(rows.length / size))
  const page = Math.min(pages, Math.max(1, Math.floor(Number(params.get('page'))) || 1))
  const pageRows = rows.slice((page - 1) * size, page * size)
  function pageParams(n: number) {
    const next = new URLSearchParams(params)
    if (n === 1) next.delete('page')
    else next.set('page', String(n))
    return next
  }
  function pageHref(n: number) {
    const next = pageParams(n)
    return '/data' + (next.size ? '?' + next : '')
  }
  function goTo(n: number) {
    setParams(pageParams(n))
    top.current?.focus({ preventScroll: true })
    top.current?.scrollIntoView({ block: 'start' })
  }

  const chip = (k: FacetKey, v: string) => (k === 'theme' ? labels.theme(v) : k === 'licence' ? labels.licence(v) : k === 'publisher' ? labels.publisher(v) : k === 'level' ? labels.level(v) : v)
  const facets = isPending ? (
    <div aria-busy className="space-y-3">
      {Array.from({ length: 16 }, (_, i) => <Skeleton key={i} className="h-5 w-3/4" />)}
    </div>
  ) : <Facets data={data} filters={filters} toggle={toggle} labels={labels} />
  // the filters modal is for widths where the side column is hidden; it closes if the window grows past that
  const [filtersOpen, setFiltersOpen] = useState(false)
  const desktop = useIsDesktop()
  if (error) return (
    <div role="alert" className="mx-auto max-w-lg px-5 py-32 text-center">
      <h1 className="t-h3">{common('error.generic')}</h1>
      <Button variant="outline" className="mt-4" onClick={() => void refetch()}>{common('retry')}</Button>
    </div>
  )

  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-24 sm:px-8 sm:pt-32">
      <header className="grid grid-cols-1 gap-8 border-b border-line pb-10 lg:grid-cols-[1.2fr_1fr] lg:items-end">
        <div>
          <Eyebrow>{t('hero.eyebrow')}</Eyebrow>
          <h1 className="t-h1 mt-5">{t('hero.title')}</h1>
          <p className="t-lead mt-5 max-w-[52ch]">{t('hero.lead', { count: data.length, n: isPending ? '…' : fmtInt(data.length) })}</p>
        </div>
        <dl className="grid grid-cols-3 gap-px overflow-hidden rounded-xl border border-line bg-line text-sm">
          {[
            [t('hero.rowsHeld'), fmtCompact(data.reduce((s, d) => s + d.rows, 0))],
            [t('hero.indicators'), fmtInt(data.reduce((s, d) => s + d.indicators, 0))],
            [t('hero.freshSources'), t('hero.freshOf', { fresh: fmtInt(data.filter((d) => d.freshness === 'fresh').length), total: fmtInt(data.length) })],
          ].map(([k, v]) => (
            <div key={k} className="min-w-0 bg-bg2 px-2 py-3.5 sm:px-4">
              <dt className="text-[12px] text-ink3">{k}</dt>
              <dd className="t-num mt-1 text-base sm:text-[19px] font-semibold tracking-[-0.02em]">{isPending ? <Skeleton as="span" className="inline-block h-5 w-14 align-middle" /> : v}</dd>
            </div>
          ))}
        </dl>
      </header>

      <div className="mt-8 grid grid-cols-1 gap-10 lg:grid-cols-[232px_minmax(0,1fr)]">
        <aside className="hidden lg:block">
          <div className="sticky top-24"><ScrollArea className="max-h-[calc(100dvh-7.5rem)] pr-2">{desktop && facets}</ScrollArea></div>
        </aside>

        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2.5">
            <SearchField className="flex-1 basis-full sm:basis-56" value={q} onValueChange={q => refine({ q })} label={t('toolbar.filterLabel')} placeholder={t('toolbar.filterPlaceholder')} />
            <Button variant="outline" className="h-10 max-sm:min-h-10 max-sm:px-2 lg:hidden" aria-haspopup="dialog" onClick={() => setFiltersOpen(true)}>
              <SlidersHorizontal /> {active.length ? t('toolbar.filtersCount', { count: active.length }) : t('toolbar.filters')}
            </Button>
            <DetailModal
              open={filtersOpen && !desktop}
              onOpenChange={setFiltersOpen}
              size="sm"
              title={t('toolbar.filtersTitle')}
              description={t('toolbar.filtersDescription')}
              bodyClassName="pt-2"
              footerClassName="justify-between"
              footer={
                <>
                  <Button type="button" variant="ghost" className="h-11 sm:h-9" disabled={!active.length} onClick={() => refine(EMPTY)}>
                    {t('summary.clearAll')}
                  </Button>
                  <Button type="button" className="h-11 sm:h-9" onClick={() => setFiltersOpen(false)}>
                    {t('toolbar.filtersShow', { count: rows.length, n: fmtInt(rows.length) })}
                  </Button>
                </>
              }
            >
              {facets}
            </DetailModal>
            <ToggleGroup type="single" value={view} onValueChange={(v) => v && refine({ view: v === 'grid' ? 'grid' : '' })} aria-label={t('toolbar.layout')} className="h-10 w-[76px] shrink-0">
              <ToggleGroupItem value="list" aria-label={t('toolbar.list')} title={t('toolbar.list')}>
                <List />
              </ToggleGroupItem>
              <ToggleGroupItem value="grid" aria-label={t('toolbar.grid')} title={t('toolbar.grid')}>
                <LayoutGrid />
              </ToggleGroupItem>
            </ToggleGroup>
            <div className="min-w-32 flex-1 sm:w-[220px] sm:flex-none">
              <Select value={sort} onValueChange={sort => refine({ sort })}>
                <SelectTrigger className="h-10" aria-label={t('toolbar.sort')}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="updated">{t('toolbar.sortUpdated')}</SelectItem>
                  <SelectItem value="title">{t('toolbar.sortTitle')}</SelectItem>
                  <SelectItem value="rows">{t('toolbar.sortRows')}</SelectItem>
                </SelectContent>
              </Select>
            </div>
          </div>

          <div className="mt-4 flex min-h-7 flex-wrap items-center gap-1.5">
            <span className="t-num mr-1 text-[13px] text-ink2">
              {isPending
                ? t('summary.loading')
                : rows.length > size
                  ? t(rows.length < data.length ? 'summary.pagedOfAll' : 'summary.paged', { from: fmtInt((page - 1) * size + 1), to: fmtInt(Math.min(page * size, rows.length)), total: fmtInt(rows.length), all: fmtInt(data.length) })
                  : t('summary.count', { shown: fmtInt(rows.length), all: fmtInt(data.length) })}
            </span>
            {data.some((d) => isSample(d.sample, 'spark')) && (
              <span className="order-last ml-auto inline-flex items-center gap-1.5 text-[12px] text-ink3">
                {t('summary.sparklines')} <SampleMark title={t('summary.sparklinesNote')} />
              </span>
            )}
            {active.map(([k, v]) => (
              <Button variant="inline" key={k + v} type="button" onClick={() => toggle(k, v)} className="pressable inline-flex h-6 items-center gap-1 rounded-full border border-line2 bg-bg3 pr-1.5 pl-2.5 text-[12px] text-ink hover:border-ink3" aria-label={t('summary.removeFilter', { name: chip(k, v) })}>
                {chip(k, v)}
                <X className="size-3 text-ink3" />
              </Button>
            ))}
            {active.length > 0 && (
              <Button variant="link" size="sm" type="button" onClick={() => refine(EMPTY)}>
                {t('summary.clearAll')}
              </Button>
            )}
          </div>

          <div ref={top} tabIndex={-1} className="scroll-mt-28 outline-none" />
          {!isPending && rows.length === 0 ? (
            <div className="mt-4 rounded-2xl border border-line bg-bg2 px-5 py-16 text-center">
              <p className="text-[15px] font-medium">{t('empty.title')}</p>
              <p className="mt-1 text-sm text-ink2">{t('empty.hint')}</p>
              <Button variant="outline" className="mt-5" onClick={() => refine({ ...EMPTY, q: '' })}>
                {t('empty.clear')}
              </Button>
            </div>
          ) : view === 'list' ? (
            <ul key={page} className="results-page mt-4 overflow-hidden rounded-2xl border border-line bg-bg2">
              {isPending &&
                Array.from({ length: 6 }, (_, i) => (
                  <li key={i} className="min-h-80 border-b border-line p-5 last:border-0 md:min-h-48">
                    <Skeleton className="h-5 w-3/4" />
                    <Skeleton className="mt-3 h-4 w-[70%]" />
                  </li>
                ))}
              {pageRows.map((d) => (
                <ListRow key={d.id} d={d} themeLabel={themeLabel} />
              ))}
            </ul>
          ) : (
            <ul key={`grid-${page}`} className="results-page mt-4 grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-3">
              {isPending && Array.from({ length: 6 }, (_, i) => <Skeleton as="li" key={i} className="h-[228px] rounded-2xl" />)}
              {pageRows.map((d) => (
                <GridCard key={d.id} d={d} themeLabel={themeLabel} />
              ))}
            </ul>
          )}
          {pages > 1 && <Pager className="mt-6" page={page} pages={pages} hrefFor={pageHref} onPageChange={goTo} />}
        </div>
      </div>
    </div>
  )
}
