import { ExternalLink, Languages } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useLocation } from 'react-router'
import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuLabel, DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuSeparator, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { isLang, LANGS, setLanguage, useLang } from '@/i18n'
import { translationUrl } from '@/i18n/translate'
import { cn } from '@/lib/utils'

/** Short names for the top-bar trigger (design spec 2, 3.1). Each is written in its own script. */
const SHORT = { si: 'සිං', ta: 'த', en: 'EN' } as const

function useChoose() {
  const lang = useLang()
  const [busy, setBusy] = useState(false)
  const choose = async (v: string) => {
    if (!isLang(v) || v === lang) return
    setBusy(true)
    try {
      await setLanguage(v)
    } finally {
      setBusy(false)
    }
  }
  return { lang, busy, choose }
}

/**
 * The language switcher. `menu` is the top-bar dropdown (Languages icon + short name, three radio items, "Help translate");
 * `segments` is the full-width three-way toggle for the phone menu. Names are always written in their own script and carry `lang`,
 * so someone who cannot read the current language can still find theirs.
 */
export function LanguageSwitcher({ variant = 'menu', className }: { variant?: 'menu' | 'segments'; className?: string }) {
  const { t } = useTranslation()
  const { pathname } = useLocation()
  const { lang, busy, choose } = useChoose()
  const current = LANGS.find((l) => l.code === lang)!

  if (variant === 'segments') {
    return (
      <div className={cn('px-5 pb-3', className)}>
        <ToggleGroup type="single" value={lang} onValueChange={(v) => v && void choose(v)} aria-label={t('language.switchTo')} disabled={busy} className="flex h-11 w-full">
          {LANGS.map((l) => (
            <ToggleGroupItem key={l.code} value={l.code} lang={l.code} className="h-full flex-1 text-[15px]">
              {l.native}
            </ToggleGroupItem>
          ))}
        </ToggleGroup>
      </div>
    )
  }

  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button variant="ghost" size="sm" className={cn('h-8 gap-1.5 px-2 text-[13px]', className)} aria-label={t('language.current', { name: current.native })} disabled={busy}>
          <Languages />
          <span lang={current.code}>{SHORT[current.code]}</span>
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="min-w-[200px]">
        <DropdownMenuLabel>{t('language.label')}</DropdownMenuLabel>
        <DropdownMenuRadioGroup value={lang} onValueChange={(v) => void choose(v)}>
          {LANGS.map((l) => (
            <DropdownMenuRadioItem key={l.code} value={l.code} lang={l.code} className="text-[14px]">
              {l.native}
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
        <DropdownMenuSeparator />
        <a
          href={translationUrl(lang, pathname)}
          target="_blank"
          rel="noreferrer noopener"
          title={t('language.publicForm')}
          className="flex h-8 items-center justify-between gap-2.5 rounded-lg px-2.5 text-[13px] text-ink2 outline-none hover:bg-bg4 hover:text-ink focus-visible:bg-bg4 max-md:h-10"
        >
          {t('language.helpTranslate')}
          <ExternalLink className="size-3.5 text-ink3" aria-hidden />
        </a>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

/** Three plain links, always visible, so the choice does not depend on a menu (footer). The current one is `aria-current`. */
export function LanguageLinks({ className }: { className?: string }) {
  const { t } = useTranslation()
  const { lang, choose } = useChoose()
  return (
    <nav aria-label={t('language.label')} className={cn('flex flex-wrap items-center gap-x-1 gap-y-1', className)}>
      {LANGS.map((l, i) => (
        <span key={l.code} className="inline-flex items-center gap-1">
          {i > 0 && <span aria-hidden className="text-line2">·</span>}
          <Button variant="inline" type="button" lang={l.code} aria-current={l.code === lang ? 'true' : undefined} onClick={() => void choose(l.code)} className={cn('rounded px-1 text-[13px] hover:text-ink', l.code === lang ? 'text-ink' : 'text-ink3')}>
            {l.native}
          </Button>
        </span>
      ))}
    </nav>
  )
}
