// Rupee amounts for the Public finances page. Every amount is held in Rs million and shown in the unit that keeps the
// number short: trillions from a million million, billions from a thousand million, otherwise millions.
import { i18n } from '@/i18n'
import { fmtInt, fmtNum, fmtPct } from '@/lib/format'

const t = (key: 'trn' | 'bn' | 'mn' | 'axisTrn' | 'axisBn', n: string) => i18n.t(`finances:fmt.${key}`, { n })

/** Expand stored millions to whole rupees, without claiming precision beyond the published scale. */
export const fmtFull = (mn: number) => `LKR ${fmtInt(mn * 1e6)}`

/** "Rs 5.49 trn", "Rs 748 bn", "Rs 912 mn"; a deficit keeps its minus sign. */
export function fmtRs(mn: number): string {
  const a = Math.abs(mn)
  const sign = mn < 0 ? '−' : ''
  if (a >= 1e6) return t('trn', `${sign}${fmtNum(a / 1e6, a >= 1e7 ? 1 : 2, a >= 1e7 ? 1 : 2)}`)
  if (a >= 1e3) return t('bn', `${sign}${a >= 1e5 ? fmtInt(a / 1e3) : fmtNum(a / 1e3, 1, 1)}`)
  if (a > 0 && a < 1) return fmtFull(mn)
  return t('mn', `${sign}${fmtInt(a)}`)
}

/** The same without "Rs", for axis ticks. */
export function fmtAxis(mn: number): string {
  const a = Math.abs(mn)
  const sign = mn < 0 ? '−' : ''
  if (a >= 1e6) return t('axisTrn', `${sign}${fmtNum(a / 1e6, 1)}`)
  if (a >= 1e3) return t('axisBn', `${sign}${fmtInt(a / 1e3)}`)
  return `${sign}${fmtInt(a)}`
}

/** A share: one decimal, signed when asked ("+2.3%"). */
export const fmtShare = (v: number, d = 1) => fmtPct(v, d)
export const fmtShareSigned = (v: number, d = 1) => `${v < 0 ? '−' : ''}${fmtPct(Math.abs(v), d)}`
/** A year's label for a chart: the plain year. */
export const fmtYear = (y: number) => String(y)
