import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import ts from 'typescript'

// How the status page puts faults into words, without a browser or a server. The errors and titles are real ones.
const js = ts.transpileModule(readFileSync(new URL('../src/features/status/model.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
}).outputText
const { causeOf, isSourceIncident, outageOf, rowsOf } = await import('data:text/javascript;base64,' + Buffer.from(js).toString('base64'))

assert.equal(causeOf('publishing faostat-crops-livestock: validation failed for faostat-crops-livestock:\n  - code "600" is not in codelist "fao_item"'), 'changed')
assert.equal(causeOf('standardise: income_2016: unmatched name "Vavunia" (level 2)'), 'changed')
assert.equal(causeOf('/store/raw/94/a1/94a1b5: not a TIFF: format error: TIFF signature not found'), 'publisher')
assert.equal(causeOf('fetching https://example.org/a.xlsx: HTTP status 503'), 'publisher')
assert.equal(causeOf('something new'), 'other')
assert.equal(causeOf(null), 'other')

assert.equal(outageOf('Incident: status failing (2026-12-31 23:17 UTC)'), 'background')
assert.equal(outageOf('Incident: web, v1, v2, status failing (2026-12-31 23:17 UTC)'), 'website')
assert.equal(outageOf('Incident: v2, status failing (2026-12-31 23:17 UTC)'), 'api')
assert.equal(outageOf('Incident: tls failing (2026-12-31 23:17 UTC)'), 'certificate')
assert.equal(outageOf('Gazette archive run failed for two days'), null, 'a title a person wrote stays as it is')

assert.ok(isSourceIncident('source_failing', 'faostat') && isSourceIncident('job_failed', 'ingest:faostat'))
assert.ok(!isSourceIncident('job_failed', 'release:daily') && !isSourceIncident('disk_pressure', 'store'))

const [backups] = rowsOf({ generated_at: '', components: [{ id: 'backups', state: 'unknown', code: 'backups_off', params: {} }] })
assert.equal(backups.state, 'paused')
console.log('Status checks passed for the causes, the outage titles and the switched-off backups')
