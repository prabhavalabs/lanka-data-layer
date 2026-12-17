// The allocation table's rows: for one year and one kind of expenditure, every head with its estimate, revised
// estimate and actual, joined on the head number, and the printed names of the three books they come from.
import type { BudgetKind, ExpType, Fin } from '@/api/finance'

export type Row = {
  head: string
  headType: string
  /** the name in the newest book that has it for this head: the estimate's book first */
  name: string
  names: Partial<Record<BudgetKind, string>>
  estimate?: number
  revised?: number
  actual?: number
  /** actual / estimate, per cent */
  rate?: number
}
export type Totals = { estimate?: number; revised?: number; actual?: number; rate?: number }
export type Table = { rows: Row[]; total: Totals; blocks: Map<string, Totals> }

export const KINDS: BudgetKind[] = ['estimate', 'revised', 'actual']
export const rateOf = (actual: number | undefined, estimate: number | undefined) => (actual === undefined || estimate === undefined || estimate <= 0 ? undefined : (actual / estimate) * 100)

type Books = Record<BudgetKind, Fin | undefined>
export function buildTable(fins: Books, year: number, type: ExpType, scope?: { sector: string; members: Books }): Table {
  const rows = new Map<string, Row>()
  const total: Totals = {}
  const blocks = new Map<string, Totals>()
  for (const kind of KINDS) {
    // Each edition classifies its own heads. Finance appears in two sectors,
    // with debt principal attributed exclusively to repayment.
    const members = new Set(scope?.members[kind]?.lines.filter((l) => l.dims.budget_sector === scope.sector && l.pts.has(year)).map((l) => l.dims.head))
    for (const line of fins[kind]?.lines ?? []) {
      const pt = line.pts.get(year)
      if (!pt) continue
      const { head, head_type: ht, expenditure_type: et } = line.dims
      // the books print a total only for the whole budget: a head's total is its recurrent, capital and repayment lines added up
      const counts = et === type || (type === 'total' && head !== 'total')
      if (scope) {
        if (head === 'total' || !members.has(head) || !counts) continue
        if ((scope.sector === 'debt_repayment') !== (et === 'debt_amortization')) continue
        total[kind] = (total[kind] ?? 0) + pt.value
      }
      if (head === 'total') {
        if (ht === 'total') {
          if (et === type) total[kind] = pt.value
        } else if (et === type || type === 'total') blocks.set(ht, { ...blocks.get(ht), [kind]: (blocks.get(ht)?.[kind] ?? 0) + pt.value })
        continue
      }
      if (!counts) continue
      const r = rows.get(head) ?? { head, headType: ht, name: '', names: {} }
      r[kind] = (r[kind] ?? 0) + pt.value
      const n = nameOf(pt.label)
      if (n && !r.names[kind]) r.names[kind] = n
      rows.set(head, r)
    }
  }
  for (const r of rows.values()) {
    r.name = r.names.estimate ?? r.names.revised ?? r.names.actual ?? r.head
    r.rate = rateOf(r.actual, r.estimate)
  }
  total.rate = rateOf(total.actual, total.estimate)
  for (const b of blocks.values()) b.rate = rateOf(b.actual, b.estimate)
  return { rows: [...rows.values()], total, blocks }
}

/** Under 85 % of the allocation spent is flagged as under-spending, over 105 % as over-spending. */
export const UNDER = 85
export const OVER = 105
export const bandOf = (rate: number | undefined): 'under' | 'over' | 'ok' | 'none' => (rate === undefined ? 'none' : rate < UNDER ? 'under' : rate > OVER ? 'over' : 'ok')

/** Do the books print the same name for the head? Compared without case, punctuation and spacing. */
export function namesDiffer(names: Row['names']): boolean {
  const norm = (s: string) => s.toLowerCase().replace(/[^a-z0-9]+/g, '')
  const set = new Set(Object.values(names).filter(Boolean).map((n) => norm(n as string)))
  return set.size > 1
}

/** The head number printed before the name ("111 Ministry of Health"): the book's own name, without its number. */
export const nameOf = (label: string | undefined): string | undefined => label?.replace(/^\s*(?:[IVXLC]+\s+)?[0O]*\d+[°., )]*/, '').trim() || undefined
