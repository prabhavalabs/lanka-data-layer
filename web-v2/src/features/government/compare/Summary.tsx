// The answer first: one sentence, the two gazettes it compares, one bar for how much changed, one line for the ministries.
import type { Diff } from '@/api/civic'
import { gazetteNumber } from '@/api/civic'
import { SampleMark } from '@/components/common/bits'
import type { Theme } from '@/lib/hooks'
import { fmtDay, GazetteStamp, Question } from '../shared'
import { ChangeBar, type ChangeCounts, type ChangeKey } from './ChangeBar'
import { MinistryChanges } from './MinistryChanges'

const b = (n: number) => <strong className="t-num font-semibold">{n}</strong>
const many = (n: number, one: string, more: string) => (n === 1 ? one : more)

/** "171 institutions moved to a different ministry, 22 were added and 2 were removed." */
/** the day as typed, with the gazette it fell under when they differ: "12 Mar 2021 (list from 27 Sep 2024)" */
const dayOf = (asked: string | null | undefined, effective: string) => (asked && asked !== effective ? `${fmtDay(asked)} (list from ${fmtDay(effective)})` : fmtDay(effective))

function Sentence({ from, to, c, showStayed }: { from: string; to: string; c: ChangeCounts; showStayed: boolean }) {
  const parts: React.ReactNode[] = []
  if (c.moved > 0) parts.push(<>{b(c.moved)} {many(c.moved, 'institution moved', 'institutions moved')} to a different ministry</>)
  if (c.added > 0) parts.push(<>{b(c.added)} {many(c.added, 'was', 'were')} added</>)
  if (c.removed > 0) parts.push(<>{b(c.removed)} {many(c.removed, 'was', 'were')} removed</>)
  return (
    <>
      Between {from} and {to},{' '}
      {parts.map((p, i) => (
        <span key={i}>
          {i > 0 && (i === parts.length - 1 ? ' and ' : ', ')}
          {p}
        </span>
      ))}
      .{showStayed && <> {b(c.stayed)} stayed where they were.</>}
    </>
  )
}

export function Summary({
  diff,
  counts,
  showStayed,
  sample,
  theme,
  changed,
  onReveal,
  askedFrom,
  askedTo,
}: {
  diff: Diff
  counts: ChangeCounts
  showStayed: boolean
  sample: boolean
  theme: Theme
  /** false when no institution moved, was added or was removed: the sentence and the bar are left out */
  changed: boolean
  onReveal: (k: Exclude<ChangeKey, 'stayed'>) => void
  /** the days as typed in the URL, which can fall between two gazettes */
  askedFrom?: string | null
  askedTo?: string | null
}) {
  return (
    <section aria-label="What changed, in short" className="flex flex-col gap-6">
      {changed && (
        <div>
          <p className="t-lead max-w-[70ch] text-ink">
            <Sentence from={dayOf(askedFrom, diff.from.effective_from)} to={dayOf(askedTo, diff.to.effective_from)} c={counts} showStayed={showStayed} />
          </p>
          <p className="mt-2 flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-ink2">
            <GazetteStamp docId={diff.from.doc_id} number={diff.from.number ?? gazetteNumber(diff.from.doc_id)} />
            <span>against</span>
            <GazetteStamp docId={diff.to.doc_id} number={diff.to.number ?? gazetteNumber(diff.to.doc_id)} />
            {sample && <SampleMark />}
          </p>
        </div>
      )}
      {changed && (
        <div>
          <Question id="how-much-h" title="How much changed?" />
          <div className="mt-3">
            <ChangeBar counts={counts} showStayed={showStayed} theme={theme} onReveal={onReveal} />
          </div>
        </div>
      )}
      <MinistryChanges diff={diff} />
    </section>
  )
}
