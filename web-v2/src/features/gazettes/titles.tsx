import { useTranslation } from 'react-i18next'
import { L } from '@/i18n/localized'
import { fmtDate } from '@/lib/format'
import type { Gazette, GazetteFull } from '@/api/gazettes'

/** The sections of the weekly gazette the site numbers 1 to 8 (`gzw-2026-11-27-s1`); any other id is shown by the API's own title. */
const SECTION = /-s([1-8])$/

type Titled = Pick<Gazette | GazetteFull, 'doc_id' | 'type' | 'issued_on' | 'title'>

/**
 * The title of a document. A section of the weekly gazette has no title of its own (the API names it "Weekly Gazette of
 * 27 November 2026 - Part I, Section (I): General" in English), so it is named here in the reader's language from its
 * date and section; everything else shows the publisher's title.
 */
export function DocTitle({ g }: { g: Titled }) {
  const title = useDocTitle()
  return title(g) ?? <L v={g.title} />
}

/** The localised name of a weekly section, or null for any other document (and a section this build does not know). */
export function useDocTitle() {
  const { t } = useTranslation('gazettes')
  // i18n-used: gazettes:weekly.section.
  return (g: Titled): string | null => {
    const n = (g.type === 'weekly' ? SECTION.exec(g.doc_id)?.[1] : undefined) as '1' | '2' | '3' | '4' | '5' | '6' | '7' | '8' | undefined
    return n ? t('weekly.title', { date: fmtDate(g.issued_on, 'long'), section: t(`weekly.section.${n}`) }) : null
  }
}
