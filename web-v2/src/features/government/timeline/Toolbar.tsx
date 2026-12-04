// The row under the strip: previous and next gazette, the date, Today; and the zoom controls.
import { ChevronDown, ChevronLeft, ChevronRight, Minus, Plus, ZoomIn } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuLabel, DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuSeparator, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { cn } from '@/lib/utils'
import { fmtDay, type MergedTerm } from '../shared'
import type { View, Zoom } from '../state'
import { ZOOM_LABEL, ZOOMS } from './scale'

export type ToolbarProps = {
  mode: View
  /** the date shown in date mode */
  shown: string
  from?: string
  to?: string
  today: string
  /** the zoom level in the URL */
  zoom: Zoom
  /** true while a compare span is being shown zoomed in to fit */
  fitted: boolean
  terms: MergedTerm[]
  /** the phone folds [-] and [+] into the menu */
  compact: boolean
  onStep(dir: 1 | -1): void
  onToday(): void
  onZoomBy(dir: 1 | -1): void
  onZoomTo(zoom: Zoom): void
  onTerm(term: MergedTerm): void
}

export function Toolbar({ mode, shown, from, to, today, zoom, fitted, terms, compact, onStep, onToday, onZoomBy, onZoomTo, onTerm }: ToolbarProps) {
  const { t } = useTranslation('government')
  const termYears = (x: MergedTerm) => t('timeline.years', { from: x.from.slice(0, 4), to: x.to ? x.to.slice(0, 4) : t('date.today') })
  const zoomName = `${t('timeline.zoomLabel', { level: ZOOM_LABEL[zoom] })}`
  const at = ZOOMS.indexOf(zoom)
  const touch = 'max-sm:h-11 max-sm:min-w-11'
  return (
    <div className={cn('mt-3 flex items-center justify-between gap-x-4 gap-y-2', compact ? 'flex-nowrap' : 'flex-wrap')}>
      {mode === 'date' ? (
        <div className={cn('flex items-center gap-x-3 gap-y-2', compact ? 'flex-nowrap' : 'flex-wrap')}>
          <div className="inline-flex items-center overflow-hidden rounded-lg border border-line2 bg-bg2 text-sm">
            <Button type="button" variant="ghost" size="icon" onClick={() => onStep(-1)} aria-label={t('page.bar.prev')} className={cn('rounded-none', 'max-sm:size-11')}>
              <ChevronLeft className="size-4" />
            </Button>
            <span className="t-num min-w-28 border-x border-line2 px-3 py-2 text-center font-semibold text-brand-ink" aria-live="polite">
              {fmtDay(shown)}
            </span>
            <Button type="button" variant="ghost" size="icon" onClick={() => onStep(1)} aria-label={t('page.bar.next')} className={cn('rounded-none', 'max-sm:size-11')}>
              <ChevronRight className="size-4" />
            </Button>
          </div>
          <Button type="button" variant="ghost" size="sm" className={touch} onClick={onToday} disabled={shown === today}>
            {t('timeline.today')}
          </Button>
        </div>
      ) : mode === 'compare' && from && to ? (
        <p className="t-num text-sm text-ink2" aria-live="polite">
          <span className="font-semibold text-brand-ink">A</span> {fmtDay(from)} <span aria-hidden>→</span>
          <span className="sr-only">{t('timeline.srTo')}</span> <span className="font-semibold text-brand-ink">B</span> {fmtDay(to)}
        </p>
      ) : (
        <span />
      )}
      <div className="flex items-center gap-1.5">
        {!compact && (
          <Button type="button" variant="outline" size="icon-sm" aria-label={t('timeline.zoomOut')} disabled={at <= 0 && !fitted} onClick={() => onZoomBy(-1)}>
            <Minus className="size-4" />
          </Button>
        )}
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            {compact ? (
              <Button type="button" variant="outline" size="icon" className="size-11 shrink-0" aria-label={fitted ? t('timeline.zoomFitted', { level: ZOOM_LABEL[zoom] }) : zoomName}>
                <ZoomIn className="size-4" aria-hidden />
              </Button>
            ) : (
              <Button type="button" variant="outline" size="sm" className={cn('gap-1.5', touch)} aria-label={fitted ? t('timeline.zoomFitted', { level: ZOOM_LABEL[zoom] }) : zoomName}>
                {fitted ? t('timeline.fitted') : ZOOM_LABEL[zoom]}
                <ChevronDown className="size-3.5 text-ink3" aria-hidden />
              </Button>
            )}
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="max-h-[min(70vh,420px)] overflow-y-auto">
            <DropdownMenuRadioGroup value={zoom} onValueChange={(v) => onZoomTo(v as Zoom)}>
              {ZOOMS.map((z) => (
                <DropdownMenuRadioItem key={z} value={z}>
                  {ZOOM_LABEL[z]}
                </DropdownMenuRadioItem>
              ))}
            </DropdownMenuRadioGroup>
            {terms.length > 0 && (
              <>
                <DropdownMenuSeparator />
                <DropdownMenuLabel>{t('timeline.goToTerm')}</DropdownMenuLabel>
                {[...terms].reverse().map((x) => (
                  <DropdownMenuItem key={`${x.person_key}-${x.from}`} onSelect={() => onTerm(x)}>
                    {x.short_name}, {termYears(x)}
                  </DropdownMenuItem>
                ))}
              </>
            )}
          </DropdownMenuContent>
        </DropdownMenu>
        {!compact && (
          <Button type="button" variant="outline" size="icon-sm" aria-label={t('timeline.zoomIn')} disabled={at >= ZOOMS.length - 1 && !fitted} onClick={() => onZoomBy(1)}>
            <Plus className="size-4" />
          </Button>
        )}
      </div>
    </div>
  )
}
