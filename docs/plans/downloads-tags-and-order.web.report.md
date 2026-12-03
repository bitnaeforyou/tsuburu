# Report: downloads-tags-and-order (web part)

- Status: done (W1, W2), on branch `work/web`
- Plan: `docs/plans/downloads-tags-and-order.md`

## Summary
- W2 (order): `preferences.ts` keeps `order: 'default' | 'asc'` beside language and kind. A stored value that is not a known order reads as `default`. `router.ts` carries `order` in `SearchState`. Like language, it is written to the address only when it differs from `preferred.order`, and it is parsed as `asc`/`default` or else the preference. The pure `effectiveOrder(state)` follows D7. `canPickOrder(state)` (= `effectiveOrder({...state, order: 'asc'}) === 'asc'`) decides whether the control shows, so both derive from one rule. `api.search(params, order, signal)` and `api.dialogueSearch(q, offset, limit, order, signal)` take the order as a required argument and send `order=asc` only when it is `asc`. Search.svelte puts the effective order into the results-cache `key` and passes it to both calls and to `AllResults` as a prop, which also adds it to the previews' refetch key. The control is a labelled select (`sort.by`). For single-source scopes it sits beside the results count, outside the `role="status"` paragraph. In scope `all` with a query it sits above the sections. Changing it calls `go({ order })`, which builds the address first, then remembers the choice and reloads from offset 0.
- W1 (downloads search): `api.findDownloads(q, signal)` calls `GET /api/downloads/search`. Downloads.svelte asks after a 250 ms pause, aborts the previous request, and drops any answer whose signal was aborted (the box changed or was cleared). Until the current text has an answer, a loading line replaces the list. After that, the list is filtered to `ids`, and the shelf and the chosen order are kept. Two things trigger another request. The first is a change in the set of downloaded ids (a derived string, so a page arriving during the 2 s job poll does not count). The second is a 2 s timer that runs while `filling` is true. Two short lines show `untagged > 0` (store-wide wording) and `filling`. A failed search shows an inline `ErrorNote` with a retry. A blank box sends no request. `matchesAsked` and its tests are removed. `downloads.find` and `downloads.noMatch` are reworded in en/ko/ja to mention tags and `-tag`.
- Follow-up: `api.findDownloads` sends `q` NFC-normalised, because the server lower-cases titles but does not normalise them. `src/lib/api.test.ts` checks that a decomposed Hangul query is sent composed.
- New strings in every locale: `search.orderNewest`, `search.orderBestMatch`, `search.orderUsual`, `downloads.untagged`, `downloads.filling`.

## Deviations from the plan
- In scope `all`, the default option is labelled "Usual order" (`search.orderUsual`). D8 names only the hitomi label ("Newest first") and the dialogue label ("Best match"), but that scope's previews mix the two.
- `canPickOrder` is a small helper beside `effectiveOrder` in `router.ts`. It is not named in the plan.
- `api.ts` gained `findDownloads` in the first commit (the order commit), not in the downloads commit.

## Tests
- `(cd web && npm run build && npm run check && npm test)`: build OK; svelte-check 0 errors, 0 warnings; vitest 16 files, 177 tests passed (after the NFC follow-up). The jsdom "Window's scrollTo() not implemented" lines were there before this change; the new test files do not produce them.
- New or updated tests:
  - `preferences.test.ts`: order default, read back after a launch, invalid stored value, kept beside language.
  - `router.test.ts`: address round trip with preference `default` and `asc`. Includes preference `asc` + an address without `order` + switching to default, which gives `order=default` and a different address. Also an unknown value, the `effectiveOrder` truth table, and `canPickOrder`.
  - `Search.test.ts` (new):
    - `asc` is sent for hitomi, dialogue and both previews in `all`.
    - `default` is sent, with no control, for empty-box browse, a popularity sort and exclusions only.
    - Scope local and meaning mode get no control.
    - Option labels.
    - Changing the control navigates to `order=default` and remembers it.
  - `Downloads.test.ts`:
    - Blank box sends no request.
    - A tag query shows only the returned ids, and copying numbers copies those.
    - The loading state.
    - A stale answer and an answer after clearing are both ignored.
    - The untagged and filling lines.
    - Re-asks while filling, and stops once filling ends.
    - No match.

## Needs manual check
- Against the real server once `work/server` is merged: the downloads search, the `order=asc` requests, and the 400 paths. On this branch the API is only mocked.
- How the order control wraps beside the count line on a narrow phone screen. No UI run was done (`paseo script start serve` was not run, because the endpoints do not exist on this branch).
- The re-ask when the set of downloaded ids changes (a download added or deleted while a search is shown) is implemented but has no test of its own.

## Open questions
- D7 read literally: a lone `-` counts as an included word, so `order=asc` is sent for the query `-`. The server's `asked_for()` has to treat it the same way, or it will answer 400.
- D7 read literally: in scope `dialogue` with mode `words`, the control also shows when the box is empty. That screen sends no request, so nothing is asked in any order.

## Review fixes
Commits `ea2cf74` and `4a5070d`. `(cd web && npm run build && npm run check && npm test)` passes: build OK; svelte-check 0 errors, 0 warnings; vitest 16 files, 187 tests passed.
1. The Downloads list no longer empties at each keystroke. The loading line shows only until the first answer arrives. After that, the last answer's filtered list stays on screen inside an `aria-busy="true"` wrapper until a newer answer replaces it.
2. The `filling` poll restarts after every ask that settles, including a failed one. It keeps a 2 s cadence while the box is not blank and the kept answer says `filling`.
3. `downloads.untagged` no longer says "yet" ("No tag info for {n}: found by title or number only."; ko/ja to match). The loading, filling and untagged texts share one always-present `role="status"` paragraph. `downloads.noMatch` keeps its own status and shows only once the current text has an answer.
4. The order control has its own label key `search.order` (Order / 순서 / 順序). ja `search.orderNewest` is now 新着順, ko `search.orderBestMatch` is 정확도순, and ja `search.orderUsual` is 標準.
5. `effectiveOrder` (and so `canPickOrder`) now requires a non-blank query in scope `dialogue`. Not applied: dropping the date-sort rule in scope `all`. The review assumed the tag preview never sends `sort`, but `AllResults.svelte` does pass `sort: params.sort` to `api.search`, and SearchBar offers the sort select in scope `all`. Sending `order=asc` there with a popularity sort would get the contract's 400, so scope `all` keeps the date-sort rule. If the preview should ignore the sort instead, that change belongs in `AllResults`. It needs a decision.
6. `api.dialogueSearch` has no defaults on `offset` and `limit`. Both callers already passed them.
7. The abort check in the Downloads catch uses `cause instanceof DOMException && cause.name === 'AbortError'`.
8. Downloads tests run on vitest fake timers for the 250 ms pause and the 2 s polls. New Downloads tests:
   - typing asks once per pause;
   - the previous answer stays on screen, marked busy;
   - polling continues past a failed ask;
   - a new search runs when the set of downloaded ids changes, and not when only the job poll reloads;
   - the status paragraph has its role.

   New Search tests:
   - switching asc to default on the same query asks again;
   - the dialogue "Best match" and scope-all "Usual order" labels;
   - an `order=default` address with preference `asc` sends `default`;
   - no control for the dialogue with an empty box.
