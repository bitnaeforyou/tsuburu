/// Fixtures and test rows are public, and data captured from a real work
/// (its title, artist or page hashes) points every reader at that work.
/// Tests use invented data, and this keeps the cheap-to-spot part that way:
/// page-sized hashes and the captured-format gallery fixtures.

import { createHash } from 'node:crypto'
import { existsSync, readdirSync, readFileSync } from 'node:fs'
import { basename, dirname, join, relative, sep } from 'node:path'
import { fileURLToPath } from 'node:url'
import { expect, test } from 'vitest'

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..')
const SCANNED_TREES = ['crates', join('mobile', 'src-tauri', 'src'), join('web', 'src')]
/// The old plans and specs quote test code. The mirror drops them now, but a
/// private checkout still has them and older mirror tags still carry them.
const SCANNED_DOCS = join('docs', 'superpowers')
/// What the Mirror workflow leaves out of the public tree, where CI also runs
/// this file.
const MIRROR_HIDDEN_LIST = join(ROOT, '.github', 'mirror-hidden-paths')
const SKIPPED_DIRS = new Set(['target', 'node_modules', 'dist', 'gen'])

/// `#[cfg(test)]`, an `all(…)` naming `test` at any position, or an `any(…)`
/// of `test` and features only (a test-support module behind
/// `any(test, feature = "…")` holds test data too), and the attributes and
/// visibility that may follow it before `mod`. An `any(…)` with a platform or
/// another condition, such as `any(windows, test)`, is a production module
/// that tests also build, so it does not count, and each such module must be
/// listed as one (`PRODUCTION_MODULES_TESTS_BUILD`). `test` inside a string or
/// directly under `not(…)` does not count either. The rule is not exact: a
/// deeper negation such as `all(unix, not(any(test)))` would still start a
/// region, which reads more than it should and so cannot hide a hash.
const ANY_TEST_MEMBER = String.raw`(?:test|feature\s*=\s*"[^"]*")`
const TEST_CFG = String.raw`#\[cfg\((?:test|all\([^\]]*(?<![\w"-]|not\()test(?![\w"-])[^\]]*\)|any\(\s*(?:${ANY_TEST_MEMBER}\s*,\s*)*test(?:\s*,\s*${ANY_TEST_MEMBER})*\s*,?\s*\))\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^()]*\))?\s+)?mod\s+`
/// A `#[cfg(test)]` on a single item (a helper, a hook) can sit well above
/// the test module, so the test region starts at one that opens a module, or
/// at the first test function, whichever comes first.
const TEST_MODULE_START = new RegExp(TEST_CFG + String.raw`\w+\s*\{`)
const TEST_ATTRIBUTE = /#\[(?:tokio::)?test\b/
/// A test module kept in its own file is test code from its first line.
const OUT_OF_LINE_TEST_MODULE = new RegExp(TEST_CFG + String.raw`(\w+)\s*;`, 'g')
const CFG_OPEN = '#[cfg('
/// What may follow a module's cfg, once its parentheses close, up to the
/// module's name.
const CFG_TO_MODULE = /^\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^()]*\))?\s+)?mod\s+(\w+)/
/// Modules behind `any(test, <not a feature>)` that were looked at and are
/// production code tests also build, so only their own test modules are
/// read. A module that holds test data must not be added here; give its data
/// a `cfg(test)` or `any(test, feature = "…")` of its own instead.
const PRODUCTION_MODULES_TESTS_BUILD = new Set([
  'crates/tsuburu-ocr/src/lib.rs: mod windows_languages',
  'mobile/src-tauri/src/lib.rs: mod back_swipe',
])

const SHA256_HEX = /(?<![0-9A-Za-z_])[0-9a-f]{64}(?![0-9A-Za-z_])/g
/// Digests of public test vectors that tests compare against on purpose.
const PUBLIC_VECTORS = new Set([createHash('sha256').update('hello').digest('hex')])

const GALLERY_PREFIX = 'var galleryinfo = '
const INVENTED_TITLES = new Set(['Sketchbook - fernlow', '風の小箱'])
const INVENTED_ARTISTS = new Set(['fernlow', 'quillon'])
/// The same made-up range `exampleIds.test.ts` allows.
const MADE_UP_WORK_NUMBER = /^777000[0-9]{3}$/

/// A made-up page hash repeats a block of up to 16 digits for its first 48,
/// which leaves the last 16 free for the digits a test needs (the image
/// segment is read from the last three). A captured one never does.
function isMadeUp(hash: string): boolean {
  return hash.slice(0, 48) === hash.slice(0, 16).repeat(3)
}

function capturedLookingHashes(text: string): string[] {
  return [...text.matchAll(SHA256_HEX)]
    .map((found) => found[0])
    .filter((hash) => !isMadeUp(hash) && !PUBLIC_VECTORS.has(hash))
}

/// The paths `.github/mirror-hidden-paths` names, read the way the Mirror
/// workflow reads it: one literal path per line, blank lines and lines
/// starting with `#` skipped. Lines may end in CRLF: a Windows checkout
/// converts the file, which git holds with LF only.
function mirrorHiddenPaths(list: string): string[] {
  return list.split(/\r?\n/).filter((line) => line !== '' && !line.startsWith('#'))
}

/// Whether the mirror drops `path` (relative to the root, `/`-separated): a
/// listed path matches itself and everything under it, with or without its
/// trailing slash, as `git filter-repo --paths-from-file` matches it.
function isMirrorHidden(path: string, hidden: string[]): boolean {
  return hidden.some((line) => {
    const listed = line.replace(/\/$/, '')
    return path === listed || path.startsWith(`${listed}/`)
  })
}

/// The scan roots to walk. A root missing from this tree is passed over only
/// when the mirror drops it, which is what a mirror checkout looks like;
/// any other missing root is a scan that silently shrank, so it fails.
function rootsToScan(roots: string[], hidden: string[], exists: (root: string) => boolean): string[] {
  return roots.filter((root) => {
    if (exists(root)) return true
    const path = root.split(sep).join('/')
    if (isMirrorHidden(path, hidden)) return false
    throw new Error(`${path} is missing and .github/mirror-hidden-paths does not list it`)
  })
}

function filesUnder(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name)
    if (entry.isDirectory()) return SKIPPED_DIRS.has(entry.name) ? [] : filesUnder(path)
    return [path]
  })
}

/// The part of a file that is test data: all of a file under `tests/`, a
/// web test, an old plan or spec, or an out-of-line Rust test module, and in
/// other Rust sources what follows the first test module or test function,
/// which is where this repository keeps its tests.
function testText(path: string, testModuleFiles: Set<string>): string | null {
  const parts = relative(ROOT, path).split(sep)
  const text = () => readFileSync(path, 'utf8')
  if (parts.includes('tests') && /\.(rs|js|json|txt)$/.test(path)) return text()
  if (path.endsWith('.test.ts')) return text()
  if (path.endsWith('.md')) return text()
  if (testModuleFiles.has(path)) return text()
  if (path.endsWith('.rs')) return testRegion(text())
  return null
}

function testRegion(source: string): string | null {
  const starts = [source.search(TEST_MODULE_START), source.search(TEST_ATTRIBUTE)].filter((at) => at >= 0)
  return starts.length === 0 ? null : source.slice(Math.min(...starts))
}

/// The members of an `any(…)` list, split at its top-level commas.
function anyMembers(list: string): string[] {
  const members: string[] = []
  let depth = 0
  let current = ''
  for (const character of list) {
    if (character === '(') depth += 1
    if (character === ')') depth -= 1
    if (character === ',' && depth === 0) {
      members.push(current.trim())
      current = ''
      continue
    }
    current += character
  }
  if (current.trim()) members.push(current.trim())
  return members
}

/// The index of the `)` that closes the `(` just before `from`, or -1.
function closingParen(text: string, from: number): number {
  let depth = 0
  for (let at = from; at < text.length; at += 1) {
    if (text[at] === '(') depth += 1
    if (text[at] === ')') {
      if (depth === 0) return at
      depth -= 1
    }
  }
  return -1
}

/// Every module in `source` behind a `#[cfg(…)]`, with the whole cfg (its
/// parentheses balanced, at any depth) and where its attribute starts.
function cfgModules(source: string): { cfg: string; name: string; at: number }[] {
  const modules: { cfg: string; name: string; at: number }[] = []
  for (let at = source.indexOf(CFG_OPEN); at >= 0; at = source.indexOf(CFG_OPEN, at + 1)) {
    const open = at + CFG_OPEN.length
    const close = closingParen(source, open)
    if (close < 0) continue
    const module = CFG_TO_MODULE.exec(source.slice(close + 1))
    if (module) modules.push({ cfg: source.slice(open, close), name: module[1], at })
  }
  return modules
}

/// How the scan treats a module's cfg: `test` (the region reads it),
/// `mixed` (an `any(…)` of `test` and something other than a feature, which
/// the region leaves unread), `production` (no `test`, `not(test)`, or an
/// `all(…)` naming `test` only as `not(test)`), or `unknown` (`test` anywhere else, such as
/// nested under another `any(…)` or `all(…)`).
function classifyCfg(cfg: string): 'test' | 'mixed' | 'production' | 'unknown' {
  const bare = cfg.replace(/"[^"]*"/g, '""').trim()
  const namesTest = (expression: string) => /(?<![\w"-])test(?![\w"-])/.test(expression)
  if (!namesTest(bare)) return 'production'
  if (bare === 'test') return 'test'
  const call = /^(all|any|not)\s*\(([\s\S]*)\)$/.exec(bare)
  if (!call) return 'unknown'
  const members = anyMembers(call[2])
  const testMembers = members.filter(namesTest)
  if (call[1] === 'not') return members.length === 1 && members[0] === 'test' ? 'production' : 'unknown'
  if (call[1] === 'all') {
    if (testMembers.every((member) => member === 'test')) return 'test'
    if (testMembers.every((member) => /^not\s*\(\s*test\s*\)$/.test(member))) return 'production'
    return 'unknown'
  }
  if (!testMembers.every((member) => member === 'test')) return 'unknown'
  const feature = new RegExp(`^${ANY_TEST_MEMBER}$`)
  return members.every((member) => feature.test(member)) ? 'test' : 'mixed'
}

/// The modules in `source` whose cfg the scan cannot leave alone: a `mixed`
/// one must be a decision, listed in `PRODUCTION_MODULES_TESTS_BUILD` or
/// given a cfg the region reads; an `unknown` one, or a `test` one the
/// region's pattern does not match, means the scan and the tree disagree.
function undecidedCfgModules(path: string, source: string): string[] {
  const file = relative(ROOT, path).split(sep).join('/')
  const regionStart = new RegExp(`^${TEST_CFG}`)
  return cfgModules(source).flatMap(({ cfg, name, at }) => {
    const kind = classifyCfg(cfg)
    if (kind === 'mixed') return [`${file}: mod ${name}`]
    if (kind === 'unknown') return [`${file}: mod ${name}: cfg(${cfg}) cannot be classified`]
    if (kind === 'test' && !regionStart.test(source.slice(at))) return [`${file}: mod ${name}: the region misses cfg(${cfg})`]
    return []
  })
}

/// The files `#[cfg(test)] mod name;` in `path` loads, by Rust's module path
/// rules: beside a `lib.rs`, `main.rs` or `mod.rs`, else in a folder named
/// after the declaring file. A declaration whose file is not found there (a
/// `#[path]`, or one inside an inline module) is returned as missing rather
/// than dropped, so a test module the scan cannot read fails the check.
function outOfLineTestModules(
  path: string,
  source: string,
  exists: (file: string) => boolean = existsSync,
): { found: string[]; missing: string[] } {
  const file = basename(path)
  const dir = ['lib.rs', 'main.rs', 'mod.rs'].includes(file)
    ? dirname(path)
    : join(dirname(path), file.replace(/\.rs$/, ''))
  const found: string[] = []
  const missing: string[] = []
  for (const declared of source.matchAll(OUT_OF_LINE_TEST_MODULE)) {
    const name = declared[1]
    const resolved = [join(dir, `${name}.rs`), join(dir, name, 'mod.rs')].find((candidate) => exists(candidate))
    if (resolved) found.push(resolved)
    else missing.push(`${relative(ROOT, path)}: mod ${name}`)
  }
  return { found, missing }
}

const scannedRoots = rootsToScan(
  [...SCANNED_TREES, SCANNED_DOCS],
  mirrorHiddenPaths(readFileSync(MIRROR_HIDDEN_LIST, 'utf8')),
  (root) => existsSync(join(ROOT, root)),
)
const scannedPaths = scannedRoots.flatMap((tree) => filesUnder(join(ROOT, tree)))
const rustSources = scannedPaths
  .filter((path) => path.endsWith('.rs'))
  .map((path) => ({ path, source: readFileSync(path, 'utf8') }))
const testModules = rustSources.map(({ path, source }) => outOfLineTestModules(path, source))
const testModuleFiles = new Set(testModules.flatMap(({ found }) => found))
const scanned = scannedPaths
  .map((path) => ({ file: relative(ROOT, path), text: testText(path, testModuleFiles) }))
  .filter((entry): entry is { file: string; text: string } => entry.text !== null)

test('the scan reaches the captured-format fixture and the Rust test modules', () => {
  const files = scanned.map((entry) => entry.file.split(sep).join('/'))
  expect(files).toContain('crates/tsuburu-hitomi/tests/fixtures/gallery.js')
  expect(files).toContain('crates/tsuburu/src/main.rs')
})

test.skipIf(!scannedRoots.includes(SCANNED_DOCS))('the scan reaches the old plans and specs where they exist', () => {
  const files = scanned.map((entry) => entry.file.split(sep).join('/'))
  expect(files).toContain('docs/superpowers/plans/2026-09-05-search-core-and-viewer.md')
})

test('the hidden-path list is read like the Mirror workflow reads it', () => {
  const list = ['# a comment', '', 'CLAUDE.md', '.claude/', '#docs/plans/', 'docs/superpowers/'].join('\n')
  expect(mirrorHiddenPaths(`${list}\n`)).toEqual(['CLAUDE.md', '.claude/', 'docs/superpowers/'])
  expect(mirrorHiddenPaths(list)).toEqual(['CLAUDE.md', '.claude/', 'docs/superpowers/'])
  expect(mirrorHiddenPaths(`${list.replaceAll('\n', '\r\n')}\r\n`)).toEqual(['CLAUDE.md', '.claude/', 'docs/superpowers/'])
  expect(mirrorHiddenPaths(readFileSync(MIRROR_HIDDEN_LIST, 'utf8'))).toContain('docs/superpowers/')
})

test('a missing scan root is passed over only when the mirror drops it', () => {
  const hidden = ['docs/superpowers/', 'paseo.json']
  const docs = join('docs', 'superpowers')
  const present = new Set(['crates', join('docs', 'plans')])
  const exists = (root: string) => present.has(root)
  expect(rootsToScan(['crates', docs], hidden, exists)).toEqual(['crates'])
  expect(rootsToScan([join(docs, 'plans')], hidden, exists)).toEqual([])
  expect(() => rootsToScan([join('docs', 'gone')], hidden, exists)).toThrow(
    'docs/gone is missing and .github/mirror-hidden-paths does not list it',
  )
  expect(() => rootsToScan(['docs'], hidden, exists)).toThrow('docs is missing')
  expect(() => rootsToScan([join('docs', 'superpowers-old')], hidden, exists)).toThrow('is missing')
})

test('a present scan root is scanned, listed or not', () => {
  const docs = join('docs', 'superpowers')
  expect(rootsToScan(['crates', docs], ['docs/superpowers/'], () => true)).toEqual(['crates', docs])
})

test('the Rust test region starts at the test module, not at an earlier test-only item', () => {
  const source = [
    'const PINNED: &str = "digest";',
    '#[cfg(test)]',
    'fn hook() {}',
    'const MORE: &str = "digest";',
    '#[cfg(test)]',
    '#[allow(dead_code)]',
    'mod tests {',
    '}',
  ].join('\n')
  expect(testRegion(source)).toBe(['#[cfg(test)]', '#[allow(dead_code)]', 'mod tests {', '}'].join('\n'))
  expect(testRegion('#[cfg(test)]\nmod outside;\nfn main() {}')).toBeNull()
})

test('the Rust test region also starts at a cfg(all(test, …)) module or a bare test function', () => {
  const gated = ['const PINNED: &str = "digest";', '#[cfg(all(test, unix))]', 'mod private {', '}'].join('\n')
  expect(testRegion(gated)).toBe(['#[cfg(all(test, unix))]', 'mod private {', '}'].join('\n'))
  const bare = ['const PINNED: &str = "digest";', '#[tokio::test]', 'async fn works() {}'].join('\n')
  expect(testRegion(bare)).toBe(['#[tokio::test]', 'async fn works() {}'].join('\n'))
  expect(testRegion('#[test_case]\nfn not_a_test() {}')).toBeNull()
})

test('a test-support module behind cfg(any(…, test, …)) starts the region', () => {
  const support = [
    'const PINNED: &str = "digest";',
    '#[cfg(any(test, feature = "x"))]',
    'pub mod vectors {',
    '}',
    '#[cfg(test)]',
    'mod tests {',
    '}',
  ].join('\n')
  expect(testRegion(support)).toBe(support.split('\n').slice(1).join('\n'))
  const last = ['const PINNED: &str = "digest";', '#[cfg(any(feature = "x", test))]', 'mod mock {', '}'].join('\n')
  expect(testRegion(last)).toBe(['#[cfg(any(feature = "x", test))]', 'mod mock {', '}'].join('\n'))
})

test('a cfg that names test only in a string or under not(…) starts no region', () => {
  expect(testRegion('#[cfg(any(feature = "test", unix))]\nmod real {\n}')).toBeNull()
  expect(testRegion('#[cfg(all(not(test), unix))]\nmod real {\n}')).toBeNull()
  expect(testRegion('#[cfg(any(feature = "test-util"))]\nmod real {\n}')).toBeNull()
})

test('a production module that tests also build is not read as test data', () => {
  expect(testRegion('#[cfg(any(windows, test))]\nmod windows_languages {\n}')).toBeNull()
  expect(testRegion('#[cfg(any(test, unix, feature = "x"))]\nmod real {\n}')).toBeNull()
  const lib = join(ROOT, 'crates', 'example', 'src', 'lib.rs')
  const declared = '#[cfg(any(windows, test))]\nmod windows_languages;\n#[cfg(any(test, feature = "x"))]\nmod vectors;'
  expect(outOfLineTestModules(lib, declared, () => true).found).toEqual([
    join(ROOT, 'crates', 'example', 'src', 'vectors.rs'),
  ])
  const files = scanned.map((entry) => entry.file.split(sep).join('/'))
  const languages = scanned.find(
    (entry) => entry.file.split(sep).join('/') === 'crates/tsuburu-ocr/src/windows_languages.rs',
  )
  expect(files).toContain('crates/tsuburu-ocr/src/windows_languages.rs')
  expect(languages?.text.startsWith('#[cfg(test)]')).toBe(true)
})

test('every module behind a cfg naming test is read, decided or classified', () => {
  const undecided = rustSources
    .flatMap(({ path, source }) => undecidedCfgModules(path, source))
    .filter((module) => !PRODUCTION_MODULES_TESTS_BUILD.has(module))
  expect(undecided).toEqual([])
  for (const decided of PRODUCTION_MODULES_TESTS_BUILD) {
    const file = decided.slice(0, decided.indexOf(':'))
    const source = readFileSync(join(ROOT, ...file.split('/')), 'utf8')
    expect(undecidedCfgModules(join(ROOT, ...file.split('/')), source), 'a decided module is still there').toContain(
      decided,
    )
  }
})

test('a data module behind any(test, <not a feature>) is found, a test or feature one is not', () => {
  const lib = join(ROOT, 'crates', 'example', 'src', 'lib.rs')
  const source = [
    '#[cfg(any(test, unix))]',
    'pub(crate) mod vectors {',
    '}',
    '#[cfg(any(all(unix, target_os = "linux"), test))]',
    'mod linux;',
    '#[cfg(any(test, feature = "mock"))]',
    'pub mod mock {',
    '}',
    '#[cfg(any(feature = "test", unix))]',
    'mod real {',
    '}',
    '#[cfg(test)]',
    'mod tests;',
  ].join('\n')
  expect(undecidedCfgModules(lib, source)).toEqual([
    'crates/example/src/lib.rs: mod vectors',
    'crates/example/src/lib.rs: mod linux',
  ])
  expect(anyMembers('all(unix, target_os = "linux"), test')).toEqual(['all(unix, target_os = "linux")', 'test'])
})

test('a cfg is walked whole, and one naming test where the scan cannot place it fails', () => {
  const lib = join(ROOT, 'crates', 'example', 'src', 'lib.rs')
  const source = [
    '#[cfg(any(test, all(unix, not(target_os = "macos"))))]',
    'mod nested {',
    '}',
    '#[cfg(all(any(test, unix), feature = "x"))]',
    'mod inside_all;',
    '#[cfg(not(test))]',
    'mod production;',
    '#[cfg(all(unix, not(test)))]',
    'mod also_production;',
    '#[cfg(all(test, any(unix, windows)))]',
    'pub(in crate::outer) mod deep {',
    '}',
  ].join('\n')
  expect(cfgModules(source).map(({ cfg }) => cfg)).toEqual([
    'any(test, all(unix, not(target_os = "macos")))',
    'all(any(test, unix), feature = "x")',
    'not(test)',
    'all(unix, not(test))',
    'all(test, any(unix, windows))',
  ])
  expect(undecidedCfgModules(lib, source)).toEqual([
    'crates/example/src/lib.rs: mod nested',
    'crates/example/src/lib.rs: mod inside_all: cfg(all(any(test, unix), feature = "x")) cannot be classified',
  ])
})

test('an out-of-line test module whose file is not found is reported, not dropped', () => {
  const lib = join(ROOT, 'crates', 'example', 'src', 'lib.rs')
  const here = new Set([join(ROOT, 'crates', 'example', 'src', 'present.rs')])
  const source = '#[cfg(test)]\nmod present;\n#[cfg(all(test, unix))]\nmod gone;'
  expect(outOfLineTestModules(lib, source, (file) => here.has(file))).toEqual({
    found: [join(ROOT, 'crates', 'example', 'src', 'present.rs')],
    missing: [`${join('crates', 'example', 'src', 'lib.rs')}: mod gone`],
  })
})

test('every out-of-line test module declared in the tree is found', () => {
  expect(testModules.flatMap(({ missing }) => missing)).toEqual([])
})

test('an out-of-line test module is read whole', () => {
  const lib = join(ROOT, 'crates', 'tsuburu-store', 'src', 'lib.rs')
  expect(outOfLineTestModules(lib, '#[cfg(test)]\nmod system_backup;').found).toEqual([
    join(ROOT, 'crates', 'tsuburu-store', 'src', 'system_backup.rs'),
  ])
  const files = scanned.map((entry) => entry.file.split(sep).join('/'))
  expect(files).toContain('crates/tsuburu-store/src/system_backup.rs')
  const backup = scanned.find((entry) => entry.file.split(sep).join('/') === 'crates/tsuburu-store/src/system_backup.rs')
  expect(backup?.text).toBe(readFileSync(join(ROOT, 'crates', 'tsuburu-store', 'src', 'system_backup.rs'), 'utf8'))
})

/// The region falls back to the first test function, which reads a test
/// module only from there: fixture constants at its top would be skipped.
/// So every Rust source with a test function, other than a file read whole,
/// must open a test module the region recognises at or before it. A module
/// behind a cfg the region does not know fails here.
function regionFromTestFunction(path: string, source: string, readWhole: Set<string>): boolean {
  const firstTest = source.search(TEST_ATTRIBUTE)
  if (firstTest < 0 || readWhole.has(path)) return false
  if (relative(ROOT, path).split(sep).includes('tests')) return false
  const moduleStart = source.search(TEST_MODULE_START)
  return moduleStart < 0 || moduleStart > firstTest
}

test('every Rust test function sits in a test module the region starts at', () => {
  const missed = rustSources
    .filter(({ path, source }) => regionFromTestFunction(path, source, testModuleFiles))
    .map(({ path }) => relative(ROOT, path))
  expect(missed).toEqual([])
})

test('a test module behind an unknown cfg is caught by that check', () => {
  const path = join(ROOT, 'crates', 'example', 'src', 'lib.rs')
  const unknown = '#[cfg(feature = "tests")]\nmod tests {\n  #[test]\n  fn works() {}\n}'
  expect(regionFromTestFunction(path, unknown, new Set())).toBe(true)
  expect(regionFromTestFunction(path, unknown.replace('feature = "tests"', 'test'), new Set())).toBe(false)
  expect(regionFromTestFunction(path, unknown, new Set([path]))).toBe(false)
})

test.each(scanned.map((entry) => [entry.file, entry.text]))(
  '%s holds no page hash that looks captured',
  (_file, text) => {
    expect(capturedLookingHashes(text)).toEqual([])
  },
)

const galleryFixtures = scanned.filter((entry) => entry.text.startsWith(GALLERY_PREFIX))

test.each(galleryFixtures.map((entry) => [entry.file, entry.text]))(
  '%s names only invented titles, artists and work numbers',
  (_file, text) => {
    const info = JSON.parse(text.slice(GALLERY_PREFIX.length).replace(/;\s*$/, '')) as {
      title?: string | null
      japanese_title?: string | null
      artists?: { artist?: string }[] | null
      id?: string | number
      related?: number[] | null
    }
    const titles = [info.title, info.japanese_title].filter((title) => title != null)
    expect(titles.filter((title) => !INVENTED_TITLES.has(title))).toEqual([])
    const artists = (info.artists ?? []).map((entry) => entry.artist ?? '')
    expect(artists.filter((artist) => !INVENTED_ARTISTS.has(artist))).toEqual([])
    const ids = [info.id, ...(info.related ?? [])].filter((id) => id != null).map(String)
    expect(ids.filter((id) => !MADE_UP_WORK_NUMBER.test(id))).toEqual([])
  },
)

test('the check lets made-up hashes and public vectors pass and flags the rest', () => {
  const madeUp = ['0001'.repeat(16), '5eed'.repeat(15) + '53e2', '0123456789abcdef'.repeat(4)]
  const capturedLooking = createHash('sha256').update('not a page').digest('hex')
  const hello = createHash('sha256').update('hello').digest('hex')
  expect(capturedLookingHashes([...madeUp, hello, capturedLooking].join(' '))).toEqual([capturedLooking])
})
