// Fails (exit 1) when a translation key is missing or extra in si/ta, a value is empty, placeholders differ from English,
// a key is not used anywhere in src/, or a `t('key', { … })` call does not pass a value for every `{{placeholder}}` of
// its string (`count` alone does not fill `{{n}}`). Run by `pnpm test` (and so by `pnpm -r test`). `--count` prints key counts only.
import { readdirSync, readFileSync, statSync } from 'node:fs'
import { dirname, join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'
import ts from 'typescript'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const src = join(root, 'src')
const LANGS = ['en', 'si', 'ta']

async function loadLocale(lang) {
  const dir = join(src, 'i18n/locales', lang)
  const out = {}
  for (const f of readdirSync(dir)) {
    if (!f.endsWith('.ts') || f === 'index.ts') continue
    const js = ts.transpileModule(readFileSync(join(dir, f), 'utf8'), { compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 } }).outputText
    out[f.slice(0, -3)] = (await import(`data:text/javascript;base64,${Buffer.from(js).toString('base64')}`)).default
  }
  return out
}

/** { 'ns:a.b': value } for every leaf. Arrays are leaves. */
function flatten(res) {
  const out = new Map()
  const walk = (ns, prefix, v) => {
    if (v && typeof v === 'object' && !Array.isArray(v)) for (const [k, x] of Object.entries(v)) walk(ns, prefix ? `${prefix}.${k}` : k, x)
    else out.set(`${ns}:${prefix}`, v)
  }
  for (const [ns, tree] of Object.entries(res)) walk(ns, '', tree)
  return out
}

const placeholders = (s) => (typeof s === 'string' ? [...s.matchAll(/\{\{\s*([\w.]+)[^}]*\}\}/g)].map((m) => m[1]).sort().join(',') : '')
const base = (key) => key.replace(/_(zero|one|two|few|many|other)$/, '')

function sourceFiles(dir, acc = []) {
  for (const f of readdirSync(dir)) {
    const p = join(dir, f)
    if (statSync(p).isDirectory()) {
      if (p.includes('/i18n/locales') || p.includes('/vendor') || p.includes('/data')) continue
      sourceFiles(p, acc)
    } else if (/\.(tsx?|mjs)$/.test(f) && !f.endsWith('.d.ts') && !f.includes('.test.')) acc.push(p)
  }
  return acc
}

const locales = Object.fromEntries(await Promise.all(LANGS.map(async (l) => [l, flatten(await loadLocale(l))])))
if (process.argv.includes('--count')) {
  for (const l of LANGS) console.log(`${l}: ${locales[l].size} keys`)
  process.exit(0)
}

const problems = []
const en = locales.en
for (const lang of ['si', 'ta']) {
  const have = locales[lang]
  for (const [k, v] of en) {
    if (!have.has(k)) problems.push(`${lang}: missing ${k}`)
    else {
      const x = have.get(k)
      if (Array.isArray(v) ? !Array.isArray(x) || x.length !== v.length : typeof x !== 'string' || (x.trim() === '' && v !== '')) problems.push(`${lang}: bad value for ${k}`)
      else if (typeof v === 'string' && placeholders(v) !== placeholders(x)) problems.push(`${lang}: placeholders of ${k} differ from English ({{${placeholders(v)}}} vs {{${placeholders(x)}}})`)
    }
  }
  for (const k of have.keys()) if (!en.has(k)) problems.push(`${lang}: ${k} does not exist in English`)
}

// unused keys: every string literal in src is a candidate; template literals count by their static prefix; `i18n-used: ns:prefix.` comments cover the rest
const literals = new Set()
const prefixes = new Set()
for (const f of sourceFiles(src)) {
  const text = readFileSync(f, 'utf8')
  for (const m of text.matchAll(/(['"])((?:\\.|(?!\1)[^\\\n])*)\1/g)) literals.add(m[2])
  for (const m of text.matchAll(/`([^`]*)`/g)) {
    const i = m[1].indexOf('${')
    if (i === -1) literals.add(m[1])
    else if (i >= 3) prefixes.add(m[1].slice(0, i))
  }
  for (const m of text.matchAll(/i18n-used:\s*(\S+)/g)) prefixes.add(m[1])
}
const used = (key) => {
  const [ns, path] = key.split(':')
  const k = base(path)
  const full = `${ns}:${k}`
  if (literals.has(k) || literals.has(full)) return true
  for (const p of prefixes) if (k.startsWith(p) || full.startsWith(p)) return true
  return false
}
// `common:*` is the shared vocabulary for future pages: it may be unused until a page needs it
for (const k of en.keys()) if (!k.startsWith('common:') && !used(k)) problems.push(`unused key ${k} (not referenced in src/; delete it or reference it)`)

// interpolation: a literal `t('ns:key', { a, b })` (or `<Trans i18nKey="key" values={{ a }} />`) must name every {{placeholder}} of the
// string, in all of its plural forms. A call that passes no values to a string with placeholders shows them raw, so it counts too.
// What cannot be read statically is left alone: a key that is neither a literal nor a choice between literals, values that are not an object literal or that spread
// another object, and a `context`. The namespace is the `ns:` prefix or the `ns` option, else the one `useTranslation('ns')` gave
// that `t` in the same file; a `t` that came from somewhere else (a parameter) is checked against every namespace that has the key.
const names = (s) => (typeof s === 'string' ? [...s.matchAll(/\{\{-?\s*([\w]+)[^}]*\}\}/g)].map((m) => m[1]) : [])
const PLURALS = ['', '_zero', '_one', '_two', '_few', '_many', '_other']
/** The placeholders of `ns:key` over its plural forms, or null when there is no such string. */
function needed(ns, key) {
  let found = false
  const out = new Set()
  for (const p of PLURALS) {
    const v = en.get(`${ns}:${key}${p}`)
    if (typeof v !== 'string') continue
    found = true
    for (const n of names(v)) out.add(n)
  }
  return found ? out : null
}
const NAMESPACES = [...new Set([...en.keys()].map((k) => k.split(':')[0]))]
const DEFAULT_NS = 'common'
const literal = (n) => (n && (ts.isStringLiteral(n) || ts.isNoSubstitutionTemplateLiteral(n)) ? n.text : null)
/** The keys a first argument can be: a literal, or the literal branches of `a ? 'x' : 'y'` (other branches are skipped). */
function keysOf(n) {
  if (!n) return []
  if (ts.isParenthesizedExpression(n)) return keysOf(n.expression)
  if (ts.isConditionalExpression(n)) return [...keysOf(n.whenTrue), ...keysOf(n.whenFalse)]
  const k = literal(n)
  return k === null ? [] : [k]
}
/** The property names of an object literal, or null when they cannot all be read (a spread, a computed name). */
function given(obj) {
  const out = new Map()
  for (const p of obj.properties) {
    if (ts.isSpreadAssignment(p) || !p.name || ts.isComputedPropertyName(p.name)) return null
    out.set(p.name.text, ts.isPropertyAssignment(p) ? p.initializer : null)
  }
  return out
}
let checkedCalls = 0
for (const f of sourceFiles(src)) {
  const text = readFileSync(f, 'utf8')
  if (!/\bt\w*\(|<Trans\b/.test(text)) continue
  const sf = ts.createSourceFile(f, text, ts.ScriptTarget.ES2022, true, f.endsWith('x') ? ts.ScriptKind.TSX : ts.ScriptKind.TS)
  // the namespace of each `t` this file gets from useTranslation / getFixedT: { t: 'gazettes', tc: 'common' }
  const bound = new Map()
  const bind = (name, ns) => bound.set(name, [...(bound.get(name) ?? []), ns])
  const scan = (n) => {
    if (ts.isVariableDeclaration(n) && n.initializer && ts.isCallExpression(n.initializer)) {
      const callee = n.initializer.expression.getText(sf)
      const args = n.initializer.arguments
      if (/(^|\.)useTranslation$/.test(callee) && ts.isObjectBindingPattern(n.name)) {
        const ns = args.length === 0 ? DEFAULT_NS : literal(args[0])
        for (const el of n.name.elements) if ((el.propertyName ?? el.name).getText(sf) === 't' && ns && args.length < 2) bind(el.name.getText(sf), ns)
      } else if (/(^|\.)getFixedT$/.test(callee) && ts.isIdentifier(n.name)) {
        const ns = args.length < 2 ? DEFAULT_NS : literal(args[1])
        if (ns && args.length < 3) bind(n.name.text, ns)
      }
    }
    ts.forEachChild(n, scan)
  }
  scan(sf)
  const report = (node, key, nsOption, values, extra) => {
    if (values === null) return
    let ns = nsOption
    let path = key
    const colon = key.indexOf(':')
    if (colon > 0 && NAMESPACES.includes(key.slice(0, colon))) {
      ns = key.slice(0, colon)
      path = key.slice(colon + 1)
    }
    const candidates = ns ? [ns] : extra
    const misses = []
    let ok = false
    for (const c of candidates) {
      const need = needed(c, path)
      if (!need) continue
      const missing = [...need].filter((p) => !values.has(p))
      if (missing.length === 0) ok = true
      else misses.push(`${c}:${path} needs {{${missing.join('}}, {{')}}}`)
    }
    checkedCalls++
    if (ok || misses.length === 0) return
    const { line } = sf.getLineAndCharacterOfPosition(node.getStart(sf))
    problems.push(`${relative(root, f)}:${line + 1}: ${misses[0]} but the call passes ${values.size ? `only { ${[...values.keys()].join(', ')} }` : 'no values'}`)
  }
  const visit = (n) => {
    if (ts.isCallExpression(n)) {
      const callee = n.expression
      // t(…), tc(…), i18n.t(…), i18next.t(…), props.t(…)
      const name = ts.isIdentifier(callee) ? callee.text : ts.isPropertyAccessExpression(callee) && callee.name.text === 't' ? '.t' : null
      const keys = keysOf(n.arguments[0])
      if (name && keys.length && (name === '.t' || /^t[a-zA-Z]?$/.test(name) || bound.has(name))) {
        const arg = n.arguments[1]
        const values = !arg ? new Map() : ts.isObjectLiteralExpression(arg) ? given(arg) : null
        const nsOption = values?.get('ns') ? literal(values.get('ns')) : null
        if (values && !values.has('context') && !(values.has('ns') && !nsOption)) for (const key of keys) report(n, key, nsOption, values, bound.get(name) ?? NAMESPACES)
      }
    } else if ((ts.isJsxSelfClosingElement(n) || ts.isJsxOpeningElement(n)) && n.tagName.getText(sf) === 'Trans') {
      const attr = (k) => n.attributes.properties.find((a) => ts.isJsxAttribute(a) && a.name.getText(sf) === k)
      const expr = (k) => {
        const a = attr(k)
        return a?.initializer && ts.isJsxExpression(a.initializer) ? a.initializer.expression : a?.initializer
      }
      const key = literal(expr('i18nKey'))
      if (key !== null && !n.attributes.properties.some(ts.isJsxSpreadAttribute)) {
        const v = expr('values')
        const values = !v ? new Map() : ts.isObjectLiteralExpression(v) ? given(v) : null
        if (values && attr('count')) values.set('count', null)
        const tName = expr('t')?.getText(sf)
        const nsOption = literal(expr('ns'))
        if (values && !attr('context')) report(n, key, nsOption, values, (tName && bound.get(tName)) ?? NAMESPACES)
      }
    }
    ts.forEachChild(n, visit)
  }
  visit(sf)
}

if (problems.length) {
  console.error(`i18n check failed: ${problems.length} problem(s)\n` + problems.slice(0, 200).map((p) => `  ${p}`).join('\n'))
  process.exit(1)
}
console.log(`i18n ok: ${LANGS.map((l) => `${l} ${locales[l].size}`).join(', ')} keys, none missing, none unused, ${checkedCalls} t() calls fill their placeholders (${relative(root, src)})`)
