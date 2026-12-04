// Month names as Sri Lankan gazettes print them. Intl gets these wrong (si-LK prints a lunar month for December; ta prints Indian spellings),
// so Sinhala and Tamil dates are built from these tables. Tamil spellings other than நவெம்பர் are standard Sri Lankan government usage not yet
// checked against gazette headers: a Tamil reviewer should confirm them (see glossary.md).
import type { Lang } from './types'

type Table = { long: readonly string[]; short: readonly string[] }
export const MONTHS: Record<'si' | 'ta', Table> = {
  si: {
    long: ['ජනවාරි', 'පෙබරවාරි', 'මාර්තු', 'අප්‍රේල්', 'මැයි', 'ජූනි', 'ජූලි', 'අගෝස්තු', 'සැප්තැම්බර්', 'ඔක්තෝබර්', 'නොවැම්බර්', 'දෙසැම්බර්'],
    short: ['ජන.', 'පෙබ.', 'මාර්.', 'අප්‍රේ.', 'මැයි', 'ජූනි', 'ජූලි', 'අගෝ.', 'සැප්.', 'ඔක්.', 'නොවැ.', 'දෙසැ.'],
  },
  ta: {
    long: ['சனவரி', 'பெப்ரவரி', 'மார்ச்', 'ஏப்ரல்', 'மே', 'யூன்', 'யூலை', 'ஓகத்து', 'செத்தெம்பர்', 'ஒற்றோபர்', 'நவெம்பர்', 'திசெம்பர்'],
    short: ['சன.', 'பெப்.', 'மார்.', 'ஏப்.', 'மே', 'யூன்', 'யூலை', 'ஓக.', 'செத்.', 'ஒற்.', 'நவெ.', 'திசெ.'],
  },
}

export type DayStyle = 'long' | 'medium' | 'short' | 'monthYear' | 'year'
/** Sinhala and Tamil write year, month, day (2026 දෙසැම්බර් 4). `month` is 0-11. */
export function formatIndic(lang: Exclude<Lang, 'en'>, style: DayStyle, y: number, month: number, d: number): string {
  const m = MONTHS[lang]
  switch (style) {
    case 'long':
      return `${y} ${m.long[month]} ${d}`
    case 'medium':
      return `${y} ${m.short[month]} ${d}`
    case 'short':
      return `${m.short[month]} ${d}`
    case 'monthYear':
      return `${y} ${m.long[month]}`
    case 'year':
      return String(y)
  }
}
