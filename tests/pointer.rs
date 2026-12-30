//! Pointers (spec 0002) in a fake `HOME`: a session made in one tool is in
//! every other tool's own list without its messages being copied, what is
//! added there reaches the original, and `unlink` takes the entries out.
//!
//! Every session here is synthetic, built in each tool's real on-disk shape.

#![cfg(unix)]

use agentbridge::pointer::{self, LinkReport};
use agentbridge::{connectors, mcp, writeback};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

static ENV: Mutex<()> = Mutex::new(());

const CLAUDE_ID: &str = "c1a0de00-0000-4000-8000-000000000001";
const SECRET: &str = "cached the cart in redis";

struct Fake {
    tmp: tempfile::TempDir,
    _guard: MutexGuard<'static, ()>,
}

fn line(v: Value) -> String {
    v.to_string() + "\n"
}

fn closed(_: &str) -> bool {
    false
}

impl Fake {
    /// All four tools present and empty, and one Claude Code session.
    fn new() -> Self {
        let guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let h = tmp.path();
        unsafe {
            std::env::set_var("HOME", h);
            std::env::set_var("AGENTBRIDGE_DATA_DIR", h.join(".agentbridge"));
            std::env::set_var("CLAUDE_CONFIG_DIR", h.join(".claude"));
            std::env::set_var("CODEX_HOME", h.join(".codex"));
            std::env::set_var("ANTIGRAVITY_HOME", h.join(".gemini/antigravity-cli"));
            std::env::set_var("XDG_DATA_HOME", h.join(".local/share"));
            std::env::set_var("XDG_CONFIG_HOME", h.join(".config"));
        }
        for d in ["work/web", ".claude/projects", ".codex/sessions", ".gemini/antigravity-cli/conversations", ".local/share/opencode"] {
            fs::create_dir_all(h.join(d)).unwrap();
        }
        let f = Fake { tmp, _guard: guard };
        Connection::open(f.oc_db())
            .unwrap()
            .execute_batch(
                "CREATE TABLE project (id TEXT PRIMARY KEY, worktree TEXT NOT NULL, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, sandboxes TEXT NOT NULL);
                 CREATE TABLE session (id TEXT PRIMARY KEY, project_id TEXT NOT NULL, parent_id TEXT, slug TEXT NOT NULL, directory TEXT NOT NULL, title TEXT NOT NULL, version TEXT NOT NULL,
                    time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, metadata TEXT, FOREIGN KEY (project_id) REFERENCES project(id) ON DELETE CASCADE);
                 CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT NOT NULL, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL,
                    FOREIGN KEY (session_id) REFERENCES session(id) ON DELETE CASCADE);
                 CREATE TABLE part (id TEXT PRIMARY KEY, message_id TEXT NOT NULL, session_id TEXT NOT NULL, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL,
                    FOREIGN KEY (message_id) REFERENCES message(id) ON DELETE CASCADE);
                 INSERT INTO project VALUES ('global','/',0,0,'[]');",
            )
            .unwrap();
        Connection::open(f.home().join(".codex/state_5.sqlite"))
            .unwrap()
            .execute_batch(
                "CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, source TEXT NOT NULL,
                 model_provider TEXT NOT NULL, cwd TEXT NOT NULL, title TEXT NOT NULL, sandbox_policy TEXT NOT NULL, approval_mode TEXT NOT NULL,
                 tokens_used INTEGER NOT NULL DEFAULT 0, has_user_event INTEGER NOT NULL DEFAULT 0, archived INTEGER NOT NULL DEFAULT 0, archived_at INTEGER, git_sha TEXT,
                 git_branch TEXT, git_origin_url TEXT, cli_version TEXT NOT NULL DEFAULT '', first_user_message TEXT NOT NULL DEFAULT '', agent_nickname TEXT, agent_role TEXT,
                 memory_mode TEXT NOT NULL DEFAULT 'enabled', model TEXT, reasoning_effort TEXT, agent_path TEXT, created_at_ms INTEGER, updated_at_ms INTEGER, thread_source TEXT,
                 preview TEXT NOT NULL DEFAULT '', recency_at INTEGER NOT NULL DEFAULT 0, recency_at_ms INTEGER NOT NULL DEFAULT 0, history_mode TEXT NOT NULL DEFAULT 'legacy',
                 name TEXT, is_pinned INTEGER NOT NULL DEFAULT 0)",
            )
            .unwrap();
        fs::create_dir_all(f.claude_path().parent().unwrap()).unwrap();
        fs::write(f.claude_path(), f.claude_turn(0, "user", "make checkout faster") + &f.claude_turn(1, "assistant", SECRET)).unwrap();
        // What `agentbridge link` switches on first.
        pointer::enable().unwrap();
        f
    }

    fn home(&self) -> &Path {
        self.tmp.path()
    }
    fn folder(&self) -> String {
        self.home().join("work/web").to_string_lossy().to_string()
    }
    fn oc_db(&self) -> PathBuf {
        self.home().join(".local/share/opencode/opencode.db")
    }
    fn claude_path(&self) -> PathBuf {
        self.home().join(".claude/projects/-work-web").join(format!("{CLAUDE_ID}.jsonl"))
    }
    fn claude_turn(&self, i: u32, kind: &str, text: &str) -> String {
        line(json!({"type": kind, "cwd": self.folder(), "sessionId": CLAUDE_ID, "uuid": format!("cc-{i}"),
            "parentUuid": if i == 0 { Value::Null } else { json!(format!("cc-{}", i - 1)) },
            "timestamp": format!("2026-10-01T09:00:0{i}.000Z"), "version": "2.1.300", "message": {"role": kind, "content": text}}))
    }
    fn link(&self) -> LinkReport {
        let r = pointer::refresh(&connectors::all(), None, false, &closed);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        r
    }
    fn write_back(&self) -> writeback::WritebackReport {
        let r = writeback::run(&connectors::all(), false, &closed);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        r
    }
    /// The entry standing for the Claude Code session in `tool`: (place, id).
    fn entry(&self, tool: &str) -> (PathBuf, String) {
        let r = pointer::rows().into_iter().find(|r| r.target_provider == tool && r.session_id == CLAUDE_ID).unwrap();
        (r.dest, r.cache.to_string_lossy().to_string())
    }
    /// Type `prompt` into the Codex entry; the AI loads the session, answers.
    fn continue_in_codex(&self, prompt: &str, answer: &str) {
        let r = |s: u32, payload: Value| line(json!({"timestamp": format!("2026-10-02T08:00:0{s}.000Z"), "type": "response_item", "payload": payload}));
        let say = |role: &str, t: &str| json!({"type":"message","role":role,"content":[{"type": if role == "user" { "input_text" } else { "output_text" },"text":t}]});
        let mut body = fs::read_to_string(self.entry("codex-cli").0).unwrap();
        body += &r(1, say("user", prompt));
        body += &r(2, json!({"type":"function_call","name":"mcp__agentbridge__read_session","arguments": json!({"id": CLAUDE_ID}).to_string(),"call_id":"r1"}));
        body += &r(3, json!({"type":"function_call_output","call_id":"r1","output":format!("the whole origin: {SECRET}")}));
        body += &r(4, say("assistant", answer));
        fs::write(self.entry("codex-cli").0, body).unwrap();
    }
    fn origin_texts(&self) -> Vec<String> {
        let args = json!({"id": CLAUDE_ID});
        let s = mcp::read_session(&connectors::all(), args.as_object().unwrap()).unwrap();
        s["messages"].as_array().unwrap().iter().map(|m| m["text"].as_str().unwrap_or("<tool>").to_string()).collect()
    }
    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(d: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for e in fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
                if e.is_dir() { walk(&e, out) } else { out.insert(e.clone(), fs::read(&e).unwrap()); }
            }
        }
        let mut out = BTreeMap::new();
        walk(self.home(), &mut out);
        out
    }
}

#[test]
fn a_session_is_listed_in_every_other_tool_without_its_messages() {
    let f = Fake::new();
    let before = f.files();
    let dry = pointer::refresh(&connectors::all(), None, true, &closed);
    assert_eq!(dry.created.values().sum::<usize>(), 3, "{dry:?}");
    assert_eq!(f.files(), before, "a dry run writes nothing");

    let origin = fs::read(f.claude_path()).unwrap();
    let r = f.link();
    assert_eq!(r.created.keys().collect::<Vec<_>>(), ["antigravity", "codex-cli", "opencode"]);
    assert_eq!(fs::read(f.claude_path()).unwrap(), origin, "the session itself is untouched");

    // Each tool's own list has it, under the label, in the same folder.
    let label = "claude-code · make checkout faster · 2026-10-01 09:00 · c1a0de00";
    let (title, dir): (String, String) = Connection::open(f.oc_db()).unwrap()
        .query_row("SELECT title, directory FROM session", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((title.as_str(), dir), (label, f.folder()));
    // Codex lists a file named and stamped like its own, and names it from
    // its name list (regression, live 0.114: a folder tag in the file name or
    // no provider in the first record hid it).
    let (file, id) = f.entry("codex-cli");
    assert!(file.to_string_lossy().ends_with(&format!("-{id}.jsonl")), "{}", file.display());
    let recs: Vec<Value> = fs::read_to_string(&file).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let meta = &recs[0]["payload"];
    assert_eq!((&meta["id"], &meta["cwd"], &meta["model_provider"], &meta["source"]), (&json!(id), &json!(f.folder()), &json!("openai"), &json!("cli")));
    assert!(recs[1]["payload"]["message"].as_str().unwrap().starts_with("make checkout faster (Claude Code session)"));
    assert!(fs::read_to_string(f.home().join(".codex/session_index.jsonl")).unwrap().contains(label));
    let (title, uris): (String, String) = Connection::open(f.home().join(".gemini/antigravity-cli/conversation_summaries.db")).unwrap()
        .query_row("SELECT title, workspace_uris FROM conversation_summaries", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(title, label);
    assert!(uris.contains(&f.folder()));

    // No answer from the session is anywhere but in the session.
    for (path, bytes) in f.files() {
        if path != f.claude_path() {
            assert!(!String::from_utf8_lossy(&bytes).contains(SECRET), "copied into {}", path.display());
        }
    }
    // The AI's own list still shows one session, not four.
    let listed = mcp::list_sessions(&connectors::all(), json!({}).as_object().unwrap(), Path::new("/")).unwrap();
    assert_eq!(listed["total"], 1, "{listed}");

    // Again: nothing to do, nothing written.
    let settled = f.files();
    assert!(!f.link().changed());
    assert_eq!(f.files(), settled);
}

#[test]
fn a_session_from_each_tool_reaches_claude_code() {
    let f = Fake::new();
    let id = "019fc209-0000-7000-8000-000000000002";
    let path = f.home().join(format!(".codex/sessions/2026/10/02/rollout-2026-10-02T08-00-00-{id}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, line(json!({"timestamp":"2026-10-02T08:00:00.000Z","type":"session_meta","payload":{"id":id,"session_id":id,"timestamp":"2026-10-02T08:00:00.000Z","cwd":f.folder(),"source":"cli"}}))
        + &line(json!({"timestamp":"2026-10-02T08:00:01.000Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"fix the login page"}]}}))
        + &line(json!({"timestamp":"2026-10-02T08:00:01.000Z","type":"event_msg","payload":{"type":"user_message","message":"fix the login page"}}))).unwrap();
    f.link();
    let row = pointer::rows().into_iter().find(|r| r.target_provider == "claude-code").unwrap();
    assert_eq!(row.session_id, id);
    let recs: Vec<Value> = fs::read_to_string(&row.dest).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(recs[0]["customTitle"], "codex-cli · fix the login page · 2026-10-02 08:00 · 019fc209");
    assert_eq!(recs.iter().filter(|r| r["type"] == "user" || r["type"] == "assistant").count(), 2);
    assert!(recs.iter().any(|r| r["cwd"] == f.folder()));
}

#[test]
fn work_done_in_an_entry_reaches_the_session_once_and_is_never_overwritten() {
    let f = Fake::new();
    f.link();
    f.continue_in_codex("continue", "added three tests");
    let entry = fs::read(f.entry("codex-cli").0).unwrap();

    f.write_back();
    let want = ["make checkout faster", SECRET, "continued in Codex on 2026-10-02", "continue", "added three tests"];
    // What was typed before the AI loaded the session is there too; the
    // loading itself is not.
    assert_eq!(f.origin_texts(), want);
    f.write_back();
    assert_eq!(f.origin_texts(), want, "written once");

    // The session is newer now: the untouched entries follow, this one stays.
    let r = f.link();
    assert_eq!(r.continued, 1);
    assert_eq!(fs::read(f.entry("codex-cli").0).unwrap(), entry);
    assert_eq!(r.updated.keys().collect::<Vec<_>>(), ["antigravity", "opencode"]);

    // The same word typed again is a new turn, not a repeat.
    f.continue_in_codex("continue", "and the changelog");
    f.write_back();
    assert_eq!(f.origin_texts()[5..], ["continued in Codex on 2026-10-02", "continue", "and the changelog"]);
}

#[test]
fn an_open_tool_gets_new_files_but_its_database_waits() {
    let f = Fake::new();
    let db = fs::read(f.oc_db()).unwrap();
    let r = pointer::refresh(&connectors::all(), None, false, &|_: &str| true);
    assert_eq!(r.created.keys().collect::<Vec<_>>(), ["codex-cli"]);
    assert_eq!(r.waiting.keys().collect::<Vec<_>>(), ["antigravity", "opencode"]);
    assert_eq!(fs::read(f.oc_db()).unwrap(), db);
    f.link();
    assert_eq!(pointer::rows().len(), 3);
}

#[test]
fn an_entry_goes_when_its_session_is_deleted() {
    let f = Fake::new();
    f.link();
    let codex = f.entry("codex-cli").0;
    fs::remove_file(f.claude_path()).unwrap();
    let r = f.link();
    assert_eq!(r.removed.values().sum::<usize>(), 3, "{r:?}");
    assert!(!codex.exists());
    assert!(pointer::rows().is_empty());
}

#[test]
fn unlink_removes_every_entry_and_keeps_the_work() {
    let f = Fake::new();
    f.link();
    f.continue_in_codex("add tests", "added three tests");

    // Not in the session yet: that entry stays.
    let r = pointer::unlink(false, &closed);
    assert_eq!((r.removed.len(), r.kept.len()), (2, 1), "{r:?}");
    assert!(!pointer::enabled());
    assert!(f.entry("codex-cli").0.exists());

    f.write_back();
    let codex = f.entry("codex-cli").0;
    // `unsync` removes the entry, and must not take its turns back out.
    let r = agentbridge::sync::unsync_with(false, &closed);
    assert_eq!((r.pointers_removed, r.pointers_kept.len()), (1, 0));
    assert!(!codex.exists());
    assert_eq!(f.origin_texts()[3..], ["add tests", "added three tests"]);
    let rows: i64 = Connection::open(f.oc_db()).unwrap().query_row("SELECT (SELECT COUNT(*) FROM session) + (SELECT COUNT(*) FROM message) + (SELECT COUNT(*) FROM part)", [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 0, "nothing is left in OpenCode");
}

#[test]
fn entries_survive_the_removal_of_old_copies() {
    let f = Fake::new();
    agentbridge::sync::sync_into(&connectors::all(), Path::new(&f.folder()), false);
    f.link();
    let entries = pointer::rows().len();
    assert_eq!(entries, 3);
    agentbridge::sync::unsync_sessions(false);
    let titles: i64 = Connection::open(f.oc_db()).unwrap().query_row("SELECT COUNT(*) FROM session", [], |r| r.get(0)).unwrap();
    assert_eq!(titles, 1, "the entry is still in OpenCode, the copies are not");
    assert!(f.entry("codex-cli").0.exists() && f.entry("antigravity").0.exists());
}

#[test]
fn a_database_is_backed_up_once_a_day() {
    let f = Fake::new();
    f.link();
    fs::write(f.claude_path(), fs::read_to_string(f.claude_path()).unwrap() + &f.claude_turn(2, "user", "ship it")).unwrap();
    assert!(f.link().updated.contains_key("opencode"));
    let backups = f.files().keys().filter(|p| p.starts_with(f.oc_db().parent().unwrap()) && p.to_string_lossy().contains("link-backup")).count();
    assert_eq!(backups, 1);
}

#[test]
fn only_one_folder_is_linked_when_asked() {
    let f = Fake::new();
    let all = connectors::all();
    assert!(!pointer::refresh(&all, Some(f.home()), false, &closed).changed());
    assert!(pointer::refresh(&all, Some(Path::new(&f.folder())), false, &closed).changed());
}

/// Regression (live, Codex snap 0.114): the snap keeps everything in its own
/// folder, so its sessions were never found; and entries were indexed in
/// `~/.codex` even with `CODEX_HOME` set.
#[test]
fn codex_installed_as_a_snap_is_found() {
    let f = Fake::new();
    let snap = f.home().join("snap/codex/current");
    fs::create_dir_all(snap.parent().unwrap()).unwrap();
    fs::rename(f.home().join(".codex"), &snap).unwrap();
    unsafe { std::env::remove_var("CODEX_HOME") };
    f.link();
    assert!(f.entry("codex-cli").0.starts_with(snap.join("sessions")));
    // The row Codex makes for the entry goes with it, from the snap's index.
    let count = || Connection::open(snap.join("state_5.sqlite")).unwrap().query_row("SELECT COUNT(*) FROM threads", [], |r| r.get::<_, i64>(0)).unwrap();
    let (file, id) = f.entry("codex-cli");
    Connection::open(snap.join("state_5.sqlite")).unwrap().execute("INSERT INTO threads (id, rollout_path, created_at, updated_at, source, model_provider, cwd, title, sandbox_policy, approval_mode) VALUES (?1, ?2, 0, 0, 'cli', 'openai', '/', 't', '', '')", [&id, &file.to_string_lossy().to_string()]).unwrap();
    assert_eq!(count(), 1);
    pointer::unlink(false, &closed);
    assert_eq!(count(), 0);
}

/// Regression (live, Codex 0.114): its first record has `id` and no
/// `session_id`, and the id read from the file name was cut out of the time.
#[test]
fn an_older_codex_session_keeps_its_real_id() {
    let f = Fake::new();
    let id = "01a297de-9c99-72c2-b051-830070cdc528";
    let dir = f.home().join(".codex/sessions/2026/12/21");
    fs::create_dir_all(&dir).unwrap();
    for (name, payload) in [("14-56-18", json!({"id": id, "cwd": f.folder(), "source": "cli"})), ("15-56-18", json!({"cwd": f.folder(), "source": "cli"}))] {
        fs::write(dir.join(format!("rollout-2026-12-21T{name}-{id}.jsonl")), line(json!({"timestamp":"2026-12-21T09:11:18.000Z","type":"session_meta","payload":payload}))).unwrap();
    }
    let index = agentbridge::index::discover(&connectors::all());
    let ids: Vec<&str> = index.entries.iter().filter(|e| e.provider == "codex-cli").map(|e| e.id.as_str()).collect();
    assert_eq!(ids, [id, id]);
}

/// Regression (live): Claude Code is open nearly all the time, and its entries
/// never followed their session (renamed, newer, deleted) while it was.
#[test]
fn claude_code_entries_follow_their_session_while_it_is_open() {
    let f = Fake::new();
    let id = "019fc209-0000-7000-8000-000000000002";
    let path = f.home().join(format!(".codex/sessions/2026/10/02/rollout-2026-10-02T08-00-00-{id}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let meta = |extra: &str| line(json!({"timestamp":"2026-10-02T08:00:00.000Z","type":"session_meta","payload":{"id":id,"cwd":f.folder(),"source":"cli"}}))
        + &line(json!({"timestamp":"2026-10-02T08:00:01.000Z","type":"event_msg","payload":{"type":"user_message","message":"fix the login page"}}))
        + extra;
    fs::write(&path, meta("")).unwrap();
    f.link();
    let entry = || pointer::rows().into_iter().find(|r| r.target_provider == "claude-code").map(|r| r.dest);
    let first = fs::read_to_string(entry().unwrap()).unwrap();
    let claude_open = |t: &str| t == "claude-code";

    // Newer activity: rewritten in place, with the same record ids.
    fs::write(&path, meta(&line(json!({"timestamp":"2026-10-05T08:00:00.000Z","type":"event_msg","payload":{"type":"agent_message","message":"done"}})))).unwrap();
    let r = pointer::refresh(&connectors::all(), None, false, &claude_open);
    assert_eq!(r.updated.get("claude-code"), Some(&1), "{r:?}");
    let ids = |t: &str| t.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()?.get("uuid").cloned()).collect::<Vec<_>>();
    let second = fs::read_to_string(entry().unwrap()).unwrap();
    assert_ne!(first, second);
    assert_eq!(ids(&first), ids(&second));

    // Opened but not typed in: Claude Code's own records stay, after ours,
    // and its old name record goes (regression, scenario run with the real
    // Claude Code: such an entry never followed its session again).
    let opened = second.clone() + &line(json!({"type":"custom-title","customTitle":"old name"})) + &line(json!({"type":"mode","mode":"normal","parentUuid":"x"}));
    fs::write(entry().unwrap(), &opened).unwrap();
    fs::write(&path, meta(&line(json!({"timestamp":"2026-10-05T09:00:00.000Z","type":"event_msg","payload":{"type":"agent_message","message":"again"}})))).unwrap();
    let r = pointer::refresh(&connectors::all(), None, false, &claude_open);
    assert_eq!(r.updated.get("claude-code"), Some(&1), "{r:?}");
    let third = fs::read_to_string(entry().unwrap()).unwrap();
    assert!(third.ends_with(&line(json!({"type":"mode","mode":"normal","parentUuid":"x"}))), "{third}");
    assert!(!third.contains("old name"));
    let second = third;

    // One someone typed in waits for Claude Code to close.
    fs::write(entry().unwrap(), second.clone() + &line(json!({"type":"user","message":{"role":"user","content":"hi"}}))).unwrap();
    fs::write(&path, meta(&line(json!({"timestamp":"2026-10-06T08:00:00.000Z","type":"event_msg","payload":{"type":"agent_message","message":"more"}})))).unwrap();
    assert_eq!(pointer::refresh(&connectors::all(), None, false, &claude_open).continued, 1);

    // An untouched one goes with its session, open or not.
    let untouched = f.home().join(".codex/sessions/2026/10/03");
    fs::create_dir_all(&untouched).unwrap();
    let other = "019fc209-0000-7000-8000-000000000003";
    let other_path = untouched.join(format!("rollout-2026-10-03T08-00-00-{other}.jsonl"));
    fs::write(&other_path, line(json!({"timestamp":"2026-10-03T08:00:00.000Z","type":"session_meta","payload":{"id":other,"cwd":f.folder(),"source":"cli"}}))
        + &line(json!({"timestamp":"2026-10-03T08:00:01.000Z","type":"event_msg","payload":{"type":"user_message","message":"second"}}))).unwrap();
    f.link();
    let dest = pointer::rows().into_iter().find(|r| r.session_id == other && r.target_provider == "claude-code").unwrap().dest;
    fs::remove_file(&other_path).unwrap();
    pointer::refresh(&connectors::all(), None, false, &claude_open);
    assert!(!dest.exists());
}

/// Regression (scenario run): `unlink` ran while `link --watch` was refreshing,
/// and the refresh put the entries back.
#[test]
fn a_refresh_after_unlink_adds_nothing() {
    let f = Fake::new();
    pointer::enable().unwrap();
    f.link();
    pointer::unlink(false, &closed);
    let r = pointer::refresh(&connectors::all(), None, false, &closed);
    assert!(!r.changed() && pointer::rows().is_empty(), "{r:?}");
    // `link --project` is a one off and works without the switch.
    assert!(pointer::refresh(&connectors::all(), Some(Path::new(&f.folder())), false, &closed).changed());
}

/// Regression (scale run): every entry asked whether its tool was open, and
/// each answer runs `pgrep`; `unlink` of 4,000 entries took a minute.
#[test]
fn whether_a_tool_is_open_is_asked_once_per_tool() {
    let f = Fake::new();
    f.link();
    let asked = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = asked.clone();
    let counting = move |_: &str| {
        seen.set(seen.get() + 1);
        false
    };
    fs::remove_file(f.claude_path()).unwrap();
    pointer::refresh(&connectors::all(), None, false, &counting);
    assert!(asked.get() <= 4 + 3, "{} checks", asked.get());
    f.link();
    asked.set(0);
    pointer::unlink(false, &counting);
    assert!(asked.get() <= 3, "{} checks", asked.get());
}
