# tsuburu

A lightweight client for searching and reading hitomi.la: one Rust binary that serves a Svelte UI on loopback, plus a Tauri mobile shell and a container image. The global `~/.claude/CLAUDE.md` rules apply; this file only adds what is specific to this repo.

## Layout

- `crates/*`: Rust workspace (edition 2024, rust 1.90). `tsuburu` is the CLI entry, `tsuburu-server` the axum server and boot, `tsuburu-store` the redb stores; the rest are feature crates (search, dialogue, OCR, keywords, update, ...).
- `web/`: Svelte 5 + Vite UI, embedded into the binary at compile time. Build it before any cargo build that should serve the real UI.
- `mobile/`: Tauri shell for Android and iOS that runs the same server in-process. See `mobile/README.md`.
- `tools/`: release helpers (`build-apk.sh`, `publish-release.sh`) and dictionary build.
- `docs/plans/`: handoff plans and reports. `docs/superpowers/`: older design specs, read-only reference.

## Data safety

- Every command that may open a store (`cargo test`, `cargo run`, the app) runs with `TSUBURU_DATA_DIR` and `TSUBURU_CACHE_DIR` pointing inside the worktree's `.agent-data/`. Never let it fall back to the real per-user folder (`~/Library/Application Support/la.tsuburu.tsuburu`); that folder was once emptied during agent work and the cause is still unknown.
- Never read, print, copy or move anything in `~/.tsuburu-signing` (signing keys and the mirror token). Only `tools/publish-release.sh` and `tools/build-apk.sh` use it, and only in a release the owner ordered.

## Verification

All background-safe; run one command per call.

```bash
export TSUBURU_DATA_DIR="$PWD/.agent-data/data" TSUBURU_CACHE_DIR="$PWD/.agent-data/cache"
(cd web && npm ci && npm run build && npm run check && npm test)
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

- `#[ignore]` tests that need `TSUBURU_OCR_SAMPLE` or `TSUBURU_AVIF_SAMPLE` are not run unless a plan says so.
- To see the UI, run the Paseo `serve` script (binds `$PASEO_PORT`, `--no-open`) and check it with headless Playwright. Never run `tsuburu` without `--no-open`.
- Android and iOS builds are heavy and only run when a plan lists them.

## Repos and releases

- `origin` (private, where work happens). `mirror` = `bitnaeforyou/tsuburu` (public; CI tests, releases and the ghcr image live there). The `Mirror` workflow copies `main` and `v*` tags across and rewrites authorship.
- Push branches and tags to `origin` only; never push to `mirror` (it would publish unrewritten authorship).
- A release is: bump `workspace.package.version`, tag `vX.Y.Z` on `origin`, wait for the mirror release build, build the APK with `tools/build-apk.sh bitnaeforyou/tsuburu`, then `tools/publish-release.sh vX.Y.Z bitnaeforyou/tsuburu`. Only on the owner's explicit order in the current session.
- Nothing is deployed on the home server any more.
