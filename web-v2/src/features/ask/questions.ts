// What a typed question is about: one of the worked-out answers, or one or two of the monthly series to compare. Free of React
// so that `scripts/check-ask.mjs` can run it. It looks for words in English, Sinhala and Tamil; it does not guess: a question with
// none of them gets no answer.

/** The series a question can name, by the indicator they are read from (see `api/ask.ts`). */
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

/** Longer phrases first within a series; the first series whose words are found takes them out of the question. */
const WORDS: [Measure, string[]][] = [
  ['food.potatoes_imported', ['imported potato', 'ආනයනික අල', 'ආනයනික අර්තාපල්', 'இறக்குமதி உருளைக்கிழங்கு']],
  ['food.potatoes_local', ['potato', 'අර්තාපල්', 'අල මිල', 'உருளைக்கிழங்கு']],
  ['food.onions_red_local', ['red onion', 'රතු ලූනු', 'சின்ன வெங்காயம்', 'சிவப்பு வெங்காயம்']],
  ['food.onions_imported', ['onion', 'ලූනු', 'வெங்காயம்']],
  ['food.carrots', ['carrot', 'කැරට්', 'கரட்']],
  ['food.beans', ['bean', 'බෝංචි', 'போஞ்சி']],
  ['food.tomatoes', ['tomato', 'තක්කාලි', 'தக்காளி']],
  ['food.cabbage', ['cabbage', 'ගෝවා', 'கோவா']],
  ['food.eggplants', ['brinjal', 'eggplant', 'aubergine', 'වම්බටු', 'கத்தரி']],
  ['food.chili_red_dry_raw', ['chilli', 'chili', 'මිරිස්', 'மிளகாய்']],
  ['food.lentils', ['lentil', 'dhal', 'dal', 'පරිප්පු', 'பருப்பு']],
  ['food.rice_white', ['rice', 'හාල්', 'සහල්', 'அரிசி']],
  ['food.bananas', ['banana', 'කෙසෙල්', 'வாழைப்பழ']],
  ['food.papaya', ['papaya', 'papaw', 'පැපොල්', 'பப்பாசி']],
  ['food.pineapples', ['pineapple', 'අන්නාසි', 'அன்னாசி']],
  ['food.fish_dry_sprats', ['sprat', 'dried fish', 'හාල්මැස්සන්', 'நெத்தலி']],
  ['food.fish_yellowfin_tuna', ['yellowfin', 'kelawalla', 'කෙලවල්ලා', 'கெலவல்லா']],
  ['food.fish_skipjack_tuna', ['fish', 'tuna', 'balaya', 'මාළු', 'බලයා', 'மீன்']],
  ['export.x_garments', ['garment', 'apparel', 'ඇඟලුම්', 'ஆடை']],
  ['export.x_tea', ['tea', 'තේ', 'தேயிலை']],
  ['export.x_spices', ['spice', 'cinnamon', 'කුළුබඩු', 'කුරුඳු', 'வாசனைத் திரவிய']],
  ['import.m_fuel', ['fuel', 'petrol', 'oil', 'ඉන්ධන', 'பெற்றோலிய', 'எரிபொருள்']],
  ['import.m_personal_vehicles', ['vehicle import', 'car import', 'vehicle', 'වාහන', 'வாகன']],
  ['export.total', ['export', 'අපනයන', 'ஏற்றுமதி']],
  ['import.total', ['import', 'ආනයන', 'இறக்குமதி']],
  ['earn.all', ['tourism earning', 'tourism income', 'tourist earning', 'සංචාරක ආදායම', 'சுற்றுலா வருமான']],
  ['visit.total', ['tourist', 'tourism', 'arrival', 'සංචාරක', 'சுற்றுலா']],
  ['remit.all', ['remittance', 'ප්‍රේෂණ', 'பணம் அனுப்ப', 'பணவனுப்ப']],
  ['fx.JPY', ['yen', 'යෙන්', 'யென்']],
  ['fx.INR', ['indian rupee', 'ඉන්දියානු රුපියල්', 'இந்திய ரூபா']],
  ['fx.USD', ['exchange rate', 'dollar', 'usd', 'rupee', 'ඩොලර්', 'විනිමය', 'டொலர்', 'டாலர்', 'நாணயமாற்று']],
  ['rate.tbill_3m', ['treasury bill', 't-bill', 'භාණ්ඩාගාර බිල්', 'திறைசேரி உண்டியல்']],
  ['rate.awnfdr', ['deposit rate', 'fixed deposit', 'savings rate', 'ස්ථාවර තැන්පත', 'நிலையான வைப்பு']],
  ['rate.awnlr', ['interest rate', 'loan rate', 'lending rate', 'interest', 'loan', 'පොලී', 'පොලිය', 'ණය', 'வட்டி', 'கடன்']],
  ['home.condominiums', ['apartment', 'condominium', 'condo', 'මහල් නිවාස', 'தொடர்மாடி']],
  ['home.lands', ['land price', 'land', 'ඉඩම්', 'காணி']],
  ['home.houses', ['house', 'home', 'property', 'නිවාස', 'ගෙවල්', 'නිවස', 'ගෙයක්', 'வீடு', 'வீட்டு']],
  ['cpi.07', ['transport', 'ප්‍රවාහන', 'போக்குவரத்து']],
  ['cpi.06', ['health cost', 'medical cost', 'සෞඛ්‍ය වියදම', 'மருத்துவச் செலவு']],
  ['cpi.10', ['education cost', 'school cost', 'අධ්‍යාපන වියදම', 'கல்விச் செலவு']],
  ['cpi.04', ['electricity', 'water bill', 'විදුලි', 'மின்சார']],
  ['cpi.food', ['food price', 'food inflation', 'food', 'ආහාර', 'உணவு']],
  ['cpi.total', ['inflation', 'cost of living', 'consumer price', 'general price', 'උද්ධමනය', 'ජීවන වියදම', 'பணவீக்க', 'வாழ்க்கைச் செலவு']],
]

/** Where a word stands in a question, or null. An English word has to start a word of the question, and a short one to be the
 * whole of it, or "price" would be about rice. Sinhala and Tamil words take endings, so a part of a word is enough. */
function spot(q: string, word: string): [at: number, length: number] | null {
  // an ending takes the place of the last vowel killer: ඩොලර් and ඩොලරය, டொலர் and டொலரின்
  const w = word.trim().replace(/[\u0DCA\u0BCD]$/, '')
  if (!/^[a-z]/.test(w)) return q.includes(w) ? [q.indexOf(w), w.length] : null
  const m = new RegExp(`(?<= )${w}${w.length <= 5 ? '(s|es|ing|al|ed)?(?= )' : '[a-z]*'}`).exec(q)
  return m && [m.index, m[0].length]
}
const has = (q: string, words: string[]) => words.some((w) => spot(q, w))
const RENT = ['rent', 'lease', 'කුලියට', 'කුලී', 'வாடகை']
const BUY = ['buy', 'own', 'purchase', 'මිලදී', 'ගන්නවද', 'வாங்க']
const BUSINESS = ['business', 'startup', 'start-up', 'start up', 'entrepreneur', 'ව්‍යාපාර', 'வணிக', 'தொழில் தொடங்க', 'வியாபார']
const AHEAD = ['2027', '2028', 'next year', 'future', 'will', 'forecast', 'expect', 'predict', 'going to', 'ඉදිරි', 'අනාගත', 'ලබන වසර', 'அடுத்த ஆண்டு', 'எதிர்கால', 'எதிர்வு']

export type Found = { topic: Exclude<Topic, 'compare'> } | { topic: 'compare'; a: Measure; b: Measure }

/** The answer that fits a question, or null when nothing in it is something we hold. */
export function find(question: string): Found | null {
  const q = ` ${question.toLowerCase().normalize('NFC').replace(/[?!.,;:"'()]/g, ' ').replace(/\s+/g, ' ')} `
  let rest = q
  const places = new Map<Measure, number>()
  for (const [m, words] of WORDS) {
    for (const w of [...words].sort((x, y) => y.length - x.length)) {
      for (let s = spot(rest, w); s; s = spot(rest, w)) {
        places.set(m, Math.min(places.get(m) ?? Infinity, s[0]))
        // the same length, so that the places of the other words stay true
        rest = rest.slice(0, s[0]) + '_'.repeat(s[1]) + rest.slice(s[0] + s[1])
      }
    }
  }
  // in the order the reader named them
  const all = [...places].sort(([, x], [, y]) => x - y).map(([m]) => m)
  // "tea exports" names tea, not all exports as well
  const named = all.filter((m) => !/^(export|import)\.total$/.test(m) || !all.some((x) => x !== m && x.startsWith(m.slice(0, 7))))
  const homes = named.some((m) => m.startsWith('home.'))
  if (has(q, RENT) && (homes || has(q, BUY))) return { topic: 'buy-or-rent' }
  if (has(q, BUSINESS) && named.length < 2) return { topic: 'business-ideas' }
  if (named.length >= 2) return { topic: 'compare', a: named[0], b: named[1] }
  if (named[0] === 'cpi.total' && has(q, AHEAD)) return { topic: 'inflation-2027' }
  if (homes && has(q, BUY)) return { topic: 'buy-or-rent' }
  if (named.length === 1) return { topic: 'compare', a: named[0], b: named[0] === 'cpi.total' ? 'fx.USD' : 'cpi.total' }
  return null
}
