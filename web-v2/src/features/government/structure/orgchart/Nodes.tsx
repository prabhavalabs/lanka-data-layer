// The boxes of the chart: President, Cabinet, one ministry, and the focus panel that lists a ministry's institutions.
import { ArrowRight, ChevronDown, Landmark } from 'lucide-react'
import { useEffect, useState, type KeyboardEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { L } from '@/i18n/localized'
import type { HoldersCoverage, PersonRef, StructureInstitution, StructurePortfolio } from '@/api/civic'
import { HolderLine, holderBrief, PersonLink } from '@/features/people/shared'
import { Button } from '@/components/ui/button'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import type { Theme } from '@/lib/hooks'
import { fmtInt } from '@/lib/format'
import { cn } from '@/lib/utils'
import { PresidentAvatar } from '../../PresidentAvatar'
import type { MergedTerm } from '../../shared'
import { capGroups, countLabel, groupByKind, nameOf } from './model'
import { kindName } from '../kinds'
import { KindBar, KindList, NewBadge, NodeHolder } from './parts'

/** What a tree item needs to take part in the roving tab stop. */
export type Rove = { active: string; onFocus(key: string): void }

const NODE = 'flex min-w-0 flex-col justify-between rounded-lg border px-3 py-2 text-left outline-offset-2'

export function PresidentNode({ term, rove, onKey }: { term: MergedTerm | null; rove: Rove; onKey: (e: KeyboardEvent) => void }) {
  const { t } = useTranslation('govdetail')
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <div
          role="treeitem"
          aria-level={1}
          aria-setsize={1}
          aria-posinset={1}
          aria-expanded
          data-conn="president"
          data-key="president"
          tabIndex={rove.active === 'president' ? 0 : -1}
          onFocus={() => rove.onFocus('president')}
          onKeyDown={onKey}
          className={cn(NODE, 'mx-auto h-[72px] w-full max-w-[420px] flex-row items-center justify-start gap-3 border-line2 bg-bg3')}
        >
          {term ? <PresidentAvatar person={term} size={40} /> : <Landmark className="size-6 shrink-0 text-ink3" aria-hidden />}
          <span className="min-w-0">
            <span className="t-label block">{t('orgchart.president')}</span>
            <span className="block truncate text-sm font-semibold text-ink">{term ? <L v={term.name} marker={false} /> : t('orgchart.noPresident')}</span>
          </span>
        </div>
      </TooltipTrigger>
      <TooltipContent>{t('orgchart.constitution')}</TooltipContent>
    </Tooltip>
  )
}

export function CabinetNode({ count, pm, holders, rove, onKey }: { count: number; pm: PersonRef | null; holders?: HoldersCoverage | null; rove: Rove; onKey: (e: KeyboardEvent) => void }) {
  const { t } = useTranslation('govdetail')
  const { t: tp } = useTranslation('people')
  // the Cabinet table is on the same page: this node takes you to it
  const toTable = () => {
    const el = document.getElementById('cabinet-table')
    el?.scrollIntoView({ behavior: window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth', block: 'start' })
  }
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <div
          role="treeitem"
          aria-level={2}
          aria-setsize={1}
          aria-posinset={1}
          aria-expanded
          data-conn="cabinet"
          data-key="cabinet"
          tabIndex={rove.active === 'cabinet' ? 0 : -1}
          onFocus={() => rove.onFocus('cabinet')}
          onKeyDown={(e) => (holders && (e.key === 'Enter' || e.key === ' ') ? (e.preventDefault(), toTable()) : onKey(e))}
          onClick={holders ? toTable : undefined}
          className={cn(NODE, 'mx-auto min-h-[72px] w-full max-w-[420px] justify-center gap-0.5 border-line2 bg-bg3', holders && 'cursor-pointer hover:border-line2 hover:bg-bg4')}
        >
          <span className="t-label block">{t('orgchart.cabinet')}</span>
          <span className="block truncate text-sm font-semibold text-ink">
            <span className="t-num">{fmtInt(count)}</span> {t('word.ministries', { count })}
          </span>
          {pm && <span className="block truncate text-xs text-ink2">{t('orgchart.primeMinister', { name: pm.name })}</span>}
          {holders && (
            <span className="block truncate text-xs text-ink2">
              {holders.with_holder >= holders.ministries
                ? tp('cabinet.node.all', { count: holders.with_holder, n: fmtInt(holders.with_holder) })
                : tp('cabinet.node.some', { named: fmtInt(holders.with_holder), without: fmtInt(holders.ministries - holders.with_holder) })}
            </span>
          )}
        </div>
      </TooltipTrigger>
      <TooltipContent>{holders ? tp('cabinet.node.tip') : t('orgchart.constitution')}</TooltipContent>
    </Tooltip>
  )
}

export function MinistryNode({
  p,
  count,
  items,
  theme,
  open,
  dim,
  fresh,
  col,
  index,
  size,
  rove,
  panelId,
  onToggle,
  onKey,
  onSheet,
}: {
  p: StructurePortfolio
  count: number
  items: StructureInstitution[]
  theme: Theme
  open: boolean
  dim: boolean
  fresh: boolean
  col: number
  index: number
  size: number
  rove: Rove
  panelId: string
  onToggle: () => void
  onKey: (e: KeyboardEvent) => void
  onSheet: () => void
}) {
  const { t } = useTranslation('govdetail')
  const { t: tp } = useTranslation('people')
  const name = nameOf(p)
  const brief = holderBrief(p).text
  return (
    <div
      role="treeitem"
      aria-level={3}
      aria-setsize={size}
      aria-posinset={index + 1}
      aria-expanded={open}
      aria-owns={open ? panelId : undefined}
      aria-label={brief ? tp('node.label', { label: t('orgchart.ministryLabel', { name, items: countLabel(count) }), holder: brief }) : t('orgchart.ministryLabel', { name, items: countLabel(count) })}
      data-conn="m"
      data-key={p.portfolio_key}
      data-open={open}
      data-skip={dim || undefined}
      tabIndex={rove.active === p.portfolio_key && !dim ? 0 : -1}
      onFocus={() => rove.onFocus(p.portfolio_key)}
      onKeyDown={onKey}
      onClick={(e) => (e.shiftKey ? onSheet() : onToggle())}
      title={p.title}
      style={{ gridColumn: col }}
      className={cn(
        NODE,
        'h-[92px] cursor-pointer gap-1 transition-[background-color,border-color,opacity] duration-[180ms] motion-reduce:transition-none',
        open ? 'border-brand bg-brand-soft' : 'border-line bg-bg2 hover:border-line2 hover:bg-bg3',
        dim && 'opacity-35',
      )}
    >
      <span className="flex items-start gap-1">
        <span className="line-clamp-2 min-w-0 flex-1 text-[13px] leading-[1.2] font-medium text-ink">
          <L v={name} marker={false} />
        </span>
        {fresh ? <NewBadge /> : <ChevronDown aria-hidden className={cn('mt-px size-3.5 shrink-0 text-ink3 transition-transform duration-[180ms] motion-reduce:transition-none', open && 'rotate-180 text-brand-ink')} />}
      </span>
      <span className="flex items-center gap-2">
        <span className="t-num shrink-0 text-xs font-semibold text-ink">{fmtInt(count)}</span>
        <KindBar items={items} theme={theme} />
      </span>
      <NodeHolder info={p} />
    </div>
  )
}

/** Grows in under the open ministry's row: height and opacity, no motion under reduced motion. */
function Reveal({ children }: { children: React.ReactNode }) {
  const [on, setOn] = useState(false)
  useEffect(() => {
    const id = requestAnimationFrame(() => setOn(true))
    return () => cancelAnimationFrame(id)
  }, [])
  return (
    <div className={cn('grid transition-[grid-template-rows,opacity] duration-[240ms] ease-out motion-reduce:transition-none', on ? 'grid-rows-[1fr] opacity-100' : 'grid-rows-[0fr] opacity-0')}>
      <div className="min-h-0 overflow-hidden">{children}</div>
    </div>
  )
}

/** The level block under the open ministry: its institutions, grouped by kind, flowing in balanced columns. */
export function FocusPanel({
  id,
  p,
  items,
  theme,
  q,
  rove,
  onKey,
  onEntity,
  onMinistry,
  coverageFrom,
}: {
  id: string
  p: StructurePortfolio
  items: StructureInstitution[]
  theme: Theme
  q: string
  rove: Rove
  onKey: (e: KeyboardEvent) => void
  onEntity: (key: string) => void
  onMinistry: () => void
  coverageFrom?: string | null
}) {
  const { t } = useTranslation('govdetail')
  const { t: tp } = useTranslation('people')
  const { groups, more } = capGroups(groupByKind(items))
  const others = [
    [tp('panel.deputies'), p.deputies ?? []],
    [tp('panel.state'), p.state_ministers ?? []],
  ] as const
  return (
    <div data-conn="panel" className="w-full">
      <Reveal>
        <div className="rounded-xl border border-line bg-bg2 p-4 sm:p-5">
          <div className="mb-3 flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
            <h3 className="text-sm font-semibold text-ink">
              <L v={nameOf(p)} /> <span className="font-normal text-ink2">· {countLabel(items.length)}</span>
            </h3>
            <Button type="button" variant="outline" size="sm" onClick={onMinistry} className="h-8">
              {t('orgchart.openFull')} <ArrowRight aria-hidden />
            </Button>
          </div>
          {p.holder_state && (
            <div className="mb-4 flex flex-col gap-2 border-b border-line pb-4">
              <HolderLine info={{ holder_state: p.holder_state, holder: p.holder, other_holders: p.other_holders, last_holder: p.last_holder }} coverageFrom={coverageFrom} size="md" className="max-w-md" />
              {others.map(([label, list]) =>
                list.length > 0 ? (
                  <p key={label} className="text-sm text-ink2">
                    {label}:{' '}
                    {list.map((h, i) => (
                      <span key={h.person_key}>
                        {i > 0 && ', '}
                        <PersonLink person={h} short className="text-ink" />
                      </span>
                    ))}
                  </p>
                ) : null,
              )}
            </div>
          )}
          <div id={id} role="group" aria-label={t('card.group', { name: nameOf(p) })} className="columns-2 gap-x-7 [column-rule:1px_solid_var(--line)] lg:columns-4">
            <KindList
              groups={groups}
              theme={theme}
              q={q}
              renderName={(i, label) => {
                const key = `${p.portfolio_key}:${i.item_no}`
                return (
                  <div
                    key={key}
                    role="treeitem"
                    aria-level={4}
                    aria-selected={false}
                    data-key={key}
                    data-parent={p.portfolio_key}
                    aria-label={t('orgchart.institutionLabel', { name: i.text, kind: kindName(i.kind).toLocaleLowerCase() })}
                    tabIndex={rove.active === key ? 0 : -1}
                    onFocus={() => rove.onFocus(key)}
                    onKeyDown={(e) => (e.key === 'Enter' || e.key === ' ' ? (e.preventDefault(), i.entity_key && onEntity(i.entity_key)) : onKey(e))}
                    onClick={() => i.entity_key && onEntity(i.entity_key)}
                    className={cn('break-inside-avoid rounded px-1 py-0.5 text-[13px] leading-snug text-ink outline-offset-0', i.entity_key && 'cursor-pointer hover:bg-bg3 hover:text-brand-ink')}
                  >
                    {label}
                  </div>
                )
              }}
            />
            {more > 0 && (
              <Button variant="inline" type="button" onClick={onMinistry} className="mt-2 break-inside-avoid rounded text-[13px] font-medium text-brand-ink underline-offset-2 hover:underline">
                {t('orgchart.more', { n: fmtInt(more) })}
              </Button>
            )}
          </div>
        </div>
      </Reveal>
    </div>
  )
}
