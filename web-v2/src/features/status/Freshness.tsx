import { Skeleton } from '@/components/ui/skeleton'
import { ScrollArea } from '@/components/ui/scroll-area'
import { useQuery } from '@tanstack/react-query'
import { ChevronRight } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { statusSourcesQuery, type SourceRow, type StatusPayload } from '@/api/status'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { fmtInt } from '@/lib/format'
import { cn } from '@/lib/utils'
import { Block } from './parts'
import { useAgo, useDuration, useNow } from './time'

const SEGS = [
  { key: 'fresh', cls: 'bg-ok' },
  { key: 'due', cls: 'bg-ink3/55' },
  { key: 'overdue', cls: 'bg-warn' },
  { key: 'failing', cls: 'bg-bad' },
] as const

const SEVERITY: Record<string, number> = { failing: 0, overdue: 1, due: 2, fresh: 3, in_review: 4, paused: 5, never_run: 6 }
const STATE_KEYS = ['fresh', 'due', 'overdue', 'failing', 'in_review', 'paused', 'never_run'] as const
const known = (s: string): s is (typeof STATE_KEYS)[number] => (STATE_KEYS as readonly string[]).includes(s)
const WORD: Record<string, string> = { failing: 'text-bad', overdue: 'text-warn' }

function SourceList({ rows }: { rows: SourceRow[] }) {
  const { t } = useTranslation('status')
  const ago = useAgo()
  const dur = useDuration()
  const now = useNow(30_000)
  return (
    <ScrollArea className="max-h-[26rem] border-t border-line"><ul>
      {rows.map((r) => (
        <li key={r.source_id} className="grid grid-cols-1 gap-x-4 gap-y-0.5 border-t border-line px-4 py-2.5 text-[13px] first:border-t-0 sm:grid-cols-[minmax(0,14rem)_10rem_minmax(0,1fr)] sm:px-5">
          <span className="font-mono break-all" dir="ltr">
            {r.source_id}
          </span>
          <span className={cn('font-medium', WORD[r.state] ?? 'text-ink2')}>{known(r.state) ? t(`fresh.state.${r.state}`) : r.state}</span>
          <span className="t-num text-ink2">
            {r.last_success_at ? t('fresh.lastChecked', { when: ago(r.last_run?.at ?? r.last_success_at, now) }) : t('fresh.neverChecked')}
            {r.check_every_s ? ` · ${t('fresh.every', { every: dur(r.check_every_s) })}` : ''}
          </span>
        </li>
      ))}
    </ul></ScrollArea>
  )
}

function Fold({ label, rows, loading, error, empty, onOpen }: { label: string; rows: SourceRow[]; loading: boolean; error: boolean; empty: string; onOpen: () => void }) {
  const { t } = useTranslation('status')
  return (
    <Collapsible onOpenChange={(o) => o && onOpen()} className="border-t border-line">
      <CollapsibleTrigger className="flex w-full items-center gap-2 px-5 py-3 text-left text-sm text-ink2 hover:text-ink [&[data-state=open]>svg]:rotate-90">
        <ChevronRight className="size-4 shrink-0 transition-transform motion-reduce:transition-none" aria-hidden />
        <span>{label}</span>
      </CollapsibleTrigger>
      <CollapsibleContent>
        {loading ? (
          <Skeleton className="mx-5 mb-4 h-24" />
        ) : error ? (
          <p className="px-5 pb-4 text-sm text-ink2">{t('fresh.loadError')}</p>
        ) : rows.length ? (
          <SourceList rows={rows} />
        ) : (
          <p className="px-5 pb-4 text-sm text-ink2">{empty}</p>
        )}
      </CollapsibleContent>
    </Collapsible>
  )
}

export function Freshness({ data }: { data?: StatusPayload }) {
  const { t } = useTranslation('status')
  const [openAny, setOpenAny] = useState(false)
  const src = useQuery(statusSourcesQuery(openAny))
  const s = data?.sources
  const checked = s ? s.fresh + s.due + s.overdue + s.failing : 0
  const total = s ? checked + s.in_review + s.paused + s.never_run : 0
  const sorted = [...(src.data ?? [])].sort((a, b) => (SEVERITY[a.state] ?? 9) - (SEVERITY[b.state] ?? 9) || a.source_id.localeCompare(b.source_id))
  const problem = sorted.filter((r) => r.state === 'overdue' || r.state === 'failing')
  const loading = src.isPending && openAny

  return (
    <Block id="freshness" title={t('fresh.heading')}>
      {!s ? (
        <p className="p-5 text-sm text-ink2">{t('fresh.unreported')}</p>
      ) : (
        <>
          <div className="space-y-4 p-5">
            {checked > 0 && (
              <div
                role="img"
                aria-label={t('fresh.summary', { n: fmtInt(checked), fresh: fmtInt(s.fresh), due: fmtInt(s.due), overdue: fmtInt(s.overdue), failing: fmtInt(s.failing) })}
                className="flex h-3 w-full gap-[2px] overflow-hidden rounded-full"
              >
                {SEGS.map((g) => (s[g.key] > 0 ? <span key={g.key} className={cn('h-full min-w-[3px]', g.cls)} style={{ flexGrow: s[g.key], flexBasis: 0 }} /> : null))}
              </div>
            )}
            <ul className="t-num flex flex-wrap gap-x-6 gap-y-2 text-sm">
              {SEGS.map((g) => (
                <li key={g.key} className="inline-flex items-center gap-2">
                  <span aria-hidden className={cn('size-2.5 rounded-full', g.cls)} />
                  <span className="font-medium">{fmtInt(s[g.key])}</span>
                  <span className="text-ink2">{t(`fresh.seg.${g.key}`)}</span>
                </li>
              ))}
            </ul>
            <p className="text-[13px] text-ink3">{t('fresh.dueNote')}</p>
            <p className="t-num text-sm text-ink2">{t('fresh.backlog', { review: fmtInt(s.in_review), paused: fmtInt(s.paused), never: fmtInt(s.never_run) })}</p>
          </div>
          <Fold label={t('fresh.showProblem', { count: fmtInt(s.overdue + s.failing) })} rows={problem} loading={loading} error={src.isError} empty={t('fresh.none')} onOpen={() => setOpenAny(true)} />
          <Fold label={t('fresh.showAll', { count: fmtInt(total) })} rows={sorted} loading={loading} error={src.isError} empty={t('fresh.none')} onOpen={() => setOpenAny(true)} />
        </>
      )}
    </Block>
  )
}
