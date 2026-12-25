/// The iOS shell runs from iOS 16.0, and WebKit has `color-mix()` only from
/// iOS 16.2. A declaration it cannot parse is dropped and the one before it
/// for the same property stays, so every `color-mix()` keeps such a
/// fallback. One that reads a custom property is never dropped at parse
/// time: it fails once the value is computed, after the cascade has dropped
/// the fallback, and the property falls back to its initial value. Those
/// use the role's channel token instead, which gives the same colour. A
/// custom property is never dropped at parse time either, so none may hold a
/// `color-mix()`. Only stylesheets are read declaration by declaration, so
/// `color-mix()` stays inside them: a `style:` directive or a script sets
/// one value per property, with no earlier declaration to fall back to, and
/// a `style=` attribute, whose declarations would cascade the same way, is
/// often built from interpolated values this scan cannot read.

import { existsSync, readFileSync, readdirSync } from 'node:fs'
import { dirname, join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'
import { expect, test } from 'vitest'

const SRC = dirname(fileURLToPath(import.meta.url))
const INDEX_HTML = join(SRC, '..', 'index.html')
const STYLE_BLOCK = /<style[^>]*>([\s\S]*?)<\/style>/g

function sourceFiles(folder: string, name: RegExp): string[] {
  return readdirSync(folder, { withFileTypes: true }).flatMap((entry) => {
    const path = join(folder, entry.name)
    if (entry.isDirectory()) return sourceFiles(path, name)
    return name.test(entry.name) ? [path] : []
  })
}

function stylesheets(folder: string): string[] {
  return sourceFiles(folder, /\.(svelte|css)$/)
}

/// The CSS of the `<style>` blocks of a component or `index.html`, or the
/// whole of a `.css` file, without comments.
function cssOf(path: string, source: string): string {
  const css = path.endsWith('.css')
    ? source
    : [...source.matchAll(STYLE_BLOCK)].map((found) => found[1]).join('\n')
  return css.replace(/\/\*[\s\S]*?\*\//g, '')
}

/// Every `color-mix()` declaration in `css` that would leave WebKit before
/// iOS 16.2 without a colour, with the reason.
function unguardedMixes(css: string): string[] {
  const found: string[] = []
  for (const [, body] of css.matchAll(/\{([^{}]*)\}/g)) {
    const declarations = body
      .split(';')
      .map((declaration) => declaration.trim())
      .filter(Boolean)
    declarations.forEach((declaration, at) => {
      if (!/color-mix\(/.test(declaration)) return
      const property = declaration.slice(0, declaration.indexOf(':')).trim()
      if (property.startsWith('--')) {
        found.push(`${declaration}: a custom property keeps it unparsed, so no fallback can hold`)
        return
      }
      if (/var\(/.test(declaration)) {
        found.push(`${declaration}: reads a custom property, so no fallback can hold; use the -rgb channel token`)
        return
      }
      const before = declarations[at - 1] ?? ''
      const fallback = before.slice(0, before.indexOf(':')).trim() === property && !/color-mix\(/.test(before)
      if (!fallback) found.push(`${declaration}: no ${property} declared just before it`)
    })
  }
  return found
}

const sheets = [...stylesheets(SRC), ...(existsSync(INDEX_HTML) ? [INDEX_HTML] : [])].map((path) => ({
  file: relative(SRC, path),
  css: cssOf(path, readFileSync(path, 'utf8')),
}))

test('every color-mix() in web/src and index.html has a fallback WebKit before iOS 16.2 keeps', () => {
  const mixes = sheets.filter(({ css }) => /color-mix\(/.test(css))
  expect(mixes.length, 'the scan reaches the busy buttons').toBeGreaterThan(0)
  expect(sheets.flatMap(({ file, css }) => unguardedMixes(css).map((problem) => `${file}: ${problem}`))).toEqual([])
})

test('the check flags a mix without a fallback and a mix that reads a custom property', () => {
  expect(unguardedMixes('a { color: red; color: color-mix(in srgb, currentColor 50%, transparent); }')).toEqual([])
  expect(unguardedMixes('a { color: color-mix(in srgb, currentColor 50%, transparent); }')).toHaveLength(1)
  expect(
    unguardedMixes('a { border-color: red; color: color-mix(in srgb, currentColor 50%, transparent); }'),
  ).toHaveLength(1)
  expect(
    unguardedMixes(
      'a { background: rgb(var(--bg-rgb) / 70%); background: color-mix(in srgb, var(--bg) 70%, transparent); }',
    ),
  ).toHaveLength(1)
})

/// Whether `source` holds a `color-mix()` outside its `<style>` blocks: in a
/// `style=` attribute, a `style:` directive or a string script sets.
function mixesOutsideStylesheets(source: string): boolean {
  return /color-mix\(/.test(source.replace(STYLE_BLOCK, ''))
}

test('no color-mix() sits in markup or script, where the scan cannot check its fallback', () => {
  const files = [
    ...sourceFiles(SRC, /\.(svelte|ts)$/).filter((path) => !path.endsWith('.test.ts')),
    ...(existsSync(INDEX_HTML) ? [INDEX_HTML] : []),
  ]
  expect(files.some((path) => path.endsWith('.svelte')), 'the scan reaches the components').toBe(true)
  const mixed = files.filter((path) => mixesOutsideStylesheets(readFileSync(path, 'utf8')))
  expect(mixed.map((path) => relative(SRC, path))).toEqual([])
})

test('the check flags a mix in a custom property, a style attribute, a style directive or a page style block', () => {
  expect(unguardedMixes(':root { --tint: red; --tint: color-mix(in srgb, red 50%, blue); }')).toHaveLength(1)
  const attribute = '<div style="color: red; color: color-mix(in srgb, red 50%, blue)"></div>'
  expect(mixesOutsideStylesheets(attribute)).toBe(true)
  expect(mixesOutsideStylesheets('<div style:color={`color-mix(in srgb, red ${n}%, blue)`}></div>')).toBe(true)
  const styleBlock = '<div></div>\n<style>\n  a { color: red; color: color-mix(in srgb, red 50%, blue); }\n</style>'
  expect(mixesOutsideStylesheets(styleBlock)).toBe(false)
  const page = '<head><style>a { color: color-mix(in srgb, red 50%, blue); }</style></head>'
  expect(unguardedMixes(cssOf('index.html', page))).toHaveLength(1)
})

const APP_CSS = readFileSync(join(SRC, 'app.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')

/// The custom properties one `:root` block sets, in source order.
function rootBlocks(css: string): Map<string, string>[] {
  return [...css.matchAll(/:root\s*\{([^{}]*)\}/g)].map(
    ([, body]) =>
      new Map(
        [...body.matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)].map(([, name, value]) => [name, value.trim()]),
      ),
  )
}

function channels(hex: string): string {
  const digits = hex.replace('#', '')
  return [0, 2, 4].map((at) => parseInt(digits.slice(at, at + 2), 16)).join(' ')
}

// The tokens are written out by hand, so a role that changes colour in one
// scheme would leave its fallback the old colour without this.
test('each channel token equals its role in both colour schemes', () => {
  const [primitives, light, dark] = rootBlocks(APP_CSS)
  const resolve = (value: string) => primitives.get(value.match(/^var\((--[\w-]+)\)$/)?.[1] ?? '') ?? value
  const tokens = [...light.keys()].filter((name) => name.endsWith('-rgb'))
  expect(tokens.length, 'the light scheme sets channel tokens').toBeGreaterThan(0)
  for (const scheme of [light, dark]) {
    for (const token of tokens) {
      const role = token.replace(/-rgb$/, '')
      expect(scheme.get(token), `${token} is set in both schemes`).toBeDefined()
      expect(scheme.get(token), token).toBe(channels(resolve(scheme.get(role)!)))
    }
  }
})
