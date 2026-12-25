/// The built bundle has to parse in the oldest WebKit the iOS shell runs on.
/// It reads `dist`, so it runs after `npm run build`, and refuses a `dist`
/// older than the source it would vouch for. It checks JavaScript syntax
/// and, of the stylesheet, only the `user-select` prefix; not runtime APIs.
/// The other tests here pin the build target and the type check's library
/// to that same floor.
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
const ROOT = join(WEB, '..')
const ASSETS = join(WEB, 'dist', 'assets')
/// The oldest iOS the shell runs on, as `project.yml`, `tauri.conf.json` and
/// the Podfile state it and the build target names it.
const IOS_FLOOR = '16.0'
/// Safari 16.0 parses ES2021, and of ES2022 all but class static blocks
/// (16.4). The build lowers to ES2020 while no Android WebView minimum is
/// named, so the check holds the bundle to ES2021, which both parse.
const OLDEST_EDITION = 2021
/// The newest edition the type check's `lib` may name: no source may lean
/// on an ES2022 built-in the build would not lower.
const NEWEST_LIB = 2021
/// Lookbehind is ES2018, so the edition alone lets it through, but Safari
/// parses it only from 16.4, and a RegExp that holds it is a SyntaxError.
const LOOKBEHIND = /\(\?<[=!]/
/// `v` (Safari 17); `d` parses from Safari 15.
const NEWER_FLAGS = /v/

function bundles(): { name: string; code: string }[] {
  return builtAssets('.js')
}

function builtAssets(extension: string): { name: string; code: string }[] {
  if (!existsSync(ASSETS)) {
    throw new Error('web/dist/assets is missing: run `npm run build` before `npm test`.')
  }
  const names = readdirSync(ASSETS).filter((name) => name.endsWith(extension))
  if (names.length === 0) throw new Error(`web/dist/assets holds no ${extension} file: run \`npm run build\` first.`)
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

/// What in one file Safari 16.0 would refuse: regular expressions with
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

test('no built script holds a regular expression Safari 16.0 refuses', () => {
  for (const { name, code } of bundles()) {
    const ast = parse(code, { ecmaVersion: 'latest', sourceType: 'module' })
    expect(refusedRegExps(ast), name).toEqual([])
  }
})

test('the check finds lookbehind and the newer flags, literal or in a string', () => {
  const code = "const a = /(?<=x)y/; const b = new RegExp('(?<!x)y'); const c = /z/d; const d = /[a]/v"
  expect(refusedRegExps(parse(code, { ecmaVersion: 'latest', sourceType: 'module' }))).toEqual([
    'lookbehind /(?<=x)y/',
    'lookbehind in a string: (?<!x)y',
    'flags /[a]/v',
  ])
})

test('the build targets the Safari of the oldest iOS the shell runs on', () => {
  const config = readFileSync(join(WEB, 'vite.config.ts'), 'utf8')
  const target = config.match(/^\s*target:\s*\[([^\]]*)\]/m)
  expect(target, 'vite.config.ts names a build target').not.toBeNull()
  const safari = [...target![1].matchAll(/'safari([\d.]+)'/g)].map((found) => found[1])
  expect(safari).toEqual([IOS_FLOOR])
  const project = readFileSync(join(ROOT, 'mobile', 'src-tauri', 'gen', 'apple', 'project.yml'), 'utf8')
  expect(project.match(/^\s*iOS:\s*([\d.]+)\s*$/m)?.[1]).toBe(IOS_FLOOR)
  const tauri = JSON.parse(readFileSync(join(ROOT, 'mobile', 'src-tauri', 'tauri.conf.json'), 'utf8')) as {
    bundle?: { iOS?: { minimumSystemVersion?: string } }
  }
  expect(tauri.bundle?.iOS?.minimumSystemVersion).toBe(IOS_FLOOR)
  const podfile = readFileSync(join(ROOT, 'mobile', 'src-tauri', 'gen', 'apple', 'Podfile'), 'utf8')
  expect(podfile.match(/^\s*platform\s+:ios,\s*'([\d.]+)'/m)?.[1]).toBe(IOS_FLOOR)
})

/// The `user-select` declarations in `css` that no `-webkit-user-select` of
/// the same value directly precedes.
function unprefixedUserSelects(css: string): string[] {
  return [...css.matchAll(/(?<![\w-])user-select:\s*([\w-]+)/g)]
    .filter((declaration) => {
      const prefixed = new RegExp(String.raw`-webkit-user-select:\s*${declaration[1]}\s*;\s*$`)
      return !prefixed.test(css.slice(0, declaration.index))
    })
    .map((declaration) => declaration[0])
}

// Safari 16.0 honours only `-webkit-user-select`. The source writes the
// standard property alone and the build adds the prefix for the Safari
// target, so this holds the build to that.
test('every built user-select carries the -webkit- form Safari 16.0 reads', () => {
  const sheets = builtAssets('.css')
  expect(sheets.some(({ code }) => /(?<![\w-])user-select:/.test(code)), 'the built CSS has a user-select').toBe(true)
  for (const { name, code } of sheets) {
    expect(unprefixedUserSelects(code), name).toEqual([])
  }
})

test('the check flags a user-select without its -webkit- form just before it', () => {
  expect(unprefixedUserSelects('a{-webkit-user-select:none;user-select:none}')).toEqual([])
  expect(unprefixedUserSelects('a{user-select:none}')).toEqual(['user-select:none'])
  expect(unprefixedUserSelects('a{-webkit-user-select:all;user-select:none}')).toEqual(['user-select:none'])
  expect(unprefixedUserSelects('a{-webkit-user-select:none;color:red;user-select:none}')).toEqual(['user-select:none'])
})

test(`the type check allows no built-in newer than ES${NEWEST_LIB}`, () => {
  const tsconfig = JSON.parse(readFileSync(join(WEB, 'tsconfig.json'), 'utf8')) as {
    compilerOptions: { lib?: string[] }
  }
  const lib = tsconfig.compilerOptions.lib
  expect(lib, 'tsconfig.json names its lib').toBeDefined()
  const editions = lib!.filter((entry) => /^es/i.test(entry))
  expect(editions.length, 'lib names an edition').toBeGreaterThan(0)
  for (const entry of editions) {
    const year = /^es(\d{4})(?:\.|$)/i.exec(entry)?.[1]
    expect(year && Number(year) <= NEWEST_LIB, entry).toBe(true)
  }
})

test('the stale-dist check passes over what an editor or the system leaves beside the source', () => {
  for (const name of ['.DS_Store', '.Gallery.svelte.swp', 'Gallery.svelte.swo', 'Gallery.svelte~', '#Gallery.svelte#']) {
    expect(NOT_SOURCE.test(name), name).toBe(true)
  }
  for (const name of ['Gallery.svelte', 'app.css', 'router.ts', 'swap.ts']) {
    expect(NOT_SOURCE.test(name), name).toBe(false)
  }
})
