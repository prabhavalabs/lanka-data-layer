// "Over time": has the government grown or shrunk, who led it, how ministries were renamed and merged. STUB (wave 1, agent E).
import type { Instrument, Lineage } from '@/api/civic'
import { StateBox, type MergedTerm } from '../shared'

export type OverTimeProps = {
  instruments: Instrument[]
  terms: MergedTerm[]
  /** undefined while loading or when the route is missing (the page then shows the "being built" state) */
  lineage?: Lineage
  today: string
  /** go to a day in "On this date" */
  onAt(iso: string): void
  /** open What changed between two days */
  onCompare(from: string, to: string): void
}

export function OverTime(_props: OverTimeProps) {
  return <StateBox title="Coming">Over time is being built.</StateBox>
}
