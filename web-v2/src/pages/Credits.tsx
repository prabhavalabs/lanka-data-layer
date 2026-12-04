import { useQuery } from '@tanstack/react-query'
import { Archive, Building2, Fingerprint, Globe2, Landmark, Map as MapIcon, Package, ScrollText, Search, ShieldCheck, Users, X, Image as ImageIcon, type LucideIcon } from 'lucide-react'
import { useDeferredValue, useEffect, useMemo, useState, type ReactNode } from 'react'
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
import { licenceLabel, matches, PACKAGES, publishedQuery, STATUS_LABEL, viewSources, type CategoryId, type SourceView } from '@/features/credits/model'
import { Portraits, usePortraitRows } from '@/features/credits/Portraits'
import { ARCHIVE_URL, GOVERNMENT_PRINTER_URL, LEGAL_UPDATED, OPERATOR } from '@/lib/legal'
import { cn } from '@/lib/utils'

type TabId = 'all' | CategoryId | 'portraits' | 'maps' | 'software' | 'hosting'
const TABS: { id: TabId; label: string; Icon: LucideIcon }[] = [
  { id: 'all', label: 'All', Icon: Users },
  { id: 'official', label: 'Official', Icon: Landmark },
  { id: 'international', label: 'International', Icon: Globe2 },
  { id: 'community', label: 'Community', Icon: Users },
  { id: 'portraits', label: 'Portraits', Icon: ImageIcon },
  { id: 'maps', label: 'Maps', Icon: MapIcon },
  { id: 'software', label: 'Software', Icon: Package },
  { id: 'hosting', label: 'Hosting', Icon: Archive },
]

const STATIC_LICENCE = (e: StaticEntry) => <LicenceLink label={e.licence.label} url={e.licence.url} />

function StaticCard({ e }: { e: StaticEntry }) {
  return <EntryCard name={e.name} what={e.what} licence={STATIC_LICENCE(e)} attribution={e.attribution} link={e.link} note={e.note} />
}

function SourceCard({ s }: { s: SourceView }) {
  const st = STATUS_LABEL[s.licence.status] ?? { label: s.licence.status, variant: 'neutral' as const }
  const unstated = s.licence.id.includes('lk-gov-unstated')
  return (
    <EntryCard
      name={s.publisher}
      badge={s.inUse ? <StatusBadge variant="brand">In use</StatusBadge> : <StatusBadge variant="outline">Planned</StatusBadge>}
      what={s.title}
      datasets={s.published}
      licence={
        <>
          <StatusBadge variant={st.variant}>{st.label}</StatusBadge>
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

const TRANSPARENCY: { Icon: LucideIcon; title: string; body: ReactNode }[] = [
  { Icon: ScrollText, title: 'How we collect it', body: 'Automated harvesting of public pages and files, at a polite pace, from the publisher’s own site. We read what the publisher shows to everyone and respect what it asks of crawlers. Nothing is taken from behind a login.' },
  {
    Icon: Building2,
    title: 'What is stored where',
    body: (
      <>
        Our server keeps the database: dataset metadata, the text extracted from documents so you can search it, and the civic structure built from it. The GitHub archive holds the gazette PDFs themselves, as a public{' '}
        <a href={ARCHIVE_URL} className="link-draw text-ink" target="_blank" rel="noreferrer noopener">
          reference copy
        </a>
        .
      </>
    ),
  },
  { Icon: Fingerprint, title: 'Anyone can verify a file', body: 'Each archived PDF is published with its SHA-256 checksum. Download a file, compute its checksum, and compare: if they match, it is the file we archived, byte for byte.' },
  {
    Icon: Archive,
    title: 'A faithful copy, not the official version',
    body: (
      <>
        The authoritative gazette is the one the Department of Government Printing publishes at{' '}
        <a href={GOVERNMENT_PRINTER_URL} className="link-draw text-ink" target="_blank" rel="noreferrer noopener">
          documents.gov.lk
        </a>
        . Our extracted text can contain errors, so quote from the PDF.
      </>
    ),
  },
  {
    Icon: ShieldCheck,
    title: 'Corrections and takedowns',
    body: (
      <>
        If something is wrong, or you hold rights in it, tell us. Requests are handled under the{' '}
        <Link to="/terms#takedown" className="link-draw text-ink">
          Terms
        </Link>
        : what we can and cannot remove, and how fast we reply.
      </>
    ),
  },
]

function Transparency() {
  return (
    <section id="transparency" aria-labelledby="transparency-h" className="scroll-mt-28 border-t border-line pt-14 pb-4 sm:pt-16">
      <div className="mb-6 max-w-[68ch]">
        <Eyebrow>Transparency</Eyebrow>
        <h2 id="transparency-h" className="t-h2 mt-4">
          How this record is made
        </h2>
      </div>
      <LevelGrid>
        {TRANSPARENCY.map(({ Icon, title, body }) => (
          <div key={title} className="surface h-full p-5">
            <span className="grid size-9 place-items-center rounded-lg bg-bg3 text-ink2">
              <Icon className="size-4.5" aria-hidden />
            </span>
            <h3 className="mt-4 text-[15px] font-semibold">{title}</h3>
            <p className="mt-2 text-[13.5px] leading-relaxed text-ink2">{body}</p>
          </div>
        ))}
      </LevelGrid>
    </section>
  )
}

function SoftwareSection({ q }: { q: string }) {
  const extra = SOFTWARE_EXTRA.filter((e) => matches(q, e.name, e.what, e.licence.label))
  const pk = PACKAGES.filter((p) => matches(q, p.name, p.license, p.scope === 'font' ? 'font' : p.scope === 'tool' ? 'build tool' : 'library'))
  const groups = [
    { id: 'fonts', title: 'Fonts', note: 'Self-hosted from our own server: your browser asks no font service for them.', rows: pk.filter((p) => p.scope === 'font') },
    { id: 'libraries', title: 'Libraries in the website', note: 'Shipped to your browser.', rows: pk.filter((p) => p.scope === 'library') },
    { id: 'tools', title: 'Build tools', note: 'Used to build the site; not shipped.', rows: pk.filter((p) => p.scope === 'tool') },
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
                <p className="mb-3 text-[13px] text-ink3">{g.note}</p>
                <LevelGrid>
                  {g.rows.map((p) => (
                    <div key={p.name} className="flex h-full flex-wrap items-center justify-between gap-x-3 gap-y-1 rounded-lg border border-line bg-bg px-3 py-2.5">
                      <a href={p.homepage} target="_blank" rel="noreferrer noopener" className="link-draw min-w-0 text-[13px] font-medium text-ink [overflow-wrap:anywhere]">
                        {p.name}
                        <span className="sr-only"> (opens in a new tab)</span>
                      </a>
                      <span className="flex shrink-0 items-center gap-2 font-mono text-[11px] text-ink3">
                        <span>{p.version}</span>
                        <Badge variant="mono">{p.license ?? 'see package'}</Badge>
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
        This is the list of direct dependencies, generated from <code className="font-mono text-[12px] text-ink2">package.json</code> with the licence each package declares. The complete list, with every transitive dependency, is in the repository’s lockfiles.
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

  // the page loads lazily and its sections only exist once the data is in: scroll to a #section after that
  useEffect(() => {
    const id = hash.slice(1)
    const t = TABS.find((x) => x.id === id)
    if (t) setTab(t.id)
    if (id) requestAnimationFrame(() => document.getElementById(id)?.scrollIntoView())
  }, [hash])

  const all = useMemo(() => viewSources(published.data ?? null), [published.data])
  const bySearch = (s: SourceView) => matches(dq, s.publisher, s.title, s.licence.attribution, licenceLabel(s.licence.id), s.published.map((d) => d.title).join(' '))
  const visible = all.filter((s) => (planned || s.inUse) && bySearch(s))
  const inUseCount = all.filter((s) => s.inUse).length
  const plannedCount = all.length - inUseCount
  const cat = (c: CategoryId) => visible.filter((s) => s.category === c)
  const staticFilter = (list: StaticEntry[]) => list.filter((e) => matches(dq, e.name, e.what, e.attribution, e.licence.label))

  const official = [...staticFilter(OFFICIAL_EXTRA).map((e) => <StaticCard key={e.id} e={e} />), ...cat('official').map((s) => <SourceCard key={s.id} s={s} />)]
  const intl = cat('international').map((s) => <SourceCard key={s.id} s={s} />)
  const community = cat('community').map((s) => <SourceCard key={s.id} s={s} />)
  const maps = staticFilter(MAPS).map((e) => <StaticCard key={e.id} e={e} />)
  const hosting = staticFilter(HOSTING).map((e) => <StaticCard key={e.id} e={e} />)
  const portraitCount = portraits.rows.filter((r) => matches(dq, r.name, r.portrait.artist, r.portrait.licence)).length
  const softwareCount = PACKAGES.filter((p) => matches(dq, p.name, p.license)).length + SOFTWARE_EXTRA.filter((e) => matches(dq, e.name, e.what)).length

  const counts: Record<Exclude<TabId, 'all'>, number> = { official: official.length, international: intl.length, community: community.length, portraits: portraitCount, maps: maps.length, software: softwareCount, hosting: hosting.length }
  const total = Object.values(counts).reduce((a, b) => a + b, 0)

  const sections: Record<Exclude<TabId, 'all'>, ReactNode> = {
    official: (
      <Section id="official" title="Official Sri Lankan sources" count={counts.official} intro="The institutions that publish the records and statistics we rely on: the Government Printer for gazettes, and the departments, ministries and commissions for the numbers. Most state no reuse licence, so we credit them in full, link to the original, and remove a dataset if its publisher asks.">
        {official.length ? <LevelGrid>{official}</LevelGrid> : null}
      </Section>
    ),
    international: (
      <Section id="international" title="International and open datasets" count={counts.international} intro="Global and regional datasets that carry open licences, such as OpenStreetMap, OCHA boundaries and WorldPop. Each asks for the credit shown on its card.">
        {intl.length ? <LevelGrid>{intl}</LevelGrid> : null}
      </Section>
    ),
    community: (
      <Section id="community" title="Community compilations" count={counts.community} intro="Open-source projects that collect Sri Lankan official data into tidy files. The facts belong to the original publisher; we credit the compiler as well.">
        {community.length ? <LevelGrid>{community}</LevelGrid> : null}
      </Section>
    ),
    portraits: (
      <Section id="portraits" title="Portraits" count={portraitCount} intro="Photographs of office holders on the Government page, from Wikimedia Commons. We keep only images under licences that allow reuse, and credit the artist on every one. This table is built from the live record.">
        <Portraits q={dq} {...portraits} />
      </Section>
    ),
    maps: (
      <Section id="maps" title="Maps and tiles" count={counts.maps} intro="The basemap behind every map, and the library that draws it. The attribution also appears in the corner of each map.">
        {maps.length ? <LevelGrid>{maps}</LevelGrid> : null}
      </Section>
    ),
    software: (
      <Section id="software" title="Software and fonts" count={softwareCount} intro="Lanka Data Layer is built on open-source software. These are the main libraries and fonts, with the licence each declares.">
        <SoftwareSection q={dq} />
      </Section>
    ),
    hosting: (
      <Section id="hosting" title="Hosting and archive" count={counts.hosting} intro="Where the record lives. GitHub hosts the public archive as a reference copy, not as the official source.">
        {hosting.length ? <LevelGrid>{hosting}</LevelGrid> : null}
      </Section>
    ),
  }
  const order: Exclude<TabId, 'all'>[] = ['official', 'international', 'community', 'portraits', 'maps', 'software', 'hosting']
  const idsOf = (id: TabId): Exclude<TabId, 'all'>[] => (id === 'all' ? order : [id])
  const present = (id: Exclude<TabId, 'all'>) => counts[id] > 0 || (id === 'portraits' && !dq)

  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-10 sm:px-8 sm:pt-32">
      <header className="grid grid-cols-1 gap-10 pb-10 lg:grid-cols-[1.15fr_1fr] lg:items-stretch">
        <div>
          <Eyebrow>Credits and sources</Eyebrow>
          <h1 className="t-h1 mt-5">Everything here was made by someone. Here is who.</h1>
          <p className="t-lead mt-5 max-w-[58ch]">
            Lanka Data Layer republishes work by public institutions, researchers, mapmakers, photographers and open-source developers. We credit them because their licences ask us to, because you should be able to judge a number by where it came from, and because it is the right thing to do.
          </p>
          <p className="mt-4 max-w-[58ch] text-[14.5px] leading-relaxed text-ink2">
            Each entry gives the publisher, what we use, the licence, the credit line to use if you reuse it, and a link to the original. How we handle rights and privacy is in the{' '}
            <Link to="/terms" className="link-draw text-ink">
              Terms
            </Link>
            .
          </p>
        </div>
        <dl className="grid grid-cols-2 gap-px overflow-hidden rounded-2xl border border-line bg-line lg:h-full lg:grid-rows-2">
          {[
            ['Sources in use', String(inUseCount)],
            ['Portraits credited', portraits.loading ? '…' : String(portraits.rows.length)],
            ['Open-source packages', String(PACKAGES.length)],
            ['Last updated', LEGAL_UPDATED],
          ].map(([k, v]) => (
            <div key={k} className="flex flex-col justify-between gap-4 bg-bg2 p-5">
              <dt className="text-[12.5px] text-ink3">{k}</dt>
              <dd className="t-num text-[clamp(1.4rem,1rem+1.4vw,2.2rem)] leading-none font-semibold tracking-[-0.03em] text-ink">{v}</dd>
            </div>
          ))}
        </dl>
      </header>

      <Tabs value={tab} onValueChange={(v) => setTab(v as TabId)} className="gap-0">
        <div className="z-30 lg:sticky lg:top-[58px] -mx-5 border-y border-line bg-bg px-5 py-3 sm:-mx-8 sm:px-8" role="search" aria-label="Filter credits">
          <div className="flex flex-col gap-3 lg:flex-row lg:items-center lg:justify-between">
            <div className="-mx-1 overflow-x-auto px-1 pb-0.5 [scrollbar-width:none] lg:mx-0 lg:overflow-visible lg:px-0 lg:pb-0">
              <TabsList aria-label="Category" className="h-auto min-w-max flex-nowrap">
                {TABS.map(({ id, label, Icon }) => (
                  <TabsTrigger key={id} value={id} className="h-8 focus-visible:ring-[3px] focus-visible:ring-ring/50">
                    <Icon aria-hidden />
                    {label}
                    {id !== 'all' && <span className="t-num font-mono text-[10.5px] text-ink3">{counts[id]}</span>}
                  </TabsTrigger>
                ))}
              </TabsList>
            </div>
            <div className="flex flex-wrap items-center gap-x-5 gap-y-3">
              <div className="relative w-full min-w-0 sm:w-64">
                <label htmlFor="credits-q" className="sr-only">
                  Search credits by publisher, dataset, licence or credit line
                </label>
                <Search className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-ink3" aria-hidden />
                <Input id="credits-q" type="search" value={q} onChange={(e) => setQ(e.target.value)} onKeyDown={(e) => e.key === 'Escape' && setQ('')} placeholder="Search publisher, dataset, licence" autoComplete="off" className="pr-9 pl-9 [&::-webkit-search-cancel-button]:hidden" />
                {q && (
                  <button type="button" onClick={() => setQ('')} aria-label="Clear search" className="absolute top-1/2 right-1.5 grid size-7 -translate-y-1/2 place-items-center rounded-md text-ink3 outline-none hover:bg-bg3 hover:text-ink focus-visible:ring-[3px] focus-visible:ring-ring/50">
                    <X className="size-4" />
                  </button>
                )}
              </div>
              {plannedCount > 0 && (
                <label className="flex cursor-pointer items-center gap-2 text-[13px] text-ink2">
                  <Switch checked={planned} onCheckedChange={setPlanned} aria-label={`Also show ${plannedCount} planned sources`} />
                  Planned sources ({plannedCount})
                </label>
              )}
            </div>
          </div>
        </div>
        <p className="sr-only" role="status" aria-live="polite">
          {dq ? `${total} ${total === 1 ? 'result' : 'results'} for ${dq}` : ''}
        </p>

        {TABS.map(({ id }) => (
          <TabsContent key={id} value={id} className="pt-8">
            {idsOf(id).filter(present).map((s) => (
              <div key={s}>{sections[s]}</div>
            ))}
            {idsOf(id).every((s) => !present(s)) && (
              <div className="surface mx-auto max-w-lg p-8 text-center">
                <p className="text-[15px] font-medium text-ink">Nothing matches “{dq}”.</p>
                <p className="mt-1.5 text-[13.5px] text-ink2">Try a publisher’s name, a dataset, or a licence such as “CC BY”.</p>
                <Button variant="outline" className={cn('mt-4')} onClick={() => setQ('')}>
                  Clear search
                </Button>
              </div>
            )}
          </TabsContent>
        ))}
      </Tabs>

      <Transparency />
      <p className="mt-10 border-t border-line pt-6 text-[13px] text-ink3">
        Compiled metadata is released under{' '}
        <LicenceLink label={CC_BY_4.label} url={CC_BY_4.url} />. {OPERATOR} operates the service. See the{' '}
        <Link to="/terms#licensing" className="link-draw text-ink">
          licensing terms
        </Link>
        .
      </p>
    </div>
  )
}
