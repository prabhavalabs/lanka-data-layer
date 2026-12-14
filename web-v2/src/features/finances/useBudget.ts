import { useQueries, useQuery } from '@tanstack/react-query'
import { useMemo } from 'react'
import { useCallback } from 'react'
import { useSearchParams } from 'react-router'
import { budgetHeadQuery, EXP_TYPES, lineOf, yearsOf, type ExpType, type Fin, type Line, type Pt } from '@/api/finance'

/** What the sector and ministry sections share, kept in the address so a view can be linked: `?year=2025&type=capital&head=111&sector=health`. */
export function useBudgetState() {
  const [params, setParams] = useSearchParams()
  const type = (EXP_TYPES as readonly string[]).includes(params.get('type') ?? '') ? (params.get('type') as ExpType) : 'total'
  const rawYear = Number(params.get('year'))
  const head = /^[0-9a-z]{1,12}$/i.test(params.get('head') ?? '') ? (params.get('head') as string) : 'total'
  const sector = /^[a-z_]{1,40}$/.test(params.get('sector') ?? '') ? (params.get('sector') as string) : null
  const set = useCallback(
    (patch: { year?: number | null; type?: ExpType | null; head?: string | null; sector?: string | null }) =>
      setParams(
        (prev) => {
          const next = new URLSearchParams(prev)
          for (const [k, v] of Object.entries(patch)) {
            if (v === null || v === undefined || (k === 'type' && v === 'total') || (k === 'head' && v === 'total')) next.delete(k)
            else next.set(k, String(v))
          }
          return next
        },
        { replace: true, preventScrollReset: true },
      ),
    [setParams],
  )
  return { rawYear: Number.isInteger(rawYear) && rawYear > 0 ? rawYear : null, type, head, sector, set }
}

export type BudgetSeries = { estimate?: Line; revised?: Line; actual?: Line }
export type BudgetOverTime = { fin: { estimate?: Fin; revised?: Fin; actual?: Fin }; lines: BudgetSeries; loading: boolean; error: unknown; years: number[]; retry: () => void }

/** The estimate, revised estimate and actual of one head (or of all heads) of one expenditure type, every year they exist. */
export function useBudgetOverTime(head: string, type: ExpType): BudgetOverTime {
  const rs = useQueries({ queries: (['estimate', 'revised', 'actual'] as const).map((k) => budgetHeadQuery(k, head, type)) })
  const fin = { estimate: rs[0].data, revised: rs[1].data, actual: rs[2].data }
  // a head can change its type from book to book, and the books print a head's recurrent, capital and repayment lines
  // separately: the lines this type counts are added up, year by year
  const join = (f: Fin | undefined): Line | undefined => {
    const mine = f?.lines.filter((l) => head === 'total' || type === 'total' || l.dims.expenditure_type === type) ?? []
    if (!f || !mine.length) return undefined
    const pts = new Map<number, Pt>()
    for (const l of mine) for (const [y, p] of l.pts) pts.set(y, { ...(pts.get(y) ?? p), value: (pts.get(y)?.value ?? 0) + p.value })
    return { dims: mine[0].dims, pts }
  }
  const lines: BudgetSeries = { estimate: join(fin.estimate), revised: join(fin.revised), actual: join(fin.actual) }
  const failed = rs.find((r) => r.isError)
  return {
    fin,
    lines,
    loading: rs.some((r) => r.isPending) && !failed,
    error: failed?.error ?? null,
    years: yearsOf([lines.estimate, lines.revised, lines.actual]),
    retry: () => rs.forEach((r) => r.isError && r.refetch()),
  }
}

export { lineOf }

/** The years the estimates cover, and the newest with an actual: read from the totals, so a new book needs no code. */
export function useBudgetYears() {
  const est = useQuery(budgetHeadQuery('estimate', 'total', 'total'))
  const act = useQuery(budgetHeadQuery('actual', 'total', 'total'))
  const years = useMemo(() => [...new Set((est.data?.lines ?? []).flatMap((l) => [...l.pts.keys()]))].sort((a, b) => a - b), [est.data])
  const latestActual = useMemo(() => Math.max(0, ...(act.data?.lines ?? []).flatMap((l) => [...l.pts.keys()])), [act.data])
  return { years, latestActual, loading: est.isPending || act.isPending, error: est.error ?? act.error, retry: () => (est.isError && est.refetch(), act.isError && act.refetch()) }
}


/** The year the page is looking at: the address's, if the books hold it, else the newest year with an actual. */
export function useBudgetYear() {
  const { rawYear, type, head, sector, set } = useBudgetState()
  const by = useBudgetYears()
  const year = rawYear && by.years.includes(rawYear) ? rawYear : by.latestActual || by.years[by.years.length - 1] || 0
  return { type, head, sector, set, year, by }
}
