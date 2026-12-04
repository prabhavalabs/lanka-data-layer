// Fails (exit 1) when a translation key is missing or extra in si/ta, a value is empty, placeholders differ from English,
// or a key is not used anywhere in src/. Run by `pnpm test` (and so by `pnpm -r test`). `--count` prints key counts only.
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

if (problems.length) {
  console.error(`i18n check failed: ${problems.length} problem(s)\n` + problems.slice(0, 200).map((p) => `  ${p}`).join('\n'))
  process.exit(1)
}
console.log(`i18n ok: ${LANGS.map((l) => `${l} ${locales[l].size}`).join(', ')} keys, none missing, none unused (${relative(root, src)})`)
