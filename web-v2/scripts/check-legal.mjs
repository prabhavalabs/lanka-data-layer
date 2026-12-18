// Fails (exit 1) unless the legal facts in src/lib/legal.ts are fit to publish. Run by `pnpm test`.
// - PRIVACY_EMAIL is defined once, as a plain string, and is a real address: not a placeholder ending in `.invalid` or at an example.* domain.
// - No other email address is hard-coded anywhere in src/ (the locales included): every page imports the constant.
// - REPLY_MONTHS and EXTENSION_MONTHS are 1 and 2, because the legal text spells them out in words ("one month", "two further months").
// - The old "21 working days" deadline (PDPA s. 17 before Act No. 22 of 2025) appears nowhere in src/.
import { readdirSync, readFileSync, statSync } from 'node:fs'
import { dirname, join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const src = join(root, 'src')
const legalPath = join(src, 'lib', 'legal.ts')
const legal = readFileSync(legalPath, 'utf8')
const problems = []

const EMAIL = /[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}\b/g

const defs = [...legal.matchAll(/^export const PRIVACY_EMAIL(?:\s*:\s*string)?\s*=\s*(['"])([^'"]*)\1\s*$/gm)]
let privacyEmail = null
if (defs.length === 0) problems.push('src/lib/legal.ts: PRIVACY_EMAIL is missing (expected `export const PRIVACY_EMAIL = \'…\'`)')
else if (defs.length > 1) problems.push('src/lib/legal.ts: PRIVACY_EMAIL is defined more than once')
else {
  privacyEmail = defs[0][2].trim()
  const domain = privacyEmail.split('@')[1]?.toLowerCase() ?? ''
  if (!/^[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}$/.test(privacyEmail)) problems.push(`src/lib/legal.ts: PRIVACY_EMAIL "${privacyEmail}" is not an email address`)
  else if (domain.endsWith('.invalid')) problems.push(`src/lib/legal.ts: PRIVACY_EMAIL "${privacyEmail}" is a placeholder (.invalid); the owner supplies the real address`)
  else if (/(^|\.)example\.[a-z]+$/.test(domain) || domain === 'example') problems.push(`src/lib/legal.ts: PRIVACY_EMAIL "${privacyEmail}" is at an example domain`)
}

const constant = (name) => legal.match(new RegExp(`^export const ${name}\\s*=\\s*(\\d+)\\s*$`, 'm'))?.[1]
for (const [name, want] of [['REPLY_MONTHS', '1'], ['EXTENSION_MONTHS', '2']]) {
  const got = constant(name)
  if (got === undefined) problems.push(`src/lib/legal.ts: ${name} is missing`)
  else if (got !== want) problems.push(`src/lib/legal.ts: ${name} is ${got}, but the legal text says ${want}; change the text (en, si, ta, Terms.tsx) together with it`)
}

function sourceFiles(dir, acc = []) {
  for (const f of readdirSync(dir)) {
    const p = join(dir, f)
    if (statSync(p).isDirectory()) sourceFiles(p, acc)
    else if (/\.(tsx?|mjs|js|json|css|html|md)$/.test(f)) acc.push(p)
  }
  return acc
}

let files = 0
for (const f of sourceFiles(src)) {
  files++
  const rel = relative(root, f)
  const lines = readFileSync(f, 'utf8').split('\n')
  lines.forEach((line, i) => {
    const isDefinition = f === legalPath && /^export const PRIVACY_EMAIL\b/.test(line)
    for (const m of line.matchAll(EMAIL)) {
      if (isDefinition && m[0] === privacyEmail) continue
      problems.push(`${rel}:${i + 1}: hard-coded email address "${m[0]}"; import PRIVACY_EMAIL from @/lib/legal instead`)
    }
    if (/\bREPLY_WORKING_DAYS\b|\b21\b[^\n]{0,20}working\s+days/i.test(line)) problems.push(`${rel}:${i + 1}: the "21 working days" deadline was replaced by one month (+2 with notice) in 2025`)
  })
}

if (problems.length) {
  console.error(`check-legal: ${problems.length} problem(s)\n${problems.map((p) => `  ${p}`).join('\n')}`)
  process.exit(1)
}
console.log(`check-legal passed: PRIVACY_EMAIL is set, and no other address or old deadline in ${files} files`)
