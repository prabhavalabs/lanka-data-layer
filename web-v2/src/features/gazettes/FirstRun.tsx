import { useTranslation } from 'react-i18next'
import type { GazetteMeta } from '@/api/gazettes'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { WhyButton } from './PrivacyNote'
import type { GazettePatch } from './state'

const NONE: GazettePatch = { q: '', no: '', from: '', to: '', kind: [], place: '', in: '', sort: '' }
const weekAgo = () => new Date(Date.now() - 7 * 86_400_000).toISOString().slice(0, 10)

/** Example searches and a plain-words intro. Shown while there is no search; the newest gazettes follow below. */
export function FirstRun({ meta, onPick }: { meta?: GazetteMeta; onPick: (patch: GazettePatch) => void }) {
  const { t } = useTranslation('gazettes')
  // a search term is data, not interface text: it is written as the gazette prints it and kept in its own language
  const words: { q: string; lang?: 'si' | 'ta' }[] = [
    { q: 'appointment of ministers' },
    { q: 'electricity tariff' },
    { q: 'minimum wage' },
    { q: 'local government election' },
    ...((meta?.text_coverage.si.searchable ?? 1) > 0 ? [{ q: 'මැතිවරණ', lang: 'si' as const }] : []),
    ...((meta?.text_coverage.ta.searchable ?? 1) > 0 ? [{ q: 'தேர்தல்', lang: 'ta' as const }] : []),
  ]
  return (
    <div className="space-y-6">
      <section aria-labelledby="gz-try">
        <h2 id="gz-try" className="t-label mb-3">
          {t('first.try')}
        </h2>
        <ul className="flex flex-wrap gap-2">
          <li>
            <Button type="button" variant="outline" size="sm" className="h-9 rounded-full font-mono text-[12.5px]" onClick={() => onPick({ ...NONE, no: '2412/08' })}>
              2412/08
            </Button>
          </li>
          {words.map((w) => (
            <li key={w.q}>
              <Button type="button" variant="outline" size="sm" className="h-9 rounded-full" lang={w.lang ?? 'en'} onClick={() => onPick({ ...NONE, q: w.q, in: w.lang ?? '' })}>
                {w.q}
              </Button>
            </li>
          ))}
          <li>
            <Button type="button" variant="outline" size="sm" className="h-9 rounded-full" onClick={() => onPick({ ...NONE, kind: ['land_acquisition'], place: 'LK12' })}>
              {t('first.landGampaha')}
            </Button>
          </li>
          <li>
            <Button type="button" variant="outline" size="sm" className="h-9 rounded-full" onClick={() => onPick({ ...NONE, q: 'rates of exchange', from: weekAgo() })}>
              {t('first.exchange')}
            </Button>
          </li>
        </ul>
      </section>
      <Card className="gap-2 rounded-2xl border border-line bg-bg2 p-5 shadow-none">
        <h2 className="text-[15px] font-semibold text-ink">{t('first.howTitle')}</h2>
        <p className="max-w-[88ch] text-[14px] leading-relaxed text-ink2">
          {t('first.how')} <WhyButton />
        </p>
      </Card>
    </div>
  )
}
