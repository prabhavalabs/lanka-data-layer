// The timeline's one coordinate system: days since 1 Jan 2010 times pixels-per-day, plus the fixed row geometry.
import { lazyMap } from '@/api/civic'
import { i18n, intlLocale } from '@/i18n'
import { fmtDate } from '@/lib/format'
import { fmtDay, isoDay, parseDay } from '../shared'
import type { Zoom } from '../state'

export const START_ISO = '2010-01-01'
export const DAY = 86_400_000
/** space before 1 Jan 2010 (the "2010" label sits centred on it) and after today (room for the grip) */
export const PAD_L = 24
export const PAD_R = 30
const YEAR_DAYS = 365.25
/** pixels per year at `era` and `close`; `all` fits the box */
export const ZOOMS: Zoom[] = ['all', 'era', 'close']
export const PX_PER_YEAR: Record<Exclude<Zoom, 'all'>, number> = { era: 180, close: 420 }
export const ZOOM_LABEL: Record<Zoom, string> = lazyMap(ZOOMS, (z) => i18n.t(`government:timeline.zoom.${z}`))

const START = parseDay(START_ISO)
export const dayIndex = (iso: string) => Math.round((+parseDay(iso) - +START) / DAY)
export const addDays = (iso: string, n: number) => isoDay(new Date(+parseDay(iso) + n * DAY))
/** "4 December 2026", for screen readers */
export const longDay = (iso: string) => fmtDate(iso, 'long')

export type Scale = {
  ppd: number
  /** days from the start to today */
  days: number
  width: number
  endIso: string
  x(iso: string): number
  /** the day under a pixel, clamped to the strip */
  iso(x: number): string
}

export function ppdFor(zoom: Zoom, viewport: number, days: number) {
  return zoom === 'all' ? Math.max(0.01, (viewport - PAD_L - PAD_R) / days) : PX_PER_YEAR[zoom] / YEAR_DAYS
}

export function makeScale(ppd: number, endIso: string, viewport: number): Scale {
  const days = dayIndex(endIso)
  const raw = PAD_L + days * ppd + PAD_R
  // at "All years" the strip is exactly the box, so there is nothing to scroll (and no sub-pixel overflow)
  const width = Math.abs(raw - viewport) < 1 ? viewport : Math.ceil(raw)
  return {
    ppd,
    days,
    width,
    endIso,
    x: (iso) => PAD_L + dayIndex(iso) * ppd,
    iso: (x) => addDays(START_ISO, Math.min(Math.max(Math.round((x - PAD_L) / ppd), 0), days)),
  }
}

/** Heights of the rows, from the top. The phone drops the left gutter and tightens every row. */
export type Geo = { faces: number; full: number; chg: number; axis: number; height: number; mark: number; tick: number }
export const geoFor = (compact: boolean): Geo => {
  const faces = compact ? 36 : 44
  const full = compact ? 44 : 56
  const chg = compact ? 28 : 36
  const axis = faces + full + chg
  return { faces, full, chg, axis, height: axis + (compact ? 32 : 36), mark: full - 16, tick: 16 }
}

export type Quarter = { key: string; from: string; to: string; label: string; ids: string[]; applied: string[]; pending: string[] }
/** "Jan", "Feb" ... for month 0 to 11, in the active language. */
const monthNames = new Map<string, string[]>()
function monthShort(m: number): string {
  const locale = intlLocale()
  let names = monthNames.get(locale)
  if (!names) {
    const f = new Intl.DateTimeFormat(locale, { month: 'short', timeZone: 'UTC' })
    names = Array.from({ length: 12 }, (_, i) => f.format(new Date(Date.UTC(2020, i, 1))))
    monthNames.set(locale, names)
  }
  return names[m]
}
export function quarterOf(iso: string) {
  const y = Number(iso.slice(0, 4))
  const q = Math.floor((Number(iso.slice(5, 7)) - 1) / 3)
  const start = `${y}-${String(q * 3 + 1).padStart(2, '0')}-01`
  const next = q === 3 ? `${y + 1}-01-01` : `${y}-${String(q * 3 + 4).padStart(2, '0')}-01`
  return { key: `${y}-Q${q + 1}`, from: start, to: next, label: i18n.t('government:timeline.quarter', { from: monthShort(q * 3), to: monthShort(q * 3 + 2), year: y }) }
}

export type Tick = { iso: string; label?: string; major: boolean }
/** Axis ticks: a year each (label every 2 years) at All years; year labels and quarter ticks at By term; months at By month. */
export function axisTicks(zoom: Zoom, endIso: string): Tick[] {
  const endY = Number(endIso.slice(0, 4))
  const out: Tick[] = []
  for (let y = 2010; y <= endY; y++) {
    if (zoom === 'close') {
      for (let m = 0; m < 12; m++) {
        const iso = `${y}-${String(m + 1).padStart(2, '0')}-01`
        if (iso > endIso) break
        out.push({ iso, label: m === 0 ? String(y) : monthShort(m), major: m === 0 })
      }
    } else if (zoom === 'era') {
      for (let m = 0; m < 12; m += 3) {
        const iso = `${y}-${String(m + 1).padStart(2, '0')}-01`
        if (iso > endIso) break
        out.push({ iso, label: m === 0 ? String(y) : undefined, major: m === 0 })
      }
    } else out.push({ iso: `${y}-01-01`, label: y % 2 === 0 ? String(y) : undefined, major: true })
  }
  return out
}

/** The tooltip and readout sentence for a span of days, e.g. "27 Sep 2024 to 25 Nov 2024". */
export const spanText = (a: string, b: string) => i18n.t('government:timeline.span', { from: fmtDay(a), to: fmtDay(b) })
