// Times on the status page: Sri Lanka time (UTC+5:30), "today" and "yesterday" in words, durations in the reader's language.
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { intlLocale, useLang } from '@/i18n'
import { fmtDate, fmtRelative } from '@/lib/format'

const TZ = 'Asia/Colombo'
const OFFSET_MS = 5.5 * 3600 * 1000
const clock = new Map<string, Intl.DateTimeFormat>()

/** The Sri Lanka calendar day of an instant, as YYYY-MM-DD. */
export const colomboDay = (ms: number) => new Date(ms + OFFSET_MS).toISOString().slice(0, 10)
const dayNumber = (day: string) => Date.parse(`${day}T00:00:00Z`) / 86400000

/** "14:02" in Sri Lanka time, with Western digits. */
export function fmtClock(ms: number): string {
  const locale = intlLocale()
  let f = clock.get(locale)
  if (!f) {
    f = new Intl.DateTimeFormat(locale, { hour: '2-digit', minute: '2-digit', hourCycle: 'h23', timeZone: TZ, numberingSystem: 'latn' })
    clock.set(locale, f)
  }
  return f.format(ms)
}

/** A tick that re-renders the caller every `every` ms (and on the first render), for "checked 20 seconds ago". */
export function useNow(every = 10_000): number {
  const [now, setNow] = useState(() => Date.now())
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), every)
    return () => clearInterval(id)
  }, [every])
  return now
}

/** "today at 06:10", "yesterday at 18:27", "3 Dec 2026, 18:14": always Sri Lanka time. */
export function useWhen() {
  const { t } = useTranslation('status')
  const lang = useLang()
  return (iso?: string | null): string => {
    const ms = iso ? Date.parse(iso) : NaN
    if (Number.isNaN(ms)) return t('when.none')
    const time = fmtClock(ms)
    const day = colomboDay(ms)
    const diff = dayNumber(colomboDay(Date.now())) - dayNumber(day)
    if (diff === 0) return t('when.today', { time })
    if (diff === 1) return t('when.yesterday', { time })
    return t('when.dated', { date: fmtDate(day, 'medium'), time, lng: lang })
  }
}

/** "20 seconds ago" for an ISO instant. */
export const useAgo = () => {
  useLang()
  return (iso?: string | null, now = Date.now()): string => {
    const ms = iso ? Date.parse(iso) : NaN
    return Number.isNaN(ms) ? '' : fmtRelative(Math.min(0, (ms - now) / 1000))
  }
}

/** "3 hours 55 minutes": the two largest units. */
export function useDuration() {
  const { t } = useTranslation('status')
  return (seconds: number): string => {
    const s = Math.max(0, Math.round(seconds))
    const d = Math.floor(s / 86400)
    const h = Math.floor((s % 86400) / 3600)
    const m = Math.floor((s % 3600) / 60)
    const units = ([['day', d], ['hour', h], ['minute', m]] as const).filter(([, n]) => n > 0).slice(0, 2)
    if (!units.length) return t('duration.minute', { count: 1 })
    return units.map(([u, n]) => t(`duration.${u}`, { count: n })).join(' ')
  }
}
