# 0002. Every session in every tool's own list, with no copies

**Date**: 2026-12-21 (replaces the virtual folder design of 2026-12-15, kept in [fuse-design.md](fuse-design.md))
**Status**: Built

## Summary

`agentbridge link` puts every session on the machine in every other tool's own session list. Each entry (a *pointer*) is a real session of two turns that names the original and tells the AI to load it with `read_session`. The original's messages are never copied. What you add in an entry is written to the end of the original.

## Acceptance criteria

- **AC-1**: Each session with a name or first prompt, whose folder still exists, has one entry in every other detected tool, in the session's own folder, titled `<tool> · <name> · <start, UTC> · <short id>`.
- **AC-2**: An entry holds two turns written by agentbridge and no message of the original beyond its name.
- **AC-3**: Ids are UUID v5 of (origin tool, origin id, target tool). A second run with nothing changed writes nothing.
- **AC-4**: Everything someone says in an entry reaches the original once, including what was typed before the AI loaded it. Loading the original (the MCP call and its output) does not.
- **AC-5**: An entry someone continued is never rewritten, and is removed only when its turns are in the original.
- **AC-6**: While a tool is open, only new entry files may be added to it (Claude Code, Codex). Changes to existing entries and all database writes wait. Codex indexes its entries itself. Write back keeps the spec 0001 rule: the original's tool must be closed.
- **AC-7**: Entries follow their session: renamed or newer sessions update them, deleted sessions remove them. An entry the user deletes in a tool stays deleted until the session changes.
- **AC-8**: Entries never appear in `list_sessions` and never get entries of their own.
- **AC-9**: `unlink` and `unsync` remove exactly the entries, and leave written back turns in the originals. `link` and `unlink` support `--dry-run`.
- **AC-10**: Each database is backed up before the first write of a UTC day, newest two kept.

## How it stays current

`link` sets a flag in the data dir. From then on the helper that `agentbridge mcp` starts refreshes the entries when any tool with the MCP server starts and again after it closes. `link --watch` checks every 5 seconds instead.

## Known limits

- Opening an entry shows two turns, not the old messages.
- Antigravity gets entries only where its CLI store exists; the IDE's store has no list agentbridge can add to.
- Codex keeps the name line of a removed entry in `session_index.jsonl`; it points at nothing.
- OpenCode's free models refuse an unforked entry; a fork of it works (`opencode run -s <id> --fork`).
- Not run against the real Antigravity CLI.

## Follow-up

- [ ] Real time write back while the original's tool is open elsewhere (needs a change to the "never while open" rule).
- [ ] A Claude Code `SessionStart` hook that loads the original when an entry is opened, without waiting for the AI to call the tool.
