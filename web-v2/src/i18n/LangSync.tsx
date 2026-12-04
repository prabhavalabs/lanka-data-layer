import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useLocation, useNavigate } from 'react-router'
import { isLang, LANGS, setLanguage, useLang } from '@/i18n'

/**
 * Mount once inside the router. Keeps the URL and the language in step:
 *  - `?lang=si|ta` is on every URL while that language is active (English has no parameter), so a copied link opens in the same language;
 *  - a URL that arrives with a different `lang` (pasted link, back button) switches the language;
 *  - `<link rel="alternate" hreflang>` per page, and one polite live region that announces a change ("Language changed to Tamil").
 * The page, the hash, the scroll position and every other parameter are kept (the URL is replaced, not pushed).
 */
export function LangSync() {
  const lang = useLang()
  const { t } = useTranslation()
  const { pathname, search, hash } = useLocation()
  const navigate = useNavigate()
  const [announce, setAnnounce] = useState('')
  const first = useRef(true)
  const prevLang = useRef(lang)

  // URL -> language (only when the URL names a language that is not the active one)
  useEffect(() => {
    const q = new URLSearchParams(search).get('lang')
    if (isLang(q) && q !== lang) void setLanguage(q)
    // eslint-disable-next-line react-hooks/exhaustive-deps -- reacts to the URL only; the language -> URL effect below handles the other direction
  }, [search])

  // language -> URL
  useEffect(() => {
    const params = new URLSearchParams(search)
    const has = params.get('lang')
    const q = has
    const langChanged = prevLang.current !== lang
    prevLang.current = lang
    if (!langChanged && isLang(q) && q !== lang) return // the URL named another language: the effect above is switching to it
    if (lang === 'en' ? has !== null : has !== lang) {
      if (lang === 'en') params.delete('lang')
      else params.set('lang', lang)
      const s = params.toString()
      navigate({ pathname, search: s ? `?${s}` : '', hash }, { replace: true, state: history.state?.usr })
    }
  }, [lang, pathname, search, hash, navigate])

  // alternates for crawlers and assistive tech
  useEffect(() => {
    document.head.querySelectorAll('link[data-hreflang]').forEach((n) => n.remove())
    const base = `${location.origin}${pathname}`
    for (const l of [...LANGS.map((x) => x.code), 'x-default'] as const) {
      const link = document.createElement('link')
      link.rel = 'alternate'
      link.hreflang = l
      link.href = l === 'en' || l === 'x-default' ? base : `${base}?lang=${l}`
      link.dataset.hreflang = '1'
      document.head.appendChild(link)
    }
  }, [pathname])

  // announce, in the new language, that it changed (not on first load)
  useEffect(() => {
    if (first.current) {
      first.current = false
      return
    }
    setAnnounce(t('language.changedTo', { name: LANGS.find((l) => l.code === lang)!.native }))
  }, [lang, t])

  return (
    <div aria-live="polite" role="status" className="sr-only">
      {announce}
    </div>
  )
}
