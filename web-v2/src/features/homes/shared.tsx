import { useQuery } from '@tanstack/react-query'
import { useCallback, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { areaNames } from '@/api/real/names'
import { Slider } from '@/components/ui/slider'
import { useLang } from '@/i18n'
import { fmtInt, fmtNum } from '@/lib/format'

/** Money as the page writes it: "Rs. 12.4 million", "Rs. 67,000". */
export function useMoney() {
  const { t } = useTranslation('homes')
  return useCallback((v: number) => (v >= 1e6 ? t('money.million', { n: fmtNum(v / 1e6, 1, 1) }) : t('money.rupees', { n: fmtInt(v) })), [t])
}

/** A district's name without the word "District", in the reader's language. */
export function useDistrictName() {
  const lang = useLang()
  const q = useQuery({ queryKey: ['homes', 'names', lang], queryFn: () => areaNames(2, lang), staleTime: Infinity })
  return useCallback((code: string) => (q.data?.get(code) ?? code).replace(/\s+(District|දිස්.*|மாவ.*)$/, ''), [q.data])
}

/** A labelled slider with its value beside the label. */
export function Dial({ label, value, shown, min, max, step, onChange, hint }: { label: string; value: number; shown: string; min: number; max: number; step: number; onChange: (v: number) => void; hint?: ReactNode }) {
  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-baseline justify-between gap-3">
        <span className="text-[13px] text-ink2">{label}</span>
        <output className="t-num text-[15px] font-semibold whitespace-nowrap text-ink">{shown}</output>
      </div>
      <Slider min={min} max={max} step={step} value={[value]} onValueChange={([v]) => onChange(v)} aria-label={label} aria-valuetext={shown} />
      {hint && <p className="text-[12px] leading-snug text-ink3">{hint}</p>}
    </div>
  )
}
