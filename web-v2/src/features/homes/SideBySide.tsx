import { useQuery } from '@tanstack/react-query'
import { ArrowDown, ArrowUp, ChevronsUpDown } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { basicsQuery, householdQuery, payQuery, tenureQuery, type Areas } from '@/api/homes'
import { Button } from '@/components/ui/button'
import { ScrollArea } from '@/components/ui/scroll-area'
import { Table, TableBody, TableCaption, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { ChartSkeleton, ErrorBox, Section } from '@/features/finances/parts'
import { intlLocale, useLang } from '@/i18n'
import { fmtDate, fmtInt, fmtPct, fmtSigned } from '@/lib/format'
import { cn } from '@/lib/utils'
import { change, newest } from './model'
import { useDistrictName } from './shared'

const COLS = ['name', 'pay', 'payChange', 'income', 'basics', 'own', 'rent'] as const
type Col = (typeof COLS)[number]
type Row = { code: string; name: string } & Record<Exclude<Col, 'name'>, number | null>

const sum = (...v: (number | undefined)[]) => (v.every((x) => x === undefined) ? null : v.reduce<number>((a, b) => a + (b ?? 0), 0))

/** Every district's figures in one table that sorts by any column. */
export function SideBySide() {
  const { t } = useTranslation('homes')
  const name = useDistrictName()
  const lang = useLang()
  const pay = useQuery(payQuery)
  const income = useQuery(householdQuery)
  const basics = useQuery(basicsQuery)
  const tenure = useQuery(tenureQuery)
  const [sort, setSort] = useState<{ col: Col; down: boolean }>({ col: 'pay', down: true })
  const parts = [pay, income, basics, tenure]
  const error = parts.find((q) => q.error)?.error
  const at = (q: { data?: Areas }, code: string, period?: string) => (period ? q.data?.lines.get(code)?.get(period) : undefined)
  const years = pay.data?.periods ?? []
  const [first, last] = [years[0], years.at(-1)]
  // the country has a newer survey than its districts: the year both have
  const survey = newest(income.data?.lines.get('LK11'))?.period
  const month = newest(basics.data?.lines.get('LK'))?.period
  const census = tenure.data?.periods.at(-1)
  const rowOf = (code: string): Row => ({
    code,
    name: code === 'LK' ? t('table.country') : name(code),
    pay: at(pay, code, last) ?? null,
    payChange: change(at(pay, code, last) ?? NaN, at(pay, code, first)),
    income: at(income, code, survey) ?? null,
    basics: at(basics, code, month) ?? null,
    own: at(tenure, code, census && `${census} owned`) ?? null,
    rent: sum(at(tenure, code, census && `${census} rented_private`), at(tenure, code, census && `${census} rented_government`)),
  })
  const rows = [...(pay.data?.lines.keys() ?? [])]
    .filter((c) => c !== 'LK')
    .map(rowOf)
    .sort((a, b) => (sort.col === 'name' ? a.name.localeCompare(b.name, intlLocale(lang)) : ((a[sort.col] ?? -Infinity) - (b[sort.col] ?? -Infinity))) * (sort.down ? -1 : 1))
  const cell = (r: Row, c: Exclude<Col, 'name'>) => {
    const v = r[c]
    if (v === null || Number.isNaN(v)) return '–'
    return c === 'payChange' ? `${fmtSigned(v, 0)}%` : c === 'own' || c === 'rent' ? fmtPct(v, 1) : fmtInt(v)
  }
  const when: Record<Col, string> = { name: '', pay: last ?? '', payChange: first && last ? `${first}–${last}` : '', income: survey ?? '', basics: month ? fmtDate(`${month}-01`, 'monthYear') : '', own: census ?? '', rent: census ?? '' }
  return (
    <Section id="table" title={t('table.title')} lead={t('table.lead')} credits={pay.data ? parts.map((q) => q.data?.credit ?? null) : undefined}>
      {error ? (
        <ErrorBox error={error} retry={() => parts.forEach((q) => q.error && void q.refetch())} />
      ) : parts.some((q) => !q.data) ? (
        <ChartSkeleton h="h-[720px]" />
      ) : (
        <ScrollArea axis="horizontal" className="surface" viewportProps={{ tabIndex: 0, role: 'region', 'aria-label': t('table.title') }}>
          <Table className="w-full min-w-[820px] text-[13px]">
            <TableCaption className="sr-only">{t('table.title')}</TableCaption>
            <TableHeader>
              <TableRow>
                {COLS.map((c) => {
                  const on = sort.col === c
                  const Icon = on ? (sort.down ? ArrowDown : ArrowUp) : ChevronsUpDown
                  return (
                    <TableHead key={c} scope="col" aria-sort={on ? (sort.down ? 'descending' : 'ascending') : 'none'} className={cn('h-auto px-3 py-2.5 align-bottom', c === 'name' ? 'text-left' : 'text-right')}>
                      <Button variant="inline" className={cn('inline-flex items-end gap-1 text-[12.5px] font-medium whitespace-normal', on ? 'text-ink' : 'text-ink2', c !== 'name' && 'text-right')} onClick={() => setSort({ col: c, down: on ? !sort.down : c !== 'name' })}>
                        <span>
                          {t(`table.col.${c}`)}
                          {when[c] && <span className="t-num block text-[11px] font-normal text-ink3">{when[c]}</span>}
                        </span>
                        <Icon className="size-3 shrink-0" aria-hidden />
                      </Button>
                    </TableHead>
                  )
                })}
              </TableRow>
            </TableHeader>
            <TableBody>
              {[rowOf('LK'), ...rows].map((r) => (
                <TableRow key={r.code} className={cn('border-t border-line', r.code === 'LK' && 'bg-bg3')}>
                  <TableCell className="px-3 py-2 font-medium text-ink">{r.name}</TableCell>
                  {COLS.slice(1).map((c) => (
                    <TableCell key={c} className="t-num px-3 py-2 text-right text-ink2">
                      {cell(r, c as Exclude<Col, 'name'>)}
                    </TableCell>
                  ))}
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </ScrollArea>
      )}
    </Section>
  )
}
