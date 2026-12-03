# Report: workflow-fixes

- Status: done, tasks 1–8 and the review fixes (one UI check could not run; see below)
- Plan: docs/plans/workflow-fixes.md
- Branch: agent/workflow-fixes

## Summary

- Tasks 1–6 are done, in small commits on this branch.
- `.cargo/config.toml` gains `[env] TSUBURU_DATA_DIR = { value = ".agent-data/data", relative = true }`. `.claude/settings.json` gains a SessionStart hook that creates `.agent-data/data` and writes `export TSUBURU_DATA_DIR=...` to `$CLAUDE_ENV_FILE`.
- `.claude/settings.json`: dropped `Bash(npx playwright test*)` and replaced the deny list exactly as the plan gives it.
- `paseo.json`: setup no longer creates a cache folder. `serve` rebuilds `web/` and sets only `TSUBURU_DATA_DIR="${PASEO_WORKTREE_PATH:-$PWD}/.agent-data/data"`.
  - `$PASEO_WORKTREE_PATH` is set for workspace scripts. I checked this with a temporary, uncommitted probe `serve` command that dumped `PASEO_*` variable names. The variable was present and equal to the worktree path. The `$PWD` fallback was added in review, for workspaces on the main checkout.
- `CLAUDE.md` rewritten:
  - correct crate list
  - an "everything tracked is public" section
  - data safety via cargo `[env]` and the hook
  - the signing folder is read only by `publish-release.sh`
  - four pre-approved verification commands, plus test, done and UI-check rules
  - release steps taken from the `chore: 0.6.16` commit (the nine files, annotated tag, publish-release re-run rule)
  - origin is described without naming it, and the home-server line is removed.
- `docs/plans/TEMPLATE.md`:
  - marked public
  - Spec line is now a docs path
  - Verification now points at CLAUDE.md, Paseo `serve` + the headless `playwright` MCP, and `.agent-data/shots/`
  - removed the generic Playwright, xcodebuild and macOS lines.
- `.dockerignore` gains `.agent-data/`. The `.gitignore` comment no longer mentions a cache.
- Task 8 (conductor addendum) is done:
  - New `docs/context/` with `overview.md` (what tsuburu is, version 0.6.16, how agent work is run), `decisions.md` (2026-12-03 entries, newest last) and `paseo.md` (workspaces, agents, labels, message route; this handoff's own temporary ids are left out).
  - One new line in `CLAUDE.md` Layout points at it.
  - Task 8 was added to the plan in its own commit.
  - The review JSON inputs were never in `docs/plans/`; they stay untracked under `.agent-data/reviews/`.
- The committed copy of the plan uses placeholders in its grep patterns.

## Review fixes

Both reviewers found no blockers. These fixes were applied as separate commits:

1. `.claude/settings.json` deny list:
   - `Bash(*Application Support/la.tsuburu*)` became `Bash(*Support/la.tsuburu*)`, which matches both the quoted and the backslash-escaped spelling.
   - Added `Read(~/Library/Application Support/la.tsuburu.tsuburu/**)` and `Bash(git -C * push*mirror*)`.
2. The SessionStart hook writes to `$CLAUDE_ENV_FILE` only when it is set.
   - Run by hand with `CLAUDE_PROJECT_DIR=$PWD CLAUDE_ENV_FILE=$(mktemp)`: exit 0, and the file got the one `export` line.
   - Run with `env -u CLAUDE_ENV_FILE`: exit 0, no output, and `.agent-data/data` was still created.
3. `paseo.json` serve uses `${PASEO_WORKTREE_PATH:-$PWD}`.
4. `CLAUDE.md`:
   - Data safety now warns against running the `mobile/` shell on the desktop. I verified this first: `mobile/src-tauri/src/lib.rs:48` always sets `TSUBURU_DATA_DIR` to `app_data_dir()`, and the Tauri identifier `la.tsuburu.tsuburu` matches `ProjectDirs::from("la", "tsuburu", "tsuburu")`, so on a desktop that is the real per-user folder.
   - It also says to run tests only through cargo from inside a checkout, and requires a path inside a checkout's `.agent-data/`.
   - Layout is trimmed to "the rest are feature crates", and the `npm ci` note is folded into the Verification intro.
   - Result: 43 lines and 664 words, down from 45 lines and 669 words.
5. The slip is now worded neutrally:
   - `docs/context/decisions.md` says only that it was fixed forward.
   - The commit id and the line pointer are gone from the plan's title, Goal and Context.
   - The plan's closing note and this report no longer describe what the slip was.
6. `docs/context/paseo.md`: the reviewers' labels gain `project=tsuburu`, and bypassPermissions is stated once for all agents.
7. `docs/plans/TEMPLATE.md` Branch line: `agent/<slug> (handoff) or work/<part> (part worker)`.

Checks after the review fixes, each its own Bash call (no source changed, so no cargo or npm run):

| Command | Result |
|---|---|
| `python3 -m json.tool .claude/settings.json >/dev/null && python3 -m json.tool paseo.json >/dev/null` | pass |
| Private-string `git grep` over tracked files | empty |
| `git log --format=%B main..HEAD` grepped for the account name, home prefix, mail provider and an email pattern | empty |
| `wc -lw CLAUDE.md` | 43 lines, 664 words |

## Tests

Each command ran as its own Bash call from the worktree root. The session's shell had no `TSUBURU_DATA_DIR` set, so the cargo commands depended on `[env]` alone.

| Command | Result |
|---|---|
| `(cd web && npm run build && npm run check && npm test)` | pass: 14 files, 142 tests |
| `cargo fmt --all --check` | pass (exit 0) |
| `cargo clippy --workspace --all-targets -- -D warnings` | pass (exit 0) |
| `cargo test --workspace` | pass (exit 0); all suites ok, only `#[ignore]` tests ignored |
| `python3 -m json.tool .claude/settings.json >/dev/null && python3 -m json.tool paseo.json >/dev/null` | pass |
| `git grep -n -i -E '<owner account name>\|<macOS home prefix>\|<mail provider>'` | empty |
| Task 4 grep with the email pattern added | only hits are the `x-access-token:$MIRROR_TOKEN@github.com/$MIRROR_REPO.git` URL templates in `.github/workflows/mirror.yml` (lines 126, 142): variables only, no private data; `.github/` is out of scope |
| Private-string `git grep` (with email pattern) over `docs/context/` and `CLAUDE.md` after task 8 | empty; across the repo, the base grep is still empty |
| `git check-ignore -v .agent-data/shots/x.png` | ignored by `.gitignore:19:/.agent-data` |

### Manual checks (task 7)

- a. Setup: `.agent-data/data`, `web/node_modules` and `web/dist` exist. `.agent-data/cache` also exists, as expected from the old setup.
- b. Env: `echo "$TSUBURU_DATA_DIR"` printed an empty value in two separate Bash calls. This session started before the hook existed, so that is expected.
  - I then took the hook's command from `.claude/settings.json` and ran it with `CLAUDE_PROJECT_DIR=$PWD CLAUDE_ENV_FILE=$(mktemp)`. It exited 0 and wrote one line, `export TSUBURU_DATA_DIR="<worktree>/.agent-data/data"`. Sourcing that file printed the worktree path.
  - Not checked: the hook firing in a fresh session.
- c. Store test: I ran `rm -rf ./.agent-data/data`, which left the folder absent. Then I ran `env -u TSUBURU_DATA_DIR cargo test -p tsuburu-server --test keywords`, which goes through `AppState::full`: 6 passed. Afterwards `.agent-data/data` existed again, created by the test.
- d. Serve: `paseo --host 127.0.0.1:6767 script start serve` got port 63206.
  - The terminal showed the web build, then `Running target/debug/tsuburu serve --port 63206 --no-open --warm-levels 0` and `tsuburu is running at http://127.0.0.1:63206/`, so it bound the requested port.
  - `curl` returned 200 after about 10 s.
  - `.agent-data/data` then contained `library.redb`, `downloads.redb`, `dialogue.redb` and `images/`.
  - `paseo script stop serve` stopped it. After that, `curl` failed to connect and `lsof` showed no listener on 63206.
- e. I did not list, read or compare the per-user data folder or the signing folder.

## Needs manual check

- **Playwright snapshot not done.** The headless `playwright` MCP is registered but fails to start: Chrome is not installed (`Chromium distribution 'chrome' is not found`). Installing it is a global change and was not done, so the navigate + snapshot of the home page did not run. The UI was confirmed only by HTTP 200.
- **Hook not seen in a fresh session.** No new Claude Code session started in this worktree during the work. Next session, `echo "$TSUBURU_DATA_DIR"` should print `<worktree>/.agent-data/data`.
- **Per-user folder.** The conductor compares it before and after, as the plan says.

## Follow-ups (not done, out of scope)

- A Rust fix so the mobile shell sets `TSUBURU_DATA_DIR` only when it is unset, or only under a mobile `cfg`. This needs its own plan.
- The README line about where dev runs store data.
- The headless `playwright` MCP needs Chrome, which is a global install for the owner to decide on.

## Open questions

None.
