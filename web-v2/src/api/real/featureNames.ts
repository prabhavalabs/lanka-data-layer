// How many of a feature dataset's features carry a name in the source, by kind. Read from the columnar points
// (`/v2/features/{id}/points?fields=kind,name&format=arrow`: one row per feature, its name null when the source
// has none), so the share is counted, never estimated. A larger dataset is not read for this: the request
// grows with it, and a share of a road network is not worth megabytes.
import { getBytes } from '@/api/http'

/** The most features read to count their names (the columnar points serve up to 250,000). */
export const NAMES_MAX = 50_000
export type NamedKind = { kind: string; n: number; named: number }

export const namesQuery = (dataset: string, rows: number, enabled: boolean) => ({
  queryKey: ['names', dataset],
  queryFn: async (): Promise<NamedKind[]> => {
    const [{ tableFromIPC }, res] = await Promise.all([import('apache-arrow'), getBytes(`/v2/features/${encodeURIComponent(dataset)}/points?fields=kind,name&format=arrow`)])
    const table = tableFromIPC(new Uint8Array(await res.arrayBuffer()))
    const kind = table.getChild('kind')
    const name = table.getChild('name')
    const by = new Map<string, NamedKind>()
    for (let i = 0; i < table.numRows; i++) {
      const k = String(kind?.get(i) ?? '')
      const row = by.get(k) ?? { kind: k, n: 0, named: 0 }
      row.n++
      const v = name?.get(i)
      if (typeof v === 'string' && v.trim()) row.named++
      by.set(k, row)
    }
    return [...by.values()].filter((r) => r.kind).sort((a, b) => b.n - a.n)
  },
  staleTime: 60 * 60 * 1000,
  retry: false,
  enabled: enabled && rows > 0 && rows <= NAMES_MAX,
})
