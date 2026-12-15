import { Skeleton } from '@/components/ui/skeleton'
import { ScrollArea } from '@/components/ui/scroll-area'
import { Table, TableHeader, TableBody, TableRow, TableHead, TableCell, TableCaption } from '@/components/ui/table'
import { Button } from '@/components/ui/button'
import { ExternalLink } from 'lucide-react'
import { type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { type Credit } from '@/api/finance'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { licenceLabel } from '@/features/credits/model'
import { cn } from '@/lib/utils'
import { ChevronRight } from 'lucide-react'

/** A section of the page: its question as the heading, a plain sentence under it, then the figures and their credit. */
export function Section({ id, title, lead, controls, children, credits }: { id: string; title: string; lead?: ReactNode; controls?: ReactNode; children: ReactNode; credits?: (Credit | null)[] }) {
  const hid = `${id}-h`
  return (
    <section id={id} aria-labelledby={hid} className="mt-14 scroll-mt-24 sm:mt-16">
      <div className="flex flex-wrap items-end justify-between gap-x-6 gap-y-3">
        <div className="min-w-0 max-w-[68ch]">
          <h2 id={hid} className="t-h2 !text-[clamp(1.35rem,1.1rem+1vw,1.85rem)]">
            {title}
          </h2>
          {lead && <p className="mt-2 text-[15px] leading-relaxed text-ink2">{lead}</p>}
        </div>
        {controls && <div className="flex min-w-0 max-w-full flex-wrap items-center gap-2">{controls}</div>}
      </div>
      <div className="mt-5">{children}</div>
      {credits && <Credits credits={credits} />}
    </section>
  )
}

/** Who published the numbers, under what licence, and where to read the whole dataset. */
export function Credits({ credits }: { credits: (Credit | null)[] }) {
  const { t } = useTranslation('finances')
  const list = credits.filter((c): c is Credit => !!c)
  if (!list.length) return null
  return (
    <ul className="mt-4 flex flex-col gap-1 text-[12.5px] leading-relaxed text-ink3">
      {list.map((c) => (
        <li key={c.dataset}>
          {t('credit.source')}:{' '}
          <a href={c.url} target="_blank" rel="noreferrer noopener" className="link-draw text-ink2 hover:text-ink">
            {c.publisher}, {c.title}
            <ExternalLink className="ml-1 inline size-3 -translate-y-px" aria-hidden />
            <span className="sr-only"> {t('credit.newTab')}</span>
          </a>
          {c.licence && (
            <>
              {' · '}
              {t('credit.licence')}: <span className="text-ink2">{licenceLabel(c.licence)}</span>
            </>
          )}
          {' · '}
          <Link to={`/data/${c.dataset}`} className="link-draw text-ink2 hover:text-ink">
            {t('credit.dataset')}
          </Link>
          {c.version && <span className="t-num"> · {t('credit.release', { v: c.version })}</span>}
        </li>
      ))}
    </ul>
  )
}

/** A segmented choice that always has one option picked. */
export function Seg<T extends string>({ value, onChange, options, label }: { value: T; onChange: (v: T) => void; options: { value: T; label: string }[]; label: string }) {
  return (
    <ToggleGroup type="single" value={value} onValueChange={(v) => v && onChange(v as T)} aria-label={label} className="h-auto min-h-9 max-w-full flex-wrap">
      {options.map((o) => (
        <ToggleGroupItem key={o.value} value={o.value} className="h-auto min-h-7 min-w-fit flex-auto px-2 text-[12.5px] sm:px-3">
          {o.label}
        </ToggleGroupItem>
      ))}
    </ToggleGroup>
  )
}

/** The figures of a chart as a table, for anyone who would rather read than hover. */
export function ChartData({ columns, rows, caption }: { columns: string[]; rows: (string | number)[][]; caption: string }) {
  const { t } = useTranslation('finances')
  return (
    <Collapsible className="mt-3 border-t border-line pt-1">
      <CollapsibleTrigger className="group flex items-center gap-1.5 py-2 text-[12.5px] text-ink2 hover:text-ink">
        <ChevronRight className="size-3.5 transition-transform group-data-[state=open]:rotate-90 motion-reduce:transition-none" aria-hidden />
        {t('chart.showTable')}
      </CollapsibleTrigger>
      <CollapsibleContent>
        <ScrollArea axis="both" className="relative max-h-72 rounded-lg border border-line" viewportProps={{ tabIndex: 0, role: 'region', 'aria-label': caption }}>
          <Table className="w-full min-w-max border-collapse text-[12.5px]">
            <TableCaption className="sr-only">{caption}</TableCaption>
            <TableHeader className="sticky top-0 bg-bg3">
              <TableRow>
                {columns.map((c, k) => (
                  <TableHead key={c} scope="col" className={cn('px-3 py-2 font-medium text-ink2', k === 0 ? 'text-left' : 'text-right')}>
                    {c}
                  </TableHead>
                ))}
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.map((r) => (
                <TableRow key={String(r[0])} className="border-t border-line">
                  {r.map((c, k) => (
                    <TableCell key={k} className={cn('t-num px-3 py-1.5', k === 0 ? 'text-left font-medium text-ink' : 'text-right text-ink2')}>
                      {c}
                    </TableCell>
                  ))}
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </ScrollArea>
      </CollapsibleContent>
    </Collapsible>
  )
}

/** A number with its label, for the rows of figures: all cards of a row stretch to the tallest. */
export function Stat({ full, label, value, sub, tone, children }: { full?: boolean; label: string; value: ReactNode; sub?: ReactNode; tone?: 'bad' | 'ok'; children?: ReactNode }) {
  return (
    <div className="surface flex h-full flex-col gap-1 p-4 sm:p-5">
      <p className="text-[12.5px] font-medium text-ink2">{label}</p>
      <p className={cn('t-num leading-tight font-semibold tracking-tight text-ink [overflow-wrap:anywhere]', full ? 'text-[17px]' : 'text-[1.65rem]', tone === 'bad' && 'text-bad')}>{value}</p>
      {sub && <p className="text-[12.5px] leading-snug text-ink2">{sub}</p>}
      {children && <div className="mt-auto pt-2">{children}</div>}
    </div>
  )
}

/** Something to look at while a section's data is on its way: as tall as the finished chart, so nothing jumps. */
export function ChartSkeleton({ h = 'h-72' }: { h?: string }) {
  const { t } = useTranslation('finances')
  return <Skeleton className={cn('w-full rounded-xl', h)} aria-busy aria-label={t('loading')} />
}

export function ErrorBox({ error, retry }: { error: unknown; retry: () => void }) {
  const { t } = useTranslation('finances')
  return (
    <div role="alert" className="rounded-2xl border border-dashed border-bad/40 bg-bad-soft p-6 text-center">
      <p className="text-[15px] font-semibold text-ink">{t('error.title')}</p>
      <p className="mx-auto mt-1 max-w-[56ch] text-[13.5px] text-ink2">{error instanceof Error ? error.message : t('error.body')}</p>
      <Button variant="inline" type="button" onClick={retry} className="pressable mt-3 inline-flex h-8 items-center rounded-md border border-line2 px-3 text-[13px] text-ink hover:bg-bg3">
        {t('error.retry')}
      </Button>
    </div>
  )
}

/** A quiet note under a chart: what the figures are not. */
export function Note({ children, tone = 'plain' }: { children: ReactNode; tone?: 'plain' | 'warn' }) {
  return <p className={cn('mt-3 max-w-[80ch] text-[13px] leading-relaxed', tone === 'warn' ? 'rounded-lg border border-warn/35 bg-warn-soft px-3.5 py-2.5 text-ink' : 'text-ink2')}>{children}</p>
}
