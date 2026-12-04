import { CircleAlert, CircleCheck, CircleHelp, Mail } from 'lucide-react'
import { useEffect, type ReactNode } from 'react'
import { Link, useLocation } from 'react-router'
import { Eyebrow } from '@/components/common/bits'
import { Button } from '@/components/ui/button'
import { ACKNOWLEDGE_BUSINESS_DAYS, ARCHIVE_URL, CONTACT_EMAIL, CONTACT_URL, CORRECTION_URL, GOVERNMENT_PRINTER_URL, LEGAL_UPDATED, LOG_RETENTION_DAYS, OPERATOR, PRIVACY_REQUEST_URL, REPLY_WORKING_DAYS } from '@/lib/legal'
import { cn } from '@/lib/utils'

const NAV = [
  { id: 'terms', label: 'Terms of use' },
  { id: 'licensing', label: 'Data licensing and attribution' },
  { id: 'official', label: 'Not an official source' },
  { id: 'takedown', label: 'Takedown and corrections' },
  { id: 'privacy', label: 'Privacy: personal data in the archive' },
  { id: 'rights', label: 'Your data rights' },
  { id: 'visitors', label: 'Visitors to this website' },
  { id: 'changes', label: 'Changes and who we are' },
]

const ext = 'link-draw text-ink'
const A = ({ href, children }: { href: string; children: ReactNode }) => (
  <a href={href} target="_blank" rel="noreferrer noopener" className={ext}>
    {children}
  </a>
)
/** Reminder shown wherever a request is made: the forms are public GitHub issues. */
function PublicWarning({ className }: { className?: string }) {
  return (
    <p role="note" className={cn('rounded-lg border border-[color-mix(in_oklab,var(--warn)_35%,var(--line))] bg-warn-soft px-3.5 py-3 text-[13.5px] leading-relaxed text-ink', className)}>
      <strong>The forms are public.</strong> Anyone can read what you post. Do not put private details in them, such as your phone number, home address or ID number. Tick “contact me for a private channel” on the privacy form and we will reach out to you privately.
    </p>
  )
}
const EmailLine = () =>
  CONTACT_EMAIL ? (
    <>
      {' '}
      You can also write to{' '}
      <a href={`mailto:${CONTACT_EMAIL}`} className={ext}>
        {CONTACT_EMAIL}
      </a>
      .
    </>
  ) : null
const Mono = ({ children }: { children: ReactNode }) => <code className="font-mono text-[13px] text-ink">{children}</code>

function Part({ id, n, title, children }: { id: string; n: string; title: string; children: ReactNode }) {
  return (
    <section id={id} aria-labelledby={`${id}-h`} className="scroll-mt-28 border-t border-line py-12 first:border-t-0 first:pt-0 sm:py-14">
      <Eyebrow n={n}>{id}</Eyebrow>
      <h2 id={`${id}-h`} className="t-h2 mt-4 mb-6">
        {title}
      </h2>
      <div className="max-w-[72ch] min-w-0 space-y-5 text-[15px] leading-relaxed text-ink2 [&_strong]:font-medium [&_strong]:text-ink">{children}</div>
    </section>
  )
}

function Sub({ children }: { children: ReactNode }) {
  return <h3 className="pt-2 text-[15px] font-semibold text-ink">{children}</h3>
}

function Bullets({ items }: { items: ReactNode[] }) {
  return (
    <ul className="space-y-2.5">
      {items.map((item, i) => (
        <li key={i} className="grid grid-cols-[14px_1fr] gap-2.5">
          <span className="mt-[11px] h-px w-3.5 bg-ink3" />
          <span>{item}</span>
        </li>
      ))}
    </ul>
  )
}

/** Two cards side by side that end level: both stretch to the taller one. */
function Pair({ children }: { children: ReactNode }) {
  return <div className="grid grid-cols-1 items-stretch gap-3 sm:grid-cols-2 sm:gap-4">{children}</div>
}
function Panel({ title, tone, children }: { title: string; tone?: 'ok' | 'warn'; children: ReactNode }) {
  return (
    <div className="surface h-full p-5">
      <div className={cn('t-label', tone === 'ok' && 'text-ok', tone === 'warn' && 'text-warn')}>{title}</div>
      <div className="mt-3 space-y-2.5 text-[14px] leading-relaxed">{children}</div>
    </div>
  )
}

const STATUSES: { id: string; label: string; cls: string; Icon: typeof CircleCheck; meaning: ReactNode; reuse: ReactNode }[] = [
  {
    id: 'open',
    label: 'Open',
    cls: 'text-ok bg-ok-soft',
    Icon: CircleCheck,
    meaning: 'Public domain or CC0. The publisher attaches no conditions.',
    reuse: 'Reuse freely. Naming the source is still good practice.',
  },
  {
    id: 'attribution',
    label: 'Open with attribution',
    cls: 'text-ok bg-ok-soft',
    Icon: CircleCheck,
    meaning: 'An open licence that asks for credit, and sometimes share-alike: CC BY, CC BY-IGO, ODbL, CC BY-SA and similar.',
    reuse: 'Reuse freely, credit the source as its licence asks, and keep share-alike data (such as OpenStreetMap under ODbL) under the same licence.',
  },
  {
    id: 'permission_unclear',
    label: 'Permission unclear',
    cls: 'text-warn bg-warn-soft',
    Icon: CircleHelp,
    meaning: 'A public government publication that states no reuse licence. Most Sri Lankan official statistics are in this group.',
    reuse: 'We republish it in the public interest with full attribution while we ask the publisher for written permission. It is not packed into aggregate bundles. Check the publisher’s terms before commercial reuse.',
  },
  {
    id: 'restricted',
    label: 'Restricted',
    cls: 'text-bad bg-bad-soft',
    Icon: CircleAlert,
    meaning: 'The publisher allows non-commercial use only, or forbids redistribution.',
    reuse: 'We do not redistribute the data. We describe it and link to the publisher, who decides how it may be used.',
  },
]

function StatusTable() {
  return (
    <div className="overflow-hidden rounded-xl border border-line bg-bg2">
      {STATUSES.map((s) => (
        <div key={s.id} className="grid grid-cols-1 gap-x-5 gap-y-2 border-b border-line px-4 py-4 last:border-0 sm:grid-cols-[190px_1fr]">
          <div className="flex flex-wrap items-center gap-2 sm:flex-col sm:items-start">
            <span className={cn('inline-flex items-center gap-1.5 rounded-full py-0.5 pr-2 pl-1.5 text-[11.5px] font-medium whitespace-nowrap', s.cls)}>
              <s.Icon className="size-3.5" />
              {s.label}
            </span>
            <code className="font-mono text-[11px] text-ink3">{s.id}</code>
          </div>
          <div className="space-y-1.5 text-[14px] leading-relaxed">
            <p className="text-ink">{s.meaning}</p>
            <p className="text-ink2">{s.reuse}</p>
          </div>
        </div>
      ))}
    </div>
  )
}

const STEPS: [string, string, ReactNode][] = [
  ['01', 'Acknowledge', `We reply within ${ACKNOWLEDGE_BUSINESS_DAYS} business days with a reference number.`],
  ['02', 'Restrict while we review', 'For anything that looks like personal data we take it offline from our pages, API and downloads at once. For a publisher’s dataset we turn off public access while we decide.'],
  ['03', 'Decide', `We review the request and reply with the outcome and the reasons within ${REPLY_WORKING_DAYS} working days (Personal Data Protection Act No. 9 of 2022, s. 17).`],
  ['04', 'Cascade', 'Anything we derived from removed data is rebuilt without it or taken down with it. Backups expire on their normal schedule.'],
]

function ContactCard() {
  return (
    <div className="surface p-5">
      <div className="t-label">Make a request</div>
      <p className="mt-2 text-[14px] leading-relaxed text-ink2">
        Requests go through two forms on GitHub. Each form asks for what we need: the gazette number or page address, your standing, and what you want.
        <EmailLine />
      </p>
      <div className="mt-4 flex flex-wrap gap-2.5">
        <Button asChild>
          <a href={PRIVACY_REQUEST_URL} target="_blank" rel="noreferrer noopener">
            <Mail /> Privacy or takedown request<span className="sr-only"> (opens in a new tab)</span>
          </a>
        </Button>
        <Button variant="outline" asChild>
          <a href={CORRECTION_URL} target="_blank" rel="noreferrer noopener">
            Report a correction<span className="sr-only"> (opens in a new tab)</span>
          </a>
        </Button>
        <Button variant="ghost" asChild>
          <Link to="/data">Find the dataset id</Link>
        </Button>
      </div>
      <PublicWarning className="mt-4" />
    </div>
  )
}

const STORED: [string, string][] = [
  ['ldl-theme', 'Your light or dark choice.'],
  ['ldl-ws-ui/1', 'The layout of the map workspace (which panels are open).'],
  ['ldl:draft', 'A map you have changed but not saved, so a reload does not lose it.'],
  ['ldl-maps/1', 'The maps you save on this device.'],
  ['ldl-gov-hint', 'That you dismissed the hint on the Government timeline.'],
  ['ldl.analysis.engine_revision', 'The version number of the analysis engine you last saw, so results from an older version are not reused.'],
]

function StoredTable() {
  return (
    <div className="overflow-hidden rounded-xl border border-line bg-bg2">
      {STORED.map(([k, v]) => (
        <div key={k} className="grid grid-cols-1 gap-x-5 gap-y-1 border-b border-line px-4 py-3 text-[14px] last:border-0 sm:grid-cols-[250px_1fr]">
          <code className="font-mono text-[12px] [overflow-wrap:anywhere] text-ink">{k}</code>
          <span>{v}</span>
        </div>
      ))}
    </div>
  )
}

export default function Terms() {
  const { hash } = useLocation()
  // the page is loaded lazily, so the shell's scroll-to-hash can run before this section exists
  useEffect(() => {
    if (hash) document.getElementById(hash.slice(1))?.scrollIntoView()
  }, [hash])

  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-10 sm:px-8 sm:pt-32">
      <header className="grid grid-cols-1 gap-10 pb-12 lg:grid-cols-[1.15fr_1fr] lg:items-stretch">
        <div>
          <Eyebrow>Terms, privacy and licensing</Eyebrow>
          <h1 className="t-h1 mt-5">Public records, credited, and corrected when they are wrong.</h1>
          <p className="t-lead mt-5 max-w-[56ch]">
            Lanka Data Layer republishes public data about Sri Lanka with its source and licence attached. This page says what you may do with it, what we do with personal data, and how to ask us to fix or remove something.
          </p>
        </div>
        <dl className="grid grid-cols-2 gap-px overflow-hidden rounded-2xl border border-line bg-line lg:h-full lg:grid-rows-2">
          {[
            ['Operator', OPERATOR],
            ['Code', 'MIT licence'],
            ['Data', 'Each source’s own licence; our compiled metadata CC BY 4.0'],
            ['Updated', LEGAL_UPDATED],
          ].map(([k, v]) => (
            <div key={k} className="flex flex-col justify-between gap-4 bg-bg2 p-5">
              <dt className="text-[12.5px] text-ink3">{k}</dt>
              <dd className="text-[15px] leading-snug font-medium text-ink">{v}</dd>
            </div>
          ))}
        </dl>
      </header>

      <div className="grid grid-cols-1 gap-x-14 border-t border-line lg:grid-cols-[230px_minmax(0,1fr)]">
        <nav aria-label="On this page" className="py-6 lg:sticky lg:top-24 lg:self-start lg:py-12">
          <div className="t-label mb-3">On this page</div>
          <ol className="flex flex-wrap gap-2 lg:block lg:space-y-0.5">
            {NAV.map(({ id, label }, i) => (
              <li key={id}>
                <a href={`#${id}`} className="pressable flex items-baseline gap-2 rounded-lg border border-line2 bg-bg2 px-3 py-1.5 text-[13px] font-medium text-ink2 outline-none hover:border-ink3 hover:text-ink focus-visible:ring-[3px] focus-visible:ring-ring/50 lg:border-transparent lg:bg-transparent lg:px-2 lg:py-1.5 lg:hover:bg-bg3/60">
                  <span className="t-num font-mono text-[11px] text-ink3">{String(i + 1).padStart(2, '0')}</span>
                  {label}
                </a>
              </li>
            ))}
          </ol>
          <p className="mt-5 hidden text-[12.5px] text-ink3 lg:block">
            Updated {LEGAL_UPDATED}.
            <br />
            Credits for every source are on the{' '}
            <Link to="/credits" className="link-draw text-ink2">
              Credits page
            </Link>
            .
          </p>
        </nav>

        <div className="min-w-0 lg:border-l lg:border-line lg:pl-14">
          <Part id="terms" n="01" title="Terms of use">
            <p>
              Lanka Data Layer is an open data platform operated by <strong>{OPERATOR}</strong> (“we”). The website, the REST API, the MCP server and the bulk files are free to use, need no account, and are open to anyone. By using them you agree to these terms.
            </p>
            <Bullets
              items={[
                <>
                  <strong>Provided as is.</strong> We work to keep the data accurate and current, but it comes without warranty of any kind, including accuracy, completeness or fitness for a particular purpose. Official figures are reproduced as published, errors included. Check anything consequential against the original source.
                </>,
                <>
                  <strong>No liability.</strong> To the extent the law allows, we are not liable for losses arising from use of the platform or the data, or from it being unavailable. Nothing here excludes liability that the law does not allow us to exclude.
                </>,
                <>
                  <strong>Credit the source when you reuse data.</strong> Name the original publisher, as given on the dataset page, in every API response and on the <Link to="/credits" className={ext}>Credits page</Link>, and mention Lanka Data Layer as the place you got it. Follow a source licence’s own terms where they are stricter.
                </>,
                <>
                  <strong>Use it fairly.</strong> Stay within the published rate limits and do not try to disrupt the service or get around them. Bulk files exist so that you do not have to crawl the API.
                </>,
                <>
                  <strong>Do not use it to target private people.</strong> Do not use the platform, or text extracted from gazettes, to profile, harass or locate private individuals.
                </>,
                <>
                  <strong>Independent.</strong> We are not part of the Government of Sri Lanka and are not affiliated with any publisher we draw on. Inclusion of a dataset does not mean its publisher endorses this platform.
                </>,
                <>
                  <strong>Governing law.</strong> These terms are governed by the laws of Sri Lanka. If something goes wrong, please write to us first.
                </>,
              ]}
            />
            <div className="surface p-5">
              <div className="t-label">What we license ourselves</div>
              <ul className="mt-3 space-y-2 text-[14px]">
                <li>
                  <strong>Code</strong> is released under the MIT licence.
                </li>
                <li>
                  <strong>Metadata we compile</strong> (titles, dates, the structure of ministries and institutions, and the links between records) is released under CC BY 4.0. Credit “Lanka Data Layer” and link to the page you used.
                </li>
                <li>
                  <strong>Data we relay</strong> stays under its source’s licence: we cannot grant more than we received.
                </li>
                <li>
                  <strong>Data we derive</strong> takes the strictest status of its inputs. Where every input is openly licensed it is offered under CC BY 4.0; where it redistributes OpenStreetMap geometry, under ODbL 1.0.
                </li>
              </ul>
            </div>
          </Part>

          <Part id="licensing" n="02" title="Data licensing and attribution">
            <Sub>Gazettes and other official texts</Sub>
            <p>
              The Intellectual Property Act No. 36 of 2003, section 8(b), excludes “any official text of a legislative, administrative or legal nature, as well as any official translation thereof” from copyright. That is why we can republish gazettes. Each gazette also states that it can be downloaded from <A href={GOVERNMENT_PRINTER_URL}>www.documents.gov.lk</A>.
            </p>
            <p>
              The same exclusion covers only the official text itself. It does not cover everything on a page about it: our compiled metadata is CC BY 4.0, portraits have their own licences, and every other dataset keeps the licence its publisher gave it.
            </p>
            <Sub>Every other dataset keeps its own licence</Sub>
            <p>
              Each dataset carries its sources and their licences, from the registry through to the page you read and the API response you receive. The licence is shown on the dataset’s page and, for every source, on the <Link to="/credits" className={ext}>Credits page</Link>. Each source has one of four licence statuses. A dataset shows the strictest status among its sources, and a derived dataset the strictest among its inputs.
            </p>
            <StatusTable />
            <div className="rounded-xl border border-[color-mix(in_oklab,var(--warn)_35%,var(--line))] bg-warn-soft p-5">
              <div className="flex items-center gap-2 text-[13px] font-medium text-warn">
                <CircleHelp className="size-4" /> About “permission unclear”
              </div>
              <p className="mt-3 text-[14.5px] leading-relaxed text-ink">
                Many Sri Lankan government publications, including census tables, central bank statistics and ministry reports, are published without any stated reuse licence. We republish them because they are public records of public interest, always with the publisher’s name and a link to the original. We are writing to each publisher to ask for permission to reuse their data, and we will remove a dataset if the rights holder asks us to.
              </p>
            </div>
            <p>
              Attribution travels with the data: the dataset page lists every source document, the API’s <Mono>meta</Mono> names the sources and licences behind each response, and every download keeps its dataset’s licence.
            </p>
          </Part>

          <Part id="official" n="03" title="Not an official source">
            <p>
              Lanka Data Layer is independent. The authoritative version of a gazette is the one the Department of Government Printing publishes at <A href={GOVERNMENT_PRINTER_URL}>documents.gov.lk</A>. The authoritative version of a statistic is the one its publisher releases.
            </p>
            <Bullets
              items={[
                <>
                  <strong>We may make extraction errors.</strong> We turn PDFs into text and structure by machine, then check what we can. A name, a date or a ministry may be wrong. Each record links to the page it came from.
                </>,
                <>
                  <strong>Quote from the PDF.</strong> If you rely on or cite a gazette, use the PDF, not our extracted text or our summary of it.
                </>,
                <>
                  <strong>The archive is a faithful copy.</strong> The <A href={ARCHIVE_URL}>public archive on GitHub</A> holds one release asset per PDF, each verified by its SHA-256 checksum, so you can check that a file is the one we archived. It is a reference copy: it shows what we hold, not what the Government Printer currently publishes.
                </>,
              ]}
            />
          </Part>

          <Part id="takedown" n="04" title="Takedown and corrections">
            <p>
              Tell us if something is wrong, if you hold rights in data we publish, or if the data concerns you. Publishers, copyright and database-right holders, and people named in a record can all make a request.
            </p>
            <ContactCard />
            <Pair>
              <Panel title="What we can do" tone="ok">
                <Bullets
                  items={[
                    <>
                      <strong>Correct mistakes</strong>: a wrong extraction, date, name, ministry or attribution.
                    </>,
                    <>
                      <strong>Remove or restrict personal data outside the archive PDFs</strong>: extracted text, search results, person pages and metadata, where the request succeeds.
                    </>,
                    <>
                      <strong>Remove a publisher’s dataset</strong> at the request of its rights holder, and what we derived from it.
                    </>,
                    <>
                      <strong>Follow a court order</strong>, and mark a gazette as withdrawn when the Government Printer or a court withdraws it.
                    </>,
                  ]}
                />
              </Panel>
              <Panel title="What we cannot do" tone="warn">
                <Bullets
                  items={[
                    <>
                      <strong>Change an official text.</strong> The archived PDF is an exact copy. A fix to the text itself has to come from the Government Printer, usually as a later gazette.
                    </>,
                    <>
                      <strong>Always remove an official text</strong> from the archive because a name in it is unwelcome. It is a public record, outside copyright, kept in the public interest. We weigh each request, and may limit how we present and search it rather than delete the copy.
                    </>,
                    <>
                      <strong>Reach other copies</strong>: documents.gov.lk, mirrors, search engines, or files people already downloaded.
                    </>,
                  ]}
                />
              </Panel>
            </Pair>
            <div>
              <div className="t-label mb-3">Include in your request</div>
              <Bullets
                items={[
                  <>
                    <strong>What it is about</strong>: the dataset id (for example <Mono>dcs-census-2024-population</Mono>), the gazette number (for example <Mono>2412/08</Mono>), or the page address.
                  </>,
                  <>
                    <strong>Your standing</strong>: why you can make the request, such as being the publisher, the rights holder, or the person named.
                  </>,
                  <>
                    <strong>What you want</strong>: a correction, a restriction, removal, or a corrected credit, and for erasure or objection the grounds.
                  </>,
                  <>
                    <strong>How to reach you</strong>: tick “contact me for a private channel” rather than posting contact details.
                  </>,
                ]}
              />
            </div>
            <div>
              <div className="t-label mb-3">What we commit to</div>
              <ol className="grid grid-cols-1 gap-px overflow-hidden rounded-xl border border-line bg-line sm:grid-cols-2">
                {STEPS.map(([n, title, body]) => (
                  <li key={n} className="grid grid-cols-[26px_1fr] gap-2 bg-bg2 p-4 text-[14px] leading-relaxed">
                    <span className="t-num font-mono text-[11.5px] text-ink3">{n}</span>
                    <span>
                      <span className="block font-medium text-ink">{title}</span>
                      <span className="mt-1 block text-ink2">{body}</span>
                    </span>
                  </li>
                ))}
              </ol>
            </div>
          </Part>

          <Part id="privacy" n="05" title="Privacy: personal data in the archive">
            <Sub>What the archive holds</Sub>
            <p>
              Public gazettes contain personal data. Land acquisition and land title notices name owners, and designation lists name officials and appointees. When we archive a gazette and extract its text, we hold that data too.
            </p>
            <Sub>The law</Sub>
            <p>
              Sri Lanka’s Personal Data Protection Act No. 9 of 2022 (“the PDPA”) applies. Under the Order published in Gazette 2498/16 of 22 July 2026, Sections 2 and 3, Part I (processing of personal data) and Part III (controllers and processors) come into operation on 1 January 2027. We act as if they apply to us already.
            </p>
            <Sub>Why we process it</Sub>
            <Bullets
              items={[
                <>
                  <strong>Archiving in the public interest and research</strong> (section 6(2); for special categories of data, Schedule II (h)): keeping an accurate, checkable record of what the State has published.
                </>,
                <>
                  <strong>Our legitimate interest in transparency</strong> (Schedule I (f)): letting people see who holds public office and how government is structured.
                </>,
              ]}
            />
            <Sub>Safeguards</Sub>
            <Bullets
              items={[
                <>
                  <strong>No search for private individuals.</strong> Person pages cover public office holders only.
                </>,
                <>
                  <strong>Not indexed by search engines.</strong> Extracted text is kept out of search-engine indexing.
                </>,
                <>
                  <strong>Court orders.</strong> We honour them.
                </>,
                <>
                  <strong>Requests are reviewed.</strong> We review erasure, correction and objection requests and reply within {REPLY_WORKING_DAYS} working days (section 17).
                </>,
                <>
                  <strong>Withdrawn gazettes are marked</strong> as withdrawn.
                </>,
              ]}
            />
            <Sub>Where it is stored</Sub>
            <p>
              Our server holds the database: dataset metadata, extracted text for search, and the civic structure. The gazette PDFs are published in a public archive hosted by <strong>GitHub, in the United States</strong>, and its files are public: anyone in the world can download them. That is a transfer of personal data outside Sri Lanka. We make it because the documents are public records and because a public, checkable archive is the purpose of the archive.
            </p>
          </Part>

          <Part id="rights" n="06" title="Your data rights">
            <p>If personal data about you is in our database or archive, you can ask us for any of the following.</p>
            <Bullets
              items={[
                <>
                  <strong>Access</strong>: to know what we hold about you and why.
                </>,
                <>
                  <strong>Rectification</strong>: to correct data about you that is wrong, such as an extraction error.
                </>,
                <>
                  <strong>Erasure</strong> (section 16, and the conditions it sets): to ask us to erase data about you. Where the data is an official text still published by the Government Printer, we weigh your request against the public interest in the record, as described under <a href="#takedown" className={ext}>takedown</a>, and explain our decision.
                </>,
                <>
                  <strong>Objection</strong>: to object to our processing of data about you, giving your reasons.
                </>,
              ]}
            />
            <p>
              <strong>How to ask.</strong> Use the <a href={PRIVACY_REQUEST_URL} target="_blank" rel="noreferrer noopener" className={ext}>privacy or takedown form</a> and say which right you want to use, which record it is about (a gazette number or page address helps), and how to reach you. We may ask you to confirm who you are, so that we do not give your data to someone else. There is no charge.<EmailLine />
            </p>
            <PublicWarning />
            <p>
              <strong>How fast.</strong> We acknowledge within {ACKNOWLEDGE_BUSINESS_DAYS} business days and reply with a decision and reasons within {REPLY_WORKING_DAYS} working days (section 17). If we refuse, we say why.
            </p>
          </Part>

          <Part id="visitors" n="07" title="Visitors to this website">
            <p>
              This section describes what the website’s code does. You do not need an account, and the site has no sign-in, analytics, advertising or tracking scripts. The site’s own code sets no cookies; a proxy in front of the site may set technical ones of its own. The API asks for no key or personal details. Fonts are served from our own server, not from a font service.
            </p>
            <Sub>Stored in your browser</Sub>
            <p>The site keeps these items in your browser’s local storage. They never leave your device, and clearing this site’s data removes them.</p>
            <StoredTable />
            <Sub>Shared maps</Sub>
            <p>When you share a map, its definition (layers, view and settings) is stored on our server so the link works. Anyone with the link can open it. Do not put anything private in a map you share.</p>
            <Sub>Other services your browser contacts</Sub>
            <Bullets
              items={[
                <>
                  <strong>OpenFreeMap</strong> supplies the basemap, its styles and its label fonts. Your browser requests them directly from tiles.openfreemap.org, so OpenFreeMap receives the usual request details such as your IP address.
                </>,
                <>
                  <strong>Links you click</strong>, such as documents.gov.lk, GitHub, or a source’s own website, take you to services with their own privacy policies.
                </>,
              ]}
            />
            <Sub>Server logs</Sub>
            <p>
              Like any web server, ours, and the proxy in front of it, may record standard request details (IP address, requested address, time, browser type) to run the service, enforce rate limits and investigate abuse. We do not sell them or use them to profile visitors.{' '}
              {LOG_RETENTION_DAYS === null ? 'We keep them only as long as those purposes need, and rotate them automatically.' : `We keep them for ${LOG_RETENTION_DAYS} days.`}
            </p>
            <Sub>If you are in the EU or the UK</Sub>
            <p>
              We respect the rights that the GDPR and the UK GDPR give you in the same way as the rights above, where those laws apply to us. Use the same address to ask. We do not claim to meet every requirement of those laws.
            </p>
          </Part>

          <Part id="changes" n="08" title="Changes and who we are">
            <p>
              <strong>Changes to these terms.</strong> We may update these terms as the platform and the law change. The “Updated” date at the top shows the latest revision. When a change affects your rights in a material way, we will say so on this page. Continuing to use the platform after a change means you accept it.
            </p>
            <p>
              <strong>Who we are.</strong> Lanka Data Layer is operated by {OPERATOR}. For privacy and takedown requests, use the <a href={PRIVACY_REQUEST_URL} target="_blank" rel="noreferrer noopener" className={ext}>privacy or takedown form</a>; for mistakes, the <a href={CORRECTION_URL} target="_blank" rel="noreferrer noopener" className={ext}>correction form</a>; or start at the <a href={CONTACT_URL} target="_blank" rel="noreferrer noopener" className={ext}>form chooser</a>. They are public GitHub issues, so keep private details out of them.<EmailLine />
            </p>
          </Part>
        </div>
      </div>
    </div>
  )
}
