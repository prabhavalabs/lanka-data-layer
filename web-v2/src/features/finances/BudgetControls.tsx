import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { useTranslation } from 'react-i18next'
import { EXP_TYPES, type ExpType } from '@/api/finance'
import { Seg } from './parts'
import { useBudgetYear } from './useBudget'

/**
 * The budget year and the kind of spending, shared by the sector and ministry sections: changing it in one changes both.
 * `draft` says the newest year in the books is still a draft.
 */
export function BudgetControls({ draft }: { draft: boolean }) {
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
                {y > by.latestActual ? ` · ${y === by.years[by.years.length - 1] && draft ? t('ministry.draftTag') : t('ministry.noActualTag')}` : ''}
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
    </>
  )
}
