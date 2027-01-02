// The tax on importing a passenger car (HS heading 87.03), free of React so that `scripts/check-vehicle-tax.mjs` can run it.
//
// Where each figure comes from is in SOURCES. When a new order is gazetted, change the figures here, EFFECTIVE and CHECKED,
// and the worked examples in the check script.

/** The day the rates below took effect, and the day they were last compared with the orders. */
export const EFFECTIVE = '2027-01-01'
export const CHECKED = '2027-01-02'

export const FUELS = ['petrol', 'hybrid', 'plugin', 'diesel', 'dieselHybrid', 'electric', 'generator'] as const
/** `hybrid` and `plugin` have a petrol engine. `generator` is an electric car whose petrol engine only makes electricity and that has no plug. */
export type Fuel = (typeof FUELS)[number]
/** The age decides the excise duty of cars driven by an electric motor only. */
export const AGES = ['one', 'three', 'older'] as const
export type Age = (typeof AGES)[number]

/** Up to this engine size in cm³ or motor power in kW, rupees for each cm³ or kW of the whole engine or motor. */
type Band = readonly [upTo: number, each: number]

const ENGINE: Record<Exclude<Fuel, 'electric' | 'generator'>, readonly Band[]> = {
  petrol: [[1000, 2450], [1300, 3850], [1500, 4450], [1600, 5150], [1800, 6400], [2000, 7700], [2500, 8450], [2750, 9650], [3000, 10850], [4000, 12050], [Infinity, 13300]],
  hybrid: [[1000, 0], [1300, 2750], [1500, 3450], [1600, 4800], [1800, 6300], [2000, 6900], [2500, 7250], [2750, 8450], [3000, 9650], [4000, 10850], [Infinity, 12050]],
  plugin: [[1000, 0], [1300, 2750], [1500, 3450], [1600, 4800], [1800, 6250], [2000, 6900], [2500, 7250], [2750, 8450], [3000, 9650], [4000, 10850], [Infinity, 12050]],
  diesel: [[1500, 5550], [1600, 6950], [1800, 8300], [2500, 9650], [2750, 10850], [3000, 12050], [4000, 13300], [Infinity, 14500]],
  dieselHybrid: [[1500, 4150], [1600, 5550], [1800, 6900], [2000, 8350], [2500, 8450], [2750, 9650], [3000, 10850], [4000, 12050], [Infinity, 13300]],
}
/** The least for a car in the first band: the order gives a sum for each car, with or without a rate by engine size beside it. */
const FLOOR: Partial<Record<Fuel, number>> = { petrol: 1_992_000, hybrid: 1_810_900, plugin: 1_810_900 }

const KW = [50, 100, 200, Infinity] as const
const MOTOR: Record<'electric' | 'generator', Record<Age, readonly number[]>> = {
  electric: { one: [18100, 24100, 36200, 96600], three: [36200, 36200, 60400, 132800], older: [48300, 72400, 108700, 144900] },
  generator: { one: [30770, 40970, 41630, 111090], three: [43440, 43440, 63420, 139440], older: [57960, 86880, 130440, 173880] },
}

/** Luxury tax: nothing up to `free` rupees of the car's value, then `rate` per cent of the rest. */
export const LUXURY: Record<Fuel, { free: number; rate: number }> = {
  petrol: { free: 5_000_000, rate: 100 },
  diesel: { free: 5_000_000, rate: 120 },
  hybrid: { free: 5_500_000, rate: 80 },
  plugin: { free: 5_500_000, rate: 80 },
  dieselHybrid: { free: 5_500_000, rate: 90 },
  electric: { free: 6_000_000, rate: 60 },
  generator: { free: 6_000_000, rate: 60 },
}

/** Per cent, except the levy for each car. `surcharge` is a share of the import duty. */
export type Rules = { duty: number; surcharge: number; exciseOnValue: number; vat: number; sscl: number; levy: number }
export const NOW: Rules = { duty: 30, surcharge: 0, exciseOnValue: 10, vat: 18, sscl: 2.5, levy: 15_000 }
/** 15 August to 31 December 2026: half as much duty again, and no excise duty on the value. The excise by engine or motor was the same. */
export const BEFORE: Rules = { ...NOW, surcharge: 50, exciseOnValue: 0 }

export const isMotor = (f: Fuel): f is 'electric' | 'generator' => f === 'electric' || f === 'generator'
/** What the calculator accepts: up to 300 cm³ is a quadricycle with a rate of its own. */
export const LIMITS = { cc: [301, 9000], kw: [1, 1500] } as const
export const inLimits = (fuel: Fuel, size: number) => {
  const [lo, hi] = isMotor(fuel) ? LIMITS.kw : LIMITS.cc
  return size >= lo && size <= hi
}

export type Step = { over: number; upTo: number; each: number; floor: number }
/** The steps of the excise duty for a kind of car, smallest engine or motor first. */
export function steps(fuel: Fuel, age: Age): Step[] {
  const bands: readonly Band[] = isMotor(fuel) ? KW.map((k, i) => [k, MOTOR[fuel][age][i]] as const) : ENGINE[fuel]
  return bands.map(([upTo, each], i) => ({ over: i ? bands[i - 1][0] : 0, upTo, each, floor: i ? 0 : (FLOOR[fuel] ?? 0) }))
}
export const stepAt = (fuel: Fuel, age: Age, size: number) => steps(fuel, age).findIndex((s) => size <= s.upTo)
/** The excise duty by engine size or motor power, the same whatever the car cost. */
export const fixedExcise = (fuel: Fuel, age: Age, size: number) => {
  const s = steps(fuel, age)[stepAt(fuel, age, size)]
  return Math.max(s.floor, s.each * size)
}

export type Car = { fuel: Fuel; age: Age; size: number; value: number }
export const LINES = ['duty', 'surcharge', 'exciseFixed', 'exciseValue', 'luxury', 'vat', 'sscl', 'levy'] as const
export type Line = (typeof LINES)[number]
export type Tax = { lines: Record<Line, number>; total: number }

/** Every tax on a car worth `value` rupees on arrival (price, insurance and freight), by the formulas of the Customs tariff guide. */
export function taxOn({ fuel, age, size, value }: Car, r: Rules = NOW): Tax {
  const duty = (value * r.duty) / 100
  const surcharge = (duty * r.surcharge) / 100
  const exciseFixed = fixedExcise(fuel, age, size)
  // the surcharge is no part of the value that excise duty is charged on, but it is part of the one for VAT and SSCL
  const exciseValue = ((value * 1.15 + duty) * r.exciseOnValue) / 100
  const base = value * 1.1 + duty + surcharge + exciseFixed + exciseValue
  const lines = {
    duty,
    surcharge,
    exciseFixed,
    exciseValue,
    luxury: (Math.max(0, value - LUXURY[fuel].free) * LUXURY[fuel].rate) / 100,
    vat: (base * r.vat) / 100,
    sscl: (base * r.sscl) / 100,
    levy: r.levy,
  }
  return { lines, total: LINES.reduce((a, k) => a + lines[k], 0) }
}

/** The biggest engine or motor of the step below, and how much less tax the same car would pay with it. Null on the first step. */
export function stepDown(car: Car): { size: number; saved: number } | null {
  const k = stepAt(car.fuel, car.age, car.size)
  if (k < 1) return null
  const size = steps(car.fuel, car.age)[k].over
  return { size, saved: taxOn(car).total - taxOn({ ...car, size }).total }
}

const gazette = (id: string) => `https://lanka-data-layer.prabhavalabs.com/v2/documents/gze-${id}/en.pdf`
/** The law behind each figure. */
export const SOURCES = [
  { id: 'excise', ref: '2521/43', date: '2026-12-31', url: 'https://www.treasury.gov.lk/api/file/81003c12-9777-4923-b93b-2e3ad09bdea8' },
  { id: 'duty', ref: '2497/06', date: '2026-07-14', url: gazette('2497-06') },
  { id: 'surcharge', ref: '2501/88', date: '2026-08-14', url: gazette('2501-88') },
  { id: 'luxury', ref: '2421/41', date: '2025-01-31', url: gazette('2421-41') },
  { id: 'luxuryElectric', ref: '2434/05', date: '2025-04-28', url: gazette('2434-05') },
  { id: 'guide', ref: null, date: null, url: 'https://www.customs.gov.lk/wp-content/uploads/current_Tariff/Preamble%20intergrated.pdf' },
] as const
