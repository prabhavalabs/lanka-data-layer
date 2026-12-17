import { Button } from '@/components/ui/button'
import { Check, Copy, ExternalLink } from 'lucide-react'
import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { Badge } from '@/components/ui/badge'
import { Card, CardContent, CardFooter, CardHeader } from '@/components/ui/card'
import { useCopy } from '@/lib/hooks'
import { cn } from '@/lib/utils'
import { levelSpan } from './model'
import { SwapLabel } from '@/components/common/bits'

/** Equal-height cards in rows with no empty cell: the cards of a short last row widen to fill it. */
export function LevelGrid({ children, className }: { children: ReactNode[]; className?: string }) {
  const items = children.filter(Boolean)
  return (
    <ul className={cn('grid grid-cols-6 gap-3 sm:gap-4', className)}>
      {items.map((c, i) => (
        <li key={i} className={cn('flex min-w-0', levelSpan(i, items.length))}>
          <div className="min-w-0 flex-1">{c}</div>
        </li>
      ))}
    </ul>
  )
}

export function Section({ id, title, intro, count, children }: { id: string; title: string; intro: ReactNode; count?: number; children: ReactNode }) {
  return (
    <section id={id} aria-labelledby={`${id}-h`} className="scroll-mt-36 pt-12 first:pt-2 sm:pt-14">
      <div className="mb-6 max-w-[68ch]">
        <h2 id={`${id}-h`} className="t-h3 flex flex-wrap items-baseline gap-x-3">
          {title}
          {count !== undefined && <span className="t-num font-mono text-[12px] font-normal text-ink3">{count}</span>}
        </h2>
        <p className="mt-2 text-[14.5px] leading-relaxed text-ink2">{intro}</p>
      </div>
      {children}
    </section>
  )
}

export function Dt({ children }: { children: ReactNode }) {
  return <dt className="t-label mb-1">{children}</dt>
}

function CopyCredit({ text }: { text: string }) {
  const [copied, copy] = useCopy()
  const { t } = useTranslation('credits')
  return (
    <Button variant="inline"
      type="button"
      onClick={() => copy(text)}
      aria-label={copied ? t('entry.copiedAria') : t('entry.copyAria')}
      className="pressable -my-1 inline-flex shrink-0 items-center gap-1 rounded-md px-1.5 py-1 text-[11.5px] text-ink3 outline-none hover:bg-bg3 hover:text-ink focus-visible:ring-[3px] focus-visible:ring-ring/50"
    >
      {copied ? <Check className="size-3.5 text-ok" /> : <Copy className="size-3.5" />}
      <SwapLabel on={copied} off={t('entry.copy')} onLabel={t('entry.copied')} />
    </Button>
  )
}

export type EntryProps = {
  name: string
  badge?: ReactNode
  what: ReactNode
  /** dataset titles we publish from this source */
  datasets?: { id: string; title: string }[]
  licence: ReactNode
  attribution?: string | null
  link: { label: string; href: string }
  note?: ReactNode
}

/** One credited party. Always the same five facts, in the same order, so a page of them scans. */
export function EntryCard({ name, badge, what, datasets, licence, attribution, link, note }: EntryProps) {
  const { t } = useTranslation('credits')
  const { t: tc } = useTranslation()
  return (
    <Card className="h-full gap-4 border-line bg-bg2 py-5 shadow-none">
      <CardHeader className="gap-1.5 px-5">
        <div className="flex flex-wrap items-start justify-between gap-x-3 gap-y-1.5">
          <h3 className="min-w-0 text-[15px] leading-snug font-semibold [overflow-wrap:anywhere]">{name}</h3>
          {badge}
        </div>
      </CardHeader>
      <CardContent className="flex flex-1 flex-col gap-4 px-5">
        <div className="space-y-2 text-[13.5px] leading-relaxed text-ink2">
          <p>{what}</p>
          {datasets && datasets.length > 0 && (
            <ul className="space-y-0.5">
              {datasets.slice(0, 3).map((d) => (
                <li key={d.id} className="truncate">
                  <Link to={`/data/${d.id}`} title={d.title} className="link-draw text-[12.5px] text-ink">
                    {d.title}
                  </Link>
                </li>
              ))}
              {datasets.length > 3 && <li className="text-[12px] text-ink3">{t('entry.andMore', { count: datasets.length - 3 })}</li>}
            </ul>
          )}
        </div>
        <dl className="mt-auto space-y-3 text-[13px]">
          <div>
            <Dt>{t('entry.licence')}</Dt>
            <dd className="flex flex-wrap items-center gap-x-2 gap-y-1 text-ink">{licence}</dd>
          </div>
          {attribution && (
            <div>
              <Dt>{t('entry.creditAs')}</Dt>
              <dd className="flex items-start justify-between gap-2 rounded-lg border border-line bg-bg3/50 px-2.5 py-2 text-[12.5px] leading-snug text-ink">
                <span className="min-w-0 [overflow-wrap:anywhere]">{attribution}</span>
                <CopyCredit text={attribution} />
              </dd>
            </div>
          )}
        </dl>
        {note && <p className="text-[12.5px] leading-relaxed text-ink3">{note}</p>}
      </CardContent>
      <CardFooter className="px-5">
        <a href={link.href} target="_blank" rel="noreferrer noopener" className="link-draw inline-flex max-w-full items-center gap-1.5 text-[13px] font-medium text-ink outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50">
          <span className="truncate">{link.label}</span>
          <ExternalLink className="size-3.5 shrink-0 text-ink3" />
          <span className="sr-only">{tc('opensInNewTab')}</span>
        </a>
      </CardFooter>
    </Card>
  )
}

export const LicenceLink = ({ label, url }: { label: string; url?: string | null }) =>
  url ? (
    <a href={url} target="_blank" rel="noreferrer noopener" className="link-draw font-medium">
      {label}
    </a>
  ) : (
    <span className="font-medium">{label}</span>
  )

export const StatusBadge = ({ variant, children }: { variant: 'ok' | 'warn' | 'bad' | 'neutral' | 'brand' | 'outline'; children: ReactNode }) => <Badge variant={variant}>{children}</Badge>
