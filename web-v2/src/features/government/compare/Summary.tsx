// The answer first: one sentence, the two gazettes it compares, one bar for how much changed, one line for the ministries.
import { Trans, useTranslation } from 'react-i18next'
import type { Diff } from '@/api/civic'
import { gazetteNumber } from '@/api/civic'
import { SampleMark } from '@/components/common/bits'
import type { Theme } from '@/lib/hooks'
import type { TFunction } from 'i18next'
import { fmtInt } from '@/lib/format'
import { fmtDay, GazetteStamp, Question } from '../shared'
import { joinNodes } from './joinNodes'
import { ChangeBar, type ChangeCounts, type ChangeKey } from './ChangeBar'
import { MinistryChanges } from './MinistryChanges'

const bold = <strong className="t-num font-semibold" />

/** the day as typed, with the gazette it fell under when they differ: "12 Mar 2021 (list from 27 Sep 2024)" */
function dayOf(t: TFunction<'govdetail'>, asked: string | null | undefined, effective: string) {
  return asked && asked !== effective ? t('summary.listFrom', { asked: fmtDay(asked), effective: fmtDay(effective) }) : fmtDay(effective)
}

/** "171 institutions moved to a different ministry, 22 were added and 2 were removed." */
function Sentence({ from, to, c, showStayed }: { from: string; to: string; c: ChangeCounts; showStayed: boolean }) {
  const { t } = useTranslation('govdetail')
  const part = (key: 'summary.moved' | 'summary.added' | 'summary.removed', n: number) => <Trans t={t} i18nKey={key} count={n} values={{ n: fmtInt(n) }} components={{ 0: bold }} />
  const parts: React.ReactNode[] = []
  if (c.moved > 0) parts.push(part('summary.moved', c.moved))
  if (c.added > 0) parts.push(part('summary.added', c.added))
  if (c.removed > 0) parts.push(part('summary.removed', c.removed))
  return (
    <>
      {t('summary.lead', { from, to })} {joinNodes(parts)}.
      {showStayed && <> <Trans t={t} i18nKey="summary.stayed" count={c.stayed} values={{ n: fmtInt(c.stayed) }} components={{ 0: bold }} /></>}
    </>
  )
}

export function Summary({
  diff,
  counts,
  showStayed,
  sample,
  theme,
  changed,
  onReveal,
  askedFrom,
  askedTo,
}: {
  diff: Diff
  counts: ChangeCounts
  showStayed: boolean
  sample: boolean
  theme: Theme
  /** false when no institution moved, was added or was removed: the sentence and the bar are left out */
  changed: boolean
  onReveal: (k: Exclude<ChangeKey, 'stayed'>) => void
  /** the days as typed in the URL, which can fall between two gazettes */
  askedFrom?: string | null
  askedTo?: string | null
}) {
  const { t } = useTranslation('govdetail')
  return (
    <section aria-label={t('summary.region')} className="flex flex-col gap-6">
      {changed && (
        <div>
          <p className="t-lead max-w-[70ch] text-ink">
            <Sentence from={dayOf(t, askedFrom, diff.from.effective_from)} to={dayOf(t, askedTo, diff.to.effective_from)} c={counts} showStayed={showStayed} />
          </p>
          <p className="mt-2 flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-ink2">
            <GazetteStamp docId={diff.from.doc_id} number={diff.from.number ?? gazetteNumber(diff.from.doc_id)} />
            <span>{t('summary.against')}</span>
            <GazetteStamp docId={diff.to.doc_id} number={diff.to.number ?? gazetteNumber(diff.to.doc_id)} />
            {sample && <SampleMark />}
          </p>
        </div>
      )}
      {changed && (
        <div>
          <Question id="how-much-h" title={t('summary.howMuch')} />
          <div className="mt-3">
            <ChangeBar counts={counts} showStayed={showStayed} theme={theme} onReveal={onReveal} />
          </div>
        </div>
      )}
      <MinistryChanges diff={diff} />
    </section>
  )
}
