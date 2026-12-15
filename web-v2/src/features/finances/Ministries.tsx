import { ScrollArea } from '@/components/ui/scroll-area'
import { Table, TableHeader, TableBody, TableRow, TableHead, TableCell, TableCaption } from '@/components/ui/table'
import { Button } from '@/components/ui/button'
import { SearchField } from '@/components/common/SearchField'
import { useQueries } from '@tanstack/react-query'
import { ArrowDown, ArrowDownUp, ArrowUp, ChartLine, Info, TriangleAlert } from 'lucide-react'
import { useEffect, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { budgetYearQuery, creditOf, isFinal, sectorHeadsQuery, type BudgetKind } from '@/api/finance'
import { Swatch } from '@/components/charts/chartKit'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { fmtInt, fmtPct } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { cn } from '@/lib/utils'
import { fmtRs } from './money'
import { BudgetControls } from './BudgetControls'
import { ChartSkeleton, ErrorBox, Note, Section } from './parts'
import { bandOf, buildTable, namesDiffer, OVER, UNDER, type Row } from './rows'
import { useBudgetYear } from './useBudget'

type SortKey = 'head' | 'name' | 'estimate' | 'revised' | 'actual' | 'rate'
const BAR_ROWS = 12
const PAGE = 20
const BOOK: Record<BudgetKind, number> = { estimate: 0, revised: 1, actual: 2 }

/** 6. How much each ministry was given, and how much of it was spent. */
export function Ministries({ onPickHead }: { onPickHead: (head: string) => void }) {
  const { t } = useTranslation('finances')
  const [theme] = useTheme()
  const { type, head, sector, set, year, by } = useBudgetYear()
  const reads = useQueries({ queries: (['estimate', 'revised', 'actual'] as const).map((k) => budgetYearQuery(k, year, year > 0)) })
  const [est, rev, act] = reads.map((r) => r.data)
  const failed = reads.find((r) => r.isError)
  const table = useMemo(() => buildTable({ estimate: est, revised: rev, actual: act }, year, type), [est, rev, act, year, type])
  const [filter, setFilter] = useState<string>('all')
  const [q, setQ] = useState('')
  const [sort, setSort] = useState<{ key: SortKey; dir: 'asc' | 'desc' }>({ key: 'estimate', dir: 'desc' })
  const [all, setAll] = useState(false)
  useEffect(() => setAll(false), [year, type, filter, q, sector])
  // a sector picked above narrows the table to its heads: those of the year's estimate and of its actual
  const members = useQueries({ queries: (['estimate', 'actual'] as const).map((k) => sectorHeadsQuery(k, sector ?? '', year, !!sector && year > 0)) })
  const sectorHeads = useMemo(
    () => (sector ? new Set(members.flatMap((r) => (r.data?.lines ?? []).filter((l) => l.dims.head !== 'total' && l.dims.budget_sector === sector).map((l) => l.dims.head))) : null),
    [sector, members[0].data, members[1].data],
  )
  const col = categorical(theme)

  const types = useMemo(() => ['all', ...new Set(table.rows.map((r) => r.headType))], [table.rows])
  const shown = useMemo(() => {
    const words = q.toLowerCase().split(/\s+/).filter(Boolean)
    const rows = table.rows.filter((r) => (!sectorHeads || sectorHeads.has(r.head)) && (filter === 'all' || r.headType === filter) && words.every((w) => `${r.head} ${r.name}`.toLowerCase().includes(w)))
    const sign = sort.dir === 'asc' ? 1 : -1
    const val = (r: Row): number | string | undefined => (sort.key === 'name' ? r.name.toLowerCase() : sort.key === 'head' ? r.head : r[sort.key])
    return rows.sort((a, b) => {
      const x = val(a)
      const y = val(b)
      if (x === undefined && y === undefined) return a.head.localeCompare(b.head)
      if (x === undefined) return 1 // a row with no figure goes last whichever way the column is sorted
      if (y === undefined) return -1
      return (x < y ? -1 : x > y ? 1 : 0) * sign || a.head.localeCompare(b.head)
    })
  }, [table.rows, filter, q, sort, sectorHeads])
  const bars = useMemo(() => [...shown].sort((a, b) => (b.estimate ?? b.actual ?? 0) - (a.estimate ?? a.actual ?? 0)).slice(0, BAR_ROWS), [shown])
  const scale = Math.max(1, ...bars.flatMap((r) => [r.estimate ?? 0, r.actual ?? 0]))

  const hasActual = table.total.actual !== undefined || table.rows.some((r) => r.actual !== undefined)
  const draft = est ? !isFinal([...est.lines].flatMap((l) => [l.pts.get(year)]).find(Boolean)) : false
  const loading = by.loading || reads.some((r) => r.isPending)
  const sortBy = (key: SortKey) => setSort((s) => (s.key === key ? { key, dir: s.dir === 'desc' ? 'asc' : 'desc' } : { key, dir: key === 'name' || key === 'head' ? 'asc' : 'desc' }))
  const visible = all ? shown : shown.slice(0, PAGE)
  const light = `${col[3]}55`

  return (
    <Section id="ministries" title={t('ministry.title')} lead={t('ministry.lead')} controls={<BudgetControls draft={draft} />} credits={est ? [creditOf(est)] : undefined}>
      {by.error || failed ? (
        <ErrorBox error={by.error ?? failed?.error} retry={() => (by.retry(), reads.forEach((r) => r.isError && r.refetch()))} />
      ) : loading || !year ? (
        <ChartSkeleton h="h-[34rem]" />
      ) : (
        <div className="flex flex-col gap-4">
          {draft && (
            <p className="flex items-start gap-2 rounded-lg border border-warn/35 bg-warn-soft px-3.5 py-2.5 text-[13px] text-ink">
              <TriangleAlert className="mt-0.5 size-4 shrink-0 text-warn" aria-hidden />
              {t('ministry.draftNote', { year })}
            </p>
          )}
          {!hasActual && (
            <p className="flex items-start gap-2 rounded-lg border border-line2 bg-bg3/60 px-3.5 py-2.5 text-[13px] text-ink2">
              <Info className="mt-0.5 size-4 shrink-0" aria-hidden />
              {t('ministry.noActualNote', { year, book: year + 2 })}
            </p>
          )}

          <dl className="grid grid-cols-2 gap-3 lg:grid-cols-4">
            {(
              [
                ['estimate', table.total.estimate],
                ['revised', table.total.revised],
                ['actual', table.total.actual],
              ] as const
            ).map(([k, v]) => (
              <div key={k} className="surface flex flex-col gap-0.5 p-4">
                <dt className="text-[12.5px] font-medium text-ink2">{t(`ministry.col.${k}`)}</dt>
                <dd className="t-num text-[1.35rem] leading-tight font-semibold text-ink">{v === undefined ? '–' : fmtRs(v)}</dd>
              </div>
            ))}
            <div className="surface flex flex-col gap-0.5 p-4">
              <dt className="text-[12.5px] font-medium text-ink2">{t('ministry.col.rate')}</dt>
              <dd className="t-num text-[1.35rem] leading-tight font-semibold text-ink">{table.total.rate === undefined ? '–' : fmtPct(table.total.rate, 1)}</dd>
            </div>
          </dl>

          {sector && (
            <div className="flex flex-wrap items-center gap-x-3 gap-y-2 rounded-lg border border-line2 bg-bg3/60 px-3.5 py-2.5 text-[13px] text-ink">
              <span>{t('ministry.sectorOnly', { sector: t(`sector.name.${sector}`, { defaultValue: sector }) })}</span>
              <Button variant="inline" type="button" onClick={() => set({ sector: null })} className="pressable h-7 rounded-md border border-line2 px-2.5 text-[12.5px] text-ink2 hover:text-ink">
                {t('ministry.sectorClear')}
              </Button>
            </div>
          )}

          <div className="flex flex-wrap items-center gap-2" role="group" aria-label={t('ministry.filterType')}>
            {types.map((ty) => (
              <Button variant="inline"
                key={ty}
                type="button"
                aria-pressed={filter === ty}
                onClick={() => setFilter(ty)}
                className={cn('pressable h-8 rounded-full border px-3 text-[12.5px]', filter === ty ? 'border-ink bg-ink text-bg' : 'border-line2 bg-bg2/60 text-ink2 hover:text-ink')}
              >
                {ty === 'all' ? t('ministry.allTypes') : t(`ministry.headTypes.${ty}`, { defaultValue: ty })}
              </Button>
            ))}
          </div>

          {shown.length === 0 ? (
            <p className="surface p-8 text-center text-[14px] text-ink2">{table.rows.length ? t('ministry.noMatch') : t('ministry.empty', { year, type: t(`ministry.types.${type}`) })}</p>
          ) : (
            <>
              <div className="surface p-4 sm:p-5">
                <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1">
                  <h3 className="text-[15px] font-semibold text-ink">{t('ministry.barsTitle', { n: Math.min(BAR_ROWS, bars.length), year })}</h3>
                  <ul className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[12px] text-ink2">
                    <li className="inline-flex items-center gap-1.5">
                      <span className="inline-block size-2.5 rounded-[2px]" style={{ background: light, outline: `1px solid ${col[3]}` }} />
                      {t('ministry.legendAllocated')}
                    </li>
                    <li className="inline-flex items-center gap-1.5">
                      <Swatch color={col[3]} />
                      {t('ministry.legendSpent')}
                    </li>
                  </ul>
                </div>
                <ol className="mt-4 flex flex-col gap-3">
                  {bars.map((r) => {
                    const band = bandOf(r.rate)
                    return (
                      <li key={r.head}>
                        <div className="flex items-baseline justify-between gap-3">
                          <Button variant="inline" type="button" onClick={() => onPickHead(r.head)} className="min-w-0 text-left text-[13px] leading-snug text-ink hover:underline focus-visible:underline" title={t('ministry.seeOverTime')}>
                            <span className="t-num mr-1.5 font-mono text-[11px] text-ink3">{r.head}</span>
                            {r.name}
                          </Button>
                          <span className="t-num shrink-0 text-[12.5px] text-ink2">
                            {r.estimate === undefined ? '–' : fmtRs(r.estimate)}
                            {r.rate !== undefined && <span className={cn('ml-1.5 font-medium', band === 'under' && 'text-warn', band === 'over' && 'text-bad')}>{fmtPct(r.rate, 0)}</span>}
                          </span>
                        </div>
                        <div
                          className="relative mt-1 h-3.5 overflow-hidden rounded-[3px] bg-bg3"
                          role="img"
                          aria-label={t('ministry.barAria', { name: r.name, estimate: r.estimate === undefined ? '–' : fmtRs(r.estimate), actual: r.actual === undefined ? '–' : fmtRs(r.actual) })}
                        >
                          {r.estimate !== undefined && <div className="absolute inset-y-0 left-0 rounded-[3px]" style={{ width: `${Math.max(0.4, (r.estimate / scale) * 100)}%`, background: light, outline: `1px solid ${col[3]}`, outlineOffset: -1 }} />}
                          {r.actual !== undefined && <div className="absolute inset-y-[3px] left-0 rounded-[2px]" style={{ width: `${Math.max(0.4, (r.actual / scale) * 100)}%`, background: col[3] }} />}
                        </div>
                      </li>
                    )
                  })}
                </ol>
              </div>

              <div className="surface overflow-hidden">
                <div className="flex flex-wrap items-center justify-between gap-3 border-b border-line px-4 py-3 sm:px-5">
                  <h3 className="text-[15px] font-semibold text-ink">
                    {t('ministry.tableTitle', { year })} <span className="t-num font-normal text-ink3">· {fmtInt(shown.length)}</span>
                  </h3>
                  <SearchField className="w-full sm:w-64" value={q} onValueChange={setQ} label={t('ministry.search')} />
                </div>
                <ScrollArea axis="horizontal" className="relative">
                  <Table className="w-full min-w-[40rem] border-collapse text-[13px]">
                    <TableCaption className="sr-only">{t('ministry.tableCaption', { year, type: t(`ministry.types.${type}`) })}</TableCaption>
                    <TableHeader>
                      <TableRow className="border-b border-line text-left text-[12px] text-ink2">
                        <Th k="head" sort={sort} onSort={sortBy} className="w-16">
                          {t('ministry.col.head')}
                        </Th>
                        <Th k="name" sort={sort} onSort={sortBy}>
                          {t('ministry.col.name')}
                        </Th>
                        <Th k="estimate" sort={sort} onSort={sortBy} right>
                          {t('ministry.col.estimate')}
                        </Th>
                        <Th k="revised" sort={sort} onSort={sortBy} right className="hidden md:table-cell">
                          {t('ministry.col.revised')}
                        </Th>
                        <Th k="actual" sort={sort} onSort={sortBy} right>
                          {t('ministry.col.actual')}
                        </Th>
                        <Th k="rate" sort={sort} onSort={sortBy} className="w-[10.5rem]">
                          {t('ministry.col.rate')}
                        </Th>
                        <TableHead scope="col" className="w-10 px-2 py-2">
                          <span className="sr-only">{t('ministry.seeOverTime')}</span>
                        </TableHead>
                      </TableRow>
                    </TableHeader>
                    <TableBody>
                      {visible.map((r) => (
                        <MinistryRow key={r.head} r={r} year={year} selected={r.head === head} onPick={() => onPickHead(r.head)} />
                      ))}
                    </TableBody>
                  </Table>
                </ScrollArea>
                {shown.length > PAGE && (
                  <div className="border-t border-line px-4 py-2.5 text-center sm:px-5">
                    <Button variant="inline" type="button" onClick={() => setAll((v) => !v)} className="pressable h-8 rounded-md px-3 text-[13px] text-ink2 hover:bg-bg3 hover:text-ink">
                      {all ? t('ministry.showFewer') : t('ministry.showAll', { n: fmtInt(shown.length) })}
                    </Button>
                  </div>
                )}
              </div>
              <ul className="flex flex-wrap items-center gap-x-5 gap-y-1 text-[12.5px] text-ink2">
                <li className="inline-flex items-center gap-1.5">
                  <ArrowDown className="size-3.5 text-warn" aria-hidden />
                  {t('ministry.legendUnder', { pct: UNDER })}
                </li>
                <li className="inline-flex items-center gap-1.5">
                  <ArrowUp className="size-3.5 text-bad" aria-hidden />
                  {t('ministry.legendOver', { pct: OVER })}
                </li>
              </ul>
            </>
          )}
        </div>
      )}
      <Note>{t('ministry.note')}</Note>
    </Section>
  )
}

function Th({ k, sort, onSort, right, className, children }: { k: SortKey; sort: { key: SortKey; dir: 'asc' | 'desc' }; onSort: (k: SortKey) => void; right?: boolean; className?: string; children: React.ReactNode }) {
  const on = sort.key === k
  return (
    <TableHead scope="col" aria-sort={on ? (sort.dir === 'asc' ? 'ascending' : 'descending') : 'none'} className={cn('px-3 py-1 font-medium first:pl-4 sm:first:pl-5', right && 'text-right', className)}>
      <Button variant="inline" type="button" onClick={() => onSort(k)} className={cn('pressable inline-flex h-8 items-center gap-1 rounded-md px-1.5 hover:text-ink', on && 'text-ink', right && 'flex-row-reverse')}>
        {children}
        {on ? sort.dir === 'asc' ? <ArrowUp className="size-3" aria-hidden /> : <ArrowDown className="size-3" aria-hidden /> : <ArrowDownUp className="size-3 opacity-50" aria-hidden />}
      </Button>
    </TableHead>
  )
}

function MinistryRow({ r, year, selected, onPick }: { r: Row; year: number; selected: boolean; onPick: () => void }) {
  const { t } = useTranslation('finances')
  const differs = namesDiffer(r.names)
  const band = bandOf(r.rate)
  const width = r.rate === undefined ? 0 : Math.min(r.rate, 150) / 1.5
  return (
    <TableRow className={cn('border-b border-line last:border-b-0', selected && 'bg-brand-soft')} aria-current={selected || undefined}>
      <TableCell className="t-num px-3 py-2 pl-4 font-mono text-[12px] text-ink3 sm:pl-5">{r.head}</TableCell>
      <TableCell className="max-w-[26rem] px-3 py-2 leading-snug text-ink">
        {r.name}
        {differs && (
          <Tooltip>
            <TooltipTrigger asChild>
              <Button variant="inline" type="button" className="ml-1.5 inline-flex translate-y-0.5 text-ink3 hover:text-ink" aria-label={t('ministry.nameDiffers')}>
                <Info className="size-3.5" aria-hidden />
              </Button>
            </TooltipTrigger>
            <TooltipContent className="max-w-xs">
              <p className="mb-1 font-medium">{t('ministry.nameDiffers')}</p>
              {(Object.keys(BOOK) as BudgetKind[])
                .filter((k) => r.names[k])
                .map((k) => (
                  <p key={k}>
                    <span className="t-num text-ink3">{t('ministry.book', { year: year + BOOK[k] })}:</span> {r.names[k]}
                  </p>
                ))}
            </TooltipContent>
          </Tooltip>
        )}
      </TableCell>
      <TableCell className="t-num px-3 py-2 text-right text-ink">{r.estimate === undefined ? '–' : fmtRs(r.estimate)}</TableCell>
      <TableCell className="t-num hidden px-3 py-2 text-right text-ink2 md:table-cell">{r.revised === undefined ? '–' : fmtRs(r.revised)}</TableCell>
      <TableCell className="t-num px-3 py-2 text-right text-ink">{r.actual === undefined ? '–' : fmtRs(r.actual)}</TableCell>
      <TableCell className="px-3 py-2">
        {r.rate === undefined ? (
          <span className="text-ink3">–</span>
        ) : (
          <div className="flex items-center gap-2">
            <div className="relative h-2 w-16 shrink-0 rounded-full bg-bg4 sm:w-20" aria-hidden>
              <div className={cn('absolute inset-y-0 left-0 rounded-full', band === 'under' ? 'bg-warn' : band === 'over' ? 'bg-bad' : 'bg-ink3')} style={{ width: `${Math.max(2, width)}%` }} />
              <div className="absolute -inset-y-[3px] w-px bg-ink" style={{ left: `${100 / 1.5}%` }} />
            </div>
            <span className={cn('t-num inline-flex items-center gap-1 font-medium', band === 'under' && 'text-warn', band === 'over' && 'text-bad')}>
              {band === 'under' && <ArrowDown className="size-3" aria-hidden />}
              {band === 'over' && <ArrowUp className="size-3" aria-hidden />}
              {fmtPct(r.rate, 0)}
              {band !== 'ok' && <span className="sr-only"> {t(`ministry.band.${band as 'under' | 'over'}`)}</span>}
            </span>
          </div>
        )}
      </TableCell>
      <TableCell className="px-2 py-1">
        <Button variant="inline" type="button" onClick={onPick} title={t('ministry.seeOverTime')} aria-label={`${t('ministry.seeOverTime')}: ${r.name}`} className="pressable inline-flex size-8 items-center justify-center rounded-md text-ink3 hover:bg-bg3 hover:text-ink">
          <ChartLine className="size-4" aria-hidden />
        </Button>
      </TableCell>
    </TableRow>
  )
}
