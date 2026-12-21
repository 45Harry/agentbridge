# 0002. Rationale: live session views in every tool, with real time write back and no copies

> Written for the virtual folder design, now [fuse-design.md](fuse-design.md). What was built instead, and why: [index.md](index.md) and `DECISIONS.md` (2026-12-21).

## Context

> ⚠️ Premise note: you asked for the whole history when a session from another tool is opened, real time write back, and no copies. A tool shows only what it reads from its own folder or database. For tools that read a session from a plain file (Claude Code, Codex), the file can be virtual: agentbridge builds it from the original on every read, so nothing is stored. For tools that keep messages inside SQLite (OpenCode, and Antigravity's per conversation databases), there is no file to fake, so full history there would need real rows, a copy. This spec gives those two pointers instead. It also depends on Claude Code and Codex accepting a symlink into a FUSE mount and only appending to it; that is unproven, so it is the first build step and a go or no go.

Spec 0001 replaced copy based sync with an MCP server, so the AI in any tool can read any session, and continuation turns are written back to the origin. It lost the native list: sessions from other tools no longer appear in each tool's own resume list. Before that, copies gave the list and the full history, at the cost of hundreds of copies, a 5.1 GB OpenCode database, drift, `pull` conflicts and a shell hook.

You want the list back, the full history on open, write back in real time, and no copies.

Forces:
- Each tool lists only its own store, scoped by folder (`CONNECTORS.md`): Claude Code per encoded folder, Codex by rollout `cwd` through its `threads` index, OpenCode by project, Antigravity by workspace.
- Claude Code sessions are JSONL files; Codex history is a JSONL rollout file with a small index row; OpenCode messages are rows in one database; Antigravity bodies are one SQLite database per conversation.
- The existing gates forbid writing while a tool is open, which today means any process of that tool anywhere, so a write back into a Claude Code origin waits for as long as you use Claude Code at all.
- The crate is synchronous; `DECISIONS.md` keeps async out except for narrow uses.
- About 11,000 sessions on this machine. Some sessions hold thousands of messages.
- Linux on this machine (`/dev/fuse`, `fusermount3` present); the project also ships Mac and Windows wheels.

## Options considered

### Option 1: FUSE live views for file based tools, pointers for database tools (chosen)

A user service mounts a virtual folder. Claude Code and Codex get symlinks to virtual files built from the origin on read; their appends are caught and written back at once. OpenCode and Antigravity get two turn pointers.

**Pros**:
- Full, current history in two tools with nothing stored.
- Write back happens on the write itself, the truest form of real time.
- Reuses the converters and writers that carry the lessons from real bugs.

**Cons**:
- A background service and FUSE, both new to the repo, with a new failure mode (mount down).
- Two tools still show only pointers.
- Linux only for now.

### Option 2: Pointers everywhere, real time write back

Two turn pointers in all four tools; a loop writes continued pointers back every few seconds.

**Pros**:
- No FUSE, smallest new surface.
- Works on every OS.

**Cons**:
- Opening any session shows two turns until the AI loads the history, which is the thing you rejected.

### Option 3: Full copies, kept fresh live

Old sync with a live watcher, and write back to the origin.

**Pros**:
- Full history in all four tools.

**Cons**:
- It is copying, which you ruled out, with all its drift and disk cost.

### Option 4: Copy on first open

Pointers everywhere; the first time one is opened, it is replaced by a full copy.

**Pros**:
- Full history in all four tools, only for sessions you use.

**Cons**:
- Still copies, and the first open shows a pointer until a reopen.

## Rationale

You ruled out copies and pointers alone, which leaves virtual files wherever a tool reads a session from a file: the bytes are produced on demand from the one real session, so there is nothing to drift and nothing to reconcile. Catching the tool's own appends inside the file system gives real time write back without polling for those tools. Where a tool keeps messages in SQLite, no file trick can stand in for rows, so the honest best is a pointer; the alternative is a copy.

Choices made in this spec, each with the runner up:
- Antigravity gets pointers, not views. Its bodies are per conversation SQLite databases; serving a database image and making sense of page writes and journal files is fragile. Runner up: try a virtual database image, rejected as too risky for 25 sessions.
- The narrowed open check for Claude Code and Codex origins (a process of that tool in the origin's folder). Real time write back is impossible with the old whole tool rule, because you would almost always have one of them open. These tools only write the file of the session they have open, and a session is only resumed in its own folder. Runner up: keep the old rule, which makes write back wait for hours.
- Writes are accepted only at the end; anything else fails. A tool that rewrites files would otherwise corrupt the view. Runner up: accept any write into the tail, rejected because it cannot be mapped back to turns.
- Tails are kept, not deleted after write back, and rendered as the tool wrote them, so Claude Code's `parentUuid` chain and Codex's two views stay exactly as the tool expects. Runner up: drop the tail and render the written back turns from the origin, which changes their ids and breaks the chain.
- One process (`agentbridge live`) owns the mount, refresh and write back for views and pointers, run as a systemd user unit. Runner up: refresh in the MCP helper, rejected because views need a long running process anyway.
- `fuser` without libfuse, synchronous callbacks on its own thread. Runner up: `fuse3` with tokio, which brings an async runtime the crate avoids.
- Rendering is pinned per open file handle and cached in memory by origin fingerprint, at most 256 entries. Runner up: render on every read, which would make large sessions unusable.
- The probe comes first and can switch a tool to pointers by a constant, recorded in `CONNECTORS.md`. Runner up: build first and find out later, which risks the whole feature on an unknown.
