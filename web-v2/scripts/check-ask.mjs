import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import ts from 'typescript'

// The Ask page's reasoning and its reading of questions, without a browser or a database.
const load = async (file) => {
  const js = ts.transpileModule(readFileSync(new URL(`../src/features/ask/${file}`, import.meta.url), 'utf8'), { compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 } }).outputText
  return import('data:text/javascript;base64,' + Buffer.from(js).toString('base64'))
}
const { carryOn, evenRent, FIELDS, instalment, lastYear, onYear, paceFor, paceNow, pearson, rankFields, relate, yearlyPace, yearOf, yearsToWin } = await load('model.ts')
const { find, isMeasure, MEASURES, SOURCES } = await load('questions.ts')

const months = (n, from = 2020) => Array.from({ length: n }, (_, k) => `${from + Math.floor(k / 12)}-${String((k % 12) + 1).padStart(2, '0')}`)
const line = (n, f) => new Map(months(n).map((p, k) => [p, f(k)]))

// yearly changes: per cent for amounts, points for rates; a missing month leaves a gap
assert.deepEqual([...onYear(new Map([['2025-01', 100], ['2026-01', 109], ['2026-02', 120]]))], [['2026-01', 9.000000000000007]])
assert.equal(onYear(new Map([['2025-01', 10.5], ['2026-01', 12.8]]), true).get('2026-01').toFixed(1), '2.3')

// a correlation, by hand: 1, 2, 3, 4 against 2, 1, 4, 3 is 0.6
assert.equal(pearson([1, 2, 3, 4], [2, 1, 4, 3]).toFixed(3), '0.600')
assert.equal(pearson([1, 1, 1], [1, 2, 3]), null)
// independent noise (a fixed recipe) is no link; the same plus a little noise is a strong one, and so is its mirror image
let seed = 7
const noise = () => (seed = (seed * 16807) % 2147483647) / 2147483647 - 0.5
const x = line(60, noise)
const same = new Map([...x].map(([p, v]) => [p, v + noise() * 0.3]))
assert.equal(relate(x, line(60, noise)).strength, 'none')
assert.equal(relate(x, same).strength, 'strong')
assert.ok(relate(x, new Map([...same].map(([p, v]) => [p, -v]))).r < -0.9)
assert.equal(relate(x, line(17, noise)), null, 'seventeen months are too few')
// two slow waves look alike for a while: they are worth far fewer months than they have, and the doubt is wider for it
const [w1, w2] = [line(48, (k) => Math.sin(k / 7)), line(48, (k) => Math.sin(k / 7 + 1.2))]
assert.ok(relate(w1, w2).worth < 12)
assert.ok(relate(w1, w2).hi - relate(w1, w2).lo > relate(x, same).hi - relate(x, same).lo)

// inflation: a steady 0.5 % a month is 6.17 % a year, and the pace found for a target brings it about
const index = new Map(months(36, 2024).map((p, k) => [p, 100 * 1.005 ** k]))
assert.equal(paceNow(index).toFixed(4), '0.5000')
const ahead = onYear(carryOn(index, 0.5, 12))
assert.equal(yearOf(ahead, '2027').toFixed(2), '6.17')
assert.equal(yearOf(onYear(index), '2027'), null)
assert.equal(yearOf(onYear(carryOn(index, paceFor(index, '2027', 3), 12)), '2027').toFixed(3), '3.000')

// buy or rent: with no loan, no costs and no growth, owning costs the interest the money would have earned
const plain = { price: 12_000_000, rent: 0, deposit: 100, loanRate: 10, term: 20, growth: 0, rentGrowth: 0, savings: 12, fees: 0, upkeep: 0 }
assert.equal(Math.round(evenRent(plain, 1)), 120_000)
assert.equal(Math.round(evenRent(plain, 12)), 120_000)
// a loan at the rate savings earn changes nothing; a dearer one makes owning dearer, and faster growth makes it cheaper
assert.equal(Math.round(evenRent({ ...plain, deposit: 20, loanRate: 12 }, 7)), 120_000)
assert.ok(evenRent({ ...plain, deposit: 20, loanRate: 15 }, 7) > 120_000)
assert.ok(evenRent({ ...plain, growth: 5 }, 7) < 120_000)
assert.equal(Math.round(instalment(1_000_000, 12, 20)), 11_011)
const real = { price: 30_000_000, rent: 180_000, deposit: 25, loanRate: 12.8, term: 20, growth: 6.1, rentGrowth: 5, savings: 8.3, fees: 5, upkeep: 1 }
const win = yearsToWin(real)
assert.ok(evenRent(real, win) <= real.rent && evenRent(real, win - 1) > real.rent)
assert.equal(yearsToWin({ ...real, rent: 50_000 }), null)
assert.equal(yearlyPace(new Map([...line(25, (k) => 100 * 1.1 ** (k / 12))])).pace.toFixed(6), '10.000000')
assert.equal(yearlyPace(line(5, () => 1)), null)

// the ranking: the best in everything comes first, whatever matters most; a field without figures is left out
const q = Array.from({ length: 12 }, (_, k) => `${2024 + Math.floor(k / 4)}-Q${(k % 4) + 1}`)
const flat = (v) => new Map(q.map((p) => [p, v]))
const growth = new Map([['gdp', flat(4)], ...FIELDS.slice(0, 6).map((f, i) => [f, flat(i - 2)])])
for (const aim of ['balanced', 'fast', 'steady']) {
  const r = rankFields(growth, new Map([['gdp', flat(100)], [FIELDS[5], flat(2)]]), aim)
  assert.equal(r.length, 6)
  assert.equal(r[0].field, FIELDS[5])
  assert.equal(r[0].share, 2)
  assert.ok(r[0].score > r[5].score)
}
assert.deepEqual(rankFields(new Map(), new Map(), 'fast'), [])
assert.equal(lastYear(line(24, (k) => (k < 12 ? 10 : 11))).toFixed(6), '10.000000')
assert.equal(lastYear(line(20, () => 1)), null)

// what a question is about
const to = (text) => { const f = find(text); return f && (f.topic === 'compare' ? `${f.a} ~ ${f.b}` : f.topic) }
for (const [text, want] of [
  ['Is it a good idea to buy a house in Colombo or rent a house in Colombo?', 'buy-or-rent'],
  ['Should I rent or buy an apartment', 'buy-or-rent'],
  ['What are the top five business ideas that I can start in Sri Lanka in 2027?', 'business-ideas'],
  ['What will happen to the inflation in 2027?', 'inflation-2027'],
  ['Can you give me past inflation data along with the correlation with the price of potatoes?', 'cpi.total ~ food.potatoes_local'],
  ['Do potato prices move with inflation?', 'food.potatoes_local ~ cpi.total'],
  ['Does the dollar rate push up food prices?', 'fx.USD ~ cpi.food'],
  ['Do land prices follow interest rates?', 'home.lands ~ rate.awnlr'],
  ['tea exports and the exchange rate', 'export.x_tea ~ fx.USD'],
  ['price of big onions', 'food.onions_imported ~ cpi.total'],
  ['inflation', 'cpi.total ~ fx.USD'],
  ['කොළඹ නිවසක් මිලදී ගන්නවද කුලියට ගන්නවද?', 'buy-or-rent'],
  ['2027 උද්ධමනය කුමක් වේවිද?', 'inflation-2027'],
  ['பணவீக்கமும் உருளைக்கிழங்கு விலையும்', 'cpi.total ~ food.potatoes_local'],
  ['rice and fish prices', 'food.rice_white ~ food.fish_skipjack_tuna'],
  ['Is the current economic downturn over?', null],
  ['Who won the cricket match?', null],
  ['', null],
]) assert.equal(to(text), want, text)
assert.equal(new Set(MEASURES).size, Object.values(SOURCES).flat().length)
assert.ok(isMeasure('fx.USD') && !isMeasure('fx.EUR') && !isMeasure(null))

// every question the page offers finds its answer, in every language
for (const lang of ['en', 'si', 'ta']) {
  const js = ts.transpileModule(readFileSync(new URL(`../src/i18n/locales/${lang}/ask.ts`, import.meta.url), 'utf8'), { compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 } }).outputText
  const { example } = (await import('data:text/javascript;base64,' + Buffer.from(js).toString('base64'))).default
  assert.deepEqual([example.buy, example.business, example.inflation].map(to), ['buy-or-rent', 'business-ideas', 'inflation-2027'], lang)
  const pair = (text) => to(text)?.split(' ~ ').sort()
  assert.deepEqual([example.potato, example.dollar, example.land].map(pair), [['cpi.total', 'food.potatoes_local'], ['cpi.food', 'fx.USD'], ['home.lands', 'rate.awnlr']], lang)
}
console.log('Ask checks passed for the correlation, the inflation path, buying and renting, the ranking and the questions')
