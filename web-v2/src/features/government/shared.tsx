import { Button } from '@/components/ui/button'
// Small things the Government view's parts share: colours, dates, the gazette PDF link, the sample note.
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { ArrowRight, FileText, Minus, Plus, type LucideIcon } from 'lucide-react'
import type { CSSProperties, ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { documentQuery, gazettePdf, gazetteNumber, isApplied, KINDS, lazyMap, pdfLangFor, type EntityKind, type Instrument, type Portrait, type PresidentTerm } from '@/api/civic'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { i18n, useLang } from '@/i18n'
import { fmtDate } from '@/lib/format'
import { categorical } from '@/lib/palettes'
import type { Theme } from '@/lib/hooks'
import { cn } from '@/lib/utils'

/** What a gazette is, in words a citizen would use. One map for the whole page: the timeline legend, aria labels, badges. */
export type MarkState = 'baseline' | 'supplement' | 'applied' | 'pending' | 'unread'
const MARK_STATES: readonly MarkState[] = ['baseline', 'supplement', 'applied', 'pending', 'unread']
export const MARK_LABEL: Record<MarkState, string> = lazyMap(MARK_STATES, (k) => i18n.t(`government:mark.label.${k}`))
export const MARK_NOTE: Record<MarkState, string> = lazyMap(MARK_STATES, (k) => i18n.t(`government:mark.note.${k}`))
/** Which of the five a gazette is: an amendment counts as read when its changes are applied; a list when its schedule was read. */
export function markState(i: Pick<Instrument, 'kind' | 'portfolios' | 'status'>): MarkState {
  if (i.kind === 'amendment') return isApplied(i) ? 'applied' : 'pending'
  if (i.portfolios <= 0) return 'unread'
  return i.kind === 'supplement' ? 'supplement' : 'baseline'
}

/** Institution kinds in plain words ("other" is not a real category: it is what our name matching could not sort). */
export const KIND_PLAIN: Record<EntityKind, string> = lazyMap(KINDS, (k) => i18n.t(`government:kind.plain.${k}`))
export const KIND_NOTE: Record<EntityKind, string> = lazyMap(KINDS, (k) => i18n.t(`government:kind.note.${k}`))

/** One colour per kind, fixed order (the contract's order), from the categorical set. */
export const kindColor = (kind: EntityKind, theme: Theme) => (kind === 'other' ? 'var(--ink3)' : categorical(theme)[Math.max(0, KINDS.indexOf(kind))])
/** Fill for a kind's swatch: solid colour, or (for "Not classified") a hollow grey ring. */
export const kindFill = (kind: EntityKind, theme: Theme): CSSProperties =>
  kind === 'other' ? { background: 'transparent', boxShadow: 'inset 0 0 0 1.5px var(--ink3)' } : { background: kindColor(kind, theme) }

/** A stable colour per ministry key; only the history drawer uses it, to tell a ministry's rows apart. Colour elsewhere means kind of institution only. */
export function ministryColor(key: string, theme: Theme) {
  let h = 0
  for (let i = 0; i < key.length; i++) h = (h * 31 + key.charCodeAt(i)) >>> 0
  const set = categorical(theme)
  return set[h % set.length]
}

/** "25 Nov 2024" from "2024-11-25", in the active language; "today" (translated) for no date. */
export function fmtDay(iso: string | null | undefined) {
  if (!iso) return i18n.t('government:date.today')
  return fmtDate(iso.slice(0, 10), 'medium')
}
export const isoDay = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`
/** Local-noon date from an ISO day, so day arithmetic never crosses a DST edge. */
export const parseDay = (iso: string) => {
  const [y, m, d] = iso.slice(0, 10).split('-').map(Number)
  return new Date(y, m - 1, d, 12)
}
export const isDay = (s: string | null): s is string => !!s && /^\d{4}-\d{2}-\d{2}$/.test(s) && !Number.isNaN(parseDay(s).getTime())

/** a bigger tap area on touch screens, without a bigger chip */
const TOUCH = "relative [@media(pointer:coarse)]:before:absolute [@media(pointer:coarse)]:before:-inset-x-1 [@media(pointer:coarse)]:before:-inset-y-2.5 [@media(pointer:coarse)]:before:content-['']"

export type StampProps = {
  docId: string
  /** the gazette number ("2412/08"); leave it out when the gazette is already named nearby */
  number?: string
  page?: number | null
  variant?: 'stamp' | 'inline' | 'icon'
  label?: string
  className?: string
}
/** The one proof stamp: a small mono chip that opens the gazette PDF at the page. Mono type on this page means "this is from the gazette". */
export function GazetteStamp({ docId, number, page, variant = 'stamp', label, className }: StampProps) {
  const { t } = useTranslation('government')
  const lang = useLang()
  const qc = useQueryClient()
  const full = number ?? gazetteNumber(docId)
  const name = page ? t('stamp.namePage', { number: full, page }) : t('stamp.name', { number: full })
  const aria = t('stamp.aria', { name })
  // the PDF in the reader's language when the gazette has one (read from the cache; fetched the first time the stamp is pointed at, so the click already knows)
  const doc = useQuery({ ...documentQuery(docId), enabled: false })
  const href = gazettePdf(docId, page, pdfLangFor(doc.data?.data, lang))
  const warm = lang === 'en' ? {} : { onPointerEnter: () => void qc.prefetchQuery(documentQuery(docId)), onFocus: () => void qc.prefetchQuery(documentQuery(docId)) }
  if (variant === 'inline') {
    return (
      <a href={href} target="_blank" rel="noreferrer" aria-label={aria} {...warm} className={cn('text-brand-ink underline-offset-2 hover:underline', className)}>
        {label ?? name}
      </a>
    )
  }
  if (variant === 'icon') {
    return (
      <Tooltip>
        <TooltipTrigger asChild>
          <Button asChild variant="inline">
            <a
              href={href}
              target="_blank"
              rel="noreferrer"
              aria-label={aria}
              {...warm}
              className={cn('pressable inline-flex size-6 shrink-0 items-center justify-center rounded-md text-ink3 hover:bg-bg4 hover:text-brand-ink', TOUCH, className)}
            >
              <FileText className="size-3.5" aria-hidden />
            </a>
          </Button>
        </TooltipTrigger>
        <TooltipContent>{name}</TooltipContent>
      </Tooltip>
    )
  }
  const text = label ?? (number ? (page ? `${number} · ${t('stamp.page', { page })}` : number) : page ? t('stamp.page', { page }) : 'PDF')
  return (
    <Button asChild variant="inline">
      <a
        href={href}
        target="_blank"
        rel="noreferrer"
        aria-label={aria}
        {...warm}
        className={cn(
          'pressable inline-flex h-6 shrink-0 items-center gap-1 rounded-md border border-line bg-bg3 px-1.5 font-mono text-[11px] whitespace-nowrap text-ink2 hover:border-line2 hover:bg-bg4 hover:text-brand-ink',
          TOUCH,
          className,
        )}
      >
        <FileText className="size-3" aria-hidden />
        {text}
      </a>
    </Button>
  )
}

/** A section heading that asks the question the block answers. */
export function Question({ id, title, note, action, className }: { id?: string; title: string; note?: ReactNode; action?: ReactNode; className?: string }) {
  return (
    <div className={cn('flex flex-wrap items-end justify-between gap-x-6 gap-y-2', className)}>
      <div className="min-w-0">
        <h2 id={id} className="t-h3">
          {title}
        </h2>
        {note && <p className="mt-1 text-sm text-ink2">{note}</p>}
      </div>
      {action}
    </div>
  )
}

/** Added, removed, moved: always an icon and a word as well as a colour. `moved` takes `categorical(theme)[3]`. */
export const CHANGE_TONE: Record<'added' | 'removed' | 'moved', { readonly word: string; Icon: LucideIcon; text: string; bar: string }> = {
  added: { get word() { return i18n.t('government:change.added') }, Icon: Plus, text: 'text-ok', bar: 'bg-ok' },
  removed: { get word() { return i18n.t('government:change.removed') }, Icon: Minus, text: 'text-bad', bar: 'bg-bad' },
  moved: { get word() { return i18n.t('government:change.moved') }, Icon: ArrowRight, text: 'text-ink', bar: '' },
}

/** A person's terms as one run: back-to-back terms of one person join (Wickremesinghe: acting, then elected by Parliament). */
export type MergedTerm = PresidentTerm & {
  /** the acting stretch inside a merged term, else null */
  acting_from: string | null
  acting_to: string | null
}
export function mergeTerms(presidents: PresidentTerm[]): MergedTerm[] {
  const out: MergedTerm[] = []
  for (const t of [...presidents].sort((a, b) => a.from.localeCompare(b.from))) {
    const acting = t.basis === 'acting'
    const prev = out[out.length - 1]
    if (prev && prev.person_key === t.person_key && prev.to === t.from) {
      prev.to = t.to
      prev.basis = t.basis
      prev.ended_by = t.ended_by
      prev.end_evidence = t.end_evidence
      prev.evidence = prev.evidence ?? t.evidence
      prev.verified = prev.verified && t.verified
      if (acting) (prev.acting_from = t.from), (prev.acting_to = t.to)
    } else out.push({ ...t, acting_from: acting ? t.from : null, acting_to: acting ? t.to : null })
  }
  return out
}
/** The term in force on a day (`from` inclusive, `to` exclusive). */
export const presidentAt = (terms: MergedTerm[], iso: string): MergedTerm | null => terms.find((t) => iso >= t.from && (t.to === null || iso < t.to)) ?? null

/**
 * The day "Show this term" moves the date to: the first full list issued in the term (not the first day of the term, when the
 * previous President's lists are still in force). With no list in the term, the later of the term's first day and the record's first day.
 */
export function termLanding(term: MergedTerm, instruments: Pick<Instrument, 'kind' | 'effective_from' | 'portfolios'>[], first: string): string {
  const hit = instruments
    .filter((i) => i.kind !== 'amendment' && i.portfolios > 0 && i.effective_from >= term.from && (term.to === null || i.effective_from < term.to))
    .sort((a, b) => a.effective_from.localeCompare(b.effective_from))[0]
  return hit ? hit.effective_from : term.from > first ? term.from : first
}

/** An official Parliament photo: all rights reserved, no reuse licence (never shown as PD or CC). */
export const isOfficialPortrait = (portrait: Portrait | null | undefined): boolean => portrait?.rights_class === 'official_all_rights_reserved'

/** The licence as shown: the Commons licence id, or "© all rights reserved" for an official photo. */
export const licenceLabel = (portrait: Portrait): string => (isOfficialPortrait(portrait) ? i18n.t('government:credit.allRights') : portrait.licence)

/**
 * "Artist · licence" for a portrait, built from the two reliable fields (never `credit`). The artist is cut at 60 characters.
 * An official photo reads "Parliament of Sri Lanka · © all rights reserved".
 */
export function creditLine(portrait: Portrait | null | undefined): string {
  if (!portrait) return i18n.t('government:credit.none')
  if (isOfficialPortrait(portrait)) return i18n.t('government:credit.official')
  const artist = portrait.artist.length > 60 ? `${portrait.artist.slice(0, 59).trimEnd()}…` : portrait.artist
  return [artist, portrait.licence].filter(Boolean).join(' · ')
}
/** "has" for today (or later), "had" for any earlier day. */
export const verbFor = (at: string, today: string): 'has' | 'had' => (at >= today ? 'has' : 'had')

export function KindDot({ kind, theme }: { kind: EntityKind; theme: Theme }) {
  return <span className="block size-2 shrink-0 rounded-full" style={kindFill(kind, theme)} title={KIND_PLAIN[kind]} role="img" aria-label={KIND_PLAIN[kind]} />
}

/** Text with the part matching `q` marked. */
export function Mark({ text, q }: { text: string; q: string }): ReactNode {
  const needle = q.trim().toLowerCase()
  if (needle.length < 1) return text
  const at = text.toLowerCase().indexOf(needle)
  if (at < 0) return text
  return (
    <>
      {text.slice(0, at)}
      <mark className="rounded-[3px] bg-warn-soft px-0.5 text-ink [box-decoration-break:clone]">{text.slice(at, at + needle.length)}</mark>
      {text.slice(at + needle.length)}
    </>
  )
}

export function StateBox({ title, children, tone = 'neutral' }: { title: string; children?: ReactNode; tone?: 'neutral' | 'bad' }) {
  return (
    <div role={tone === 'bad' ? 'alert' : 'status'} className={cn('rounded-2xl border border-dashed p-8 text-center', tone === 'bad' ? 'border-bad/40 bg-bad-soft' : 'border-line2 bg-bg2')}>
      <p className="text-[15px] font-semibold tracking-tight text-ink">{title}</p>
      {children && <div className="mx-auto mt-2 max-w-[56ch] text-[13.5px] leading-relaxed text-ink2">{children}</div>}
    </div>
  )
}
