// One proportional bar for "how much changed": stayed, moved, added, removed. Colour is never the only signal: every
// segment has a legend item with an icon, a word and the number.
import { Minus, Plus, ArrowRight, Equal } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { i18n } from '@/i18n'
import { fmtInt } from '@/lib/format'
import { useMeasure } from '@/components/charts/chartKit'
import { Button } from '@/components/ui/button'
import type { Theme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { cn } from '@/lib/utils'

// i18n-used: govdetail:change.word.
// i18n-used: govdetail:change.sentence.
export type ChangeKey = 'stayed' | 'moved' | 'added' | 'removed'
export type ChangeCounts = Record<ChangeKey, number>

const ICON = { stayed: Equal, moved: ArrowRight, added: Plus, removed: Minus }

/** a segment narrower than this has no label inside it */
const LABEL_MIN = 28
/** a segment is never thinner than this, so two removed institutions out of 462 can still be seen */
const SEG_MIN = 6

/** The sentence that names the bar for assistive tech. */
export function barSentence(c: ChangeCounts, showStayed: boolean) {
  const keys: ChangeKey[] = showStayed ? ['stayed', 'moved', 'added', 'removed'] : ['moved', 'added', 'removed']
  return `${keys.map((k) => i18n.t(`govdetail:change.sentence.${k}`, { n: fmtInt(c[k]) })).join(', ')}.`
}

export function ChangeBar({
  counts,
  showStayed,
  theme,
  onReveal,
}: {
  counts: ChangeCounts
  /** false when the size of the later list is not known */
  showStayed: boolean
  theme: Theme
  /** a legend item for moved, added or removed scrolls to its section and opens it */
  onReveal: (k: Exclude<ChangeKey, 'stayed'>) => void
}) {
  const { t } = useTranslation('govdetail')
  const [ref, width] = useMeasure<HTMLDivElement>(600)
  const [hot, setHot] = useState<ChangeKey | null>(null)
  const keys = (['stayed', 'moved', 'added', 'removed'] as ChangeKey[]).filter((k) => (k === 'stayed' ? showStayed : true))
  const shown = keys.filter((k) => counts[k] > 0)
  const total = shown.reduce((n, k) => n + counts[k], 0) || 1
  const gaps = Math.max(0, shown.length - 1) * 2
  const px = (k: ChangeKey) => Math.max(SEG_MIN, ((width - gaps) * counts[k]) / total)
  const fill = (k: ChangeKey): React.CSSProperties => (k === 'moved' ? { background: categorical(theme)[3], color: theme === 'dark' ? '#0b1018' : '#fff' } : {})
  const tone: Record<ChangeKey, string> = { stayed: 'bg-bg4 text-ink', moved: '', added: 'bg-ok text-white', removed: 'bg-bad text-white' }

  return (
    <div>
      <div ref={ref} role="img" aria-label={barSentence(counts, showStayed)} className="flex h-10 gap-0.5 overflow-hidden rounded-lg">
        {shown.map((k) => {
          const w = px(k)
          const num = fmtInt(counts[k])
          const label = w >= 96 ? (k === 'added' || k === 'removed' ? `${k === 'added' ? '+' : '−'}${num} ${t(`change.word.${k}`)}` : `${num} ${t(`change.word.${k}`)}`) : w >= LABEL_MIN ? `${k === 'added' ? '+' : k === 'removed' ? '−' : ''}${num}` : ''
          return (
            <div
              key={k}
              onPointerEnter={() => setHot(k)}
              onPointerLeave={() => setHot(null)}
              className={cn('t-num flex min-w-0 items-center justify-center overflow-hidden text-sm font-semibold whitespace-nowrap transition-opacity duration-150', tone[k], hot && hot !== k && 'opacity-80')}
              style={{ flex: `${counts[k]} 1 0`, minWidth: SEG_MIN, ...fill(k) }}
              aria-hidden
            >
              {label}
            </div>
          )
        })}
      </div>
      <ul className="mt-2 flex flex-wrap gap-x-2 gap-y-1">
        {keys.map((k) => {
          const Icon = ICON[k]
          const body = (
            <>
              <Icon className="size-3.5" aria-hidden style={k === 'moved' ? { color: categorical(theme)[3] } : undefined} />
              <span>{t(`change.title.${k}`)}</span>
              <span className="t-num font-semibold">{fmtInt(counts[k])}</span>
            </>
          )
          const lit = hot === k
          return (
            <li key={k}>
              {k === 'stayed' || counts[k] === 0 ? (
                <span className={cn('inline-flex h-8 items-center gap-1.5 px-2 text-[13px]', lit ? 'text-ink' : 'text-ink2')}>{body}</span>
              ) : (
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={() => onReveal(k)}
                  onPointerEnter={() => setHot(k)}
                  onPointerLeave={() => setHot(null)}
                  aria-label={t('change.reveal', { title: t(`change.title.${k}`), n: fmtInt(counts[k]) })}
                  className={cn('h-8 gap-1.5 px-2 font-normal', lit ? 'text-ink' : 'text-ink2')}
                >
                  {body}
                </Button>
              )}
            </li>
          )
        })}
      </ul>
    </div>
  )
}
