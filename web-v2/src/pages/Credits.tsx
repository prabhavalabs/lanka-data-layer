import { useQuery } from '@tanstack/react-query'
import { Archive, Building2, Fingerprint, Globe2, Landmark, Map as MapIcon, Package, ScrollText, Search, ShieldCheck, Users, X, Image as ImageIcon, type LucideIcon } from 'lucide-react'
import { useDeferredValue, useEffect, useMemo, useState, type ReactElement, type ReactNode } from 'react'
import { Trans, useTranslation } from 'react-i18next'
import { Link, useLocation } from 'react-router'
import { Eyebrow } from '@/components/common/bits'
import { Accordion, AccordionContent, AccordionItem, AccordionTrigger } from '@/components/ui/accordion'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { CC_BY_4, HOSTING, MAPS, OFFICIAL_EXTRA, SOFTWARE_EXTRA, type StaticEntry } from '@/data/credits-static'
import { EntryCard, LevelGrid, LicenceLink, Section, StatusBadge } from '@/features/credits/parts'
import { licenceLabel, matches, PACKAGES, publishedQuery, statusLabel, STATUS_VARIANT, viewSources, type CategoryId, type SourceView } from '@/features/credits/model'
import { Portraits, usePortraitRows } from '@/features/credits/Portraits'
import { LegalLanguageNotice } from '@/features/i18n/LegalLanguageNotice'
import { fmtDate, fmtInt } from '@/lib/format'
import { ARCHIVE_URL, CORRECTION_URL, GOVERNMENT_PRINTER_URL, LEGAL_UPDATED, OPERATOR } from '@/lib/legal'
import { cn } from '@/lib/utils'

type TabId = 'all' | CategoryId | 'portraits' | 'maps' | 'software' | 'hosting'
const TABS: { id: TabId; Icon: LucideIcon }[] = [
  { id: 'all', Icon: Users },
  { id: 'official', Icon: Landmark },
  { id: 'international', Icon: Globe2 },
  { id: 'community', Icon: Users },
  { id: 'portraits', Icon: ImageIcon },
  { id: 'maps', Icon: MapIcon },
  { id: 'software', Icon: Package },
  { id: 'hosting', Icon: Archive },
]

/** The prose of a hand-written entry (what we use it for, the licence line, the note, the link text) in the reader's language. */
function useStaticText() {
  const { t } = useTranslation('credits')
  return (e: StaticEntry) => ({
    what: t(`static.${e.id as 'maplibre'}.what`),
    licence: e.prose.licence ? t(`static.${e.id as 'govt-printer'}.licence`) : e.licence.label,
    note: e.prose.note ? t(`static.${e.id as 'govt-printer'}.note`) : undefined,
    link: e.prose.link ? t(`static.${e.id as 'ldl'}.link`) : e.link.label,
  })
}

function StaticCard({ e }: { e: StaticEntry }) {
  const text = useStaticText()(e)
  return <EntryCard name={e.name} what={text.what} licence={<LicenceLink label={text.licence} url={e.licence.url} />} attribution={e.attribution} link={{ label: text.link, href: e.link.href }} note={text.note} />
}

function SourceCard({ s }: { s: SourceView }) {
  const { t } = useTranslation('credits')
  const variant = STATUS_VARIANT[s.licence.status] ?? 'neutral'
  const unstated = s.licence.id.includes('lk-gov-unstated')
  return (
    <EntryCard
      name={s.publisher}
      badge={s.inUse ? <StatusBadge variant="brand">{t('badge.inUse')}</StatusBadge> : <StatusBadge variant="outline">{t('badge.planned')}</StatusBadge>}
      what={s.title}
      datasets={s.published}
      licence={
        <>
          <StatusBadge variant={variant}>{statusLabel(s.licence.status)}</StatusBadge>
          {unstated ? (
            <Link to="/terms#licensing" className="link-draw font-medium">
              {licenceLabel(s.licence.id)}
            </Link>
          ) : (
            <LicenceLink label={licenceLabel(s.licence.id)} url={s.licence.url} />
          )}
        </>
      }
      attribution={s.licence.attribution}
      link={{ label: new URL(s.homepage).host.replace(/^www\./, ''), href: s.homepage }}
    />
  )
}

const EXTERNAL = 'link-draw text-ink'
const TRANSPARENCY: { Icon: LucideIcon; key: 'collect' | 'stored' | 'verify' | 'official' | 'takedown'; links?: ReactElement[] }[] = [
  { Icon: ScrollText, key: 'collect' },
  { Icon: Building2, key: 'stored', links: [<a key="1" href={ARCHIVE_URL} className={EXTERNAL} target="_blank" rel="noreferrer noopener" />] },
  { Icon: Fingerprint, key: 'verify' },
  { Icon: Archive, key: 'official', links: [<a key="1" href={GOVERNMENT_PRINTER_URL} className={EXTERNAL} target="_blank" rel="noreferrer noopener" />] },
  { Icon: ShieldCheck, key: 'takedown', links: [<Link key="1" to="/terms#takedown" className={EXTERNAL} />] },
]

function Transparency() {
  const { t } = useTranslation('credits')
  return (
    <section id="transparency" aria-labelledby="transparency-h" className="scroll-mt-28 border-t border-line pt-14 pb-4 sm:pt-16">
      <div className="mb-6 max-w-[68ch]">
        <Eyebrow>{t('transparency.eyebrow')}</Eyebrow>
        <h2 id="transparency-h" className="t-h2 mt-4">
          {t('transparency.title')}
        </h2>
      </div>
      <LevelGrid>
        {TRANSPARENCY.map(({ Icon, key, links }) => (
          <div key={key} className="surface h-full p-5">
            <span className="grid size-9 place-items-center rounded-lg bg-bg3 text-ink2">
              <Icon className="size-4.5" aria-hidden />
            </span>
            <h3 className="mt-4 text-[15px] font-semibold">{t(`transparency.${key}.title`)}</h3>
            <p className="mt-2 text-[13.5px] leading-relaxed text-ink2">
              {links ? <Trans t={t} i18nKey={`transparency.${key}.body` as 'transparency.stored.body'} components={{ 1: links[0] }} /> : t(`transparency.${key}.body`)}
            </p>
          </div>
        ))}
      </LevelGrid>
    </section>
  )
}

function SoftwareSection({ q }: { q: string }) {
  const { t } = useTranslation('credits')
  const { t: tc } = useTranslation()
  const text = useStaticText()
  const extra = SOFTWARE_EXTRA.filter((e) => matches(q, e.name, text(e).what, e.licence.label))
  const pk = PACKAGES.filter((p) => matches(q, p.name, p.license, p.scope === 'font' ? 'font' : p.scope === 'tool' ? 'build tool' : 'library'))
  const groups = [
    { id: 'fonts', title: t('software.fonts'), note: t('software.fontsNote'), note2: t('software.fontsLazy'), rows: pk.filter((p) => p.scope === 'font') },
    { id: 'libraries', title: t('software.libraries'), note: t('software.librariesNote'), note2: '', rows: pk.filter((p) => p.scope === 'library') },
    { id: 'tools', title: t('software.tools'), note: t('software.toolsNote'), note2: '', rows: pk.filter((p) => p.scope === 'tool') },
  ].filter((g) => g.rows.length)
  const [open, setOpen] = useState<string[]>(['fonts', 'libraries'])
  return (
    <div className="space-y-6">
      {extra.length > 0 && (
        <LevelGrid>
          {extra.map((e) => (
            <StaticCard key={e.id} e={e} />
          ))}
        </LevelGrid>
      )}
      {groups.length > 0 && (
        <Accordion type="multiple" value={q ? groups.map((g) => g.id) : open} onValueChange={setOpen} className="surface px-5">
          {groups.map((g) => (
            <AccordionItem key={g.id} value={g.id} className="border-line">
              <AccordionTrigger className="text-[15px] font-semibold">
                <span className="flex flex-wrap items-baseline gap-x-3 gap-y-0.5">
                  {g.title}
                  <span className="t-num font-mono text-[12px] font-normal text-ink3">{g.rows.length}</span>
                </span>
              </AccordionTrigger>
              <AccordionContent>
                <p className="mb-3 text-[13px] text-ink3">
                  {g.note}
                  {g.note2 && ` ${g.note2}`}
                </p>
                <LevelGrid>
                  {g.rows.map((p) => (
                    <div key={p.name} className="flex h-full flex-wrap items-center justify-between gap-x-3 gap-y-1 rounded-lg border border-line bg-bg px-3 py-2.5">
                      <a href={p.homepage} target="_blank" rel="noreferrer noopener" className="link-draw min-w-0 text-[13px] font-medium text-ink [overflow-wrap:anywhere]">
                        {p.name}
                        <span className="sr-only"> {tc('opensInNewTab')}</span>
                      </a>
                      <span className="flex shrink-0 items-center gap-2 font-mono text-[11px] text-ink3">
                        <span>{p.version}</span>
                        <Badge variant="mono">{p.license ?? t('software.seePackage')}</Badge>
                      </span>
                    </div>
                  ))}
                </LevelGrid>
              </AccordionContent>
            </AccordionItem>
          ))}
        </Accordion>
      )}
      <p className="text-[13px] leading-relaxed text-ink3">
        <Trans t={t} i18nKey="software.footnote" components={{ 1: <code className="font-mono text-[12px] text-ink2" /> }} />
      </p>
    </div>
  )
}

export default function Credits() {
  const { hash } = useLocation()
  const [q, setQ] = useState('')
  const [tab, setTab] = useState<TabId>('all')
  const [planned, setPlanned] = useState(false)
  const dq = useDeferredValue(q.trim())
  const published = useQuery(publishedQuery())
  const portraits = usePortraitRows()
  const { t } = useTranslation('credits')
  const staticText = useStaticText()

  // the page loads lazily and its sections only exist once the data is in: scroll to a #section after that
  useEffect(() => {
    const id = hash.slice(1)
    const found = TABS.find((x) => x.id === id)
    if (found) setTab(found.id)
    if (id) requestAnimationFrame(() => document.getElementById(id)?.scrollIntoView())
  }, [hash])

  const all = useMemo(() => viewSources(published.data ?? null), [published.data])
  const bySearch = (s: SourceView) => matches(dq, s.publisher, s.title, s.licence.attribution, licenceLabel(s.licence.id), s.published.map((d) => d.title).join(' '))
  const visible = all.filter((s) => (planned || s.inUse) && bySearch(s))
  const inUseCount = all.filter((s) => s.inUse).length
  const plannedCount = all.length - inUseCount
  const cat = (c: CategoryId) => visible.filter((s) => s.category === c)
  const staticFilter = (list: StaticEntry[]) => list.filter((e) => matches(dq, e.name, staticText(e).what, e.attribution, staticText(e).licence))

  const official = [...staticFilter(OFFICIAL_EXTRA).map((e) => <StaticCard key={e.id} e={e} />), ...cat('official').map((s) => <SourceCard key={s.id} s={s} />)]
  const intl = cat('international').map((s) => <SourceCard key={s.id} s={s} />)
  const community = cat('community').map((s) => <SourceCard key={s.id} s={s} />)
  const maps = staticFilter(MAPS).map((e) => <StaticCard key={e.id} e={e} />)
  const hosting = staticFilter(HOSTING).map((e) => <StaticCard key={e.id} e={e} />)
  const portraitCount = portraits.rows.filter((r) => matches(dq, r.name, r.portrait.artist, r.portrait.licence)).length
  const softwareCount = PACKAGES.filter((p) => matches(dq, p.name, p.license)).length + SOFTWARE_EXTRA.filter((e) => matches(dq, e.name, staticText(e).what)).length

  const counts: Record<Exclude<TabId, 'all'>, number> = { official: official.length, international: intl.length, community: community.length, portraits: portraitCount, maps: maps.length, software: softwareCount, hosting: hosting.length }
  const total = Object.values(counts).reduce((a, b) => a + b, 0)

  const section = (id: Exclude<TabId, 'all'>, count: number, children: ReactNode) => (
    <Section id={id} title={t(`sections.${id as 'maps'}.title`)} count={count} intro={t(`sections.${id as 'maps'}.intro`)}>
      {children}
    </Section>
  )
  const grid = (items: ReactNode[]) => (items.length ? <LevelGrid>{items}</LevelGrid> : null)
  const sections: Record<Exclude<TabId, 'all'>, ReactNode> = {
    official: section('official', counts.official, grid(official)),
    international: section('international', counts.international, grid(intl)),
    community: section('community', counts.community, grid(community)),
    portraits: section('portraits', portraitCount, <Portraits q={dq} {...portraits} />),
    maps: section('maps', counts.maps, grid(maps)),
    software: section('software', softwareCount, <SoftwareSection q={dq} />),
    hosting: section('hosting', counts.hosting, grid(hosting)),
  }
  const order: Exclude<TabId, 'all'>[] = ['official', 'international', 'community', 'portraits', 'maps', 'software', 'hosting']
  const idsOf = (id: TabId): Exclude<TabId, 'all'>[] => (id === 'all' ? order : [id])
  const present = (id: Exclude<TabId, 'all'>) => counts[id] > 0 || (id === 'portraits' && !dq)

  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-10 sm:px-8 sm:pt-32">
      <header className="grid grid-cols-1 gap-10 pb-10 lg:grid-cols-[1.15fr_1fr] lg:items-stretch">
        <div>
          <Eyebrow>{t('header.eyebrow')}</Eyebrow>
          <h1 className="t-h1 mt-5">{t('header.title')}</h1>
          <LegalLanguageNotice className="mt-6 max-w-[58ch]" />
          <p className="t-lead mt-5 max-w-[58ch]">{t('header.lead')}</p>
          <p className="mt-4 max-w-[58ch] text-[14.5px] leading-relaxed text-ink2">
            <Trans t={t} i18nKey="header.howToRead" components={{ 1: <Link to="/terms" className="link-draw text-ink" /> }} />
          </p>
          <p className="mt-3 max-w-[58ch] text-[14.5px] leading-relaxed text-ink2">
            <Trans t={t} i18nKey="header.translationNote" components={{ 1: <a href={CORRECTION_URL} className="link-draw text-ink" target="_blank" rel="noreferrer noopener" /> }} />
          </p>
        </div>
        <dl className="grid grid-cols-2 gap-px overflow-hidden rounded-2xl border border-line bg-line lg:h-full lg:grid-rows-2">
          {[
            [t('header.stats.sources'), fmtInt(inUseCount)],
            [t('header.stats.portraits'), portraits.loading ? '…' : fmtInt(portraits.rows.length)],
            [t('header.stats.packages'), fmtInt(PACKAGES.length)],
            [t('header.stats.updated'), fmtDate(LEGAL_UPDATED)],
          ].map(([k, v]) => (
            <div key={k} className="flex flex-col justify-between gap-4 bg-bg2 p-5">
              <dt className="text-[12.5px] text-ink3">{k}</dt>
              <dd className="t-num text-[clamp(1.4rem,1rem+1.4vw,2.2rem)] leading-none font-semibold tracking-[-0.03em] text-ink">{v}</dd>
            </div>
          ))}
        </dl>
      </header>

      <Tabs value={tab} onValueChange={(v) => setTab(v as TabId)} className="gap-0">
        <div className="z-30 lg:sticky lg:top-[58px] -mx-5 border-y border-line bg-bg px-5 py-3 sm:-mx-8 sm:px-8" role="search" aria-label={t('filter.label')}>
          <div className="flex flex-col gap-3 lg:flex-row lg:items-center lg:justify-between">
            <div className="-mx-1 overflow-x-auto px-1 pb-0.5 [scrollbar-width:none] lg:mx-0 lg:overflow-visible lg:px-0 lg:pb-0">
              <TabsList aria-label={t('filter.category')} className="h-auto min-w-max flex-nowrap">
                {TABS.map(({ id, Icon }) => (
                  <TabsTrigger key={id} value={id} className="h-8 focus-visible:ring-[3px] focus-visible:ring-ring/50">
                    <Icon aria-hidden />
                    {t(`tabs.${id}`)}
                    {id !== 'all' && <span className="t-num font-mono text-[10.5px] text-ink3">{counts[id]}</span>}
                  </TabsTrigger>
                ))}
              </TabsList>
            </div>
            <div className="flex flex-wrap items-center gap-x-5 gap-y-3">
              <div className="relative w-full min-w-0 sm:w-64">
                <label htmlFor="credits-q" className="sr-only">
                  {t('filter.searchLabel')}
                </label>
                <Search className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-ink3" aria-hidden />
                <Input id="credits-q" type="search" value={q} onChange={(e) => setQ(e.target.value)} onKeyDown={(e) => e.key === 'Escape' && setQ('')} placeholder={t('filter.searchPlaceholder')} autoComplete="off" className="pr-9 pl-9 [&::-webkit-search-cancel-button]:hidden" />
                {q && (
                  <button type="button" onClick={() => setQ('')} aria-label={t('filter.clear')} className="absolute top-1/2 right-1.5 grid size-7 -translate-y-1/2 place-items-center rounded-md text-ink3 outline-none hover:bg-bg3 hover:text-ink focus-visible:ring-[3px] focus-visible:ring-ring/50">
                    <X className="size-4" />
                  </button>
                )}
              </div>
              {plannedCount > 0 && (
                <label className="flex cursor-pointer items-center gap-2 text-[13px] text-ink2">
                  <Switch checked={planned} onCheckedChange={setPlanned} aria-label={t('filter.plannedAria', { count: plannedCount })} />
                  {t('filter.planned', { count: plannedCount })}
                </label>
              )}
            </div>
          </div>
        </div>
        <p className="sr-only" role="status" aria-live="polite">
          {dq ? t('filter.results', { count: total, query: dq }) : ''}
        </p>

        {TABS.map(({ id }) => (
          <TabsContent key={id} value={id} className="pt-8">
            {idsOf(id).filter(present).map((s) => (
              <div key={s}>{sections[s]}</div>
            ))}
            {idsOf(id).every((s) => !present(s)) && (
              <div className="surface mx-auto max-w-lg p-8 text-center">
                <p className="text-[15px] font-medium text-ink">{t('filter.nothingTitle', { query: dq })}</p>
                <p className="mt-1.5 text-[13.5px] text-ink2">{t('filter.nothingHint')}</p>
                <Button variant="outline" className={cn('mt-4')} onClick={() => setQ('')}>
                  {t('filter.clear')}
                </Button>
              </div>
            )}
          </TabsContent>
        ))}
      </Tabs>

      <Transparency />
      <p className="mt-10 border-t border-line pt-6 text-[13px] text-ink3">
        <Trans t={t} i18nKey="footer.text" values={{ operator: OPERATOR }} components={{ 1: <LicenceLink label={CC_BY_4.label} url={CC_BY_4.url} />, 2: <Link to="/terms#licensing" className="link-draw text-ink" /> }} />
      </p>
    </div>
  )
}
