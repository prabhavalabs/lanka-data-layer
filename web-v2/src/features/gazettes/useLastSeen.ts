// "New since your last visit" without accounts: the newest `issued_on` seen for each search, kept in this browser only.
import { useEffect, useState } from 'react'

const STORE = 'ldl.gazettes.seen'
const KEEP = 40

function read(): Record<string, string> {
  try {
    const v = JSON.parse(localStorage.getItem(STORE) ?? '{}') as unknown
    return v && typeof v === 'object' ? (v as Record<string, string>) : {}
  } catch {
    return {}
  }
}
function write(all: Record<string, string>) {
  try {
    const keys = Object.keys(all)
    for (const k of keys.slice(0, Math.max(0, keys.length - KEEP))) delete all[k]
    localStorage.setItem(STORE, JSON.stringify(all))
  } catch {
    /* private window or blocked storage: nothing is remembered */
  }
}
/** A short stable key for a feed path (its hash, so the stored list does not hold what people searched for). */
export function hashKey(s: string): string {
  let h = 5381
  for (let i = 0; i < s.length; i++) h = ((h << 5) + h + s.charCodeAt(i)) | 0
  return (h >>> 0).toString(36)
}

/**
 * `feedPath` identifies the search; `newest` is the newest `issued_on` it matches (null until known).
 * `seen` is what the reader had seen before this visit; it stays the same during the visit, so the "New" marks do not vanish
 * as the list loads. The newest date is stored once it is known, for the next visit.
 */
export function useLastSeen(feedPath: string, newest: string | null | undefined) {
  const key = hashKey(feedPath)
  const [seen, setSeen] = useState<string | null>(() => read()[key] ?? null)
  const [forKey, setForKey] = useState(key)
  if (forKey !== key) {
    setForKey(key)
    setSeen(read()[key] ?? null)
  }
  useEffect(() => {
    if (!newest) return
    const all = read()
    if (!all[key] || newest > all[key]) {
      delete all[key] // moves it to the end, so the oldest entries are the ones dropped
      all[key] = newest
      write(all)
    }
  }, [key, newest])
  return { seen, isNew: (issuedOn: string) => !!seen && issuedOn > seen }
}
