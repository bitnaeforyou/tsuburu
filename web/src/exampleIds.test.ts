/// Interface strings and the READMEs are public, and a work number in them
/// points every reader at one real work. Examples use numbers made up for
/// the purpose, and this keeps it that way.

import { readdirSync, readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { expect, test } from 'vitest'

const WEB = join(dirname(fileURLToPath(import.meta.url)), '..')
const LOCALES = join(WEB, 'src', 'lib', 'locales')
/// hitomi numbers its works with up to seven digits today; a run of six to
/// eight could be one. Nine-digit fakes such as 777000777 are out of range.
const PLAUSIBLE_WORK_ID = /(?<![0-9A-Za-z_])[0-9]{6,8}(?![0-9A-Za-z_])/g
const MADE_UP = new Set(['1234567', '7654321'])

function plausibleIds(text: string): string[] {
  return [...text.matchAll(PLAUSIBLE_WORK_ID)].map((found) => found[0]).filter((id) => !MADE_UP.has(id))
}

const files = [
  ...readdirSync(LOCALES)
    .filter((name) => name.endsWith('.ts') && !name.endsWith('.test.ts'))
    .map((name) => join('src', 'lib', 'locales', name)),
  join('..', 'README.md'),
  join('..', 'README.ko.md'),
]

test.each(files)('%s names no plausible work number', (file) => {
  expect(plausibleIds(readFileSync(join(WEB, file), 'utf8'))).toEqual([])
})

test('the check finds a seven-digit run and lets the made-up ones pass', () => {
  expect(plausibleIds('like 0000000, or 1234567 and 7654321; 777000777; v0.6.22; #a1b2c3d')).toEqual(['0000000'])
})
