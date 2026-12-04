// "Over time": has the government grown or shrunk, who led it, how ministries were renamed and merged (design spec section 8). Three full-width blocks, stacked.
import { useQuery } from '@tanstack/react-query'
import { lineageQuery, type Instrument, type Lineage } from '@/api/civic'
import type { MergedTerm } from '../shared'
import { EraCards } from './EraCards'
import { LineageBlock } from './Lineage'
import { MinistersOverTime } from './MinistersOverTime'
import { SizeSteps } from './SizeSteps'

export type OverTimeProps = {
  instruments: Instrument[]
  terms: MergedTerm[]
  /** undefined while loading or when the route is missing (the page then shows the "being built" state) */
  lineage?: Lineage
  today: string
  /** the subject of "Ministers over time" (`who` in the URL), and a change of it */
  who: string | null
  onWho(familyKey: string | null): void
  /** go to a day in "On this date" */
  onAt(iso: string): void
  /** open What changed between two days */
  onCompare(from: string, to: string): void
}

export function OverTime({ instruments, terms, lineage, today, who, onWho, onAt, onCompare }: OverTimeProps) {
  // the same query the page runs (shared cache): it tells us whether the family tree is the sample, and whether it is still loading
  const q = useQuery(lineageQuery())
  const tree = lineage ?? q.data?.data
  const sample = !!q.data?.sample
  return (
    <div className="flex flex-col gap-12">
      <SizeSteps instruments={instruments} terms={terms} today={today} onAt={onAt} onCompare={onCompare} />
      <EraCards instruments={instruments} terms={terms} today={today} onAt={onAt} onCompare={onCompare} />
      <LineageBlock lineage={tree} sample={sample} loading={q.isPending && !tree} terms={terms} onAt={onAt} onCompare={onCompare} />
      <MinistersOverTime today={today} terms={terms} who={who} onWho={onWho} />
    </div>
  )
}
