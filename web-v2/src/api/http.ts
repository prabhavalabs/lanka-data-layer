// Transport to the Lanka Data Layer API (the Rust engine): the public plane `/v2` and the app plane `/app/v1`.
//
// `VITE_API_BASE` is the origin the API lives on; empty (the default) means the page's own origin, which the
// Vite dev server proxies to the engine. The engine hands back relative paths (tile templates, analysis
// output `href`s) and absolute URLs built from its public base or the request's own host (TileJSON), so a
// relative path is prefixed with `API_BASE` and an absolute URL is used as it is.

import { PROBLEMS, type ProblemCode } from '@/data/api-problems.generated'

export const API_BASE = ((import.meta.env.VITE_API_BASE as string | undefined) ?? '').replace(/\/+$/, '')

export type Attribution = { source_id: string; publisher: string; text: string; licence: string; licence_url?: string; licence_status: 'open' | 'attribution' | 'permission_unclear' | 'restricted'; redistribution: string }

/* ---------------- the response contract (ADR 0030): `{data, meta, links}` ---------------- */

export type SourceRef = { id: string; publisher: string; title: string; url: string; licence?: string | null; attribution?: string | null }
export type LicenceRef = { id: string; status: string; url?: string | null; attribution: string }
export type PageMeta = { limit: number; returned: number; total?: number | null; next_cursor?: string | null }
export type Meta = {
  request_id: string
  contract_version: number
  data_version: string | null
  dataset_versions: { dataset: string; dsv: string; vintage?: string | null }[]
  /** attribution for every source the response touched (was `meta.source`) */
  sources: SourceRef[]
  licences: LicenceRef[]
  /** collections only */
  page?: PageMeta | null
  /** additive, endpoint-specific members (`meta.facets` and `meta.search` of `/v2/gazettes`, …) */
  [member: string]: unknown
}
/** A suggested follow-up call (was `meta.next`). */
export type RelatedLink = { rel: string; href: string; title?: string | null }
export type Links = { self: string; first?: string | null; next?: string | null; related: RelatedLink[] }
/** A success document. `data` is an array exactly when the operation is a collection. */
export type Doc<T> = { data: T; meta: Meta; links: Links }

const EMPTY_META: Meta = { request_id: '', contract_version: 3, data_version: null, dataset_versions: [], sources: [], licences: [] }

/* ---------------- errors: RFC 9457 problem documents ---------------- */

/** The stable codes clients branch on (ADR 0030 §4.1); the list is generated from the OpenAPI document. */
export type { ProblemCode }

/** One bad input of a 400 (or the bulk alternative of a 413), with its code-specific members. */
export type ProblemItem = { parameter?: string | null; message: string; valid?: string[]; did_you_mean?: string | null; [k: string]: unknown }
export type Problem = {
  type: string
  title: string
  status: number
  detail: string
  instance?: string
  code: ProblemCode
  request_id?: string
  data_version?: string | null
  errors?: ProblemItem[]
  /** extension members named in the code's documentation (`earliest`, …) */
  [k: string]: unknown
}

/** The code a response without a problem document (a proxy's page, a dropped connection) stands for. */
function codeForStatus(status: number): ProblemCode {
  if (status === 404) return 'not_found'
  if (status === 405) return 'method_not_allowed'
  if (status === 406) return 'not_acceptable'
  if (status === 410) return 'withdrawn'
  if (status === 413) return 'result_too_large'
  if (status === 415) return 'unsupported_media_type'
  if (status === 429) return 'rate_limited'
  if (status === 503 || status === 502) return 'unavailable'
  if (status === 504) return 'timeout'
  if (status >= 500) return 'internal_error'
  return 'invalid_parameter'
}

/** A failed API call: the problem document, typed. UI code branches on `code`, and shows `requestId` so users can report it. */
export class ApiProblem extends Error {
  readonly problem: Problem
  constructor(
    problem: Problem,
    readonly retryAfterHeader: number | null = null,
    /** true when the response carried no problem document (a proxy's page, a route the engine does not have yet) */
    readonly bare = false,
  ) {
    super(problem.detail || problem.title)
    this.name = 'ApiProblem'
    this.problem = problem
  }
  get status(): number {
    return this.problem.status
  }
  get code(): ProblemCode {
    return this.problem.code
  }
  get title(): string {
    return this.problem.title
  }
  get detail(): string {
    return this.problem.detail
  }
  /** the `X-Request-Id` of the failed call, for an error report */
  get requestId(): string | null {
    return this.problem.request_id || null
  }
  get errors(): ProblemItem[] {
    return this.problem.errors ?? []
  }
  /** an extension member: on the problem itself, else on the first `errors[]` entry that has it */
  member<T = unknown>(key: string): T | undefined {
    if (this.problem[key] !== undefined) return this.problem[key] as T
    for (const e of this.errors) if (e[key] !== undefined) return e[key] as T
    return undefined
  }
  /** seconds to wait before retrying, for a 429 or a 503 */
  get retryAfter(): number | null {
    return this.retryAfterHeader ?? this.member<number>('retry_after_s') ?? null
  }
  /** periods that do have data, when the request asked for one that doesn't */
  get availablePeriods(): string[] | null {
    const v = this.member<string[]>('available_periods')
    if (Array.isArray(v) && v.length) return v
    const near = this.member<string>('nearest_available_period')
    return near ? [near] : null
  }
  /** the `errors[]` messages, with the parameter they are about, as one line */
  get summary(): string {
    return this.errors.map((e) => (e.parameter ? `${e.parameter}: ${e.message}` : e.message)).join('; ') || this.message
  }
}
/** A problem made on this side (the bundled sample data refusing a request the way the API would). */
export function localProblem(code: ProblemCode, detail: string, extensions: Record<string, unknown> = {}): ApiProblem {
  const status = PROBLEMS.find((p) => p.code === code)?.status ?? 400
  return new ApiProblem({ type: `/developers/errors#${code}`, title: code.replace(/_/g, ' '), status, detail, code, ...extensions })
}

/** The request id of a failed call, when there is one: error states show it so a user can report the failure. */
export const requestIdOf = (e: unknown): string | null => (e instanceof ApiProblem ? e.requestId : null)

const ABSOLUTE = /^https?:\/\//
/** A path of the API on `API_BASE`; an absolute URL the engine built is already reachable and passes through. */
export const apiUrl = (pathOrUrl: string): string => (ABSOLUTE.test(pathOrUrl) ? pathOrUrl : `${API_BASE}${pathOrUrl.startsWith('/') ? '' : '/'}${pathOrUrl}`)
/** The same, absolute: MapLibre fetches tiles from a worker, which has no page URL to resolve a relative template against. */
export const absoluteApiUrl = (pathOrUrl: string) => {
  const url = apiUrl(pathOrUrl)
  return ABSOLUTE.test(url) ? url : `${window.location.origin}${url}`
}

type Params = Record<string, string | number | boolean | undefined | null>
const query = (path: string, params: Params) => {
  const qs = new URLSearchParams()
  for (const [k, v] of Object.entries(params)) if (v !== undefined && v !== null && v !== '') qs.set(k, String(v))
  const s = qs.toString()
  return s ? `${path.includes('?') ? '&' : '?'}${s}` : ''
}

/** The problem document of a failed response, or one made from its status when the body is not one. */
async function problemOf(res: Response): Promise<ApiProblem> {
  let body: Partial<Problem> | null = null
  try {
    body = (await res.json()) as Partial<Problem>
  } catch {
    /* not JSON */
  }
  const retry = Number(res.headers.get('retry-after'))
  const requestId = res.headers.get('x-request-id') ?? undefined
  const code = typeof body?.code === 'string' ? body.code : codeForStatus(res.status)
  const problem: Problem = {
    ...(body ?? {}),
    type: body?.type ?? `/developers/errors#${code}`,
    title: body?.title ?? res.statusText ?? String(res.status),
    status: body?.status ?? res.status,
    detail: body?.detail ?? `${res.status} ${res.statusText}`.trim(),
    code,
    request_id: body?.request_id ?? requestId,
  }
  return new ApiProblem(problem, Number.isFinite(retry) && retry > 0 ? retry : null, typeof body?.code !== 'string')
}

async function parse<T>(res: Response): Promise<Doc<T>> {
  if (!res.ok) throw await problemOf(res)
  const body = (await res.json()) as Partial<Doc<T>>
  return { data: body.data as T, meta: { ...EMPTY_META, ...(body.meta ?? {}) }, links: { self: '', related: [], ...(body.links ?? {}) } }
}

/** GET a `/v2` (or `/app/v1`) resource: the whole document, `{data, meta, links}`. */
export async function getEnvelope<T>(path: string, params: Params = {}, init: RequestInit = {}): Promise<Doc<T>> {
  const app = path.startsWith('/app/')
  const res = await fetch(apiUrl(path) + query(path, params), { credentials: app ? 'include' : 'omit', ...init })
  return parse<T>(res)
}
/** GET a resource's `data`. */
export const getJson = async <T>(path: string, params: Params = {}, init: RequestInit = {}): Promise<T> => (await getEnvelope<T>(path, params, init)).data

/**
 * Every item of a collection: the first page, then `links.next` until it is null (clients never build cursors).
 * `max` stops early once that many items are in.
 */
export async function getAll<T>(path: string, params: Params = {}, opts: { init?: RequestInit; max?: number; key?: string } = {}): Promise<{ items: T[]; meta: Meta }> {
  const { init = {}, max = Infinity, key } = opts
  let doc = await getEnvelope<unknown>(path, params, init)
  const items: T[] = [...asItems<T>(doc.data, key)]
  const meta = doc.meta
  while (doc.links.next && items.length < max) {
    doc = await getEnvelope<unknown>(doc.links.next, {}, init)
    items.push(...asItems<T>(doc.data, key))
  }
  return { items, meta }
}
/** A collection's items: `data` itself, or (a resource that holds them, like `/v2/lookup`) its `key` member. */
export function asItems<T>(data: unknown, key?: string): T[] {
  if (Array.isArray(data)) return data as T[]
  if (key && data && typeof data === 'object' && Array.isArray((data as Record<string, unknown>)[key])) return (data as Record<string, unknown>)[key] as T[]
  return []
}

/**
 * Every feature of a bare GeoJSON collection (`format=geojson`): the first page, then each page the `Link: rel="next"`
 * header names, up to `max` features.
 */
export async function getAllFeatures<F>(pathOrUrl: string, opts: { max?: number; onPage?: (n: number) => void } = {}): Promise<F[]> {
  const { max = 200_000, onPage } = opts
  const out: F[] = []
  let next: string | null = pathOrUrl
  while (next && out.length < max) {
    const res = await getBytes(next)
    out.push(...(((await res.json()) as { features?: F[] }).features ?? []))
    next = nextLink(res)
    onPage?.(out.length)
  }
  return out
}

/** POST JSON. `POST /v2/analyses` answers 201 (computed now) or 200 (already stored) with the result in `data` and its `Location`. */
export async function postJson<T>(path: string, body: unknown, init: RequestInit = {}): Promise<Doc<T> & { status: number }> {
  const app = path.startsWith('/app/')
  const res = await fetch(apiUrl(path), { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body), credentials: app ? 'include' : 'omit', ...init })
  const out = await parse<T>(res)
  return { ...out, status: res.status }
}

/** The `rel="next"` target of a response's `Link` header (RFC 8288): how a non-JSON page (bare GeoJSON, CSV) names the next one. */
export function nextLink(res: Response): string | null {
  for (const part of (res.headers.get('link') ?? '').split(/,(?=\s*<)/)) {
    const m = /<([^>]+)>\s*;(.*)$/.exec(part.trim())
    if (m && /\brel="?next"?/.test(m[2])) return m[1]
  }
  return null
}

/** Raw bytes (value tiles, Arrow, bare GeoJSON); a failure is the problem document it carries. */
export async function getBytes(pathOrUrl: string, signal?: AbortSignal): Promise<Response> {
  const res = await fetch(apiUrl(pathOrUrl), { credentials: 'omit', signal })
  if (!res.ok && res.status !== 204) throw await problemOf(res)
  return res
}

/* ---------------- is the API there at all ---------------- */
let probe: Promise<boolean> | null = null
let failedAt = 0
/**
 * One cheap request: when the engine is unreachable every reader falls back to the bundled sample data. A yes
 * holds for the page's life; a no only for a few seconds, so one slow answer (the engine busy rebuilding, say)
 * does not leave the whole page on sample data until a reload.
 */
export function apiAvailable(): Promise<boolean> {
  if (probe && failedAt && Date.now() - failedAt > 5000) probe = null
  probe ??= fetch(apiUrl('/v2/health'), { credentials: 'omit', signal: AbortSignal.timeout(8000) })
    .then((r) => r.ok)
    .catch(() => false)
    .then((ok) => {
      failedAt = ok ? 0 : Date.now()
      return ok
    })
  return probe
}
