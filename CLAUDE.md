# tsuburu

A lightweight client for searching and reading hitomi.la: one Rust binary that serves a Svelte UI on loopback, plus a Tauri mobile shell and a container image. The global `~/.claude/CLAUDE.md` rules apply; this file only adds what is specific to this repo.

## Layout

- `crates/*`: Rust workspace (edition 2024, rust 1.90). `tsuburu` is the CLI entry, `tsuburu-server` the axum server and boot, `tsuburu-store` the redb stores, `tsuburu-hitomi` search, index and gallery fetch; the rest are feature crates.
- `web/`: Svelte 5 + Vite UI, embedded into the binary at compile time (debug builds too). Rebuild it before any cargo build that should serve the current UI.
- `mobile/`: Tauri shell for Android and iOS that runs the same server in-process. See `mobile/README.md`.
- `tools/`: release helpers (`build-apk.sh`, `publish-release.sh`) and dictionary build.
- `docs/plans/`: plans and reports. `docs/context/`: overview, decision log, Paseo layout. `docs/superpowers/`: old specs, read-only.

## Everything tracked is public

The `Mirror` workflow publishes file contents, commit messages, plans and reports verbatim. Never write account names, emails, home paths, private URLs or tokens into them, and never commit screenshots of hitomi content.

## Data safety

- `.cargo/config.toml` `[env]` and the SessionStart hook point `TSUBURU_DATA_DIR` at `.agent-data/data`. Every `AppState` resolves `data_dir()`, so run tests only through cargo from inside a checkout (test binaries run directly get no `[env]`). Before running a binary outside cargo, `echo $TSUBURU_DATA_DIR` must print a path inside a checkout's `.agent-data/`; if not, stop and report.
- Never run the `mobile/` shell on the desktop (`tauri dev`, `cargo run` in `mobile/src-tauri`): `mobile/src-tauri/src/lib.rs` always sets `TSUBURU_DATA_DIR` to the real per-user folder.
- Never resolve, read, list or delete that folder (`~/Library/Application Support/la.tsuburu.tsuburu`); it was once emptied during agent work, cause unknown.
- Never read, print, copy or move `~/.tsuburu-signing` (Android keystore, its password, release signing keys). Only `tools/publish-release.sh` reads it.

## Verification

Background-safe and pre-approved for any plan, cold build included; each line is its own Bash call from the checkout root (setup already ran `npm ci`; rerun it only if `web/package-lock.json` changed):

```bash
(cd web && npm run build && npm run check && npm test)
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

- Tests: Rust unit tests in `#[cfg(test)]` beside the code. HTTP tests in `crates/tsuburu-server/tests/` build `AppState` over `tempfile::tempdir()`; never call `Store::open_default()` or `boot::assemble` from a test. Web tests are `web/src/**/*.test.ts` (vitest); new UI strings go into every file in `web/src/lib/locales/`. `#[ignore]` tests (OCR/AVIF samples, local tesseract, live hitomi requests in `crates/tsuburu-fetch/tests/live.rs`) run only when a plan lists them.
- Done: the four commands pass, the report is written, and both are committed on the plan's branch.
- UI check: `paseo script start serve` (rebuilds `web/`, binds `$PASEO_PORT`, `--no-open`). Read the real URL from the "tsuburu is running at" line (a busy port silently falls back to a random one), drive it with the headless `playwright` MCP if available (otherwise say so in the report), then `paseo script stop serve`. Do not click backup/export hand-over (opens Finder), model enable (multi-GB download) or update. Never run `tsuburu` without `--no-open`. Mobile builds only when a plan lists them.

## Repos and releases

- `origin` is the private work repo. The `Mirror` workflow copies `main` and `v*` tags to the public mirror (`workspace.package.repository` in `Cargo.toml`) and rewrites authorship only. Pushing `main` or a `v*` tag to `origin` publishes it; a `v*` tag also starts the public release build.
- Never push to the `mirror` remote or its URL. The conductor may push verified, reviewed `main` to `origin` as `docs/context/paseo.md` "Pushing" says; tags, releases and every other push only on the owner's order.
- Release, only on the owner's explicit order: bump the version in the nine files the `chore: 0.6.16` commit touched (`Cargo.toml`, `Cargo.lock`, `web/package.json`, `mobile/package.json`, `mobile/src-tauri/Cargo.toml`, `mobile/src-tauri/Cargo.lock`, `mobile/src-tauri/tauri.conf.json`, `mobile/src-tauri/gen/apple/project.yml`, `mobile/src-tauri/gen/apple/tsuburu-mobile_iOS/Info.plist`), commit `chore: X.Y.Z`, `git tag -a vX.Y.Z` (the message is the release notes), push `main` and the tag to `origin`, wait for the mirror's Release workflow, then from the repo root run `tools/build-apk.sh bitnaeforyou/tsuburu` and `tools/publish-release.sh vX.Y.Z bitnaeforyou/tsuburu`. Re-run `publish-release.sh` after any later push of the tag.
