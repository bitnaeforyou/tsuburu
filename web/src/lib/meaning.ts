import * as api from './api'

/**
 * Whether meaning search is offered at all. Hidden with its code kept: the
 * benchmark in `docs/plans/meaning-search-bench.md` found its answers not good
 * enough to put in front of a reader. Setting this back to true brings back the
 * Settings switch, the pack form, the "in my own words" mode and addresses that
 * ask for it. Flip it together with `MEANING_SEARCH_OFFERED` in
 * `crates/tsuburu-embed/src/lib.rs`, which keeps the server from resuming the
 * model and from embedding read pages.
 */
export const meaningSearchOffered = false

/**
 * Switches off a model a reader turned on before the switch was hidden. The
 * server starts it again at every launch while it is wanted, and with no switch
 * left there would be no way to stop it. The downloaded weights stay on disk.
 */
export async function stopHiddenModel(): Promise<void> {
  if (meaningSearchOffered) return
  const model = await api.modelState()
  if (model.state !== 'off') await api.disableModel()
}
