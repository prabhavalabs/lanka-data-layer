// The ministry modal's fourth tab: who is in office for this ministry on the day, and who held it before (design spec 2, section 1.5).
import { useQuery } from '@tanstack/react-query'
import { ArrowRight, CircleDashed } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import { Trans, useTranslation } from 'react-i18next'
import { familyTenuresQuery, type Holder, type StructurePortfolio } from '@/api/civic'
import { SampleMark } from '@/components/common/bits'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { GapRow, HolderLine, OfficeMark, PersonAvatar, PersonLink, REVIEW_RING, Stamp, TenureRow, marksOf, tenureOfHolder } from '@/features/people/shared'
import { fmtInt } from '@/lib/format'
import { CORRECTION_URL } from '@/lib/legal'
import { cn } from '@/lib/utils'
import { ledgerItems } from '../overtime/ministerStats'
import { fmtDay } from '../shared'

/** Everyone in office for the ministry on the day: the minister(s), deputies, state ministers and the secretary. Distinct people. */
export function peopleCount(p: Pick<StructurePortfolio, 'holder' | 'other_holders' | 'deputies' | 'state_ministers' | 'non_cabinet_ministers' | 'secretary'>): number {
  const all = [p.holder, ...(p.other_holders ?? []), ...(p.deputies ?? []), ...(p.state_ministers ?? []), ...(p.non_cabinet_ministers ?? []), p.secretary]
  return new Set(all.filter((h): h is Holder => !!h).map((h) => h.person_key)).size
}

function Role({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="grid grid-cols-1 gap-x-4 gap-y-1 sm:grid-cols-[8.5rem_minmax(0,1fr)]">
      <dt className="pt-1 text-sm text-ink2">{label}</dt>
      <dd className="flex min-w-0 flex-col gap-2">{children}</dd>
    </div>
  )
}

/** One person in a role: face, name, marks, "since", and the stamp. */
function PersonLine({ h }: { h: Holder }) {
  const { t } = useTranslation('people')
  return (
    <div className="grid grid-cols-[auto_minmax(0,1fr)_auto] items-start gap-x-2.5">
      <PersonAvatar person={h} size={28} className={cn(!h.verified && REVIEW_RING)} />
      <div className="min-w-0">
        <p className="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1">
          <PersonLink person={h} className="text-sm font-medium text-ink" />
          {marksOf(h).map((m) => (
            <OfficeMark key={m} kind={m} />
          ))}
        </p>
        <p className="t-num text-xs text-ink2">{t('cabinet.since', { date: fmtDay(h.from) })}</p>
      </div>
      <Stamp ev={h.evidence} />
    </div>
  )
}

function None() {
  const { t } = useTranslation('people')
  return (
    <p className="flex items-center gap-2 text-sm text-ink3">
      <CircleDashed className="size-4 shrink-0" aria-hidden /> {t('sheet.noneNamed')}
    </p>
  )
}

/** The modal's wording for the minister, by state: a sentence, never a bare name. */
function Sentence({ p, at, today }: { p: StructurePortfolio; at: string; today: string }) {
  const { t } = useTranslation('people')
  const tense = at >= today ? 'has' : 'had'
  const h = p.holder
  const office = p.title
  switch (p.holder_state) {
    case 'known':
      if (!h) return null
      return (
        <p className="text-[15px] leading-relaxed text-ink">
          <Trans t={t} i18nKey={h.basis === 'acting' ? `sentence.acting.${tense}` : `sentence.known.${tense}`} values={{ name: h.name, office, date: fmtDay(h.from) }} components={{ 1: <PersonLink person={h} className="font-semibold" /> }} />
          {!h.verified && <> {t('sentence.unchecked')}</>}
        </p>
      )
    case 'held_by_president':
      return <p className="text-[15px] leading-relaxed text-ink">{t('sentence.president')}</p>
    case 'vacant': {
      const last = p.last_holder
      return (
        <p className="text-[15px] leading-relaxed text-ink">
          {last ? <Trans t={t} i18nKey="sentence.vacant" values={{ name: last.name, date: last.to ? fmtDay(last.to) : '' }} components={{ 1: <PersonLink person={last} className="font-semibold" /> }} /> : t('sentence.vacantNoName')}
        </p>
      )
    }
    case 'multiple':
      return <p className="text-[15px] leading-relaxed text-ink">{t('sentence.multiple')}</p>
    case 'none_found':
      return (
        <p className="text-[15px] leading-relaxed text-ink">
          {t('sentence.none', { date: fmtDay(at) })}{' '}
          <a href={CORRECTION_URL} target="_blank" rel="noreferrer" className="text-brand-ink underline-offset-2 hover:underline">
            {t('holder.none.tell')}
          </a>
        </p>
      )
    case 'not_covered':
      return <p className="text-[15px] leading-relaxed text-ink2">{t('sentence.notCovered')}</p>
    default:
      return null
  }
}

const EARLIER = 5

export function PeopleTab({ p, at, today, coverageFrom, onChart }: { p: StructurePortfolio; at: string; today: string; coverageFrom?: string | null; onChart(familyKey: string): void }) {
  const { t } = useTranslation('people')
  const family = useQuery(familyTenuresQuery(p.family_key ?? null))
  const [all, setAll] = useState(false)
  const items = family.data ? ledgerItems(family.data.data, ['cabinet_minister']) : []
  const shown = all ? items : items.slice(0, EARLIER + 1)
  const state = p.holder_state
  const minister = state ? { holder_state: state, holder: p.holder, other_holders: p.other_holders, last_holder: p.last_holder } : null
  const many = state === 'multiple' ? [p.holder, ...(p.other_holders ?? [])].filter((h): h is Holder => !!h) : []

  return (
    <div className="flex flex-col gap-7 px-5 py-4 sm:px-6">
      {state && <Sentence p={p} at={at} today={today} />}

      <section aria-labelledby="sheet-on-date">
        <h3 id="sheet-on-date" className="t-label mb-3">
          {t('sheet.onDate', { date: fmtDay(at) })}
        </h3>
        <dl className="flex flex-col gap-3.5">
          <Role label={t('sheet.minister')}>
            {many.length > 0 ? many.map((h) => <PersonLine key={`${h.person_key}-${h.from}`} h={h} />) : minister ? <HolderLine info={minister} coverageFrom={coverageFrom} /> : <None />}
          </Role>
          <Role label={t('sheet.deputies')}>{p.deputies?.length ? p.deputies.map((h) => <PersonLine key={h.person_key} h={h} />) : <None />}</Role>
          {(p.state_ministers?.length ?? 0) > 0 && <Role label={t('sheet.state')}>{p.state_ministers!.map((h) => <PersonLine key={h.person_key} h={h} />)}</Role>}
          {(p.non_cabinet_ministers?.length ?? 0) > 0 && <Role label={t('sheet.nonCabinet')}>{p.non_cabinet_ministers!.map((h) => <PersonLine key={h.person_key} h={h} />)}</Role>}
          {p.secretary && (
            <Role label={t('sheet.secretary')}>
              <PersonLine h={p.secretary} />
            </Role>
          )}
        </dl>
      </section>

      {p.family_key && (
        <section aria-labelledby="sheet-over-time">
          <div className="mb-1 flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
            <h3 id="sheet-over-time" className="t-label">
              {t('sheet.overTime', { title: p.short_title ?? p.title })} {family.data?.sample && <SampleMark className="ml-1" />}
            </h3>
            <Button type="button" variant="outline" size="sm" className="h-8" onClick={() => onChart(p.family_key!)}>
              {t('sheet.openChart')} <ArrowRight aria-hidden />
            </Button>
          </div>
          {family.isPending ? (
            <div className="flex flex-col gap-2 pt-2" aria-busy aria-label={t('loading')}>
              <Skeleton className="h-16 w-full" />
              <Skeleton className="h-16 w-full" />
            </div>
          ) : family.isError ? (
            <p className="py-3 text-sm text-bad">{t('sheet.failed')}</p>
          ) : items.length === 0 ? (
            <p className="py-3 text-sm text-ink2">{t('sheet.noHistory')}</p>
          ) : (
            <>
              <ol aria-label={t('sheet.overTimeList')}>
                {shown.map((it) =>
                  it.type === 'gap' ? (
                    <GapRow key={it.key} gap={it.gap} />
                  ) : (
                    <TenureRow key={it.key} row={tenureOfHolder(it.tenure)} today={today} showPerson compact />
                  ),
                )}
              </ol>
              {items.length > EARLIER + 1 && (
                <Button type="button" variant="ghost" size="sm" className="mt-1" onClick={() => setAll((v) => !v)}>
                  {all ? t('sheet.showFewer') : t('sheet.showEarlier', { count: items.length - (EARLIER + 1), n: fmtInt(items.length - (EARLIER + 1)) })}
                </Button>
              )}
            </>
          )}
        </section>
      )}
    </div>
  )
}
