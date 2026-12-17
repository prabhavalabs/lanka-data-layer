import { useQuery } from '@tanstack/react-query'
import { ChevronLeft, ChevronRight, Landmark } from 'lucide-react'
import { useEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { diffQuery, earliestOf, erasQuery, instrumentsQuery, isApplied, lineageQuery, presidentsQuery, structureQuery } from '@/api/civic'
import { ApiProblem } from '@/api/http'
import { SampleMark } from '@/components/common/bits'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { AboutData } from '@/features/government/AboutData'
import { AmendmentDrawer } from '@/features/government/AmendmentDrawer'
import { CompareControls, CompareView } from '@/features/government/Compare'
import { EraReadout } from '@/features/government/EraReadout'
import { HistoryDrawer } from '@/features/government/HistoryDrawer'
import { MinistrySheet } from '@/features/government/MinistrySheet'
import { OverTime } from '@/features/government/overtime/OverTime'
import { PresidentAvatar } from '@/features/government/PresidentAvatar'
import { fmtDay, mergeTerms, presidentAt, StateBox, termLanding, type MergedTerm } from '@/features/government/shared'
import { useGovState } from '@/features/government/state'
import { CardsSkeleton } from '@/features/government/structure/Cards'
import { StructureView } from '@/features/government/Structure'
import { Timeline } from '@/features/government/timeline/Timeline'
import { useLang } from '@/i18n'
import { useReducedMotion } from '@/lib/hooks'
import { cn } from '@/lib/utils'
import { RequestId } from '@/components/common/RequestId'

function BodySkeleton({ h }: { h: string }) {
  const { t } = useTranslation('government')
  return (
    <div className="flex flex-col gap-3" aria-busy aria-label={t('loading')}>
      <Skeleton className="h-6 w-[min(520px,90%)]" />
      <Skeleton className="h-4 w-[min(320px,70%)]" />
      <Skeleton className={`${h} w-full`} />
    </div>
  )
}

function Failure({ error, retry }: { error: unknown; retry: () => void }) {
  const { t } = useTranslation('government')
  return (
    <StateBox title={t('page.failure.title')} tone="bad">
      <p>{error instanceof Error ? error.message : t('page.failure.fallback')}</p>
      <RequestId error={error} className="mt-2" />
      <Button variant="outline" size="sm" className="mt-3" onClick={retry}>
        {t('tryAgain')}
      </Button>
    </StateBox>
  )
}

/** True while the element is on screen (used to show the compact date control once the timeline scrolls away). */
function useOnScreen<T extends Element>() {
  const ref = useRef<T | null>(null)
  const [on, setOn] = useState(true)
  useEffect(() => {
    const el = ref.current
    if (!el) return
    const io = new IntersectionObserver(([e]) => setOn(e.isIntersecting), { rootMargin: '-72px 0px 0px 0px' })
    io.observe(el)
    return () => io.disconnect()
  }, [])
  return [ref, on] as const
}

export default function GovernmentPage() {
  const { t } = useTranslation('government')
  const lang = useLang()
  const { at, today, view, layout, zoom, from: rawFrom, to: rawTo, m, e: entity, am: amendment, who, set } = useGovState()
  const compare = view === 'compare'

  const instruments = useQuery(instrumentsQuery())
  const presidents = useQuery(presidentsQuery())
  const eras = useQuery(erasQuery())
  const lineage = useQuery({ ...lineageQuery(), enabled: view === 'time' })
  const list = instruments.data?.data
  const terms: MergedTerm[] = useMemo(() => mergeTerms(presidents.data?.data ?? []), [presidents.data])
  const term = presidentAt(terms, at)
  const primeMinister = useMemo(() => (eras.data?.data ?? []).find((x) => at >= x.from && (x.to === null || at < x.to))?.prime_minister ?? null, [eras.data, at])

  // the dates a comparison can start or end on: every gazette that carries a list (or an applied change), newest first
  const schedules = useMemo(() => (list ?? []).filter((i) => (i.kind !== 'amendment' && i.portfolios > 0) || isApplied(i)).sort((a, b) => b.effective_from.localeCompare(a.effective_from)), [list])
  const baselines = useMemo(() => schedules.filter((i) => i.kind === 'baseline'), [schedules])

  // the comparison defaults to the full list in force at `at` against the one before it
  const defTo = baselines.find((b) => b.effective_from <= at) ?? baselines[0]
  const defFrom = defTo ? baselines[baselines.indexOf(defTo) + 1] : undefined
  const to = rawTo ?? defTo?.effective_from ?? ''
  const from = rawFrom ?? defFrom?.effective_from ?? ''

  // the readout needs the day's counts on every tab; stepping dates keeps the previous result on screen (dimmed)
  const structure = useQuery(structureQuery(at))
  const diff = useQuery({ ...diffQuery(from, to), enabled: compare && !!from && !!to })

  const sample = !!(instruments.data?.sample || structure.data?.sample || diff.data?.sample)
  const first = earliestOf(structure.error) ?? earliestOf(diff.error) ?? schedules[schedules.length - 1]?.effective_from
  const noSchedule = structure.error instanceof ApiProblem && structure.error.code === 'not_in_coverage'
  const refreshing = compare ? diff.isPlaceholderData : structure.isPlaceholderData

  // who issued the gazette on screen: its own head of state, else whoever held office on its first day
  const issuer = useMemo(() => {
    const ins = structure.data?.data.instrument
    if (!ins) return null
    const key = (list ?? []).find((i) => i.doc_id === ins.doc_id)?.head_of_state_key
    const mine = key ? terms.filter((t) => t.person_key === key) : []
    return mine.find((t) => ins.effective_from >= t.from && (t.to === null || ins.effective_from < t.to)) ?? mine[0] ?? presidentAt(terms, ins.effective_from)
  }, [structure.data, list, terms])

  // "Show this term": zoom to the term and, where there is one date, go to the first full list issued in it
  const goTerm = (t: MergedTerm) => set({ z: 'era', at: termLanding(t, list ?? [], first ?? t.from), ...(view !== 'date' ? { view: null } : {}) })
  const compareTerm = (t: MergedTerm) => {
    const inTerm = baselines.filter((b) => b.effective_from >= t.from && (t.to === null || b.effective_from < t.to))
    const last = inTerm[0]
    const firstOf = inTerm.length > 1 ? inTerm[inTerm.length - 1] : last ? baselines[baselines.indexOf(last) + 1] : undefined
    if (last && firstOf) set({ view: 'compare', from: firstOf.effective_from, to: last.effective_from })
  }
  const setView = (v: string) => set({ view: v === 'date' ? null : v })

  // go to an element that may live on another tab: switch tab, wait for it to mount, scroll to it, and flash it for 1.2s
  const reduced = useReducedMotion()
  const jump = (id: string, tab: 'date' | 'time', flash: boolean) => {
    if (view !== tab) set({ view: tab === 'date' ? null : tab })
    let tries = 0
    const find = () => {
      const el = document.getElementById(id)
      if (!el) {
        if (++tries < 40) requestAnimationFrame(find)
        return
      }
      el.scrollIntoView({ behavior: reduced ? 'auto' : 'smooth', block: 'center' })
      if (flash) {
        el.dataset.flash = 'true'
        window.setTimeout(() => delete el.dataset.flash, 1200)
      }
    }
    requestAnimationFrame(find)
  }

  // the sticky bar: the compact date control appears once the timeline is off screen
  const [timelineRef, timelineOn] = useOnScreen<HTMLElement>()
  const sentinel = useRef<HTMLDivElement | null>(null)
  const [stuck, setStuck] = useState(false)
  useEffect(() => {
    const el = sentinel.current
    if (!el) return
    const io = new IntersectionObserver(([x]) => setStuck(!x.isIntersecting && x.boundingClientRect.top < 72), { rootMargin: '-72px 0px 0px 0px' })
    io.observe(el)
    return () => io.disconnect()
  }, [])
  const stepGazette = (dir: 1 | -1) => {
    const asc = [...(list ?? [])].sort((a, b) => a.effective_from.localeCompare(b.effective_from))
    const t = dir > 0 ? asc.find((i) => i.effective_from > at) : [...asc].reverse().find((i) => i.effective_from < at)
    if (t) set({ at: t.effective_from })
  }

  const readoutState = instruments.isPending || (structure.isPending && !noSchedule) ? 'loading' : noSchedule ? 'before' : structure.isError ? 'error' : 'ready'

  return (
    <article className="mx-auto max-w-[1240px] px-5 pt-28 pb-24 sm:px-8 sm:pt-32">
      <header>
        <p className="t-label inline-flex items-center gap-2">
          <Landmark className="size-3.5" aria-hidden /> {t('page.eyebrow')}
          {sample && <SampleMark title={t('page.sample')} />}
        </p>
        <h1 className="t-h1 mt-3 max-w-[18ch]">{t('page.title')}</h1>
        {lang !== 'en' && <p className="mt-3 max-w-[62ch] text-xs text-ink3">{t('page.englishNames')}</p>}
        <EraReadout
          at={at}
          today={today}
          structure={structure.data?.data}
          term={term}
          primeMinister={primeMinister}
          pendingChanges={structure.data?.data.amendments_since.length ?? 0}
          sample={!!structure.data?.sample}
          state={readoutState}
          earliest={first}
          onGo={(iso) => set({ at: iso })}
          instruments={list}
          onShowTerm={goTerm}
          onCompareTerm={compareTerm}
          issuer={issuer}
          compare={compare && from && to ? { from, to, fromTerm: presidentAt(terms, from), toTerm: presidentAt(terms, to) } : null}
          onLaterChanges={() => jump('later-changes', 'date', false)}
          onRetry={() => void structure.refetch()}
        />
      </header>

      <section ref={timelineRef} className="mt-8" aria-label={t('page.timeline.label')}>
        {instruments.isPending ? (
          <Skeleton className="h-[280px] w-full rounded-2xl sm:h-[292px]" aria-busy aria-label={t('page.timeline.loading')} />
        ) : instruments.isError ? (
          <Failure error={instruments.error} retry={() => void instruments.refetch()} />
        ) : list && list.length ? (
          <Timeline
            instruments={list}
            terms={terms}
            at={at}
            today={today}
            mode={view}
            from={from || undefined}
            to={to || undefined}
            comparable={schedules}
            zoom={zoom}
            onAt={(d) => set({ at: d })}
            onRange={(f, t) => set({ from: f, to: t })}
            onZoom={(z) => set({ z })}
            onPresident={(key) => jump(`era-${key}`, 'time', true)}
            onCompareTerm={compareTerm}
            presidentsFailed={presidents.isError}
          />
        ) : (
          <StateBox title={t('page.empty.title')}>{t('page.empty.body')}</StateBox>
        )}
      </section>

      <Tabs value={view} onValueChange={setView} className="mt-8 gap-4">
        <div ref={sentinel} aria-hidden className="-mb-4 h-px" />
        {stuck && <div aria-hidden className="pointer-events-none fixed inset-x-0 top-0 z-[19] h-[calc(var(--nav-h)+28px)] bg-linear-to-b from-bg from-70% to-transparent" />}
        <div className={cn('sticky top-[calc(var(--nav-h)+16px)] z-20 -mx-2 flex items-center justify-between gap-3 rounded-xl px-2 py-2 transition-[background-color,border-color,box-shadow] duration-150', stuck ? 'glass bg-[color-mix(in_oklab,var(--bg)_92%,transparent)]!' : 'border border-transparent')}>
          <TabsList className="h-11 w-full grid-cols-3 max-sm:grid sm:h-10 sm:w-fit">
            <TabsTrigger value="date" className="px-2 text-[13px] max-sm:leading-tight max-sm:whitespace-normal sm:px-4 sm:text-sm">
              {t('page.tabs.date')}
            </TabsTrigger>
            <TabsTrigger value="compare" className="px-2 text-[13px] max-sm:leading-tight max-sm:whitespace-normal sm:px-4 sm:text-sm">
              {t('page.tabs.compare')}
            </TabsTrigger>
            <TabsTrigger value="time" className="px-2 text-[13px] max-sm:leading-tight max-sm:whitespace-normal sm:px-4 sm:text-sm">
              {t('page.tabs.time')}
            </TabsTrigger>
          </TabsList>
          {view !== 'time' && (
            <div
              className={cn('hidden items-center gap-1.5 transition-opacity duration-150 sm:flex', timelineOn ? 'invisible opacity-0' : 'opacity-100')}
              aria-hidden={timelineOn || undefined}
              inert={timelineOn || undefined}
            >
              {compare ? (
                <Button variant="outline" size="sm" className="t-num h-9" onClick={() => document.getElementById('compare-pickers')?.scrollIntoView({ behavior: 'smooth', block: 'center' })}>
                  {t('page.bar.compare', { from: fmtDay(from), to: fmtDay(to) })}
                </Button>
              ) : (
                <>
                  {term && <PresidentAvatar person={term} size={20} />}
                  <Button variant="ghost" size="icon-sm" className="size-9" onClick={() => stepGazette(-1)} aria-label={t('page.bar.prev')}>
                    <ChevronLeft />
                  </Button>
                  <span className="t-num min-w-[6.5rem] text-center text-sm font-semibold text-ink">{fmtDay(at)}</span>
                  <Button variant="ghost" size="icon-sm" className="size-9" onClick={() => stepGazette(1)} aria-label={t('page.bar.next')}>
                    <ChevronRight />
                  </Button>
                </>
              )}
            </div>
          )}
        </div>

        <div className={cn('min-h-[320px] transition-opacity', refreshing && 'opacity-60')} aria-busy={refreshing || undefined}>
          <TabsContent value="date">
            {instruments.isPending || structure.isPending ? (
              layout === 'cards' ? <CardsSkeleton /> : <BodySkeleton h="h-96" />
            ) : structure.isError ? (
              noSchedule ? (
                <StateBox title={first ? t('page.before.title', { date: fmtDay(first) }) : t('page.before.titleNoDate')}>
                  {t('page.before.body', { date: fmtDay(at) })}
                  {first && (
                    <div className="mt-3">
                      <Button variant="outline" size="sm" onClick={() => set({ at: first })}>
                        {t('goTo', { date: fmtDay(first) })}
                      </Button>
                    </div>
                  )}
                </StateBox>
              ) : (
                <Failure error={structure.error} retry={() => void structure.refetch()} />
              )
            ) : structure.data.data.portfolios.length === 0 ? (
              <StateBox title={t('page.noMinistries.title')}>{t('page.noMinistries.body')}</StateBox>
            ) : (
              <StructureView
                s={structure.data.data}
                sample={structure.data.sample}
                at={at}
                layout={layout}
                onLayout={(l) => set({ layout: l === 'cards' ? null : l })}
                onMinistry={(k) => set({ m: k })}
                onEntity={(k) => set({ e: k })}
                onAmendment={(d) => set({ am: d })}
                president={term}
                primeMinister={primeMinister}
              />
            )}
          </TabsContent>

          <TabsContent value="compare" className="flex flex-col gap-6">
            {instruments.isPending ? (
              <BodySkeleton h="h-80" />
            ) : (
              <>
                {schedules.length > 1 && (
                  <div id="compare-pickers" className="scroll-mt-40">
                    <CompareControls baselines={schedules} from={from} to={to} onChange={(f, t) => set({ from: f, to: t })} />
                  </div>
                )}
                {!from || !to ? (
                  <StateBox title={t('page.compare.needTwo.title')}>{t('page.compare.needTwo.body')}</StateBox>
                ) : diff.isPending ? (
                  <BodySkeleton h="h-80" />
                ) : diff.isError ? (
                  diff.error instanceof ApiProblem && diff.error.code === 'not_in_coverage' ? (
                    <StateBox title={t('page.compare.noList.title')}>{first ? t('page.compare.noList.body', { date: fmtDay(first) }) : t('page.compare.noList.bodyNoDate')}</StateBox>
                  ) : (
                    <Failure error={diff.error} retry={() => void diff.refetch()} />
                  )
                ) : (
                  <CompareView diff={diff.data.data} sample={diff.data.sample} onOpen={(k) => set({ e: k })} />
                )}
              </>
            )}
          </TabsContent>

          <TabsContent value="time">
            {instruments.isPending ? (
              <BodySkeleton h="h-80" />
            ) : (
              <OverTime
                instruments={list ?? []}
                terms={terms}
                lineage={lineage.data?.data}
                today={today}
                who={who}
                onWho={(k) => set({ who: k })}
                onAt={(d) => set({ view: null, at: d })}
                onCompare={(f, t) => set({ view: 'compare', from: f, to: t })}
              />
            )}
          </TabsContent>
        </div>
      </Tabs>

      <AboutData instruments={list ?? []} structure={structure.data?.data} terms={terms} />

      <MinistrySheet
        portfolioKey={m}
        structure={structure.data?.data}
        at={at}
        onClose={() => set({ m: null })}
        onEntity={(k) => set({ e: k })}
        onNavigate={(k) => set({ m: k })}
        onCompare={(f, t) => set({ m: null, view: 'compare', from: f, to: t })}
        today={today}
        onChart={(family) => {
          set({ m: null, view: 'time', who: family })
          jump('ministers', 'time', false)
        }}
      />
      <HistoryDrawer entityKey={entity} onClose={() => set({ e: null })} today={today} />
      <AmendmentDrawer docId={amendment} onClose={() => set({ am: null })} onCompare={(f, t) => set({ am: null, view: 'compare', from: f, to: t })} />
    </article>
  )
}
