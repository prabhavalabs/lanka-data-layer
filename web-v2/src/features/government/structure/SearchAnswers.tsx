// "Who is responsible for X?" answered as sentences above the layouts, with History; and the no-match state with "Search every year".
import { useQuery } from '@tanstack/react-query'
import { useMemo, useState } from 'react'
import { entitySearchQuery, type EntityKind, type StructureInstitution, type StructurePortfolio } from '@/api/civic'
import { Button } from '@/components/ui/button'
import type { Theme } from '@/lib/hooks'
import { fmtInt } from '@/lib/format'
import { fmtDay, GazetteStamp, KindDot, Mark, StateBox } from '../shared'

const TOP = 3

type Hit = { portfolio: StructurePortfolio; institution: StructureInstitution }

/** Institutions on the day whose name contains the text, best first (earlier match, then shorter name). */
export function findInstitutions(all: StructurePortfolio[], q: string, kinds: EntityKind[]): Hit[] {
  const needle = q.trim().toLowerCase()
  if (needle.length < 2) return []
  const hits: (Hit & { at: number })[] = []
  for (const portfolio of all)
    for (const institution of portfolio.institutions) {
      const at = institution.text.toLowerCase().indexOf(needle)
      if (at >= 0 && (!kinds.length || kinds.includes(institution.kind))) hits.push({ portfolio, institution, at })
    }
  return hits.sort((a, b) => a.at - b.at || a.institution.text.length - b.institution.text.length)
}

export type SearchAnswersProps = {
  /** every ministry in force on the day */
  all: StructurePortfolio[]
  /** how many ministries the cards are showing (a ministry whose own name matches counts as an answer) */
  ministriesShown: number
  q: string
  kinds: EntityKind[]
  at: string
  theme: Theme
  onEntity(key: string): void
  onClearSearch(): void
  onClearFilters(): void
}

function EveryYear({ q, inView, theme, onEntity }: { q: string; inView: Set<string>; theme: Theme; onEntity(key: string): void }) {
  const hits = useQuery(entitySearchQuery(q.trim()))
  if (hits.isPending) return <p className="mt-3 text-sm text-ink2">Searching every year…</p>
  if (hits.isError) return <p className="mt-3 text-sm text-bad">The search could not be completed. Try again in a moment.</p>
  const list = hits.data.data
  if (!list.length) return <p className="mt-3 text-sm text-ink2">No institution in the record has a name like “{q.trim()}”.</p>
  return (
    <ul className="mt-3 divide-y divide-line rounded-xl border border-line bg-bg2 text-left">
      {list.map((h) => (
        <li key={h.entity_key} className="flex items-center justify-between gap-3 px-4 py-2.5">
          <div className="flex min-w-0 items-center gap-2 text-sm">
            <KindDot kind={h.kind} theme={theme} />
            <span className="min-w-0">
              <span className="font-medium text-ink">{h.name}</span>
              <span className="text-ink2">{inView.has(h.entity_key) ? ' is listed on this day' : ' is not listed on this day'}</span>
              {h.current && <span className="text-ink2">; now under the {h.current.portfolio_title}</span>}
            </span>
          </div>
          <Button type="button" variant="outline" size="sm" onClick={() => onEntity(h.entity_key)}>
            History
          </Button>
        </li>
      ))}
    </ul>
  )
}

export function SearchAnswers({ all, ministriesShown, q, kinds, at, theme, onEntity, onClearSearch, onClearFilters }: SearchAnswersProps) {
  const needle = q.trim()
  const [open, setOpen] = useState<{ q: string; every: boolean; more: boolean }>({ q: '', every: false, more: false })
  // the toggles belong to one query: a new query starts closed
  const state = open.q === needle ? open : { q: needle, every: false, more: false }
  const hits = useMemo(() => findInstitutions(all, q, kinds), [all, q, kinds])
  const inView = useMemo(() => new Set(all.flatMap((p) => p.institutions.map((i) => i.entity_key).filter((k): k is string => !!k))), [all])
  if (needle.length < 2) return null

  if (!hits.length) {
    if (ministriesShown > 0) return null
    return (
      <StateBox title={`Nothing matches “${needle}” on this day`}>
        <p>{kinds.length ? 'Nothing in the lists for this day matches, with these filters on. ' : ''}It may have had a different name then, or it may not have been listed.</p>
        <div className="mt-3 flex flex-wrap items-center justify-center gap-2">
          {!state.every && (
            <Button type="button" variant="outline" size="sm" onClick={() => setOpen({ ...state, every: true })}>
              Search every year
            </Button>
          )}
          <Button type="button" variant="ghost" size="sm" onClick={onClearSearch}>
            Clear search
          </Button>
          {kinds.length > 0 && (
            <Button type="button" variant="ghost" size="sm" onClick={onClearFilters}>
              Clear filters
            </Button>
          )}
        </div>
        {state.every && <EveryYear q={needle} inView={inView} theme={theme} onEntity={onEntity} />}
      </StateBox>
    )
  }

  const shown = state.more ? hits : hits.slice(0, TOP)
  const left = hits.length - shown.length
  return (
    <section aria-label="Search answers" className="rounded-xl border border-line bg-bg2" role="region">
      <p className="px-4 pt-3 text-sm font-semibold text-ink" role="status">
        {fmtInt(hits.length)} {hits.length === 1 ? 'institution matches' : 'institutions match'} “{needle}” on {fmtDay(at)}
      </p>
      <ul className="mt-1 divide-y divide-line">
        {shown.map(({ portfolio: p, institution: i }) => (
          <li key={`${p.portfolio_key}-${i.item_no}`} className="grid grid-cols-[1fr_auto] items-center gap-x-3 gap-y-1 px-4 py-2.5 max-sm:grid-cols-1">
            <p className="flex min-w-0 items-start gap-2 text-sm text-ink2">
              <span className="mt-1.5">
                <KindDot kind={i.kind} theme={theme} />
              </span>
              <span className="min-w-0">
                <span className="font-semibold text-ink">
                  <Mark text={i.text} q={q} />
                </span>{' '}
                is under the {p.title}.
              </span>
            </p>
            <div className="flex items-center gap-2 max-sm:pl-4">
              <GazetteStamp docId={i.doc_id ?? p.doc_id} page={i.page} />
              {i.entity_key && (
                <Button type="button" variant="outline" size="sm" onClick={() => onEntity(i.entity_key!)} aria-label={`${i.text}: history`}>
                  History
                </Button>
              )}
            </div>
          </li>
        ))}
      </ul>
      {hits.length > TOP && (
        <div className="border-t border-line px-2 py-1.5">
          <Button type="button" variant="ghost" size="sm" onClick={() => setOpen({ ...state, more: !state.more })}>
            {left > 0 ? `Show ${fmtInt(left)} more` : 'Show fewer'}
          </Button>
        </div>
      )}
    </section>
  )
}
