import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import ts from 'typescript'

// The vehicle tax rules without a browser: the steps of the orders and worked examples.
const js = ts.transpileModule(readFileSync(new URL('../src/features/vehicle-tax/model.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
}).outputText
const { AGES, BEFORE, FUELS, fixedExcise, inLimits, LINES, NOW, stepDown, steps, taxOn } = await import('data:text/javascript;base64,' + Buffer.from(js).toString('base64'))

for (const fuel of FUELS) {
  for (const age of AGES) {
    const s = steps(fuel, age)
    assert.equal(s[0].over, 0)
    assert.equal(s.at(-1).upTo, Infinity)
    s.forEach((x, i) => assert.ok(x.upTo > x.over && (i === 0 || x.over === s[i - 1].upTo) && (x.each > 0 || x.floor > 0), `${fuel} ${age} step ${i}`))
  }
}

// gazette 2521/43: a small petrol car pays Rs. 1,992,000 or Rs. 2,450 for each cc, whichever is more
assert.equal(fixedExcise('petrol', 'one', 660), 1_992_000)
assert.equal(fixedExcise('petrol', 'one', 1000), 2_450_000)
// the higher rate is charged on the whole engine from the first cc over the step
assert.equal(fixedExcise('petrol', 'one', 1001), 1001 * 3850)
assert.equal(fixedExcise('hybrid', 'older', 990), 1_810_900)
assert.equal(fixedExcise('hybrid', 'one', 1496), 1496 * 3450)
assert.equal(fixedExcise('plugin', 'one', 1797), 1797 * 6250)
assert.equal(fixedExcise('diesel', 'one', 2998), 2998 * 12050)
assert.equal(fixedExcise('electric', 'one', 50), 905_000)
assert.equal(fixedExcise('electric', 'three', 150), 9_060_000)
assert.equal(fixedExcise('generator', 'older', 201), 201 * 173880)

// a 660 cc car worth Rs. 2,822,815 on arrival, by hand from the formulas of the Customs tariff guide
const small = { fuel: 'petrol', age: 'three', size: 660, value: 2_822_815 }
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
assert.equal(taxOn({ fuel: 'electric', age: 'one', size: 150, value: 6_000_000 }).lines.luxury, 0)
assert.equal(taxOn({ fuel: 'electric', age: 'one', size: 150, value: 10_000_000 }).lines.luxury, 2_400_000)
assert.equal(taxOn({ fuel: 'diesel', age: 'one', size: 2000, value: 7_000_000 }).lines.luxury, 2_400_000)

assert.equal(stepDown({ ...small, size: 900 }), null)
const over = { ...small, size: 1301 }
assert.equal(stepDown(over).size, 1300)
assert.equal(Math.round(stepDown(over).saved), Math.round((1301 * 4450 - 1300 * 3850) * 1.205))
assert.deepEqual([300, 301, 9000, 9001].map((v) => inLimits('petrol', v)), [false, true, true, false])
assert.ok(inLimits('electric', 50) && !inLimits('electric', 0))
console.log('Vehicle tax checks passed for the steps, the worked examples and the change of January 2027')
