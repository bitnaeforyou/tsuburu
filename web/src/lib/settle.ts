/// Runs the last of a burst of calls once things have been quiet for a while,
/// and lets the caller run it at once instead.
///
/// For reading progress: writing it on every page turn makes the disk noisy,
/// but the write is also what tells the server a work was read, so a reader
/// who leaves before the quiet period is over must not take it with them.
export type Settling = {
  /// Replaces whatever is waiting with `run`, to happen after the delay.
  later(run: () => void): void
  /// Runs what is waiting now, if anything is.
  now(): void
}

export type SettlingOptions = {
  /// The longest a burst may hold what is waiting back: past this, the last
  /// call runs even though the calls have not stopped. Without it a burst of
  /// any length runs nothing until it ends.
  maxWait?: number
}

export function settling(delay: number, { maxWait }: SettlingOptions = {}): Settling {
  let waiting: { run: () => void; timer: ReturnType<typeof setTimeout>; due: number } | null = null

  function take(): (() => void) | null {
    if (!waiting) return null
    clearTimeout(waiting.timer)
    const { run } = waiting
    waiting = null
    return run
  }

  return {
    later(run) {
      const now = performance.now()
      // The burst's deadline is set by its first call and kept by the rest.
      const due = waiting?.due ?? (maxWait === undefined ? Infinity : now + maxWait)
      take()
      const wait = Math.max(0, Math.min(delay, due - now))
      waiting = { run, due, timer: setTimeout(() => take()?.(), wait) }
    },
    now() {
      take()?.()
    },
  }
}
