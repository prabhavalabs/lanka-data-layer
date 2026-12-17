// "What changed": two days side by side. The pickers (with quick picks), then the answer as a sentence and one bar, the
// flow of institutions between ministries, and the lists behind every number.
import { useQuery } from '@tanstack/react-query'
import { ArrowLeftRight, ArrowRight, ChevronDown, Minus, Plus } from 'lucide-react'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { instrumentsQuery, presidentsQuery, shortOf, type Added, type Diff, type Instrument, type Removed } from '@/api/civic'
import { Button } from '@/components/ui/button'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { PanArea } from '@/components/ui/pan-area'
import { useMediaQuery, useReducedMotion, useTheme } from '@/lib/hooks'
import { L } from '@/i18n/localized'
import { fmtInt } from '@/lib/format'
import { categorical } from '@/lib/palettes'
import { cn } from '@/lib/utils'
import { FlowDiagram, matchesSel, pairsOf } from './FlowDiagram'
import { GazettePicker } from './GazettePicker'
import { GroupList, type Group, type Row } from './compare/Groups'
import { Summary } from './compare/Summary'
import type { ChangeCounts } from './compare/ChangeBar'
import { fmtDay, isoDay, mergeTerms, parseDay, presidentAt, Question, StateBox } from './shared'
import { TODAY, useGovState } from './state'

/* ------------------------------------------------------------------ pickers */

type Quick = { key: 'before' | 'term' | 'today'; from: string; to: string } | null

const dayBefore = (iso: string) => {
  const d = parseDay(iso)
  d.setDate(d.getDate() - 1)
  return isoDay(d)
}

export function CompareControls({ baselines, from, to, onChange }: { baselines: Instrument[]; from: string; to: string; onChange: (from: string, to: string) => void }) {
  const { t } = useTranslation('govdetail')
  const presidents = useQuery(presidentsQuery())
  const terms = useMemo(() => mergeTerms(presidents.data?.data ?? []), [presidents.data])
  const later = from > to

  const quick = useMemo(() => {
    const fulls = baselines.filter((b) => b.kind === 'baseline') // newest first
    const oldest = baselines[baselines.length - 1]?.effective_from
    const latest = baselines[0]

    // 1. the full list in force at To, against the one before it
    const idx = fulls.findIndex((b) => b.effective_from <= to)
    const here = idx >= 0 ? fulls[idx] : undefined
    const before = idx >= 0 ? fulls[idx + 1] : undefined
    const q1: Quick = here && before ? { key: 'before', from: before.effective_from, to: here.effective_from } : null

    // 2. the first and the latest full list of the president in office at To
    const term = presidentAt(terms, to)
    const inTerm = term ? fulls.filter((b) => b.effective_from >= term.from && (term.to === null || b.effective_from < term.to)) : []
    const last = inTerm[0]
    const first = inTerm.length > 1 ? inTerm[inTerm.length - 1] : last ? fulls[fulls.indexOf(last) + 1] : undefined
    const q2: Quick = last && first ? { key: 'term', from: first.effective_from, to: last.effective_from } : null

    // 3. the day before the newest list or change, against today
    const q3: Quick = latest && oldest && latest.effective_from > oldest ? { key: 'today', from: dayBefore(latest.effective_from), to: TODAY } : null
    return [q1, q2, q3].filter((q): q is NonNullable<Quick> => !!q)
  }, [baselines, terms, to])

  return (
    <div className="flex flex-col gap-4">
      <h2 className="t-h3">{t('compare.title')}</h2>
      <div className="grid grid-cols-1 gap-2 sm:max-w-[820px] sm:grid-cols-[1fr_auto_1fr] sm:items-end sm:gap-3">
        <GazettePicker label={t('compare.from')} value={from} other={to} options={baselines} terms={terms} onChange={(iso) => onChange(iso, to)} />
        <Button type="button" variant="outline" size="icon" onClick={() => onChange(to, from)} aria-label={t('compare.swapDates')} className="size-11 justify-self-end rounded-lg sm:size-10 sm:justify-self-auto">
          <ArrowLeftRight className="size-4 rotate-90 sm:rotate-0" aria-hidden />
        </Button>
        <GazettePicker label={t('compare.to')} value={to} other={from} options={baselines} terms={terms} onChange={(iso) => onChange(from, iso)} />
      </div>
      {later && (
        <p className="flex flex-wrap items-center gap-x-2 text-xs text-warn" role="status">
          {t('compare.later')}
          <Button type="button" variant="link" size="sm" className="h-auto p-0 text-xs" onClick={() => onChange(to, from)}>
            {t('compare.swap')}
          </Button>
        </p>
      )}
      {quick.length > 0 && (
        <div className="flex flex-col gap-1.5 sm:flex-row sm:items-center sm:gap-3">
          <span className="text-xs font-medium text-ink2">{t('compare.quickPicks')}</span>
          <PanArea label={t('compare.quickPicks')} className="min-w-0" fadeSize={20}>
            <div className="flex w-max gap-2 pr-1">
              {quick.map((q) => {
                const on = q.from === from && q.to === to
                return (
                  <Button key={q.key} type="button" variant="outline" size="sm" aria-pressed={on} onClick={() => onChange(q.from, q.to)} className={cn('h-9 shrink-0 max-sm:h-11', on && 'bg-brand-soft text-brand-ink')}>
                    {t(q.key === 'before' ? 'compare.quickBefore' : q.key === 'term' ? 'compare.quickTerm' : 'compare.quickToday')}
                  </Button>
                )
              })}
            </div>
          </PanArea>
        </div>
      )}
    </div>
  )
}

/* ------------------------------------------------------------------ results */

function groupBy<T>(xs: T[], key: (x: T) => string) {
  const m = new Map<string, T[]>()
  for (const x of xs) m.set(key(x), [...(m.get(key(x)) ?? []), x])
  return [...m.entries()].sort((a, b) => b[1].length - a[1].length || a[0].localeCompare(b[0]))
}
const topIds = (gs: { id: string; count: number }[], n = 3) => [...gs].sort((a, b) => b.count - a.count).slice(0, n).map((g) => g.id)

/** An added or removed section: a closed row that opens to the same accordion the moved list uses. */
function Folded({ id, tone, title, count, open, onOpen, children }: { id: string; tone: 'added' | 'removed'; title: string; count: number; open: boolean; onOpen: (v: boolean) => void; children: React.ReactNode }) {
  const Icon = tone === 'added' ? Plus : Minus
  return (
    <section id={id} className="scroll-mt-32">
      <Collapsible open={open} onOpenChange={onOpen}>
        <CollapsibleTrigger asChild>
          <Button variant="inline"
            type="button"
            className="pressable-flat group/f flex min-h-11 w-full items-center justify-between gap-3 rounded-xl border border-line bg-bg2 px-4 py-2 text-left hover:border-line2"
          >
            <span className="flex items-center gap-2">
              <Icon className={cn('size-4', tone === 'added' ? 'text-ok' : 'text-bad')} aria-hidden />
              <h3 className="text-base font-semibold text-ink">{title}</h3>
              <span className="t-num text-sm font-semibold text-ink2">{fmtInt(count)}</span>
            </span>
            <ChevronDown className="size-4 text-ink3 transition-transform duration-200 group-data-[state=open]/f:rotate-180" aria-hidden />
          </Button>
        </CollapsibleTrigger>
        <CollapsibleContent className="overflow-hidden data-[state=closed]:animate-collapsible-up data-[state=open]:animate-collapsible-down">
          <div className="pt-3">{children}</div>
        </CollapsibleContent>
      </Collapsible>
    </section>
  )
}

function CompareBody({ diff, sample, onOpen }: { diff: Diff; sample: boolean; onOpen: (k: string) => void }) {
  const { t } = useTranslation('govdetail')
  const [theme] = useTheme()
  const wide = useMediaQuery('(min-width: 640px)')
  const reduced = useReducedMotion()
  const { set, from: askedFrom, to: askedTo } = useGovState()
  const instruments = useQuery(instrumentsQuery())

  const pairs = useMemo(() => pairsOf(diff.moved), [diff.moved])
  const c = diff.counts
  const moved = c?.moved ?? diff.moved.length
  const added = c?.added ?? diff.added.length
  const removed = c?.removed ?? diff.removed.length
  // institutions in the later list, less the ones that came from somewhere else, are the ones that did not move
  const toInst = instruments.data?.data.find((i) => i.doc_id === diff.to.doc_id)
  const showStayed = !!toInst
  const counts: ChangeCounts = { stayed: Math.max(0, (toInst?.institutions ?? 0) - moved - added), moved, added, removed }
  const changed = moved + added + removed > 0

  const movedGroups: Group[] = useMemo(
    () =>
      pairs
        .map((p) => ({
          id: p.id,
          label: t('compare.movedLabel', { from: p.from.title, to: p.to.title }),
          count: p.items.length,
          rows: p.items as Row[],
          head: (
            <>
              <span className="block text-ink2">
                <L v={p.from.title} marker={false} />
              </span>
              <span className="mt-0.5 flex items-start gap-1.5 font-semibold text-ink">
                <ArrowRight className="mt-0.5 size-3.5 shrink-0 text-ink3" aria-label={t('compare.toAria')} />
                <L v={p.to.title} marker={false} />
              </span>
            </>
          ),
        }))
        .sort((a, b) => b.count - a.count || a.id.localeCompare(b.id)),
    [pairs, t],
  )
  const addedGroups: Group[] = useMemo(
    () => groupBy<Added>(diff.added, (a) => shortOf(a.to)).map(([k, rows]) => ({ id: k, label: t('compare.addedTo', { ministry: k }), count: rows.length, rows, head: <span className="font-semibold text-ink">{t('compare.addedTo', { ministry: k })}</span> })),
    [diff.added, t],
  )
  const removedGroups: Group[] = useMemo(
    () => groupBy<Removed>(diff.removed, (a) => shortOf(a.from)).map(([k, rows]) => ({ id: k, label: t('compare.removedFrom', { ministry: k }), count: rows.length, rows, head: <span className="font-semibold text-ink">{t('compare.removedFrom', { ministry: k })}</span> })),
    [diff.removed, t],
  )

  const [sel, setSel] = useState<string | null>(null)
  const [movedOpen, setMovedOpen] = useState<string[]>(() => topIds(movedGroups))
  const [addedFold, setAddedFold] = useState(false)
  const [removedFold, setRemovedFold] = useState(false)
  const [addedOpen, setAddedOpen] = useState<string[]>(() => topIds(addedGroups))
  const [removedOpen, setRemovedOpen] = useState<string[]>(() => topIds(removedGroups))

  const picked = useMemo(() => (sel ? pairs.filter((p) => matchesSel(p, sel)).map((p) => p.id) : []), [pairs, sel])

  const scrollTo = (selector: string) =>
    requestAnimationFrame(() => requestAnimationFrame(() => document.querySelector(selector)?.scrollIntoView({ block: 'start', behavior: reduced ? 'auto' : 'smooth' })))

  // picking a ribbon or ministry opens (and marks) its rows below; the phone list also scrolls to the row
  const select = (id: string | null, scroll = false) => {
    setSel(id)
    if (!id) return
    const ids = pairs.filter((p) => matchesSel(p, id)).map((p) => p.id)
    setMovedOpen((prev) => [...new Set([...prev, ...ids])])
    if (scroll && ids[0]) scrollTo(`[data-pair-id="${CSS.escape(`m:${ids[0]}`)}"]`)
  }
  const reveal = (k: 'moved' | 'added' | 'removed') => {
    if (k === 'added') setAddedFold(true)
    if (k === 'removed') setRemovedFold(true)
    scrollTo(`#${k}-s`)
  }

  // the "nothing changed" action: the full list before the later day's, against it
  const fulls = useMemo(() => (instruments.data?.data ?? []).filter((i) => i.kind === 'baseline' && i.portfolios > 0).sort((a, b) => b.effective_from.localeCompare(a.effective_from)), [instruments.data])
  const hereIdx = fulls.findIndex((b) => b.effective_from <= diff.to.effective_from)
  const here = hereIdx >= 0 ? fulls[hereIdx] : undefined
  const before = hereIdx >= 0 ? fulls[hereIdx + 1] : undefined
  const retry = here && before && (before.effective_from !== diff.from.effective_from || here.effective_from !== diff.to.effective_from) ? { from: before.effective_from, to: here.effective_from } : null

  const common = { fromDoc: diff.from.doc_id, toDoc: diff.to.doc_id, theme, onOpen }
  const a = fmtDay(diff.from.effective_from)
  const z = fmtDay(diff.to.effective_from)

  return (
    <div className="flex flex-col gap-12">
      <Summary diff={diff} askedFrom={askedFrom} askedTo={askedTo} counts={counts} showStayed={showStayed} sample={sample} theme={theme} changed={changed} onReveal={reveal} />

      {!changed && (
        <StateBox title={t('compare.nothingTitle', { from: a, to: z })}>
          <p>{t('compare.nothingBody')}</p>
          {retry && (
            <Button type="button" variant="outline" size="sm" className="mt-3" onClick={() => set({ from: retry.from, to: retry.to })}>
              {t('compare.tryFullList')}
            </Button>
          )}
        </StateBox>
      )}

      {pairs.length > 0 && wide && (
        <section aria-labelledby="flow-h">
          <Question
            id="flow-h"
            title={t('compare.flowTitle')}
            note={wide ? t('compare.flowNote') : t('compare.flowNoteNarrow')}
          />
          <div className="mt-4">
            <FlowDiagram pairs={pairs} selected={sel} onSelect={(id) => select(id)} />
          </div>
        </section>
      )}

      {movedGroups.length > 0 && (
        <section id="moved-s" className="scroll-mt-32" aria-labelledby="moved-h">
          {!wide && <Question title={t('compare.flowTitle')} note={t('compare.flowNoteNarrow')} className="mb-4" />}
          <GroupList
            bars={!wide}
            {...common}
            idPrefix="m:"
            mode="moved"
            groups={movedGroups}
            open={movedOpen}
            onOpenChange={setMovedOpen}
            marked={picked}
            heading={
              <h3 id="moved-h" className="t-h3 flex items-center gap-2">
                <ArrowRight className="size-4" style={{ color: categorical(theme)[3] }} aria-hidden /> {t('compare.moved')} <span className="t-num text-ink2">{fmtInt(moved)}</span>
              </h3>
            }
          />
        </section>
      )}
      {(addedGroups.length > 0 || removedGroups.length > 0) && (
        <div className="flex flex-col gap-3">
          {addedGroups.length > 0 && (
            <Folded id="added-s" tone="added" title={t('compare.added')} count={added} open={addedFold} onOpen={setAddedFold}>
              <GroupList {...common} idPrefix="a:" mode="added" groups={addedGroups} open={addedOpen} onOpenChange={setAddedOpen} />
            </Folded>
          )}
          {removedGroups.length > 0 && (
            <Folded id="removed-s" tone="removed" title={t('compare.removed')} count={removed} open={removedFold} onOpen={setRemovedFold}>
              <GroupList {...common} idPrefix="r:" mode="removed" groups={removedGroups} open={removedOpen} onOpenChange={setRemovedOpen} />
            </Folded>
          )}
        </div>
      )}
    </div>
  )
}

export function CompareView({ diff, sample, onOpen }: { diff: Diff; sample: boolean; onOpen: (k: string) => void }) {
  // a new pair of gazettes starts with fresh open rows and no selection
  return <CompareBody key={`${diff.from.doc_id}>${diff.to.doc_id}`} diff={diff} sample={sample} onOpen={onOpen} />
}
