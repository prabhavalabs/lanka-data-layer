// Number formatting for the workspace: one function, driven by the unit a column declares.
import { fmtCompact, fmtDate, fmtInt, fmtNum, fmtRelative } from '@/lib/format'

/** A value without its unit, for axes, legends and tables. */
export function fmt(v: number | null | undefined, unit = ''): string {
  if (v == null || !Number.isFinite(v)) return '—'
  switch (unit) {
    case 'LKR/perch':
      return Math.abs(v) >= 1e6 ? `${fmtNum(v / 1e6, Math.abs(v) >= 1e7 ? 1 : 2)}M` : `${fmtInt(Math.round(v / 1e3))}k`
    case 'm':
      return fmtNum(v, 2, 2)
    case '%':
      return fmtNum(v, Math.abs(v) >= 100 ? 0 : 1, Math.abs(v) >= 100 ? 0 : 1)
    case 'min':
      return fmtNum(v, Math.abs(v) >= 100 ? 0 : 1)
    case 'people':
    case 'households':
    case 'count':
      return Math.abs(v) >= 100_000 ? fmtCompact(v) : fmtInt(v)
    case 'per km²':
    case 'mm':
    case 'beds':
    case 'trains':
    case 'perches':
      return fmtInt(v)
    default: {
      const a = Math.abs(v)
      return a >= 100_000 ? fmtCompact(v) : a >= 100 ? fmtInt(v) : a >= 10 ? fmtNum(v, 1) : fmtNum(v, 2)
    }
  }
}
/** The unit as it reads after a number. */
export function unitSuffix(unit: string): string {
  switch (unit) {
    case 'per km²':
      return '/km²'
    case 'LKR/perch':
      return 'LKR / perch'
    default:
      return unit
  }
}
/** A value with its unit, for tooltips. */
export const fmtWith = (v: number | null | undefined, unit = '') => {
  const s = fmt(v, unit)
  if (s === '—' || !unit) return s
  if (unit === '%') return `${s}%`
  if (unit === 'LKR/perch') return `LKR ${s}`
  return `${s} ${unitSuffix(unit)}`
}
export const pct = (v: number, d = 0) => `${Math.round(v * 100 * 10 ** d) / 10 ** d}%`
export function ago(iso: string): string {
  const s = Math.max(0, (Date.now() - new Date(iso).getTime()) / 1000)
  return s < 86400 * 30 ? fmtRelative(-s) : fmtDate(iso, 'medium')
}
