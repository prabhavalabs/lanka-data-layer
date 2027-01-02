// The public status payload: `GET /v2/status` (plus `/v2/status/sources`, `/v2/status/incidents`, `/v2/status/outages`).
// Every field the page needs beyond the original payload is optional; each block has a fallback when it is absent (design spec 2, 4.6).
import { queryOptions } from '@tanstack/react-query'
import { getJson } from './http'

export type ComponentState = 'ok' | 'degraded' | 'failing' | 'unknown' | 'paused'
export type ComponentId = 'api' | 'database' | 'store' | 'worker' | 'archive' | 'freshness' | 'backups'

export type StatusComponent = {
  id: ComponentId | (string & {})
  state: ComponentState | (string & {})
  /** stable code for the sentence: the page owns the words */
  code?: string
  params?: Record<string, number | string | null | undefined>
  since?: string
}
export type StatusReason = { component?: string; code?: string; params?: Record<string, unknown>; text?: string } | string

export type ArchiveDay = { date: string; status: 'added' | 'no_change' | 'failed' | 'not_run' | (string & {}); added?: number }
export type StatusArchive = {
  collection?: string
  last_run_at?: string | null
  last_run_status?: 'succeeded' | 'no_change' | 'failed' | 'running' | null
  last_success_at?: string | null
  next_run_at?: string | null
  added_last_run?: number | null
  documents?: number | null
  newest_issued_on?: string | null
  files?: number | null
  files_mirrored?: number | null
  files_pending?: number | null
  files_failed?: number | null
  /** 'off' when the last run skipped the GitHub mirror (no token on this deployment). */
  mirror?: 'on' | 'off' | null
  days?: ArchiveDay[]
  latest_gazette?: { number?: string; issued_on?: string } | null
}

export type PublicIncident = {
  number: number
  title: string
  state: 'open' | 'resolved' | (string & {})
  opened_at: string
  resolved_at?: string | null
  components?: string[]
  summary?: string
  url: string
}
export type PublicIncidents = { items: PublicIncident[]; source: 'github' | 'unavailable' | (string & {}); synced_at: string | null; url: string }

export type StatusSources = { fresh: number; due: number; overdue: number; failing: number; in_review: number; paused: number; never_run: number; expected_missing?: number; retired?: number; schedulable: number }

export type StatusPayload = {
  overall?: 'ok' | 'degraded' | 'failing' | (string & {})
  public_overall?: 'ok' | 'degraded' | 'failing' | (string & {})
  generated_at: string
  reasons?: StatusReason[]
  components?: StatusComponent[]
  api?: { uptime_s?: number; engine_version?: string; git_rev?: string }
  database?: { ok: boolean; latency_ms?: number }
  store?: { ok: boolean; free_pct?: number }
  archive?: StatusArchive
  freshness?: { oldest_overdue_source?: string | null; oldest_overdue_age_s?: number | null }
  sources?: StatusSources
  incidents_open?: number
  disk?: { store_pct?: number | null; pg_bytes?: number | null; pg_pct?: number | null }
  backups?: { enabled?: boolean; configured?: boolean; pg_last_ok_at?: string | null; store_last_ok_at?: string | null; drill_last_ok_at?: string | null }
  worker?: { last_tick_at?: string | null; tick_age_s?: number | null; standby?: number; queue?: { queued?: number; waiting?: number; running?: number; oldest_queued_age_s?: number | null } }
  release?: { data_version?: string | null; cut_at?: string | null; age_h?: number | null; approved_pending?: number }
  version?: { data_version?: string | null; engine_version?: string | null; git_rev?: string | null }
  public_incidents?: PublicIncidents
}

export type SourceRow = {
  source_id: string
  state: 'fresh' | 'due' | 'overdue' | 'failing' | 'in_review' | 'paused' | 'never_run' | (string & {})
  cadence?: string | null
  schedulable?: boolean
  paused?: boolean
  check_every_s?: number | null
  last_success_at?: string | null
  last_run?: { status?: string; at?: string | null; error?: string | null } | null
  next_check_at?: string | null
}

export type AutoIncident = { id: number; kind: string; subject: string; opened_at: string; last_seen_at?: string; closed_at: string | null }

/** One request: the page refetches it every minute; the footer pill reads the same cache entry. */
export const statusQuery = () =>
  queryOptions({
    queryKey: ['status-page'],
    queryFn: async ({ signal }): Promise<StatusPayload> => {
      if (import.meta.env.DEV) {
        const m = new URLSearchParams(location.search).get('status')
        if (m) return (await import('@/mocks/status')).mockStatus(m)
      }
      return getJson<StatusPayload>('/v2/status', {}, { signal })
    },
    staleTime: 5 * 60 * 1000,
    retry: 0,
  })

export const statusSourcesQuery = (enabled: boolean) =>
  queryOptions({ queryKey: ['status-sources'], queryFn: ({ signal }) => getJson<SourceRow[]>('/v2/status/sources', {}, { signal }), staleTime: 60_000, enabled, retry: 0 })

/** Title and publisher of every source, by id (the list behind the credits page), loaded only when sources are named. */
export const sourceNamesQuery = (enabled: boolean) =>
  queryOptions({
    queryKey: ['source-names'],
    queryFn: async () => new Map((await import('@/data/credits.generated.json')).default.sources.map((s) => [s.id, { title: s.title, publisher: s.publisher }])),
    staleTime: Infinity,
    enabled,
  })

export const autoIncidentsQuery = () =>
  queryOptions({ queryKey: ['status-incidents'], queryFn: ({ signal }) => getJson<AutoIncident[]>('/v2/status/incidents', {}, { signal }), staleTime: 60_000, retry: 0 })

/** The public list on its own endpoint, tried only when `/v2/status` carries no `public_incidents`. */
export const outagesQuery = (enabled: boolean) =>
  queryOptions({ queryKey: ['status-outages'], queryFn: ({ signal }) => getJson<PublicIncidents>('/v2/status/outages', {}, { signal }), staleTime: 60_000, enabled, retry: 0 })
