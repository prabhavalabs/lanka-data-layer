// The card that opens from a president's name or face: a HoverCard on hover and focus, the same content in a Popover on click or tap.
import { ExternalLink } from 'lucide-react'
import { useState, type ReactElement } from 'react'
import { Trans, useTranslation } from 'react-i18next'
import type { Instrument } from '@/api/civic'
import { Button } from '@/components/ui/button'
import { HoverCard, HoverCardContent, HoverCardTrigger } from '@/components/ui/hover-card'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { PresidentAvatar } from './PresidentAvatar'
import { fmtDay, GazetteStamp, licenceLabel, type MergedTerm } from './shared'
import { recordStart, termCompare, termStats } from './overtime/stats'

export type PresidentCardProps = {
  term: MergedTerm
  instruments: Instrument[]
  /** "Show this term": sets z=era and scrolls the strip to the band */
  onShowTerm(term: MergedTerm): void
  /** "What changed in this term": opens What changed with the first and last full list of the term */
  onCompareTerm(term: MergedTerm): void
  /** the trigger, wrapped by the card: one element that takes a ref (a button, a chip) */
  children: ReactElement
}

const T = <span className="t-num" />

function Body({ term, instruments, onShowTerm, onCompareTerm, close }: Omit<PresidentCardProps, 'children'> & { close?: () => void }) {
  const { t } = useTranslation('government')
  const stats = termStats(term, instruments)
  const start = recordStart(instruments)
  const outside = term.to !== null && start !== null && term.to <= start
  const compare = termCompare(term, instruments)
  const { portrait } = term
  const artist = portrait ? (portrait.artist.length > 60 ? `${portrait.artist.slice(0, 59).trimEnd()}…` : portrait.artist) : ''
  return (
    <div className="flex flex-col gap-3 text-sm">
      <div className="flex items-start gap-3">
        <PresidentAvatar person={term} size={96} className="max-sm:size-20!" />
        <div className="min-w-0">
          <p className="text-[15px] leading-snug font-semibold text-ink">{term.name}</p>
          <p className="mt-1 text-xs leading-snug text-ink2">
            <Trans t={t} i18nKey="president.span" values={{ office: term.basis === 'acting' ? t('office.acting') : t('office.president'), from: fmtDay(term.from), to: fmtDay(term.to) }} components={{ 1: T }} />
          </p>
          {term.evidence && (
            <div className="mt-1.5">
              <GazetteStamp docId={term.evidence.doc_id} number={term.evidence.number} page={term.evidence.page} />
            </div>
          )}
        </div>
      </div>
      {term.basis !== 'acting' && term.acting_from && (
        <p className="text-xs text-ink2">
          <Trans t={t} i18nKey="president.acting" values={{ from: fmtDay(term.acting_from), to: fmtDay(term.acting_to) }} components={{ 1: T }} />
        </p>
      )}
      <p className="text-xs text-ink2">
        {outside || stats.gazettes === 0 ? (
          t('president.noGazettes')
        ) : (
          <Trans
            t={t}
            i18nKey="president.stats"
            count={stats.gazettes}
            values={{ lists: t('count.fullLists', { count: stats.fullLists }), changes: t('count.changes', { count: stats.changes }) }}
            components={{ 1: <span className="t-num font-semibold text-ink" /> }}
          />
        )}
      </p>
      <div className="grid grid-cols-1 gap-2">
        <Button
          variant="outline"
          size="sm"
          className="w-full justify-center"
          disabled={outside}
          onClick={() => {
            onShowTerm(term)
            close?.()
          }}
        >
          {t('president.show')}
        </Button>
        <Button
          variant="outline"
          size="sm"
          className="w-full justify-center bg-bg3"
          disabled={!compare}
          onClick={() => {
            onCompareTerm(term)
            close?.()
          }}
        >
          {t('president.compare')}
        </Button>
      </div>
      <p className="flex flex-wrap items-center gap-x-1.5 text-xs text-ink3">
        {portrait ? (
          <>
            <span>{t('president.photo')}</span>
            <span>{artist}</span>
            <span aria-hidden>·</span>
            {portrait.licence_url ? (
              <a href={portrait.licence_url} target="_blank" rel="noreferrer" className="text-brand-ink underline-offset-2 hover:underline">
                {portrait.licence}
              </a>
            ) : (
              <span>{licenceLabel(portrait)}</span>
            )}
            <span aria-hidden>·</span>
            <span>{t('president.cropped')}</span>
            {portrait.source_url && (
              <a href={portrait.source_url} target="_blank" rel="noreferrer" aria-label={t('president.source', { name: term.name })} className="inline-flex text-ink3 hover:text-brand-ink">
                <ExternalLink className="size-3" aria-hidden />
              </a>
            )}
          </>
        ) : (
          t('credit.none')
        )}
      </p>
    </div>
  )
}

export function PresidentCard({ children, ...props }: PresidentCardProps) {
  const [pinned, setPinned] = useState(false)
  const [hover, setHover] = useState(false)
  // one card at a time: a click pins the Popover and the hover card steps aside
  return (
    <Popover open={pinned} onOpenChange={setPinned}>
      <HoverCard open={hover && !pinned} onOpenChange={setHover} openDelay={150} closeDelay={120}>
        <HoverCardTrigger asChild>
          <PopoverTrigger asChild>{children}</PopoverTrigger>
        </HoverCardTrigger>
        <HoverCardContent align="start" className="w-80 rounded-xl border-line2 bg-bg2 p-3 shadow-lift">
          <Body {...props} />
        </HoverCardContent>
      </HoverCard>
      <PopoverContent align="start" className="w-80 max-w-[calc(100vw-24px)]">
        <Body {...props} close={() => setPinned(false)} />
      </PopoverContent>
    </Popover>
  )
}
