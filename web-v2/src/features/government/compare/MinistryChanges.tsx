// What happened to the ministries themselves: one line of counts and a closed list behind it. No pills, no chips.
import { ArrowRight, ChevronDown } from 'lucide-react'
import { plain, type Diff } from '@/api/civic'
import { Button } from '@/components/ui/button'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'

type Kept = Diff['portfolios']['kept'][number]
const isRenamed = (k: Kept) => (k.relation ? k.relation === 'renamed' : !!k.renamed)

function Part({ title, count, children }: { title: string; count: number; children: React.ReactNode }) {
  return (
    <section className="border-t border-line py-3 first:border-t-0 first:pt-0 last:pb-0">
      <h4 className="t-label mb-1.5">
        {title} <span className="t-num">{count}</span>
      </h4>
      {children}
    </section>
  )
}

function Names({ names }: { names: string[] }) {
  return (
    <ul className="columns-1 gap-x-8 text-sm text-ink sm:columns-2 lg:columns-3">
      {names.map((n) => (
        <li key={n} className="break-inside-avoid py-0.5">
          {n}
        </li>
      ))}
    </ul>
  )
}

function Pairs({ rows }: { rows: { key: string; from: string; to: string; note?: string }[] }) {
  return (
    <ul className="flex flex-col gap-1.5 text-sm">
      {rows.map((r) => (
        <li key={r.key} className="flex flex-wrap items-baseline gap-x-2 text-ink">
          <span className="text-ink2">{r.from}</span>
          <ArrowRight className="size-3.5 translate-y-0.5 self-center text-ink3" aria-label="became" />
          <span className="font-medium">{r.to}</span>
          {r.note && <span className="text-xs text-ink3">{r.note}</span>}
        </li>
      ))}
    </ul>
  )
}

export function MinistryChanges({ diff }: { diff: Diff }) {
  const added = diff.portfolios.added.map(plain)
  const removed = diff.portfolios.removed.map(plain)
  const renamed = diff.portfolios.kept.filter(isRenamed)
  const split = diff.portfolios.kept.filter((k) => k.relation === 'successor')
  const c = diff.counts
  const n = { added: c?.portfolios_added ?? added.length, renamed: c?.portfolios_renamed ?? renamed.length, split: split.length, removed: c?.portfolios_removed ?? removed.length }
  const bits = [
    n.added > 0 && `${n.added} new`,
    n.renamed > 0 && `${n.renamed} renamed`,
    n.split > 0 && `${n.split} split or merged`,
    n.removed > 0 && `${n.removed} no longer listed`,
  ].filter(Boolean)
  if (!bits.length) return null
  return (
    <Collapsible className="group/min">
      <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-1">
        <p className="text-sm text-ink2">
          <span className="font-medium text-ink">Ministries:</span> {bits.join(' · ')}
        </p>
        <CollapsibleTrigger asChild>
          <Button type="button" variant="ghost" size="sm" className="group/trig -mr-2 gap-1.5 text-ink2">
            <span className="group-data-[state=open]/trig:hidden">Show the list</span>
            <span className="hidden group-data-[state=open]/trig:inline">Hide the list</span>
            <ChevronDown className="size-4 transition-transform duration-200 group-data-[state=open]/trig:rotate-180" aria-hidden />
          </Button>
        </CollapsibleTrigger>
      </div>
      <CollapsibleContent className="overflow-hidden data-[state=closed]:animate-collapsible-up data-[state=open]:animate-collapsible-down">
        <div className="mt-2 rounded-xl border border-line bg-bg2 p-4">
          {added.length > 0 && (
            <Part title="New" count={added.length}>
              <Names names={added} />
            </Part>
          )}
          {renamed.length > 0 && (
            <Part title="Renamed" count={renamed.length}>
              <Pairs rows={renamed.map((k) => ({ key: `${k.from_key}>${k.to_key}`, from: plain(k.from_title), to: plain(k.to_title) }))} />
            </Part>
          )}
          {split.length > 0 && (
            <Part title="Split or merged" count={split.length}>
              <Pairs rows={split.map((k) => ({ key: `${k.from_key}>${k.to_key}`, from: plain(k.from_title), to: plain(k.to_title), note: k.share != null ? `kept ${Math.round(k.share * 100)}% of its institutions` : undefined }))} />
            </Part>
          )}
          {removed.length > 0 && (
            <Part title="No longer listed" count={removed.length}>
              <Names names={removed} />
            </Part>
          )}
        </div>
      </CollapsibleContent>
    </Collapsible>
  )
}
