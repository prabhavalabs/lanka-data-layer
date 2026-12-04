// SAMPLE data for "Government here", used while the engine's `/v2/places/{pcode}/government` route is not reachable.
//
// The Governors and Chief Secretaries are the real ones in office on 2026-12-04, read from the gazettes named beside
// them; the gazette counts, the recent rows and the issuing bodies are made up to show the layout. It is not the record:
// `src/api/places.ts` flags everything from here as `sample` and the page marks it.
import type { EvidenceRef } from '@/api/civic'
import type { FamilyPlaces, PlaceGazette, PlaceGovernment, PlaceIssuer, PlaceOffice, PlaceRef, PlaceTerm } from '@/api/places'
import { hash } from './db'

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms))
const ev = (number: string, quote: string | null = null): EvidenceRef => ({ doc_id: `gze-${number.replace('/', '-')}`, number, page: 1, quote })

const PROVINCES: Record<string, PlaceRef> = {
  LK1: { pcode: 'LK1', level: 1, name: 'Western Province', name_si: 'බස්නාහිර පළාත', name_ta: 'மேல் மாகாணம்' },
  LK2: { pcode: 'LK2', level: 1, name: 'Central Province', name_si: 'මධ්‍යම පළාත', name_ta: 'மத்திய மாகாணம்' },
  LK3: { pcode: 'LK3', level: 1, name: 'Southern Province', name_si: 'දකුණු පළාත', name_ta: 'தென் மாகாணம்' },
  LK4: { pcode: 'LK4', level: 1, name: 'Northern Province', name_si: 'උතුරු පළාත', name_ta: 'வட மாகாணம்' },
  LK5: { pcode: 'LK5', level: 1, name: 'Eastern Province', name_si: 'නැගෙනහිර පළාත', name_ta: 'கிழக்கு மாகாணம்' },
  LK6: { pcode: 'LK6', level: 1, name: 'North Western Province', name_si: 'වයඹ පළාත', name_ta: 'வட மேல் மாகாணம்' },
  LK7: { pcode: 'LK7', level: 1, name: 'North Central Province', name_si: 'උතුරු මැද පළාත', name_ta: 'வட மத்திய மாகாணம்' },
  LK8: { pcode: 'LK8', level: 1, name: 'Uva Province', name_si: 'ඌව පළාත', name_ta: 'ஊவா மாகாணம்' },
  LK9: { pcode: 'LK9', level: 1, name: 'Sabaragamuwa Province', name_si: 'සබරගමුව පළාත', name_ta: 'சப்ரகமுவ மாகாணம்' },
}

/** [name, from, gazette]; null: the last gazetted term has ended and no appointment is printed after it */
type Now = [string, string, string] | null
const GOVERNOR: Record<string, Now> = {
  LK1: ['Hanif Yusoof', '2024-09-25', '2403/50'],
  LK2: null,
  LK3: ['Susiripala Manawadu', '2026-02-24', '2477/39'],
  LK4: ['Nagalingam Vethanayahan', '2024-09-25', '2403/50'],
  LK5: ['Jayantha Lal Ratnasekera', '2024-09-25', '2403/50'],
  LK6: ['Tissa Kumarasiri Warnasuriya', '2024-09-25', '2403/50'],
  LK7: ['Udalamatta Gamage Wasantha Kumara Wimalasiri Jinadasa', '2024-09-25', '2403/50'],
  LK8: ['Jayasekara Mudiyanselage Kapila Jayasekara', '2024-09-25', '2403/50'],
  LK9: ['Adikari Appuhamillage Champa Janaki Rajarathna', '2024-09-25', '2403/50'],
}
const CHIEF_SECRETARY: Record<string, Now> = {
  LK1: ['K. G. P. Pushpakumara', '2025-06-09', '2442/16'],
  LK2: ['G. H. M. A. Premasinghe', '2023-05-17', '2333/17'],
  LK3: ['Chandima C. Muhandiramge', '2025-12-19', '2470/23'],
  LK4: ['Thanuja Murugeson', '2025-05-27', '2439/74'],
  LK5: ['Kumarasingam Kunanathan', '2026-07-09', '2501/56'],
  LK6: ['I. M. I. Ilangakoon', '2025-01-16', '2421/16'],
  LK7: ['J. M. R. P. Jayasinghe', '2025-02-01', '2424/37'],
  LK8: ['P. A. G. Fernando', '2025-08-04', '2449/02'],
  LK9: ['J. M. U. K. Jayasekara', '2026-06-24', '2496/41'],
}

const term = (name: string, from: string | null, to: string | null, gazette: string | null, ended: PlaceTerm['ended_by'] = null, endGazette: string | null = null): PlaceTerm => ({
  name,
  person_key: null,
  from,
  to,
  end_known: true,
  ended_by: ended,
  in_office: to === null,
  evidence: gazette ? ev(gazette) : null,
  end_evidence: endGazette ? ev(endGazette) : null,
})

function office(kind: PlaceOffice['office_kind'], province: PlaceRef, self: boolean): PlaceOffice {
  const now = (kind === 'governor' ? GOVERNOR : CHIEF_SECRETARY)[province.pcode]
  const terms: PlaceTerm[] = []
  if (now) terms.push(term(now[0], now[1], null, now[2]))
  // one earlier term, so "over time" has something to show (Southern Province carries its real ones)
  if (kind === 'governor' && province.pcode === 'LK3') {
    terms.push(
      term('Madduma Kankanamalage Bandula Harischandra', '2024-09-25', '2026-02-24', '2403/50', 'replaced'),
      term('Lakshman Yapa Abeywardana', '2024-05-02', '2024-09-22', '2382/21', 'resigned', '2403/05'),
      term('William Wijesinghe Gamage', '2019-11-21', '2024-05-02', '2158/38', 'resigned', '2382/20'),
      term('Tennakoon Mudiyanselage Rajith Keerthi Tennakoon', null, '2019-08-04', null, 'resigned', '2138/20'),
    )
  } else if (kind === 'governor' && province.pcode === 'LK2') {
    terms.push(term('Sarath Bandara Samarasinghe Abayakoon', '2024-09-25', '2026-07-21', '2403/50', 'resigned', '2500/99'))
  }
  return { office_kind: kind, place: province, scope: self ? 'self' : 'ancestor', holder: terms[0]?.in_office ? terms[0] : null, terms }
}

const KINDS: [string, string, boolean, number][] = [
  ['land_acquisition', 'Land acquisition', true, 0.52],
  ['land_title_settlement', 'Land title settlement', true, 0.36],
  ['other', 'Other notices', false, 0.06],
  ['regulations', 'Regulations, rules and orders', false, 0.04],
  ['elections', 'Elections', false, 0.02],
]
const TITLES: Record<string, string> = {
  land_acquisition: 'Land Acquisition - notice under section 7',
  land_title_settlement: 'Land Title Settlement Department - notice under section 12',
  other: 'Divisional Secretariat - annual festival, traffic and trade arrangements',
  regulations: 'Department of Forest Conservation - Forest Conservation Ordinance, declaration',
  elections: 'Election Commission - Local Authorities Elections Ordinance, notice',
}

export const mockPlaces = {
  async government(pcodeRaw: string): Promise<PlaceGovernment> {
    await wait(140)
    const pcode = pcodeRaw.toUpperCase()
    const level = (pcode.length <= 3 ? 1 : pcode.length <= 4 ? 2 : 3) as 1 | 2 | 3
    const province = PROVINCES[pcode.slice(0, 3)] ?? PROVINCES.LK1
    const place: PlaceRef = level === 1 ? province : { pcode, level, name: pcode, name_si: null, name_ta: null }
    const ancestors = level === 1 ? [] : [province]
    const seed = hash(pcode)
    const scale = level === 1 ? 3600 : level === 2 ? 1300 : 60
    const total = Math.round(scale * (0.6 + (seed % 80) / 100))
    const by_kind = KINDS.map(([kind, label, restricted, share]) => ({ kind, label, restricted, count: Math.max(level === 3 ? 0 : 1, Math.round(total * share)) })).filter((k) => k.count > 0)
    const sum = by_kind.reduce((s, k) => s + k.count, 0)
    const years = Array.from({ length: 17 }, (_, i) => 2010 + i)
    const weights = years.map((_, i) => 0.4 + Math.sin(i / 2.6) * 0.3 + ((seed >> (i % 12)) % 10) / 20)
    const wsum = weights.reduce((s, w) => s + w, 0)
    const restrictedShare = by_kind.filter((k) => k.restricted).reduce((s, k) => s + k.count, 0) / Math.max(1, sum)
    const by_year = years.map((year, i) => {
      const count = Math.round((sum * weights[i]) / wsum)
      return { year, count, restricted: Math.round(count * restrictedShare) }
    })
    const recent: PlaceGazette[] = by_kind.map((k, i) => {
      const n = 2517 - i * 4 - (seed % 3)
      return { doc_id: `gze-${n}-${String(10 + i).padStart(2, '0')}`, number: `${n}/${String(10 + i).padStart(2, '0')}`, issued_on: `2026-${String(11 - i).padStart(2, '0')}-1${i}`, title: TITLES[k.kind], title_si: null, title_ta: null, kind: k.kind, restricted: k.restricted }
    })
    const lts = by_kind.find((k) => k.kind === 'land_title_settlement')?.count ?? 0
    const items: PlaceIssuer[] = [
      { key: 'entity:department-of-land-title-settlement', label: 'Land Title Settlement Department', body_kind: 'department', count: lts, last_issued: '2026-11-12', family_key: null, portfolio_key: null, at: null, entity_key: 'department-of-land-title-settlement' },
      { key: 'family:power-and-energy', label: 'Ministry of Energy', body_kind: 'ministry', count: Math.max(1, Math.round(total * 0.012)), last_issued: '2026-03-10', family_key: 'power-and-energy', portfolio_key: 'energy', at: '2026-03-10', entity_key: null },
      { key: 'divisional-secretariat', label: 'Divisional Secretariat', body_kind: 'divisional_secretariat', count: Math.max(1, Math.round(total * 0.01)), last_issued: '2026-06-16', family_key: null, portfolio_key: null, at: null, entity_key: null },
      { key: 'election-commission', label: 'Election Commission', body_kind: 'elections', count: Math.max(1, Math.round(total * 0.006)), last_issued: '2025-05-31', family_key: null, portfolio_key: null, at: null, entity_key: null },
      { key: 'entity:department-of-forest-conservation', label: 'Department of Forest Conservation', body_kind: 'department', count: Math.max(1, Math.round(total * 0.004)), last_issued: '2026-06-09', family_key: null, portfolio_key: null, at: null, entity_key: 'department-of-forest-conservation' },
    ].filter((x) => x.count > 0) as PlaceIssuer[]
    return {
      place,
      ancestors,
      offices: [office('governor', province, level === 1), office('chief_secretary', province, level === 1)],
      not_gazetted: level === 2 ? ['district_secretary'] : level === 3 ? ['divisional_secretary', 'district_secretary'] : [],
      gazettes: { total: sum, restricted: by_kind.filter((k) => k.restricted).reduce((s, k) => s + k.count, 0), by_kind, by_year, recent, search: `/v2/gazettes?place=${pcode}` },
      issuers: { named: items.reduce((s, x) => s + x.count, 0), items },
      archive_from: '2010-01-01',
    }
  },

  async family(family: string): Promise<FamilyPlaces> {
    await wait(120)
    // a sample only for the ministry the sample structure links to; nothing is invented for the others
    if (family !== 'power-and-energy') return { family_key: family, gazettes: 0, placed: 0, first_year: null, last_year: null, places: [] }
    const row = (pcode: string, name: string, si: string, ta: string, count: number, last: string) => ({ pcode, level: 2 as const, name, name_si: si, name_ta: ta, count, last_issued: last })
    return {
      family_key: family,
      gazettes: 61,
      placed: 24,
      first_year: 2015,
      last_year: 2026,
      places: [
        row('LK62', 'Puttalam District', 'පුත්තලම දිස්ත්‍රික්කය', 'புத்தளம் மாவட்டம்', 7, '2026-03-10'),
        row('LK33', 'Hambantota District', 'හම්බන්තොට දිස්ත්‍රික්කය', 'அம்பாந்தோட்டை மாவட்டம்', 6, '2025-08-19'),
        row('LK21', 'Kandy District', 'මහනුවර දිස්ත්‍රික්කය', 'கண்டி மாவட்டம்', 5, '2024-02-02'),
        row('LK11', 'Colombo District', 'කොළඹ දිස්ත්‍රික්කය', 'கொழும்பு மாவட்டம்', 4, '2023-11-30'),
      ],
    }
  },
}
