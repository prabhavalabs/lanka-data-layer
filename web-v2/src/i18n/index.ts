// Internationalisation: English (bundled), Sinhala and Tamil (lazy chunks, each with its own self-hosted font).
// Usage and rules: web-v2/README.md ("Translations") and src/i18n/glossary.md.
import i18next from 'i18next'
import { initReactI18next, useTranslation } from 'react-i18next'
import en from './locales/en'
import type { Lang, Resources } from './types'

export type { Lang } from './types'

export const LANGS: readonly { code: Lang; /** the language's name in its own script */ native: string; english: string; /** BCP 47 tag for Intl: Sri Lankan conventions */ locale: string }[] = [
  { code: 'si', native: 'සිංහල', english: 'Sinhala', locale: 'si-LK' },
  { code: 'ta', native: 'தமிழ்', english: 'Tamil', locale: 'ta-LK' },
  { code: 'en', native: 'English', english: 'English', locale: 'en-LK' },
]
export const DEFAULT_LANG: Lang = 'en'
const STORAGE_KEY = 'ldl.lang'
export const NAMESPACES = Object.keys(en) as (keyof Resources)[]

export const isLang = (v: unknown): v is Lang => v === 'en' || v === 'si' || v === 'ta'
/** The language that is active right now (outside React; inside a component prefer `useLang`, which re-renders on a switch). */
export const currentLang = (): Lang => (isLang(i18next.resolvedLanguage) ? i18next.resolvedLanguage : DEFAULT_LANG)
export const intlLocale = (lang: Lang = currentLang()) => LANGS.find((l) => l.code === lang)!.locale
/** The active language, re-rendering the component when it changes. */
export function useLang(): Lang {
  const { i18n } = useTranslation()
  return isLang(i18n.resolvedLanguage) ? i18n.resolvedLanguage : DEFAULT_LANG
}

/** ?lang=si|ta|en wins (and is remembered), then the stored choice, then English. The URL carries `?lang=` for si and ta only (see LangSync). */
export function detectLang(): Lang {
  try {
    const q = new URLSearchParams(location.search).get('lang')
    if (isLang(q)) {
      try {
        localStorage.setItem(STORAGE_KEY, q)
      } catch {
        /* private mode */
      }
      return q
    }
  } catch {
    /* no window */
  }
  try {
    const s = localStorage.getItem(STORAGE_KEY)
    if (isLang(s)) return s
  } catch {
    /* blocked storage */
  }
  return DEFAULT_LANG
}

// Each non-English language is one chunk: its strings plus its font (fontsource CSS, which Vite emits as a chunk of its own).
const loaders: Record<'si' | 'ta', () => Promise<Resources>> = {
  si: async () => {
    const [m] = await Promise.all([import('./locales/si'), import('@fontsource/noto-sans-sinhala/sinhala-400.css'), import('@fontsource/noto-sans-sinhala/sinhala-500.css'), import('@fontsource/noto-sans-sinhala/sinhala-600.css')])
    return m.default
  },
  ta: async () => {
    const [m] = await Promise.all([import('./locales/ta'), import('@fontsource/noto-sans-tamil/tamil-400.css'), import('@fontsource/noto-sans-tamil/tamil-500.css'), import('@fontsource/noto-sans-tamil/tamil-600.css')])
    return m.default
  },
}
const loaded = new Map<Lang, Promise<void>>()
function load(lang: Lang): Promise<void> {
  if (lang === 'en') return Promise.resolve()
  let p = loaded.get(lang)
  if (!p) {
    p = loaders[lang]().then((res) => {
      for (const ns of NAMESPACES) i18next.addResourceBundle(lang, ns, res[ns], true, true)
    })
    p.catch(() => loaded.delete(lang))
    loaded.set(lang, p)
  }
  return p
}

function apply(lang: Lang) {
  document.documentElement.lang = lang
  document.title = i18next.t('shell:meta.title', { lng: lang })
  document.querySelector('meta[name="description"]')?.setAttribute('content', i18next.t('shell:meta.description', { lng: lang }))
}

/** Call once before the first render, so the page never flashes in the wrong language. */
export async function initI18n(): Promise<void> {
  const lng = detectLang()
  await i18next.use(initReactI18next).init({
    resources: { en },
    lng: 'en',
    fallbackLng: 'en',
    ns: NAMESPACES,
    defaultNS: 'common',
    interpolation: { escapeValue: false }, // React escapes
    returnNull: false,
    react: { useSuspense: false },
  })
  if (lng !== 'en') await setLanguage(lng, { persist: false })
  else apply('en')
}

/** Switch language: loads the chunk and font first, then re-renders everything that uses `t` or `useLang`. */
export async function setLanguage(lang: Lang, opts: { persist?: boolean } = {}): Promise<void> {
  await load(lang)
  await i18next.changeLanguage(lang)
  apply(lang)
  if (opts.persist !== false) {
    try {
      localStorage.setItem(STORAGE_KEY, lang)
    } catch {
      /* private mode */
    }
  }
}

export { i18next as i18n }
