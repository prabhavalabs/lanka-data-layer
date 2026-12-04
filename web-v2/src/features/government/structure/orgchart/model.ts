// Plain helpers for the org chart: grouping institutions by kind, capping the focus panel, and placing nodes in the grid.
import { i18n } from '@/i18n'
import { fmtInt } from '@/lib/format'
import { KINDS, shortOf, type EntityKind, type StructureInstitution, type StructurePortfolio } from '@/api/civic'

export const nameOf = (p: Pick<StructurePortfolio, 'title' | 'short_title'>) => shortOf(p)
/** the focus panel and the phone list show at most this many names, then "+N more" */
export const MAX_NAMES = 24

export type KindGroup = { kind: EntityKind; total: number; items: StructureInstitution[] }

/** Institutions grouped by kind in the contract's order; kinds with none are left out. */
export function groupByKind(items: StructureInstitution[]): KindGroup[] {
  return KINDS.map((kind) => {
    const of = items.filter((i) => i.kind === kind)
    return { kind, total: of.length, items: of }
  }).filter((g) => g.total > 0)
}

/** Keep the first `cap` names across the groups; `more` is how many were cut. */
export function capGroups(groups: KindGroup[], cap = MAX_NAMES): { groups: KindGroup[]; more: number } {
  let left = cap
  const out: KindGroup[] = []
  for (const g of groups) {
    if (left <= 0) break
    out.push({ ...g, items: g.items.slice(0, left) })
    left -= g.items.length
  }
  return { groups: out, more: Math.max(0, groups.reduce((n, g) => n + g.total, 0) - cap) }
}

export const countLabel = (n: number) => i18n.t('govdetail:count.institutions', { count: n, n: fmtInt(n) })

/**
 * The 1-based grid column of item `i` in a row of `k` ministries, for a grid of `cols` nodes (an even number) with the trunk in the gutter
 * track between the two halves. A short last row is split left and right of the gutter, so the trunk never crosses a node.
 */
export function placeInRow(i: number, k: number, cols: number): number {
  const half = cols / 2
  const left = Math.ceil(k / 2)
  return i < left ? half - left + 1 + i : half + 2 + (i - left)
}

export function chunk<T>(xs: T[], n: number): T[][] {
  const out: T[][] = []
  for (let i = 0; i < xs.length; i += n) out.push(xs.slice(i, i + n))
  return out
}
