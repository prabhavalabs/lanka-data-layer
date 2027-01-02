import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { imfQuery, lineOf, newestEdition, sourceQuery } from '@/api/ask'
import { creditOf } from '@/api/finance'
import { payQuery } from '@/api/homes'
import { Legend } from '@/components/charts/chartKit'
import { MultiLine, type LineSeries } from '@/components/charts/MultiLine'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { ErrorBox, Note, Section, Seg } from '@/features/finances/parts'
import { Dial } from '@/features/homes/shared'
import { fmtDate, fmtInt, fmtNum, fmtPct } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { evenRent, instalment, yearlyPace, yearsToWin, type Home } from './model'
import { Sides, Verdict, Waiting, type Reason } from './parts'

const MOST = 30
const KINDS = ['houses', 'condominiums', 'lands'] as const
const month = (p: string) => fmtDate(`${p}-01`, 'monthYear')
const newestOf = (l: Map<string, number> | undefined) => (l ? [...l].sort(([a], [b]) => (a < b ? -1 : 1)).at(-1) : undefined)

/** Buying a home in Colombo against renting the same one: the rent at which both cost the same. */
export function BuyOrRent() {
  const { t } = useTranslation('ask')
  const [theme] = useTheme()
  const col = categorical(theme)
  const homes = useQuery(sourceQuery('home'))
  const rates = useQuery(sourceQuery('rate'))
  const cpi = useQuery(sourceQuery('cpi'))
  const imf = useQuery(imfQuery)
  const pay = useQuery(payQuery)
  const [kind, setKind] = useState<'houses' | 'condominiums'>('houses')
  const [years, setYears] = useState(10)
  const [own, setOwn] = useState<Partial<Home>>({})
  const error = homes.error ?? rates.error ?? cpi.error ?? imf.error
  if (error) return <div className="mt-8"><ErrorBox error={error} retry={() => { void homes.refetch(); void rates.refetch(); void cpi.refetch(); void imf.refetch() }} /></div>
  const growth = homes.data && yearlyPace(lineOf(`home.${kind}`, homes.data) ?? new Map())
  const loan = newestOf(lineOf('rate.awnlr', rates.data))
  const save = newestOf(lineOf('rate.awnfdr', rates.data))
  const ahead = newestOf(newestEdition(imf.data)?.[1])
  const prices = lineOf('cpi.total', cpi.data)
  if (!growth || !loan || !save || !ahead || !prices) return <Waiting />
  const round = (v: number) => Math.round(v * 10) / 10
  const data = { loanRate: round(loan[1]), savings: round(save[1]), growth: round(growth.pace), rentGrowth: round(ahead[1]) }
  const h: Home = { price: 30_000_000, rent: 100_000, deposit: 25, term: 20, fees: 5, upkeep: 1, ...data, ...own }
  const set = (p: Partial<Home>) => setOwn((was) => ({ ...was, ...p }))
  const even = evenRent(h, years)
  const wins = h.rent >= even
  const first = yearsToWin(h, MOST)
  const rs = (v: number) => t('rupees', { n: fmtInt(Math.round(v / 100) * 100) })
  const at = (y: number) => ({ t: new Date(2000 + y, 0, 1), period: String(y) })
  const span = Array.from({ length: MOST - 1 }, (_, k) => k + 2)
  const series: LineSeries[] = [
    { id: 'even', label: t('home.evenLine'), color: col[0], points: span.map((y) => ({ ...at(y), y: Math.max(0, evenRent(h, y)) / 1000 })) },
    { id: 'rent', label: t('home.rentLine'), color: col[1], dashed: true, points: span.map((y) => ({ ...at(y), y: h.rent / 1000 })) },
  ]
  const general = (prices.get(growth.to) ?? NaN) / (prices.get(growth.from) ?? NaN)
  const generalPace = (general ** (1 / ((Number(growth.to.slice(0, 4)) - Number(growth.from.slice(0, 4))) + (Number(growth.to.slice(5)) - Number(growth.from.slice(5))) / 12)) - 1) * 100
  const monthly = instalment(h.price * (1 - h.deposit / 100), h.loanRate, h.term)
  const median = newestOf(pay.data?.lines.get('LK11'))
  const wasLoan = lineOf('rate.awnlr', rates.data)?.get(`${Number(loan[0].slice(0, 4)) - 1}${loan[0].slice(4)}`)
  const buy: Reason[] = [
    ...(growth.pace > generalPace ? [{ id: 'growth', figure: fmtPct(growth.pace), text: t('home.buy.growth', { from: month(growth.from), to: month(growth.to), general: fmtPct(generalPace) }) }] : []),
    { id: 'owned', figure: fmtPct(h.deposit, 0), text: t('home.buy.owned', { years: h.term }) },
    ...(h.rentGrowth > 0 ? [{ id: 'rents', figure: rs(h.rent * (1 + h.rentGrowth / 100) ** 10), text: t('home.buy.rents', { pace: fmtPct(h.rentGrowth) }) }] : []),
  ]
  const rent: Reason[] = [
    ...(h.loanRate > h.growth ? [{ id: 'loan', figure: fmtPct(h.loanRate), text: t('home.rent.loan', { growth: fmtPct(h.growth) }) }] : []),
    ...(median ? [{ id: 'pay', figure: t('home.salaries', { n: fmtNum(monthly / median[1], 1, 1) }), text: t('home.rent.pay', { monthly: rs(monthly), pay: rs(median[1]), year: median[0] }) }] : []),
    { id: 'save', figure: fmtPct(h.savings), text: t('home.rent.save') },
    ...(wasLoan !== undefined && loan[1] > wasLoan ? [{ id: 'rising', figure: t('points', { n: `+${fmtNum(loan[1] - wasLoan, 1, 1)}` }), text: t('home.rent.rising', { month: month(loan[0]) }) }] : []),
  ]
  const money = (key: 'price' | 'rent', label: string) => (
    <div className="flex flex-col gap-2">
      <Label htmlFor={`ask-${key}`} className="text-[13px] font-normal text-ink2">{label}</Label>
      <Input id={`ask-${key}`} inputMode="numeric" autoComplete="off" className="t-num text-[16px] md:text-[16px]" value={h[key] ? fmtInt(h[key]) : ''} onChange={(e) => set({ [key]: Math.min(2e9, Number(e.target.value.replace(/\D/g, ''))) })} />
    </div>
  )
  const fromData = (text: string) => `${t('fromData')}: ${text}`
  return (
    <>
      <Verdict label={t('answer')} more={first === null ? t('home.never', { most: MOST }) : t('home.after', { count: first, n: first })}>
        {wins ? t('home.verdictBuy', { even: rs(even), years }) : t('home.verdictRent', { even: rs(Math.max(0, even)), years })}
      </Verdict>
      <Section id="try" title={t('home.tryTitle')} lead={t('home.tryLead', { pct: fmtPct(Math.max(0, (even * 1200) / h.price)) })}>
        <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
          <div className="surface flex h-full flex-col justify-between gap-5 p-4 sm:p-5">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <span className="text-[13px] text-ink2">{t('home.kind')}</span>
              <Seg value={kind} onChange={(v) => { setKind(v); setOwn(({ growth: _, ...rest }) => rest) }} label={t('home.kind')} options={KINDS.slice(0, 2).map((k) => ({ value: k as 'houses' | 'condominiums', label: t(`measure.home_${k}`) }))} />
            </div>
            <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">{money('price', t('home.price'))}{money('rent', t('home.sameRent'))}</div>
            <Dial label={t('home.stay')} value={years} shown={t('home.yearCount', { count: years })} min={1} max={MOST} step={1} onChange={setYears} />
            <Dial label={t('home.deposit')} value={h.deposit} shown={fmtPct(h.deposit, 0)} min={0} max={100} step={5} onChange={(deposit) => set({ deposit })} hint={t('yourNumber')} />
            <Dial label={t('home.fees')} value={h.fees} shown={fmtPct(h.fees)} min={0} max={15} step={0.5} onChange={(fees) => set({ fees })} hint={t('yourNumber')} />
            <Dial label={t('home.upkeep')} value={h.upkeep} shown={fmtPct(h.upkeep)} min={0} max={5} step={0.1} onChange={(upkeep) => set({ upkeep })} hint={t('yourNumber')} />
          </div>
          <div className="surface flex h-full flex-col justify-between gap-5 p-4 sm:p-5">
            <Dial label={t('home.loanRate')} value={h.loanRate} shown={fmtPct(h.loanRate)} min={4} max={30} step={0.1} onChange={(loanRate) => set({ loanRate })} hint={fromData(t('home.loanHint', { month: month(loan[0]) }))} />
            <Dial label={t('home.growth')} value={h.growth} shown={fmtPct(h.growth)} min={-10} max={25} step={0.1} onChange={(g) => set({ growth: g })} hint={fromData(t('home.growthHint', { from: month(growth.from), to: month(growth.to) }))} />
            <Dial label={t('home.rentGrowth')} value={h.rentGrowth} shown={fmtPct(h.rentGrowth)} min={0} max={25} step={0.1} onChange={(rentGrowth) => set({ rentGrowth })} hint={fromData(t('home.rentHint', { year: ahead[0] }))} />
            <Dial label={t('home.savings')} value={h.savings} shown={fmtPct(h.savings)} min={0} max={25} step={0.1} onChange={(savings) => set({ savings })} hint={fromData(t('home.savingsHint', { month: month(save[0]) }))} />
            <Dial label={t('home.term')} value={h.term} shown={t('home.yearCount', { count: h.term })} min={5} max={30} step={1} onChange={(term) => set({ term })} hint={t('yourNumber')} />
          </div>
        </div>
        <div className="surface mt-3 p-4 sm:p-5">
          <MultiLine series={series} unit={t('home.unit')} yFmt={(v) => fmtNum(v)} xLabel={(p) => t('home.yearCount', { count: Number(p) })} xTick={(d) => String(d.getFullYear() - 2000)} height={280} zero ariaLabel={t('home.chart')} />
          <Legend className="mt-3" items={series.map((s) => ({ label: s.label, color: s.color, kind: s.dashed ? 'dashed' : 'line' }))} />
          <p className="mt-3 border-t border-line pt-3 text-[12.5px] leading-relaxed text-ink2">{t('home.chartNote')}</p>
        </div>
      </Section>
      <Section id="reasons" title={t('home.reasons')} lead={t('reasonsLead')} credits={[creditOf(homes.data?.credit), creditOf(rates.data?.credit), creditOf(cpi.data?.credit), creditOf(imf.data?.credit), pay.data?.credit ?? null]}>
        <Sides forTitle={t('home.buyTitle')} againstTitle={t('home.rentTitle')} good={buy} bad={rent} />
        <Note>{t('home.note')}</Note>
      </Section>
    </>
  )
}
