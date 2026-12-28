/**
 * Parse Mermaid diagrams with the docs site's own Mermaid: the parser behind check_mermaid.py.
 *
 *     node tools/docs_integrity/mermaid_parse.mjs <site directory> < diagrams.json
 *
 * stdin holds a JSON list of diagram texts. stdout gets one JSON object:
 * `{"mermaid": "<version>", "errors": [null | "<message>", ...]}`, an entry per diagram in stdin's
 * order, null for a diagram that parses. Mermaid comes from the site's node_modules (`npm ci` in
 * the site directory), so it is the version the site's lock file pins and its pages draw with.
 * The script exits 1 when it cannot load Mermaid, and 0 whatever the diagrams hold.
 *
 * Mermaid parses in Node without a DOM but for one step: while it builds a diagram's model it
 * passes label text through DOMPurify, and DOMPurify loaded without a window has no `sanitize`
 * and no `addHook`. Sanitizing only cleans a label's text; it never decides whether a diagram
 * parses. So before Mermaid loads, this script gives the DOMPurify module Mermaid imports
 * stand-ins that return the text unchanged.
 */

import { existsSync, readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

const site = process.argv[2]
if (!site) {
  console.error('usage: node mermaid_parse.mjs <site directory> < diagrams.json')
  process.exit(1)
}
const lookup = createRequire(join(site, 'package.json'))

// A package the site installed: its directory and its package.json.
function installed(name) {
  const dir = (lookup.resolve.paths(name) ?? [])
    .map((base) => join(base, name))
    .find((candidate) => existsSync(join(candidate, 'package.json')))
  if (!dir) {
    console.error(`${name} is not installed in ${site}: run npm ci there`)
    process.exit(1)
  }
  return { dir, manifest: JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8')) }
}

// The module `import name` loads (its "import" export), as a file URL: the same module instance
// Mermaid's own `import` of it gets.
function esmEntry({ dir, manifest }) {
  let entry = manifest.exports?.['.']?.import ?? manifest.module ?? manifest.main
  if (typeof entry === 'object') entry = entry.default
  return pathToFileURL(join(dir, entry)).href
}

const { default: DOMPurify } = await import(esmEntry(installed('dompurify')))
if (!DOMPurify.isSupported) {
  DOMPurify.sanitize = (dirty) => String(dirty)
  DOMPurify.addHook = () => {}
  DOMPurify.removeHook = () => {}
  DOMPurify.removeHooks = () => {}
  DOMPurify.removeAllHooks = () => {}
}

const mermaidPackage = installed('mermaid')
const { default: mermaid } = await import(esmEntry(mermaidPackage))
// vitepress-plugin-mermaid's defaults; the site's own settings only theme the drawing.
mermaid.initialize({ startOnLoad: false, securityLevel: 'loose' })

const diagrams = JSON.parse(readFileSync(0, 'utf8'))
const errors = []
for (const text of diagrams) {
  try {
    await mermaid.parse(text)
    errors.push(null)
  } catch (error) {
    errors.push(String(error?.message ?? error))
  }
}
process.stdout.write(JSON.stringify({ mermaid: mermaidPackage.manifest.version, errors }) + '\n')
