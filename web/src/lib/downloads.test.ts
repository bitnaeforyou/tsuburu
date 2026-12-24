/// Handing on the numbers of downloaded works.

import { describe, expect, test } from 'vitest'
import { numberList } from './downloads'
import { galleriesNamed } from './router'

describe('numberList', () => {
  test('separates numbers with commas', () => {
    expect(numberList([777000777, 777000779])).toBe('777000777, 777000779')
  })

  test('is what the box that takes numbers reads back', () => {
    expect(galleriesNamed(numberList([777000777, 777000779])).ids).toEqual([777000777, 777000779])
  })
})
