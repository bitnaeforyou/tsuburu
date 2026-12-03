/// Finding among what is downloaded, and copying what was found.

import { beforeEach, describe, expect, test, vi } from 'vitest'
import { fireEvent, render, waitFor } from '@testing-library/svelte'
import type { DownloadItem, DownloadsFound } from '../lib/api'
import { t } from '../lib/i18n.svelte'
import Downloads from './Downloads.svelte'

const item = (id: number, title: string): DownloadItem => ({
  id,
  title,
  language: 'korean',
  pages: 10,
  have: 10,
  bytes: 1024,
  added_at: id,
  complete: true,
  job: { running: false, wanted: 0, fetched: 0, failed: 0, error: null },
})

const copied = vi.hoisted(() => vi.fn())
/// Stands in for `GET /api/downloads/search`: called with the query, answers
/// whatever the test hands it.
const finding = vi.hoisted(() => vi.fn<(q: string) => Promise<DownloadsFound>>())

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
  downloads: async () => ({
    items: [item(4200001, '여름 방학'), item(4200002, '겨울 방학'), item(3100000, 'Summer')],
    bytes: 3072,
  }),
  folders: async () => [],
  findDownloads: (q: string) => finding(q),
}))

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

async function opened() {
  const screen = render(Downloads)
  const box = await waitFor(() => screen.getByRole('searchbox'))
  const copyAll = screen.getByRole('button', { name: t('copy.all') })
  const shown = () => screen.container.querySelectorAll('.entry').length
  return { screen, box, copyAll, shown }
}

beforeEach(() => {
  copied.mockClear()
  finding.mockReset()
  finding.mockResolvedValue(answered([]))
})

describe('the downloads list', () => {
  test('shows everything, without asking, while the box is blank', async () => {
    const { box, shown } = await opened()
    expect(shown()).toBe(3)
    await fireEvent.input(box, { target: { value: '   ' } })
    await new Promise((resolve) => setTimeout(resolve, 400))
    expect(shown()).toBe(3)
    expect(finding).not.toHaveBeenCalled()
  })

  test('copies every number, separated by commas', async () => {
    const { copyAll } = await opened()
    await fireEvent.click(copyAll)
    await waitFor(() => expect(copied).toHaveBeenCalledWith('4200002, 4200001, 3100000'))
  })

  test('a tag search lists only what the server found, and copies only that', async () => {
    finding.mockResolvedValue(answered([4200001, 3100000]))
    const { screen, box, copyAll, shown } = await opened()
    await fireEvent.input(box, { target: { value: 'female:glasses -yaoi' } })
    await waitFor(() => expect(shown()).toBe(2))
    expect(finding).toHaveBeenCalledWith('female:glasses -yaoi')
    expect(screen.getByText(/2 found/)).toBeInTheDocument()
    await fireEvent.click(copyAll)
    await waitFor(() => expect(copied).toHaveBeenCalledWith('4200001, 3100000'))
  })

  test('waits for the answer rather than showing everything', async () => {
    const answer = held()
    finding.mockReturnValue(answer.promise)
    const { screen, box, shown } = await opened()
    await fireEvent.input(box, { target: { value: 'glasses' } })
    expect(shown()).toBe(0)
    expect(screen.getByText(t('common.loading'))).toBeInTheDocument()
    await waitFor(() => expect(finding).toHaveBeenCalled())
    answer.give(answered([4200002]))
    await waitFor(() => expect(shown()).toBe(1))
    expect(screen.queryByText(t('common.loading'))).toBeNull()
  })

  test('an answer to what the box used to say is not shown', async () => {
    const late = held()
    finding.mockImplementation((q) => (q === 'glasses' ? late.promise : Promise.resolve(answered([3100000]))))
    const { box, shown } = await opened()
    await fireEvent.input(box, { target: { value: 'glasses' } })
    await waitFor(() => expect(finding).toHaveBeenCalledWith('glasses'))
    await fireEvent.input(box, { target: { value: 'summer' } })
    await waitFor(() => expect(shown()).toBe(1))
    late.give(answered([4200001, 4200002]))
    await new Promise((resolve) => setTimeout(resolve, 50))
    expect(shown()).toBe(1)
  })

  test('an answer that arrives after the box was cleared is not shown', async () => {
    const late = held()
    finding.mockReturnValue(late.promise)
    const { box, shown } = await opened()
    await fireEvent.input(box, { target: { value: 'glasses' } })
    await waitFor(() => expect(finding).toHaveBeenCalled())
    await fireEvent.input(box, { target: { value: '' } })
    late.give(answered([]))
    await new Promise((resolve) => setTimeout(resolve, 50))
    expect(shown()).toBe(3)
  })

  test('says how many have no tags yet, and that tags are being read', async () => {
    finding.mockResolvedValue(answered([4200001], { untagged: 2, filling: true }))
    const { screen, box } = await opened()
    await fireEvent.input(box, { target: { value: 'glasses' } })
    await waitFor(() => expect(screen.getByText(t('downloads.untagged', { n: 2 }))).toBeInTheDocument())
    expect(screen.getByText(t('downloads.filling'))).toBeInTheDocument()
  })

  test('asks again while tags are being read, and stops once they are', async () => {
    finding
      .mockResolvedValueOnce(answered([4200001], { untagged: 1, filling: true }))
      .mockResolvedValue(answered([4200001, 4200002]))
    const { screen, box, shown } = await opened()
    await fireEvent.input(box, { target: { value: 'glasses' } })
    await waitFor(() => expect(shown()).toBe(1))
    await waitFor(() => expect(shown()).toBe(2), { timeout: 3500 })
    expect(screen.queryByText(t('downloads.filling'))).toBeNull()
    expect(screen.queryByText(t('downloads.untagged', { n: 1 }))).toBeNull()
    const asks = finding.mock.calls.length
    await new Promise((resolve) => setTimeout(resolve, 2300))
    expect(finding.mock.calls.length).toBe(asks)
  }, 10_000)

  test('says so when nothing answers', async () => {
    const { screen, box, shown } = await opened()
    await fireEvent.input(box, { target: { value: '없는 제목' } })
    await waitFor(() => expect(screen.getByText(t('downloads.noMatch'))).toBeInTheDocument())
    expect(shown()).toBe(0)
  })
})
