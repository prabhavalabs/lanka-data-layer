import { queryOptions } from '@tanstack/react-query'
import generated from '@/data/credits.generated.json'
import { apiAvailable, getJson } from '@/api/http'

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
        const all = await getJson<{ id: string; title: string; published?: boolean }[]>('/v2/catalog')
        return all.filter((d) => d.published).map((d) => ({ id: d.id, title: d.title }))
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
const LABELS: Record<string, string> = {
  'cc-by-4.0': 'CC BY 4.0',
  'cc-by-igo-3.0': 'CC BY 3.0 IGO',
  'cc-by-sa-3.0-igo': 'CC BY-SA 3.0 IGO',
  'cc-by-sa-4.0': 'CC BY-SA 4.0',
  'cc-by-nc-4.0': 'CC BY-NC 4.0',
  'cc0-1.0': 'CC0 1.0',
  'odbl-1.0': 'ODbL 1.0',
  'cdla-permissive-2.0': 'CDLA Permissive 2.0',
  'public-domain': 'Public domain',
  'eupl-1.2': 'EUPL 1.2',
  mit: 'MIT',
  'mit-code': 'code MIT',
  'lk-gov-unstated': 'No reuse licence stated',
  'nasa-open-data': 'NASA open data policy',
  'gdacs-terms': 'GDACS terms of use',
  'un-terms': 'UN terms of use',
  'imf-terms': 'IMF copyright and terms',
}
const labelOne = (id: string) =>
  LABELS[id] ??
  id
    .replace(/-terms$/, ' terms')
    .replace(/-licence$/, ' licence')
    .replace(/-/g, ' ')
    .replace(/^./, (c) => c.toUpperCase())
export const licenceLabel = (id: string) => id.split('+').map(labelOne).join(' + ')

export const STATUS_LABEL: Record<string, { label: string; variant: 'ok' | 'warn' | 'bad' }> = {
  open: { label: 'Open', variant: 'ok' },
  attribution: { label: 'Open with attribution', variant: 'ok' },
  permission_unclear: { label: 'Permission unclear', variant: 'warn' },
  restricted: { label: 'Restricted: link only', variant: 'bad' },
}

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
