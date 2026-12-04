// "What did each president change?": one equal-height card per president since 1978 (design spec 8.2).
import { ArrowRight } from 'lucide-react'
import { useMemo } from 'react'
import { Trans, useTranslation } from 'react-i18next'
import type { Instrument } from '@/api/civic'
import { Button } from '@/components/ui/button'
import { PanArea } from '@/components/ui/pan-area'
import { L } from '@/i18n/localized'
import { fmtInt } from '@/lib/format'
import { PresidentAvatar } from '../PresidentAvatar'
import { creditLine, fmtDay, GazetteStamp, Question, type MergedTerm } from '../shared'
import { dayBefore, recordStart, termCompare, termStats } from './stats'

type Props = {
  instruments: Instrument[]
  terms: MergedTerm[]
  today: string
  onAt(iso: string): void
  onCompare(from: string, to: string): void
}

export function EraCards({ instruments, terms, today, onAt, onCompare }: Props) {
  const { t } = useTranslation('govdetail')
  const start = useMemo(() => recordStart(instruments), [instruments])
  const newest = useMemo(() => [...terms].sort((a, b) => b.from.localeCompare(a.from)), [terms])
  if (!newest.length) return null

  return (
    <section aria-labelledby="eras-h" className="flex flex-col gap-4">
      <Question id="eras-h" title={t('eras.title')} note={t('eras.note')} />
      <PanArea label={t('eras.pan')} viewportClassName="max-sm:snap-x max-sm:snap-proximity" className="-mx-5 sm:-mx-8" fadeSize={32}>
        <ul className="grid grid-flow-col auto-cols-[min(82vw,320px)] items-stretch gap-4 px-5 py-1 sm:auto-cols-[264px] sm:px-8">
          {newest.map((term) => {
            const stats = termStats(term, instruments)
            const outside = stats.gazettes === 0 || (term.to !== null && start !== null && term.to <= start)
            const compare = termCompare(term, instruments)
            const from = start && term.from < start ? start : term.from
            const end = term.to ? dayBefore(term.to) : today
            return (
              <li
                key={term.person_key}
                id={`era-${term.person_key}`}
                tabIndex={-1}
                className="flex scroll-mt-32 flex-col gap-3 rounded-xl border border-line bg-bg2 p-4 outline-none max-sm:snap-start data-[flash=true]:ring-2 data-[flash=true]:ring-brand"
              >
                <div className="flex items-center gap-3">
                  <PresidentAvatar person={term} size={56} />
                  <h3 className="min-h-[2.75rem] min-w-0 flex-1 text-base leading-snug font-semibold text-ink [text-wrap:balance]">
                    <L v={term.name} marker={false} />
                  </h3>
                </div>
                <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                  <p className="t-num text-xs text-ink2">
                    {t('eras.span', { from: fmtDay(term.from), to: term.to ? fmtDay(term.to) : t('eras.today') })}
                  </p>
                  {term.evidence && <GazetteStamp docId={term.evidence.doc_id} number={term.evidence.number} page={term.evidence.page} />}
                </div>
                {outside ? (
                  <div className="text-sm">
                    <p className="font-semibold text-ink">{t('eras.notInRecord')}</p>
                    <p className="mt-1 text-xs text-ink2">{t('eras.recordStarts', { date: fmtDay(start) })}</p>
                  </div>
                ) : (
                  <ul className="flex flex-col gap-0.5 text-sm text-ink">
                    <li>
                      <span className="t-num font-semibold">{fmtInt(stats.fullLists)}</span> {t('word.lists', { count: stats.fullLists })}
                    </li>
                    <li>
                      <span className="t-num font-semibold">{fmtInt(stats.changes)}</span> {t('word.changes', { count: stats.changes })} <span className="text-ink2">{t('eras.applied', { n: fmtInt(stats.applied) })}</span>
                    </li>
                    {stats.start !== null && stats.end !== null && (
                      <li className="mt-1 text-ink2">
                        <Trans
                          t={t}
                          i18nKey="eras.range"
                          count={stats.start}
                          values={{ start: fmtInt(stats.start), end: fmtInt(stats.end) }}
                          components={{ 0: <span className="t-num font-semibold text-ink" />, 1: <span className="t-num font-semibold text-ink" /> }}
                        />
                      </li>
                    )}
                  </ul>
                )}
                {!outside && (
                  <div className="mt-auto flex flex-col gap-2 pt-2">
                    <div className="grid grid-cols-2 gap-2">
                      <Button variant="outline" size="sm" onClick={() => onAt(from)}>
                        {t('eras.atStart')}
                      </Button>
                      <Button variant="outline" size="sm" onClick={() => onAt(end)}>
                        {t('eras.atEnd')}
                      </Button>
                    </div>
                    <Button variant="outline" size="sm" className="w-full bg-bg3" disabled={!compare} onClick={() => compare && onCompare(compare[0], compare[1])}>
                      {t('eras.whatChangedTerm')} <ArrowRight aria-hidden />
                    </Button>
                  </div>
                )}
                <p className={`line-clamp-1 text-[11px] text-ink3 ${outside ? 'mt-auto' : ''}`} title={term.portrait ? creditLine(term.portrait) : undefined}>
                  {term.portrait ? t('eras.photo', { credit: creditLine(term.portrait) }) : creditLine(null)}
                </p>
              </li>
            )
          })}
        </ul>
      </PanArea>
    </section>
  )
}
