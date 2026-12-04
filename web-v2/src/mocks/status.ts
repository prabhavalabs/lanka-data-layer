// Development only (`?status=ok|behind|failing|empty|error` on /status): sample payloads to look at each state without the engine.
import type { StatusPayload } from '@/api/status'

const day = (n: number) => new Date(Date.UTC(2026, 11, 4) - n * 86400000).toISOString().slice(0, 10)
const URL = 'https://github.com/prabhavalabs/lanka-data-layer/issues?q=label%3Aincident'

export async function mockStatus(kind: string): Promise<StatusPayload> {
  if (kind === 'error') throw new Error('mock: status unavailable')
  const now = new Date()
  const ago = (s: number) => new Date(now.getTime() - s * 1000).toISOString()
  const behind = kind === 'behind'
  const failing = kind === 'failing'
  const days = Array.from({ length: 30 }, (_, i) => {
    const n = 29 - i
    const status = n === 11 ? 'failed' : n % 7 === 0 ? 'no_change' : 'added'
    return { date: day(n), status, added: status === 'added' ? 3 + (n % 9) : 0 }
  })
  return {
    generated_at: now.toISOString(),
    overall: failing ? 'failing' : 'ok',
    public_overall: failing ? 'failing' : behind ? 'degraded' : 'ok',
    components: [
      { id: 'api', state: 'ok', code: 'api_ok', params: { uptime_s: 14157 } },
      { id: 'database', state: failing ? 'failing' : 'ok', code: failing ? 'db_down' : 'db_ok', params: { latency_ms: 0.98 } },
      { id: 'store', state: 'ok', code: 'store_ok', params: { used_pct: 67, free_pct: 33 } },
      { id: 'worker', state: behind ? 'degraded' : 'ok', code: behind ? 'worker_queue_waiting' : 'worker_ok', params: { queued: 7, oldest_age_s: 7200, failed_24h: 0 } },
      { id: 'archive', state: 'ok', code: 'archive_ok', params: { added_last_run: 14 } },
      { id: 'freshness', state: behind ? 'degraded' : 'ok', code: behind ? 'freshness_overdue' : 'freshness_ok', params: { fresh: 3, due: 18, overdue: 5, failing: 0, schedulable: 26 } },
      { id: 'backups', state: 'ok', code: 'backups_ok', params: { pg_last_ok_at: ago(40000), store_last_ok_at: ago(100000) } },
    ],
    archive: { documents: 39576, newest_issued_on: day(1), last_run_at: ago(40000), last_run_status: 'succeeded', added_last_run: 14, files: 108128, files_mirrored: 12992, days },
    sources: { fresh: 3, due: 18, overdue: behind ? 5 : 0, failing: 0, in_review: 32, paused: 3, never_run: 120, schedulable: 26 },
    incidents_open: failing ? 1 : 0,
    worker: { last_tick_at: ago(30), tick_age_s: 30, queue: { queued: 7, waiting: 0, running: 0, oldest_queued_age_s: 7200 } },
    backups: { configured: true, pg_last_ok_at: ago(40000), store_last_ok_at: ago(100000) },
    version: { data_version: '20261123.2', engine_version: '0.1.0', git_rev: '43b9225a42a2' },
    public_incidents:
      kind === 'empty'
        ? { items: [], source: 'github', synced_at: ago(700), url: URL }
        : {
            source: 'github',
            synced_at: ago(700),
            url: URL,
            items: [
              {
                number: 52,
                title: 'Gazette archive run failed for two days',
                state: failing ? 'open' : 'resolved',
                opened_at: ago(86400 * 11),
                resolved_at: failing ? null : ago(86400 * 9),
                components: ['archive'],
                summary: "The publisher's site changed its file links, so the daily run could not find new files.",
                url: 'https://github.com/prabhavalabs/lanka-data-layer/issues/52',
              },
            ],
          },
  }
}
