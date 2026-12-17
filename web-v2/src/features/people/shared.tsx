import { Button } from '@/components/ui/button'
// The pieces every place that shows a minister shares: the face, the holder line (all six states), the marks, and one ledger row.
// One treatment for everyone: greyscale face or initials, plain name, a gazette stamp. No party colour, no honorific.
import { CircleDashed, Clock, Info, Scale, User, type LucideIcon } from 'lucide-react'
import type { ReactNode } from 'react'
import { Trans, useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import type { EvidenceRef, Holder, HolderState, OfficeKind, Person, Portrait, PortfolioHolders, Tenure } from '@/api/civic'
import { Badge } from '@/components/ui/badge'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { fmtDay, GazetteStamp, parseDay } from '@/features/government/shared'
import { PresidentAvatar } from '@/features/government/PresidentAvatar'
import { i18n } from '@/i18n'
import { L } from '@/i18n/localized'
import { fmtInt, fmtList } from '@/lib/format'
import { CORRECTION_URL } from '@/lib/legal'
import { cn } from '@/lib/utils'

/** The one face: the licensed portrait in greyscale, or initials (sizes 20, 28, 40, 56, 96). */
export const PersonAvatar = PresidentAvatar

/** A bigger tap area on touch screens for a small link, without a bigger link. */
export const TOUCH_LINK = "relative [@media(pointer:coarse)]:before:absolute [@media(pointer:coarse)]:before:inset-x-0 [@media(pointer:coarse)]:before:-inset-y-3 [@media(pointer:coarse)]:before:content-['']"

export type PersonLike = { person_key: string; name: string; short_name: string; initials: string; portrait: Portrait | null }

/** The dashed empty face: nobody is named. */
export function HollowAvatar({ size, className }: { size: 20 | 28 | 40 | 56; className?: string }) {
  return (
    <span aria-hidden style={{ width: size, height: size }} className={cn('inline-flex shrink-0 items-center justify-center rounded-full border border-dashed border-line2 bg-transparent text-ink3', className)}>
      <User style={{ width: size * 0.5, height: size * 0.5 }} />
    </span>
  )
}

/** The page of a person, reached through an office. The name is data: `<L>` sets its language. */
export function PersonLink({ person, className, short = false }: { person: Pick<PersonLike, 'person_key' | 'name' | 'short_name'>; className?: string; short?: boolean }) {
  return (
    <Link to={`/people/${encodeURIComponent(person.person_key)}`} title={person.name} className={cn('min-w-0 rounded-sm underline-offset-2 hover:text-brand-ink hover:underline', TOUCH_LINK, className)}>
      <L v={short ? person.short_name : person.name} marker={false} />
    </Link>
  )
}

/* ---------------- marks ---------------- */

export type MarkKind = 'acting' | 'contested' | 'review'
const MARKS: Record<MarkKind, { Icon: LucideIcon; cls: string }> = {
  acting: { Icon: Clock, cls: 'border-line2 text-ink2' },
  contested: { Icon: Scale, cls: 'border-warn/40 bg-warn-soft text-warn' },
  review: { Icon: CircleDashed, cls: 'border-dashed border-line2 text-ink2' },
}

/** Acting, contested or needs review: always an icon and a word, never a colour alone. Hover or focus says what it means. */
export function OfficeMark({ kind, className }: { kind: MarkKind; className?: string }) {
  const { t } = useTranslation('people')
  const { Icon, cls } = MARKS[kind]
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Badge variant="outline" tabIndex={0} className={cn('h-5 shrink-0 px-1.5 text-[11px] font-medium outline-offset-2', cls, className)}>
          <Icon aria-hidden />
          {t(`mark.word.${kind}`)}
        </Badge>
      </TooltipTrigger>
      <TooltipContent className="max-w-64 leading-snug">{t(`mark.note.${kind}`)}</TooltipContent>
    </Tooltip>
  )
}

/** The marks a row of the record carries. */
export function marksOf(x: { basis: string; verified: boolean; contested: boolean }): MarkKind[] {
  const out: MarkKind[] = []
  if (x.basis === 'acting') out.push('acting')
  if (x.contested) out.push('contested')
  if (!x.verified) out.push('review')
  return out
}

/** The dashed ring a needs-review face gets, in place of the solid one. */
export const REVIEW_RING = 'ring-0 outline outline-dashed outline-line2 outline-offset-1'

/* ---------------- words ---------------- */

const BASES = ['elected', 'elected_by_parliament', 'appointed', 'acting', 'succession'] as const
const ENDINGS = ['term_end', 'resigned', 'removed', 'dissolved', 'died', 'replaced', 'restructured', 'annulled'] as const
const KINDS = ['head_of_state', 'head_of_government', 'speaker', 'cabinet_minister', 'non_cabinet_minister', 'state_minister', 'deputy_minister', 'ministry_secretary'] as const
const among = <T extends string>(list: readonly T[], x: string): x is T => (list as readonly string[]).includes(x)

/** "Appointed by the President", or null for a basis we have no wording for (the row then leaves it out). */
export function basisWord(basis: string): string | null {
  return among(BASES, basis) ? i18n.t(`people:basis.${basis}`) : null
}
/** "resigned", or "still in office" when it has not ended. */
export function endingWord(endedBy: string | null): string | null {
  if (!endedBy) return i18n.t('people:ending.none')
  return among(ENDINGS, endedBy) ? i18n.t(`people:ending.${endedBy}`) : null
}
export function officeKindWord(kind: OfficeKind | string): string {
  return among(KINDS, kind) ? i18n.t(`people:kind.${kind}`) : i18n.t('people:kind.other')
}

/** "2 years 4 months", "11 months", "12 days": calendar months between two days, in the active language. */
export function fmtDuration(from: string, to: string): string {
  const a = parseDay(from)
  const b = parseDay(to)
  let months = (b.getFullYear() - a.getFullYear()) * 12 + b.getMonth() - a.getMonth()
  if (b.getDate() < a.getDate()) months -= 1
  if (months >= 12) {
    const y = Math.floor(months / 12)
    const m = months % 12
    const years = i18n.t('people:duration.years', { count: y, n: fmtInt(y) })
    return m ? i18n.t('people:duration.pair', { first: years, second: i18n.t('people:duration.months', { count: m, n: fmtInt(m) }) }) : years
  }
  if (months >= 1) return i18n.t('people:duration.months', { count: months, n: fmtInt(months) })
  const days = Math.max(1, Math.round((b.getTime() - a.getTime()) / 86_400_000))
  return i18n.t('people:duration.days', { count: days, n: fmtInt(days) })
}

/* ---------------- the holder line ---------------- */

export type HolderInfo = { holder_state: HolderState } & Partial<Pick<PortfolioHolders, 'holder' | 'other_holders' | 'last_holder'>>

/** The proof stamp of an appointment, or an empty slot of the same size. */
export function Stamp({ ev }: { ev: EvidenceRef | null | undefined }) {
  if (!ev) return <span className="size-6" aria-hidden />
  return <GazetteStamp variant="icon" docId={ev.doc_id} number={ev.number} page={ev.page} />
}

function NoneInfo() {
  const { t } = useTranslation('people')
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button variant="inline" type="button" aria-label={t('holder.none.infoLabel')} className={cn('pressable inline-flex size-6 shrink-0 items-center justify-center rounded-md text-ink3 hover:bg-bg4 hover:text-ink', TOUCH_LINK)}>
          <Info className="size-4" aria-hidden />
        </Button>
      </PopoverTrigger>
      <PopoverContent className="w-72 text-[13px] leading-relaxed text-ink2">
        <p>{t('holder.none.why')}</p>
        <a href={CORRECTION_URL} target="_blank" rel="noreferrer" className="mt-2 inline-block text-brand-ink underline-offset-2 hover:underline">
          {t('holder.none.tell')}
        </a>
      </PopoverContent>
    </Popover>
  )
}

/**
 * Who is in charge of a ministry, in one line: face, name, caption, marks, and the stamp of the gazette that proves it.
 * All six states say something; none is blank and none guesses. `sm` is the card and the chart (28px face); `md` the sheet and panels (40px).
 */
export function HolderLine({ info, coverageFrom, size = 'sm', cell = false, className }: { info: HolderInfo; coverageFrom?: string | null; size?: 'sm' | 'md'; /** a table cell: no stamp (its own column) and no caption for a named minister (its own "Since" column) */ cell?: boolean; className?: string }) {
  const { t } = useTranslation('people')
  const av = size === 'sm' ? 28 : 40
  const { holder_state: state, holder, other_holders = [], last_holder } = info
  const nameCls = cn('block max-w-full truncate font-medium text-ink', size === 'sm' ? 'text-sm' : 'text-[15px]')
  const cap = 't-num block truncate text-xs text-ink2'

  let lead: ReactNode = <HollowAvatar size={av} />
  let primary: ReactNode = null
  let marks: MarkKind[] = []
  let caption: ReactNode = null
  let stamp: EvidenceRef | null | undefined = null
  let extra: ReactNode = null

  if ((state === 'known' || state === 'held_by_president') && holder) {
    marks = marksOf(holder)
    lead = <PersonAvatar person={holder} size={av} className={cn(!holder.verified && REVIEW_RING)} />
    primary = <PersonLink person={holder} className={nameCls} />
    caption = state === 'held_by_president' ? t('holder.heldBy') : holder.basis === 'acting' ? t('holder.actingSince', { date: fmtDay(holder.from) }) : t('holder.since', { date: fmtDay(holder.from) })
    stamp = holder.evidence
  } else if (state === 'vacant') {
    primary = <span className={nameCls}>{t('holder.vacantSince', { date: last_holder?.to ? fmtDay(last_holder.to) : '' })}</span>
    caption = last_holder ? <Trans t={t} i18nKey="holder.lastWas" components={{ 1: <PersonLink person={last_holder} short /> }} values={{ name: last_holder.short_name }} /> : t('holder.noSuccessor')
    stamp = last_holder?.end_evidence
  } else if (state === 'multiple' && holder) {
    const all = [holder, ...other_holders]
    lead = (
      <span className="flex -space-x-2">
        {all.slice(0, 2).map((h) => (
          <PersonAvatar key={h.person_key} person={h} size={av} className="outline outline-2 outline-bg2" />
        ))}
      </span>
    )
    primary = <span className={nameCls}>{t('holder.multiple', { count: all.length, n: fmtInt(all.length) })}</span>
    marks = ['review']
    caption = <span lang="en">{fmtList(all.map((h) => h.short_name))}</span>
  } else if (state === 'not_covered') {
    lead = null
    caption = coverageFrom ? t('holder.notCovered', { date: fmtDay(coverageFrom) }) : t('holder.notCoveredNoDate')
  } else {
    // none_found, or a state the engine has not sent yet
    primary = <span className={cn(nameCls, state === 'none_found' ? 'text-ink' : 'text-ink3')}>{t('holder.noneNamed')}</span>
    caption = t('holder.noneNamedNote')
    if (state === 'none_found') extra = <NoneInfo />
  }

  return (
    <div className={cn('grid items-start gap-x-2.5', lead ? (cell ? 'grid-cols-[auto_minmax(0,1fr)]' : 'grid-cols-[auto_minmax(0,1fr)_auto]') : cell ? 'grid-cols-[minmax(0,1fr)]' : 'grid-cols-[minmax(0,1fr)_auto]', className)} data-holder={state}>
      {lead && <div className="shrink-0 pt-0.5">{lead}</div>}
      <div className="min-w-0">
        {primary && (
          <div className="flex min-w-0 items-center gap-1.5">
            {primary}
            {marks.map((m) => (
              <OfficeMark key={m} kind={m} />
            ))}
          </div>
        )}
        {!(cell && state === 'known') && <p className={cn(cap, !primary && 'text-ink3')}>{caption}</p>}
      </div>
      {cell ? null : state === 'not_covered' ? <span /> : (extra ?? <Stamp ev={stamp} />)}
    </div>
  )
}

/** The holder of a ministry as one short plain line: the chart's third line, and (as `text`) the words a screen reader hears. */
export function holderBrief(info: Partial<HolderInfo>): { text: string; person: Holder | null; suffix: string | null; hollow: boolean; review: boolean } {
  const state = info.holder_state
  const h = info.holder ?? null
  if ((state === 'known' || state === 'held_by_president') && h) {
    const suffix = state === 'held_by_president' ? i18n.t('people:node.president') : h.basis === 'acting' ? i18n.t('people:node.acting') : null
    return { text: suffix ? `${h.short_name} · ${suffix}` : h.short_name, person: h, suffix, hollow: false, review: !h.verified }
  }
  if (state === 'vacant') return { text: i18n.t('people:node.vacant'), person: null, suffix: null, hollow: true, review: false }
  if (state === 'multiple') {
    const n = 1 + (info.other_holders?.length ?? 0)
    return { text: i18n.t('people:holder.multiple', { count: n, n: fmtInt(n) }), person: null, suffix: null, hollow: false, review: true }
  }
  if (state === 'none_found') return { text: i18n.t('people:holder.noneNamed'), person: null, suffix: null, hollow: true, review: false }
  return { text: '', person: null, suffix: null, hollow: true, review: false }
}

/* ---------------- one row of the ledger ---------------- */

/** What a ledger row shows, whether it came from a person's page or from a ministry's tenures. */
export type TenureLike = {
  office_key: string
  office_kind?: OfficeKind | string
  /** the title as the gazette printed it */
  title: string
  portfolio_key?: string | null
  from: string
  to: string | null
  basis: string
  ended_by: string | null
  evidence: EvidenceRef | null
  end_evidence: EvidenceRef | null
  evidence_url: string | null
  verified: boolean
  contested: boolean
  person?: PersonLike
}
export const tenureOfHolder = (h: Holder): TenureLike => ({ ...h, title: h.title_printed ?? h.office_title ?? h.office_key, person: h })
export const tenureOfPerson = (t: Tenure): TenureLike => ({ ...t, title: t.title_printed ?? t.title })

/** The title of an office: a ministry's printed title is data (`<L>`); President and Prime Minister are ours to translate. */
export function OfficeTitle({ row }: { row: Pick<TenureLike, 'office_kind' | 'title'> }) {
  const { t } = useTranslation('people')
  if (row.office_kind === 'head_of_state') return <>{t('kind.head_of_state')}</>
  if (row.office_kind === 'head_of_government') return <>{t('kind.head_of_government')}</>
  return <L v={row.title} marker={false} />
}

/** The gazette's own words for the day a tenure began or ended, as a quote, plus the stamps. */
export function TenureRow({ row, today, showPerson = false, compact = false, id, selected = false, className }: { row: TenureLike; today: string; showPerson?: boolean; /** one column and no quote: for a narrow panel such as the ministry sheet */ compact?: boolean; id?: string; selected?: boolean; className?: string }) {
  const { t } = useTranslation('people')
  const marks = marksOf(row)
  const basis = basisWord(row.basis)
  const ending = endingWord(row.ended_by)
  const link = row.portfolio_key && row.office_kind === 'cabinet_minister' ? `/government?at=${row.from}&m=${encodeURIComponent(row.portfolio_key)}` : null
  const title = <OfficeTitle row={row} />
  return (
    <li
      id={id}
      tabIndex={id ? -1 : undefined}
      data-selected={selected || undefined}
      className={cn(
        'grid scroll-mt-40 grid-cols-1 gap-x-6 gap-y-1.5 border-t border-line py-4 outline-none data-[flash=true]:ring-2 data-[flash=true]:ring-brand data-[flash=true]:ring-offset-4 data-[flash=true]:ring-offset-bg',
        !compact && 'sm:grid-cols-[11rem_minmax(0,1fr)] sm:gap-y-0',
        className,
      )}
    >
      <div>
        <p className="t-num text-sm font-medium text-ink">
          {fmtDay(row.from)} – {row.to ? fmtDay(row.to) : t('ledger.now')}
        </p>
        <p className="t-num text-xs text-ink2">{fmtDuration(row.from, row.to ?? today)}</p>
      </div>
      <div className="flex min-w-0 flex-col gap-1.5">
        {showPerson && row.person && (
          <p className="flex min-w-0 items-center gap-2 text-sm font-semibold text-ink">
            <PersonAvatar person={row.person} size={28} className={cn(!row.verified && REVIEW_RING)} />
            <PersonLink person={row.person} className="truncate" />
          </p>
        )}
        <h3 className={cn('text-base leading-snug font-semibold tracking-tight text-ink', showPerson && 'text-sm font-medium')}>
          {link ? (
            <Link to={link} className="underline-offset-2 hover:text-brand-ink hover:underline">
              {title}
            </Link>
          ) : (
            title
          )}
        </h3>
        <p className="text-sm text-ink2">{[basis, ending].filter(Boolean).join(' · ')}</p>
        {marks.length > 0 && (
          <p className="flex flex-wrap items-center gap-1.5">
            {marks.map((m) => (
              <OfficeMark key={m} kind={m} />
            ))}
          </p>
        )}
        {row.contested && (
          <p className="max-w-[62ch] text-sm text-ink2">
            {t('ledger.contested')}
            {row.evidence_url && (
              <>
                {' '}
                <a href={row.evidence_url} target="_blank" rel="noreferrer" className="text-brand-ink underline-offset-2 hover:underline">
                  {t('ledger.courtRuling')}
                </a>
              </>
            )}
          </p>
        )}
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-xs text-ink2">
          {row.evidence ? (
            <span className="flex items-center gap-1.5">
              {t('ledger.began')} <GazetteStamp docId={row.evidence.doc_id} number={row.evidence.number} page={row.evidence.page} />
            </span>
          ) : (
            <span>{t('ledger.noGazette')}</span>
          )}
          {row.end_evidence && (
            <span className="flex items-center gap-1.5">
              {t('ledger.ended')} <GazetteStamp docId={row.end_evidence.doc_id} number={row.end_evidence.number} page={row.end_evidence.page} />
            </span>
          )}
        </div>
        {!compact && row.evidence?.quote && (
          <blockquote lang="en" className="max-w-[72ch] border-l-2 border-line pl-3 text-sm text-ink2 italic">
            {row.evidence.quote}
          </blockquote>
        )}
      </div>
    </li>
  )
}

/** The offices a person holds today, one per line of the header: used by the person page and the over-time popover. */
export const currentOffices = (p: Pick<Person, 'tenures' | 'current'>): TenureLike[] =>
  p.current && p.current.length ? p.current.map(tenureOfHolder) : p.tenures.filter((x) => !x.to).map(tenureOfPerson)

/** A stretch with nobody in the office, in place in a list: hatched, never a blank. */
export function GapRow({ gap, className }: { gap: { from: string; to: string; days: number; office_kind: OfficeKind | string }; className?: string }) {
  const { t } = useTranslation('people')
  const duration = fmtDuration(gap.from, gap.to)
  return (
    <li className={cn('flex items-start gap-3 border-t border-line py-3 text-sm text-ink2', className)}>
      <span aria-hidden className="mt-0.5 inline-block h-5 w-8 shrink-0 rounded-sm border border-line2/60 opacity-60" style={{ backgroundImage: 'repeating-linear-gradient(45deg, var(--ink3) 0 1px, transparent 1px 6px)' }} />
      <span>
        <span className="t-num block text-ink">
          {fmtDay(gap.from)} – {fmtDay(gap.to)}
        </span>
        {gap.office_kind === 'cabinet_minister' ? t('gap.minister', { duration }) : t('gap.other', { office: officeKindWord(gap.office_kind).toLocaleLowerCase(), duration })}
      </span>
    </li>
  )
}
