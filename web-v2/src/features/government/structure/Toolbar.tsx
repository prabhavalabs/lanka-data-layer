// The toolbar above all three layouts: search, the layout toggle, and the "Show only" kind filter.
import { LayoutDashboard, LayoutGrid, Network, Search, X } from 'lucide-react'
import { useEffect, useId, useRef, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import type { EntityKind } from '@/api/civic'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { PanArea } from '@/components/ui/pan-area'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { useMediaQuery, type Theme } from '@/lib/hooks'
import { fmtInt } from '@/lib/format'
import { cn } from '@/lib/utils'
import { KindDot } from '../shared'
import type { Layout } from '../state'
import { kindName } from './kinds'

export type ToolbarProps = {
  q: string
  onQ(q: string): void
  kinds: EntityKind[]
  onKinds(kinds: EntityKind[]): void
  /** each kind that exists on the day, with how many institutions it has */
  counts: readonly (readonly [EntityKind, number])[]
  layout: Layout
  onLayout(layout: Layout): void
  theme: Theme
}

function Chips({ children, wide }: { children: ReactNode; wide: boolean }) {
  const { t } = useTranslation('govdetail')
  return wide ? <div className="min-w-0 flex-1">{children}</div> : <PanArea label={t('toolbar.showOnly')} className="-mx-5 overflow-hidden" viewportClassName="px-5" fadeSize={20}>{children}</PanArea>
}

export function Toolbar({ q, onQ, kinds, onKinds, counts, layout, onLayout, theme }: ToolbarProps) {
  const { t } = useTranslation('govdetail')
  const searchId = useId()
  const input = useRef<HTMLInputElement | null>(null)
  const wide = useMediaQuery('(min-width: 640px)')

  // "/" jumps to the search box, unless the reader is already typing somewhere
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== '/' || e.metaKey || e.ctrlKey || e.altKey) return
      const t = e.target as HTMLElement | null
      if (t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName))) return
      e.preventDefault()
      input.current?.focus()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [])

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-3">
        <div className="relative w-full sm:max-w-[440px] sm:flex-1">
          <Label htmlFor={searchId} className="sr-only">
            {t('toolbar.find')}
          </Label>
          <Search className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-ink3" aria-hidden />
          <Input
            ref={input}
            id={searchId}
            type="search"
            value={q}
            onChange={(e) => onQ(e.target.value)}
            onKeyDown={(e) => e.key === 'Escape' && q && onQ('')}
            placeholder={t('toolbar.placeholder')}
            autoComplete="off"
            className="h-11 truncate rounded-xl border-line2 bg-bg2 pr-10 pl-9 text-base text-ink sm:h-10 sm:text-sm dark:bg-bg2 [&::-webkit-search-cancel-button]:hidden"
          />
          {q && (
            <Button type="button" variant="ghost" size="icon-sm" onClick={() => onQ('')} aria-label={t('toolbar.clearSearch')} className="absolute top-1/2 right-1.5 size-8 -translate-y-1/2 text-ink3">
              <X className="size-4" />
            </Button>
          )}
        </div>
        <ToggleGroup
          type="single"
          value={layout}
          onValueChange={(v) => v && onLayout(v as Layout)}
          aria-label={t('toolbar.layout')}
          className="h-9 max-sm:grid max-sm:h-11 max-sm:w-full max-sm:grid-cols-3"
        >
          <ToggleGroupItem value="cards" className="px-3 text-[13px]" aria-label={t('toolbar.cards')}>
            <LayoutGrid /> {t('toolbar.cards')}
          </ToggleGroupItem>
          <ToggleGroupItem value="tree" className="px-3 text-[13px]" aria-label={t('toolbar.tree')}>
            <Network /> {t('toolbar.tree')}
          </ToggleGroupItem>
          <ToggleGroupItem value="sizes" className="px-3 text-[13px]" aria-label={t('toolbar.sizes')}>
            <LayoutDashboard /> {t('toolbar.sizes')}
          </ToggleGroupItem>
        </ToggleGroup>
      </div>

      {counts.length > 0 && (
        <div className={cn('flex items-center gap-x-3', wide && 'flex-wrap gap-y-2')}>
          {wide && <span className="t-label shrink-0">{t('toolbar.showOnly')}</span>}
          <Chips wide={wide}>
            <ToggleGroup
              type="multiple"
              value={kinds}
              onValueChange={(v) => onKinds(v as EntityKind[])}
              aria-label={t('toolbar.showOnly')}
              className={cn('h-auto gap-1.5 border-0 bg-transparent p-0', wide ? 'flex-wrap' : 'w-max flex-nowrap')}
            >
              {counts.map(([k, n]) => (
                <Tooltip key={k}>
                  <TooltipTrigger asChild>
                    <ToggleGroupItem
                      value={k}
                      className="h-8 flex-none rounded-full border border-line px-3 text-xs data-[state=on]:border-line2 data-[state=on]:bg-bg4 max-sm:h-10 max-sm:px-3.5 [@media(hover:hover)_and_(pointer:fine)]:hover:bg-bg3"
                    >
                      <span aria-hidden className="flex">
                        <KindDot kind={k} theme={theme} />
                      </span>
                      {kindName(k)}
                      <span className="t-num text-ink3">{fmtInt(n)}</span>
                    </ToggleGroupItem>
                  </TooltipTrigger>
                  <TooltipContent className="max-w-64">{t(`kindNote.${k}`)}</TooltipContent>
                </Tooltip>
              ))}
            </ToggleGroup>
          </Chips>
          {kinds.length > 0 && (
            <Button type="button" variant="ghost" size="sm" onClick={() => onKinds([])} className="shrink-0 max-sm:h-10">
              {t('toolbar.clear')}
            </Button>
          )}
        </div>
      )}
    </div>
  )
}
