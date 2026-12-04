import { useQuery } from '@tanstack/react-query'
import { ArrowUpRight } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { gazetteDetailQuery, type Gazette } from '@/api/gazettes'
import { SampleMark } from '@/components/common/bits'
import { Badge } from '@/components/ui/badge'
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet'
import { L, useLocalizedText } from '@/i18n/localized'
import { fmtDate } from '@/lib/format'
import { useMediaQuery } from '@/lib/hooks'
import { CORRECTION_URL, GOVERNMENT_PRINTER_URL } from '@/lib/legal'
import { FileLinks } from './FileLinks'
import { useKindLabel } from './kinds'
import { WhyButton } from './PrivacyNote'

/** The gazette opened from a result (`?doc=`): its facts and its files. No text viewer: the PDF opens elsewhere. */
export function GazetteDetail({ docId, known, onClose }: { docId: string; known?: Gazette; onClose: () => void }) {
  const { t } = useTranslation('gazettes')
  const kindLabel = useKindLabel()
  const text = useLocalizedText()
  const phone = useMediaQuery('(max-width: 639.98px)')
  const q = useQuery({ ...gazetteDetailQuery(docId), enabled: !!docId && !known })
  const g = known ?? q.data?.gazette ?? null
  const missing = !known && !q.isPending && !g
  return (
    <Sheet open={!!docId} onOpenChange={(o) => !o && onClose()}>
      <SheetContent side={phone ? 'bottom' : 'right'} className={phone ? 'h-[92svh] max-h-[92svh]' : 'max-w-[560px]'} aria-describedby="gz-detail-desc">
        <SheetTitle className="px-5 pt-5 pr-14 text-[17px] leading-snug font-semibold text-ink">{g ? g.untitled ? t('row.untitled', { number: g.number }) : <L v={g.title} /> : t('detail.loading')}</SheetTitle>
        <SheetDescription id="gz-detail-desc" className="sr-only">
          {t('detail.description')}
        </SheetDescription>
        <div className="scroll-thin min-h-0 flex-1 space-y-5 overflow-y-auto px-5 pt-3 pb-8">
          {!g && q.isPending && <div className="skeleton h-40 w-full" />}
          {missing && <p className="text-[14px] text-ink2">{t('detail.missing', { id: docId })}</p>}
          {g && (
            <>
              <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-5 gap-y-2.5 text-[13.5px]">
                <dt className="text-ink3">{t('detail.number')}</dt>
                <dd className="t-num font-mono font-medium text-ink">{g.number}</dd>
                <dt className="text-ink3">{t('detail.issued')}</dt>
                <dd className="t-num text-ink">{fmtDate(g.issued_on, 'long')}</dd>
                <dt className="text-ink3">{t('detail.kind')}</dt>
                <dd className="flex flex-wrap items-center gap-2">
                  <Badge variant="outline">{kindLabel(g.kind, g.kind_label)}</Badge>
                  {g.restricted && <Badge variant="neutral">{t('row.titleOnlyBadge')}</Badge>}
                  {g.withdrawn && <Badge variant="warn">{t('row.withdrawn')}</Badge>}
                </dd>
                {g.places.length > 0 && (
                  <>
                    <dt className="text-ink3">{t('detail.places')}</dt>
                    <dd className="text-ink">{g.places.map((p) => text({ en: p.name, si: p.name_si, ta: p.name_ta })).join(', ')}</dd>
                  </>
                )}
              </dl>
              {g.restricted && (
                <p className="text-[13px] leading-relaxed text-ink2">
                  {t('detail.restricted')} <WhyButton />
                </p>
              )}
              <section aria-labelledby="gz-detail-files">
                <h3 id="gz-detail-files" className="t-label mb-2">
                  {t('detail.files')}
                </h3>
                <FileLinks g={g} stacked />
                <p className="mt-2 text-[12.5px] leading-relaxed text-ink3">{t('detail.filesNote')}</p>
              </section>
              <ul className="space-y-2 border-t border-line pt-4 text-[13.5px]">
                <li>
                  <a href={GOVERNMENT_PRINTER_URL} target="_blank" rel="noreferrer noopener" className="link-draw inline-flex items-center gap-1 text-ink">
                    {t('detail.official')} <ArrowUpRight className="size-3.5" aria-hidden />
                  </a>
                </li>
                {g.cited_by.map((c) => (
                  <li key={c.href}>
                    <Link to={c.href} className="link-draw text-ink">
                      {t('detail.usedOnGovernment')}
                    </Link>
                  </li>
                ))}
                <li>
                  <a href={CORRECTION_URL} target="_blank" rel="noreferrer noopener" className="link-draw inline-flex items-center gap-1 text-ink">
                    {t('detail.report')} <ArrowUpRight className="size-3.5" aria-hidden />
                  </a>
                </li>
              </ul>
              {q.data?.sample && <SampleMark />}
            </>
          )}
        </div>
      </SheetContent>
    </Sheet>
  )
}
