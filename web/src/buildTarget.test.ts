/// The built bundle has to parse in the oldest WebKit the iOS shell runs on.
/// It reads `dist`, so it runs after `npm run build`.

import { existsSync, readdirSync, readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parse, type Node } from 'acorn'
import { expect, test } from 'vitest'

const ASSETS = join(dirname(fileURLToPath(import.meta.url)), '..', 'dist', 'assets')
/// Safari 14.0 parses ES2021 and no later edition (class fields are 14.1).
const OLDEST_EDITION = 2021
/// Lookbehind is ES2018, so the edition alone lets it through, but Safari
/// parses it only from 16.4, and a RegExp that holds it is a SyntaxError.
const LOOKBEHIND = /\(\?<[=!]/
/// `d` (Safari 15) and `v` (Safari 17).
const NEWER_FLAGS = /[dv]/

function bundles(): { name: string; code: string }[] {
  if (!existsSync(ASSETS)) {
    throw new Error('web/dist/assets is missing: run `npm run build` before `npm test`.')
  }
  const names = readdirSync(ASSETS).filter((name) => name.endsWith('.js'))
  if (names.length === 0) throw new Error('web/dist/assets holds no .js file: run `npm run build` first.')
  return names.map((name) => ({ name, code: readFileSync(join(ASSETS, name), 'utf8') }))
}

function* nodesOf(node: unknown): Generator<Record<string, unknown>> {
  if (!node || typeof node !== 'object') return
  if (Array.isArray(node)) {
    for (const child of node) yield* nodesOf(child)
    return
  }
  const record = node as Record<string, unknown>
  if (typeof record.type !== 'string') return
  yield record
  for (const value of Object.values(record)) yield* nodesOf(value)
}

/// What in one file Safari 14.0 would refuse: regular expressions with
/// lookbehind or a newer flag, literal or built from a string.
function refusedRegExps(ast: Node): string[] {
  const found: string[] = []
  for (const node of nodesOf(ast)) {
    const regex = node.regex as { pattern: string; flags: string } | undefined
    if (regex && LOOKBEHIND.test(regex.pattern)) found.push(`lookbehind /${regex.pattern}/`)
    if (regex && NEWER_FLAGS.test(regex.flags)) found.push(`flags /${regex.pattern}/${regex.flags}`)
    if (node.type === 'Literal' && typeof node.value === 'string' && LOOKBEHIND.test(node.value)) {
      found.push(`lookbehind in a string: ${node.value}`)
    }
    if (node.type === 'TemplateElement') {
      const cooked = (node.value as { cooked?: string | null }).cooked
      if (cooked && LOOKBEHIND.test(cooked)) found.push(`lookbehind in a template: ${cooked}`)
    }
  }
  return found
}

test('every built script parses as ES2021', () => {
  for (const { name, code } of bundles()) {
    expect(() => parse(code, { ecmaVersion: OLDEST_EDITION, sourceType: 'module' }), name).not.toThrow()
  }
})

test('no built script holds a regular expression Safari 14 refuses', () => {
  for (const { name, code } of bundles()) {
    const ast = parse(code, { ecmaVersion: 'latest', sourceType: 'module' })
    expect(refusedRegExps(ast), name).toEqual([])
  }
})

test('the check finds lookbehind and the newer flags, literal or in a string', () => {
  const code = "const a = /(?<=x)y/; const b = new RegExp('(?<!x)y'); const c = /z/d; const d = /[a]/v"
  expect(refusedRegExps(parse(code, { ecmaVersion: 'latest', sourceType: 'module' }))).toHaveLength(4)
})
