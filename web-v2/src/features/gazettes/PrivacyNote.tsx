import { Button } from '@/components/ui/button'
import { Info } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { fmtInt } from '@/lib/format'
import { cn } from '@/lib/utils'

/** "Why?": a reason and a way forward, in a popover that works on a phone as well. */
export function WhyButton({ className }: { className?: string }) {
  const { t } = useTranslation('gazettes')
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button variant="inline" type="button" className={cn('pressable rounded-sm font-medium text-brand-ink underline underline-offset-2 hover:text-ink', className)}>
          {t('privacy.why')}
        </Button>
      </PopoverTrigger>
      <PopoverContent className="w-[min(380px,calc(100vw-24px))] space-y-2.5 text-[13.5px] leading-relaxed text-ink2">
        <p className="text-[14px] font-semibold text-ink">{t('privacy.title')}</p>
        <p>{t('privacy.reason')}</p>
        <p>{t('privacy.weekly')}</p>
        <p>{t('privacy.way')}</p>
        <p>{t('privacy.designation')}</p>
        <p className="flex flex-wrap gap-x-4 gap-y-1.5 pt-1">
          <Link to="/privacy#safeguards" className="link-draw text-ink">
            {t('privacy.rules')}
          </Link>
          <Link to="/gazettes?kind=land_acquisition,land_title_settlement" className="link-draw text-ink">
            {t('privacy.findLand')}
          </Link>
        </p>
      </PopoverContent>
    </Popover>
  )
}

/** The line under the count: how many land and designation gazettes were reached by title only. */
export function PrivacyLine({ count }: { count: number }) {
  const { t } = useTranslation('gazettes')
  if (count <= 0) return null
  return (
    <p className="flex items-start gap-2 text-[13px] leading-relaxed text-ink2">
      <Info className="mt-0.5 size-4 shrink-0 text-ink3" aria-hidden />
      <span>
        {t('privacy.line', { count, n: fmtInt(count) })} <WhyButton />
      </span>
    </p>
  )
}
