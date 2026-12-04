import { useTranslation } from 'react-i18next'
import type { TypeFilter } from '@/api/gazettes'

/** The extraordinary gazettes' kinds, derived from the title, in the order the filter lists them. */
const EXTRAORDINARY_KINDS = ['appointments', 'regulations', 'elections', 'other', 'land_acquisition', 'land_title_settlement', 'designation_lists'] as const
/** The sections of the weekly gazette (one kind each), open ones first. */
const WEEKLY_KINDS = ['weekly_general', 'weekly_provincial', 'weekly_local', 'weekly_advertising', 'weekly_trade_marks', 'weekly_legal', 'weekly_lands', 'weekly_other'] as const
/** The API's kind ids, in the order the filter lists them. */
export const KIND_IDS = [...EXTRAORDINARY_KINDS, ...WEEKLY_KINDS, 'act', 'bill'] as const
export type KindId = (typeof KIND_IDS)[number]
/** Matched by title, number, date and place only: the server never indexes their text. `/v2/gazettes/meta` confirms the same set. */
export const RESTRICTED_KINDS: ReadonlySet<string> = new Set<KindId>(['land_acquisition', 'land_title_settlement', 'designation_lists', 'weekly_local', 'weekly_advertising', 'weekly_trade_marks', 'weekly_legal', 'weekly_lands', 'weekly_other'])
export const isKind = (v: string): v is KindId => (KIND_IDS as readonly string[]).includes(v)

/** The kinds a search of a type can return (the kind filter lists these; an Act and a Bill each have only one, so no filter). */
export function kindsOf(type: TypeFilter): readonly KindId[] {
  switch (type) {
    case 'extraordinary':
      return EXTRAORDINARY_KINDS
    case 'weekly':
      return WEEKLY_KINDS
    case 'act':
      return ['act']
    case 'bill':
      return ['bill']
    default:
      return KIND_IDS
  }
}

/** The kind's name in the reader's language; an id this build does not know shows the API's own label. */
export function useKindLabel() {
  const { t } = useTranslation('gazettes')
  // i18n-used: gazettes:kind.
  return (id: string, fallback?: string) => (isKind(id) ? t(`kind.${id}`) : (fallback ?? id))
}
