import { readdirSync, readFileSync } from 'node:fs'
import { join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'
import ts from 'typescript'

const root = fileURLToPath(new URL('../src/', import.meta.url))
const primitives = join(root, 'components', 'ui')
const controls = new Set([
  'button', 'dialog', 'details', 'input', 'textarea', 'select', 'option', 'label', 'kbd',
  'table', 'thead', 'tbody', 'tr', 'th', 'td', 'caption', 'tfoot', 'progress', 'meter',
])
const errors = []
let checked = 0

function check(path) {
  const file = ts.createSourceFile(path, readFileSync(path, 'utf8'), ts.ScriptTarget.Latest, true)
  checked++
  function report(node, message) {
    const { line } = file.getLineAndCharacterOfPosition(node.getStart(file))
    errors.push(`${relative(root, path)}:${line + 1}  ${message}`)
  }
  function visit(node) {
    if (ts.isJsxSelfClosingElement(node) || ts.isJsxOpeningElement(node)) {
      const tag = node.tagName.getText(file)
      if (controls.has(tag)) report(node, `Use a shadcn component for <${tag}>`)
    }
    if (ts.isImportDeclaration(node) && /^(?:@radix-ui\/|radix-ui$|cmdk$)/.test(node.moduleSpecifier.text)) {
      report(node, 'Import the shared component from components/ui')
    }
    if (ts.isStringLiteralLike(node) || ts.isTemplateHead(node) || ts.isTemplateMiddleOrTemplateTail(node)) {
      if (/\boverflow(?:-[xy])?-(?:auto|scroll)\b/.test(node.text)) report(node, 'Use ScrollArea or PanArea')
      if (/(?:^|\s)skeleton(?:\s|$)/.test(node.text)) report(node, 'Use Skeleton for loading placeholders')
    }
    if (ts.isPropertyAssignment(node) && /^overflow[XY]?$/.test(node.name.getText(file)) &&
        ts.isStringLiteral(node.initializer) && /^(auto|scroll)$/.test(node.initializer.text)) {
      report(node, 'Use ScrollArea or PanArea')
    }
    ts.forEachChild(node, visit)
  }
  visit(file)
}

function walk(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name)
    if (entry.isDirectory() && path !== primitives) walk(path)
    else if (entry.isFile() && /\.tsx?$/.test(entry.name)) check(path)
  }
}
walk(root)
if (errors.length) {
  console.error(errors.join('\n'))
  process.exitCode = 1
} else {
  console.log(`UI conventions passed for ${checked} source files`)
}
