/**
 * Network guard for headless Playwright UI checks of a tsuburu server.
 *
 * A UI check must never make the server fetch works, covers or pages, and the
 * browser must never reach any host but the local server. A page rendering a
 * fixture with a placeholder work id is enough to make the server fetch a real
 * cover, so the guard blocks by route, not by what the check intends to open.
 *
 * Plain JavaScript with no imports, so a check script can copy or import it
 * without adding Playwright (or anything else) to this repository.
 */

/**
 * Server routes that fetch works, covers, pages or result lists from upstream.
 * Each pattern is matched against the request's path; `methods` limits it to
 * the verbs that fetch (absent means every verb).
 */
export const CONTENT_ROUTES = Object.freeze([
  { name: 'cover thumbnails', pattern: /^\/tn\// },
  { name: 'page images', pattern: /^\/img\// },
  { name: 'gallery details', pattern: /^\/api\/gallery(\/|$)/ },
  { name: 'cards', pattern: /^\/api\/cards(\/|$)/ },
  { name: 'search results', pattern: /^\/api\/search(\/|$)/ },
  { name: 'artist works', pattern: /^\/api\/artists\/(?!following$)[^/]+$/, methods: ['GET'] },
  { name: 'series works', pattern: /^\/api\/series\// },
  { name: 'download start', pattern: /^\/api\/downloads\/[^/]+$/, methods: ['POST'] },
  { name: 'dialogue enqueue', pattern: /^\/api\/dialogue\/enqueue$/ },
  { name: 'dialogue hunt', pattern: /^\/api\/dialogue\/hunt$/ },
])

/**
 * Hash routes a check may open. Everything else (the search screen at `#/`,
 * results, artist, series, keyword and gallery or reader screens) shows works.
 */
export const OPENABLE_HASH_ROUTES = Object.freeze([
  '/settings',
  '/favorites',
  '/history',
  '/downloads',
])

const WEB_PROTOCOLS = new Set(['http:', 'https:', 'ws:', 'wss:'])

/**
 * Why a request must not go out, or `null` when it may.
 *
 * @param {string} url the request URL
 * @param {string} method the HTTP method
 * @param {URL} server the local tsuburu server's address
 * @returns {string | null}
 */
export function blockReason(url, method, server) {
  let target
  try {
    target = new URL(url)
  } catch {
    return 'unparsable URL'
  }
  if (!WEB_PROTOCOLS.has(target.protocol)) return `protocol ${target.protocol}`
  if (target.host !== server.host) return `foreign host ${target.host}`
  const verb = method.toUpperCase()
  const route = CONTENT_ROUTES.find(
    (candidate) =>
      candidate.pattern.test(target.pathname) && (!candidate.methods || candidate.methods.includes(verb)),
  )
  return route ? route.name : null
}

/**
 * Installs the guard on a Playwright `BrowserContext` before any page opens.
 *
 * Create the context with `serviceWorkers: 'block'`: requests a service worker
 * makes are not seen by `context.route`.
 *
 * @param {import('playwright').BrowserContext} context a context with no pages yet
 * @param {{ serverUrl: string }} options `serverUrl` is the address printed on
 *   the "tsuburu is running at" line
 * @returns {Promise<{ aborted: { url: string, method: string, reason: string }[] }>}
 *   the live list of aborted requests, for the check to assert on
 * @throws {Error} if the context already has a page, or `serverUrl` is not a URL
 */
export async function guardContext(context, { serverUrl }) {
  if (context.pages().length > 0) {
    throw new Error('guardContext must run before any page is opened in the context')
  }
  const server = new URL(serverUrl)
  const aborted = []
  await context.route('**/*', async (route) => {
    const request = route.request()
    const reason = blockReason(request.url(), request.method(), server)
    if (reason === null) {
      await route.fallback()
      return
    }
    aborted.push({ url: request.url(), method: request.method(), reason })
    await route.abort('blockedbyclient')
  })
  if (typeof context.routeWebSocket === 'function') {
    await context.routeWebSocket(/.*/, (socket) => {
      const reason = blockReason(socket.url(), 'GET', server)
      if (reason === null) {
        socket.connectToServer()
        return
      }
      aborted.push({ url: socket.url(), method: 'WEBSOCKET', reason })
      socket.close()
    })
  }
  return { aborted }
}

/**
 * Whether a check may open this address: only the hash routes in
 * {@link OPENABLE_HASH_ROUTES} are allowed.
 *
 * @param {string} url
 * @returns {boolean}
 */
export function isOpenable(url) {
  let target
  try {
    target = new URL(url)
  } catch {
    return false
  }
  const [path] = target.hash.replace(/^#/, '').split('?', 1)
  return OPENABLE_HASH_ROUTES.includes(path)
}

/**
 * Opens a new page at `url`, refusing any address that is not one of
 * {@link OPENABLE_HASH_ROUTES} (results, gallery and reader screens included).
 *
 * @param {import('playwright').BrowserContext} context a context passed to {@link guardContext}
 * @param {string} url
 * @returns {Promise<import('playwright').Page>}
 * @throws {Error} if the address shows works
 */
export async function openChecked(context, url) {
  if (!isOpenable(url)) {
    throw new Error(`openChecked refuses ${url}: only ${OPENABLE_HASH_ROUTES.join(', ')} may be opened`)
  }
  const page = await context.newPage()
  await page.goto(url)
  return page
}
