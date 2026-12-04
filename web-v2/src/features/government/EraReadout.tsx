// The answer at the top of the page, in one sentence. STUB (wave 1, agent E): the real sentence variants, stamps and president card.
import type { Instrument, PersonRef, Structure } from '@/api/civic'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { PresidentAvatar } from './PresidentAvatar'
import { PresidentCard } from './PresidentCard'
import { fmtDay, StateBox, verbFor, type MergedTerm } from './shared'

export type EraReadoutProps = {
  at: string
  today: string
  structure?: Structure
  /** the president in force on `at`, or null before the first term or while presidents load */
  term: MergedTerm | null
  primeMinister: PersonRef | null
  /** how many later changes are in force but not in the lists (`structure.amendments_since.length`) */
  pendingChanges: number
  /** true when the numbers are bundled sample values */
  sample: boolean
  state: 'ready' | 'loading' | 'before' | 'error'
  /** the first date in the record, for the "Go to" button when `state` is 'before' */
  earliest?: string | null
  /** go to a date (sets `at`) */
  onGo(iso: string): void
  /** optional extras the president card and the error state need; the page passes them */
  instruments?: Instrument[]
  onShowTerm?(term: MergedTerm): void
  onCompareTerm?(term: MergedTerm): void
  onRetry?(): void
}

export function EraReadout({ at, today, structure, term, state, earliest, onGo, instruments = [], onShowTerm, onCompareTerm, onRetry, pendingChanges }: EraReadoutProps) {
  if (state === 'loading')
    return (
      <div className="mt-6 flex items-start gap-4" aria-busy aria-label="Loading">
        <Skeleton className="size-10 shrink-0 rounded-full sm:size-14" />
        <div className="flex flex-1 flex-col gap-2">
          <Skeleton className="h-5 w-[min(560px,90%)]" />
          <Skeleton className="h-5 w-[min(420px,70%)]" />
        </div>
      </div>
    )
  if (state === 'before')
    return (
      <div className="mt-6">
        <StateBox title={`The record starts on ${fmtDay(earliest)}`}>
          Nothing in the record says who was in charge of what on {fmtDay(at)}.
          {earliest && (
            <div className="mt-3">
              <Button variant="outline" size="sm" onClick={() => onGo(earliest)}>
                Go to {fmtDay(earliest)}
              </Button>
            </div>
          )}
        </StateBox>
      </div>
    )
  if (state === 'error' || !structure)
    return (
      <div className="mt-6">
        <StateBox title="The record could not be loaded" tone="bad">
          {onRetry && (
            <Button variant="outline" size="sm" onClick={onRetry}>
              Try again
            </Button>
          )}
        </StateBox>
      </div>
    )
  const ministries = structure.portfolios.length
  const institutions = structure.portfolios.reduce((n, p) => n + p.institutions.length, 0)
  const name = term && (
    <PresidentCard term={term} instruments={instruments} onShowTerm={onShowTerm ?? (() => {})} onCompareTerm={onCompareTerm ?? (() => {})}>
      <span className="font-semibold text-ink">{term.name}</span>
    </PresidentCard>
  )
  return (
    <div className="mt-6 flex items-start gap-4" aria-live="polite" aria-atomic="true">
      {term && <PresidentAvatar person={term} size={56} className="max-sm:size-10" />}
      <div className="min-w-0">
        <p className="t-lead max-w-[62ch] text-ink">
          On {fmtDay(at)} the government {verbFor(at, today)} <strong className="font-semibold">{ministries} ministries</strong> in charge of <strong className="font-semibold">{institutions} institutions</strong>
          {name && <>, as set out by President {name}</>}.
        </p>
        {pendingChanges > 0 && (
          <p className="mt-2 text-sm text-ink2">
            {pendingChanges} later {pendingChanges === 1 ? 'change' : 'changes'} not included yet.
          </p>
        )}
        <Button variant="ghost" size="sm" className="mt-2 -ml-2.5" asChild>
          <a href="#about">About this data</a>
        </Button>
      </div>
    </div>
  )
}
