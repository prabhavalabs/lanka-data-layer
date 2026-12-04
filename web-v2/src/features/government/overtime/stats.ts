// Numbers the "Over time" blocks and the president card share, worked out from the gazette list alone.
import { isApplied, type Instrument } from '@/api/civic'
import { isoDay, parseDay, type MergedTerm } from '../shared'

const DAY = 86_400_000
export const daysBetween = (a: string, b: string) => Math.round((parseDay(b).getTime() - parseDay(a).getTime()) / DAY)
export const dayBefore = (iso: string) => {
  const d = parseDay(iso)
  d.setDate(d.getDate() - 1)
  return isoDay(d)
}
const usable = (i: Pick<Instrument, 'status'>) => i.status === 'validated' || i.status === 'approved'
/** A full list that was read and is trusted. */
const isFullList = (i: Instrument) => i.kind === 'baseline' && i.portfolios > 0 && usable(i)

/** One reading of the size of the government: a full list, or a change that was applied. */
export type SizePoint = {
  doc_id: string
  number: string
  date: string
  ministries: number
  institutions: number
  /** a full list replaced by another full list within 30 days (1896/28: 3 ministries, 8 days) */
  interim: boolean
  /** days in force, for an interim list */
  inForce: number | null
  /** the value comes from additional lists issued one by one (Nov 2018) */
  partial: boolean
  kind: 'list' | 'change'
}

/** Every comparable gazette in date order. Additional lists on their own and anything waiting for review are left out. */
export function sizePoints(instruments: Instrument[]): SizePoint[] {
  const kindOf = new Map(instruments.map((i) => [i.doc_id, i.kind]))
  const rows = instruments
    .filter((i) => isFullList(i) || isApplied(i))
    .sort((a, b) => a.effective_from.localeCompare(b.effective_from) || a.doc_id.localeCompare(b.doc_id))
  const lists = rows.filter((i) => i.kind === 'baseline')
  return rows.map((i) => {
    const next = i.kind === 'baseline' ? lists.find((l) => l.effective_from > i.effective_from) : undefined
    const gap = next ? daysBetween(i.effective_from, next.effective_from) : null
    const interim = gap !== null && gap <= 30
    return {
      doc_id: i.doc_id,
      number: i.number,
      date: i.effective_from,
      ministries: i.portfolios,
      institutions: i.institutions,
      interim,
      inForce: interim ? gap : null,
      partial: i.kind === 'amendment' && !!i.amends && kindOf.get(i.amends) === 'supplement',
      kind: i.kind === 'baseline' ? 'list' : 'change',
    }
  })
}

/** The first day the record covers: the earliest gazette. */
export const recordStart = (instruments: Instrument[]) => instruments.reduce<string | null>((m, i) => (m === null || i.effective_from < m ? i.effective_from : m), null)

/** The gazettes issued in a term: by the head of state the API names, else by date. */
export function termInstruments(term: MergedTerm, instruments: Instrument[]): Instrument[] {
  return instruments.filter((i) => (i.head_of_state_key ? i.head_of_state_key === term.person_key : i.effective_from >= term.from && (term.to === null || i.effective_from < term.to)))
}

export type TermStats = {
  gazettes: number
  fullLists: number
  changes: number
  applied: number
  /** ministries in the first and last list (or applied change) of the term, interim lists skipped */
  start: number | null
  end: number | null
}
export function termStats(term: MergedTerm, instruments: Instrument[]): TermStats {
  const own = termInstruments(term, instruments)
  const ids = new Set(own.map((i) => i.doc_id))
  const pts = sizePoints(instruments).filter((p) => ids.has(p.doc_id) && !p.interim)
  const changes = own.filter((i) => i.kind === 'amendment')
  return {
    gazettes: own.length,
    fullLists: own.filter(isFullList).length,
    changes: changes.length,
    applied: changes.filter(isApplied).length,
    start: pts[0]?.ministries ?? null,
    end: pts[pts.length - 1]?.ministries ?? null,
  }
}

/** The two full lists "What changed in this term" compares: the first and last of the term, or the last and the one before it. null when there is nothing to compare. */
export function termCompare(term: MergedTerm, instruments: Instrument[]): [string, string] | null {
  const baselines = instruments
    .filter((i) => i.kind === 'baseline' && i.portfolios > 0)
    .sort((a, b) => b.effective_from.localeCompare(a.effective_from))
  const inTerm = baselines.filter((b) => b.effective_from >= term.from && (term.to === null || b.effective_from < term.to))
  const last = inTerm[0]
  const first = inTerm.length > 1 ? inTerm[inTerm.length - 1] : last ? baselines[baselines.indexOf(last) + 1] : undefined
  return last && first ? [first.effective_from, last.effective_from] : null
}

export const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`
