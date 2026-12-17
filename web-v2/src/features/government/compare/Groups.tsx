// The lists under the summary: one full-width accordion row per ministry pair (or per ministry, for added and removed),
// institutions flowing in balanced columns inside. Rows are never side by side, so nothing can end at a different height.
import { FileText } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { EntityKind } from '@/api/civic'
import { Accordion, AccordionContent, AccordionItem, AccordionTrigger } from '@/components/ui/accordion'
import { Button } from '@/components/ui/button'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import type { Theme } from '@/lib/hooks'
import { L } from '@/i18n/localized'
import { fmtInt } from '@/lib/format'
import { cn } from '@/lib/utils'
import { GazetteStamp, KindDot } from '../shared'
import { gazetteNumber } from '@/api/civic'

export type Side = { page?: number | null; doc_id?: string | null }
export type Row = { entity_key: string; name: string; kind: EntityKind; from?: Side; to?: Side }
export type Group = {
  id: string
  /** what the accordion row says; a plain string also names the row for assistive tech */
  head: React.ReactNode
  label: string
  count: number
  rows: Row[]
}

/** More pairs than this sit behind "Show N more". */
export const GROUPS_SHOWN = 12

/** Moved rows: one small popover that names both pages. */
function BothPages({ row, fromDoc, toDoc }: { row: Row; fromDoc: string; toDoc: string }) {
  const { t } = useTranslation('govdetail')
  const f = row.from
  const tt = row.to
  const fd = f?.doc_id ?? fromDoc
  const td = tt?.doc_id ?? toDoc
  if (!f && !tt) return <span className="size-6 shrink-0" aria-hidden />
  const line = (key: 'groups.pageBefore' | 'groups.pageNow', doc: string, page?: number | null) => (
    <li>
      <GazetteStamp docId={doc} page={page} variant="inline" label={t(key, { gazette: page ? t('gazettePage', { number: gazetteNumber(doc), page }) : t('gazette', { number: gazetteNumber(doc) }) })} className="block rounded px-1.5 py-1 text-sm hover:bg-bg3" />
    </li>
  )
  return (
    <Popover>
      <Tooltip>
        <TooltipTrigger asChild>
          <PopoverTrigger asChild>
            <Button variant="inline" type="button" aria-label={t('groups.pagesAria', { name: row.name })} className="pressable inline-flex size-6 shrink-0 items-center justify-center rounded-md text-ink3 hover:bg-bg4 hover:text-brand-ink">
              <FileText className="size-3.5" aria-hidden />
            </Button>
          </PopoverTrigger>
        </TooltipTrigger>
        <TooltipContent>{t('groups.pagesTip')}</TooltipContent>
      </Tooltip>
      <PopoverContent align="end" className="w-auto min-w-56 p-1.5">
        <ul>
          {f && line('groups.pageBefore', fd, f.page)}
          {tt && line('groups.pageNow', td, tt.page)}
        </ul>
      </PopoverContent>
    </Popover>
  )
}

function Names({ rows, theme, onOpen, mode, fromDoc, toDoc }: { rows: Row[]; theme: Theme; onOpen: (k: string) => void; mode: 'moved' | 'added' | 'removed'; fromDoc: string; toDoc: string }) {
  return (
    <ul className="columns-1 gap-x-8 sm:columns-2 lg:columns-3">
      {rows.map((r) => (
        <li key={r.entity_key} className="flex break-inside-avoid items-start gap-2 py-1 text-sm">
          <span className="mt-1.5 shrink-0">
            <KindDot kind={r.kind} theme={theme} />
          </span>
          <Button variant="inline" type="button" onClick={() => onOpen(r.entity_key)} className="min-w-0 flex-1 rounded text-left leading-snug text-ink hover:text-brand-ink">
            <L v={r.name} marker={false} />
          </Button>
          {mode === 'moved' ? (
            <BothPages row={r} fromDoc={fromDoc} toDoc={toDoc} />
          ) : mode === 'added' ? (
            <GazetteStamp docId={r.to?.doc_id ?? toDoc} page={r.to?.page} variant="icon" />
          ) : (
            <GazetteStamp docId={r.from?.doc_id ?? fromDoc} page={r.from?.page} variant="icon" />
          )}
        </li>
      ))}
    </ul>
  )
}

export function GroupList({
  groups,
  open,
  onOpenChange,
  marked = [],
  heading,
  mode,
  fromDoc,
  toDoc,
  theme,
  onOpen,
  idPrefix,
  bars = false,
}: {
  groups: Group[]
  open: string[]
  onOpenChange: (ids: string[]) => void
  /** rows picked in the flow diagram */
  marked?: string[]
  /** the section title; the Open all / Close all buttons sit beside it */
  heading?: React.ReactNode
  mode: 'moved' | 'added' | 'removed'
  fromDoc: string
  toDoc: string
  theme: Theme
  onOpen: (k: string) => void
  idPrefix: string
  /** draw a bar under each row, its width the row's count over the largest (the phone's stand-in for the flow diagram) */
  bars?: boolean
}) {
  const { t } = useTranslation('govdetail')
  const [all, setAll] = useState(false)
  const top = Math.max(1, ...groups.map((g) => g.count))
  // a row that is open or picked is always shown, even past the first twelve
  const shown = all ? groups : groups.filter((g, i) => i < GROUPS_SHOWN || open.includes(g.id) || marked.includes(g.id))
  const hidden = groups.length - shown.length
  return (
    <div>
      {(heading || groups.length > 1) && (
        <div className="mb-2 flex flex-wrap items-center justify-between gap-x-4 gap-y-1">
          {heading ?? <span />}
          {groups.length > 1 && (
            <div className="flex gap-1">
              <Button type="button" variant="ghost" size="sm" onClick={() => onOpenChange(groups.map((g) => g.id))} disabled={open.length >= groups.length}>
                {t('groups.openAll')}
              </Button>
              <Button type="button" variant="ghost" size="sm" onClick={() => onOpenChange([])} disabled={open.length === 0}>
                {t('groups.closeAll')}
              </Button>
            </div>
          )}
        </div>
      )}
      <Accordion type="multiple" value={open} onValueChange={onOpenChange} className="rounded-xl border border-line bg-bg2 px-4">
        {shown.map((g) => {
          const on = marked.includes(g.id)
          return (
            <AccordionItem key={g.id} value={g.id} data-pair-id={`${idPrefix}${g.id}`} data-marked={on || undefined} className={cn("scroll-mt-32 border-line", on && "-mx-4 bg-brand-soft px-4")}>
              <AccordionTrigger className="items-center gap-3 py-3 hover:no-underline [&>svg]:translate-y-0">
                <span className="flex min-w-0 flex-1 flex-col gap-2">
                  <span className="flex min-w-0 items-center gap-4">
                    <span className="min-w-0 flex-1 text-sm leading-snug">{g.head}</span>
                    <span className="t-num shrink-0 text-sm font-semibold text-ink">
                      {fmtInt(g.count)}
                      <span className="sr-only"> {t('word.institutions', { count: g.count })}</span>
                    </span>
                  </span>
                  {bars && (
                    <span aria-hidden className="block h-1.5 w-full overflow-hidden rounded-full">
                      <span className="block h-full rounded-full bg-ink/25" style={{ width: `${Math.max(3, (g.count / top) * 100)}%` }} />
                    </span>
                  )}
                </span>
              </AccordionTrigger>
              <AccordionContent className="pb-3">
                <Names rows={g.rows} theme={theme} onOpen={onOpen} mode={mode} fromDoc={fromDoc} toDoc={toDoc} />
              </AccordionContent>
            </AccordionItem>
          )
        })}
      </Accordion>
      {(hidden > 0 || all) && groups.length > GROUPS_SHOWN && (
        <Button type="button" variant="outline" size="sm" className="mt-3" onClick={() => setAll(!all)}>
          {all ? t('groups.showFewerPairs') : t('groups.showMorePairs', { count: hidden, n: fmtInt(hidden) })}
        </Button>
      )}
    </div>
  )
}
