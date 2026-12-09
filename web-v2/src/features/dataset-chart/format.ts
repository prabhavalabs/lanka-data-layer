// Number, unit and period formatting for the dataset chart, and the plain-language read-outs.
import type { RawIndicator } from '@/api/real/series'
import { i18n, intlLocale } from '@/i18n'
import { fmtCompact, fmtDate, fmtInt, fmtNum, fmtSig, fmtSigned } from '@/lib/format'

/** Translate with the `dataset` namespace outside a component. Call it while rendering (not at module load) so it follows the language. */
export const td = (key: string, opts?: Record<string, unknown>): string => String(i18n.t(`dataset:${key}` as never, opts as never))

const LEVEL_KEYS = ['country', 'province', 'district', 'ds', 'gn'] as const
const levelKey = (level: number) => LEVEL_KEYS[Math.min(Math.max(level, 0), LEVEL_KEYS.length - 1)]
/** "district", "DS division": the name of one admin level, singular / plural / as a short tab label. */
export const levelSingular = (level: number) => td(`chart.level.singular.${levelKey(level)}`)
export const levelPlural = (level: number) => td(`chart.level.plural.${levelKey(level)}`)
export const levelShort = (level: number) => td(`chart.level.short.${levelKey(level)}`)

/** A plain `YYYY-MM-DD` day in the reader's format; anything else (a year, free text) as it is. */
export const fmtDay = (s: string | null | undefined): string => (s && /^\d{4}-\d{2}-\d{2}$/.test(s) ? fmtDate(s, 'medium') : (s ?? ''))
/** An ISO timestamp as "4 Dec 2026 09:30 UTC" in the reader's format; anything that is not one as it is. */
export function fmtUtc(s: string): string {
  const m = /^(\d{4}-\d{2}-\d{2})[T ](\d{2}:\d{2})/.exec(s)
  return m ? `${fmtDate(m[1], 'medium')} ${m[2]} UTC` : s
}


/** A number for a label: compact from a million, grouped to the unit from a thousand, then as many decimals as read well. */
export function numShort(v: number): string {
  const a = Math.abs(v)
  if (a >= 1e6) return fmtCompact(v)
  if (a >= 1000) return fmtInt(v)
  if (a >= 10) return fmtNum(v, 1)
  if (a >= 1) return fmtNum(v, 2)
  return a === 0 ? '0' : fmtSig(v, 3)
}
/** A number for a table: every digit that is meaningful. */
export function numFull(v: number): string {
  return Math.abs(v) >= 1000 ? fmtInt(v) : numShort(v)
}

export type ValueFormat = {
  /** a value for a bar label or axis tick */
  short: (v: number) => string
  /** a value for a table cell */
  full: (v: number) => string
  /** a value inside a sentence, with its unit word ("2.4M persons") */
  say: (v: number) => string
  /** the unit as a heading ("persons", "percent") */
  unit: string
  /** the unit is a percentage (its heading is the translated word, so compare with this) */
  isPct: boolean
}

const PREFIX: Record<string, string> = { USD: 'US$ ', LKR: 'Rs ' }
const unwanted = /\(|various|unitless|^count$/i

/** Formatters for an indicator's unit. `unit_mult` is the power of ten its stored values are in (6: millions). */
export function valueFormat(ind: Pick<RawIndicator, 'unit' | 'unit_label' | 'unit_mult'>): ValueFormat {
  const mult = 10 ** (ind.unit_mult || 0)
  const prefix = PREFIX[ind.unit] ?? ''
  const pct = ind.unit === '%'
  const word = pct || prefix || unwanted.test(ind.unit_label ?? '') ? '' : (ind.unit_label ?? '')
  const wrap = (n: (v: number) => string) => (v: number) => `${v < 0 ? '−' : ''}${prefix}${n(Math.abs(v * mult))}${pct ? '%' : ''}`
  const short = wrap(numShort)
  const full = wrap(numFull)
  return { short, full, say: (v) => (word ? `${short(v)} ${word}` : short(v)), unit: pct ? td('chart.unit.percent') : ind.unit_label || ind.unit, isPct: pct }
}

/* ------------------------------ periods ------------------------------ */
/** "2026-09" to "Sep 2026", "2026-09-24" to "24 Sep 2026", "2026-Q3" to "Q3 2026"; a year stays. Month names follow the language. */
export function periodLabel(p: string): string {
  let m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(p)
  if (m) return fmtDate(p, 'medium')
  m = /^(\d{4})-(\d{2})$/.exec(p)
  if (m) return new Intl.DateTimeFormat(intlLocale(), { month: 'short', year: 'numeric', timeZone: 'UTC' }).format(new Date(Date.UTC(+m[1], +m[2] - 1, 1)))
  m = /^(\d{4})-Q(\d)$/.exec(p)
  if (m) return td('chart.quarter', { q: m[2], year: m[1] })
  return p
}
/** A period as the date it starts on (UTC), for a time axis; null when it is not one of the engine's period forms. */
export function periodDate(p: string): Date | null {
  let m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(p)
  if (m) return new Date(Date.UTC(+m[1], +m[2] - 1, +m[3]))
  m = /^(\d{4})-(\d{2})$/.exec(p)
  if (m) return new Date(Date.UTC(+m[1], +m[2] - 1, 1))
  m = /^(\d{4})-Q(\d)$/.exec(p)
  if (m) return new Date(Date.UTC(+m[1], (+m[2] - 1) * 3, 1))
  m = /^(\d{4})$/.exec(p)
  return m ? new Date(Date.UTC(+m[1], 0, 1)) : null
}
/** The periods from the first to the last at the indicator's own step, so a gap in the data is a gap in the line. */
export function fillPeriods(periods: string[], type: string): string[] {
  if (periods.length < 2) return periods
  const a = periods[0]
  const b = periods[periods.length - 1]
  const out: string[] = []
  if (type === 'year' && /^\d{4}$/.test(a) && /^\d{4}$/.test(b)) {
    if (+b - +a > 500) return periods
    for (let y = +a; y <= +b; y++) out.push(String(y))
    return out
  }
  if (type === 'month' && /^\d{4}-\d{2}$/.test(a) && /^\d{4}-\d{2}$/.test(b)) {
    let y = +a.slice(0, 4)
    let m = +a.slice(5)
    while (`${y}-${String(m).padStart(2, '0')}` <= b && out.length < 3000) {
      out.push(`${y}-${String(m).padStart(2, '0')}`)
      if (++m > 12) (m = 1), y++
    }
    return out
  }
  if (type === 'day' && /^\d{4}-\d{2}-\d{2}$/.test(a) && /^\d{4}-\d{2}-\d{2}$/.test(b)) {
    const d = periodDate(a)!
    const end = periodDate(b)!
    while (d <= end && out.length < 4000) {
      out.push(d.toISOString().slice(0, 10))
      d.setUTCDate(d.getUTCDate() + 1)
    }
    return out
  }
  return periods
}

/* ------------------------------ dims ------------------------------ */
export const TOTALS = new Set(['total', 'all', 'overall'])
export const humanise = (s: string) => {
  const t = s.replace(/_/g, ' ')
  return t.charAt(0).toUpperCase() + t.slice(1)
}
const ID = /^[a-z0-9_]+$/
/** A dimension id ("sex", "age_group") as a name: translated when we know it, otherwise as the English the API gives. */
export const dimLabel = (s: string) => (ID.test(s) ? td(`chart.dim.${s}`, { defaultValue: humanise(s) }) : humanise(s))

/* ------------------------------ statistics ------------------------------ */
export function medianOf(sorted: number[]): number {
  const n = sorted.length
  return n % 2 ? sorted[(n - 1) / 2] : (sorted[n / 2 - 1] + sorted[n / 2]) / 2
}

export type Ranked = { pcode: string; name: string; value: number | null }

/** "Colombo has the highest value (X), 3.2× the lowest (Y). The median district is Z." */
export function rankingReadout(rows: Ranked[], f: ValueFormat, label: string, level: number, national: number | null, period: string): string {
  const have = rows.filter((r): r is Ranked & { value: number } => r.value !== null).sort((a, b) => b.value - a.value)
  // no period (a snapshot, or none chosen yet): the sentence leaves it out rather than ending "in ."
  const when = period ? periodLabel(period) : ''
  if (have.length === 0) return when ? td('chart.readout.none', { label, period: when }) : td('chart.readout.noneNoPeriod', { label })
  const hi = have[0]
  const lo = have[have.length - 1]
  const missing = rows.length - have.length
  if (have.length === 1) return td('chart.readout.single', { name: hi.name, value: f.say(hi.value), label, period: periodLabel(period) })
  const med = medianOf(have.map((r) => r.value).reverse())
  const ratio = lo.value > 0 && hi.value > 0 ? hi.value / lo.value : null
  const high =
    ratio && ratio >= 1.05
      ? td('chart.readout.highRatio', { name: hi.name, value: f.say(hi.value), ratio: ratio >= 10 ? fmtInt(ratio) : fmtNum(ratio, 1, 1), lowName: lo.name, lowValue: f.say(lo.value) })
      : td('chart.readout.highPlain', { name: hi.name, value: f.say(hi.value), lowName: lo.name, lowValue: f.say(lo.value) })
  const parts = [high, national !== null ? td('chart.readout.medianNational', { level: levelSingular(level), value: f.say(med), national: f.say(national) }) : td('chart.readout.median', { level: levelSingular(level), value: f.say(med) })]
  if (missing) parts.push(td('chart.readout.missing', { count: missing, n: fmtInt(missing), total: fmtInt(rows.length), level: levelPlural(level) }))
  return parts.join(' ')
}

export function trendReadout(name: string, pts: { period: string; value: number | null }[], f: ValueFormat, label: string): string {
  const have = pts.filter((p): p is { period: string; value: number } => p.value !== null)
  if (have.length < 2) return ''
  const first = have[0]
  const last = have[have.length - 1]
  const hi = have.reduce((a, b) => (b.value > a.value ? b : a))
  const lo = have.reduce((a, b) => (b.value < a.value ? b : a))
  const change = first.value !== 0 ? ((last.value - first.value) / Math.abs(first.value)) * 100 : null
  const key = last.value > first.value ? 'rose' : last.value < first.value ? 'fell' : 'flat'
  const pct = change !== null && key !== 'flat' && Math.abs(change) < 1e5 ? ` (${fmtSigned(change, Math.abs(change) >= 10 ? 0 : 1)}%)` : ''
  const parts = [td(`chart.readout.${key}`, { name, label, first: f.say(first.value), firstPeriod: periodLabel(first.period), last: f.say(last.value), lastPeriod: periodLabel(last.period), change: pct })]
  if (hi.period !== last.period || lo.period !== first.period) parts.push(td('chart.readout.extremes', { hi: f.say(hi.value), hiPeriod: periodLabel(hi.period), lo: f.say(lo.value), loPeriod: periodLabel(lo.period) }))
  const missing = pts.length - have.length
  if (missing) parts.push(td('chart.readout.gaps', { count: missing, n: fmtInt(missing) }))
  return parts.join(' ')
}

/** A dimension value ("sri_lankan_tamil") as a name ("Sri Lankan Tamil"); translated when we know it ("male", "urban"). */
export const valueLabel = (s: string) => {
  const plain = s.replace(/_/g, ' ').replace(/(^|\s)([a-z])/g, (_, a: string, b: string) => a + b.toUpperCase())
  return ID.test(s) ? td(`chart.val.${s}`, { defaultValue: plain }) : plain
}
