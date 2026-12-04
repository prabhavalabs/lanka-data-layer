// Small pieces the desktop chart and the phone list share: the kind bar, the grouped name list, the "New" badge.
import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { KINDS, type StructureInstitution } from '@/api/civic'
import { Badge } from '@/components/ui/badge'
import type { Theme } from '@/lib/hooks'
import { cn } from '@/lib/utils'
import { KindDot, kindFill, Mark } from '../../shared'
import { kindName } from '../kinds'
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
  const { t } = useTranslation('govdetail')
  return (
    <Badge variant="brand" className="pointer-events-none h-4 rounded px-1 text-[10px] font-semibold text-brand-ink animate-in fade-in-0">
      {t('orgchart.fresh')}
    </Badge>
  )
}

/** A kind heading followed by its names. Headings are plain text; each name is made by `renderName`. */
export function KindList({
  groups,
  theme,
  q,
  renderName,
  listClassName,
}: {
  groups: KindGroup[]
  theme: Theme
  q: string
  renderName: (i: StructureInstitution, label: ReactNode) => ReactNode
  /** classes for the names under a heading (the row's own padding is added to this indent, so name and heading share a left edge) */
  listClassName?: string
}) {
  return (
    <>
      {groups.map((g) => (
        <KindSection key={g.kind} group={g} theme={theme} q={q} renderName={renderName} listClassName={listClassName} />
      ))}
    </>
  )
}

function KindSection({ group, theme, q, renderName, listClassName }: { group: KindGroup; theme: Theme; q: string; renderName: (i: StructureInstitution, label: ReactNode) => ReactNode; listClassName?: string }) {
  useTranslation('govdetail') // re-render on a language switch: kindName reads the active language
  return (
    <>
      <div aria-hidden className="t-label relative mt-3 break-after-avoid pl-3.5 first:mt-0">
        <span className="absolute top-[0.35em] left-0 flex">
          <KindDot kind={group.kind} theme={theme} />
        </span>
        <span className="t-num">
          {kindName(group.kind)} {group.total}
        </span>
      </div>
      <div className={cn('pl-2.5', listClassName)}>{group.items.map((i) => renderName(i, <Mark text={i.text} q={q} />))}</div>
    </>
  )
}
