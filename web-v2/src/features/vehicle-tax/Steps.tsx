import { useTranslation } from 'react-i18next'
import { ScrollArea } from '@/components/ui/scroll-area'
import { Table, TableBody, TableCaption, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { Section } from '@/features/finances/parts'
import { fmtInt } from '@/lib/format'
import { cn } from '@/lib/utils'
import { inLimits, kindOf, stepAt, steps, type Model } from './model'

/** The excise duty by engine size or motor power for the chosen kind of vehicle, the chosen one's row marked. Nothing when it has no steps. */
export function Steps({ model }: { model: Model }) {
  const { t } = useTranslation('vehicletax')
  const motor = kindOf(model.vehicle, model.fuel).measure === 'kw'
  const all = steps(model)
  const at = inLimits(model) ? stepAt(model) : -1
  const rs = (v: number) => t('rupees', { n: fmtInt(v) })
  const most = (s: (typeof all)[number]) => (s.upTo === Infinity ? '–' : rs(Math.max(s.floor, s.each * s.upTo)))
  if (all.length < 2) return null
  return (
    <Section id="steps" title={t('steps.title')} lead={motor ? t('steps.leadKw') : t('steps.leadCc')}>
      <ScrollArea axis="horizontal" className="surface" viewportProps={{ tabIndex: 0, role: 'region', 'aria-label': t('steps.title') }}>
        <Table className="w-full text-[12.5px] sm:text-[13.5px]">
          <TableCaption className="sr-only">{t('steps.caption', { fuel: t(`fuel.${model.fuel}`) })}</TableCaption>
          <TableHeader>
            <TableRow>
              {[motor ? t('steps.motor') : t('steps.engine'), motor ? t('steps.eachKw') : t('steps.eachCc'), t('steps.most')].map((c, k) => (
                <TableHead key={c} scope="col" className={cn('h-auto px-3 py-2.5 sm:px-4 font-medium whitespace-normal text-ink2', k ? 'text-right' : 'text-left')}>{c}</TableHead>
              ))}
            </TableRow>
          </TableHeader>
          <TableBody>
            {all.map((s, k) => (
              <TableRow key={s.over} className={cn('border-t border-line', k === at && 'bg-brand-soft')} aria-current={k === at || undefined}>
                <TableCell className="t-num px-3 py-2 font-medium whitespace-normal text-ink sm:px-4">
                  {s.upTo === Infinity ? t('steps.over', { n: fmtInt(s.over) }) : s.over ? t('steps.range', { from: fmtInt(s.over), to: fmtInt(s.upTo) }) : t('steps.upTo', { n: fmtInt(s.upTo) })}
                  {k === at && <span className="ml-2 text-[12px] font-normal text-ink2">{t('steps.yours')}</span>}
                </TableCell>
                <TableCell className="t-num px-3 py-2 text-right whitespace-normal text-ink2 sm:px-4">
                  {s.floor && s.each ? t('steps.atLeast', { each: rs(s.each), floor: rs(s.floor) }) : s.floor ? t('steps.flat', { floor: rs(s.floor) }) : rs(s.each)}
                </TableCell>
                <TableCell className="t-num px-3 py-2 text-right whitespace-normal text-ink2 sm:px-4">{most(s)}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </ScrollArea>
    </Section>
  )
}
