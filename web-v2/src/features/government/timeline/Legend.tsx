import { Label } from '@/components/ui/label'
// "What the marks mean": every item explains itself on click, tap, Enter or Space, and can dim the rest ("Show only these").
import { ChevronDown, X } from 'lucide-react'
import { useId, useMemo, useRef } from 'react'
import { useTranslation } from 'react-i18next'
import type { Instrument } from '@/api/civic'
import { Button } from '@/components/ui/button'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Switch } from '@/components/ui/switch'
import { cn } from '@/lib/utils'
import { markState, MARK_LABEL, MARK_NOTE, type MarkState } from '../shared'

const ORDER: MarkState[] = ['baseline', 'supplement', 'applied', 'pending', 'unread']

export function Swatch({ state, className }: { state: MarkState; className?: string }) {
  const look: Record<MarkState, string> = {
    baseline: 'h-3.5 w-1.5 bg-ink',
    supplement: 'h-2.5 w-[5px] bg-ink2',
    applied: 'h-2.5 w-1 bg-ink2',
    pending: 'h-2.5 w-1 border-[1.25px] border-dashed border-ink2',
    unread: 'h-3.5 w-1.5 border-[1.25px] border-dashed border-ink',
  }
  return <span aria-hidden className={cn('inline-block shrink-0 rounded-[1.5px]', look[state], className)} />
}

export type LegendProps = {
  instruments: Instrument[]
  only: MarkState | null
  onOnly(state: MarkState | null): void
  /** hover preview on a fine pointer */
  onPreview(state: MarkState | null): void
  onGo(iso: string): void
  /** the phone: one collapsible instead of a row of buttons */
  compact: boolean
}

export function Legend({ instruments, only, onOnly, onPreview, onGo, compact }: LegendProps) {
  const { t } = useTranslation('government')
  const { counts, latest } = useMemo(() => {
    const counts: Record<MarkState, number> = { baseline: 0, supplement: 0, applied: 0, pending: 0, unread: 0 }
    const latest: Partial<Record<MarkState, string>> = {}
    for (const i of instruments) {
      const s = markState(i)
      counts[s]++
      if (!latest[s] || i.effective_from > latest[s]) latest[s] = i.effective_from
    }
    return { counts, latest }
  }, [instruments])
  const states = ORDER.filter((s) => s !== 'unread' || counts.unread > 0)
  const hover = useRef<ReturnType<typeof setTimeout> | null>(null)
  const id = useId()

  const detail = (s: MarkState) => (
    <div className="flex flex-col gap-2.5">
      <p className="flex items-center gap-2 text-sm font-semibold text-ink">
        <Swatch state={s} />
        {MARK_LABEL[s]}
        <span className="t-num ml-auto font-normal text-ink2">{counts[s]}</span>
      </p>
      <p className="text-xs leading-relaxed text-ink2">{MARK_NOTE[s]}</p>
      <Label className="flex cursor-pointer items-center justify-between gap-3 text-sm text-ink" htmlFor={`${id}-${s}`}>
        {t('timeline.legend.only')}
        <Switch id={`${id}-${s}`} checked={only === s} onCheckedChange={(on) => onOnly(on ? s : null)} aria-label={t('timeline.legend.onlyAria', { mark: MARK_LABEL[s].toLowerCase() })} />
      </Label>
      {latest[s] && (
        <Button type="button" variant="link" size="sm" className="h-auto justify-start p-0 text-[13px]" onClick={() => onGo(latest[s]!)}>
          {t('timeline.legend.latest')}
        </Button>
      )}
    </div>
  )

  const chip = only && (
    <span className="inline-flex h-8 items-center gap-1.5 rounded-full bg-brand-soft pr-1 pl-3 text-xs font-medium text-brand-ink">
      {t('timeline.legend.showing', { mark: MARK_LABEL[only] })}
      <Button variant="inline" type="button" aria-label={t('timeline.legend.showAll')} onClick={() => onOnly(null)} className="pressable flex size-6 items-center justify-center rounded-full outline-none hover:bg-brand/15">
        <X className="size-3.5" aria-hidden />
      </Button>
    </span>
  )

  if (compact) {
    return (
      <Collapsible className="mt-3">
        <CollapsibleTrigger className="group flex h-11 w-full items-center justify-between gap-2 rounded-lg border border-line bg-bg2 px-3 text-sm font-medium text-ink outline-none">
          {t('timeline.legend.title')}
          <ChevronDown className="size-4 text-ink2 transition-transform group-data-[state=open]:rotate-180" aria-hidden />
        </CollapsibleTrigger>
        <CollapsibleContent>
          <ul className="mt-2 flex flex-col divide-y divide-line rounded-lg border border-line bg-bg2">
            {states.map((s) => (
              <li key={s} className={cn('p-3', counts[s] === 0 && 'opacity-60')}>
                {counts[s] === 0 ? <p className="text-sm text-ink2">{t('timeline.legend.none', { mark: MARK_LABEL[s] })}</p> : detail(s)}
              </li>
            ))}
          </ul>
        </CollapsibleContent>
        {chip && <div className="mt-2">{chip}</div>}
      </Collapsible>
    )
  }

  return (
    <div className="mt-3 flex flex-wrap items-center gap-x-1.5 gap-y-1.5" role="group" aria-label={t('timeline.legend.title')}>
      <span className="t-label mr-1.5">{t('timeline.legend.title')}</span>
      {states.map((s) => {
        const none = counts[s] === 0
        const item = (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={none}
            title={none ? t('timeline.legend.noneTitle') : undefined}
            className={cn('gap-2 px-2.5', only === s && 'bg-brand-soft text-brand-ink hover:bg-brand-soft')}
            onPointerEnter={(e) => {
              if (e.pointerType !== 'mouse' || none) return
              hover.current = setTimeout(() => onPreview(s), 150)
            }}
            onPointerLeave={() => {
              if (hover.current) clearTimeout(hover.current)
              onPreview(null)
            }}
          >
            <Swatch state={s} />
            {MARK_LABEL[s]}
            <span className="t-num text-ink3">{counts[s]}</span>
          </Button>
        )
        return none ? (
          <span key={s}>{item}</span>
        ) : (
          <Popover key={s}>
            <PopoverTrigger asChild>{item}</PopoverTrigger>
            <PopoverContent>{detail(s)}</PopoverContent>
          </Popover>
        )
      })}
      {chip}
    </div>
  )
}
