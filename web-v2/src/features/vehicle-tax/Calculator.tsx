import { useId, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import type { Credit } from '@/api/finance'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Section, Seg } from '@/features/finances/parts'
import { fmtInt, fmtNum, fmtPct } from '@/lib/format'
import { cn } from '@/lib/utils'
import { agesOf, fuelsOf, inLimits, kindOf, limitsOf, LINES, NOW, stepDown, VEHICLES, type Age, type Fuel, type Line, type Model, type Priced, type Tax, type Vehicle } from './model'

export const CURRENCIES = ['JPY', 'USD', 'GBP', 'EUR', 'INR', 'LKR'] as const
export type Currency = (typeof CURRENCIES)[number]
/** What the reader has filled in. `rate` is null until they type one of their own. */
export type Form = { vehicle: Vehicle; fuel: Fuel; age?: Age; cc: number; kw: number; price: number; currency: Currency; rate: string | null }

type Shown = Exclude<Line, 'surcharge'>
const SHOWN = LINES.filter((k): k is Shown => k !== 'surcharge')
/** Common sizes of each kind of vehicle; the first is where the reader starts when they pick it. */
const QUICK: Partial<Record<Vehicle, { cc?: string[]; kw?: string[] }>> = {
  car: { cc: ['660', '1000', '1300', '1500', '1800', '2000', '2500'], kw: ['50', '100', '150', '200', '300'] },
  motorcycle: { cc: ['100', '110', '125', '150', '250', '400'], kw: ['1', '3', '5', '10'] },
  threewheeler: { cc: ['200', '225', '400', '450'], kw: ['4', '8', '10'] },
  passengerVan: { cc: ['2000', '2700'] },
  cargoVan: { cc: ['660', '2000', '2700'] },
}
/** A round price in yen to start from, for each kind of vehicle. */
export const PRICES: Record<Vehicle, number> = { car: 2_000_000, motorcycle: 250_000, threewheeler: 300_000, passengerVan: 3_500_000, cargoVan: 2_500_000, pickup: 4_000_000, lorry: 1_500_000 }
/** What changes with the kind of vehicle or engine: a size, an age and, while the reader has not typed their own, a price that fit it. */
export function pick(was: Form, vehicle: Vehicle, wanted: Fuel): Partial<Form> {
  const fuel = fuelsOf(vehicle).includes(wanted) ? wanted : fuelsOf(vehicle)[0]
  const { measure } = kindOf(vehicle, fuel)
  const ages = agesOf(vehicle, fuel)
  const sizes = measure === 'each' ? undefined : QUICK[vehicle]?.[measure]
  return {
    vehicle,
    fuel,
    ...(was.currency === 'JPY' && was.price === PRICES[was.vehicle] ? { price: PRICES[vehicle] } : {}),
    age: was.age && ages.includes(was.age) ? was.age : (ages.find((a) => a === '1-3') ?? ages[0]),
    ...(measure !== 'each' && sizes && (vehicle !== was.vehicle || !inLimits({ vehicle, fuel, size: was[measure] })) ? { [measure]: Number(sizes[0]) } : {}),
  }
}
const digits = (v: string, max: number) => Math.min(max, Number(v.replace(/\D/g, '')))

function Field({ label, hint, children }: { label: string; hint?: ReactNode; children: (id: string) => ReactNode }) {
  const id = useId()
  return (
    <div className="flex min-w-0 flex-col gap-2">
      <Label htmlFor={id} className="text-[13px] font-normal text-ink2">{label}</Label>
      {children(id)}
      {hint && <p className="text-[12px] leading-snug text-ink3">{hint}</p>}
    </div>
  )
}

/** The vehicle, its price and the taxes on it, line by line. */
export function Calculator({ form, set, car, tax, rate, rateHint, credit }: { form: Form; set: (p: Partial<Form>) => void; car: Priced | null; tax: Tax | null; rate: number | null; rateHint?: string; credit: Credit | null }) {
  const { t } = useTranslation('vehicletax')
  const kind = kindOf(form.vehicle, form.fuel)
  const ages = agesOf(form.vehicle, form.fuel)
  const field = kind.measure === 'kw' ? 'kw' : 'cc'
  const motor = field === 'kw'
  const size = form[field]
  const model: Model = { ...form, size }
  const quick = QUICK[form.vehicle]?.[field]
  const [min, max] = limitsOf(form.vehicle, form.fuel)
  const foreign = form.currency !== 'LKR'
  const rs = (v: number) => t('rupees', { n: fmtInt(v) })
  const ageLabel = (a: Age) => (a.endsWith('+') ? t('age.over', { n: parseInt(a) }) : a.includes('-') ? t('age.range', { from: a[0], to: a[2] }) : t('age.upTo', { count: Number(a) }))
  const down = car && stepDown(car)
  const how: Record<Shown, string> = {
    duty: t('line.dutyHow', { pct: fmtPct(kind.duty, 0) }),
    exciseFixed: kind.measure === 'each' ? t('line.exciseEachHow') : motor ? t('line.exciseMotorHow') : t('line.exciseEngineHow'),
    exciseValue: t('line.exciseValueHow', { pct: fmtPct(NOW.exciseOnValue, 0) }),
    luxury: kind.luxury ? t('line.luxuryHow', { pct: fmtPct(kind.luxury.rate, 0), free: rs(kind.luxury.free) }) : '',
    vat: t('line.vatHow', { pct: fmtPct(NOW.vat, 0) }),
    sscl: t('line.ssclHow', { pct: fmtPct(NOW.sscl, 1) }),
    levy: t('line.levyHow'),
  }
  // a tax that this kind of vehicle never pays is not a line of zero
  const never: Partial<Record<Shown, boolean>> = { duty: !kind.duty, exciseValue: !kind.onValue, luxury: !kind.luxury, levy: !kind.levy }
  const shown = SHOWN.filter((k) => !never[k])
  return (
    <Section id="calculator" title={t('calc.title')} lead={t('calc.lead')} credits={foreign ? [credit] : undefined}>
      <div className="grid grid-cols-1 gap-3 lg:grid-cols-[minmax(0,0.8fr)_minmax(0,1fr)] lg:grid-rows-[auto_1fr]">
        <div className="surface flex flex-col gap-5 p-4 sm:p-5">
          <Field label={t('calc.vehicle')} hint={t(`vehicleHint.${form.vehicle}`)}>
            {(id) => (
              <Select value={form.vehicle} onValueChange={(v) => set(pick(form, v as Vehicle, form.fuel))}>
                <SelectTrigger id={id} className="h-10 text-[15px]"><SelectValue /></SelectTrigger>
                <SelectContent>
                  {VEHICLES.map((v) => <SelectItem key={v} value={v}>{t(`vehicle.${v}`)}</SelectItem>)}
                </SelectContent>
              </Select>
            )}
          </Field>
          <Field label={t('calc.fuel')} hint={form.vehicle === 'car' ? t(`fuelHint.${form.fuel}`) : undefined}>
            {(id) => (
              <Select value={form.fuel} onValueChange={(v) => set(pick(form, form.vehicle, v as Fuel))}>
                <SelectTrigger id={id} className="h-10 text-[15px]"><SelectValue /></SelectTrigger>
                <SelectContent>
                  {fuelsOf(form.vehicle).map((f) => <SelectItem key={f} value={f}>{t(`fuel.${f}`)}</SelectItem>)}
                </SelectContent>
              </Select>
            )}
          </Field>
          {kind.measure !== 'each' && <div className="flex flex-col gap-2">
            <Field label={motor ? t('calc.kw') : t('calc.cc')}>
              {(id) => (
                <Input
                  id={id}
                  inputMode="numeric"
                  autoComplete="off"
                  aria-invalid={!inLimits(model)}
                  className="t-num text-[16px] md:text-[16px]"
                  value={size ? fmtInt(size) : ''}
                  onChange={(e) => set({ [field]: digits(e.target.value, 99_999) })}
                />
              )}
            </Field>
            {quick && <Seg value={String(size)} onChange={(v) => set({ [field]: Number(v) })} label={t('calc.common')} options={quick.map((v) => ({ value: v, label: fmtInt(Number(v)) }))} />}
          </div>}
          {ages.length > 0 && (
            <div className="flex flex-col gap-2">
              <span className="text-[13px] text-ink2">{t('calc.age')}</span>
              <Seg value={form.age ?? ages[0]} onChange={(age) => set({ age })} label={t('calc.age')} options={ages.map((a) => ({ value: a, label: ageLabel(a) }))} />
            </div>
          )}
          <div className="grid grid-cols-[minmax(0,1fr)_116px] items-end gap-3">
            <Field label={t('calc.price')}>
              {(id) => (
                <Input
                  id={id}
                  inputMode="numeric"
                  autoComplete="off"
                  className="t-num text-[16px] md:text-[16px]"
                  value={form.price ? fmtInt(form.price) : ''}
                  onChange={(e) => set({ price: digits(e.target.value, 9_999_999_999) })}
                />
              )}
            </Field>
            <Select value={form.currency} onValueChange={(v) => set({ currency: v as Currency, rate: null })}>
              <SelectTrigger aria-label={t('calc.currency')}><SelectValue /></SelectTrigger>
              <SelectContent>
                {CURRENCIES.map((c) => <SelectItem key={c} value={c}>{c}</SelectItem>)}
              </SelectContent>
            </Select>
          </div>
          {foreign && (
            <Field label={t('calc.rate', { currency: form.currency })} hint={rateHint}>
              {(id) => (
                <Input
                  id={id}
                  inputMode="decimal"
                  autoComplete="off"
                  aria-invalid={!rate}
                  className="t-num text-[16px] md:text-[16px]"
                  value={form.rate ?? (rate ? fmtNum(rate, 4) : '')}
                  onChange={(e) => set({ rate: e.target.value.replace(/[^\d.]/g, '').slice(0, 10) })}
                />
              )}
            </Field>
          )}
          <p className="text-[12px] leading-snug text-ink3">{t('calc.priceHint')}</p>
        </div>
        <div className={cn('surface flex h-full flex-col justify-between gap-4 p-4 sm:p-5 lg:col-start-2 lg:row-start-1', tax && 'lg:row-span-2')}>
          {car && tax ? (
            <>
              <div>
                <p className="text-[12.5px] font-medium text-ink2">{t('result.tax')}</p>
                <p aria-live="polite" className="t-num mt-1 text-[clamp(1.8rem,1.4rem+1.6vw,2.5rem)] leading-tight font-semibold tracking-tight text-ink">{rs(tax.total)}</p>
                <p className="mt-1 text-[13.5px] leading-snug text-ink2">{t('result.of', { value: rs(car.value), pct: fmtPct((tax.total / car.value) * 100, 0) })}</p>
              </div>
              <ul className="flex flex-1 flex-col divide-y divide-line border-t border-line">
                {shown.map((k) => (
                  <li key={k} className="flex flex-1 flex-col justify-center py-2.5 last:pb-0">
                    <div className="flex items-baseline justify-between gap-3">
                      <span className="text-[13.5px] font-medium text-ink">{t(`line.${k}`)}</span>
                      <span className="t-num text-[13.5px] font-medium whitespace-nowrap text-ink">{rs(tax.lines[k])}</span>
                    </div>
                    <p className="text-[12px] leading-snug text-ink3">{how[k]}</p>
                    <span className="mt-1.5 block h-1.5 rounded-[2px] bg-bg4" aria-hidden>
                      <span className="block h-full rounded-[2px] bg-brand" style={{ width: `${(tax.lines[k] / tax.total) * 100}%` }} />
                    </span>
                  </li>
                ))}
              </ul>
            </>
          ) : (
            <p className="m-auto max-w-[40ch] text-center text-[14px] leading-relaxed text-ink2">
              {!inLimits(model)
                ? motor ? t('result.badKw', { min: fmtInt(min), max: fmtInt(max) }) : t('result.badCc', { min: fmtInt(min), max: fmtInt(max) })
                : !form.price ? t('result.noPrice') : t('result.noRate')}
            </p>
          )}
        </div>
        {car && tax && (
          <div className="surface flex h-full flex-col justify-center gap-1.5 p-4 sm:p-5">
            <p className="text-[12.5px] font-medium text-ink2">{t('result.landed')}</p>
            <p className="t-num text-[1.65rem] leading-tight font-semibold tracking-tight text-ink">{rs(car.value + tax.total)}</p>
            {down && down.saved > 0 && (
              <p className="text-[13px] leading-relaxed text-ink2">
                {motor ? t('result.stepKw', { size: fmtInt(down.size), saved: rs(down.saved) }) : t('result.stepCc', { size: fmtInt(down.size), saved: rs(down.saved) })}
              </p>
            )}
          </div>
        )}
      </div>
    </Section>
  )
}
