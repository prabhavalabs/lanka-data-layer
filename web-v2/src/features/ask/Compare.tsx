import { useQueries } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { lineOf, sourceOf, sourceQuery } from '@/api/ask'
import { creditOf } from '@/api/finance'
import { Legend } from '@/components/charts/chartKit'
import { MultiLine, type LineSeries } from '@/components/charts/MultiLine'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectGroup, SelectItem, SelectLabel, SelectTrigger, SelectValue } from '@/components/ui/select'
import { ChartData, ErrorBox, Note, Section } from '@/features/finances/parts'
import { fmtDate, fmtNum, fmtSigned } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { categorical } from '@/lib/palettes'
import { MIN_MONTHS, onYear, relate, type Line } from './model'
import { Scatter, Verdict, Waiting } from './parts'
import { isRate, keyOf, MEASURES, SOURCES, type Measure, type Source } from './questions'

const month = (p: string) => fmtDate(`${p}-01`, 'monthYear')
const ALL = Object.keys(SOURCES) as Source[]

/** Every series of the page as its yearly change, by measure; `ready` lists the sources that arrived. */
function useChanges() {
  const q = useQueries({ queries: ALL.map(sourceQuery) })
  const data = new Map(ALL.map((s, i) => [s, q[i].data]))
  return {
    change: (m: Measure): Line => onYear(lineOf(m, data.get(sourceOf(m))) ?? new Map(), isRate(m)),
    credit: (m: Measure) => creditOf(data.get(sourceOf(m))?.credit),
    of: (m: Measure) => q[ALL.indexOf(sourceOf(m))],
    settled: q.every((x) => !x.isPending),
  }
}

function Pick({ value, label, onChange }: { value: Measure; label: string; onChange: (m: Measure) => void }) {
  const { t } = useTranslation('ask')
  return (
    <div className="flex min-w-0 flex-col gap-2">
      <Label className="text-[13px] font-normal text-ink2">{label}</Label>
      <Select value={value} onValueChange={(v) => onChange(v as Measure)}>
        <SelectTrigger aria-label={label} className="h-10 text-[15px]"><SelectValue /></SelectTrigger>
        <SelectContent>
          {ALL.map((s) => (
            <SelectGroup key={s}>
              <SelectLabel>{t(`group.${s}`)}</SelectLabel>
              {MEASURES.filter((m) => sourceOf(m) === s).map((m) => <SelectItem key={m} value={m}>{t(`measure.${keyOf(m)}`)}</SelectItem>)}
            </SelectGroup>
          ))}
        </SelectContent>
      </Select>
    </div>
  )
}

/** Do two things move together, and if not, what does move with them? */
export function Compare({ a, b, set }: { a: Measure; b: Measure; set: (a: Measure, b: Measure) => void }) {
  const { t } = useTranslation('ask')
  const [theme] = useTheme()
  const col = categorical(theme)
  const all = useChanges()
  const name = (m: Measure) => t(`measure.${keyOf(m)}`)
  const [qa, qb] = [all.of(a), all.of(b)]
  const [la, lb] = [all.change(a), all.change(b)]
  const found = a === b ? null : relate(la, lb)
  const error = qa.error ?? qb.error
  const common = [...la.keys()].filter((p) => lb.has(p)).sort()
  const span = (l: Line) => { const v = common.map((p) => l.get(p)!); return [Math.min(...v), Math.max(...v)] as const }
  const plain = (v: number) => fmtNum(v, 2, 2).replace('-', '−')
  const signed = (v: number) => `${fmtSigned(v, 0)}%`
  const unit = (m: Measure, v: number) => (isRate(m) ? t('points', { n: fmtSigned(v, 1) }) : signed(v))
  // with this many comparisons at 95 in 100 one or two would be luck: 99 in 100
  const friends = (m: Measure) =>
    // a price group against the whole basket it is part of says nothing
    MEASURES.filter((x) => x !== m && !(sourceOf(m) === 'cpi' && sourceOf(x) === 'cpi'))
      .flatMap((x) => { const r = relate(all.change(m), all.change(x), 2.58); return r && r.strength !== 'none' && r.points.length >= 24 ? [{ x, r: r.r }] : [] })
      .sort((p, q) => Math.abs(q.r) - Math.abs(p.r))
      .slice(0, 5)
  const series: LineSeries[] = [a, b].map((m, k) => ({ id: m, label: name(m), color: col[k], points: common.map((period) => ({ t: new Date(`${period}-01T00:00:00`), period, y: (k ? lb : la).get(period)! })) }))
  return (
    <>
      <div className="mt-8 grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Pick value={a} label={t('compare.first')} onChange={(m) => set(m, b)} />
        <Pick value={b} label={t('compare.second')} onChange={(m) => set(a, m)} />
      </div>
      {error ? (
        <div className="mt-8"><ErrorBox error={error} retry={() => { void qa.refetch(); void qb.refetch() }} /></div>
      ) : qa.isPending || qb.isPending ? (
        <Waiting />
      ) : !found ? (
        <Verdict label={t('answer')}>{a === b ? t('compare.same') : t('compare.few', { n: common.length, least: MIN_MONTHS })}</Verdict>
      ) : (
        <>
          <Verdict label={t('answer')} more={t('compare.more', { r: plain(found.r), lo: plain(found.lo), hi: plain(found.hi), from: month(common[0]), to: month(common.at(-1)!), n: common.length, worth: fmtNum(found.worth) })}>
            {found.strength === 'none' ? t('compare.none', { a: name(a), b: name(b) }) : t(`compare.${found.strength}.${found.r > 0 ? 'same' : 'opposite'}`, { a: name(a), b: name(b) })}
          </Verdict>
          <Section id="picture" title={t('compare.picture')} lead={t('compare.pictureLead')} credits={[all.credit(a), ...(sourceOf(a) === sourceOf(b) ? [] : [all.credit(b)])]}>
            <div className="grid grid-cols-1 gap-3 lg:grid-cols-[minmax(0,1.5fr)_minmax(0,1fr)]">
              <div className="surface h-full p-4 sm:p-5">
                <MultiLine series={series} unit={t('compare.unit')} yFmt={(v) => fmtNum(v)} xLabel={month} height={300} ariaLabel={t('compare.picture')} />
                <Legend className="mt-3" items={series.map((s) => ({ label: s.label, color: s.color, kind: 'line' }))} />
              </div>
              <div className="surface h-full p-4 sm:p-5">
                <Scatter points={found.points} xName={name(a)} yName={name(b)} fmt={(v) => fmtNum(v)} label={t('compare.scatter', { a: name(a), b: name(b) })} />
                <p className="mt-3 text-[12.5px] leading-relaxed text-ink2">{t('compare.scatterNote')}</p>
              </div>
            </div>
            <ChartData caption={t('compare.picture')} columns={[t('compare.month'), name(a), name(b)]} rows={[...common].reverse().map((p) => [month(p), unit(a, la.get(p)!), unit(b, lb.get(p)!)])} />
          </Section>
          <Section id="why" title={found.strength === 'none' ? t('compare.whyNot') : t('compare.why')} lead={t('compare.spanLead')}>
            <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
              {[a, b].map((m, k) => {
                const [lo, hi] = span(k ? lb : la)
                const list = friends(m)
                return (
                  <div key={m} className="surface flex h-full flex-col gap-3 p-4 sm:p-5">
                    <p className="text-[14px] leading-relaxed text-ink">{t('compare.span', { name: name(m), lo: unit(m, lo), hi: unit(m, hi) })}</p>
                    <p className="text-[12.5px] font-medium text-ink2">{t('compare.friends')}</p>
                    {list.length ? (
                      <ul className="flex flex-col gap-2.5">
                        {list.map(({ x, r }) => (
                          <li key={x} className="grid grid-cols-[minmax(0,1fr)_92px_44px] items-center gap-3 text-[13.5px]">
                            <span className="min-w-0 text-ink">{name(x)}</span>
                            <span className="h-2 rounded-[2px] bg-bg4" aria-hidden><span className="block h-full rounded-[2px]" style={{ width: `${Math.abs(r) * 100}%`, background: r > 0 ? col[0] : col[1] }} /></span>
                            <span className="t-num text-right text-ink2">{fmtSigned(r, 2)}</span>
                          </li>
                        ))}
                      </ul>
                    ) : (
                      <p className="text-[13.5px] text-ink2">{all.settled ? t('compare.noFriends') : t('compare.looking')}</p>
                    )}
                  </div>
                )
              })}
            </div>
            <Note>{t('compare.note')}</Note>
          </Section>
        </>
      )}
    </>
  )
}
