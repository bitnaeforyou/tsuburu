# Hidden tags accept `or`, and the conductor push rule is written down

This file is published on the public mirror: no private URLs, account names, emails, home paths or tokens.

- Status: ready-for-implementation
- Spec: none
- Date: 2026-12-15
- Branch: work/web

## Goal
(1) Settings > Tags never to show takes several tags at once joined by `or`, the same way First-screen tags does since `home-tags-or`. A work with any hidden tag is already left out, so `or` reads naturally. (2) The owner approved that the conductor pushes verified merges of `main` to `origin`; the global rules only allow that when the repo says so, so write it down.

## Context
- `splitTags(draft)` exists in web/src/lib/tags.ts (tests in tags.test.ts). `addHome` in web/src/routes/Settings.svelte uses it; `addHidden` (~line 342) still trims and appends one tag; its input placeholder is `yaoi` (~line 929).
- web/src/routes/Settings.test.ts covers the first-screen form; extend it for the hidden form.
- Strings: `hidden.*` keys in web/src/lib/locales/{en,ko,ja}.ts. The `home.note` sentence added by `home-tags-or` is the model for wording.
- CLAUDE.md "Repos and releases" says "Push only on the owner's order (global rules)". docs/context/paseo.md has no push rule.

## Scope
- In: web/src/routes/Settings.svelte (`addHidden`, its placeholder), web/src/routes/Settings.test.ts, web/src/lib/locales/{en,ko,ja}.ts (`hidden.note` only), docs/context/paseo.md, CLAUDE.md (that one bullet), the report.
- Out: server, search syntax, `home.*` strings, anything else.

## Tasks
1. [ ] `addHidden` adds every part of `splitTags(hiddenDraft)` not already hidden, in one `saveHidden` call; nothing sent if none is new. Placeholder shows the `or` form, keeping today's example first (e.g. `yaoi or guro`). Add one short sentence to `hidden.note` in en, ko and ja, matching the `home.note` wording. Acceptance: Settings tests: two tags hidden with one `setHiddenTags` call; already-hidden parts skipped; nothing sent when all are present.
2. [ ] docs/context/paseo.md: add a short "Pushing" section: the conductor may push `main` to `origin` after the work is verified (the Verification commands pass) and reviewed where the workflow calls for review, and a private-string `git grep` over tracked files is empty; pushing `main` to `origin` also publishes it through the Mirror workflow; tags, releases and anything else touching the mirror go to the owner through the Aside liaison. CLAUDE.md: change "Push only on the owner's order (global rules)." to say the same in one clause, pointing at docs/context/paseo.md. Keep both short. Acceptance: the two files agree; no other lines change.

## Verification
- `(cd web && npm run build && npm run check && npm test)`.

## Open questions
None.
