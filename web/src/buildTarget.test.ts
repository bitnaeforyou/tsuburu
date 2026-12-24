/// The bundle has to parse in the oldest WebKit the iOS shell runs on.

import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { expect, test } from 'vitest'

// The iOS deployment target is 14.0. Built for es2022, the bundle kept
// class fields and private methods, which Safari 14.0 cannot parse, so the
// app would not start there at all. Read as text: the config loads esbuild,
// which refuses to run in the jsdom environment the tests share.
test('the build is lowered for Safari 14', () => {
  const config = readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', 'vite.config.ts'), 'utf8')
  expect(config).toMatch(/^\s*target: \['es2020', 'safari14'\],$/m)
  expect(config.match(/^\s*target:/gm)).toHaveLength(1)
})
