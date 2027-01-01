import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ratesQuery } from '@/api/homes'
import { Button } from '@/components/ui/button'
import { Building } from '@/features/homes/Building'
import { Districts } from '@/features/homes/Districts'
import { Loan } from '@/features/homes/Loan'
import { newest, type Plan } from '@/features/homes/model'
import { Prices } from '@/features/homes/Prices'
import { Rates } from '@/features/homes/Rates'
import { SideBySide } from '@/features/homes/SideBySide'
import { fmtDate, fmtPct } from '@/lib/format'

const JUMPS = ['districts', 'loan', 'prices', 'rates', 'building', 'table'] as const
const START: Omit<Plan, 'rate'> = { price: 15_000_000, deposit: 25, years: 20, share: 30, earners: 2 }

/** /homes: what homes cost, what people earn in each district, and what that pay can carry. */
export default function Homes() {
  const { t } = useTranslation('homes')
  const rates = useQuery(ratesQuery)
  const latest = newest(rates.data?.lines.get('awnlr'))
  const [plan, setPlan] = useState<Omit<Plan, 'rate'> & { rate?: number }>(START)
  // until the reader moves it, the rate is the newest average of new bank loans
  const full: Plan = { ...plan, rate: plan.rate ?? (latest ? Math.round(latest.value * 10) / 10 : 12) }
  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-16 sm:px-8 sm:pt-32">
      <header className="max-w-[72ch]">
        <p className="t-label">{t('page.eyebrow')}</p>
        <h1 className="t-h1 mt-2">{t('page.title')}</h1>
        <p className="t-lead mt-3">{t('page.lead')}</p>
        <nav aria-label={t('page.jumpLabel')} className="mt-5 flex flex-wrap gap-2">
          {JUMPS.map((id) => (
            <Button asChild key={id} variant="inline">
              <a href={`#${id}`} className="pressable inline-flex h-8 items-center rounded-full border border-line2 bg-bg2/60 px-3 text-[12.5px] text-ink2 hover:text-ink">
                {t(`page.jump.${id}`)}
              </a>
            </Button>
          ))}
        </nav>
      </header>
      <Districts plan={full} />
      <Loan plan={full} set={(p) => setPlan((was) => ({ ...was, ...p }))} rateHint={latest ? t('loan.rateHint', { rate: fmtPct(latest.value, 2), month: fmtDate(`${latest.period}-01`, 'monthYear') }) : undefined} />
      <Prices />
      <Rates />
      <Building />
      <SideBySide />
      <section aria-labelledby="about-h" className="mt-14 max-w-[72ch] sm:mt-16">
        <h2 id="about-h" className="t-h2 !text-[clamp(1.35rem,1.1rem+1vw,1.85rem)]">
          {t('about.title')}
        </h2>
        <ul className="mt-3 flex list-disc flex-col gap-2 pl-5 text-[14px] leading-relaxed text-ink2">
          {(['noPrices', 'asking', 'pay', 'basics', 'advice'] as const).map((k) => (
            <li key={k}>{t(`about.${k}`)}</li>
          ))}
        </ul>
      </section>
    </div>
  )
}
