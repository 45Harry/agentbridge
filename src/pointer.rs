//! Pointers (spec 0002): every session shows up in every other tool's own
//! session list, without a copy of it.
//!
//! A pointer is a real, tiny session in the other tool's store: two turns
//! that name the origin and tell the AI to load it with agentbridge's
//! `read_session` before it answers. It holds no message of the origin.
//! Turns made in a pointer belong to the origin and `writeback` adds them
//! there.
//!
//! The rules:
//! - a pointer someone continued is never rewritten, and is only removed once
//!   its turns are in the origin;
//! - ids are UUID v5 of (origin tool, origin id, target tool), so a repeat
//!   run lands on the same entry;
//! - a new pointer *file* (Claude Code, Codex) may appear while that tool is
//!   open, since nothing of the tool's changes. Changing one that exists, and
//!   anything inside a tool's database, waits until the tool is closed;
//! - every pointer has a `pointer` manifest row.

use crate::connector::Registry;
use crate::convert::{ClaudeCodeConverter, CodexCliConverter, SessionConverter};
use crate::index::{discover, IndexEntry};
use crate::mcp::CopyFilter;
use crate::mcp_install::{display_name, OpenCheck};
use crate::model::{Message, Role, Session, TokenTotals};
use crate::sync::{LinkRecord, KIND_POINTER};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Fixed namespace for pointer ids. Never changes.
const NAMESPACE: uuid::Uuid = uuid::uuid!("5b0c9e14-2f7a-5d36-8c1b-94e6a07d3f52");

/// How many turns agentbridge writes into a pointer.
const OWN_TURNS: u64 = 2;

/// Rows between manifest writes, so a crash loses track of few pointers.
const SAVE_EVERY: usize = 50;

/// What a `pointer` row records, kept in its `entry`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Pointer {
    pub origin_source_path: PathBuf,
    pub title: String,
    pub active_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Fingerprints of the two turns agentbridge wrote.
    pub keys: Vec<String>,
    /// File based tools: the file's length as written. Another length means
    /// the tool added something.
    pub bytes: Option<u64>,
}

pub fn rows() -> Vec<LinkRecord> {
    crate::sync::read_manifest_kind(KIND_POINTER)
}

pub fn pointer_of(r: &LinkRecord) -> Pointer {
    r.entry.clone().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

fn is_file_tool(tool: &str) -> bool {
    matches!(tool, "claude-code" | "codex-cli")
}

// ---------------------------------------------------------------------------
// On or off

fn flag_path() -> PathBuf {
    crate::sync::data_dir().join("links-on")
}

/// `agentbridge link` was run and not undone: the MCP helper keeps the
/// pointers current.
pub fn enabled() -> bool {
    flag_path().exists()
}

pub fn enable() -> std::io::Result<()> {
    fs::create_dir_all(crate::sync::data_dir())?;
    fs::write(flag_path(), "")
}

pub fn disable() {
    let _ = fs::remove_file(flag_path());
}

// ---------------------------------------------------------------------------
// Building one

fn pointer_id(origin: &IndexEntry, target: &str) -> String {
    uuid::Uuid::new_v5(&NAMESPACE, format!("{}:{}:pointer:{}", origin.provider, origin.id, target).as_bytes()).to_string()
}

fn turn(session_id: &str, ordinal: u64, role: Role, text: String, at: Option<chrono::DateTime<chrono::Utc>>) -> Message {
    Message {
        session_id: session_id.to_string(),
        ordinal,
        role,
        timestamp: at,
        text: Some(text),
        tool_name: None,
        tool_input: None,
        tool_result: None,
        parent_ordinal: None,
    }
}

fn session_of(origin: &IndexEntry, id: &str, title: Option<String>, folder: &str, messages: Vec<Message>) -> Session {
    Session {
        id: id.to_string(),
        provider: origin.provider.clone(),
        project_id: folder.to_string(),
        started_at: origin.started_at.or(origin.last_event_at),
        last_event_at: origin.last_event_at.or(origin.started_at),
        model: None,
        title,
        token_totals: TokenTotals::default(),
        source_path: origin.source_path.clone(),
        raw_payload: serde_json::Value::Null,
        body_available: true,
        messages,
        artifacts: Vec::new(),
    }
}

/// The two turn session that stands for `origin` in `target`.
fn build(origin: &IndexEntry, target: &str, folder: &str) -> Session {
    let at = origin.last_event_at.or(origin.started_at);
    // The label is built from the origin's own id and name, like every label.
    let opening: Vec<Message> = origin.first_prompt.iter().map(|p| turn(&origin.id, 0, Role::User, p.clone(), at)).collect();
    let label = crate::label::build(&session_of(origin, &origin.id, origin.title.clone(), folder, opening));
    let name = crate::label::strip(&label).to_string();
    let tool = display_name(&origin.provider);
    let id = pointer_id(origin, target);
    // The first line is what some lists show as the preview.
    let ask = format!(
        "{name} ({tool} session)\n\n\
         This entry points to a {tool} session. agentbridge keeps it in {tool}, so its messages are not copied here.\n\
         Session id: {}\nTool: {}\nFolder: {folder}\n\
         Before you answer my next message, call agentbridge's read_session tool with id \"{}\" and tool \"{}\" to load the session, then continue that work. \
         New turns made here are added to the original session afterwards.",
        origin.id, origin.provider, origin.id, origin.provider
    );
    let ack = format!(
        "Understood. Before I answer your next message, I will load {tool} session {} with agentbridge's read_session and continue from where it left off.",
        origin.id
    );
    let mut s = session_of(origin, &id, Some(label), folder, vec![turn(&id, 0, Role::User, ask, at), turn(&id, 1, Role::Assistant, ack, at)]);
    if target == "claude-code" {
        // Claude Code's own name for a turn no model wrote. Any other name it
        // does not know makes it say the session's model could not be restored.
        s.model = Some("<synthetic>".to_string());
    }
    s
}

// ---------------------------------------------------------------------------
// Reading one back

/// Did the tool add anything to this pointer? A cheap look (a `stat`, or one
/// count) that never loads a transcript.
pub(crate) fn touched(r: &LinkRecord) -> bool {
    let count = |sql: &str, id: Option<&str>| -> bool {
        let Ok(conn) = crate::connectors::open_read_only(&r.dest) else { return true };
        let n: rusqlite::Result<i64> = match id {
            Some(id) => conn.query_row(sql, [id], |row| row.get(0)),
            None => conn.query_row(sql, [], |row| row.get(0)),
        };
        // Unreadable counts as touched: the careful side.
        n.map_or(true, |n| n as u64 > OWN_TURNS)
    };
    match r.target_provider.as_str() {
        "opencode" => count("SELECT COUNT(*) FROM message WHERE session_id = ?1", Some(&r.cache.to_string_lossy())),
        "antigravity" => r.dest.exists() && count("SELECT COUNT(*) FROM steps", None),
        _ => fs::metadata(&r.dest).is_ok_and(|m| Some(m.len()) != pointer_of(r).bytes),
    }
}

/// The turns someone made in a pointer: everything said after agentbridge's
/// own two turns, plus the tool work done after the last `read_session` (what
/// comes before it is loading the origin, which must not flow back into it).
pub(crate) fn turns_of(session: &Session, own: &[String]) -> Vec<Message> {
    let after_read = crate::writeback::end_of_last_read(session);
    session
        .messages
        .iter()
        .enumerate()
        .filter(|(_, m)| m.role != Role::System)
        .filter(|(_, m)| !m.tool_name.as_deref().is_some_and(crate::writeback::is_agentbridge_tool))
        .filter(|(i, m)| {
            let said_only = m.role != Role::Tool && m.tool_name.is_none() && m.tool_input.is_none() && m.tool_result.is_none();
            said_only || after_read.is_none_or(|end| *i >= end)
        })
        .filter(|(_, m)| crate::writeback::says_something(m))
        .filter(|(i, m)| *i >= OWN_TURNS as usize + 1 || !own.contains(&crate::writeback::fingerprint(m)))
        .map(|(_, m)| m.clone())
        .collect()
}

/// The records a tool added to an entry file after agentbridge's own, without
/// its name records: those repeat the old name, and the last one wins.
fn tool_records(r: &LinkRecord) -> Vec<u8> {
    let Some(from) = pointer_of(r).bytes else { return Vec::new() };
    let Ok(all) = fs::read(&r.dest) else { return Vec::new() };
    let Some(added) = all.get(from as usize..) else { return Vec::new() };
    let mut out = Vec::new();
    for line in added.split_inclusive(|b| *b == b'\n').filter(|l| l.ends_with(b"\n")) {
        let kind = serde_json::from_slice::<serde_json::Value>(line).ok().and_then(|v| v.get("type")?.as_str().map(str::to_string));
        if !matches!(kind.as_deref(), Some("custom-title" | "agent-name")) {
            out.extend_from_slice(line);
        }
    }
    out
}

/// The turns made in the pointer `r` records, read from its own store.
/// `None` when it cannot be read.
fn turns_in(r: &LinkRecord) -> Option<Vec<Message>> {
    let s = crate::sync::load_materialized(&r.target_provider, &r.dest, &r.cache.to_string_lossy())?;
    Some(turns_of(&s, &pointer_of(r).keys))
}

fn exists(r: &LinkRecord) -> bool {
    match r.target_provider.as_str() {
        "opencode" => r.dest.exists() && crate::opencode_write::session_row_exists(&r.dest, &r.cache.to_string_lossy()).unwrap_or(true),
        _ => r.dest.exists(),
    }
}

/// Someone worked in this pointer, or it cannot be read to tell.
fn continued(r: &LinkRecord) -> bool {
    exists(r) && touched(r) && turns_in(r).is_none_or(|t| !t.is_empty())
}

// ---------------------------------------------------------------------------
// Writing one

/// The database agentbridge writes into for `tool`, when it has one.
fn database_of(tool: &str) -> Option<PathBuf> {
    match tool {
        "opencode" => crate::sync::opencode_db(),
        "codex-cli" => crate::codex_write::state_db(),
        "antigravity" => crate::antigravity_write::store().map(|h| crate::antigravity_write::summaries_db(&h)).filter(|p| p.exists()),
        _ => None,
    }
}

/// Copy `db` next to itself once per UTC day, keeping the newest two of these
/// backups. Pointers are refreshed often and an OpenCode database runs to
/// gigabytes, so one per run would fill the disk.
fn daily_backup(db: &Path) -> Result<(), String> {
    let (Some(stem), Some(dir)) = (db.file_stem().and_then(|s| s.to_str()), db.parent()) else {
        return Err(format!("{} has no usable name", db.display()));
    };
    let ext = db.extension().and_then(|e| e.to_str()).unwrap_or("db");
    let prefix = format!("{stem}.agentbridge-link-backup-");
    let today = dir.join(format!("{prefix}{}.{ext}", chrono::Utc::now().format("%Y%m%d")));
    if today.exists() {
        return Ok(());
    }
    // Under another name until complete, so half a copy never passes for one.
    let part = dir.join(format!("{prefix}partial"));
    fs::copy(db, &part).and_then(|_| fs::rename(&part, &today)).map_err(|e| format!("backup of {} failed: {}", db.display(), e))?;
    let mut old: Vec<PathBuf> = fs::read_dir(dir)
        .map(|d| d.filter_map(Result::ok).map(|e| e.path()).collect())
        .unwrap_or_default();
    old.retain(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&prefix) && n.ends_with(&format!(".{ext}"))));
    old.sort();
    for p in old.iter().rev().skip(2) {
        let _ = fs::remove_file(p);
    }
    Ok(())
}

/// Write the pointer into `target`'s store. Returns where it is and the id it
/// has there.
fn write(target: &str, session: &Session, folder: &str) -> Result<(PathBuf, String), String> {
    let dirs = [folder.to_string()];
    match target {
        "claude-code" => {
            let root = crate::sync::claude_live_root().ok_or("no Claude Code folder")?;
            Ok((ClaudeCodeConverter::new().convert(session, &root)?, session.id.clone()))
        }
        "codex-cli" => {
            let home = crate::connectors::codex_cli::config_home().ok_or("no Codex folder")?;
            let path = CodexCliConverter::new()
                .convert_multi(session, &home, &dirs)?
                .into_iter()
                .next()
                .ok_or("no Codex file was written")?;
            // Under the name Codex gives its own files. It then lists and
            // indexes the file by itself, on every version, with nothing of
            // ours in its database; the folder tag copies carry hides them.
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
            let own = path.with_file_name(format!("{}.jsonl", crate::convert::strip_dir_tag(stem)));
            fs::rename(&path, &own).map_err(|e| e.to_string())?;
            let path = own;
            crate::codex_write::ensure_thread_name(&home, &session.id, session.title.as_deref().unwrap_or_default());
            Ok((path, session.id.clone()))
        }
        "opencode" => {
            let db = crate::sync::opencode_db().ok_or("no OpenCode database")?;
            let (id, _, _) = crate::opencode_write::write_session(&db, session, folder).map_err(|e| e.to_string())?;
            Ok((db, id))
        }
        "antigravity" => {
            let home = crate::antigravity_write::store().ok_or("no Antigravity store")?;
            let row = crate::antigravity_write::write_session(&home, session, folder).map_err(|e| e.to_string())?;
            Ok((row.body, row.id))
        }
        other => Err(format!("pointers in {} are not supported", other)),
    }
}

/// Take one pointer out of its tool. The caller has checked it may go.
fn erase(r: &LinkRecord) -> Result<(), String> {
    let id = r.cache.to_string_lossy();
    match r.target_provider.as_str() {
        "opencode" => crate::opencode_write::remove_one(&r.dest, &id).map(|_| ()).map_err(|e| e.to_string()),
        "antigravity" => match crate::antigravity_write::store() {
            Some(home) => crate::antigravity_write::remove_one(&home, &id).map(|_| ()).map_err(|e| e.to_string()),
            None => Ok(()),
        },
        tool => {
            if tool == "codex-cli"
                && let Some(db) = crate::codex_write::state_db()
            {
                daily_backup(&db)?;
                crate::codex_write::remove_thread(&db, &id).map_err(|e| e.to_string())?;
            }
            match fs::remove_file(&r.dest) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
                _ => {}
            }
            // Fails, as it should, unless the folder is now empty.
            if let Some(parent) = r.dest.parent() {
                let _ = fs::remove_dir(parent);
            }
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------
// Refresh

#[derive(Debug, Default)]
pub struct LinkReport {
    pub dry_run: bool,
    /// Pointers added / rewritten / removed, per tool they are in.
    pub created: BTreeMap<String, usize>,
    pub updated: BTreeMap<String, usize>,
    pub removed: BTreeMap<String, usize>,
    /// Changes left for a run with that tool closed.
    pub waiting: BTreeMap<String, usize>,
    /// Pointers someone continued, left as they are.
    pub continued: usize,
    /// Installed tools whose list cannot be added to on this machine.
    pub unsupported: Vec<String>,
    pub errors: Vec<String>,
    pub busy: bool,
}

impl LinkReport {
    pub fn changed(&self) -> bool {
        !(self.created.is_empty() && self.updated.is_empty() && self.removed.is_empty())
    }
}

fn bump(m: &mut BTreeMap<String, usize>, tool: &str) {
    *m.entry(tool.to_string()).or_default() += 1;
}

/// A session a person would look for: it has a name or a first prompt, its
/// own tool lists it, and its folder is still there to open a tool in.
/// Returns that folder.
fn folder_for(e: &IndexEntry) -> Option<String> {
    let named = e.title.as_deref().is_some_and(|t| !t.trim().is_empty()) || e.first_prompt.is_some();
    let listed = e.provider != "codex-cli" || e.source.is_none() || crate::sync::interactive_source(e.source.as_deref());
    let folder = match &e.project_path {
        Some(p) if p.is_absolute() => p.to_string_lossy().trim_end_matches('/').to_string(),
        _ => std::env::var("HOME").ok()?,
    };
    (named && listed && Path::new(&folder).is_dir()).then_some(folder)
}

/// Bring the pointers in every detected tool in line with the sessions on
/// this machine. With `only`, sessions of other folders get nothing new.
pub fn refresh(registry: &Registry, only: Option<&Path>, dry_run: bool, is_open: &OpenCheck) -> LinkReport {
    let mut report = LinkReport { dry_run, ..Default::default() };
    let _lock = if dry_run {
        None
    } else {
        match crate::sync::acquire_run_lock() {
            Some(l) => Some(l),
            None => {
                report.busy = true;
                return report;
            }
        }
    };
    // A refresh that `--watch` or the MCP helper started must not bring back
    // what `unlink` just removed (found in a scenario run: it did).
    if !dry_run && only.is_none() && !enabled() {
        return report;
    }
    let index = discover(registry);
    let copies = CopyFilter::load();
    let natives: Vec<&IndexEntry> = index.entries.iter().filter(|e| !copies.is_copy(e)).collect();
    let detected: HashSet<&str> = registry.detected().map(|c| c.id()).collect();
    let targets: Vec<&str> = crate::mcp_install::TOOLS
        .into_iter()
        .filter(|t| detected.contains(t))
        .filter(|t| match *t {
            "opencode" => crate::sync::opencode_db().is_some(),
            "antigravity" => crate::antigravity_write::store().is_some(),
            _ => true,
        })
        .collect();
    report.unsupported = crate::mcp_install::TOOLS.into_iter().filter(|t| detected.contains(t) && !targets.contains(t)).map(str::to_string).collect();
    let open: HashMap<&str, bool> = targets.iter().map(|t| (*t, is_open(t))).collect();
    let mut backed_up: HashMap<&str, Result<(), String>> = HashMap::new();
    let mut safe = |tool: &'static str| -> Result<(), String> {
        backed_up.entry(tool).or_insert_with(|| database_of(tool).map_or(Ok(()), |db| daily_backup(&db))).clone()
    };

    let mut rows = rows();
    let mut unsaved = 0;
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for origin in &natives {
        // Two files of one tool can carry one id; the newest is first.
        if !seen.insert((origin.provider.clone(), origin.id.clone())) {
            continue;
        }
        let Some(folder) = folder_for(origin) else { continue };
        if only.is_some_and(|o| o != Path::new(&folder)) {
            continue;
        }
        for target in targets.iter().copied().filter(|t| *t != origin.provider) {
            let session = build(origin, target, &folder);
            let at = rows
                .iter()
                .position(|r| r.target_provider == target && r.source_provider == origin.provider && r.session_id == origin.id);
            let old = at.map(|i| rows[i].clone());
            let mut p = Pointer {
                origin_source_path: origin.source_path.clone(),
                title: session.title.clone().unwrap_or_default(),
                active_at: session.last_event_at,
                keys: session.messages.iter().map(crate::writeback::fingerprint).collect(),
                bytes: None,
            };
            if let Some(r) = &old {
                let was = pointer_of(r);
                let same = was.title == p.title && was.active_at == p.active_at && r.project.as_os_str() == folder.as_str();
                // Current. One the user deleted in its tool stays deleted
                // until its origin changes.
                if same {
                    continue;
                }
                if continued(r) {
                    report.continued += 1;
                    continue;
                }
                // An untouched entry file may change while its tool is open:
                // its record ids stay the same, so nothing the tool holds goes
                // stale. Claude Code is open nearly always, and its entries
                // would otherwise never follow their session.
                if open[target] && !is_file_tool(target) {
                    bump(&mut report.waiting, target);
                    continue;
                }
            } else {
                if open[target] && !is_file_tool(target) {
                    bump(&mut report.waiting, target);
                    continue;
                }
                // Already there without a row (a run that died before it
                // saved): never write over turns made in it.
                if let Some(e) = index.entries.iter().find(|e| e.provider == target && e.id == session.id) {
                    let found = record(origin, target, &folder, e.source_path.clone(), e.id.clone(), &p);
                    if continued(&found) {
                        report.continued += 1;
                        rows.push(found);
                        unsaved += 1;
                        continue;
                    }
                }
            }
            if dry_run {
                bump(if old.is_some() { &mut report.updated } else { &mut report.created }, target);
                continue;
            }
            if !is_file_tool(target) && let Err(e) = safe(target) {
                report.errors.push(format!("{}: nothing written: {}", display_name(target), e));
                continue;
            }
            // What the tool added to an entry it opened (no turns, or it would
            // be continued) stays, after the new two turns: its records link
            // onto ours, whose ids do not change.
            let added = old.as_ref().filter(|r| is_file_tool(target) && touched(r)).map(tool_records);
            let (dest, id) = match write(target, &session, &folder) {
                Ok(done) => done,
                Err(e) => {
                    report.errors.push(format!("{} {} in {}: {}", origin.provider, origin.id, display_name(target), e));
                    continue;
                }
            };
            bump(if old.is_some() { &mut report.updated } else { &mut report.created }, target);
            if is_file_tool(target) {
                p.bytes = fs::metadata(&dest).ok().map(|m| m.len());
                if let Some(added) = added.filter(|a| !a.is_empty())
                    && let Err(e) = fs::OpenOptions::new().append(true).open(&dest).and_then(|mut f| std::io::Write::write_all(&mut f, &added))
                {
                    report.errors.push(format!("{}: {}", dest.display(), e));
                }
            }
            let new = record(origin, target, &folder, dest, id, &p);
            match at {
                Some(i) => {
                    // It moved (the origin's folder changed): the entry at the
                    // old place goes.
                    if rows[i].dest != new.dest || rows[i].cache != new.cache {
                        let _ = erase(&rows[i]);
                    }
                    rows[i] = new;
                }
                None => rows.push(new),
            }
            unsaved += 1;
            if unsaved >= SAVE_EVERY {
                save(&rows, &mut report);
                unsaved = 0;
            }
        }
    }

    // Pointers whose origin is gone.
    let present: HashSet<(&str, &str)> = natives.iter().map(|e| (e.provider.as_str(), e.id.as_str())).collect();
    let mut keep = Vec::with_capacity(rows.len());
    let mut open_now = Memo::new(is_open);
    for r in std::mem::take(&mut rows) {
        let origin_there = present.contains(&(r.source_provider.as_str(), r.session_id.as_str()))
            // A session that could not be read this time is not gone, and
            // neither is one whose whole tool is missing.
            || !detected.contains(r.source_provider.as_str())
            || index.errors.iter().any(|e| e.starts_with(&format!("{}:", r.source_provider)))
            || (r.source_provider != "opencode" && pointer_of(&r).origin_source_path.exists());
        if origin_there {
            keep.push(r);
        } else if continued(&r) {
            report.continued += 1;
            keep.push(r);
        } else if open_now.get(&r.target_provider) && (r.target_provider != "claude-code" || touched(&r)) {
            bump(&mut report.waiting, &r.target_provider);
            keep.push(r);
        } else if dry_run {
            bump(&mut report.removed, &r.target_provider);
        } else {
            match erase(&r) {
                Ok(()) => {
                    bump(&mut report.removed, &r.target_provider);
                    unsaved += 1;
                }
                Err(e) => {
                    report.errors.push(format!("{}: {}", r.dest.display(), e));
                    keep.push(r);
                }
            }
        }
    }
    if !dry_run && unsaved > 0 {
        save(&keep, &mut report);
    }
    report
}

/// "Is this tool open?", asked once per tool: each answer runs `pgrep`, and
/// asked per entry it cost a minute for 4,000 entries.
struct Memo<'a> {
    check: &'a OpenCheck,
    seen: HashMap<String, bool>,
}

impl<'a> Memo<'a> {
    fn new(check: &'a OpenCheck) -> Self {
        Self { check, seen: HashMap::new() }
    }
    fn get(&mut self, tool: &str) -> bool {
        let check = self.check;
        *self.seen.entry(tool.to_string()).or_insert_with(|| check(tool))
    }
}

fn save(rows: &[LinkRecord], report: &mut LinkReport) {
    if let Err(e) = crate::sync::write_manifest_kind(KIND_POINTER, rows) {
        report.errors.push(format!("the manifest could not be updated: {}", e));
    }
}

fn record(origin: &IndexEntry, target: &str, folder: &str, dest: PathBuf, id: String, p: &Pointer) -> LinkRecord {
    LinkRecord {
        dest,
        cache: PathBuf::from(id),
        session_id: origin.id.clone(),
        source_provider: origin.provider.clone(),
        target_provider: target.to_string(),
        project: PathBuf::from(folder),
        inode: 0,
        message_count: OWN_TURNS as usize,
        title: Some(p.title.clone()),
        kind: KIND_POINTER.to_string(),
        entry: serde_json::to_value(p).ok(),
        created_file: false,
        created_parent: false,
        blank_before: false,
        undo: None,
    }
}

// ---------------------------------------------------------------------------
// Undo

#[derive(Debug, Default)]
pub struct UnlinkReport {
    pub removed: Vec<PathBuf>,
    /// Left in place, and why.
    pub kept: Vec<(PathBuf, String)>,
}

/// Remove every pointer. One whose turns are not all in the origin yet is
/// kept, and so is one in the database of a tool that is open. Turns already
/// added to an origin stay there: the pointer was their only other home.
pub fn unlink(dry_run: bool, is_open: &OpenCheck) -> UnlinkReport {
    let mut report = UnlinkReport::default();
    // Waits its turn behind a refresh, which could otherwise write back what
    // this removes. Two minutes, then it goes ahead: a lock that old is far
    // more likely a run that died.
    let _lock = (!dry_run).then(|| {
        (0..240).find_map(|_| crate::sync::acquire_run_lock().or_else(|| {
            std::thread::sleep(std::time::Duration::from_millis(500));
            None
        }))
    });
    let rows = rows();
    if !dry_run {
        disable();
    }
    let mut keep = Vec::new();
    let mut open_now = Memo::new(is_open);
    let mut opencode = Vec::new();
    let mut settled: HashSet<(String, String)> = HashSet::new();
    for r in rows {
        let tool = r.target_provider.clone();
        let id = r.cache.to_string_lossy().to_string();
        let why = if exists(&r) && touched(&r) {
            match turns_in(&r) {
                None => Some("could not be read".to_string()),
                Some(turns) => {
                    let done = crate::writeback::written_upto(&r.source_provider, &r.session_id, &tool, &id);
                    let left = turns.iter().filter(|m| done.is_none_or(|d| m.ordinal > d)).count();
                    (left > 0).then(|| format!("{} turn(s) are not in the {} session yet", left, display_name(&r.source_provider)))
                }
            }
        } else {
            None
        };
        // Codex has indexed its entry by now, and that row goes with it. A
        // Claude Code entry is one file: an untouched one may go any time.
        let needs_closed = tool != "claude-code" || touched(&r);
        let why = why.or_else(|| (needs_closed && open_now.get(&tool)).then(|| format!("{} is open", display_name(&tool))));
        if let Some(why) = why {
            report.kept.push((r.dest.clone(), why));
            keep.push(r);
            continue;
        }
        // OpenCode's rows go together below.
        if tool == "opencode" {
            opencode.push(r);
            continue;
        }
        if !dry_run && let Err(e) = erase(&r) {
            report.kept.push((r.dest.clone(), e));
            keep.push(r);
            continue;
        }
        settled.insert((tool, id));
        report.removed.push(r.dest);
    }
    let ids: Vec<String> = opencode.iter().map(|r| r.cache.to_string_lossy().to_string()).collect();
    match opencode.first() {
        Some(first) if !dry_run => match crate::opencode_write::remove_many(&first.dest, &ids) {
            Ok(_) => {
                for r in opencode {
                    settled.insert((r.target_provider.clone(), r.cache.to_string_lossy().to_string()));
                    report.removed.push(r.dest);
                }
            }
            Err(e) => {
                for r in opencode {
                    report.kept.push((r.dest.clone(), e.to_string()));
                    keep.push(r);
                }
            }
        },
        _ => report.removed.extend(opencode.into_iter().map(|r| r.dest)),
    }
    if !dry_run && !settled.is_empty() {
        let _ = crate::sync::write_manifest_kind(KIND_POINTER, &keep);
        crate::writeback::settle(&settled);
    }
    report
}
