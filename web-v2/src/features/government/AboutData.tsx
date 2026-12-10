// "About this data" at the foot of the page: seven plain-language items, with live counts and a credit row per portrait (design spec 11.2).
import { ExternalLink } from 'lucide-react'
import { Trans, useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { isApplied, type Instrument, type Structure } from '@/api/civic'
import { fmtInt } from '@/lib/format'
import { Accordion, AccordionContent, AccordionItem, AccordionTrigger } from '@/components/ui/accordion'
import { PresidentAvatar } from './PresidentAvatar'
import { licenceLabel, type MergedTerm } from './shared'

export type AboutDataProps = {
  instruments: Instrument[]
  structure?: Structure
  terms: MergedTerm[]
}

const P = ({ children }: { children: React.ReactNode }) => <p className="max-w-[72ch] leading-relaxed text-ink2">{children}</p>
const N = ({ children }: { children: React.ReactNode }) => <strong className="t-num font-semibold text-ink">{children}</strong>

export function AboutData({ instruments, structure, terms }: AboutDataProps) {
  const { t } = useTranslation('government')
  const changes = instruments.filter((i) => i.kind === 'amendment')
  const applied = changes.filter(isApplied).length
  const all = structure?.portfolios.flatMap((p) => p.institutions) ?? []
  const unsorted = all.filter((i) => i.kind === 'other').length
  // one credit row per person with a portrait (a person with two terms shows once)
  const credits = terms.filter((t, i) => t.portrait && terms.findIndex((x) => x.person_key === t.person_key) === i)

  return (
    <section id="about" className="mt-16 scroll-mt-24 border-t border-line pt-8" aria-labelledby="about-h">
      <h2 id="about-h" className="t-h3">
        {t('about.title')}
      </h2>
      <Accordion type="multiple" defaultValue={['source']} className="mt-2 w-full">
        <AccordionItem value="source">
          <AccordionTrigger>{t('about.source.title')}</AccordionTrigger>
          <AccordionContent className="flex flex-col gap-2">
            <P>{t('about.source.body')}</P>
          </AccordionContent>
        </AccordionItem>
        <AccordionItem value="lists">
          <AccordionTrigger>{t('about.lists.title')}</AccordionTrigger>
          <AccordionContent>
            <P>{t('about.lists.body')}</P>
          </AccordionContent>
        </AccordionItem>
        <AccordionItem value="applied">
          <AccordionTrigger>{t('about.applied.title')}</AccordionTrigger>
          <AccordionContent>
            <P>
              {t('about.applied.body')}{' '}
              {changes.length > 0 ? (
                <Trans t={t} i18nKey="about.applied.count" values={{ applied: fmtInt(applied), total: fmtInt(changes.length) }} components={{ 1: <N>{null}</N> }} />
              ) : (
                t('about.applied.none')
              )}
            </P>
          </AccordionContent>
        </AccordionItem>
        <AccordionItem value="kinds">
          <AccordionTrigger>{t('about.kinds.title')}</AccordionTrigger>
          <AccordionContent>
            <P>
              {t('about.kinds.body')}
              {all.length > 0 && (
                <>
                  {' '}
                  <Trans t={t} i18nKey="about.kinds.count" values={{ unsorted: fmtInt(unsorted), total: fmtInt(all.length) }} components={{ 1: <N>{null}</N> }} />
                </>
              )}
            </P>
          </AccordionContent>
        </AccordionItem>
        <AccordionItem value="not">
          <AccordionTrigger>{t('about.not.title')}</AccordionTrigger>
          <AccordionContent>
            <P>{t('about.not.body')}</P>
          </AccordionContent>
        </AccordionItem>
        <AccordionItem value="photos">
          <AccordionTrigger>{t('about.photos.title')}</AccordionTrigger>
          <AccordionContent className="flex flex-col gap-3">
            <P>{t('about.photos.body')}</P>
            <P>
              <Trans t={t} i18nKey="about.photos.official" components={{ 1: <a href="https://www.parliament.lk/en/members-of-parliament/mp-listing" target="_blank" rel="noreferrer" className="text-brand-ink underline-offset-2 hover:underline" /> }} />
            </P>
            {credits.length > 0 && (
              <ul className="flex flex-col divide-y divide-line rounded-xl border border-line">
                {credits.map((c) => (
                  <li key={c.person_key} className="flex flex-wrap items-center gap-x-3 gap-y-1 px-3 py-2">
                    <PresidentAvatar person={c} size={28} />
                    <span className="min-w-[8rem] text-sm font-medium text-ink">{c.name}</span>
                    <span className="min-w-0 flex-1 basis-48 text-xs text-ink2">{c.portrait?.artist}</span>
                    <span className="flex items-center gap-3 text-xs">
                      {c.portrait?.licence_url ? (
                        <a href={c.portrait.licence_url} target="_blank" rel="noreferrer" className="text-brand-ink underline-offset-2 hover:underline">
                          {c.portrait.licence}
                        </a>
                      ) : (
                        <span className="text-ink2">{c.portrait && licenceLabel(c.portrait)}</span>
                      )}
                      {c.portrait?.source_url && (
                        <a href={c.portrait.source_url} target="_blank" rel="noreferrer" className="inline-flex items-center gap-1 text-brand-ink underline-offset-2 hover:underline">
                          {t('about.photos.source')} <ExternalLink className="size-3" aria-hidden />
                        </a>
                      )}
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </AccordionContent>
        </AccordionItem>
        <AccordionItem value="use">
          <AccordionTrigger>{t('about.use.title')}</AccordionTrigger>
          <AccordionContent>
            <P>
              <Trans t={t} i18nKey="about.use.body" components={{ 1: <Link to="/developers" className="text-brand-ink underline-offset-2 hover:underline" /> }} />
            </P>
          </AccordionContent>
        </AccordionItem>
      </Accordion>
    </section>
  )
}
