import { useTranslation } from 'react-i18next'
import { requestIdOf } from '@/api/http'
import { cn } from '@/lib/utils'

/** The request id of a failed API call (`X-Request-Id`, `request_id` of the problem), so a reader can report it; nothing when there is none. */
export function RequestId({ error, className }: { error: unknown; className?: string }) {
  const { t } = useTranslation()
  const id = requestIdOf(error)
  if (!id) return null
  return <p className={cn('font-mono text-[11.5px] leading-relaxed break-all text-ink3 select-all', className)}>{t('requestId', { id })}</p>
}
