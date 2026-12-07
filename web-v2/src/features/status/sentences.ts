// code + params -> the sentence for one row. The engine sends the code and the numbers; the words live in the `status` message files.
// An unknown code falls back to the engine's own English text (shown with lang="en"), never to guesswork.
import { useTranslation } from 'react-i18next'
import type { StatusPayload, StatusReason } from '@/api/status'
import { fmtInt, fmtDate, fmtNum, fmtPct } from '@/lib/format'
import { newestGazette, type Row } from './model'
import { useDuration, useWhen } from './time'

export type Sentence = { text: string; en?: boolean }

const num = (v: unknown): number | undefined => (typeof v === 'number' && Number.isFinite(v) ? v : undefined)
const str = (v: unknown): string | undefined => (typeof v === 'string' ? v : undefined)

function reasonText(p: StatusPayload | undefined, id: string): string | undefined {
  const r = p?.reasons?.find((x: StatusReason) => typeof x !== 'string' && x.component === id && x.text)
  return r && typeof r !== 'string' ? r.text : undefined
}

/** Returns a function: (row, payload) -> sentence. Call it during render; it reads the active language. */
export function useSentence() {
  const { t } = useTranslation('status')
  const when = useWhen()
  const dur = useDuration()

  return (row: Row | { id: string; state: string; code?: string; params?: Row['params'] }, p?: StatusPayload, failed = false): Sentence => {
    if (failed) return { text: t('sentence.notChecked') }
    if (row.id === 'website') return { text: t('sentence.website') }
    const q = row.params ?? {}
    const newest = (): string => {
      const d = p ? newestGazette(p) : null
      return d ? ` ${t('sentence.archive_newest', { date: fmtDate(d, 'medium') })}` : ''
    }
    switch (row.code) {
      case 'api_ok': {
        const up = num(q.uptime_s)
        return { text: up === undefined ? t('sentence.api_okBare') : t('sentence.api_ok', { uptime: dur(up) }) }
      }
      case 'api_slow':
        return { text: t('sentence.api_slow') }
      case 'db_ok':
      case 'db_slow': {
        const v = num(q.latency_ms)
        const ms = v === undefined ? '' : v < 10 ? fmtNum(v, 1) : fmtInt(v)
        return { text: v === undefined ? t('sentence.api_okBare') : t(row.code === 'db_ok' ? 'sentence.db_ok' : 'sentence.db_slow', { ms }) }
      }
      case 'db_down':
        return { text: t('sentence.db_down') }
      case 'store_ok':
      case 'store_disk_high': {
        const used = num(q.used_pct)
        if (used === undefined) return { text: t('sentence.store_okBare') }
        return { text: t(row.code === 'store_ok' ? 'sentence.store_ok' : 'sentence.store_disk_high', { pct: fmtPct(used, 0) }) }
      }
      case 'store_unreadable':
        return { text: t('sentence.store_unreadable') }
      case 'worker_ok': {
        const failedDay = num(q.failed_24h) ?? 0
        const queued = num(q.queued) ?? 0
        const parts = [t('sentence.worker_ok')]
        if (queued > 0) parts.push(t('sentence.worker_queue_waitingBare', { count: queued }))
        if (failedDay > 0) parts.push(t('sentence.worker_failed', { count: failedDay }))
        return { text: parts.join(' ') }
      }
      case 'worker_queue_waiting': {
        const count = num(q.queued) ?? 0
        const age = num(q.oldest_age_s) ?? num(q.oldest_queued_age_s)
        return { text: age === undefined ? t('sentence.worker_queue_waitingBare', { count }) : t('sentence.worker_queue_waiting', { count, age: dur(age) }) }
      }
      case 'worker_tick_old': {
        const age = num(q.age_s) ?? num(q.heartbeat_age_s)
        return { text: age === undefined ? t('sentence.worker_no_leader') : t('sentence.worker_tick_old', { age: dur(age) }) }
      }
      case 'worker_no_leader':
        return { text: t('sentence.worker_no_leader') }
      case 'archive_ok': {
        const at = p?.archive?.last_run_at
        const added = num(p?.archive?.added_last_run) ?? num(q.added_last_run)
        const head = added && added > 0 ? t('sentence.archive_okAdded', { when: when(at), count: added }) : t('sentence.archive_ok', { when: when(at) })
        return { text: head + newest() }
      }
      case 'archive_no_change':
        return { text: t('sentence.archive_no_change', { when: when(p?.archive?.last_run_at) }) + newest() }
      case 'archive_failed':
        return { text: t('sentence.archive_failed', { when: when(p?.archive?.last_run_at) }) + newest() }
      case 'archive_behind':
        return { text: t('sentence.archive_behind') + newest() }
      case 'archive_unknown':
        return { text: t('sentence.archive_unknown') + newest() }
      case 'freshness_ok':
        return { text: t('sentence.freshness_ok', { n: fmtInt(num(q.schedulable) ?? num(q.fresh) ?? 0) }) }
      case 'freshness_overdue':
      case 'freshness_failing': {
        const v = { fresh: fmtInt(num(q.fresh) ?? 0), due: fmtInt(num(q.due) ?? 0), overdue: fmtInt(num(q.overdue) ?? 0), failing: fmtInt(num(q.failing) ?? 0) }
        return { text: t(row.code === 'freshness_overdue' ? 'sentence.freshness_overdue' : 'sentence.freshness_failing', v) }
      }
      case 'backups_ok':
      case 'backups_old':
        return { text: t(row.code === 'backups_ok' ? 'sentence.backups_ok' : 'sentence.backups_old', { db: when(str(q.pg_last_ok_at)), files: when(str(q.store_last_ok_at)) }) }
      case 'backups_not_configured':
        return { text: t('sentence.backups_not_configured') }
      case 'backups_off':
        return { text: t('sentence.backups_off') }
    }
    const english = reasonText(p, row.id)
    if (english) return { text: english, en: true }
    return { text: row.state === 'unknown' ? t('sentence.notChecked') : t('sentence.unknownCode') }
  }
}
