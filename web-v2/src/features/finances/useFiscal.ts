import { useQueries } from '@tanstack/react-query'
import { finQuery, lineOf, yearsOf, type Fin, type Line } from '@/api/finance'

const IDS = ['fisc.revenue', 'fisc.expenditure', 'fisc.balance', 'fisc.revenue_grants_gdp', 'fisc.expenditure_gdp', 'fisc.overall_balance_gdp', 'fisc.cg_debt', 'fisc.cg_debt_gdp'] as const

export type Fiscal = {
  fin: Record<(typeof IDS)[number], Fin>
  /** the series the page draws, by name */
  revenue: Line // revenue and grants
  expenditure: Line // total
  balance: Line // overall balance
  revenueGdp: Line
  expenditureGdp: Line
  balanceGdp: Line
  debt: Line
  debtGdp: Line
  years: number[]
  /** the newest year with a spending figure: the one the headline reads */
  latest: number
}

/** The CBSL fiscal tables the first three sections draw from: eight requests, each answering every year of its indicator. */
export function useFiscal(): { data: Fiscal | undefined; loading: boolean; error: unknown; retry: () => void } {
  const results = useQueries({ queries: IDS.map((id) => finQuery(id)) })
  const loading = results.some((r) => r.isPending)
  const failed = results.find((r) => r.isError)
  const fins = results.map((r) => r.data)
  if (loading || failed || fins.some((f) => !f)) return { data: undefined, loading: loading && !failed, error: failed?.error ?? null, retry: () => results.forEach((r) => r.isError && r.refetch()) }
  const fin = Object.fromEntries(IDS.map((id, k) => [id, fins[k] as Fin])) as Fiscal['fin']
  const one = (id: (typeof IDS)[number], match: Record<string, string> = {}) => lineOf(fin[id], match) ?? { dims: {}, pts: new Map() }
  const revenue = one('fisc.revenue', { revenue_type: 'total' })
  const expenditure = one('fisc.expenditure', { expenditure_type: 'total' })
  const years = yearsOf([revenue, expenditure])
  return {
    loading: false,
    error: null,
    retry: () => {},
    data: {
      fin,
      revenue,
      expenditure,
      balance: one('fisc.balance', { fiscal_balance: 'overall' }),
      revenueGdp: one('fisc.revenue_grants_gdp'),
      expenditureGdp: one('fisc.expenditure_gdp'),
      balanceGdp: one('fisc.overall_balance_gdp'),
      debt: one('fisc.cg_debt', { debt_type: 'total' }),
      debtGdp: one('fisc.cg_debt_gdp', { debt_type: 'total' }),
      years,
      latest: years[years.length - 1] ?? 0,
    },
  }
}
