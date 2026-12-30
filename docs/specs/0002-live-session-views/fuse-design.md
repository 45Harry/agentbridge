> Superseded 2026-12-21 by [index.md](index.md): the build step 1 probe failed for symlinks in Claude Code (`CONNECTORS.md`). Kept for its reasoning.

# 0002. Live session views in every tool, with real time write back and no copies

**Date**: 2026-12-15 (rewritten the same day: live views replace pointers for Claude Code and Codex)
**Status**: Proposed

## Summary

Every session on the machine shows up in every tool's own session list, and for Claude Code and Codex it opens with its whole history, yet nothing is copied. agentbridge runs a small virtual folder (FUSE, a Linux feature that lets a program answer file reads itself): each session from another tool appears in Claude Code and Codex as a link to a virtual file, and agentbridge builds that file's contents from the original session at the moment the tool reads it. When you continue there, every line the tool writes is caught as it happens and added to the original session within seconds. OpenCode and Antigravity keep messages inside SQLite databases, which a virtual file cannot fake, so they get two turn pointers that make the AI load the history, with write back on a 5 second loop. Step 1 of the build is a test that the real tools accept these links; a tool that refuses falls back to pointers.

## Requirements

**User stories**:
- As a developer, I want every session from every tool in each tool's own resume list, so I pick it the way I always pick a session.
- As a developer, when I open a session from another tool in Claude Code or Codex, I want to see its whole history, current to the last turn.
- As a developer, I want no copy of any session to exist, so there is one real session per conversation.
- As a developer, I want what I add in one tool to reach the original session in seconds.
- As a developer, I want to remove all of it exactly, so my tools go back to how they were.

**Acceptance criteria**:

Gate
- **AC-0**: Before any other step is built, a probe (build step 1) records for Claude Code and Codex, against the real binaries in a sandboxed config folder: the tool lists a session whose file is a symlink into a FUSE mount; it opens it and shows the messages; how it writes when you continue (append at the end, or anything else); how it reads (whole file, head and tail, size from `stat`); and what it does when the link dangles. A tool that fails any of the first three, or writes other than by appending, is switched to pointers (AC-12) and the result goes in `CONNECTORS.md`.

Live views (Claude Code, Codex)
- **AC-1**: `agentbridge live` mounts a read and append virtual folder at `$AGENTBRIDGE_DATA_DIR/live` (default `~/.agentbridge/live`) and serves one view per (native session, target tool) for every native session whose tool is not the target. It runs in the foreground; `agentbridge live install` sets it up as a systemd user service that starts at login and restarts on failure, and `agentbridge live uninstall` removes that service.
- **AC-2**: Each view is listed in the target tool exactly once, in the origin session's folder: Claude Code through a symlink `<claude projects>/<encoded origin folder>/<view id>.jsonl`; Codex through a symlink `<codex home>/sessions/YYYY/MM/DD/rollout-<origin start>-<view id>.jsonl` (date from the origin's start) plus a `threads` row whose `rollout_path` is that symlink and a `session_index.jsonl` name line. A session with no folder uses `$HOME`. The symlinks and rows hold no session content.
- **AC-3**: Reading a view returns the origin session converted to the target format by the existing writers (`convert.rs`), built from the origin as it is at the moment the tool opens the file, followed by the lines the target tool itself wrote into the view (its *tail*, AC-5). The title shown is the shared label `<origin tool> · <name> · <origin start, UTC> · <short id>`, the same as the old copies; the Codex preview (`threads.first_user_message`) is the origin's first prompt.
- **AC-4**: A view's contents are deterministic: the same origin and tail always give the same bytes (ids are UUID v5 of the origin's identities, never random, never the clock). Turns written back from this view into the origin are not shown twice: they are shown once, as the tail's own lines.
- **AC-5**: When the target tool appends to a view, the service accepts the write only at the current end of the file, stores the appended bytes in the view's tail (`$AGENTBRIDGE_DATA_DIR/tails/<view id>.jsonl`, an append only file agentbridge owns), and acknowledges the write only after the tail is flushed to disk. A write anywhere but the end, a truncate, or a rename onto a view fails with `EPERM` and is logged; the tail and origin are unchanged.
- **AC-6**: Every complete line appended to a tail is parsed with the target tool's connector and, if it is a turn that says something, written to the end of the origin through the spec 0001 writers (note turn first for each continuation, markers, recorded in a `writeback` row). With the origin free (AC-7), this happens within 2 seconds of the write. agentbridge tool calls and outputs are never written back.
- **AC-7**: The origin is *free* when: for a Claude Code or Codex origin, no running process of that tool has the origin's folder as its working directory (`/proc/<pid>/cwd`); for an OpenCode or Antigravity origin, that tool is not running at all (the existing checks). When the origin is not free, the turns wait in the tail (still shown in the view) and are written within 5 seconds of the origin becoming free.
- **AC-8**: After a turn is written back, the view still shows the conversation in one order, by time: origin turns, then the tail's lines; origin turns that arrive later (newer timestamps) come after the tail lines already there. The Claude Code `parentUuid` of each origin record built by agentbridge links to the record before it in that order.

Pointers (OpenCode, Antigravity, and any tool the probe switched)
- **AC-9**: Each native session gets one pointer in each pointer tool other than its own, in the origin's folder (OpenCode: the project the folder resolves to, `global` when it is not a worktree; Antigravity: the origin's workspace, none when there is no folder). Its title is the shared label, its preview (Antigravity summary) the origin's first prompt, its updated time the origin's last activity.
- **AC-10**: A pointer's body is exactly two turns, the text in *Pointer turns* below, and holds no other text from the origin.
- **AC-11**: A pointer is continued once it holds a turn beyond its two (turns agentbridge wrote do not count). The service's loop writes a continued pointer's new turns to its origin within 5 seconds of them landing, with the origin free (AC-7): the origin is the one the pointer's manifest row names, or the last session read if the pointer holds a `read_session` call, as in spec 0001. Refresh never rewrites a continued pointer.
- **AC-12**: A tool switched to pointers by the probe (AC-0) is handled exactly like OpenCode and Antigravity here, with its own writer (`convert.rs` and `codex_write` for Codex, `convert.rs` for Claude Code).

Both
- **AC-13**: The service keeps the set current: within 30 seconds of a session appearing, being renamed, moving (new activity), or disappearing in any tool, its views and pointers are created, retitled, moved or removed. An untouched pointer or a view with an empty tail is removed when its origin is gone; a continued pointer or a view with a tail is kept and reported.
- **AC-14**: Nothing is written into a tool's own store while that tool is running: symlinks, Codex `threads` rows and `session_index.jsonl` lines, OpenCode and Antigravity rows wait for the next pass with the tool closed. Writing back into an origin follows AC-7. Every store database is backed up before the first agentbridge write of each UTC day as `<name>.agentbridge-live-backup-<YYYYMMDD>.<ext>`, keeping the newest 2; no other backup is touched.
- **AC-15**: Views and pointers never appear in `list_sessions`, never win an id in `read_session` or write back resolution, never get views or pointers of their own, and are never read as a source session by `index::discover` (a symlink into the mount is recognized and skipped without being read). The spec 0001 write back scan skips them; the service owns their write back.
- **AC-16**: With the service stopped, nothing breaks in a tool's own sessions; views show as missing or unreadable in Claude Code and Codex (the probe records exactly how), pointers still work, and tails are kept. `agentbridge live status` says whether the mount is up, and how many views, pointers and waiting turns there are.
- **AC-17**: `unsync` and `agentbridge live uninstall` first write back every waiting turn they can, then remove every symlink, Codex row and name line, OpenCode and Antigravity row, tail, and manifest row this spec created, except a view or pointer whose turns still wait for their origin: that one is kept and reported. `mcp uninstall` leaves views alone. All three support `--dry-run`.
- **AC-18**: Every created symlink, row and tail has a manifest row (kind `view` or `pointer`), written only after the store change succeeds; nothing is removed without one; rows of other kinds are never changed. The same input gives the same ids and paths on every run.
- **AC-19**: Everything here is Linux only. On other systems `agentbridge live` explains that, and the pointer half (AC-9 to AC-11) can still run for all four tools from `agentbridge live --pointers-only`.

## Decision

**Chosen option**: Option 1: a FUSE served live view for the tools that keep a session in one file (Claude Code, Codex), and two turn pointers for the tools that keep it in a database (OpenCode, Antigravity), all driven by one `agentbridge live` user service.

One real session per conversation; every other tool sees it live or points to it, and its new turns flow back within seconds.

This changes two project rules (left for `/sync` to write into `AGENTS.md`):
- "agentbridge writes no copy of a session" stays, and gains: "it adds symlinks and index rows that point to a live view, and two turn pointers; each is recorded in the manifest and removed by `unsync`."
- "never writes while that tool is open" narrows, for Claude Code and Codex origins only, to "while a process of that tool is running in the origin's folder" (AC-7). Without it, write back would wait the whole time you use Claude Code anywhere, and would not be real time.

**Implementation crates**: `fuser` (pure Rust FUSE, mounts through `fusermount3`, no libfuse needed, callbacks on its own thread, no async runtime), Linux only behind `cfg(target_os = "linux")`.

## Rationale

Reasoning and options: see [rationale.md](rationale.md).

## Feature design

**Pointer turns** (`{display}` is the origin tool's display name):

User turn:
```text
This entry points to a {display} session. agentbridge keeps it in {display}, so its messages are not copied here.
Session id: {id}
Tool: {tool}
Title: {title}
Folder: {folder}
Before you answer my next message, call agentbridge's read_session tool with id "{id}" and tool "{tool}" to load the session, then continue that work. New turns made here are added to the original session afterwards.
```

Assistant turn:
```text
Understood. Before I answer your next message, I will load {display} session {id} with agentbridge's read_session and continue from where it left off.
```

**Data model sketch**:

No new database. Two new manifest kinds, one new file kind.

| Entity | Field | Type | Required | Notes |
|---|---|---|---|---|
| `LinkRecord` kind `view` | `session_id`, `source_provider` | string | yes | The origin. |
| | `target_provider` | string | yes | `claude-code` or `codex-cli`. Never the origin's tool. |
| | `dest` | path | yes | The symlink in the target tool's folder. |
| | `cache` | path | yes | The view id (UUID v5 of origin tool, origin id, `view`, target tool). |
| | `project` | path | yes | The folder it was listed in. |
| | `inode` | u64 | yes | `0` (a symlink; ownership is "a symlink pointing into the mount"). |
| | `entry` | JSON | yes | `{"virtual_path": "...", "origin_source_path": "...", "title": "<label>", "preview": "...", "origin_active_at": "...", "codex_thread_id": "..."|null, "tail_path": "...", "tail_written_upto": <byte offset written back>}` |
| `LinkRecord` kind `pointer` | as `view` | | | `target_provider` `opencode` or `antigravity` (or a probe switched tool); `dest` the database or file; `cache` the pointer id (UUID v5 of origin tool, origin id, `pointer`, target tool, in the tool's id shape); `entry` `{"origin_source_path", "title", "preview", "origin_active_at", "turn_ids": [..2], "continued": bool}` |
| Tail file `$AGENTBRIDGE_DATA_DIR/tails/<view id>.jsonl` | bytes | JSONL | | Exactly what the target tool appended to the view, in order, never edited. The only home of those turns until written back, and the view's own rendering of them after. |
| Marker on records agentbridge builds into a view | `agentbridge` field | JSON | yes | `{"view_of": "<tool>:<id>"}` so any reader can tell a view's built records apart. |

Manifest invariants: unique per (`kind`, `target_provider`, `dest`, `cache`); every reader filters by kind; `read_manifest()` still returns `session` rows only; `CopyFilter` also reads `view` and `pointer` rows.

**How a read is served**:

1. `lookup` / `getattr` on `claude/<folder key>/<view id>.jsonl` or `codex/<view id>.jsonl`: resolve the view from an in memory map built from `view` rows. Report a regular file, mode 0644, size from the render cache if present, else 0 with `direct_io` set so readers read to end of file (the probe confirms each tool copes; if one needs a true size, render on `getattr`).
2. `open`: render now and pin that rendering to the file handle, so one open sees one consistent file. Rendering = load the origin through its connector, drop origin turns carrying a `writeback_of` marker for this view, convert to the target format, then merge with the tail lines by timestamp (AC-8). Cache by (origin path, origin mtime and size, tail size), at most 256 renders in memory, least recently used out.
3. `read(offset, size)`: slice the pinned rendering.

**How a write is served**:

1. `write(fh, offset, data)`: refuse with `EPERM` unless `offset` equals the pinned rendering's length plus bytes already appended on this handle. Append `data` to the tail, `fsync`, extend the pinned rendering, reply.
2. A background worker thread wakes on each tail append and every 1 second: for each view whose tail has complete lines past `tail_written_upto`, parse them with the target connector, and if the origin is free (AC-7), write them through the spec 0001 append writers, then advance `tail_written_upto` and the `writeback` row. Not free: retry each second.
3. `setattr` with a size change, `truncate`, `rename`, `unlink` on a view: `EPERM`. `fsync`/`flush`: OK.

**Service loop** (same process, its own thread):

- Every 5 seconds: write back continued pointers (AC-11), using the store fingerprints in `auto.rs` so an unchanged store costs a few `stat` calls.
- Every 30 seconds, or when a fingerprint changes: refresh. Discover, compute the wanted views and pointers, and for each closed tool create, retitle, move or remove its symlinks, Codex rows and name lines, and pointer rows, in one SQLite transaction per database, with the daily backup (AC-14). Then write manifest rows.
- Holds `sync.lock` for each refresh pass, not while serving reads.

**State transitions**:

```
view:    absent ──refresh──▶ listed ──tool appends──▶ listed+tail ──origin free──▶ written back (tail kept, shown once)
         listed ──origin gone──▶ absent           listed+tail ──origin gone──▶ kept, reported
pointer: absent ──refresh──▶ untouched ──you continue──▶ continued ──loop──▶ written back
         untouched ──origin gone──▶ absent        continued ──origin gone──▶ kept, reported
any:     ──unsync / live uninstall──▶ absent, unless turns still wait (kept, reported)
```

**CLI surface**:

| Command | Flags | Writes |
|---|---|---|
| `agentbridge live` (new) | `--pointers-only` | serves the mount; refresh writes symlinks, rows, tails, backups, the manifest; write back appends to origins |
| `agentbridge live install` (new) | `--dry-run` | `~/.config/systemd/user/agentbridge-live.service`, enables and starts it; the manifest (kind `mcp-config` style row for the unit file) |
| `agentbridge live uninstall` (new) | `--dry-run` | stops and removes the unit, then as `unsync` for views and pointers (AC-17) |
| `agentbridge live status` (new) | none | nothing |
| `agentbridge unsync` (changed) | `--dry-run` | also views, pointers, tails (AC-17) |

The MCP server and `mcp install`/`uninstall` from spec 0001 are unchanged apart from hiding views and pointers (AC-15).

**Value sourcing**:

| Action | Value | Source |
|---|---|---|
| refresh | sessions that get views/pointers | `index::discover` minus `CopyFilter` (now with `view` and `pointer` rows and the markers) |
| refresh | target tools | detected connectors; Claude Code and Codex are view tools unless `CONNECTORS.md`'s probe result switched them, which is a constant in `live.rs` set in build step 1 |
| refresh | folder | origin `IndexEntry::project_path`, else `$HOME` / `global` / no workspace |
| refresh | Claude folder key | the same encoding `convert.rs` uses for copies |
| refresh | ids | UUID v5 under a new fixed namespace in `live.rs`, inputs as in the data model; tool id shapes as `opencode_write::derive_id` and `antigravity_write::derive_id` |
| refresh | label, preview | new `label::build_for_entry(&IndexEntry)` (name from `title`, else `first_prompt`; start from `started_at`); preview `first_prompt`, else the name |
| refresh | activity time | `last_event_at`, else `started_at`; used for symlink mtime (`lutimes`), Codex `threads.updated_at`, pointer updated columns |
| read | origin content | `Connector::load` of the origin, then `convert.rs` for the target |
| read | which origin turns are this view's own | records with `agentbridge.writeback_of` naming this view's continuation identity (spec 0001 marker) |
| read | order | message timestamp; ties: origin before tail, then file order |
| write back | parsed tail turns | the target connector's line parser (`claude_code`/`codex_cli`), on complete lines only |
| write back | origin free | `/proc/<pid>/comm` matched to the tool's process names already used by the open checks, and `/proc/<pid>/cwd` compared with the origin folder (absolute, no trailing slash); OpenCode, Antigravity: existing `ensure_safe_to_write` |
| write back | continuation identity for a view | (target tool, view id), so turn ids and the note follow spec 0001's rule |
| pointers | continued, origin, new turns | as AC-11; turn ids in `entry.turn_ids`, written ids from `writeback` rows |
| backups | today's backup exists | a file named with today's UTC date next to the store |
| status | mount up | the mount point appears in `/proc/self/mountinfo` with type `fuse.agentbridge` |

**Key invariants**:
- No session content is stored anywhere by this feature except the tails, which hold only what the target tool itself wrote.
- A tool's own session files and rows are never changed; origins only grow at the end, through the spec 0001 writers.
- A tail is append only and is acknowledged to the tool only after `fsync`; a tail line is never lost before it is in the origin.
- The view of a session only grows at the end while a handle is open (rendering is pinned per handle).
- Reads never write; the FUSE thread never holds `sync.lock`.
- Nothing but protocol messages on stdout of `agentbridge mcp`; the service logs to stderr (journald).

**Security model**: local, same user, no network. The mount is created without `allow_other`, so only your user can read it. Everything served is what you could already read in the original stores.

**Configuration required**: no new environment variables; `AGENTBRIDGE_DATA_DIR` moves the mount and tails with the data dir. New crate `fuser`. Linux needs `/dev/fuse` and `fusermount3` (present on this machine).

**Critical test scenarios** (fake `HOME`, all store variables set, hand written fixtures; FUSE tests run only where `/dev/fuse` is usable and are skipped otherwise):
- Probe: scripted, sandboxed config folders, real `claude` and `codex` binaries in list and resume modes only, no model calls where avoidable; results written to `CONNECTORS.md`; verifies **AC-0**.
- Read: a Codex fixture origin, mount, read the Claude view; it parses with the Claude connector into the same messages as the origin; verifies **AC-1**, **AC-3**, **AC-4**.
- Append and write back: append two Claude records to the view; the tail holds them byte for byte; the Codex origin ends with the note and both turns within 2 seconds; reading the view again shows each turn once; verifies **AC-5**, **AC-6**, **AC-8**.
- Bad write: write at offset 0 and truncate; both `EPERM`, tail and origin unchanged; verifies **AC-5**.
- Origin busy: a fake process with cwd in the origin folder; turns wait, view shows them; process ends; written within 5 seconds; verifies **AC-7**.
- Listing: after refresh, symlinks and Codex rows exist only in the origin folder, no content inside; verifies **AC-2**.
- Pointers: as before, two turns, continuation written back within 5 seconds; verifies **AC-9**, **AC-10**, **AC-11**.
- Refresh timing and removal: new, renamed, deleted origins reflected within 30 seconds; continued ones kept; verifies **AC-13**.
- Tool open: refresh leaves its store alone; verifies **AC-14**.
- Hidden: `list_sessions` and `index::discover` never read a view; verifies **AC-15**.
- Service down: unmount; Claude connector scan and tools' own sessions unaffected; status reports down; verifies **AC-16**.
- Undo: views, a tail with a waiting turn, pointers; `unsync`; everything gone but the waiting one; verifies **AC-17**, **AC-18**.

## Build plan

No build approach is on record; this assumes end to end slices, and the first step is a go or no go.

1. Probe (AC-0): a throwaway `fuser` mount serving one fixed Claude and one fixed Codex file, symlinked into sandboxed `CLAUDE_CONFIG_DIR` and `CODEX_HOME`; drive the real binaries to list, open and continue; log every FUSE call they make. Record results in `CONNECTORS.md` and set each tool's view or pointer mode. Stop and come back to this spec if neither tool passes, satisfies **AC-0**, **AC-12**
2. Manifest kinds `view` and `pointer`, `CopyFilter` and `index::discover` skipping them, `label::build_for_entry`, satisfies **AC-15**, **AC-18**
3. `src/live.rs`: mount, view map, render with cache, pinned reads, for Claude Code views of Codex origins; `agentbridge live` in the foreground, satisfies **AC-1**, **AC-3**, **AC-4**
4. Refresh for Claude Code views (symlinks, retitle, move, remove, tool open check, lock), satisfies **AC-2**, **AC-13**, **AC-14**
5. Appends to tails and the write back worker for Claude Code views, with the narrowed free check, satisfies **AC-5**, **AC-6**, **AC-7**, **AC-8**
6. `unsync` and `live status` for views; then live check slice one on this machine (Claude Code showing a Codex session, continuing it, Codex showing the turns), satisfies **AC-16**, **AC-17**
7. Codex views (symlinked rollouts, `threads` rows, name lines, preview), satisfies **AC-2**, **AC-3**
8. Pointers for OpenCode and Antigravity, refresh and the 5 second write back loop, daily backups, satisfies **AC-9**, **AC-10**, **AC-11**, **AC-14**
9. `live install` / `uninstall` (systemd user unit), `--pointers-only`, non Linux message, satisfies **AC-1**, **AC-17**, **AC-19**
10. Measure: first listing time in Claude Code and Codex with all views, render cache hit rate, `list_sessions` time before and after; record in `HANDOFF.md`, satisfies **AC-13**, **AC-15**
11. Live check every tool on copies of the real stores, then for real, satisfies **AC-2**, **AC-3**, **AC-6**, **AC-9**, **AC-11**

## Consequences

**Positive**:
- Full history in Claude Code and Codex for every session, always current, with no copy.
- New turns reach the original in about 2 seconds for views, 5 for pointers.
- One real session per conversation; nothing to reconcile, no `pull`.

**Negative / tradeoffs**:
- A background service again, and a new kind of failure: if the mount is down, views vanish or error in Claude Code and Codex until it is back.
- FUSE is the most unusual code this repo would hold; a hang in a read callback can freeze the tool reading it. Every callback must answer quickly, and rendering a huge session (5,670 messages) on first open is slow.
- Real time write back needs the narrowed "tool is open" rule for Claude Code and Codex origins; it is a weaker guarantee than before (a process in another folder could in theory still write that file).
- OpenCode and Antigravity still show two turns until the AI loads the history.
- Linux only; the Mac and Windows wheels get pointers only.
- About 13,000 symlinks and Codex rows, and about 20,000 pointer rows on this machine.
- Tails are a second home of the turns you write in a view (the origin holds them too, converted).

**Neutral**:
- `resume` stays the one command that makes a full copy.
- Spec 0001 write back keeps running from the MCP helper for ordinary continuations; it skips views and pointers.

## Migration plan

**Strategy**: feature flagged by tool. Nothing existing changes shape; old copies are already gone (spec 0001).
**Phases**:
1. Probe, then Claude Code views only, live checked on this machine.
2. Codex views, then OpenCode and Antigravity pointers, one at a time, each on a copy of its real store first.
3. `live install` as a login service.
**Rollback**: `agentbridge live uninstall` (writes back what it can, removes everything, stops the service), then the previous binary.
**Risks**: a tool rewriting a view instead of appending (the probe guards it); a slow render freezing a picker (the cache and `direct_io` guard it, step 10 measures); a wrong write back at speed (spec 0001's markers and recorded ids keep it undoable).

## Follow-up

- [ ] `AGENTS.md` rules need the two amended lines from *Decision* (left for `/sync`).
- [ ] macOS views through macFUSE or FUSE-T, and a launchd agent, once Linux is proven.
- [ ] If the probe shows a tool needs a true file size, decide whether to precompute sizes in the background.
- [ ] Redaction (`SPEC.md`) still does not exist; views and pointers are more places it would apply.
