// "Who has been minister of this subject?" (design spec 2, section 1.8). Ministries are renamed and merged, so the subject is followed through each
// printed name by its portfolio family. Each bar is one appointment; the same facts are always in the list. Everything is worked out from the tenures the API sends.
import { useQuery } from '@tanstack/react-query'
import { ChevronsUpDown } from 'lucide-react'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { familiesQuery, familyTenuresQuery, type Family, type FamilyTenures, type Holder, type OfficeKind } from '@/api/civic'
import { SampleMark } from '@/components/common/bits'
import { Button } from '@/components/ui/button'
import { Combobox, type ComboGroup } from '@/components/ui/combobox'
import { Skeleton } from '@/components/ui/skeleton'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { GapRow, marksOf, OfficeMark, PersonAvatar, PersonLink, basisWord, endingWord, fmtDuration, tenureOfHolder, TenureRow, REVIEW_RING, officeKindWord, Stamp } from '@/features/people/shared'
import { TenureStrip, type StripBar, type StripLane } from '@/features/people/TenureStrip'
import { L } from '@/i18n/localized'
import { fmtInt } from '@/lib/format'
import { useMediaQuery } from '@/lib/hooks'
import { cn } from '@/lib/utils'
import { fmtDay, Question, StateBox, type MergedTerm } from '../shared'
import { daysBetween, ledgerItems, ministerStats } from './ministerStats'
import { RequestId } from '@/components/common/RequestId'

/** Lanes of the chart, top to bottom; a lane the subject never had is left out. */
const LANE_KINDS: OfficeKind[] = ['cabinet_minister', 'non_cabinet_minister', 'state_minister', 'deputy_minister', 'ministry_secretary']

const barId = (h: Holder) => `${h.person_key}|${h.office_key}|${h.from}`
const toneOf = (h: Holder): StripBar['tone'] => {
  const m = marksOf(h)
  return m.includes('contested') ? 'contested' : m.includes('review') ? 'review' : m.includes('acting') ? 'acting' : 'plain'
}

/** What a click on a bar shows: the person, the printed title, the dates, how it began and ended, and the two stamps. */
function BarCard({ h, today }: { h: Holder; today: string }) {
  const { t } = useTranslation('people')
  const ending = endingWord(h.ended_by)
  const basis = basisWord(h.basis)
  return (
    <div className="flex flex-col gap-2.5">
      <div className="flex items-center gap-3">
        <PersonAvatar person={h} size={40} className={cn(!h.verified && REVIEW_RING)} />
        <div className="min-w-0">
          <PersonLink person={h} className="block truncate text-sm font-semibold text-ink" />
          <p className="text-xs text-ink2">{officeKindWord(h.office_kind)}</p>
        </div>
      </div>
      <p className="text-sm leading-snug text-ink">
        <L v={h.title_printed ?? h.office_key} marker={false} />
      </p>
      <p className="t-num text-xs text-ink2">
        {fmtDay(h.from)} – {h.to ? fmtDay(h.to) : t('ledger.now')} · {fmtDuration(h.from, h.to ?? today)}
      </p>
      <p className="text-xs text-ink2">{[basis, ending].filter(Boolean).join(' · ')}</p>
      {marksOf(h).length > 0 && (
        <p className="flex flex-wrap gap-1.5">
          {marksOf(h).map((m) => (
            <OfficeMark key={m} kind={m} />
          ))}
        </p>
      )}
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-xs text-ink2">
        {h.evidence && (
          <span className="flex items-center gap-1.5">
            {t('ledger.began')} <Stamp ev={h.evidence} />
          </span>
        )}
        {h.end_evidence && (
          <span className="flex items-center gap-1.5">
            {t('ledger.ended')} <Stamp ev={h.end_evidence} />
          </span>
        )}
      </div>
    </div>
  )
}

function Summary({ data, today }: { data: FamilyTenures; today: string }) {
  const { t } = useTranslation('people')
  const stats = ministerStats(data, today)
  if (!stats.ministers) return null
  const first = data.tenures.filter((x) => x.office_kind === 'cabinet_minister').sort((a, b) => a.from.localeCompare(b.from))[0]
  const parts = [t('ministers.stats.people', { count: stats.ministers, n: fmtInt(stats.ministers), span: fmtDuration(first.from, today) })]
  if (stats.longest) parts.push(t('ministers.stats.longest', { name: stats.longest.person.name, duration: fmtDuration(stats.longest.from, stats.longest.to ?? today) }))
  const gapDays = stats.gaps.reduce((n, g) => n + g.days, 0)
  parts.push(stats.gaps.length ? t('ministers.stats.gaps', { count: stats.gaps.length, n: fmtInt(stats.gaps.length), total: t('duration.days', { count: gapDays, n: fmtInt(gapDays) }) }) : t('ministers.stats.noGaps'))
  return (
    <p className="max-w-[80ch] text-sm text-ink2" role="status">
      {parts.join(' · ')}
    </p>
  )
}

export type MinistersOverTimeProps = {
  today: string
  terms: MergedTerm[]
  /** the subject in the URL (`who`), or null */
  who: string | null
  onWho(familyKey: string | null): void
}

export function MinistersOverTime({ today, terms, who, onWho }: MinistersOverTimeProps) {
  const { t } = useTranslation('people')
  const wide = useMediaQuery('(min-width: 640px)')
  const families = useQuery(familiesQuery())
  const list = families.data?.data
  const [pick, setPick] = useState<'chart' | 'list' | null>(null)
  const view = pick ?? (wide ? 'chart' : 'list')
  const [open, setOpen] = useState<string | null>(null)

  const sorted = useMemo(() => [...(list ?? [])].sort((a, b) => a.label.localeCompare(b.label)), [list])
  const key = who && sorted.some((f) => f.family_key === who) ? who : (sorted.find((f) => f.current)?.family_key ?? sorted[0]?.family_key ?? null)
  const family = useQuery(familyTenuresQuery(key))
  const data = family.data?.data
  const label = sorted.find((f) => f.family_key === key)?.label ?? data?.label ?? ''

  const groups: ComboGroup<Family>[] = useMemo(() => {
    const item = (f: Family) => ({ value: f.family_key, keywords: [f.label, ...f.titles], data: f })
    return [
      { key: 'current', heading: t('ministers.picker.current'), items: sorted.filter((f) => f.current).map(item) },
      { key: 'earlier', heading: t('ministers.picker.earlier'), items: sorted.filter((f) => !f.current).map(item) },
    ].filter((g) => g.items.length)
  }, [sorted, t])

  const chart = useMemo(() => {
    if (!data) return null
    const everyone = [...data.tenures]
    const all = [...everyone.map((x) => x.from), ...data.periods.map((x) => x.from)].sort()
    if (!all.length) return null
    const from = `${all[0].slice(0, 4)}-01-01`
    const lanes: StripLane[] = []
    // who was President: one grey band, so the eras can be told apart at a glance
    const eras = terms.filter((x) => x.to === null ? true : x.to > from).filter((x) => x.from < today)
    if (eras.length)
      lanes.push({
        id: 'president',
        label: t('kind.head_of_state'),
        bars: eras.map<StripBar>((x) => ({ id: `era-${x.person_key}-${x.from}`, from: x.from < from ? from : x.from, to: x.to, label: x.short_name, tip: x.name, fixed: true })),
      })
    for (const kind of LANE_KINDS) {
      const of = everyone.filter((x) => x.office_kind === kind)
      const gaps = data.gaps.filter((g) => g.office_kind === kind && g.days >= 2)
      if (!of.length && !gaps.length) continue
      lanes.push({
        id: kind,
        label: officeKindWord(kind),
        bars: of.map<StripBar>((h) => ({
          id: barId(h),
          from: h.from,
          to: h.to,
          label: h.short_name,
          tip: `${h.name}, ${h.title_printed ?? h.office_key}, ${fmtDay(h.from)} – ${h.to ? fmtDay(h.to) : t('ledger.now')}`,
          tone: toneOf(h),
        })),
        gaps: gaps.map((g) => ({
          from: g.from,
          to: g.to,
          tip: `${g.office_kind === 'cabinet_minister' ? t('gap.minister', { duration: fmtDuration(g.from, g.to) }) : t('gap.other', { office: officeKindWord(g.office_kind).toLocaleLowerCase(), duration: fmtDuration(g.from, g.to) })} (${fmtDay(g.from)} – ${fmtDay(g.to)})`,
        })),
      })
    }
    // the printed title in each period explains why the subject looks continuous when the name changed
    lanes.push({
      id: 'periods',
      label: t('ministers.titles'),
      bars: data.periods.map<StripBar>((p) => ({ id: `period-${p.from}`, from: p.from, to: p.to, label: p.title_printed.replace(/^(Ministry|Minister) of /, ''), tip: p.title_printed, fixed: true })),
    })
    return { lanes, from }
  }, [data, terms, today, t])

  const byId = useMemo(() => new Map((data?.tenures ?? []).map((h) => [barId(h), h])), [data])
  const first = data?.tenures.filter((x) => x.office_kind === 'cabinet_minister').sort((a, b) => a.from.localeCompare(b.from))[0]
  const recordedFrom = data && first && data.periods[0] && daysBetween(data.periods[0].from, first.from) > 30 ? first.from : null
  const items = data ? ledgerItems(data, [...LANE_KINDS]) : []

  return (
    <section id="ministers" aria-labelledby="ministers-q" className="flex scroll-mt-32 flex-col gap-4">
      <Question
        id="ministers-q"
        title={t('ministers.title')}
        note={t('ministers.note')}
        action={
          <ToggleGroup type="single" value={view} onValueChange={(v) => v && setPick(v as 'chart' | 'list')} aria-label={t('ministers.view')} className="max-sm:hidden">
            <ToggleGroupItem value="chart">{t('ministers.chart')}</ToggleGroupItem>
            <ToggleGroupItem value="list">{t('ministers.list')}</ToggleGroupItem>
          </ToggleGroup>
        }
      />

      {families.isError ? (
        <StateBox title={t('ministers.failed')} tone="bad">
          <RequestId error={families.error} className="mb-3" />
          <Button variant="outline" size="sm" onClick={() => void families.refetch()}>
            {t('tryAgain')}
          </Button>
        </StateBox>
      ) : (
        <div className="flex flex-wrap items-center gap-3">
          <span className="text-sm text-ink2" id="ministers-subject">
            {t('ministers.subject')}
          </span>
          <Combobox<Family>
            value={key}
            onChange={(it) => onWho(it.data.family_key)}
            groups={groups}
            label={t('ministers.subject')}
            placeholder={t('ministers.picker.search')}
            emptyText={t('ministers.picker.empty')}
            disabled={!list}
            triggerLabel={`${t('ministers.subject')}: ${label}`}
            renderValue={(sel) => (
              <span className="flex min-w-0 items-center gap-2">
                <span className="min-w-0 truncate" lang="en">
                  {sel?.data.label ?? label ?? t('ministers.picker.search')}
                </span>
                <ChevronsUpDown className="size-4 shrink-0 text-ink3" aria-hidden />
              </span>
            )}
            renderItem={(it) => (
              <span className="flex min-w-0 flex-col">
                <span lang="en" className="truncate text-sm">
                  {it.data.label}
                </span>
                {it.data.titles.length > 1 && <span className="t-num text-xs text-ink3">{t('ministers.picker.names', { count: it.data.titles.length, n: fmtInt(it.data.titles.length) })}</span>}
              </span>
            )}
            triggerClassName="max-w-full sm:max-w-md"
          />
          {family.data?.sample && <SampleMark />}
        </div>
      )}

      {!key || family.isPending ? (
        <div className="flex flex-col gap-3" aria-busy aria-label={t('loading')}>
          <Skeleton className="h-[260px] w-full rounded-xl" />
          <Skeleton className="h-4 w-[min(520px,80%)]" />
        </div>
      ) : family.isError ? (
        <StateBox title={t('ministers.failed')} tone="bad">
          <RequestId error={family.error} className="mb-3" />
          <Button variant="outline" size="sm" onClick={() => void family.refetch()}>
            {t('tryAgain')}
          </Button>
        </StateBox>
      ) : !data || data.tenures.length === 0 ? (
        <StateBox title={t('ministers.empty')} />
      ) : (
        <>
          {recordedFrom && <p className="text-sm text-ink2">{t('ministers.recordedFrom', { date: fmtDay(recordedFrom) })}</p>}
          {view === 'chart' && wide && chart ? (
            <TenureStrip
              lanes={chart.lanes}
              from={chart.from}
              to={today}
              label={t('ministers.region', { title: label })}
              selected={open}
              onSelect={setOpen}
              popover={(b) => {
                const h = byId.get(b.id)
                return h ? <BarCard h={h} today={today} /> : null
              }}
            />
          ) : (
            <ol aria-label={t('ministers.listLabel', { title: label })} className="border-b border-line">
              {items.map((it) =>
                it.type === 'gap' ? <GapRow key={it.key} gap={it.gap} /> : <TenureRow key={it.key} row={tenureOfHolder(it.tenure)} today={today} showPerson />,
              )}
            </ol>
          )}
          <Summary data={data} today={today} />
        </>
      )}
    </section>
  )
}
