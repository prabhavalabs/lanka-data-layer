import { useCallback } from 'react'
import { useTranslation } from 'react-i18next'
import { quarterParts } from './model'

/** "2026-Q3" as the reader's language writes it: "July to September 2026". */
export function useQuarterName() {
  const { t } = useTranslation('economy')
  return useCallback(
    (q: string) => {
      const { year, quarter } = quarterParts(q)
      return t(`quarter.q${quarter as 1 | 2 | 3 | 4}`, { year })
    },
    [t],
  )
}
