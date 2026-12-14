# Report: hidden-tags-or-and-push-rule

- Status: done
- Branch: work/web

## Summary
1. `addHidden` in `web/src/routes/Settings.svelte` now splits the draft with `splitTags`, drops parts already hidden, and saves the rest in one `saveHidden` call; nothing is sent when no part is new. The placeholder reads `yaoi or guro`. `hidden.note` in en, ko and ja gains the same "join with or" sentence as `home.note`. Settings tests cover the hidden form: two tags in one `setHiddenTags` call, already-hidden parts skipped, nothing sent when all are present.
2. `docs/context/paseo.md` has a new "Pushing" section (conductor may push verified, reviewed `main` to `origin` after an empty private-string `git grep`; that push also publishes through the Mirror; tags, releases and other mirror-touching work go to the owner through the Aside liaison). The CLAUDE.md "Repos and releases" bullet now says the same in one clause and points at that section. No other lines changed.

## Tests
- `(cd web && npm run build && npm run check && npm test)`: build OK; svelte-check 0 errors, 0 warnings; vitest 200 passed (200).

## Needs manual check
- The Settings > Tags never to show form in a running app (not driven in a browser for this change).

## Open questions
None.
