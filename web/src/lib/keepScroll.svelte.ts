/// Puts a screen back where it was left.
///
/// The browser restores a scroll position on its own, but only for pages it
/// laid out itself: here the list arrives after the screen does, so by the
/// time there is anything to scroll to, the restoring is over. Pressing back
/// out of a work therefore landed at the top of a list the reader had spent a
/// while getting down.

import { placeHeld } from './place'
import { held, markScroll } from './traces'

/// Records where `key` is left, and puts it back when `ready` says there is
/// something to put it back to. Returns a teardown.
export function keepScroll(key: string, ready: () => boolean) {
  // Coming back along history, the entry knows a card the list was left at,
  // which is a better place to land than the screen's last offset.
  const want = placeHeld() ? 0 : (held.scroll[key] ?? 0)
  let settled = false
  const give = () => (settled = true)

  let timer: ReturnType<typeof setTimeout> | undefined
  const onScroll = () => {
    clearTimeout(timer)
    timer = setTimeout(() => {
      markScroll(key, window.scrollY)
    }, 300)
  }
  addEventListener('scroll', onScroll, { passive: true })

  const tries: ReturnType<typeof setTimeout>[] = []
  if (want > 0) {
    for (const ev of ['wheel', 'touchstart', 'keydown'] as const) {
      addEventListener(ev, give, { passive: true, once: true })
    }
    // The covers arrive after the cards they belong to and each one moves
    // everything below it, so this keeps asking while the page settles.
    for (const after of [0, 50, 150, 300, 500, 800, 1200]) {
      tries.push(
        setTimeout(() => {
          if (settled || !ready() || Math.abs(window.scrollY - want) <= 8) return
          scrollTo(0, want)
        }, after),
      )
    }
  }

  return () => {
    clearTimeout(timer)
    tries.forEach(clearTimeout)
    removeEventListener('scroll', onScroll)
    for (const ev of ['wheel', 'touchstart', 'keydown'] as const) {
      removeEventListener(ev, give)
    }
  }
}
