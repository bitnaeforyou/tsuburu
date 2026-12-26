/// A number is an address, not a search term. These say which is which.

import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { beforeEach, describe, expect, test } from 'vitest'
import { remember } from './preferences'
import {
  canPickOrder,
  defaultSearch,
  effectiveOrder,
  galleriesNamed,
  galleryNamed,
  parse,
  toArtist,
  toSearch,
  type SearchState,
} from './router'

describe('a query that names a gallery', () => {
  test('is a bare number long enough to be one', () => {
    expect(galleryNamed('777000777')).toBe(777000777)
    expect(galleryNamed('  777000777  ')).toBe(777000777)
    expect(galleryNamed('#777000777')).toBe(777000777)
    // Five digits is the shortest run read as a gallery, so this stays short.
    expect(galleryNamed('12345')).toBe(12345)
  })

  test('is an address with one in it', () => {
    expect(galleryNamed('https://hitomi.la/doujinshi/some-title-korean-777000777.html')).toBe(777000777)
    expect(galleryNamed('hitomi.la/reader/777000777.html')).toBe(777000777)
    expect(galleryNamed('https://hitomi.la/galleries/777000777.html#3')).toBe(777000777)
    expect(galleryNamed('https://hitomi.la/cg/title-777000999.html?x=1')).toBe(777000999)
  })
})

describe('a query that does not', () => {
  test('is words, however many numbers are in them', () => {
    expect(galleryNamed('korean')).toBeNull()
    expect(galleryNamed('777000777 glasses')).toBeNull()
    expect(galleryNamed('')).toBeNull()
    expect(galleryNamed('   ')).toBeNull()
  })

  test('is a number short enough to be a year or a volume', () => {
    expect(galleryNamed('2024')).toBeNull()
    expect(galleryNamed('3')).toBeNull()
  })

  test('is somebody else"s address', () => {
    expect(galleryNamed('https://example.test/doujinshi/title-777000777.html')).toBeNull()
    expect(galleryNamed('https://nothitomi.la/777000777.html')).toBeNull()
  })
})

describe('a pasted list of works', () => {
  test('is split however it was written', () => {
    expect(galleriesNamed('100, 200').ids).toEqual([100, 200])
    expect(galleriesNamed('777000881\n777000882 777000884,').ids).toEqual([777000881, 777000882, 777000884])
  })

  test('takes hitomi addresses and leaves out repeats', () => {
    const found = galleriesNamed('https://hitomi.la/doujinshi/title-777000777.html #777000777 777000779')
    expect(found.ids).toEqual([777000777, 777000779])
  })

  test('says what it could not read', () => {
    expect(galleriesNamed('777000777, banana').unknown).toEqual(['banana'])
    expect(galleriesNamed('  ').ids).toEqual([])
  })
})

describe('the order in the address', () => {
  beforeEach(() => remember({ language: 'all', kind: 'all', order: 'default' }))

  const searched = (hash: string) => {
    const route = parse(hash)
    if (route.name !== 'search') throw new Error(`not a search: ${hash}`)
    return route
  }

  test('is left out while it is the usual one', () => {
    expect(toSearch({ query: 'glasses', order: 'default' })).toBe('#/?q=glasses')
    expect(searched('#/?q=glasses').order).toBe('default')
  })

  test('says lowest number first when that is not the usual one', () => {
    const to = toSearch({ query: 'glasses', order: 'asc' })
    expect(to).toBe('#/?q=glasses&order=asc')
    expect(searched(to).order).toBe('asc')
  })

  test('takes the preference when the address says nothing', () => {
    remember({ order: 'asc' })
    expect(searched('#/?q=glasses').order).toBe('asc')
    expect(toSearch({ query: 'glasses', order: 'asc' })).toBe('#/?q=glasses')
  })

  test('says the default outright when the preference is lowest number first', () => {
    remember({ order: 'asc' })
    const shown = searched('#/?q=glasses')
    const to = toSearch({ ...shown, order: 'default' })
    expect(to).toBe('#/?q=glasses&order=default')
    expect(to).not.toBe(toSearch(shown))
    expect(searched(to).order).toBe('default')
  })

  test('ignores a value it does not know', () => {
    remember({ order: 'asc' })
    expect(searched('#/?q=glasses&order=sideways').order).toBe('asc')
  })
})

describe('the order a search is asked in', () => {
  const asked = (changes: Partial<SearchState>): SearchState => ({
    ...defaultSearch,
    query: 'glasses',
    order: 'asc',
    ...changes,
  })

  test.each<[string, Partial<SearchState>, 'default' | 'asc']>([
    ['tag search by date', { scope: 'hitomi' }, 'asc'],
    ['every source by date', { scope: 'all' }, 'asc'],
    ['an included word beside an exclusion', { query: '-yaoi glasses' }, 'asc'],
    ['a lone dash, which leaves nothing out', { query: '-' }, 'asc'],
    ['dialogue word for word', { scope: 'dialogue', mode: 'words' }, 'asc'],
    ['the reader kept the default', { order: 'default' }, 'default'],
    ['an empty box, browsing', { query: '' }, 'default'],
    ['a box of spaces', { query: '   ' }, 'default'],
    ['exclusions only', { query: '-yaoi -futanari' }, 'default'],
    ['a popularity sort', { sort: 'week' }, 'default'],
    ['a popularity sort over every source', { scope: 'all', sort: 'today' }, 'default'],
    ['the local snapshot', { scope: 'local' }, 'default'],
    ['dialogue by meaning', { scope: 'dialogue', mode: 'meaning' }, 'default'],
    ['dialogue with an empty box', { scope: 'dialogue', query: '  ' }, 'default'],
  ])('%s', (_name, changes, expected) => {
    expect(effectiveOrder(asked(changes))).toBe(expected)
  })

  test('the choice is offered exactly where it could apply', () => {
    expect(canPickOrder(asked({ order: 'default' }))).toBe(true)
    expect(canPickOrder(asked({ order: 'default', sort: 'month' }))).toBe(false)
    expect(canPickOrder(asked({ order: 'default', scope: 'local' }))).toBe(false)
    expect(canPickOrder(asked({ order: 'default', query: '-yaoi' }))).toBe(false)
    expect(canPickOrder(asked({ order: 'default', scope: 'dialogue', mode: 'meaning' }))).toBe(false)
    expect(canPickOrder(asked({ order: 'default', scope: 'dialogue', query: '' }))).toBe(false)
    expect(canPickOrder(asked({ order: 'default', scope: 'dialogue', query: '좋아' }))).toBe(true)
  })
})

describe('a name in the address that is not valid percent-encoding', () => {
  test('is taken as written rather than failing to read the address', () => {
    expect(parse('#/artist/%')).toEqual({ name: 'artist', artist: '%' })
    expect(parse('#/series/50%off')).toEqual({ name: 'series', series: '50%off' })
    expect(parse('#/keyword/%E0%A4%A')).toEqual({ name: 'keyword', word: '%E0%A4%A' })
  })

  test('is still decoded when it is valid', () => {
    expect(parse(toArtist('a b%'))).toEqual({ name: 'artist', artist: 'a b%' })
  })
})

describe('a page in a gallery address', () => {
  const page = (hash: string) => {
    const route = parse(hash)
    if (route.name !== 'gallery') throw new Error(`not a gallery: ${hash}`)
    return route.page
  }

  test('is read when it is a whole number', () => {
    expect(page('#/g/1?p=0')).toBe(0)
    expect(page('#/g/1?p=12')).toBe(12)
    expect(page('#/g/1')).toBeNull()
  })

  test('is left out when it is not a whole number', () => {
    expect(page('#/g/1?p=1.5')).toBeNull()
    expect(page('#/g/1?p=x')).toBeNull()
    expect(page('#/g/1?p=Infinity')).toBeNull()
  })
})

describe('the addresses the iOS shell takes for the reader', () => {
  // The shell turns the back swipe off on these by reading the address
  // itself (`mobile/src-tauri/src/back_swipe.rs`), against the same list.
  const listed = readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'readerAddresses.txt'), 'utf8')
    // A Windows checkout ends each line with CRLF.
    .split(/\r?\n/)
    .filter((line) => line.trim() !== '')
    .map((line) => {
      const [kind, fragment] = line.split(' ')
      return { kind, fragment }
    })

  test('are listed', () => {
    expect(listed.length).toBeGreaterThan(0)
    expect(listed.every(({ kind }) => kind === 'reader' || kind === 'elsewhere')).toBe(true)
  })

  test.each(listed)('$kind: $fragment', ({ kind, fragment }) => {
    const route = parse(`#${fragment}`)
    const reading = route.name === 'gallery' && route.page !== null
    expect(reading).toBe(kind === 'reader')
  })
})
