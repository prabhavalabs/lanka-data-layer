import { CORRECTION_URL } from '@/lib/legal'
import type { Lang } from './types'

/** Report a wrong or missing translation: the correction form with the title pre-filled (`path` = the page or key). Opens a public GitHub issue. */
export const translationUrl = (lang: Lang, path: string) => `${CORRECTION_URL}&title=${encodeURIComponent(`[translation][${lang}] ${path}`)}`
