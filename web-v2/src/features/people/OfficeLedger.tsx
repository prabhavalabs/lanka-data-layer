// The ledger: every office a person has held, newest first, each with the gazettes that began and ended it. Always shown; the strip above it is an extra.
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { OfficeKind, Person } from '@/api/civic'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { fmtDay, Question } from '@/features/government/shared'
import { useMediaQuery, useReducedMotion } from '@/lib/hooks'
import { marksOf, officeKindWord, tenureOfPerson, TenureRow, type TenureLike } from './shared'
import { TenureStrip, type StripBar, type StripLane } from './TenureStrip'

/** The fixed order of the lanes: the highest offices first. */
const LANES: OfficeKind[] = ['head_of_state', 'head_of_government', 'speaker', 'cabinet_minister', 'non_cabinet_minister', 'state_minister', 'deputy_minister', 'ministry_secretary']
const rank = (k: string) => {
  const i = LANES.indexOf(k as OfficeKind)
  return i < 0 ? LANES.length : i
}

type Entry = { id: string; row: TenureLike; short: string }

export function OfficeLedger({ person, today }: { person: Person; today: string }) {
  const { t } = useTranslation('people')
  const wide = useMediaQuery('(min-width: 640px)')
  const reduced = useReducedMotion()
  const [pick, setPick] = useState<'strip' | 'list' | null>(null)
  const view = pick ?? (wide ? 'strip' : 'list')

  const entries: Entry[] = useMemo(
    () =>
      [...person.tenures]
        .sort((a, b) => b.from.localeCompare(a.from) || (b.to ?? '9999').localeCompare(a.to ?? '9999'))
        .map((x, i) => ({ id: `tenure-${i}`, row: tenureOfPerson(x), short: x.short_title ?? x.title_printed ?? x.title })),
    [person.tenures],
  )

  const lanes: StripLane[] = useMemo(() => {
    const byKind = new Map<string, Entry[]>()
    for (const e of entries) byKind.set(e.row.office_kind ?? 'other', [...(byKind.get(e.row.office_kind ?? 'other') ?? []), e])
    return [...byKind.entries()]
      .sort(([a], [b]) => rank(a) - rank(b))
      .map(([kind, list]) => ({
        id: kind,
        label: officeKindWord(kind),
        bars: list.map<StripBar>(({ id, row, short }) => {
          const marks = marksOf(row)
          const range = `${fmtDay(row.from)} – ${row.to ? fmtDay(row.to) : t('ledger.now')}`
          return {
            id,
            from: row.from,
            to: row.to,
            label: short,
            tip: `${row.title}, ${range}`,
            tone: marks.includes('contested') ? 'contested' : marks.includes('review') ? 'review' : marks.includes('acting') ? 'acting' : 'plain',
          }
        }),
      }))
  }, [entries, t])

  // a bar takes you to its row in the ledger: scroll, focus, and a ring for 1.2s
  const go = (id: string | null) => {
    const el = id ? document.getElementById(id) : null
    if (!el) return
    el.scrollIntoView({ behavior: reduced ? 'auto' : 'smooth', block: 'center' })
    el.focus({ preventScroll: true })
    el.dataset.flash = 'true'
    window.setTimeout(() => delete el.dataset.flash, 1200)
  }

  const from = `${[...person.tenures].map((x) => x.from).sort()[0]?.slice(0, 4) ?? today.slice(0, 4)}-01-01`

  return (
    <section aria-labelledby="person-offices-q" className="flex flex-col gap-4">
      <Question
        id="person-offices-q"
        title={t('person.offices.title')}
        action={
          <ToggleGroup type="single" value={view} onValueChange={(v) => v && setPick(v as 'strip' | 'list')} aria-label={t('person.offices.view')} className="max-sm:hidden">
            <ToggleGroupItem value="strip">{t('person.offices.strip')}</ToggleGroupItem>
            <ToggleGroupItem value="list">{t('person.offices.list')}</ToggleGroupItem>
          </ToggleGroup>
        }
      />
      {view === 'strip' && wide && entries.length > 0 && <TenureStrip lanes={lanes} from={from} to={today} label={t('person.offices.region')} onSelect={go} />}
      <ol aria-label={t('person.offices.ledger')} className="border-b border-line">
        {entries.map((e) => (
          <TenureRow key={e.id} id={e.id} row={e.row} today={today} />
        ))}
      </ol>
    </section>
  )
}
