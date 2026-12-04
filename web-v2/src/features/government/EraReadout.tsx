// The answer at the top of the page, in one sentence (design spec section 3): counts, the President, the gazette, and a stamp for each.
import type { Instrument, PersonRef, Structure } from '@/api/civic'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { PresidentAvatar } from './PresidentAvatar'
import { PresidentCard } from './PresidentCard'
import { fmtDay, GazetteStamp, StateBox, verbFor, type MergedTerm } from './shared'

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
  /** go to the "later changes" notice (it lives on On this date); defaults to scrolling to it */
  onLaterChanges?(): void
  /** the President who issued the gazette shown, when it is not the one in office on `at` (a new President's first days run on the old list) */
  issuer?: MergedTerm | null
  /** set in What changed: the header then describes the two days being compared, not one date */
  compare?: { from: string; to: string; fromTerm: MergedTerm | null; toTerm: MergedTerm | null } | null
}

const noop = () => {}

export function EraReadout({ at, today, structure, term, primeMinister, state, earliest, onGo, instruments = [], onShowTerm, onCompareTerm, onRetry, onLaterChanges, pendingChanges, sample, issuer = null, compare = null }: EraReadoutProps) {
  if (compare) return <CompareReadout {...compare} />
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
      <div className="mt-6" aria-live="polite">
        <p className="t-lead max-w-[62ch] text-ink">
          The record has nothing for <span className="t-num">{fmtDay(at)}</span>.{earliest && <> It starts on <span className="t-num">{fmtDay(earliest)}</span>.</>}
        </p>
        {earliest && (
          <Button variant="outline" size="sm" className="mt-3" onClick={() => onGo(earliest)}>
            Go to {fmtDay(earliest)}
          </Button>
        )}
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

  // while the next day loads the previous result stays on screen: say what it is about, so the sentence is true and is announced once
  const shown = structure.at && structure.at !== at ? structure.at : at
  const ministries = structure.portfolios.length
  const institutions = structure.portfolios.reduce((n, p) => n + p.institutions.length, 0)
  const acting = !!term && term.basis !== 'acting' ? !!term.acting_from && shown >= term.acting_from && (term.acting_to === null || shown < term.acting_to) : term?.basis === 'acting'
  const office = acting ? 'Acting President' : 'President'
  const since = acting && term?.acting_from ? term.acting_from : term?.from
  const until = acting && term?.acting_to ? term.acting_to : term?.to
  const ongoing = !until
  const name = term && (
    <PresidentCard term={term} instruments={instruments} onShowTerm={onShowTerm ?? noop} onCompareTerm={onCompareTerm ?? noop}>
      <button type="button" className="link-draw pressable rounded-sm font-semibold text-ink">
        {term.name}
      </button>
    </PresidentCard>
  )
  const gazette = <GazetteStamp docId={structure.instrument.doc_id} number={structure.instrument.number} />
  const other = !!issuer && !!term && issuer.person_key !== term.person_key

  return (
    <div className="mt-6 grid grid-cols-[auto_1fr] items-start gap-x-3 gap-y-2 sm:gap-x-4" aria-live="polite" aria-atomic="true">
      {term && <PresidentAvatar person={term} size={56} className="size-10! sm:size-14!" />}
      <p className={`t-lead max-w-[62ch] text-ink ${term ? '' : 'col-span-2'}`}>
        On <span className="t-num">{fmtDay(shown)}</span> the government {other ? (shown >= today ? 'has' : 'had') : verbFor(shown, today)}{' '}
        <strong key={`m${ministries}`} className="t-num font-semibold motion-safe:animate-in motion-safe:fade-in motion-safe:duration-200">
          {ministries} {ministries === 1 ? 'ministry' : 'ministries'}
        </strong>{' '}
        in charge of{' '}
        <strong key={`i${institutions}`} className="t-num font-semibold motion-safe:animate-in motion-safe:fade-in motion-safe:duration-200">
          {institutions} {institutions === 1 ? 'institution' : 'institutions'}
        </strong>
        {other ? (
          <>
            , under lists set out by President <span className="font-semibold">{issuer.name}</span> in <span className="whitespace-nowrap">{gazette}.</span>
          </>
        ) : (
          <>
            , as set out by {term ? <>{office} {name}</> : 'the President'} in <span className="whitespace-nowrap">{gazette}.</span>
          </>
        )}
        {sample && <span className="text-ink2"> (sample values; the live record is not reachable)</span>}
      </p>
      <div className="col-span-2 flex flex-wrap items-center justify-between gap-x-6 gap-y-1 sm:col-span-1 sm:col-start-2">
        <p className="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-ink2 max-sm:flex-col max-sm:items-start">
          {term && (
            <>
              <span>
                {office} {ongoing ? 'since' : 'from'} <span className="t-num">{fmtDay(since)}</span>
                {!ongoing && (
                  <>
                    {' '}
                    to <span className="t-num">{fmtDay(until)}</span>
                  </>
                )}
              </span>
              {!acting && term.evidence && <GazetteStamp docId={term.evidence.doc_id} number={term.evidence.number} page={term.evidence.page} />}
            </>
          )}
          {primeMinister && (
            <span>
              {term && <span aria-hidden className="max-sm:hidden">· </span>}
              <span className="max-sm:hidden">Prime Minister {primeMinister.name}</span>
              <span className="sm:hidden">PM {primeMinister.short_name}</span>
            </span>
          )}
          {pendingChanges > 0 && (
            <button
              type="button"
              className="link-draw rounded-sm text-warn"
              onClick={onLaterChanges ?? (() => document.getElementById('later-changes')?.scrollIntoView({ behavior: 'smooth', block: 'center' }))}
            >
              {pendingChanges} later {pendingChanges === 1 ? 'change' : 'changes'} not included yet.
            </button>
          )}
        </p>
        <Button variant="ghost" size="sm" className="-ml-2.5 sm:ml-0" asChild>
          <a href="#about">About this data</a>
        </Button>
      </div>
    </div>
  )
}

/** What changed: the header names the two days being compared and the President on each, instead of one date. */
function CompareReadout({ from, to, fromTerm, toTerm }: { from: string; to: string; fromTerm: MergedTerm | null; toTerm: MergedTerm | null }) {
  const same = !!fromTerm && !!toTerm && fromTerm.person_key === toTerm.person_key
  const under = (t: MergedTerm | null) => (t ? <> under President {t.name}</> : null)
  return (
    <div className="mt-6 grid grid-cols-[auto_1fr] items-start gap-x-3 gap-y-2 sm:gap-x-4" aria-live="polite" aria-atomic="true">
      {(fromTerm || toTerm) && (
        <div className="flex -space-x-3">
          {fromTerm && <PresidentAvatar person={fromTerm} size={56} className="size-10! sm:size-14!" />}
          {toTerm && !same && <PresidentAvatar person={toTerm} size={56} className="size-10! sm:size-14!" />}
        </div>
      )}
      <p className={`t-lead max-w-[62ch] text-ink ${fromTerm || toTerm ? '' : 'col-span-2'}`}>
        Comparing the government on <strong className="t-num font-semibold">{fmtDay(from)}</strong>
        {under(fromTerm)} with <strong className="t-num font-semibold">{fmtDay(to)}</strong>
        {under(toTerm)}.
      </p>
      <div className="col-span-2 sm:col-span-1 sm:col-start-2">
        <Button variant="ghost" size="sm" className="-ml-2.5 sm:ml-0" asChild>
          <a href="#about">About this data</a>
        </Button>
      </div>
    </div>
  )
}
