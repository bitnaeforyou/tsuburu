# Paseo layout

## Workspaces (project `tsuburu`)

| Workspace | Id | Checkout |
|---|---|---|
| `conductor` | wks_66e6b4dcab6a5de9 | main checkout |
| `aside` | wks_8ea43942bff938ce | main checkout |
| `server` | wks_dbe9985665901a5c | worktree on `work/server` |
| `web` | wks_599631d3fa244824 | worktree on `work/web` |
| `mobile` | wks_16676f27226b1628 | worktree on `work/mobile` |

Parts own disjoint paths: `server` owns `crates/`, `Cargo.toml`, `Cargo.lock`, `rustfmt.toml`, `.cargo/`, `Dockerfile`, `.dockerignore`, `compose.yaml`, `packaging/`, `tools/` and `.github/`; `web` owns `web/`; `mobile` owns `mobile/`. Everything else (`CLAUDE.md`, `docs/`, `.claude/`, `paseo.json`, READMEs, `LICENSE`, `.gitignore`) belongs to the conductor. Parts may be renamed or split when a later design needs it. One-off handoff workers get a temporary worktree on `agent/<slug>`, archived after merge.

## Agents

| Role | Id or name | Model | Labels |
|---|---|---|---|
| Conductor | 6b23bac5-997e-4a5c-8ae9-b9246c24e6f8 | Opus 5.5 high | `project=tsuburu role=conductor` |
| Owner liaison | fa93e4c0-86cf-4b26-99bb-1e5d5c9ef87b | Aside | `project=tsuburu role=owner-liaison` |
| Part worker `tsuburu-server` | eeabb687-8ab5-4f6c-9995-d287fe32a7eb | Opus 5.5 medium | `project=tsuburu role=worker area=server` |
| Part worker `tsuburu-web` | 8719105b-e801-4047-8253-0e5affb5edbf | Opus 5.5 medium | `project=tsuburu role=worker area=web` |
| Part worker `tsuburu-mobile` | cda8e5f0-5d19-4dd7-91f2-b6b1eefdf929 | Opus 5.5 medium | `project=tsuburu role=worker area=mobile` |
| Handoff worker | per handoff | Opus 5.5 medium | `project=tsuburu role=worker flow=handoff handoff=<slug>` |
| Reviewers | per handoff, short-lived | Opus 5.5 high + Fable 5.2 high | `project=tsuburu role=reviewer flow=handoff handoff=<slug>` |

All agents run in bypassPermissions mode. Reviewers are archived after their report.

## Message route

Owner <-> Aside liaison <-> conductor. Anything the owner must see or approve goes through the liaison.

## Pushing

The conductor may push `main` to `origin` once the work is verified (the Verification commands in `CLAUDE.md` pass), reviewed where the workflow calls for review, and a `git grep` over tracked files for private strings (account names, emails, home paths, private URLs, tokens) comes back empty. Pushing `main` to `origin` also publishes it through the `Mirror` workflow. Tags, releases and anything else that touches the mirror go to the owner through the Aside liaison.
