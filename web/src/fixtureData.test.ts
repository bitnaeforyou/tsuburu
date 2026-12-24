/// Fixtures and test rows are public, and data captured from a real work
/// (its title, artist or page hashes) points every reader at that work.
/// Tests use invented data, and this keeps the cheap-to-spot part that way:
/// page-sized hashes and the captured-format gallery fixtures.

import { createHash } from 'node:crypto'
import { readdirSync, readFileSync } from 'node:fs'
import { dirname, join, relative, sep } from 'node:path'
import { fileURLToPath } from 'node:url'
import { expect, test } from 'vitest'

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..')
const SCANNED_TREES = ['crates', join('mobile', 'src-tauri', 'src'), join('web', 'src')]
/// The old plans and specs quote test code, and the mirror publishes them.
const SCANNED_DOCS = join('docs', 'superpowers')
const SKIPPED_DIRS = new Set(['target', 'node_modules', 'dist', 'gen'])

/// A `#[cfg(test)]` on a single item (a helper, a hook) can sit well above
/// the test module, so the test region starts at the one that opens a module.
const TEST_MODULE_START = /#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([a-z]+\))?\s+)?mod\s+\w+\s*\{/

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

function filesUnder(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name)
    if (entry.isDirectory()) return SKIPPED_DIRS.has(entry.name) ? [] : filesUnder(path)
    return [path]
  })
}

/// The part of a file that is test data: all of a file under `tests/`, a
/// web test or an old plan or spec, and in Rust sources what follows the
/// first `#[cfg(test)]` module, which is where this repository keeps its tests.
function testText(path: string): string | null {
  const parts = relative(ROOT, path).split(sep)
  const text = () => readFileSync(path, 'utf8')
  if (parts.includes('tests') && /\.(rs|js|json|txt)$/.test(path)) return text()
  if (path.endsWith('.test.ts')) return text()
  if (path.endsWith('.md')) return text()
  if (path.endsWith('.rs')) return testRegion(text())
  return null
}

function testRegion(source: string): string | null {
  const at = source.search(TEST_MODULE_START)
  return at < 0 ? null : source.slice(at)
}

const scanned = [...SCANNED_TREES, SCANNED_DOCS]
  .flatMap((tree) => filesUnder(join(ROOT, tree)))
  .map((path) => ({ file: relative(ROOT, path), text: testText(path) }))
  .filter((entry): entry is { file: string; text: string } => entry.text !== null)

test('the scan reaches the captured-format fixture and the Rust test modules', () => {
  const files = scanned.map((entry) => entry.file.split(sep).join('/'))
  expect(files).toContain('crates/tsuburu-hitomi/tests/fixtures/gallery.js')
  expect(files).toContain('crates/tsuburu/src/main.rs')
  expect(files).toContain('docs/superpowers/plans/2026-09-05-search-core-and-viewer.md')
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
