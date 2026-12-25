/// Marks an element with a class only while the layout needs it: when a bar
/// would scroll sideways, or a row of buttons has gone to a second line.
/// CSS sees neither, and a text zoom moves both.

/** Whether the bar's content is wider than its box. */
export function overflows(bar: HTMLElement): boolean {
  return bar.scrollWidth > bar.clientWidth
}

/** Whether the row's last child sits on a line below its first. */
export function wraps(row: HTMLElement): boolean {
  const first = row.firstElementChild?.getBoundingClientRect()
  const last = row.lastElementChild?.getBoundingClientRect()
  // A row that is not drawn (a closed fold) has rectangles of no height.
  return !!first && !!last && first.height > 0 && last.top >= first.bottom
}

/**
 * Puts `className` on `target` exactly when `needs()` holds without it. The
 * mark comes off before `needs()` is asked, so a layout that has room again
 * loses it.
 */
export function mark(target: HTMLElement, className: string, needs: () => boolean): void {
  target.classList.remove(className)
  if (needs()) target.classList.add(className)
}

/**
 * Runs `mark` on the observer's first delivery (the next frame, before paint,
 * and only for an element that is drawn) and whenever one of `watched`
 * changes size: a new width, a longer text or a larger text size. Returns the
 * function that stops watching. Without `ResizeObserver` it does nothing.
 *
 * `target` needs a static `class` attribute: a dynamic `class={…}` on it would
 * rewrite `className` and drop the mark until the next resize.
 *
 * The mark can resize a box that is watched (the counter it tightens, or the
 * row it gives a gap), so some browsers fire a window `error` event reading
 * "ResizeObserver loop completed with undelivered notifications". It is
 * benign: the mark lands before paint and the next delivery agrees with it.
 * A global error reporter should drop that message. Deferring the mark to the
 * next frame would avoid the event but paint one wrong frame.
 */
export function keepMarking(
  watched: HTMLElement[],
  target: HTMLElement,
  className: string,
  needs: () => boolean,
): () => void {
  if (typeof ResizeObserver === 'undefined') return () => {}
  const watching = new ResizeObserver(() => mark(target, className, needs))
  for (const element of watched) watching.observe(element)
  return () => watching.disconnect()
}
