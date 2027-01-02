import { useQuery } from '@tanstack/react-query'
import { ExternalLink } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { autoIncidentsQuery, outagesQuery, type AutoIncident, type PublicIncident, type PublicIncidents, type StatusPayload } from '@/api/status'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { fmtDate, fmtInt } from '@/lib/format'
import { REPO_URL } from '@/lib/legal'
import { cn } from '@/lib/utils'
import { isSourceIncident, outageOf } from './model'
import { Block } from './parts'
import { colomboDay, useAgo, useDuration, useNow } from './time'

const FALLBACK_URL = `${REPO_URL}/issues?q=label%3Aincident`
const STALE_MS = 6 * 3600 * 1000
const SHOWN = 10
const PARTS = ['api', 'database', 'store', 'worker', 'archive', 'freshness', 'backups'] as const
type Part = (typeof PARTS)[number]
const isPart = (s: string): s is Part => (PARTS as readonly string[]).includes(s)

type Item =
  | { kind: 'issue'; at: number; issue: PublicIncident }
  | { kind: 'auto'; at: number; group: string; list: AutoIncident[] }

function useItems(pub: PublicIncidents | undefined, auto: AutoIncident[] | undefined): Item[] {
  const items: Item[] = (pub?.items ?? []).map((issue) => ({ kind: 'issue', at: Date.parse(issue.opened_at), issue }))
  // automatic incidents that are still open, one row per kind, so an outage shows before a person writes an issue;
  // sources that could not be read are explained under "How fresh is the data?"
  const open = (auto ?? []).filter((a) => !a.closed_at && !isSourceIncident(a.kind, a.subject))
  const groups = new Map<string, AutoIncident[]>()
  for (const a of open) groups.set(a.kind, [...(groups.get(a.kind) ?? []), a])
  for (const [group, list] of groups) items.push({ kind: 'auto', at: Math.min(...list.map((a) => Date.parse(a.opened_at))), group, list })
  const isOpen = (i: Item) => i.kind === 'auto' || i.issue.state === 'open'
  return items.sort((a, b) => Number(isOpen(b)) - Number(isOpen(a)) || b.at - a.at)
}

function IssueRow({ issue }: { issue: PublicIncident }) {
  const { t } = useTranslation('status')
  const dur = useDuration()
  const open = issue.state === 'open'
  const outage = outageOf(issue.title)
  const opened = Date.parse(issue.opened_at)
  const closed = issue.resolved_at ? Date.parse(issue.resolved_at) : NaN
  const parts = (issue.components ?? []).map((c) => (isPart(c) ? t(`parts.${c}`) : c))
  const meta = [
    open ? t('incidents.since', { date: fmtDate(colomboDay(opened), 'medium') }) : Number.isNaN(closed) ? '' : t('incidents.lasted', { duration: dur((closed - opened) / 1000) }),
    parts.length ? t('incidents.affected', { names: parts.join(', ') }) : '',
  ].filter(Boolean)
  return (
    <li className="grid grid-cols-[minmax(0,1fr)_auto] gap-x-4 gap-y-1.5 border-t border-line px-4 py-4 first:border-t-0 sm:px-5 items-start md:grid-cols-[7.5rem_6rem_minmax(0,1fr)_auto]">
      <span className="t-num col-start-1 text-sm text-ink2 md:col-start-auto">{fmtDate(colomboDay(opened), 'medium')}</span>
      <Badge variant="outline" className={cn('col-start-2 row-start-1 justify-self-end md:col-start-auto md:row-start-auto md:justify-self-start', open && 'border-warn/60 text-warn')}>
        {open ? t('incidents.state.open') : t('incidents.state.resolved')}
      </Badge>
      <div className="col-span-2 min-w-0 md:col-span-1">
        <p lang={outage ? undefined : 'en'} className="font-medium text-ink">
          {outage ? t(`incidents.outage.${outage}`) : issue.title}
        </p>
        {meta.length > 0 && <p className="mt-0.5 text-[13px] text-ink3">{meta.join(' · ')}</p>}
        {/* the monitor's own summary only says that it saw a fault */}
        {outage === 'background' && <p className="mt-1 text-sm text-ink2">{t('incidents.siteUp')}</p>}
        {!outage && issue.summary && (
          <p lang="en" className="mt-1 line-clamp-2 text-sm text-ink2">
            {issue.summary}
          </p>
        )}
      </div>
      <a
        href={issue.url}
        target="_blank"
        rel="noreferrer noopener"
        aria-label={t('incidents.issue', { n: issue.number })}
        className="link-draw t-num col-span-2 inline-flex items-center gap-1 justify-self-start text-sm text-ink2 hover:text-ink md:col-span-1 md:justify-self-end"
      >
        #{issue.number}
        <ExternalLink className="size-3.5" aria-hidden />
      </a>
    </li>
  )
}

function AutoRow({ list }: { list: AutoIncident[] }) {
  const { t } = useTranslation('status')
  const at = Math.min(...list.map((a) => Date.parse(a.opened_at)))
  return (
    <li className="grid grid-cols-[minmax(0,1fr)_auto] gap-x-4 gap-y-1.5 border-t border-line px-4 py-4 first:border-t-0 sm:px-5 items-start md:grid-cols-[7.5rem_6rem_minmax(0,1fr)_auto]">
      <span className="t-num col-start-1 text-sm text-ink2 md:col-start-auto">{fmtDate(colomboDay(at), 'medium')}</span>
      <Badge variant="outline" className="col-start-2 row-start-1 justify-self-end border-warn/60 text-warn md:col-start-auto md:row-start-auto md:justify-self-start">
        {t('incidents.state.open')}
      </Badge>
      <div className="col-span-2 min-w-0 md:col-span-1">
        <p className="font-medium text-ink">{t('incidents.detected', { count: list.length })}</p>
        <p className="mt-0.5 text-[13px] text-ink3">{t('incidents.state.auto')}</p>
        <p className="mt-1 line-clamp-2 font-mono text-[12.5px] text-ink2" dir="ltr">
          {list.map((a) => a.subject).join(', ')}
        </p>
      </div>
      <span className="hidden md:block" />
    </li>
  )
}

export function Incidents({ data }: { data?: StatusPayload }) {
  const { t } = useTranslation('status')
  const ago = useAgo()
  const now = useNow(30_000)
  const [all, setAll] = useState(false)
  const embedded = data?.public_incidents
  const embeddedOk = embedded?.source === 'github'
  const outages = useQuery(outagesQuery(!!data && !embeddedOk))
  const auto = useQuery(autoIncidentsQuery())
  const pub = embeddedOk ? embedded : (outages.data ?? embedded)
  const items = useItems(pub, auto.data)
  const url = pub?.url ?? FALLBACK_URL

  const syncedMs = pub?.synced_at ? Date.parse(pub.synced_at) : NaN
  const unavailable = !pub || (pub.source !== 'github' && Number.isNaN(syncedMs))
  const stale = !!pub && !unavailable && (pub.source !== 'github' || now - syncedMs > STALE_MS)
  const visible = all ? items : items.slice(0, SHOWN)

  return (
    <Block id="incidents" title={t('incidents.heading')}>
      {items.length === 0 && unavailable ? (
        <div className="space-y-4 p-5">
          <div>
            <p className="font-medium">{t('incidents.fallback.title')}</p>
            <p className="mt-1 text-sm text-ink2">{t('incidents.fallback.body')}</p>
          </div>
          <Button asChild variant="outline">
            <a href={url} target="_blank" rel="noreferrer noopener">
              {t('incidents.fallback.link')}
              <ExternalLink aria-hidden />
              <span className="sr-only"> {t('opensInNewTab', { ns: 'common' })}</span>
            </a>
          </Button>
        </div>
      ) : (
        <>
          {items.length === 0 ? (
            <div className="flex flex-wrap items-baseline justify-between gap-x-6 gap-y-1 p-5">
              <p className="text-[15px]">{t('incidents.empty')}</p>
              {!Number.isNaN(syncedMs) && <p className="text-[13px] text-ink3">{t('incidents.synced', { when: ago(pub!.synced_at, now) })}</p>}
            </div>
          ) : (
            <ul>
              {visible.map((it) => (it.kind === 'issue' ? <IssueRow key={`i${it.issue.number}`} issue={it.issue} /> : <AutoRow key={`a${it.group}`} list={it.list} />))}
            </ul>
          )}
          {stale && (
            <p className="border-t border-line px-5 py-3 text-sm text-ink2">{t('incidents.stale', { when: ago(pub!.synced_at, now) || '' })}</p>
          )}
          <div className="flex flex-wrap items-center justify-between gap-3 border-t border-line px-5 py-3.5">
            {items.length > SHOWN && !all ? (
              <Button variant="ghost" size="sm" onClick={() => setAll(true)}>
                {t('incidents.showOlder', { count: fmtInt(items.length - SHOWN) })}
              </Button>
            ) : (
              <span />
            )}
            <a href={url} target="_blank" rel="noreferrer noopener" className="link-draw inline-flex items-center gap-1.5 text-sm text-ink hover:text-ink">
              {t('incidents.all')}
              <ExternalLink className="size-3.5" aria-hidden />
              <span className="sr-only"> {t('opensInNewTab', { ns: 'common' })}</span>
            </a>
          </div>
        </>
      )}
    </Block>
  )
}
