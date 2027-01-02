import { Skeleton } from '@/components/ui/skeleton'
import { RefreshCw } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { StatusPayload } from '@/api/status'
import { Eyebrow } from '@/components/common/bits'
import { Button } from '@/components/ui/button'
import { fmtDate, fmtInt } from '@/lib/format'
import { useReducedMotion } from '@/lib/hooks'
import { cn } from '@/lib/utils'
import { hasOpenIncident, newestGazette, overallOf, rowsOf, type Overall } from './model'
import { useSentence } from './sentences'
import { fmtClock, useAgo, useNow } from './time'

/** The headline state of the page: from the payload, or `unknown` when nothing could be fetched. */
export const overallFor = (data: StatusPayload | undefined, failed: boolean): Overall | 'loading' => (failed ? 'unknown' : data ? overallOf(data) : 'loading')

export function Headline({ data, failed, updatedAt, onCheck }: { data?: StatusPayload; failed: boolean; updatedAt: number; onCheck: () => Promise<unknown> }) {
  const { t } = useTranslation('status')
  const sentence = useSentence()
  const reduced = useReducedMotion()
  const now = useNow(10_000)
  const ago = useAgo()
  const [spin, setSpin] = useState(false)
  const overall = overallFor(data, failed)

  // one polite live region, and only when the headline itself changes
  const headline = overall === 'loading' ? '' : t(`headline.${overall}`)
  const last = useRef('')
  const [announce, setAnnounce] = useState('')
  useEffect(() => {
    if (headline && last.current && last.current !== headline) setAnnounce(t('announce', { headline }))
    if (headline) last.current = headline
  }, [headline, t])

  async function check() {
    const started = Date.now()
    setSpin(true)
    try {
      await onCheck()
    } finally {
      const wait = reduced ? 0 : Math.max(0, 400 - (Date.now() - started))
      window.setTimeout(() => setSpin(false), wait)
    }
  }

  let lead = ''
  if (data && overall !== 'loading') {
    const rows = rowsOf(data)
    if (overall === 'ok') {
      const d = newestGazette(data)
      lead = d ? t('lead.ok', { date: fmtDate(d, 'medium') }) : ''
    } else if (overall === 'behind') {
      const s = data.sources
      const n = (s?.overdue ?? 0) + (s?.failing ?? 0)
      lead = s && n > 0 ? t('lead.behind', { n: fmtInt(n), m: fmtInt(s.fresh + s.due + n) }) : t('lead.behindGeneric')
    } else if (overall === 'failing') {
      const bad = rows.find((r) => r.state === 'failing' && ['api', 'database', 'store'].includes(r.id))
      lead = bad ? t(hasOpenIncident(data) ? 'lead.failingOpen' : 'lead.failing', { reason: sentence(bad, data).text }) : t('lead.failingGeneric')
    }
  }
  if (overall === 'unknown') lead = t('lead.unknown')

  const showAgo = data && !failed
  return (
    <header>
      <Eyebrow>{t('eyebrow')}</Eyebrow>
      {overall === 'loading' ? (
        <div role="status" aria-label={t('loading')} className="mt-5">
          <div className="t-h1 flex h-[2lh] flex-col justify-around">
            <Skeleton className="h-[0.8lh] w-[min(23ch,90%)]" />
            <Skeleton className="h-[0.8lh] w-[min(16ch,65%)]" />
          </div>
          <div className="t-lead mt-4 flex h-[2lh] flex-col justify-around sm:h-[1lh]">
            <Skeleton className="h-[0.7lh] w-[min(55ch,90%)]" />
            <Skeleton className="h-[0.7lh] w-1/2 sm:hidden" />
          </div>
        </div>
      ) : (
        <>
          <h1 className="t-h1 mt-5 max-w-[24ch] text-balance">{headline}</h1>
          {lead && <p className="t-lead mt-4 max-w-[60ch] text-pretty">{lead}</p>}
        </>
      )}
      <div className="mt-6 flex flex-wrap items-center gap-x-5 gap-y-3">
        <Button variant="outline" size="md" onClick={() => void check()} disabled={spin} className="h-auto min-h-9 whitespace-normal">
          <RefreshCw className={cn('size-4', spin && !reduced && 'animate-spin')} aria-hidden />
          {failed ? t('action.tryAgain') : t('action.check')}
        </Button>
        <p className="text-sm text-ink3">
          {showAgo && <span className="t-num">{t('checked', { when: ago(new Date(updatedAt).toISOString(), now) })} </span>}
          {failed && updatedAt > 0 && data && <span className="t-num">{t('stale', { time: fmtClock(updatedAt) })} </span>}
          <span>{t('zone')} </span>
          <span>{t('action.auto')}</span>
        </p>
      </div>
      <div aria-live="polite" role="status" className="sr-only">
        {announce}
      </div>
    </header>
  )
}
