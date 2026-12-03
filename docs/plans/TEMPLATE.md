# <Feature name>

This file is published on the public mirror: no private URLs, account names, emails, home paths or tokens.

- Status: ready-for-implementation
- Spec: <path under docs/ or "none">
- Date: YYYY-MM-DD
- Branch: agent/<slug> (handoff) or work/<part> (part worker)

## Goal
One paragraph: what changes for the user and why.

## Context
Research findings that affect implementation, with source links.
Decisions already made and the alternatives rejected, with reasons.

## Scope
- In: ...
- Out (do not touch): ...
- Touches: <directories or files this work modifies; used to check overlap with parallel handoffs>

## Tasks
Keep each task small enough to be one reviewable commit. For bug fixes, task 1 is a failing test that reproduces the bug.
1. [ ] <task>. Acceptance: <observable result>
2. [ ] ...

## Verification
- The four commands in CLAUDE.md > Verification, all passing.
- UI work: Paseo `serve` + the headless `playwright` MCP; screenshots go under `.agent-data/shots/` (git-ignored, never committed) and are described in the report.
- Mobile (only if listed): <exact command>
- Other: <command>

## Open questions
Stop and ask before deciding on these.
