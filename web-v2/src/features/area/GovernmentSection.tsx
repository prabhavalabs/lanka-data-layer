import { ScrollArea } from '@/components/ui/scroll-area'
import { Table, TableHeader, TableBody, TableRow, TableHead, TableCell, TableCaption } from '@/components/ui/table'
// "Government here": who holds the gazetted offices of this place's province, what the gazettes say about the place,
// and which bodies issue them (docs/architecture-v2/13-civic-record.md §2.5). Provinces, districts and DS divisions only.
//
// Honest by construction: a gazette is shown by title, number, date and kind (never body text); a term whose start or
// end is not in the archive says so; offices that are not appointed by gazette are named, with no holder.
import { useQuery } from '@tanstack/react-query'
import { ChevronDown, Lock } from 'lucide-react'
import { useId, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import type { AreaProfile } from '@/api/types'
import { hasPlaceGovernment, placeGovernmentQuery, type PlaceGazette, type PlaceGovernment, type PlaceIssuer, type PlaceOffice, type PlaceRef, type PlaceTerm } from '@/api/places'
import { AXIS_TEXT, ChartTip, Legend, TipRow, TipTitle, useMeasure, vbar } from '@/components/charts/chartKit'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { useKindLabel } from '@/features/gazettes/kinds'
import { fmtDay, GazetteStamp, StateBox } from '@/features/government/shared'
import { fmtDuration, PersonLink } from '@/features/people/shared'
import { L, useLocalizedText, type Trilingual } from '@/i18n/localized'
import { fmtInt } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { ramp } from '@/lib/palettes'
import { cn } from '@/lib/utils'
import { ChartTitle, SectionCard } from './SectionCard'

const names = (p: PlaceRef): Trilingual => ({ en: p.name, si: p.name_si, ta: p.name_ta })
const today = () => new Date().toISOString().slice(0, 10)

/* ------------------------------ who holds office ------------------------------ */

/** The name as the gazette prints it; a link only when it is a person of the civic record. */
function TermName({ term, className }: { term: PlaceTerm; className?: string }) {
  if (term.person_key) return <PersonLink person={{ person_key: term.person_key, name: term.name, short_name: term.name }} className={className} />
  return (
    <span lang="en" className={className}>
      {term.name}
    </span>
  )
}

function OfficeTile({ office }: { office: PlaceOffice }) {
  const { t } = useTranslation('area')
  const h = office.holder
  const last = office.terms[0]
  const first = office.terms[office.terms.length - 1]
  const since = first ? (first.from ?? first.to ?? '').slice(0, 4) : ''
  return (
    <li className="flex h-full min-w-0 flex-col rounded-xl border border-line bg-bg2 p-4">
      <p className="t-label">
        {t(`government.office.${office.office_kind}`)} · <L v={names(office.place)} marker={false} />
      </p>
      {h ? (
        <div className="mt-2.5 flex items-start justify-between gap-3">
          <div className="min-w-0">
            <p className="text-[15px] leading-snug font-medium text-ink">
              <TermName term={h} />
            </p>
            {h.from && (
              <p className="t-num mt-0.5 text-xs text-ink2">
                {t('government.since', { date: fmtDay(h.from) })} · {fmtDuration(h.from, today())}
              </p>
            )}
          </div>
          {h.evidence && <GazetteStamp docId={h.evidence.doc_id} number={h.evidence.number ?? undefined} page={h.evidence.page} />}
        </div>
      ) : (
        <p className="mt-2.5 text-sm leading-relaxed text-ink2">{last?.to ? t('government.noHolderSince', { date: fmtDay(last.to) }) : t('government.noHolder')}</p>
      )}
      <p className="t-num mt-auto pt-3 text-xs text-ink3">{t('government.termsOnRecord', { count: office.terms.length, n: fmtInt(office.terms.length), year: since })}</p>
    </li>
  )
}

/** Every term on record, office by office, newest first. */
function TermsTable({ offices, id }: { offices: PlaceOffice[]; id: string }) {
  const { t } = useTranslation('area')
  const th = 'sticky top-0 z-10 border-b border-line2 bg-bg3 px-3 py-2 text-left text-[11.5px] font-medium whitespace-nowrap text-ink2'
  return (
    <ScrollArea axis="both" id={id} className="mt-3 max-h-[440px] rounded-lg border border-line">
      <Table className="w-full border-collapse text-[13px]">
        <TableCaption className="sr-only">{t('government.tableCaption')}</TableCaption>
        <TableHeader>
          <TableRow>
            <TableHead scope="col" className={th}>{t('government.col.office')}</TableHead>
            <TableHead scope="col" className={th}>{t('government.col.name')}</TableHead>
            <TableHead scope="col" className={th}>{t('government.col.from')}</TableHead>
            <TableHead scope="col" className={th}>{t('government.col.to')}</TableHead>
            <TableHead scope="col" className={th}>{t('government.col.ended')}</TableHead>
            <TableHead scope="col" className={th}>{t('government.col.gazettes')}</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {offices.flatMap((o) =>
            o.terms.map((term, i) => {
              const from = term.from ? fmtDay(term.from) : t('government.startUnknown')
              const to = term.to === null ? t('government.inOffice') : term.end_known ? fmtDay(term.to) : t('government.endedBy', { date: fmtDay(term.to) })
              return (
                <TableRow key={`${o.office_kind}-${o.place.pcode}-${i}`} className="border-b border-line align-top last:border-0">
                  <TableCell className="px-3 py-2 whitespace-nowrap text-ink2">{t(`government.office.${o.office_kind}`)}</TableCell>
                  <TableCell className="min-w-[12rem] px-3 py-2 text-ink">
                    <TermName term={term} />
                  </TableCell>
                  <TableCell className={cn('t-num px-3 py-2 whitespace-nowrap', term.from ? 'text-ink2' : 'text-ink3')}>{from}</TableCell>
                  <TableCell className="t-num px-3 py-2 whitespace-nowrap text-ink2">{to}</TableCell>
                  <TableCell className="px-3 py-2 whitespace-nowrap text-ink2">{term.ended_by ? t(`government.ending.${term.ended_by}`) : '—'}</TableCell>
                  <TableCell className="px-3 py-1.5 whitespace-nowrap">
                    <span className="flex items-center gap-1.5">
                      {term.evidence && <GazetteStamp docId={term.evidence.doc_id} number={term.evidence.number ?? undefined} page={term.evidence.page} />}
                      {term.end_evidence && term.end_evidence.doc_id !== term.evidence?.doc_id && (
                        <GazetteStamp docId={term.end_evidence.doc_id} number={term.end_evidence.number ?? undefined} page={term.end_evidence.page} />
                      )}
                    </span>
                  </TableCell>
                </TableRow>
              )
            }),
          )}
        </TableBody>
      </Table>
    </ScrollArea>
  )
}

function Offices({ data, placeName }: { data: PlaceGovernment; placeName: string }) {
  const { t } = useTranslation('area')
  const text = useLocalizedText()
  const [open, setOpen] = useState(false)
  const tableId = useId()
  const { offices, not_gazetted } = data
  const of = offices[0]?.place
  const terms = offices.reduce((n, o) => n + o.terms.length, 0)
  return (
    <div>
      <ChartTitle sub={of && offices[0].scope === 'ancestor' ? t('government.officesSubAncestor', { province: text(names(of)), place: placeName }) : t('government.officesSub')}>
        {t('government.officesTitle')}
      </ChartTitle>
      {offices.length > 0 ? (
        <>
          <ul className={cn('grid grid-cols-1 gap-3', offices.length % 2 === 0 && 'sm:grid-cols-2')}>
            {offices.map((o) => (
              <OfficeTile key={`${o.office_kind}-${o.place.pcode}`} office={o} />
            ))}
          </ul>
          <Button type="button" variant="ghost" size="sm" aria-expanded={open} aria-controls={tableId} onClick={() => setOpen((v) => !v)} className="mt-2 -ml-2 max-md:h-11">
            <ChevronDown aria-hidden className={cn('transition-transform duration-200', open && 'rotate-180')} />
            {open ? t('government.hideTerms') : t('government.showTerms', { count: terms, n: fmtInt(terms) })}
          </Button>
          {open && <TermsTable offices={offices} id={tableId} />}
        </>
      ) : (
        <p className="rounded-xl border border-dashed border-line2 bg-bg2 p-4 text-sm text-ink2">{t('government.noOffices')}</p>
      )}
      <p className="mt-4 max-w-[78ch] border-l-2 border-line2 pl-3 text-[12.5px] leading-relaxed text-ink2">
        {not_gazetted.length > 0 && <>{t(`government.notGazetted.${not_gazetted.includes('divisional_secretary') ? 'ds' : 'district'}`, { place: placeName })} </>}
        {t('government.notLinked')}
      </p>
    </div>
  )
}

/* ------------------------------ what the gazettes say ------------------------------ */

type YearRow = PlaceGovernment['gazettes']['by_year'][number]

/** Gazettes per year: the part searchable by text on top of the title-only part. */
function YearBars({ rows, open, closed, label, height = 188 }: { rows: YearRow[]; open: string; closed: string; label: string; height?: number }) {
  const { t } = useTranslation('area')
  const [ref, w] = useMeasure<HTMLDivElement>()
  const [hi, setHi] = useState<number | null>(null)
  const H = height
  const m = { l: 34, r: 4, t: 14, b: 22 }
  const max = Math.max(1, ...rows.map((r) => r.count))
  const step = (w - m.l - m.r) / Math.max(1, rows.length)
  const bw = Math.max(3, Math.min(26, step * 0.66))
  const y = (v: number) => H - m.b - (v / max) * (H - m.b - m.t)
  const ticks = [0, Math.round(max / 2), max].filter((v, i, a) => a.indexOf(v) === i)
  const every = step < 26 ? Math.ceil(26 / step) : 1
  const h = hi === null ? null : rows[hi]
  return (
    <div
      ref={ref}
      className="relative touch-pan-y"
      data-chart
      onPointerMove={(e) => {
        const b = e.currentTarget.getBoundingClientRect()
        const i = Math.floor((e.clientX - b.left - m.l) / step)
        setHi(i >= 0 && i < rows.length ? i : null)
      }}
      onPointerLeave={() => setHi(null)}
    >
      <svg viewBox={`0 0 ${w} ${H}`} width="100%" height={H} role="img" aria-label={label} className="block">
        {ticks.map((v) => (
          <g key={v}>
            <line x1={m.l} x2={w - m.r} y1={y(v)} y2={y(v)} stroke={v === 0 ? 'var(--chart-axis)' : 'var(--chart-grid)'} />
            <text x={m.l - 8} y={y(v) + 3.5} textAnchor="end" {...AXIS_TEXT}>
              {fmtInt(v)}
            </text>
          </g>
        ))}
        {hi !== null && <rect x={m.l + step * hi} width={step} y={m.t - 6} height={H - m.b - m.t + 6} fill="var(--chart-grid)" rx={3} />}
        {rows.map((r, i) => {
          const x = m.l + step * (i + 0.5) - bw / 2
          const base = H - m.b
          return (
            <g key={r.year}>
              {r.count > 0 && <path d={vbar(x, base, y(r.count), bw, 3)} fill={open} />}
              {r.restricted > 0 && <path d={vbar(x, base, y(r.restricted), bw, r.restricted === r.count ? 3 : 0)} fill={closed} />}
              {(i % every === 0 || i === rows.length - 1) && (
                <text x={x + bw / 2} y={H - 6} textAnchor="middle" {...AXIS_TEXT} fill={hi === i ? 'var(--ink)' : 'var(--ink3)'}>
                  {step < 40 ? `’${String(r.year).slice(2)}` : r.year}
                </text>
              )}
            </g>
          )
        })}
      </svg>
      <ChartTip
        width={w}
        tip={
          h && hi !== null
            ? {
                x: m.l + step * (hi + 0.5),
                y: y(h.count),
                body: (
                  <>
                    <TipTitle>{h.year}</TipTitle>
                    <TipRow color={open} label={t('government.legend.open')} value={fmtInt(h.count - h.restricted)} />
                    <TipRow color={closed} label={t('government.legend.titleOnly')} value={fmtInt(h.restricted)} />
                  </>
                ),
              }
            : null
        }
      />
    </div>
  )
}

function TitleOnly({ className }: { className?: string }) {
  const { t } = useTranslation('area')
  return (
    <span className={cn('inline-flex h-[18px] shrink-0 items-center gap-1 rounded-full border border-line2 px-1.5 text-[10.5px] whitespace-nowrap text-ink2', className)}>
      <Lock className="size-2.5" aria-hidden />
      {t('government.titleOnly')}
    </span>
  )
}

function Gazettes({ data, placeName, pcode }: { data: PlaceGovernment; placeName: string; pcode: string }) {
  const { t } = useTranslation('area')
  const kindLabel = useKindLabel()
  const [theme] = useTheme()
  const p = ramp('people', theme)
  const open = p[4]
  const closed = 'var(--line2)'
  const g = data.gazettes
  const first = g.by_year[0]?.year
  const last = g.by_year[g.by_year.length - 1]?.year
  // the kinds sit beside the chart when there are enough of them to match its height; a place with one or two kinds
  // (a division with land notices only) stacks them under it, so no column ends short of the other
  const side = g.by_kind.length >= 3
  const kinds = g.by_kind.map((k) => (
    <li key={k.kind} className={cn('border-line', side ? 'border-b last:border-0' : 'min-w-[220px] flex-1 border-t')}>
      <Link to={`/gazettes?place=${pcode}&kind=${encodeURIComponent(k.kind)}`} className="group flex items-start justify-between gap-3 py-2.5 max-md:min-h-11">
        <span className="min-w-0">
          <span className="block text-[13px] leading-snug text-ink group-hover:text-brand-ink">{kindLabel(k.kind, k.label)}</span>
          {k.restricted && <TitleOnly className="mt-1" />}
        </span>
        <span className="t-num shrink-0 text-[13px] font-medium text-ink">{fmtInt(k.count)}</span>
      </Link>
    </li>
  ))
  return (
    <div className={cn('grid grid-cols-1 gap-x-10 gap-y-8', side && 'lg:grid-cols-[minmax(0,1fr)_280px]')}>
      <div className="min-w-0">
        <ChartTitle sub={first && last ? t('government.yearsSub', { from: first, to: last }) : undefined}>{t('government.yearsTitle', { place: placeName })}</ChartTitle>
        <Legend
          className="mb-3"
          items={[
            { label: t('government.legend.open'), color: open },
            { label: t('government.legend.titleOnly'), color: closed },
          ]}
        />
        <YearBars rows={g.by_year} open={open} closed={closed} height={188 + Math.max(0, g.by_kind.length - 5) * 36} label={t('government.yearsAria', { place: placeName, total: fmtInt(g.total) })} />
        {g.restricted > 0 && (
          <p className="mt-4 max-w-[70ch] border-l-2 border-line2 pl-3 text-[12.5px] leading-relaxed text-ink2">{t('government.privacy', { n: fmtInt(g.restricted), total: fmtInt(g.total) })}</p>
        )}
      </div>
      <div className={cn('min-w-0 border-line', side && 'max-lg:border-t max-lg:pt-5 lg:border-l lg:pl-7')}>
        <h3 className="t-label">{t('government.byKind')}</h3>
        <ul className={cn('mt-2', !side && 'flex flex-wrap gap-x-8')}>{kinds}</ul>
      </div>
    </div>
  )
}

function RecentRow({ g }: { g: PlaceGazette }) {
  const title: Trilingual | null = g.title ? { en: g.title, si: g.title_si, ta: g.title_ta } : null
  return (
    <li className="break-inside-avoid border-t border-line">
      <Link to={`/gazettes?doc=${encodeURIComponent(g.doc_id)}`} className="group grid grid-cols-[5.25rem_minmax(0,1fr)] gap-x-3 py-2 max-md:min-h-11">
        <span className="t-num pt-px text-xs whitespace-nowrap text-ink2">{fmtDay(g.issued_on)}</span>
        <span className="min-w-0 text-[13px] leading-snug text-ink group-hover:text-brand-ink">
          {title ? <L v={title} className="line-clamp-2" /> : <span className="font-mono text-[12px]">{g.number ?? g.doc_id}</span>}
        </span>
      </Link>
    </li>
  )
}

/** The newest gazettes, grouped by kind; the groups flow into two balanced columns. */
function Recent({ data, pcode }: { data: PlaceGovernment; pcode: string }) {
  const { t } = useTranslation('area')
  const kindLabel = useKindLabel()
  const g = data.gazettes
  const groups = g.by_kind.map((k) => ({ ...k, rows: g.recent.filter((r) => r.kind === k.kind) })).filter((k) => k.rows.length > 0)
  if (!groups.length) return null
  return (
    <div>
      <ChartTitle sub={t('government.recentSub')}>{t('government.recentTitle')}</ChartTitle>
      {/* several kinds flow into two balanced columns; one kind alone lets its rows do so */}
      <div className={cn(groups.length > 1 && 'gap-x-10 md:columns-2')}>
        {groups.map((k) => (
          <section key={k.kind} className="mb-5 break-inside-avoid">
            <h4 className="flex flex-wrap items-center gap-x-2 gap-y-1 border-b border-line2 pb-1.5 text-[12.5px] font-medium text-ink">
              {kindLabel(k.kind, k.label)}
              <span className="t-num font-normal text-ink3">{fmtInt(k.count)}</span>
              {k.restricted && <TitleOnly />}
              <Link to={`/gazettes?place=${pcode}&kind=${encodeURIComponent(k.kind)}`} className="ml-auto text-[12px] font-normal text-brand-ink underline-offset-2 hover:underline">
                {t('government.all')}
              </Link>
            </h4>
            <ul className={cn('[&>li:first-child]:border-0', groups.length === 1 && k.rows.length > 1 && 'gap-x-10 md:columns-2')}>
              {k.rows.map((r) => (
                <RecentRow key={r.doc_id} g={r} />
              ))}
            </ul>
          </section>
        ))}
      </div>
    </div>
  )
}

/* ------------------------------ who issues them ------------------------------ */

function IssuerRow({ it, max, color }: { it: PlaceIssuer; max: number; color: string }) {
  const { t } = useTranslation('area')
  const href = it.portfolio_key && it.at ? `/government?at=${it.at}&m=${encodeURIComponent(it.portfolio_key)}` : it.entity_key ? `/government?e=${encodeURIComponent(it.entity_key)}` : null
  const label: ReactNode = (
    <span lang="en" className="line-clamp-2">
      {it.label}
    </span>
  )
  return (
    <li className="mb-3 break-inside-avoid">
      <div className="flex items-baseline justify-between gap-3">
        <span className="min-w-0 text-[13px] leading-snug text-ink">
          {href ? (
            <Link to={href} className="underline-offset-2 hover:text-brand-ink hover:underline">
              {label}
            </Link>
          ) : (
            label
          )}
        </span>
        <span className="t-num shrink-0 text-[13px] font-medium text-ink">{fmtInt(it.count)}</span>
      </div>
      <div className="mt-1 flex items-center gap-2">
        <span className="h-1.5 flex-1 overflow-hidden rounded-full bg-bg4">
          <span className="block h-full rounded-full" style={{ width: `${Math.max(2, (it.count / max) * 100)}%`, background: color }} />
        </span>
        <span className="w-[9.5rem] shrink-0 truncate text-right text-[11px] text-ink3">
          {t(`government.body.${it.body_kind}`)} · {t('government.lastIssued', { year: it.last_issued.slice(0, 4) })}
        </span>
      </div>
    </li>
  )
}

function Issuers({ data }: { data: PlaceGovernment }) {
  const { t } = useTranslation('area')
  const [theme] = useTheme()
  const color = ramp('people', theme)[4]
  const { items, named } = data.issuers
  if (!items.length) return null
  const max = Math.max(...items.map((i) => i.count))
  return (
    <div>
      <ChartTitle sub={t('government.issuersSub', { named: fmtInt(named), total: fmtInt(data.gazettes.total) })}>{t('government.issuersTitle')}</ChartTitle>
      <ol className={cn(items.length > 1 && 'gap-x-10 md:columns-2')}>
        {items.map((it) => (
          <IssuerRow key={it.key} it={it} max={max} color={color} />
        ))}
      </ol>
      <p className="mt-1 max-w-[78ch] border-l-2 border-line2 pl-3 text-[12.5px] leading-relaxed text-ink2">{t('government.issuersNote')}</p>
    </div>
  )
}

/* ------------------------------ the section ------------------------------ */

export function GovernmentSection({ profile, n }: { profile: AreaProfile; n: string }) {
  const { t } = useTranslation('area')
  const text = useLocalizedText()
  const { area } = profile
  const show = hasPlaceGovernment(area.level)
  const q = useQuery(placeGovernmentQuery(area.pcode, show))
  if (!show) return null
  const placeName = text(area.name)
  const data = q.data?.data
  const governor = data?.offices.find((o) => o.office_kind === 'governor')
  const total = data?.gazettes.total ?? 0
  const title = !data
    ? t('government.titleLoading', { place: placeName })
    : governor?.holder
      ? t('government.titleHolder', { name: governor.holder.name, province: text(names(governor.place)), n: fmtInt(total), place: placeName })
      : total > 0
        ? t('government.titleGazettes', { n: fmtInt(total), place: placeName })
        : t('government.titleNone', { place: placeName })
  const block = 'border-t border-line pt-7'
  return (
    <SectionCard
      id="government"
      n={n}
      kicker={t('government.kicker')}
      title={title}
      lead={t('government.lead')}
      source={t('government.source', { from: (data?.archive_from ?? '2010').slice(0, 4) })}
      href={`/gazettes?place=${area.pcode}`}
      hrefLabel={t('government.seeGazettes')}
      sample={q.data?.sample}
    >
      {q.isPending ? (
        <div className="flex flex-col gap-3" aria-busy aria-label={t('government.loading')}>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <Skeleton className="h-28 w-full" />
            <Skeleton className="h-28 w-full" />
          </div>
          <Skeleton className="h-48 w-full" />
        </div>
      ) : q.isError || !data ? (
        <StateBox title={t('government.failed')} tone="bad">
          <Button variant="outline" size="sm" className="mt-1" onClick={() => void q.refetch()}>
            {t('error.retry')}
          </Button>
        </StateBox>
      ) : (
        <div className="flex flex-col gap-7">
          <Offices data={data} placeName={placeName} />
          {total > 0 ? (
            <>
              <div className={block}>
                <Gazettes data={data} placeName={placeName} pcode={area.pcode} />
              </div>
              <div className={block}>
                <Recent data={data} pcode={area.pcode} />
              </div>
              {data.issuers.items.length > 0 && (
                <div className={block}>
                  <Issuers data={data} />
                </div>
              )}
            </>
          ) : (
            <p className={cn(block, 'text-sm text-ink2')}>{t('government.noGazettes', { place: placeName })}</p>
          )}
        </div>
      )}
    </SectionCard>
  )
}
