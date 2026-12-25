/**
 * The writability probe the guard runs on `.agent-data/check-gallery.txt`.
 *
 * A module of its own so `guard.test.mjs` can put a read-only stub beside its
 * temporary copy of `guard.mjs`, so the accepting content tests pass for any
 * uid; the refusal test uses this file. The guard in a real checkout always
 * imports this file.
 */

import { accessSync, constants as fsConstants } from 'node:fs'

/** `access(W_OK)` failures that mean the file really is read-only for this process. */
const READ_ONLY_CODES = new Set(['EACCES', 'EPERM', 'EROFS'])

/**
 * Whether this process could write the check file now. `access(W_OK)` answers
 * for the running user: root passes it on a file without write bits, but gets
 * EROFS on a read-only mount, so a mode check alone would accept a file root
 * can still rewrite.
 *
 * @param {URL | string} file
 * @returns {boolean}
 * @throws {Error} when `access` fails for a reason other than read-only; the
 *   message names only the error code
 */
export function canWrite(file) {
  try {
    accessSync(file, fsConstants.W_OK)
    return true
  } catch (error) {
    if (READ_ONLY_CODES.has(error.code)) return false
    throw new Error(`cannot tell whether .agent-data/check-gallery.txt is read-only (${error.code ?? 'unknown'})`)
  }
}
