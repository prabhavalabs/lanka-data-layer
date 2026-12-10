// What this page is and is not, and where to correct it or ask for it to change. Shown on every person page.
import { ExternalLink } from 'lucide-react'
import { Trans, useTranslation } from 'react-i18next'
import type { Person } from '@/api/civic'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { creditLine, isOfficialPortrait } from '@/features/government/shared'
import { CORRECTION_URL, PRIVACY_REQUEST_URL } from '@/lib/legal'

export function AboutPerson({ person }: { person: Person }) {
  const { t } = useTranslation('people')
  return (
    <Card role="region" aria-labelledby="person-about" className="gap-3 rounded-2xl border-line bg-bg2 p-5 shadow-none sm:p-6">
      <h2 id="person-about" className="t-h3">
        {t('about.title')}
      </h2>
      <p className="max-w-[72ch] text-sm leading-relaxed text-ink2">{t('about.body')}</p>
      {person.portrait &&
        (isOfficialPortrait(person.portrait) ? (
          <p className="max-w-[72ch] text-sm text-ink2">
            <Trans
              t={t}
              i18nKey="about.photoOfficial"
              components={{ 1: <a href={person.portrait.source_url ?? undefined} target="_blank" rel="noreferrer" className="text-brand-ink underline-offset-2 hover:underline" /> }}
            />
          </p>
        ) : (
          <p className="text-sm text-ink2">{t('about.photo', { credit: creditLine(person.portrait) })}</p>
        ))}
      <div className="flex flex-wrap gap-2">
        <Button variant="outline" size="sm" asChild>
          <a href={CORRECTION_URL} target="_blank" rel="noreferrer">
            {t('about.report')} <ExternalLink aria-hidden />
          </a>
        </Button>
        <Button variant="outline" size="sm" asChild>
          <a href={PRIVACY_REQUEST_URL} target="_blank" rel="noreferrer">
            {t('about.request')} <ExternalLink aria-hidden />
          </a>
        </Button>
      </div>
    </Card>
  )
}
