import { ChevronRight } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import type { StatusPayload } from '@/api/status'
import { apiUrl } from '@/api/http'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { fmtPct } from '@/lib/format'
import { useWhen } from './time'

const RAW = ['/v2/status', '/v2/status/sources', '/v2/status/runs', '/v2/status/events', '/v2/health'] as const

/** The operator's view: closed by default, mono, plain links to the raw endpoints. Labels are words, so they are translated; the values are data. */
export function Operators({ data }: { data?: StatusPayload }) {
  const { t } = useTranslation('status')
  const when = useWhen()
  const none = t('operators.unknown')
  const q = data?.worker?.queue
  const backupsCode = data?.components?.find((c) => c.id === 'backups')?.code
  const backupsOff = backupsCode ? backupsCode === 'backups_off' : data?.backups?.enabled === false
  const backupWhen = (iso?: string | null) => (backupsOff ? t('operators.backupsOff') : when(iso))
  const rows: [string, string][] = data
    ? [
        [t('operators.dataVersion'), data.version?.data_version ?? data.release?.data_version ?? none],
        [t('operators.engine'), data.version?.engine_version ?? data.api?.engine_version ?? none],
        [t('operators.revision'), data.version?.git_rev ?? data.api?.git_rev ?? none],
        [t('operators.tick'), when(data.worker?.last_tick_at)],
        [t('operators.queue'), q ? `${q.queued ?? 0} / ${q.running ?? 0} / ${q.waiting ?? 0}` : none],
        [t('operators.disk'), data.disk?.store_pct != null ? fmtPct(data.disk.store_pct, 0) : none],
        [t('operators.backupDb'), backupWhen(data.backups?.pg_last_ok_at)],
        [t('operators.backupFiles'), backupWhen(data.backups?.store_last_ok_at)],
        [t('operators.backupDrill'), backupWhen(data.backups?.drill_last_ok_at)],
      ]
    : []
  return (
    <Collapsible className="mt-12 sm:mt-14">
      <CollapsibleTrigger className="flex items-center gap-2 text-sm text-ink2 hover:text-ink [&[data-state=open]>svg]:rotate-90">
        <ChevronRight className="size-4 transition-transform motion-reduce:transition-none" aria-hidden />
        {t('operators.heading')}
      </CollapsibleTrigger>
      <CollapsibleContent>
        <div className="surface mt-3 p-5 font-mono text-xs">
          {rows.length > 0 && (
            <dl className="grid grid-cols-1 gap-x-8 gap-y-2 sm:grid-cols-[repeat(auto-fill,minmax(18rem,1fr))]">
              {rows.map(([k, v]) => (
                <div key={k} className="flex min-w-0 flex-wrap gap-x-2">
                  <dt className="text-ink3">{k}</dt>
                  <dd className="t-num min-w-0 break-words text-ink">{v}</dd>
                </div>
              ))}
            </dl>
          )}
          <p className="mt-4 flex flex-wrap gap-x-4 gap-y-1.5">
            <span className="text-ink3">{t('operators.raw')}</span>
            {RAW.map((p) => (
              <a key={p} href={apiUrl(p)} className="text-ink2 underline-offset-4 hover:text-ink hover:underline" dir="ltr">
                {p}
              </a>
            ))}
          </p>
        </div>
      </CollapsibleContent>
    </Collapsible>
  )
}
