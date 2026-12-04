// Ministry cards: one per ministry, with its institutions. Moved from Structure.tsx; wave 1 (agent C) rebuilds them on a subgrid.
import { ChevronDown } from 'lucide-react'
import { useId, useState } from 'react'
import { KINDS, shortOf, type StructurePortfolio } from '@/api/civic'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { useTheme } from '@/lib/hooks'
import { fmtInt } from '@/lib/format'
import { cn } from '@/lib/utils'
import { Evidence, KIND_PLAIN, KindDot, kindFill, Mark } from '../shared'
import type { LayoutProps } from './types'

const COLLAPSED = 8
const short = (p: { title: string; short_title?: string }) => shortOf(p)

function KindBar({ items, theme }: { items: StructurePortfolio['institutions']; theme: 'dark' | 'light' }) {
  const counts = KINDS.map((k) => [k, items.filter((i) => i.kind === k).length] as const).filter(([, n]) => n > 0)
  const label = counts.map(([k, n]) => `${n} ${KIND_PLAIN[k].toLowerCase()}`).join(', ')
  return (
    <div className="flex h-1.5 gap-[2px] overflow-hidden rounded-full" role="img" aria-label={label || 'No institutions'} title={label}>
      {counts.map(([k, n]) => (
        <span key={k} style={{ flex: `${n} 1 0%`, ...kindFill(k, theme) }} className="min-w-[3px]" />
      ))}
    </div>
  )
}

function MinistryCard({ p, q, onOpen, onMinistry, theme }: { p: StructurePortfolio; q: string; onOpen: (key: string) => void; onMinistry: (key: string) => void; theme: 'dark' | 'light' }) {
  const [all, setAll] = useState(false)
  const needle = q.trim().toLowerCase()
  const titleHit = !!needle && short(p).toLowerCase().includes(needle)
  const rows = needle && !titleHit ? p.institutions.filter((i) => i.text.toLowerCase().includes(needle)) : p.institutions
  const visible = needle || all ? rows : rows.slice(0, COLLAPSED)
  const listId = useId()
  return (
    <Card role="group" aria-labelledby={`${listId}-h`} className="min-w-0 gap-0 rounded-xl p-4 shadow-none sm:p-5">
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <span className="t-label">{String(p.seq).padStart(2, '0')}</span>
          <h3 id={`${listId}-h`} className="mt-1 text-[16px] leading-snug font-semibold tracking-[-0.015em] text-ink">
            <Mark text={short(p)} q={q} />
          </h3>
        </div>
        <Evidence docId={p.doc_id} page={p.page} className="mt-0.5" />
      </div>
      <p className="t-num mt-2 text-[12.5px] text-ink2">
        <span className="font-semibold text-ink">{fmtInt(p.institutions.length)}</span> {p.institutions.length === 1 ? 'institution' : 'institutions'}
      </p>
      <div className="mt-2.5">
        <KindBar items={p.institutions} theme={theme} />
      </div>
      <ul id={listId} className={cn('mt-3 -mx-1.5 flex flex-col', all && rows.length > 16 && 'scroll-thin max-h-[26rem] overflow-y-auto')} tabIndex={all && rows.length > 16 ? 0 : undefined}>
        {visible.map((i) => (
          <li key={i.item_no} className="group flex items-center gap-2 rounded-md px-1.5 py-1 hover:bg-bg3">
            <KindDot kind={i.kind} theme={theme} />
            {i.entity_key ? (
              <button type="button" onClick={() => onOpen(i.entity_key!)} className="min-w-0 flex-1 rounded text-left text-[13px] leading-snug text-ink hover:text-brand-ink" aria-label={`${i.text}: history`}>
                <Mark text={i.text} q={q} />
              </button>
            ) : (
              <span className="min-w-0 flex-1 text-[13px] leading-snug text-ink">{i.text}</span>
            )}
            <Evidence docId={i.doc_id ?? p.doc_id} page={i.page} />
          </li>
        ))}
        {!rows.length && <li className="px-1.5 py-1 text-[12.5px] text-ink3">No institutions listed.</li>}
      </ul>
      {!needle && rows.length > COLLAPSED && (
        <Button type="button" variant="ghost" size="sm" onClick={() => setAll(!all)} aria-expanded={all} aria-controls={listId} className="mt-1.5 h-auto gap-1 self-start px-1.5 py-1 text-xs font-medium text-brand-ink">
          {all ? 'Show fewer' : `Show all ${rows.length}`}
          <ChevronDown className={cn('size-3.5 transition-transform', all && 'rotate-180')} />
        </Button>
      )}
      {p.functions.length > 0 && (
        <details className="group/f mt-3 border-t border-line pt-3">
          <summary className="pressable flex cursor-pointer list-none items-center gap-1.5 rounded-md text-[12.5px] font-medium text-ink2 hover:text-ink [&::-webkit-details-marker]:hidden">
            <ChevronDown className="size-3.5 -rotate-90 transition-transform group-open/f:rotate-0" />
            Subjects and functions ({p.functions.length})
          </summary>
          <ol className="mt-2 flex list-decimal flex-col gap-1.5 pl-5 text-[12.5px] leading-relaxed text-ink2 marker:text-ink3">
            {p.functions.map((f) => (
              <li key={f.item_no}>{f.text}</li>
            ))}
          </ol>
        </details>
      )}
      <Button type="button" variant="ghost" size="sm" onClick={() => onMinistry(p.portfolio_key)} className="mt-3 h-auto justify-start self-start px-1.5 py-1 text-xs font-medium text-brand-ink">
        Open the full list
      </Button>
    </Card>
  )
}

export function Cards({ portfolios, q, onEntity, onMinistry }: LayoutProps) {
  const [theme] = useTheme()
  return (
    <div className="grid grid-cols-1 items-start gap-4 sm:grid-cols-2 xl:grid-cols-3">
      {portfolios.map((p) => (
        <MinistryCard key={`${p.doc_id}-${p.seq}`} p={p} q={q} onOpen={onEntity} onMinistry={onMinistry} theme={theme} />
      ))}
    </div>
  )
}

