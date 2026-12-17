import { Skeleton } from '@/components/ui/skeleton'
import type { UseQueryResult } from '@tanstack/react-query'
import { Rss } from 'lucide-react'
import { useMemo, useRef } from 'react'
import { useTranslation } from 'react-i18next'
import { ApiError } from '@/api/http'
import { isNoSuchPage, type GazetteMeta, type SearchPage, type Sampled } from '@/api/gazettes'
import { SampleMark, SwapLabel } from '@/components/common/bits'
import { Pager } from '@/components/common/Pager'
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
type Query = UseQueryResult<Sampled<SearchPage>, unknown>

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
  // the page on screen: while another page loads this is still the one before it (dimmed), so its own numbers are used
  const first = query.data
  const items = useMemo(() => {
    const exactId = first?.exact?.doc_id
    return (first?.items ?? []).filter((g) => g.doc_id !== exactId)
  }, [first])
  const words = !!s.search.q.trim()
  const busy = query.isFetching

  // a page change is a new page: go to the top of the results and put the focus on their heading, which says how
  // many there are and (through `gz-range`, a live region) which of them are on screen once they arrive
  const heading$ = useRef<HTMLHeadingElement>(null)
  const goToPage = (page: number) => {
    if (page !== s.page) s.set({ page }, { push: true })
    heading$.current?.focus({ preventScroll: true })
    heading$.current?.scrollIntoView({ block: 'start' })
  }

  const heading = useMemo(() => {
    if (!first) return ''
    const n = fmtInt(first.total)
    // "gazettes" for the gazettes, "documents" once Acts and Bills are in the search (the `context` picks `results.*_doc`)
    // i18n-used: gazettes:results.about_doc
    // i18n-used: gazettes:results.words_doc
    // i18n-used: gazettes:results.number_doc
    // i18n-used: gazettes:results.filtered_doc
    const context = s.search.type === 'extraordinary' || s.search.type === 'weekly' ? undefined : 'doc'
    if (!s.searching) return t('results.newest')
    if (first.total_is_estimate) return t('results.about', { count: first.total, n, context })
    if (words) return t('results.words', { count: first.total, n, q: s.search.q.trim(), context })
    if (s.search.no) return t('results.number', { count: first.total, n, no: s.search.no, context })
    return t('results.filtered', { count: first.total, n, context })
  }, [first, s.searching, s.search.q, s.search.no, s.search.type, words, t])

  /* ---------- the non-result states ---------- */
  if (s.invertedDates) return <StateBox title={t('date.inverted')} tone="bad" />
  if (s.tooLong) return <StateBox title={t('error.tooLong.title')}>{t('error.tooLong.body')}</StateBox>
  if (query.isError) {
    const e = query.error
    if (s.page > 1 && isNoSuchPage(e))
      return (
        <StateBox title={t('results.noPage.title', { page: fmtInt(s.page) })}>
          <p>{t('results.noPage.body')}</p>
          <Button asChild variant="outline" className="mt-4">
            <a
              href={s.pageHref(1)}
              onClick={(ev) => {
                if (ev.button !== 0 || ev.metaKey || ev.ctrlKey || ev.shiftKey || ev.altKey) return
                ev.preventDefault()
                s.set({ page: 1 })
              }}
            >
              {t('results.noPage.first')}
            </a>
          </Button>
        </StateBox>
      )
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
        <Skeleton className="h-5 w-48" />
        <ul className="mt-5">
          {Array.from({ length: 6 }, (_, i) => (
            <li key={i} className="border-t border-line py-5">
              <Skeleton className="h-4 w-24" />
              <Skeleton className="mt-3 h-5 w-[min(560px,90%)]" />
              <Skeleton className="mt-3 h-4 w-[min(680px,100%)]" />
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
  // which results these are: 101–120 on page 6 of pages of 20
  const offset = (first.page - 1) * first.page_size
  const range = first.items.length > 0 ? t('results.range', { from: fmtInt(offset + 1), to: fmtInt(offset + first.items.length), total: fmtInt(first.total) }) : ''
  const several = !query.isPlaceholderData && first.pages > 1

  return (
    <section aria-labelledby="gz-count" className={busy ? 'opacity-60 transition-opacity' : 'transition-opacity'} aria-busy={busy}>
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-3 border-t border-line pt-5">
        <div className="min-h-[3.125rem] min-w-0 [overflow-wrap:anywhere]">
          <h2
            id="gz-count"
            ref={heading$}
            tabIndex={-1}
            aria-live="polite"
            aria-atomic="true"
            aria-describedby={several ? 'gz-range' : undefined}
            className="scroll-mt-[calc(var(--nav-h)+96px)] text-[17px] font-semibold tracking-tight text-ink outline-none sm:scroll-mt-[calc(var(--nav-h)+24px)]"
          >
            {query.isPlaceholderData ? tc('loading') : heading}
            {first.sample && <SampleMark className="ml-2" title={t('sample.note')} />}
          </h2>
          {several && (
            <p id="gz-range" aria-live="polite" aria-atomic="true" className="mt-1 text-[13px] text-ink2 tabular-nums">
              {range}
            </p>
          )}
          {!query.isPlaceholderData && newCount > 0 && seen && <p className="mt-1 text-[13px] text-brand-ink">{t('results.newSince', { count: newCount, n: fmtInt(newCount), date: fmtDate(seen, 'medium') })}</p>}
        </div>
        <Button variant="outline" onClick={onFollow} className="h-auto min-h-11 w-full whitespace-normal sm:min-h-9 sm:w-auto">
          <Rss aria-hidden />
          <SwapLabel on={s.searching} off={t('follow.buttonAll')} onLabel={t('follow.button')} />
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
                      <Button variant="inline" key={c.id} type="button" onClick={c.onRemove} className="pressable inline-flex min-h-8 items-center rounded-full border border-line2 bg-bg3 px-2.5 text-[12.5px] text-ink hover:border-ink3" aria-label={t('chips.remove', { name: c.label })}>
                        {c.label} ✕
                      </Button>
                    ))}
                  </span>
                </li>
              )}
              {s.search.type === 'extraordinary' && <li>{t('empty.land')}</li>}
              {s.search.type !== 'all' && (
                <li>
                  {t('empty.notHere')}{' '}
                  <Button variant="inline" type="button" onClick={() => s.set({ type: 'all', kind: [] }, { push: true })} className="link-draw pressable text-ink">
                    {t('empty.allTypes')}
                  </Button>
                </li>
              )}
            </ul>
          )}
        </div>
      ) : (
        <ol key={first.page} className="results-page mt-4">
          {first.exact && <ResultRow g={first.exact} words={words} isNew={isNew(first.exact.issued_on)} onOpen={onOpen} showType={s.search.type === 'all'} lead={t('results.exact', { number: first.exact.number ?? '' })} className="border-t-0 pt-3" />}
          {items.map((g) => (
            <ResultRow key={g.doc_id} g={g} words={words} showType={s.search.type === 'all'} isNew={isNew(g.issued_on)} onOpen={onOpen} />
          ))}
        </ol>
      )}

      {first.total > 0 && first.pages > 1 && (
        <div className="flex flex-col items-center gap-3 border-t border-line pt-6">
          <Pager page={first.page} pages={first.pages} hrefFor={s.pageHref} onPageChange={goToPage} />
          {!query.isPlaceholderData && <p className="text-center text-[13px] text-ink3 tabular-nums">{range}</p>}
          {first.pages_capped && (
            <p className="max-w-[60ch] text-center text-[13px] leading-relaxed text-ink2">
              {t('results.capped', { shown: fmtInt(first.pages * first.page_size), total: fmtInt(first.total) })}
            </p>
          )}
        </div>
      )}
    </section>
  )
}
