// The offices of a place a person held (Provincial Governor, Chief Secretary), each with its gazettes and a link to the
// place (docs/architecture-v2/13-civic-record.md §2.5). Shown only when the record has one.
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import type { Person } from '@/api/civic'
import { fmtDay, GazetteStamp, Question } from '@/features/government/shared'
import { L } from '@/i18n/localized'
import { endingWord, fmtDuration } from './shared'

export function PlaceOffices({ person, today }: { person: Person; today: string }) {
  const { t } = useTranslation('people')
  const rows = [...(person.place_offices ?? [])].sort((a, b) => (b.from ?? b.to ?? '').localeCompare(a.from ?? a.to ?? ''))
  if (!rows.length) return null
  return (
    <section aria-labelledby="person-places-q" className="flex flex-col gap-4">
      <Question id="person-places-q" title={t('places.title')} note={t('places.note')} />
      <ol aria-label={t('places.title')} className="border-b border-line">
        {rows.map((r, i) => (
          <li key={`${r.office_kind}-${r.place.pcode}-${i}`} className="grid grid-cols-1 gap-x-6 gap-y-1.5 border-t border-line py-4 sm:grid-cols-[11rem_minmax(0,1fr)] sm:gap-y-0">
            <div>
              <p className="t-num text-sm font-medium text-ink">
                {r.from ? fmtDay(r.from) : t('places.startUnknown')} – {r.to ? fmtDay(r.to) : t('ledger.now')}
              </p>
              {r.from && <p className="t-num text-xs text-ink2">{fmtDuration(r.from, r.to ?? today)}</p>}
            </div>
            <div className="flex min-w-0 flex-col gap-1.5">
              <h3 className="text-base leading-snug font-semibold tracking-tight text-ink">
                {t(`places.office.${r.office_kind}`)} ·{' '}
                <Link to={`/area/${encodeURIComponent(r.place.pcode)}#government`} className="underline-offset-2 hover:text-brand-ink hover:underline">
                  <L v={{ en: r.place.name, si: r.place.name_si, ta: r.place.name_ta }} marker={false} />
                </Link>
              </h3>
              <p className="text-sm text-ink2">{[t('basis.appointed'), endingWord(r.ended_by)].filter(Boolean).join(' · ')}</p>
              <div className="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-xs text-ink2">
                {r.evidence ? (
                  <span className="flex items-center gap-1.5">
                    {t('ledger.began')} <GazetteStamp docId={r.evidence.doc_id} number={r.evidence.number ?? undefined} page={r.evidence.page} />
                  </span>
                ) : (
                  <span>{t('ledger.noGazette')}</span>
                )}
                {r.end_evidence && (
                  <span className="flex items-center gap-1.5">
                    {t('ledger.ended')} <GazetteStamp docId={r.end_evidence.doc_id} number={r.end_evidence.number ?? undefined} page={r.end_evidence.page} />
                  </span>
                )}
              </div>
            </div>
          </li>
        ))}
      </ol>
    </section>
  )
}
