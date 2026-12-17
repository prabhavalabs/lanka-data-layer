import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { useTranslation } from 'react-i18next'
import { EXP_TYPES, type ExpType } from '@/api/finance'
import { Precision } from './BudgetComparison'
import { Seg } from './parts'
import { useBudgetYear } from './useBudget'

/**
 * The budget year and the kind of spending, shared by the sector and ministry sections: changing it in one changes both.
 */
export function BudgetControls({ full, setFull }: { full: boolean; setFull: (full: boolean) => void }) {
  const { t } = useTranslation('finances')
  const { type, set, year, by } = useBudgetYear()
  return (
    <>
      <div className="flex min-w-0 max-w-full items-center gap-2 text-[12.5px] text-ink2">
        <span>{t('ministry.year')}</span>
        <Select value={String(year)} onValueChange={value => set({ year: Number(value) })} disabled={!by.years.length}>
          <SelectTrigger aria-label={t('ministry.year')} className="w-auto min-w-0">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {[...by.years].reverse().map((y) => (
              <SelectItem key={y} value={String(y)}>
                {y}
                {y > by.latestActual ? ` · ${by.lines.estimate?.pts.get(y)?.status === 'provisional' ? t('ministry.draftTag') : t('ministry.noActualTag')}` : ''}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </div>
      <Seg
        value={type}
        onChange={(v: ExpType) => set({ type: v })}
        label={t('ministry.type')}
        options={EXP_TYPES.map((v) => ({ value: v, label: t(`ministry.types.${v}`) }))}
      />
      <Precision full={full} setFull={setFull} />
    </>
  )
}
