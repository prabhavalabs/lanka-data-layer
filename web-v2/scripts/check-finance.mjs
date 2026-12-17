import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import ts from 'typescript'

// Exercise the same pure row model as the rankings and drill-downs, without a browser or a database.
const file = new URL('../src/features/finances/rows.ts', import.meta.url)
const js = ts.transpileModule(readFileSync(file, 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
}).outputText
const { buildTable, nameOf } = await import('data:text/javascript;base64,' + Buffer.from(js).toString('base64'))

const year = 2026
const line = (dims, value) => ({ dims, pts: new Map([[year, { value, label: '102 Finance' }]]) })
const head = (type, value) => line({ head: '102', head_type: 'ministry', expenditure_type: type }, value)
const estimate = { lines: [
  head('recurrent', 2945884),
  head('capital', 202345),
  head('debt_amortization', 1877740),
  line({ head: 'total', head_type: 'total', expenditure_type: 'total' }, 8980000),
] }
const books = { estimate, revised: { lines: [head('capital', 0)] } }
const scoped = (sector, type) => buildTable(books, year, type, {
  sector, members: { estimate: { lines: [line({ head: '102', budget_sector: sector }, 1)] } },
})
const all = buildTable(books, year, 'total')
assert.equal(all.total.estimate, 8980000)
assert.equal(all.rows[0].estimate, 5025969)
assert.equal(all.rows[0].revised, 0)
assert.equal(all.rows[0].actual, undefined)
assert.equal(all.rows[0].rate, undefined)
assert.equal(scoped('public_debt_and_finance', 'total').total.estimate, 3148229)
assert.equal(scoped('debt_repayment', 'total').total.estimate, 1877740)
assert.equal(scoped('debt_repayment', 'capital').rows.length, 0)
assert.equal(scoped('public_debt_and_finance', 'debt_amortization').rows.length, 0)
assert.equal(scoped('public_debt_and_finance', 'capital').rows[0].revised, undefined)
assert.equal(nameOf('013° Human Rights Commission of Sri Lanka'), 'Human Rights Commission of Sri Lanka')
assert.equal(nameOf('312, Western Provincial Council'), 'Western Provincial Council')
console.log('Finance checks passed for sector membership, totals, labels and missing stages')
