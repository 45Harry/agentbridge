# DECISIONS.md

Record of significant, hard-to-reverse choices for `agentbridge`. Append new entries;
never silently rewrite history here — if a decision changes, add a new dated entry
that supersedes the old one and say so explicitly.

---

## 2026-07-30 — Language: Rust

**Choice:** Rust, single binary, `cargo install agentbridge`.

**Alternatives considered:** TypeScript/Node (`npm i -g`).

**Rationale:**

- **Distribution.** The spec's explicit bias is "cleanest single-binary distribution."
  A Rust binary has zero runtime dependency — no Node version to match, no
  `node_modules` to go stale. `cargo install` (and later prebuilt release binaries)
  gives a true single artifact. A Node CLI still requires a compatible Node on `PATH`
  and either a global npm install or a bundler (pkg/nexe) with its own edge cases.
- **Concurrent-safe reads of foreign SQLite/JSONL.** Hard constraint #3 requires
  opening other tools' SQLite databases read-only/immutable while they may be
  actively written by a running agent, and streaming very large (100MB+) JSONL files
  line-by-line without loading them fully into memory. Rust's ownership model plus
  `rusqlite`'s explicit `OpenFlags` (read-only, immutable, no mutex) makes the
  "never block, never corrupt" guarantee easier to state and test than in Node,
  where `better-sqlite3` is synchronous-only and WASM SQLite builds complicate
  immutable/URI mode.
- **FTS story.** SQLite's built-in FTS5 extension is available from Rust via
  `rusqlite` with the `bundled` feature (statically links its own libsqlite3, so we
  are never at the mercy of a system SQLite lacking FTS5). No second search engine
  (e.g. Tantivy) is needed at this project's scale — deferred, see below.
- **Streaming JSONL.** `serde_json::Deserializer::from_reader(...).into_iter()` gives
  a natural streaming row-by-row parse over a `BufReader`, which is what "never load
  a 100MB transcript fully into memory" and "tolerate a truncated final line" need.

**Costs accepted:**

- Slower iteration than TypeScript for a first-time contributor; more upfront types.
- Async story (needed for M7 watch mode and possibly the MCP server transport) adds
  a runtime dependency (`tokio`) — scoped to only the crates/binaries that need it.
- Fewer existing "provider format" examples to crib from in Rust vs. the JS agent
  ecosystem; connectors are written from scratch against reverse-engineered formats
  either way (see `CONNECTORS.md`), so this cost is mostly about developer ergonomics,
  not correctness risk.

**Not chosen now, may revisit:** Tantivy (full-text engine) — SQLite FTS5 covers the
search surface (`search_history` MCP tool, `agentbridge ls`/`grep`-style queries) at
the scale of "one person's local agent transcripts." Revisit only if FTS5 query
latency becomes a measured problem.

---

## 2026-07-30 — License: MIT

Simplest permissive license, matches the stated goal of a small, inspectable local
CLI others can freely embed or fork. No patent-heavy dependency surface that would
make Apache-2.0's explicit patent grant meaningfully safer.

---

## 2026-07-30 — SQLite schema/migration approach

- Single SQLite file in the tool's own data dir (`XDG_DATA_HOME`-style, override via
  `AGENTBRIDGE_DATA_DIR`), **never** inside a foreign tool's directory (hard
  constraint: read-only on foreign dirs, one narrow exception in M5 covered
  separately).
- A `schema_version` table plus an ordered list of embedded `.sql` migration files
  (`migrations/0001_init.sql`, `0002_...sql`, ...), applied inside a transaction at
  startup, forward-only. No down-migrations — matches "stable, versioned schema with
  forward migrations" in the spec.
- Content-derived FTS5 virtual table (`messages_fts`) kept in sync via SQLite
  triggers on the `messages` table, not app-level dual-writes, so it can never drift
  out of sync with a partial write.

---

## 2026-07-30 — Connector interface: sync + streaming iterators, not async, at the core

`scan()` returns a lazy iterator of cheap `RawSession` metadata (no full-body read);
`load(id)` does the expensive full parse. Both are synchronous blocking calls
executed on worker threads (`std::thread` / a small scoped-thread pool), one thread
per provider, per hard constraint "scan each provider in a separate task so one slow
or locked provider cannot stall the others." Async (`tokio`) is reserved for M6 (MCP
server transport) and M7 (watch mode / file-change debounce), where it earns its
complexity; the core indexing path stays synchronous and easy to reason about /
easy to unit test without a runtime.

---

## 2026-07-30 — `agy` / "antigravity cli" connector deferred to a research spike

User confirmed the fourth M2 connector target is **Antigravity CLI** (Google's
agentic CLI/IDE tool, also referenced as an OAuth provider style in unrelated
projects). I do not have a verified, current description of its on-disk session
storage format. Per the spec's own reverse-engineering methodology (`CONNECTORS.md`,
"last verified against version X on date Y"), this connector will be built in M2 by:

1. Installing/inspecting a real Antigravity CLI session on a test machine (or asking
   the user to share a **redacted** sample directory listing + one sample file).
2. Documenting the discovered format in `CONNECTORS.md` before writing the parser.
3. Building synthetic fixtures from that documented format — never shipping fixtures
   copied from real user data.

This does not block M1 (Claude Code + Codex CLI), which proceeds first.

---

## 2026-08-01 — Sync loop is the product; picker-listing is dropped as a requirement

Supersedes the "everything must appear in each tool's native session picker"
goal (see DESIGN.md §1, and HANDOFF's now-archived failed-picker section). The
real verification of 2026-07-31 showed Codex's `/resume` picker lists from a
SQLite index (`state_5.sqlite` → `threads`) that no file drop can reach, and
Claude Code's picker was never automated either. Chasing each vendor's private
index is unbounded work with no durable payoff.

**What replaced it:** a write-back sync loop, verified live end to end:

- `agentbridge init` once (read-only discovery), `agentbridge auto install`
  (shell hook), then the `auto watch` loop re-syncs any new session created
  in any tool into every other tool.
- Sessions continue across tools *by id* (`resume`), which the real binaries
  accept — proven for Claude Code ↔ Codex CLI ↔ OpenCode.
- Turns appended in one tool are pulled back into an append-only overlay and
  folded into the other tools' copies (`pull` + `sync`).
- Delivery is files (hardlinked cache artifacts), not foreign index INSERTs —
  except OpenCode, where the SQLite write path carries backup-before-write,
  tagged rows, and a refuse-while-running guard.

**Accepted:** a foreign session is reachable by id in another tool's picker
only when that tool indexes by directory scan (Claude Code does; Codex CLI
does not unless a future `backfill_state` check says otherwise).

## 2026-08-01 — Antigravity CLI connector: read-only first

The research spike from 2026-07-30 completed. Antigravity CLI stores sessions
as SQLite databases under `~/.gemini/antigravity-cli/conversations/` (tables:
`trajectory_meta`, `steps`, `gen_metadata`, `executor_metadata`,
`parent_references`, `trajectory_metadata_blob`, `battle_mode_infos`), with a
`conversation_summaries.db` alongside for previews/workspace URIs. Step
payloads are Cortex protobufs decoded with a minimal hand-rolled reader (no
deps, raw-slice descent — documented in `CONNECTORS.md` §6).

**Decision:** ship the **read connector** now — antigravity sessions are
discovered as sources and materialized into every other tool, verified
against the operator's real databases. The **write connector** (materializing
foreign sessions into antigravity, and mapping successful model-response text
in type-17 steps, currently only error text at `.24.3.1` is known) waits for
the CLI's model quota to reset so the binary can be exercised live. This is
safe by construction: antigravity has no `live_root`/converter in sync.rs, so
sync never writes into it.

---

## 2026-08-01 — Codex picker listing: build the `threads` writer

The operator hit the picker gap in person (`codex /resume` showed exactly one
session). The open question in CONNECTORS.md §2 was then answered on the real
machine: `backfill_state` = 'complete' means backfill is a **one-time
migration** (it ran once, indexed nothing, never re-runs), so file drops can
never reach the picker and the "let Codex discover the files" route does not
exist.

**Decision:** implement the planned `threads` INSERT after all — the original
requirement, now with the facts to justify it. `src/codex_write.rs` (v0.3.0)
mirrors the OpenCode treatment exactly: backup before first write, rows tagged
`thread_source = 'agentbridge'`, `INSERT OR IGNORE` keyed on the deterministic
UUID v5 (genuine rows never touched), refuse-while-running guard, `unsync`
removes tagged rows only, `--dry-run` untouched. Verified against the real
binary: `codex delete <id> --force` → `Deleted session` for an inserted row.

---

## 2026-08-03 — OpenCode: one row per *project*, not per directory

Measuring cross-tool visibility from arbitrary folders (HANDOFF §2a) turned up
the fact the OpenCode write path was built on the wrong key: its picker filters
sessions by `project_id` — the `project` row whose `worktree` matches the launch
directory, or the catch-all `global` — and `session.directory` is only metadata.
agentbridge derived one id per (provider, source id) for the whole machine, so
the second directory's write hit `UNIQUE constraint failed: session.id` and was
swallowed into `report.errors`. The `$HOME` fan-out added in 0.3.x had therefore
never landed a row.

**Decision:** the unit of OpenCode materialization is the **project**, not the
directory. `derive_id` (and the message/part id namespace) hashes the project id
too; `write_sessions` resolves each requested directory to its project and
writes one row per distinct project — the minimum for visibility everywhere, and
the maximum before the same conversation is listed twice in one picker. Rows
under the pre-0.3.4 directory-independent id are reclaimed on write (they carry
the marker, so they are ours to replace).

Two consequences worth keeping in mind:

- Syncing `$HOME` covers **every** folder that is not a worktree of its own,
  because they all resolve to `global`. A git repo with its own project row is
  reached only by syncing that repo.
- Rows are not free the way Claude Code hardlinks are: each one duplicates every
  message and part row. Fanning out to all known projects is a real decision
  about database size (278 MB for 148 native sessions today), not a cheap win —
  see HANDOFF §6.1, still open.

---

## 2026-08-18 — Pull conflicts: ask the operator, native `dialoguer` prompt, no Node

Operator report: when a session is continued in more than one tool between
pulls (e.g. a turn added in Claude Code *and* a turn added in Codex before the
next `agentbridge pull`), write-back silently merged both into the overlay
with no way to say "keep only one." Two decisions:

**Prompt library: `dialoguer`, not `terminui`.** The operator's first pointer
was `github.com/ahmadawais/terminui` — checked (`gh repo view`) and it is a
TypeScript library. Pulling it in would mean shelling out to a Node runtime
for a single Select prompt, which directly contradicts the 2026-07-30 language
decision above (zero runtime dependency, true single binary). `dialoguer` is a
native Rust crate with the same `Select`/`Confirm` primitives and costs one
`[dependencies]` line. Confirmed with the operator before building (AskUserQuestion)
rather than assuming.

**Where the prompt lives: `agentbridge pull` only, not `sync`.** `sync` already
calls `pull_back` internally (to refresh materialized copies with the latest
write-back) and runs unattended from the shell hook and `auto watch` — making
it interactive would block every new terminal and the watch loop. The prompt
is scoped to the explicit, human-run `pull` command; `sync`'s internal pull and
`auto watch`'s pull keep the pre-existing `AutoMerge` behavior (merge every
tool's new work), with the conflict still surfaced in the report/log so the
operator knows to revisit it. Also confirmed via AskUserQuestion.

**Mechanism:** `sync::pull_back` groups new work by session id first; a session
with new work from exactly one tool is applied exactly as before (no prompt,
no behavior change — regression-tested explicitly). Two or more tools showing
up for the same session is a conflict, resolved through a `ConflictResolver`
trait so the merge/keep-only/skip logic in `sync.rs` has zero UI dependency —
`main.rs` supplies the real `dialoguer`-backed resolver, tests supply a
scripted one. `KeepOnly(tool)` is a permanent decision for that batch of turns
(the discarded tool's manifest record still advances, so the same turns are
never re-offered); `Skip` leaves the manifest untouched so the same conflict
returns on the next pull. Verified live end-to-end (`expect`-driven real TTY,
sandboxed `HOME`/`CLAUDE_CONFIG_DIR`/`CODEX_HOME`/`XDG_DATA_HOME`, real
`agentbridge` binary): arrow-key-selected "keep only claude-code" against real
appended turns in both a real Claude Code JSONL copy and a real Codex rollout
copy, confirmed the discarded turn never reached the overlay and the kept turn
propagated into a freshly re-synced Codex copy afterward.

---

## 2026-08-18 (later) — Conflict screen upgraded: `ratatui`, not `dialoguer`

The operator's follow-up: "no ui i asked you to use terminui and create an
interactive terminal gui" — the `dialoguer::Select` above works but is a
plain inline list, not the terminal GUI the operator wanted. `terminui`
itself was already rejected (TypeScript; would reintroduce a Node runtime).
**`ratatui`** is terminui's native-Rust equivalent — a double-buffered
full-screen terminal UI toolkit (`crossterm` for events/raw mode), the same
class of tool. Swapped `dialoguer` to `ratatui + crossterm` (same single
`[dependencies]` footprint, no runtime outside the binary).

**Decisions carried over unchanged:** TUI only ever constructed from
`agentbridge pull` behind the same `IsTerminal` gate; `sync`/`auto watch`
stay `AutoMerge`; `Skip` is the failure fallback (never `MergeAll`); TUI code
lives in the binary (`src/tui.rs`), the library keeps only the
`ConflictResolver` trait. One relaxation: the trait's conflict payload grew
from tool names to the actual new turns per tool (`ConflictItem`), so the
TUI can show each side's content in its own panel and the operator decides
with the real bytes in front of them.

Also fixed during this pass (found live, operator report): untitled sessions
synced into Codex showed a long mid-word-cut prompt fragment as their picker
name — the untitled fallback in `codex_write::ensure_thread_rows` now uses a
short, word-boundary-safe, ellipsized name instead of the long preview clip.

---

## 2026-08-18 (same pass, later) — Bare `agentbridge` = interactive dashboard

Operator ran `agentbridge` with no subcommand and asked (AskUserQuestion):
"what should happen" — the answer was an interactive terminal GUI as the
default entry point. Bare invocation was previously an error ("missing
subcommand"); it now opens a full-screen ratatui dashboard
(`src/dashboard.rs`) whenever stdin is a terminal, and falls back to the
static help exactly when a TUI cannot render (piped/cron stdin) — a TUI is
never entered unattended.

**Scope deliberately kept shallow:** view (sessions table), `s` sync, `p`
pull, `Tab` filter. No session-level actions (resume/inject) yet — those
need sub-pickers and are the next natural layer on top, but gated on the
operator asking for them. `p` in the dashboard is `AutoMerge`-semantics on
purpose: the dashboard is already a TUI, so `tui.rs`'s conflict screen
cannot open inside it; conflicts surface in the status line with a pointer
to a real `agentbridge pull`.

**Alternatives rejected:** making missing-subcommand an implicit
`ls`/`init` (no interactivity, hides the mapping), and wiring
`terminui`-style third-party panels (already settled: native ratatui).

---

## 2026-08-19 — Antigravity write connector, and four hidden read bugs

Operator asked to verify antigravity sessions really were synced, test
write-back, and make every session reachable in both directions. Verification
against the real store first showed the connector was reporting success while
delivering almost nothing: **12 of 24 readable sessions visible, 15 of 733
messages decoded**, and zero antigravity rows in `agentbridge status`. The
existing "real data" test passed throughout, because it only asserted the
message list was non-empty — one message satisfied it.

Four read bugs, each verified on the operator's own databases:

1. **One store scanned out of four.** `ANTIGRAVITY_HOME` was a single hardcoded
   `~/.gemini/antigravity-cli`. The sibling `antigravity-ide` store holds 12
   more conversations (1,798 steps, ids non-overlapping) in the *same* SQLite
   format. All homes are now scanned, deduped by id.
2. **Model responses were never decoded.** Only the *error* field
   (`payload.24.3.1`) was read, so every session loaded as a lone user message.
   Real model text is `payload.20.1` (step type 15). `.20.3` is private
   reasoning and is deliberately *not* surfaced — presenting it as the response
   would leak chain-of-thought into every brief.
3. **`preview` was read as the title.** The schema has a real `title` column;
   reading the preview instead makes a rename invisible, which silently breaks
   title write-back.
4. **Summary timestamps were all dropped.** agy writes
   `2026-07-29 08:54:35+00:00` — a space where RFC 3339 requires `T`, so
   `parse_from_rfc3339` rejected every value.

**Decision:** reverse the 2026-08-01 "read-only first" deferral and ship the
write connector (`src/antigravity_write.rs`). The two blockers named then are
gone: model-response text is mapped (bug 2), and exercising the real binary
turned out to be unnecessary — the store is plain SQLite, so a written
conversation can be verified by reading it back through our own connector plus
agy's own index, without a model call. The `.pb` bodies in the desktop/backup
stores are **encrypted** (measured entropy 8.000/8.000), not an unmapped
format; there is no key, so they are skipped silently rather than reported as
corrupt on every scan.

**What makes antigravity different from the other three writers:** visibility
requires *both* a conversation body and a `conversation_summaries` row, and the
body's step payloads are protobuf. This is the only place agentbridge authors
protobuf rather than JSON. The encoder writes exactly the five fields the
decoder reads, so the round trip is exact for everything agentbridge models,
and agy tolerates the absence of the rest. Guards mirror
`opencode_write`/`codex_write` exactly: backup-before-first-insert, marker
column (`agent_name`, verified unused by agy in 0 of 102 rows), refuse while
agy is running, `--dry-run`. Bodies are written to a temp file and renamed so a
crash cannot hand agy a half-built database.

**Merge-back is refused for antigravity natives, unlike Claude/Codex.** A real
agy body carries protobuf fields we do not decode (tool calls, reasoning,
`gen_metadata` blobs). Rewriting one with a minimal encoder would destroy
everything outside the fields we understand, so recovered turns stay in the
overlay. This is a stronger reason than OpenCode's exclusion and is enforced at
the call site *and* backstopped in `merge_back_native`.

**Two bugs found in existing code while wiring this up:**

- `main.rs` had a live `unreachable!()` in the `resume` write dispatch. Any
  target outside the three hardcoded arms panicked on a user's machine; it now
  returns a reported error.
- `codex_cli::config_home` cached `CODEX_HOME` in a `LazyLock`, so the value
  depended on whichever code path read it first in the process and a later
  change was ignored for the rest of the run. The sibling connectors already
  re-read their env var per call; this one now does too. Surfaced as a flaky
  `test_live_root_honors_config_dir_overrides` once new sandboxed tests changed
  test ordering — the existing suite hid it by accident of ordering, which is
  exactly the failure mode HANDOFF §5 warns about.

`Sandbox` now also sets `ANTIGRAVITY_HOME`. Without it a sandboxed test would
write conversations into the operator's real `~/.gemini` store — the same
isolation gap already documented for `CODEX_HOME`.

**Verified end-to-end on a copy of the real store** (all five env vars
redirected): sync wrote 26 conversations and took an automatic backup; `status`
showed matching counts and then `+1` drift after a step was appended; `pull`
recovered both the appended turn and a rename made in agy's index; a following
`sync` propagated both into the Claude Code copy; three further passes left the
count unchanged (no feedback loop); `unsync` restored exactly 12 bodies / 102
rows with all 12 original bodies byte-identical and recovered work preserved.
The real store was confirmed untouched throughout (0 marked rows, no backups).

---

## 2026-08-19 (same pass, later) — Cross-tool session labels

Operator: "I also want the date, exact date not the new sync date, alongside
session ids, so it will be agent name + session name + date and time + session
id to track the session across multiple agents." Then, on seeing the first
draft: "don't change the session name — it already has one. Some tools' sessions
might have a session name, so keep it as it was; only to no-names add names."

The problem is real: a session materialized into four tools shows up as four
picker rows with nothing tying them together, and each tool's date column
reflects when the *copy* was written, not when the conversation happened.

**Decision:** stamp a label into the one field every tool displays — the title
— built in `src/label.rs` and applied in `sync_into` right after
`fold_overlay`:

```
claude-code · My Important Session · 2026-08-19 10:00 · aaaaaaaa
provider    · name                 · started_at       · id[..8]
```

Four constraints, three of them safety:

1. **`started_at`, never `now`.** `pull_back` compares the title it wrote
   against the title it reads back, so a label containing sync time would
   report every session as renamed on every pull — the 705-false-rename
   regression, re-armed. Verified: three sync+pull cycles, zero renames.
2. **UTC.** Local time would make the label depend on the machine's timezone,
   so syncing from a laptop that changed zones would look like a mass rename.
3. **Idempotent.** `apply` strips any label already present before building a
   new one, so a label that leaks back into a session's title is rebuilt rather
   than nested. A rename made inside a tool arrives *as a labeled title*, and
   the new label is built around the user's new name, not around the old label.
4. **An existing name is kept verbatim** (the operator's correction). Only a
   name agentbridge *derives* for an unnamed session is clipped, and that
   clipping is deterministic and word-safe. Clipping a real name would both
   lose information and, since the written title is what `pull_back` compares
   against, read as a rename. The label's metadata fields are never truncated;
   an id or date cut short defeats the whole point.

**Why `provider` and `id` are the origin's, not the target's:** `sync_into`
re-homes `project_id` per target but deliberately leaves `provider`/`id` alone,
which is exactly what makes one session produce one identical label in all four
tools. Locked by a test asserting the label set for one session has size 1.

`parse` requires all four fields to be well formed — a known provider id, a
structurally valid stamp, an id of the right length — so a user's own title is
never mistaken for a label and mangled. Verified against titles that merely
contain the separator, an unknown provider, a malformed stamp, and a short id.

**Id validation had to accept more than hex.** Session ids are not always
UUIDs: Claude Code derives one from the filename stem, so a real id can be
`renamed-in-claude-code`, and even a UUID's first 8 characters can contain `-`.
The initial alphanumeric-only check rejected those labels, and `pull_back` then
saw agentbridge's own label as a foreign rename. Caught by an existing sync
test, now covered directly.

**Bug found while wiring this up (in the antigravity write path shipped
earlier the same day):** the antigravity branch always *appended* its manifest
rows instead of updating them, so every re-sync added another row per
conversation — 52 → 78 → 104 across three runs. `pull` then read one session as
several tools' worth of new work and reported a conflict against itself
("antigravity+antigravity+antigravity -> merged"). The file targets already
handled this in their `unchanged` branch; the antigravity branch now does the
same. Regression test asserts one manifest row per (session, dest) and a stable
count across re-syncs.

Verified on a copy of the real store: a named session kept "My Important
Session" exactly; unnamed agy conversations got word-safe derived names; every
label carried the session's real date (2026-08-18/19), never the sync date; the
same label appeared in both the agy index and the Claude Code copy; a rename
made inside agy was recovered bare (not labeled) into the overlay and
republished with the label rebuilt around it. Tests 128 → 143.

## 2026-10-02 — Live pass with real Claude Code and OpenCode: label names, and two OpenCode sync bugs

Run in a sandbox (`HOME`, `AGENTBRIDGE_DATA_DIR`, `CLAUDE_CONFIG_DIR`,
`CODEX_HOME`, `ANTIGRAVITY_HOME`, `XDG_DATA_HOME` all redirected) with the real
`claude` 2.1.287 and `opencode` 1.18.30 binaries. Codex is not installed on
this machine, so nothing here was checked against a real Codex.

**Label names.** Three things made names say nothing:

- OpenCode's own placeholder, `New session - <ISO time>`, was kept as if a
  person had chosen it: `opencode · New session - 2026-10-02T07:56:04.904Z ·
  2026-10-02 07:56 · ses_f046`. It now counts as no name. Only the exact shape
  matches (the rest must parse as RFC 3339).
- Derived names came from whatever user turn was first, including tool wrapper
  blocks (`<command-name>/resume</command-name>…`, `<environment_context>…`)
  and agentbridge's own `(agentbridge: continuing a previous conversation)`
  turn. The operator's real manifest had hundreds of each. The name now comes
  from the first thing a person wrote: leading blocks whose tag name contains
  `-` or `_` are dropped (ordinary `<div>` text is not), the placeholder turn
  is skipped, and quotes wrapping a whole prompt (`opencode run "…"`) go.
- The id field was the first 8 characters. OpenCode ids are `ses_` plus a
  time-ordered run, so every session made within a few minutes showed
  `ses_f045` or `ses_f046`. Ids starting `ses_` now give their last 8.
  Old labels still parse, so they are rebuilt, not nested.

The date stays UTC with no zone marker (a session started 13:40 local, +05:45,
reads `07:55`). That was a deliberate choice in the label decision above and
is left for the operator to revisit.

**Bug: OpenCode sessions stopped syncing after the first sync.** Every
OpenCode manifest row has the database as its `dest`, and loop prevention
skipped any source whose path is a known `dest` — so once one row was written,
every session OpenCode owns looked generated. A new OpenCode session never
reached Claude Code (0 copies, live). Loop prevention for OpenCode now goes by
row id: the manifest's `cache`, plus the marker in the row itself, so it also
holds when the manifest is gone.

**Bug: the OpenCode branch appended its manifest rows.** Same bug the
antigravity branch had. 22 → 26 → 30 → 38 rows live; one turn typed in
OpenCode was reported as 5 turns and `opencode+opencode+opencode+opencode+opencode
-> merged`. The branch now updates its row in place, and `read_manifest`
collapses repeats left by older builds (same session, same `dest`, same row id
for OpenCode), so the first `pull` after upgrading is already correct.

**Bug: `resume <id> opencode` with `XDG_DATA_HOME` set.** It built the path by
hand and dropped the `opencode/` folder, created an empty `opencode.db` and an
empty backup at the wrong path, then failed with `no such table: project`. It
now uses the reader's path and refuses to write when no database exists.

Verified after the fixes, same sandbox: a turn the real Claude Code appended
to a copy of an OpenCode session was pulled (3 turns) and republished; a turn
the real OpenCode appended to a copy of a Claude session was pulled once with
no conflict; a rename made with the real `claude -n` came back as
`opencode · Renamed in Claude · 2026-10-02 07:56 · 55eg5M31`; a second sync
changed nothing (24 rows, stable); `unsync` removed 24 entries and left the 2
native Claude files, the 9 native OpenCode rows and the overlay. Tests 147 → 161.

Not done: real OpenCode could not complete a model turn on this machine (it
throws inside its own `SystemPrompt.environment` before any model call), so
"continue the conversation in OpenCode with a real answer" is unverified; the
turns above are the user turns it wrote before failing.

## 2026-10-02 (later) — Four tools, real binaries: copies were being copied, and an original was overwritten

Second pass the same day, now with real Codex 0.160.0 (installed into a scratch
folder, model through OpenRouter) and real agy 1.1.27 beside Claude Code and
OpenCode.

**What the operator's real machine showed.** The shell hook runs `agentbridge
sync` in every new shell, and Codex and agy start login shells of their own.
The moment those two tools had stores, several syncs of the installed build ran
at once. Each read the manifest before the others wrote it, so each took the
others' copies for sessions. Read only inspection afterwards found:

- one Claude session listed in agy four times, twice as `codex-cli · …`;
- an agy session listed in Codex as `claude-code · What Does UTC Mean · …`;
- names `<environment_context>…`, dates `1970-01-01 00:00`, `0000-00-00 00:00`
  and `+58579-08-17 12:37`, and one label nested inside another;
- **a Claude session's own file replaced by a 13 line converted copy** titled
  `codex-cli · …`. A Codex copy keeps its origin's id, so writing that copy
  "into Claude Code" for the session's own folder lands on the original.

The 123k row manifest (19,297 of 19,299 "source" sessions are agentbridge's
own files) is the same thing accumulated over weeks.

**Decisions.**

- *A copy says it is a copy.* Loop prevention no longer rests on the manifest
  alone. A copy is one whose title is a label naming another origin (another
  tool, or the same tool under another id), or, for a Codex rollout, which has
  no title, one whose `session_meta` carries an `agentbridge` origin record.
  Real Codex 0.160 accepts the extra field: it resumed three such rollouts and
  answered from their history. Judged on the entry's own file, because a copy
  can share its origin's id.
- *One writer at a time.* `sync` and `pull` take `~/.agentbridge/sync.lock`;
  a second run stands down. A lock older than 30 minutes is taken over.
- *A tool's own file is never written over.* Checked at the write: a file
  already at the destination that is not in the manifest and is not a copy is
  left alone.
- *`CLAUDE_CONFIG_DIR` is the config folder; sessions are under `projects/`.*
  The reader walked the whole folder and listed `history.jsonl` and friends as
  sessions. Also no longer cached in a `LazyLock`.
- *A zero or absurd time is a missing time* in the label, never a date.
- *A title that is only the opening message is a preview, not a name* (agy's
  untitled conversations), so it is clipped like any derived name.
- *Bookkeeping and empty turns do not travel.* Real Codex writes
  `<environment_context>…` and `<skills_instructions>…` as turns when it
  resumes; pull counted them as things said.

**Verified with real binaries after the fixes** (sandboxed stores; the dev
build was not run against the real stores):

| Asked in | On a session started in | Answer |
| --- | --- | --- |
| Codex | Claude Code | `MARMALADE` |
| Codex | agy | `LYCHEE` |
| Codex | OpenCode | `PERSIMMON-88` |
| Claude Code | Codex | `KUMQUAT` |
| agy (real store, installed build's copy) | Claude Code | `MARMALADE` |

Each session carried one identical label in all four stores, for example
`claude-code · Do not use any tools. In one short sentence,… · 2026-10-02 08:39
· 6148e6d9`, and the date column each tool shows matched it. The question
asked in Codex and its answer were pulled once and appeared in the OpenCode and
agy copies; Claude's answer on the Codex session reached OpenCode and agy the
same way. A repeat sync changed nothing (22 rows). Tests 161 → 172.

**Still open.**

- Real OpenCode cannot complete a turn on this machine (it throws in its own
  prompt builder), so nothing was *asked in* OpenCode.
- After real Codex resumes a copy it adds a `threads` row of its own, titled
  with the first message, beside the labeled one. After real agy was started
  again, two copies in its index had blank titles. Neither tool's picker was
  driven by hand, so what a person sees there is unverified.
- The labeled `threads` row has a per folder id that is not the rollout's id;
  `codex exec resume <that id>` fails with `no rollout found`. Resuming by the
  rollout's id works.
- Subagent transcripts under a Claude project folder are still read as
  sessions.
- The real stores still hold what the installed build wrote. `unsync` with the
  fixed build, then `sync`, is the intended cleanup; not run.

## 2026-10-02 (evening) — The fixed build on the real stores, and the cleanup

Run on the operator's instruction: install, `unsync`, clean, `sync`.

- `unsync` removed 81,938 files and kept 3,476 whose inode no longer matched.
  87 sessions existed only as manifest copies; they were hardlinked aside
  first and put back afterwards.
- A new Terminal window fired the shell hook mid-way. Under the default Claude
  profile it began publishing about 19,000 leftover session ids into Codex and
  agy (500 files each in under a minute). That run was stopped and the hook
  removed with `auto uninstall`. It stays off until the operator decides how
  much of that backlog should be published.
- `~/.claude/projects` held 188,519 files of which 5,122 were originals.
  164,598 repeat copies, 517 marked Codex rollouts and 619 agy conversations
  with version 5 ids were moved to `~/.agentbridge/removed-2026-10-02/`
  (moved, not deleted). Every original stayed, and one copy stayed for each
  of the 18,799 sessions whose original is gone.

Two more fixes came out of it:

- **agy wipes what agentbridge writes into its index.** After agy restarted,
  108 of 109 rows had a blank title and no marker. Those copies are now
  recognized by their id: agentbridge names its agy conversations with a
  version 5 UUID, agy's own are version 4.
- **A fresh OpenCode database has no `global` project.** Every insert failed
  its foreign key. The row OpenCode itself writes (worktree `/`, sandboxes
  `[]`) is created when missing.

Result on the real stores, from `~/Developer/agentbridge` under the
`.claude-jyasa` profile: 283 copies written, a second run changed nothing,
and the real `opencode session list` shows the same labels agy and Codex
hold. Codex's index rows were refused because Codex was open; the rollout
files are in place. Tests 172 → 174.

## 2026-10-02 (night) — `test.py`: the live cross tool check, kept in the repo

The checks done by hand all day are now one script. `python3 test.py` starts
a session in each real tool with a code word, syncs, checks that every copy
carries one identical label and date, opens each session from the other tools
and asks for the code word, syncs again, and checks each question reached the
remaining tools. It makes real model calls, so it stays out of `cargo test`.

Its first run found one more bug: once agy has restarted, the next sync failed
on every agy conversation with `UNIQUE constraint failed`, because the old
index row was only replaced while it still carried the marker agy blanks. The
row is now replaced by id alone (the id is a version 5 UUID agy never makes).

Result with Claude Code 2.1.287, Codex 0.160.0 (logged in) and agy 1.1.27:
every access and write back check passed in a full run (9 pairs) and a quick
run, and a repeat sync changed nothing. OpenCode 1.18.30 still cannot answer
on this machine, so it was checked as a session origin only. Tests 174 → 175.

## 2026-10-02 (late) — The hook only works when something is new; partial unsync; OpenCode upgrade

**The hook no longer runs a full sync in every shell.** Measured under the
operator's default Claude profile: 23,780 sessions, 68,143 copies, over eight
minutes per new terminal. Their objection was the right one: a sync should
happen when a session is created, not whenever a terminal opens.

`sync --changed` is what the hook runs now. It takes one cheap look at every
store (the fingerprint `auto watch` already used) and stops if it matches the
last run. Otherwise it shares only sessions whose last event or file time is
at or after the previous run's start; the first run reaches back 7 days. State
lives in `~/.agentbridge/last-sync.json`. Same machine: 83 copies in 6 seconds
for the first run, then "Nothing new" in under a second.

SQLite's `-shm` file is left out of the stored fingerprint. It changes when a
database is only read, so agentbridge's own look at OpenCode made every run
see a change.

A full `agentbridge sync` is unchanged and still publishes everything.

**`unsync --project <dir>` and `--session <id>`.** Removes only those copies,
one at a time, and keeps every other manifest row. It waits behind a running
sync. `test.py` uses it to clean up after itself (`--keep` leaves things).
agy's removal helpers now also match by version 5 id, since agy blanks the
marker.

**OpenCode 1.18.30 could not answer; 1.18.34 can.** The crash was in that
build. With 1.18.34, OpenCode is checked both ways. One trap for anything that
launches it: `opencode run -s` answers but never exits when `PWD` does not
match the working folder, so `test.py` sets `PWD` for every tool it starts.

**Result.** `python3 test.py` across all four tools: 4 sessions created, the
same label and date in every tool, 11 of 12 cross tool questions answered from
history, 12 of 12 written back into the remaining tools, and a repeat sync
changed nothing. The one miss was Codex declining to repeat the word on a
session started in Claude Code. The question was reworded, a declined question
is now asked once more, and that pair passed on a rerun. Tests 175 → 181.

## 2026-10-05 — OpenCode copies must carry an OpenCode shaped id

Reported by the operator: continuing a synced session in OpenCode on a free
OpenCode Zen model failed with `Error from provider (Console): OpenCode's free
tier can only be used from within OpenCode`. A brand new OpenCode session on
the same model worked, and the same synced session worked on OpenRouter. The
earlier live checks had only asked OpenCode through OpenRouter, so this was
never exercised.

Cause, shown on a scratch copy of the real database: renaming the row from
agentbridge's `ses_ab` + 32 hex id to an id of OpenCode's own shape (`ses_`,
12 hex, 14 letters or digits) made the same session answer, with its messages
and parts untouched. OpenCode sends the session id with each request and the
free tier rejects one that is not shaped like its own.

Decision: `opencode_write::derive_id` now produces exactly that shape, still
deterministic per (origin tool, origin id, project). A row is agentbridge's by
the marker in its metadata, never by its id, so nothing else depended on the
old prefix. `migrate_ids` renames rows already written, with their messages
and parts, and the manifest follows; it runs at the start of every sync and
of `sync --changed`, and waits while OpenCode is open.

Also: the three `ensure_safe_to_write` guards are skipped in unit tests. They
look at the whole machine's process list, so six sync tests failed whenever
the operator had OpenCode open. Tests 181 → 183.

Not yet verified: the rename on the operator's real database, because
OpenCode was open. The id shape itself was verified against the real free
tier.

## 2026-10-05 (later) — agentbridge keeps no copy of a session

The operator found `~/.agentbridge` at 28 GB and asked why sessions were being
copied there at all. Measured: `cache/` held 280,683 files and 28.3 GB, of
which 11.3 GB was pointed at by nothing and most of the rest only by a holding
folder from the 2026-10-02 cleanup. About 2 GB was shared with copies that are
actually in a tool's store.

The cache was DESIGN.md's Rule 2: convert once into `~/.agentbridge/cache`,
then hardlink into the tool's store. While the link holds, the cache costs no
extra bytes. It stops holding as soon as a tool rewrites its file or a copy is
removed, and then the cache entry is a full stray copy that nothing cleans up.

Decision: there is no cache. A session is converted into a per run staging
folder, placed in the target tool's store, and the staging folder is removed
when the run ends. One converted file per session and tool still has to exist,
because a tool cannot read another tool's format, but it exists once, in that
tool's store. A copy that is already there is replaced only when the session's
content changed, and its manifest row takes the new file's inode so `unsync`
still recognizes it. Any sync deletes the old `cache/` folder.

On the operator's machine: `~/.agentbridge` went from 28 GB to 70 MB (manifest,
overlay, state), and free disk from 19 GB to 45 GB once the holding folder was
deleted on their say. Tests 183 → 184.

DESIGN.md §4 Rule 2 and Rule 3 describe the old scheme and are now out of date.

## 2026-10-05 (evening) — A Codex copy must carry the records Codex's screen replays

Reported by the operator: a synced session opened in Codex showed its id and
an empty conversation. Yet `codex exec resume` on the same copy answered three
questions correctly from the history.

Codex keeps two views in one rollout. `response_item` records are what the
model reads. `event_msg` records (`user_message`, `agent_message`) are what
the screen replays. agentbridge wrote every turn as a `response_item` and only
the first user turn as an `event_msg`. Asked through its app server
(`thread/read` with turns), real Codex 0.160.0 reported this session's copy,
935 messages long, as 1 turn with 1 item.

Decision: every turn that says something also gets its `event_msg`, written
just before the model's copy of the same turn. Tool calls, tool results and
empty texts get none, since they would show as blank lines. The reader already
counts only `response_item`s, so nothing is read back twice.

After the change the same app server call on the real store returned 35 turns,
35 user messages and 43 answers for this session, including a turn the
operator had typed in Codex, which had come back through write back.

`thread/read` over `codex app-server` is the check to use for "what does
Codex's screen show"; `codex exec resume` only proves what the model can read.

## 2026-10-05 (night) — The name Codex shows comes from Codex's own name list

The operator asked why one session read "Respond to greeting" in Codex and
`claude-code · pull the latest branch… · 2026-10-02 07:44 · a84732df`
everywhere else.

Codex keeps the name it shows in `~/.codex/session_index.jsonl`: one JSON line
per naming, the last line for an id being current. agentbridge had only ever
written `threads.title`. With no name of its own, the session was named by
Codex itself the first time something was typed in it.

Decision: agentbridge writes its label into that list for every copy it puts
in Codex, and writes it again whenever the current name is something else.
A name counts as a rename made in Codex, and is pulled to the other tools,
only when agentbridge's label was in the list before it. A name Codex invented
before any label existed is replaced, not spread. The write is an append to a
file Codex appends to as well, so it is not held back while Codex is open.

Verified on the real store: after one sync the real Codex app server
(`thread/read`) returned the label as this session's name, the same string
OpenCode and agy hold. Tests 184 → 187.

Not verified: whether Codex's interactive screen still invents a name when one
is already present. Its app server did not, in a control run with no name.

## 2026-10-30 — Sessions are read through an MCP server; continued work is written back to the origin

Spec: `docs/specs/0001-mcp-session-server/`. **Supersedes** the copy based
sync of 2026-07-30 onwards (`sync`, `pull`, `status`, `auto` stay one more
release with a deprecation note) and the rule "a tool's own session files are
never changed".

Decision: `agentbridge mcp` is an MCP server over stdio, written in house
(serde_json, no async runtime, no SDK). It offers two read only tools,
`list_sessions` and `read_session`, that read every tool's store live on every
call. `agentbridge mcp install` adds one entry per detected tool to that tool's
settings file, with format preserving editors (`jsonc-parser` CST for the JSON
style files, `toml_edit` for Codex), after migrating off copies (pull, remove
the hook, remove every copy). Write back adds a continuation's new turns to
the end of the session it read last, in the origin's own format.

The rule now reads: a tool's own session messages are never changed or
removed; agentbridge only adds write back turns at the end, records each one,
backs up first, and never writes while that tool is open.

Choices made while building, beyond the spec:
- `read_session` loads Claude Code and Codex sessions from the discovered
  entry's own file, not by id. A lookup by id walks the store and returns the
  first file with that id, which for a session `sync` had copied into other
  folders is often a copy; the spec's "path must match" check would then have
  failed on real sessions.
- The Claude Code and Codex readers now fill `tool_name`, `tool_input` and
  `tool_result` (one message per record still, so manifest counts do not
  move). Scans read the first prompt and the last event time from the tail.
- Manifest rows carry `kind`, `entry`, `created_file`, plus two flags the spec
  did not name: `created_parent` (install created `mcpServers`/`mcp`/
  `[mcp_servers]`) and `blank_before` (the file was empty). Both are needed for
  uninstall to leave each file byte identical.
- Write back recognises turns it wrote by recorded id and by a content
  fingerprint (text and tool fields, not time: OpenCode and Antigravity shift
  times to keep order). The lock is only taken when there is something to
  write, so a server start with nothing to do touches no file.
- Into OpenCode and Antigravity, tool calls are written as text turns, not in
  the tool's own tool shape, which agentbridge cannot validate offline.
- OpenCode ids for appended messages extend the session's current highest id
  (`<max>_ab<n><hash>`), so they sort after every existing message and before
  any id OpenCode makes later.

Not verified against the real tools (build plan steps 2, 5, 10, 12, 13, 16):
which settings file Antigravity reads; how Codex names an MCP call in its
rollout (detection matches any tool name containing `agentbridge` and ending
in `read_session`); that each tool opens an origin with appended turns
(Claude Code with the extra `agentbridge` field, Codex with both views, OpenCode
with the new ids, agy with appended steps). Antigravity continuations are not
detected yet: its reader does not decode tool calls (step 11).

Found by running against copies of the real stores and settings files
(2026-10-30), each fixed with a regression test:
- Old `sync` copies whose manifest rows were lost were listed as the user's
  own: Codex copies (recognised by the `-<8 hex>` folder tag in the file
  name) and OpenCode copies that OpenCode had retitled (recognised by the
  marker in the row's metadata). 16 of the 25 newest OpenCode sessions were
  copies.
- OpenCode tool output sat inside `tool_input`; it is now `tool_result`.
- A trailing comma and blank lines in `opencode.jsonc` did not survive
  install then uninstall. Install now records the exact text span it replaced
  and uninstall swaps it back, falling back to the structural edit only when
  the tool has rewritten the file since.
- A backup of a JSONL origin named `….jsonl` was listed as a second session
  by both readers (and would be by Codex and Claude Code). Session backups
  are now `<name>.jsonl.agentbridge-backup-<stamp>`.
- Codex's `threads` row is matched by thread id as well as path.

Checked live (2026-10-30, sandbox copies of the real stores, real tool
binaries):
- Claude Code (`claude -p`, Haiku): the AI found a Codex session from another
  folder with `list_sessions` and summed it up from `read_session` (AC-16).
  Resuming a Claude Code origin that had turns written back, it quoted a
  codeword that only the written turns held (AC-25).
- Antigravity (`agy -p --conversation`): quoted the codeword from turns
  written back into one of its conversations (AC-25). agy reads MCP servers
  from `~/.gemini/config/mcp_config.json` (named in its binary; a live run
  started agentbridge from it), so install now writes there (step 5). In print
  mode agy soft-denies MCP calls unless tools are approved.
- OpenCode (`opencode export`, `opencode run`): reads the written turns and
  sends the session to its model like an untouched one; the answer itself was
  not seen because the machine's OpenCode API key has expired.

Found by the live runs and fixed:
- Claude Code stops its MCP servers with SIGINT, then SIGTERM, then a kill,
  so the server never reached its end of input write back. Write back now
  runs in a helper process (`mcp writeback --after-server`, own process
  group) that writes once at start and again after the server is gone, which
  it learns from a pipe that closes however the server ends. The server
  itself writes nothing.
- OpenCode ids for appended messages grew longer with every turn; each now
  extends the session's original last id.
- The Antigravity reader now reads tool call steps, so a session continued in
  Antigravity is detected (step 11).

Real run on the operator's machine (2026-10-30, after `mcp install` there:
hook removed, 284 copies removed, three databases backed up first). One new
session per tool under `~/agentbridge-livetest/`, each holding a codeword:
- Claude Code (`claude -p`) found and read the Codex, OpenCode and agy
  sessions; Codex (`codex exec`) found and read the Claude Code, OpenCode and
  agy sessions.
- Write back on its own after each run: resuming the Codex origin, Codex
  listed `BIRCH-2, CLAUDE-ON-BIRCH`; resuming the agy origin, agy listed
  `DELTA-4, CLAUDE-ON-DELTA, CODEX-ON-DELTA`.
- Held back by the gates, as designed: the Claude Code origin (Claude Code was
  running) and the OpenCode origin (OpenCode was open).
- Not run: OpenCode as the continuing tool (its API key has expired, every
  model fails) and agy as the continuing tool (print mode denies MCP calls
  without a `permissions.allow` rule).

Found by the real run and fixed:
- Codex starts MCP servers with a trimmed environment, so
  `CLAUDE_CONFIG_DIR` never reached the server and every Claude Code session
  vanished from Codex. Install now writes the store variables set at install
  time (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `XDG_DATA_HOME`,
  `ANTIGRAVITY_HOME`, `AGENTBRIDGE_DATA_DIR`) into each entry (`env`, or
  `environment` for OpenCode).
- Codex 0.146 calls MCP tools from its `exec` code tool and logs them as
  `event_msg` `mcp_tool_call_end`. The reader now reads those, and names the
  `exec` call after the MCP tool it runs, so a Codex continuation is detected
  and the code tool's output (the whole origin) is never written back.
- The migration deleted copies from OpenCode's, Codex's and agy's databases
  without a backup (the old `unsync` path); it now backs each one up first.
- `codex exec` cancels MCP calls (`approval: never`); in a script pass
  `-c 'mcp_servers.agentbridge.default_tools_approval_mode="approve"'`.

Tests 188 → 237.

## 2026-12-21 — Every session in every tool's own list: pointers, not virtual files

**Choice:** `agentbridge link` adds one real, two turn session (a pointer) per
session to each other tool's store. It names the origin and tells the AI to
load it with `read_session`. Turns made in it are written back to the origin.

**Alternatives considered:** a FUSE folder serving each session live, linked
into Claude Code and Codex (`docs/specs/0002-live-session-views/fuse-design.md`);
an MCP only answer.

**Rationale:** Claude Code's picker skips symlinks (probe in `CONNECTORS.md`),
so views would need a mount over the user's own session folders. A tool's
picker reads its own disk and never calls MCP, so MCP alone cannot add to it.

**Cost accepted:** the old messages are not on screen when an entry is opened;
the AI loads them on the first message.

**Changed on the way:** a pointer's origin is always the session it stands for,
and what was typed before the `read_session` call counts as new work there. A
new pointer file may be created while its tool is open; everything else waits.
Pointer databases are backed up once a day, newest two kept (OpenCode's is
4 GB).

**Verified:** real Claude Code 2.1.353 (sandbox, fake API: listed, opened,
history loaded over MCP, turn written into the Codex origin 4 seconds later)
and real OpenCode 1.19.6 (listed, exported, removed).

**Live run on the real stores, same day** (one real session per tool in
`~/agentbridge-livetest`, `link --project`):
- Claude Code, Codex 0.114 and OpenCode each listed the others' sessions.
- Claude Code answered the codewords only Codex and OpenCode were told. An
  OpenCode fork of an entry did the same for Claude Code's.
- Turns were written back into the Codex and OpenCode originals.
- OpenCode's free models refuse an entry itself ("Free usage limit reached")
  while a session of its own, or a fork of the entry, works at the same moment.
  It looks like the gateway does not accept the id agentbridge gives a
  session. Open.
- Codex could not answer (inactive account). The Antigravity CLI is not logged
  in, so it made no session and its list was not tested.

Found by it and fixed:
- The Codex snap keeps its sessions in `~/snap/codex/current`; it was not seen.
- Codex 0.114 records `id`, not `session_id`; ids were cut out of the file name.
- The Codex index was always `~/.codex`, whatever `CODEX_HOME` said.
- Codex hid entries whose file name has the folder tag or whose first record
  names no `model_provider`. Entries now use Codex's own naming and Codex
  indexes them itself; agentbridge writes no row for them.

## 2026-12-30 — `link`: what a thorough test run found

Run: every test (252), the real data checks, a 32 step scenario run in a fake
`HOME` checked with the real OpenCode and Claude Code binaries, 2,000 sessions
for scale, and a rename on the real stores.

Fixed, each with a regression test:
- A Claude Code rename never reached the entries: the scan read the name from
  the head only. It now reads the tail, where Claude Code writes the current
  name on every resume.
- Entries in Claude Code never followed their session, since Claude Code is
  nearly always open. Its records now get ids derived from the session (the
  writer used random ones, against the project rule), so an untouched entry
  may be rewritten while it runs; one Claude Code only opened keeps the records
  it added, after the new two turns.
- `unlink` racing `link --watch`: the refresh put entries back. `unlink` now
  takes the run lock, and a refresh stops once links are off.
- `link` gave up when the MCP helper held the lock; it now waits.
- `unlink` of 4,000 entries took 80 s: one `pgrep` per entry. Now once per
  tool, and OpenCode rows go in one transaction: 1.6 s.

Measured at 2,000 sessions: first `link` 23 s, an unchanged repeat 0.7 s,
`list_sessions` 0.18 s (0.09 s before entries).

Not changed:
- An entry someone continued keeps its old name (it is never rewritten).
- Two ignored checks fail on this machine for reasons outside the code:
  `test_real_settings_files_round_trip_in_memory` expects no agentbridge entry
  in the real settings, and the OpenCode continuation check gets "Unexpected
  server error" from its default model.
