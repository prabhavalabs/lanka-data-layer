import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { Accordion, AccordionContent, AccordionItem, AccordionTrigger } from '@/components/ui/accordion'

const ITEMS = ['units', 'provisional', 'sources', 'books', 'heads', 'sectors', 'debt', 'ocr'] as const

/** Plain answers to "what exactly am I looking at?", at the foot of the page. */
export function About() {
  const { t } = useTranslation('finances')
  return (
    <section id="about" className="mt-16 scroll-mt-24 border-t border-line pt-8" aria-labelledby="about-h">
      <h2 id="about-h" className="t-h3">
        {t('about.title')}
      </h2>
      <Accordion type="multiple" className="mt-2 w-full">
        {ITEMS.map((k) => (
          <AccordionItem key={k} value={k}>
            <AccordionTrigger>{t(`about.${k}.title`)}</AccordionTrigger>
            <AccordionContent>
              <p className="max-w-[72ch] leading-relaxed text-ink2">{t(`about.${k}.body`)}</p>
            </AccordionContent>
          </AccordionItem>
        ))}
      </Accordion>
      <p className="mt-4 flex flex-wrap gap-x-5 gap-y-1 text-[13px]">
        <Link to="/data/cbsl-fiscal-operations" className="link-draw text-ink2 hover:text-ink">
          {t('about.openCbsl')}
        </Link>
        <Link to="/data/budget-estimates-heads" className="link-draw text-ink2 hover:text-ink">
          {t('about.openBudget')}
        </Link>
        <Link to="/data/derived-budget-sector-totals" className="link-draw text-ink2 hover:text-ink">
          {t('about.openSectors')}
        </Link>
      </p>
    </section>
  )
}
