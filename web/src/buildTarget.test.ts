/// The built bundle has to parse in the oldest WebKit the iOS shell runs on.
/// It reads `dist`, so it runs after `npm run build`, and refuses a `dist`
/// older than the source it would vouch for. It checks JavaScript syntax
/// only: not the stylesheet, not runtime APIs, and not `export * as ns`
/// (Safari 14.1), which an ES2021 parse accepts and the build target lowers.
///
/// "Older" goes by modification times, and the test trusts them: a `dist`
/// copied without its times (`cp -r`, an artifact downloaded into a later CI
/// job) gets fresh ones and may pass or fail at random. Nothing copies it
/// today; build, check and test run in one job. A deleted source file and
/// `package.json` or `tsconfig.json` are not seen either.

import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parse, type Node } from 'acorn'
import { expect, test } from 'vitest'

const WEB = join(dirname(fileURLToPath(import.meta.url)), '..')
const ASSETS = join(WEB, 'dist', 'assets')
/// Safari 14.0 parses ES2021. Of ES2022 it parses public instance class
/// fields only; static and private fields need 14.1, private methods 15.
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
  const built = Math.min(...names.map((name) => statSync(join(ASSETS, name)).mtimeMs))
  const changed = newestSourceChange()
  if (changed.at > built) {
    throw new Error(`web/dist is older than ${changed.path}: run \`npm run build\` again.`)
  }
  return names.map((name) => ({ name, code: readFileSync(join(ASSETS, name), 'utf8') }))
}

/// Files an editor or the system leaves beside the source: `.DS_Store` and
/// other dotfiles, Vim swap files, Emacs backups and lock or autosave files.
const NOT_SOURCE = /^\.|~$|^#.*#$|\.sw[a-p]$/

/// The newest change to what the bundle is built from. Test files, the test
/// helpers in `src/testing` and `NOT_SOURCE` are left out: they are not in
/// the bundle, and Finder writes a `.DS_Store` after any build.
function newestSourceChange(): { path: string; at: number } {
  const inputs = ['index.html', 'vite.config.ts', 'svelte.config.js', 'package-lock.json']
  const walk = (folder: string): string[] =>
    readdirSync(join(WEB, folder), { withFileTypes: true }).flatMap((entry) => {
      const path = join(folder, entry.name)
      if (NOT_SOURCE.test(entry.name)) return []
      if (entry.isDirectory()) return path === join('src', 'testing') ? [] : walk(path)
      return /\.test\.ts$/.test(entry.name) ? [] : [path]
    })
  return [...inputs.filter((path) => existsSync(join(WEB, path))), ...walk('src')]
    .map((path) => ({ path: `web/${path}`, at: statSync(join(WEB, path)).mtimeMs }))
    .reduce((newest, file) => (file.at > newest.at ? file : newest))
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

test('the stale-dist check passes over what an editor or the system leaves beside the source', () => {
  for (const name of ['.DS_Store', '.Gallery.svelte.swp', 'Gallery.svelte.swo', 'Gallery.svelte~', '#Gallery.svelte#']) {
    expect(NOT_SOURCE.test(name), name).toBe(true)
  }
  for (const name of ['Gallery.svelte', 'app.css', 'router.ts', 'swap.ts']) {
    expect(NOT_SOURCE.test(name), name).toBe(false)
  }
})
