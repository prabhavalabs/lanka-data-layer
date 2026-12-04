// One ministry in full, in a modal (the whole screen on a phone), URL `m=<portfolio_key>`: its institutions by kind, its functions and its laws.
import { useQuery } from '@tanstack/react-query'
import { ChevronLeft, ChevronRight, Search, X } from 'lucide-react'
import { useEffect, useMemo, useRef, useState } from 'react'
import { Trans, useTranslation } from 'react-i18next'
import { instrumentsQuery, KINDS, shortOf, type Structure, type StructurePortfolio } from '@/api/civic'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { DetailModal } from '@/components/ui/dialog'
import { Skeleton } from '@/components/ui/skeleton'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { fmtInt } from '@/lib/format'
import { L, useLocalizedText } from '@/i18n/localized'
import { useTheme, type Theme } from '@/lib/hooks'
import { cn } from '@/lib/utils'
import { HolderLine } from '@/features/people/shared'
import { MinistryPlaces } from './sheet/MinistryPlaces'
import { peopleCount, PeopleTab } from './sheet/PeopleTab'
import { fmtDay, GazetteStamp, KIND_PLAIN, KindDot, Mark, StateBox } from './shared'

export type MinistrySheetProps = {
  /** `portfolio_key` from the URL; null keeps the modal closed */
  portfolioKey: string | null
  /** the structure for `at`, once loaded */
  structure?: Structure
  at: string
  onClose(): void
  /** open one institution's history */
  onEntity(key: string): void
  /** previous or next ministry in the gazette's order */
  onNavigate(portfolioKey: string): void
  /** "See what it became": open What changed between two days */
  onCompare(from: string, to: string): void
  /** today, for "has been" and "had been" */
  today: string
  /** "Open chart": Ministers over time for this ministry's subject */
  onChart(familyKey: string): void
}

type Tab = 'institutions' | 'functions' | 'laws' | 'people'

/** a tab's scrolling panel: it is as tall as its content until the modal reaches its full height, then it scrolls */
const SCROLL = 'scroll-thin min-h-0 flex-1 overflow-x-hidden overflow-y-auto overscroll-contain'

function Numbered({ items, empty }: { items: { item_no: number; text: string }[]; empty: string }) {
  if (!items.length) return <p className="px-5 py-6 text-sm text-ink2 sm:px-6">{empty}</p>
  return (
    <ol className="px-5 pt-4 pb-1 sm:px-6 md:columns-2 md:gap-x-10">
      {items.map((x) => (
        <li key={x.item_no} className="mb-3 grid break-inside-avoid grid-cols-[2.25rem_1fr] gap-x-1 text-sm leading-relaxed text-ink">
          <span className="t-label t-num pt-0.5">{x.item_no}</span>
          <span lang="en">{x.text}</span>
        </li>
      ))}
    </ol>
  )
}

function Institutions({ p, onEntity, theme }: { p: StructurePortfolio; onEntity(key: string): void; theme: Theme }) {
  const { t } = useTranslation('government')
  const [find, setFind] = useState('')
  const needle = find.trim().toLowerCase()
  const groups = useMemo(
    () =>
      KINDS.map((k) => [k, p.institutions.filter((i) => i.kind === k && (!needle || i.text.toLowerCase().includes(needle)))] as const).filter(([, xs]) => xs.length),
    [p.institutions, needle],
  )
  if (!p.institutions.length) return <p className="px-5 py-6 text-sm text-ink2">{t('ministry.noInstitutions')}</p>
  return (
    <>
      <div className="relative shrink-0 px-5 pt-3 pb-2 sm:px-6">
        <Label htmlFor="ministry-find" className="sr-only">
          {t('ministry.find')}
        </Label>
        <Search className="pointer-events-none absolute top-1/2 left-8 size-4 sm:left-9 -translate-y-[40%] text-ink3" aria-hidden />
        <Input
          id="ministry-find"
          type="search"
          value={find}
          onChange={(e) => setFind(e.target.value)}
          placeholder={t('ministry.find')}
          autoComplete="off"
          className="h-11 rounded-xl border-line2 bg-bg2 pr-10 pl-9 text-base text-ink sm:h-10 sm:text-sm dark:bg-bg2 [&::-webkit-search-cancel-button]:hidden"
        />
        {find && (
          <Button type="button" variant="ghost" size="icon-sm" onClick={() => setFind('')} aria-label={t('ministry.clear')} className="absolute top-1/2 right-6 size-8 -translate-y-[40%] text-ink3 sm:right-7">
            <X className="size-4" />
          </Button>
        )}
      </div>
      <div className={SCROLL}>
        {groups.length === 0 ? (
          <p className="px-5 py-6 text-sm text-ink2">{t('ministry.noMatch', { query: find.trim() })}</p>
        ) : (
          groups.map(([k, xs]) => (
            <section key={k} aria-label={`${KIND_PLAIN[k]}, ${xs.length}`}>
              <h3 className="t-label sticky top-0 z-10 bg-bg2 px-5 py-2 sm:px-6">
                {KIND_PLAIN[k]} · {xs.length}
              </h3>
              <ul className="px-3 pb-2 sm:px-4 md:columns-2 md:gap-x-4">
                {xs.map((i) => (
                  <li key={i.item_no} className="flex break-inside-avoid items-start gap-1 rounded-md px-2 hover:bg-bg3">
                    <span className="mt-[0.7rem] shrink-0">
                      <KindDot kind={i.kind} theme={theme} />
                    </span>
                    {i.entity_key ? (
                      <button type="button" lang="en" onClick={() => onEntity(i.entity_key!)} aria-label={t('ministry.history', { name: i.text })} className="min-h-9 min-w-0 flex-1 rounded px-1.5 py-1.5 text-left text-sm leading-snug text-ink hover:text-brand-ink">
                        <Mark text={i.text} q={find} />
                      </button>
                    ) : (
                      <span lang="en" className="min-h-9 min-w-0 flex-1 px-1.5 py-1.5 text-sm leading-snug text-ink">
                        <Mark text={i.text} q={find} />
                      </span>
                    )}
                    <GazetteStamp variant="icon" docId={i.doc_id ?? p.doc_id} page={i.page} className="mt-1.5" />
                  </li>
                ))}
              </ul>
            </section>
          ))
        )}
      </div>
    </>
  )
}

export function MinistrySheet({ portfolioKey, structure, at, onClose, onEntity, onNavigate, onCompare, today, onChart }: MinistrySheetProps) {
  const { t } = useTranslation('government')
  const text = useLocalizedText()
  const [theme] = useTheme()
  const instruments = useQuery({ ...instrumentsQuery(), enabled: !!portfolioKey })
  const [tab, setTab] = useState<Tab>('institutions')

  // keep showing the last ministry while the modal fades out
  const [kept, setKept] = useState<string | null>(portfolioKey)
  if (portfolioKey && portfolioKey !== kept) setKept(portfolioKey)
  const key = portfolioKey ?? kept

  // the structure kept on screen while a new date loads has the old date on it: treat that as loading
  const loaded = structure && structure.at === at ? structure : null
  const idx = loaded && key ? loaded.portfolios.findIndex((x) => x.portfolio_key === key) : -1
  const p = loaded && idx >= 0 ? loaded.portfolios[idx] : undefined
  const prev = p && idx > 0 ? loaded!.portfolios[idx - 1] : undefined
  const next = p && loaded && idx < loaded.portfolios.length - 1 ? loaded.portfolios[idx + 1] : undefined

  // the last day this ministry was seen on, for "There was no Minister of ... on {date}" and "See what it became"
  const [seen, setSeen] = useState<{ key: string; title: string; at: string } | null>(null)
  if (p && (seen?.key !== p.portfolio_key || seen.at !== at)) setSeen({ key: p.portfolio_key, title: p.title, at })
  const gone = !!loaded && !!key && idx < 0
  const goneTitle = seen && seen.key === key ? seen.title : null

  // focus goes back to whatever opened the modal (a card footer, an org chart node, a tile), or to the card's footer
  const opener = useRef<HTMLElement | null>(null)
  const titleRef = useRef<HTMLHeadingElement | null>(null)
  useEffect(() => {
    const onFocus = (e: FocusEvent) => {
      const t = e.target as HTMLElement | null
      if (t && !t.closest('[role="dialog"]')) opener.current = t
    }
    document.addEventListener('focusin', onFocus)
    return () => document.removeEventListener('focusin', onFocus)
  }, [])

  // the two days to compare: where this ministry was last seen and today's view, else the full list for the day and the one after it
  const pair = (): [string, string] | null => {
    if (seen && seen.key === key && seen.at !== at) return seen.at < at ? [seen.at, at] : [at, seen.at]
    const base = (instruments.data?.data ?? []).filter((i) => i.kind === 'baseline' && i.portfolios > 0).sort((a, b) => a.effective_from.localeCompare(b.effective_from))
    const i = base.reduce((n, b, k) => (b.effective_from <= at ? k : n), -1)
    if (i >= 0 && i < base.length - 1) return [base[i].effective_from, base[i + 1].effective_from]
    if (i > 0) return [base[i - 1].effective_from, base[i].effective_from]
    return null
  }
  const becameCompare = () => {
    const x = pair()
    if (x) onCompare(x[0], x[1])
  }

  return (
    <DetailModal
      open={!!portfolioKey}
      onOpenChange={(o) => !o && onClose()}
      size="xl"
      // pinned by its top edge: the tabs stay put when one tab is shorter than the next
      align="top"
      scroll={false}
      eyebrow={<span className="t-num">{p ? t('ministry.heading', { seq: String(p.seq).padStart(2, '0') }) : t('ministry.label')}</span>}
      title={p ? <L v={p.title} /> : gone && goneTitle ? <L v={goneTitle} /> : t('ministry.label')}
      titleRef={titleRef}
      headerExtra={p?.holder_state && <HolderLine info={{ holder_state: p.holder_state, holder: p.holder, other_holders: p.other_holders, last_holder: p.last_holder }} coverageFrom={loaded?.holders_coverage?.from} size="md" className="mt-3" />}
      metaClassName="mt-2 min-h-6 text-sm"
      meta={
        p ? (
          <span>
            <Trans
              t={t}
              i18nKey="ministry.setOut"
              values={{ date: fmtDay(at) }}
              components={{ 1: <GazetteStamp docId={p.doc_id} number={p.doc_id.replace(/^gze-/, '').replace('-', '/')} page={p.page} /> }}
            />
          </span>
        ) : gone ? (
          <span>{t('ministry.notInForce', { date: fmtDay(at) })}</span>
        ) : (
          <span>{t('ministry.loading')}</span>
        )
      }
      contentProps={{
        onOpenAutoFocus: (e) => {
          // the close button is not the first thing to read: land on the title, without a focus ring
          e.preventDefault()
          titleRef.current?.focus()
        },
        onCloseAutoFocus: (e) => {
          e.preventDefault()
          const el = opener.current?.isConnected ? opener.current : document.querySelector<HTMLElement>(`[data-ministry="${CSS.escape(key ?? '')}"]`)
          el?.focus()
        },
      }}
      footerClassName="flex-nowrap justify-between px-3 py-2 sm:px-4"
      footer={
        (prev || next) && (
          <>
            {prev ? (
              <Button type="button" variant="ghost" size="sm" onClick={() => onNavigate(prev.portfolio_key)} className="min-w-0 max-w-[48%] justify-start max-sm:h-11" aria-label={t('ministry.prev', { title: text(prev.title) })}>
                <ChevronLeft aria-hidden />
                <span className="truncate"><L v={shortOf(prev)} marker={false} /></span>
              </Button>
            ) : (
              <span />
            )}
            {next ? (
              <Button type="button" variant="ghost" size="sm" onClick={() => onNavigate(next.portfolio_key)} className="min-w-0 max-w-[48%] justify-end max-sm:h-11" aria-label={t('ministry.next', { title: text(next.title) })}>
                <span className="truncate"><L v={shortOf(next)} marker={false} /></span>
                <ChevronRight aria-hidden />
              </Button>
            ) : (
              <span />
            )}
          </>
        )
      }
    >
      {p ? (
        <Tabs value={tab} onValueChange={(v) => setTab(v as Tab)} className="min-h-0 flex-1 gap-0">
          <div className="shrink-0 px-5 pb-1 sm:px-6">
            <MinistryPlaces familyKey={p.family_key} />
            <TabsList className={cn('h-10 w-full max-sm:flex max-sm:h-11 max-sm:justify-start max-sm:overflow-x-auto max-sm:no-scrollbar', p.holder_state ? 'sm:grid sm:grid-cols-4' : 'sm:grid sm:grid-cols-3')}>
              <TabsTrigger value="institutions" className="text-[13px] max-sm:shrink-0 max-sm:px-3">
                {t('ministry.tabs.institutions')} <span className="t-num text-ink3">{fmtInt(p.institutions.length)}</span>
              </TabsTrigger>
              <TabsTrigger value="functions" className="text-[13px] max-sm:shrink-0 max-sm:px-3">
                {t('ministry.tabs.functions')} <span className="t-num text-ink3">{fmtInt(p.functions.length)}</span>
              </TabsTrigger>
              <TabsTrigger value="laws" className="text-[13px] max-sm:shrink-0 max-sm:px-3">
                {t('ministry.tabs.laws')} <span className="t-num text-ink3">{fmtInt(p.laws.length)}</span>
              </TabsTrigger>
              {p.holder_state && (
                <TabsTrigger value="people" className="text-[13px] max-sm:shrink-0 max-sm:px-3">
                  {t('ministry.tabs.people')} <span className="t-num text-ink3">{fmtInt(peopleCount(p))}</span>
                </TabsTrigger>
              )}
            </TabsList>
          </div>
          <TabsContent value="institutions" className="flex min-h-0 flex-1 flex-col border-t border-line">
            <Institutions key={p.portfolio_key} p={p} onEntity={onEntity} theme={theme} />
          </TabsContent>
          <TabsContent value="functions" className="flex min-h-0 flex-1 flex-col border-t border-line">
            <div className={SCROLL}>
              <Numbered items={p.functions} empty={t('ministry.noFunctions')} />
            </div>
          </TabsContent>
          <TabsContent value="laws" className="flex min-h-0 flex-1 flex-col border-t border-line">
            <div className={SCROLL}>
              {p.laws.length > 0 && <p className="px-5 pt-4 text-xs text-ink2 sm:px-6">{t('ministry.laws', { count: p.laws.length })}</p>}
              <Numbered items={p.laws} empty={t('ministry.noLaws')} />
            </div>
          </TabsContent>
          {p.holder_state && (
            <TabsContent value="people" className="flex min-h-0 flex-1 flex-col border-t border-line">
              <div className={SCROLL}>
                <PeopleTab key={p.portfolio_key} p={p} at={at} today={today} coverageFrom={loaded?.holders_coverage?.from} onChart={onChart} />
              </div>
            </TabsContent>
          )}
        </Tabs>
      ) : gone ? (
        <div className="min-h-0 flex-1 overflow-y-auto border-t border-line px-5 py-6 sm:px-6">
          <StateBox title={t('ministry.goneTitle', { name: goneTitle ? text(goneTitle) : t('ministry.goneFallback', { key }), date: fmtDay(at) })}>
            <p>{t('ministry.goneBody')}</p>
            <div className="mt-3 flex flex-wrap items-center justify-center gap-2">
              <Button type="button" variant="outline" size="sm" onClick={becameCompare} disabled={!pair()}>
                {t('ministry.became')}
              </Button>
              <Button type="button" variant="ghost" size="sm" onClick={onClose}>
                {t('close')}
              </Button>
            </div>
          </StateBox>
        </div>
      ) : (
        <div className="flex flex-1 flex-col gap-3 border-t border-line px-5 py-5 sm:px-6" aria-busy aria-label={t('loading')}>
          <Skeleton className="h-10 w-full" />
          <Skeleton className="h-6 w-2/3" />
          <Skeleton className="h-6 w-1/2" />
          <Skeleton className="h-6 w-3/5" />
        </div>
      )}
    </DetailModal>
  )
}
