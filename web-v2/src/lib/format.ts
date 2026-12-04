// Locale-aware number and date formatting. Every helper reads the active language (en-LK, si-LK, ta-LK) when it is called,
// so call sites stay plain functions. A component that renders them re-renders on a language switch as long as it also uses
// `useTranslation` or `useLang` (nearly all do); a memoised component that does not should call `useLang()` itself.
//
// Never format a number or a date by hand (`toFixed`, `toLocaleString('en')`, `'en-GB'`): use these.
import { currentLang, intlLocale } from '@/i18n'
import { formatIndic } from '@/i18n/months'

const cache = new Map<string, Intl.NumberFormat | Intl.DateTimeFormat | Intl.ListFormat | Intl.RelativeTimeFormat>()
function memo<T extends Intl.NumberFormat | Intl.DateTimeFormat | Intl.ListFormat | Intl.RelativeTimeFormat>(kind: string, opts: object, make: (locale: string) => T): T {
  const locale = intlLocale(currentLang())
  const key = `${kind}|${locale}|${JSON.stringify(opts)}`
  let f = cache.get(key)
  if (!f) {
    f = make(locale)
    cache.set(key, f)
  }
  return f as T
}
// Western digits (0-9) in every language, as the gazettes and the census print them
const nf = (opts: Intl.NumberFormatOptions) => memo('n', opts, (l) => new Intl.NumberFormat(l, { numberingSystem: 'latn', ...opts }))

/** A number with an explicit number of decimals (min..max). The general-purpose replacement for toFixed / toLocaleString. */
export const fmtNum = (n: number, maxDecimals = 0, minDecimals = 0) => nf({ minimumFractionDigits: minDecimals, maximumFractionDigits: Math.max(maxDecimals, minDecimals) }).format(n)
export const fmtInt = (n: number) => nf({ maximumFractionDigits: 0 }).format(n)
export const fmt1 = (n: number) => nf({ maximumFractionDigits: 1, minimumFractionDigits: 1 }).format(n)
export const fmt2 = (n: number) => nf({ maximumFractionDigits: 2, minimumFractionDigits: 2 }).format(n)
export const fmtCompact = (n: number) => nf({ notation: 'compact', maximumFractionDigits: 1 }).format(n)
/** Area: whole km² from 10 up, otherwise up to two decimals so small GN divisions don't read as 0. */
export const fmtArea = (n: number) => (Math.abs(n) >= 10 ? fmtInt(n) : fmtNum(n, 2))
export const fmtPct = (n: number, d = 1) => `${fmtNum(n, d, d)}%`
export const fmtSigned = (n: number, d = 1) => `${n > 0 ? '+' : n < 0 ? '−' : ''}${fmtNum(Math.abs(n), d, d)}`
/** Significant digits (3 by default), for values whose magnitude varies widely. */
export const fmtSig = (n: number, digits = 3) => nf({ maximumSignificantDigits: digits }).format(n)

export function fmtValue(v: number, unit: string): string {
  switch (unit) {
    case 'people':
    case 'households':
    case 'count':
      return v >= 100_000 ? fmtCompact(v) : fmtInt(v)
    case '%':
      return fmtPct(v)
    case 'per km²':
      return fmtInt(v)
    case 'min':
      return `${fmt1(v)} min`
    case 'mm':
      return `${fmtInt(v)} mm`
    case 'km²':
      return `${fmtArea(v)} km²`
    default:
      return Math.abs(v) >= 100 ? fmtInt(v) : fmt1(v)
  }
}

export const fmtCoord = (lat: number, lon: number) =>
  `${fmtNum(Math.abs(lat), 4, 4)}°${lat >= 0 ? 'N' : 'S'} ${fmtNum(Math.abs(lon), 4, 4)}°${lon >= 0 ? 'E' : 'W'}`

export const slugify = (s: string) => s.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/(^-|-$)/g, '')

/* ---------------- dates ---------------- */
export type DateStyle = 'long' | 'medium' | 'short' | 'monthYear' | 'year' | 'weekday'
const DATE_OPTS: Record<DateStyle, Intl.DateTimeFormatOptions> = {
  long: { day: 'numeric', month: 'long', year: 'numeric' },
  medium: { day: 'numeric', month: 'short', year: 'numeric' },
  short: { day: 'numeric', month: 'short' },
  monthYear: { month: 'long', year: 'numeric' },
  year: { year: 'numeric' },
  weekday: { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' },
}
const DAY_ONLY = /^\d{4}-\d{2}-\d{2}$/
/** A date: a Date, an ISO timestamp, or a plain `YYYY-MM-DD` day (read as that calendar day, never shifted by the time zone).
 * English uses Intl (en-LK); Sinhala and Tamil use our own month tables (src/i18n/months.ts), because Intl's month names are wrong for official Sri Lankan use. */
export function fmtDate(d: string | number | Date | null | undefined, style: DateStyle = 'long'): string {
  if (d == null || d === '') return '—'
  const dayOnly = typeof d === 'string' && DAY_ONLY.test(d)
  const date = d instanceof Date ? d : new Date(dayOnly ? `${d}T00:00:00Z` : d)
  if (Number.isNaN(+date)) return typeof d === 'string' ? d : '—'
  const lang = currentLang()
  if (lang !== 'en' && style !== 'weekday') {
    const [y, m, day] = dayOnly ? [date.getUTCFullYear(), date.getUTCMonth(), date.getUTCDate()] : [date.getFullYear(), date.getMonth(), date.getDate()]
    return formatIndic(lang, style, y, m, day)
  }
  const base = lang === 'en' ? DATE_OPTS[style] : DATE_OPTS.long
  const opts: Intl.DateTimeFormatOptions = { ...base, numberingSystem: 'latn', ...(dayOnly ? { timeZone: 'UTC' } : {}) }
  return memo('d', opts, (l) => new Intl.DateTimeFormat(l, opts)).format(date)
}
/** "18 Nov 2024 – 10 Oct 2025" (en) / "2024 නොවැ. 18 – 2025 ඔක්. 10" (si). `to` null = open-ended: pass the translated word for "today" as `until`. */
export const fmtDateRange = (from: string | Date, to: string | Date | null | undefined, until: string, style: DateStyle = 'medium') => `${fmtDate(from, style)} – ${to ? fmtDate(to, style) : until}`
export function fmtDateTime(d: string | number | Date): string {
  const date = new Date(d)
  const time: Intl.DateTimeFormatOptions = { hour: '2-digit', minute: '2-digit', numberingSystem: 'latn' }
  return `${fmtDate(date, 'medium')} ${memo('d', time, (l) => new Intl.DateTimeFormat(l, time)).format(date)}`
}
/** "3 days ago" / "in 2 hours" from a duration in seconds (negative = past). Picks the unit. */
export function fmtRelative(seconds: number): string {
  const rtf = memo('r', {}, (l) => new Intl.RelativeTimeFormat(l, { numeric: 'auto', numberingSystem: 'latn' } as Intl.RelativeTimeFormatOptions))
  const a = Math.abs(seconds)
  if (a < 50) return rtf.format(0, 'second')
  if (a < 3600) return rtf.format(Math.round(seconds / 60), 'minute')
  if (a < 86400) return rtf.format(Math.round(seconds / 3600), 'hour')
  if (a < 86400 * 30) return rtf.format(Math.round(seconds / 86400), 'day')
  if (a < 86400 * 365) return rtf.format(Math.round(seconds / (86400 * 30)), 'month')
  return rtf.format(Math.round(seconds / (86400 * 365)), 'year')
}
/** "A, B and C" in the language's own list grammar. */
export const fmtList = (items: string[], type: 'conjunction' | 'disjunction' = 'conjunction') =>
  memo('l', { type }, (l) => new Intl.ListFormat(l, { style: 'long', type })).format(items)
