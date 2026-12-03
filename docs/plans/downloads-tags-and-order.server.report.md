# Report: downloads-tags-and-order (server part)

- Status: done (S1-S5), on branch work/server
- Plan: docs/plans/downloads-tags-and-order.md

## Summary
- S1: `Download` has `#[serde(default)] tagged: Tagged` with three states: `Unread` (the default, so old records load as "not read yet"), `Known(Tags { tags, artists, groups, series, characters })`, and `Unavailable`. Stored as `{"state": "unread" | "known" | "unavailable", ...}`. `downloads::begin` stores the gallery's lists. `DownloadStore::set_tagged(id, tagged) -> Result<bool>` reads and writes in one redb write transaction. It does nothing if the row is gone and never replaces a known state. `DownloadStore::list_tagged()` returns `Listed { id, title, tagged }`, does not stat any file, and does not touch `SCHEMA_VERSION`.
- S2: the fill-in state lives in `Jobs` as two flags: started this launch, and running. A search first copies lists from `state.meta` (`MetaStore::works`) into records not read yet, without using the network. If any remain and this launch has not run a fill-in, it spawns a detached task. The task fetches each remaining gallery (4 at a time) and saves each one as it arrives. It marks a 404 or an unparsable gallery `Unavailable`, and stops on any other fetch error. A stopped run is not restarted before the next launch.
- S3: `GET /api/downloads/search?q=` → `{ ids, untagged, filling }`. Matching is the pure `downloads::finds(terms, work)`, with terms from `api::asked_for` (reused). Rules follow D1. A blank `q` → 400. A query with only exclusions is allowed. `/api/downloads/{id}` still answers, because the static `search` route wins over `{id}`.
- S4: `tsuburu_hitomi::Order { BySort (default), LowestIdFirst }` is passed through `SearchRequest.order`. The hunt passes `BySort`. Ascending order skips the cheap path. A single list term with a language filter reads that language's term list whole, instead of the language's date list. Ascending results are sorted with `sort_unstable()` after the filters and hidden works are applied, then sliced. `/api/search` accepts an absent `order` or `default` (today's behaviour), and `asc`. `asc` with a popularity sort, or with no included term, → 400. Any other value → 400.
- S5: `tsuburu_dialogue::HitOrder { BestMatch (default), LowestIdFirst }` is added as a parameter of `DialogueStore::search_page`. `LowestIdFirst` sorts by exact match first, then gallery id ascending, before `collapse_duplicates`. The order is part of the held-answer key in both `remembered()` and `remember()`. `/api/dialogue/search` takes `order` with the same parsing (`default` | `asc`, otherwise 400).

## Tests
All commands were run from the worktree root, each as its own call.
- `(cd web && npm run build && npm run check && npm test)`: passed (14 files, 142 tests).
- `cargo fmt --all --check`: passed.
- `cargo clippy --workspace --all-targets -- -D warnings`: passed.
- `cargo test --workspace`: passed (380 passed, 0 failed, 8 ignored; the ignored ones are the existing `#[ignore]` tests).

New tests:
- tsuburu-downloads:
  - an old JSON record reads as unread
  - `set_tagged` is never replaced once the tags are known
  - `remove()` before `set_tagged` leaves no record
- tsuburu-server unit tests (`downloads::tests`), one per D1 rule:
  - `female:x` matches exactly
  - `tag:glasses` does not match `female:glasses`
  - `breasts` matches `female:big breasts`
  - a Korean word that the dictionary translates to a tag
  - a Korean title found with tags known and with tags unknown
  - `-tag` excludes, and `-big` keeps `big breasts`
  - only exclusions
  - a work with unknown tags is kept under an exclusion
  - a title word combined with a tag
  - `123` and `#123`
- tsuburu-server `tests/downloads.rs` (wiremock):
  - a started download stores the gallery's tags
  - the snapshot work is filled with zero fetches (mock `expect(0)`)
  - the first answer comes before hitomi's delayed reply, with `filling: true`
  - after the run, the 200 gallery is known and the 404 one is `Unavailable` and counted in `untagged`
  - a second search makes no request
  - with hitomi unreachable, the search answers at once with `untagged > 0`
  - response shape, 400 on a blank `q`, and `/api/downloads/{id}` still answers
- tsuburu-hitomi:
  - a date order that differs from the id order gives exact ascending ids across two pages, with `total` equal to the default's
  - an offset past the end gives an empty page
  - ascending order with an exclusion, a kind filter and hidden ids
  - ascending order with a language filter reads `tag/female:glasses-korean.nozomi` and never the Korean date list
- tsuburu-server `tests/api.rs`:
  - asc over two pages
  - `order=default` matches today's order
  - 400 for a popularity sort, for no included term, and for an unknown value
- tsuburu-dialogue:
  - ids come back ascending where the default order differs
  - paging over offsets 0, 3 and 6 is consistent
  - exact matches come before near ones, each group ascending
  - a collapsed group is represented by its smallest id
  - default then asc for the same phrase returns separate held answers
- tsuburu-server `tests/dialogue.rs`: asc, default, and 400 on an unknown value.

## Deviations and choices made
- NFC: titles are lower-cased but not NFC-normalized on the server. No Unicode-normalization crate is in the workspace, and adding one would change `Cargo.lock`, which is outside this plan's Touches. hitomi titles are NFC in practice. The web part can apply `.normalize('NFC')` to `q` before sending it, as `matchesAsked` used to.
- A "network-level error" (D2) is taken to mean every fetch failure other than a 404. After review, this also covers an unparsable gallery body (see Review fixes, item 3). Only a 404 marks a work `Unavailable`.
- A work whose tags are not known matches a namespaced included term (`female:x`, `artist:x`, …) only if that term appears in the title. In practice it does not, because D1 limits the title fallback to bare terms.
- Underscores become spaces only in namespaced terms, as in the main search. A bare `-big_breasts` therefore removes nothing.
- `order=` with an empty value is rejected as an unknown value. Only an absent `order`, `default` or `asc` is accepted.
- At the hitomi-crate level, `LowestIdFirst` without an included term is ignored: browsing keeps the sort's order. The API refuses that combination before it gets there.

## Review fixes
Applied after the conductor's code review, as separate commits on work/server. web/ was not touched.
1. `714f1a6` fix(search): with the ascending order, a language filter and a single list term, a 404 on the per-language term list is read as an empty list. `total` is then 0, as in the default order. New hitomi test: `lowest_number_first_in_a_language_the_term_has_no_list_for_is_empty`. The same commit documents the precondition on `SearchRequest.order`.
2. `0443dcc` feat(downloads): `DownloadStore::set_tagged_many(&[(i32, Tagged)])` follows the same rules in one write transaction: it skips missing rows and never replaces known tags. `set_tagged` now calls it. New store test: `many_works_are_tagged_at_once_under_the_same_rules`.
3. `358feda` fix(downloads), covering review items 2-5, 7 and 8:
   - `fill_from_snapshot` writes through `set_tagged_many`.
   - Listing, the snapshot fill and matching run inside `spawn_blocking`.
   - `is_gone` is 404 only. An unparsable body stops the run and leaves the records `Unread` (the D2 amendment).
   - A `TagFillRunning` drop guard ends the fill-in however its task ends, including a panic or a task dropped before it started.
   - `tags_of(&Gallery)` replaces the duplicated mapping. The handler is renamed `find`; the route URL is unchanged.
   - `named()` notes that it mirrors `Config::term_list_url`.
   - Race found while testing, now fixed: `filling` used to be read after the records. An answer could then pair a stale list with `filling: false`. `filling` is now read before the records (or set true when this request starts the run). So `false` means every write of the run is already in the answer.
   - Tests:
     - New: `a_server_error_stops_the_fill_in` (a 500) and `an_unreadable_gallery_stops_the_fill_in_rather_than_marking_it_gone` (an HTML body). Galleries 2-4 hold the workers busy. Galleries 5-8, queued behind them, are never fetched (`expect(0)`). Gallery 1 and galleries 5-8 stay `Unread`, `filling` turns false, and a second search makes no request.
     - Changed: the 300 ms timing assertion is dropped, since `filling: true` shows the answer did not wait. The comment about the request now says what is checked: the request finishes, and the fill-in lands its tags after it.
     - The downloads HTTP tests were run 5 times in a row with no failure.
4. `b87091d` refactor(dialogue): the held answer is a small `Answer` struct with named fields and an `answers(generation, phrase, among, order)` check, instead of a 6-tuple.

Verification after the fixes, each as its own call:
- `(cd web && npm run build && npm run check && npm test)`: passed (16 files, 177 tests; this branch now carries the cherry-picked web commits).
- `cargo fmt --all --check`: passed.
- `cargo clippy --workspace --all-targets -- -D warnings`: passed.
- `cargo test --workspace`: passed (384 passed, 0 failed, 8 ignored).

## Needs manual check
- Live hitomi: one single-tag `order=asc` query, pages 1 and 2. Page 2 should be served from the fetcher cache.
- A popularity sort with `order=asc` should return 400.
- A dialogue query with `order=asc`, if a corpus is present.
- The fill-in against real hitomi for old downloads. The Paseo data dir has none, so this is covered only by the mock tests.

## Open questions
None blocking. The NFC point above is the web part's call (it can normalize `q` before sending).
