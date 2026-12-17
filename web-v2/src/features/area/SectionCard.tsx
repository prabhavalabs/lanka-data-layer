import { ScrollArea } from '@/components/ui/scroll-area'
import { Table, TableHeader, TableBody, TableRow, TableHead, TableCell, TableCaption } from '@/components/ui/table'
import { ArrowRight, BarChart3, Map as MapIcon, Table2 } from 'lucide-react'
import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { Eyebrow, Reveal, SampleMark } from '@/components/common/bits'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { cn } from '@/lib/utils'

export type View = 'chart' | 'table'

/** Chart or table; with `map`, a map first (a dataset of features, say). */
export function ViewToggle<V extends string = View>({ value, onChange, label, map = false }: { value: V; onChange: (v: V) => void; label: string; map?: boolean }) {
  const { t } = useTranslation('area')
  return (
    <ToggleGroup type="single" value={value} onValueChange={(v) => v && onChange(v as V)} aria-label={t(map ? 'card.viewAriaMap' : 'card.viewAria', { label })} className="shrink-0 max-md:h-12">
      {map && (
        <ToggleGroupItem value="map">
          <MapIcon />
          {t('card.map')}
        </ToggleGroupItem>
      )}
      <ToggleGroupItem value="chart">
        <BarChart3 />
        {t('card.chart')}
      </ToggleGroupItem>
      <ToggleGroupItem value="table">
        <Table2 />
        {t('card.table')}
      </ToggleGroupItem>
    </ToggleGroup>
  )
}

/** One thematic section: finding-style title, charts, then a mono source + vintage line. */
export function SectionCard({
  id,
  n,
  kicker,
  title,
  lead,
  actions,
  children,
  source,
  href,
  hrefLabel,
  sample = false,
}: {
  id: string
  n: string
  kicker: string
  title: ReactNode
  lead?: ReactNode
  actions?: ReactNode
  children: ReactNode
  source: ReactNode
  href: string
  hrefLabel?: string
  /** the whole section still shows bundled sample values */
  sample?: boolean
}) {
  const { t } = useTranslation('area')
  return (
    <section id={id} aria-labelledby={`${id}-title`} className="scroll-mt-24">
      <Reveal>
        <div className="surface overflow-hidden shadow-[var(--shadow-sm)]">
          <header className="flex flex-wrap items-start justify-between gap-x-6 gap-y-4 px-5 pt-5 sm:px-7 sm:pt-6">
            <div className="max-w-[660px] min-w-0">
              <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
                <Eyebrow n={n}>{kicker}</Eyebrow>
                {sample && <SampleMark />}
              </div>
              <h2 id={`${id}-title`} className="t-h3 mt-3">
                {title}
              </h2>
              {lead && <p className="mt-1.5 text-[14px] leading-relaxed text-ink2">{lead}</p>}
            </div>
            {actions}
          </header>
          <div className="px-5 pt-6 pb-6 sm:px-7 sm:pb-7">{children}</div>
          <footer className="flex flex-wrap items-center justify-between gap-x-6 gap-y-2 border-t border-line bg-bg3/45 px-5 py-3 sm:px-7">
            <p className="t-label leading-relaxed">{source}</p>
            <Link to={href} className="group inline-flex items-center gap-1 text-[13px] font-medium text-brand-ink">
              <span className="link-draw">{hrefLabel ?? t('card.seeIndicator')}</span>
              <ArrowRight className="size-3.5 transition-transform duration-200 ease-[cubic-bezier(0.23,1,0.32,1)] group-hover:translate-x-0.5" />
            </Link>
          </footer>
        </div>
      </Reveal>
    </section>
  )
}

export function ChartTitle({ children, sub, className, sample = false }: { children: ReactNode; sub?: ReactNode; className?: string; sample?: boolean }) {
  return (
    <div className={cn('mb-3', className)}>
      <h3 className="flex flex-wrap items-center gap-x-2 gap-y-1 text-[13px] font-medium tracking-[-0.005em] text-ink">
        {children}
        {sample && <SampleMark />}
      </h3>
      {sub && <p className="mt-0.5 text-[12px] text-ink3">{sub}</p>}
    </div>
  )
}

/** Small key figure used beside charts. */
export function Fact({ label, value, note }: { label: string; value: ReactNode; note?: ReactNode }) {
  return (
    <div className="min-w-0">
      <dt className="t-label">{label}</dt>
      <dd className="t-num mt-1 text-[19px] leading-none font-semibold tracking-[-0.02em] text-ink">{value}</dd>
      {note && <dd className="t-num mt-1 text-[12px] text-ink2">{note}</dd>}
    </div>
  )
}

/** The numbers behind a chart. First column left-aligned, the rest right-aligned tabular. */
export function MiniTable({ head, rows, caption }: { head: string[]; rows: (string | number)[][]; caption: string }) {
  return (
    <ScrollArea axis="both" className="max-h-[420px] rounded-lg border border-line">
      <Table className="w-full border-collapse text-[13px]">
        <TableCaption className="sr-only">{caption}</TableCaption>
        <TableHeader>
          <TableRow>
            {head.map((h, i) => (
              <TableHead key={h} scope="col" className={cn('sticky top-0 z-10 border-b border-line2 bg-bg3 px-3 py-2 text-[11.5px] font-medium whitespace-nowrap text-ink2', i === 0 ? 'text-left' : 'text-right')}>
                {h}
              </TableHead>
            ))}
          </TableRow>
        </TableHeader>
        <TableBody>
          {rows.map((r, ri) => (
            <TableRow key={ri} className="border-b border-line last:border-0">
              {r.map((c, i) => (
                <TableCell key={i} className={cn('px-3 py-[7px] whitespace-nowrap', i === 0 ? 'text-left text-ink' : 't-num text-right text-ink2')}>
                  {c}
                </TableCell>
              ))}
            </TableRow>
          ))}
        </TableBody>
      </Table>
    </ScrollArea>
  )
}
