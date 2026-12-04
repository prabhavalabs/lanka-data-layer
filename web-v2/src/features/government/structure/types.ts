// The contract between Structure.tsx (toolbar, search, filters) and the three layouts it switches between.
import type { EntityKind, HoldersCoverage, PersonRef, StructurePortfolio } from '@/api/civic'
import type { MergedTerm } from '../shared'

export type LayoutProps = {
  /** the ministries to draw: already narrowed by the search text and the kind filter */
  portfolios: StructurePortfolio[]
  /** every ministry in force on the day, unfiltered (for counts such as "5 of 24 ministries match") */
  all: StructurePortfolio[]
  /** the search text, for marking matches */
  q: string
  /** the kinds of institution the filter keeps; empty means all */
  kinds: EntityKind[]
  /** the day shown, ISO */
  at: string
  /** open the ministry sheet (sets `m=`) */
  onMinistry(key: string): void
  /** open one institution's history (sets `e=`) */
  onEntity(key: string): void
  /** the president in force on `at`, for the org chart's top node */
  president: MergedTerm | null
  /** the Prime Minister in force on `at` (from /eras), or null */
  primeMinister: PersonRef | null
  /** the first day ministers are recorded (`holders_coverage.from`), when the engine sends it */
  coverageFrom?: string | null
  /** how many ministries have a minister named that day, for the Cabinet node */
  holders?: HoldersCoverage | null
}
