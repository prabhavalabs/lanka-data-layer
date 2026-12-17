// Public records come exclusively from the live service.
import { keepPreviousData, queryOptions, useQuery } from '@tanstack/react-query'
import type { Trilingual } from '@/i18n/localized'
import { absoluteApiUrl, apiUrl, ApiError, getJson } from './http'

export type FileLang = 'en' | 'si' | 'ta'
export const FILE_LANGS: readonly FileLang[] = ['en', 'si', 'ta']

/** The kinds of document the archive holds: extraordinary gazettes, sections of the weekly gazette, Acts and Bills. */
export const DOC_TYPES = ['extraordinary', 'weekly', 'act', 'bill'] as const
export type DocType = (typeof DOC_TYPES)[number]
/** What the search covers: one type, or every one (`all`). */
export type TypeFilter = DocType | 'all'
/** The search covered the extraordinary gazettes only before the other types came; it still does when `type` is left out. */
export const DEFAULT_TYPE: TypeFilter = 'extraordinary'
export const isTypeFilter = (v: string | null): v is TypeFilter => v === 'all' || (DOC_TYPES as readonly string[]).includes(v ?? '')

export type GazetteFile = {
  lang: FileLang
  status: string
  pages: number | null
  bytes: number | null
  /** `github` (a release asset of the public archive), `publisher` (documents.gov.lk) or `local` (only on our server so far) */
  host: string
  /** the direct address of the copy; null while the file is only on our server */
  url: string | null
  text: 'text' | 'ocr' | 'none' | 'too_large'
  searchable: boolean
  /** the API's own same-origin address for the PDF (it redirects to `url`; 404 while there is no copy elsewhere) */
  href: string
}
export type GazettePlace = { pcode: string; level: string; name: string; name_si?: string | null; name_ta?: string | null }
export type SnippetSegment = { t: string; hit: boolean }
export type Snippet = { lang: FileLang; source?: string; page: number | null; segments: SnippetSegment[] }
export type Gazette = {
  doc_id: string
  /** extraordinary gazette, a section of the weekly gazette, an Act or a Bill */
  type: DocType
  /** `2412/08`; `28/2026` for an Act or a Bill (number and year); null for a section of the weekly gazette */
  number: string | null
  issued_on: string
  title: Trilingual
  untitled: boolean
  kind: string
  kind_label: string
  restricted: boolean
  restricted_reason: string | null
  withdrawn: boolean
  places: GazettePlace[]
  languages: FileLang[]
  files: GazetteFile[]
  matched_in: 'body' | 'title' | 'number' | 'place' | null
  snippet: Snippet | null
  cited_by: { type: string; href: string }[]
  score?: number
}
/** A file of `/v2/gazettes/{doc_id}`: the SHA-256 of the PDF and, for a gazette that is not title-only, the start of its text (plain text). */
export type GazetteFileFull = GazetteFile & { sha256?: string | null; excerpt?: string | null }
/** `GET /v2/gazettes/{doc_id}`; read through the search instead (older engine), the files carry no hash or excerpt. */
/** `cited_by`: a civic instrument uses it; `bill` / `act`: the Bill an Act came from and the Act a Bill became (matched by title and date). */
export type RelatedDoc = { rel: string; type: string; href: string; label?: string | null; doc_id?: string | null }
export type GazetteFull = Omit<Gazette, 'files' | 'matched_in' | 'snippet' | 'score'> & { files: GazetteFileFull[]; place_codes?: string[]; related?: RelatedDoc[] }
export type SearchPage = {
  total: number
  total_is_estimate: boolean
  /** restricted gazettes that this search could reach by title only */
  restricted_in_scope: number
  detected: { number: string | null; place: string | null; script: 'latn' | 'sinh' | 'taml' }
  exact: Gazette | null
  items: Gazette[]
  /** the page these items are, from 1 */
  page: number
  /** how many pages of `page_size` there are (at least 1); never more than the first 5,000 results hold */
  pages: number
  /** more results than the 5,000 that can be paged: `pages` stops there, `total` does not */
  pages_capped: boolean
  page_size: number
  next_cursor: string | null
  facets: { kind: { id: string; count: number }[]; year: { id: number; count: number }[]; language: { id: string; count: number }[]; type?: { id: DocType; count: number }[] }
  place: { input: string; units: { pcode: string; level: number; name_en: string; name_si?: string | null; name_ta?: string | null }[]; terms: string[] } | null
}
export type GazetteMeta = {
  /** the types the figures below are about (what `type` asked for) */
  types_searched?: DocType[]
  /** every type with its own count and dates, whatever `type` asked for */
  types?: { id: DocType; count: number; newest: string | null; from: string | null }[]
  total: number
  from: string
  newest: string
  updated_at: string
  kinds: { id: string; label: string; count: number; restricted: boolean; type?: DocType }[]
  text_coverage: Record<FileLang, { files: number; searchable: number; restricted_files?: number }>
  restricted_total: number
  without_files?: number
  mirrored_files: number
  files: number
}

/** A read and whether it came from the bundled sample rather than the engine. */
export type Sampled<T> = T & { sample: boolean }

export type SortId = 'best' | 'new' | 'old'
/** What the reader asked for: the URL state minus `doc`. Empty strings and arrays mean "not set". */
export type GazetteParams = { q: string; no: string; from: string; to: string; kind: string[]; type: TypeFilter; place: string; in: '' | FileLang; sort: '' | SortId }

type Raw = Record<string, string | number | undefined>

const filled = (p: GazetteParams): Raw => ({
  q: p.q.trim() || undefined,
  no: p.no.trim() || undefined,
  from: p.from || undefined,
  to: p.to || undefined,
  kind: p.kind.length ? [...p.kind].sort().join(',') : undefined,
  type: p.type === DEFAULT_TYPE ? undefined : p.type,
  place: p.place || undefined,
  in: p.in || undefined,
})

/** Results on a page of the search. */
export const PAGE_SIZE = 20
/** The engine pages the first 5,000 results of a search and no further. */
export const MAX_WINDOW = 5000

/** What an engine from before `page` leaves out, worked out from the total. */
type Unpaged = Omit<SearchPage, 'page' | 'pages' | 'pages_capped' | 'page_size'> & Partial<Pick<SearchPage, 'page' | 'pages' | 'pages_capped' | 'page_size'>>
function paged(r: Unpaged, page: number, limit: number): SearchPage {
  const all = Math.ceil(r.total / limit)
  const reach = Math.floor(MAX_WINDOW / limit)
  return { ...r, page: r.page ?? page, pages: r.pages ?? Math.min(Math.max(all, 1), reach), pages_capped: r.pages_capped ?? all > reach, page_size: r.page_size ?? limit }
}

async function readSearch(params: Raw, signal?: AbortSignal): Promise<Sampled<SearchPage>> {
  const page = Number(params.page) || 1
  const limit = Number(params.limit) || PAGE_SIZE
  const r = await getJson<Unpaged>('/v2/gazettes', params, { signal })
  return { ...paged(r, page, limit), sample: false }
}

const MINUTE = 60 * 1000
const retry = (n: number, e: unknown) => !(e instanceof ApiError && e.status < 500) && n < 1

/** The engine said there is no such page of this search (a 400 that names the last page). */
export const isNoSuchPage = (e: unknown) => e instanceof ApiError && e.status === 400 && /\bpage -?\d+:/.test(`${e.message} ${e.problem?.detail ?? ''}`)

/**
 * One page of 20, by number. `params` null (an invalid search) keeps the query off. While another page (or another
 * search) loads, the one on screen stays (`isPlaceholderData`).
 */
export const gazetteSearchQuery = (params: GazetteParams | null, page = 1, limit = PAGE_SIZE) =>
  queryOptions({
    queryKey: ['gazettes', 'search', params && [filled(params), params.sort], page, limit],
    queryFn: ({ signal }) => readSearch({ ...filled(params!), sort: params!.sort || undefined, page: page > 1 ? page : undefined, limit }, signal),
    enabled: params !== null,
    placeholderData: keepPreviousData,
    staleTime: 5 * MINUTE,
    retry,
  })

/** The newest gazette of a search: what "new since your last visit" compares against. */
export const gazetteNewestQuery = (params: GazetteParams | null, enabled: boolean) =>
  queryOptions({
    queryKey: ['gazettes', 'newest', params && filled(params)],
    queryFn: async ({ signal }) => (await readSearch({ ...filled(params!), sort: 'new', limit: 1 }, signal)).items[0]?.issued_on ?? null,
    enabled: params !== null && enabled,
    staleTime: 5 * MINUTE,
    retry: false,
  })

/** The engine answered 404 for the gazette itself (not for a route it does not have). */
const isNoSuchGazette = (e: ApiError) => /no such (gazette|document)/i.test(`${e.message} ${e.problem?.detail ?? ''}`)

/**
 * One gazette by document id (the `?doc=` of a link, and of the feed's entries), from `/v2/gazettes/{doc_id}`:
 * every file with its SHA-256, and the excerpt of an open gazette.
 */
export const gazetteDetailQuery = (docId: string) =>
  queryOptions({
    queryKey: ['gazettes', 'doc', docId],
    queryFn: async ({ signal }): Promise<{ gazette: GazetteFull | null; sample: boolean }> => {
      try {
        return { gazette: await getJson<GazetteFull>(`/v2/gazettes/${encodeURIComponent(docId)}`, {}, { signal }), sample: false }
      } catch (e) {
        if (e instanceof ApiError && e.status === 404 && isNoSuchGazette(e)) return { gazette: null, sample: false }
        throw e
      }
    },
    enabled: !!docId,
    staleTime: 30 * MINUTE,
    retry,
  })

/** The gazette of a document id with its files in full. */
export const useGazette = (docId: string, enabled = true) => useQuery({ ...gazetteDetailQuery(docId), enabled: !!docId && enabled })

/** The archive's figures for a type (the extraordinary gazettes by default); `types` in the answer always lists every type. */
export const gazetteMetaQuery = (type: TypeFilter = DEFAULT_TYPE) =>
  queryOptions({
    queryKey: ['gazettes', 'meta', type],
    queryFn: async (): Promise<Sampled<GazetteMeta>> => {
      return { ...(await getJson<GazetteMeta>('/v2/gazettes/meta', { type: type === DEFAULT_TYPE ? undefined : type })), sample: false }
    },
    staleTime: 30 * MINUTE,
    retry,
  })

export type PlaceOption = { pcode: string; level: 2 | 3; name: Trilingual }
type UnitList = { units: { pcode: string; name_en: string; name_si?: string | null; name_ta?: string | null }[] }
/** Districts and divisional secretariats, to suggest places in the reader's language (the search itself takes the p-code). */
export const gazettePlacesQuery = () =>
  queryOptions({
    queryKey: ['gazettes', 'places'],
    queryFn: async (): Promise<PlaceOption[]> => {
      const read = async (level: 2 | 3) => (await getJson<UnitList>('/v2/units', { level, limit: 2000 })).units.map((u): PlaceOption => ({ pcode: u.pcode, level, name: { en: u.name_en, si: u.name_si, ta: u.name_ta } }))
      return (await Promise.all([read(2), read(3)])).flat()
    },
    staleTime: 24 * 60 * MINUTE,
    retry: false,
  })

/* ---------------- links ---------------- */

/** The feed of a search: the same words and filters, newest 50, no `sort` (a feed is always newest first). One search is one URL. */
export function feedPath(p: GazetteParams): string {
  const qs = new URLSearchParams()
  for (const [k, v] of Object.entries(filled(p)).sort(([a], [b]) => a.localeCompare(b))) if (v !== undefined) qs.set(k, String(v))
  const s = qs.toString()
  return `/v2/gazettes/feed.atom${s ? `?${s}` : ''}`
}
/** The feed's full address, to paste into a feed reader. */
export const feedHref = (p: GazetteParams) => absoluteApiUrl(feedPath(p))
/** The QR code of a feed link (an SVG drawn by the engine, same origin). */
export const qrSrc = (p: GazetteParams) => apiUrl(`/v2/qr.svg?path=${encodeURIComponent(feedPath(p))}`)
