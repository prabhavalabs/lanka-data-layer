// The tax on importing a vehicle, free of React so that `scripts/check-vehicle-tax.mjs` can run it.
//
// Where each figure comes from is in SOURCES. When a new order is gazetted, change the figures here, EFFECTIVE and CHECKED,
// and the worked examples in the check script. The Telegram alerts read CHECKED: an order newer than it is reported until it moves.

/** The day the rates below took effect, and the day they were last compared with the orders. */
export const EFFECTIVE = '2027-01-01'
export const CHECKED = '2027-01-02'

export const VEHICLES = ['car', 'motorcycle', 'threewheeler', 'passengerVan', 'cargoVan', 'pickup', 'lorry'] as const
export type Vehicle = (typeof VEHICLES)[number]
/** `hybrid` and `plugin` have a petrol engine. `generator` is an electric car whose petrol engine only makes electricity and that has no plug. */
export type Fuel = 'petrol' | 'hybrid' | 'plugin' | 'diesel' | 'dieselHybrid' | 'electric' | 'generator'
/** Ages as the orders divide them: `1` is up to one year, `1-3` over one and up to three, `3+` over three. */
export type Age = '1' | '1-2' | '2+' | '1-3' | '3' | '3+' | '4' | '4+' | '5' | '5+'
/** What the excise duty is counted by: the engine, the motor, or nothing (a sum for each vehicle). */
export type Measure = 'cc' | 'kw' | 'each'

/** Up to this size, rupees for each cm³ or kW of the whole engine or motor, and the least for one vehicle. */
type Band = readonly [upTo: number, each: number, floor?: number]
type Kind = {
  measure: Measure
  /** The excise duty by age; a single entry without an age when the age makes no difference. */
  excise: Partial<Record<Age, readonly Band[]>> | readonly Band[]
  /** Per cent of the value. */
  duty: number
  /** Whether the order of January 2027 charges excise on the value too. The same vehicles paid the surcharge until December 2026. */
  onValue: boolean
  /** Luxury tax: nothing up to `free` rupees of the value, then `rate` per cent of the rest. */
  luxury?: { free: number; rate: number }
  /** The vehicle entitlement levy. */
  levy: number
}

const sum = (rs: number): readonly Band[] => [[Infinity, 0, rs]]
const KW = [50, 100, 200, Infinity] as const
const byKw = (...each: number[]): readonly Band[] => KW.map((k, i) => [k, each[i]] as const)
const car = (free: number, rate: number) => ({ duty: 30, onValue: true, luxury: { free, rate }, levy: 15_000 })
/** Vehicles for goods and vans: a sum for each, more for an older one. */
const goods = (age: '4' | '5', young: number, old: number, levy: number): Kind => ({ measure: 'each', excise: { [age]: sum(young), [`${age}+`]: sum(old) }, duty: 30, onValue: true, levy })
const perCc = (each: number, levy: number): Kind => ({ measure: 'cc', excise: [[Infinity, each]], duty: 30, onValue: true, levy })

const KINDS: Record<Vehicle, Partial<Record<Fuel, Kind>>> = {
  // heading 87.03
  car: {
    petrol: { measure: 'cc', excise: [[1000, 2450, 1_992_000], [1300, 3850], [1500, 4450], [1600, 5150], [1800, 6400], [2000, 7700], [2500, 8450], [2750, 9650], [3000, 10850], [4000, 12050], [Infinity, 13300]], ...car(5_000_000, 100) },
    hybrid: { measure: 'cc', excise: [[1000, 0, 1_810_900], [1300, 2750], [1500, 3450], [1600, 4800], [1800, 6300], [2000, 6900], [2500, 7250], [2750, 8450], [3000, 9650], [4000, 10850], [Infinity, 12050]], ...car(5_500_000, 80) },
    plugin: { measure: 'cc', excise: [[1000, 0, 1_810_900], [1300, 2750], [1500, 3450], [1600, 4800], [1800, 6250], [2000, 6900], [2500, 7250], [2750, 8450], [3000, 9650], [4000, 10850], [Infinity, 12050]], ...car(5_500_000, 80) },
    diesel: { measure: 'cc', excise: [[1500, 5550], [1600, 6950], [1800, 8300], [2500, 9650], [2750, 10850], [3000, 12050], [4000, 13300], [Infinity, 14500]], ...car(5_000_000, 120) },
    dieselHybrid: { measure: 'cc', excise: [[1500, 4150], [1600, 5550], [1800, 6900], [2000, 8350], [2500, 8450], [2750, 9650], [3000, 10850], [4000, 12050], [Infinity, 13300]], ...car(5_500_000, 90) },
    electric: { measure: 'kw', excise: { '1': byKw(18100, 24100, 36200, 96600), '1-3': byKw(36200, 36200, 60400, 132800), '3+': byKw(48300, 72400, 108700, 144900) }, ...car(6_000_000, 60) },
    generator: { measure: 'kw', excise: { '1': byKw(30770, 40970, 41630, 111090), '1-3': byKw(43440, 43440, 63420, 139440), '3+': byKw(57960, 86880, 130440, 173880) }, ...car(6_000_000, 60) },
  },
  // heading 87.11: no import duty, and not in the order of January 2027
  motorcycle: {
    petrol: {
      measure: 'cc',
      excise: {
        '3': [[50, 700], [200, 1400], [350, 2050], [500, 2750], [1000, 3500], [Infinity, 4200]],
        '3+': [[50, 0, 120_750], [200, 0, 362_200], [250, 0, 603_650], [350, 0, 965_800], [500, 0, 1_810_900], [800, 0, 3_018_150], [1000, 0, 3_621_800], [Infinity, 0, 4_829_050]],
      },
      duty: 0, onValue: false, levy: 2000,
    },
    electric: { measure: 'kw', excise: { '3': [[Infinity, 9050]], '3+': [[Infinity, 18100]] }, duty: 0, onValue: false, levy: 2000 },
  },
  // auto-trishaws in heading 87.03, not in the order of January 2027
  threewheeler: {
    petrol: { measure: 'cc', excise: [[Infinity, 2900]], duty: 30, onValue: false, levy: 2000 },
    diesel: { measure: 'cc', excise: [[Infinity, 1750]], duty: 30, onValue: false, levy: 2000 },
    electric: { measure: 'kw', excise: { '1': [[Infinity, 18100]], '1-2': [[Infinity, 24100]], '2+': [[Infinity, 36200]] }, duty: 30, onValue: false, levy: 2000 },
  },
  // heading 87.02, 13 to 24 seats
  passengerVan: { diesel: goods('5', 5_432_650, 7_243_550, 15_000), petrol: perCc(2100, 15_000) },
  // heading 87.04, up to 5 tonnes with its load: a van without a separate cab; a pickup with the engine in front of the cab;
  // a lorry with the driver over the engine, three seats, carrying less than 2 tonnes
  cargoVan: { diesel: goods('4', 5_432_650, 7_243_550, 15_000), petrol: perCc(2100, 15_000) },
  pickup: { diesel: goods('4', 6_036_300, 7_243_550, 15_000), petrol: goods('4', 6_036_300, 7_243_550, 15_000) },
  lorry: { diesel: goods('4', 724_350, 1_207_250, 0), petrol: goods('4', 724_350, 1_207_250, 0) },
}

export const fuelsOf = (v: Vehicle) => Object.keys(KINDS[v]) as Fuel[]
export const kindOf = (v: Vehicle, f: Fuel): Kind => {
  const k = KINDS[v][f]
  if (!k) throw new Error(`no ${f} ${v}`)
  return k
}
/** The ages that change the excise duty of this kind of vehicle; empty when none does. */
export const agesOf = (v: Vehicle, f: Fuel): Age[] => {
  const { excise } = kindOf(v, f)
  return Array.isArray(excise) ? [] : (Object.keys(excise).sort((a, b) => parseFloat(a) - parseFloat(b) || a.length - b.length) as Age[])
}

/** Per cent. `surcharge` is a share of the import duty. */
export type Rules = { surcharge: number; exciseOnValue: number; vat: number; sscl: number }
export const NOW: Rules = { surcharge: 0, exciseOnValue: 10, vat: 18, sscl: 2.5 }
/** 15 August to 31 December 2026: half as much duty again, and no excise duty on the value. The excise by engine or motor was the same. */
export const BEFORE: Rules = { ...NOW, surcharge: 50, exciseOnValue: 0 }

/** What the calculator accepts. A car of up to 300 cm³ is a quadricycle with a rate of its own. */
export const limitsOf = (v: Vehicle, f: Fuel): readonly [number, number] => (kindOf(v, f).measure === 'kw' ? [1, 1500] : v === 'car' ? [301, 9000] : [20, 9000])

export type Model = { vehicle: Vehicle; fuel: Fuel; age?: Age; size: number }
export const inLimits = ({ vehicle, fuel, size }: Model) => {
  const [lo, hi] = limitsOf(vehicle, fuel)
  return kindOf(vehicle, fuel).measure === 'each' || (size >= lo && size <= hi)
}

export type Step = { over: number; upTo: number; each: number; floor: number }
/** The steps of the excise duty for a kind of vehicle, smallest engine or motor first. */
export function steps({ vehicle, fuel, age }: Omit<Model, 'size'>): Step[] {
  const { excise } = kindOf(vehicle, fuel)
  const ages = agesOf(vehicle, fuel)
  const bands: readonly Band[] = Array.isArray(excise) ? excise : ((excise as Record<string, readonly Band[]>)[age && ages.includes(age) ? age : ages[0]])
  return bands.map(([upTo, each, floor = 0], i) => ({ over: i ? bands[i - 1][0] : 0, upTo, each, floor }))
}
export const stepAt = (m: Model) => steps(m).findIndex((s) => m.size <= s.upTo)
/** The excise duty by engine size or motor power, the same whatever the vehicle cost. */
export const fixedExcise = (m: Model) => {
  const s = steps(m)[stepAt(m)]
  return Math.max(s.floor, s.each * m.size)
}

export type Priced = Model & { value: number }
export const LINES = ['duty', 'surcharge', 'exciseFixed', 'exciseValue', 'luxury', 'vat', 'sscl', 'levy'] as const
export type Line = (typeof LINES)[number]
export type Tax = { lines: Record<Line, number>; total: number }

/** Every tax on a vehicle worth `value` rupees on arrival (price, insurance and freight), by the formulas of the Customs tariff guide. */
export function taxOn(m: Priced, r: Rules = NOW): Tax {
  const k = kindOf(m.vehicle, m.fuel)
  const duty = (m.value * k.duty) / 100
  const surcharge = k.onValue ? (duty * r.surcharge) / 100 : 0
  const exciseFixed = fixedExcise(m)
  // the surcharge is no part of the value that excise duty is charged on, but it is part of the one for VAT and SSCL
  const exciseValue = k.onValue ? ((m.value * 1.15 + duty) * r.exciseOnValue) / 100 : 0
  const base = m.value * 1.1 + duty + surcharge + exciseFixed + exciseValue
  const lines = {
    duty,
    surcharge,
    exciseFixed,
    exciseValue,
    luxury: k.luxury ? (Math.max(0, m.value - k.luxury.free) * k.luxury.rate) / 100 : 0,
    vat: (base * r.vat) / 100,
    sscl: (base * r.sscl) / 100,
    levy: k.levy,
  }
  return { lines, total: LINES.reduce((a, x) => a + lines[x], 0) }
}

/** The biggest engine or motor of the step below, and how much less tax the same vehicle would pay with it. Null on the first step. */
export function stepDown(m: Priced): { size: number; saved: number } | null {
  const k = stepAt(m)
  if (k < 1) return null
  const size = steps(m)[k].over
  return { size, saved: taxOn(m).total - taxOn({ ...m, size }).total }
}

const gazette = (id: string) => `https://lanka-data-layer.prabhavalabs.com/v2/documents/gze-${id}/en.pdf`
/** The law behind each figure. */
export const SOURCES = [
  { id: 'excise', ref: '2521/43', date: '2026-12-31', url: 'https://www.treasury.gov.lk/api/file/81003c12-9777-4923-b93b-2e3ad09bdea8' },
  { id: 'exciseOther', ref: '2418/43', date: '2025-01-10', url: gazette('2418-43') },
  { id: 'duty', ref: '2497/06', date: '2026-07-14', url: gazette('2497-06') },
  { id: 'surcharge', ref: '2501/88', date: '2026-08-14', url: gazette('2501-88') },
  { id: 'luxury', ref: '2421/41', date: '2025-01-31', url: gazette('2421-41') },
  { id: 'luxuryElectric', ref: '2434/05', date: '2025-04-28', url: gazette('2434-05') },
  { id: 'guide', ref: null, date: null, url: 'https://www.customs.gov.lk/wp-content/uploads/current_Tariff/Preamble%20intergrated.pdf' },
] as const
