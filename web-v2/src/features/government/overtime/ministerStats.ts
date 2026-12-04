// Plain numbers for "Ministers over time", worked out in the browser from the tenures the API sends (no guessing, no extra request).
import type { FamilyGap, FamilyTenures, Holder } from '@/api/civic'
import { parseDay } from '../shared'

const DAY = 86_400_000
export const daysBetween = (a: string, b: string) => Math.round((parseDay(b).getTime() - parseDay(a).getTime()) / DAY)

/** A run of one person as minister of the subject: back-to-back tenures join (a minister whose ministry is renamed stays one run). */
export type Run = { person: Holder; from: string; to: string | null; tenures: Holder[] }

/** The Cabinet minister tenures, oldest first, with each person's back-to-back tenures (a day apart at most) joined. */
export function cabinetRuns(tenures: Holder[]): Run[] {
  const sorted = tenures.filter((t) => t.office_kind === 'cabinet_minister').sort((a, b) => a.from.localeCompare(b.from))
  const runs: Run[] = []
  for (const t of sorted) {
    const last = [...runs].reverse().find((r) => r.person.person_key === t.person_key)
    if (last && last.to !== null && daysBetween(last.to, t.from) <= 1) {
      last.to = t.to
      last.tenures.push(t)
    } else runs.push({ person: t, from: t.from, to: t.to, tenures: [t] })
  }
  return runs
}

export type Stats = {
  /** distinct people who were Cabinet minister of the subject */
  ministers: number
  /** whole and fractional years from the first appointment to `today` */
  years: number
  longest: Run | null
  /** the gaps worth saying (two days or more) */
  gaps: FamilyGap[]
}

export function ministerStats(data: FamilyTenures, today: string): Stats {
  const runs = cabinetRuns(data.tenures)
  const first = runs[0]?.from
  const longest = [...runs].sort((a, b) => daysBetween(b.from, b.to ?? today) - daysBetween(a.from, a.to ?? today))[0] ?? null
  return {
    ministers: new Set(runs.map((r) => r.person.person_key)).size,
    years: first ? daysBetween(first, today) / 365.25 : 0,
    longest,
    gaps: data.gaps.filter((g) => g.office_kind === 'cabinet_minister' && g.days >= 2),
  }
}

export type LedgerItem = { type: 'tenure'; tenure: Holder; key: string } | { type: 'gap'; gap: FamilyGap; key: string }

/** Tenures and the gaps between them, newest first. `kinds` picks which offices are listed (the sheet lists only Cabinet ministers). */
export function ledgerItems(data: FamilyTenures, kinds: Holder['office_kind'][]): LedgerItem[] {
  const items: (LedgerItem & { at: string })[] = [
    ...data.tenures.filter((t) => kinds.includes(t.office_kind)).map((tenure, i) => ({ type: 'tenure' as const, tenure, key: `t-${i}-${tenure.person_key}-${tenure.from}`, at: tenure.from })),
    ...data.gaps.filter((g) => g.days >= 2 && kinds.includes(g.office_kind)).map((gap) => ({ type: 'gap' as const, gap, key: `g-${gap.office_kind}-${gap.from}`, at: gap.from })),
  ]
  return items.sort((a, b) => b.at.localeCompare(a.at) || (a.type === 'gap' ? -1 : 1))
}
