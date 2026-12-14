# Report: home-tags-or

- Status: done
- Branch: work/web
- Commits: `ab0897e` feat(web): split a tag draft on a bare or; `8056425` feat(web): add every first-screen tag joined by or in one save; `43a59cc` feat(web): show the or form in the first-screen tags hint

## Summary
1. `splitTags(draft)` in `web/src/lib/tags.ts` splits on a bare `or` (any case, whitespace or the draft's edge on both sides), trims parts, drops empty parts and keeps the first of each repeated tag. `tag:color`, `female:horns`, `male:orc` and `tag:or` stay whole.
2. `addHome` in `web/src/routes/Settings.svelte` adds every part not already chosen in one `saveHome` call; nothing is sent when the draft is blank, only `or`, or every part is already chosen. The draft is cleared in each case.
3. The placeholder now reads `female:glasses or tag:full_color`, and `home.note` gained one sentence in en, ko and ja saying several tags can be added at once with `or`.

## Decisions
- A leading or trailing `or` (`or a or`) is treated as a separator too and drops out, so the draft never becomes a tag named `or`.
- No component test for Settings existed; `web/src/routes/Settings.test.ts` is new. It mocks the child components and leaves every other API call pending, so only the first-screen tags section answers.

## Tests
- `(cd web && npm run build && npm run check && npm test)`: build ok; svelte-check 0 errors, 0 warnings; vitest 17 files, 197 tests passed.
- New: 6 cases in `web/src/lib/tags.test.ts` (`a or b`, `OR`/`Or`, extra spaces, `a or or b`, single tag with inner space, tags containing "or", duplicates); 4 cases in `web/src/routes/Settings.test.ts` (one `setHomeTags` call with both tags appended, skipping chosen tags, nothing sent when all are chosen, nothing sent for a bare `or`).

## Needs manual check
- The Settings screen was not driven in a browser; the placeholder and note text were checked only by build and type-check. A quick look at Settings > First-screen tags in each locale would confirm the longer placeholder fits the input.

## Open questions
None.
