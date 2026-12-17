// The gazette search's URL state, in one hook. Nothing else reads `useSearchParams` for this page.
// ?q= words, ?no= gazette number, ?from= ?to= dates, ?kind= comma list, ?type= extraordinary (the default, left out),
// weekly, act, bill or all, ?place= p-code, ?in= text language, ?sort=, ?doc= the open
// document. Results are paged by the API's cursors ("show more"), which are not part of the address.
import { useCallback, useMemo } from 'react'
import { useSearchParams } from 'react-router'
import { DEFAULT_TYPE, isTypeFilter, type FileLang, type GazetteParams, type SortId, type TypeFilter } from '@/api/gazettes'
import { isKind } from './kinds'

export type GazettePatch = Partial<{ q: string; no: string; from: string; to: string; kind: string[]; type: TypeFilter; place: string; in: '' | FileLang; sort: '' | SortId; doc: string }>

const DAY = /^\d{4}-\d{2}-\d{2}$/
/** "2412/08", "2412-08" and "2412 / 08" are gazette numbers, "28/2026" an Act's or a Bill's (a bare "2412" is a word). */
export const NUMBER_RE = /^(\d{3,4}\s*[/-]\s*\d{1,3}|\d{1,3}\s*\/\s*\d{4})$/
export const tidyNumber = (s: string) => s.trim().replace(/\s*[/-]\s*/, '/')
export const MAX_WORDS = 12
export const MAX_CHARS = 200
export const SINHALA = /[\u0D80-\u0DFF]/
export const TAMIL = /[\u0B80-\u0BFF]/

const wordsOf = (q: string) => q.trim().split(/\s+/).filter(Boolean).length

export function useGazetteSearch() {
  const [params, setParams] = useSearchParams()
  const raw = params.toString()
  const state = useMemo(() => {
    const p = new URLSearchParams(raw)
    const day = (k: string) => (DAY.test(p.get(k) ?? '') ? (p.get(k) as string) : '')
    const q = (p.get('q') ?? '').slice(0, 400)
    const in_ = p.get('in')
    const sort = p.get('sort')
    const typeRaw = p.get('type')
    const search: GazetteParams = {
      q,
      no: (p.get('no') ?? '').slice(0, 24),
      from: day('from'),
      to: day('to'),
      kind: (p.get('kind') ?? '').split(',').filter(isKind),
      type: isTypeFilter(typeRaw) ? typeRaw : DEFAULT_TYPE,
      place: /^[A-Za-z0-9]{2,12}$/.test(p.get('place') ?? '') ? (p.get('place') as string) : '',
      in: in_ === 'en' || in_ === 'si' || in_ === 'ta' ? in_ : '',
      sort: sort === 'new' || sort === 'old' || (sort === 'best' && q.trim()) ? (sort as SortId) : '',
    }
    const filters = (search.kind.length ? 1 : 0) + (search.from || search.to ? 1 : 0) + (search.place ? 1 : 0) + (search.in ? 1 : 0)
    const invertedDates = !!search.from && !!search.to && search.from > search.to
    const tooLong = wordsOf(q) > MAX_WORDS || q.length > MAX_CHARS
    const typed = search.type !== DEFAULT_TYPE
    const searching = !!(search.q.trim() || search.no || filters || typed)
    return {
      search,
      doc: p.get('doc') ?? '',
      /** how many of the filters (kind, dates, place, language) are on; type is tracked separately */
      filters,
      /** a type other than the extraordinary gazettes is chosen */
      typed,
      invertedDates,
      tooLong,
      /** a search to run, or a plain list of the newest gazettes */
      searching,
      /** the search the API can be asked: null while the dates are inverted or the words are too many */
      valid: invertedDates || tooLong ? null : search,
      /** the order in use: the URL's, else best match for words and newest otherwise */
      sort: (search.sort || (search.q.trim() ? 'best' : 'new')) as SortId,
    }
  }, [raw])

  const set = useCallback(
    (patch: GazettePatch, opts: { push?: boolean } = {}) =>
      setParams(
        (prev) => {
          const next = new URLSearchParams(prev)
          for (const [k, v] of Object.entries(patch)) {
            const s = Array.isArray(v) ? v.join(',') : k === 'type' && v === DEFAULT_TYPE ? '' : String(v ?? '')
            if (s) next.set(k, s)
            else next.delete(k)
          }
          // an address from before cursor paging: the page number means nothing now
          next.delete('page')
          return next
        },
        { replace: !opts.push },
      ),
    [setParams],
  )
  /** Every search field cleared (the page language and `doc` stay). */
  const clear = useCallback(() => set({ type: DEFAULT_TYPE, q: '', no: '', from: '', to: '', kind: [], place: '', in: '', sort: '' }, { push: true }), [set])
  return { ...state, set, clear }
}
