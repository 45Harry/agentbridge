# CONNECTORS.md

Per-provider on-disk formats, as reverse-engineered by direct inspection. These
formats are undocumented by the vendors and **will drift** — every section
below carries a "last verified" line; treat anything older than a few months
as suspect and re-verify before relying on it.

This file also tracks empirical cross-tool interoperability testing (§5),
since that directly informs the scope of M4/M5.

---

## 1. Claude Code

**Last verified:** against `2.1.220 (Claude Code)`, on 2026-07-30, macOS.

- **Storage root:** `~/.claude/projects/` (override: `CLAUDE_CONFIG_DIR`, unverified — inferred from spec, not yet tested).
- **Layout:** one directory per project, named by encoding the absolute cwd
  (non-alphanumerics → `-`), e.g. `/Users/harry/Documents` →
  `-Users-harry-Documents`. Inside: one `<session-uuid>.jsonl` file per
  session.
- **Confirmed lossy encoding:** `/Users/harry/Documents` and a hypothetical
  `/Users/harry-Documents` would encode identically — confirms the spec's hard
  constraint that the project path must be read from *inside* the record
  (a `cwd` field on transcript entries), never reconstructed from the
  directory name.
- **Session ID format:** standard UUID v4-shaped string, used directly as the
  filename stem.
- **Resume:** `claude --resume <uuid>` (or `-r`), `--continue`/`-c` for most
  recent in cwd. `--resume` **validates the ID against its own local index
  before doing anything else** — fed it real session IDs belonging to Codex
  and OpenCode and got an immediate, clean rejection in both cases:
  `No conversation found with session ID: <id>` (non-UUID-shaped foreign IDs
  get a slightly different pre-check error, see §5).
- **`--fork-session`, `--session-id <uuid>`** exist alongside resume — worth
  revisiting for M5's copy-based shim (target session may need a fresh ID to
  avoid colliding with the original).

### Live view probe (spec 0002, AC-0), 2026-12-21

**Against:** the real `2.1.353 (Claude Code)` on Linux, with a fake `HOME`, a
sandboxed `CLAUDE_CONFIG_DIR`, synthetic sessions, and a fake API on localhost.
**Result: symlinked views fail the gate, because the picker does not list them.**

- **Listing: symlinks are skipped.** `claude --resume` listed an ordinary file
  and none of the symlinks beside it, neither into a FUSE mount nor to an
  ordinary file. It made no call to the mount. A symlinked project folder was
  not listed under "all projects" either.
- **Listing: FUSE itself is fine.** With the mount placed directly on the
  project folder, so views are regular files, every view was listed. The picker
  read the first 64 KB, and the last 64 KB of a larger file.
- **Opening works, even through a symlink.** `claude --resume <id>` showed the
  whole history, and a 600 turn view reached the model complete.
- **Writing is append only.** Every write (40 checked with a true size) used `O_APPEND`,
  landed exactly at the end and ended in a newline. `/rename` appends too. No
  truncate, rename or unlink. It does set the mtime, so `setattr` without a size
  must succeed.
- **The size must be true.** With size 0 the picker shows "0 bytes", and on
  continue Claude Code appended every origin turn again as `api-request-blob`
  records (1.5 MB for a 1.5 MB view), which is a copy. The kernel also sends
  `O_APPEND` writes with offset 0, so an "offset equals the end" check would
  refuse them all.
- **Tails hold more than turns:** `attachment`, `api-request-blob`,
  `cost-state` and other records; about 140 KB for one short `-p` turn.
- **Mount down:** links dangle, the tool's own sessions still list, and resuming
  a view by id says `No conversation found with session ID`.
- A session last continued with `claude -p` (`entrypoint: sdk-cli`) is not
  listed, whether or not it is a view.

Not tested: Codex, and passing a user's own sessions through a mount.

## 2. Codex CLI

**Last verified:** against `codex-cli 0.146.0`, on 2026-07-30, macOS.

- **Storage root:** `~/.codex/` (override: `CODEX_HOME`, unverified — inferred
  from spec).
- **Layout:** date-partitioned: `~/.codex/sessions/YYYY/MM/DD/rollout-<ISO
  timestamp with `:`→`-`>-<uuid>.jsonl`, e.g.
  `sessions/2026/07/29/rollout-2026-07-29T15-04-08-019fad2b-ae9f-7350-b403-176a6ac0f1af.jsonl`.
  Filename embeds both a start timestamp and a UUID — cheap metadata (M1's
  `RawSession`) can be derived from the filename alone without opening the
  file, an optimization worth taking in the connector.
- Other files of note in `~/.codex/`: `history.jsonl` (separate from
  per-session rollouts — appears to be a flat cross-session command/prompt
  log, not yet characterized), `logs_2.sqlite` (14MB+, purpose unconfirmed),
  `goals_1.sqlite`, `auth.json`, `config.toml`. Needs a follow-up pass before
  M1 parses anything beyond the `sessions/` rollouts.
- **Resume, two paths:**
  - `codex resume [SESSION_ID] [PROMPT]` — interactive TUI. In a non-TTY
    environment this refuses immediately with `Error: stdin is not a
    terminal`, *before* any ID validation is observable — could not determine
    validation order for the TUI path.
  - `codex exec resume [SESSION_ID] [PROMPT]` — the headless/scriptable path.
    **Does not appear to validate the session ID up front.** Given a
    deliberately-invalid all-zero UUID with no prompt, it proceeded straight
    to `Reading prompt from stdin... No prompt provided via stdin.` rather
    than rejecting the ID. Whether an invalid ID is caught later (once a real
    prompt is supplied and the session is actually loaded) is **untested** —
    testing further requires sending a real prompt, which risks a live model
    call; deferred until M1 needs the answer, and then only test against a
    local/oss provider (`--oss`/`--local-provider`) to avoid API cost.
- `--all` on `resume`/`exec resume` disables cwd filtering — Codex already
  supports the cross-directory resume Claude Code lacks (per spec §1.3).

### Codex 0.114 as a snap (live, 2026-12-21)

- `CODEX_HOME` is the snap's revision folder; `~/snap/codex/current` points to it.
- The first record has `id`, no `session_id`; `threads` has no `thread_source`
  or `preview` column.
- The picker finds a new rollout by itself and adds its `threads` row, but only
  when the name ends in the uuid. It shows only sessions whose
  `model_provider` is the one in use.

### ⛔ The rollout files are NOT the index (discovered 2026-07-31)

**Codex lists sessions from a SQLite index, not by scanning `sessions/`.**
This invalidates the assumption the whole file-copy approach rested on for
Codex, and it was only caught by the operator actually opening `/resume`.

- Index: `~/.codex/state_5.sqlite`, table **`threads`** (sqlx-migrated;
  siblings `logs_2.sqlite`, `memories_1.sqlite`, `goals_1.sqlite`).
- Columns of note: `id`, **`rollout_path`** (pointer to the `.jsonl`), `cwd`,
  `title`, `first_user_message`, `preview`, `created_at_ms`, `updated_at_ms`,
  `recency_at_ms`, `archived`, `is_pinned`, `git_branch`, `cli_version`.
- Measured on a real machine after syncing: `threads` held **11** rows — the
  operator's genuine sessions — while `~/.codex/sessions/` held **175**
  `.jsonl` files. `/resume` listed exactly one session for that cwd.

So writing a well-formed rollout into `sessions/` makes the session
*resumable by id* (`codex resume <id>` and `codex delete <id>` both resolve
it — verified) but **invisible in the picker**, because nothing inserted a
`threads` row.

To make a session appear in Codex's list, agentbridge must additionally
`INSERT` into `threads` with `rollout_path` pointing at the generated file —
i.e. Codex needs the same treatment as OpenCode (write into a live database,
with backup / marker / not-running guard), not a plain file drop.

**Open question before implementing:** whether Codex rebuilds or prunes
`threads` from disk at startup (there is a `backfill_state` table, which
hints at exactly that). If it backfills, a simpler and safer route may be to
let Codex discover the rollouts itself rather than inserting rows.

**Answered and implemented (2026-08-01):** backfill is a **one-time
migration**. On the operator's machine `backfill_state` holds exactly
`(id=1, status='complete', null, …)` dated to the first run; it never re-scans
`~/.codex/sessions/` — rollouts dropped in after that day stay invisible even
after restarts, and the backfill indexed nothing in the first place (0 rows
created from the files already present). There is no discovery route: the
`threads` row that *does* exist for a synced rollout was created by Codex
itself the one time that session was actually opened.

**Picker visibility is directory-scoped, and it is the *file* that scopes it —
verified again in codex 0.146 source** (`codex-rs/tui/src/resume_picker.rs`,
`codex-rs/thread-store/src/local/list_threads.rs`, `codex-rs/rollout/src/recorder.rs`):
the resume picker loads its initial page with `PageLoadMode::StoreDefault`
(`use_state_db_only = false`), so the app-server's `LocalThreadStore` lists
**rollout files from `~/.codex/sessions/`** — each candidate must carry a
`session_meta` whose `cwd` matches the launch directory (exact match after
normalization, `paths_match_after_normalization`) and whose `source` is in
`INTERACTIVE_SESSION_SOURCES` (`cli`, `vscode`, `atlas`, `chatgpt` — an `exec`
rollout is indexed but never listed), and the head scan (`HEAD_RECORD_LIMIT =
10`) must find a preview (`event_msg` of type `user_message`). The `threads`
table is a *side effect*: filesystem hits are read-repaired into it, and it is
only authoritative for the `StateDbOnly` (archive) paths. `tui.resume_cwd =
"session"` only changes the working directory a resumed session runs in — it
does *not* affect the list; `resume_show_all` is an internal flag (not a
CLI/config option); the picker's `Filter: [Cwd] All` toggle does show
everything but is **not persisted**.

The writer shipped in `src/codex_write.rs` therefore materializes **one
rollout file per directory** (`convert_multi`, defaulting to the sync project
and `$HOME`; filenames carry a per-directory tag `rollout-<ts>-<id>-<tag>`)
with that directory in `session_meta.cwd` and a preview `event_msg` after the
leading `session_meta`, and keeps one `threads` row per `(rollout, directory)`
(`session_uuid_for_dir`). A session the tool already lists natively in a
directory gets no variant there (checked via the index's `source` field — a
`codex exec` session stays invisible natively and still gets one). Same gates
as OpenCode: database backed up before the first write of a run, every
inserted row tagged `thread_source = 'agentbridge'` (real rows use `'user'`,
verified), writes refused while Codex is running, `unsync` removes only
tagged rows. Rows for directories no longer in the set are deleted on
re-sync; a genuine Codex row is never duplicated in its own directory (and
never modified through the upsert — the update branch is marker-scoped).
Column values mirror a real row captured from Codex 0.146.0 (see §7-style
capture above; `sandbox_policy` is regenerated for each `cwd`). Verified
against the real binary: after `sync`, `codex delete <id> --force` on an
inserted row returns `Deleted session` — the picker index resolves it — and
the next `sync` restores the row after a delete. Sessions remain visible in
any other directory via the picker's `All` filter.

## 3. OpenCode

**Last verified:** against `1.17.15`, on 2026-07-30, macOS.

- **Storage root:** `~/.local/share/opencode/` (data) and `~/.config/opencode/`
  (config) — XDG-style split, unlike the other three which keep everything
  under one dir.
- **Format: SQLite**, not JSONL — `opencode.db` (278MB observed on a real
  machine after months of use; WAL mode, `opencode.db-wal`/`-shm` present).
  This is the one provider where the connector reads a real relational schema
  instead of parsing a transcript format by hand.
- **Relevant tables** (from `.tables`, read-only immutable connection):
  `session`, `project`, `project_directory`, `message`, `part`, `todo`,
  `permission`, `account`, `workspace`, `event`, `session_message`,
  `session_input`, `session_share`, `session_context_epoch`, plus a
  `__drizzle_migrations` table confirming the app uses the Drizzle ORM's own
  forward-migration system — useful reference point for our own migration
  approach (`DECISIONS.md`).
- **`session` schema** (columns of note): `id` (text PK, format `ses_<...>` —
  **not a UUID**, opaque alphanumeric), `project_id` (FK → `project`),
  `parent_id` (session forking/threading — maps to our `Session`/`Fact`
  parent-link concept), `directory` (**plain absolute path, stored verbatim,
  not encoded** — e.g. `/Users/harry/Documents/bankNotes-OCR` — no lossy
  encoding problem here, unlike Claude Code), `title`, `time_created`/
  `time_updated`/`time_compacting`/`time_archived` (epoch millis — confirms
  spec's "true in-file/in-db event time, not mtime" ordering rule maps
  directly to `time_updated`), `agent`, `model`, `cost`, `tokens_input`/
  `tokens_output`/`tokens_reasoning`/`tokens_cache_read`/`tokens_cache_write`
  (a full token/cost breakdown available for free — richer than what Claude
  Code or Codex expose in-band).
- **Resume:** `opencode run --session <id> "<prompt>"` (also
  `-s`/`--session`/`--continue` flags documented on the base command).
  **Validates immediately** — fed it real Claude Code and Codex session IDs,
  got a clean `Error: Session not found` both times, no side effects.
- `opencode session list` / `opencode session delete <id>` exist as first-class
  subcommands — no need to hit the SQLite file directly for the connector's
  `scan()`, though `load()` may still want direct DB access for full
  `message`/`part` bodies if the CLI's own output is lossy.

## 4. Antigravity CLI (`agy`)

**Last verified:** against `agy 1.1.8`, on 2026-07-30, macOS. **Storage
confirmed on macOS 2026-08-19 — see §7 for the full on-disk format, the four
separate stores, and the read+write connectors built from it.**

- `agy` is a separate Go binary (`~/.local/bin/agy`, ships its own bubbletea
  TUI) from the Antigravity IDE app (`~/.antigravity`,
  `~/Library/Application Support/Antigravity` — a full VS Code–style Electron
  app with its own `workspaceStorage`/`state.vscdb` layout).
  **Resolved 2026-08-19:** they do *not* share one store, but they use the
  same on-disk format in sibling directories — `~/.gemini/antigravity-cli/`
  and `~/.gemini/antigravity-ide/`, with identical `steps` schemas and
  non-overlapping conversation ids. Both are scanned (§7.1). The IDE's
  `workspaceStorage` is **not** where conversations live.
- Flag surface is nearly a 1:1 match with Claude Code's:
  `--dangerously-skip-permissions`, `--effort <low|medium|high>`,
  `--mode <accept-edits|plan>`, `--output-format <text|json|stream-json>`,
  `-p/--print`, `-c/--continue`. Strongly suggests both are built on a common
  underlying agent-CLI framework/SDK, not independent implementations —
  worth keeping in mind if a shared parser can cover both, though the actual
  transcript format is still unverified for `agy`.
- Binary strings reference `antigravity.google/docs/cli/reference`, an
  internal `agentapi` CLI, and conversation-migration keys
  (`no_conversations_to_migrate`, `persist_destination_project`,
  `root_assigned_to_standalone`) — implies standalone CLI conversations can
  be adopted into an IDE-tracked project, which is a different mental model
  than the other three providers' flat local session stores. **Resolved
  2026-08-19:** the on-disk format is fully mapped (§7); no further research
  spike is needed. `project_id` is `default-cli-project` for headless runs and
  `outside-of-project` for conversations with no workspace.
- **Resume flag:** `--conversation <id>` (this is what `resume_cmd` emits —
  *not* `--resume`, which the other three tools use). Observed behavior, not
  yet fully characterized:
  - No prompt supplied → does not appear to validate the ID before attempting
    to open its interactive TUI (failed only on `bubbletea: could not open
    TTY` in this headless environment, regardless of whether the ID was a
    deliberately-invalid all-zero UUID).
  - Prompt supplied (`-p "hi"`) with the same invalid ID → **hung for the
    entire 8s test timeout and had to be force-killed**, rather than failing
    fast the way Claude Code and OpenCode do. No corresponding log activity
    was found afterward in the Antigravity app's log directory, so it likely
    did not complete a real model call, but this was **not** confirmed with
    certainty. **Do not probe `agy --conversation` with real prompt content
    during connector development without a local/offline model configured
    (if one exists) — treat it as potentially cost-incurring until proven
    otherwise.**

## 5. Cross-tool resume interoperability (tested 2026-07-30)

> **2026-08-01 amendment — superseded by delivery.** The conclusion below —
> "none of the tools can resume a session started by a different tool" — was
> true for *unconverted* foreign IDs, and it is exactly what agentbridge now
> fixes: `resume` converts a session into the target's real on-disk schema
> (threading `sessionId`/`payload.session_id` through every record per §6),
> so a materialized session *is* native by the time the target looks it up.
> Verified live in both directions (Claude Code ↔ Codex CLI) and against
> OpenCode's real database. Read §6's original finding for the schema
> facts; ignore its "non-functional" verdict, which predates the rewritten
> writers.

Direct question: can tool B resume a session created by tool A? Tested with
real session IDs pulled from each provider's own storage on one machine with
all four installed.

| Feed → into ↓ | Claude Code | Codex CLI | OpenCode |
| --- | --- | --- | --- |
| **Claude Code's real ID** | (self) | not tested (Codex resume needs TTY / risk-gated) | `Error: Session not found` — clean, immediate |
| **Codex's real ID** | `No conversation found with session ID: ...` — clean, immediate | (self) | `Error: Session not found` — clean, immediate |
| **OpenCode's real ID** (`ses_...`, non-UUID) | `Error: --resume requires a valid session ID or session title ... is not a UUID and does not match any session title.` — clean, immediate, different message because the format itself is rejected pre-lookup | not tested | (self) |

**Conclusion: none of the four tools can resume a session started by a
different tool.** This is structural, not a missing feature — each tool's
resume is a lookup into its own local storage with its own ID format/schema
(see §1–4); there is no shared namespace to look something up in. Claude Code
and OpenCode both fail this cleanly and immediately with no side effects.
Codex's headless `exec resume` and `agy`'s `--conversation` do not visibly
validate the ID up front, which is a liveness/safety concern for M2/M5
(probing them with a foreign ID is not provably side-effect-free) but does not
change the structural conclusion.

This confirms the project's premise (`SPEC.md` §1.3, §6 M4/M5): cross-tool
continuity has to go through a distilled brief (M4), not literal session
hand-off. M5's cross-directory *resume shim* stays scoped to Claude Code
resuming its own sessions across directories — never to resuming a foreign
tool's session.

## 6. `agentbridge resume` file-copy conversion — retested and does NOT work (2026-07-31)

> **2026-08-01 amendment — superseded.** The writers were rewritten against
> the real schemas recorded below (`sessionId` threaded through every Claude
> record, `payload.session_id` + `session_meta` for Codex) and the real
> binaries then accepted the output: cross-tool resume is verified working
> and is the product's core loop (see §5's amendment). The schema facts in
> this section remain the authoritative on-disk contract for the writers —
> keep the regression tests pinned to them. Codex list-picker visibility is
> the one true remnant of this section's problem space (see §2).

Commit `cb75d98` (pulled from a different machine/session) added `src/convert.rs`
and wired `agentbridge resume <id> <target-provider>` to convert a session and
**write it directly into the target tool's own storage directory**
(`~/.claude/projects/...`, `~/.codex/sessions/...`), on the theory that the
target tool's native resume would then pick it up. That commit's `HANDOFF.md`
claimed this was "Verified working" with a transcript showing successful
`claude --resume`/`codex resume` output.

**Retested end-to-end on this machine against real binaries and it fails in
both directions**, cleanly reproducing the same rejection as a deliberately
invalid UUID:

- **Codex → Claude Code**: converted a real 16-line Codex session
  (`019efcc7-...`) into `~/.claude/projects/-Users-harry/019efcc7-....jsonl`.
  File landed in the correct directory with the correct filename. `claude
  --resume 019efcc7-...` still returned `No conversation found with session
  ID: ...` — identical to the error for an all-zero fake UUID tested
  immediately before it.
- **Claude Code → Codex CLI**: converted a real Claude Code session
  (`7a65dbea-...`) into `~/.codex/sessions/2026/07/31/rollout-...jsonl`.
  `codex delete 7a65dbea-... --force` (chosen because, unlike `resume`, it
  validates a session ID against Codex's index without any model call)
  returned `Error: failed to delete session` — identical to the error for an
  all-zero fake UUID tested immediately before it.

**Root cause**: correct file path + correct filename is not sufficient;
each tool's resume path validates the *internal record schema*, and the
converter's output doesn't match either tool's real schema:

- Real Claude Code records are shaped like
  `{"type":"mode","mode":"normal","sessionId":"<uuid>"}` /
  `{"type":"permission-mode",...,"sessionId":"<uuid>"}` as the leading
  records, with every subsequent record also carrying `sessionId`. The
  converter emits an invented `{"type":"conversation_start","uuid":...}`
  shape with no `sessionId` field anywhere.
- Real Codex CLI records lead with
  `{"type":"session_meta","payload":{"session_id":"<uuid>","cwd":...,...}}`.
  The converter emits a flat `{"id":...,"type":"conversation","cwd":...}`
  shape with no `payload` wrapper and no `session_meta` record.

Both connectors' own *readers* (`claude_code.rs`, `codex_cli.rs`) already
know the real schema — they parse it correctly for `ls`/`index`. The bug is
isolated to `convert.rs`'s *writers*, which were never checked against the
real format, only against each other (the existing tests in `convert.rs`
assert structural properties of the converter's own invented format, so they
pass regardless of whether real Claude Code/Codex would accept the output).

Test files were deleted after the check — both `~/.claude/projects/` and
`~/.codex/sessions/` are back to their pre-test state.

**Implication**: the file-copy approach is fixable in principle (mirror the
exact real schema, including `sessionId`/`payload.session_id` threaded
through every record, not just the first), but as shipped in `cb75d98` it did
not work, and the previous "Verified working" claim in `HANDOFF.md` was not
accurate. Until the writer is rewritten against the real schema and retested
against real binaries, treat `agentbridge resume` as **non-functional** —
`--dry-run` still gives useful information (source/target/message count) but
the real write should not be relied on. This does not change the project's
core conclusion in §5: native cross-tool resume doesn't exist, and even a
correctly-implemented copy-shim is inherently fragile (must track two
undocumented, drifting vendor formats exactly). It strengthens the case for
prioritizing M4 (distilled brief injection, format-agnostic) over polishing
the M5 copy-shim.

## 7. Antigravity session store (`agy`) — read **and** write

**Last verified:** against the operator's real databases on 2026-08-19, macOS
(24 readable conversations, 733 messages). Read connector in
`src/connectors/antigravity.rs`; write connector in
`src/antigravity_write.rs`. Reads open `SQLITE_OPEN_READ_ONLY` so a live
Antigravity process is never blocked.

### 7.1 There are four stores, not one

Antigravity ships several surfaces and each keeps its own store under
`~/.gemini/`. All are scanned; `ANTIGRAVITY_HOME` overrides the write target.

| Home | Bodies (real machine) | Format | Summaries index | Readable |
| --- | --- | --- | --- | --- |
| `antigravity-cli/` | 12 `.db` | SQLite | yes (102 rows) | **yes** |
| `antigravity-ide/` | 12 `.db` + 103 `.pb` | SQLite / encrypted | **no** | **the `.db` only** |
| `antigravity/` | 101 `.pb` | encrypted | no | no |
| `antigravity-backup/` | 100 `.pb` | encrypted | no | no |

- **Regression this fixed:** the connector hardcoded `antigravity-cli` only, so
  12 of 24 readable sessions (and all 1,798 IDE steps) were invisible. Ids do
  not overlap between homes; the scan dedupes by id, first home wins.
- **`.pb` bodies are encrypted, not protobuf.** Measured byte entropy is
  8.000/8.000 and the leading bytes are not a valid wire type. No key is
  available, so they are skipped **silently** — reporting them as corrupt would
  produce 200+ errors on every scan. (The earlier note claiming "wire type 7"
  understated this: it is encryption, not an unknown field.)
- The `.db` files in every home share one schema, so a single decoder serves
  all of them.

### 7.2 Body schema (`conversations/<uuid>.db`)

`trajectory_meta`, `steps`, `gen_metadata`, `executor_metadata`,
`parent_references`, `trajectory_metadata_blob` (single `main` row, protobuf),
`battle_mode_infos`.

`steps` rows ordered by `idx`; `status` 3 = DONE. Step-type vocabulary observed
across CLI and IDE stores (IDE histogram: 15→609, 21→258, 90→303, 14→83):

| Type | Meaning | Text location |
| --- | --- | --- |
| 14 | user input | `payload.19.2` (fallback `.19.3`) |
| 15 | **model turn — the common case** | `payload.20.1` |
| 17 | model turn that failed | `payload.24.3.1` |
| 23 | model summary | `payload.30.4` |
| 5, 7, 8, 9, 21, 90, 98, 99, 101, 132, 138 | context, tool calls, telemetry | none (skipped) |

- **Regression this fixed:** only `payload.24.3.1` (the *error* field) was
  decoded, so every session loaded as a single user message with the model's
  answer discarded. The old note said successful model text was "not yet
  mapped" — it is `payload.20.1`, confirmed on all 12 CLI conversations.
- `payload.20.3` is the model's **private reasoning** and `.20.8` repeats
  `.20.1`. Only `.20.1` is surfaced: presenting `.20.3` as the response would
  leak chain-of-thought into every brief and diff.

### 7.3 Metadata, and where the project comes from

`conversation_summaries.db` columns: `conversation_id`, `title`, `preview`,
`step_count`, `last_modified_time`, `workspace_uris`, `status`, `source`,
`project_id`, `agent_name`, `parent_conversation_id`, `nesting_depth`,
`battle_id`, `winning_conversation_id`, `not_fully_idle`, `killed`,
`last_user_input_time`, `last_user_input_step_index`, `app_data_dir`.

- **`title` beats `preview`.** The connector read `preview` (the opening words
  of the first message). `title` is the user's explicit rename — reading
  `preview` made a rename invisible, which silently breaks title write-back.
  On the real store 0 of 102 rows have a `title`, so `preview` remains the
  fallback.
- **Timestamps are not RFC 3339.** The real format is
  `2026-07-29 08:54:35.312249+00:00` — a space where RFC 3339 wants `T`, which
  `parse_from_rfc3339` rejects outright, dropping every summary timestamp.
  Both spellings are now accepted.
- **The index is optional.** Only `antigravity-cli` has one, and 11 of its 12
  bodies have **no row** in it. The per-conversation
  `trajectory_metadata_blob` is therefore the primary metadata source:

  | Path | Contents |
  | --- | --- |
  | `.1.1` / `.1.2` | workspace URI (`file:///...`) → the project path |
  | `.1.3.2` | git remote |
  | `.1.4` | git branch |
  | `.2.1` / `.2.2` | created seconds + nanos |
  | `.18` | project id (`default-cli-project` for headless runs) |

  This is what makes IDE sessions usable: 12 of 12 carry a workspace URI here.
  The 11 CLI conversations with no workspace are genuinely headless
  (`default-cli-project`), so `(unknown)` is the correct answer for them.

### 7.4 Write connector

agentbridge is the only writer here that must **author** protobuf rather than
JSON. A conversation is visible in agy's picker only when **both** a body and a
summaries row exist — unlike Claude Code (file alone) or OpenCode (row alone).

- **Encoder** (`antigravity_write::encode_step`) writes exactly the fields the
  decoder reads: `.1` step type, `.4` status, `.5.1` created, `.19.2` user
  text, `.20.1`/`.20.8` model text. Round-tripping is exact for those fields;
  agy tolerates the absence of the rest.
- **Id derivation:** UUID v5 of
  `agentbridge:antigravity:<provider>:<id>:<project>`. A bare UUID is required
  (it is both the summaries primary key and the body filename), so unlike
  OpenCode's `ses_ab…` there is no prefix. Keyed per project because agy's
  picker scopes by workspace — one conversation per project is the minimum for
  visibility and the maximum before the picker lists it twice.
- **Marker column:** `agent_name = "agentbridge"`. Verified unused by agy
  (0 of 102 rows), so `unsync` can target exactly agentbridge's rows. Removal
  deletes the body **and** its index row — an orphaned body would still be
  found by a filesystem scan.
- **Gates** (identical to `codex_write`/`opencode_write`): back up
  `conversation_summaries.db` before the first inserting write of a run;
  refuse while `agy`/`antigravity`/`Antigravity` is running; `--dry-run`
  renders without executing. Bodies are written to a temp file and renamed, so
  a crash cannot leave agy a half-built database to open.
- **Untitled sessions** get a word-safe derived title capped at 60 chars,
  matching `codex_write`'s cap. `RowWritten::title` reports what was *actually*
  persisted; recording `session.title` instead would make every untitled
  session look renamed on the next pull — the 705-false-rename regression.
- **Merge-back is deliberately refused for antigravity natives.** A real agy
  body carries protobuf fields agentbridge does not decode (tool calls,
  reasoning, `gen_metadata` blobs); rewriting one with the minimal encoder
  would destroy everything outside the handful of fields we understand.
  Recovered turns stay in the overlay instead.

### 7.5 End-to-end verification (2026-08-19, copy of the real store)

Run against an isolated copy (`HOME`, `ANTIGRAVITY_HOME`,
`AGENTBRIDGE_DATA_DIR`, `CLAUDE_CONFIG_DIR`, `CODEX_HOME` all redirected):

1. `sync` wrote 26 conversations (12 → 38 bodies), took an automatic backup,
   and left all 102 of agy's own rows intact.
2. `status` reported AGY rows with matching counts; appending a step showed
   `+1` drift.
3. `pull` recovered both the appended turn and a rename made in agy's index.
4. `sync` propagated both to the Claude Code copy.
5. Three further `sync` passes left the count at 26 — no feedback loop.
6. `unsync` returned the store to exactly 12 bodies / 102 rows; all 12 original
   bodies byte-identical (`cmp`), recovered work preserved in the overlay.

## 8. What a scan reads for the MCP server (spec 0001, 2026-10-30)

`list_sessions` searches each session's first prompt and sorts by its last
event, so `scan()` now reads a little more than the first record. All of it
is still read only and cheap; a body is never read in full during a scan.

| Tool | `first_prompt` source | `last_event_at` source |
|---|---|---|
| Claude Code | First `user` record that is not `isMeta` and whose text is not bookkeeping (`label::prompt_preview`), reading up to 50 records past `cwd` | Last `timestamp` in the file's final 64 KB (`connectors::tail_records`) |
| Codex | First `event_msg` with `payload.type = "user_message"` (the screen's view), up to 50 records past `session_meta`. The model's view (`response_item` role `user`) is skipped: it also holds the injected `# AGENTS.md instructions` text, which carries no tag that marks it as bookkeeping | Last `timestamp` in the final 64 KB |
| OpenCode | One query per session: the first 5 `text` parts of `user` messages, ordered by `message.time_created`; the first that is not bookkeeping | `session.time_updated` (unchanged) |
| Antigravity | The first step of type 14 (user turn) among the first 20, text from `payload.19.2` | Last step's time (unchanged) |

The preview is cut to 300 Unicode characters. Every read only SQLite open in
`src/connectors/` goes through `connectors::open_read_only`, which waits up to
2 seconds (`busy_timeout`) for a tool that is writing.

Tool calls, now filled by `load()` (one message per record, so counts are
unchanged):

- **Claude Code**: an `assistant` record's first `tool_use` block gives
  `tool_name` (`name`) and `tool_input` (`input`). A `user` record holding a
  `tool_result` block and no text becomes `Role::Tool`, with `tool_result`
  from the block's `content` and `tool_name` looked up by `tool_use_id`.
- **Codex**: `response_item` of type `function_call` or `custom_tool_call`
  gives `tool_name` (`name`) and `tool_input` (`arguments` parsed from its JSON
  string, else `input` as text). `function_call_output` and
  `custom_tool_call_output` become `Role::Tool` with `tool_result` from
  `output` and `tool_name` looked up by `call_id`.
- **OpenCode**: a `tool` part keeps call and result together; `tool_input`
  is `state.input`, `tool_result` is `state.output` (or `state.error`).
- **Antigravity** (agy 1.2.17, read off a real conversation 2026-10-30): a
  tool call is a step (type 132) whose `.5.4` holds the call id (`.5.4.1`),
  the tool name (`.5.4.2`) and the arguments as a JSON string (`.5.4.3`). An
  MCP call is `call_mcp_tool` with `{"ServerName","ToolName","Arguments"}`,
  read as `mcp__<server>__<tool>` with `Arguments` as the input. Only finished
  steps (status 3) are read, so a call print mode denied (status 7) is not.
  The output is not decoded yet.

Not yet checked against a live tool: how an MCP call to agentbridge itself is
named in each transcript (build plan step 12).

## 9. MCP settings and write back formats (spec 0001, 2026-10-30)

**How an MCP call to agentbridge appears in a transcript (build plan step
12).** Claude Code (checked live 2026-10-30): `mcp__agentbridge__read_session`,
arguments as the `tool_use` block's `input`, the result as a `tool_result`
block whose `content` is the JSON text. Antigravity (checked live): a step
of type 132 with `call_mcp_tool`, see §8. OpenCode keeps a tool
call and its result in one part: `{"type":"tool","tool":"agentbridge_read_session",
"state":{"input":{...},"output":...}}` (expected; not yet seen live). Codex: no
rollout on this machine holds an MCP call, so the name is not confirmed; the
detector matches any tool name containing `agentbridge` and ending in
`read_session`. Record the real names here after the live check.

**Settings files `mcp install` edits.**

| Tool | File | Entry |
|---|---|---|
| Claude Code | `$CLAUDE_CONFIG_DIR/.claude.json`, else `~/.claude.json` | `mcpServers.agentbridge = {"type":"stdio","command":"<abs>","args":["mcp"]}` |
| Codex | `$CODEX_HOME/config.toml`, else `~/.codex/config.toml` | `[mcp_servers.agentbridge]` `command`, `args = ["mcp"]` |
| OpenCode | `$XDG_CONFIG_HOME/opencode/opencode.jsonc`, else `opencode.json` there | `mcp.agentbridge = {"type":"local","command":["<abs>","mcp"],"enabled":true}` |
| Antigravity | `~/.gemini/config/mcp_config.json` (verified: agy 1.2.17 names this path, and a live run started the server from it; the IDE's `~/.gemini/antigravity/mcp_config.json` is a symlink to it) | `mcpServers.agentbridge = {"command":"<abs>","args":["mcp"]}` |

**Write back, per origin tool.** Every appended turn opens with a note turn
("continued in <tool> on <date>") and carries agentbridge's marker.

- **Claude Code**: whole records appended to the session file (a newline added
  first if the last line had none). `uuid` is a v5 id, `parentUuid` chains onto
  the file's last record, `sessionId`, `cwd`, `version`, `gitBranch` and the
  model are taken from the file's tail. Extra field
  `"agentbridge": {"writeback_of": "<tool>:<id>", "id": "<uuid>"}`.
- **Codex**: `response_item` records, plus `event_msg` `user_message` /
  `agent_message` for each turn that says something (both views), each with the
  same `agentbridge` field. Then `threads.updated_at` (and `updated_at_ms`) for
  that `rollout_path` is moved forward in `$CODEX_HOME/state_5.sqlite`.
- **OpenCode**: one `message` and one `text` `part` per turn. Message ids
  extend the session's highest id (`<max>_ab<nnnn><8 hex>`); the marker sits
  in the message `data`. Tool calls are written as text. `session.time_updated`
  moves forward.
- **Antigravity**: steps appended to the conversation body (`idx` = max + 1),
  type 14 for user turns and 15 otherwise, encoded by
  `antigravity_write::encode_step`. Tool calls as text.

`unsync` removes the records whose marker id, or the rows whose id, a
`writeback` manifest row lists, and takes back the newline it added when
nothing else follows it.
