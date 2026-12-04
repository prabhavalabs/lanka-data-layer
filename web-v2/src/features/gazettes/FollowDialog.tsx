import { Check, Copy, ExternalLink, Rss } from 'lucide-react'
import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { feedHref, qrSrc, type GazetteParams } from '@/api/gazettes'
import { absoluteApiUrl } from '@/api/http'
import { Accordion, AccordionContent, AccordionItem, AccordionTrigger } from '@/components/ui/accordion'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet'
import { fmtDate } from '@/lib/format'
import { useCopy, useMediaQuery } from '@/lib/hooks'
import { cn } from '@/lib/utils'
import { RESTRICTED_KINDS } from './kinds'

/** Free feed readers, in alphabetical order, with no recommendation. The owner confirms the list. */
const READERS: { name: string; href: string; where?: 'android' | 'apple' | 'computer' }[] = [
  { name: 'Feeder', href: 'https://news.nononsenseapps.com/', where: 'android' },
  { name: 'Feedly', href: 'https://feedly.com/' },
  { name: 'Inoreader', href: 'https://www.inoreader.com/' },
  { name: 'NetNewsWire', href: 'https://netnewswire.com/', where: 'apple' },
  { name: 'Thunderbird', href: 'https://www.thunderbird.net/', where: 'computer' },
]

type Props = {
  open: boolean
  onOpenChange: (open: boolean) => void
  params: GazetteParams
  /** the words and filters, as short phrases ("electricity", "Regulations", "from 1 Jan 2024") */
  summary: string[]
  /** the newest matching gazette's date */
  newest: string | null | undefined
}

function Body({ params, summary, newest, phone }: Omit<Props, 'open' | 'onOpenChange'> & { phone: boolean }) {
  const { t } = useTranslation('gazettes')
  const { t: tc } = useTranslation()
  const [copied, copy] = useCopy()
  const [qrOk, setQrOk] = useState(true)
  const [blocked, setBlocked] = useState(false)
  const field = useId()
  const link = feedHref(params)
  const everything = summary.length === 0
  const titleOnlyFeed = !!params.q.trim() && (params.kind.length === 0 || params.kind.some((k) => RESTRICTED_KINDS.has(k)))
  const showQr = !phone && qrOk
  // i18n-used: gazettes:follow.where.
  return (
    <div className="space-y-5 p-5 pt-0 sm:p-6 sm:pt-0">
      <p className="text-[14px] leading-relaxed text-ink2">
        {everything ? t('follow.matchesAll') : t('follow.matches')} {!everything && <strong className="font-medium text-ink">{summary.join(' · ')}</strong>}
      </p>

      <div className={cn('grid items-stretch gap-4', showQr && 'sm:grid-cols-[minmax(0,1fr)_220px]')}>
        <div className="h-full space-y-5 rounded-xl border border-line bg-bg p-4 sm:p-5">
          <section aria-labelledby={`${field}-1`}>
            <h3 id={`${field}-1`} className="text-[14px] font-semibold text-ink">
              <span className="t-num mr-2 text-brand-ink">1</span>
              {t('follow.step1')}
            </h3>
            <div className="mt-2.5 flex gap-2">
              <input
                id={field}
                readOnly
                value={link}
                aria-label={t('follow.linkLabel')}
                onFocus={(e) => e.currentTarget.select()}
                className="h-11 min-w-0 flex-1 rounded-lg border border-line2 bg-bg2 px-2.5 font-mono text-xs text-ink outline-none focus-visible:border-ink3 sm:h-9"
              />
              <Button
                type="button"
                variant="outline"
                className="h-11 sm:h-9"
                onClick={() => {
                  if (!navigator.clipboard) setBlocked(true)
                  copy(link)
                  document.getElementById(field)?.focus()
                }}
              >
                {copied ? <Check /> : <Copy />} {copied ? tc('copied') : tc('copy')}
              </Button>
            </div>
            <p className="sr-only" aria-live="polite">
              {copied ? t('follow.copiedLive') : ''}
            </p>
            {blocked && <p className="mt-1.5 text-[12.5px] text-ink2">{t('follow.copyBlocked')}</p>}
          </section>
          <section aria-labelledby={`${field}-2`}>
            <h3 id={`${field}-2`} className="text-[14px] font-semibold text-ink">
              <span className="t-num mr-2 text-brand-ink">2</span>
              {t('follow.step2')}
            </h3>
            <p className="mt-1.5 text-[13.5px] leading-relaxed text-ink2">{t('follow.step2Body')}</p>
            <p className="mt-2 text-[13.5px] leading-relaxed text-ink2">
              {t('follow.free')}{' '}
              {READERS.map((r, i) => (
                <span key={r.name}>
                  {i > 0 && ' · '}
                  <a href={r.href} target="_blank" rel="noreferrer noopener" className="link-draw text-ink">
                    {r.name}
                  </a>
                  {r.where && <span className="text-ink3"> ({t(`follow.where.${r.where}`)})</span>}
                </span>
              ))}
            </p>
          </section>
          <section aria-labelledby={`${field}-3`}>
            <h3 id={`${field}-3`} className="text-[14px] font-semibold text-ink">
              <span className="t-num mr-2 text-brand-ink">3</span>
              {t('follow.step3')}
            </h3>
            <p className="mt-1.5 text-[13.5px] leading-relaxed text-ink2">{t('follow.step3Body')}</p>
          </section>
        </div>

        {showQr && (
          <div className="flex h-full flex-col items-center justify-center gap-3 rounded-xl border border-line bg-bg p-4 text-center">
            {/* the engine draws the code; the page adds no library. A white ground keeps it scannable in the dark theme. */}
            <img src={qrSrc(params)} alt={t('follow.qrAlt')} width={176} height={176} onError={() => setQrOk(false)} className="size-44 rounded-md bg-white p-2" />
            <p className="text-[12.5px] leading-relaxed text-ink2">{t('follow.qrHint')}</p>
          </div>
        )}
      </div>

      {titleOnlyFeed && <p className="text-[13px] leading-relaxed text-ink2">{t('follow.titleOnlyFeed')}</p>}

      <Accordion type="single" collapsible className="rounded-xl border border-line px-4">
        <AccordionItem value="what">
          <AccordionTrigger className="text-[13.5px]">{t('follow.what.q')}</AccordionTrigger>
          <AccordionContent className="text-[13.5px] leading-relaxed text-ink2">{t('follow.what.a')}</AccordionContent>
        </AccordionItem>
        <AccordionItem value="know">
          <AccordionTrigger className="text-[13.5px]">{t('follow.know.q')}</AccordionTrigger>
          <AccordionContent className="text-[13.5px] leading-relaxed text-ink2">{t('follow.know.a')}</AccordionContent>
        </AccordionItem>
        <AccordionItem value="other">
          <AccordionTrigger className="text-[13.5px]">{t('follow.other.q')}</AccordionTrigger>
          <AccordionContent className="space-y-2 text-[13.5px] leading-relaxed text-ink2">
            <p>{t('follow.other.a')}</p>
            <p>
              {t('follow.other.dev')} <code className="rounded bg-bg3 px-1 font-mono text-xs break-all">{absoluteApiUrl('/v2/gazettes')}</code>
            </p>
          </AccordionContent>
        </AccordionItem>
      </Accordion>

      <div className="flex flex-wrap items-center justify-between gap-3">
        <p className="text-[13px] text-ink3">{newest ? t('follow.last', { date: fmtDate(newest, 'medium') }) : t('follow.lastNone')}</p>
        <Button variant="outline" asChild className="h-11 sm:h-9">
          <a href={link} target="_blank" rel="noreferrer noopener">
            {t('follow.open')} <ExternalLink aria-hidden />
          </a>
        </Button>
      </div>
    </div>
  )
}

/** The follow dialog on a computer, a bottom sheet on a phone (where the QR code is left out: the reader is already on the phone). */
export function FollowDialog(props: Props) {
  const { t } = useTranslation('gazettes')
  const phone = useMediaQuery('(max-width: 639.98px)')
  const title = (
    <span className="flex items-center gap-2">
      <Rss className="size-[18px] text-brand-ink" aria-hidden /> {props.summary.length ? t('follow.title') : t('follow.titleAll')}
    </span>
  )
  const head = (
    <div className="p-5 pr-14 pb-3 sm:p-6 sm:pb-3">
      <p className="text-[13px] font-medium text-ink2">{t('follow.promise')}</p>
    </div>
  )
  const { open, onOpenChange, ...body } = props
  if (phone) {
    return (
      <Sheet open={open} onOpenChange={onOpenChange}>
        <SheetContent side="bottom" className="h-[92svh] max-h-[92svh]">
          <SheetTitle className="px-5 pt-5 pr-14 text-[17px] font-semibold">{title}</SheetTitle>
          <SheetDescription className="sr-only">{t('follow.promise')}</SheetDescription>
          <div className="scroll-thin min-h-0 flex-1 overflow-y-auto">
            {head}
            <Body {...body} phone />
          </div>
        </SheetContent>
      </Sheet>
    )
  }
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="top-[6vh] max-h-[88vh] max-w-[720px] overflow-y-auto" aria-describedby="gz-follow-desc">
        <DialogTitle className="px-6 pt-6 pr-14 text-[18px] font-semibold tracking-tight text-ink">{title}</DialogTitle>
        <DialogDescription id="gz-follow-desc" className="sr-only">
          {t('follow.promise')}
        </DialogDescription>
        {head}
        <Body {...body} phone={false} />
      </DialogContent>
    </Dialog>
  )
}
