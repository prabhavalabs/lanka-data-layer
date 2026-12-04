// The ministries in force on a date: where the list comes from, the toolbar (search, kinds, layout), the answers to a search, and one of three layouts.
import { TriangleAlert } from 'lucide-react'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { gazetteNumber, KINDS, shortOf, type EntityKind, type PersonRef, type Structure } from '@/api/civic'
import { SampleMark } from '@/components/common/bits'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { useTheme } from '@/lib/hooks'
import { fmtInt, fmtList } from '@/lib/format'
import { fmtDay, GazetteStamp, StateBox, type MergedTerm } from './shared'
import type { Layout } from './state'
import { Cards } from './structure/Cards'
import { CabinetTable } from './structure/CabinetTable'
import { OrgChart } from './structure/OrgChart'
import { SearchAnswers } from './structure/SearchAnswers'
import { Sizes } from './structure/Sizes'
import { Toolbar } from './structure/Toolbar'
import type { LayoutProps } from './structure/types'

function AmendmentLine({ docId, effective, action, onAmendment }: { docId: string; effective: string; action: string; onAmendment: (docId: string) => void }) {
  const { t } = useTranslation('govdetail')
  return (
    <li className="flex flex-wrap items-center gap-x-2 gap-y-1">
      <span>{t('structure.gazetteDate', { number: gazetteNumber(docId), date: fmtDay(effective) })}</span>
      <Button type="button" variant="ghost" size="sm" onClick={() => onAmendment(docId)} className="h-7 px-2 text-xs font-medium text-brand-ink">
        {action}
      </Button>
      <GazetteStamp docId={docId} />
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
  const { t } = useTranslation('govdetail')
  const [q, setQ] = useState('')
  const [kinds, setKinds] = useState<EntityKind[]>([])
  const needle = q.trim().toLowerCase()

  // the search narrows the ministries to those whose name or institutions match; the kind filter then narrows each ministry's institutions (both apply to all three layouts)
  const shown = useMemo(() => {
    const holderHit = (p: (typeof s.portfolios)[number]) => [p.holder, ...(p.other_holders ?? [])].some((h) => !!h && h.name.toLowerCase().includes(needle))
    const bySearch = needle ? s.portfolios.filter((p) => shortOf(p).toLowerCase().includes(needle) || holderHit(p) || p.institutions.some((i) => i.text.toLowerCase().includes(needle))) : s.portfolios
    return kinds.length ? bySearch.map((p) => ({ ...p, institutions: p.institutions.filter((i) => kinds.includes(i.kind)) })).filter((p) => p.institutions.length) : bySearch
  }, [s.portfolios, needle, kinds])
  const counts = useMemo(() => KINDS.map((k) => [k, s.portfolios.reduce((n, p) => n + p.institutions.filter((i) => i.kind === k).length, 0)] as const).filter(([, n]) => n > 0), [s.portfolios])

  // the schedule (a baseline, or a run of supplements), then the amendments applied to it
  const composed = (s.composed_of ?? []).filter((c) => c.kind !== 'amendment')
  const amended = (s.composed_of ?? []).filter((c) => c.kind === 'amendment')
  const base = composed.length ? composed : [{ doc_id: s.instrument.doc_id, effective_from: s.instrument.effective_from }]
  const layoutProps: LayoutProps = { portfolios: shown, all: s.portfolios, q, kinds, at, onMinistry, onEntity, president, primeMinister, coverageFrom: s.holders_coverage?.from ?? null, holders: s.holders_coverage ?? null }

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-col gap-2 text-sm text-ink2">
        <p className="flex flex-wrap items-center gap-x-2 gap-y-1">
          {base.length > 1 ? (
            <span>{t('structure.builtFrom', { list: fmtList(base.map((c) => gazetteNumber(c.doc_id))), date: fmtDay(base[0].effective_from) })}</span>
          ) : (
            <span>{t('structure.fullList', { date: fmtDay(base[0].effective_from), number: gazetteNumber(base[0].doc_id) })}</span>
          )}
          {base.map((c) => (
            <GazetteStamp key={c.doc_id} docId={c.doc_id} />
          ))}
          {amended.length > 0 && <span>{t('structure.changedSince', { count: amended.length, n: fmtInt(amended.length) })}</span>}
          {sample && <SampleMark />}
        </p>
        {amended.length > 0 && (
          <ul className="flex flex-col gap-0.5">
            {amended.map((a) => (
              <AmendmentLine key={a.doc_id} docId={a.doc_id} effective={a.effective_from} action={t('structure.whatChanged')} onAmendment={onAmendment} />
            ))}
          </ul>
        )}
      </div>

      {s.amendments_since.length > 0 && (
        <Alert id="later-changes" role="status" className="border-warn/30 bg-warn-soft text-ink2">
          <TriangleAlert className="text-warn" aria-hidden />
          <AlertTitle className="line-clamp-none font-medium text-ink">
            {t('structure.later', { count: s.amendments_since.length, n: fmtInt(s.amendments_since.length) })}
          </AlertTitle>
          <AlertDescription>
            <p>{t('structure.laterBody')}</p>
            <ul className="mt-1 flex flex-col gap-0.5 text-ink2">
              {s.amendments_since.map((a) => (
                <AmendmentLine key={a.doc_id} docId={a.doc_id} effective={a.effective_from} action={t('structure.whatItChanges')} onAmendment={onAmendment} />
              ))}
            </ul>
          </AlertDescription>
        </Alert>
      )}

      <Toolbar q={q} onQ={setQ} kinds={kinds} onKinds={setKinds} counts={counts} layout={layout} onLayout={onLayout} theme={theme} />

      <SearchAnswers all={s.portfolios} ministriesShown={shown.length} q={q} kinds={kinds} at={at} theme={theme} onEntity={onEntity} onClearSearch={() => setQ('')} onClearFilters={() => setKinds([])} />

      {shown.length > 0 ? (
        <>
          <Layouts layout={layout} props={layoutProps} />
          <CabinetTable s={s} at={at} onMinistry={onMinistry} />
        </>
      ) : needle.length < 2 ? (
        <StateBox title={t('structure.noMatchTitle')}>
          <p>{t('structure.noMatchHint')}</p>
          <div className="mt-3">
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => {
                setKinds([])
                setQ('')
              }}
            >
              {t('structure.clearFilters')}
            </Button>
          </div>
        </StateBox>
      ) : null}
    </div>
  )
}
