// Document search: `/v2/gazettes` (extraordinary and weekly gazettes, Acts and Bills; `type=` picks), `/v2/gazettes/meta`,
// the Atom feed and the QR code of a feed link.
// Shapes were read from the production API on 2026-12-04. When the engine is unreachable every read falls back to the
// bundled sample in `src/mocks/gazettes.ts` and says so through `sample`, so the page can mark it.
import { infiniteQueryOptions, keepPreviousData, queryOptions, useQuery } from '@tanstack/react-query'
import type { Trilingual } from '@/i18n/localized'
import { mockGazettes } from '@/mocks/gazettes'
import { absoluteApiUrl, apiAvailable, apiUrl, ApiProblem, getAll, getEnvelope, getJson } from './http'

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
  /** the bundled sample's own cursor (the engine names its next page in `links.next`) */
  next_cursor?: string | null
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

/** One page of a search: the results, what the whole search matched (on every page), and the link to the next page. */
export type GazettePage = Sampled<SearchPage> & { next: string | null }

const NO_FACETS: SearchPage['facets'] = { kind: [], year: [], language: [] }
/** `meta.search` of `/v2/gazettes`: how the query was read and what it covers. */
type SearchInfo = Pick<SearchPage, 'total' | 'total_is_estimate' | 'restricted_in_scope' | 'exact' | 'place'> & { detected: { number: string | null; script: SearchPage['detected']['script'] } }

/**
 * The first page of a search (`next` null), or the page `links.next` of the one before names. The engine's
 * cursor is opaque: only its own links are followed. The bundled sample pages by a cursor of its own.
 */
async function readSearch(params: Raw, next: string | null, signal?: AbortSignal): Promise<GazettePage> {
  const sampleCursor = next && !next.startsWith('/')
  if (!sampleCursor && (await apiAvailable())) {
    try {
      // `data` is the page's items; `meta.search` and `meta.facets` describe every match, `links.next` the next page
      const doc = next ? await getEnvelope<Gazette[]>(next, {}, { signal }) : await getEnvelope<Gazette[]>('/v2/gazettes', params, { signal })
      const info = (doc.meta.search ?? {}) as Partial<SearchInfo>
      return {
        total: info.total ?? doc.meta.page?.total ?? doc.data.length,
        total_is_estimate: info.total_is_estimate ?? false,
        restricted_in_scope: info.restricted_in_scope ?? 0,
        detected: { place: null, ...(info.detected ?? { number: null, script: 'latn' }) },
        exact: info.exact ?? null,
        place: info.place ?? null,
        facets: (doc.meta.facets as SearchPage['facets'] | undefined) ?? NO_FACETS,
        items: doc.data,
        sample: false,
        next: doc.links.next ?? null,
      }
    } catch (e) {
      if (e instanceof ApiProblem || (e instanceof DOMException && e.name === 'AbortError')) throw e
      // the network failed after the probe said yes: fall through to the sample
    }
  }
  const r = await mockGazettes.search({ ...params, cursor: (sampleCursor && next) || undefined })
  return { ...r, sample: true, next: r.next_cursor ?? null }
}

const MINUTE = 60 * 1000
const retry = (n: number, e: unknown) => !(e instanceof ApiProblem && e.status < 500) && n < 1

/**
 * A search, 20 results at a time: the first page, then "more" follows `links.next`. `params` null (an invalid search)
 * keeps the query off. While another search loads, the one on screen stays (`isPlaceholderData`).
 */
export const gazetteSearchQuery = (params: GazetteParams | null, limit = PAGE_SIZE) =>
  infiniteQueryOptions({
    queryKey: ['gazettes', 'search', params && [filled(params), params.sort], limit],
    queryFn: ({ signal, pageParam }) => readSearch({ ...filled(params!), sort: params!.sort || undefined, limit }, pageParam, signal),
    initialPageParam: null as string | null,
    getNextPageParam: (last) => last.next,
    enabled: params !== null,
    placeholderData: keepPreviousData,
    staleTime: 5 * MINUTE,
    retry,
  })

/** The newest gazette of a search: what "new since your last visit" compares against. */
export const gazetteNewestQuery = (params: GazetteParams | null, enabled: boolean) =>
  queryOptions({
    queryKey: ['gazettes', 'newest', params && filled(params)],
    queryFn: async ({ signal }) => (await readSearch({ ...filled(params!), sort: 'new', limit: 1 }, null, signal)).items[0]?.issued_on ?? null,
    enabled: params !== null && enabled,
    staleTime: 5 * MINUTE,
    retry: false,
  })

/** The engine answered 404 for the gazette itself (not for a route it does not have). */
const isNoSuchGazette = (e: ApiProblem) => /no such (gazette|document)/i.test(`${e.message} ${e.problem?.detail ?? ''}`)

/**
 * One gazette by document id (the `?doc=` of a link, and of the feed's entries), from `/v2/gazettes/{doc_id}`:
 * every file with its SHA-256, and the excerpt of an open gazette. An engine without that route (404 on the route)
 * is read through the search instead, which has the same facts minus the hash and the excerpt; with no engine at all
 * the bundled sample answers and `sample` says so.
 */
export const gazetteDetailQuery = (docId: string) =>
  queryOptions({
    queryKey: ['gazettes', 'doc', docId],
    queryFn: async ({ signal }): Promise<{ gazette: GazetteFull | null; sample: boolean }> => {
      if (await apiAvailable()) {
        try {
          return { gazette: await getJson<GazetteFull>(`/v2/gazettes/${encodeURIComponent(docId)}`, {}, { signal }), sample: false }
        } catch (e) {
          if (e instanceof DOMException && e.name === 'AbortError') throw e
          if (e instanceof ApiProblem) {
            if (e.status === 404 && isNoSuchGazette(e)) return { gazette: null, sample: false }
            if (e.status !== 404) throw e
          }
          // no such route on this engine, or the network failed after the probe said yes: the search below
        }
      }
      const page = await readSearch({ no: docId, type: 'all', limit: 1 }, null, signal)
      const hit = [page.exact, ...page.items].find((g) => g?.doc_id === docId) ?? null
      if (!hit) return { gazette: null, sample: page.sample }
      const gazette: GazetteFull = {
        doc_id: hit.doc_id,
        type: hit.type,
        number: hit.number,
        issued_on: hit.issued_on,
        title: hit.title,
        untitled: hit.untitled,
        kind: hit.kind,
        kind_label: hit.kind_label,
        restricted: hit.restricted,
        restricted_reason: hit.restricted_reason,
        withdrawn: hit.withdrawn,
        places: hit.places,
        languages: hit.languages,
        cited_by: hit.cited_by,
        files: page.sample ? await mockGazettes.filesOf(hit.doc_id, hit.files) : hit.files,
      }
      return { gazette, sample: page.sample }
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
      if (await apiAvailable()) {
        try {
          return { ...(await getJson<GazetteMeta>('/v2/gazettes/meta', { type: type === DEFAULT_TYPE ? undefined : type })), sample: false }
        } catch (e) {
          if (e instanceof ApiProblem) throw e
        }
      }
      return { ...mockGazettes.meta(), sample: true }
    },
    staleTime: 30 * MINUTE,
    retry,
  })

export type PlaceOption = { pcode: string; level: 2 | 3; name: Trilingual }
type Unit = { pcode: string; name_en: string; name_si?: string | null; name_ta?: string | null }
/** Districts and divisional secretariats, to suggest places in the reader's language (the search itself takes the p-code). */
export const gazettePlacesQuery = () =>
  queryOptions({
    queryKey: ['gazettes', 'places'],
    queryFn: async (): Promise<PlaceOption[]> => {
      if (await apiAvailable()) {
        try {
          const read = async (level: 2 | 3) => (await getAll<Unit>('/v2/units', { level, limit: 2000 })).items.map((u): PlaceOption => ({ pcode: u.pcode, level, name: { en: u.name_en, si: u.name_si, ta: u.name_ta } }))
          return [...(await read(2)), ...(await read(3))]
        } catch {
          /* the sample list below */
        }
      }
      return mockGazettes.places()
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
