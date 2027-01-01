import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import ts from 'typescript'

// The Homes page's arithmetic, without a browser or a database.
const js = ts.transpileModule(readFileSync(new URL('../src/features/homes/model.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
}).outputText
const { change, classIn, commonStart, costOf, homeInReach, loanFor, newest, payment, rebase, yearMean } = await import('data:text/javascript;base64,' + Buffer.from(js).toString('base64'))

// a loan of 1,000,000 at 12 % over 20 years: 11,010.86 a month (1 % a month, 240 payments)
assert.equal(payment(1_000_000, 12, 20).toFixed(2), '11010.86')
assert.equal(payment(1_200_000, 0, 10), 10_000)
// paying it month by month really clears it
let left = 1_000_000
const monthly = payment(left, 12.8, 15)
for (let k = 0; k < 180; k++) left = left * (1 + 12.8 / 1200) - monthly
assert.ok(Math.abs(left) < 0.01, `${left} left`)
assert.equal(Math.round(loanFor(payment(5_000_000, 11.3, 17), 11.3, 17)), 5_000_000)

const plan = { price: 15_000_000, deposit: 25, rate: 12, years: 20, share: 30, earners: 2 }
const c = costOf(plan)
assert.equal(c.loan, 11_250_000)
assert.equal(Math.round(c.monthly), 123_872)
assert.equal(Math.round(c.pay), 412_907)
assert.equal(Math.round(c.interest), 18_479_326)
// the two halves agree: the home that the needed pay can carry is the home itself
assert.equal(Math.round(homeInReach(c.pay / 2, plan)), 15_000_000)
assert.ok(homeInReach(67_000, plan) > homeInReach(67_000, { ...plan, rate: 15 }), 'a higher rate buys less')

const year = new Map(Array.from({ length: 12 }, (_, k) => [`2025-${String(k + 1).padStart(2, '0')}`, 100 + k]))
assert.equal(yearMean(year, '2025'), 105.5)
year.delete('2025-07')
assert.equal(yearMean(year, '2025'), null, 'eleven months are not a year')
assert.equal(yearMean(undefined, '2025'), null)

const line = new Map([['2026-06', 219.4], ['2025-06', 194.9], ['2022-10', 158.9]])
assert.deepEqual(newest(line), { period: '2026-06', value: 219.4, before: 194.9 })
assert.deepEqual(newest(new Map([['2026-H1', 284.9], ['2025-H1', 266.9]])), { period: '2026-H1', value: 284.9, before: 266.9 })
assert.equal(newest(new Map()), null)
assert.equal(change(219.4, 194.9).toFixed(1), '12.6')
assert.equal(change(1, undefined), null)

const cpi = new Map([['2022-01', 100], ['2022-10', 160], ['2026-06', 200]])
assert.equal(commonStart([line, cpi]), '2022-10')
assert.equal(commonStart([line, undefined]), null)
assert.deepEqual(rebase(cpi, '2022-10'), [['2022-10', 100], ['2026-06', 125]])
assert.deepEqual(rebase(cpi, '2022-11'), [])

assert.deepEqual([0, 1, 5, 9.99, 10].map((v) => classIn(v, 0, 10, 5)), [0, 0, 2, 4, 4])
assert.equal(classIn(3, 3, 3, 5), 0)
console.log('Homes checks passed for the loan, the home within reach, the yearly mean and the price indices')
