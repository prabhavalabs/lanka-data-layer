// The arithmetic of the Economy page, free of React so that `scripts/check-economy.mjs` can run it.

/** Quarters are "2026-Q3"; they sort as text. */
export type Quarters = Map<string, number>

export const SECTORS = ['agriculture', 'industries', 'services'] as const
export type Sector = (typeof SECTORS)[number]

/** Each activity and the sector it adds up to, in the order of the Department's table. */
export const ACTIVITIES: Record<Sector, readonly string[]> = {
  agriculture: ['cereals', 'rice', 'vegetables', 'sugar_tobacco_other', 'fruits', 'coconut_oil_palm', 'tea', 'coffee_cocoa', 'spices', 'rubber', 'other_perennial', 'animal_production', 'plant_propagation', 'agricultural_support', 'forestry', 'marine_fishing', 'freshwater_fishing'],
  industries: ['mining', 'food_beverages_tobacco', 'textiles_apparel', 'wood', 'paper_printing', 'petroleum_refining', 'chemicals_pharma', 'rubber_plastics', 'non_metallic_minerals', 'metals', 'machinery', 'furniture', 'other_manufacturing', 'electricity_gas', 'water_supply', 'waste', 'construction'],
  services: ['trade', 'transport_storage', 'postal', 'accommodation_food', 'broadcasting', 'telecommunication', 'it_services', 'financial', 'insurance', 'real_estate', 'professional', 'public_administration', 'education', 'health_social', 'other_personal'],
}

export const quarterParts = (q: string) => ({ year: Number(q.slice(0, 4)), quarter: Number(q.slice(6)) })
export const quarterOf = (year: number, quarter: number) => `${year}-Q${quarter}`
export const yearBefore = (q: string) => `${Number(q.slice(0, 4)) - 1}${q.slice(4)}`

export type ActivityRow = { id: string; sector: Sector; growth: number; share: number | undefined }

/** The activities of one quarter, fastest first. `share` is the part of GDP, in per cent, at the prices of the quarter. */
export function activityRows(growth: Map<string, Quarters>, current: Map<string, Quarters>, quarter: string, sector: Sector | 'all'): ActivityRow[] {
  const gdp = current.get('gdp')?.get(quarter)
  const rows: ActivityRow[] = []
  for (const s of SECTORS) {
    if (sector !== 'all' && sector !== s) continue
    for (const id of ACTIVITIES[s]) {
      const g = growth.get(id)?.get(quarter)
      if (g === undefined) continue
      const v = current.get(id)?.get(quarter)
      rows.push({ id, sector: s, growth: g, share: gdp && v !== undefined ? (v / gdp) * 100 : undefined })
    }
  }
  return rows.sort((a, b) => b.growth - a.growth)
}

export type YearSoFar = { year: number; done: number; growth: number; lastYear: number; need: (target: number) => number | null }

/**
 * The year of the newest quarter: its growth so far, and the growth its remaining quarters need, together, for the whole
 * year to reach a target. `need` is null once the year is complete. Null when a quarter of either year is missing.
 */
export function yearSoFar(real: Quarters): YearSoFar | null {
  const last = [...real.keys()].sort().at(-1)
  if (!last) return null
  const { year, quarter: done } = quarterParts(last)
  const sum = (y: number, from: number, to: number) => {
    let total = 0
    for (let q = from; q <= to; q++) {
      const v = real.get(quarterOf(y, q))
      if (v === undefined) return null
      total += v
    }
    return total
  }
  const now = sum(year, 1, done)
  const before = sum(year - 1, 1, done)
  const whole = sum(year - 1, 1, 4)
  const earlier = sum(year - 2, 1, 4)
  if (now === null || before === null || whole === null || earlier === null) return null
  const rest = whole - before
  return {
    year,
    done,
    growth: (now / before - 1) * 100,
    lastYear: (whole / earlier - 1) * 100,
    need: (target) => (done === 4 ? null : ((whole * (1 + target / 100) - now) / rest - 1) * 100),
  }
}

/** Whole years of steady growth (per cent a year) until `from` reaches `to`. Null when it never does. */
export function yearsToReach(from: number, to: number, growth: number): number | null {
  if (!(from > 0) || !(to > 0)) return null
  if (to <= from) return 0
  if (growth <= 0) return null
  return Math.ceil(Math.log(to / from) / Math.log(1 + growth / 100) - 1e-9)
}
