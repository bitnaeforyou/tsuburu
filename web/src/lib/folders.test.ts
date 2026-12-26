import { describe, expect, test } from 'vitest'
import { stillThere } from './folders'

const shelves = [
  { name: 'A', works: 1 },
  { name: 'A/inner', works: 0 },
]
const works = [{ id: 777000001, folder: 'A' }, { id: 777000002, folder: 'stray' }, { id: 777000003 }]

describe('stillThere', () => {
  test('every work and the works on no shelf are always there', () => {
    expect(stillThere('all', [], [])).toBe('all')
    expect(stillThere(null, [], [])).toBeNull()
  })

  test('a known shelf, outer or inner, is kept', () => {
    expect(stillThere('A', shelves, [])).toBe('A')
    expect(stillThere('A/inner', shelves, [])).toBe('A/inner')
  })

  test('a shelf with a known shelf inside it is kept', () => {
    expect(stillThere('B', [{ name: 'B/inner', works: 0 }], [])).toBe('B')
  })

  test('a shelf a work is on is kept, though not listed', () => {
    expect(stillThere('stray', shelves, works)).toBe('stray')
  })

  test('a shelf that is none of those gives way to every work', () => {
    expect(stillThere('gone', shelves, works)).toBe('all')
    expect(stillThere('A/gone', shelves, works)).toBe('all')
  })
})
