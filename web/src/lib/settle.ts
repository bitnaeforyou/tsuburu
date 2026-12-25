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

export function settling(delay: number): Settling {
  let waiting: { run: () => void; timer: ReturnType<typeof setTimeout> } | null = null

  function take(): (() => void) | null {
    if (!waiting) return null
    clearTimeout(waiting.timer)
    const { run } = waiting
    waiting = null
    return run
  }

  return {
    later(run) {
      take()
      waiting = { run, timer: setTimeout(() => take()?.(), delay) }
    },
    now() {
      take()?.()
    },
  }
}
