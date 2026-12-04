// SAMPLE DATA for the gazette search, used while the engine is not reachable. Real gazette numbers, dates and titles
// (a dozen rows read from the production archive on 2026-12-04); the excerpts are short passages of the printed text.
// `src/api/gazettes.ts` flags everything this file returns as `sample`, and the page marks it.
import { ApiError } from '@/api/http'
import type { FileLang, Gazette, GazetteFile, GazetteFileFull, GazetteMeta, PlaceOption, SearchPage, Snippet } from '@/api/gazettes'

const GH = 'https://github.com/lanka-data-layer/archive-gazettes/releases/download'
const file = (id: string, lang: FileLang, pages: number, bytes: number, host: 'github' | 'local' = 'github', month = '2026-11'): GazetteFile => ({
  lang,
  status: 'ok',
  pages,
  bytes,
  host,
  url: host === 'github' ? `${GH}/gazettes-${month}-${lang}/${id}_${lang}.pdf` : null,
  text: 'text',
  searchable: true,
  href: `/v2/documents/${id}/${lang}.pdf`,
})

type Row = Omit<Gazette, 'type' | 'number' | 'doc_id' | 'languages' | 'matched_in' | 'snippet' | 'cited_by' | 'withdrawn' | 'untitled' | 'kind_label' | 'restricted' | 'restricted_reason' | 'title' | 'places'> & {
  number: string
  title: string
  places?: Gazette['places']
  body?: string
  cited?: boolean
}
const KIND_LABEL: Record<string, string> = {
  appointments: 'Appointments and ministerial functions',
  regulations: 'Regulations, rules and orders',
  elections: 'Elections',
  other: 'Other notices',
  land_acquisition: 'Land acquisition',
  land_title_settlement: 'Land title settlement',
}
const matara = [{ pcode: 'LK32', level: 'adm2', name: 'Matara', name_si: 'මාතර දිස්ත්‍රික්ක', name_ta: 'மாத்தறை மாவட்டம்' }]
const gampaha = [{ pcode: 'LK12', level: 'adm2', name: 'Gampaha', name_si: 'ගම්පහ දිස්ත්‍රික්', name_ta: 'கம்பஹா மாவட்டம்' }]

const ROWS: Row[] = [
  { number: '2517/41', issued_on: '2026-12-03', title: '', kind: 'other', files: [file('gze-2517-41', 'en', 1, 210000, 'local'), file('gze-2517-41', 'si', 1, 190000, 'local'), file('gze-2517-41', 'ta', 1, 200000, 'local')] },
  { number: '2517/05', issued_on: '2026-11-30', title: 'Election Commission', kind: 'elections', files: [file('gze-2517-05', 'en', 2, 240000), file('gze-2517-05', 'si', 2, 260000), file('gze-2517-05', 'ta', 2, 270000)], body: 'The Election Commission directs that nominations for the by-election shall be received between the dates set out in the Schedule.' },
  { number: '2517/01', issued_on: '2026-11-30', title: 'Sri Lanka Customs - Rates of Exchange', kind: 'other', files: [file('gze-2517-01', 'en', 1, 150000), file('gze-2517-01', 'si', 1, 150000), file('gze-2517-01', 'ta', 1, 150000)], body: 'Rates of exchange for the purposes of the Customs Ordinance, with effect from the date of this notification.' },
  { number: '2515/07', issued_on: '2026-11-17', title: 'Land Acquisition - Section 07', kind: 'land_acquisition', files: [file('gze-2515-07', 'en', 3, 500000, 'local'), file('gze-2515-07', 'si', 3, 520000, 'local'), file('gze-2515-07', 'ta', 3, 510000)], places: gampaha },
  { number: '2513/29', issued_on: '2026-11-04', title: 'Ministry of digital Economy - Electronic Transaction (National Single Window for Trade) Regulation 01 of 2026', kind: 'regulations', files: [file('gze-2513-29', 'en', 6, 287000), file('gze-2513-29', 'si', 6, 300000), file('gze-2513-29', 'ta', 6, 310000)], body: 'REGULATIONS made by the Minister of Digital Economy under the Electronic Transactions Act in respect of the National Single Window for Trade.' },
  { number: '2511/05', issued_on: '2026-10-19', title: 'Ministry of Energy - Sri Lanka Electricity Act No 36 of 2024 - Regulations', kind: 'regulations', files: [file('gze-2511-05', 'en', 2, 244000, 'github', '2026-10'), file('gze-2511-05', 'si', 1, 200000, 'github', '2026-10'), file('gze-2511-05', 'ta', 2, 250000, 'github', '2026-10')], body: 'REGULATIONS made by the Minister of Energy under Section 50 of the Sri Lanka Electricity Act, No. 36 of 2024 read with Paragraph (f) of the Act.' },
  { number: '2505/76', issued_on: '2026-09-09', title: 'Public Utilities Commission of Sri Lanka - Sri Lanka Electricity Act, No 36 of 2024', kind: 'regulations', files: [file('gze-2505-76', 'en', 7, 16000000, 'github', '2026-09'), file('gze-2505-76', 'si', 8, 16000000, 'github', '2026-09'), file('gze-2505-76', 'ta', 8, 16000000, 'github', '2026-09')], body: 'RULES made by the Public Utilities Commission of Sri Lanka under section 48 of the Sri Lanka Electricity Act.' },
  { number: '2499/02', issued_on: '2026-07-27', title: 'Ministry of Health and Mass Media - Taking Over of District General Hospital Horana under the Ministry of Health and Mass Media', kind: 'other', files: [file('gze-2499-02', 'en', 1, 223000, 'local'), file('gze-2499-02', 'si', 1, 176000, 'local'), file('gze-2499-02', 'ta', 1, 205000, 'local')], body: 'Taking over of District General Hospital Horana, currently administered by the Western Provincial Council, under the Ministry of Health and Mass Media.' },
  { number: '2491/37', issued_on: '2026-06-03', title: 'Land Acquisition - Morawaka korale, Miner Division Kotapola D/S/D, Matara District', kind: 'land_acquisition', files: [file('gze-2491-37', 'en', 1, 155000, 'local'), file('gze-2491-37', 'si', 1, 157000, 'local'), file('gze-2491-37', 'ta', 2, 189000, 'local')], places: matara },
  { number: '2412/08', issued_on: '2024-11-25', title: 'Presidential Secretariat - Duties and Functions of the Ministers.', kind: 'appointments', files: [file('gze-2412-08', 'en', 82, 416000, 'github', '2024-11'), file('gze-2412-08', 'si', 71, 1220000, 'github', '2024-11'), file('gze-2412-08', 'ta', 92, 445000, 'github', '2024-11')], cited: true, body: 'The Ministers of the Cabinet of Ministers and the subjects and functions assigned to each, and the laws to be implemented.' },
]

const norm = (s: string) => s.toLowerCase()
const DATA: Gazette[] = ROWS.map((r): Gazette => {
  const id = `gze-${r.number.replace('/', '-')}`
  const restricted = r.kind === 'land_acquisition' || r.kind === 'land_title_settlement'
  return {
    doc_id: id,
    type: 'extraordinary',
    number: r.number,
    issued_on: r.issued_on,
    title: { en: r.title || r.number, si: null, ta: null },
    untitled: !r.title,
    kind: r.kind,
    kind_label: KIND_LABEL[r.kind] ?? r.kind,
    restricted,
    restricted_reason: restricted ? 'private_data' : null,
    withdrawn: false,
    places: r.places ?? [],
    languages: r.files.map((f) => f.lang),
    files: r.files,
    matched_in: null,
    snippet: null,
    cited_by: r.cited ? [{ type: 'civic_instrument', href: `/government?at=${r.issued_on}` }] : [],
  }
})
const BODY = Object.fromEntries(ROWS.map((r) => [`gze-${r.number.replace('/', '-')}`, r.body]))

function snippetOf(body: string, words: string[]): Snippet | null {
  const lower = norm(body)
  const at = words.map((w) => lower.indexOf(w)).filter((i) => i >= 0)
  if (!at.length) return null
  const segments: Snippet['segments'] = []
  const re = new RegExp(`(${words.map((w) => w.replace(/[.*+?^$|{}()[\]\\]/g, '\\$&')).join('|')})`, 'gi')
  for (const part of body.split(re)) if (part) segments.push({ t: part, hit: words.includes(norm(part)) })
  return { lang: 'en', source: 'excerpt', page: 1, segments }
}

const RESTRICTED_TOTAL = 25102
const search = async (p: Record<string, string | number | undefined>): Promise<SearchPage> => {
  await new Promise((r) => setTimeout(r, 140 + Math.random() * 200))
  const words = norm(String(p.q ?? '')).split(/\s+/).filter(Boolean)
  const no = String(p.no ?? '').replace(/-/g, '/').trim()
  const kinds = p.kind ? String(p.kind).split(',') : []
  const place = norm(String(p.place ?? ''))
  let rows = DATA.filter((g) => {
    if (no && !g.number?.includes(no) && g.doc_id !== no) return false
    // the sample holds extraordinary gazettes only
    if (p.type && p.type !== 'all' && p.type !== 'extraordinary') return false
    if (p.from && g.issued_on < String(p.from)) return false
    if (p.to && g.issued_on > String(p.to)) return false
    if (kinds.length && !kinds.includes(g.kind)) return false
    if (place && !g.places.some((x) => norm(x.pcode) === place || norm(x.name).includes(place))) return false
    if (p.in && !g.languages.includes(p.in as FileLang)) return false
    if (words.length) {
      const hay = norm(g.title.en ?? '') + (g.restricted ? '' : ` ${norm(BODY[g.doc_id] ?? '')}`)
      if (!words.every((w) => hay.includes(w))) return false
    }
    return true
  }).map((g): Gazette => {
    const body = BODY[g.doc_id]
    const snippet = words.length && body && !g.restricted ? snippetOf(body, words) : null
    return { ...g, snippet, matched_in: words.length ? (snippet ? 'body' : 'title') : no ? 'number' : place ? 'place' : null }
  })
  const sort = p.sort ?? (words.length ? 'best' : 'new')
  rows = [...rows].sort((a, b) => (sort === 'old' ? a.issued_on.localeCompare(b.issued_on) : b.issued_on.localeCompare(a.issued_on)))
  const limit = Number(p.limit) || 20
  const pages = Math.max(1, Math.ceil(rows.length / limit))
  const page = Number(p.page) || 1
  // the engine's answer to a page that does not exist
  if (page < 1 || page > pages) throw new ApiError(`page ${page}: this search has ${pages} page${pages === 1 ? '' : 's'} of ${limit}`, 400, null)
  const offset = p.page ? (page - 1) * limit : Number(String(p.cursor ?? '').replace(/^m/, '')) || 0
  const items = rows.slice(offset, offset + limit)
  const count = (key: 'kind') => [...new Set(rows.map((g) => g[key]))].map((id) => ({ id, count: rows.filter((g) => g[key] === id).length }))
  const exact = no ? (rows.find((g) => g.number === no) ?? null) : null
  return {
    total: rows.length,
    total_is_estimate: false,
    restricted_in_scope: words.length ? RESTRICTED_TOTAL : 0,
    detected: { number: /^\d{3,4}\/\d{1,3}$/.test(no) ? no : null, place: null, script: /[\u0D80-\u0DFF]/.test(String(p.q ?? '')) ? 'sinh' : /[\u0B80-\u0BFF]/.test(String(p.q ?? '')) ? 'taml' : 'latn' },
    exact,
    items,
    page: Math.floor(offset / limit) + 1,
    pages,
    pages_capped: false,
    page_size: limit,
    next_cursor: offset + limit < rows.length ? `m${offset + limit}` : null,
    facets: { kind: count('kind'), year: [...new Set(rows.map((g) => Number(g.issued_on.slice(0, 4))))].map((id) => ({ id, count: rows.filter((g) => g.issued_on.startsWith(String(id))).length })), language: [], type: rows.length ? [{ id: 'extraordinary', count: rows.length }] : [] },
    place: null,
  }
}

const meta = (): GazetteMeta => ({
  types_searched: ['extraordinary'],
  types: [
    { id: 'extraordinary', count: 39576, newest: '2026-12-03', from: '2010-01-01' },
    { id: 'weekly', count: 0, newest: null, from: null },
    { id: 'act', count: 0, newest: null, from: null },
    { id: 'bill', count: 0, newest: null, from: null },
  ],
  total: 39576,
  from: '2010-01-01',
  newest: '2026-12-03',
  updated_at: '2026-12-03T17:08:17Z',
  kinds: [
    { id: 'land_title_settlement', label: 'Land title settlement', count: 15638, restricted: true },
    { id: 'land_acquisition', label: 'Land acquisition', count: 9405, restricted: true },
    { id: 'other', label: 'Other notices', count: 6608, restricted: false },
    { id: 'regulations', label: 'Regulations, rules and orders', count: 3675, restricted: false },
    { id: 'elections', label: 'Elections', count: 2752, restricted: false },
    { id: 'appointments', label: 'Appointments and ministerial functions', count: 1439, restricted: false },
    { id: 'designation_lists', label: 'Designation and proscription lists', count: 59, restricted: true },
  ],
  text_coverage: { en: { files: 13393, searchable: 13391 }, si: { files: 13636, searchable: 2022 }, ta: { files: 12453, searchable: 1487 } },
  restricted_total: RESTRICTED_TOTAL,
  mirrored_files: 4828,
  files: 108125,
})

const places = (): PlaceOption[] => [
  { pcode: 'LK11', level: 2, name: { en: 'Colombo District', si: 'කොළඹ දිස්ත්‍රික්ක', ta: 'கொழும்பு மாவட்டம்' } },
  { pcode: 'LK12', level: 2, name: { en: 'Gampaha District', si: 'ගම්පහ දිස්ත්‍රික්', ta: 'கம்பஹா மாவட்டம்' } },
  { pcode: 'LK13', level: 2, name: { en: 'Kalutara District', si: 'කළුතර දිස්ත්‍රික්', ta: 'களுத்துறை மாவட்டம்' } },
  { pcode: 'LK21', level: 2, name: { en: 'Kandy District', si: 'මහනුවර දිස්ත්‍රික්', ta: 'கண்டி மாவட்டம்' } },
  { pcode: 'LK32', level: 2, name: { en: 'Matara District', si: 'මාතර දිස්ත්‍රික්ක', ta: 'மாத்தறை மாவட்டம்' } },
  { pcode: 'LK1224', level: 3, name: { en: 'Gampaha', si: 'ගම්පහ', ta: 'கம்பகா' } },
]

/** A stand-in SHA-256 (64 hex digits, stable per file): the sample has no real PDFs to hash. */
const fakeSha = (seed: string) => {
  let h = 0x811c9dc5
  let out = ''
  for (let i = 0; out.length < 64; i++) {
    h = Math.imul(h ^ (seed.charCodeAt(i % seed.length) + i), 0x01000193) >>> 0
    out += h.toString(16).padStart(8, '0')
  }
  return out.slice(0, 64)
}

/** The files of a sample gazette with a stand-in hash and, unless it is title-only, the start of its text. */
const filesOf = async (docId: string, files: GazetteFile[]): Promise<GazetteFileFull[]> => {
  const g = DATA.find((x) => x.doc_id === docId)
  const body = BODY[docId]
  return files.map((f) => ({ ...f, sha256: fakeSha(`${docId}/${f.lang}`), excerpt: g && !g.restricted && body && f.lang === 'en' ? body : null }))
}

export const mockGazettes = { search, meta, places, filesOf }
