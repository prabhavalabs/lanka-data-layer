// "About this data" at the foot of the page: seven plain-language items, with live counts and a credit row per portrait (design spec 11.2).
import { ExternalLink } from 'lucide-react'
import { Link } from 'react-router'
import { isApplied, type Instrument, type Structure } from '@/api/civic'
import { Accordion, AccordionContent, AccordionItem, AccordionTrigger } from '@/components/ui/accordion'
import { PresidentAvatar } from './PresidentAvatar'
import type { MergedTerm } from './shared'

export type AboutDataProps = {
  instruments: Instrument[]
  structure?: Structure
  terms: MergedTerm[]
}

const P = ({ children }: { children: React.ReactNode }) => <p className="max-w-[72ch] leading-relaxed text-ink2">{children}</p>
const N = ({ children }: { children: React.ReactNode }) => <strong className="t-num font-semibold text-ink">{children}</strong>

export function AboutData({ instruments, structure, terms }: AboutDataProps) {
  const changes = instruments.filter((i) => i.kind === 'amendment')
  const applied = changes.filter(isApplied).length
  const all = structure?.portfolios.flatMap((p) => p.institutions) ?? []
  const unsorted = all.filter((i) => i.kind === 'other').length
  // one credit row per person with a portrait (a person with two terms shows once)
  const credits = terms.filter((t, i) => t.portrait && terms.findIndex((x) => x.person_key === t.person_key) === i)

  return (
    <section id="about" className="mt-16 scroll-mt-24 border-t border-line pt-8" aria-labelledby="about-h">
      <h2 id="about-h" className="t-h3">
        About this data
      </h2>
      <Accordion type="multiple" defaultValue={['source']} className="mt-2 max-w-[78ch]">
        <AccordionItem value="source">
          <AccordionTrigger>Where it comes from</AccordionTrigger>
          <AccordionContent className="flex flex-col gap-2">
            <P>
              Under Article 44 of the Constitution, the President decides which subjects and institutions each minister is in charge of, and publishes the decision in an Extraordinary Gazette. This page is built from those gazettes and nothing else. Every ministry, institution and date here links to the page of the gazette it is printed on.
            </P>
          </AccordionContent>
        </AccordionItem>
        <AccordionItem value="lists">
          <AccordionTrigger>Full lists and changes</AccordionTrigger>
          <AccordionContent>
            <P>
              A full list sets out every ministry at once. A change edits a named full list from a stated day: it can add, remove or reword an item, or rename, add or remove a ministry. We apply changes in date order to show the government on any day.
            </P>
          </AccordionContent>
        </AccordionItem>
        <AccordionItem value="applied">
          <AccordionTrigger>What we could not apply</AccordionTrigger>
          <AccordionContent>
            <P>
              We apply a change only when the item it names is there and its printed number and wording agree. Otherwise the gazette waits for a person to check it, and the page says so.
              {changes.length > 0 ? (
                <>
                  {' '}
                  Today <N>{applied}</N> of <N>{changes.length}</N> changes are applied. Lists on this page do not include the rest.
                </>
              ) : (
                ' Lists on this page do not include the changes we could not apply.'
              )}
            </P>
          </AccordionContent>
        </AccordionItem>
        <AccordionItem value="kinds">
          <AccordionTrigger>How institutions are sorted</AccordionTrigger>
          <AccordionContent>
            <P>
              The gazettes do not say what kind of body each institution is. We sort them by their names (a name with &lsquo;Department&rsquo; is a department, and so on).
              {all.length > 0 && (
                <>
                  {' '}
                  <N>{unsorted}</N> of <N>{all.length}</N> did not match a type and are marked Not classified.
                </>
              )}
            </P>
          </AccordionContent>
        </AccordionItem>
        <AccordionItem value="not">
          <AccordionTrigger>What this page does not show</AccordionTrigger>
          <AccordionContent>
            <P>
              It does not show who the ministers are, budgets, staff numbers or how institutions are arranged inside a ministry. The gazettes used here do not contain them. The President and Cabinet boxes in the org chart come from the Constitution, not from a gazette.
            </P>
          </AccordionContent>
        </AccordionItem>
        <AccordionItem value="photos">
          <AccordionTrigger>Photos</AccordionTrigger>
          <AccordionContent className="flex flex-col gap-3">
            <P>Portraits are freely licensed photographs, cropped to a square and shown in greyscale so that every president is treated the same way. Where no licensed photograph exists we show initials.</P>
            {credits.length > 0 && (
              <ul className="flex flex-col divide-y divide-line rounded-xl border border-line">
                {credits.map((t) => (
                  <li key={t.person_key} className="flex flex-wrap items-center gap-x-3 gap-y-1 px-3 py-2">
                    <PresidentAvatar person={t} size={28} />
                    <span className="min-w-[8rem] text-sm font-medium text-ink">{t.name}</span>
                    <span className="min-w-0 flex-1 basis-48 text-xs text-ink2">{t.portrait?.artist}</span>
                    <span className="flex items-center gap-3 text-xs">
                      {t.portrait?.licence_url ? (
                        <a href={t.portrait.licence_url} target="_blank" rel="noreferrer" className="text-brand-ink underline-offset-2 hover:underline">
                          {t.portrait.licence}
                        </a>
                      ) : (
                        <span className="text-ink2">{t.portrait?.licence}</span>
                      )}
                      {t.portrait?.source_url && (
                        <a href={t.portrait.source_url} target="_blank" rel="noreferrer" className="inline-flex items-center gap-1 text-brand-ink underline-offset-2 hover:underline">
                          Source <ExternalLink className="size-3" aria-hidden />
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
          <AccordionTrigger>Use it</AccordionTrigger>
          <AccordionContent>
            <P>
              The data is open.{' '}
              <Link to="/developers" className="text-brand-ink underline-offset-2 hover:underline">
                Developers
              </Link>{' '}
              has the API. Found a mistake? Tell us which gazette and page.
            </P>
          </AccordionContent>
        </AccordionItem>
      </Accordion>
    </section>
  )
}
