// Small pieces the desktop chart and the phone list share: the kind bar, the grouped name list, the "New" badge.
import type { ReactNode } from 'react'
import { KINDS, type StructureInstitution } from '@/api/civic'
import { Badge } from '@/components/ui/badge'
import type { Theme } from '@/lib/hooks'
import { cn } from '@/lib/utils'
import { KIND_PLAIN, KindDot, kindFill, Mark } from '../../shared'
import type { KindGroup } from './model'

/** A 4px stacked bar of an institution list by kind. Decorative: the count beside it says the number. */
export function KindBar({ items, theme, className }: { items: StructureInstitution[]; theme: Theme; className?: string }) {
  const counts = KINDS.map((k) => [k, items.filter((i) => i.kind === k).length] as const).filter(([, n]) => n > 0)
  return (
    <span aria-hidden className={cn('flex h-1 min-w-0 flex-1 gap-px overflow-hidden rounded-full', className)}>
      {counts.map(([k, n]) => (
        <span key={k} style={{ flex: `${n} 1 0%`, ...kindFill(k, theme) }} className="min-w-[2px]" />
      ))}
    </span>
  )
}

export function NewBadge() {
  return (
    <Badge variant="brand" className="pointer-events-none h-4 rounded px-1 text-[10px] font-semibold text-brand-ink animate-in fade-in-0">
      New
    </Badge>
  )
}

/** A kind heading followed by its names. Headings are plain text; each name is made by `renderName`. */
export function KindList({
  groups,
  theme,
  q,
  renderName,
}: {
  groups: KindGroup[]
  theme: Theme
  q: string
  renderName: (i: StructureInstitution, label: ReactNode) => ReactNode
}) {
  return (
    <>
      {groups.map((g) => (
        <KindSection key={g.kind} group={g} theme={theme} q={q} renderName={renderName} />
      ))}
    </>
  )
}

function KindSection({ group, theme, q, renderName }: { group: KindGroup; theme: Theme; q: string; renderName: (i: StructureInstitution, label: ReactNode) => ReactNode }) {
  return (
    <>
      <div aria-hidden className="t-label mt-3 flex break-after-avoid items-center gap-1.5 first:mt-0">
        <KindDot kind={group.kind} theme={theme} />
        <span className="t-num">
          {KIND_PLAIN[group.kind]} {group.total}
        </span>
      </div>
      {group.items.map((i) => renderName(i, <Mark text={i.text} q={q} />))}
    </>
  )
}
