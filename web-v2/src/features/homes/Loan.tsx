import { useTranslation } from 'react-i18next'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Section, Seg, Stat } from '@/features/finances/parts'
import { fmtInt, fmtPct } from '@/lib/format'
import { costOf, type Plan } from './model'
import { Dial, useMoney } from './shared'

const MAX_PRICE = 1e9

/** A home, a deposit, a rate and a term: what it costs each month and the pay it takes. */
export function Loan({ plan, set, rateHint }: { plan: Plan; set: (p: Partial<Plan>) => void; rateHint?: string }) {
  const { t } = useTranslation('homes')
  const money = useMoney()
  const c = costOf(plan)
  return (
    <Section id="loan" title={t('loan.title')} lead={t('loan.lead')}>
      <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
        <div className="surface flex h-full flex-col justify-between gap-5 p-4 sm:p-5">
          <div className="flex flex-col gap-2">
            <Label htmlFor="home-price" className="text-[13px] font-normal text-ink2">{t('loan.price')}</Label>
            <Input
              id="home-price"
              inputMode="numeric"
              autoComplete="off"
              className="t-num text-[16px] md:text-[16px]"
              value={fmtInt(plan.price)}
              onChange={(e) => set({ price: Math.min(MAX_PRICE, Number(e.target.value.replace(/\D/g, ''))) })}
            />
          </div>
          <Dial label={t('loan.deposit')} value={plan.deposit} shown={`${fmtPct(plan.deposit, 0)} · ${money((plan.price * plan.deposit) / 100)}`} min={0} max={80} step={5} onChange={(deposit) => set({ deposit })} />
          <Dial label={t('loan.rate')} value={plan.rate} shown={fmtPct(plan.rate, 1)} min={4} max={30} step={0.1} onChange={(rate) => set({ rate })} hint={rateHint} />
          <Dial label={t('loan.years')} value={plan.years} shown={t('loan.yearCount', { count: plan.years })} min={3} max={30} step={1} onChange={(years) => set({ years })} />
          <Dial label={t('loan.share')} value={plan.share} shown={fmtPct(plan.share, 0)} min={10} max={60} step={5} onChange={(share) => set({ share })} />
          <div className="flex flex-wrap items-center justify-between gap-3">
            <span className="text-[13px] text-ink2">{t('loan.earners')}</span>
            <Seg
              value={String(plan.earners)}
              onChange={(v) => set({ earners: Number(v) })}
              label={t('loan.earners')}
              options={['1', '2', '3'].map((v) => ({ value: v, label: v }))}
            />
          </div>
        </div>
        <div className="grid h-full grid-cols-1 gap-3 sm:grid-cols-2">
          <Stat label={t('loan.monthly')} value={money(c.monthly)} sub={t('loan.monthlySub', { count: plan.years * 12, n: fmtInt(plan.years * 12) })} />
          <Stat label={t('loan.pay')} value={money(c.pay)} sub={t('loan.paySub', { share: fmtPct(plan.share, 0) })} />
          <Stat label={t('loan.borrowed')} value={money(c.loan)} sub={t('loan.borrowedSub')} />
          <Stat label={t('loan.interest')} value={money(c.interest)} sub={c.loan > 0 ? t('loan.interestSub', { pct: fmtPct((c.interest / c.loan) * 100, 0) }) : undefined} />
        </div>
      </div>
      <p className="mt-3 text-[12.5px] leading-relaxed text-ink3">{t('loan.note')}</p>
    </Section>
  )
}
