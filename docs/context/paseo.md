# Paseo layout

## Workspaces (project `tsuburu`)

| Workspace | Id | Checkout |
|---|---|---|
| `conductor` | wks_66e6b4dcab6a5de9 | main checkout |
| `aside` | wks_8ea43942bff938ce | main checkout |
| `<part>` | per part | worktree on `work/<part>` |

Part workspaces exist only after the owner approves a design that fixes the parts; there are none yet. Handoff workers get a temporary worktree on `agent/<slug>`, archived after merge.

## Agents

| Role | Id or name | Model | Labels |
|---|---|---|---|
| Conductor | 6b23bac5-997e-4a5c-8ae9-b9246c24e6f8 | Opus 5.5 high | `project=tsuburu role=conductor` |
| Owner liaison | fa93e4c0-86cf-4b26-99bb-1e5d5c9ef87b | Aside | `project=tsuburu role=owner-liaison` |
| Part worker | `tsuburu-<part>` | Opus 5.5 medium | `project=tsuburu role=worker area=<part>` |
| Handoff worker | per handoff | Opus 5.5 medium | `project=tsuburu role=worker flow=handoff handoff=<slug>` |
| Reviewers | per handoff, short-lived | Opus 5.5 high + Fable 5.2 high | `project=tsuburu role=reviewer flow=handoff handoff=<slug>` |

All agents run in bypassPermissions mode. Reviewers are archived after their report.

## Message route

Owner <-> Aside liaison <-> conductor. Anything the owner must see or approve goes through the liaison.
