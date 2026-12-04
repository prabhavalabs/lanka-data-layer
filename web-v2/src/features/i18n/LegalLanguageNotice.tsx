import { Scale } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Link } from 'react-router'
import { Alert } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { setLanguage, useLang } from '@/i18n'
import { cn } from '@/lib/utils'

/**
 * On the legal pages (Terms, Credits), in Sinhala and Tamil: a translation is a help for reading and the English text prevails.
 * Sits directly under the page title. "Read the English version" switches this page to English and keeps the hash.
 * `title` and `body` let a page say more precisely what its translation is (Terms translates summaries, not the text); nothing in English.
 */
export function LegalLanguageNotice({ title, body, className }: { title?: string; body?: string; className?: string }) {
  const lang = useLang()
  const { t } = useTranslation('i18n')
  if (lang === 'en') return null
  return (
    <Alert role="note" className={cn('border-line bg-bg3 text-ink', className)}>
      <Scale aria-hidden />
      <div className="col-start-2 min-w-0 space-y-3">
        {title && <div className="font-medium">{title}</div>}
        <p className="leading-relaxed text-ink2">{body ?? t('legal.body')}</p>
        <div className="flex flex-wrap items-center gap-x-5 gap-y-2">
          <Button variant="outline" size="sm" onClick={() => void setLanguage('en')} className="h-auto min-h-8 whitespace-normal">
            {t('legal.readEnglish')}
          </Button>
          <Link to="/glossary" className="link-draw text-[13.5px] text-ink2 hover:text-ink">
            {t('legal.glossary')}
          </Link>
        </div>
      </div>
    </Alert>
  )
}
