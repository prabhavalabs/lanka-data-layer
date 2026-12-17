import { ScrollArea } from '@/components/ui/scroll-area'
import { Table, TableHeader, TableBody, TableRow, TableHead, TableCell, TableCaption } from '@/components/ui/table'
import { Button } from '@/components/ui/button'
import { useQueries } from '@tanstack/react-query'
import { ChevronDown, TriangleAlert } from 'lucide-react'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { budgetHeadQuery, budgetYearQuery, creditOf, isFinal, sectorHeadsQuery, sectorTotalsQuery, type ExpType } from '@/api/finance'
import { Swatch } from '@/components/charts/chartKit'
import { fmtPct } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { cn } from '@/lib/utils'
import { BudgetControls } from './BudgetControls'
import { fmtFull, fmtRs } from './money'
import { BudgetSummary, ComparisonBars, Legend, Reconciliation, useComparison } from './BudgetComparison'
import { ChartData, ChartSkeleton, ErrorBox, Note, Section } from './parts'
import { bandOf, buildTable, KINDS } from './rows'
import { SectorMultiples } from './SectorMultiples'
import { GROUPS, SECTORS, sectorTable, sectorValue, type Sector, type SectorRow } from './sectorModel'
import { useBudgetYear } from './useBudget'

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
  const [full, setFull] = useState(false)
  const official = useQueries({ queries: KINDS.map(k => ({ ...budgetHeadQuery(k, 'total', type), enabled: full })) })
  const printed = Object.fromEntries(KINDS.map((k, i) => [k, official[i].data?.lines[0]?.pts.get(year)?.value]))
  const view = useComparison(table.rows, by.lines, year, full)
  const draft = !!est && est.lines.some((l) => l.pts.get(year) && !isFinal(l.pts.get(year)))
  const broken = table.rows.filter((r) => r.broken)

  const groups = GROUPS.map((g, k) => ({
    id: g.id,
    color: col[k],
    share: table.rows.filter((r) => (g.sectors as readonly Sector[]).includes(r.sector)).reduce((s, r) => s + (r.share ?? 0), 0),
  })).filter((g) => g.share > 0)

  const years = useMemo(() => [...new Set([est, act].flatMap((f) => (f?.lines ?? []).flatMap((l) => [...l.pts.keys()])))].sort((a, b) => a - b), [est, act])

  return (
    <Section
      id="sectors"
      title={t('sector.title')}
      lead={t('sector.lead')}
      controls={<BudgetControls full={full} setFull={setFull} />}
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
              <Legend view={view} />
            </div>
            <ol aria-label={t('sector.col.sector')}>
              {table.rows.map((r) => (
                <li key={r.sector} className="border-b border-line last:border-b-0">
                  <SectorLine r={r} view={view} open={open === r.sector} onToggle={() => setOpen((s) => (s === r.sector ? null : r.sector))} />
                  {open === r.sector && <SectorHeads full={full} sector={r.sector} year={year} type={type} onShowHeads={onShowHeads} />}
                </li>
              ))}
            </ol>
          </div>
          <div>
            <h3 className="mb-2 text-sm font-medium">{t('sector.all')}</h3>
            <BudgetSummary view={view} total={table.total} />
          </div>
          <Reconciliation view={view} rows={table.rows} printed={printed} />

          {!by.lines.actual?.pts.has(year) && <Note>{t('ministry.noActualNote', { year, book: year + 2 })}</Note>}
          {broken.length > 0 && (
            <Note tone="warn">
              {t('sector.broken', { year, sectors: broken.map((r) => t(`sector.name.${r.sector}`)).join(' · ') })}
            </Note>
          )}

          <SectorMultiples full={full} fins={fins} type={type} years={years} />

          <ChartData
            caption={t('sector.dataCaption')}
            columns={[t('chart.year'), ...SECTORS.map((s) => t(`sector.name.${s}`))]}
            rows={years.map((y) => [y, ...SECTORS.map((s) => view.money(sectorValue(est, s, type, y)))])}
          />
        </div>
      )}
      <Note>{t('sector.note')}</Note>
      {year === 2026 && <Note>{t('sector.citizens')}</Note>}
    </Section>
  )
}

function SectorLine({ r, view, open, onToggle }: { r: SectorRow; view: ReturnType<typeof useComparison>; open: boolean; onToggle: () => void }) {
  const { t } = useTranslation('finances')
  const band = bandOf(r.rate)
  const name = t(`sector.name.${r.sector}`)
  const rate = r.rate === undefined ? '–' : fmtPct(r.rate, 0)
  return (
    <Button variant="inline" type="button" aria-expanded={open} onClick={onToggle} className={cn('block w-full px-4 py-2.5 text-left hover:bg-bg3/60 sm:px-5', open && 'bg-bg3/60')}>
      <span className="grid items-center gap-x-6 md:grid-cols-[minmax(0,2fr)_minmax(0,3fr)]">
        <span className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
          <span className="inline-flex items-baseline gap-1.5 text-[13.5px] font-medium leading-snug text-ink">
            <ChevronDown className={cn('size-3.5 shrink-0 translate-y-0.5 text-ink3 transition-transform motion-reduce:transition-none', !open && '-rotate-90')} aria-hidden />
            {name}
          </span>
          {r.share !== undefined && <span className="t-num text-[12px] text-ink2">{t('sector.col.share')} {fmtPct(r.share, 1)}</span>}
          {r.rate !== undefined && (
            <span className={cn('t-num text-[12px] font-medium text-ink2', band === 'under' && 'text-warn', band === 'over' && 'text-bad')}>
              {t('ministry.col.rate')} {rate}
            </span>
          )}
        </span>
        <ComparisonBars row={r} view={view} />
      </span>
    </Button>
  )
}

function SectorHeads({ full, sector, year, type, onShowHeads }: { full: boolean; sector: Sector; year: number; type: ExpType; onShowHeads: (sector: string) => void }) {
  const { t } = useTranslation('finances')
  const members = useQueries({ queries: KINDS.map((k) => sectorHeadsQuery(k, sector, year)) })
  const source = useQueries({ queries: KINDS.map((k) => budgetYearQuery(k, year)) })
  const all = [...members, ...source]
  const failed = all.find((r) => r.isError)
  if (failed) return <div className="px-4 pb-4 sm:px-5"><ErrorBox error={failed.error} retry={() => all.forEach((r) => r.isError && r.refetch())} /></div>
  if (all.some((r) => r.isPending)) return <div className="px-4 pb-4 sm:px-5"><ChartSkeleton h="h-32" /></div>

  const [est, rev, act] = source.map((r) => r.data)
  const [plan, revision, outturn] = members.map((r) => r.data)
  const { rows } = buildTable({ estimate: est, revised: rev, actual: act }, year, type, {
    sector, members: { estimate: plan, revised: revision, actual: outturn },
  })
  const stages = KINDS.filter(k => rows.some(r => r[k] !== undefined))
  const list = rows.sort((a, b) => (b.estimate ?? b.revised ?? b.actual ?? 0) - (a.estimate ?? a.revised ?? a.actual ?? 0))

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
                  {stages.map(k => <TableHead key={k} scope="col" className="py-1 pr-3 text-right font-medium">{t(`ministry.col.${k}`)}</TableHead>)}
                </TableRow>
              </TableHeader>
              <TableBody>
                {list.map((h) => (
                  <TableRow key={h.head} className="border-t border-line align-top">
                    <TableCell className="py-1.5 pr-3 leading-snug text-ink">
                      <span className="t-num mr-1.5 font-mono text-[11px] text-ink3">{h.head}</span>
                      {h.name}
                      {h.names.actual && h.names.actual !== h.name && (
                        <span className="mt-0.5 block text-ink3">
                          {t('ministry.book', { year: year + 2 })}: {h.names.actual}
                        </span>
                      )}
                    </TableCell>
                    {stages.map(k => <TableCell key={k} className="t-num py-1.5 pr-3 text-right whitespace-nowrap text-ink">{h[k] === undefined ? '–' : (full ? fmtFull(h[k]) : fmtRs(h[k]))}</TableCell>)}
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
