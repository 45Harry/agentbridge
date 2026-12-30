use agentbridge::connector::Connector;
use agentbridge::connectors;
use agentbridge::convert::{ClaudeCodeConverter, CodexCliConverter, SessionConverter};
use agentbridge::model::Session;
use clap::{Parser, Subcommand};
use std::io::IsTerminal;
use std::path::PathBuf;

mod dashboard;
mod tui;

#[derive(Parser)]
#[command(name = "agentbridge", version, about = "Cross-tool session & memory bridge for AI coding agents")]
struct Cli {
    /// Open the interactive dashboard when omitted
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// List sessions from all providers
    #[command(name = "ls")]
    List {
        /// Filter by project path (substring match)
        #[arg(long)]
        project: Option<String>,

        /// Filter by provider
        #[arg(long)]
        provider: Option<String>,
    },

    /// Index sessions from all providers
    #[command(name = "index")]
    Index {
        /// Provider to index (default: all detected)
        #[arg(long)]
        provider: Option<String>,
    },

    /// Start an agent with cross-tool context injected
    #[command(name = "start")]
    Start {
        /// Target provider (claude-code, codex-cli, opencode)
        provider: String,

        /// Passthrough args to the agent
        #[arg(last = true)]
        passthrough: Vec<String>,

        /// Dry run (show what would be injected without writing)
        #[arg(long)]
        dry_run: bool,
    },

    /// Discover every agent session on this machine (read-only)
    #[command(name = "init")]
    Init,

    /// Open the interactive dashboard TUI (same as running bare `agentbridge`)
    #[command(name = "tui", visible_alias = "dashboard")]
    Tui,

    /// Make every session on the machine visible in a directory, for every
    /// detected tool
    #[command(name = "sync")]
    Sync {
        /// Directory to surface sessions in (defaults to cwd)
        #[arg(long)]
        project: Option<String>,

        /// Show what would happen without writing anything
        #[arg(long)]
        dry_run: bool,

        /// Do nothing unless a session was created or changed since the last
        /// run, and then share only those sessions. What the shell hook uses.
        #[arg(long)]
        changed: bool,
    },

    /// Recover turns other tools appended to synced sessions
    #[command(name = "pull")]
    Pull {
        /// Show what would be recovered without writing
        #[arg(long)]
        dry_run: bool,

        /// Skip the interactive prompt when a session has new work from more
        /// than one tool — keep every tool's contribution, same as before
        /// this prompt existed. Implied by --dry-run and by a non-TTY stdin.
        #[arg(long)]
        auto_merge: bool,
    },

    /// Keep sessions synced automatically
    #[command(name = "auto")]
    Auto {
        #[command(subcommand)]
        action: AutoAction,
    },

    /// List every session in every other tool's own session list, without
    /// copying it. Each entry points to the real session, the AI loads it
    /// when you continue, and new turns go back to it
    #[command(name = "link")]
    Link {
        /// Show what would change without writing anything
        #[arg(long)]
        dry_run: bool,

        /// Stay running and keep the lists current as sessions change
        #[arg(long, conflicts_with = "dry_run")]
        watch: bool,

        /// Only sessions of this folder, once: later sessions are not added
        /// on their own
        #[arg(long, conflicts_with = "watch")]
        project: Option<String>,
    },

    /// Take the entries `link` added out of every tool's list
    #[command(name = "unlink")]
    Unlink {
        /// Show what would be removed without removing it
        #[arg(long)]
        dry_run: bool,
    },

    /// Show drift between what agentbridge wrote and what is on disk now
    #[command(name = "status")]
    Status,

    /// Remove exactly the files agentbridge created
    #[command(name = "unsync")]
    Unsync {
        /// Show what would be removed without removing it
        #[arg(long)]
        dry_run: bool,

        /// Only remove what a sync of this folder wrote
        #[arg(long)]
        project: Option<String>,

        /// Only remove the copies of this session (repeatable)
        #[arg(long)]
        session: Vec<String>,
    },

    /// Resume a session across tools
    #[command(name = "resume")]
    Resume {
        /// Session ID to resume
        session_id: String,

        /// Target provider to resume in
        target: String,

        /// Project path override
        #[arg(long)]
        project: Option<String>,

        /// Dry run (show what would happen without doing it)
        #[arg(long)]
        dry_run: bool,

        /// Merge turns back into the origin file (skip the prompt)
        #[arg(long, conflicts_with = "copy")]
        merge: bool,

        /// Copy only — leave the origin file untouched (skip the prompt)
        #[arg(long, conflicts_with = "merge")]
        copy: bool,
    },

    /// Inject session context into an agent's startup
    #[command(name = "inject")]
    Inject {
        /// Target provider
        provider: String,

        /// Session IDs to include
        #[arg(required = true)]
        session_ids: Vec<String>,

        /// Dry run
        #[arg(long)]
        dry_run: bool,
    },

    /// Show information about detected connectors
    #[command(name = "info")]
    Info,

    /// Run the MCP server over stdio, so the AI in any tool can list and read
    /// every session on this machine
    #[command(name = "mcp")]
    Mcp {
        #[command(subcommand)]
        action: Option<McpAction>,
    },
}

#[derive(Subcommand)]
enum McpAction {
    /// Set up the MCP server in every detected tool (and move off copy
    /// based sync: pull, then remove the shell hook and every copy)
    Install {
        /// Show what would change without writing anything
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove exactly the MCP entries `mcp install` added
    Uninstall {
        /// Show what would be removed without writing anything
        #[arg(long)]
        dry_run: bool,
    },
    /// Add turns made in a continuation to the end of the session it
    /// continued (runs on its own when `agentbridge mcp` starts and stops)
    Writeback {
        /// Show what would be written and where, without writing
        #[arg(long)]
        dry_run: bool,
        /// Internal: the helper `agentbridge mcp` starts (write back now,
        /// then again once the server that started it has ended)
        #[arg(long, hide = true, conflicts_with = "dry_run")]
        after_server: bool,
    },
}

#[derive(Subcommand)]
enum AutoAction {
    /// Add a shell hook so every new terminal syncs automatically
    Install {
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove the shell hook
    Uninstall {
        #[arg(long)]
        dry_run: bool,
    },
    /// Watch for changes and re-sync as they happen
    Watch {
        /// Directory to keep synced (defaults to cwd)
        #[arg(long)]
        project: Option<String>,
        /// Seconds between checks
        #[arg(long, default_value = "30")]
        interval: u64,
        /// Run a single pass and exit
        #[arg(long)]
        once: bool,
    },
}

/// Printed by the copy based commands, which `mcp install` replaces.
fn deprecated(command: &str) {
    eprintln!(
        "note: `agentbridge {}` is replaced by `agentbridge mcp install` and will be removed in the next release",
        command
    );
}

fn main() {
    let cli = Cli::parse();
    let registry = connectors::all();
    match &cli.command {
        Some(Commands::Sync { changed: false, .. }) => deprecated("sync"),
        // The shell hook runs `sync --changed` in every new terminal; one
        // line there would be noise in every shell. Its note is on `auto`.
        Some(Commands::Sync { changed: true, .. }) => {}
        Some(Commands::Pull { .. }) => deprecated("pull"),
        Some(Commands::Status) => deprecated("status"),
        Some(Commands::Auto { .. }) => deprecated("auto"),
        _ => {}
    }

    match cli.command {
        None => {
            // Bare `agentbridge` = the dashboard, but only where a TUI can
            // actually render; a piped/cron run must never enter full-screen
            // mode. Non-TTY falls back to the static help, like a missing
            // subcommand used to.
            if std::io::stdin().is_terminal() {
                let mut dash = crate::dashboard::Dashboard::new();
                if let Err(e) = dash.run() {
                    eprintln!("dashboard: {}", e);
                    std::process::exit(1);
                }
            } else {
                use clap::CommandFactory;
                let _ = Cli::command().print_help();
            }
        }
        Some(Commands::List { project, provider }) => cmd_list(&registry, project, provider),
        Some(Commands::Index { provider }) => cmd_index(&registry, provider),
        Some(Commands::Start { provider, passthrough, dry_run }) => {
            cmd_start(&registry, &provider, &passthrough, dry_run)
        }
        Some(Commands::Resume { session_id, target, project, dry_run, merge, copy }) => {
            cmd_resume(&registry, &session_id, &target, project.as_deref(), dry_run, merge, copy)
        }
        Some(Commands::Inject { provider, session_ids, dry_run }) => {
            cmd_inject(&registry, &provider, &session_ids, dry_run)
        }
        Some(Commands::Init) => cmd_init(&registry),
        Some(Commands::Tui) => {
            if std::io::stdin().is_terminal() {
                let mut dash = crate::dashboard::Dashboard::new();
                if let Err(e) = dash.run() {
                    eprintln!("dashboard: {}", e);
                    std::process::exit(1);
                }
            } else {
                eprintln!("the dashboard needs a terminal — run it from a shell");
                std::process::exit(1);
            }
        }
        Some(Commands::Sync { project, dry_run, changed }) => {
            cmd_sync(&registry, project.as_deref(), dry_run, changed)
        }
        Some(Commands::Pull { dry_run, auto_merge }) => cmd_pull(dry_run, auto_merge),
        Some(Commands::Auto { action }) => cmd_auto(&registry, action),
        Some(Commands::Link { dry_run, watch, project }) => cmd_link(&registry, dry_run, watch, project),
        Some(Commands::Unlink { dry_run }) => cmd_unlink(&registry, dry_run),
        Some(Commands::Status) => cmd_status(),
        Some(Commands::Unsync { dry_run, project, session }) => cmd_unsync(dry_run, project, session),
        Some(Commands::Info) => cmd_info(&registry),
        Some(Commands::Mcp { action: None }) => cmd_mcp(),
        Some(Commands::Mcp { action: Some(McpAction::Install { dry_run }) }) => cmd_mcp_install(&registry, dry_run),
        Some(Commands::Mcp { action: Some(McpAction::Uninstall { dry_run }) }) => cmd_mcp_uninstall(dry_run),
        Some(Commands::Mcp { action: Some(McpAction::Writeback { after_server: true, .. }) }) => cmd_writeback_after_server(&registry),
        Some(Commands::Mcp { action: Some(McpAction::Writeback { dry_run, .. }) }) => cmd_mcp_writeback(&registry, dry_run),
    }
}

fn cmd_mcp_install(registry: &agentbridge::connector::Registry, dry_run: bool) {
    use agentbridge::mcp_install::{display_name, Action};
    let exe = match std::env::current_exe().and_then(std::fs::canonicalize) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("cannot find this binary's path: {}", e);
            std::process::exit(1);
        }
    };
    let report = agentbridge::mcp_install::install(registry, &exe, dry_run, &agentbridge::mcp_install::tool_is_open);
    let tag = if dry_run { "[dry-run] " } else { "" };
    let would = |done: &str, will: &str| if dry_run { will.to_string() } else { done.to_string() };

    let m = &report.migration;
    if m.pulled > 0 {
        println!("{}{} {} turn(s) from copies into the overlay", tag, would("recovered", "would recover"), m.pulled);
    }
    if let Some(rc) = &m.hook_removed {
        println!("{}{} the shell hook from {}", tag, would("removed", "would remove"), rc.display());
    }
    for db in &m.backups {
        println!("backed up {} first", db.display());
    }
    if m.copies_removed > 0 {
        println!("{}{} {} session copies agentbridge made", tag, would("removed", "would remove"), m.copies_removed);
    }
    if m.copies_kept > 0 {
        println!("kept {} copies a tool has since replaced", m.copies_kept);
    }
    if let Some(why) = &report.stopped {
        eprintln!("Stopped: {}", why);
        std::process::exit(1);
    }
    let mut retry = Vec::new();
    for t in &report.tools {
        let name = display_name(&t.tool);
        let detail = t.detail.replace('\n', "\n               ");
        let t = agentbridge::mcp_install::ToolOutcome { detail, ..t.clone() };
        let t = &t;
        match t.action {
            Action::Added => println!("{}{:<12} {} {}
               {}", tag, name, would("added to", "would add to"), t.file.display(), t.detail),
            Action::Updated => println!("{}{:<12} {} {}
               {}", tag, name, would("updated agentbridge's entry in", "would update agentbridge's entry in"), t.file.display(), t.detail),
            Action::Unchanged => println!("{:<12} already set up in {}", name, t.file.display()),
            Action::SkippedNotDetected => {}
            Action::SkippedOpen => {
                println!("{:<12} skipped: {}", name, t.detail);
                retry.push(name);
            }
            _ => println!("{:<12} skipped ({}): {}", name, t.file.display(), t.detail),
        }
    }
    if !retry.is_empty() {
        println!();
        println!("Close {} and run `agentbridge mcp install` again to set {} up.", retry.join(", "), if retry.len() == 1 { "it" } else { "them" });
    } else if !dry_run {
        println!();
        println!("Done. Restart your tools, then ask the AI to list your sessions (it calls list_sessions).");
        println!("Undo: agentbridge mcp uninstall. Run install again after upgrading or moving agentbridge.");
    }
}

fn cmd_mcp_uninstall(dry_run: bool) {
    use agentbridge::mcp_install::display_name;
    let report = agentbridge::mcp_install::uninstall(dry_run, &agentbridge::mcp_install::tool_is_open);
    if let Some(why) = &report.stopped {
        eprintln!("Stopped: {}", why);
        std::process::exit(1);
    }
    if report.removed.is_empty() && report.kept.is_empty() {
        println!("Nothing to remove: agentbridge added no MCP entries.");
        return;
    }
    let tag = if dry_run { "[dry-run] would remove" } else { "removed" };
    for t in &report.removed {
        println!("{} the entry from {} ({})", tag, t.file.display(), display_name(&t.tool));
    }
    for t in &report.kept {
        println!("kept {} ({}): {}", t.file.display(), display_name(&t.tool), t.detail);
    }
}

fn cmd_mcp_writeback(registry: &agentbridge::connector::Registry, dry_run: bool) {
    let report = agentbridge::writeback::run(registry, dry_run, &agentbridge::mcp_install::tool_is_open);
    print_writeback(&report, &mut std::io::stdout());
    if report.written.is_empty() && report.waiting.is_empty() && report.errors.is_empty() && !report.busy {
        println!("Nothing to write back: no session continued another one since the last run.");
    }
}

fn cmd_link(registry: &agentbridge::connector::Registry, dry_run: bool, watch: bool, project: Option<String>) {
    use agentbridge::{mcp_install::tool_is_open, pointer};
    let project = project.map(|p| std::fs::canonicalize(&p).unwrap_or_else(|_| PathBuf::from(p)));
    if !dry_run
        && project.is_none()
        && let Err(e) = pointer::enable() {
        eprintln!("cannot write to {}: {}", agentbridge::sync::data_dir().display(), e);
        std::process::exit(1);
    }
    let pass = || {
        if !dry_run {
            print_writeback(&agentbridge::writeback::run(registry, false, &tool_is_open), &mut std::io::stdout());
        }
        pointer::refresh(registry, project.as_deref(), dry_run, &tool_is_open)
    };
    // Typed by a person, so it waits for the MCP helper's run to finish
    // instead of giving up (found at scale: the helper often holds the lock).
    let mut report = pass();
    for _ in 0..240 {
        if !report.busy {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        report = pass();
    }
    print_links(&report, true, &mut std::io::stdout());
    if !watch {
        if !dry_run {
            if project.is_none() {
                println!("Tools with agentbridge's MCP server keep this current when they start and close. For live updates: agentbridge link --watch");
            }
            println!("Undo with: agentbridge unlink");
        }
        return;
    }
    println!("Watching for new sessions. Ctrl+C to stop.");
    let mut last = agentbridge::auto::fingerprint_digest(registry);
    loop {
        std::thread::sleep(std::time::Duration::from_secs(5));
        if !pointer::enabled() {
            println!("Links were turned off by unlink; stopping.");
            return;
        }
        let now = agentbridge::auto::fingerprint_digest(registry);
        if now != last || !report.waiting.is_empty() || report.busy {
            report = pass();
            print_links(&report, false, &mut std::io::stdout());
            last = agentbridge::auto::fingerprint_digest(registry);
        }
    }
}

/// `full` also says what is waiting and when nothing changed; a repeating
/// caller leaves that out.
fn print_links(report: &agentbridge::pointer::LinkReport, full: bool, out: &mut dyn std::io::Write) {
    use agentbridge::mcp_install::display_name;
    let tag = if report.dry_run { "[dry-run] " } else { "" };
    for (verb, counts) in [("added", &report.created), ("updated", &report.updated), ("removed", &report.removed)] {
        for (tool, n) in counts {
            let _ = writeln!(out, "{}{}: {} {}", tag, display_name(tool), verb, n);
        }
    }
    for e in &report.errors {
        let _ = writeln!(out, "! {}", e);
    }
    if !full {
        return;
    }
    if report.busy {
        let _ = writeln!(out, "another agentbridge run is writing; try again in a moment");
    } else if !report.changed() && report.waiting.is_empty() && report.errors.is_empty() {
        let _ = writeln!(out, "Every list is already current.");
    }
    for (tool, n) in &report.waiting {
        let _ = writeln!(out, "waiting: {} change(s) for {} until it is closed", n, display_name(tool));
    }
    for tool in &report.unsupported {
        let why = if tool == "antigravity" { "only its IDE is installed here, and only its CLI's list can be added to" } else { "it has no session store yet" };
        let _ = writeln!(out, "{}: nothing added, {}. Its own sessions still show in the other tools.", display_name(tool), why);
    }
    if report.continued > 0 {
        let _ = writeln!(out, "{} continued entries left as they are", report.continued);
    }
}

fn cmd_unlink(registry: &agentbridge::connector::Registry, dry_run: bool) {
    use agentbridge::mcp_install::tool_is_open;
    // Turns made in an entry reach their session before the entry goes.
    print_writeback(&agentbridge::writeback::run(registry, dry_run, &tool_is_open), &mut std::io::stdout());
    let report = agentbridge::pointer::unlink(dry_run, &tool_is_open);
    println!("{} {} entries", if dry_run { "[dry-run] would remove" } else { "removed" }, report.removed.len());
    print_kept(&report.kept);
}

fn print_kept(kept: &[(PathBuf, String)]) {
    let mut why: std::collections::BTreeMap<&str, usize> = Default::default();
    for (_, w) in kept {
        *why.entry(w).or_default() += 1;
    }
    for (w, n) in why {
        println!("kept {} entries: {}. Run it again later to remove them", n, w);
    }
}

fn print_writeback(report: &agentbridge::writeback::WritebackReport, out: &mut dyn std::io::Write) {
    use agentbridge::mcp_install::display_name;
    if report.busy {
        let _ = writeln!(out, "another agentbridge run is writing; skipped (it covers this)");
    }
    for (ot, oid, ct, cid, n, dest) in &report.written {
        let _ = writeln!(
            out,
            "{}{} {} turn(s) from {} {} into {} {} ({})",
            if report.dry_run { "[dry-run] " } else { "" },
            if report.dry_run { "would write" } else { "wrote" },
            n,
            display_name(ct),
            cid,
            display_name(ot),
            oid,
            dest.display()
        );
    }
    for w in &report.waiting {
        let _ = writeln!(out, "waiting: {}", w);
    }
    for e in &report.errors {
        let _ = writeln!(out, "! {}", e);
    }
}

/// `agentbridge mcp`: serve MCP on stdin/stdout until the tool closes the
/// pipe. stdout carries protocol messages only; anything else goes to stderr.
fn cmd_mcp() {
    let cwd = std::env::current_dir().unwrap_or_default();
    eprintln!("agentbridge mcp {} serving in {}", env!("CARGO_PKG_VERSION"), cwd.display());
    let registry = connectors::all;
    // Write back never runs inside the server. A tool stops its MCP servers
    // with SIGINT, then SIGTERM, then a kill a moment later (seen live with
    // Claude Code), which would cut a write in half. Once the tool has its
    // `initialize` answer, a helper process is started in its own process
    // group: it writes back once, then waits for this process to end (its
    // stdin is a pipe held here, which closes however this process ends) and
    // writes back again.
    let helper: std::cell::RefCell<Option<std::process::Child>> = std::cell::RefCell::new(None);
    let mut server = agentbridge::mcp::Server::new(&registry, cwd).with_hooks(
        Box::new(|| match spawn_writeback_helper() {
            Ok(child) => *helper.borrow_mut() = Some(child),
            Err(e) => eprintln!("agentbridge mcp: write back helper did not start: {}", e),
        }),
        Box::new(|| {
            // Closing the pipe tells the helper this server is done.
            if let Some(mut child) = helper.borrow_mut().take() {
                drop(child.stdin.take());
            }
        }),
    );
    let stdin = std::io::stdin().lock();
    let stdout = std::io::stdout().lock();
    let code = agentbridge::mcp::serve(stdin, stdout, &mut server);
    std::process::exit(code);
}

/// Start `agentbridge mcp writeback --after-server` detached from the tool:
/// its own process group (so the tool's signals miss it), no stdout or
/// stderr (the tool's pipes close when it exits), and a pipe for stdin that
/// closes when this server ends.
fn spawn_writeback_helper() -> std::io::Result<std::process::Child> {
    let exe = std::env::current_exe()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["mcp", "writeback", "--after-server"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS
        cmd.creation_flags(0x0000_0200 | 0x0000_0008);
    }
    cmd.spawn()
}

/// How long the helper waits after its server ended, so the tool finishes
/// writing its transcript and exits (an open tool's sessions are not written).
const AFTER_SERVER_DELAY: std::time::Duration = std::time::Duration::from_secs(2);

/// The helper `agentbridge mcp` starts: write back now, wait until the server
/// that started it is gone, then write back again. Its report goes to
/// `writeback.log` in the data dir when something was written or went wrong,
/// since nobody is watching its output.
fn cmd_writeback_after_server(registry: &agentbridge::connector::Registry) {
    let run = || {
        let report = agentbridge::writeback::run(registry, false, &agentbridge::mcp_install::tool_is_open);
        if !report.written.is_empty() || !report.errors.is_empty() {
            let mut line = Vec::new();
            print_writeback(&report, &mut line);
            let path = agentbridge::sync::data_dir().join("writeback.log");
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                use std::io::Write;
                let _ = writeln!(f, "{} {}", chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true), String::from_utf8_lossy(&line).trim_end().replace('\n', "\n  "));
            }
        }
        // Then the lists, so a session made in one tool is in the others the
        // next time they are opened.
        if agentbridge::pointer::enabled() {
            let report = agentbridge::pointer::refresh(registry, None, false, &agentbridge::mcp_install::tool_is_open);
            if !report.errors.is_empty()
                && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(agentbridge::sync::data_dir().join("writeback.log"))
            {
                print_links(&report, false, &mut f);
            }
        }
    };
    run();
    // Blocks until the server's end of the pipe closes.
    let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
    std::thread::sleep(AFTER_SERVER_DELAY);
    run();
}

fn cmd_info(registry: &agentbridge::connector::Registry) {
    println!("agentbridge v{}", env!("CARGO_PKG_VERSION"));
    println!("Connectors registered: {}", registry.all().len());
    println!();
    for c in registry.all() {
        let detected = if c.detect() { "✓" } else { "✗" };
        println!("  {} {} ({})", detected, c.display_name(), c.id());
        for root in c.roots() {
            println!("         {}", root.display());
        }
    }
}

fn cmd_list(registry: &agentbridge::connector::Registry, project: Option<String>, provider: Option<String>) {
    let connectors: Vec<_> = match provider {
        Some(ref p) => {
            vec![registry.by_id(p)]
        }
        None => registry.all().iter().map(|c| Some(c.as_ref())).collect(),
    };

    for c_opt in connectors {
        let c = match c_opt {
            Some(c) => c,
            None => continue,
        };
        if !c.detect() {
            continue;
        }
        println!("[{}]", c.display_name());
        let scan = match c.scan() {
            Ok(s) => s,
            Err(_) => {
                println!("  (scan failed)");
                continue;
            }
        };
        let mut count = 0;
        for result in scan {
            let raw = match result {
                Ok(r) => r,
                Err(_) => continue,
            };
            if let Some(ref proj_filter) = project {
                if let Some(ref pp) = raw.project_path {
                    if !pp.to_string_lossy().contains(proj_filter) {
                        continue;
                    }
                } else {
                    continue;
                }
            }
            count += 1;
            let title = raw.title.as_deref().unwrap_or("(untitled)");
            let proj = raw
                .project_path
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|| "(unknown)".to_string());
            let started = raw
                .started_at
                .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
                .unwrap_or_else(|| "(unknown)".to_string());
            println!("  {} | {} | {} | {}", raw.id, proj, started, title);
        }
        if count == 0 {
            println!("  (no sessions)");
        }
        println!();
    }
}

fn cmd_index(registry: &agentbridge::connector::Registry, provider: Option<String>) {
    let connectors: Vec<&dyn Connector> = match provider {
        Some(ref p) => {
            registry.by_id(p).map(|c| vec![c]).unwrap_or_default()
        }
        None => registry.detected().collect(),
    };

    let mut total = 0;
    for c in &connectors {
        println!("Indexing {}...", c.display_name());
        let scan = match c.scan() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("  Error scanning {}: {}", c.id(), e);
                continue;
            }
        };
        let mut count = 0;
        for result in scan {
            let raw = match result {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("  Error on session: {}", e);
                    continue;
                }
            };
            if raw.body_available {
                match c.load(&raw.id) {
                    Ok(session) => {
                        count += 1;
                        println!("  ✓ {} ({} msgs)", raw.id, session.messages.len());
                    }
                    Err(e) => {
                        eprintln!("  ✗ {} load failed: {}", raw.id, e);
                    }
                }
            } else {
                println!("  - {} (metadata only)", raw.id);
            }
        }
        println!("  → {} sessions from {}\n", count, c.display_name());
        total += count;
    }
    println!("Indexed {} sessions total.", total);
}

fn cmd_start(
    registry: &agentbridge::connector::Registry,
    provider: &str,
    _passthrough: &[String],
    dry_run: bool,
) {
    let connector = match registry.by_id(provider) {
        Some(c) => c,
        None => {
            eprintln!("Unknown provider: {}. Use: {}", provider,
                registry.all().iter().map(|c| c.id()).collect::<Vec<_>>().join(", "));
            return;
        }
    };

    let mut all_sessions: Vec<Session> = Vec::new();
    for c in registry.detected() {
        let scan = match c.scan() {
            Ok(s) => s,
            Err(_) => continue,
        };
        for result in scan {
            let raw = match result {
                Ok(r) => r,
                Err(_) => continue,
            };
            if raw.body_available
                && let Ok(session) = c.load(&raw.id) {
                    all_sessions.push(session);
                }
        }
    }

    all_sessions.sort_by_key(|s| std::cmp::Reverse(s.started_at));

    let brief = agentbridge::convert::build_cross_tool_brief(&all_sessions);

    if dry_run {
        println!("[dry-run] Would inject brief into {}:", provider);
        println!("{}", brief);
        println!();
        match connector.inject(&brief, true) {
            Ok(target) => {
                println!("Would write to: {}", target.path.display());
            }
            Err(e) => {
                println!("Inject target resolution: {} (expected during dry-run)", e);
            }
        }
        return;
    }

    match connector.inject(&brief, false) {
        Ok(target) => {
            println!("Injected brief into {} at {}", provider, target.path.display());
            if let Some((start, end)) = target.fenced_range {
                println!("  Fenced block: bytes [{}, {})", start, end);
            }
        }
        Err(e) => {
            eprintln!("Failed to inject into {}: {}", provider, e);
        }
    }
}

fn cmd_resume(
    registry: &agentbridge::connector::Registry,
    session_id: &str,
    target: &str,
    project: Option<&str>,
    dry_run: bool,
    merge: bool,
    copy: bool,
) {
    let source_session = find_session(registry, session_id);
    let mut session = match source_session {
        Some(s) => s,
        None => {
            eprintln!("Session '{}' not found in any provider.", session_id);
            return;
        }
    };

    // `--project` re-homes the session into another working directory. Both
    // Claude Code and Codex scope resume to the cwd you launch them from, so
    // without this you can only resume a session from the directory it was
    // originally created in.
    if let Some(p) = project {
        match std::fs::canonicalize(p) {
            Ok(abs) => {
                session.project_id = abs.to_string_lossy().to_string();
            }
            Err(e) => {
                eprintln!("--project '{}' could not be resolved: {}", p, e);
                return;
            }
        }
    }

    println!("Resuming session {} from {} into {}...", session.id, session.provider, target);

    // Cross-tool access: the session originated in another tool. Ask what the
    // user wants done with the origin file instead of silently choosing for
    // them. `--merge`/`--copy` skip the prompt for scripts; non-TTY stdin
    // (pipes) defaults to copy, leaving any previous choice in place.
    if session.provider != target {
        let choice = if merge {
            Some(true)
        } else if copy {
            Some(false)
        } else if std::io::stdin().is_terminal() {
            use std::io::{BufRead, Write};
            println!(
                "This session is native to {}. When you continue it here, what should happen to the original {} file?",
                session.provider, session.provider
            );
            println!("  [m] Merge back — new turns also get written into the original file");
            println!("  [c] Copy only — origin file stays untouched (default)");
            print!("Choice (m/c) [c]: ");
            let _ = std::io::stdout().flush();
            let mut line = String::new();
            match std::io::stdin().lock().read_line(&mut line) {
                Ok(_) => matches!(line.trim().to_lowercase().as_str(), "m" | "merge").then_some(true),
                Err(_) => None,
            }
        } else {
            None
        };

        match choice {
            Some(true) => {
                if let Err(e) = agentbridge::sync::set_merge(&session.id) {
                    eprintln!("  ! could not record merge choice: {}", e);
                } else {
                    println!(
                        "  Merge-back ON: new turns in {} will also update the original {} session file",
                        target, session.provider
                    );
                }
            }
            Some(false) => {
                agentbridge::sync::clear_merge(&session.id);
                println!(
                    "  Copy only: the original {} file stays untouched; new turns live in {}'s copy",
                    session.provider, target
                );
            }
            None => {
                println!(
                    "  Defaulting to copy-only (origin file untouched). Use --merge to opt in."
                );
            }
        }
    }

    // The copy `resume` writes into the target carries the same cross-tool
    // label `sync` stamps on every materialized copy (origin tool · name ·
    // the session's own start time · id). So a resumed conversation correlates
    // with its siblings in the other pickers, keeps an existing name/title
    // verbatim, and shows its original date — never the resume date. Native
    // resume into the session's own tool is excluded: that path (re)writes the
    // origin file itself, and a tool's own session titles are never rewritten.
    agentbridge::label::apply_for_resume(&mut session, target);

    let target_dirs = match target {
        "claude-code" => {
            let root = agentbridge::sync::claude_live_root().unwrap_or_else(|| {
                let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
                PathBuf::from(&home).join(".claude").join("projects")
            });
            vec![root]
        }
        "codex-cli" => {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
            vec![PathBuf::from(&home).join(".codex")]
        }
        "opencode" => {
            // The same path the reader and `sync` use. Built by hand here it
            // dropped the `opencode/` folder whenever `XDG_DATA_HOME` was set.
            let db = agentbridge::opencode_write::default_db();
            vec![db.parent().map(PathBuf::from).unwrap_or_default()]
        }
        "antigravity" => match agentbridge::antigravity_write::store() {
            Some(home) => vec![home],
            None => {
                eprintln!("Antigravity store not found (looked under ~/.gemini)");
                return;
            }
        },
        _ => {
            eprintln!("Unknown target provider: {}", target);
            return;
        }
    };

    let Some(target_dir) = target_dirs.first() else {
        eprintln!("Could not determine target directory for {}", target);
        return;
    };

    if dry_run {
        println!("[dry-run] Would copy session to {} directory", target);
        println!("  Source: {} (from {})", session.id, session.provider);
        println!("  Target: {} ({})", target, target_dir.display());
        println!("  Project path: {}", session.project_path().unwrap_or_else(|| "(none)".to_string()));
        println!("  Messages: {}", session.messages.len());
        return;
    }

    let result: Result<PathBuf, String> = match target {
        "claude-code" => {
            let converter = ClaudeCodeConverter::new();
            converter.convert(&session, target_dir)
        }
        "codex-cli" => {
            let converter = CodexCliConverter::new();
            let mut dirs = vec![session.project_path().unwrap_or_default()];
            if let Ok(home) = std::env::var("HOME") {
                let home = home.trim_end_matches('/').to_string();
                if !dirs.contains(&home) {
                    dirs.push(home);
                }
            }
            match converter.convert_multi(&session, target_dir, &dirs) {
                Err(e) => Err(e),
                Ok(written) => {
                    // Index each rollout in `state_5.sqlite` so it shows up in
                    // `codex /resume` from its own directory (CONNECTORS.md §2).
                    if let Some(db) = agentbridge::codex_write::state_db() {
                        match agentbridge::codex_write::ensure_safe_to_write() {
                            Err(e) => eprintln!("  ! {}", e),
                            Ok(()) => {
                                let will_insert = dirs.iter().any(|d| {
                                    let sid =
                                        agentbridge::codex_write::session_uuid_for_dir(&session.id, d);
                                    agentbridge::codex_write::thread_row_exists(&db, &sid)
                                        .map(|e| !e)
                                        .unwrap_or(true)
                                });
                                if will_insert {
                                    let _ = agentbridge::codex_write::backup(&db);
                                }
                                let mut inserted = 0usize;
                                for (dir, path) in dirs.iter().zip(&written) {
                                    if let Ok(r) = agentbridge::codex_write::ensure_thread_rows(
                                        &db, &session, path, std::slice::from_ref(dir),
                                    ) {
                                        inserted += r.inserted;
                                    } else {
                                        eprintln!("  ! codex threads row failed");
                                    }
                                }
                                if inserted > 0 {
                                    println!(
                                        "  indexed into codex /resume ({} new row(s))",
                                        inserted
                                    );
                                }
                            }
                        }
                    }
                    written
                        .into_iter()
                        .next()
                        .ok_or_else(|| "codex materialization produced no files".to_string())
                }
            }
        }
        "opencode" => {
            let db = target_dir.join("opencode.db");
            match agentbridge::opencode_write::ensure_safe_to_write() {
                Err(e) => Err(e.to_string()),
                // Opening a missing path would create an empty database that
                // OpenCode never made. Only ever write into one it owns.
                Ok(()) if !db.is_file() => Err(format!(
                    "OpenCode database not found at {} (open OpenCode once so it creates it)",
                    db.display()
                )),
                Ok(()) => {
                    let dir = session.project_path().unwrap_or_default();
                    // The row is already ours: the write below only refreshes
                    // it, which needs no backup. A new row gets one first.
                    let exists = !agentbridge::opencode_write::will_insert(
                        &db,
                        &session,
                        std::slice::from_ref(&dir),
                    );
                    if !exists
                        && let Err(e) = agentbridge::opencode_write::backup(&db)
                    {
                        Err(format!("opencode backup failed: {}", e))
                    } else {
                        match agentbridge::opencode_write::write_session(&db, &session, &dir) {
                            Ok((id, _, _)) => Ok(PathBuf::from(id)),
                            Err(e) => Err(e.to_string()),
                        }
                    }
                }
            }
        }
        "antigravity" => match agentbridge::antigravity_write::ensure_safe_to_write() {
            Err(e) => Err(e.to_string()),
            Ok(()) => {
                let dir = session.project_path().unwrap_or_default();
                // The conversation is already ours: the write below only
                // refreshes it, which needs no backup. A new one gets one first.
                let index = agentbridge::antigravity_write::summaries_db(target_dir);
                if index.is_file()
                    && agentbridge::antigravity_write::will_insert(
                        target_dir,
                        &session,
                        std::slice::from_ref(&dir),
                    )
                    && let Err(e) = agentbridge::antigravity_write::backup(&index)
                {
                    eprintln!("  ! antigravity backup failed: {}", e);
                }
                agentbridge::antigravity_write::write_session(target_dir, &session, &dir)
                    .map(|row| row.body)
                    .map_err(|e| e.to_string())
            }
        },
        // Every target the CLI accepts must be handled above; `resume` parses
        // `target` from a fixed list, so anything else is a programming error
        // rather than bad input — but reporting it beats panicking on a user's
        // machine.
        other => Err(format!("resume into {} is not implemented", other)),
    };

    match result {
        Ok(path) => {
            let prev_provider = &session.provider;
            println!("✓ Session '{}' (from {}) copied to {} format", session.id, prev_provider, target);
            println!("  → {}", path.display());
            // Derive the command from the file actually written — the target
            // id can differ from the source id (non-UUID ids get a fresh one).
            let cmd = match target {
                "claude-code" => ClaudeCodeConverter::new().resume_cmd(&path),
                "codex-cli" => CodexCliConverter::new().resume_cmd(&path),
                "opencode" => vec![
                    "opencode".to_string(),
                    "run".to_string(),
                    "--session".to_string(),
                    path.to_string_lossy().to_string(),
                ],
                // The conversation id is the body's filename stem.
                // `--conversation` per CONNECTORS.md §4 (verified agy 1.1.8).
                "antigravity" => vec![
                    "agy".to_string(),
                    "--conversation".to_string(),
                    path.file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_default(),
                ],
                _ => vec![],
            };
            if let Some(cwd) = session.project_path() {
                println!("  Run from {}:", cwd);
                println!("    {}", cmd.join(" "));
            } else {
                println!("  Run: {}", cmd.join(" "));
            }
        }
        Err(e) => {
            eprintln!("Failed to convert/resume session: {}", e);
        }
    }
}

fn cmd_inject(
    registry: &agentbridge::connector::Registry,
    provider: &str,
    session_ids: &[String],
    dry_run: bool,
) {
    let sessions: Vec<Session> = session_ids
        .iter()
        .filter_map(|id| find_session(registry, id))
        .collect();

    if sessions.is_empty() {
        eprintln!("No sessions found for the given IDs.");
        return;
    }

    let brief = agentbridge::convert::build_cross_tool_brief(&sessions);

    let connector = match registry.by_id(provider) {
        Some(c) => c,
        None => {
            eprintln!("Unknown provider: {}", provider);
            return;
        }
    };

    if dry_run {
        println!("[dry-run] Would inject brief into {}:", provider);
        println!("{}", brief);
        match connector.inject(&brief, true) {
            Ok(target) => {
                println!("Would write to: {}", target.path.display());
            }
            Err(e) => {
                println!("Inject target resolution: {}", e);
            }
        }
        return;
    }

    match connector.inject(&brief, false) {
        Ok(target) => {
            println!("✓ Injected brief into {} at {}", provider, target.path.display());
        }
        Err(e) => {
            eprintln!("Failed to inject: {}", e);
        }
    }
}

fn find_session(registry: &agentbridge::connector::Registry, session_id: &str) -> Option<Session> {
    for c in registry.all() {
        if !c.detect() {
            continue;
        }
        let scan = c.scan().ok()?;
        for result in scan {
            let raw = result.ok()?;
            if (raw.id == session_id || raw.id.contains(session_id) || session_id.contains(&raw.id))
                && raw.body_available {
                    return c.load(&raw.id).ok();
                }
        }
    }
    None
}

/// Zero-config discovery: find every agent session on this machine.
/// Read-only — writes nothing anywhere (DESIGN.md §8).
fn cmd_init(registry: &agentbridge::connector::Registry) {
    println!("scanning…");
    let index = agentbridge::index::discover(registry);

    for c in registry.all() {
        let name = c.display_name();
        if !c.detect() {
            println!("  {:<14}— not detected", name);
            continue;
        }
        let n = index.entries.iter().filter(|e| e.provider == c.id()).count();
        let root = c
            .roots()
            .first()
            .map(|r| r.display().to_string())
            .unwrap_or_default();
        println!("  {:<14}{:>4} sessions   {}", name, n, root);
    }

    println!();
    println!(
        "indexed {} sessions across {} tools, {} project directories",
        index.entries.len(),
        index.by_provider().len(),
        index.project_dirs().len()
    );
    if !index.errors.is_empty() {
        println!("{} session(s) could not be read (skipped)", index.errors.len());
    }
}

/// How far back the first `sync --changed` on a machine reaches. Later runs
/// start from the previous run.
const FIRST_CHANGED_WINDOW_DAYS: i64 = 7;

fn cmd_sync(
    registry: &agentbridge::connector::Registry,
    project: Option<&str>,
    dry_run: bool,
    changed: bool,
) {
    let dir = match project {
        Some(p) => match std::fs::canonicalize(p) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("--project '{}' could not be resolved: {}", p, e);
                return;
            }
        },
        None => std::env::current_dir().unwrap_or_default(),
    };

    // `--changed`: one cheap look at every store. If nothing was created or
    // written since the last run there is nothing to do, and a new terminal
    // costs a stat sweep instead of a full sync.
    let started = chrono::Utc::now();
    if !dry_run && agentbridge::sync::drop_legacy_cache() {
        println!("  removed   the old cache folder (agentbridge keeps no copies of sessions)");
    }
    if changed && !dry_run {
        let moved = agentbridge::sync::migrate_opencode_rows();
        if moved > 0 {
            println!("  renamed   {} OpenCode copies to OpenCode's own id shape", moved);
        }
    }
    let since = if changed {
        let state = agentbridge::sync::last_sync_state();
        let now = agentbridge::auto::fingerprint_digest(registry);
        if state.as_ref().is_some_and(|(_, seen)| *seen == now) {
            println!("Nothing new since the last sync.");
            return;
        }
        Some(
            state
                .map(|(at, _)| at)
                .unwrap_or_else(|| started - chrono::Duration::days(FIRST_CHANGED_WINDOW_DAYS)),
        )
    } else {
        None
    };

    // Recover anything other tools appended before re-materializing, so the
    // refreshed copies carry it.
    let pulled = agentbridge::sync::pull_back(dry_run);
    let n: usize = pulled.pulled.iter().map(|(_, n)| n).sum();
    if n > 0 {
        println!(
            "  pulled    {} new turn(s) from {} session(s) worked on elsewhere",
            n,
            pulled.pulled.len()
        );
    }

    match since {
        Some(t) => println!(
            "Sharing sessions changed since {} in {}",
            t.format("%Y-%m-%d %H:%M UTC"),
            dir.display()
        ),
        None => println!("Surfacing all machine sessions in {}", dir.display()),
    }
    let report = agentbridge::sync::sync_into_since(registry, &dir, dry_run, since);
    if changed && !dry_run && !report.errors.iter().any(|e| e.contains("another agentbridge")) {
        // Taken after the run, so the copies this run wrote are part of what
        // the next run compares against and do not count as a change.
        let seen = agentbridge::auto::fingerprint_digest(registry);
        let _ = agentbridge::sync::record_sync_state(started, &seen);
    }

    if dry_run {
        println!("[dry-run] would materialize {} session(s); nothing written", report.created.len());
    } else {
        println!("  created   {}", report.created.len());
        println!("  unchanged {}", report.unchanged);
        if report.codex_indexed > 0 {
            println!("  indexed   {} session(s) into codex /resume", report.codex_indexed);
        }
    }
    if report.skipped_native > 0 {
        println!("  skipped   {} (already native here)", report.skipped_native);
    }
    if report.skipped_copies > 0 {
        println!("  skipped   {} (agentbridge's own copies, never a source)", report.skipped_copies);
    }
    if report.merged_native > 0 {
        println!(
            "  merged    {} (opt-in merge-back: origin files updated)",
            report.merged_native
        );
    }
    for e in report.errors.iter().take(10) {
        eprintln!("  ! {}", e);
    }
    if !dry_run && !report.created.is_empty() {
        println!();
        println!("Open any tool here — its own session picker now lists them.");
        println!("Undo with: agentbridge unsync");
    }
}

fn cmd_unsync(dry_run: bool, project: Option<String>, sessions: Vec<String>) {
    if project.is_none() && sessions.is_empty() && !agentbridge::pointer::rows().is_empty() {
        // Turns made in a pointer reach their session before it goes.
        print_writeback(&agentbridge::writeback::run(&connectors::all(), dry_run, &agentbridge::mcp_install::tool_is_open), &mut std::io::stdout());
    }
    let filter = agentbridge::sync::UnsyncFilter {
        // The same resolution `sync --project` applies, so the two agree on
        // what a folder is called. A folder already deleted is taken as given.
        project: project.map(|p| std::fs::canonicalize(&p).unwrap_or_else(|_| PathBuf::from(p))),
        sessions,
    };
    let report = agentbridge::sync::unsync_matching(dry_run, &filter);
    let (copies, settings, sessions) = if dry_run {
        ("[dry-run] would remove", "[dry-run] would remove agentbridge's entry from", "[dry-run] would take written back turns out of")
    } else {
        ("removed", "removed agentbridge's entry from", "took written back turns out of")
    };
    println!("{} {} session copies", copies, report.removed.len());
    if report.pointers_removed > 0 {
        println!("{} {} list entries", copies, report.pointers_removed);
    }
    print_kept(&report.pointers_kept);
    if !report.settings_restored.is_empty() {
        println!("{} {} settings file(s)", settings, report.settings_restored.len());
    }
    if !report.writeback_cleaned.is_empty() {
        println!("{} {} session(s)", sessions, report.writeback_cleaned.len());
    }
    if !report.kept_foreign.is_empty() {
        println!(
            "kept {} file(s) that no longer match what agentbridge created",
            report.kept_foreign.len()
        );
    }
    if report.missing > 0 {
        println!("{} already gone", report.missing);
    }
}

fn cmd_pull(dry_run: bool, auto_merge: bool) {
    // Dry-run never blocks for input — it only previews. A non-TTY stdin
    // (piped, scripted, cron) can't answer a prompt either. `--auto-merge`
    // is the explicit opt-out for scripts that want today's behavior. The
    // full-screen picker (src/tui.rs) is only ever constructed here.
    let interactive = !dry_run && !auto_merge && std::io::stdin().is_terminal();

    let report = if interactive {
        agentbridge::sync::pull_back_with(dry_run, &mut crate::tui::RatatuiConflictResolver)
    } else {
        agentbridge::sync::pull_back(dry_run)
    };
    let total: usize = report.pulled.iter().map(|(_, n)| n).sum();

    if report.pulled.is_empty() {
        println!("No new turns — nothing was continued in another tool.");
    } else if dry_run {
        println!("[dry-run] would recover {} turn(s):", total);
    } else {
        println!("Recovered {} turn(s):", total);
    }
    for (id, n) in &report.pulled {
        println!("  {:<40} +{} turn(s)", id, n);
    }
    if !report.renamed.is_empty() {
        println!(
            "{} rename(s){}:",
            report.renamed.len(),
            if dry_run { " [dry-run]" } else { "" }
        );
        for (id, title) in &report.renamed {
            println!("  {:<40} -> {}", id, title);
        }
    }
    if !report.conflicts.is_empty() {
        println!(
            "{} session(s) had new work from more than one tool:",
            report.conflicts.len()
        );
        for (id, providers, choice) in &report.conflicts {
            use agentbridge::sync::ConflictChoice;
            let outcome = match choice {
                ConflictChoice::MergeAll => "merged".to_string(),
                ConflictChoice::KeepOnly(p) => format!("kept only {}", p),
                ConflictChoice::Skip => "skipped — will ask again next pull".to_string(),
            };
            println!("  {:<40} {} -> {}", id, providers.join("+"), outcome);
        }
        if !interactive {
            println!("  (non-interactive: use `agentbridge pull` from a terminal to choose)");
        }
    }
    for e in report.errors.iter().take(10) {
        eprintln!("  ! {}", e);
    }
    if !dry_run && (total > 0 || !report.renamed.is_empty()) {
        println!();
        println!("Run `agentbridge sync` to push these to every other tool.");
    }
}

fn cmd_status() {
    let rows = agentbridge::sync::status();
    if rows.is_empty() {
        println!("Nothing synced. Run `agentbridge sync`.");
        return;
    }
    println!("{:<38} {:<12} {:>8} {:>8} {:>7}", "SESSION", "TARGET", "WROTE", "ON DISK", "NEW");
    let mut drifted = 0;
    for r in &rows {
        let actual = r.actual.map(|n| n.to_string()).unwrap_or_else(|| {
            if r.exists { "unreadable".into() } else { "gone".into() }
        });
        let d = r.drift();
        if d > 0 {
            drifted += 1;
        }
        println!(
            "{:<38} {:<12} {:>8} {:>8} {:>7}",
            &r.session_id[..r.session_id.len().min(36)],
            r.target_provider,
            r.expected,
            actual,
            if d > 0 { format!("+{}", d) } else { "-".to_string() }
        );
    }
    println!();
    println!("{} file(s) tracked, {} with new turns to pull", rows.len(), drifted);
}

fn cmd_auto(registry: &agentbridge::connector::Registry, action: AutoAction) {
    match action {
        AutoAction::Install { dry_run } => match agentbridge::auto::install_hook(dry_run) {
            Ok(rc) => {
                if dry_run {
                    println!("[dry-run] would add the agentbridge hook to {}", rc.display());
                } else {
                    println!("Installed the agentbridge hook in {}", rc.display());
                    println!("New terminals will sync automatically. Undo: agentbridge auto uninstall");
                }
            }
            Err(e) => eprintln!("Could not update your shell rc: {}", e),
        },
        AutoAction::Uninstall { dry_run } => match agentbridge::auto::uninstall_hook(dry_run) {
            Ok((rc, had)) => {
                if !had {
                    println!("No agentbridge hook found in {}", rc.display());
                } else if dry_run {
                    println!("[dry-run] would remove the hook from {}", rc.display());
                } else {
                    println!("Removed the agentbridge hook from {}", rc.display());
                }
            }
            Err(e) => eprintln!("Could not update your shell rc: {}", e),
        },
        AutoAction::Watch { project, interval, once } => {
            let dir = match project {
                Some(p) => std::fs::canonicalize(&p).unwrap_or_else(|_| PathBuf::from(p)),
                None => std::env::current_dir().unwrap_or_default(),
            };
            if once {
                agentbridge::auto::watch(registry, &dir, std::time::Duration::from_secs(interval), true);
            } else {
                println!("Watching for session changes in {} (every {}s). Ctrl-C to stop.", dir.display(), interval);
                agentbridge::auto::watch(registry, &dir, std::time::Duration::from_secs(interval), false);
            }
        }
    }
}
