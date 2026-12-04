// "What did each president change?": one equal-height card per president since 1978 (design spec 8.2).
import { ArrowRight } from 'lucide-react'
import { useMemo } from 'react'
import type { Instrument } from '@/api/civic'
import { Button } from '@/components/ui/button'
import { PanArea } from '@/components/ui/pan-area'
import { PresidentAvatar } from '../PresidentAvatar'
import { creditLine, fmtDay, GazetteStamp, Question, type MergedTerm } from '../shared'
import { dayBefore, plural, recordStart, termCompare, termStats } from './stats'

type Props = {
  instruments: Instrument[]
  terms: MergedTerm[]
  today: string
  onAt(iso: string): void
  onCompare(from: string, to: string): void
}

export function EraCards({ instruments, terms, today, onAt, onCompare }: Props) {
  const start = useMemo(() => recordStart(instruments), [instruments])
  const newest = useMemo(() => [...terms].sort((a, b) => b.from.localeCompare(a.from)), [terms])
  if (!newest.length) return null

  return (
    <section aria-labelledby="eras-h" className="flex flex-col gap-4">
      <Question id="eras-h" title="What did each president change?" note="Newest first. Earlier terms are listed, but their gazettes are not in the record yet." />
      <PanArea label="Presidents since 1978" viewportClassName="max-sm:snap-x max-sm:snap-proximity" className="-mx-5 sm:-mx-8" fadeSize={32}>
        <ul className="grid grid-flow-col auto-cols-[min(82vw,320px)] items-stretch gap-4 px-5 py-1 sm:auto-cols-[264px] sm:px-8">
          {newest.map((t) => {
            const stats = termStats(t, instruments)
            const outside = stats.gazettes === 0 || (t.to !== null && start !== null && t.to <= start)
            const compare = termCompare(t, instruments)
            const from = start && t.from < start ? start : t.from
            const end = t.to ? dayBefore(t.to) : today
            return (
              <li
                key={t.person_key}
                id={`era-${t.person_key}`}
                tabIndex={-1}
                className="flex scroll-mt-32 flex-col gap-3 rounded-xl border border-line bg-bg2 p-4 outline-none max-sm:snap-start data-[flash=true]:ring-2 data-[flash=true]:ring-brand"
              >
                <div className="flex items-center gap-3">
                  <PresidentAvatar person={t} size={56} />
                  <h3 className="min-h-[2.75rem] min-w-0 flex-1 text-base leading-snug font-semibold text-ink [text-wrap:balance]">{t.name}</h3>
                </div>
                <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                  <p className="t-num text-xs text-ink2">
                    {fmtDay(t.from)} to {t.to ? fmtDay(t.to) : 'today'}
                  </p>
                  {t.evidence && <GazetteStamp docId={t.evidence.doc_id} number={t.evidence.number} page={t.evidence.page} />}
                </div>
                {outside ? (
                  <div className="text-sm">
                    <p className="font-semibold text-ink">Not in the record yet</p>
                    <p className="mt-1 text-xs text-ink2">The record starts on {fmtDay(start)}.</p>
                  </div>
                ) : (
                  <ul className="flex flex-col gap-0.5 text-sm text-ink">
                    <li>
                      <span className="t-num font-semibold">{stats.fullLists}</span> full {stats.fullLists === 1 ? 'list' : 'lists'}
                    </li>
                    <li>
                      <span className="t-num font-semibold">{stats.changes}</span> {stats.changes === 1 ? 'change' : 'changes'} <span className="text-ink2">({stats.applied} applied)</span>
                    </li>
                    {stats.start !== null && stats.end !== null && (
                      <li className="mt-1 text-ink2">
                        Started with <span className="t-num font-semibold text-ink">{plural(stats.start, 'ministry', 'ministries')}</span>, ended with <span className="t-num font-semibold text-ink">{stats.end}</span>
                      </li>
                    )}
                  </ul>
                )}
                {!outside && (
                  <div className="mt-auto flex flex-col gap-2 pt-2">
                    <div className="grid grid-cols-2 gap-2">
                      <Button variant="outline" size="sm" onClick={() => onAt(from)}>
                        At the start
                      </Button>
                      <Button variant="outline" size="sm" onClick={() => onAt(end)}>
                        At the end
                      </Button>
                    </div>
                    <Button variant="outline" size="sm" className="w-full bg-bg3" disabled={!compare} onClick={() => compare && onCompare(compare[0], compare[1])}>
                      What changed in this term <ArrowRight aria-hidden />
                    </Button>
                  </div>
                )}
                <p className={`line-clamp-1 text-[11px] text-ink3 ${outside ? 'mt-auto' : ''}`} title={t.portrait ? creditLine(t.portrait) : undefined}>
                  {t.portrait ? `Photo: ${creditLine(t.portrait)}` : creditLine(null)}
                </p>
              </li>
            )
          })}
        </ul>
      </PanArea>
    </section>
  )
}
