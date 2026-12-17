import { useQuery } from '@tanstack/react-query'
import { useEffect, useMemo, useState } from 'react'
import type { Era, Holder, Offices } from '../civic'
import type { Gazette } from '../gazettes'
import { getAll, getJson } from '../http'
import type { SearchHit } from '../types'
import { units } from './names'
import { datasetMeta } from './series'
import { useLang } from '@/i18n'
import { pickLocalized, unitNames } from '@/i18n/localized'
import { NUMBER_RE, tidyNumber } from '@/features/gazettes/state'
import { tokenFilter } from '@/components/ui/combobox'

type Entry = { id: string; published: boolean; title: string; indicator_count: number }
/** A candidate of `GET /v2/lookup?suggest=1`: a unit (p-code) or a postal code's point. */
type Suggestion = { kind: 'coordinate' | 'postal' | 'pcode' | 'name'; pcode: string | null; label: string | null; sublabel: string | null; postal_code: string | null; place: string | null; lat: number | null; lon: number | null }
type OfficeList = Offices & { speaker?: Holder; cabinet: { holder: Holder | null }[] }

const cache = { staleTime: 3600_000, retry: false } as const
// every published dataset: `/v2/datasets` lists the published ones by default, a page at a time
const catalogue = async () => (await getAll<Entry>('/v2/datasets', { limit: 500 })).items.filter(d => d.published !== false)

// Reuse the dataset page cache. Only fetch records that actually have indicators,
// after a search starts, with at most three outstanding requests.
async function indicators(entries: Entry[], signal: AbortSignal) {
  const queue = entries.filter(d => d.indicator_count > 0)
  const hits: SearchHit[] = []
  async function read() {
    while (!signal.aborted) {
      const entry = queue.shift()
      if (!entry) return
      const record = await datasetMeta(entry.id).catch(() => null)
      for (const i of record?.indicators ?? []) {
        hits.push({ kind: 'indicator', id: i.id, title: i.label, subtitle: entry.title,
          href: `/data/${entry.id}?indicator=${encodeURIComponent(i.id)}#chart` })
      }
    }
  }
  await Promise.all([read(), read(), read()])
  return hits.sort((a, b) => a.title.localeCompare(b.title))
}

async function people() {
  const [offices, eras] = await Promise.all([getJson<OfficeList>('/v2/civic/offices'), getAll<Era>('/v2/civic/eras').then((r) => r.items)])
  const holders = [offices.president, offices.prime_minister, offices.speaker, ...offices.cabinet.map(c => c.holder),
    ...offices.deputy_ministers, ...offices.state_ministers, ...offices.secretaries, ...eras.flatMap(e => [e.president, e.prime_minister])]
  const unique = new Map<string, SearchHit>()
  for (const h of holders) {
    if (!h || unique.has(h.person_key)) continue
    unique.set(h.person_key, { kind: 'person', id: h.person_key, title: h.name,
      subtitle: 'title_printed' in h && typeof h.title_printed === 'string' ? h.title_printed : h.short_name, href: '/people/' + h.person_key })
  }
  return [...unique.values()]
}

export function useSearch(text: string) {
  const lang = useLang()
  const q = text.trim()
  const [term, setTerm] = useState('')
  useEffect(() => {
    const timer = setTimeout(() => setTerm(q), 200)
    return () => clearTimeout(timer)
  }, [q])
  const enabled = q.length >= 2 && term === q
  const datasets = useQuery({ ...cache, queryKey: ['published'], queryFn: catalogue, enabled })
  const measures = useQuery({ ...cache, queryKey: ['published-indicators'], queryFn: ({ signal }) => indicators(datasets.data!, signal), enabled: !!datasets.data && q.length >= 2 })
  const officials = useQuery({ ...cache, queryKey: ['officials'], queryFn: people, enabled })
  const areas = useQuery({ ...cache, queryKey: ['area-index'], queryFn: async () => (await Promise.all([1, 2, 3].map(l => units(l)))).flat(), enabled })
  const places = useQuery({ ...cache, queryKey: ['lookup', q, lang], enabled: enabled && q.length <= 100,
    queryFn: ({ signal }) => getJson<Suggestion[]>('/v2/lookup', { q, suggest: 1, lang }, { signal }) })
  const number = NUMBER_RE.test(q)
  const docs = useQuery({ ...cache, queryKey: ['document-search', q], enabled: enabled && q.length >= 3 && q.split(/\s+/).length <= 12,
    // `data` is the page's gazettes (ADR 0030); what the search matched is in `meta.search`
    queryFn: ({ signal }) => getJson<Gazette[]>('/v2/gazettes', { type: 'all', limit: 4, ...(number ? { no: tidyNumber(q) } : { q }) }, { signal }) })
  const hits = useMemo(() => {
    if (q.length < 2) return []
    const result = new Map<string, SearchHit>()
    const add = (hit: SearchHit) => result.set(hit.href, hit)
    for (const p of places.data ?? []) {
      // a postal code is a point; anything else names the unit it resolved to
      const area = p.kind !== 'postal' && p.pcode
      if (!area && !(Number.isFinite(p.lon) && Number.isFinite(p.lat))) continue
      const id = area || `${p.postal_code ?? ''}${p.place ?? ''}`
      add({ kind: area ? 'area' : 'place', id: p.kind + id, title: p.label ?? id, subtitle: p.sublabel ?? '', code: area || undefined,
        href: area ? '/area/' + area : `/explore?v=${p.lon},${p.lat},14` })
    }
    for (const a of areas.data ?? []) {
      if (!tokenFilter(a.name_en, q, [a.pcode, a.name_si ?? '', a.name_ta ?? ''])) continue
      add({ kind: 'area', title: pickLocalized(unitNames(a), lang).text, subtitle: [a.name_en, a.name_si, a.name_ta].filter(Boolean).join(' · '),
        id: a.pcode, code: a.pcode, href: '/area/' + a.pcode })
    }
    for (const d of datasets.data ?? []) {
      if (tokenFilter(d.title, q, [d.id])) add({ kind: 'dataset', id: d.id, title: d.title, subtitle: d.id, href: '/data/' + d.id })
    }
    for (const list of [measures.data, officials.data]) {
      for (const h of list ?? []) if (tokenFilter(h.title, q, [h.id, h.subtitle])) add(h)
    }
    for (const d of docs.data ?? []) add({ kind: 'document', id: d.doc_id,
      title: pickLocalized(d.title, lang).text || d.number || d.doc_id, subtitle: [d.number, d.issued_on].filter(Boolean).join(' · '),
      href: '/gazettes?doc=' + encodeURIComponent(d.doc_id) })
    return [...result.values()].sort((a, b) => Number(b.id.toLowerCase() === q.toLowerCase()) - Number(a.id.toLowerCase() === q.toLowerCase()))
  }, [q, lang, areas.data, datasets.data, measures.data, officials.data, places.data, docs.data])
  const busy = q.length >= 2 && (!enabled || [areas, datasets, measures, officials, places, docs].some(r => r.isFetching))
  return { hits, busy }
}
