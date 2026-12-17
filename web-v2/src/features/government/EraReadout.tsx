// The answer at the top of the page, in one sentence (design spec section 3): counts, the President, the gazette, and a stamp for each.
import { Trans, useTranslation } from 'react-i18next'
import type { Instrument, PersonRef, Structure } from '@/api/civic'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { PresidentAvatar } from './PresidentAvatar'
import { PresidentCard } from './PresidentCard'
import { fmtInt } from '@/lib/format'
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

const T = <span className="t-num" />

export function EraReadout({ at, today, structure, term, primeMinister, state, earliest, onGo, instruments = [], onShowTerm, onCompareTerm, onRetry, onLaterChanges, pendingChanges, sample, issuer = null, compare = null }: EraReadoutProps) {
  const { t } = useTranslation('government')
  if (compare) return <CompareReadout {...compare} />
  if (state === 'loading')
    return (
      <div className="mt-6 flex min-h-72 items-start gap-4 sm:min-h-44 lg:min-h-34" aria-busy aria-label={t('loading')}>
        <Skeleton className="size-10 shrink-0 rounded-full sm:size-14" />
        <div className="flex flex-1 flex-col gap-2">
          <Skeleton className="h-5 w-[min(560px,90%)]" />
          <Skeleton className="h-5 w-[min(420px,70%)]" />
          <Skeleton className="mt-2 h-5 w-[min(520px,85%)]" />
          <Skeleton className="h-4 w-[min(360px,65%)]" />
        </div>
      </div>
    )
  if (state === 'before')
    return (
      <div className="mt-6" aria-live="polite">
        <p className="t-lead max-w-[62ch] text-ink">
          {earliest ? (
            <Trans t={t} i18nKey="readout.beforeStarts" values={{ date: fmtDay(at), start: fmtDay(earliest) }} components={{ 1: T }} />
          ) : (
            <Trans t={t} i18nKey="readout.before" values={{ date: fmtDay(at) }} components={{ 1: T }} />
          )}
        </p>
        {earliest && (
          <Button variant="outline" size="sm" className="mt-3" onClick={() => onGo(earliest)}>
            {t('goTo', { date: fmtDay(earliest) })}
          </Button>
        )}
      </div>
    )
  if (state === 'error' || !structure)
    return (
      <div className="mt-6">
        <StateBox title={t('readout.errorTitle')} tone="bad">
          {onRetry && (
            <Button variant="outline" size="sm" onClick={onRetry}>
              {t('tryAgain')}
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
  const office = acting ? t('office.acting') : t('office.president')
  const since = acting && term?.acting_from ? term.acting_from : term?.from
  const until = acting && term?.acting_to ? term.acting_to : term?.to
  const ongoing = !until
  const name = term && (
    <PresidentCard term={term} instruments={instruments} onShowTerm={onShowTerm ?? noop} onCompareTerm={onCompareTerm ?? noop}>
      <Button variant="inline" type="button" className="link-draw pressable rounded-sm font-semibold text-ink">
        {term.name}
      </Button>
    </PresidentCard>
  )
  const gazette = <GazetteStamp docId={structure.instrument.doc_id} number={structure.instrument.number} />
  const other = !!issuer && !!term && issuer.person_key !== term.person_key
  const tense = (other ? (shown >= today ? 'has' : 'had') : verbFor(shown, today)) satisfies 'has' | 'had'
  const kind = other ? 'issuer' : term ? 'term' : 'president'
  const pulse = 'font-semibold motion-safe:animate-in motion-safe:fade-in motion-safe:duration-200'

  return (
    <div className="mt-6 grid grid-cols-[auto_1fr] items-start gap-x-3 gap-y-2 sm:gap-x-4" aria-live="polite" aria-atomic="true">
      {term && <PresidentAvatar person={term} size={56} className="size-10! sm:size-14!" />}
      <p className={`t-lead max-w-[62ch] text-ink ${term ? '' : 'col-span-2'}`}>
        <Trans
          t={t}
          i18nKey={`readout.${tense}.${kind}`}
          values={{ date: fmtDay(shown), ministries: t('count.ministries', { count: ministries }), institutions: t('count.institutions', { count: institutions }), name: issuer?.name ?? '', office }}
          components={{
            1: T,
            2: <strong key={`m${ministries}`} className={`t-num ${pulse}`} />,
            3: <strong key={`i${institutions}`} className={`t-num ${pulse}`} />,
            4: other ? <span className="font-semibold" /> : (name ?? <span />),
            5: <span className="whitespace-nowrap">{gazette}</span>,
          }}
        />
        {sample && <span className="text-ink2">{t('readout.sample')}</span>}
      </p>
      {structure.holders_coverage && structure.holders_coverage.ministries > 0 && (
        <p className="t-lead col-span-2 max-w-[62ch] text-ink sm:col-span-1 sm:col-start-2">
          <HoldersSentence cov={structure.holders_coverage} shown={shown} />
        </p>
      )}
      <div className="col-span-2 flex flex-wrap items-center justify-between gap-x-6 gap-y-1 sm:col-span-1 sm:col-start-2">
        <p className="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-ink2 max-sm:flex-col max-sm:items-start">
          {term && (
            <>
              <span>
                {ongoing ? (
                  <Trans t={t} i18nKey="readout.since" values={{ office, from: fmtDay(since) }} components={{ 1: T }} />
                ) : (
                  <Trans t={t} i18nKey="readout.fromTo" values={{ office, from: fmtDay(since), to: fmtDay(until) }} components={{ 1: T }} />
                )}
              </span>
              {!acting && term.evidence && <GazetteStamp docId={term.evidence.doc_id} number={term.evidence.number} page={term.evidence.page} />}
            </>
          )}
          {primeMinister && (
            <span>
              {term && <span aria-hidden className="max-sm:hidden">· </span>}
              <span className="max-sm:hidden">{t('office.primeMinister', { name: primeMinister.name })}</span>
              <span className="sm:hidden">{t('office.pm', { name: primeMinister.short_name })}</span>
            </span>
          )}
          {pendingChanges > 0 && (
            <Button variant="inline"
              type="button"
              className="link-draw rounded-sm text-warn"
              onClick={onLaterChanges ?? (() => document.getElementById('later-changes')?.scrollIntoView({ behavior: 'smooth', block: 'center' }))}
            >
              {t('readout.later', { count: pendingChanges })}
            </Button>
          )}
        </p>
        <Button variant="ghost" size="sm" className="-ml-2.5 sm:ml-0" asChild>
          <a href="#about">{t('readout.about')}</a>
        </Button>
      </div>
    </div>
  )
}

/** One more sentence: how many ministries have a minister named in a gazette that day, and how many of those still wait for a person to check them. */
function HoldersSentence({ cov, shown }: { cov: NonNullable<Structure['holders_coverage']>; shown: string }) {
  const { t } = useTranslation('government')
  if (shown < cov.from) return <span className="text-ink2">{t('readout.holders.notCovered', { date: fmtDay(cov.from) })}</span>
  const toTable = () => document.getElementById('cabinet-table')?.scrollIntoView({ behavior: 'smooth', block: 'start' })
  return (
    <>
      {cov.with_holder >= cov.ministries ? (
        t('readout.holders.all')
      ) : (
        <Trans
          t={t}
          i18nKey="readout.holders.some"
          count={cov.ministries}
          values={{ named: fmtInt(cov.with_holder), total: fmtInt(cov.ministries) }}
          components={{ 2: <Button variant="inline" type="button" onClick={toTable} className="link-draw t-num rounded-sm font-semibold" /> }}
        />
      )}
      {cov.needs_review > 0 && <> {t('readout.holders.review', { count: cov.needs_review, n: fmtInt(cov.needs_review) })}</>}
    </>
  )
}

/** What changed: the header names the two days being compared and the President on each, instead of one date. */
function CompareReadout({ from, to, fromTerm, toTerm }: { from: string; to: string; fromTerm: MergedTerm | null; toTerm: MergedTerm | null }) {
  const { t } = useTranslation('government')
  const same = !!fromTerm && !!toTerm && fromTerm.person_key === toTerm.person_key
  const under = (x: MergedTerm | null) => (x ? t('readout.under', { name: x.name }) : '')
  return (
    <div className="mt-6 grid grid-cols-[auto_1fr] items-start gap-x-3 gap-y-2 sm:gap-x-4" aria-live="polite" aria-atomic="true">
      {(fromTerm || toTerm) && (
        <div className="flex -space-x-3">
          {fromTerm && <PresidentAvatar person={fromTerm} size={56} className="size-10! sm:size-14!" />}
          {toTerm && !same && <PresidentAvatar person={toTerm} size={56} className="size-10! sm:size-14!" />}
        </div>
      )}
      <p className={`t-lead max-w-[62ch] text-ink ${fromTerm || toTerm ? '' : 'col-span-2'}`}>
        <Trans
          t={t}
          i18nKey="readout.comparing"
          values={{ from: fmtDay(from), to: fmtDay(to), fromUnder: under(fromTerm), toUnder: under(toTerm) }}
          components={{ 1: <strong className="t-num font-semibold" /> }}
        />
      </p>
      <div className="col-span-2 sm:col-span-1 sm:col-start-2">
        <Button variant="ghost" size="sm" className="-ml-2.5 sm:ml-0" asChild>
          <a href="#about">{t('readout.about')}</a>
        </Button>
      </div>
    </div>
  )
}
