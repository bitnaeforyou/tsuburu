# Add several first-screen tags at once with `or`

This file is published on the public mirror: no private URLs, account names, emails, home paths or tokens.

- Status: ready-for-implementation
- Spec: none
- Date: 2026-12-14
- Branch: work/web

## Goal
A community request: in Settings > First-screen tags, typing `tag:uncensored or tag:full_color` and pressing Add should add two tags, not one tag with that whole text. The first screen already shows works tagged with at least one of the chosen tags, so `or` reads naturally.

## Context
- The add form is in web/src/routes/Settings.svelte (`addHome`, ~line 371): it trims the draft and appends it as one tag via `saveHome([...home, tag])` (`api.setHomeTags`, `PUT /api/home`).
- Hidden tags use the same pattern (`addHidden`). They are out of scope: the request is about first-screen tags only.
- Strings: `home.*` keys in web/src/lib/locales/{en,ko,ja}.ts.

## Scope
- In: web only. A pure helper that splits a draft into tags, used by `addHome`; the hint text; tests.
- Out: server, hidden tags, search syntax, anything outside web/.
- Touches: web/src/lib/tags.ts (or a new small module beside it), its test file, web/src/routes/Settings.svelte, web/src/lib/locales/{en,ko,ja}.ts, a Settings test if one exists or a new one; report docs/plans/home-tags-or.report.md.

## Tasks
1. [ ] Pure `splitTags(draft: string): string[]`: split on the word `or` surrounded by whitespace, case-insensitive (`or`, `OR`, `Or`); trim each part; drop empty parts; drop duplicates (keep first). A tag that merely contains the letters "or" (e.g. `female:horns`, `tag:color`) is never split. Acceptance: unit tests for `a or b`, `a OR b`, extra spaces, `a or or b`, a single tag, tags containing "or", duplicates.
2. [ ] `addHome` adds every part, skipping tags already in the list, in one `saveHome` call. Nothing is sent if every part is already present or the draft is blank. Acceptance: a test that `tag:uncensored or tag:full_color` results in one `setHomeTags` call with both appended.
3. [ ] Tell readers it works: update the placeholder to show the `or` form (e.g. `female:glasses or tag:full_color`) and add one short sentence to `home.note` in en, ko and ja. Keep it short and natural.

## Verification
- `(cd web && npm run build && npm run check && npm test)`.

## Open questions
None.
