// Generates src/data/credits.generated.json for the Credits and sources page:
//   - sources: every registry/sources/*.yaml (publisher, title, homepage, licence, attribution, datasets)
//   - packages: the libraries, fonts and build tools in package.json, with the licence each one declares
// Run `pnpm --filter @lanka-data-layer/web-v2 run credits` after the registry or the dependencies change.
// `build` runs it first; when the registry or node_modules are not around (a slim build context) the committed file is kept as it is.
import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const here = dirname(fileURLToPath(import.meta.url))
const root = join(here, '..')
const registry = join(root, '..', 'registry', 'sources')
const out = join(root, 'src', 'data', 'credits.generated.json')

/** The registry files are flat enough that the few fields the page needs can be read without a YAML library. */
function unquote(v) {
  v = v.trim()
  if (v.startsWith("'") && v.endsWith("'") && v.length >= 2) return v.slice(1, -1).replace(/''/g, "'")
  if (v.startsWith('"') && v.endsWith('"') && v.length >= 2) return v.slice(1, -1).replace(/\\"/g, '"')
  return v
}
/** A scalar that may continue on the following, deeper-indented lines. Returns the text and the index of the last line used. */
function scalar(lines, i, first, indent) {
  if (/^[>|]/.test(first)) throw new Error(`block scalar at line ${i + 1}: extend the reader`)
  const parts = [first]
  let j = i + 1
  while (j < lines.length && lines[j].trim() !== '' && lines[j].search(/\S/) > indent) parts.push(lines[j++].trim())
  return [unquote(parts.join(' ')), j - 1]
}
function parseSource(text, file) {
  const lines = text.split('\n')
  const s = { datasets: [], licence: {} }
  let block = null
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]
    let m
    if ((m = /^([A-Za-z_]+):\s*(.*)$/.exec(line))) {
      block = m[1]
      if (m[2] !== '' && ['id', 'publisher', 'title', 'homepage', 'status', 'priority'].includes(block)) {
        const [v, end] = scalar(lines, i, m[2], 0)
        s[block] = v
        i = end
      }
    } else if (block === 'licence' && (m = /^  ([a-z_]+):\s*(.*)$/.exec(line))) {
      const [v, end] = scalar(lines, i, m[2], 2)
      s.licence[m[1]] = v
      i = end
    } else if (block === 'datasets' && (m = /^\s*-\s+(\S.*)$/.exec(line))) {
      s.datasets.push(unquote(m[1]))
    }
  }
  for (const k of ['id', 'publisher', 'title', 'homepage', 'status']) if (!s[k]) throw new Error(`${file}: missing ${k}`)
  if (!s.licence.id || !s.licence.status) throw new Error(`${file}: missing licence`)
  if (s.id !== file.replace(/\.yaml$/, '')) throw new Error(`${file}: id ${s.id} differs from the file name`)
  return {
    id: s.id,
    publisher: s.publisher,
    title: s.title,
    homepage: s.homepage,
    status: s.status,
    licence: { id: s.licence.id, status: s.licence.status, url: s.licence.url || null, attribution: s.licence.attribution || null },
    datasets: s.datasets,
  }
}

function sources() {
  if (!existsSync(registry)) return null
  return readdirSync(registry)
    .filter((f) => f.endsWith('.yaml'))
    .sort()
    .map((f) => parseSource(readFileSync(join(registry, f), 'utf8'), f))
}

function packages() {
  const pkg = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'))
  const rows = []
  const add = (deps, scope) => {
    for (const name of Object.keys(deps)) {
      if (name.startsWith('@types/')) continue
      const file = join(root, 'node_modules', name, 'package.json')
      if (!existsSync(file)) return null
      const p = JSON.parse(readFileSync(file, 'utf8'))
      const lic = typeof p.license === 'string' ? p.license : (p.license?.type ?? p.licenses?.[0]?.type ?? null)
      const repo = (typeof p.repository === 'string' ? p.repository : p.repository?.url) ?? ''
      const github = /github\.com[/:]([^/]+\/[^/.]+)/.exec(repo)
      const home = p.homepage || (github ? `https://github.com/${github[1]}` : `https://www.npmjs.com/package/${name}`)
      rows.push({ name, version: p.version, license: lic, homepage: home, scope: name.startsWith('@fontsource') ? 'font' : scope })
    }
    return true
  }
  if (!add(pkg.dependencies, 'library') || !add(pkg.devDependencies, 'tool')) return null
  return rows.sort((a, b) => a.name.localeCompare(b.name))
}

const s = sources()
const p = packages()
if (!s || !p) {
  console.log('credits: registry or node_modules not available; keeping the committed src/data/credits.generated.json')
  process.exit(0)
}
writeFileSync(out, `${JSON.stringify({ sources: s, packages: p }, null, 1)}\n`)
console.log(`credits: ${s.length} sources, ${p.length} packages -> src/data/credits.generated.json`)
