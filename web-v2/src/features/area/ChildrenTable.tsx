import { ScrollArea } from '@/components/ui/scroll-area'
import { Table, TableHeader, TableBody, TableRow, TableHead, TableCell, TableCaption } from '@/components/ui/table'
import { Button } from '@/components/ui/button'
import { ArrowDown, ArrowUp, ChevronsUpDown } from 'lucide-react'
import { Fragment, useMemo, useState } from 'react'
import { Trans, useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import type { AreaProfile, ChildRow, Trilingual } from '@/api/types'
import { Sparkline } from '@/components/charts/Sparkline'
import { isSample } from '@/api/types'
import { Eyebrow, PcodePlate, Reveal, SampleMark } from '@/components/common/bits'
import { intlLocale, useLang, type Lang } from '@/i18n'
import { L, pickLocalized, useLocalizedText } from '@/i18n/localized'
import { fmt1, fmtInt, fmtSigned } from '@/lib/format'
import { useTheme } from '@/lib/hooks'
import { ramp } from '@/lib/palettes'
import { cn } from '@/lib/utils'
import { CHILD_KEYS } from './AreaHeader'
import { unitLabel } from './labels'

type Key = 'name' | 'population' | 'density' | 'change' | 'hospitalMin'
const COLS: { key: Key; label: 'colName' | 'colPopulation' | 'colDensity' | 'colChange' | 'colHospital'; unit?: string; num: boolean }[] = [
  { key: 'name', label: 'colName', num: false },
  { key: 'population', label: 'colPopulation', unit: '2024', num: true },
  { key: 'density', label: 'colDensity', unit: 'per km²', num: true },
  { key: 'change', label: 'colChange', unit: '2012–24', num: true },
  { key: 'hospitalMin', label: 'colHospital', unit: 'min', num: true },
]

/** The unit's name in the two languages the reader is not using, quietly under the main name. */
function OtherNames({ name, lang }: { name: Trilingual; lang: Lang }) {
  const items = (['en', 'si', 'ta'] as const).filter((c) => c !== lang && name[c])
  if (!items.length) return null
  return (
    <div className="truncate text-[11.5px] text-ink3">
      {items.map((c, i) => (
        <Fragment key={c}>
          {i > 0 && ' · '}
          <span lang={c}>{name[c]}</span>
        </Fragment>
      ))}
    </div>
  )
}

export function ChildrenTable({ profile }: { profile: AreaProfile }) {
  const [theme] = useTheme()
  const { t } = useTranslation('area')
  const lang = useLang()
  const text = useLocalizedText()
  const { area, children } = profile
  const [sort, setSort] = useState<{ key: Key; dir: 1 | -1 }>({ key: 'population', dir: -1 })
  const rows = useMemo(() => {
    const get = (r: ChildRow) => (sort.key === 'name' ? pickLocalized(r.name, lang).text : r[sort.key])
    return [...children].sort((a, b) => {
      const x = get(a)
      const y = get(b)
      return (typeof x === 'string' ? x.localeCompare(y as string, intlLocale(lang)) : x - (y as number)) * sort.dir
    })
  }, [children, sort, lang])
  const maxDensity = Math.max(...children.map((c) => c.density))
  const navigable = area.level < 2 || !!profile.real
  // change, hospital time and trend have no live source yet; population and density are live unless the child level lacks them
  const sampleCol = (key: string) => (key === 'change' || key === 'hospitalMin' ? isSample(profile.sample, 'children') : key === 'population' || key === 'density' ? isSample(profile.sample, 'children.values') : false)
  const kind = t(`plural.${CHILD_KEYS[area.level]}`)
  const fill = ramp('people', theme)[3]

  return (
    <section id="sub-units" aria-labelledby="sub-units-title" className="scroll-mt-24">
      <Reveal>
        <div className="flex flex-wrap items-end justify-between gap-x-8 gap-y-2">
          <div>
            <Eyebrow n="06">{t('nav.subunits')}</Eyebrow>
            <h2 id="sub-units-title" className="t-h3 mt-3">
              <Trans t={t} i18nKey="children.heading" values={{ n: fmtInt(children.length), kind }} components={{ 1: <L v={area.name} /> }} />
            </h2>
          </div>
          <p className="t-label">{navigable ? t('children.openHint') : t('children.noProfiles')}</p>
        </div>
        <ScrollArea axis="both" className="surface mt-5 max-h-[620px] shadow-[var(--shadow-sm)]">
          <Table className="w-full min-w-[760px] border-collapse text-[13.5px]">
            <TableCaption className="sr-only">
              {t('children.caption', { kind, name: text(area.name) })}
            </TableCaption>
            <TableHeader>
              <TableRow>
                {COLS.map((c, i) => {
                  const on = sort.key === c.key
                  const Icon = !on ? ChevronsUpDown : sort.dir === 1 ? ArrowUp : ArrowDown
                  return (
                    <TableHead
                      key={c.key}
                      scope="col"
                      aria-sort={on ? (sort.dir === 1 ? 'ascending' : 'descending') : 'none'}
                      className={cn('sticky top-0 z-10 border-b border-line2 bg-bg3 p-0 font-medium', i === 0 && 'left-0 z-20')}
                    >
                      <Button variant="inline"
                        type="button"
                        onClick={() => setSort((s) => (s.key === c.key ? { key: c.key, dir: s.dir === 1 ? -1 : 1 } : { key: c.key, dir: c.num ? -1 : 1 }))}
                        className={cn('flex h-11 w-full items-center gap-1.5 px-4 text-[12px] whitespace-nowrap hover:text-ink', c.num && 'justify-end', on ? 'text-ink' : 'text-ink2')}
                      >
                        <span>
                          {t(`children.${c.label}`)}
                          {c.unit && <span className="ml-1.5 font-normal text-ink3">{unitLabel(t, c.unit)}</span>}
                        </span>
                        {sampleCol(c.key) && <SampleMark />}
                        <Icon className={cn('size-3 shrink-0', on ? 'text-ink' : 'text-ink3')} aria-hidden />
                      </Button>
                    </TableHead>
                  )
                })}
                <TableHead scope="col" className="sticky top-0 z-10 border-b border-line2 bg-bg3 px-4 text-right text-[12px] font-medium whitespace-nowrap text-ink2">
                  {t('children.colTrend')} <span className="ml-1 font-normal text-ink3">2012–24</span>
                  {isSample(profile.sample, 'children') && <SampleMark className="ml-1.5" />}
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.map((r) => (
                <TableRow key={r.pcode} className="group border-b border-line last:border-0 hover:bg-bg3/50">
                  <TableHead scope="row" className="sticky left-0 z-[5] bg-bg2 px-4 py-2.5 text-left font-normal group-hover:bg-[color-mix(in_oklab,var(--bg3)_50%,var(--bg2))]">
                    <div className="flex items-center gap-3">
                      <PcodePlate code={r.pcode} size="sm" className="shrink-0" />
                      <div className="min-w-0">
                        {navigable ? (
                          <Link to={`/area/${r.pcode}`} className="link-draw font-medium text-ink hover:text-brand-ink">
                            <L v={r.name} marker={false} />
                          </Link>
                        ) : (
                          <span className="font-medium text-ink">
                            <L v={r.name} marker={false} />
                          </span>
                        )}
                        <OtherNames name={r.name} lang={lang} />
                      </div>
                    </div>
                  </TableHead>
                  <TableCell className="t-num px-4 text-right text-ink">{fmtInt(r.population)}</TableCell>
                  <TableCell className="px-4">
                    <div className="flex items-center justify-end gap-3">
                      <span aria-hidden className="relative h-2.5 w-[72px] shrink-0 border-l border-[var(--chart-axis)]">
                        <span className="absolute inset-y-0 left-0 rounded-r-[3px]" style={{ width: `${Math.max(2, (r.density / maxDensity) * 100)}%`, background: fill }} />
                      </span>
                      <span className="t-num w-[52px] text-right text-ink">{fmtInt(r.density)}</span>
                    </div>
                  </TableCell>
                  <TableCell className={cn('t-num px-4 text-right font-medium whitespace-nowrap', r.change >= 0 ? 'text-ok' : 'text-bad')}>
                    <span aria-hidden className="mr-1 text-[9px]">
                      {r.change >= 0 ? '▲' : '▼'}
                    </span>
                    {fmtSigned(r.change)}%
                  </TableCell>
                  <TableCell className="t-num px-4 text-right text-ink2">{fmt1(r.hospitalMin)}</TableCell>
                  <TableCell className="px-4">
                    <Sparkline data={r.spark} width={84} height={24} className="ml-auto" />
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </ScrollArea>
      </Reveal>
    </section>
  )
}
