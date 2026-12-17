import { Button } from '@/components/ui/button'
// One ministry as a card: number and stamp, title, the minister, count and kind bar, five institutions, and a footer that opens the sheet.
// The card is a subgrid of six tracks (head, title, holder, meter, list, footer), so a whole row of cards lines up. Without subgrid it is a flex column with the same reserved heights.
import { ArrowRight } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { useMediaQuery } from '@/lib/hooks'
import { KINDS, shortOf, type StructureInstitution, type StructurePortfolio } from '@/api/civic'
import { Card } from '@/components/ui/card'
import type { Theme } from '@/lib/hooks'
import { fmtInt } from '@/lib/format'
import { cn } from '@/lib/utils'
import { HolderLine } from '@/features/people/shared'
import { GazetteStamp, KindDot, kindFill, Mark } from '../shared'
import { kindSentence } from './kinds'

/** How many institutions a card previews. Always five rows are reserved, so cards never change height. A phone shows three: the footer opens the rest. */
export const PREVIEW = 5
const PREVIEW_PHONE = 3

function KindBar({ items, theme }: { items: StructureInstitution[]; theme: Theme }) {
  const { t } = useTranslation('govdetail')
  const counts = KINDS.map((k) => [k, items.filter((i) => i.kind === k).length] as const).filter(([, n]) => n > 0)
  const label = kindSentence(counts)
  return (
    <div className="flex h-1.5 gap-[2px] overflow-hidden rounded-full bg-bg3" role="img" aria-label={label || t('sizes.none')}>
      {counts.map(([k, n]) => (
        <span key={k} style={{ flex: `${n} 1 0%`, ...kindFill(k, theme) }} className="min-w-[3px]" />
      ))}
    </div>
  )
}

export type MinistryCardProps = {
  /** the ministry with its institutions already narrowed by the kind filter */
  p: StructurePortfolio
  /** the same ministry unfiltered, for the footer's totals */
  full: StructurePortfolio
  q: string
  theme: Theme
  onEntity(key: string): void
  onMinistry(key: string): void
  /** the first day ministers are recorded, for the "recorded from" line */
  coverageFrom?: string | null
  /** grid placement classes (column spans for the last row) */
  className?: string
  /** classes for the list when the card is wide enough to flow its rows into columns */
  listClassName?: string
}

export function MinistryCard({ p, full, q, theme, onEntity, onMinistry, coverageFrom, className, listClassName }: MinistryCardProps) {
  const { t } = useTranslation('govdetail')
  const { t: tp } = useTranslation('people')
  const needle = q.trim().toLowerCase()
  const name = shortOf(p)
  // a minister's name matching counts like the ministry's own name: the whole card stays
  const titleHit = !!needle && (name.toLowerCase().includes(needle) || [p.holder, ...(p.other_holders ?? [])].some((h) => !!h && h.name.toLowerCase().includes(needle)))
  const matched = needle && !titleHit ? p.institutions.filter((i) => i.text.toLowerCase().includes(needle)) : p.institutions
  const phone = useMediaQuery('(max-width: 639.98px)')
  const rows = matched.slice(0, phone ? PREVIEW_PHONE : PREVIEW)
  const more = matched.length - rows.length
  const filtered = p.institutions.length !== full.institutions.length
  const counts = t('card.counts', {
    institutions: t('count.institutions', { count: full.institutions.length, n: fmtInt(full.institutions.length) }),
    functions: t('count.functions', { count: full.functions.length, n: fmtInt(full.functions.length) }),
    laws: t('count.laws', { count: full.laws.length, n: fmtInt(full.laws.length) }),
  })
  const deputies = p.deputies?.length ?? 0
  const base = needle && more > 0 ? t('card.footerMatches', { count: more, n: fmtInt(more) }) : t('card.footerAll', { counts })
  const footer = deputies > 0 ? tp('card.withDeputies', { footer: base, deputies: tp('card.deputies', { count: deputies, n: fmtInt(deputies) }) }) : base
  const headId = `ministry-${p.portfolio_key}`
  return (
    <Card
      role="group"
      aria-labelledby={headId}
      className={cn(
        'group/card min-w-0 gap-0 overflow-hidden rounded-xl border-line bg-bg2 p-0 shadow-none transition-colors duration-150 [@media(hover:hover)]:hover:border-line2',
        // subgrid: five tracks of the parent grid, no gap inside the card; flex column otherwise
        'flex flex-col supports-[grid-template-rows:subgrid]:row-span-6 supports-[grid-template-rows:subgrid]:grid supports-[grid-template-rows:subgrid]:grid-rows-subgrid supports-[grid-template-rows:subgrid]:gap-y-0 grid-cols-[minmax(0,1fr)]',
        className,
      )}
    >
      <div className="flex items-center justify-between gap-3 px-5 pt-5">
        <span className="t-label t-num">{String(p.seq).padStart(2, '0')}</span>
        <GazetteStamp docId={p.doc_id} page={p.page} />
      </div>
      <h3 id={headId} title={p.title} className="min-h-[calc(2lh+0.25rem)] px-5 pt-1 text-base leading-snug font-semibold tracking-tight text-ink">
        <span className="line-clamp-2">
          <Mark text={name} q={q} />
        </span>
      </h3>
      <div className="px-5 pt-3 min-h-[3.25rem]">{p.holder_state ? <HolderLine info={{ holder_state: p.holder_state, holder: p.holder, other_holders: p.other_holders, last_holder: p.last_holder }} coverageFrom={coverageFrom} /> : null}</div>
      <div className="px-5 pt-2">
        <p className="t-num text-sm text-ink2">
          <span className="font-semibold text-ink">{fmtInt(p.institutions.length)}</span>
          {filtered && <span> {t('card.ofTotal', { n: fmtInt(full.institutions.length) })}</span>} {t('word.institutions', { count: full.institutions.length })}
        </p>
        <div className="mt-2">
          <KindBar items={p.institutions} theme={theme} />
        </div>
      </div>
      <ul className={cn('px-3 pt-3 pb-3 min-h-[calc(3*2.25rem+1.5rem)] sm:min-h-[calc(5*1.75rem+1.5rem)]', listClassName)} aria-label={t('card.group', { name })}>
        {rows.map((i) => (
          <li key={i.item_no} className="break-inside-avoid">
            {i.entity_key ? (
              <Button variant="inline"
                type="button"
                onClick={() => onEntity(i.entity_key!)}
                title={t('card.seeHistory', { name: i.text })}
                aria-label={t('answers.historyOf', { name: i.text })}
                className="flex h-9 w-full items-center gap-2 rounded-md px-2 text-left text-sm text-ink hover:bg-bg3 hover:text-brand-ink sm:h-7"
              >
                <KindDot kind={i.kind} theme={theme} />
                <span className="min-w-0 flex-1 truncate">
                  <Mark text={i.text} q={q} />
                </span>
              </Button>
            ) : (
              <span className="flex h-9 w-full items-center gap-2 px-2 text-sm text-ink sm:h-7">
                <KindDot kind={i.kind} theme={theme} />
                <span className="min-w-0 flex-1 truncate" title={i.text}>
                  {i.text}
                </span>
              </span>
            )}
          </li>
        ))}
        {!rows.length && <li className="flex h-7 items-center px-2 text-sm text-ink3">{t('noInstitutions')}</li>}
      </ul>
      <Button variant="inline"
        type="button"
        data-ministry={p.portfolio_key}
        onClick={() => onMinistry(p.portfolio_key)}
        className="pressable-flat flex min-h-[3.75rem] w-full items-center justify-between gap-3 border-t border-line px-5 py-3 text-left text-sm text-ink2 transition-colors duration-[140ms] hover:text-ink focus-visible:text-ink"
      >
        <span>{footer}</span>
        <ArrowRight className="size-4 shrink-0 transition-transform duration-[140ms] [@media(hover:hover)]:group-hover/card:translate-x-0.5" aria-hidden />
      </Button>
    </Card>
  )
}
