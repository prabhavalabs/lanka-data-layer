// The ministries in force on a date: the toolbar (search, kinds, layout) and one of three layouts. Wave 1 (agent C) rebuilds the toolbar.
import { useQuery } from '@tanstack/react-query'
import { LayoutDashboard, LayoutGrid, Network, Search, TriangleAlert, X } from 'lucide-react'
import { useId, useMemo, useState } from 'react'
import { entitySearchQuery, gazetteNumber, KINDS, shortOf, type EntityKind, type PersonRef, type Structure } from '@/api/civic'
import { SampleMark } from '@/components/common/bits'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { useTheme } from '@/lib/hooks'
import { fmtInt } from '@/lib/format'
import { Evidence, fmtDay, KIND_PLAIN, kindFill, type MergedTerm } from './shared'
import type { Layout } from './state'
import { Cards } from './structure/Cards'
import { OrgChart } from './structure/OrgChart'
import { Sizes } from './structure/Sizes'
import type { LayoutProps } from './structure/types'

const short = (p: { title: string; short_title?: string }) => shortOf(p)
const listAnd = (xs: string[]) => (xs.length > 1 ? `${xs.slice(0, -1).join(', ')} and ${xs[xs.length - 1]}` : (xs[0] ?? ''))


function AmendmentLink({ docId, effective, onAmendment }: { docId: string; effective: string; onAmendment: (docId: string) => void }) {
  return (
    <li className="flex flex-wrap items-center gap-x-2">
      <span>
        Gazette {gazetteNumber(docId)}, from {fmtDay(effective)}
      </span>
      <Button type="button" variant="ghost" size="sm" onClick={() => onAmendment(docId)} className="h-auto px-1.5 py-0.5 text-xs font-medium text-brand-ink">
        What changed
      </Button>
      <Evidence docId={docId} label="PDF" />
    </li>
  )
}

function Layouts({ layout, props }: { layout: Layout; props: LayoutProps }) {
  return layout === 'tree' ? <OrgChart {...props} /> : layout === 'sizes' ? <Sizes {...props} /> : <Cards {...props} />
}

export type StructureViewProps = {
  s: Structure
  sample: boolean
  at: string
  layout: Layout
  onLayout(layout: Layout): void
  /** open the ministry sheet */
  onMinistry(key: string): void
  /** open one institution's history */
  onEntity(key: string): void
  /** open the amendment drawer for a gazette */
  onAmendment(docId: string): void
  president: MergedTerm | null
  primeMinister: PersonRef | null
}

export function StructureView({ s, sample, at, layout, onLayout, onMinistry, onEntity, onAmendment, president, primeMinister }: StructureViewProps) {
  const [theme] = useTheme()
  const [q, setQ] = useState('')
  const [kinds, setKinds] = useState<EntityKind[]>([])
  const searchId = useId()
  const total = s.portfolios.reduce((n, p) => n + p.institutions.length, 0)
  const needle = q.trim().toLowerCase()
  const shown = useMemo(() => {
    const bySearch = needle ? s.portfolios.filter((p) => short(p).toLowerCase().includes(needle) || p.institutions.some((i) => i.text.toLowerCase().includes(needle))) : s.portfolios
    return kinds.length ? bySearch.map((p) => ({ ...p, institutions: p.institutions.filter((i) => kinds.includes(i.kind)) })).filter((p) => p.institutions.length) : bySearch
  }, [s.portfolios, needle, kinds])
  const matches = needle ? shown.reduce((n, p) => n + (short(p).toLowerCase().includes(needle) ? p.institutions.length : p.institutions.filter((i) => i.text.toLowerCase().includes(needle)).length), 0) : 0
  const hits = useQuery(entitySearchQuery(q.trim()))
  const inView = new Set(s.portfolios.flatMap((p) => p.institutions.map((i) => i.entity_key)))
  const elsewhere = (hits.data?.data ?? []).filter((h) => !inView.has(h.entity_key))
  const counts = KINDS.map((k) => [k, s.portfolios.reduce((n, p) => n + p.institutions.filter((i) => i.kind === k).length, 0)] as const).filter(([, n]) => n > 0)
  const num = s.instrument.number
  // the schedule (a baseline, or a run of supplements), then the amendments applied to it
  const composed = (s.composed_of ?? []).filter((c) => c.kind !== 'amendment')
  const amended = (s.composed_of ?? []).filter((c) => c.kind === 'amendment')
  const baseNum = composed.length === 1 ? gazetteNumber(composed[0].doc_id) : num

  return (
    <div>
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
        <h2 className="t-h3 min-w-0">
          In force on {fmtDay(at)}: {composed.length > 1 ? `composed of gazettes ${listAnd(composed.map((c) => gazetteNumber(c.doc_id)))}` : `Gazette ${baseNum}`}
          {amended.length > 0 && `, as amended ${amended.length === 1 ? 'once' : `${amended.length} times`}`}, {fmtInt(s.portfolios.length)} {s.portfolios.length === 1 ? 'ministry' : 'ministries'}, {fmtInt(total)} institutions
        </h2>
        {sample && <SampleMark />}
      </div>
      {composed.length > 1 ? (
        <p className="mt-2 flex flex-wrap items-center gap-x-1.5 text-[13.5px] text-ink2">
          <span>
            Each notice names the ministers just appointed; together they make one cabinet from {fmtDay(composed[0].effective_from)}.
          </span>
          {composed.map((c) => (
            <Evidence key={c.doc_id} docId={c.doc_id} label={`${gazetteNumber(c.doc_id)} PDF`} />
          ))}
        </p>
      ) : composed.length === 1 ? (
        <p className="mt-2 text-[13.5px] text-ink2">
          Schedule of {fmtDay(composed[0].effective_from)} <Evidence docId={composed[0].doc_id} label={`Gazette ${baseNum} PDF`} />
        </p>
      ) : (
        <p className="mt-2 text-[13.5px] text-ink2">
          Schedule of {fmtDay(s.instrument.effective_from)} <Evidence docId={s.instrument.doc_id} label={`Gazette ${num} PDF`} />
        </p>
      )}
      {amended.length > 0 && (
        <div className="mt-2 text-[13px] text-ink2">
          <p>Amended by {amended.length === 1 ? 'this gazette' : 'these gazettes'}, whose changes are in the lists below (each line links to the gazette it is printed in):</p>
          <ul className="mt-1 flex flex-col gap-0.5">
            {amended.map((a) => (
              <AmendmentLink key={a.doc_id} docId={a.doc_id} effective={a.effective_from} onAmendment={onAmendment} />
            ))}
          </ul>
        </div>
      )}
      {s.amendments_since.length > 0 && (
        <Alert role="status" className="mt-3 border-warn/30 bg-warn-soft text-ink2">
          <TriangleAlert className="text-warn" aria-hidden />
          <AlertTitle className="line-clamp-none font-medium text-ink">
            {s.amendments_since.length === 1 ? 'One amendment is' : `${s.amendments_since.length} amendments are`} in force by this date but not applied to the lists below yet. Either its wording is not read yet, or a change in it waits for a person to check it.
          </AlertTitle>
          <AlertDescription>
            <ul className="mt-1 flex flex-col gap-0.5 text-ink2">
              {s.amendments_since.map((a) => (
                <AmendmentLink key={a.doc_id} docId={a.doc_id} effective={a.effective_from} onAmendment={onAmendment} />
              ))}
            </ul>
          </AlertDescription>
        </Alert>
      )}

      <div className="mt-5 flex flex-wrap items-center gap-x-6 gap-y-3">
        <div className="relative w-full sm:w-80">
          <Label htmlFor={searchId} className="sr-only">
            Find an institution or ministry
          </Label>
          <Search className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-ink3" aria-hidden />
          <Input
            id={searchId}
            type="search"
            value={q}
            onChange={(e) => setQ(e.target.value)}
            placeholder="Find an institution or ministry"
            className="h-10 rounded-xl border-line2 bg-bg2 pr-9 pl-9 dark:bg-bg2 text-ink md:text-sm [&::-webkit-search-cancel-button]:hidden"
          />
          {q && (
            <Button type="button" variant="ghost" size="icon-sm" onClick={() => setQ('')} aria-label="Clear search" className="absolute top-1/2 right-1.5 size-7 -translate-y-1/2 text-ink3">
              <X className="size-4" />
            </Button>
          )}
        </div>
        <ToggleGroup type="multiple" value={kinds} onValueChange={(v) => setKinds(v as EntityKind[])} aria-label="Show only" className="h-auto flex-wrap gap-1.5 border-0 bg-transparent p-0">
          {counts.map(([k, n]) => (
            <ToggleGroupItem key={k} value={k} className="h-8 flex-none rounded-full border border-line px-3 data-[state=on]:border-line2 data-[state=on]:bg-bg4">
              <span className={k === 'other' ? 'size-2.5 rounded-full' : 'size-2.5 rounded-xs'} style={kindFill(k, theme)} aria-hidden />
              {KIND_PLAIN[k]}
              <span className="t-num text-ink3">{n}</span>
            </ToggleGroupItem>
          ))}
        </ToggleGroup>
        <ToggleGroup type="single" value={layout} onValueChange={(v) => v && onLayout(v as Layout)} aria-label="How to show it" className="h-9 max-sm:grid max-sm:h-11 max-sm:w-full max-sm:grid-cols-3 sm:ml-auto">
          <ToggleGroupItem value="cards" className="px-3 text-[13px]">
            <LayoutGrid /> Cards
          </ToggleGroupItem>
          <ToggleGroupItem value="tree" className="px-3 text-[13px]">
            <Network /> Org chart
          </ToggleGroupItem>
          <ToggleGroupItem value="sizes" className="px-3 text-[13px]">
            <LayoutDashboard /> Sizes
          </ToggleGroupItem>
        </ToggleGroup>
      </div>
      {needle && (
        <p className="mt-3 text-[13px] text-ink2" role="status">
          {matches ? `${matches} ${matches === 1 ? 'match' : 'matches'} in ${shown.length} ${shown.length === 1 ? 'ministry' : 'ministries'} on this date.` : 'Nothing on this date matches.'}
        </p>
      )}
      {elsewhere.length > 0 && (
        <div className="mt-2 text-[13px] text-ink2">
          <span>In the record, but not on this date: </span>
          {elsewhere.map((h, i) => (
            <span key={h.entity_key}>
              {i > 0 && ', '}
              <button type="button" onClick={() => onEntity(h.entity_key)} className="rounded text-brand-ink underline-offset-2 hover:underline">
                {h.name}
              </button>
            </span>
          ))}
        </div>
      )}

      <div className="mt-5">
        {shown.length ? (
          <Layouts layout={layout} props={{ portfolios: shown, all: s.portfolios, q, kinds, at, onMinistry, onEntity, president, primeMinister }} />
        ) : (
          <div className="rounded-2xl border border-dashed border-line2 p-8 text-center text-[13.5px] text-ink2">No ministry or institution on {fmtDay(at)} matches “{q}”.</div>
        )}
      </div>
    </div>
  )
}
