/// Whether the Settings tab carries the dot that says a newer version is out.
///
/// The program asks once as it starts, and the answer takes a moment, so a
/// screen that read the state once would nearly always read `checking` and
/// never show the dot. It asks again while the check is out, and once more
/// after a check that got no answer, then stops.

import { updateState, type UpdateState } from './api'

/// How long to wait before asking again while the check is still out.
export const UPDATE_POLL_MS = 2000

/// How long to wait after a check that got no answer. The start check tries
/// once more 15 s after its first miss (`RETRY_AT_START` in the updater), so
/// asking a little after that sees the retry under way or done.
export const UPDATE_RETRY_MS = 17_000

const notice = $state({ offered: false })
let watching = false

/// Whether this state is one the reader can act on from Settings. A
/// container is left out: its update button cannot work there.
export function offersUpdate(update: UpdateState): boolean {
  if (update.platform === 'container') return false
  return update.state === 'found' || update.state === 'blocked'
}

export function updateOffered(): boolean {
  return notice.offered
}

/// Takes an answer heard elsewhere, so the dot goes when Settings fetches
/// the update rather than at the next screen.
export function noteUpdate(update: UpdateState) {
  notice.offered = offersUpdate(update)
}

/// Asks for the update state, and again while a check is out. A second call
/// while one is asking adds nothing; one after it has stopped asks afresh,
/// so a later screen sees a "Check now" pressed meanwhile.
export function watchForUpdate() {
  if (watching) return
  watching = true
  void ask({ retried: false })
}

async function ask(loop: { retried: boolean }) {
  let update: UpdateState
  try {
    update = await updateState()
  } catch {
    // No dot is the right thing to show when the question could not be asked.
    watching = false
    return
  }
  noteUpdate(update)
  if (update.state === 'checking') {
    setTimeout(() => void ask(loop), UPDATE_POLL_MS)
  } else if (update.state === 'check_failed' && !loop.retried) {
    // Once per loop, so a check that never gets an answer is not asked about forever.
    setTimeout(() => void ask({ retried: true }), UPDATE_RETRY_MS)
  } else {
    watching = false
  }
}
