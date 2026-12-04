import { CalendarDays, ListFilter, MapPin, X } from 'lucide-react'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { DEFAULT_TYPE, FILE_LANGS, type FileLang, type GazetteMeta, type PlaceOption, type SortId } from '@/api/gazettes'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Combobox, type ComboGroup } from '@/components/ui/combobox'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { DetailModal } from '@/components/ui/dialog'
import { useLang } from '@/i18n'
import { pickLocalized, useLocalizedText } from '@/i18n/localized'
import { fmtDate, fmtInt } from '@/lib/format'
import { useMediaQuery } from '@/lib/hooks'
import { cn } from '@/lib/utils'
import { NATIVE } from './FileLinks'
import { kindsOf, RESTRICTED_KINDS, useKindLabel } from './kinds'
import type { useGazetteSearch } from './state'
import { useTypeLabel } from './TypeTabs'

type S = ReturnType<typeof useGazetteSearch>
const iso = (d: Date) => d.toISOString().slice(0, 10)
const daysAgo = (n: number) => iso(new Date(Date.now() - n * 86_400_000))

export type Chip = { id: string; label: string; onRemove: () => void }

/** The filters that are on, as removable chips. `summary` is the same list with the words first, for the follow dialog. */
export function useFilterChips(s: S, places: PlaceOption[], knownPlace?: string) {
  const { t } = useTranslation('gazettes')
  const kindLabel = useKindLabel()
  const typeLabel = useTypeLabel()
  const text = useLocalizedText()
  const { search, set } = s
  return useMemo(() => {
    const chips: Chip[] = []
    for (const k of search.kind) chips.push({ id: `kind-${k}`, label: kindLabel(k), onRemove: () => set({ kind: search.kind.filter((x) => x !== k) }) })
    if (search.from || search.to) {
      const label = search.from && search.to ? t('chips.between', { from: fmtDate(search.from, 'medium'), to: fmtDate(search.to, 'medium') }) : search.from ? t('chips.from', { date: fmtDate(search.from, 'medium') }) : t('chips.to', { date: fmtDate(search.to, 'medium') })
      chips.push({ id: 'date', label, onRemove: () => set({ from: '', to: '' }) })
    }
    if (search.place) {
      const p = places.find((x) => x.pcode === search.place)
      chips.push({ id: 'place', label: p ? text(p.name) : (knownPlace ?? search.place), onRemove: () => set({ place: '' }) })
    }
    if (search.in) chips.push({ id: 'in', label: t('chips.in', { language: NATIVE[search.in] }), onRemove: () => set({ in: '' }) })
    // the type is a tab, not a chip, but it says what a followed search covers
    const words: string[] = [search.type !== DEFAULT_TYPE && typeLabel(search.type), search.q.trim() && `“${search.q.trim()}”`, search.no && t('chips.number', { number: search.no })].filter(Boolean) as string[]
    return { chips, summary: [...words, ...chips.map((c) => c.label)] }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `text`, `kindLabel` and `typeLabel` change with the language, which `t` already tracks
  }, [search, places, knownPlace, set, t, text, kindLabel, typeLabel])
}

/* ---------------- the four controls ---------------- */

function KindList({ s, counts }: { s: S; counts: Record<string, number> }) {
  const { t } = useTranslation('gazettes')
  const kindLabel = useKindLabel()
  const { search, set } = s
  const toggle = (id: string, on: boolean) => set({ kind: on ? [...search.kind, id] : search.kind.filter((x) => x !== id) })
  return (
    <ul className="space-y-0.5">
      {kindsOf(search.type).map((id) => {
        const dom = `gz-kind-${id}`
        const n = counts[id]
        return (
          <li key={id}>
            <label htmlFor={dom} className="flex min-h-11 cursor-pointer items-start gap-2.5 rounded-md px-1.5 py-2 text-[13.5px] text-ink2 hover:bg-bg3 hover:text-ink sm:min-h-9 sm:py-1.5">
              <Checkbox id={dom} className="mt-0.5" checked={search.kind.includes(id)} onCheckedChange={(v) => toggle(id, v === true)} />
              <span className="min-w-0 flex-1">
                <span className="block">{kindLabel(id)}</span>
                {RESTRICTED_KINDS.has(id) && <span className="block text-[11.5px] text-ink3">{t('kinds.titleOnly')}</span>}
              </span>
              {n !== undefined && <span className="t-num font-mono text-[11px] text-ink3">{fmtInt(n)}</span>}
            </label>
          </li>
        )
      })}
    </ul>
  )
}

function DateFields({ s }: { s: S }) {
  const { t } = useTranslation('gazettes')
  const { search, set, invertedDates } = s
  const thisYear = new Date().getFullYear()
  const presets: { id: string; label: string; from: string; to: string }[] = [
    { id: 'week', label: t('date.pastWeek'), from: daysAgo(7), to: '' },
    { id: 'month', label: t('date.pastMonth'), from: daysAgo(30), to: '' },
    { id: 'year', label: t('date.thisYear'), from: `${thisYear}-01-01`, to: '' },
    ...[[2020, 2024], [2015, 2019], [2010, 2014]].map(([a, b]) => ({ id: `${a}`, label: t('date.years', { from: a, to: b }), from: `${a}-01-01`, to: `${b}-12-31` })),
  ]
  const field = 'h-11 w-full rounded-lg border border-line2 bg-bg2 px-2.5 text-base text-ink outline-none focus-visible:border-ink3 sm:h-9 sm:text-[13.5px]'
  return (
    <div className="space-y-3">
      <div className="flex flex-wrap gap-1.5">
        {presets.map((p) => (
          <Button key={p.id} type="button" variant="outline" size="sm" className="h-9 rounded-full sm:h-8" aria-pressed={search.from === p.from && search.to === p.to} onClick={() => set({ from: p.from, to: p.to })}>
            {p.label}
          </Button>
        ))}
      </div>
      <div className="grid grid-cols-2 gap-2">
        <label className="space-y-1 text-xs text-ink3">
          <span>{t('date.from')}</span>
          <input type="date" value={search.from} max={search.to || undefined} onChange={(e) => set({ from: e.target.value })} className={field} aria-invalid={invertedDates || undefined} aria-describedby={invertedDates ? 'gz-date-err' : undefined} />
        </label>
        <label className="space-y-1 text-xs text-ink3">
          <span>{t('date.to')}</span>
          <input type="date" value={search.to} min={search.from || undefined} onChange={(e) => set({ to: e.target.value })} className={field} aria-invalid={invertedDates || undefined} aria-describedby={invertedDates ? 'gz-date-err' : undefined} />
        </label>
      </div>
      {invertedDates && (
        <p id="gz-date-err" role="alert" className="text-[12.5px] text-bad">
          {t('date.inverted')}
        </p>
      )}
    </div>
  )
}

const triggerCls = 'h-9 w-auto min-w-0 max-w-full gap-2 rounded-lg px-3 text-[13px] font-normal sm:h-9'

function PlaceFilter({ s, places, full }: { s: S; places: PlaceOption[]; full: boolean }) {
  const { t } = useTranslation('gazettes')
  const lang = useLang()
  const text = useLocalizedText()
  const value = s.search.place
  const groups = useMemo<ComboGroup<PlaceOption | null>[]>(() => {
    const item = (p: PlaceOption) => ({ value: p.pcode, keywords: [p.name.en ?? '', p.name.si ?? '', p.name.ta ?? '', p.pcode], data: p })
    const sorted = (lvl: 2 | 3) => places.filter((p) => p.level === lvl).sort((a, b) => pickLocalized(a.name, lang).text.localeCompare(pickLocalized(b.name, lang).text, lang))
    return [
      { key: 'any', items: [{ value: '__any', data: null, keywords: [t('place.any')] }] },
      { key: 'd', heading: t('place.districts'), items: sorted(2).map(item) },
      { key: 'ds', heading: t('place.divisions'), items: sorted(3).map(item) },
    ]
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `t` tracks the language
  }, [places, lang, t])
  const current = places.find((p) => p.pcode === value)
  return (
    <Combobox<PlaceOption | null>
      value={value || null}
      onChange={(it) => s.set({ place: it.data?.pcode ?? '' })}
      groups={groups}
      label={t('place.label')}
      description={t('place.description')}
      placeholder={t('place.search')}
      emptyText={t('place.empty')}
      className={full ? 'w-full' : undefined}
      triggerClassName={cn(triggerCls, full && 'w-full')}
      renderItem={(it) => (
        <span className="flex items-baseline justify-between gap-3">
          <span>{it.data ? text(it.data.name) : t('place.any')}</span>
          {it.data && <span className="font-mono text-[11px] text-ink3">{it.data.pcode}</span>}
        </span>
      )}
      renderValue={() => (
        <>
          <MapPin className="size-3.5 shrink-0 text-ink3" aria-hidden />
          <span className="truncate">{value ? (current ? text(current.name) : value) : t('place.any')}</span>
        </>
      )}
    />
  )
}

function LangFilter({ s, meta, full }: { s: S; meta?: GazetteMeta; full: boolean }) {
  const { t } = useTranslation('gazettes')
  const coverage = (l: FileLang) => meta?.text_coverage[l]
  return (
    <Select value={s.search.in || 'any'} onValueChange={(v) => s.set({ in: v === 'any' ? '' : (v as FileLang) })}>
      <SelectTrigger className={cn('h-11 sm:h-9', full ? 'w-full' : 'w-auto min-w-[10rem]')} aria-label={t('lang.label')}>
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        <SelectItem value="any">{t('lang.any')}</SelectItem>
        {FILE_LANGS.map((l) => {
          const c = coverage(l)
          return (
            <SelectItem key={l} value={l} lang={l}>
              {NATIVE[l]}
              {c && <span className="ml-2 text-ink3">{c.searchable > 0 ? t('lang.searchable', { n: fmtInt(c.searchable) }) : t('lang.notYet')}</span>}
            </SelectItem>
          )
        })}
      </SelectContent>
    </Select>
  )
}

export function SortSelect({ s, className }: { s: S; className?: string }) {
  const { t } = useTranslation('gazettes')
  const hasWords = !!s.search.q.trim()
  return (
    <Select value={s.sort} onValueChange={(v) => s.set({ sort: v as SortId })}>
      <SelectTrigger className={cn('h-11 w-auto min-w-[9.5rem] sm:h-9', className)} aria-label={t('sort.label')}>
        <SelectValue />
      </SelectTrigger>
      <SelectContent align="end">
        <SelectItem value="best" disabled={!hasWords}>
          {t('sort.best')}
        </SelectItem>
        <SelectItem value="new">{t('sort.new')}</SelectItem>
        <SelectItem value="old">{t('sort.old')}</SelectItem>
      </SelectContent>
    </Select>
  )
}

/* ---------------- the row and the phone modal ---------------- */

type FiltersProps = {
  s: S
  places: PlaceOption[]
  meta?: GazetteMeta
  kindCounts: Record<string, number>
  /** how many gazettes the filters leave, once known: the count on the phone modal's button */
  total?: number
}

export function Filters({ s, places, meta, kindCounts, total }: FiltersProps) {
  const { t } = useTranslation('gazettes')
  const wide = useMediaQuery('(min-width: 768px)')
  const [open, setOpen] = useState(false)
  const kindCount = s.search.kind.length
  // an Act and a Bill each have one kind: nothing to filter by
  const hasKinds = kindsOf(s.search.type).length > 1
  const coverageNote = t('lang.note')

  if (!wide) {
    return (
      <div className="flex items-center gap-2">
        <Button variant="outline" className="h-11 flex-1 justify-start" aria-haspopup="dialog" onClick={() => setOpen(true)}>
          <ListFilter /> {s.filters ? t('filtersCount', { count: s.filters }) : t('filters')}
        </Button>
        <DetailModal
          open={open}
          onOpenChange={setOpen}
          size="md"
          title={t('filtersTitle')}
          description={t('filtersDescription')}
          bodyClassName="space-y-6 pt-2"
          footerClassName="justify-between"
          footer={
            <>
              <Button type="button" variant="ghost" className="h-11" disabled={!s.filters} onClick={() => s.set({ from: '', to: '', kind: [], place: '', in: '' })}>
                {t('chips.clear')}
              </Button>
              <Button type="button" className="h-11" onClick={() => setOpen(false)}>
                {total == null ? t('filtersShowAny') : t('filtersShow', { count: total, n: fmtInt(total) })}
              </Button>
            </>
          }
        >
          {hasKinds && (
            <section aria-labelledby="gz-f-kind">
              <h3 id="gz-f-kind" className="t-label mb-2">
                {t('kinds.label')}
              </h3>
              <KindList s={s} counts={kindCounts} />
            </section>
          )}
          <section aria-labelledby="gz-f-date">
            <h3 id="gz-f-date" className="t-label mb-2">
              {t('date.label')}
            </h3>
            <DateFields s={s} />
          </section>
          <section aria-labelledby="gz-f-place">
            <h3 id="gz-f-place" className="t-label mb-2">
              {t('place.label')}
            </h3>
            <PlaceFilter s={s} places={places} full />
          </section>
          <section aria-labelledby="gz-f-lang">
            <h3 id="gz-f-lang" className="t-label mb-2">
              {t('lang.label')}
            </h3>
            <LangFilter s={s} meta={meta} full />
            <p className="mt-2 text-[12.5px] leading-relaxed text-ink3">{coverageNote}</p>
          </section>
        </DetailModal>
        <SortSelect s={s} />
      </div>
    )
  }

  return (
    <div className="flex flex-wrap items-center gap-2">
      {hasKinds && (
        <Popover>
          <PopoverTrigger asChild>
            <Button variant="outline" className={triggerCls}>
              <ListFilter aria-hidden /> {kindCount ? t('kinds.some', { count: kindCount }) : t('kinds.all')}
            </Button>
          </PopoverTrigger>
          <PopoverContent className="w-[min(380px,calc(100vw-24px))]">
            <p className="t-label mb-1.5 px-1.5">{t('kinds.label')}</p>
            <KindList s={s} counts={kindCounts} />
          </PopoverContent>
        </Popover>
      )}
      <Popover>
        <PopoverTrigger asChild>
          <Button variant="outline" className={triggerCls}>
            <CalendarDays aria-hidden /> {s.search.from || s.search.to ? t('date.set') : t('date.any')}
          </Button>
        </PopoverTrigger>
        <PopoverContent className="w-[min(400px,calc(100vw-24px))]">
          <p className="t-label mb-2">{t('date.label')}</p>
          <DateFields s={s} />
        </PopoverContent>
      </Popover>
      <PlaceFilter s={s} places={places} full={false} />
      <LangFilter s={s} meta={meta} full={false} />
      <SortSelect s={s} className="ml-auto" />
    </div>
  )
}

/** The filters that are on, as removable chips, and one "Clear all". */
export function FilterChips({ chips, onClear }: { chips: Chip[]; onClear: () => void }) {
  const { t } = useTranslation('gazettes')
  if (chips.length === 0) return null
  return (
    <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label={t('chips.label')}>
      {chips.map((c) => (
        <Badge key={c.id} variant="neutral" className="p-0">
          <button type="button" onClick={c.onRemove} aria-label={t('chips.remove', { name: c.label })} className="pressable inline-flex min-h-8 items-center gap-1.5 rounded-full py-0.5 pr-2 pl-2.5 hover:text-ink">
            {c.label}
            <X className="text-ink3" aria-hidden />
          </button>
        </Badge>
      ))}
      <Button type="button" variant="ghost" size="sm" onClick={onClear}>
        {t('chips.clear')}
      </Button>
    </div>
  )
}
