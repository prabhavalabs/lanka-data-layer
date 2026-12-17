import { Skeleton } from '@/components/ui/skeleton'
import { CircleAlert, CircleCheck, CircleHelp, CirclePause, CircleX, type LucideIcon } from 'lucide-react'
import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import type { ComponentState } from '@/api/status'
import { cn } from '@/lib/utils'

/** State is always an icon and a word; the colour is the icon's and the word's, never the only cue. */
export const STATE_STYLE: Record<ComponentState, { Icon: LucideIcon; icon: string; word: string }> = {
  ok: { Icon: CircleCheck, icon: 'text-ok', word: 'text-ok' },
  degraded: { Icon: CircleAlert, icon: 'text-warn', word: 'text-warn' },
  failing: { Icon: CircleX, icon: 'text-bad', word: 'text-bad' },
  unknown: { Icon: CircleHelp, icon: 'text-ink3', word: 'text-ink2' },
  paused: { Icon: CirclePause, icon: 'text-ink3', word: 'text-ink2' },
}

export function StateIcon({ state, className }: { state: ComponentState; className?: string }) {
  const s = STATE_STYLE[state]
  return <s.Icon className={cn('size-5 shrink-0 self-start', s.icon, className)} aria-hidden />
}

export function StateWord({ state, className }: { state: ComponentState; className?: string }) {
  const { t } = useTranslation('status')
  return <span className={cn('text-sm font-medium', STATE_STYLE[state].word, className)}>{t(`state.${state}`)}</span>
}

/** One full-width block with its question as an h2. Blocks never sit side by side, so there is nothing to level. */
export function Block({ id, title, children, className, note }: { id?: string; title: string; children: ReactNode; className?: string; note?: ReactNode }) {
  const hid = id ? `${id}-h` : undefined
  return (
    <section id={id} aria-labelledby={hid} className={cn('mt-12 scroll-mt-28 sm:mt-14', className)}>
      <h2 id={hid} className="t-h3 mb-4">
        {title}
      </h2>
      {note}
      <div className="surface overflow-hidden">{children}</div>
    </section>
  )
}

/** A tiny skeleton row, as tall as a finished component row, so nothing jumps when the answer arrives. */
export const RowSkeleton = () => (
  <li className="grid grid-cols-[1.5rem_minmax(0,1fr)] items-center gap-x-3 border-t border-line px-4 py-3.5 first:border-t-0 sm:px-5">
    <Skeleton as="span" className="size-5 rounded-full" />
    <Skeleton as="span" className="h-5 w-2/3" />
  </li>
)
