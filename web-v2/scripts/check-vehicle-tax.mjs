import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import ts from 'typescript'

// The vehicle tax rules without a browser: the steps of the orders and worked examples.
const js = ts.transpileModule(readFileSync(new URL('../src/features/vehicle-tax/model.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
}).outputText
const { agesOf, BEFORE, fixedExcise, fuelsOf, inLimits, kindOf, LINES, NOW, stepDown, steps, taxOn, VEHICLES } = await import('data:text/javascript;base64,' + Buffer.from(js).toString('base64'))

for (const vehicle of VEHICLES) {
  for (const fuel of fuelsOf(vehicle)) {
    for (const age of agesOf(vehicle, fuel).length ? agesOf(vehicle, fuel) : [undefined]) {
      const s = steps({ vehicle, fuel, age })
      assert.equal(s[0].over, 0)
      assert.equal(s.at(-1).upTo, Infinity)
      s.forEach((x, i) => assert.ok(x.upTo > x.over && (i === 0 || x.over === s[i - 1].upTo) && (x.each > 0 || x.floor > 0), `${vehicle} ${fuel} ${age} step ${i}`))
    }
  }
}
assert.deepEqual(agesOf('car', 'electric'), ['1', '1-3', '3+'])
assert.deepEqual(agesOf('threewheeler', 'electric'), ['1', '1-2', '2+'])
assert.deepEqual(agesOf('car', 'petrol'), [])

const car = (fuel, size, age) => fixedExcise({ vehicle: 'car', fuel, size, age })
// gazette 2521/43: a small petrol car pays Rs. 1,992,000 or Rs. 2,450 for each cc, whichever is more
assert.equal(car('petrol', 660), 1_992_000)
assert.equal(car('petrol', 1000), 2_450_000)
// the higher rate is charged on the whole engine from the first cc over the step
assert.equal(car('petrol', 1001), 1001 * 3850)
assert.equal(car('hybrid', 990), 1_810_900)
assert.equal(car('hybrid', 1496), 1496 * 3450)
assert.equal(car('plugin', 1797), 1797 * 6250)
assert.equal(car('diesel', 2998), 2998 * 12050)
assert.equal(car('electric', 50, '1'), 905_000)
assert.equal(car('electric', 150, '1-3'), 9_060_000)
assert.equal(car('generator', 201, '3+'), 201 * 173880)

// a 660 cc car worth Rs. 2,822,815 on arrival, by hand from the formulas of the Customs tariff guide
const small = { vehicle: 'car', fuel: 'petrol', size: 660, value: 2_822_815 }
const now = taxOn(small)
assert.equal(now.lines.duty.toFixed(2), '846844.50')
assert.equal(now.lines.surcharge, 0)
assert.equal(now.lines.exciseValue.toFixed(3), '409308.175') // the figure published for this car by tax advisers
assert.equal(now.lines.vat.toFixed(2), ((2_822_815 * 1.1 + 846_844.5 + 1_992_000 + 409_308.175) * 0.18).toFixed(2))
assert.equal((now.lines.sscl / now.lines.vat).toFixed(6), (2.5 / 18).toFixed(6))
assert.equal(now.lines.luxury, 0)
assert.equal(now.total, LINES.reduce((a, k) => a + now.lines[k], 0))
// the published difference between December 2026 and January 2027: Rs. 17,007 less
assert.equal(Math.round(taxOn(small, BEFORE).total - now.total), 17_007)
assert.equal(taxOn(small, BEFORE).lines.surcharge.toFixed(2), '423422.25')
assert.equal(NOW.surcharge, 0)

// luxury tax only on what is over the free amount
const luxury = (fuel, size, value) => taxOn({ vehicle: 'car', fuel, size, value, age: '1' }).lines.luxury
assert.equal(luxury('electric', 150, 6_000_000), 0)
assert.equal(luxury('electric', 150, 10_000_000), 2_400_000)
assert.equal(luxury('diesel', 2000, 7_000_000), 2_400_000)

// gazette 2418/43: a motorcycle pays no import duty, no excise on its value and no luxury tax, now as before
const bike = { vehicle: 'motorcycle', fuel: 'petrol', size: 125, age: '3', value: 400_000 }
assert.deepEqual(taxOn(bike).lines, { duty: 0, surcharge: 0, exciseFixed: 175_000, exciseValue: 0, luxury: 0, vat: 110_700, sscl: 15_375, levy: 2000 })
assert.equal(taxOn(bike).total, taxOn(bike, BEFORE).total)
assert.equal(fixedExcise({ ...bike, age: '3+' }), 362_200)
const tuk = { vehicle: 'threewheeler', fuel: 'petrol', size: 200, value: 1_000_000 }
assert.equal(taxOn(tuk).lines.duty + taxOn(tuk).lines.exciseFixed, 300_000 + 580_000)
assert.equal(taxOn(tuk).total, taxOn(tuk, BEFORE).total)
// a van or a pickup pays one sum whatever its engine, and the new excise duty on its value
const pickup = { vehicle: 'pickup', fuel: 'diesel', size: 0, age: '4', value: 8_000_000 }
assert.ok(inLimits(pickup))
assert.equal(taxOn(pickup).lines.exciseFixed, 6_036_300)
assert.equal(taxOn(pickup).lines.exciseValue, 1_160_000)
assert.equal(taxOn(pickup).lines.luxury, 0)
assert.equal(kindOf('lorry', 'diesel').levy, 0)

assert.equal(stepDown({ ...small, size: 900 }), null)
const over = { ...small, size: 1301 }
assert.equal(stepDown(over).size, 1300)
assert.equal(Math.round(stepDown(over).saved), Math.round((1301 * 4450 - 1300 * 3850) * 1.205))
assert.deepEqual([300, 301, 9000, 9001].map((size) => inLimits({ ...small, size })), [false, true, true, false])
assert.ok(!inLimits({ vehicle: 'car', fuel: 'electric', size: 0 }))
console.log('Vehicle tax checks passed for the steps, the worked examples and the change of January 2027')
