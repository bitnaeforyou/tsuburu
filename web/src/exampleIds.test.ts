/// Interface strings, placeholders and the READMEs are public, and a work
/// number in them points every reader at one real work. Examples use numbers
/// made up for the purpose, and this keeps it that way.

import { readdirSync, readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { expect, test } from 'vitest'

const WEB = join(dirname(fileURLToPath(import.meta.url)), '..')
const LOCALES = join(WEB, 'src', 'lib', 'locales')
/// The app reads a run of five digits or more as a work number
/// (`galleryNamed` in `router.ts`), so any such run is one to the reader,
/// also after a `#`, the app's own way to write a work.
const WORK_NUMBER = /(?<![0-9A-Za-z_])[0-9]{5,}(?![0-9A-Za-z_])/g
/// Nine digits starting 777000, two orders of magnitude past the
/// seven-digit numbers hitomi issues today.
const MADE_UP = /^777000[0-9]{3}$/
/// Hard-coded `placeholder="..."` attributes; only their values are read, so
/// sizes and colours elsewhere in a component are not mistaken for numbers.
const PLACEHOLDER = /placeholder="([^"]*)"/g

function realLookingIds(text: string): string[] {
  return [...text.matchAll(WORK_NUMBER)].map((found) => found[0]).filter((id) => !MADE_UP.test(id))
}

function placeholders(text: string): string {
  return [...text.matchAll(PLACEHOLDER)].map((found) => found[1]).join('\n')
}

const files = [
  ...readdirSync(LOCALES)
    .filter((name) => name.endsWith('.ts') && !name.endsWith('.test.ts'))
    .map((name) => join('src', 'lib', 'locales', name)),
  join('..', 'README.md'),
  join('..', 'README.ko.md'),
]

const components = [join('src', 'routes', 'Downloads.svelte'), join('src', 'routes', 'Settings.svelte')]

test.each(files)('%s names no real-looking work number', (file) => {
  expect(realLookingIds(readFileSync(join(WEB, file), 'utf8'))).toEqual([])
})

test.each(components)('the placeholders in %s name no real-looking work number', (file) => {
  const found = placeholders(readFileSync(join(WEB, file), 'utf8'))
  expect(found).not.toBe('')
  expect(realLookingIds(found)).toEqual([])
})

test('the check finds five digits and more and lets the made-up ones pass', () => {
  expect(realLookingIds('like 00000, 0000000 or 777000999; #777000777; 1700; v0.6.22; #0000000')).toEqual([
    '00000',
    '0000000',
    '0000000',
  ])
})

test('only placeholder values are read from a component', () => {
  const component = '<input placeholder="…-0000000.html" /> <style>.a { color: #00000040 }</style> 1048576'
  expect(placeholders(component)).toBe('…-0000000.html')
})
