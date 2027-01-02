import { useQueries, useQuery } from '@tanstack/react-query'
import { Minus, Plus } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { lineOf, sourceOf, sourceQuery } from '@/api/ask'
import { currentQuery, growthQuery, type ByDim } from '@/api/economy'
import { creditOf } from '@/api/finance'
import { ErrorBox, Note, Section, Seg } from '@/features/finances/parts'
import { useQuarterName } from '@/features/economy/labels'
import { fmtPct, fmtSigned } from '@/lib/format'
import { AIMS, FIELDS, lastYear, rankFields, type Aim, type Field, type Ranked } from './model'
import { Verdict, Waiting } from './parts'
import { keyOf, type Measure } from './questions'

/** Trade or tourism figures that show whether someone buys what the field makes. */
const DEMAND: Partial<Record<Field, Measure>> = { accommodation_food: 'visit.total', textiles_apparel: 'export.x_garments', spices: 'export.x_spices' }
const TOP = 5

/** The fields of the economy that grew most and most steadily, with what speaks for and against each. */
export function Business() {
  const { t } = useTranslation('ask')
  const { t: te } = useTranslation('economy')
  const quarter = useQuarterName()
  const growth = useQuery(growthQuery)
  const value = useQuery(currentQuery)
  const trade = useQueries({ queries: (['visit', 'export'] as const).map((s) => sourceQuery(s)) })
  const [aim, setAim] = useState<Aim>('balanced')
  const error = growth.error ?? value.error
  if (error) return <div className="mt-8"><ErrorBox error={error} retry={() => { void growth.refetch(); void value.refetch() }} /></div>
  if (!growth.data || !value.data) return <Waiting />
  const rows = rankFields(growth.data.lines, value.data.lines, aim)
  const top = rows.slice(0, TOP)
  const gdp = growth.data.lines.get('gdp')
  const last = gdp && [...gdp.keys()].sort().slice(-12)
  if (!top.length || !last) return <Waiting />
  const whole = last.reduce((s, q) => s + gdp.get(q)!, 0) / 12
  const name = (f: Field) => te(`activity.${f}`)
  const bought = (f: Field) => {
    const m = DEMAND[f]
    const data: ByDim | undefined = m && trade[sourceOf(m) === 'visit' ? 0 : 1].data
    const pct = m && lastYear(lineOf(m, data))
    return m && pct !== null && pct !== undefined ? { name: t(`measure.${keyOf(m)}`), pct } : null
  }
  const good = (r: Ranked): ReactNode[] => {
    const d = bought(r.field)
    return [
      t('business.for.years', { pct: fmtPct(r.years3), gdp: fmtPct(whole) }),
      ...(r.up >= 10 ? [t('business.for.steady', { up: r.up, of: r.quarters })] : []),
      ...(r.year >= r.years3 + 1 ? [t('business.for.faster', { pct: fmtPct(r.year) })] : []),
      ...(d && d.pct > 0 ? [t('business.for.demand', { name: d.name, pct: `${fmtSigned(d.pct)}%` })] : []),
    ]
  }
  const bad = (r: Ranked): ReactNode[] => {
    const d = bought(r.field)
    return [
      ...(r.year <= r.years3 - 1 ? [t('business.against.slower', { year: fmtPct(r.year), years: fmtPct(r.years3) })] : []),
      ...(r.worst < 0 ? [t('business.against.worst', { pct: fmtPct(Math.abs(r.worst)) })] : []),
      ...(r.share < 1 ? [t('business.against.small', { share: fmtPct(r.share) })] : []),
      ...(d && d.pct <= 0 ? [t('business.against.demand', { name: d.name, pct: `${fmtSigned(d.pct)}%` })] : []),
      t(`business.risk.${r.field}`),
    ]
  }
  return (
    <>
      <Verdict label={t('answer')} more={t('business.more', { from: quarter(last[0]), to: quarter(last.at(-1)!), n: FIELDS.length })}>
        {t('business.verdict', { first: name(top[0].field), second: name(top[1].field), third: name(top[2].field) })}
      </Verdict>
      <Section
        id="top"
        title={t('business.title')}
        lead={t('business.lead')}
        controls={<Seg value={aim} onChange={setAim} label={t('business.aimLabel')} options={AIMS.map((a) => ({ value: a, label: t(`business.aim.${a}`) }))} />}
        credits={[creditOf(growth.data.credit), ...trade.map((q) => creditOf(q.data?.credit))]}
      >
        <ol className="flex flex-col gap-3">
          {top.map((r, k) => (
            <li key={r.field} className="surface grid grid-cols-1 gap-x-8 gap-y-4 p-4 sm:p-5 lg:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_minmax(0,1fr)]">
              <div>
                <p className="t-num text-[12.5px] text-ink3">{t('business.place', { n: k + 1, score: Math.round(r.score) })}</p>
                <h3 className="mt-0.5 text-[17px] leading-snug font-semibold text-ink">{name(r.field)}</h3>
                <p className="mt-1.5 text-[13.5px] leading-relaxed text-ink2">{t('business.example', { text: t(`business.idea.${r.field}`) })}</p>
              </div>
              {([[good(r), Plus, 'text-ok', t('business.good')], [bad(r), Minus, 'text-bad', t('business.bad')]] as const).map(([list, Icon, tone, title]) => (
                <div key={title}>
                  <p className="text-[12.5px] font-medium text-ink2">{title}</p>
                  <ul className="mt-1.5 flex flex-col gap-1.5">
                    {list.map((x, i) => (
                      <li key={i} className="grid grid-cols-[14px_1fr] gap-2 text-[13.5px] leading-snug text-ink"><Icon className={`mt-[3px] size-3.5 ${tone}`} aria-hidden />{x}</li>
                    ))}
                  </ul>
                </div>
              ))}
            </li>
          ))}
        </ol>
        <p className="mt-4 text-[13.5px] leading-relaxed text-ink2">{t('business.next', { list: rows.slice(TOP, TOP + 5).map((r) => name(r.field)).join(', ') })}</p>
        <p className="mt-1.5 text-[13.5px] leading-relaxed text-ink2">{t('business.bottom', { list: rows.slice(-4).map((r) => `${name(r.field)} (${fmtSigned(r.years3)}%)`).join(', ') })}</p>
        <Note tone="warn">{t('business.note')}</Note>
      </Section>
    </>
  )
}
