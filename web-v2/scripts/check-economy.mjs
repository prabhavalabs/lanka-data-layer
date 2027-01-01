import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import ts from 'typescript'

// The Economy page's arithmetic, without a browser or a database.
const js = ts.transpileModule(readFileSync(new URL('../src/features/economy/model.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
}).outputText
const { ACTIVITIES, SECTORS, activityRows, yearSoFar, yearsToReach } = await import('data:text/javascript;base64,' + Buffer.from(js).toString('base64'))

// every activity the loader publishes is on the page, in one sector, and the other way round
const codes = [...readFileSync(new URL('../../registry/codelists/gdp_activity_detail.yaml', import.meta.url), 'utf8').matchAll(/code: (\w+), label: .*?(?:parent: (\w+))? \}/g)].map((m) => [m[1], m[2]])
for (const s of SECTORS) assert.deepEqual(codes.filter(([, parent]) => parent === s).map(([c]) => c), [...ACTIVITIES[s]], s)
assert.equal(SECTORS.reduce((n, s) => n + ACTIVITIES[s].length, 0), 49)

// GDP at constant prices, Rs million (Department of Census and Statistics, 15 December 2026)
const real = new Map(Object.entries({
  '2024-Q1': 3320127.4, '2024-Q2': 2771185.6, '2024-Q3': 3160740.9, '2024-Q4': 3256900.5,
  '2025-Q1': 3476663.9, '2025-Q2': 2908570.0, '2025-Q3': 3329200.9, '2025-Q4': 3414142.3,
  '2026-Q1': 3652503.1, '2026-Q2': 3029815.8, '2026-Q3': 3414446.4,
}))
const y = yearSoFar(real)
assert.equal(y.year, 2026)
assert.equal(y.done, 3)
assert.equal(y.growth.toFixed(2), '3.94')
assert.deepEqual([3.5, 4, 4.5, 5].map((t) => y.need(t).toFixed(1)), ['2.3', '4.2', '6.1', '8.0'])
// a complete year needs nothing more; a missing quarter gives no answer rather than a wrong one
const complete = new Map([...real].filter(([q]) => q < '2026'))
assert.equal(yearSoFar(complete), null, 'the year before last is not there')
for (const q of [1, 2, 3, 4]) complete.set(`2023-Q${q}`, 3000000)
assert.equal(yearSoFar(complete).need(5), null)
assert.equal(yearSoFar(new Map([...real].filter(([q]) => q !== '2025-Q2'))), null)
assert.equal(yearSoFar(new Map()), null)

// years until income per person reaches today's level elsewhere (IMF, October 2026)
const table = (to) => [2.6, 5, 7, 8].map((g) => yearsToReach(18246, to, g))
assert.deepEqual(table(27724), [17, 9, 7, 6])
assert.deepEqual(table(47453), [38, 20, 15, 13])
assert.deepEqual(table(75039), [56, 29, 21, 19])
assert.deepEqual(table(176927), [89, 47, 34, 30])
assert.equal(yearsToReach(100, 90, 2), 0)
assert.equal(yearsToReach(100, 110, 10), 1)
assert.equal(yearsToReach(100, 200, 0), null)

const rows = activityRows(
  new Map([['rice', new Map([['2026-Q3', -9.8]])], ['construction', new Map([['2026-Q3', 8.5]])], ['gdp', new Map([['2026-Q3', 2.6]])]]),
  new Map([['rice', new Map([['2026-Q3', 5]])], ['gdp', new Map([['2026-Q3', 200]])]]),
  '2026-Q3', 'all',
)
assert.deepEqual(rows.map((r) => [r.id, r.share]), [['construction', undefined], ['rice', 2.5]])
console.log('Economy checks passed for the activity list, the year so far and the years to catch up')
