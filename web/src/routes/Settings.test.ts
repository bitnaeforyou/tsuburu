/// Adding first-screen tags, several at once with `or`.

import { tick } from 'svelte'
import { beforeEach, describe, expect, test, vi } from 'vitest'
import { fireEvent, render } from '@testing-library/svelte'
import { t } from '../lib/i18n.svelte'
import Settings from './Settings.svelte'

/// Stands in for `PUT /api/home`: answers with what it was sent.
const saving = vi.hoisted(() => vi.fn(async (tags: string[]) => ({ tags })))
const stored = vi.hoisted(() => ({ tags: [] as string[] }))

vi.mock('../lib/AppHeader.svelte', () => ({ default: () => {} }))
vi.mock('../lib/LocalePicker.svelte', () => ({ default: () => {} }))
vi.mock('../lib/CorpusOffer.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Card.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Backup.svelte', () => ({ default: () => {} }))
vi.mock('../lib/api', async (original) => {
  const real = await original<typeof import('../lib/api')>()
  // Every other section stays loading; only the first-screen tags answer.
  const pending = Object.fromEntries(
    Object.entries(real).map(([name, value]) => [
      name,
      typeof value === 'function' ? () => new Promise(() => {}) : value,
    ]),
  )
  return {
    ...pending,
    homeTags: async () => ({ tags: stored.tags }),
    setHomeTags: (tags: string[]) => saving(tags),
  }
})

async function settle() {
  for (let i = 0; i < 5; i++) {
    await Promise.resolve()
    await tick()
  }
}

async function add(draft: string) {
  const screen = render(Settings)
  await settle()
  const input = screen.getByLabelText(t('home.add'))
  await fireEvent.input(input, { target: { value: draft } })
  await fireEvent.submit(input.closest('form')!)
  await settle()
  return screen
}

describe('adding first-screen tags', () => {
  beforeEach(() => {
    saving.mockClear()
    stored.tags = []
  })

  test('adds every tag joined by or in one save', async () => {
    stored.tags = ['female:glasses']
    await add('tag:uncensored or tag:full_color')
    expect(saving).toHaveBeenCalledTimes(1)
    expect(saving).toHaveBeenCalledWith(['female:glasses', 'tag:uncensored', 'tag:full_color'])
  })

  test('skips tags already chosen', async () => {
    stored.tags = ['tag:uncensored']
    await add('tag:uncensored OR tag:full_color')
    expect(saving).toHaveBeenCalledWith(['tag:uncensored', 'tag:full_color'])
  })

  test('sends nothing when every tag is already chosen', async () => {
    stored.tags = ['a', 'b']
    await add('b or a')
    expect(saving).not.toHaveBeenCalled()
  })

  test('sends nothing for a draft of only or', async () => {
    await add(' or ')
    expect(saving).not.toHaveBeenCalled()
  })
})
