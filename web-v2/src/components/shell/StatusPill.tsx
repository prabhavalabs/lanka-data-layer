import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { statusQuery } from '@/api/status'
import { overallOf } from '@/features/status/model'
import { cn } from '@/lib/utils'

const DOT = { ok: 'bg-ok', behind: 'bg-warn', failing: 'bg-bad', unknown: 'bg-ink3' } as const

/** The overall state as a dot and one phrase, linking to /status. One request per page load (the cache entry the status page shares); plain "Status" until it answers. */
export function StatusPill({ className }: { className?: string }) {
  const { t } = useTranslation('status')
  const { t: ts } = useTranslation('shell')
  const q = useQuery(statusQuery())
  const overall = q.data ? overallOf(q.data) : q.isError ? 'unknown' : null
  if (!overall) {
    return (
      <Link to="/status" className={cn('hover:text-ink', className)}>
        {ts('footer.status')}
      </Link>
    )
  }
  const text = t(`pill.${overall}`)
  const version = q.data?.version?.data_version ?? q.data?.release?.data_version
  return (
    <span className={cn('inline-flex flex-wrap items-center gap-x-3 gap-y-1', className)}>
      <Link to="/status" aria-label={t('pill.label', { text })} className="inline-flex items-center gap-1.5 hover:text-ink">
        <span aria-hidden className={cn('size-1.5 rounded-full', DOT[overall])} />
        {text}
      </Link>
      {version && <span>data_version {version}</span>}
    </span>
  )
}
