// Government linked to places (docs/architecture-v2/13-civic-record.md §2.5): who holds the gazetted offices of a
// province, what the gazettes say about a place, and which bodies issue them. Reads `/v2/places/{pcode}/government` and
// `/v2/civic/portfolio-families/{family}/places`; when the engine is unreachable or does not have the routes yet, the
// read falls back to the bundled sample in `src/mocks/places.ts` and says so through `sample`.
import { queryOptions } from '@tanstack/react-query'
import { mockPlaces } from '@/mocks/places'
import { read, type EvidenceRef } from './civic'

export type PlaceRef = { pcode: string; level: 1 | 2 | 3; name: string; name_si: string | null; name_ta: string | null }
export type PlaceOfficeKind = 'governor' | 'chief_secretary'
export type PlaceEnding = 'resigned' | 'removed' | 'replaced' | 'unknown'

/** One term of an office of a place. The gazettes print the name; `person_key` is set only when it is a person of the civic record. */
export type PlaceTerm = {
  name: string
  person_key: string | null
  /** null: the start is not in the archive */
  from: string | null
  /** null: in office, as far as the gazettes say */
  to: string | null
  /** false: `to` is the day by which the term had ended, not the day it ended */
  end_known: boolean
  ended_by: PlaceEnding | null
  in_office: boolean
  evidence: EvidenceRef | null
  end_evidence: EvidenceRef | null
}
export type PlaceOffice = {
  office_kind: PlaceOfficeKind
  /** the place the office is of: the place asked for, or its province */
  place: PlaceRef
  scope: 'self' | 'ancestor'
  holder: PlaceTerm | null
  /** newest first, the holder included */
  terms: PlaceTerm[]
}
export type PlaceGazette = {
  doc_id: string
  number: string | null
  issued_on: string
  /** the title as published; never body text */
  title: string | null
  title_si: string | null
  title_ta: string | null
  kind: string
  /** title, number, date and place only */
  restricted: boolean
}
export type PlaceIssuer = {
  key: string
  label: string
  body_kind: 'ministry' | 'department' | 'presidential_secretariat' | 'elections' | 'provincial' | 'district_secretariat' | 'divisional_secretariat' | 'local_authority' | 'other'
  count: number
  last_issued: string
  family_key: string | null
  /** the ministry's heading in the structure in force on `at` */
  portfolio_key: string | null
  at: string | null
  entity_key: string | null
}
export type PlaceGovernment = {
  place: PlaceRef
  ancestors: PlaceRef[]
  offices: PlaceOffice[]
  /** offices of this place that are not appointed by gazette, so no holder can be shown */
  not_gazetted: ('district_secretary' | 'divisional_secretary')[]
  gazettes: {
    total: number
    restricted: number
    by_kind: { kind: string; label: string; count: number; restricted: boolean }[]
    by_year: { year: number; count: number; restricted: number }[]
    recent: PlaceGazette[]
    search: string
  }
  issuers: { named: number; items: PlaceIssuer[] }
  archive_from: string | null
}

export type FamilyPlaces = {
  family_key: string
  gazettes: number
  placed: number
  first_year: number | null
  last_year: number | null
  places: (PlaceRef & { count: number; last_issued: string })[]
}

/** A place-bound office a person of the civic record held (part of `/v2/civic/persons/{key}`). */
export type PersonPlaceOffice = PlaceTerm & { office_kind: PlaceOfficeKind; place: PlaceRef }

const HOUR = 60 * 60 * 1000

/** The levels the engine links government to: province, district, divisional secretariat. */
export const hasPlaceGovernment = (level: number) => level >= 1 && level <= 3

export const placeGovernmentQuery = (pcode: string, enabled = true) =>
  queryOptions({
    queryKey: ['places', 'government', pcode],
    queryFn: () => read<PlaceGovernment>(`/v2/places/${encodeURIComponent(pcode)}/government`, {}, () => mockPlaces.government(pcode)),
    staleTime: HOUR,
    enabled,
    retry: false,
  })

export const familyPlacesQuery = (family: string | null | undefined) =>
  queryOptions({
    queryKey: ['places', 'family', family],
    queryFn: () => read<FamilyPlaces>(`/v2/civic/portfolio-families/${encodeURIComponent(family ?? '')}/places`, {}, () => mockPlaces.family(family ?? '')),
    staleTime: HOUR,
    enabled: !!family,
    retry: false,
  })
