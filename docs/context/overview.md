# Overview

tsuburu is a lightweight client for searching and reading hitomi.la: one Rust binary that serves a Svelte UI on loopback, plus a Tauri shell for Android and iOS that runs the same server in-process, and a container image.

Current state: version 0.6.16 (`workspace.package.version` in `Cargo.toml`).

## How work is run

- A conductor agent in the main checkout plans, dispatches, integrates and verifies. It does not implement.
- Handoffs: one worker per task in its own Paseo worktree on `agent/<slug>`, following `docs/plans/<slug>.md` and finishing with `docs/plans/<slug>.report.md`.
- Parts: `server`, `web` and `mobile` each have a standing worktree workspace on `work/<part>` with an idle worker `tsuburu-<part>` that takes tasks from the conductor. They own disjoint paths (see `paseo.md`).
- Each handoff gets two read-only reviewers, one focused on verification and one on design.
- At most two implementers run in parallel.
- The owner talks to the conductor through an Aside liaison agent.

See `paseo.md` for the workspace and agent layout and `decisions.md` for why things are the way they are.
