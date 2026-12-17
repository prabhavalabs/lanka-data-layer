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
import { Accordion, AccordionContent, AccordionItem, AccordionTrigger } from '@/components/ui/accordion'
import { NUMBER_RE, SINHALA, TAMIL, tidyNumber, useGazetteSearch } from '@/features/gazettes/state'
import { useLastSeen } from '@/features/gazettes/useLastSeen'
import { fmtDate, fmtInt } from '@/lib/format'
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
  const metaQ = useQuery(gazetteMetaQuery(s.search.type))
  const places = useQuery(gazettePlacesQuery()).data ?? []
  const query = useInfiniteQuery(gazetteSearchQuery(s.valid))
  const meta = metaQ.data
  const first = query.data?.pages[0]
  const loaded = useMemo(() => [first?.exact, ...(query.data?.pages ?? []).flatMap((p) => p.items)].filter((g): g is Gazette => !!g), [first, query.data])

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
    // "28/2026" is an Act's or a Bill's number: the extraordinary gazettes have none like it
    if (NUMBER_RE.test(typed)) s.set({ no: tidyNumber(typed), q: '', ...(/^\d{1,3}\s*\/\s*\d{4}$/.test(typed) && !s.typed ? { type: 'all' as const } : {}) }, { push: true })
    else s.set({ q: typed, no: '', in: s.search.in || (SINHALA.test(typed) ? 'si' : TAMIL.test(typed) ? 'ta' : '') }, { push: true })
  }

  // the one line under the title: what the archive holds of the type on screen
  const type = s.search.type
  const lead = meta
    ? type === 'extraordinary'
      ? t('hero.lead', { total: fmtInt(meta.total), from: fmtDate(meta.from, 'medium'), newest: fmtDate(meta.newest, 'medium') })
      : // i18n-used: gazettes:hero.leadBy.
        t(`hero.leadBy.${type}`, { total: fmtInt(meta.total), from: fmtDate(meta.from, 'medium'), newest: fmtDate(meta.newest, 'medium') })
    : type === 'extraordinary'
      ? t('hero.leadLoading')
      : t('hero.leadLoadingOther')
  const cov = meta?.text_coverage
  const coverage = (l: 'en' | 'si' | 'ta') => cov ? `${fmtInt(cov[l].searchable)} / ${fmtInt(cov[l].files)}` : '…'

  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-24 sm:px-8 sm:pt-32">
      {/* The gazettes name private individuals (land and title notices): keep this page out of
          search-engine indexes. nginx sends the same as X-Robots-Tag; React 19 hoists this to <head>. */}
      <meta name="robots" content="noindex, nofollow" />
      <header className="max-w-[78ch]">
        <Eyebrow>{t('hero.eyebrow')}</Eyebrow>
        <h1 className="t-h1 mt-5">
          {t('hero.title')}
          {meta?.sample && <SampleMark className="ml-3 align-middle" title={t('sample.note')} />}
        </h1>
        <p className="t-lead mt-4 min-h-[2lh]">{lead}</p>
        <p className="mt-2 text-[14px] leading-relaxed text-ink2">
          <Trans t={t} i18nKey="hero.official" components={{ 0: <a href={GOVERNMENT_PRINTER_URL} target="_blank" rel="noreferrer noopener" className="link-draw text-ink" /> }} />
        </p>
        {meta?.without_files != null && meta.without_files > 0 && (
          <p className="mt-2 text-sm text-ink2">{t('hero.withoutFiles', { n: fmtInt(meta.without_files) })}</p>
        )}
      </header>

      <div className="mt-8 space-y-3">
        <div className="grid min-w-0 items-center gap-2.5 md:grid-cols-[minmax(0,1fr)_auto]">
          <SearchBar value={s.search.q || s.search.no} onSubmit={submit} onClear={() => s.set({ q: '', no: '' }, { push: true })} />
          <Filters s={s} places={places} meta={meta} kindCounts={kindCounts} total={query.isPlaceholderData ? undefined : s.searching ? first?.total : meta?.total} />
        </div>
        <FilterChips chips={chips} onClear={s.clear} />
      </div>

      <Accordion type="single" collapsible className="mt-1">
        <AccordionItem value="help">
          <AccordionTrigger className="w-fit gap-2 text-ink2">{t('first.howTitle')}</AccordionTrigger>
          <AccordionContent className="max-w-[85ch] space-y-4">
            <FirstRun meta={meta} onPick={(patch) => s.set(patch, { push: true })} />
            <p className="mt-2 text-[13px] leading-relaxed text-ink3">{t('hero.coverage', { en: coverage('en'), si: coverage('si'), ta: coverage('ta'), restricted: meta ? fmtInt(meta.restricted_total) : '…' })}</p>
          </AccordionContent>
        </AccordionItem>
      </Accordion>

      <div className="mt-5">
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
      <GazetteDetail docId={s.doc} known={loaded.find((g) => g.doc_id === s.doc)} onClose={() => s.set({ doc: '' })} onOpen={(doc) => s.set({ doc }, { push: true })} />
    </div>
  )
}
