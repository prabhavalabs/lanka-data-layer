import { useQuery } from '@tanstack/react-query'
import { ExternalLink } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { fxQuery } from '@/api/fx'
import { Note } from '@/features/finances/parts'
import { Calculator, PRICES, type Form } from '@/features/vehicle-tax/Calculator'
import { Changed } from '@/features/vehicle-tax/Changed'
import { CHECKED, EFFECTIVE, inLimits, kindOf, SOURCES, taxOn, type Model, type Priced } from '@/features/vehicle-tax/model'
import { Steps } from '@/features/vehicle-tax/Steps'
import { fmtDate } from '@/lib/format'

const START: Form = { vehicle: 'car', fuel: 'hybrid', cc: 1500, kw: 100, price: PRICES.car, currency: 'JPY', rate: null }
const ABOUT = ['value', 'notIncluded', 'covered', 'permits', 'advice'] as const

/** /vehicle-tax: the tax on importing a vehicle, line by line, and what the rules of January 2027 changed. */
export default function VehicleTax() {
  const { t } = useTranslation('vehicletax')
  const fx = useQuery(fxQuery)
  const [form, setForm] = useState<Form>(START)
  const official = fx.data?.rates.get(form.currency)
  const typed = form.rate === null ? undefined : Number(form.rate)
  const rate = form.currency === 'LKR' ? 1 : (typed ?? official) || null
  const model: Model = { vehicle: form.vehicle, fuel: form.fuel, age: form.age, size: kindOf(form.vehicle, form.fuel).measure === 'kw' ? form.kw : form.cc }
  const car: Priced | null = rate && form.price > 0 && inLimits(model) ? { ...model, value: form.price * rate } : null
  const tax = car && taxOn(car)
  return (
    <div className="mx-auto max-w-[1240px] px-5 pt-28 pb-16 sm:px-8 sm:pt-32">
      <header className="max-w-[72ch]">
        <p className="t-label">{t('page.eyebrow')}</p>
        <h1 className="t-h1 mt-2">{t('page.title')}</h1>
        <p className="t-lead mt-3">{t('page.lead', { date: fmtDate(EFFECTIVE) })}</p>
      </header>
      <Calculator
        form={form}
        set={(p) => setForm((was) => ({ ...was, ...p }))}
        car={car}
        tax={tax}
        rate={rate}
        rateHint={official && fx.data ? t('calc.rateHint', { month: fmtDate(`${fx.data.month}-01`, 'monthYear') }) : fx.isError ? t('calc.rateMissing') : undefined}
        credit={fx.data?.credit ?? null}
      />
      <Changed car={car} tax={tax} />
      <Steps model={model} />
      <section aria-labelledby="about-h" className="mt-14 sm:mt-16">
        <h2 id="about-h" className="t-h2 !text-[clamp(1.35rem,1.1rem+1vw,1.85rem)]">{t('about.title')}</h2>
        <div className="mt-4 grid grid-cols-1 gap-3 lg:grid-cols-2">
          <ul className="surface flex h-full list-disc flex-col justify-between gap-3 py-4 pr-4 pl-9 text-[14px] leading-relaxed text-ink2 sm:py-5 sm:pr-5">
            {ABOUT.map((k) => <li key={k}>{t(`about.${k}`)}</li>)}
          </ul>
          <ul className="surface flex h-full flex-col justify-between divide-y divide-line px-4 py-1.5 text-[14px] sm:px-5">
            {SOURCES.map((s) => (
              <li key={s.id} className="flex flex-1 flex-col justify-center py-2.5">
                <a href={s.url} target="_blank" rel="noreferrer noopener" className="link-draw w-fit text-ink">
                  {s.ref ? t('source.gazette', { ref: s.ref, date: fmtDate(s.date, 'medium') }) : t('source.customs')}
                  <ExternalLink className="ml-1 inline size-3 -translate-y-px" aria-hidden />
                  <span className="sr-only"> {t('source.newTab')}</span>
                </a>
                <span className="text-[12.5px] leading-snug text-ink3">{t(`source.${s.id}`)}</span>
              </li>
            ))}
          </ul>
        </div>
        <Note>{t('about.checked', { date: fmtDate(CHECKED) })}</Note>
      </section>
    </div>
  )
}
