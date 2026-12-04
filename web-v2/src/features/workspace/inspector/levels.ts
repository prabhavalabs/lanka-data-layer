// The admin levels' names in the reader's language (the engine's `LEVELS` table carries English only).
import { i18n } from '@/i18n'

type Level = 1 | 2 | 3 | 4
const lvl = (l: number) => (l >= 1 && l <= 4 ? l : 4) as Level
/** "Province", "District", "DS division", "GN division". */
export const levelName = (l: number) => i18n.t(`inspector:level.name_${lvl(l)}`)
/** "Provinces", "Districts", … (capitalised in English). */
export const levelPlural = (l: number) => i18n.t(`inspector:level.plural_${lvl(l)}`)
/** The same, lower-case in English: for the middle of a sentence. */
export const levelPluralLc = (l: number) => i18n.t(`inspector:level.pluralLc_${lvl(l)}`)
