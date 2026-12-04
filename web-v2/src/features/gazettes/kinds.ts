import { useTranslation } from 'react-i18next'

/** The API's kind ids, in the order the filter lists them. */
export const KIND_IDS = ['appointments', 'regulations', 'elections', 'other', 'land_acquisition', 'land_title_settlement', 'designation_lists'] as const
export type KindId = (typeof KIND_IDS)[number]
/** Matched by title, number, date and place only: the server never indexes their text. `/v2/gazettes/meta` confirms the same set. */
export const RESTRICTED_KINDS: ReadonlySet<string> = new Set<KindId>(['land_acquisition', 'land_title_settlement', 'designation_lists'])
export const isKind = (v: string): v is KindId => (KIND_IDS as readonly string[]).includes(v)

/** The kind's name in the reader's language; an id this build does not know shows the API's own label. */
export function useKindLabel() {
  const { t } = useTranslation('gazettes')
  // i18n-used: gazettes:kind.
  return (id: string, fallback?: string) => (isKind(id) ? t(`kind.${id}`) : (fallback ?? id))
}
