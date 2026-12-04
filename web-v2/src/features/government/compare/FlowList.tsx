// The phone's version of the flow: no ribbons, a ranked list of "from → to" rows with a proportional bar.
import { ArrowRight } from 'lucide-react'
import { useState } from 'react'
import { Button } from '@/components/ui/button'
import { cn } from '@/lib/utils'
import type { Pair } from '../FlowDiagram'

const SHOWN = 10

export function FlowList({ pairs, selected, onSelect }: { pairs: Pair[]; selected: string | null; onSelect: (id: string) => void }) {
  const [all, setAll] = useState(false)
  const ranked = [...pairs].sort((a, b) => b.items.length - a.items.length || a.id.localeCompare(b.id))
  const top = ranked[0]?.items.length ?? 1
  // the picked row is always visible, even past the first ten
  const shown = all ? ranked : ranked.filter((p, i) => i < SHOWN || p.id === selected)
  return (
    <div>
      <ol className="flex flex-col gap-1">
        {shown.map((p) => {
          const n = p.items.length
          const on = selected === p.id
          return (
            <li key={p.id}>
              <button
                type="button"
                aria-pressed={on}
                aria-label={`${n} ${n === 1 ? 'institution' : 'institutions'} moved from ${p.from.title} to ${p.to.title}. Show the list.`}
                onClick={() => onSelect(p.id)}
                className={cn('pressable flex min-h-14 w-full flex-col justify-center gap-1 rounded-lg px-3 py-2 text-left hover:bg-bg3', on && 'bg-brand-soft hover:bg-brand-soft')}
              >
                <span className="line-clamp-2 text-xs text-ink2">{p.from.title}</span>
                <span className="flex items-start gap-2">
                  <ArrowRight className="mt-0.5 size-3.5 shrink-0 text-ink3" aria-hidden />
                  <span className="min-w-0 flex-1 text-sm leading-snug font-medium text-ink">{p.to.title}</span>
                  <span className="t-num shrink-0 text-sm font-semibold text-ink">{n}</span>
                </span>
                <span className="block h-1.5 overflow-hidden rounded-full bg-bg3" aria-hidden>
                  <span className={cn('block h-full rounded-full', on ? 'bg-brand' : 'bg-ink/30')} style={{ width: `${Math.max(3, (n / top) * 100)}%` }} />
                </span>
              </button>
            </li>
          )
        })}
      </ol>
      {ranked.length > SHOWN && (all || shown.length < ranked.length) && (
        <Button type="button" variant="outline" size="sm" className="mt-2" onClick={() => setAll(!all)}>
          {all ? 'Show fewer' : `Show ${ranked.length - shown.length} more`}
        </Button>
      )}
    </div>
  )
}
