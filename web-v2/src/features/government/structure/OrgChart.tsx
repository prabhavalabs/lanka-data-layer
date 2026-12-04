// The government laid out from the President down: President, Cabinet, ministries, then (one ministry open at a time) its institutions.
// Desktop: a tree with drawn connectors, 6 or 4 nodes across so the trunk runs down the centre gutter. Phone: an accordion.
import { useCallback, useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from 'react'
import { Trans, useTranslation } from 'react-i18next'
import { fmtInt } from '@/lib/format'
import { Question } from '../shared'
import { useMediaQuery, useTheme } from '@/lib/hooks'
import type { StructureInstitution, StructurePortfolio } from '@/api/civic'
import { Connectors } from './orgchart/Connectors'
import { chunk, placeInRow } from './orgchart/model'
import { CabinetNode, FocusPanel, MinistryNode, PresidentNode, type Rove } from './orgchart/Nodes'
import { PhoneTree, type PhoneMinistry } from './orgchart/PhoneTree'
import type { LayoutProps } from './types'

const NONE: ReadonlySet<string> = new Set()

/** Ministries that were not in the lists a moment ago are marked "New" for two seconds. */
function useFresh(keys: string[]) {
  const prev = useRef<Set<string> | null>(null)
  const [fresh, setFresh] = useState<ReadonlySet<string>>(NONE)
  const sig = keys.join('|')
  useEffect(() => {
    const last = prev.current
    prev.current = new Set(keys)
    if (!last) return
    const added = keys.filter((k) => !last.has(k))
    if (!added.length) return setFresh(NONE)
    setFresh(new Set(added))
    const t = window.setTimeout(() => setFresh(NONE), 2000)
    return () => window.clearTimeout(t)
    // `sig` stands for `keys`: run only when the set of ministries changes
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sig])
  return fresh
}

export function OrgChart({ portfolios, all, q, kinds, onMinistry, onEntity, president, primeMinister, coverageFrom, holders }: LayoutProps) {
  const [theme] = useTheme()
  const { t } = useTranslation('govdetail')
  const wide = useMediaQuery('(min-width: 640px)')
  const cols = useMediaQuery('(min-width: 1024px)') ? 6 : 4
  const [openKey, setOpenKey] = useState<string | null>(null)
  const [active, setActive] = useState('president')
  const box = useRef<HTMLDivElement>(null)
  const panelId = useId()
  const keys = useMemo(() => all.map((p) => p.portfolio_key), [all])
  const fresh = useFresh(keys)

  // ministries the search and the filter keep keep their narrowed lists; the others stay in the chart, dimmed
  const matched = useMemo(() => new Map(portfolios.map((p) => [p.portfolio_key, p])), [portfolios])
  const filtering = q.trim().length > 0 || kinds.length > 0
  const rows = useMemo(
    () =>
      all.map((full) => {
        const hit = matched.get(full.portfolio_key)
        const p = hit ?? full
        return { p, items: p.institutions as StructureInstitution[], dim: filtering && !hit, fresh: fresh.has(full.portfolio_key) }
      }),
    [all, matched, filtering, fresh],
  )
  const open = rows.find((r) => r.p.portfolio_key === openKey) ?? null
  const rove: Rove = { active, onFocus: setActive }
  const toggle = useCallback((key: string) => setOpenKey((k) => (k === key ? null : key)), [])

  const onKey = useCallback(
    (e: KeyboardEvent) => {
      const root = box.current
      const cur = (e.target as HTMLElement).closest<HTMLElement>('[role="treeitem"]')
      if (!root || !cur) return
      // the open ministry's institutions come right after it, though the panel sits below its whole row in the page
      const flat = Array.from(root.querySelectorAll<HTMLElement>('[role="treeitem"]:not([data-skip])'))
      const kids = flat.filter((el) => el.dataset.parent)
      const items = flat.filter((el) => !el.dataset.parent)
      if (kids.length) items.splice(items.findIndex((el) => el.dataset.key === kids[0].dataset.parent) + 1, 0, ...kids)
      const i = items.indexOf(cur)
      const key = cur.dataset.key ?? ''
      const go = (el: HTMLElement | undefined) => {
        if (!el) return
        e.preventDefault()
        el.focus()
      }
      const level = Number(cur.getAttribute('aria-level'))
      const isM = level === 3
      switch (e.key) {
        case 'ArrowDown':
          return go(items[i + 1])
        case 'ArrowUp':
          return go(items[i - 1])
        case 'Home':
          return go(items[0])
        case 'End':
          return go(items[items.length - 1])
        case 'ArrowRight':
          if (isM && openKey !== key) (e.preventDefault(), setOpenKey(key))
          else if (isM) go(items[i + 1])
          else if (level < 3) go(items[i + 1])
          return
        case 'ArrowLeft':
          if (isM && openKey === key) (e.preventDefault(), setOpenKey(null))
          else if (isM) go(root.querySelector<HTMLElement>('[data-key="cabinet"]') ?? undefined)
          else if (level === 2) go(root.querySelector<HTMLElement>('[data-key="president"]') ?? undefined)
          else if (level === 4) go(root.querySelector<HTMLElement>(`[role="treeitem"][data-key="${cur.dataset.parent}"]`) ?? undefined)
          return
        case 'Enter':
        case ' ':
          if (!isM) return
          e.preventDefault()
          if (e.shiftKey) onMinistry(key)
          else toggle(key)
          return
      }
    },
    [openKey, onMinistry, toggle],
  )

  const header = <Question title={t('orgchart.title')} note={t('orgchart.note')} />
  const count = filtering ? (
    <p role="status" className="mt-4 text-sm text-ink2">
      <Trans
        t={t}
        i18nKey="orgchart.matches"
        count={all.length}
        values={{ shown: fmtInt(portfolios.length), all: fmtInt(all.length) }}
        components={{ 0: <span className="t-num font-semibold text-ink" />, 1: <span className="t-num" /> }}
      />
    </p>
  ) : null

  if (!wide) {
    const list: PhoneMinistry[] = rows.map(({ p, items, dim, fresh: f }) => ({ p, items, dim, fresh: f }))
    return (
      <section className="min-w-0">
        {header}
        {count}
        <div className="mt-6">
          <PhoneTree president={president} pm={primeMinister} total={all.length} holders={holders} coverageFrom={coverageFrom} ministries={list} openKey={openKey} onOpen={setOpenKey} theme={theme} q={q} onEntity={onEntity} onMinistry={onMinistry} />
        </div>
      </section>
    )
  }

  const grid = { gridTemplateColumns: `repeat(${cols / 2}, minmax(0, 1fr)) 0px repeat(${cols / 2}, minmax(0, 1fr))` }
  return (
    <section className="min-w-0">
      {header}
      {count}
      <div ref={box} role="tree" aria-label={t('orgchart.tree')} className="relative mt-6 flex flex-col items-center">
        <Connectors box={box} />
        <PresidentNode term={president} rove={rove} onKey={onKey} />
        <div className="h-10 shrink-0" aria-hidden />
        <CabinetNode count={all.length} pm={primeMinister} holders={holders} rove={rove} onKey={onKey} />
        <div role="presentation" className="mt-10 flex w-full flex-col gap-8">
          {chunk(rows, cols).flatMap((row, r) => {
            const hasOpen = row.some((m) => m.p.portfolio_key === openKey)
            const out = [
              <div key={`row${r}`} role="presentation" data-conn="row" className="grid gap-x-3" style={grid}>
                {row.map((m, j) => (
                  <MinistryNode
                    key={m.p.portfolio_key}
                    p={m.p as StructurePortfolio}
                    count={m.items.length}
                    items={m.items}
                    theme={theme}
                    open={m.p.portfolio_key === openKey}
                    dim={m.dim}
                    fresh={m.fresh}
                    col={placeInRow(j, row.length, cols)}
                    index={r * cols + j}
                    size={rows.length}
                    rove={rove}
                    panelId={panelId}
                    onToggle={() => toggle(m.p.portfolio_key)}
                    onKey={onKey}
                    onSheet={() => onMinistry(m.p.portfolio_key)}
                  />
                ))}
              </div>,
            ]
            if (hasOpen && open) {
              out.push(
                <FocusPanel key={`panel-${open.p.portfolio_key}`} id={panelId} p={open.p} items={open.items} theme={theme} q={q} rove={rove} onKey={onKey} onEntity={onEntity} onMinistry={() => onMinistry(open.p.portfolio_key)} coverageFrom={coverageFrom} />,
              )
            }
            return out
          })}
        </div>
      </div>
      <p className="sr-only">{t('orgchart.keys')}</p>
    </section>
  )
}
