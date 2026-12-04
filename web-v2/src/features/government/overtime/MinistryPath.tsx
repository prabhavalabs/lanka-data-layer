// The phone's answer to "Where did a ministry come from?": pick one ministry, read its history as a vertical path, newest first (design spec 8.3).
import { useMemo, useState } from 'react'
import type { Lineage, LineageColumn, LineageLink } from '@/api/civic'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { fmtDay, GazetteStamp } from '../shared'

type Stop = { column: LineageColumn; key: string; title: string; institutions: number; note: string }

const titleIn = (c: LineageColumn | undefined, key: string) => c?.portfolios.find((p) => p.portfolio_key === key)?.short_title ?? key

/** Walk back from a ministry in the newest list: each step follows the biggest band that fed it. */
export function pathFor(lineage: Lineage, key: string): Stop[] {
  const cols = [...lineage.columns].sort((a, b) => b.effective_from.localeCompare(a.effective_from))
  const stops: Stop[] = []
  let cur = key
  for (let i = 0; i < cols.length; i++) {
    const c = cols[i]
    const p = c.portfolios.find((x) => x.portfolio_key === cur)
    if (!p) break
    const prev = cols[i + 1]
    const incoming: LineageLink[] = prev ? lineage.links.filter((l) => l.to_doc === c.doc_id && l.to_key === cur && l.from_doc === prev.doc_id).sort((a, b) => b.institutions - a.institutions) : []
    let note = prev ? 'new in this list' : 'the oldest list in the record'
    if (incoming.length) {
      const [main, ...rest] = incoming
      const mainName = titleIn(prev, main.from_key)
      const same = main.from_key === cur && main.relation === 'same'
      const others = rest.map((l) => `${titleIn(prev, l.from_key)} (${l.institutions})`)
      const head = same ? (rest.length ? `kept ${main.institutions} from before` : 'same as before') : main.relation === 'renamed' ? `renamed from ${mainName}` : main.relation === 'successor' ? `successor of ${mainName}` : `${main.institutions} from ${mainName}`
      const more = others.length ? `; gained ${rest.reduce((n, l) => n + l.institutions, 0)} from ${others.slice(0, 2).join(', ')}${others.length > 2 ? ` and ${others.length - 2} more` : ''}` : ''
      note = head + more
      cur = main.from_key
    }
    stops.push({ column: c, key: p.portfolio_key, title: p.short_title, institutions: p.institutions, note })
    if (!incoming.length) break
  }
  return stops
}

export function MinistryPath({ lineage, onAt }: { lineage: Lineage; onAt(iso: string): void }) {
  const newest = useMemo(() => [...lineage.columns].sort((a, b) => b.effective_from.localeCompare(a.effective_from))[0], [lineage])
  const options = useMemo(() => [...(newest?.portfolios ?? [])].sort((a, b) => a.short_title.localeCompare(b.short_title)), [newest])
  const [key, setKey] = useState<string>(() => [...(newest?.portfolios ?? [])].sort((a, b) => b.institutions - a.institutions)[0]?.portfolio_key ?? '')
  const stops = useMemo(() => (key ? pathFor(lineage, key) : []), [lineage, key])
  if (!newest) return null

  return (
    <div className="flex flex-col gap-4">
      <label className="flex flex-col gap-1.5 text-xs text-ink2">
        <span className="t-label">Follow a ministry</span>
        <Select value={key} onValueChange={setKey}>
          <SelectTrigger className="h-11 text-sm" aria-label="Follow a ministry">
            <SelectValue placeholder="Pick a ministry" />
          </SelectTrigger>
          <SelectContent>
            {options.map((p) => (
              <SelectItem key={p.portfolio_key} value={p.portfolio_key}>
                {p.short_title}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </label>
      {stops.length === 0 ? (
        <p className="text-sm text-ink2">Pick a ministry to follow it across the years.</p>
      ) : (
        <ol className="ml-2 flex flex-col border-l-2 border-line2">
          {stops.map((s, i) => (
            <li key={s.column.doc_id} className="relative pb-4 pl-5 last:pb-0">
              <span className={`absolute top-[11px] -left-[7px] size-3 rounded-full border-2 border-bg ${i === 0 ? 'bg-brand' : 'bg-ink2'}`} aria-hidden />
              <button type="button" onClick={() => onAt(s.column.effective_from)} className="pressable -my-1 flex min-h-11 w-full flex-col items-start gap-0.5 rounded-lg py-1 text-left" aria-label={`${fmtDay(s.column.effective_from)}: ${s.title}, ${s.institutions} institutions. See the government on this day.`}>
                <span className="flex w-full items-baseline gap-2">
                  <span className="t-num shrink-0 text-xs text-ink2">{fmtDay(s.column.effective_from)}</span>
                  <span className="min-w-0 flex-1 text-sm font-semibold text-ink">{s.title}</span>
                  <span className="t-num shrink-0 text-sm text-ink">{s.institutions}</span>
                </span>
                <span className="text-xs text-ink2">{s.note}</span>
              </button>
              <div className="mt-1">
                <GazetteStamp docId={s.column.doc_id} number={s.column.number} />
              </div>
            </li>
          ))}
        </ol>
      )}
    </div>
  )
}
