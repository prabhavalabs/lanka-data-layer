import { useLang, type Lang } from '@/i18n'

export type Names = { en: string; si: string; ta: string }
const ORDER: Lang[] = ['en', 'si', 'ta']

/** A place named in the three languages: the reader's own language leads, the other two follow in a fixed order. */
export function useNameOrder(names: Names) {
  const lang = useLang()
  const pick = (l: Lang) => ({ lang: l, text: names[l] || names.en })
  return { main: pick(lang), rest: ORDER.filter((l) => l !== lang).map(pick) }
}
