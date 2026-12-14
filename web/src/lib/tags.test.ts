/// A tag says who it is about before it says anything else.

import { describe, expect, test } from 'vitest'
import { split, splitTags } from './tags'

describe('splitting a tag', () => {
  test('takes the namespace off and remembers it', () => {
    expect(split('female:big breasts')).toEqual({ word: 'big breasts', who: 'female' })
    expect(split('male:sole male')).toEqual({ word: 'sole male', who: 'male' })
  })

  test('leaves one with no namespace alone', () => {
    expect(split('group')).toEqual({ word: 'group', who: null })
    expect(split('mmf threesome')).toEqual({ word: 'mmf threesome', who: null })
  })

  test('does not mistake a colon elsewhere for one', () => {
    expect(split('re:zero')).toEqual({ word: 're:zero', who: null })
  })
})

describe('splitting a draft into tags', () => {
  test('splits on or, whatever its case', () => {
    expect(splitTags('tag:uncensored or tag:full_color')).toEqual(['tag:uncensored', 'tag:full_color'])
    expect(splitTags('a OR b Or c')).toEqual(['a', 'b', 'c'])
  })

  test('ignores extra spaces around the parts', () => {
    expect(splitTags('  a   or    b  ')).toEqual(['a', 'b'])
  })

  test('drops what is empty', () => {
    expect(splitTags('a or or b')).toEqual(['a', 'b'])
    expect(splitTags('or a or')).toEqual(['a'])
    expect(splitTags('   ')).toEqual([])
  })

  test('keeps a single tag whole, spaces inside included', () => {
    expect(splitTags('female:big breasts')).toEqual(['female:big breasts'])
  })

  test('never splits a tag that only contains the letters', () => {
    expect(splitTags('female:horns')).toEqual(['female:horns'])
    expect(splitTags('tag:color or male:orc')).toEqual(['tag:color', 'male:orc'])
    expect(splitTags('tag:or')).toEqual(['tag:or'])
  })

  test('keeps the first of a repeated tag', () => {
    expect(splitTags('a or b or a')).toEqual(['a', 'b'])
  })
})
