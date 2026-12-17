// The sector view's figures: sector rows of one year, one stage and one kind of spending, from the derived series.
import { lineOf, type BudgetKind, type ExpType, type Fin } from '@/api/finance'
import { rateOf, type Totals } from './rows'

/** The sectors in reading order: social services, security, economy, the rest, then the buckets no function claims. */
export const SECTORS = [
  'health',
  'education',
  'social_protection',
  'defence',
  'public_order',
  'transport',
  'agriculture',
  'energy',
  'industry_trade_tourism',
  'other_economic_affairs',
  'housing_community',
  'environment',
  'recreation_culture_religion',
  'general_public_services',
  'provincial_councils',
  'public_debt_and_finance',
  'debt_repayment',
  'unclassified',
] as const
export type Sector = (typeof SECTORS)[number]

/** The share strip's groups: eight, one per colour of the categorical set, so no colour is used twice. */
export const GROUPS = [
  { id: 'debt', sectors: ['debt_repayment'] },
  { id: 'finance', sectors: ['public_debt_and_finance'] },
  { id: 'social', sectors: ['health', 'education', 'social_protection'] },
  { id: 'economic', sectors: ['transport', 'agriculture', 'energy', 'industry_trade_tourism', 'other_economic_affairs'] },
  { id: 'security', sectors: ['defence', 'public_order'] },
  { id: 'provinces', sectors: ['provincial_councils'] },
  { id: 'admin', sectors: ['general_public_services'] },
  { id: 'other', sectors: ['housing_community', 'environment', 'recreation_culture_religion', 'unclassified'] },
] as const satisfies readonly { id: string; sectors: readonly Sector[] }[]

/**
 * The two sectors the provincial council grants move between. Some books print the councils as heads of their own, others
 * hold the grants inside the Public Administration head; where one year's plan and outturn come from books that differ in
 * this (2021 and 2023), those two sectors cannot be set against each other.
 */
const GRANT_SECTORS: readonly Sector[] = ['general_public_services', 'provincial_councils']

export type SectorRow = {
  sector: Sector
  estimate?: number
  revised?: number
  actual?: number
  /** actual / estimate, per cent; absent where the two books cannot be compared */
  rate?: number
  /** per cent of the year's allocation of this kind */
  share?: number
  broken: boolean
}
export type SectorTable = { rows: SectorRow[]; total: Totals }

type Fins = Record<BudgetKind, Fin | undefined>

/** One sector's (or `total`'s) value in a year. A sector the year's book gives no money of this kind has no row. */
export const sectorValue = (fin: Fin | undefined, sector: string, type: ExpType, year: number) => lineOf(fin, { budget_sector: sector, expenditure_type: type })?.pts.get(year)?.value

export function sectorTable(fins: Fins, year: number, type: ExpType): SectorTable {
  const total = {
    estimate: sectorValue(fins.estimate, 'total', type, year),
    revised: sectorValue(fins.revised, 'total', type, year),
    actual: sectorValue(fins.actual, 'total', type, year),
  }
  // whether each side lists the councils at all, over all kinds of spending
  const listed = (fin: Fin | undefined) => sectorValue(fin, 'provincial_councils', 'total', year) !== undefined
  const split = total.estimate !== undefined && total.actual !== undefined && listed(fins.estimate) !== listed(fins.actual)
  const rows: SectorRow[] = []
  for (const sector of SECTORS) {
    const estimate = sectorValue(fins.estimate, sector, type, year)
    const revised = sectorValue(fins.revised, sector, type, year)
    const actual = sectorValue(fins.actual, sector, type, year)
    if (![estimate, revised, actual].some((v) => v !== undefined)) continue
    const broken = split && GRANT_SECTORS.includes(sector)
    rows.push({
      sector,
      estimate,
      revised,
      actual,
      broken,
      rate: broken ? undefined : rateOf(actual, estimate),
      share: estimate !== undefined && total.estimate ? (estimate / total.estimate) * 100 : undefined,
    })
  }
  rows.sort((a, b) => (b.estimate ?? b.revised ?? b.actual ?? 0) - (a.estimate ?? a.revised ?? a.actual ?? 0))
  return { rows, total: { ...total, rate: rateOf(total.actual, total.estimate) } }
}
