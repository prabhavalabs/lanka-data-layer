import { queryOptions } from '@tanstack/react-query'
import generated from '@/data/credits.generated.json'
import { apiAvailable, getAll } from '@/api/http'
import { i18n } from '@/i18n'

/* ---------------- what scripts/build-credits.mjs writes ---------------- */
export type LicenceStatus = 'open' | 'attribution' | 'permission_unclear' | 'restricted'
export type RegistrySource = {
  id: string
  publisher: string
  title: string
  homepage: string
  status: 'active' | 'planned' | 'blocked' | string
  licence: { id: string; status: LicenceStatus | string; url: string | null; attribution: string | null }
  datasets: string[]
}
export type PackageRow = { name: string; version: string; license: string | null; homepage: string; scope: 'library' | 'font' | 'tool' }
export const SOURCES = generated.sources as RegistrySource[]
export const PACKAGES = generated.packages as PackageRow[]

/* ---------------- which datasets the live site publishes ---------------- */
export type PublishedDataset = { id: string; title: string }
/** The datasets the engine publishes right now, or null when it cannot be reached (the page then falls back to the registry's `active` sources). */
export const publishedQuery = () =>
  queryOptions({
    queryKey: ['credits', 'published'],
    staleTime: 60 * 60 * 1000,
    queryFn: async (): Promise<PublishedDataset[] | null> => {
      if (!(await apiAvailable())) return null
      try {
        const { items } = await getAll<{ id: string; title: string; published?: boolean }>('/v2/datasets')
        return items.filter((d) => d.published !== false).map((d) => ({ id: d.id, title: d.title }))
      } catch {
        return null
      }
    },
  })

/* ---------------- categories ---------------- */
export type CategoryId = 'official' | 'international' | 'community'

/** Sri Lankan government publishers state no reuse licence (`lk-gov-unstated`); the `mit-code+` ones are open-source scrapers that republish them. */
export function categoryOf(s: RegistrySource): CategoryId {
  if (s.licence.id.startsWith('mit-code+') || s.id.startsWith('nuuuwan-')) return 'community'
  if (s.licence.id === 'lk-gov-unstated') return 'official'
  return 'international'
}

export type SourceView = RegistrySource & {
  category: CategoryId
  inUse: boolean
  /** datasets we publish from this source, with their titles */
  published: PublishedDataset[]
}

/** Sources worth crediting: those with a published dataset, or, without the API, the registry's `active` ones. Blocked sources are never listed. */
export function viewSources(published: PublishedDataset[] | null): SourceView[] {
  const byId = new Map((published ?? []).map((d) => [d.id, d]))
  return SOURCES.filter((s) => s.status !== 'blocked').map((s) => {
    const pub = s.datasets.flatMap((d) => byId.get(d) ?? [])
    return { ...s, category: categoryOf(s), published: pub, inUse: published ? pub.length > 0 : s.status === 'active' }
  })
}

/* ---------------- licence labels ---------------- */
// Names and abbreviations stay as they are; the few that are words are keys of the `credits` namespace, resolved when the label is asked for.
const LABELS: Record<string, string> = {
  'cc-by-4.0': 'CC BY 4.0',
  'cc-by-igo-3.0': 'CC BY 3.0 IGO',
  'cc-by-sa-3.0-igo': 'CC BY-SA 3.0 IGO',
  'cc-by-sa-4.0': 'CC BY-SA 4.0',
  'cc-by-nc-4.0': 'CC BY-NC 4.0',
  'cc-by-nc-sa-4.0': 'CC BY-NC-SA 4.0',
  'cc-by-nc-sa-3.0-igo': 'CC BY-NC-SA 3.0 IGO',
  'cc0-1.0': 'CC0 1.0',
  'odbl-1.0': 'ODbL 1.0',
  'cdla-permissive-2.0': 'CDLA Permissive 2.0',
  'eupl-1.2': 'EUPL 1.2',
  mit: 'MIT',
}
const capitalise = (x: string) => x.replace(/-/g, ' ').replace(/^./, (c) => c.toUpperCase())
const labelOne = (id: string) => {
  if (LABELS[id]) return LABELS[id]
  switch (id) {
    case 'public-domain':
      return i18n.t('credits:licenceName.publicDomain')
    case 'mit-code':
      return 'code MIT'
    case 'lk-gov-unstated':
      return i18n.t('credits:licenceName.unstated')
    case 'nasa-open-data':
      return i18n.t('credits:licenceName.nasa')
    case 'gdacs-terms':
      return i18n.t('credits:licenceName.gdacs')
    case 'un-terms':
      return i18n.t('credits:licenceName.un')
    case 'imf-terms':
      return i18n.t('credits:licenceName.imf')
    case 'gtfs-licence-unstated':
      return i18n.t('credits:licenceName.gtfs')
  }
  if (id.endsWith('-terms')) return i18n.t('credits:licenceName.terms', { name: capitalise(id.replace(/-terms$/, '')) })
  if (id.endsWith('-licence')) return i18n.t('credits:licenceName.licence', { name: capitalise(id.replace(/-licence$/, '')) })
  return capitalise(id)
}
export const licenceLabel = (id: string) => id.split('+').map(labelOne).join(' + ')

/** the label is the `credits:licenceStatus.<status>` key; an unknown status shows as it is */
export const STATUS_VARIANT: Record<string, 'ok' | 'warn' | 'bad'> = {
  open: 'ok',
  attribution: 'ok',
  permission_unclear: 'warn',
  restricted: 'bad',
}
export const statusLabel = (status: string): string => (status in STATUS_VARIANT ? i18n.t(`credits:licenceStatus.${status as 'open'}`) : status)

/* ---------------- filtering ---------------- */
export const matches = (q: string, ...fields: (string | null | undefined)[]) => {
  const words = q.toLowerCase().split(/\s+/).filter(Boolean)
  if (!words.length) return true
  const hay = fields.filter(Boolean).join(' ').toLowerCase()
  return words.every((w) => hay.includes(w))
}

/**
 * Column spans for a grid of equal-height cards that has no empty cell in its last row: on a 6-track grid the leftover cards
 * widen to share the row (2 per row at md, 3 at lg).
 */
export function levelSpan(i: number, n: number): string {
  const md = n % 2
  const lg = n % 3
  const mdCls = md && i >= n - md ? 'md:col-span-6' : 'md:col-span-3'
  const lgCls = lg && i >= n - lg ? (lg === 1 ? 'lg:col-span-6' : 'lg:col-span-3') : 'lg:col-span-2'
  return `col-span-6 ${mdCls} ${lgCls}`
}
