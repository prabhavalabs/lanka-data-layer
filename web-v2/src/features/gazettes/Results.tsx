import type { UseInfiniteQueryResult, InfiniteData } from '@tanstack/react-query'
import { Loader2, Rss } from 'lucide-react'
import { useEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ApiError } from '@/api/http'
import type { GazetteMeta, SearchPage, Sampled } from '@/api/gazettes'
import { SampleMark } from '@/components/common/bits'
import { Button } from '@/components/ui/button'
import { fmtDate, fmtInt } from '@/lib/format'
import { ARCHIVE_URL } from '@/lib/legal'
import { StateBox } from '../government/shared'
import { PrivacyLine } from './PrivacyNote'
import { ResultRow } from './ResultRow'
import { NATIVE } from './FileLinks'
import type { useGazetteSearch } from './state'
import { NUMBER_RE } from './state'

type S = ReturnType<typeof useGazetteSearch>
type Query = UseInfiniteQueryResult<InfiniteData<Sampled<SearchPage>>, unknown>

export type ResultsProps = {
  s: S
  query: Query
  meta?: GazetteMeta
  /** newest `issued_on` the reader had seen before this visit */
  isNew: (issuedOn: string) => boolean
  seen: string | null
  /** the filter chips, so "no results" can offer to remove them */
  chips: { id: string; label: string; onRemove: () => void }[]
  onOpen: (docId: string) => void
  onFollow: () => void
}

const SCRIPT_LANG = { sinh: 'si', taml: 'ta' } as const

export function Results({ s, query, meta, isNew, seen, chips, onOpen, onFollow }: ResultsProps) {
  const { t } = useTranslation('gazettes')
  const { t: tc } = useTranslation()
  const pages = query.data?.pages
  const first = pages?.[0]
  const items = useMemo(() => {
    const exactId = first?.exact?.doc_id
    return (pages?.flatMap((p) => p.items) ?? []).filter((g) => g.doc_id !== exactId)
  }, [pages, first])
  const words = !!s.search.q.trim()
  const loadedCount = items.length + (first?.exact ? 1 : 0)
  const busy = query.isFetching && !query.isFetchingNextPage

  // focus the first new row's title once "Show more" has brought rows in
  const before = useRef<number | null>(null)
  const [announce, setAnnounce] = useState('')
  useEffect(() => {
    if (before.current === null || query.isFetchingNextPage || loadedCount <= before.current) return
    const target = items[before.current - (first?.exact ? 1 : 0)]
    document.querySelector<HTMLElement>(`#gz-${CSS.escape(target?.doc_id ?? '')} [data-row-title]`)?.focus()
    setAnnounce(t('results.loaded', { count: loadedCount - before.current, n: fmtInt(loadedCount - before.current) }))
    before.current = null
  }, [loadedCount, query.isFetchingNextPage, items, first, t])

  const heading = useMemo(() => {
    if (!first) return ''
    const n = fmtInt(first.total)
    if (!s.searching) return t('results.newest')
    if (first.total_is_estimate) return t('results.about', { count: first.total, n })
    if (words) return t('results.words', { count: first.total, n, q: s.search.q.trim() })
    if (s.search.no) return t('results.number', { count: first.total, n, no: s.search.no })
    return t('results.filtered', { count: first.total, n })
  }, [first, s.searching, s.search.q, s.search.no, words, t])

  /* ---------- the non-result states ---------- */
  if (s.invertedDates) return <StateBox title={t('date.inverted')} tone="bad" />
  if (s.tooLong) return <StateBox title={t('error.tooLong.title')}>{t('error.tooLong.body')}</StateBox>
  if (query.isError) {
    const e = query.error
    if (e instanceof ApiError && e.status === 404)
      return (
        <StateBox title={t('error.off.title')}>
          <p>{t('error.off.body')}</p>
          <Button asChild variant="outline" className="mt-4">
            <a href={ARCHIVE_URL} target="_blank" rel="noreferrer noopener">
              {t('error.off.archive')}
            </a>
          </Button>
        </StateBox>
      )
    return (
      <StateBox title={t('error.title')} tone="bad">
        <p>{t('error.body')}</p>
        <Button variant="outline" className="mt-4" onClick={() => void query.refetch()}>
          {tc('retry')}
        </Button>
      </StateBox>
    )
  }
  if (query.isPending) {
    return (
      <div aria-busy="true" aria-label={tc('loading')}>
        <div className="skeleton h-5 w-48" />
        <ul className="mt-5">
          {Array.from({ length: 6 }, (_, i) => (
            <li key={i} className="border-t border-line py-5">
              <div className="skeleton h-4 w-24" />
              <div className="skeleton mt-3 h-5 w-[min(560px,90%)]" />
              <div className="skeleton mt-3 h-4 w-[min(680px,100%)]" />
            </li>
          ))}
        </ul>
      </div>
    )
  }
  if (!first) return null

  const newCount = seen ? items.filter((g) => isNew(g.issued_on)).length : 0
  const script = SCRIPT_LANG[first.detected.script as keyof typeof SCRIPT_LANG]
  const cov = script ? meta?.text_coverage[script] : undefined
  const thin = script && cov && cov.files > 0 && cov.searchable / cov.files < 0.9
  const numberMissing = first.detected.number && first.total === 0 && !first.exact

  return (
    <section aria-labelledby="gz-count" className={busy ? 'opacity-60 transition-opacity' : 'transition-opacity'} aria-busy={busy}>
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-3 border-t border-line pt-5">
        <div className="min-w-0">
          <h2 id="gz-count" aria-live="polite" aria-atomic="true" className="text-[17px] font-semibold tracking-tight text-ink">
            {heading}
            {first.sample && <SampleMark className="ml-2" title={t('sample.note')} />}
          </h2>
          {newCount > 0 && seen && <p className="mt-1 text-[13px] text-brand-ink">{t('results.newSince', { count: newCount, n: fmtInt(newCount), date: fmtDate(seen, 'medium') })}</p>}
        </div>
        <Button variant="outline" onClick={onFollow} className="h-11 w-full sm:h-9 sm:w-auto">
          <Rss aria-hidden /> {s.searching ? t('follow.button') : t('follow.buttonAll')}
        </Button>
      </div>

      <div className="mt-3 space-y-2">
        {words && <PrivacyLine count={first.restricted_in_scope} />}
        {thin && (
          <p className="text-[13px] leading-relaxed text-ink2">
            {t('coverage.thin', { language: NATIVE[script], n: fmtInt(cov.searchable), total: fmtInt(cov.files) })}
          </p>
        )}
      </div>
      <p className="sr-only" aria-live="polite">
        {announce}
      </p>

      {first.total === 0 ? (
        <div className="mt-5 rounded-2xl border border-dashed border-line2 bg-bg2 p-6 sm:p-8">
          <p className="text-[16px] font-semibold text-ink">{numberMissing ? t('empty.noNumber', { no: first.detected.number }) : t('empty.title')}</p>
          {numberMissing ? (
            <>
              <p className="mt-2 text-[13.5px] text-ink2">{t('empty.noNumberBody')}</p>
              {NUMBER_RE.test(first.detected.number ?? '') && (
                <Button variant="outline" className="mt-4" onClick={() => s.set({ no: '', q: first.detected.number!.split('/')[0] }, { push: true })}>
                  {t('empty.searchPrefix', { prefix: first.detected.number!.split('/')[0] })}
                </Button>
              )}
            </>
          ) : (
            <ul className="mt-3 list-disc space-y-1.5 pl-5 text-[13.5px] leading-relaxed text-ink2">
              <li>{t('empty.spelling')}</li>
              <li>{t('empty.english')}</li>
              {chips.length > 0 && (
                <li>
                  {t('empty.remove')}{' '}
                  <span className="inline-flex flex-wrap gap-1.5 align-middle">
                    {chips.map((c) => (
                      <button key={c.id} type="button" onClick={c.onRemove} className="pressable inline-flex min-h-8 items-center rounded-full border border-line2 bg-bg3 px-2.5 text-[12.5px] text-ink hover:border-ink3" aria-label={t('chips.remove', { name: c.label })}>
                        {c.label} ✕
                      </button>
                    ))}
                  </span>
                </li>
              )}
              <li>{t('empty.land')}</li>
              <li>{t('empty.notHere')}</li>
            </ul>
          )}
        </div>
      ) : (
        <ol className="mt-4">
          {first.exact && <ResultRow g={first.exact} words={words} isNew={isNew(first.exact.issued_on)} onOpen={onOpen} lead={t('results.exact', { number: first.exact.number })} className="border-t-0 pt-3" />}
          {items.map((g) => (
            <ResultRow key={g.doc_id} g={g} words={words} isNew={isNew(g.issued_on)} onOpen={onOpen} />
          ))}
        </ol>
      )}

      {first.total > 0 && (
        <div className="flex flex-col items-center gap-2 border-t border-line pt-6">
          {query.hasNextPage && (
            <Button
              variant="outline"
              size="lg"
              disabled={query.isFetchingNextPage}
              onClick={() => {
                before.current = loadedCount
                void query.fetchNextPage()
              }}
            >
              {query.isFetchingNextPage ? <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden /> : null}
              {query.isFetchingNextPage ? tc('loading') : t('results.more', { count: 20 })}
            </Button>
          )}
          <p className="text-[13px] text-ink3">{t('results.showing', { shown: fmtInt(loadedCount), total: fmtInt(first.total) })}</p>
        </div>
      )}
    </section>
  )
}
