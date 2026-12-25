/// What the client sends the server, where that differs from what was typed.

import { afterEach, describe, expect, test, vi } from 'vitest'
import * as api from './api'
import { ApiError, findDownloads, quit, refresh } from './api'

afterEach(() => vi.unstubAllGlobals())

describe('finding among downloads', () => {
  test('sends Hangul composed, however it was typed', async () => {
    const fetched = vi.fn(async (_path: string) => Response.json({ ids: [], untagged: 0, filling: false }))
    vi.stubGlobal('fetch', fetched)
    const typed = '여름 방학'.normalize('NFD')
    expect(typed).not.toBe('여름 방학')

    await findDownloads(typed)

    const sent = new URL(fetched.mock.calls[0][0], 'http://localhost').searchParams.get('q')
    expect(sent).toBe('여름 방학'.normalize('NFC'))
  })
})

describe('refreshing', () => {
  // A POST a browser could send cross-site without asking first is refused
  // by the server when it cannot tell where the request came from.
  test('declares JSON rather than a type any page could send', async () => {
    const fetched = vi.fn(async (_path: string, _init?: RequestInit) => new Response(null, { status: 204 }))
    vi.stubGlobal('fetch', fetched)

    await refresh()

    const init = fetched.mock.calls[0][1]
    expect(init?.method).toBe('POST')
    expect(new Headers(init?.headers).get('content-type')).toBe('application/json')
  })
})

describe('saving reading progress', () => {
  // Sent once more as the page goes away, so it is kept alive, but fetch
  // refuses a keep-alive body past its limit and the save would be lost.
  test('is kept alive, and sent plainly when the body is too big to be', async () => {
    const fetched = vi.fn(async (_path: string, _init?: RequestInit) => Response.json({}))
    vi.stubGlobal('fetch', fetched)
    const about = { language: null, kind: null, pages: 1, thumbnail_hash: null }

    await api.recordProgress(777_000_001, 1, { ...about, title: 'short' })
    await api.recordProgress(777_000_001, 1, { ...about, title: 'x'.repeat(70_000) })

    expect(fetched.mock.calls.map(([, init]) => init?.keepalive)).toEqual([true, false])
  })
})

describe('quitting', () => {
  test('takes the empty answer of a server about to stop', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response(null, { status: 202 })))
    await expect(quit()).resolves.toBeUndefined()
  })

  test('fails where the server refuses to quit', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response('refused', { status: 403 })))
    await expect(quit()).rejects.toBeInstanceOf(ApiError)
  })
})

describe('every request that changes something', () => {
  // The server refuses a write whose Origin is null unless it declares a
  // content type a page cannot send cross-site without a preflight. Every
  // export is listed here, and both the type checker and the first test fail
  // when one is added without being listed, so a new write cannot skip this.
  const calls = {
    refresh: () => api.refresh(),
    search: () => api.search({ q: 'a', offset: 0, limit: 1 }, 'default'),
    words: () => api.words('a'),
    cards: () => api.cards([1]),
    gallery: () => api.gallery(1),
    favorites: () => api.favorites(),
    addFavorite: () =>
      api.addFavorite(1, { title: null, language: null, kind: null, pages: 1, thumbnail_hash: null }),
    removeFavorite: () => api.removeFavorite(1),
    folders: () => api.folders(),
    addFolder: () => api.addFolder('a'),
    renameFolder: () => api.renameFolder('a', 'b'),
    removeFolder: () => api.removeFolder('a'),
    setFolder: () => api.setFolder(1, 'a'),
    hiddenTags: () => api.hiddenTags(),
    setHiddenTags: () => api.setHiddenTags(['a']),
    homeTags: () => api.homeTags(),
    setHomeTags: () => api.setHomeTags(['a']),
    keptCards: () => api.keptCards(),
    forgetKeptCards: () => api.forgetKeptCards(),
    history: () => api.history(),
    recordProgress: () =>
      api.recordProgress(1, 1, { title: null, language: null, kind: null, pages: 1, thumbnail_hash: null }),
    clearHistory: () => api.clearHistory(),
    traces: () => api.traces(),
    rememberSearch: () => api.rememberSearch('a'),
    forgetSearches: () => api.forgetSearches('a'),
    keepResults: () => api.keepResults([]),
    markScroll: () => api.markScroll('a', 1),
    takeInTraces: () => api.takeInTraces({ searches: ['a'] }),
    dialogueStatus: () => api.dialogueStatus(),
    corpusState: () => api.corpusState(),
    fetchCorpus: () => api.fetchCorpus(),
    updateGrinder: () =>
      api.updateGrinder({
        enabled: true,
        language: 'all',
        kinds: [],
        bytes_per_second: 1,
        reindex_imported: false,
        read_indexing: false,
      }),
    dialogueSearch: () => api.dialogueSearch('a', 0, 1, 'default'),
    enqueueDialogue: () => api.enqueueDialogue('a'),
    huntDialogue: () => api.huntDialogue({ q: 'a' }),
    exportShards: () => api.exportShards(true),
    shardUrl: () => api.shardUrl('a'),
    storedShards: () => api.storedShards(),
    handOverShards: () => api.handOverShards(['a']),
    importShard: () => api.importShard(new File(['a'], 'a.shard')),
    handoffState: () => api.handoffState(),
    handOverFile: () => api.handOverFile('a', 'a'),
    metaStatus: () => api.metaStatus(),
    metaSearch: () => api.metaSearch({ q: 'a', offset: 0, limit: 1 }),
    importArtifact: () => api.importArtifact('a'),
    downloads: () => api.downloads(),
    findDownloads: () => api.findDownloads('a'),
    downloadStatus: () => api.downloadStatus(1),
    startDownload: () => api.startDownload(1),
    removeDownload: () => api.removeDownload(1),
    artist: () => api.artist('a'),
    series: () => api.series('a'),
    followedArtists: () => api.followedArtists(),
    followArtist: () => api.followArtist('a'),
    unfollowArtist: () => api.unfollowArtist('a'),
    updateState: () => api.updateState(),
    checkUpdate: () => api.checkUpdate(),
    applyUpdate: () => api.applyUpdate(),
    allowInstalling: () => api.allowInstalling(),
    setCheckAtStart: () => api.setCheckAtStart(false),
    quitState: () => api.quitState(),
    quit: () => api.quit(),
    modelState: () => api.modelState(),
    enableModel: () => api.enableModel(),
    disableModel: () => api.disableModel(),
    getPack: () => api.getPack(),
    setPack: () => api.setPack({ url: 'a', model: 'a' }),
    checkPack: () => api.checkPack(),
    phraseScenes: () => api.phraseScenes('a'),
    keywords: () => api.keywords(1),
    nearWorks: () => api.nearWorks(1),
    keywordSearch: () => api.keywordSearch('a'),
    stored: () => api.stored(),
    forget: () => api.forget(1),
    forgetRead: () => api.forgetRead(),
    oldShards: () => api.oldShards(),
    removeOldShards: () => api.removeOldShards([{ name: 'a', bytes: 1, modified: '1' }]),
  } satisfies Record<Exclude<keyof typeof api, 'ApiError'>, () => unknown>

  const SAFELISTED = ['text/plain', 'application/x-www-form-urlencoded', 'multipart/form-data']

  test('lists every exported function', () => {
    const exported = Object.keys(api).filter((name) => name !== 'ApiError')
    expect(Object.keys(calls).sort()).toEqual(exported.sort())
  })

  test('declares a content type no page can send cross-site unasked', async () => {
    const fetched = vi.fn(async (_path: string, _init?: RequestInit) => Response.json({}))
    vi.stubGlobal('fetch', fetched)

    const writes: string[] = []
    for (const [name, call] of Object.entries(calls)) {
      fetched.mockClear()
      await call()
      for (const [, init] of fetched.mock.calls) {
        const method = (init?.method ?? 'GET').toUpperCase()
        if (method === 'GET' || method === 'HEAD') continue
        writes.push(name)
        const declared = new Headers(init?.headers).get('content-type')
        const essence = declared?.split(';')[0].trim().toLowerCase()
        expect(essence, `${name} sends ${method} with content type ${declared}`).toBeTruthy()
        expect(SAFELISTED, `${name} sends ${method} as ${declared}`).not.toContain(essence)
      }
    }
    expect(writes).toContain('refresh')
    expect(writes).toContain('importShard')
  })
})
