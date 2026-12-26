/// Finding among what is downloaded, and copying what was found.

import { tick } from 'svelte'
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { fireEvent, render } from '@testing-library/svelte'
import type { DownloadItem, DownloadsFound } from '../lib/api'
import { i18n, t } from '../lib/i18n.svelte'
import Downloads from './Downloads.svelte'

const item = (id: number, title: string, running = false): DownloadItem => ({
  id,
  title,
  language: 'korean',
  pages: 10,
  have: 10,
  bytes: 1024,
  added_at: id,
  complete: !running,
  job: { running, wanted: 0, fetched: 0, failed: 0, error: null },
})

const STARTING = [item(777000201, '여름 방학'), item(777000202, '겨울 방학'), item(777000100, 'Summer')]

const copied = vi.hoisted(() => vi.fn())
/// Stands in for `GET /api/downloads/search`: called with the query, answers
/// whatever the test hands it.
const finding = vi.hoisted(() => vi.fn<(q: string) => Promise<DownloadsFound>>())
/// What `GET /api/downloads` lists; a test may change it between polls.
const listed = vi.hoisted(() => ({ items: [] as DownloadItem[] }))
/// Stands in for `POST /api/downloads/<id>`; by default it never answers.
const starting = vi.hoisted(() => vi.fn<(id: number) => Promise<{ id: number; wanted: number }>>())
/// Stands in for `DELETE /api/downloads/<id>`; the list itself stays as it was.
const removing = vi.hoisted(() => vi.fn(async (id: number) => ({ removed: id > 0 })))

vi.mock('../lib/clipboard', () => ({
  copy: async (text: string) => {
    copied(text)
    return true
  },
}))
vi.mock('../lib/AppHeader.svelte', () => ({ default: () => {} }))
vi.mock('../lib/Card.svelte', () => ({ default: () => {} }))
vi.mock('../lib/api', async (original) => ({
  ...(await original<typeof import('../lib/api')>()),
  downloads: async () => ({ items: listed.items, bytes: 3072 }),
  folders: async () => [],
  findDownloads: (q: string) => finding(q),
  startDownload: (id: number) => starting(id),
  removeDownload: (id: number) => removing(id),
}))

const TYPING_PAUSE = 250
const FILLING_POLL = 2000

const answered = (ids: number[], more: Partial<DownloadsFound> = {}): DownloadsFound => ({
  ids,
  untagged: 0,
  filling: false,
  ...more,
})

/// An answer the test lets go of when it chooses.
function held() {
  let give: (found: DownloadsFound) => void = () => {}
  const promise = new Promise<DownloadsFound>((resolve) => (give = resolve))
  return { promise, give }
}

/// Lets time pass, and whatever was waiting on it settle - including an ask
/// the passing time itself scheduled for right away. The fake clock moves a
/// zero delay set while it is ticking one millisecond on, hence the extra one.
async function pass(ms = 0) {
  await vi.advanceTimersByTimeAsync(ms)
  await tick()
  await vi.advanceTimersByTimeAsync(1)
}

async function opened() {
  const screen = render(Downloads)
  await pass()
  const box = screen.getByRole('searchbox')
  const copyAll = screen.getByRole('button', { name: t('copy.all') })
  const shown = () => screen.container.querySelectorAll('.entry').length
  const busy = () => screen.container.querySelector('[aria-busy="true"]') !== null
  const type = async (text: string) => {
    await fireEvent.input(box, { target: { value: text } })
  }
  return { screen, copyAll, shown, busy, type }
}

beforeEach(() => {
  // The find is kept on the entry, and one test's must not be the next's.
  history.replaceState(null, '')
  vi.useFakeTimers()
  listed.items = STARTING
  copied.mockClear()
  removing.mockClear()
  finding.mockReset()
  finding.mockResolvedValue(answered([]))
  starting.mockReset()
  starting.mockReturnValue(new Promise(() => {}))
})

afterEach(() => vi.useRealTimers())

describe('the downloads list', () => {
  test('shows everything, without asking, while the box is blank', async () => {
    const { shown, type } = await opened()
    expect(shown()).toBe(3)
    await type('   ')
    await pass(TYPING_PAUSE * 2)
    expect(shown()).toBe(3)
    expect(finding).not.toHaveBeenCalled()
  })

  test('copies every number, separated by commas', async () => {
    const { copyAll } = await opened()
    await fireEvent.click(copyAll)
    await pass()
    expect(copied).toHaveBeenCalledWith('777000202, 777000201, 777000100')
  })

  test('a tag search lists only what the server found, and copies only that', async () => {
    finding.mockResolvedValue(answered([777000201, 777000100]))
    const { screen, copyAll, shown, type } = await opened()
    await type('female:glasses -yaoi')
    await pass(TYPING_PAUSE)
    expect(shown()).toBe(2)
    expect(finding).toHaveBeenCalledWith('female:glasses -yaoi')
    expect(screen.getByText(/2 found/)).toBeInTheDocument()
    await fireEvent.click(copyAll)
    await pass()
    expect(copied).toHaveBeenCalledWith('777000201, 777000100')
  })

  test('asks once a word is typed, not at every key', async () => {
    const { type } = await opened()
    await type('g')
    await pass(100)
    await type('gl')
    await pass(100)
    await type('glasses')
    await pass(TYPING_PAUSE)
    expect(finding).toHaveBeenCalledTimes(1)
    expect(finding).toHaveBeenCalledWith('glasses')
  })

  test('waits for a first answer rather than showing everything', async () => {
    const answer = held()
    finding.mockReturnValue(answer.promise)
    const { screen, shown, type } = await opened()
    await type('glasses')
    expect(shown()).toBe(0)
    expect(screen.getByText(t('common.loading'))).toHaveAttribute('role', 'status')
    await pass(TYPING_PAUSE)
    answer.give(answered([777000202]))
    await pass()
    expect(shown()).toBe(1)
    expect(screen.queryByText(t('common.loading'))).toBeNull()
  })

  test('keeps the last answer on screen, marked busy, while the next is asked for', async () => {
    const next = held()
    finding.mockImplementation((q) => (q === 'glasses' ? Promise.resolve(answered([777000201, 777000202])) : next.promise))
    const { screen, shown, busy, type } = await opened()
    await type('glasses')
    await pass(TYPING_PAUSE)
    expect(shown()).toBe(2)
    expect(busy()).toBe(false)

    await type('glasses summer')
    expect(shown()).toBe(2)
    expect(busy()).toBe(true)
    expect(screen.queryByText(t('common.loading'))).toBeNull()

    await pass(TYPING_PAUSE)
    next.give(answered([777000100]))
    await pass()
    expect(shown()).toBe(1)
    expect(busy()).toBe(false)
  })

  test('an answer to what the box used to say is not shown', async () => {
    const late = held()
    finding.mockImplementation((q) => (q === 'glasses' ? late.promise : Promise.resolve(answered([777000100]))))
    const { shown, type } = await opened()
    await type('glasses')
    await pass(TYPING_PAUSE)
    expect(finding).toHaveBeenCalledWith('glasses')
    await type('summer')
    await pass(TYPING_PAUSE)
    expect(shown()).toBe(1)
    late.give(answered([777000201, 777000202]))
    await pass()
    expect(shown()).toBe(1)
  })

  test('an answer that arrives after the box was cleared is not shown', async () => {
    const late = held()
    finding.mockReturnValue(late.promise)
    const { shown, type } = await opened()
    await type('glasses')
    await pass(TYPING_PAUSE)
    await type('')
    late.give(answered([]))
    await pass()
    expect(shown()).toBe(3)
  })

  test('says, politely, how many have no tags and that tags are being read', async () => {
    finding.mockResolvedValue(answered([777000201], { untagged: 2, filling: true }))
    const { screen, type } = await opened()
    await type('glasses')
    await pass(TYPING_PAUSE)
    const note = screen.getByText(new RegExp(t('downloads.filling')))
    expect(note).toHaveAttribute('role', 'status')
    expect(note).toHaveTextContent(t('downloads.untagged', { n: 2 }))
  })

  test('asks again while tags are being read, and stops once they are', async () => {
    finding
      .mockResolvedValueOnce(answered([777000201], { untagged: 1, filling: true }))
      .mockResolvedValue(answered([777000201, 777000202]))
    const { screen, shown, type } = await opened()
    await type('glasses')
    await pass(TYPING_PAUSE)
    expect(shown()).toBe(1)
    await pass(FILLING_POLL)
    expect(shown()).toBe(2)
    expect(screen.queryByText(t('downloads.filling'))).toBeNull()
    await pass(FILLING_POLL * 3)
    expect(finding).toHaveBeenCalledTimes(2)
  })

  test('keeps asking while tags are being read, past an ask that failed', async () => {
    finding
      .mockResolvedValueOnce(answered([777000201], { untagged: 1, filling: true }))
      .mockRejectedValueOnce(new Error('server went away'))
      .mockResolvedValue(answered([777000201, 777000202]))
    const { shown, type } = await opened()
    await type('glasses')
    await pass(TYPING_PAUSE)
    await pass(FILLING_POLL)
    expect(finding).toHaveBeenCalledTimes(2)
    await pass(FILLING_POLL)
    expect(finding).toHaveBeenCalledTimes(3)
    expect(shown()).toBe(2)
  })

  test('asks again when a work is downloaded or deleted', async () => {
    listed.items = [...STARTING, item(777000300, 'Running', true)]
    finding.mockResolvedValue(answered([777000201]))
    const { type } = await opened()
    await type('glasses')
    await pass(TYPING_PAUSE)
    expect(finding).toHaveBeenCalledTimes(1)

    // The job poll reloads while one is running; the same works ask nothing new.
    await pass(FILLING_POLL)
    expect(finding).toHaveBeenCalledTimes(1)

    listed.items = [...STARTING, item(777000300, 'Running', true), item(777000301, 'New')]
    await pass(FILLING_POLL)
    expect(finding).toHaveBeenCalledTimes(2)
  })

  test('says so when nothing answers', async () => {
    const { screen, shown, type } = await opened()
    await type('없는 제목')
    await pass(TYPING_PAUSE)
    expect(screen.getByText(t('downloads.noMatch'))).toBeInTheDocument()
    expect(shown()).toBe(0)
  })
})

// Placeholder text only. A typed piece that is not a work number is said
// back as typed, in the `lang` of its script, so a Hangul one under the
// Japanese interface keeps whole words.
describe.each(['en', 'ko', 'ja'] as const)('a list of numbers under the %s interface', (locale) => {
  const KOREAN = '번호가아닌한국어자리표시자'
  beforeEach(() => i18n.set(locale))
  afterEach(() => i18n.set('en'))

  test('says back what was not a number as typed', async () => {
    const { screen } = await opened()
    const box = screen.getByLabelText(t('downloads.byNumber'))
    await fireEvent.input(box, { target: { value: `${STARTING[0].id} ${KOREAN}` } })
    await fireEvent.submit(box.closest('form')!)
    await pass()
    const status = screen.container.querySelector('.started')!
    expect(status.textContent?.trim()).toBe(
      `${t('downloads.queuedHad', { n: 1 })} · ${t('downloads.queuedUnknown', { list: KOREAN })}`,
    )
    const typed = status.querySelector('.content-lang')
    expect(typed?.textContent).toBe(KOREAN)
    expect(typed?.getAttribute('lang')).toBe('ko')
  })

  test('names what was typed when nothing in the list is a number', async () => {
    const { screen } = await opened()
    const box = screen.getByLabelText(t('downloads.byNumber'))
    await fireEvent.input(box, { target: { value: KOREAN } })
    await fireEvent.submit(box.closest('form')!)
    await pass()
    const status = screen.container.querySelector('.started')!
    expect(status.textContent?.trim()).toBe(
      `${t('downloads.queuedNone')} · ${t('downloads.queuedUnknown', { list: KOREAN })}`,
    )
    expect(status.querySelector('.content-lang')?.getAttribute('lang')).toBe('ko')
  })

  test('keeps the last answer until the next one is ready', async () => {
    const { screen } = await opened()
    const box = screen.getByLabelText(t('downloads.byNumber'))
    await fireEvent.input(box, { target: { value: `${STARTING[0].id} ${KOREAN}` } })
    await fireEvent.submit(box.closest('form')!)
    await pass()
    const status = screen.container.querySelector('.started')!
    const first = status.textContent?.trim()
    expect(first).not.toBe('')
    let answer: (started: { id: number; wanted: number }) => void = () => {}
    starting.mockImplementationOnce(() => new Promise((resolve) => (answer = resolve)))
    await fireEvent.input(box, { target: { value: '7' } })
    await fireEvent.submit(box.closest('form')!)
    await pass()
    expect(starting).toHaveBeenCalledWith(7)
    expect(status.textContent?.trim()).toBe(first)
    expect(status.classList.contains('quiet')).toBe(false)
    expect(status).toHaveAttribute('aria-busy', 'true')
    expect(status.classList.contains('stale')).toBe(true)
    answer({ id: 7, wanted: 1 })
    await pass()
    expect(status.textContent?.trim()).toBe(t('downloads.queued', { n: 1 }))
    expect(status).not.toHaveAttribute('aria-busy')
    expect(status.classList.contains('stale')).toBe(false)
  })

  // Screen readers hear what the accessibility tree reports, in batches; a
  // text node emptied and refilled in one task reads as unchanged there. A
  // new node in the live region is an addition every browser reports.
  test('says an answer again when it is worded like the last one', async () => {
    starting.mockImplementation(async (id) => ({ id, wanted: 1 }))
    const { screen } = await opened()
    const box = screen.getByLabelText(t('downloads.byNumber'))
    const status = screen.container.querySelector('.started')!
    const submit = async (text: string) => {
      await fireEvent.input(box, { target: { value: text } })
      await fireEvent.submit(box.closest('form')!)
      await pass()
    }
    // A list with no number names what was typed, so the same words twice.
    for (const [first, second] of [
      ['7', '8'],
      ['x', 'x'],
    ]) {
      await saysAgain(status, (round) => submit(round === 0 ? first : second))
    }
  })
})

/// Runs `act` twice (rounds 0 and 1), each time to the same answer, and
/// checks that the second answer reached the live region as a new node, not
/// as the old text left in place, which no screen reader would say again.
async function saysAgain(status: Element, act: (round: number) => Promise<void>) {
  const spoken = () => [...status.childNodes].filter((node) => node.textContent?.trim())
  await act(0)
  const first = status.textContent?.trim()
  expect(first).not.toBe('')
  const before = spoken()
  expect(before).toHaveLength(1)
  const changes: MutationRecord[] = []
  const watching = new MutationObserver((records) => changes.push(...records))
  watching.observe(status, { childList: true, characterData: true, subtree: true })
  await act(1)
  await Promise.resolve()
  watching.disconnect()
  expect(status.textContent?.trim()).toBe(first)
  expect(before[0].isConnected).toBe(false)
  const after = spoken()
  expect(after).toHaveLength(1)
  expect(after[0]).not.toBe(before[0])
  const added = changes.flatMap((record) => (record.target === status ? [...record.addedNodes] : []))
  expect(added).toContain(after[0])
  expect(changes.filter((record) => record.type === 'characterData')).toEqual([])
}

describe('the other status lines', () => {
  test('say a delete again when it comes to the same as the last', async () => {
    const { screen } = await opened()
    const status = screen.container.querySelector('.deleted')!
    await saysAgain(status, async () => {
      const entry = screen.container.querySelector('.entry')!
      await fireEvent.click(entry.querySelector('button.danger')!)
      await pass()
      await fireEvent.click(entry.querySelector('button.danger')!)
      await pass()
    })
    expect(removing).toHaveBeenCalledTimes(2)
    expect(status.textContent?.trim()).toBe(t('downloads.deleted', { n: 1 }))
  })

  test('say a copy again when it comes to the same as the last', async () => {
    const { screen, copyAll } = await opened()
    const status = screen.container.querySelector('.copied')!
    await saysAgain(status, async () => {
      await fireEvent.click(copyAll)
      await pass()
    })
    expect(status.textContent?.trim()).toBe(t('copy.allDone', { n: 3 }))
  })
})
