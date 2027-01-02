// The reasoning of the Ask page, free of React so that `scripts/check-ask.mjs` can run it: how closely two monthly series move
// together, where inflation goes at a given pace, what a home costs to own and to rent, and which fields of the economy grow.

/** Month or quarter → value. */
export type Line = Map<string, number>

/* ── do two things move together? ─────────────────────────────────────────── */

const yearBefore = (p: string) => `${Number(p.slice(0, 4)) - 1}${p.slice(4)}`

/** What changed on the same month of the year before: per cent, or points when the values are rates themselves. */
export function onYear(line: Line, rate = false): Line {
  const out: Line = new Map()
  for (const p of [...line.keys()].sort()) {
    const was = line.get(yearBefore(p))
    if (was === undefined || (!rate && was <= 0)) continue
    out.set(p, rate ? line.get(p)! - was : (line.get(p)! / was - 1) * 100)
  }
  return out
}

const mean = (v: number[]) => v.reduce((a, b) => a + b, 0) / v.length
/** Pearson's r, or null when one side never changes. */
export function pearson(a: number[], b: number[]): number | null {
  const [ma, mb] = [mean(a), mean(b)]
  let [ab, aa, bb] = [0, 0, 0]
  a.forEach((x, i) => {
    ab += (x - ma) * (b[i] - mb)
    aa += (x - ma) ** 2
    bb += (b[i] - mb) ** 2
  })
  return aa && bb ? ab / Math.sqrt(aa * bb) : null
}
function selfCorrelation(v: number[], lag: number): number {
  const m = mean(v)
  let top = 0
  for (let i = 0; i + lag < v.length; i++) top += (v[i] - m) * (v[i + lag] - m)
  return top / v.reduce((s, x) => s + (x - m) ** 2, 0)
}

export const MIN_MONTHS = 18
export type Strength = 'none' | 'weak' | 'moderate' | 'strong'
export type Relation = {
  points: { period: string; a: number; b: number }[]
  r: number
  lo: number
  hi: number
  /** How many independent months the series are worth: neighbouring months repeat each other. */
  worth: number
  strength: Strength
}
/** How closely two lines of yearly changes move together. Null with too few months in common. `z` 1.96 is 95 in 100, 2.58 is 99. */
export function relate(a: Line, b: Line, z = 1.96): Relation | null {
  const points = [...a.keys()].filter((p) => b.has(p)).sort().map((period) => ({ period, a: a.get(period)!, b: b.get(period)! }))
  const n = points.length
  if (n < MIN_MONTHS) return null
  const [x, y] = [points.map((p) => p.a), points.map((p) => p.b)]
  const r = pearson(x, y)
  if (r === null) return null
  // the effective sample size of two autocorrelated series (Pyper and Peterman, 1998)
  let inverse = 1 / n
  for (let k = 1; k <= Math.floor(n / 4); k++) inverse += ((2 / n) * (n - k) * selfCorrelation(x, k) * selfCorrelation(y, k)) / n
  const worth = Math.min(n, Math.max(4, inverse > 0 ? 1 / inverse : n))
  const safe = Math.max(-0.9999, Math.min(0.9999, r))
  const spread = z / Math.sqrt(worth - 3)
  const [lo, hi] = [Math.tanh(Math.atanh(safe) - spread), Math.tanh(Math.atanh(safe) + spread)]
  const size = Math.abs(r)
  return { points, r, lo, hi, worth, strength: lo <= 0 && hi >= 0 ? 'none' : size < 0.3 ? 'weak' : size < 0.6 ? 'moderate' : 'strong' }
}

/* ── where does inflation go? ─────────────────────────────────────────────── */

const addMonths = (p: string, n: number) => {
  const m = Number(p.slice(0, 4)) * 12 + Number(p.slice(5)) - 1 + n
  return `${Math.floor(m / 12)}-${String((m % 12) + 1).padStart(2, '0')}`
}
/** The price index carried on for `months` months at `pace` per cent a month. */
export function carryOn(index: Line, pace: number, months: number): Line {
  const last = [...index.keys()].sort().at(-1)!
  const out = new Map(index)
  for (let k = 1; k <= months; k++) out.set(addMonths(last, k), index.get(last)! * (1 + pace / 100) ** k)
  return out
}
/** The mean of a year's twelve monthly inflation rates; null while one is missing. */
export function yearOf(rates: Line, year: string): number | null {
  const v = [...rates].filter(([p]) => p.startsWith(year)).map(([, x]) => x)
  return v.length === 12 ? mean(v) : null
}
/** The steady monthly pace that makes `year` average `target` per cent. */
export function paceFor(index: Line, year: string, target: number): number {
  let [lo, hi] = [-5, 10]
  for (let k = 0; k < 60; k++) {
    const mid = (lo + hi) / 2
    if ((yearOf(onYear(carryOn(index, mid, 12)), year) ?? 0) < target) lo = mid
    else hi = mid
  }
  return (lo + hi) / 2
}
/** The average monthly pace over the last twelve months of the index. */
export function paceNow(index: Line): number {
  const last = [...index.keys()].sort().at(-1)!
  return ((index.get(last)! / index.get(yearBefore(last))!) ** (1 / 12) - 1) * 100
}

/* ── buy or rent? ─────────────────────────────────────────────────────────── */

/** Money in rupees; everything else in per cent, a year where it is a pace. `fees` is the cost of buying and selling, of the price. */
export type Home = { price: number; rent: number; deposit: number; loanRate: number; term: number; growth: number; rentGrowth: number; savings: number; fees: number; upkeep: number }

export const instalment = (loan: number, rate: number, years: number) => {
  const i = rate / 1200
  return i ? (loan * i) / (1 - (1 + i) ** (-years * 12)) : loan / (years * 12)
}
/** The monthly rent at which renting for `years` years costs the same as buying and then selling. Negative when owning pays for itself. */
export function evenRent(h: Home, years: number): number {
  const keep = (m: number) => (1 + h.savings / 1200) ** -m // what a rupee paid after m months is worth today, in savings
  const loan = h.price * (1 - h.deposit / 100)
  const pay = instalment(loan, h.loanRate, h.term)
  const i = h.loanRate / 1200
  let cost = (h.price * (h.deposit + h.fees)) / 100
  let rents = 0
  let owed = loan
  for (let m = 1; m <= years * 12; m++) {
    const year = Math.floor((m - 1) / 12)
    const due = m <= h.term * 12 ? pay : 0
    owed = Math.max(0, owed * (1 + i) - due)
    cost += (due + (h.price * (1 + h.growth / 100) ** year * h.upkeep) / 1200) * keep(m)
    rents += (1 + h.rentGrowth / 100) ** year * keep(m)
  }
  cost -= (h.price * (1 + h.growth / 100) ** years - owed) * keep(years * 12)
  return cost / rents
}
/** The first year after which buying costs less than renting; null when it never does within `most` years. */
export function yearsToWin(h: Home, most = 30): number | null {
  for (let y = 1; y <= most; y++) if (evenRent(h, y) <= h.rent) return y
  return null
}
/** The steady yearly pace between the first and the last month of a line, in per cent. */
export function yearlyPace(line: Line): { from: string; to: string; pace: number } | null {
  const keys = [...line.keys()].sort()
  if (keys.length < 13) return null
  const [from, to] = [keys[0], keys.at(-1)!]
  const months = (Number(to.slice(0, 4)) - Number(from.slice(0, 4))) * 12 + Number(to.slice(5)) - Number(from.slice(5))
  return { from, to, pace: ((line.get(to)! / line.get(from)!) ** (12 / months) - 1) * 100 }
}

/* ── which fields grow? ───────────────────────────────────────────────────── */

/** Fields a person can start a small or mid-sized business in. Left out: whole-economy totals, government, and fields that need a
 * licence or capital far beyond a small business (banking, insurance, refining, power, water, mining, telecoms, broadcasting), and real
 * estate, whose value is mostly the rent that home owners would pay themselves. */
export const FIELDS = [
  'accommodation_food', 'animal_production', 'chemicals_pharma', 'construction', 'education', 'food_beverages_tobacco', 'fruits', 'furniture', 'health_social',
  'it_services', 'machinery', 'metals', 'non_metallic_minerals', 'other_personal', 'paper_printing', 'postal', 'professional', 'rubber_plastics', 'spices',
  'textiles_apparel', 'trade', 'transport_storage', 'vegetables', 'waste', 'wood',
] as const
export type Field = (typeof FIELDS)[number]
export const AIMS = ['balanced', 'fast', 'steady'] as const
export type Aim = (typeof AIMS)[number]
/** How much each finding counts towards the place: growth over three years, over the last year, quarters that grew, the worst quarter. */
const WEIGHTS: Record<Aim, readonly [number, number, number, number]> = { balanced: [1, 1, 1, 1], fast: [2, 2, 0, 0], steady: [1, 0, 2, 2] }

export type Ranked = { field: Field; years3: number; year: number; up: number; worst: number; quarters: number; share: number; score: number }
/** The fields by how they grew in the last twelve quarters, best first. `score` is 0 to 100: the mean place among the fields. */
export function rankFields(growth: Map<string, Line>, value: Map<string, Line>, aim: Aim): Ranked[] {
  const gdp = growth.get('gdp')
  const last = gdp ? [...gdp.keys()].sort().slice(-12) : []
  if (last.length < 12) return []
  const sum = (l: Line | undefined, q: string[]) => q.reduce((s, p) => s + (l?.get(p) ?? 0), 0)
  const whole = sum(value.get('gdp'), last.slice(-4))
  const rows = FIELDS.flatMap((field) => {
    const v = last.map((q) => growth.get(field)?.get(q))
    if (v.some((x) => x === undefined)) return []
    const g = v as number[]
    return [{ field, years3: mean(g), year: mean(g.slice(-4)), up: g.filter((x) => x > 0).length, worst: Math.min(...g), quarters: 12, share: whole ? (sum(value.get(field), last.slice(-4)) / whole) * 100 : 0, score: 0 }]
  })
  const place = (x: number, all: number[]) => (all.filter((y) => y < x).length + (all.filter((y) => y === x).length - 1) / 2) / Math.max(1, all.length - 1)
  const keys = ['years3', 'year', 'up', 'worst'] as const
  const w = WEIGHTS[aim]
  const weight = w.reduce((a, b) => a + b, 0)
  for (const row of rows) row.score = (keys.reduce((s, k, i) => s + w[i] * place(row[k], rows.map((r) => r[k])), 0) / weight) * 100
  return rows.sort((a, b) => b.score - a.score)
}
/** The last twelve months of a monthly line against the twelve before, in per cent. */
export function lastYear(line: Line | undefined): number | null {
  const keys = [...(line?.keys() ?? [])].sort().slice(-12)
  if (keys.length < 12 || keys.some((k) => !line!.has(yearBefore(k)))) return null
  const was = keys.reduce((s, k) => s + line!.get(yearBefore(k))!, 0)
  return was ? (keys.reduce((s, k) => s + line!.get(k)!, 0) / was - 1) * 100 : null
}
