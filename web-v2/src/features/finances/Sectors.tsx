import { ScrollArea } from '@/components/ui/scroll-area'
import { Table, TableHeader, TableBody, TableRow, TableHead, TableCell, TableCaption } from '@/components/ui/table'
import { Button } from '@/components/ui/button'
import { useQueries } from '@tanstack/react-query'
import { ChevronDown, TriangleAlert } from 'lucide-react'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { budgetYearQuery, creditOf, isFinal, lineOf, sectorHeadsQuery, sectorTotalsQuery, type BudgetKind, type ExpType, type Fin } from '@/api/finance'
import { Swatch } from '@/components/charts/chartKit'
import { fmtPct } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { cn } from '@/lib/utils'
import { BudgetControls } from './BudgetControls'
import { fmtRs } from './money'
import { ChartData, ChartSkeleton, ErrorBox, Note, Section } from './parts'
import { bandOf, buildTable } from './rows'
import { SectorMultiples } from './SectorMultiples'
import { GROUPS, SECTORS, sectorTable, sectorValue, type Sector, type SectorRow } from './sectorModel'
import { useBudgetYear } from './useBudget'

const KINDS: BudgetKind[] = ['estimate', 'revised', 'actual']
/** The 2026 sector figures the Ministry of Finance quotes from its Citizens' Budget (Final Budget Position Report 2025), Rs million. */
const CITIZENS_2026 = { health: 657_000, education: 708_000, transport: 477_000, agriculture: 284_000 } as const

const money = (v: number | undefined) => (v === undefined ? '–' : fmtRs(v))

/** 5. How much goes to each sector, and how much of it is spent. The sectors are the budget heads added up. */
export function Sectors({ onShowHeads }: { onShowHeads: (sector: string) => void }) {
  const { t } = useTranslation('finances')
  const [theme] = useTheme()
  const { type, year, by } = useBudgetYear()
  const reads = useQueries({ queries: KINDS.map((k) => sectorTotalsQuery(k)) })
  const [est, rev, act] = reads.map((r) => r.data)
  const fins = useMemo(() => ({ estimate: est, revised: rev, actual: act }), [est, rev, act])
  const table = useMemo(() => sectorTable(fins, year, type), [fins, year, type])
  const [open, setOpen] = useState<Sector | null>(null)
  const col = categorical(theme)
  const failed = reads.find((r) => r.isError)
  const loading = by.loading || reads.some((r) => r.isPending)
  const scale = Math.max(1, ...table.rows.flatMap((r) => [r.estimate ?? 0, r.actual ?? 0]))
  const draft = !!est && est.lines.some((l) => l.pts.get(year) && !isFinal(l.pts.get(year)))
  const broken = table.rows.filter((r) => r.broken)

  const groups = GROUPS.map((g, k) => ({
    id: g.id,
    color: col[k],
    share: table.rows.filter((r) => (g.sectors as readonly Sector[]).includes(r.sector)).reduce((s, r) => s + (r.share ?? 0), 0),
  })).filter((g) => g.share > 0)

  const years = useMemo(() => [...new Set([est, act].flatMap((f) => (f?.lines ?? []).flatMap((l) => [...l.pts.keys()])))].sort((a, b) => a - b), [est, act])
  const citizens = (Object.keys(CITIZENS_2026) as (keyof typeof CITIZENS_2026)[]).map((s) => ({ sector: s, theirs: CITIZENS_2026[s], ours: sectorValue(est, s, 'total', 2026) }))

  return (
    <Section
      id="sectors"
      title={t('sector.title')}
      lead={t('sector.lead')}
      controls={<BudgetControls draft={draft} />}
      credits={est ? [creditOf(est)] : undefined}
    >
      {by.error || failed ? (
        <ErrorBox error={by.error ?? failed?.error} retry={() => (by.retry(), reads.forEach((r) => r.isError && r.refetch()))} />
      ) : loading || !year ? (
        <ChartSkeleton h="h-[40rem]" />
      ) : !table.rows.length ? (
        <p className="surface p-8 text-center text-[14px] text-ink2">{t('sector.empty', { year, type: t(`ministry.types.${type}`) })}</p>
      ) : (
        <div className="flex flex-col gap-4">
          {draft && (
            <p className="flex items-start gap-2 rounded-lg border border-warn/35 bg-warn-soft px-3.5 py-2.5 text-[13px] text-ink">
              <TriangleAlert className="mt-0.5 size-4 shrink-0 text-warn" aria-hidden />
              {t('ministry.draftNote', { year })}
            </p>
          )}

          {groups.length > 0 && (
            <div className="surface p-4 sm:p-5">
              <h3 className="text-[15px] font-semibold text-ink">{t('sector.shareTitle', { year })}</h3>
              <div className="mt-3 flex h-6 w-full gap-px overflow-hidden rounded-[4px] bg-bg3" role="img" aria-label={groups.map((g) => `${t(`sector.group.${g.id}`)} ${fmtPct(g.share, 1)}`).join(', ')}>
                {groups.map((g) => (
                  <div key={g.id} style={{ width: `${g.share}%`, background: g.color }} title={`${t(`sector.group.${g.id}`)} · ${fmtPct(g.share, 1)}`} />
                ))}
              </div>
              <ul className="mt-3 flex flex-wrap items-center gap-x-5 gap-y-1.5 text-[12.5px] text-ink2">
                {groups.map((g) => (
                  <li key={g.id} className="inline-flex items-center gap-1.5">
                    <Swatch color={g.color} />
                    {t(`sector.group.${g.id}`)} <span className="t-num font-medium text-ink">{fmtPct(g.share, 1)}</span>
                  </li>
                ))}
              </ul>
            </div>
          )}

          <div className="surface overflow-hidden">
            <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 border-b border-line px-4 py-3 sm:px-5">
              <h3 className="text-[15px] font-semibold text-ink">{t('sector.rankTitle', { year })}</h3>
              <ul className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[12px] text-ink2">
                <li className="inline-flex items-center gap-1.5">
                  <span className="inline-block size-2.5 rounded-[2px]" style={{ background: `${col[3]}55`, outline: `1px solid ${col[3]}` }} />
                  {t('ministry.legendAllocated')}
                </li>
                <li className="inline-flex items-center gap-1.5">
                  <Swatch color={col[3]} />
                  {t('ministry.legendSpent')}
                </li>
              </ul>
            </div>
            <div className="hidden grid-cols-[minmax(0,1fr)_5rem_9rem_9rem_7rem] gap-x-3 border-b border-line px-5 py-2 text-[12px] text-ink2 md:grid" aria-hidden>
              <span>{t('sector.col.sector')}</span>
              <span className="text-right">{t('sector.col.share')}</span>
              <span className="text-right">{t('ministry.col.estimate')}</span>
              <span className="text-right">{t('ministry.col.actual')}</span>
              <span className="text-right">{t('ministry.col.rate')}</span>
            </div>
            <ol>
              {table.rows.map((r) => (
                <li key={r.sector} className="border-b border-line last:border-b-0">
                  <SectorLine r={r} scale={scale} color={col[3]} open={open === r.sector} onToggle={() => setOpen((s) => (s === r.sector ? null : r.sector))} />
                  {open === r.sector && <SectorHeads sector={r.sector} year={year} type={type} onShowHeads={onShowHeads} />}
                </li>
              ))}
            </ol>
            <dl className="flex flex-wrap items-baseline gap-x-6 gap-y-1 border-t border-line2 bg-bg3/40 px-4 py-3 text-[13px] sm:px-5">
              <dt className="mr-auto font-semibold text-ink">{t('sector.all')}</dt>
              <dd className="t-num text-ink2">
                {t('ministry.col.estimate')}: <span className="font-medium text-ink">{money(table.total.estimate)}</span>
              </dd>
              <dd className="t-num text-ink2">
                {t('ministry.col.actual')}: <span className="font-medium text-ink">{money(table.total.actual)}</span>
              </dd>
              <dd className="t-num text-ink2">
                {t('ministry.col.rate')}: <span className="font-medium text-ink">{table.total.rate === undefined ? '–' : fmtPct(table.total.rate, 1)}</span>
              </dd>
            </dl>
          </div>

          {table.total.actual === undefined && <Note>{t('ministry.noActualNote', { year, book: year + 2 })}</Note>}
          {broken.length > 0 && (
            <Note tone="warn">
              {t('sector.broken', { year, sectors: broken.map((r) => t(`sector.name.${r.sector}`)).join(' · ') })}
            </Note>
          )}

          <SectorMultiples fins={fins} type={type} years={years} />

          <ChartData
            caption={t('sector.dataCaption')}
            columns={[t('chart.year'), ...SECTORS.map((s) => t(`sector.name.${s}`))]}
            rows={years.map((y) => [y, ...SECTORS.map((s) => money(sectorValue(est, s, type, y)))])}
          />
        </div>
      )}
      <Note>{t('sector.note')}</Note>
      {citizens.every((c) => c.ours !== undefined) && (
        <Note>
          {t('sector.citizens', {
            figures: citizens.map((c) => t('sector.citizensItem', { sector: t(`sector.name.${c.sector}`), theirs: fmtRs(c.theirs), ours: fmtRs(c.ours as number) })).join('; '),
          })}
        </Note>
      )}
    </Section>
  )
}

function SectorLine({ r, scale, color, open, onToggle }: { r: SectorRow; scale: number; color: string; open: boolean; onToggle: () => void }) {
  const { t } = useTranslation('finances')
  const band = bandOf(r.rate)
  const name = t(`sector.name.${r.sector}`)
  const rate = r.rate === undefined ? '–' : fmtPct(r.rate, 0)
  return (
    <Button variant="inline" type="button" aria-expanded={open} onClick={onToggle} className={cn('block w-full px-4 py-2.5 text-left hover:bg-bg3/60 sm:px-5', open && 'bg-bg3/60')}>
      <span className="grid grid-cols-[minmax(0,1fr)_auto] items-baseline gap-x-3 gap-y-0.5 md:grid-cols-[minmax(0,1fr)_5rem_9rem_9rem_7rem]">
        <span className="flex items-baseline gap-1.5 text-[13.5px] font-medium leading-snug text-ink">
          <ChevronDown className={cn('size-3.5 shrink-0 translate-y-0.5 text-ink3 transition-transform motion-reduce:transition-none', !open && '-rotate-90')} aria-hidden />
          {name}
        </span>
        <span className="t-num text-right text-[12.5px] text-ink2">{r.share === undefined ? '–' : fmtPct(r.share, 1)}</span>
        {/* on a phone the two amounts share a line under the name; from md they are columns of the row */}
        <span className="col-span-2 flex flex-wrap gap-x-4 md:contents">
          <span className="t-num min-w-0 text-[12.5px] text-ink md:text-right md:whitespace-nowrap">
            <span className="text-ink3 md:sr-only">{t('ministry.legendAllocated')} </span>
            {money(r.estimate)}
          </span>
          <span className="t-num min-w-0 text-[12.5px] text-ink md:text-right md:whitespace-nowrap">
            <span className="text-ink3 md:sr-only">{t('ministry.legendSpent')} </span>
            {money(r.actual)}
            {r.rate !== undefined && <span className={cn('ml-1.5 font-medium md:hidden', band === 'under' && 'text-warn', band === 'over' && 'text-bad')}>{rate}</span>}
          </span>
        </span>
        <span className={cn('t-num hidden text-right text-[12.5px] font-medium md:block', band === 'under' && 'text-warn', band === 'over' && 'text-bad')}>
          {rate}
          {(band === 'under' || band === 'over') && <span className="sr-only"> {t(`ministry.band.${band}`)}</span>}
        </span>
      </span>
      <span className="relative mt-1.5 block h-2.5 overflow-hidden rounded-[3px] bg-bg3" aria-hidden>
        {r.estimate !== undefined && <span className="absolute inset-y-0 left-0 rounded-[3px]" style={{ width: `${Math.max(0.3, (r.estimate / scale) * 100)}%`, background: `${color}55`, outline: `1px solid ${color}`, outlineOffset: -1 }} />}
        {r.actual !== undefined && <span className="absolute inset-y-[2px] left-0 rounded-[2px]" style={{ width: `${Math.max(0.3, (r.actual / scale) * 100)}%`, background: color }} />}
      </span>
    </Button>
  )
}

type HeadRow = { head: string; name: string; actualName?: string; estimate?: number; actual?: number }

/**
 * The heads a sector holds in a year, by the names the books print. The estimate's heads are classified by the year's own
 * book and the actual's by the book two years on, so a head can appear on one side only.
 */
function SectorHeads({ sector, year, type, onShowHeads }: { sector: Sector; year: number; type: ExpType; onShowHeads: (sector: string) => void }) {
  const { t } = useTranslation('finances')
  const members = useQueries({ queries: (['estimate', 'actual'] as const).map((k) => sectorHeadsQuery(k, sector, year)) })
  const source = useQueries({ queries: KINDS.map((k) => budgetYearQuery(k, year)) })
  const all = [...members, ...source]
  const failed = all.find((r) => r.isError)
  if (failed) return <div className="px-4 pb-4 sm:px-5"><ErrorBox error={failed.error} retry={() => all.forEach((r) => r.isError && r.refetch())} /></div>
  if (all.some((r) => r.isPending)) return <div className="px-4 pb-4 sm:px-5"><ChartSkeleton h="h-32" /></div>

  const [est, rev, act] = source.map((r) => r.data)
  const books = buildTable({ estimate: est, revised: rev, actual: act }, year, type).rows
  const named = new Map(books.map((r) => [r.head, r]))
  const headsOf = (fin: Fin | undefined) => (fin?.lines ?? []).filter((l) => l.dims.head !== 'total' && l.dims.budget_sector === sector)
  const rows = new Map<string, HeadRow>()
  ;(['estimate', 'actual'] as const).forEach((kind, k) => {
    for (const line of headsOf(members[k].data)) {
      const head = line.dims.head
      const book = named.get(head)
      // all kinds of spending: the sector's own figure for the head; one kind: the book's figure for that line
      const value = type === 'total' ? lineOf({ ...members[k].data!, lines: [line] }, {})?.pts.get(year)?.value : book?.[kind]
      if (value === undefined || value === 0) continue
      const row = rows.get(head) ?? { head, name: book?.names[kind] ?? book?.name ?? head }
      row[kind] = value
      if (kind === 'actual' && book?.names.actual && book.names.actual !== row.name) row.actualName = book.names.actual
      rows.set(head, row)
    }
  })
  const list = [...rows.values()].sort((a, b) => (b.estimate ?? b.actual ?? 0) - (a.estimate ?? a.actual ?? 0))

  return (
    <div className="border-t border-line bg-bg2/40 px-4 py-3 sm:px-5">
      {list.length === 0 ? (
        <p className="text-[13px] text-ink2">{t('sector.noHeads')}</p>
      ) : (
        <>
          <ScrollArea axis="horizontal">
            <Table className="w-full border-collapse text-[12.5px]">
              <TableCaption className="sr-only">{t('sector.headsCaption', { sector: t(`sector.name.${sector}`), year })}</TableCaption>
              <TableHeader>
                <TableRow className="text-left text-ink2">
                  <TableHead scope="col" className="py-1 pr-3 font-medium">
                    {t('ministry.col.name')}
                  </TableHead>
                  <TableHead scope="col" className="py-1 pr-3 text-right font-medium">
                    {t('ministry.legendAllocated')}
                  </TableHead>
                  <TableHead scope="col" className="py-1 text-right font-medium">
                    {t('ministry.legendSpent')}
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {list.map((h) => (
                  <TableRow key={h.head} className="border-t border-line align-top">
                    <TableCell className="py-1.5 pr-3 leading-snug text-ink">
                      <span className="t-num mr-1.5 font-mono text-[11px] text-ink3">{h.head}</span>
                      {h.name}
                      {h.actualName && (
                        <span className="mt-0.5 block text-ink3">
                          {t('ministry.book', { year: year + 2 })}: {h.actualName}
                        </span>
                      )}
                    </TableCell>
                    <TableCell className="t-num py-1.5 pr-3 text-right whitespace-nowrap text-ink">{money(h.estimate)}</TableCell>
                    <TableCell className="t-num py-1.5 text-right whitespace-nowrap text-ink">{money(h.actual)}</TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </ScrollArea>
          <Button variant="inline" type="button" onClick={() => onShowHeads(sector)} className="pressable mt-2.5 inline-flex h-8 items-center rounded-md border border-line2 px-3 text-[12.5px] text-ink hover:bg-bg3">
            {t('sector.showInTable')}
          </Button>
        </>
      )}
    </div>
  )
}
