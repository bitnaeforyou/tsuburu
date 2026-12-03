# Decisions

Dated decision log, newest last.

- 2026-12-03: Agent work restarts fresh; earlier agent setups are not carried over.
- 2026-12-03: Agents run in Paseo in bypassPermissions mode; the deny list in `.claude/settings.json` and the rules in `CLAUDE.md` are the guard rails.
- 2026-12-03: Stores are isolated per checkout under `.agent-data/data`, via the cargo `[env]` entry in `.cargo/config.toml`, the SessionStart hook in `.claude/settings.json`, and `paseo.json`.
- 2026-12-03: `TSUBURU_CACHE_DIR` is dropped from the agent setup; on desktop it only moves exported shards and is not a safety variable.
- 2026-12-03: Tracked files carry no private identifiers; an earlier slip was fixed forward. Rewriting history is the owner's call (open).
- 2026-12-03: Everything tracked is treated as public: file contents, commit messages, plans and reports are mirrored verbatim.
