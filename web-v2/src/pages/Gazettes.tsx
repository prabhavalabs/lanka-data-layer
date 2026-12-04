import { useInfiniteQuery, useQuery } from '@tanstack/react-query'
import { useEffect, useMemo, useState } from 'react'
import { Trans, useTranslation } from 'react-i18next'
import { feedHref, feedPath, gazetteMetaQuery, gazetteNewestQuery, gazettePlacesQuery, gazetteSearchQuery, type Gazette } from '@/api/gazettes'
import { Eyebrow, SampleMark } from '@/components/common/bits'
import { FirstRun } from '@/features/gazettes/FirstRun'
import { FilterChips, Filters, useFilterChips } from '@/features/gazettes/Filters'
import { FollowDialog } from '@/features/gazettes/FollowDialog'
import { GazetteDetail } from '@/features/gazettes/GazetteDetail'
import { Results } from '@/features/gazettes/Results'
import { SearchBar } from '@/features/gazettes/SearchBar'
import { NUMBER_RE, SINHALA, TAMIL, tidyNumber, useGazetteSearch } from '@/features/gazettes/state'
import { useLastSeen } from '@/features/gazettes/useLastSeen'
import { fmtDate, fmtInt, fmtPct } from '@/lib/format'
import { GOVERNMENT_PRINTER_URL } from '@/lib/legal'

/** The feed of the search that is on screen, announced to browsers and feed readers that look for one. */
function useFeedDiscovery(href: string | null, title: string) {
  useEffect(() => {
    if (!href) return
    const link = document.createElement('link')
    link.rel = 'alternate'
    link.type = 'application/atom+xml'
    link.title = title
    link.href = href
    document.head.appendChild(link)
    return () => link.remove()
  }, [href, title])
}

export default function Gazettes() {
  const { t } = useTranslation('gazettes')
  const s = useGazetteSearch()
  const [following, setFollowing] = useState(false)
  const metaQ = useQuery(gazetteMetaQuery())
  const places = useQuery(gazettePlacesQuery()).data ?? []
  const query = useInfiniteQuery(gazetteSearchQuery(s.valid))
  const meta = metaQ.data
  const first = query.data?.pages[0]
  const loaded = useMemo(() => [first?.exact, ...(query.data?.pages.flatMap((p) => p.items) ?? [])].filter((g): g is Gazette => !!g), [first, query.data])

  const knownPlace = first?.place?.units[0]?.name_en
  const { chips, summary } = useFilterChips(s, places, knownPlace)

  // "new since your last visit": compared with the newest gazette of this exact search
  const feedKey = feedPath(s.search)
  const newest = useQuery(gazetteNewestQuery(s.valid, !!first && !first.sample)).data
  const { seen, isNew } = useLastSeen(feedKey, newest)

  useFeedDiscovery(s.searching && !query.isError ? feedHref(s.search) : null, t('follow.feedTitle', { search: summary.join(', ') }))

  // kind counts: this search's, else the whole archive's
  const kindCounts = useMemo(() => {
    const out: Record<string, number> = {}
    for (const k of meta?.kinds ?? []) out[k.id] = k.count
    if (s.searching && first) {
      for (const k of Object.keys(out)) out[k] = 0
      for (const k of first.facets.kind) out[k.id] = k.count
    }
    return out
  }, [meta, first, s.searching])

  const submit = (text: string) => {
    const typed = text.trim()
    if (NUMBER_RE.test(typed)) s.set({ no: tidyNumber(typed), q: '' }, { push: true })
    else s.set({ q: typed, no: '', in: s.search.in || (SINHALA.test(typed) ? 'si' : TAMIL.test(typed) ? 'ta' : '') }, { push: true })
  }

  const cov = meta?.text_coverage
  const pct = (l: 'en' | 'si' | 'ta') => (cov && cov[l].files > 0 ? fmtPct((100 * cov[l].searchable) / cov[l].files, 0) : '…')

  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-24 sm:px-8 sm:pt-32">
      <header className="max-w-[78ch]">
        <Eyebrow>{t('hero.eyebrow')}</Eyebrow>
        <h1 className="t-h1 mt-5">
          {t('hero.title')}
          {meta?.sample && <SampleMark className="ml-3 align-middle" title={t('sample.note')} />}
        </h1>
        <p className="t-lead mt-4">{meta ? t('hero.lead', { total: fmtInt(meta.total), from: fmtDate(meta.from, 'medium'), newest: fmtDate(meta.newest, 'medium') }) : t('hero.leadLoading')}</p>
        <p className="mt-2 text-[14px] leading-relaxed text-ink2">
          <Trans t={t} i18nKey="hero.official" components={{ 0: <a href={GOVERNMENT_PRINTER_URL} target="_blank" rel="noreferrer noopener" className="link-draw text-ink" /> }} />
        </p>
        <p className="mt-2 text-[13px] leading-relaxed text-ink3">{t('hero.coverage', { en: pct('en'), si: pct('si'), ta: pct('ta') })}</p>
      </header>

      <div className="mt-8 space-y-3">
        <div className="sticky top-[calc(var(--nav-h)+8px)] z-30 -mx-5 bg-bg px-5 py-2 sm:static sm:mx-0 sm:bg-transparent sm:p-0">
          <SearchBar value={s.search.q || s.search.no} onSubmit={submit} onClear={() => s.set({ q: '', no: '' }, { push: true })} />
        </div>
        <Filters s={s} places={places} meta={meta} kindCounts={kindCounts} />
        <FilterChips chips={chips} onClear={s.clear} />
      </div>

      <div className="mt-8 space-y-10">
        {!s.searching && <FirstRun meta={meta} onPick={(patch) => s.set(patch, { push: true })} />}
        <Results
          s={s}
          query={query}
          meta={meta}
          isNew={isNew}
          seen={seen}
          chips={chips}
          onOpen={(doc) => s.set({ doc }, { push: true })}
          onFollow={() => setFollowing(true)}
        />
      </div>

      <FollowDialog open={following} onOpenChange={setFollowing} params={s.search} summary={summary} newest={newest} />
      <GazetteDetail docId={s.doc} known={loaded.find((g) => g.doc_id === s.doc)} onClose={() => s.set({ doc: '' })} />
    </div>
  )
}
