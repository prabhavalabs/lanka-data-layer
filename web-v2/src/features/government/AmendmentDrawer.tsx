// What one amending gazette changed, change by change, in plain words: grouped by ministry, each with the page it is
// printed on and whether it was applied. Amendments that are not applied yet say why.
import { Skeleton } from '@/components/ui/skeleton'
import { useQuery } from '@tanstack/react-query'
import { ArrowLeftRight, CircleAlert, CircleCheck, CircleDashed, GitCompareArrows, Languages } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { amendmentChangesQuery, gazetteNumber, plain, type AmendmentChange } from '@/api/civic'
import { SampleMark } from '@/components/common/bits'
import { Button } from '@/components/ui/button'
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet'
import { L } from '@/i18n/localized'
import { cn } from '@/lib/utils'
import { GazetteStamp, fmtDay, StateBox } from './shared'

type State = 'applied' | 'review' | 'skipped' | 'other' | 'pending'
const stateOf = (c: AmendmentChange): State =>
  c.applied === null ? 'pending' : c.applied && c.ok ? 'applied' : c.applied ? 'review' : c.ok ? 'other' : 'skipped'
const STATE: Record<State, { cls: string; Icon: typeof CircleCheck }> = {
  applied: { cls: 'text-ok', Icon: CircleCheck },
  review: { cls: 'text-warn', Icon: CircleAlert },
  skipped: { cls: 'text-bad', Icon: CircleAlert },
  other: { cls: 'text-ink3', Icon: Languages },
  pending: { cls: 'text-ink3', Icon: CircleDashed },
}

const dayBefore = (iso: string) => {
  const [y, m, d] = iso.split('-').map(Number)
  const t = new Date(Date.UTC(y, m - 1, d) - 86_400_000)
  return t.toISOString().slice(0, 10)
}

export function AmendmentDrawer({ docId, onClose, onCompare }: { docId: string | null; onClose: () => void; onCompare: (from: string, to: string) => void }) {
  const { t } = useTranslation('government')
  const q = useQuery(amendmentChangesQuery(docId))
  const a = q.data?.data
  const served = a && (a.status === 'validated' || a.status === 'approved') && a.changes.some((c) => c.applied)
  // a group is a ministry (English data) or, with no heading, the whole schedule (a UI label: key null)
  const groups: [string | null, AmendmentChange[]][] = []
  for (const c of a?.changes ?? []) {
    const key = c.heading_title ? plain(c.heading_title) : null
    const g = groups.find(([k]) => k === key)
    if (g) g[1].push(c)
    else groups.push([key, [c]])
  }
  const count = (s: State) => a?.changes.filter((c) => stateOf(c) === s).length ?? 0
  const failed = a?.checks.filter((c) => !c.ok && c.check !== 'review') ?? []

  return (
    <Sheet open={!!docId} onOpenChange={(o) => !o && onClose()}>
      <SheetContent aria-describedby="am-desc" className="overflow-y-auto sm:max-w-[560px]">
        <div className="px-5 pt-5 pr-14">
          <p className="t-label">{t('amendment.label')}</p>
          <SheetTitle className="mt-1.5 text-[20px] leading-tight font-semibold tracking-[-0.02em] text-ink">{t('amendment.title', { number: a?.number ?? (docId ? gazetteNumber(docId) : '') })}</SheetTitle>
          <SheetDescription id="am-desc" className="mt-1.5 flex flex-wrap items-center gap-x-2 gap-y-1 text-[13px] text-ink2">
            {a ? (
              <>
                {t('amendment.amends', { amended: a.amends ? gazetteNumber(a.amends) : t('amendment.notNamed'), date: fmtDay(a.effective_from) })}
                {docId && <GazetteStamp docId={docId} label="PDF" />}
                {q.data?.sample && <SampleMark />}
              </>
            ) : q.isError ? (
              t('amendment.notAmendment')
            ) : (
              t('amendment.loading')
            )}
          </SheetDescription>
        </div>
        <div className="px-5 pt-4 pb-8">
          {q.isPending && docId && (
            <div className="flex flex-col gap-3" aria-busy>
              <Skeleton className="h-14 w-full rounded-xl" />
              <Skeleton className="h-4 w-2/3" />
              <Skeleton className="h-4 w-full" />
            </div>
          )}
          {q.isError && <StateBox title={t('amendment.noChanges.title')} tone="bad">{t('amendment.noChanges.body')}</StateBox>}
          {a && (
            <>
              <div className={cn('rounded-xl border px-3.5 py-3 text-[13px]', served ? 'border-ok/30 bg-ok-soft' : 'border-warn/30 bg-warn-soft')} role="status">
                <p className="font-medium text-ink">{served ? t('amendment.served') : t('amendment.notServed')}</p>
                {!served && failed.length > 0 && (
                  <ul className="mt-1.5 flex list-disc flex-col gap-1 pl-4 text-ink2">
                    {failed.map((c) => (
                      <li key={c.check}>{c.detail}</li>
                    ))}
                  </ul>
                )}
              </div>
              <dl className="mt-4 grid grid-cols-2 gap-2 sm:grid-cols-4">
                {(['applied', 'review', 'skipped', 'other'] as const).map((s) => (
                  <div key={s} className="rounded-xl border border-line bg-bg2 px-3 py-2">
                    <dt className="text-[11.5px] leading-tight text-ink3">{t(`amendment.state.${s}`)}</dt>
                    <dd className="t-num mt-0.5 text-[18px] font-semibold text-ink">{count(s)}</dd>
                  </div>
                ))}
              </dl>
              {served && (
                <Button variant="outline" size="sm" className="mt-4" onClick={() => onCompare(dayBefore(a.effective_from), a.effective_from)}>
                  <GitCompareArrows /> {t('amendment.compare')}
                </Button>
              )}
              <ol className="mt-6 flex flex-col gap-6">
                {groups.map(([title, cs]) => (
                  <li key={title ?? ''}>
                    <h3 className="text-[14px] font-semibold tracking-tight text-ink">{title === null ? t('amendment.wholeSchedule') : <L v={title} />}</h3>
                    <ul className="mt-2 flex flex-col divide-y divide-line rounded-xl border border-line">
                      {cs.map((c) => {
                        const st = STATE[stateOf(c)]
                        return (
                          <li key={c.change_no} className="px-3 py-2.5">
                            <div className="flex items-start justify-between gap-2">
                              <p className="min-w-0 text-[13px] leading-snug text-ink">
                                <span className="font-medium">{t(`amendment.op.${c.op}`)}</span>
                                {c.col && <span className="text-ink2"> · {t(`amendment.col.${c.col}`)}</span>}
                                {c.note && <span className="block text-ink2">{c.note}</span>}
                              </p>
                              <span className="flex shrink-0 items-center gap-1">
                                <span className={cn('inline-flex items-center gap-1 text-[11.5px] font-medium', st.cls)}>
                                  <st.Icon className="size-3.5" aria-hidden />
                                  {t(`amendment.state.${stateOf(c)}`)}
                                </span>
                                {docId && <GazetteStamp docId={docId} page={c.page} />}
                              </span>
                            </div>
                            <details className="group/t mt-1">
                              <summary className="pressable inline-flex cursor-pointer list-none items-center gap-1 rounded text-[11.5px] text-ink3 hover:text-ink2 [&::-webkit-details-marker]:hidden">
                                <ArrowLeftRight className="size-3" aria-hidden /> {t('amendment.clause', { clause: c.clause })}
                              </summary>
                              <p lang={c.text ? 'en' : undefined} className="mt-1 text-[12px] leading-relaxed text-ink2">{c.text || t('amendment.noSentence')}</p>
                            </details>
                          </li>
                        )
                      })}
                    </ul>
                  </li>
                ))}
              </ol>
              <p className="mt-6 text-[12px] leading-relaxed text-ink3">
                {t('amendment.foot')}
              </p>
            </>
          )}
        </div>
      </SheetContent>
    </Sheet>
  )
}
