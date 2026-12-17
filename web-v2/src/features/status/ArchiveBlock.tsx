import { Button } from '@/components/ui/button'
import { ExternalLink } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import type { ArchiveDay, StatusPayload } from '@/api/status'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { fmtDate, fmtInt } from '@/lib/format'
import { ARCHIVE_URL } from '@/lib/legal'
import { cn } from '@/lib/utils'
import { newestGazette } from './model'
import { Block } from './parts'
import { useWhen } from './time'

const CELL: Record<string, string> = {
  added: 'bg-ink/70',
  no_change: 'border border-line2',
  failed: 'border border-warn',
  not_run: 'border border-dashed border-line',
}
const HATCH = { backgroundImage: 'repeating-linear-gradient(135deg, var(--warn) 0 2px, transparent 2px 4px)' }

function Cell({ day, next }: { day: ArchiveDay; next?: ArchiveDay }) {
  const { t } = useTranslation('status')
  const date = fmtDate(day.date, 'medium')
  const label =
    day.status === 'added'
      ? t('archive.strip.added', { date, count: day.added ?? 0 })
      : day.status === 'no_change'
        ? t('archive.strip.noChange', { date })
        : day.status === 'failed'
          ? t(next && (next.status === 'added' || next.status === 'no_change') ? 'archive.strip.failedCaught' : 'archive.strip.failed', { date })
          : t('archive.strip.notRun', { date })
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button variant="inline" type="button" aria-label={label} className={cn('size-3.5 rounded-[3px] outline-offset-2', CELL[day.status] ?? CELL.not_run)} style={day.status === 'failed' ? HATCH : undefined} />
      </TooltipTrigger>
      <TooltipContent>{label}</TooltipContent>
    </Tooltip>
  )
}

function Legend({ status, label }: { status: string; label: string }) {
  return (
    <span className="inline-flex items-center gap-1.5">
      <span aria-hidden className={cn('size-3 rounded-[3px]', CELL[status])} style={status === 'failed' ? HATCH : undefined} />
      {label}
    </span>
  )
}

export function ArchiveBlock({ data }: { data?: StatusPayload }) {
  const { t } = useTranslation('status')
  const when = useWhen()
  const a = data?.archive
  const days = a?.days ?? []
  const ran = days.filter((d) => d.status === 'added' || d.status === 'no_change' || d.status === 'failed').length
  const quiet = days.filter((d) => d.status === 'no_change').length
  const failed = days.filter((d) => d.status === 'failed').length
  const newest = data ? newestGazette(data) : null

  return (
    <Block id="archive" title={t('archive.heading')}>
      {!a ? (
        <p className="p-5 text-sm text-ink2">{t('archive.unreported')}</p>
      ) : (
        <div className="space-y-5 p-5">
          <p className="t-num flex flex-wrap gap-x-3 gap-y-1 text-[15px]">
            {a.documents != null && <span className="font-medium">{t('archive.docs', { count: a.documents, n: fmtInt(a.documents) })}</span>}
            {newest && <span>{t('archive.newest', { date: fmtDate(newest, 'medium') })}</span>}
            {a.last_run_at && <span>{t('archive.lastRun', { when: when(a.last_run_at) })}</span>}
            {a.next_run_at && <span>{t('archive.nextRun', { when: when(a.next_run_at) })}</span>}
          </p>
          {ran > 0 ? (
            <div>
              <div className="mb-2 text-[13px] text-ink3">{t('archive.strip.label')}</div>
              <div role="group" aria-label={t('archive.strip.summary', { ran, quiet, failed })} className="grid grid-cols-[repeat(15,max-content)] gap-[3px] sm:grid-cols-[repeat(30,max-content)]">
                {days.map((d, i) => (
                  <Cell key={d.date} day={d} next={days[i + 1]} />
                ))}
              </div>
              <p className="mt-3 flex flex-wrap gap-x-5 gap-y-1.5 text-[13px] text-ink2">
                <Legend status="added" label={t('archive.legend.ran')} />
                <Legend status="no_change" label={t('archive.legend.quiet')} />
                <Legend status="failed" label={t('archive.legend.failed')} />
                <Legend status="not_run" label={t('archive.legend.none')} />
              </p>
            </div>
          ) : (
            <p className="text-sm text-ink2">{t('archive.noRuns')}</p>
          )}
          <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-2 text-sm text-ink2">
            {a.mirror === 'off' ? <span>{t('archive.mirrorOff')}</span> : a.files != null && a.files_mirrored != null ? <span className="t-num">{t('archive.files', { mirrored: fmtInt(a.files_mirrored), total: fmtInt(a.files) })}</span> : <span />}
            <a href={ARCHIVE_URL} target="_blank" rel="noreferrer noopener" className="link-draw inline-flex items-center gap-1.5 text-ink hover:text-ink">
              {t('archive.link')}
              <ExternalLink className="size-3.5" aria-hidden />
              <span className="sr-only"> {t('opensInNewTab', { ns: 'common' })}</span>
            </a>
          </div>
        </div>
      )}
    </Block>
  )
}
