// The arithmetic of the Homes page, free of React so that `scripts/check-homes.mjs` can run it.

/** What the reader assumes. Money in rupees, rates and shares in per cent. */
export type Plan = { price: number; deposit: number; rate: number; years: number; share: number; earners: number }

const factor = (rate: number, years: number) => {
  const i = rate / 1200
  const n = years * 12
  return i === 0 ? 1 / n : i / (1 - (1 + i) ** -n)
}

/** The equal monthly payment that clears a loan, interest included. */
export const payment = (loan: number, rate: number, years: number) => loan * factor(rate, years)
/** The loan that a monthly payment clears. */
export const loanFor = (monthly: number, rate: number, years: number) => monthly / factor(rate, years)

export type Cost = { loan: number; monthly: number; interest: number; pay: number }

/** What a home costs each month, in interest over the whole loan, and the monthly pay it takes at the chosen share. */
export function costOf(p: Plan): Cost {
  const loan = p.price * (1 - p.deposit / 100)
  const monthly = payment(loan, p.rate, p.years)
  return { loan, monthly, interest: monthly * p.years * 12 - loan, pay: monthly / (p.share / 100) }
}

/** The price of a home that so many equal salaries can carry. */
export const homeInReach = (salary: number, p: Plan) => loanFor((salary * p.earners * p.share) / 100, p.rate, p.years) / (1 - p.deposit / 100)

/** The mean over the twelve months of a year, or null while a month of it is missing. */
export function yearMean(line: Map<string, number> | undefined, year: string): number | null {
  const v = [...(line ?? [])].filter(([p]) => p.startsWith(`${year}-`)).map(([, x]) => x)
  return v.length === 12 ? v.reduce((a, b) => a + b, 0) / 12 : null
}

/** The newest period of a line, and the same period of the year before. */
export function newest(line: Map<string, number> | undefined): { period: string; value: number; before: number | undefined } | null {
  const period = line && [...line.keys()].sort().at(-1)
  if (!line || !period) return null
  return { period, value: line.get(period) as number, before: line.get(`${Number(period.slice(0, 4)) - 1}${period.slice(4)}`) }
}

export const change = (now: number, before: number | undefined) => (before ? (now / before - 1) * 100 : null)

/** The last period by which every line has started: where they can be compared from. */
export function commonStart(lines: (Map<string, number> | undefined)[]): string | null {
  const starts = lines.map((l) => (l ? [...l.keys()].sort()[0] : undefined))
  return starts.some((s) => !s) ? null : (starts as string[]).sort().at(-1)!
}

/** A line as an index: 100 at `start`, later periods only. */
export function rebase(line: Map<string, number>, start: string): [string, number][] {
  const base = line.get(start)
  if (!base) return []
  return [...line].filter(([p]) => p >= start).sort(([a], [b]) => (a < b ? -1 : 1)).map(([p, v]) => [p, (v / base) * 100])
}

/** Evenly wide colour classes between the smallest and the largest value: the class of `v`, 0 to `k` − 1. */
export function classIn(v: number, lo: number, hi: number, k: number): number {
  return hi > lo ? Math.min(k - 1, Math.floor(((v - lo) / (hi - lo)) * k)) : 0
}
