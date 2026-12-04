// Data that comes in several languages from the API (gazette titles `{en, si, ta}`, admin unit names `name_en/name_si/name_ta`).
// Show the reader's language when there is a real translation; otherwise English, with a subtle "EN" marker.
import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { type Lang, useLang } from '@/i18n'
import { cn } from '@/lib/utils'

export type Trilingual = { en?: string | null; si?: string | null; ta?: string | null }

export type Picked = {
  text: string
  /** the language the text is actually in */
  lang: Lang
  /** true when the reader's language was wanted but only English exists (or the "translation" is identical to the English) */
  fallback: boolean
}

/** Pick the text for `lang`. A string is treated as English-only. Upstream sometimes fills si/ta with the English text: that counts as missing. */
export function pickLocalized(v: Trilingual | string | null | undefined, lang: Lang): Picked {
  if (v == null) return { text: '', lang: 'en', fallback: false }
  if (typeof v === 'string') return { text: v, lang: 'en', fallback: lang !== 'en' }
  const en = v.en ?? ''
  if (lang !== 'en') {
    const t = v[lang]?.trim()
    if (t && t !== en.trim()) return { text: t, lang, fallback: false }
    return { text: en || t || '', lang: 'en', fallback: Boolean(en) }
  }
  return { text: en || v.si || v.ta || '', lang: en ? 'en' : v.si ? 'si' : 'ta', fallback: false }
}

/** Admin-unit style names: `name_en`, `name_si`, `name_ta` → a Trilingual. */
export const unitNames = (u: { name_en: string; name_si?: string | null; name_ta?: string | null }): Trilingual => ({ en: u.name_en, si: u.name_si, ta: u.name_ta })

/** The text only, in the active language (no marker): for attributes, `title`s, sort keys and anywhere a component cannot be rendered. */
export function useLocalizedText(): (v: Trilingual | string | null | undefined) => string {
  const lang = useLang()
  return (v) => pickLocalized(v, lang).text
}

/** The small "EN" marker: this text is English because no translation exists. */
export function EnglishMark({ className }: { className?: string }) {
  const { t } = useTranslation()
  return (
    <abbr
      title={t('language.englishOnly')}
      className={cn('ml-1 inline-block rounded-[3px] border border-line2 px-[3px] align-[0.1em] font-mono text-[9px] leading-[1.3] font-normal tracking-[0.04em] text-ink3 no-underline select-none', className)}
    >
      {t('language.englishOnlyShort')}
    </abbr>
  )
}

/**
 * Renders multilingual data: `<L v={doc.title} />`, `<L v={unitNames(u)} />`. Sets `lang` on the text so the right font applies, and shows the
 * "EN" marker when it fell back to English in a Sinhala or Tamil page. `marker={false}` for dense places (table cells, chart labels) where the page already says so.
 */
export function L({ v, marker = true, className }: { v: Trilingual | string | null | undefined; marker?: boolean; className?: string }): ReactNode {
  const lang = useLang()
  const p = pickLocalized(v, lang)
  if (!p.text) return null
  // a reviewed translation is shown: keep the English in the tooltip (and findable) so the reader can check the original
  const en = typeof v === 'object' && v ? v.en : undefined
  return (
    <>
      <span lang={p.lang} className={className} title={!p.fallback && p.lang !== 'en' && en ? en : undefined}>
        {p.text}
      </span>
      {marker && p.fallback && <EnglishMark />}
    </>
  )
}
