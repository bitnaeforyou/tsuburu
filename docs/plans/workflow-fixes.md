# Fix the agent workflow setup from 8bbe114

- Status: ready-for-implementation
- Spec: none
- Date: 2026-12-03
- Branch: agent/workflow-fixes

## Goal
Commit 8bbe114 set up the agent workflow (CLAUDE.md, .claude/settings.json, paseo.json, docs/plans/TEMPLATE.md, .gitignore). Two reviews found that its data isolation does not survive between Bash calls, that it published a private account name to the public mirror, and that several claims about releases and signing are wrong. Fix all of that forward in one small, reviewable set of commits, so agents in any worktree keep their stores inside `.agent-data/` and nothing private is tracked.

## Context
Everything tracked in this repo is published as written: `.github/workflows/mirror.yml` force-pushes `main` and `v*` tags to the public mirror and rewrites only commit name and email (filter-repo callbacks). File contents, commit messages, plans and reports go out verbatim. The private origin slug in CLAUDE.md line 36 is the only private string in tracked files today (a `git grep -i` for the owner's account name). The public mirror slug (`bitnaeforyou/tsuburu`) is already public in `Cargo.toml` `workspace.package.repository` and `LICENSE`, so it may stay where a command needs it.

Code facts (verified by the reviewers and the conductor):
- `tsuburu_store::data_dir()` (crates/tsuburu-store/src/lib.rs:104-118) reads `TSUBURU_DATA_DIR` at runtime and otherwise falls back to the per-user folder `~/Library/Application Support/la.tsuburu.tsuburu`. Nothing reads it at compile time (no `env!`/`option_env!` for it), so a cargo `[env]` entry cannot be baked into a release binary.
- `AppState::full` (crates/tsuburu-server/src/state.rs:128) calls `data_dir()`, so `cargo test` without the variable creates the real folder.
- `TSUBURU_CACHE_DIR` has no desktop fallback (crates/tsuburu-host/src/lib.rs:30); setting it on desktop only moves exported shards from `<data>/shards` to `<cache>/shards`, the phone layout. It is not a safety variable on desktop.
- Each agent Bash call is a fresh shell; a standalone `export` line does not carry over.
- Only `tools/publish-release.sh` reads `~/.tsuburu-signing` (via `${TSUBURU_SIGNING_DIR:-$HOME/.tsuburu-signing}`: tsuburu.jks, password.txt, releases.key, releases.pub). `tools/build-apk.sh` never touches it. The mirror token is a GitHub secret, not something this repo knows about.
- Release commit 127c972 (`chore: 0.6.16`) bumped the version in nine files: Cargo.toml, Cargo.lock, web/package.json, mobile/package.json, mobile/src-tauri/Cargo.toml, mobile/src-tauri/Cargo.lock, mobile/src-tauri/tauri.conf.json, mobile/src-tauri/gen/apple/project.yml, mobile/src-tauri/gen/apple/tsuburu-mobile_iOS/Info.plist. Tags are annotated; mirror.yml takes the release notes from the tag message. publish-release.sh must be re-run after any later push of the tag (see its header) and runs from the repo root after build-apk.sh.
- `rust-embed` embeds `web/dist` at compile time even in debug, so `serve` shows a stale UI unless `web/` is rebuilt first.
- `bind()` in crates/tsuburu/src/main.rs silently falls back to a random port when the requested one is busy; the real URL is on the "tsuburu is running at" line.
- The repo has no Playwright dependency, config or specs. UI checks use the headless `playwright` MCP if the agent has it.
- The local `mirror` remote push URL is already `no-push://use-origin` (done by the owner).

Decisions already made by the owner (do not re-ask, do not deviate):
1. Fix forward. Remove every private account name, email, home path (absolute macOS home-folder paths) and private URL from tracked files. Do NOT rewrite history.
2. Add to `.cargo/config.toml`, keeping the existing Windows sections unchanged:
   ```toml
   [env]
   TSUBURU_DATA_DIR = { value = ".agent-data/data", relative = true }
   ```
   with a one-line "why" comment in the file's existing comment style (agent and dev runs keep their stores inside the checkout; a variable already set in the environment still wins). Also add a SessionStart hook to `.claude/settings.json` that runs `mkdir -p "$CLAUDE_PROJECT_DIR/.agent-data/data"` and appends `export TSUBURU_DATA_DIR="$CLAUDE_PROJECT_DIR/.agent-data/data"` to `"$CLAUDE_ENV_FILE"`, so directly-run binaries are covered too.
3. Drop `TSUBURU_CACHE_DIR` and `.agent-data/cache` from the whole agent setup (CLAUDE.md, paseo.json setup and serve command).
4. Keep mirroring CLAUDE.md, `.claude/`, `paseo.json` and `docs/plans/`. Add the rule "everything tracked is public" to CLAUDE.md and to docs/plans/TEMPLATE.md: no private URLs, account names, emails, home paths or tokens, and no screenshots of hitomi content committed.
5. Remove the claim that `~/.tsuburu-signing` holds the mirror token; say only `tools/publish-release.sh` reads that folder.
6. Release section: derived from 127c972 (the nine files), annotated tag, publish-release.sh re-run rule; releases only on the owner's explicit order.
7. Drop the `Bash(npx playwright test*)` allow entry. The UI check uses the headless `playwright` MCP if available; otherwise the report says it was not available.
8. Keep CLAUDE.md short. Do not restate global rules (`~/.claude/CLAUDE.md`); point at them where needed.

Rejected: Claude Code sandbox mode (needs network allowlisting; not now). Shared `CARGO_TARGET_DIR` across worktrees (lock contention; not now). Excluding agent files from the mirror (changes mirror hashes).

## Scope
- In: CLAUDE.md, .claude/settings.json, .cargo/config.toml, paseo.json, docs/plans/TEMPLATE.md, .gitignore, .dockerignore, docs/context/, and this plan plus its report.
- Out (do not touch): any Rust or web source, tests, workflows under .github/, tools/*, Cargo.toml/Cargo.lock, git config, remotes, history. Do not read, list or modify `~/.tsuburu-signing` or `~/Library/Application Support/la.tsuburu.tsuburu`.
- Touches: CLAUDE.md, .claude/settings.json, .cargo/config.toml, paseo.json, docs/plans/TEMPLATE.md, .gitignore, .dockerignore, docs/context/, docs/plans/workflow-fixes*.md

## Tasks
1. [ ] Data isolation. Add the cargo `[env]` entry and the SessionStart hook (decision 2). Acceptance: in a fresh Bash call, `echo "$TSUBURU_DATA_DIR"` prints this worktree's `.agent-data/data` once a new session starts (see Verification note); `cargo test` and `cargo run` resolve the data dir under `.agent-data/data` with no prefix.
2. [ ] `.claude/settings.json`. Remove `Bash(npx playwright test*)` from allow. Keep the rest of allow (it only matters outside bypassPermissions). Replace the deny list with:
   ```json
   "Read(~/.tsuburu-signing/**)",
   "Edit(~/.tsuburu-signing/**)",
   "Bash(*.tsuburu-signing*)",
   "Edit(~/Library/Application Support/la.tsuburu.tsuburu/**)",
   "Bash(*Application Support/la.tsuburu*)",
   "Bash(git push*mirror*)",
   "Bash(git*push*bitnaeforyou*)"
   ```
   Do not deny `tools/publish-release.sh` or `tools/build-apk.sh` themselves (an ordered release runs them). Acceptance: valid JSON (`python3 -m json.tool`), hook present, entries as above.
3. [ ] paseo.json. Setup: `mkdir -p .agent-data/data` (no cache), keep the `.env*` copy and `cd web && npm ci && npm run build`. Serve: `(cd web && npm run build) && TSUBURU_DATA_DIR="$PASEO_WORKTREE_PATH/.agent-data/data" cargo run -p tsuburu -- serve --port "$PASEO_PORT" --no-open --warm-levels 0` (no TSUBURU_CACHE_DIR; use `$PASEO_WORKTREE_PATH`, falling back to `$PWD` only if you confirm in the Paseo docs or by experiment that `$PASEO_WORKTREE_PATH` is not set for scripts; record what you found). Acceptance: valid JSON; the serve script starts and binds (Verification).
4. [ ] CLAUDE.md rewrite, short. Required content:
   - Layout: fix the crate list (there is no `search` crate; search, index and gallery fetch live in `tsuburu-hitomi`; check `ls crates` and name what exists).
   - "Everything tracked is public" rule (decision 4), one short section or bullet: file contents, commit messages, plans and reports are published verbatim on the mirror; never write account names, emails, home paths, private URLs or tokens; never commit screenshots of hitomi content.
   - Data safety: `.cargo/config.toml` `[env]` and the SessionStart hook point `TSUBURU_DATA_DIR` at `.agent-data/data`; before running a built binary directly or any store-touching command outside cargo, confirm `echo $TSUBURU_DATA_DIR` prints a path inside the worktree, and stop and report if it is empty. Never let it resolve the real per-user folder, and never read, list or delete that folder (it was once emptied during agent work; cause unknown). Signing bullet per decision 5 (contents: Android keystore, its password, the release signing keys).
   - Verification: drop the `export` line and "run one command per call" wording that contradicted the block; say each line is its own Bash call. Commands: `(cd web && npm run build && npm run check && npm test)` (worktree setup already ran `npm ci`; rerun it only if `web/package-lock.json` changed), `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`. State these four are pre-approved for any plan in this repo, cold build included.
   - Tests and done (short): Rust unit tests in `#[cfg(test)]` beside the code; HTTP tests in `crates/tsuburu-server/tests/` build `AppState` over `tempfile::tempdir()`; never call `Store::open_default()` or `boot::assemble` from a test (verify these names exist with grep before writing them). Web tests are `web/src/**/*.test.ts` (vitest); new UI strings go into every file in `web/src/lib/locales/` (verify path). `#[ignore]` tests (OCR/AVIF samples, local tesseract, live hitomi requests in `crates/tsuburu-fetch/tests/live.rs`) are not run unless a plan lists them. Done = the four commands pass, report written, both committed on the plan's branch.
   - UI check: `paseo script start serve` (rebuilds `web/`, binds `$PASEO_PORT`, `--no-open`), read the real URL from the "tsuburu is running at" line, drive it with the headless `playwright` MCP if available (otherwise say so in the report), stop it with `paseo script stop serve`. Do not click backup/export hand-over (opens Finder), model enable (multi-GB download) or update. Never run `tsuburu` without `--no-open`. Mobile builds only when a plan lists them (one clause).
   - Repos and releases: no private account name. `origin` is the private work repo; the `Mirror` workflow copies `main` and `v*` tags to the public mirror (`workspace.package.repository`) and rewrites authorship only. Pushing `main` or a `v*` tag to `origin` publishes it, and a `v*` tag starts the public release build. Never push to the `mirror` remote or its URL. Push only on the owner's order (point at the global rule; do not restate it). Release steps per decision 6: bump every file `git show --stat 127c972` lists (name them), commit `chore: X.Y.Z`, annotated tag `git tag -a vX.Y.Z` (message = release notes), push `main` and the tag to `origin`, wait for the mirror's Release workflow, then from the repo root `tools/build-apk.sh <public repo>` and `tools/publish-release.sh vX.Y.Z <public repo>`; re-run publish-release.sh after any later push of the tag. `<public repo>` may be written as the slug already in Cargo.toml.
   - Delete "Nothing is deployed on the home server any more".
   Acceptance: `git grep -n -i -E '<owner account name>|<macOS home prefix>|<mail provider>|<email address pattern>'` over tracked files returns nothing (besides lock files, if any hit there, report them); every path, crate, script and function named in CLAUDE.md exists (check with ls/grep); file stays short (aim at or under the current length).
5. [ ] docs/plans/TEMPLATE.md. Spec line: `<path under docs/ or "none">` plus a note that the file is published on the mirror (no private URLs, names, home paths). Replace the Verification section with: the four commands in CLAUDE.md > Verification all passing, plus UI work via Paseo `serve` + headless `playwright` MCP with screenshots saved under `.agent-data/shots/` (git-ignored, never committed; describe them in the report), Mobile (only if listed) `<exact command>`, Other `<command>`. Remove the generic `npx playwright test`, `xcodebuild` and macOS lines and the `docs/plans/<slug>.shots/` line. Keep the Touches and task-size lines. Acceptance: no line refers to tooling the repo lacks.
6. [ ] `.dockerignore`: add `.agent-data/`. `.gitignore`: keep `/.agent-data`; adjust its comment only if it mentions the cache. Acceptance: `git check-ignore .agent-data/shots/x.png` succeeds.
7. [ ] Background-safe manual checks (record each result in the report, with the exact command and output summary):
   a. Worktree setup ran: `.agent-data/data` exists, `web/node_modules` and `web/dist` exist in this worktree. Note: setup ran from the OLD paseo.json (with cache), so `.agent-data/cache` may exist; that is expected.
   b. Env: in two separate Bash calls, print `echo "$TSUBURU_DATA_DIR"`. Your session started before the hook existed, so it will likely be empty; record that honestly. Then prove the hook command itself works by running the hook's command with `CLAUDE_PROJECT_DIR=$PWD CLAUDE_ENV_FILE=$(mktemp)` set inline and printing the resulting file.
   c. Store-touching test writes under `.agent-data/data`: with no TSUBURU_DATA_DIR in the shell (`env -u TSUBURU_DATA_DIR`), run one server test that goes through `AppState::full` (find it in `crates/tsuburu-server/tests/`), then show that `.agent-data/data` (e.g. `.agent-data/data/model` or its parent) was created or touched by it. To make it unambiguous, remove only `.agent-data/data` in this worktree first, then confirm the test recreated it.
   d. `paseo script start serve` (CLI: `/Applications/Paseo.app/Contents/Resources/bin/paseo --host 127.0.0.1:6767`; see `paseo script --help`) in this workspace binds the port: confirm with `curl -sS -o /dev/null -w '%{http_code}' http://127.0.0.1:<port>/` returning 200 and that the startup line shows the requested port. Do one headless `playwright` MCP navigate + snapshot of the home page if that MCP is available to you; never a headed browser, never save screenshots of hitomi content into tracked paths. Then `paseo script stop serve` and confirm the port is closed.
   e. Do NOT list, read or compare `~/Library/Application Support/la.tsuburu.tsuburu`; the conductor does that before and after.

8. [ ] (Added by conductor addendum.) Create `docs/context/` with three short files, all public on the mirror (no account names, emails, home paths, tokens or private URLs; run the private-string `git grep` over them):
   - `overview.md`: what tsuburu is, current state (version from Cargo.toml), and how agent work is run (conductor, handoff workers, per-part workers, two read-only reviewers, plans and reports in `docs/plans/`, at most two implementers in parallel, owner talks to the conductor through an Aside liaison).
   - `decisions.md`: dated decision log, newest last, starting with the 2026-12-03 entries.
   - `paseo.md`: the Paseo workspaces, agents, labels and message route (not this handoff's own temporary ids).
   - One line in CLAUDE.md Layout pointing at `docs/context/`.
   Also: never commit the review JSON inputs; they stay under `.agent-data/reviews/`. Acceptance: files exist, private-string grep empty, own `docs(context): ...` commit.

## Verification
Run each as its own Bash call from the worktree root:
- `(cd web && npm run build && npm run check && npm test)`
- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`
- `python3 -m json.tool .claude/settings.json >/dev/null && python3 -m json.tool paseo.json >/dev/null`
- `git grep -n -i -E '<owner account name>|<macOS home prefix>|<mail provider>'` (must be empty)
- The manual checks in task 7.

## Open questions
None. Rewriting history to remove the leaked name from the mirror is the owner's separate decision; do not attempt it.

> Note: private strings that appeared in the approved plan (the owner's account name, a home-folder prefix, a mail provider name) were replaced with placeholders before committing, because this file is published on the mirror.
