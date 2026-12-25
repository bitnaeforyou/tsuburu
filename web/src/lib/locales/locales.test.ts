/// The catalogues only work if they agree: the same keys, the same
/// placeholders, and nothing in the interface asking for a key nobody wrote.

import { readdirSync, readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, test } from 'vitest'
import { en } from './en'
import { ja } from './ja'
import { ko } from './ko'

const source = join(dirname(fileURLToPath(import.meta.url)), '..', '..')
const catalogues = { ko, ja } as const

function placeholders(message: string): string[] {
  return [...message.matchAll(/\{(\w+)\}/g)].map((found) => found[1]).sort()
}

function files(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry): string[] => {
    const path = join(dir, entry.name)
    if (entry.isDirectory()) return files(path)
    return /\.(svelte|ts)$/.test(entry.name) ? [path] : []
  })
}

describe.each(Object.entries(catalogues))('%s', (_name, catalogue) => {
  test('says everything English says, and nothing else', () => {
    expect(Object.keys(catalogue).sort()).toEqual(Object.keys(en).sort())
  })

  test('leaves nothing blank', () => {
    for (const [key, message] of Object.entries(catalogue)) {
      expect(message.trim(), key).not.toBe('')
    }
  })

  test('keeps the values a message is given', () => {
    for (const [key, message] of Object.entries(catalogue)) {
      expect(placeholders(message), key).toEqual(placeholders(en[key as keyof typeof en]))
    }
  })
})

test('every key the interface asks for exists', () => {
  const asked = new Set<string>()
  for (const path of files(source)) {
    if (path.includes('/locales/')) continue
    for (const found of readFileSync(path, 'utf8').matchAll(/\bt\(\s*'([\w.]+)'/g)) {
      asked.add(found[1])
    }
  }

  expect(asked.size).toBeGreaterThan(20)
  expect([...asked].filter((key) => !(key in en))).toEqual([])
})

// Each catalogue's own words for Settings and for the app, so a sentence can
// be checked for pointing the reader somewhere without fixing its wording.
const everyCatalogue = [
  { name: 'en', catalogue: en, settings: 'Settings' },
  { name: 'ko', catalogue: ko, settings: '설정' },
  { name: 'ja', catalogue: ja, settings: '設定' },
] as const

describe.each(everyCatalogue)('$name', ({ catalogue, settings }) => {
  // With every embedder failure coded, the uncoded fallback in a meaning
  // search is shown only when tsuburu itself did not answer, so it may not
  // put the blame on the embedding server alone.
  test('a meaning search with no answer names tsuburu as well as the server', () => {
    expect(catalogue['error.embedderNetwork']).toContain('tsuburu')
    expect(catalogue['error.embedderNetwork']).toContain(settings)
  })

  // The Search screen has no field for the address, so the sentence says
  // where it is fixed.
  test('an unusable embedding server address says where to fix it', () => {
    expect(catalogue['error.code.bad_embedder_url']).toContain(settings)
  })
})
