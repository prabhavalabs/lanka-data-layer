import { useQueries, useQuery } from '@tanstack/react-query'
import { ExternalLink } from 'lucide-react'
import { useMemo } from 'react'
import { erasQuery, personQuery, portraitSrc, presidentsQuery, type Portrait } from '@/api/civic'
import { Badge } from '@/components/ui/badge'
import { Skeleton } from '@/components/ui/skeleton'
import { SampleMark } from '@/components/common/bits'
import { LicenceLink } from './parts'
import { matches } from './model'

export type PortraitRow = { key: string; name: string; initials: string; portrait: Portrait }

const initialsOf = (n: string) =>
  n
    .split(/\s+/)
    .map((w) => w[0])
    .join('')
    .slice(0, 2)

/** Every person with a licensed portrait: the presidents, then the prime ministers the eras name. Read from the API, never typed in. */
export function usePortraitRows() {
  const presidents = useQuery(presidentsQuery())
  const eras = useQuery(erasQuery())
  const rows = new Map<string, PortraitRow>()
  for (const p of presidents.data?.data ?? []) if (p.portrait && !rows.has(p.person_key)) rows.set(p.person_key, { key: p.person_key, name: p.name, initials: p.initials, portrait: p.portrait })
  const extra = useMemo(() => {
    const seen = new Set((presidents.data?.data ?? []).map((p) => p.person_key))
    return [...new Set((eras.data?.data ?? []).flatMap((e) => (e.prime_minister ? [e.prime_minister.person_key] : [])))].filter((k) => !seen.has(k))
  }, [presidents.data, eras.data])
  const persons = useQueries({ queries: extra.map((k) => personQuery(k)) })
  for (const q of persons) {
    const p = q.data?.data
    if (p?.portrait && !rows.has(p.person_key)) rows.set(p.person_key, { key: p.person_key, name: p.name, initials: p.initials, portrait: p.portrait })
  }
  const withoutPortrait = new Set([...(presidents.data?.data ?? []).filter((p) => !p.portrait).map((p) => p.person_key), ...persons.flatMap((q) => (q.data?.data && !q.data.data.portrait ? [q.data.data.person_key] : []))]).size
  return {
    rows: [...rows.values()],
    loading: presidents.isPending || eras.isPending || persons.some((q) => q.isPending),
    error: presidents.isError,
    sample: !!(presidents.data?.sample || eras.data?.sample || persons.some((q) => q.data?.sample)),
    withoutPortrait,
  }
}

function Face({ row }: { row: PortraitRow }) {
  const src = portraitSrc(row.portrait, 96)
  return src ? (
    <img src={src} alt="" width={40} height={40} loading="lazy" className="size-10 shrink-0 rounded-full bg-bg3 object-cover" />
  ) : (
    <span aria-hidden className="grid size-10 shrink-0 place-items-center rounded-full bg-bg3 text-[12px] font-medium text-ink2">
      {row.initials || initialsOf(row.name)}
    </span>
  )
}

export function Portraits({ q, rows, loading, error, sample, withoutPortrait }: { q: string } & ReturnType<typeof usePortraitRows>) {
  const shown = rows.filter((r) => matches(q, r.name, r.portrait.artist, r.portrait.licence))
  if (loading) return <Skeleton className="h-72 w-full rounded-xl" />
  if (error && !rows.length) return <p className="surface p-5 text-[14px] text-ink2">The portrait credits are read from the live record, which cannot be reached right now. Try again shortly.</p>
  if (!shown.length) return <p className="surface p-5 text-[14px] text-ink2">No portrait matches “{q}”.</p>
  return (
    <div className="overflow-hidden rounded-xl border border-line bg-bg2">
      {sample && (
        <div className="border-b border-line px-4 py-2.5 text-[12.5px] text-ink3">
          <SampleMark className="mr-2" /> The live record is not reachable, so these rows are bundled sample values.
        </div>
      )}
      <div role="table" aria-label="Portrait credits" className="text-[13.5px]">
        <div role="row" className="t-label hidden grid-cols-[minmax(0,1.1fr)_minmax(0,1.7fr)_minmax(0,1fr)_88px] gap-4 border-b border-line bg-bg3/40 px-4 py-2.5 sm:grid">
          <span role="columnheader">Person</span>
          <span role="columnheader">Artist or photographer</span>
          <span role="columnheader">Licence</span>
          <span role="columnheader">Source</span>
        </div>
        {shown.map((r) => (
          <div key={r.key} role="row" className="grid grid-cols-[40px_minmax(0,1fr)] items-start gap-x-3 gap-y-2 border-b border-line px-4 py-3.5 last:border-0 sm:grid-cols-[minmax(0,1.1fr)_minmax(0,1.7fr)_minmax(0,1fr)_88px] sm:items-center sm:gap-x-4">
            <div role="cell" className="contents sm:flex sm:min-w-0 sm:items-center sm:gap-3">
              <Face row={r} />
              <span className="min-w-0 self-center font-medium text-ink [overflow-wrap:anywhere]">{r.name}</span>
            </div>
            <div role="cell" className="col-start-2 min-w-0 text-ink2 [overflow-wrap:anywhere] sm:col-start-auto">
              <span className="t-label mr-1.5 sm:hidden">Artist</span>
              {r.portrait.artist}
            </div>
            <div role="cell" className="col-start-2 min-w-0 sm:col-start-auto">
              <Badge variant="outline">
                <LicenceLink label={r.portrait.licence} url={r.portrait.licence_url} />
              </Badge>
            </div>
            <div role="cell" className="col-start-2 sm:col-start-auto">
              {r.portrait.source_url ? (
                <a href={r.portrait.source_url} target="_blank" rel="noreferrer noopener" className="link-draw inline-flex items-center gap-1.5 text-[13px] font-medium text-ink">
                  Source <ExternalLink className="size-3.5 text-ink3" />
                  <span className="sr-only">for the portrait of {r.name} (opens in a new tab)</span>
                </a>
              ) : (
                <span className="text-ink3">n/a</span>
              )}
            </div>
          </div>
        ))}
      </div>
      {withoutPortrait > 0 && !q && <p className="border-t border-line px-4 py-3 text-[12.5px] text-ink3">{withoutPortrait} {withoutPortrait === 1 ? 'person has' : 'people have'} no portrait under a licence we can credit, so the site shows initials instead.</p>}
    </div>
  )
}
