/// Handing on the numbers of downloaded works.

import { describe, expect, test } from 'vitest'
import { numberList } from './downloads'
import { galleriesNamed } from './router'

describe('numberList', () => {
  test('separates numbers with commas', () => {
    expect(numberList([4183648, 4183650])).toBe('4183648, 4183650')
  })

  test('is what the box that takes numbers reads back', () => {
    expect(galleriesNamed(numberList([4183648, 4183650])).ids).toEqual([4183648, 4183650])
  })
})
