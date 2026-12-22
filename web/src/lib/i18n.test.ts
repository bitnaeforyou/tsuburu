import { beforeEach, describe, expect, test } from 'vitest'
import { i18n, kindName } from './i18n.svelte'

describe('the name of a kind of work', () => {
  beforeEach(() => i18n.set('en'))

  test('is the translation when there is one', () => {
    expect(kindName('manga')).toBe('Manga')
  })

  test('is the kind as hitomi wrote it when there is none', () => {
    expect(kindName('anthology')).toBe('anthology')
  })
})
