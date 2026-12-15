// Public finances: the fiscal tables of the Central Bank (`cbsl-fiscal-operations`, Rs million, national, by year) and
// the Budget Estimates by expenditure head (`budget-estimates-heads`, Rs '000). Both are read from
//
//   GET /v2/indicators/{id}/series?geo=LK[&from&to][&dims][&include=printed_label]
//
// With no `dims` the series of every combination of the indicator comes back in one answer. `dims` may also name only
// some pairs (`head=111;expenditure_type=total`): every combination holding them. `include=printed_label` adds, to each
// point, the row label the source book printed ("111 Ministry of Health"). There are no mock fallbacks: a chart of
// invented public finances would be worse than none.
import { queryOptions } from '@tanstack/react-query'
import { getEnvelope, type Meta } from '@/api/http'

const HOUR = 60 * 60 * 1000

type RawPoint = { period: string; value: number | null; status: string; basis: string; obs_id: number; printed_label?: string }
type RawLine = { geo: string; dims: string; points: RawPoint[] }
type RawSeries = { indicator: { id: string; unit: string; unit_mult: number; dataset_id: string }; series: RawLine[] }

/** One year of one series. `value` is in Rs million for money, in per cent for shares. */
export type Pt = { value: number; status: string; obsId: number; label?: string }
export type Line = { dims: Record<string, string>; pts: Map<number, Pt> }
export type Fin = { indicator: string; dataset: string; lines: Line[]; meta: Meta | undefined }

const parseDims = (s: string): Record<string, string> =>
  Object.fromEntries(
    s
      .split(';')
      .filter(Boolean)
      .map((p) => [p.slice(0, p.indexOf('=')), p.slice(p.indexOf('=') + 1)]),
  )

/** The money of an indicator in Rs million, whatever its stored unit (`unit_mult` is the power of ten of its unit). */
function toLines(payload: RawSeries): Line[] {
  const scale = payload.indicator.unit === 'LKR' ? 10 ** payload.indicator.unit_mult / 1e6 : 1
  return payload.series.map((s) => ({
    dims: parseDims(s.dims),
    pts: new Map(
      s.points
        .filter((p) => p.value !== null && /^\d{4}$/.test(p.period))
        .map((p) => [Number(p.period), { value: (p.value as number) * scale, status: p.status, obsId: p.obs_id, label: p.printed_label }] as const),
    ),
  }))
}

type Params = { from?: number; to?: number; dims?: string; labels?: boolean }

export async function readFin(indicator: string, p: Params = {}): Promise<Fin> {
  const { payload, meta } = await getEnvelope<RawSeries>(`/v2/indicators/${indicator}/series`, {
    geo: 'LK',
    from: p.from,
    to: p.to,
    dims: p.dims,
    include: p.labels ? 'printed_label' : undefined,
  })
  return { indicator, dataset: payload.indicator.dataset_id, lines: toLines(payload), meta }
}

export const finQuery = (indicator: string, p: Params = {}, enabled = true) =>
  queryOptions({
    queryKey: ['finance', indicator, p.from ?? null, p.to ?? null, p.dims ?? null, p.labels ?? false],
    queryFn: () => readFin(indicator, p),
    staleTime: HOUR,
    retry: 1,
    enabled,
  })

/** The line whose dimensions include every pair of `match` (and so, for a full combination, exactly that one). */
export const lineOf = (fin: Fin | undefined, match: Record<string, string>): Line | undefined =>
  fin?.lines.find((l) => Object.entries(match).every(([k, v]) => l.dims[k] === v))

/** Every year any of the lines has a value, ascending. */
export function yearsOf(lines: (Line | undefined)[]): number[] {
  const out = new Set<number>()
  for (const l of lines) for (const y of l?.pts.keys() ?? []) out.add(y)
  return [...out].sort((a, b) => a - b)
}

/** A year's value that is final: the source marks the newest figures `provisional` (or `draft`) until they are confirmed. */
export const isFinal = (p: Pt | undefined) => !!p && p.status === 'normal'

/** The `Fin` meta reduced to what a credit line needs. */
export type Credit = { publisher: string; title: string; url: string; licence: string | null; attribution: string | null; version: string | null; dataset: string }
export function creditOf(fin: Fin | undefined): Credit | null {
  const s = fin?.meta?.source?.[0]
  if (!s || !fin) return null
  return {
    publisher: s.publisher,
    title: s.title,
    url: s.url,
    licence: s.licence ?? null,
    attribution: s.attribution ?? null,
    version: fin.meta?.data_version ?? null,
    dataset: fin.dataset,
  }
}

/* ---------------- the Budget Estimates by head ---------------- */
export const BUDGET = ['budget.estimate', 'budget.revised_estimate', 'budget.actual'] as const
export type BudgetKind = 'estimate' | 'revised' | 'actual'
export const BUDGET_INDICATOR: Record<BudgetKind, (typeof BUDGET)[number]> = { estimate: 'budget.estimate', revised: 'budget.revised_estimate', actual: 'budget.actual' }
export type ExpType = 'total' | 'recurrent' | 'capital' | 'debt_amortization'
export const EXP_TYPES: readonly ExpType[] = ['total', 'recurrent', 'capital', 'debt_amortization']

/** One indicator for all heads in one year: the allocation table's rows come from three of these. */
export const budgetYearQuery = (kind: BudgetKind, year: number, enabled = true) => finQuery(BUDGET_INDICATOR[kind], { from: year, to: year, labels: true }, enabled)

/**
 * One head (or `total`, the whole budget) across the years, for the over-time chart. The books print a total only for the
 * whole budget, so a head is read with all its types (`head=111` holds every combination of that head) and the page adds
 * them up for "All".
 */
export const budgetHeadQuery = (kind: BudgetKind, head: string, type: ExpType) =>
  finQuery(BUDGET_INDICATOR[kind], { dims: head === 'total' ? `head=total;head_type=total;expenditure_type=${type}` : `head=${head}`, labels: true })

/* ---------------- the same money by sector (derived from the heads) ---------------- */
export const SECTOR_INDICATOR: Record<BudgetKind, string> = { estimate: 'budget.sector_estimate', revised: 'budget.sector_revised_estimate', actual: 'budget.sector_actual' }

/** Every sector's total of every kind of expenditure, every year: the sector rows of one stage in one answer. */
export const sectorTotalsQuery = (kind: BudgetKind) => finQuery(SECTOR_INDICATOR[kind], { dims: 'head=total' })

/** The heads one sector holds in one year (`head` other than `total`), with their total expenditure. */
export const sectorHeadsQuery = (kind: BudgetKind, sector: string, year: number, enabled = true) => finQuery(SECTOR_INDICATOR[kind], { from: year, to: year, dims: `budget_sector=${sector}` }, enabled)

/** Discover live series on demand, including fiscal measures without a dedicated chart. */
export const financeIndicators = queryOptions({
  queryKey: ['finance', 'published-series'],
  queryFn: async ({ signal }) => {
    const datasets = ['budget-estimates-heads', 'derived-budget-sector-totals', 'cbsl-fiscal-operations']
    const cards = await Promise.all(datasets.map(id => getEnvelope<{ indicator_ids: string[] }>(`/v2/datasets/${id}`, {}, { signal })))
    return cards.flatMap(card => card.payload.indicator_ids)
  },
  staleTime: HOUR,
  retry: 1,
})
