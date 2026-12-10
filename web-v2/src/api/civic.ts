// The civic record: ministries, the institutions in each minister's charge, and how both change with each presidential
// gazette (docs/architecture-v2/13-civic-record.md §2.1). Reads the live `/v2/civic` and `/v2/documents` endpoints;
// when the engine is unreachable or does not have them yet, each read falls back to the bundled sample in
// `src/mocks/civic.ts`, and the result says so through `sample` so the page can mark it.
import { keepPreviousData, queryOptions } from '@tanstack/react-query'
import { i18n, type Lang } from '@/i18n'
import type { Trilingual } from '@/i18n/localized'
import { mockCivic } from '@/mocks/civic'
import { apiAvailable, apiUrl, ApiError, getJson } from './http'
import type { PersonPlaceOffice } from './places'

export type EntityKind = 'department' | 'statutory_body' | 'corporation' | 'company' | 'fund' | 'university' | 'force' | 'other'
export type InstrumentStatus = 'validated' | 'needs_review' | 'approved' | 'rejected'

export type Instrument = {
  doc_id: string
  kind: 'baseline' | 'supplement' | 'amendment'
  effective_from: string
  amends: string | null
  head_of_state: string | null
  /** who held the presidency on `effective_from`; null on 3 rows (2288/24, 1913/04, 1909/54): fall back to the date */
  head_of_state_key: string | null
  status: InstrumentStatus
  portfolios: number
  institutions: number
  /** changes an amendment makes, as read, and how many applied to the English schedule */
  changes?: number
  changes_applied?: number
  title: string
  number: string
}

/** An amendment whose changes are applied to the structure the page shows. */
export const isApplied = (i: Pick<Instrument, 'kind' | 'portfolios' | 'status'>) => i.kind === 'amendment' && i.portfolios > 0 && (i.status === 'validated' || i.status === 'approved')

export type Item = { item_no: number; text: string }
/** `doc_id`: the gazette the line is printed in (after amendments, it can be the amendment or an earlier gazette) */
export type StructureInstitution = Item & { entity_key: string | null; kind: EntityKind; page: number | null; doc_id?: string }
export type StructurePortfolio = {
  /** the gazette this ministry is printed in; in a composed structure the pages belong to different gazettes */
  doc_id: string
  seq: number
  title: string
  short_title?: string
  portfolio_key: string
  page: number | null
  functions: Item[]
  institutions: StructureInstitution[]
  laws: Item[]
} & Partial<PortfolioHolders>
export type Structure = {
  at: string
  instrument: { doc_id: string; effective_from: string; number: string }
  /** the baseline (or run of supplements) and then every amendment applied to it, oldest first */
  composed_of?: { doc_id: string; effective_from: string; kind?: Instrument['kind'] }[]
  /** amendments in force by then that are not applied: not read yet, or waiting for review */
  amendments_since: { doc_id: string; effective_from: string; title: string }[]
  portfolios: StructurePortfolio[]
  /** how many ministries have a minister on record that day (missing on an engine that does not read ministers yet) */
  holders_coverage?: HoldersCoverage
}

export type PortfolioRef = { portfolio_key: string; title: string; short_title?: string; page?: number | null; doc_id?: string | null }
export type DiffInstrument = { doc_id: string; effective_from: string; number?: string }
export type Moved = { entity_key: string; name: string; kind: EntityKind; from: PortfolioRef; to: PortfolioRef }
export type Added = { entity_key: string; name: string; kind: EntityKind; to: PortfolioRef }
export type Removed = { entity_key: string; name: string; kind: EntityKind; from: PortfolioRef }
export type Diff = {
  from: DiffInstrument
  to: DiffInstrument
  moved: Moved[]
  added: Added[]
  removed: Removed[]
  portfolios: { added: string[]; removed: string[]; kept: { from_title: string; to_title: string; from_key?: string; to_key?: string; overlap?: number; share?: number; relation?: 'same' | 'renamed' | 'successor'; renamed?: boolean }[] }
  counts?: { moved: number; added: number; removed: number; portfolios_added: number; portfolios_removed: number; portfolios_renamed: number }
}

export type ChangeOp =
  | 'omit'
  | 'insert'
  | 'substitute'
  | 'renumber'
  | 'replace_column'
  | 'replace_columns'
  | 'rename_heading'
  | 'replace_heading'
  | 'insert_heading'
  | 'omit_heading'
  | 'renumber_headings'
  | 'unparsed'
export type AmendmentChange = {
  change_no: number
  clause: string
  heading_no: number | null
  heading_title: string | null
  op: ChangeOp
  col: 'function' | 'institution' | 'law' | null
  lang_only: 'si' | 'ta' | null
  page: number | null
  text: string
  applied: boolean | null
  ok: boolean | null
  note: string | null
}
export type AmendmentChanges = {
  doc_id: string
  number: string | null
  effective_from: string
  amends: string | null
  status: InstrumentStatus
  checks: { check: string; ok: boolean; detail: string }[]
  changes: AmendmentChange[]
}

export type EntityHit = { entity_key: string; name: string; kind: EntityKind; current: { portfolio_title: string } | null }
export type Assignment = { portfolio_title: string; portfolio_key: string; valid_from: string; valid_to: string | null; doc_id: string; page: number | null }
export type EntityDetail = { entity_key: string; name: string; kind: EntityKind; aliases: string[]; history: Assignment[] }

export type GazetteDocument = {
  doc_id: string
  number: string
  issued_on: string
  /** the API sends `{en, si, ta}` (si and ta may repeat the English text); render with <L v={title} /> */
  title: string | Trilingual
  files: { lang: string; status: string; pages: number; bytes: number; sha256: string }[]
  source_url: string | null
}

/* ---------------- people, eras and lineage (live shapes, 2026-12-04) ---------------- */

export type Portrait = {
  /** paths relative to the API origin, with a `?v=` cache key; wrap with `portraitSrc` */
  src_96: string
  src_256: string
  width: number
  height: number
  alt: string
  artist: string
  licence: string
  licence_url: string | null
  source_url: string | null
  /** unreliable (a Commons licence-tag blurb): credit with `artist` and `licence` instead */
  credit: string | null
  taken_on: string | null
  /**
   * `free_licence`: a Wikimedia Commons file under a free licence. `official_all_rights_reserved`: the official photo the
   * Parliament of Sri Lanka publishes on parliament.lk, with no reuse licence (`licence` is `All-rights-reserved`, `licence_url`
   * null, `source_url` the member's page), used by the project owner's decision. Absent on older payloads: treat as free.
   */
  rights_class?: 'free_licence' | 'official_all_rights_reserved'
  publisher?: string
  rights_statement?: string | null
  rights_basis?: string | null
}
export type EvidenceRef = { doc_id: string; number: string; page: number | null; quote: string | null }
export type PresidentBasis = 'elected' | 'elected_by_parliament' | 'succession' | 'acting'
export type PresidentTerm = {
  person_key: string
  name: string
  /** already disambiguated: "M. Rajapaksa", "G. Rajapaksa" */
  short_name: string
  from: string
  to: string | null
  basis: PresidentBasis
  ended_by: string | null
  /** never rendered */
  party: string | null
  election: string | null
  contested: boolean
  evidence: EvidenceRef | null
  end_evidence: EvidenceRef | null
  evidence_url: string | null
  verified: boolean
  note: string | null
  portrait: Portrait | null
  initials: string
}
export type PersonRef = { person_key: string; name: string; short_name: string }
export type Era = {
  era_id: string
  from: string
  to: string | null
  president: PersonRef
  prime_minister: PersonRef | null
  parliament_no: number | null
  structure: { doc_id: string; number: string } | null
}
export type Tenure = {
  office_key: string
  title: string
  from: string
  to: string | null
  basis: string
  ended_by: string | null
  party: string | null
  election: string | null
  contested: boolean
  evidence: EvidenceRef | null
  end_evidence: EvidenceRef | null
  evidence_url: string | null
  see_also: string[]
  verified: boolean
  note: string | null
  /** office tenures (ministers and others) also carry these; president rows leave them out or null */
  office_kind?: OfficeKind
  portfolio_key?: string | null
  family_key?: string | null
  title_printed?: string | null
  short_title?: string | null
  status?: string
}
export type Person = {
  person_key: string
  name: string
  short_name: string
  aliases: string[]
  wikidata?: string | null
  wikidata_url?: string | null
  initials: string
  portrait: Portrait | null
  elections?: unknown[]
  tenures: Tenure[]
  /** offices held today */
  current?: Holder[]
  first_gazetted?: string | null
  /** offices of a place (Provincial Governor, Chief Secretary); missing on an older engine */
  place_offices?: PersonPlaceOffice[]
}
/* ---------------- ministers (live shapes, 2026-12-04) ---------------- */

export type HolderState = 'known' | 'none_found' | 'vacant' | 'multiple' | 'held_by_president' | 'not_covered'
export type OfficeKind = 'head_of_state' | 'head_of_government' | 'speaker' | 'cabinet_minister' | 'non_cabinet_minister' | 'state_minister' | 'deputy_minister' | 'ministry_secretary'
/** One person in one office for a stretch of time, with the gazettes that began and ended it. `/tenures` rows add the ministry keys. */
export type Holder = {
  person_key: string
  name: string
  /** unique among people in office together; never shortened in the browser */
  short_name: string
  initials: string
  portrait: Portrait | null
  office_key: string
  office_kind: OfficeKind
  title_printed: string | null
  from: string
  to: string | null
  basis: string
  ended_by: string | null
  evidence: EvidenceRef | null
  end_evidence: EvidenceRef | null
  evidence_url: string | null
  verified: boolean
  /** 'validated' | 'needs_review' */
  status?: string
  contested: boolean
  note: string | null
  portfolio_key?: string | null
  family_key?: string | null
  office_title?: string
  short_title?: string | null
}
export type PortfolioHolders = {
  holder_state: HolderState
  /** the one to show; for 'multiple', the most recently gazetted */
  holder: Holder | null
  other_holders: Holder[]
  /** for 'vacant': the last minister, with `to` and `end_evidence` */
  last_holder: Holder | null
  deputies: Holder[]
  state_ministers: Holder[]
  non_cabinet_ministers: Holder[]
  secretary: Holder | null
  /** stable key for "who was minister of X over time" */
  family_key: string
}
export type HoldersCoverage = { from: string; ministries: number; with_holder: number; needs_review: number }
export type Offices = {
  at: string
  president: Holder | null
  prime_minister: Holder | null
  deputy_ministers: Holder[]
  state_ministers: Holder[]
  secretaries: Holder[]
  /** people the gazette names under a title that matches no ministry in force (a deputy of "Housing" under "Urban Development, Construction and Housing") */
  unmatched: { deputy_ministers: Holder[]; state_ministers: Holder[] }
  coverage: HoldersCoverage
}
export type Family = { family_key: string; label: string; current: boolean; titles: string[]; from: string; to: string | null }
export type FamilyPeriod = { from: string; to: string | null; title_printed: string; portfolio_key: string; doc_id: string | null; page: number | null }
export type FamilyGap = { from: string; to: string; days: number; office_kind: OfficeKind }
export type FamilyTenures = { family_key: string; label: string; periods: FamilyPeriod[]; tenures: Holder[]; gaps: FamilyGap[] }

export type LineagePortfolio = { portfolio_key: string; short_title: string; institutions: number }
export type LineageColumn = {
  doc_id: string
  effective_from: string
  number: string
  /** may be null (fall back to the date). 1896/28 (2015-01-10) lists only 3 ministries: the President's own, in the January 2015 interim government. */
  head_of_state_key: string | null
  portfolios: LineagePortfolio[]
}
export type LineageRelation = 'same' | 'renamed' | 'successor' | 'moved'
export type LineageLink = { from_doc: string; from_key: string; to_doc: string; to_key: string; institutions: number; relation: LineageRelation }
/** A full list that another full list replaced within 30 days (1896/28 in January 2015). Left out of `columns`; the links bridge over it. */
export type LineageInterim = {
  doc_id: string
  effective_from: string
  number: string
  head_of_state_key: string | null
  days_in_force: number
  /** how many ministries it listed */
  portfolios: number
}
/** `interim` is missing on an older engine, which still lists such a list as a column. */
export type Lineage = { columns: LineageColumn[]; links: LineageLink[]; interim?: LineageInterim[] }

/** A read and whether it came from the bundled sample rather than the engine. */
export type Civic<T> = { data: T; sample: boolean }

/** Engine first; sample when the engine is unreachable, answers 404 (the route is not there yet) or fails on its side. */
export async function read<T>(path: string, params: Record<string, string | number | undefined>, fallback: () => T | Promise<T>): Promise<Civic<T>> {
  if (await apiAvailable()) {
    try {
      return { data: await getJson<T>(path, params), sample: false }
    } catch (e) {
      // a missing route (404 without the engine's problem body) or a broken engine: sample. A real answer, 'not in coverage' included, is the reader's to see.
      const down = !(e instanceof ApiError) || (e.status === 404 && !e.problem) || e.status >= 500
      if (!down) throw e
    }
  }
  return { data: await fallback(), sample: true }
}

const HOUR = 60 * 60 * 1000

export const instrumentsQuery = () =>
  queryOptions({ queryKey: ['civic', 'instruments'], queryFn: () => read<Instrument[]>('/v2/civic/instruments', {}, () => mockCivic.instruments()), staleTime: HOUR })

export const structureQuery = (at: string) =>
  queryOptions({ queryKey: ['civic', 'structure', at], queryFn: () => read<Structure>('/v2/civic/structure', { at }, () => mockCivic.structure(at)), staleTime: HOUR, placeholderData: keepPreviousData, retry: (n, e) => !(e instanceof ApiError && e.status < 500) && n < 1 })

/** The name to show for a ministry: the engine's `short_title`, else the printed title without its prefix. */
export const plain = (t: string) => t.replace(/^Minister (of|for) /, '')
export const shortOf = (r: { title: string; short_title?: string }) => r.short_title ?? plain(r.title)
const withShort = <T extends { title: string; short_title?: string }>(r: T): T => ({ ...r, short_title: shortOf(r) })

/** Every ministry reference gets a `short_title`, so the view reads one field. */
function cleanDiff(c: Civic<Diff>): Civic<Diff> {
  const d = c.data
  return {
    ...c,
    data: {
      ...d,
      moved: d.moved.map((m) => ({ ...m, from: withShort(m.from), to: withShort(m.to) })),
      added: d.added.map((m) => ({ ...m, to: withShort(m.to) })),
      removed: d.removed.map((m) => ({ ...m, from: withShort(m.from) })),
    },
  }
}

/** The earliest date with a schedule, from the 404 a date before the first one gets. */
export const earliestOf = (e: unknown): string | null => (e instanceof ApiError && e.status === 404 ? ((e.problem?.problem as { earliest?: string } | undefined)?.earliest ?? null) : null)

export const diffQuery = (from: string, to: string) =>
  queryOptions({ queryKey: ['civic', 'diff', from, to], queryFn: async () => cleanDiff(await read<Diff>('/v2/civic/diff', { from, to }, () => mockCivic.diff(from, to))), staleTime: HOUR, enabled: !!from && !!to, placeholderData: keepPreviousData, retry: false })

export const entitySearchQuery = (q: string) =>
  queryOptions({ queryKey: ['civic', 'entities', q], queryFn: () => read<EntityHit[]>('/v2/civic/entities', { q, limit: 8 }, () => mockCivic.entities(q)), staleTime: HOUR, enabled: q.trim().length >= 2 })

export const entityQuery = (key: string | null) =>
  queryOptions({ queryKey: ['civic', 'entity', key], queryFn: () => read<EntityDetail>(`/v2/civic/entities/${encodeURIComponent(key ?? '')}`, {}, () => mockCivic.entity(key ?? '')), staleTime: HOUR, enabled: !!key, retry: false })

export const amendmentChangesQuery = (docId: string | null) =>
  queryOptions({
    queryKey: ['civic', 'changes', docId],
    queryFn: () => read<AmendmentChanges>(`/v2/civic/instruments/${encodeURIComponent(docId ?? '')}/changes`, {}, () => mockCivic.changes(docId ?? '')),
    staleTime: HOUR,
    enabled: !!docId,
    retry: false,
  })

export const presidentsQuery = () =>
  queryOptions({ queryKey: ['civic', 'presidents'], queryFn: () => read<PresidentTerm[]>('/v2/civic/presidents', {}, () => mockCivic.presidents()), staleTime: HOUR })

export const erasQuery = () => queryOptions({ queryKey: ['civic', 'eras'], queryFn: () => read<Era[]>('/v2/civic/eras', {}, () => mockCivic.eras()), staleTime: HOUR })

export const personQuery = (key: string | null) =>
  queryOptions({
    queryKey: ['civic', 'person', key],
    queryFn: () => read<Person>(`/v2/civic/persons/${encodeURIComponent(key ?? '')}`, {}, () => mockCivic.person(key ?? '')),
    staleTime: HOUR,
    enabled: !!key,
    retry: false,
  })

export const officesQuery = (at: string) =>
  queryOptions({ queryKey: ['civic', 'offices', at], queryFn: () => read<Offices>('/v2/civic/offices', { at }, () => mockCivic.offices(at)), staleTime: HOUR, placeholderData: keepPreviousData, retry: false })

export const familiesQuery = () => queryOptions({ queryKey: ['civic', 'families'], queryFn: () => read<Family[]>('/v2/civic/portfolio-families', {}, () => mockCivic.families()), staleTime: HOUR })

export const familyTenuresQuery = (family: string | null) =>
  queryOptions({
    queryKey: ['civic', 'family-tenures', family],
    queryFn: () => read<FamilyTenures>('/v2/civic/tenures', { family: family ?? '' }, () => mockCivic.familyTenures(family ?? '')),
    staleTime: HOUR,
    enabled: !!family,
    retry: false,
  })

/** The route can be missing (404) on an older engine: that reads as sample data, never as a guess from diffs. */
export const lineageQuery = () => queryOptions({ queryKey: ['civic', 'lineage'], queryFn: () => read<Lineage>('/v2/civic/lineage', {}, () => mockCivic.lineage()), staleTime: HOUR })

/** A portrait's image URL at 96 or 256 px, with the API origin; null when the person has no portrait. */
export const portraitSrc = (p: Pick<PresidentTerm, 'portrait'> | Portrait | null | undefined, size: 96 | 256 = 96): string | null => {
  const portrait = p && 'portrait' in p ? p.portrait : (p as Portrait | null | undefined)
  return portrait ? apiUrl(size === 256 ? portrait.src_256 : portrait.src_96) : null
}

/** The gazette's archived PDF; `page` opens it there. */
export const gazettePdf = (docId: string, page?: number | null, lang = 'en') => `${apiUrl(`/v2/documents/${encodeURIComponent(docId)}/${lang}.pdf`)}${page ? `#page=${page}` : ''}`

export const documentQuery = (docId: string) =>
  queryOptions({ queryKey: ['civic', 'document', docId], queryFn: () => read<GazetteDocument>(`/v2/documents/${encodeURIComponent(docId)}`, {}, () => mockCivic.document(docId)), staleTime: HOUR })

/** "2412/08" from "gze-2412-08". */
export const gazetteNumber = (docId: string) => docId.replace(/^gze-/, '').replace('-', '/')

/** A record whose values are computed on every read (so a label follows a language switch even though the map is built once). */
export function lazyMap<K extends string>(keys: readonly K[], text: (key: K) => string): Record<K, string> {
  const out = {} as Record<K, string>
  for (const k of keys) Object.defineProperty(out, k, { get: () => text(k), enumerable: true })
  return out
}

export const KINDS: EntityKind[] = ['department', 'statutory_body', 'corporation', 'company', 'fund', 'university', 'force', 'other']
/** Kind names in the active language (the same words as the page's `kind.plain`). */
export const KIND_LABEL = lazyMap(KINDS, (k) => i18n.t(`government:kind.plain.${k}`))

/**
 * The language to open a gazette's PDF in: the reader's when the document has a file for it that is ready (`status: 'ok'`), else English.
 * `doc` is the `/v2/documents/{id}` read (undefined until it has loaded: English).
 */
export const pdfLangFor = (doc: Pick<GazetteDocument, 'files'> | undefined, lang: Lang): Lang =>
  lang !== 'en' && doc?.files.some((f) => f.lang === lang && f.status === 'ok') ? lang : 'en'
