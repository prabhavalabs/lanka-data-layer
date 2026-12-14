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
      <label className="inline-flex items-center gap-2 text-[12.5px] text-ink2">
        {t('ministry.year')}
        <select
          value={year}
          onChange={(e) => set({ year: Number(e.target.value) })}
          className="pressable-flat h-9 rounded-lg border border-line2 bg-bg2/60 px-2.5 text-[13px] text-ink outline-none hover:border-ink3/60"
          disabled={!by.years.length}
        >
          {[...by.years].reverse().map((y) => (
            <option key={y} value={y}>
              {y}
              {y > by.latestActual ? ` · ${y === by.years[by.years.length - 1] && draft ? t('ministry.draftTag') : t('ministry.noActualTag')}` : ''}
            </option>
          ))}
        </select>
      </label>
      <Seg
        value={type}
        onChange={(v: ExpType) => set({ type: v })}
        label={t('ministry.type')}
        options={EXP_TYPES.map((v) => ({ value: v, label: t(`ministry.types.${v}`) }))}
      />
    </>
  )
}
