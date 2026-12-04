// The top of a person's page: face, name, and one sentence about the office held now (or last). Nothing beyond the public record.
import { Trans, useTranslation } from 'react-i18next'
import type { Person } from '@/api/civic'
import { fmtDay, GazetteStamp } from '@/features/government/shared'
import { L } from '@/i18n/localized'
import { fmtInt } from '@/lib/format'
import { useMediaQuery } from '@/lib/hooks'
import { currentOffices, OfficeTitle, PersonAvatar, REVIEW_RING, tenureOfPerson } from './shared'
import { cn } from '@/lib/utils'

export function PersonHeader({ person }: { person: Person }) {
  const { t } = useTranslation('people')
  const wide = useMediaQuery('(min-width: 640px)')
  const now = currentOffices(person)
  const last = [...person.tenures].sort((a, b) => (b.to ?? '9999').localeCompare(a.to ?? '9999') || b.from.localeCompare(a.from))[0]
  const aliases = person.aliases.filter((a) => a.trim().toLowerCase() !== person.name.trim().toLowerCase())
  const first = person.first_gazetted ?? [...person.tenures].map((x) => x.from).sort()[0] ?? null
  const unchecked = person.tenures.length > 0 && person.tenures.every((x) => !x.verified)

  return (
    <header className="flex items-start gap-4 sm:gap-6">
      <PersonAvatar person={person} size={wide ? 96 : 56} decorative={false} className={cn('shrink-0', unchecked && REVIEW_RING)} />
      <div className="min-w-0">
        <h1 className="t-h1 max-w-[24ch] break-words">
          <L v={person.name} marker={false} />
        </h1>
        <div className="t-lead mt-3 max-w-[62ch] text-ink" aria-live="polite">
          {now.length === 1 ? (
            <p className="flex flex-wrap items-center gap-x-2 gap-y-1">
              <span>
                <Trans t={t} i18nKey="person.now.one" values={{ date: fmtDay(now[0].from) }} components={{ 1: <OfficeTitle row={now[0]} /> }} />
              </span>
              {now[0].evidence && <GazetteStamp docId={now[0].evidence.doc_id} number={now[0].evidence.number} page={now[0].evidence.page} />}
            </p>
          ) : now.length > 1 ? (
            <>
              <p>{t('person.now.many', { count: now.length, n: fmtInt(now.length) })}</p>
              <ul className="mt-1 flex flex-col gap-1">
                {now.map((o) => (
                  <li key={o.office_key} className="flex flex-wrap items-center gap-x-2 gap-y-1 text-base">
                    <span>
                      <span className="font-semibold">
                        <OfficeTitle row={o} />
                      </span>{' '}
                      <span className="text-ink2">{t('person.now.since', { date: fmtDay(o.from) })}</span>
                    </span>
                    {o.evidence && <GazetteStamp docId={o.evidence.doc_id} number={o.evidence.number} page={o.evidence.page} />}
                  </li>
                ))}
              </ul>
            </>
          ) : last ? (
            <p className="flex flex-wrap items-center gap-x-2 gap-y-1">
              <span>
                <Trans t={t} i18nKey="person.last" values={{ date: fmtDay(last.to) }} components={{ 1: <OfficeTitle row={tenureOfPerson(last)} /> }} />
              </span>
              {last.end_evidence && <GazetteStamp docId={last.end_evidence.doc_id} number={last.end_evidence.number} page={last.end_evidence.page} />}
            </p>
          ) : null}
        </div>
        {aliases.length > 0 && (
          <p className="mt-2 max-w-[62ch] text-sm text-ink2">
            {t('person.aliases')} <span lang="en">{aliases.join(', ')}</span>
          </p>
        )}
        <p className="t-num mt-1 text-sm text-ink2">
          {t('person.count', { count: person.tenures.length, n: fmtInt(person.tenures.length) })}
          {first && <> · {t('person.firstGazetted', { date: fmtDay(first) })}</>}
        </p>
      </div>
    </header>
  )
}
