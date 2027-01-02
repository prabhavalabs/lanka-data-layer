import { useTranslation } from 'react-i18next'
import { Note, Section, Stat } from '@/features/finances/parts'
import { fmtInt, fmtPct } from '@/lib/format'
import { BEFORE, kindOf, NOW, taxOn, type Priced, type Tax } from './model'

/** The same car under the rules of December 2026 and under today's. */
export function Changed({ car, tax }: { car: Priced | null; tax: Tax | null }) {
  const { t } = useTranslation('vehicletax')
  const rs = (v: number) => t('rupees', { n: fmtInt(v) })
  const before = car && taxOn(car, BEFORE)
  const diff = before && tax ? tax.total - before.total : 0
  return (
    <Section id="changed" title={t('changed.title')} lead={t('changed.lead', { surcharge: fmtPct(BEFORE.surcharge, 0), excise: fmtPct(NOW.exciseOnValue, 0) })}>
      {before && tax && kindOf(car.vehicle, car.fuel).onValue && (
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
          <Stat label={t('changed.before')} value={rs(before.total)} sub={t('changed.beforeSub', { surcharge: rs(before.lines.surcharge) })} />
          <Stat label={t('changed.now')} value={rs(tax.total)} sub={t('changed.nowSub', { excise: rs(tax.lines.exciseValue) })} />
          <Stat label={t('changed.diff')} value={rs(Math.abs(diff))} sub={diff < 0 ? t('changed.less') : t('changed.more')} tone={diff < 0 ? 'ok' : undefined} />
        </div>
      )}
      <Note>{car && !kindOf(car.vehicle, car.fuel).onValue ? t('changed.none') : t('changed.note')}</Note>
    </Section>
  )
}
