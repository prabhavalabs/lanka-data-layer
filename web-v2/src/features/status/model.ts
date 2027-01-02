// What the page says, worked out from the payload: the headline, the rows, the numbers behind the bars.
// Built against today's payload; every newer field is optional and has a fallback (design spec 2, 4.6).
import type { ComponentState, StatusComponent, StatusPayload, PublicIncidents } from '@/api/status'

export type Overall = 'ok' | 'behind' | 'failing' | 'unknown'
export const STATES: readonly ComponentState[] = ['ok', 'degraded', 'failing', 'unknown', 'paused']
export const asState = (s: string): ComponentState => ((STATES as readonly string[]).includes(s) ? (s as ComponentState) : 'unknown')

export type Row = { id: string; state: ComponentState; code?: string; params: Record<string, number | string | null | undefined> }

const ORDER = ['api', 'database', 'store', 'worker', 'archive', 'freshness', 'backups']

/** One row per part of the service, in a fixed order. Uses `components` when the engine sends it, else works the rows out from the older fields. */
export function rowsOf(p: StatusPayload): Row[] {
  if (p.components?.length) {
    const have = new Map(p.components.map((c) => [c.id, c]))
    const known = ORDER.filter((id) => have.has(id)).map((id) => fromComponent(have.get(id)!))
    const extra = p.components.filter((c) => !ORDER.includes(c.id)).map(fromComponent)
    return [...known, ...extra]
  }
  return derive(p)
}
// backups that are switched off are a decision, not something we failed to find out
const fromComponent = (c: StatusComponent): Row => ({ id: c.id, state: c.code === 'backups_off' ? 'paused' : asState(c.state), code: c.code, params: c.params ?? {} })

function derive(p: StatusPayload): Row[] {
  const rows: Row[] = []
  rows.push({ id: 'api', state: p.api || p.database ? 'ok' : 'unknown', code: p.api ? 'api_ok' : undefined, params: { uptime_s: p.api?.uptime_s } })
  if (p.database) rows.push({ id: 'database', state: p.database.ok ? 'ok' : 'failing', code: p.database.ok ? 'db_ok' : 'db_down', params: { latency_ms: p.database.latency_ms } })
  if (p.store) rows.push({ id: 'store', state: p.store.ok ? 'ok' : 'failing', code: p.store.ok ? 'store_ok' : 'store_unreadable', params: { used_pct: p.disk?.store_pct } })
  if (p.worker) {
    const q = p.worker.queue
    const tickOld = (p.worker.tick_age_s ?? 0) > 600
    const waiting = (q?.queued ?? 0) > 0 && (q?.oldest_queued_age_s ?? 0) > 3600
    rows.push({ id: 'worker', state: tickOld || waiting ? 'degraded' : 'ok', code: tickOld ? 'worker_tick_old' : waiting ? 'worker_queue_waiting' : 'worker_ok', params: { age_s: p.worker.tick_age_s, queued: q?.queued, oldest_age_s: q?.oldest_queued_age_s } })
  }
  if (p.archive) rows.push({ id: 'archive', state: p.archive.last_run_status === 'failed' ? 'degraded' : p.archive.last_run_at ? 'ok' : 'unknown', code: p.archive.last_run_status === 'failed' ? 'archive_failed' : p.archive.last_run_at ? 'archive_ok' : 'archive_unknown', params: {} })
  if (p.sources) {
    const s = p.sources
    rows.push({ id: 'freshness', state: s.failing || s.overdue ? 'degraded' : 'ok', code: s.failing ? 'freshness_failing' : s.overdue ? 'freshness_overdue' : 'freshness_ok', params: { fresh: s.fresh, due: s.due, overdue: s.overdue, failing: s.failing, schedulable: s.schedulable } })
  }
  if (p.backups) {
    const b = p.backups
    const state = b.enabled === false ? 'paused' : b.configured === false ? 'unknown' : 'ok'
    const code = b.enabled === false ? 'backups_off' : b.configured === false ? 'backups_not_configured' : 'backups_ok'
    rows.push({ id: 'backups', state, code, params: { pg_last_ok_at: b.pg_last_ok_at, store_last_ok_at: b.store_last_ok_at } })
  }
  return rows
}

/** The parts a visitor would notice if they broke. The page works only while these answer. */
const CORE = ['api', 'database', 'store']

/** The headline state, worked out from the rows so it holds whether or not the engine sends `public_overall`. */
export function overallOf(p: StatusPayload, rows: Row[] = rowsOf(p)): Overall {
  if (rows.some((r) => CORE.includes(r.id) && r.state === 'failing') || p.public_overall === 'failing') return 'failing'
  if (rows.some((r) => r.state === 'degraded' || r.state === 'failing') || p.public_overall === 'degraded') return 'behind'
  if (!rows.length) return p.public_overall === 'ok' || p.overall === 'ok' ? 'ok' : 'unknown'
  return 'ok'
}

/** Why a source could not be read, in a word the page can explain. The engine's own error text is for operators. */
export type Cause = 'publisher' | 'changed' | 'other'
export function causeOf(error?: string | null): Cause {
  if (!error) return 'other'
  if (/codelist|validation failed|unmatched name|template_miss|expectation|not found \(template miss\)/i.test(error)) return 'changed'
  if (/not a TIFF|^fetching |HTTP (status )?[45]\d\d|timed? ?out|connect|dns|error sending request/i.test(error)) return 'publisher'
  return 'other'
}

/** The checks named in the title the monitor gives an issue: "Incident: web, v2 failing (2026-12-31 23:17 UTC)". */
export type Outage = 'website' | 'api' | 'certificate' | 'background'
export function outageOf(title: string): Outage | null {
  const names = /^Incident: (.+) failing \(.* UTC\)$/.exec(title)?.[1].split(', ')
  if (!names) return null
  return names.includes('web') ? 'website' : names.some((n) => n === 'v1' || n === 'v2') ? 'api' : names.includes('tls') ? 'certificate' : 'background'
}
/** A source that cannot be read is explained under "How fresh is the data?", so it is not repeated as an incident. */
export const isSourceIncident = (kind: string, subject: string) => kind === 'source_failing' || (kind === 'job_failed' && subject.startsWith('ingest:'))

export const openPublicIncident = (inc?: PublicIncidents | null) => !!inc?.items.some((i) => i.state === 'open')
export const hasOpenIncident = (p: StatusPayload) => (p.incidents_open ?? 0) > 0 || openPublicIncident(p.public_incidents)

/** The newest gazette's day, from whichever field the engine sent. */
export const newestGazette = (p: StatusPayload) => p.archive?.newest_issued_on ?? p.archive?.latest_gazette?.issued_on ?? null

export const ms = (iso?: string | null) => (iso ? Date.parse(iso) : NaN)
