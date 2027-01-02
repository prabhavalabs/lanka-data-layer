import { Skeleton } from '@/components/ui/skeleton'
import { ScrollArea } from '@/components/ui/scroll-area'
import { useQuery } from '@tanstack/react-query'
import { ChevronRight } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { sourceNamesQuery, statusSourcesQuery, type SourceRow, type StatusPayload } from '@/api/status'
import { Badge } from '@/components/ui/badge'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { fmtDate, fmtInt } from '@/lib/format'
import { cn } from '@/lib/utils'
import { causeOf } from './model'
import { Block } from './parts'
import { colomboDay, useAgo, useDuration, useNow } from './time'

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

type Names = Map<string, { title: string; publisher: string }> | undefined
const day = (iso: string) => fmtDate(colomboDay(Date.parse(iso)), 'medium')

/** A source that could not be updated: what it is, why, how old its figures are and when we try again. */
function Problem({ r, names }: { r: SourceRow; names: Names }) {
  const { t } = useTranslation('status')
  const n = names?.get(r.source_id)
  const failing = r.state === 'failing'
  return (
    <li className="grid grid-cols-1 gap-x-6 gap-y-2 border-t border-line px-4 py-4 sm:px-5 md:grid-cols-[minmax(0,1.1fr)_minmax(0,1.4fr)_auto]">
      <div className="min-w-0">
        <p lang={n ? 'en' : undefined} className="text-sm font-medium text-ink">
          {n?.title ?? r.source_id}
        </p>
        {n && (
          <p lang="en" className="mt-0.5 text-[13px] text-ink3">
            {n.publisher}
          </p>
        )}
      </div>
      <p className="text-sm leading-relaxed text-ink2">
        {failing ? t(`fresh.cause.${causeOf(r.last_run?.error)}`) : t('fresh.late')}{' '}
        <span className="t-num">
          {r.last_success_at && t('fresh.figuresFrom', { date: day(r.last_success_at) })} {r.next_check_at && Date.parse(r.next_check_at) > Date.now() && t('fresh.nextTry', { date: day(r.next_check_at) })}
        </span>
      </p>
      <Badge variant={failing ? 'bad' : 'warn'} className="justify-self-start md:justify-self-end">
        {t(`fresh.state.${failing ? 'failing' : 'overdue'}`)}
      </Badge>
    </li>
  )
}

function SourceList({ rows, names }: { rows: SourceRow[]; names: Names }) {
  const { t } = useTranslation('status')
  const ago = useAgo()
  const dur = useDuration()
  const now = useNow(30_000)
  return (
    <ScrollArea className="max-h-[26rem] border-t border-line">
      <ul>
        {rows.map((r) => (
          <li key={r.source_id} className="grid grid-cols-1 gap-x-4 gap-y-0.5 border-t border-line px-4 py-2.5 text-[13px] first:border-t-0 sm:grid-cols-[minmax(0,1fr)_10rem_minmax(0,16rem)] sm:px-5">
            <span lang={names?.has(r.source_id) ? 'en' : undefined} className="min-w-0 text-ink">
              {names?.get(r.source_id)?.title ?? r.source_id}
            </span>
            <span className={cn('font-medium', WORD[r.state] ?? 'text-ink2')}>{known(r.state) ? t(`fresh.state.${r.state}`) : r.state}</span>
            <span className="t-num text-ink2">
              {r.last_success_at ? t('fresh.lastChecked', { when: ago(r.last_run?.at ?? r.last_success_at, now) }) : t('fresh.neverChecked')}
              {r.check_every_s ? ` · ${t('fresh.every', { every: dur(r.check_every_s) })}` : ''}
            </span>
          </li>
        ))}
      </ul>
    </ScrollArea>
  )
}

export function Freshness({ data }: { data?: StatusPayload }) {
  const { t } = useTranslation('status')
  const [open, setOpen] = useState(false)
  const s = data?.sources
  const late = s ? s.overdue + s.failing : 0
  const wanted = open || late > 0
  const src = useQuery(statusSourcesQuery(wanted))
  const names = useQuery(sourceNamesQuery(wanted)).data
  const checked = s ? s.fresh + s.due + late : 0
  const rows = [...(src.data ?? [])].sort((a, b) => (SEVERITY[a.state] ?? 9) - (SEVERITY[b.state] ?? 9) || a.source_id.localeCompare(b.source_id))
  const problems = rows.filter((r) => r.state === 'overdue' || r.state === 'failing')
  const rest = s ? ([['in_review', s.in_review], ['paused', s.paused], ['never_run', s.never_run]] as const).filter(([, n]) => n > 0) : []

  return (
    <Block id="freshness" title={t('fresh.heading')}>
      {!s ? (
        <p className="p-5 text-sm text-ink2">{t('fresh.unreported')}</p>
      ) : (
        <>
          <div className="space-y-4 p-4 sm:p-5">
            <p className="t-num text-[15px] text-ink">{late ? t('fresh.leadLate', { good: fmtInt(checked - late), total: fmtInt(checked), count: late }) : t('fresh.leadGood', { total: fmtInt(checked) })}</p>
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
              {SEGS.filter((g) => s[g.key] > 0).map((g) => (
                <li key={g.key} className="inline-flex items-center gap-2">
                  <span aria-hidden className={cn('size-2.5 rounded-full', g.cls)} />
                  <span className="font-medium">{fmtInt(s[g.key])}</span>
                  <span className="text-ink2">{t(`fresh.seg.${g.key}`)}</span>
                </li>
              ))}
            </ul>
          </div>
          {late > 0 &&
            (src.isPending ? (
              <Skeleton className="mx-5 mb-5 h-36" />
            ) : src.isError ? (
              <p className="border-t border-line px-5 py-4 text-sm text-ink2">{t('fresh.loadError')}</p>
            ) : (
              <ul>
                {problems.map((r) => (
                  <Problem key={r.source_id} r={r} names={names} />
                ))}
              </ul>
            ))}
          {rest.length > 0 && (
            <div className="border-t border-line px-4 py-4 sm:px-5">
              <p className="text-[13px] text-ink3">{t('fresh.notScheduled')}</p>
              <ul className="t-num mt-2 flex flex-wrap gap-x-6 gap-y-2 text-sm">
                {rest.map(([key, n]) => (
                  <li key={key}>
                    <span className="font-medium">{fmtInt(n)}</span> <span className="text-ink2">{t(`fresh.rest.${key}`)}</span>
                  </li>
                ))}
              </ul>
            </div>
          )}
          <Collapsible open={open} onOpenChange={setOpen} className="border-t border-line">
            <CollapsibleTrigger className="flex w-full items-center gap-2 px-4 py-3 text-left text-sm text-ink2 hover:text-ink sm:px-5 [&[data-state=open]>svg]:rotate-90">
              <ChevronRight className="size-4 shrink-0 transition-transform motion-reduce:transition-none" aria-hidden />
              <span>{t('fresh.showAll', { count: fmtInt(checked + s.in_review + s.paused + s.never_run) })}</span>
            </CollapsibleTrigger>
            <CollapsibleContent>
              {src.isPending ? <Skeleton className="mx-5 mb-4 h-24" /> : src.isError ? <p className="px-5 pb-4 text-sm text-ink2">{t('fresh.loadError')}</p> : <SourceList rows={rows} names={names} />}
            </CollapsibleContent>
          </Collapsible>
        </>
      )}
    </Block>
  )
}
