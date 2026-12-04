import { Languages } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { useLocation } from 'react-router'
import { useLang } from '@/i18n'
import { translationUrl } from '@/i18n/translate'
import { cn } from '@/lib/utils'

/**
 * One line under the heading of a block that shows English-only data (ministry names, people, law names): "Names appear as printed in the
 * English gazette." Say it once per block, not per row. Renders nothing in English.
 */
export function UntranslatedNote({ className }: { className?: string }) {
  const { t } = useTranslation()
  const lang = useLang()
  const { pathname } = useLocation()
  if (lang === 'en') return null
  return (
    <p className={cn('flex flex-wrap items-center gap-x-1.5 text-xs text-ink3', className)}>
      <Languages className="size-3.5 shrink-0" aria-hidden />
      <span>{t('language.untranslatedNote')}</span>
      <a href={translationUrl(lang, pathname)} target="_blank" rel="noreferrer noopener" className="link-draw text-ink2 hover:text-ink" title={t('language.publicForm')}>
        {t('language.helpTranslate')}
        <span className="sr-only"> {t('opensInNewTab')}</span>
      </a>
    </p>
  )
}

/** The line at the bottom of every page in Sinhala and Tamil, above the footer: "Is something wrong in this translation? Tell us." */
export function TranslationNote() {
  const { t } = useTranslation()
  const lang = useLang()
  const { pathname } = useLocation()
  if (lang === 'en') return null
  return (
    <div className="border-t border-line">
      <div className="mx-auto flex max-w-[1240px] flex-wrap items-center gap-x-3 gap-y-1 px-5 py-4 text-sm text-ink2 sm:px-8">
        <span>{t('language.translationNote')}</span>
        <a href={translationUrl(lang, pathname)} target="_blank" rel="noreferrer noopener" className="link-draw text-ink hover:text-ink">
          {t('language.reportTranslation')}
          <span className="sr-only"> {t('opensInNewTab')}</span>
        </a>
        <span className="text-xs text-ink3">
          {t('language.machineTranslated')} {t('language.publicForm')}
        </span>
      </div>
    </div>
  )
}
