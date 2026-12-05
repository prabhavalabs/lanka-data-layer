// Unit names by p-code, for the places a frame's codes are listed outside the map (the scatter, tables):
// `GET /v2/units?level=` pages through every unit of a level by `links.next` (up to 20,000 a page, so one request
// even for the 14,043 GN divisions), cached for the session and revalidated by its ETag.
import { getAll } from '@/api/http'
import { currentLang } from '@/i18n'
import { pickLocalized, unitNames } from '@/i18n/localized'

export type Unit = { pcode: string; level: number; parent: string | null; name_en: string; name_si: string | null; name_ta: string | null; centroid: [number, number]; area_km2: number | null }
const PAGE = 20_000
const byLevel = new Map<string, Promise<Unit[]>>()

/** Every unit of a level, optionally within a parent; `centroid` is `[lon, lat]`. */
export function units(level: number, parent?: string): Promise<Unit[]> {
  const key = `${level}|${parent ?? ''}`
  let p = byLevel.get(key)
  if (!p) {
    p = getAll<Unit>('/v2/units', { level, parent, limit: PAGE }, { key: 'units' }).then((r) => r.items)
    p.catch(() => byLevel.delete(key))
    byLevel.set(key, p)
  }
  return p
}
/** Names of every unit at a level, in the active language (Sinhala/Tamil where the unit has one, else English). Put the language in any query key that caches the result. */
export const areaNames = async (level: number, lang = currentLang()): Promise<Map<string, string>> =>
  new Map((await units(level)).map((u) => [u.pcode, pickLocalized(unitNames(u), lang).text]))
