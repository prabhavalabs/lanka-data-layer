import { Button } from '@/components/ui/button'
import { useTranslation } from 'react-i18next'
import type { Gazette } from '@/api/gazettes'
import { Badge } from '@/components/ui/badge'
import { intlLocale } from '@/i18n'
import { useLocalizedText } from '@/i18n/localized'
import { fmtDate } from '@/lib/format'
import { cn } from '@/lib/utils'
import { FileLinks } from './FileLinks'
import { useKindLabel } from './kinds'
import { WhyButton } from './PrivacyNote'
import { Snippet } from './Snippet'
import { useTypeName } from './TypeTabs'
import { DocTitle, useDocTitle } from './titles'

const weekday = (iso: string) => new Date(`${iso}T00:00:00Z`).toLocaleDateString(intlLocale(), { weekday: 'short', timeZone: 'UTC' })

/** Where a snippet's page can be opened: the copy of that language, when it has a direct address. */
function snippetPage(g: Gazette) {
  const s = g.snippet
  if (!s?.page) return null
  const f = g.files.find((x) => x.lang === s.lang && x.url && x.status === 'ok')
  return f ? { href: `${f.url}#page=${s.page}`, page: s.page, ocr: f.text === 'ocr' } : { href: null, page: s.page, ocr: g.files.find((x) => x.lang === s.lang)?.text === 'ocr' }
}

export type RowProps = {
  g: Gazette
  /** the search has words: restricted gazettes then say they were matched by title */
  words: boolean
  isNew?: boolean
  onOpen: (docId: string) => void
  /** a heading above the row (the exact-number hit) */
  lead?: string
  /** name the type (a search over every type: an extraordinary gazette is told apart from an Act); the other types always are */
  showType?: boolean
  className?: string
}

export function ResultRow({ g, words, isNew, onOpen, lead, showType, className }: RowProps) {
  const { t } = useTranslation('gazettes')
  const kindLabel = useKindLabel()
  const typeName = useTypeName()
  const docTitle = useDocTitle()
  const name = g.number ?? docTitle(g) ?? g.title.en ?? g.doc_id
  const text = useLocalizedText()
  const sp = snippetPage(g)
  const places = g.places.map((p) => text({ en: p.name, si: p.name_si, ta: p.name_ta }))
  return (
    <li id={`gz-${g.doc_id}`} className={cn('border-t border-line py-5', className)}>
      {lead && <p className="mb-2 text-[12.5px] font-medium text-brand-ink">{lead}</p>}
      <article aria-labelledby={`gz-${g.doc_id}-t`} className="grid grid-cols-1 gap-x-6 gap-y-3 md:grid-cols-[6rem_minmax(0,1fr)_minmax(0,10rem)] lg:grid-cols-[7.5rem_minmax(0,1fr)_minmax(0,13rem)] [overflow-wrap:anywhere]">
        <div className="flex flex-wrap items-baseline gap-x-2 md:block">
          <p className="t-num text-sm font-medium text-ink">{fmtDate(g.issued_on, 'medium')}</p>
          <p className="text-xs text-ink3">{weekday(g.issued_on)}</p>
        </div>

        <div className="min-w-0">
          <h3 id={`gz-${g.doc_id}-t`} className="text-base leading-snug font-semibold text-ink">
            <Button variant="inline" type="button" onClick={() => onOpen(g.doc_id)} data-row-title className="pressable rounded-sm text-left hover:underline hover:underline-offset-2 line-clamp-2 max-w-full">
              {g.untitled ? (
                <>
                  {t('row.untitled', { number: g.number })} <span className="font-normal text-ink2">{t('row.untitledNote')}</span>
                </>
              ) : (
                <DocTitle g={g} />
              )}
            </Button>
            {isNew && (
              <Badge variant="brand" className="ml-2 align-[0.15em]">
                {t('row.new')}
              </Badge>
            )}
            {g.withdrawn && (
              <Badge variant="warn" className="ml-2 align-[0.15em]">
                {t('row.withdrawn')}
              </Badge>
            )}
          </h3>

          {g.restricted ? (
            words && (
              <p className="mt-2 flex flex-wrap items-center gap-x-1.5 text-[13px] leading-relaxed text-ink2">
                <span>{t('row.titleOnly')}</span>
                <WhyButton />
              </p>
            )
          ) : (
            g.snippet && (
              <>
                <Snippet snippet={g.snippet} className="mt-2 line-clamp-3 max-w-[78ch] text-[14px] leading-relaxed text-ink2" />
                {sp && (
                  <p className="mt-1 text-xs text-ink3">
                    {sp.href ? (
                      <a href={sp.href} target="_blank" rel="noreferrer noopener" className="link-draw">
                        {t('row.page', { page: sp.page })}
                      </a>
                    ) : (
                      t('row.page', { page: sp.page })
                    )}
                    {sp.ocr && <> · {t('row.ocr')}</>}
                  </p>
                )}
              </>
            )
          )}

          {places.length > 0 && (
            <p className="mt-2 text-[13px] text-ink2">
              <span className="text-ink3">{t('row.place')}</span> {places.join(', ')}
            </p>
          )}
          <FileLinks g={g} className="mt-3" />
        </div>

        <div className="flex min-w-0 flex-wrap items-center gap-2 md:flex-col md:items-end md:gap-1.5 md:text-right">
          {g.number && <span className="t-num inline-flex items-center gap-1.5 font-mono text-[13px] font-medium text-ink">{g.number}</span>}
          {(showType || g.type !== 'extraordinary') && <Badge variant="brand">{typeName(g.type)}</Badge>}
          {/* an Act and a Bill have one kind, which the type badge already says */}
          {g.type !== 'act' && g.type !== 'bill' && <Badge variant="outline">{kindLabel(g.kind, g.kind_label)}</Badge>}
          {g.restricted && <Badge variant="neutral">{t('row.titleOnlyBadge')}</Badge>}
          <Button variant="link" type="button" onClick={() => onOpen(g.doc_id)} className="pressable inline-flex min-h-11 items-center rounded-md px-2 text-[13px] text-brand-ink hover:underline sm:min-h-8 md:mt-1" aria-label={t('row.detailsFor', { name })}>
            {t('row.details')}
          </Button>
        </div>
      </article>
    </li>
  )
}
