// The ready answers of the page, and the monthly series it can compare. Free of React so that `scripts/check-ask.mjs` can run it.

/** The series the page compares, by the indicator they are read from (see `api/ask.ts`). The engine tries the same ones in
 * `engine/crates/lanka-core/src/relate.rs`. */
export const SOURCES = {
  cpi: ['total', 'food', 'nonfood', '04', '07', '06', '10'],
  food: ['potatoes_local', 'potatoes_imported', 'onions_imported', 'onions_red_local', 'carrots', 'beans', 'tomatoes', 'cabbage', 'eggplants', 'chili_red_dry_raw', 'lentils', 'rice_white', 'bananas', 'papaya', 'pineapples', 'fish_skipjack_tuna', 'fish_yellowfin_tuna', 'fish_dry_sprats'],
  rate: ['awnlr', 'awnfdr', 'tbill_3m'],
  fx: ['USD', 'JPY', 'INR'],
  home: ['houses', 'lands', 'condominiums'],
  export: ['total', 'x_garments', 'x_tea', 'x_spices'],
  import: ['total', 'm_fuel', 'm_personal_vehicles'],
  visit: ['total'],
  earn: ['all'],
  remit: ['all'],
} as const
export type Source = keyof typeof SOURCES
export type Measure = { [S in Source]: `${S}.${(typeof SOURCES)[S][number]}` }[Source]
export const MEASURES = (Object.keys(SOURCES) as Source[]).flatMap((s) => SOURCES[s].map((c) => `${s}.${c}`)) as Measure[]
export const isMeasure = (v: string | null): v is Measure => !!v && (MEASURES as string[]).includes(v)
type Keyed<M> = M extends `${infer S}.${infer C}` ? `${S}_${C}` : never
/** The measure as a translation key: `fx.USD` is `measure.fx_USD`. */
export const keyOf = (m: Measure) => m.replace('.', '_') as Keyed<Measure>
/** Interest rates are compared by points, everything else by per cent. */
export const isRate = (m: Measure) => m.startsWith('rate.')

export const TOPICS = ['buy-or-rent', 'inflation-2027', 'business-ideas', 'compare'] as const
export type Topic = (typeof TOPICS)[number]
